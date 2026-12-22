//! Everything that must be true before a valve opens. Unknown is never true.
use crate::gate::OtherController;
use crate::plumbing::Around;
use crate::sensing::{in_grace, mapped};
use crate::{Io, actuator, manifold, sensing, state};
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::{MIN_SHOT_S, raw_seconds, shot_seconds, usable_lights, valid_cap};
use crop_steering_ha::HardwareBackend;
use crop_steering_ha::clock::{Clock, SystemClock};
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, Room, Zone};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// After this many shots in a row that could not start, a zone is tried at most this often.
pub const BACKOFF_AFTER: u32 = 3;
pub const BACKOFF_MIN: i64 = 30;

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

impl GateReport {
    fn new() -> Self {
        Self {
            allowed: true,
            blocked_by: None,
            code: None,
            checks: Vec::new(),
        }
    }

    fn check(&mut self, key: &'static str, hold: Option<(Option<&'static str>, String)>) {
        let (code, message) = match hold {
            None => (None, None),
            Some((code, message)) => (code, Some(message)),
        };
        if self.allowed && message.is_some() {
            self.allowed = false;
            self.blocked_by.clone_from(&message);
            self.code = code;
        }
        self.checks.push(GateCheck {
            key,
            passed: message.is_none(),
            code,
            message,
        });
    }
}

pub fn is_rescue(kind: &str) -> bool {
    matches!(kind, "p3_emergency" | "watchdog")
}

pub(crate) fn is_switchable(entity: &str) -> bool {
    ["switch.", "input_boolean.", "valve."]
        .iter()
        .any(|d| entity.starts_with(d) && entity.len() > d.len())
}

/// The devices a shot of this zone opens, in the order it opens them.
pub fn shot_entities(room: &Room, zone: &Zone) -> Vec<String> {
    [
        &room.hardware.pump_entity,
        &room.hardware.main_line_entity,
        &zone.valve_entity,
    ]
    .into_iter()
    .filter(|e| mapped(e))
    .flatten()
    .cloned()
    .collect()
}

/// Every pump, main line and valve the shots of a room use.
pub fn feed_path(store: &Store, room: &Room) -> Result<HashSet<String>> {
    let zones = store.list_zones(&room.id)?;
    let mut out: HashSet<String> = zones.iter().flat_map(|z| shot_entities(room, z)).collect();
    out.extend(
        [&room.hardware.pump_entity, &room.hardware.main_line_entity]
            .into_iter()
            .filter(|e| mapped(e))
            .flatten()
            .cloned(),
    );
    Ok(out)
}

/// The rooms, this one first, whose shots use any of the same devices.
pub fn rooms_sharing(store: &Store, room: &Room) -> Result<Vec<Room>> {
    let mut out = vec![room.clone()];
    let others: Vec<Room> = store
        .list_rooms()?
        .into_iter()
        .filter(|r| r.id != room.id)
        .collect();
    if !others.is_empty() {
        let own = feed_path(store, room)?;
        for other in others {
            if !feed_path(store, &other)?.is_disjoint(&own) {
                out.push(other);
            }
        }
    }
    Ok(out)
}

/// The ordered chain as the API shows it. The first check that fails holds the shot.
pub async fn evaluate_guards(
    room: &Room,
    zone: &Zone,
    backend: &dyn HardwareBackend,
    is_test_shot: bool,
) -> GateReport {
    let kind = if is_test_shot { "test_shot" } else { "" };
    evaluate(room, zone, backend, SystemClock.now(), kind).await
}

/// The guards that need only the room, its zone and the hardware. A test shot passes every one of
/// them, the kill switch included: it opens the same valves as any other shot.
pub async fn evaluate(
    room: &Room,
    zone: &Zone,
    backend: &dyn HardwareBackend,
    now: DateTime<Utc>,
    kind: &str,
) -> GateReport {
    let mut r = GateReport::new();
    let hw = &room.hardware;
    let demo = backend.is_demo();

    r.check(
        "room_active",
        (!room.active).then(|| (None, "Room is off (nothing growing)".into())),
    );
    r.check(
        "dosing_hold",
        room.dosing_hold
            .then(|| (None, "Batch tank dosing in progress".into())),
    );
    let st = &room.manifold_state;
    let blind = mapped(&hw.leak_sensor_entity) && st.leak_sensor_unreadable && !demo;
    r.check(
        "leak",
        if st.leak_detected {
            Some((
                Some(manifold::LEAK_CODE),
                "A sump water leak was detected (CS-321)".into(),
            ))
        } else {
            blind.then(|| {
                (
                    None,
                    "The leak sensor cannot be read, so a leak cannot be ruled out".into(),
                )
            })
        },
    );
    r.check(
        "hardware_fault_latch",
        room.hardware_fault_latch
            .as_ref()
            .map(|f| (Some("CS-301"), format!("Hardware fault latch active: {f}"))),
    );
    r.check(
        "max_run_latch",
        (room.options.max_run_latch && zone.live.max_run_latched_at.is_some()).then(|| {
            (
                Some("CS-312"),
                "3 shots in a row were cut to the longest allowed shot: dismiss CS-312 to water again"
                    .into(),
            )
        }),
    );
    r.check(
        "valve_mapped",
        (!mapped(&zone.valve_entity))
            .then(|| (Some("CS-202"), "No valve is mapped for this zone".into())),
    );
    let entities = shot_entities(room, zone);
    let twice = entities
        .iter()
        .enumerate()
        .find(|(i, e)| entities[..*i].contains(e));
    r.check(
        "plumbing",
        twice.map(|(_, e)| {
            (
                Some("CS-202"),
                format!("{e} is mapped as two different devices"),
            )
        }),
    );
    r.check(
        "switchable",
        entities
            .iter()
            .find(|e| !is_switchable(e))
            .map(|e| (Some("CS-313"), format!("{e} is not a switch or valve"))),
    );
    r.check(
        "kill_switch",
        (!room.watering_enabled)
            .then(|| (None, "Watering disabled (room kill switch is off)".into())),
    );
    r.check(
        "zone_enabled",
        (!zone.enabled).then(|| (None, format!("Zone {} is disabled", zone.id))),
    );
    r.check(
        "manual_override",
        zone.manual_override
            .then(|| (None, format!("Zone {} manual override is active", zone.id))),
    );

    let mut hold = None;
    for entity in hw
        .external_hold_entities
        .iter()
        .filter(|e| !e.trim().is_empty())
    {
        hold = match backend.read_entity(entity).await {
            Ok(None) => Some((
                Some("CS-210"),
                format!("External hold {entity} does not exist"),
            )),
            Err(_) => Some((None, format!("External hold {entity} cannot be read"))),
            Ok(Some(s)) => match s.is_on() {
                Some(true) => Some((None, format!("External hold active ({entity})"))),
                None => Some((
                    None,
                    format!("External hold {entity} reads neither on nor off"),
                )),
                Some(false) => None,
            },
        };
        if hold.is_some() {
            break;
        }
    }
    r.check("external_holds", hold);

    let mut waste = None;
    if mapped(&hw.waste_valve_entity) {
        waste = match sensing::read(backend, &hw.waste_valve_entity)
            .await
            .and_then(|s| s.is_on())
        {
            Some(false) => None,
            Some(true) => Some((Some("CS-316"), "Tank waste valve is open (CS-316)".into())),
            None => Some((
                Some("CS-316"),
                "Tank waste valve cannot be read, so it may be open (CS-316)".into(),
            )),
        };
    }
    r.check("waste_valve", waste);

    let settings = if let Err(why) = room.tz() {
        Some((Some("CS-405"), format!("Room time zone: {why}")))
    } else if usable_lights(room.lights_on_hour, room.lights_off_hour).is_none() {
        Some((
            Some("CS-402"),
            "Lights-on and lights-off hours are not usable".into(),
        ))
    } else {
        None
    };
    r.check("settings", settings);

    let tank_mapped = mapped(&hw.tank_level_entity) || mapped(&hw.ultrasonic_tank_entity);
    let tank = match room.env.tank_level_pct {
        None if tank_mapped => Some((
            Some("CS-902"),
            "Tank level cannot be read, so the pump could run dry".into(),
        )),
        Some(pct) if pct <= room.tank_min_pct || (tank_mapped && room.runtime.tank_low) => Some((
            Some("CS-901"),
            format!(
                "Feed tank at {pct:.0}%, at or below its {:.0}% minimum",
                room.tank_min_pct
            ),
        )),
        _ => None,
    };
    r.check("tank_level", tank);

    r.check(
        "feed_ec",
        feed_hold(
            Feed {
                name: "EC",
                mapped: mapped(&hw.feed_ec_entity),
                value: room.env.feed_ec,
                lo: room.feed_ec_min,
                hi: room.feed_ec_max,
                good_at: room.runtime.feed_ec_good_at,
            },
            room,
            kind,
            demo,
            now,
        ),
    );
    r.check(
        "feed_ph",
        feed_hold(
            Feed {
                name: "pH",
                mapped: mapped(&hw.feed_ph_entity),
                value: room.env.feed_ph,
                lo: room.feed_ph_min,
                hi: room.feed_ph_max,
                good_at: room.runtime.feed_ph_good_at,
            },
            room,
            kind,
            demo,
            now,
        ),
    );

    r.check(
        "max_shot_cap",
        valid_cap(Some(room.max_shot_duration_s))
            .is_none()
            .then(|| {
                (
                    Some("CS-203"),
                    "Room max_shot_duration_s is not valid (under 5 s)".into(),
                )
            }),
    );
    r.check(
        "shot_sizing",
        raw_seconds(1.0, zone.total_substrate_l(), zone.flow_lps())
            .is_none()
            .then(|| {
                (
                    Some("CS-204"),
                    "Shot size cannot be calculated: check plants, substrate litres, drippers and flow"
                        .into(),
                )
            }),
    );

    // Last: a switch that is offline takes a command without switching, and cannot be read back.
    let mut offline = Vec::new();
    if !demo {
        for e in &entities {
            let on = sensing::read(backend, &Some(e.clone()))
                .await
                .and_then(|s| s.is_on());
            if on.is_none() {
                offline.push(e.as_str());
            }
        }
    }
    r.check(
        "online",
        (!offline.is_empty()).then(|| {
            (
                None,
                format!("{} offline (reads neither on nor off)", offline.join(", ")),
            )
        }),
    );
    r
}

struct Feed {
    name: &'static str,
    mapped: bool,
    value: Option<f64>,
    lo: f64,
    hi: f64,
    good_at: Option<DateTime<Utc>>,
}

/// The source-water gate for one probe. A probe that stopped answering is bridged only for the
/// grace after its last reading INSIDE the band.
fn feed_hold(
    f: Feed,
    room: &Room,
    kind: &str,
    demo: bool,
    now: DateTime<Utc>,
) -> Option<(Option<&'static str>, String)> {
    if !(f.mapped || demo) || (f.lo <= 0.0 && f.hi <= 0.0) {
        return None;
    }
    match f.value {
        Some(v) if (f.lo > 0.0 && v < f.lo) || (f.hi > 0.0 && v > f.hi) => Some((
            Some("CS-808"),
            format!(
                "Feed {} {v:.2} outside band [{:.1}, {:.1}]",
                f.name, f.lo, f.hi
            ),
        )),
        Some(_) => None,
        None if demo => None,
        None if in_grace(f.good_at, room.options.feed_grace_min, now) => None,
        None if is_rescue(kind) && room.options.rescue_ignores_dead_feed => None,
        None => Some((
            Some("CS-808"),
            format!(
                "Feed {} cannot be read, and its last good reading is over {:.0} min old",
                f.name, room.options.feed_grace_min
            ),
        )),
    }
}

/// `evaluate`, and what only the store and the other controller can tell. Asked once a pass, and
/// again right before each shot.
pub(crate) async fn before_shot(
    io: Io<'_>,
    room: &Room,
    zone: &Zone,
    kind: &str,
    around: &Around,
) -> Result<GateReport> {
    let now = io.clock.now();
    let mut r = evaluate(room, zone, io.backend, now, kind).await;
    if io.backend.is_demo() {
        return Ok(r);
    }
    if room.control_mode == ControlMode::Live {
        r.check(
            "other_controller",
            match around.other {
                OtherController::Off => None,
                OtherController::On => Some((
                    Some("CS-609"),
                    "The other controller of this room is on".into(),
                )),
                OtherController::Unreadable => Some((
                    Some("CS-609"),
                    "The other controller's switch cannot be read".into(),
                )),
            },
        );
    }
    r.check(
        "shared_other_controller",
        (around.others.clone()).map(|why| (Some("CS-609"), why)),
    );
    let sharing = || around.sharing.iter().filter(|o| o.id != room.id);
    let latched = sharing().find(|o| o.hardware_fault_latch.is_some());
    r.check(
        "shared_plumbing_fault",
        latched.map(|o| {
            (
                Some("CS-301"),
                format!("{} shares this plumbing and has a hardware fault", o.name),
            )
        }),
    );
    let dosing = sharing().find(|o| o.dosing_hold);
    r.check(
        "shared_dosing_hold",
        dosing.map(|o| (None, format!("{} is dosing on this plumbing", o.name))),
    );
    // One this process is running is no riddle: its turn keeps this shot waiting.
    let mut unsettled = io.store.list_active_shots()?;
    unsettled.retain(|s| !actuator::is_running(&s.id));
    let inflight = !unsettled.is_empty() && {
        let path = feed_path(io.store, room)?;
        unsettled.into_iter().any(|s| {
            s.room_id == room.id
                || path.contains(&s.valve_entity)
                || [&s.pump_entity, &s.main_line_entity]
                    .into_iter()
                    .flatten()
                    .any(|e| path.contains(e))
        })
    };
    r.check(
        "inflight",
        inflight.then(|| {
            (
                None,
                "An interrupted shot's hardware is not accounted for yet".into(),
            )
        }),
    );
    r.check(
        "plumbing_in_use",
        (around.in_use.clone()).map(|why| (None, why)),
    );
    if kind != "test_shot" && zone.live.start_failures >= BACKOFF_AFTER {
        let retry = zone
            .live
            .start_failed_at
            .map(|t| t + Duration::minutes(BACKOFF_MIN))
            .filter(|t| now < *t);
        r.check(
            "switch_backoff",
            retry.map(|t| {
                (
                    None,
                    format!(
                        "Its pump, main line or valve did not switch on {} shots in a row; next try {}",
                        zone.live.start_failures,
                        t.format("%H:%M UTC")
                    ),
                )
            }),
        );
    }
    Ok(r)
}

/// A shot as it would run: whole seconds, inside the room's longest shot and the day's budget.
#[derive(Debug, Clone, PartialEq)]
pub struct Sized {
    pub duration_s: u64,
    pub litres: f64,
    pub size_pct: f64,
    /// Cut to the room's longest shot (CS-306).
    pub cut: bool,
}

/// Why no shot can be made of a decision: the code and the words.
pub type Unsized = (&'static str, String);

pub fn size_shot(
    room: &Room,
    zone: &Zone,
    size_pct: f64,
    asked_s: Option<f64>,
    cap_exempt: bool,
) -> std::result::Result<Sized, Unsized> {
    let (substrate, flow) = (zone.total_substrate_l(), zone.flow_lps());
    let raw = match asked_s {
        Some(s) => raw_seconds(1.0, substrate, flow).map(|_| s),
        None => raw_seconds(size_pct, substrate, flow),
    }
    .filter(|s| s.is_finite() && *s > 0.0)
    .ok_or(("CS-204", "shot size cannot be calculated".to_string()))?;
    let cap = valid_cap(Some(room.max_shot_duration_s))
        .ok_or(("CS-203", "maximum shot length not valid".to_string()))?;
    let mut duration_s = shot_seconds(raw, cap);
    let mut size = asked_s.map_or(size_pct, |s| s * flow / substrate * 100.0);
    if !cap_exempt {
        let left = zone.params.max_daily_volume - zone.live.daily_vol_l;
        let allowed = if left > 0.0 { (left / flow) as u64 } else { 0 };
        if allowed < MIN_SHOT_S {
            return Err((
                "CS-205",
                format!("BLOCK daily-cap ({:.2} L left)", left.max(0.0)),
            ));
        }
        if duration_s > allowed {
            duration_s = allowed;
        }
    }
    let litres = duration_s as f64 * flow;
    if (duration_s as f64 - raw).abs() >= 1.0 {
        // Cut, or made up to the shortest shot: the size is what it gives, and the gain is learned from it.
        size = litres / substrate * 100.0;
    }
    Ok(Sized {
        duration_s,
        litres,
        size_pct: size,
        cut: raw > cap,
    })
}

/// Less of the day's budget is left than the shortest shot.
pub fn budget_spent(zone: &Zone, max_daily: f64) -> bool {
    let flow = zone.flow_lps();
    flow > 0.0 && max_daily - zone.live.daily_vol_l < MIN_SHOT_S as f64 * flow
}

pub(crate) fn never_watered(minutes: f64) -> bool {
    minutes >= state::NEVER_MIN / 10.0
}
