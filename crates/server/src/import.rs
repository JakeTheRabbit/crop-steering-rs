//! Builds a room from what the Python system shows in Home Assistant. Read only on that side; the
//! room it makes is in shadow with watering off.
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use crop_steering_controller::ZoneToday;
use crop_steering_controller::mapping::still_open;
use crop_steering_engine::{
    P2Mode, SteeringMode, SubstrateProfile, TwoPointCalibration, ZoneParams, compute_photoperiod,
    grow_day_lights_on, validate_params,
};
use crop_steering_ha::client::{alert_service, valid_entity_id};
use crop_steering_store::Store;
use crop_steering_store::models::{
    AiPowers, ClimateControlConfig, ControlMode, HardwareMapping, IrrigationMode, Room,
    RoomOptions, RoomType, Zone, ZoneLiveState, ZoneProbeMapping,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The reservoir minimum the Python controller holds shots at (tank_level.LOW_HOLD_PCT).
const TANK_MIN_PCT: f64 = 8.0;
/// Its longest shot when the room has no such setting (DEFAULT_MAX_SHOT_S).
const MAX_SHOT_S: f64 = 900.0;
/// It keeps the minimum daily water this far over field capacity (MIN_FLOOR_FC_MARGIN).
const DROWN_MARGIN: f64 = 5.0;

/// A room with nothing mapped, in shadow with watering off.
pub fn blank_room(id: &str, name: &str) -> Room {
    let now = Utc::now();
    Room {
        id: id.into(),
        name: name.into(),
        room_type: RoomType::Flower,
        active: true,
        watering_enabled: false,
        hardware_fault_latch: None,
        dosing_hold: false,
        substrate: SubstrateProfile::Generic,
        steering_mode: SteeringMode::Vegetative,
        grow_stage: "Veg".into(),
        grow_day: 1,
        grow_total_days: 63,
        lights_on_hour: 6.0,
        lights_off_hour: 18.0,
        tz_offset_minutes: 0,
        last_reset_grow_day: None,
        prev_lights_on: None,
        max_shot_duration_s: 300.0,
        pump_prime_s: 2.0,
        main_line_lead_s: 1.0,
        feed_ph_min: 5.5,
        feed_ph_max: 6.5,
        feed_ec_min: 0.0,
        feed_ec_max: 0.0,
        tank_min_pct: TANK_MIN_PCT,
        max_concurrent_zones: 1,
        max_flow_lph: None,
        setpoint_max_step_per_day: 1.0,
        notify_targets: vec![],
        feed_ph_cal: None,
        feed_ec_cal: None,
        ai_powers: AiPowers::default(),
        ai_paused_until: None,
        climate: ClimateControlConfig::default(),
        manifold: Default::default(),
        manifold_state: Default::default(),
        hardware: HardwareMapping::default(),
        env: Default::default(),
        last_heartbeat: now,
        timezone: String::new(),
        control_mode: ControlMode::Shadow,
        options: RoomOptions::default(),
        runoff: Default::default(),
        runtime: Default::default(),
        loaded: Default::default(),
    }
}

/// A zone with no valve and no probe: nothing in it can run until both are mapped.
pub fn blank_zone(room_id: &str, id: u32, name: &str, params: ZoneParams) -> Zone {
    Zone {
        id,
        room_id: room_id.into(),
        name: name.into(),
        enabled: true,
        manual_override: false,
        irrigation_mode: IrrigationMode::Steering,
        plant_count: 8,
        substrate_l_per_plant: 4.0,
        drippers_per_plant: 2,
        dripper_flow_lph: 1.2,
        valve_entity: None,
        flush_valve_entity: None,
        probes: vec![],
        params,
        live: ZoneLiveState::default(),
        loaded: Default::default(),
    }
}

/// What an import would write, and everything it could not take over.
#[derive(Debug)]
pub struct Plan {
    pub room: Room,
    pub zones: Vec<Zone>,
    /// Present in Home Assistant but unreadable now: import again when it reads.
    pub unreadable: BTreeSet<String>,
    /// Not there to import, or contradictory. Nothing stands in for it: the room is not saved without
    /// a person's word, and then only switched off.
    pub missing: Vec<String>,
    /// In use there and not done here, so the room would be watered in another way. It is saved, and a
    /// person accepts each before it goes live.
    pub unported: Vec<String>,
    /// Differences and settings a person should check.
    pub notes: Vec<String>,
    /// What each mapped entity is called and reads now, for the printout.
    seen: BTreeMap<String, String>,
    lights_known: bool,
}

enum Read {
    Missing,
    Unreadable,
    Value(f64),
}

struct Source<'a> {
    states: HashMap<&'a str, &'a Value>,
    prefix: String,
    unreadable: RefCell<BTreeSet<String>>,
    fallbacks: RefCell<BTreeMap<String, f64>>,
    plan: HashMap<u32, &'a serde_json::Map<String, Value>>,
}

fn unusable(state: &str) -> bool {
    matches!(state, "" | "unknown" | "unavailable")
}

impl<'a> Source<'a> {
    fn new(states: &'a [Value], desc: &Value) -> Self {
        Self {
            states: states
                .iter()
                .filter_map(|row| Some((row.get("entity_id")?.as_str()?, row)))
                .collect(),
            prefix: text(desc, "prefix").unwrap_or_default(),
            unreadable: RefCell::default(),
            fallbacks: RefCell::default(),
            plan: HashMap::new(),
        }
    }

    fn state(&self, id: &str) -> Option<&'a str> {
        self.states.get(id)?.get("state")?.as_str()
    }

    fn attributes(&self, id: &str) -> &'a Value {
        self.states
            .get(id)
            .and_then(|row| row.get("attributes"))
            .unwrap_or(&Value::Null)
    }

    fn id(&self, domain: &str, key: &str) -> String {
        format!("{domain}.crop_steering_{}{key}", self.prefix)
    }

    fn number(&self, key: &str) -> Read {
        let id = self.id("number", key);
        match self.state(&id) {
            None => Read::Missing,
            Some(s) => match s.trim().parse::<f64>().ok().filter(|v| v.is_finite()) {
                Some(v) => Read::Value(v),
                None => {
                    self.unreadable.borrow_mut().insert(id);
                    Read::Unreadable
                }
            },
        }
    }

    fn room(&self, key: &str) -> Option<f64> {
        match self.number(key) {
            Read::Value(v) => Some(v),
            _ => None,
        }
    }

    fn room_or(&self, key: &str, fallback: f64) -> f64 {
        self.room(key).unwrap_or_else(|| {
            self.fallbacks.borrow_mut().insert(key.into(), fallback);
            fallback
        })
    }

    /// The zone's value as the Python controller reads it: today's plan, the zone's number, the
    /// room's number.
    fn zone(&self, zone: u32, key: &str) -> Option<f64> {
        let planned = self.plan.get(&zone).and_then(|p| {
            let short = if key.ends_with("_dryback_target") {
                "dryback_target".to_string()
            } else if key.starts_with("ec_target_") {
                format!("ec_target_{}", key.rsplit('_').next().unwrap_or(""))
            } else {
                key.to_string()
            };
            p.get(&short).and_then(Value::as_f64)
        });
        planned.or_else(|| match self.number(&format!("zone_{zone}_{key}")) {
            Read::Value(v) => Some(v),
            Read::Unreadable => None,
            Read::Missing => self.room(key),
        })
    }

    fn zone_or(&self, zone: u32, key: &str, fallback: f64) -> f64 {
        self.zone(zone, key).unwrap_or_else(|| {
            self.fallbacks
                .borrow_mut()
                .insert(format!("zone {zone} {key}"), fallback);
            fallback
        })
    }

    /// An optional setting an older integration does not have; its value then is the rule as it was.
    fn zone_opt(&self, zone: u32, key: &str, neutral: f64) -> f64 {
        self.zone(zone, key).unwrap_or(neutral)
    }

    fn on(&self, id: &str, absent: bool) -> bool {
        match self.state(id) {
            None => absent,
            Some(s) if unusable(s) => {
                self.unreadable.borrow_mut().insert(id.into());
                absent
            }
            Some(s) => s == "on",
        }
    }

    fn choice(&self, key: &str) -> Option<&'a str> {
        self.state(&self.id("select", key)).filter(|s| !unusable(s))
    }
}

pub(crate) fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

pub(crate) fn entity(v: &Value, key: &str) -> Option<String> {
    text(v, key).filter(|id| valid_entity_id(id))
}

/// A per-room add-on option: one entity for every room, or `room=entity` pairs.
fn room_option(value: Option<&Value>, slug: &str) -> Option<String> {
    let text = value?.as_str()?;
    let mut any = None;
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('=') {
            Some((room, id)) if room.trim() == slug => return Some(id.trim().into()),
            Some(_) => {}
            None => any = Some(part.to_string()),
        }
    }
    any
}

fn mode(s: Option<&str>) -> SteeringMode {
    match s {
        Some(s) if s.to_ascii_lowercase().starts_with("veg") => SteeringMode::Vegetative,
        _ => SteeringMode::Generative,
    }
}

/// Every room the Python integration publishes: (slug, name, descriptor).
pub(crate) fn descriptors(states: &[Value]) -> Vec<(String, String, &Value)> {
    let mut found: Vec<_> = states
        .iter()
        .filter(|row| {
            row.get("entity_id")
                .and_then(Value::as_str)
                .is_some_and(|id| {
                    id.starts_with("sensor.crop_steering_") && id.ends_with("engine_config")
                })
        })
        .filter_map(|row| row.get("attributes"))
        .map(|a| {
            let slug = text(a, "slug").unwrap_or_else(|| "default".into());
            let name = text(a, "room_name").unwrap_or_else(|| slug.clone());
            (slug, name, a)
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// What the Python system has in use for this room that changes its watering and is not done here.
fn unported(src: &Source, desc: &Value, feed_ec_probe: bool) -> Vec<String> {
    let mut out = Vec::new();
    if src.on(&src.id("switch", "auto_setpoints"), false) {
        out.push("automatic setpoints: there, each zone's targets follow its own readings from day to day. Here they stay as they were imported until a person changes them".into());
    }
    let recipe = src.attributes(&src.id("sensor", "dosing_config"));
    let number = |v: &Value| match v {
        Value::String(s) => s.trim().parse().ok(),
        v => v.as_f64(),
    };
    let declared = recipe
        .get("feed")
        .and_then(|f| f.get("ec"))
        .and_then(number)
        .filter(|v| (0.1..=10.0).contains(v));
    let kept = desc.get("legacy_feed_ec_fallback").and_then(number);
    if let (false, Some(ec)) = (feed_ec_probe, declared.or(kept)) {
        out.push(format!("the feed EC of the recipe ({ec} mS/cm): there, it stands in for the feed EC probe this room does not have. Here a feed that is not measured is not known, so no shot flushes salt and none waits for a high EC"));
    }
    out
}

/// The day the Python controller has run in a room so far, and what it does that is not done here.
#[derive(Debug, Default)]
pub struct PythonToday {
    pub zones: Vec<ZoneToday>,
    /// Zones whose day could not be read.
    pub unread: Vec<String>,
    pub unported: Vec<String>,
}

/// None: Home Assistant shows no Python room of this name.
pub fn python_today(
    states: &[Value],
    room: &Room,
    zones: &[Zone],
    now: DateTime<Utc>,
) -> Option<PythonToday> {
    let (_, _, desc) = (descriptors(states).into_iter()).find(|(slug, _, _)| *slug == room.id)?;
    let src = Source::new(states, desc);
    let mut out = PythonToday {
        unported: unported(&src, desc, room.hardware.feed_ec_entity.is_some()),
        ..Default::default()
    };
    let began = room.tz().ok().and_then(|tz| {
        let (on, off) = (room.lights_on_hour, room.lights_off_hour);
        let key = compute_photoperiod(now, tz, on, off, None, None, None).grow_day_key;
        grow_day_lights_on(key.parse().ok()?, tz, on)
    });
    let time = |s: &str| Some(DateTime::parse_from_rfc3339(s).ok()?.with_timezone(&Utc));
    for z in zones {
        // Written since the lights came on, or it is another day's.
        let row = |key: &str| {
            let row = src
                .states
                .get(src.id("sensor", &format!("zone_{}_{key}", z.id)).as_str())?;
            let at = ["last_reported", "last_updated"]
                .into_iter()
                .find_map(|k| time(row.get(k)?.as_str()?))?;
            (at >= began?).then_some(*row)
        };
        let state = |key: &str| row(key)?.get("state")?.as_str();
        let number = |key: &str| state(key)?.parse::<f64>().ok().filter(|v| *v >= 0.0);
        let day = || {
            Some(ZoneToday {
                zone_id: z.id,
                phase: serde_json::from_value(state("phase")?.into()).ok()?,
                litres: number("daily_water_app").filter(|v| v.is_finite())?,
                shots: number("irrigation_count_app").filter(|v| *v < 10_000.0)? as u32,
                peak_vwc: row("dryback_app")
                    .and_then(|r| r.get("attributes")?.get("peak_vwc")?.as_f64())
                    .filter(|v| (0.0..=100.0).contains(v)),
                last_shot_at: state("last_irrigation_app").and_then(time),
            })
        };
        match day() {
            Some(d) => out.zones.push(d),
            None => out.unread.push(z.name.clone()),
        }
    }
    Some(out)
}

/// `options`: the Python add-on's own options, which Home Assistant does not show.
pub fn plan(
    states: &[Value],
    time_zone: &str,
    wanted: Option<&str>,
    options: Option<&Value>,
) -> Result<Plan> {
    let rooms = descriptors(states);
    let names = || {
        rooms
            .iter()
            .map(|(slug, name, _)| format!("{slug} ({name})"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if rooms.is_empty() {
        bail!(
            "Home Assistant has no sensor.crop_steering_*engine_config: is the Crop Steering integration loaded?"
        );
    }
    let (slug, name, desc) = match wanted {
        Some(w) => rooms
            .iter()
            .find(|(slug, name, _)| slug == w || name.eq_ignore_ascii_case(w))
            .with_context(|| format!("no room {w:?}; there is: {}", names()))?,
        None if rooms.len() == 1 => &rooms[0],
        None => bail!("choose one room with --room: {}", names()),
    };
    let tz: chrono_tz::Tz = time_zone
        .parse()
        .map_err(|_| anyhow::anyhow!("Home Assistant's time zone {time_zone:?} is not known"))?;

    let mut missing = Vec::new();
    let mut notes = Vec::new();
    let mut src = Source::new(states, desc);

    let strategy = src.id("sensor", "strategy_plan");
    let attrs = src.attributes(&strategy);
    if attrs.get("enabled") == Some(&Value::Bool(true)) {
        for z in attrs
            .get("zones")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let id = z.get("zone_id").and_then(Value::as_u64);
            let active = z.get("status").and_then(Value::as_str) == Some("active");
            if let (Some(id), true, Some(p)) =
                (id, active, z.get("parameters").and_then(Value::as_object))
            {
                src.plan.insert(id as u32, p);
            }
        }
        notes.push("a grow plan runs in the Python system: today's plan targets were taken; the plan itself is not imported, so later stages must be set here".into());
    }

    // ---- The room ----
    let mut room = blank_room(slug, name);
    room.timezone = tz.name().into();
    room.active = desc.get("active").and_then(Value::as_bool).unwrap_or(true)
        && src.on(&src.id("switch", "room_active"), true);
    room.substrate = match text(desc, "substrate").as_deref() {
        Some("rockwool") => SubstrateProfile::Rockwool,
        Some("coco") => SubstrateProfile::Coco,
        Some("generic") | None => SubstrateProfile::Generic,
        Some(other) => {
            notes.push(format!("substrate {other:?} is not known here: generic is used, as the Python controller does"));
            SubstrateProfile::Generic
        }
    };
    let lights_known = match (src.room("lights_on_hour"), src.room("lights_off_hour")) {
        (Some(on), Some(off))
            if on != off && (0.0..24.0).contains(&on) && (0.0..24.0).contains(&off) =>
        {
            room.lights_on_hour = on;
            room.lights_off_hour = off;
            true
        }
        _ => {
            missing.push("the lights-on and lights-off hours".into());
            false
        }
    };
    room.max_shot_duration_s = match (
        src.number("max_shot_duration"),
        src.number("maximum_shot_duration"),
    ) {
        (Read::Value(v), _) | (Read::Missing, Read::Value(v)) if v >= 5.0 => v,
        (Read::Missing, Read::Missing) => {
            src.fallbacks
                .borrow_mut()
                .insert("max_shot_duration".into(), MAX_SHOT_S);
            MAX_SHOT_S
        }
        _ => {
            missing.push("a valid longest shot (max_shot_duration)".into());
            room.max_shot_duration_s
        }
    };
    room.pump_prime_s = src.room_or("pump_prime_time", 2.0);
    room.main_line_lead_s = src.room_or("main_line_lead_time", 1.0);
    room.feed_ec_min = src.room_or("irrigation_ec_min", 0.0);
    room.feed_ec_max = src.room_or("irrigation_ec_max", 0.0);
    room.feed_ph_min = src.room_or("irrigation_ph_min", 0.0);
    room.feed_ph_max = src.room_or("irrigation_ph_max", 0.0);
    room.setpoint_max_step_per_day = src.room("setpoint_max_step_per_day").unwrap_or(1.0);

    let hw = &mut room.hardware;
    hw.pump_entity = entity(desc, "pump");
    hw.main_line_entity = entity(desc, "mainline");
    let declared = text(desc, "plumbing");
    let needs = match declared.as_deref() {
        // Never declared: the Python controller uses what is mapped.
        None => {
            notes.push(format!(
                "the Python setup does not say how the room is plumbed. Mapped: {} pump, {} main-line valve",
                if hw.pump_entity.is_some() { "a" } else { "NO" },
                if hw.main_line_entity.is_some() { "a" } else { "NO" }
            ));
            None
        }
        Some("valves_only") => Some((false, false)),
        Some("pump_valves") => Some((true, false)),
        Some("mainline_valves") => Some((false, true)),
        Some("pump_mainline_valves") => Some((true, true)),
        Some(other) => {
            missing.push(format!("a plumbing layout known here ({other:?} is not)"));
            None
        }
    };
    if let Some((pump, line)) = needs {
        for (needed, mapped, what) in [
            (pump, &hw.pump_entity, "pump"),
            (line, &hw.main_line_entity, "main-line valve"),
        ] {
            match mapped {
                None if needed => {
                    missing.push(format!("the {what}: the setup says the room has one"))
                }
                Some(id) if !needed => missing.push(format!(
                    "agreement on the {what}: the setup says the room has none, and {id} is mapped"
                )),
                _ => {}
            }
        }
    }
    // The controller takes these from its own options in one case only: the default room of a system
    // that never went through the setup wizard.
    let from_options = src.prefix.is_empty()
        && desc
            .get("setup_revision")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            == 0;
    let own_option = |key: &str| {
        options
            .filter(|_| from_options)
            .and_then(|o| entity(o, key))
    };
    hw.feed_ec_entity = own_option("feed_ec_sensor").or_else(|| entity(desc, "feed_ec_sensor"));
    hw.feed_ph_entity = own_option("feed_ph_sensor").or_else(|| entity(desc, "feed_ph_sensor"));
    if from_options && options.is_none() {
        notes.push("the Python add-on's options can name other feed probes for this room, and they win: pass a copy with --options".into());
    }
    if from_options
        && options.is_some_and(|o| o.get("hardware").is_some() || o.get("zones").is_some())
    {
        missing.push("one hardware map: the add-on's options hold their own (hardware, zones) beside the one of the setup".into());
    }
    hw.waste_valve_entity = entity(desc, "waste");
    hw.lights_entity = entity(desc, "light_entity");
    hw.air_temp_entity = entity(desc, "temperature_sensor");
    hw.humidity_entity = entity(desc, "humidity_sensor");
    hw.vpd_entity = entity(desc, "vpd_sensor");
    hw.leaf_temp_entity = entity(desc, "leaf_temperature_sensor");
    hw.co2_entity = entity(desc, "co2_sensor");
    hw.ppfd_entity = entity(desc, "ppfd_sensor");
    hw.dli_entity = entity(desc, "dli_sensor");
    hw.feed_water_temp_entity = entity(desc, "tank_temperature_sensor");
    // The switch the running controller says it obeys; the setup can name another.
    let beat = src.id("sensor", "ai_heartbeat");
    let gate = entity(src.attributes(&beat), "enable_flag")
        .or_else(|| own_option("enable_flag"))
        .or_else(|| entity(desc, "enable_flag").filter(|_| !from_options));
    if gate.is_none() {
        missing.push("the Python controller's kill switch (enable_flag): this room must not go live until it is mapped as the other controller's switch".into());
    }
    hw.other_controller_switch_entity = gate;

    // ---- The tank ----
    if let Some(level) = entity(desc, "water_level_sensor") {
        let unit = src
            .attributes(&level)
            .get("unit_of_measurement")
            .and_then(Value::as_str);
        if unit == Some("%") {
            hw.tank_level_entity = Some(level);
        } else {
            notes.push(format!(
                "{level} is not in %, so it is not used as the tank level"
            ));
        }
    }
    let marks = desc.get("tank_level").unwrap_or(&Value::Null);
    if let Some(distance) = entity(desc, "tank_distance_sensor") {
        let mark = |key| marks.get(key).and_then(Value::as_f64);
        match (mark("full_mm"), mark("empty_mm")) {
            (Some(full), Some(empty)) if 0.0 <= full && full < empty => {
                hw.ultrasonic_tank_entity = Some(distance);
                room.manifold.ultrasonic_full_mm = full;
                room.manifold.ultrasonic_empty_mm = empty;
            }
            _ => missing.push(format!("the full and empty distances of {distance}")),
        }
    }
    if let Some(float) = text(desc, "tank_low_float") {
        notes.push(format!(
            "the tank's low float {float} has no place here: map a tank level instead"
        ));
    }

    // ---- What only the add-on's options know ----
    let estimate = src.attributes(&src.id("sensor", "runoff_estimate_app"));
    let hw = &mut room.hardware;
    hw.sump_power_entity = room_option(options.and_then(|o| o.get("sump_power_sensor")), slug)
        .or_else(|| text(estimate, "sump_sensor"))
        .filter(|id| valid_entity_id(id));
    hw.pump_power_sensor_entity =
        room_option(options.and_then(|o| o.get("pump_power_sensor")), slug)
            .filter(|id| valid_entity_id(id));
    match options {
        Some(o) => {
            hw.external_hold_entities = o
                .get("hold_entities")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|id| valid_entity_id(id))
                .map(String::from)
                .collect();
            if let Some(target) = text(o, "notify_service") {
                let target = target.replace('/', ".");
                if alert_service(&target).is_none() {
                    notes.push(format!("alerts go to {target} there, which is neither a notify service nor a script: choose another, or they reach no phone"));
                }
                room.notify_targets = vec![target];
            }
            let number = |key: &str, d: f64| o.get(key).and_then(Value::as_f64).unwrap_or(d);
            room.options.feed_grace_min = number("feed_grace_min", room.options.feed_grace_min);
            room.options.blind_fallback_min = number("blind_fallback_min", room.options.blind_fallback_min);
            room.options.sump_silent_hours = number("sump_silent_hours", room.options.sump_silent_hours);
        }
        None => notes.push("hold entities, the pump power sensor and the notify service are options of the Python add-on that Home Assistant does not show: pass a copy of its options with --options, or set them by hand".into()),
    }
    if room.hardware.sump_power_entity.is_none() {
        notes.push("no sump power sensor found: the sump and runoff checks stay off".into());
    }
    let o = &mut room.options;
    o.sump_run_w = src.room("sump_power_threshold_w").unwrap_or(o.sump_run_w);
    o.sump_litres_per_run = src.room("sump_litres_per_run").filter(|v| *v > 0.0);
    o.sump_pump_flow_lpm = src.room("sump_pump_flow_lpm").filter(|v| *v > 0.0);
    o.runoff_attribution_min = src
        .room("runoff_attribution_min")
        .unwrap_or(o.runoff_attribution_min);
    o.pump_deadhead_w = src.room("pump_deadhead_watts").unwrap_or(o.pump_deadhead_w);
    o.steer_on_room_average = src.on(&src.id("switch", "steer_on_room_average"), false);
    if o.steer_on_room_average {
        notes.push("the room is steered on its average there, and here too: every zone decides on the mean of the enabled zones".into());
    }
    o.free_drain = src.choice("drainage") == Some("free_drain");
    o.max_run_latch = src.on(&src.id("switch", "max_run_latch"), false);
    o.rescue_ignores_dead_feed = src.on(&src.id("switch", "rescue_past_dead_feed_probe"), false);

    for (kind, slot) in [("ec", &mut room.feed_ec_cal), ("ph", &mut room.feed_ph_cal)] {
        let Some(fix) = desc.get("feed_calibration").and_then(|c| c.get(kind)) else {
            continue;
        };
        let part = |key| {
            fix.get(key)
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
        };
        match (part("gain"), part("bias")) {
            (Some(slope), Some(offset)) if slope > 0.0 => {
                let (low, high) = if kind == "ec" { (1.0, 3.0) } else { (4.0, 7.0) };
                *slot = Some(TwoPointCalibration {
                    low_measured: low,
                    low_reference: low * slope + offset,
                    high_measured: high,
                    high_reference: high * slope + offset,
                    slope,
                    offset,
                    valid: true,
                    note: "Imported from the Python system".into(),
                });
            }
            _ => missing.push(format!("a readable feed {kind} calibration")),
        }
    }

    // ---- The zones ----
    let valves = desc.get("valves").unwrap_or(&Value::Null);
    let ids: Vec<u32> = match desc.get("active_zone_ids").and_then(Value::as_array) {
        Some(ids) => ids
            .iter()
            .filter_map(|v| Some(v.as_u64()? as u32))
            .collect(),
        None => (1..=desc.get("num_zones").and_then(Value::as_u64).unwrap_or(0) as u32).collect(),
    };
    if ids.is_empty() {
        missing.push("any zone".into());
    }
    let stacking = src.on(&src.id("switch", "ec_stacking_enabled"), false);
    let own_dilute = src.on(&src.id("switch", "use_p2_ec_thresholds"), false);
    let stall_exit = src.on(&src.id("switch", "p0_stall_exit"), false);
    let mut zones = Vec::new();
    let mut modes = Vec::new();
    for id in ids {
        let title = desc
            .get("zone_names")
            .and_then(|n| text(n, &id.to_string()))
            .unwrap_or_else(|| format!("Zone {id}"));
        let steering = mode(
            src.choice(&format!("zone_{id}_steering_mode"))
                .or_else(|| src.choice("growth_stage")),
        );
        modes.push(steering);
        let (dry, sfx) = match steering {
            SteeringMode::Vegetative => ("vegetative_dryback_target", "veg"),
            SteeringMode::Generative => ("generative_dryback_target", "gen"),
        };
        let z = |key: &str, fallback: f64| src.zone_or(id, key, fallback);
        let opt = |key: &str, neutral: f64| src.zone_opt(id, key, neutral);

        let mut zone = blank_zone(slug, id, &title, room.substrate.default_params());
        // By the zone's number in the Python setup, never by the valve's name or place in a list.
        zone.valve_entity = entity(valves, &id.to_string());
        if zone.valve_entity.is_none() {
            missing.push(match text(valves, &id.to_string()) {
                Some(odd) => format!("{title}: its valve ({odd:?} is not an entity)"),
                None => format!("{title}: its valve"),
            });
        }
        // How much water a shot is: never a guess.
        let mut size = |key: &str, what: &str| {
            src.zone(id, key).filter(|v| *v > 0.0).unwrap_or_else(|| {
                missing.push(format!("{title}: {what} ({key})"));
                0.0
            })
        };
        zone.plant_count = size("plant_count", "the number of plants").round() as u32;
        zone.substrate_l_per_plant = size("substrate_volume", "litres of substrate per plant");
        zone.drippers_per_plant = size("drippers_per_plant", "drippers per plant").round() as u32;
        zone.dripper_flow_lph = size("dripper_flow_rate", "the dripper flow");
        let sized = zone.plant_count > 0
            && zone.substrate_l_per_plant > 0.0
            && zone.drippers_per_plant > 0
            && zone.dripper_flow_lph > 0.0;

        for (kind, metric) in [("vwc", "moisture"), ("ec", "pore EC")] {
            let current = src.id("sensor", &format!("{kind}_zone_{id}"));
            let legacy = src.id("sensor", &format!("zone_{id}_{kind}"));
            let found = [&current, &legacy]
                .into_iter()
                .find(|e| src.state(e).is_some_and(|s| !unusable(s)))
                .or_else(|| {
                    [&current, &legacy]
                        .into_iter()
                        .find(|e| src.state(e).is_some())
                });
            match found {
                Some(e) => zone.probes.push(ZoneProbeMapping {
                    entity_id: e.clone(),
                    kind: kind.into(),
                    offset: 0.0,
                    last_value: None,
                    healthy: false,
                    note: None,
                    recent_values: vec![],
                }),
                None if kind == "vwc" => missing.push(format!("{title}: its {metric} sensor")),
                None => notes.push(format!("{title}: no {metric} sensor")),
            }
        }
        if let Some(e) = desc
            .get("substrate_temperature_sensors")
            .and_then(|t| entity(t, &id.to_string()))
        {
            zone.probes.push(ZoneProbeMapping {
                entity_id: e,
                kind: "temp".into(),
                offset: 0.0,
                last_value: None,
                healthy: false,
                note: None,
                recent_values: vec![],
            });
        }

        let p = &mut zone.params;
        p.p1_target = z("p1_target_vwc", 60.0);
        p.p2_threshold = z("p2_vwc_threshold", 45.0);
        p.p2_shot_size = z("p2_shot_size", 5.0);
        p.p1_initial = z("p1_initial_shot_size", 2.0);
        p.p1_incr = z("p1_shot_size_increment", 0.5);
        p.p1_max_shots = z("p1_maximum_shots", 12.0).max(0.0) as u32;
        p.p1_min_shots = z("p1_minimum_shots", 0.0).max(0.0) as u32;
        p.p1_time_between_min = z("p1_time_between_shots", 15.0);
        p.dryback_target = z(dry, 20.0);
        p.p0_max_wait_min = z("p0_maximum_wait_time", 45.0);
        p.ec_target_p0 = z(&format!("ec_target_{sfx}_p0"), 4.0);
        p.ec_target_p1 = z(&format!("ec_target_{sfx}_p1"), 5.0);
        p.ec_target_p2 = z(&format!("ec_target_{sfx}_p2"), 6.0);
        p.p3_emergency_floor = z("p3_emergency_vwc_threshold", 40.0);
        p.p3_emergency_shot = z("p3_emergency_shot_size", 2.0);
        p.max_daily_volume = z("max_daily_volume", 150.0);
        p.field_capacity = z("field_capacity", 70.0);
        p.max_ec = z("maximum_ec", 9.0);
        p.watchdog_hours = z("watchdog_hours", 3.0);
        p.p1_rise_pts = opt("p1_rise_pts", 0.5);
        p.p1_max_extra_shots = opt("p1_maximum_extra_shots", 3.0).max(0.0) as u32;
        p.p0_additional_dryback = opt("p0_additional_dryback", 0.0);
        p.p0_min_wait_min = opt("p0_minimum_wait", 0.0);
        p.p0_stall_exit = stall_exit;
        p.p2_time_between_min = opt("p2_time_between_shots", 0.0);
        p.p2_min_interval_min = opt("ec_min_interval", 10.0);
        p.p3_time_between_min = Some(opt("p3_time_between_shots", 10.0));
        p.ec_flush_target = opt("ec_flush_target", 0.0);
        p.p2_dilute_ratio = if own_dilute {
            opt("p2_dilute_ratio", 1.2)
        } else {
            1.2
        };
        p.p2_mode = match src.choice(&format!("zone_{id}_p2_mode")) {
            Some("Timed") => P2Mode::Timed,
            Some("Timed with guards") => P2Mode::TimedGuarded,
            _ => P2Mode::Moisture,
        };
        p.p2_timed_interval_min = opt("p2_timed_interval_min", 60.0);
        p.p2_timed_shot_size = opt("p2_timed_shot_size", 0.0);
        p.p2_timed_first_h = opt("p2_timed_first_hours", 0.0);
        p.p2_end_h_before_off = opt("p2_end_hours_before_off", 0.0);
        p.p3_hold = src.on(
            &src.id("switch", &format!("zone_{id}_p3_dryback_hold")),
            false,
        );
        p.stacking_on = stacking;
        // An integration from before the zone's own number has only the helper.
        let helper = src.id("input_number", &format!("zone_{id}_min_daily_ml_per_plant"));
        let floor = src
            .state(&helper)
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        p.min_daily_volume =
            opt("min_daily_ml_per_plant", floor).max(0.0) * f64::from(zone.plant_count) / 1000.0;
        p.drown_ceiling = (p.field_capacity + DROWN_MARGIN).clamp(50.0, 100.0);
        let checked = validate_params(p);
        *p = checked.params;
        notes.extend(checked.warnings.iter().map(|w| format!("{title}: {w}")));

        let waters = src.choice(&format!("zone_{id}_irrigation_mode"));
        if waters == Some("timer") {
            zone.irrigation_mode = IrrigationMode::Timer;
            notes.push(format!(
                "{title} runs on timer programs, which are not imported: set them here"
            ));
        }
        zone.manual_override = src.on(
            &src.id("switch", &format!("zone_{id}_manual_override")),
            false,
        );
        zone.enabled = sized
            && zone.valve_entity.is_some()
            && waters != Some("off")
            && src.on(&src.id("switch", &format!("zone_{id}_enabled")), true);
        zones.push(zone);
    }
    // ---- Do the switches make sense together? ----
    let hw = &room.hardware;
    let mut used: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (id, what) in [
        (&hw.pump_entity, "the pump"),
        (&hw.main_line_entity, "the main line"),
        (&hw.waste_valve_entity, "the waste valve"),
    ] {
        if let Some(id) = id {
            used.entry(id).or_default().push(what.into());
        }
    }
    for z in &zones {
        if let Some(id) = &z.valve_entity {
            used.entry(id).or_default().push(z.name.clone());
        }
    }
    let mut seen = BTreeMap::new();
    for (id, whose) in &used {
        if whose.len() > 1 {
            missing.push(format!(
                "a switch each for {}: all have {id}",
                whose.join(" and ")
            ));
        }
        if src.state(id).is_none() {
            missing.push(format!(
                "{id} ({}): Home Assistant does not have it",
                whose.join(", ")
            ));
        }
    }
    let probes = zones
        .iter()
        .flat_map(|z| &z.probes)
        .map(|p| p.entity_id.as_str());
    let feed = [&hw.feed_ec_entity, &hw.feed_ph_entity];
    for id in used
        .keys()
        .copied()
        .chain(probes)
        .chain(feed.into_iter().flatten().map(String::as_str))
    {
        let attrs = src.attributes(id);
        let unit = text(attrs, "unit_of_measurement").unwrap_or_default();
        let name = text(attrs, "friendly_name").map_or(String::new(), |n| format!("{n:?} "));
        let now = src
            .state(id)
            .unwrap_or("nothing: Home Assistant does not have it");
        let mut line = format!("{name}reads {now} {unit}").trim_end().to_string();
        // The probes the integration made the zone's reading from.
        let used = attrs.get("used").and_then(Value::as_array);
        if let Some(from) = used {
            let from: Vec<_> = from.iter().filter_map(Value::as_str).collect();
            line += &format!(", from {}", from.join(", "));
        }
        if let Some(out) = attrs
            .get("excluded")
            .and_then(Value::as_object)
            .filter(|o| !o.is_empty())
        {
            let out: Vec<_> = out
                .iter()
                .map(|(id, why)| format!("{id} ({})", why.as_str().unwrap_or("?")))
                .collect();
            line += &format!("; left out: {}", out.join(", "));
        }
        seen.insert(id.to_string(), line);
    }
    let order: Vec<&String> = zones
        .iter()
        .filter_map(|z| z.valve_entity.as_ref())
        .collect();
    if order.windows(2).any(|w| w[0] > w[1]) {
        notes.push("the zones' valves are not in the order of their names. They are taken as the Python setup has them: compare the zone list above with the plumbing".into());
    }
    if let Some(first) = modes.first() {
        room.steering_mode = *first;
        if modes.iter().any(|m| m != first) {
            notes.push("the zones steer in different modes: each zone has its own targets, but the room shows the first zone's mode".into());
        }
    }
    let unported = unported(&src, desc, room.hardware.feed_ec_entity.is_some());
    room.runtime.unported.clone_from(&unported);
    let fallbacks = src.fallbacks.borrow();
    if !fallbacks.is_empty() {
        notes.push(format!(
            "not in Home Assistant, so the value the Python controller uses without them was taken: {}",
            fallbacks.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join(", ")
        ));
    }
    drop(fallbacks);
    Ok(Plan {
        room,
        zones,
        unreadable: src.unreadable.into_inner(),
        missing,
        unported,
        notes,
        seen,
        lights_known,
    })
}

/// Save the room. An existing one is replaced only when asked, and never while it is live. One with
/// something missing is saved only when asked too, and switched off.
pub fn write(store: &Store, plan: &Plan, replace: bool, incomplete: bool) -> Result<()> {
    if !plan.unreadable.is_empty() {
        bail!(
            "nothing written: some settings cannot be read now. Import again when Home Assistant has them"
        );
    }
    if !plan.missing.is_empty() && !incomplete {
        bail!(
            "nothing written: {} missing. Set it in the Python system and import again, or save the room as it is, switched off, with --incomplete:\n  - {}",
            if plan.missing.len() == 1 {
                "this is"
            } else {
                "these are"
            },
            plan.missing.join("\n  - ")
        );
    }
    if let Some(old) = store.get_room(&plan.room.id)? {
        if old.control_mode == ControlMode::Live || old.watering_enabled {
            bail!(
                "nothing written: room {} is live or has watering on here",
                old.id
            );
        }
        if !replace {
            bail!(
                "nothing written: room {} is already here. Use --replace to import it again",
                old.id
            );
        }
        if let Some(why) = still_open(store, &old.id)? {
            bail!("nothing written: {why}");
        }
        store.delete_room(&old.id)?;
    }
    let mut room = plan.room.clone();
    room.active &= plan.missing.is_empty();
    store.upsert_room(&room)?;
    for zone in &plan.zones {
        store.upsert_zone(zone)?;
    }
    Ok(())
}

impl std::fmt::Display for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let r = &self.room;
        let or = |e: &Option<String>| e.clone().unwrap_or_else(|| "-".into());
        writeln!(f, "Room {} ({}): shadow, watering off", r.id, r.name)?;
        let lights = if self.lights_known {
            format!("{}-{}", r.lights_on_hour, r.lights_off_hour)
        } else {
            "NOT KNOWN".into()
        };
        writeln!(
            f,
            "  time zone {}   lights {lights}   longest shot {:.0} s   prime {} s   line lead {} s",
            r.timezone, r.max_shot_duration_s, r.pump_prime_s, r.main_line_lead_s
        )?;
        writeln!(
            f,
            "  pump {}   main line {}   waste {}",
            or(&r.hardware.pump_entity),
            or(&r.hardware.main_line_entity),
            or(&r.hardware.waste_valve_entity)
        )?;
        writeln!(
            f,
            "  feed EC {} [{}-{}]   feed pH {} [{}-{}]",
            or(&r.hardware.feed_ec_entity),
            r.feed_ec_min,
            r.feed_ec_max,
            or(&r.hardware.feed_ph_entity),
            r.feed_ph_min,
            r.feed_ph_max
        )?;
        writeln!(
            f,
            "  sump power {}   Python kill switch {}",
            or(&r.hardware.sump_power_entity),
            or(&r.hardware.other_controller_switch_entity)
        )?;
        let seen = |f: &mut std::fmt::Formatter<'_>, what: &str, id: &Option<String>| match id {
            Some(id) => writeln!(
                f,
                "    {what:<10} {id}   {}",
                self.seen.get(id).map_or("", String::as_str)
            ),
            None => writeln!(f, "    {what:<10} -"),
        };
        writeln!(f, "\nCHECK AGAINST THE ROOM, by hand:")?;
        writeln!(f, "  Shared")?;
        seen(f, "pump", &r.hardware.pump_entity)?;
        seen(f, "main line", &r.hardware.main_line_entity)?;
        seen(f, "feed EC", &r.hardware.feed_ec_entity)?;
        seen(f, "feed pH", &r.hardware.feed_ph_entity)?;
        for z in &self.zones {
            let p = &z.params;
            writeln!(
                f,
                "  Zone {} {}{}",
                z.id,
                z.name,
                if z.enabled { "" } else { " (off)" }
            )?;
            seen(f, "valve", &z.valve_entity)?;
            for probe in &z.probes {
                seen(f, &probe.kind, &Some(probe.entity_id.clone()))?;
            }
            writeln!(
                f,
                "    flow       {:.2} L/min: {} plants x {} drippers x {} L/h   substrate {} L per plant",
                z.flow_lps() * 60.0,
                z.plant_count,
                z.drippers_per_plant,
                z.dripper_flow_lph,
                z.substrate_l_per_plant
            )?;
            writeln!(
                f,
                "    P1 to {}%   P2 under {}% ({}%)   dryback {}%   rescue {}%   cap {} L/day   EC {} / {} / {}",
                p.p1_target,
                p.p2_threshold,
                p.p2_shot_size,
                p.dryback_target,
                p.p3_emergency_floor,
                p.max_daily_volume,
                p.ec_target_p0,
                p.ec_target_p1,
                p.ec_target_p2
            )?;
        }
        let list = |f: &mut std::fmt::Formatter<'_>,
                    title: &str,
                    items: &mut dyn Iterator<Item = &String>| {
            let items: Vec<_> = items.collect();
            if items.is_empty() {
                return Ok(());
            }
            writeln!(f, "\n{title}")?;
            items.iter().try_for_each(|i| writeln!(f, "  - {i}"))
        };
        list(
            f,
            "CANNOT BE READ NOW (nothing will be written):",
            &mut self.unreadable.iter(),
        )?;
        list(
            f,
            "MISSING (not guessed; the room is not saved without it):",
            &mut self.missing.iter(),
        )?;
        list(
            f,
            "MISSING HERE (in use there; the room goes live only once a person accepts it):",
            &mut self.unported.iter(),
        )?;
        list(f, "CHECK:", &mut self.notes.iter())
    }
}
