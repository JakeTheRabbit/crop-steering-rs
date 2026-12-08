use anyhow::{Result, bail};
use chrono::{Duration as ChronoDuration, Utc};
use crop_steering_engine::{AlertSeverity, FlowVerdict, reconcile_flow, to_litres};
use crop_steering_ha::HardwareBackend;
use crop_steering_store::Store;
use crop_steering_store::models::{ActiveShotRecord, Room, ShotEvent, Zone};
use std::time::Duration;
use tracing::{error, info, warn};
use uuid::Uuid;

/// Startup crash-recovery pass (CS-308 / CS-309):
/// Checks persisted `active_shots` from any prior interrupted run. If a pump, main line,
/// or valve is still ON (or unreadable), closes everything in reverse order, latches the
/// room hardware fault, and raises CS-308 or CS-309.
pub async fn recover_interrupted_shots(
    store: &Store,
    backend: &dyn HardwareBackend,
) -> Result<usize> {
    let dangling = store.list_active_shots()?;
    if dangling.is_empty() {
        return Ok(0);
    }
    let mut recovered = 0usize;
    for rec in dangling {
        let mut any_on = false;
        let mut any_unknown = false;
        for ent in [
            Some(rec.valve_entity.as_str()),
            rec.main_line_entity.as_deref(),
            rec.pump_entity.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            match backend.read_entity(ent).await {
                Ok(Some(st)) => match st.is_on() {
                    Some(true) => any_on = true,
                    None => any_unknown = true,
                    Some(false) => {}
                },
                _ => any_unknown = true,
            }
            let _ = backend.set_switch_with_readback(ent, false).await;
        }

        if let Ok(Some(mut room)) = store.get_room(&rec.room_id) {
            if let Some(helper) = room.hardware.watchdog_helper_entity.as_deref() {
                let _ = backend.set_input_text(helper, "").await;
            }
            if any_on {
                let msg = format!(
                    "Interrupted shot on zone {} left hardware ON after restart — forced OFF",
                    rec.zone_id
                );
                room.hardware_fault_latch = Some(msg.clone());
                room.watering_enabled = false;
                let _ = store.upsert_room(&room);
                let _ = store.raise_alert(
                    "CS-308",
                    AlertSeverity::Critical,
                    Some(room.id.clone()),
                    Some(rec.zone_id),
                    "Interrupted shot, hardware on",
                    msg,
                );
            } else if any_unknown {
                let msg = format!(
                    "Interrupted shot on zone {} had unreadable hardware state on restart",
                    rec.zone_id
                );
                let _ = store.raise_alert(
                    "CS-309",
                    AlertSeverity::Warning,
                    Some(room.id.clone()),
                    Some(rec.zone_id),
                    "Interrupted shot, state unknown",
                    msg,
                );
            }
        }
        store.clear_active_shot(&rec.id)?;
        recovered += 1;
    }
    Ok(recovered)
}

/// Execute a staged, readback-verified shot with crash journal + external HA watchdog + flow reconciliation:
/// 1. Persist ActiveShotRecord (CS-308/309) & read pre-shot flow meter
/// 2. Pump ON (prime) -> Main line ON (lead) -> Zone valve ON
/// 3. Write external HA watchdog helper (CS-617)
/// 4. Hold for duration, monitoring kill switch / zone switch / manual override every 2s
/// 5. Reverse close: Zone valve OFF -> Main line OFF -> Pump OFF
/// 6. Clear watchdog helper & active shot record; reconcile metered flow (CS-318)
#[allow(clippy::too_many_arguments)]
pub async fn execute_shot(
    store: &Store,
    backend: &dyn HardwareBackend,
    room: &mut Room,
    zone: &mut Zone,
    kind: &str,
    reason: &str,
    size_pct: f64,
    duration_s: u64,
    commanded_l: f64,
    is_test: bool,
) -> Result<ShotEvent> {
    let Some(valve_entity) = zone.valve_entity.clone() else {
        bail!("No valve entity mapped for zone {}", zone.id);
    };

    let shot_id = Uuid::new_v4().to_string();
    let now = Utc::now();
    let active_rec = ActiveShotRecord {
        id: shot_id.clone(),
        room_id: room.id.clone(),
        zone_id: zone.id,
        pump_entity: room.hardware.pump_entity.clone(),
        main_line_entity: room.hardware.main_line_entity.clone(),
        valve_entity: valve_entity.clone(),
        started_at: now,
        expected_end_at: now + ChronoDuration::seconds(duration_s as i64),
        duration_s,
    };
    store.record_active_shot(&active_rec)?;

    // Read pre-shot flow totalizer (if mapped)
    let flow_before = read_flow_litres(backend, room.hardware.flow_meter_entity.as_deref()).await;

    let mut opened_pump = false;
    let mut opened_main = false;
    let mut opened_valve = false;
    let mut aborted_early = false;

    // 1. Pump ON
    if let Some(pump) = room.hardware.pump_entity.as_deref() {
        match backend.set_switch_with_readback(pump, true).await {
            Ok(true) => {
                opened_pump = true;
                if !backend.is_demo() && room.pump_prime_s > 0.0 {
                    tokio::time::sleep(Duration::from_secs_f64(room.pump_prime_s)).await;
                }
            }
            _ => {
                let _ = store.clear_active_shot(&shot_id);
                latch_fault(store, room, "CS-302", format!("Pump {pump} failed ON readback"))?;
                bail!("Pump readback failed");
            }
        }
    }

    // 2. Main line ON
    if let Some(main_line) = room.hardware.main_line_entity.as_deref() {
        match backend.set_switch_with_readback(main_line, true).await {
            Ok(true) => {
                opened_main = true;
                if !backend.is_demo() && room.main_line_lead_s > 0.0 {
                    tokio::time::sleep(Duration::from_secs_f64(room.main_line_lead_s)).await;
                }
            }
            _ => {
                safe_close(backend, room, &valve_entity, opened_valve, opened_main, opened_pump).await;
                let _ = store.clear_active_shot(&shot_id);
                latch_fault(
                    store,
                    room,
                    "CS-303",
                    format!("Main line {main_line} failed ON readback"),
                )?;
                bail!("Main line readback failed");
            }
        }
    }

    // 3. Zone valve ON
    match backend.set_switch_with_readback(&valve_entity, true).await {
        Ok(true) => {
            opened_valve = true;
            zone.live.valve_open = true;
            let _ = store.upsert_zone(zone);
            // Notify external HA dead-man watchdog blueprint (CS-617)
            if let Some(helper) = room.hardware.watchdog_helper_entity.as_deref() {
                let payload = serde_json::json!({
                    "room": room.id,
                    "zone": zone.id,
                    "valve": valve_entity,
                    "duration_s": duration_s
                })
                .to_string();
                let _ = backend.set_input_text(helper, &payload).await;
            }
        }
        _ => {
            safe_close(backend, room, &valve_entity, opened_valve, opened_main, opened_pump).await;
            let _ = store.clear_active_shot(&shot_id);
            latch_fault(
                store,
                room,
                "CS-304",
                format!("Valve {valve_entity} failed ON readback"),
            )?;
            bail!("Valve readback failed");
        }
    }

    // 4. Wait for shot duration (snappy in demo mode; live mid-shot kill/override check every 2s)
    if backend.is_demo() {
        tokio::time::sleep(Duration::from_millis(120)).await;
    } else {
        let mut remaining = duration_s;
        while remaining > 0 {
            let step = remaining.min(2);
            tokio::time::sleep(Duration::from_secs(step)).await;
            remaining -= step;
            if !is_test {
                if let Ok(Some(fresh_room)) = store.get_room(&room.id)
                    && !fresh_room.watering_enabled
                {
                    warn!(room = %room.id, zone = zone.id, "Shot aborted mid-run: kill switch OFF");
                    aborted_early = true;
                    break;
                }
                if let Ok(Some(fresh_zone)) = store.get_zone(&room.id, zone.id)
                    && (!fresh_zone.enabled || fresh_zone.manual_override)
                {
                    warn!(room = %room.id, zone = zone.id, "Shot aborted mid-run: zone disabled or held");
                    aborted_early = true;
                    break;
                }
            }
        }
    }

    // 5. Reverse close with readback
    let close_ok =
        safe_close(backend, room, &valve_entity, opened_valve, opened_main, opened_pump).await;
    zone.live.valve_open = false;
    if let Some(helper) = room.hardware.watchdog_helper_entity.as_deref() {
        let _ = backend.set_input_text(helper, "").await;
    }
    store.clear_active_shot(&shot_id)?;

    if !close_ok {
        latch_fault(
            store,
            room,
            "CS-301",
            format!("Hardware failed OFF readback closing zone {}", zone.id),
        )?;
    }

    if aborted_early {
        let _ = store.raise_alert(
            "CS-305",
            AlertSeverity::Info,
            Some(room.id.clone()),
            Some(zone.id),
            "Early shot stop",
            format!("Zone {} shot stopped early due to switch/hold change", zone.id),
        );
    }

    // 6. Flow reconciliation & physics/state update
    let vwc_before = zone.live.vwc;
    let (metered_l, flow_verdict) = if backend.is_demo() {
        let met = commanded_l * 0.99;
        let rec = reconcile_flow(commanded_l, Some(met));
        if let Some(cur) = zone.live.vwc {
            let gain = (size_pct * 0.85).min(6.5);
            let next_vwc = (cur + gain).min(zone.params.field_capacity + 1.0);
            let rounded = (next_vwc * 10.0).round() / 10.0;
            zone.live.vwc = Some(rounded);
            if rounded > zone.live.peak_vwc {
                zone.live.peak_vwc = rounded;
            }
            if zone.live.phase == crop_steering_engine::Phase::P1 {
                zone.live.p1_wetup_readings.push(rounded);
                if zone.live.p1_wetup_readings.len() > 24 {
                    zone.live.p1_wetup_readings.remove(0);
                }
            }
        }
        if let (Some(ec), Some(feed_ec)) = (zone.live.ec, room.env.feed_ec) {
            let diluted = ec - (ec - feed_ec) * (size_pct / 100.0) * 1.4;
            let rounded = (diluted * 100.0).round() / 100.0;
            zone.live.ec = Some(rounded);
            zone.live.ec_settled = Some(rounded);
        }
        if let Some(tl) = room.env.tank_litres {
            let next_tl = (tl - commanded_l).max(0.0);
            room.env.tank_litres = Some((next_tl * 10.0).round() / 10.0);
            room.env.tank_level_pct =
                Some(((next_tl / room.env.tank_capacity_l) * 100.0 * 10.0).round() / 10.0);
        }
        (Some(met), rec.verdict)
    } else {
        let flow_after =
            read_flow_litres(backend, room.hardware.flow_meter_entity.as_deref()).await;
        let metered = match (flow_before, flow_after) {
            (Some(a), Some(b)) if b >= a => Some(b - a),
            _ => None,
        };
        let rec = reconcile_flow(commanded_l, metered);
        if rec.verdict == FlowVerdict::Low {
            let _ = store.raise_alert(
                "CS-318",
                AlertSeverity::Warning,
                Some(room.id.clone()),
                Some(zone.id),
                "Less water than expected",
                format!(
                    "Zone {} metered {:.2}L vs {:.2}L commanded ({:.0}%)",
                    zone.id,
                    metered.unwrap_or(0.0),
                    commanded_l,
                    rec.ratio.unwrap_or(0.0) * 100.0
                ),
            );
        }
        (metered, rec.verdict)
    };

    zone.live.daily_vol_l = ((zone.live.daily_vol_l + commanded_l) * 100.0).round() / 100.0;
    zone.live.shot_count_today += 1;
    if kind == "p1ramp" || kind == "p1extra" {
        zone.live.p1_shot_count += 1;
        zone.live.p1_settled_before_shot = vwc_before;
        if kind == "p1extra" {
            zone.live.p1_extra_shots += 1;
        }
    }
    if kind == "flushhighec" || kind == "p2rescue" || kind == "p2dilute" {
        if zone.params.ec_flush_target > 0.0 {
            zone.live.ec_flushing = true;
        }
    }
    zone.live.minutes_since_shot = 0.0;
    zone.live.last_shot_at = Some(Utc::now());

    let status = if aborted_early {
        "aborted"
    } else if is_test {
        "test"
    } else {
        "completed"
    };

    let mut ev = Store::new_shot_event(
        &room.id,
        zone,
        kind,
        status,
        reason,
        size_pct,
        duration_s,
        commanded_l,
        metered_l,
        flow_verdict,
    );
    ev.vwc_before = vwc_before;
    ev.vwc_after = zone.live.vwc;

    store.record_shot(&ev)?;
    store.upsert_zone(zone)?;
    store.upsert_room(room)?;

    info!(
        room = %room.id,
        zone = zone.id,
        kind,
        duration_s,
        commanded_l,
        "Shot completed"
    );

    Ok(ev)
}

async fn read_flow_litres(backend: &dyn HardwareBackend, entity: Option<&str>) -> Option<f64> {
    let ent = entity?;
    let st = backend.read_entity(ent).await.ok()??;
    let raw = st.as_f64()?;
    to_litres(raw, st.unit_of_measurement.as_deref())
}

async fn safe_close(
    backend: &dyn HardwareBackend,
    room: &Room,
    valve_entity: &str,
    opened_valve: bool,
    opened_main: bool,
    opened_pump: bool,
) -> bool {
    let mut all_ok = true;
    if opened_valve
        && !matches!(
            backend.set_switch_with_readback(valve_entity, false).await,
            Ok(true)
        )
    {
        error!(entity = valve_entity, "Failed OFF readback on zone valve");
        all_ok = false;
    }
    if opened_main
        && let Some(main_line) = room.hardware.main_line_entity.as_deref()
        && !matches!(
            backend.set_switch_with_readback(main_line, false).await,
            Ok(true)
        )
    {
        error!(entity = main_line, "Failed OFF readback on main line");
        all_ok = false;
    }
    if opened_pump
        && let Some(pump) = room.hardware.pump_entity.as_deref()
        && !matches!(
            backend.set_switch_with_readback(pump, false).await,
            Ok(true)
        )
    {
        error!(entity = pump, "Failed OFF readback on pump");
        all_ok = false;
    }
    all_ok
}

fn latch_fault(store: &Store, room: &mut Room, code: &str, msg: String) -> Result<()> {
    room.hardware_fault_latch = Some(msg.clone());
    room.watering_enabled = false;
    store.upsert_room(room)?;
    let _ = store.raise_alert(
        code,
        AlertSeverity::Critical,
        Some(room.id.clone()),
        None,
        "Hardware fault latch triggered",
        msg,
    )?;
    Ok(())
}

/// Immediately switch off every pump power relay, zone/table valve, flush valve,
/// main line, recirculation, manifold intake, fill, and waste solenoid in a room and disable watering.
pub async fn stop_all_room(
    store: &Store,
    backend: &dyn HardwareBackend,
    room_id: &str,
) -> Result<Room> {
    let mut room = store
        .get_room(room_id)?
        .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
    room.watering_enabled = false;
    room.dosing_hold = false;

    // 1. Cut pump power first so no line stays pressurized
    if let Some(pump) = room.hardware.pump_entity.as_deref() {
        let _ = backend.set_switch_with_readback(pump, false).await;
    }
    if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
        let _ = backend.set_switch_with_readback(pwr, false).await;
    }

    // 2. Close every table solenoid and table flush solenoid
    let mut zones = store.list_zones(room_id)?;
    for z in &mut zones {
        if let Some(v) = z.valve_entity.as_deref() {
            let _ = backend.set_switch_with_readback(v, false).await;
        }
        if let Some(fv) = z.flush_valve_entity.as_deref() {
            let _ = backend.set_switch_with_readback(fv, false).await;
        }
        z.live.valve_open = false;
        store.upsert_zone(z)?;
    }

    // 3. Close mainline, flush, recirc, manifold intake, RO fill, and waste solenoids
    for ent in [
        room.hardware.main_line_entity.as_deref(),
        room.hardware.flush_valve_entity.as_deref(),
        room.hardware.recirc_valve_entity.as_deref(),
        room.hardware.manifold_intake_entity.as_deref(),
        room.hardware.fill_valve_entity.as_deref(),
        room.hardware.waste_valve_entity.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let _ = backend.set_switch_with_readback(ent, false).await;
    }

    // 4. Stop any active dosing pump primes & kill dosing pump power relays
    if let Ok(mut pumps) = store.list_dosing_pumps(room_id) {
        for p in &mut pumps {
            if let Some(pe) = p.power_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pe, false).await;
            }
            if p.prime_active {
                p.prime_active = false;
                let _ = store.upsert_dosing_pump(p);
            }
        }
    }

    // 5. Reset live manifold state flags
    room.manifold_state.pump_power_on = false;
    room.manifold_state.pump_master_on = false;
    room.manifold_state.pump_watts = 0.0;
    room.manifold_state.recirc_valve_on = false;
    room.manifold_state.manifold_intake_on = false;
    room.manifold_state.main_line_on = false;
    room.manifold_state.fill_valve_on = false;
    room.manifold_state.waste_valve_on = false;
    room.manifold_state.flush_valve_on = false;
    room.manifold_state.zone_valves_on.clear();
    room.manifold_state.zone_flush_valves_on.clear();
    room.manifold_state.active_sequence = None;

    if let Some(helper) = room.hardware.watchdog_helper_entity.as_deref() {
        let _ = backend.set_input_text(helper, "").await;
    }
    store.upsert_room(&room)?;
    info!(
        room = %room_id,
        "STOP ALL executed: pump power, master pump, all table/flush/mainline/recirc/fill/waste solenoids switched OFF"
    );
    Ok(room)
}
