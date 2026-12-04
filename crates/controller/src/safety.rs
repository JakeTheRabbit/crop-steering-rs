use crop_steering_engine::{raw_seconds, shot_seconds, valid_cap};
use crop_steering_ha::HardwareBackend;
use crop_steering_store::models::{Room, Zone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateCheck {
    pub key: &'static str,
    pub passed: bool,
    pub code: Option<&'static str>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateReport {
    pub allowed: bool,
    pub blocked_by: Option<String>,
    pub code: Option<&'static str>,
    pub checks: Vec<GateCheck>,
}

/// Evaluate the ordered safety guard chain for a zone before opening any valve.
/// First failing check blocks the shot (fail-closed).
pub async fn evaluate_guards(
    room: &Room,
    zone: &Zone,
    backend: &dyn HardwareBackend,
    is_test_shot: bool,
) -> GateReport {
    let mut checks = Vec::new();

    let mut push = |key: &'static str, ok: bool, code: Option<&'static str>, msg: Option<String>| {
        checks.push(GateCheck {
            key,
            passed: ok,
            code: if ok { None } else { code },
            message: if ok { None } else { msg },
        });
    };

    // 1. Room active
    push(
        "room_active",
        room.active,
        None,
        Some("Room is inactive (nothing growing)".into()),
    );

    // 2. Hardware fault latch (CS-301)
    push(
        "hardware_fault_latch",
        room.hardware_fault_latch.is_none(),
        Some("CS-301"),
        room.hardware_fault_latch
            .as_ref()
            .map(|r| format!("Hardware fault latch active: {r}")),
    );

    // 3. Dosing hold
    push(
        "dosing_hold",
        !room.dosing_hold,
        None,
        Some("Batch tank dosing in progress".into()),
    );

    // 4. Watering kill switch (skipped only for explicit operator test shots)
    if !is_test_shot {
        push(
            "kill_switch",
            room.watering_enabled,
            None,
            Some("Watering disabled (room kill switch is off)".into()),
        );
    }

    // 5. Zone enabled & manual override
    if !is_test_shot {
        push(
            "zone_enabled",
            zone.enabled,
            None,
            Some(format!("Zone {} is disabled", zone.id)),
        );
        push(
            "manual_override",
            !zone.manual_override,
            None,
            Some(format!("Zone {} manual override is active", zone.id)),
        );
    }

    // 6. Valve mapped
    push(
        "valve_mapped",
        zone.valve_entity.as_deref().is_some_and(|s| !s.is_empty()),
        Some("CS-202"),
        Some("No valve entity mapped for this zone".into()),
    );

    // 7. External hold entities (fail-closed if unreadable/missing)
    let mut ext_ok = true;
    let mut ext_msg = None;
    let mut ext_code = None;
    for hold_ent in &room.hardware.external_hold_entities {
        match backend.read_entity(hold_ent).await {
            Ok(Some(st)) => match st.is_on() {
                Some(true) => {
                    ext_ok = false;
                    ext_msg = Some(format!("External hold active ({hold_ent})"));
                    break;
                }
                None => {
                    ext_ok = false;
                    ext_msg = Some(format!("External hold unreadable ({hold_ent})"));
                    break;
                }
                Some(false) => {}
            },
            _ => {
                ext_ok = false;
                ext_code = Some("CS-210");
                ext_msg = Some(format!("External hold entity missing ({hold_ent})"));
                break;
            }
        }
    }
    push("external_holds", ext_ok, ext_code, ext_msg);

    // 8. Waste valve closed (CS-316)
    let mut waste_ok = true;
    let mut waste_msg = None;
    if let Some(waste) = room.hardware.waste_valve_entity.as_deref() {
        match backend.read_entity(waste).await {
            Ok(Some(st)) if st.is_on() == Some(true) => {
                waste_ok = false;
                waste_msg = Some("Tank waste valve is open (CS-316)".into());
            }
            _ => {}
        }
    }
    push("waste_valve", waste_ok, Some("CS-316"), waste_msg);

    // 9. Tank minimum level (CS-901 / CS-902)
    let (tank_ok, tank_code, tank_msg) = match room.env.tank_level_pct {
        Some(pct) if pct < room.tank_min_pct => (
            false,
            Some("CS-901"),
            Some(format!(
                "Feed tank at {:.0}% (below {:.0}% minimum)",
                pct, room.tank_min_pct
            )),
        ),
        None if room.hardware.tank_level_entity.is_some() => (
            false,
            Some("CS-902"),
            Some("Mapped tank level sensor unreadable".into()),
        ),
        _ => (true, None, None),
    };
    push("tank_level", tank_ok, tank_code, tank_msg);

    // 10. Feed pH / EC bands (CS-808)
    let mut feed_ok = true;
    let mut feed_msg = None;
    if let Some(ph) = room.env.feed_ph
        && ((room.feed_ph_min > 0.0 && ph < room.feed_ph_min)
            || (room.feed_ph_max > 0.0 && ph > room.feed_ph_max))
    {
        feed_ok = false;
        feed_msg = Some(format!(
            "Feed pH {:.2} outside band [{:.1}, {:.1}]",
            ph, room.feed_ph_min, room.feed_ph_max
        ));
    }
    if feed_ok
        && let Some(ec) = room.env.feed_ec
        && ((room.feed_ec_min > 0.0 && ec < room.feed_ec_min)
            || (room.feed_ec_max > 0.0 && ec > room.feed_ec_max))
    {
        feed_ok = false;
        feed_msg = Some(format!(
            "Feed EC {:.2} outside band [{:.1}, {:.1}]",
            ec, room.feed_ec_min, room.feed_ec_max
        ));
    }
    push("feed_band", feed_ok, Some("CS-808"), feed_msg);

    // 11. Valid max shot cap (CS-203)
    push(
        "max_shot_cap",
        valid_cap(Some(room.max_shot_duration_s)).is_some(),
        Some("CS-203"),
        Some("Room max_shot_duration_s is invalid (< 5s)".into()),
    );

    let first_fail = checks.iter().find(|c| !c.passed);
    GateReport {
        allowed: first_fail.is_none(),
        blocked_by: first_fail.and_then(|c| c.message.clone()),
        code: first_fail.and_then(|c| c.code),
        checks,
    }
}

/// Compute clamped shot duration and commanded litres, returning None on invalid inputs (CS-203 / CS-204).
pub fn size_shot(room: &Room, zone: &Zone, size_pct: f64) -> Option<(u64, f64, bool)> {
    let cap = valid_cap(Some(room.max_shot_duration_s))?;
    let sub_l = zone.total_substrate_l();
    let flow_lps = zone.flow_lps();
    let raw = raw_seconds(size_pct, sub_l, flow_lps)?;
    let clamped = raw > cap;
    let secs = shot_seconds(raw, cap);
    let commanded_l = (secs as f64) * flow_lps;
    Some((secs, commanded_l, clamped))
}
