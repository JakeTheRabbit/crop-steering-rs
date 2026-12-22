//! A room on fake hardware that behaves like plumbing: a tank that fills, pumps that dose for as long
//! as their volume takes, and a record of every state that must never be.
#![allow(dead_code)]
use anyhow::{Result, bail};
use async_trait::async_trait;
use chrono::{DateTime, Duration, TimeZone, Utc};
use crop_steering_ha::clock::{Clock, ManualClock};
use crop_steering_ha::{EntityState, HardwareBackend};
use crop_steering_store::Store;
use crop_steering_store::models::{
    ClimateControlConfig, DosingLedger, DosingPump, HardwareMapping, ManifoldConfig, Room,
    RoomEnvironment, Zone, ZoneLiveState,
};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};

pub const PUMP: &str = "switch.demo_pump";
pub const POWER: &str = "switch.demo_pump_power";
pub const WATTS: &str = "sensor.demo_pump_watts";
pub const MAIN: &str = "switch.demo_main";
pub const RECIRC: &str = "switch.demo_recirc";
pub const INTAKE: &str = "switch.demo_intake";
pub const FILL: &str = "switch.demo_fill";
pub const FULL: &str = "binary_sensor.demo_full";
pub const FLUSH: &str = "switch.demo_flush";
pub const WASTE: &str = "switch.demo_waste";
pub const LEVEL: &str = "sensor.demo_tank_level";
pub const EC: &str = "sensor.demo_tank_ec";
pub const PH: &str = "sensor.demo_tank_ph";
pub const LEAK: &str = "binary_sensor.demo_leak";
pub const HOLD: &str = "input_boolean.demo_hold";
/// The watchdog's helper. There only for the tests that map it.
pub const HELPER: &str = "input_text.demo_shot";
pub const VALVE: &str = "switch.demo_table_1";
pub const TABLE_FLUSH: &str = "switch.demo_table_1_flush";

/// How a device misbehaves.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fault {
    /// Takes no command.
    Stuck,
    /// A command raises an error and does nothing.
    Errors,
    /// Does what it is told, but reads the old state for this many seconds.
    Late(i64),
    /// Goes on, but never off.
    WontClose,
}

#[derive(Clone)]
struct Device {
    state: String,
    unit: Option<String>,
    changed: DateTime<Utc>,
    /// None: it reports all the time, as a live probe does.
    reported: Option<DateTime<Utc>>,
    /// What it still shows, until then.
    lag: Option<(String, DateTime<Utc>)>,
}

/// What a dosing pump does when it is started.
#[derive(Clone)]
pub struct Doser {
    pub id: &'static str,
    /// It runs for this much of the time its dose takes. 0: it never starts.
    pub runs: f64,
    pub ph_move: Option<f64>,
}

#[derive(Default)]
pub struct State {
    dev: BTreeMap<String, Device>,
    pub faults: HashMap<String, Fault>,
    pub calls: Vec<(DateTime<Utc>, String)>,
    pub notes: Vec<String>,
    due: Vec<(DateTime<Utc>, String, String)>,
    pub dosers: BTreeMap<&'static str, Doser>,
    running: HashMap<&'static str, DateTime<Utc>>,
    history: Vec<(String, DateTime<Utc>, String)>,
    /// The tank, and how fast its valve fills it.
    pub tank_pct: f64,
    pub fill_pct_s: f64,
    moved_at: Option<DateTime<Utc>>,
    /// States that must never be.
    pub bad: Vec<String>,
    pub watts: f64,
    /// Everything written to the helper, and when the watchdog blueprint closed the water.
    pub texts: Vec<String>,
    pub dog_fired: Vec<DateTime<Utc>>,
    pub dog_at: Option<DateTime<Utc>>,
    pub shadow: bool,
    pub demo: bool,
    /// The first read of these from now on fails for ever.
    pub bench: bool,
}

pub struct Fake {
    pub clock: Arc<ManualClock>,
    s: Mutex<State>,
}

pub fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 3, 2, 10, 0, 0).unwrap()
}

impl State {
    fn put(&mut self, now: DateTime<Utc>, e: &str, v: &str) {
        let d = self.dev.entry(e.into()).or_insert(Device {
            state: String::new(),
            unit: None,
            changed: now,
            reported: None,
            lag: None,
        });
        if d.state != v {
            if let Some(Fault::Late(s)) = self.faults.get(e) {
                d.lag = Some((d.state.clone(), now + Duration::seconds(*s)));
            }
            d.state = v.into();
            d.changed = now;
            self.history.push((e.into(), now, v.into()));
        }
    }

    fn is(&self, e: &str) -> bool {
        self.dev.get(e).is_some_and(|d| d.state == "on")
    }

    /// Bring the plumbing up to `now`.
    fn run(&mut self, now: DateTime<Utc>) {
        let mut due: Vec<_> = std::mem::take(&mut self.due);
        due.sort_by_key(|d| d.0);
        for (at, e, v) in due {
            if at <= now {
                self.put(at, &e, &v);
            } else {
                self.due.push((at, e, v));
            }
        }
        let since = self.moved_at.replace(now).unwrap_or(now);
        let secs = (now - since).num_milliseconds() as f64 / 1000.0;
        if self.is(FILL) && secs > 0.0 {
            self.tank_pct = (self.tank_pct + self.fill_pct_s * secs).min(130.0);
        }
        if self.dev.contains_key(FULL) && !self.dead(FULL) {
            let v = if self.tank_pct >= 100.0 { "on" } else { "off" };
            self.put(now, FULL, v);
        }
        if self.dev.contains_key(LEVEL) && !self.dead(LEVEL) {
            // In litres it is a tank of 200.
            let litres = self.dev[LEVEL].unit.as_deref() == Some("L");
            let v = format!("{:.1}", self.tank_pct * if litres { 2.0 } else { 1.0 });
            self.put(now, LEVEL, &v);
        }
        if self.dev.contains_key(WATTS) && !self.dead(WATTS) {
            let on = self.is(PUMP) && self.is(POWER);
            let v = if on { self.watts } else { 0.0 };
            self.put(now, WATTS, &v.to_string());
        }
        for id in self.running.keys().copied().collect::<Vec<_>>() {
            if now >= self.running[id] {
                self.stop_doser(now, id, true);
            }
        }
        if self.dog_at.is_some_and(|t| now >= t) {
            self.dog_at = None;
            self.dog_fired.push(now);
        }
        self.look(now);
    }

    fn dead(&self, e: &str) -> bool {
        self.dev
            .get(e)
            .is_some_and(|d| matches!(d.state.as_str(), "unavailable" | "unknown" | "problem"))
    }

    fn stop_doser(&mut self, now: DateTime<Utc>, id: &'static str, dosed: bool) {
        self.running.remove(id);
        let (dosing, power) = (dosing_of(id), power_of(id));
        self.put(now, &dosing, "off");
        if self.faults.get(&power) != Some(&Fault::WontClose) {
            self.put(now, &power, "off");
        }
        if let (true, Some(step)) = (dosed, self.dosers[id].ph_move) {
            let ph: f64 = self.dev[PH].state.parse().unwrap_or(0.0);
            self.put(now, PH, &format!("{:.2}", ph + step));
        }
    }

    /// Note what must never be, however it came to be.
    fn look(&mut self, now: DateTime<Utc>) {
        let on = |e: &str| self.is(e);
        let mut bad = Vec::new();
        let armed = self.dev.get(HELPER).is_none_or(|d| !d.state.is_empty());
        if !armed
            && self
                .dev
                .iter()
                .any(|(e, d)| e.starts_with("switch.") && d.state == "on")
        {
            bad.push("on with the watchdog not armed");
        }
        let lines = on(MAIN) || on(VALVE) || on(TABLE_FLUSH) || on(FLUSH);
        if on(FILL) && on(WASTE) {
            bad.push("fill and waste open together");
        }
        if on(FILL) && on(MAIN) {
            bad.push("fill and main line open together");
        }
        if on(RECIRC) && on(MAIN) {
            bad.push("recirculation and main line open together");
        }
        let way_out =
            on(RECIRC) || on(WASTE) || (on(MAIN) && (on(FLUSH) || on(VALVE) || on(TABLE_FLUSH)));
        if on(PUMP) && on(POWER) && !way_out {
            bad.push("the pump runs against closed valves");
        }
        let dosing: Vec<_> = self.dosers.keys().filter(|id| on(&power_of(id))).collect();
        if dosing.len() > 1 {
            bad.push("two chemicals at once");
        }
        if !dosing.is_empty() && !self.running.is_empty() {
            if lines {
                bad.push("dosing with a line open");
            }
            if !self.bench && !on(PUMP) {
                bad.push("dosing into a tank that is not mixed");
            }
            if self.tank_pct < 8.0 && !self.bench {
                bad.push("dosing into an empty tank");
            }
        }
        for b in bad {
            self.bad.push(format!("{} {b}", now.format("%H:%M:%S")));
        }
    }
}

pub fn dosing_of(id: &str) -> String {
    format!("binary_sensor.demo_{id}_dosing")
}
pub fn power_of(id: &str) -> String {
    format!("switch.demo_{id}_power")
}
pub fn volume_of(id: &str) -> String {
    format!("number.demo_{id}_volume")
}
pub fn flow_of(id: &str) -> String {
    format!("number.demo_{id}_flow")
}
pub fn start_of(id: &str) -> String {
    format!("button.demo_{id}_start")
}

impl Fake {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        let mut s = self.s.lock().unwrap();
        s.run(self.clock.now());
        s
    }
    pub fn set(&self, e: &str, v: &str) {
        let now = self.clock.now();
        self.lock().put(now, e, v);
    }
    pub fn set_unit(&self, e: &str, v: &str, unit: &str) {
        self.set(e, v);
        self.lock().dev.get_mut(e).unwrap().unit = Some(unit.into());
    }
    /// Its last report was then: it goes stale.
    pub fn frozen(&self, e: &str, at: DateTime<Utc>) {
        self.lock().dev.get_mut(e).unwrap().reported = Some(at);
    }
    pub fn after(&self, secs: i64, e: &str, v: &str) {
        let at = self.clock.now() + Duration::seconds(secs);
        self.lock().due.push((at, e.into(), v.into()));
    }
    pub fn fault(&self, e: &str, f: Fault) {
        self.lock().faults.insert(e.into(), f);
    }
    pub fn mend(&self) {
        self.lock().faults.clear();
    }
    pub fn is_on(&self, e: &str) -> bool {
        self.lock().is(e)
    }
    pub fn state(&self, e: &str) -> String {
        self.lock().dev[e].state.clone()
    }
    pub fn calls(&self) -> Vec<String> {
        self.lock().calls.iter().map(|c| c.1.clone()).collect()
    }
    pub fn count(&self, call: &str) -> usize {
        self.calls().iter().filter(|c| c.contains(call)).count()
    }
    /// Every switch that is on now.
    pub fn on_now(&self) -> Vec<String> {
        let s = self.lock();
        s.dev
            .iter()
            .filter(|(e, d)| e.starts_with("switch.") && d.state == "on")
            .map(|(e, _)| e.clone())
            .collect()
    }
    fn command(&self, e: &str, call: String) -> Result<bool> {
        let now = self.clock.now();
        let mut s = self.lock();
        s.calls.push((now, call));
        match s.faults.get(e) {
            Some(Fault::Errors) => bail!("{e}: the command failed"),
            Some(Fault::Stuck) => Ok(false),
            _ => Ok(true),
        }
    }
}

#[async_trait]
impl HardwareBackend for Fake {
    fn is_demo(&self) -> bool {
        self.lock().demo
    }
    fn is_shadow(&self) -> bool {
        self.lock().shadow
    }
    async fn read_entity(&self, e: &str) -> Result<Option<EntityState>> {
        tokio::task::yield_now().await;
        let now = self.clock.now();
        let s = self.lock();
        Ok(s.dev.get(e).map(|d| EntityState {
            entity_id: e.into(),
            state: match &d.lag {
                Some((old, until)) if now < *until => old.clone(),
                _ => d.state.clone(),
            },
            unit_of_measurement: d.unit.clone(),
            friendly_name: None,
            last_changed: Some(d.changed.to_rfc3339()),
            last_updated: Some(d.changed.to_rfc3339()),
            last_reported: Some(d.reported.unwrap_or(now).to_rfc3339()),
        }))
    }
    async fn set_switch_with_readback(&self, e: &str, on: bool) -> Result<bool> {
        tokio::task::yield_now().await;
        let word = if on { "on" } else { "off" };
        if self.lock().shadow {
            self.lock().notes.push(format!("dropped {word} {e}"));
            return Ok(true);
        }
        if self.command(e, format!("{word} {e}"))? {
            let now = self.clock.now();
            let mut s = self.lock();
            if on || s.faults.get(e) != Some(&Fault::WontClose) {
                s.put(now, e, word);
                if !on && let Some(id) = s.running.keys().copied().find(|id| power_of(id) == e) {
                    s.stop_doser(now, id, false);
                }
                s.run(now);
            }
        }
        tokio::task::yield_now().await;
        Ok(self.read_entity(e).await?.and_then(|st| st.is_on()) == Some(on))
    }
    async fn history(
        &self,
        e: &str,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<(DateTime<Utc>, String)>> {
        Ok(self
            .lock()
            .history
            .iter()
            .filter(|h| h.0 == e && h.1 >= since && h.1 <= until)
            .map(|h| (h.1, h.2.clone()))
            .collect())
    }
    async fn set_number(&self, e: &str, value: f64) -> Result<()> {
        tokio::task::yield_now().await;
        if self.command(e, format!("set {e} {value}"))? {
            self.set(e, &value.to_string());
        }
        tokio::task::yield_now().await;
        Ok(())
    }
    async fn press_button(&self, e: &str) -> Result<()> {
        tokio::task::yield_now().await;
        if self.command(e, format!("press {e}"))? {
            let now = self.clock.now();
            let mut s = self.lock();
            let doser = s.dosers.values().find(|d| start_of(d.id) == e).cloned();
            if let Some(d) = doser.filter(|d| d.runs > 0.0) {
                let read = |x: String| s.dev[&x].state.parse::<f64>().unwrap_or(0.0);
                let secs = read(volume_of(d.id)) / read(flow_of(d.id)) * d.runs;
                s.running
                    .insert(d.id, now + Duration::milliseconds((secs * 1000.0) as i64));
                s.put(now, &dosing_of(d.id), "on");
                s.put(now, &power_of(d.id), "on");
                s.look(now);
            }
        }
        tokio::task::yield_now().await;
        Ok(())
    }
    async fn set_input_text(&self, e: &str, v: &str) -> Result<()> {
        tokio::task::yield_now().await;
        assert!(v.len() <= 255, "the helper takes no more: {v}");
        let now = self.clock.now();
        let mut s = self.lock();
        s.texts.push(v.into());
        let secs = serde_json::from_str::<serde_json::Value>(v)
            .ok()
            .map(|v| v["duration_s"].as_i64().unwrap() + 15);
        s.dog_at = secs.map(|secs| now + Duration::seconds(secs));
        s.put(now, e, v);
        Ok(())
    }
    async fn set_climate(&self, e: &str, mode: &str, t: Option<f64>) -> Result<()> {
        tokio::task::yield_now().await;
        if self.command(e, format!("climate {e} {mode} {}", t.unwrap_or(0.0)))? {
            self.set(e, mode);
        }
        Ok(())
    }
    async fn set_humidifier(&self, e: &str, on: bool, _: Option<f64>) -> Result<()> {
        tokio::task::yield_now().await;
        let word = if on { "on" } else { "off" };
        if self.command(e, format!("{word} {e}"))? {
            self.set(e, word);
        }
        Ok(())
    }
    async fn set_fan_percentage(&self, e: &str, pct: u8) -> Result<()> {
        tokio::task::yield_now().await;
        if self.command(e, format!("fan {e} {pct}"))? {
            self.set(e, &pct.to_string());
        }
        Ok(())
    }
    async fn set_light_brightness_pct(&self, e: &str, _: bool, pct: u8) -> Result<()> {
        tokio::task::yield_now().await;
        if self.command(e, format!("light {e} {pct}"))? {
            self.set(e, &pct.to_string());
        }
        Ok(())
    }
    async fn search_entities(
        &self,
        _: &str,
        _: Option<&str>,
        _: usize,
    ) -> Result<Vec<EntityState>> {
        Ok(Vec::new())
    }
    async fn notify(&self, _: Option<&str>, title: &str, _: &str) -> Result<()> {
        self.lock().notes.push(title.into());
        Ok(())
    }
    async fn health_check(&self) -> Result<bool> {
        Ok(true)
    }
}

pub struct Rig {
    pub store: Store,
    pub hw: Arc<Fake>,
    pub clock: Arc<ManualClock>,
    /// Its own in every rig: runs in progress are kept per process.
    pub room: String,
}

pub fn dosing_pump(room: &str, id: &str, role: &str, batch_ml: f64) -> DosingPump {
    let mut name = id.to_string();
    name[..1].make_ascii_uppercase();
    serde_json::from_value(json!({
        "id": id, "room_id": room, "name": name, "product": name,
        "volume_entity": volume_of(id), "start_entity": start_of(id), "power_entity": power_of(id),
        "recipe_role": role, "batch_ml": batch_ml, "calibrated_ml_per_s": 10.0,
        "stock_remaining_l": 10.0, "stock_capacity_l": 20.0, "target_ml_per_100l": 100.0,
        "last_dose_at": null, "dosing_entity": dosing_of(id), "flow_entity": flow_of(id), "max_ml": 2000.0
    }))
    .unwrap()
}

pub fn a_room(id: &str) -> Room {
    let some = |s: &str| Some(s.to_string());
    let hardware = HardwareMapping {
        pump_entity: some(PUMP),
        pump_power_switch_entity: some(POWER),
        pump_power_sensor_entity: some(WATTS),
        main_line_entity: some(MAIN),
        recirc_valve_entity: some(RECIRC),
        manifold_intake_entity: some(INTAKE),
        fill_valve_entity: some(FILL),
        full_sensor_entity: some(FULL),
        flush_valve_entity: some(FLUSH),
        waste_valve_entity: some(WASTE),
        tank_level_entity: some(LEVEL),
        feed_ec_entity: some(EC),
        feed_ph_entity: some(PH),
        leak_sensor_entity: some(LEAK),
        external_hold_entities: vec![HOLD.into()],
        ..Default::default()
    };
    let env = RoomEnvironment {
        tank_capacity_l: 200.0,
        ..Default::default()
    };
    let mut room: Room = serde_json::from_value(json!({
        "id": id, "name": "Demo room", "active": true, "watering_enabled": true,
        "hardware_fault_latch": null, "dosing_hold": false, "substrate": "rockwool",
        "steering_mode": "vegetative", "grow_stage": "Veg", "grow_day": 10, "grow_total_days": 80,
        "lights_on_hour": 6.0, "lights_off_hour": 18.0, "timezone": "UTC",
        "max_shot_duration_s": 300.0, "pump_prime_s": 2.0, "main_line_lead_s": 1.0,
        "feed_ph_min": 5.8, "feed_ph_max": 6.5, "feed_ec_min": 1.0, "feed_ec_max": 3.5,
        "tank_min_pct": 10.0, "max_concurrent_zones": 1, "max_flow_lph": null,
        "hardware": hardware, "env": env, "last_heartbeat": t0()
    }))
    .unwrap();
    room.manifold = ManifoldConfig {
        recirc_premix_s: 6,
        recirc_postmix_s: 6,
        stabilize_between_pumps_s: 4,
        fill_timeout_min: 2,
        auto_ph_correct_enabled: false,
        batch_recipe_stage: "Flower".into(),
        ..Default::default()
    };
    room.climate = ClimateControlConfig::default();
    room
}

pub fn a_zone(room: &str) -> Zone {
    let params = crop_steering_engine::ZoneParams::default();
    serde_json::from_value(json!({
        "id": 1, "room_id": room, "name": "Table 1", "enabled": true, "manual_override": false,
        "irrigation_mode": "steering", "plant_count": 4, "substrate_l_per_plant": 4.0,
        "drippers_per_plant": 1, "dripper_flow_lph": 2.0, "valve_entity": VALVE,
        "flush_valve_entity": TABLE_FLUSH, "probes": [], "params": params,
        "live": ZoneLiveState::default()
    }))
    .unwrap()
}

impl Rig {
    /// A live room with a full recipe, its tank a third full.
    pub fn new() -> Rig {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let id = format!("room-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let clock = Arc::new(ManualClock::new(t0()));
        let hw = Arc::new(Fake {
            clock: clock.clone(),
            s: Mutex::new(State {
                tank_pct: 33.0,
                fill_pct_s: 5.0,
                watts: 280.0,
                ..Default::default()
            }),
        });
        for e in [
            PUMP,
            POWER,
            MAIN,
            RECIRC,
            INTAKE,
            FILL,
            FLUSH,
            WASTE,
            VALVE,
            TABLE_FLUSH,
            FULL,
            LEAK,
            HOLD,
        ] {
            hw.set(e, "off");
        }
        hw.set_unit(WATTS, "0", "W");
        hw.set_unit(LEVEL, "33.0", "%");
        hw.set_unit(EC, "0.4", "mS/cm");
        hw.set(PH, "6.10");
        let store = Store::open_in_memory().unwrap();
        store.upsert_room(&a_room(&id)).unwrap();
        store.upsert_zone(&a_zone(&id)).unwrap();
        for (pump, role, ml) in [
            ("balance", "balance", 30.0),
            ("core", "core", 20.0),
            ("bloom", "bloom", 20.0),
        ] {
            hw.lock().dosers.insert(
                pump,
                Doser {
                    id: pump,
                    runs: 1.0,
                    ph_move: None,
                },
            );
            hw.set_unit(&volume_of(pump), "25", "mL");
            hw.set_unit(&flow_of(pump), "10", "mL/s");
            hw.set(&dosing_of(pump), "off");
            hw.set(&power_of(pump), "off");
            hw.set(&start_of(pump), "unknown");
            store
                .upsert_dosing_pump(&dosing_pump(&id, pump, role, ml))
                .unwrap();
        }
        Rig {
            store,
            hw,
            clock,
            room: id,
        }
    }

    pub fn get(&self) -> Room {
        self.store.get_room(&self.room).unwrap().unwrap()
    }
    pub fn edit(&self, f: impl FnOnce(&mut Room)) {
        self.store.update_room(&self.room, f).unwrap();
    }
    pub fn pump(&self, id: &str, f: impl FnOnce(&mut DosingPump)) {
        let mut p = self
            .store
            .list_dosing_pumps(&self.room)
            .unwrap()
            .into_iter()
            .find(|p| p.id == id)
            .unwrap();
        f(&mut p);
        self.store.upsert_dosing_pump(&p).unwrap();
    }
    pub fn codes(&self) -> Vec<String> {
        let mut c: Vec<String> = self
            .store
            .list_alerts(true)
            .unwrap()
            .into_iter()
            .map(|a| a.code)
            .collect();
        c.sort();
        c
    }
    pub fn records(&self) -> usize {
        self.store.list_active_sequences().unwrap().len()
    }
    pub fn advance(&self, secs: i64) {
        self.clock
            .advance(std::time::Duration::from_secs(secs as u64));
        drop(self.hw.lock());
    }

    /// Nothing on, nothing held, nothing recorded, and nothing that must never be ever was.
    #[track_caller]
    pub fn assert_safe(&self, what: &str) {
        assert_eq!(self.hw.on_now(), Vec::<String>::new(), "{what}: still on");
        assert_eq!(
            self.hw.lock().bad,
            Vec::<String>::new(),
            "{what}: unsafe on the way"
        );
        let room = self.get();
        assert!(!room.dosing_hold, "{what}: hold not released");
        assert_eq!(room.manifold_state.active_sequence, None, "{what}");
        assert_eq!(self.records(), 0, "{what}: a record is left");
        let st = &room.manifold_state;
        assert!(
            !(st.pump_master_on
                || st.pump_power_on
                || st.fill_valve_on
                || st.waste_valve_on
                || st.recirc_valve_on),
            "{what}: the room shows something on"
        );
    }
}

/// Futures are polled by hand; this only lets them ask tokio for a timeout.
pub fn in_runtime() -> tokio::runtime::EnterGuard<'static> {
    static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    });
    RT.enter()
}

/// Poll a future `polls` times and drop it, as a cancelled request, a panic or a crash does.
/// -> what it gave, if it finished first.
pub fn poll_then_drop<T>(polls: usize, fut: impl Future<Output = T>) -> Option<T> {
    let _runtime = in_runtime();
    let mut fut = pin!(fut);
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..polls {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return Some(v);
        }
    }
    None
}

/// Run a future to its end on the fake clock.
pub fn run<T>(fut: impl Future<Output = T>) -> T {
    poll_then_drop(5_000_000, fut).expect("the future never ended")
}

/// Run a future to its end, doing `each` between its awaits.
pub fn drive<T>(fut: impl Future<Output = T>, mut each: impl FnMut()) -> T {
    let _runtime = in_runtime();
    let mut fut = pin!(fut);
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..5_000_000 {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
        each();
    }
    panic!("the future never ended");
}

pub fn ledger(r: &Rig) -> DosingLedger {
    r.store
        .get_runtime_state(&format!("dosing:{}", r.room))
        .unwrap()
        .unwrap_or_default()
}

pub fn seq(r: &Rig, action: &str, skip_fill: bool) -> Result<(), String> {
    run(crop_steering_controller::manifold::run_manifold_sequence(
        &r.store,
        &*r.hw,
        &*r.clock,
        &r.room,
        action,
        Some(1),
        None,
        skip_fill,
    ))
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn dose(r: &Rig, pump: &str, ml: f64) -> Result<(), String> {
    run(crop_steering_controller::manifold::run_sequenced_dose(
        &r.store, &*r.hw, &*r.clock, &r.room, pump, ml, false,
    ))
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn service(r: &Rig) {
    run(crop_steering_controller::manifold::service_room(
        &r.store, &*r.hw, &*r.clock, &r.room,
    ))
    .unwrap();
}

/// Cancel a run after every one of its awaits. Whatever was on is closed by the next pass, the hold
/// goes, the pump's volume number is put back and no dose is left marked as running.
pub fn sweep(what: &str, setup: impl Fn(&Rig), go: impl AsyncFn(&Rig)) -> usize {
    let mut polls = 0;
    loop {
        polls += 1;
        let r = Rig::new();
        setup(&r);
        let ended = poll_then_drop(polls, go(&r)).is_some();
        if ended {
            r.assert_safe(what);
            return polls;
        }
        let on = r.hw.on_now();
        assert!(
            on.is_empty() || r.records() > 0,
            "{what}, dropped after {polls} polls: {on:?} on with no record"
        );
        r.advance(5);
        service(&r);
        r.assert_safe(&format!("{what}, dropped after {polls} polls"));
        assert!(
            ledger(&r).doses.iter().all(|d| d.result != "running"),
            "{what} {polls}"
        );
        for p in ["balance", "core", "bloom"] {
            assert_eq!(
                r.hw.state(&volume_of(p)),
                "25",
                "{what}: {p}'s volume after {polls} polls"
            );
        }
    }
}
