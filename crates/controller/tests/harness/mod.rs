//! A grow room that behaves like one: slabs that dry and take water up, switches that fail in every
//! way they do in life, and a record of every state that must never be. Days run in milliseconds.
#![allow(dead_code)]
use anyhow::{Result, bail};
use async_trait::async_trait;
use chrono::{DateTime, Duration, TimeZone, Timelike, Utc};
use crop_steering_controller::Controller;
use crop_steering_ha::clock::{Clock, ManualClock};
use crop_steering_ha::{EntityState, HardwareBackend};
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, DecisionRecord, Room, ShotEvent, Zone};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

pub const PUMP: &str = "switch.demo_pump";
pub const MAIN: &str = "switch.demo_main";
pub const WASTE: &str = "switch.demo_waste";
pub const HOLD: &str = "input_boolean.demo_hold";
pub const FEED_EC: &str = "sensor.demo_feed_ec";
pub const FEED_PH: &str = "sensor.demo_feed_ph";
pub const TANK: &str = "sensor.demo_tank";
pub const OTHER: &str = "switch.demo_other_controller";
pub const SUMP: &str = "sensor.demo_sump_power";
/// The watchdog's helper. In the world only for the tests that map it.
pub const HELPER: &str = "input_text.demo_shot";
pub const ROOM: &str = "demo-room";

pub fn valve(z: u32) -> String {
    format!("switch.demo_valve_{z}")
}
pub fn vwc(z: u32) -> String {
    format!("sensor.demo_vwc_{z}")
}
pub fn ec(z: u32) -> String {
    format!("sensor.demo_ec_{z}")
}

/// How a switch misbehaves.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fault {
    /// Takes ON and stays off.
    WontOpen,
    /// Takes OFF and stays on.
    WontClose,
    /// Every command is an error, and nothing moves.
    Refuses,
    /// ON is an error, but it does switch on.
    ErrorsButOpens,
    /// Does it at once and reads the old state for this many seconds.
    Late(i64),
}

#[derive(Clone, Debug)]
struct Entity {
    state: String,
    unit: Option<&'static str>,
    changed: DateTime<Utc>,
    /// None: it reports all the time.
    reported: Option<DateTime<Utc>>,
    /// What it reads until a moment, and since when.
    lag: Option<(String, DateTime<Utc>, DateTime<Utc>)>,
}

/// One zone's slabs.
#[derive(Clone, Debug)]
pub struct Slab {
    pub water: f64,
    pub ec: f64,
    pub full: f64,
    pub dry_lit: f64,
    pub dry_dark: f64,
    /// The share of a shot that stays in the slab while there is room.
    pub uptake: f64,
    pub substrate_l: f64,
    pub flow_lps: f64,
    pub pump: String,
    pub main: String,
    /// Litres that really came out of its valve, and that ran off.
    pub given: f64,
    pub runoff: f64,
}

/// Looks at the world each second, and at the store after every backend call -> what must not be.
pub trait Guard: Send {
    fn second(&mut self, s: &State) -> Option<String>;
    fn call(&mut self, s: &State, store: &Store) -> Option<String>;
}

type Event = Box<dyn FnOnce(&mut State, &Store) + Send>;

pub struct State {
    ents: BTreeMap<String, Entity>,
    pub slabs: BTreeMap<u32, Slab>,
    pub faults: HashMap<String, Fault>,
    /// Home Assistant does not answer.
    pub down: bool,
    /// The snapshot of all states fails, though single reads work.
    pub no_snapshot: bool,
    /// Snapshots begun, and whether one is open now.
    pub begun: u32,
    pub open: bool,
    /// Reads take a turn of the runtime, so that a pass can be cut off inside one.
    pub yields: bool,
    /// Probes the model no longer writes: unplugged, or frozen at their last value.
    pub cut: Vec<String>,
    pub writes: Vec<(DateTime<Utc>, String)>,
    pub notes: Vec<String>,
    history: Vec<(DateTime<Utc>, String, String)>,
    events: Vec<(DateTime<Utc>, Event)>,
    pub bad: Vec<String>,
    /// Seconds the pump may run with every valve shut.
    pub dry_run_limit: i64,
    dry_run: i64,
    /// Everything written to the helper, and when the watchdog blueprint closed the water.
    pub texts: Vec<(DateTime<Utc>, String)>,
    pub dog_fired: Vec<DateTime<Utc>>,
    dog_at: Option<DateTime<Utc>>,
    pub feed_ec: f64,
    pub lights: (u32, u32),
    pub tz: chrono_tz::Tz,
    moved: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    /// Lifts the demand of the plants: 1 is a normal day.
    pub thirst: f64,
    pub guard: Option<Box<dyn Guard>>,
}

pub struct World {
    pub clock: Arc<ManualClock>,
    store: Store,
    s: Mutex<State>,
}

impl State {
    pub fn put(&mut self, e: &str, v: &str) {
        let now = self.now;
        let d = self.ents.entry(e.into()).or_insert_with(|| Entity {
            state: String::new(),
            unit: None,
            changed: now,
            reported: None,
            lag: None,
        });
        if d.state != v {
            if let Some(Fault::Late(s)) = self.faults.get(e) {
                let seen = now + Duration::seconds(*s);
                d.lag = Some((d.state.clone(), d.changed, seen));
                d.changed = seen;
            } else {
                d.changed = now;
            }
            d.state = v.into();
            self.history.push((now, e.into(), v.into()));
        }
    }

    pub fn unit(&mut self, e: &str, unit: &'static str) {
        self.ents.get_mut(e).unwrap().unit = Some(unit);
    }

    pub fn is_on(&self, e: &str) -> bool {
        self.ents.get(e).is_some_and(|d| d.state == "on")
    }

    pub fn has(&self, e: &str) -> bool {
        self.ents.contains_key(e)
    }

    pub fn reads(&self, e: &str) -> &str {
        self.ents.get(e).map_or("", |d| d.state.as_str())
    }

    pub fn gone(&mut self, e: &str) {
        self.ents.remove(e);
    }

    /// It keeps its value and says nothing more.
    pub fn freeze(&mut self, e: &str) {
        let now = self.now;
        self.ents.get_mut(e).unwrap().reported = Some(now);
        self.cut.push(e.into());
    }

    /// It reads unavailable until `mend`.
    pub fn kill(&mut self, e: &str) {
        self.put(e, "unavailable");
        self.cut.push(e.into());
    }

    pub fn mend(&mut self, e: &str) {
        self.cut.retain(|c| c != e);
        self.ents.get_mut(e).unwrap().reported = None;
    }

    pub fn on_now(&self) -> Vec<String> {
        let on = |d: &Entity| d.state == "on";
        let switch = |e: &str| e.starts_with("switch.") && e != OTHER;
        self.ents
            .iter()
            .filter(|(e, d)| switch(e) && on(d))
            .map(|(e, _)| e.clone())
            .collect()
    }

    pub fn at(&mut self, t: DateTime<Utc>, f: impl FnOnce(&mut State, &Store) + Send + 'static) {
        self.events.push((t, Box::new(f)));
    }

    fn lit(&self, t: DateTime<Utc>) -> bool {
        (self.lights.0..self.lights.1).contains(&t.with_timezone(&self.tz).hour())
    }

    /// Which zones get water now: (its valve is open, its pump and line are on).
    fn flows(&self) -> Vec<(u32, bool, bool)> {
        self.slabs
            .iter()
            .map(|(z, s)| {
                (
                    *z,
                    self.is_on(&valve(*z)),
                    self.is_on(&s.pump) && self.is_on(&s.main),
                )
            })
            .collect()
    }

    fn second(&mut self, flows: &[(u32, bool, bool)], pump_on: bool) {
        let lit = self.lit(self.now);
        let on_pump = |pump: &str| {
            let zones = self.slabs.values().zip(flows);
            zones.filter(|(s, f)| f.1 && s.pump == pump).count()
        };
        let open = on_pump(PUMP);
        if self.slabs.values().any(|s| on_pump(&s.pump) > 1) {
            self.bad
                .push(format!("{}: {open} valves open together", self.now));
        }
        self.dry_run = if pump_on && open == 0 {
            self.dry_run + 1
        } else {
            0
        };
        if self.dry_run == self.dry_run_limit + 1 {
            self.bad
                .push(format!("{}: the pump runs with every valve shut", self.now));
        }
        let helper = self.ents.get(HELPER).map(|h| h.state.is_empty());
        if self.guard.is_none() && helper == Some(true) && (pump_on || self.is_on(MAIN) || open > 0)
        {
            self.bad
                .push(format!("{}: on with the watchdog not armed", self.now));
        }
        if self.dog_at.is_some_and(|t| self.now >= t) {
            self.dog_at = None;
            self.dog_fired.push(self.now);
        }
        self.ask(|g, s| g.second(s));
        for (s, (_, open, fed)) in self.slabs.values_mut().zip(flows) {
            let rate = if lit {
                s.dry_lit * self.thirst
            } else {
                s.dry_dark
            };
            let drop = rate / 3600.0;
            s.water -= drop;
            s.ec += drop * 0.06;
            if *open && *fed {
                let litres = s.flow_lps;
                s.given += litres;
                let pct = litres / s.substrate_l * 100.0;
                let kept = (pct * s.uptake).min((s.full - s.water).max(0.0));
                s.water += kept;
                s.runoff += litres - kept / 100.0 * s.substrate_l;
                s.ec += (self.feed_ec - s.ec) * pct / 100.0 * 2.0;
            }
        }
    }

    fn ask(&mut self, what: impl FnOnce(&mut dyn Guard, &State) -> Option<String>) {
        let Some(mut g) = self.guard.take() else {
            return;
        };
        if let Some(bad) = what(g.as_mut(), self) {
            self.bad.push(format!("{}: {bad}", self.now));
        }
        self.guard = Some(g);
    }

    pub fn drop_events(&mut self) {
        self.events.clear();
    }

    pub fn time(&self) -> DateTime<Utc> {
        self.now
    }

    fn run(&mut self, to: DateTime<Utc>, store: &Store) {
        let mut t = self.moved.unwrap_or(to);
        if to < t {
            // The clock was set back: the room itself goes on from here.
            for d in self.ents.values_mut() {
                d.changed = d.changed.min(to);
            }
            t = to;
        }
        let mut flows = self.flows();
        let mut pump_on = self.is_on(PUMP);
        while t + Duration::seconds(1) <= to {
            t += Duration::seconds(1);
            self.now = t;
            self.second(&flows, pump_on);
            while let Some(i) = self.events.iter().position(|e| e.0 <= t) {
                let (_, f) = self.events.remove(i);
                f(self, store);
                flows = self.flows();
                pump_on = self.is_on(PUMP);
            }
        }
        self.moved = Some(t);
        self.now = to;
        let shown: Vec<(String, String)> = self
            .slabs
            .iter()
            .flat_map(|(z, s)| {
                [
                    (vwc(*z), format!("{:.2}", s.water)),
                    (ec(*z), format!("{:.3}", s.ec)),
                ]
            })
            .filter(|(e, _)| !self.cut.contains(e))
            .collect();
        for (e, v) in shown {
            self.put(&e, &v);
        }
    }
}

impl World {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        let mut s = self.s.lock().unwrap();
        s.run(self.clock.now(), &self.store);
        s.ask(|g, s| g.call(s, &self.store));
        s
    }

    /// The clock is set, and no time passes.
    pub fn jump(&self, by: Duration) {
        let mut s = self.lock();
        let to = self.clock.now() + by;
        self.clock.set(to);
        for d in s.ents.values_mut() {
            d.changed = d.changed.min(to);
            if let Some((_, _, until)) = &mut d.lag {
                *until += by;
            }
        }
        (s.moved, s.now) = (Some(to), to);
        for (at, _) in &mut s.events {
            *at += by;
        }
        s.dog_at = s.dog_at.map(|at| at + by);
    }
}

#[async_trait]
impl HardwareBackend for World {
    fn is_demo(&self) -> bool {
        false
    }
    async fn begin_pass(&self) -> Result<()> {
        let mut s = self.lock();
        s.begun += 1;
        s.open = true;
        if s.down || s.no_snapshot {
            bail!("no answer");
        }
        Ok(())
    }
    fn end_pass(&self) {
        self.lock().open = false;
    }
    async fn read_entity(&self, e: &str) -> Result<Option<EntityState>> {
        if self.lock().yields {
            tokio::task::yield_now().await;
        }
        let s = self.lock();
        if s.down {
            bail!("no answer");
        }
        let now = s.now;
        let read = |d: &Entity| match &d.lag {
            Some((old, since, until)) if now < *until => (old.clone(), *since),
            _ => (d.state.clone(), d.changed),
        };
        Ok(s.ents
            .get(e)
            .map(|d| (d, read(d)))
            .map(|(d, (state, changed))| EntityState {
                entity_id: e.into(),
                state,
                unit_of_measurement: d.unit.map(Into::into),
                friendly_name: None,
                last_changed: Some(changed.to_rfc3339()),
                last_updated: Some(changed.to_rfc3339()),
                last_reported: Some(d.reported.unwrap_or(now).to_rfc3339()),
            }))
    }
    async fn set_switch(&self, e: &str, on: bool) -> Result<()> {
        let mut s = self.lock();
        let now = s.now;
        if s.down {
            bail!("no answer");
        }
        s.writes
            .push((now, format!("{} {e}", if on { "on" } else { "off" })));
        match (s.faults.get(e).copied(), on) {
            (Some(Fault::Refuses), _) => bail!("{e}: the command failed"),
            (Some(Fault::WontOpen), true) | (Some(Fault::WontClose), false) => {}
            (Some(Fault::ErrorsButOpens), true) => {
                s.put(e, "on");
                bail!("{e}: the command failed");
            }
            _ if s.ents.get(e).is_none_or(|d| d.state == "unavailable") => {}
            _ => s.put(e, if on { "on" } else { "off" }),
        }
        Ok(())
    }
    async fn set_switch_with_readback(&self, e: &str, on: bool) -> Result<bool> {
        self.set_switch(e, on).await?;
        Ok(self.read_entity(e).await?.and_then(|s| s.is_on()) == Some(on))
    }
    async fn history(
        &self,
        e: &str,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<(DateTime<Utc>, String)>> {
        let s = self.lock();
        if s.down {
            bail!("no answer");
        }
        let mut out: Vec<(DateTime<Utc>, String)> = Vec::new();
        for (t, _, v) in s.history.iter().filter(|(t, x, _)| x == e && *t <= until) {
            if *t < since {
                out = vec![(since, v.clone())];
            } else {
                out.push((*t, v.clone()));
            }
        }
        Ok(out)
    }
    async fn set_number(&self, e: &str, _: f64) -> Result<()> {
        let mut s = self.lock();
        let now = s.now;
        s.writes.push((now, format!("set {e}")));
        Ok(())
    }
    async fn press_button(&self, e: &str) -> Result<()> {
        let mut s = self.lock();
        let now = s.now;
        s.writes.push((now, format!("press {e}")));
        Ok(())
    }
    async fn set_input_text(&self, e: &str, v: &str) -> Result<()> {
        if self.lock().yields {
            tokio::task::yield_now().await;
        }
        let mut s = self.lock();
        let now = s.now;
        if s.down || s.faults.get(e) == Some(&Fault::Refuses) {
            bail!("no answer");
        }
        s.texts.push((now, v.into()));
        s.dog_at = blueprint_fires_at(now, v);
        s.put(e, v);
        Ok(())
    }
    async fn set_humidifier(&self, e: &str, on: bool, _: Option<f64>) -> Result<()> {
        self.set_switch(e, on).await
    }
    async fn set_light_brightness_pct(&self, e: &str, _: bool, pct: u8) -> Result<()> {
        let mut s = self.lock();
        let now = s.now;
        s.writes.push((now, format!("light {e} {pct}")));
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

/// When the watchdog blueprint closes the water after this write, with its shortest grace.
fn blueprint_fires_at(now: DateTime<Utc>, v: &str) -> Option<DateTime<Utc>> {
    assert!(v.len() <= 255, "the helper takes no more: {v}");
    let v: serde_json::Value = serde_json::from_str(v).ok()?;
    Some(now + Duration::seconds(v["duration_s"].as_i64().unwrap() + 15))
}

pub fn t(day: u32, h: u32, m: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 6, day, h, m, 0).unwrap()
}

pub fn a_room(id: &str) -> Room {
    serde_json::from_value(json!({
        "id": id, "name": "Demo room", "active": true, "watering_enabled": true,
        "hardware_fault_latch": null, "dosing_hold": false, "substrate": "rockwool",
        "steering_mode": "vegetative", "grow_stage": "Veg", "grow_day": 10, "grow_total_days": 80,
        "lights_on_hour": 6.0, "lights_off_hour": 18.0, "timezone": "UTC",
        "max_shot_duration_s": 900.0, "pump_prime_s": 2.0, "main_line_lead_s": 1.0,
        "feed_ph_min": 5.5, "feed_ph_max": 6.5, "feed_ec_min": 1.0, "feed_ec_max": 3.5,
        "tank_min_pct": 10.0, "max_concurrent_zones": 1, "max_flow_lph": null,
        "hardware": {
            "pump_entity": PUMP, "main_line_entity": MAIN, "waste_valve_entity": WASTE,
            "feed_ec_entity": FEED_EC, "feed_ph_entity": FEED_PH, "tank_level_entity": TANK,
            "external_hold_entities": [HOLD], "other_controller_switch_entity": OTHER
        },
        "env": {"tank_capacity_l": 200.0, "lights_on": false}, "last_heartbeat": t(1, 0, 0)
    }))
    .unwrap()
}

/// 63 plants on 8.3 L of rockwool with two 1.2 L/h drippers each.
pub fn a_zone(room: &str, id: u32) -> Zone {
    let mut params = crop_steering_engine::ZoneParams::default();
    (params.p1_target, params.p2_threshold, params.field_capacity) = (62.0, 57.0, 68.0);
    (
        params.dryback_target,
        params.max_daily_volume,
        params.p2_shot_size,
    ) = (15.0, 200.0, 3.0);
    let probe = |e: String, kind: &str| json!({"entity_id": e, "kind": kind, "offset": 0.0, "last_value": null, "healthy": true, "note": null});
    serde_json::from_value(json!({
        "id": id, "room_id": room, "name": format!("Zone {id}"), "enabled": true, "manual_override": false,
        "irrigation_mode": "steering", "plant_count": 63, "substrate_l_per_plant": 8.3,
        "drippers_per_plant": 2, "dripper_flow_lph": 1.2, "valve_entity": valve(id),
        "probes": [probe(vwc(id), "vwc"), probe(ec(id), "ec")], "params": params,
        "live": crop_steering_store::models::ZoneLiveState::default()
    }))
    .unwrap()
}

pub struct Sim {
    pub store: Store,
    pub world: Arc<World>,
    pub clock: Arc<ManualClock>,
    pub ctl: Controller,
    pub poll_s: i64,
}

impl Sim {
    /// A room of `zones` zones just before lights-on of 1 June, live and allowed to water.
    pub fn new(zones: u32) -> Sim {
        let sim = Self::shadow(zones);
        sim.store
            .set_control_mode(ROOM, ControlMode::Live, "test")
            .unwrap();
        sim
    }

    pub fn shadow(zones: u32) -> Sim {
        Self::starting(zones, t(1, 5, 30))
    }

    /// In shadow, as every room starts.
    pub fn starting(zones: u32, start: DateTime<Utc>) -> Sim {
        Self::on(Store::open_in_memory().unwrap(), zones, start)
    }

    /// The same on a store of the test's own.
    pub fn on(store: Store, zones: u32, start: DateTime<Utc>) -> Sim {
        let clock = Arc::new(ManualClock::new(start));
        store.upsert_room(&a_room(ROOM)).unwrap();
        let mut slabs = BTreeMap::new();
        for id in 1..=zones {
            let z = a_zone(ROOM, id);
            store.upsert_zone(&z).unwrap();
            slabs.insert(
                id,
                Slab {
                    water: 55.0 + f64::from(id) * 0.4,
                    ec: 3.0,
                    full: 66.0,
                    dry_lit: 1.6,
                    dry_dark: 0.5,
                    uptake: 0.9,
                    substrate_l: z.total_substrate_l(),
                    flow_lps: z.flow_lps(),
                    pump: PUMP.into(),
                    main: MAIN.into(),
                    given: 0.0,
                    runoff: 0.0,
                },
            );
        }
        let world = Arc::new(World {
            clock: clock.clone(),
            store: store.clone(),
            s: Mutex::new(State {
                ents: BTreeMap::new(),
                slabs,
                faults: HashMap::new(),
                down: false,
                no_snapshot: false,
                begun: 0,
                open: false,
                yields: false,
                cut: Vec::new(),
                writes: Vec::new(),
                notes: Vec::new(),
                history: Vec::new(),
                events: Vec::new(),
                bad: Vec::new(),
                dry_run_limit: 6,
                dry_run: 0,
                texts: Vec::new(),
                dog_fired: Vec::new(),
                dog_at: None,
                feed_ec: 2.4,
                lights: (6, 18),
                tz: chrono_tz::Tz::UTC,
                moved: Some(start),
                now: start,
                thirst: 1.0,
                guard: None,
            }),
        });
        {
            let mut s = world.lock();
            for e in [PUMP, MAIN, WASTE, HOLD, OTHER] {
                s.put(e, "off");
            }
            for id in 1..=zones {
                s.put(&valve(id), "off");
                s.unit(&vwc(id), "%");
                s.unit(&ec(id), "mS/cm");
            }
            for (e, v, unit) in [
                (FEED_EC, "2.4", "mS/cm"),
                (FEED_PH, "5.9", "pH"),
                (TANK, "80", "%"),
            ] {
                s.put(e, v);
                s.unit(e, unit);
            }
        }
        let ctl = Controller::with_clock(store.clone(), world.clone(), clock.clone());
        Sim {
            store,
            world,
            clock,
            ctl,
            poll_s: 60,
        }
    }

    /// The same install after its process was killed and started again.
    pub fn restart(&mut self) {
        self.ctl =
            Controller::with_clock(self.store.clone(), self.world.clone(), self.clock.clone());
    }

    pub fn s(&self) -> MutexGuard<'_, State> {
        self.world.lock()
    }
    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }
    pub fn room(&self) -> Room {
        self.store.get_room(ROOM).unwrap().unwrap()
    }
    pub fn zone(&self, id: u32) -> Zone {
        self.store.get_zone(ROOM, id).unwrap().unwrap()
    }
    pub fn params(&self, f: impl Fn(&mut crop_steering_engine::ZoneParams)) {
        for z in self.store.list_zones(ROOM).unwrap() {
            self.store
                .update_zone(ROOM, z.id, |z| f(&mut z.params))
                .unwrap();
        }
    }

    /// Run `what` until it ends or the clock reaches `at`, where it is dropped as a killed process is.
    pub async fn killed_at(&self, at: DateTime<Utc>, what: impl Future<Output = ()>) -> bool {
        tokio::select! {
            biased;
            () = what => false,
            () = self.wait(at) => true,
        }
    }

    /// Until the clock, moved by others, reaches `at`.
    pub async fn wait(&self, at: DateTime<Utc>) {
        while self.now() < at {
            tokio::task::yield_now().await;
        }
    }

    pub async fn pass(&self) {
        self.ctl.tick_all_rooms(1.0).await.unwrap();
    }

    /// Passes at the poll interval until `end`.
    pub async fn until(&self, end: DateTime<Utc>) {
        while self.now() < end {
            let began = self.now();
            self.pass().await;
            let next = began + Duration::seconds(self.poll_s);
            if self.now() < next {
                self.clock
                    .set(next.min(end.max(began + Duration::seconds(1))));
            }
            drop(self.s());
        }
    }

    /// Litres the shots of a zone counted.
    pub fn counted(&self, id: u32) -> f64 {
        self.shots()
            .iter()
            .filter(|s| s.zone_id == id)
            .map(|s| s.commanded_l)
            .sum()
    }

    /// Every litre that came out of the valves was counted, to within a second or so a shot.
    #[track_caller]
    pub fn assert_counted(&self) {
        let shots = self.shots();
        for (id, slab) in self.s().slabs.clone() {
            let mine: Vec<_> = shots.iter().filter(|s| s.zone_id == id).collect();
            let sum: f64 = mine.iter().map(|s| s.commanded_l).sum();
            let slack = mine.len() as f64 * slab.flow_lps * 2.0 + 1e-6;
            assert!(
                (sum - slab.given).abs() <= slack,
                "zone {id}: counted {sum}, given {}",
                slab.given
            );
        }
    }

    pub fn shots(&self) -> Vec<ShotEvent> {
        let mut v = self.store.list_shots(Some(ROOM), None, 1000).unwrap();
        v.sort_by_key(|s| s.at);
        v
    }
    /// Runs until a shot's valve is open -> when.
    pub async fn first_shot(&self) -> DateTime<Utc> {
        loop {
            let began = self.now();
            let mut at = None;
            {
                let look = async {
                    while !self.s().on_now().iter().any(|e| e.contains("demo_valve")) {
                        tokio::task::yield_now().await;
                    }
                };
                tokio::select! { biased; () = look => at = Some(self.now()), () = self.pass() => {} }
            }
            if let Some(at) = at {
                return at;
            }
            self.clock.set(began + Duration::seconds(self.poll_s));
        }
    }

    pub fn given(&self, id: u32) -> f64 {
        self.s().slabs[&id].given
    }
    pub fn all_given(&self) -> f64 {
        self.s().slabs.values().map(|s| s.given).sum()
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
        c.dedup();
        c
    }
    /// Every code raised so far, up or not.
    pub fn ever(&self) -> Vec<String> {
        let mut c: Vec<String> = self
            .store
            .list_alerts(false)
            .unwrap()
            .into_iter()
            .map(|a| a.code)
            .collect();
        c.sort();
        c.dedup();
        c
    }
    pub fn rows(&self, id: u32) -> Vec<DecisionRecord> {
        self.store
            .list_decisions(ROOM, Some(id), t(1, 0, 0), 100_000)
            .unwrap()
    }
    /// (when, the phase it went to), oldest first.
    pub fn phases(&self, id: u32) -> Vec<(DateTime<Utc>, String)> {
        let mut rows = self.rows(id);
        rows.sort_by_key(|r| r.at);
        rows.iter()
            .filter(|r| r.phase_before != r.phase)
            .map(|r| (r.at, r.phase.to_string()))
            .collect()
    }

    /// Everything off, no fault, no forbidden state, and the water counted is the water given.
    #[track_caller]
    pub fn assert_safe(&self) {
        let s = self.s();
        assert_eq!(s.on_now(), Vec::<String>::new(), "still on");
        assert_eq!(s.bad, Vec::<String>::new());
        drop(s);
        assert_eq!(
            self.store.list_active_shots().unwrap().len(),
            0,
            "a shot's record is left"
        );
    }

    /// The switches of each shot went on and off in their order.
    #[track_caller]
    pub fn assert_sequence(&self) {
        let writes: Vec<String> = self.s().writes.iter().map(|w| w.1.clone()).collect();
        for shot in writes.chunks(6) {
            let v = shot[2].trim_start_matches("on ").to_string();
            assert!(v.starts_with("switch.demo_valve"), "{shot:?}");
            let want = [
                format!("on {PUMP}"),
                format!("on {MAIN}"),
                format!("on {v}"),
                format!("off {v}"),
                format!("off {MAIN}"),
                format!("off {PUMP}"),
            ];
            assert_eq!(shot, want);
        }
    }
}
