//! Thousands of short random days: faults, crashes at any await, a person at the switches, sensors that
//! talk nonsense, a clock that jumps. After every second and every call, what must never be is looked for.
//!
//! `RANDOM_DAYS_SECS=600` runs new seeds for that long, `RANDOM_DAYS_THREADS=3` on that many threads.
//! `RANDOM_DAYS_SEED=17` runs one seed and prints what happened in it.
mod harness;

use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::{TimerKind, TimerProgram, TimerWindow, ZoneParams, project_intents};
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, IrrigationMode};
use harness::*;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

/// The seeds of the run everybody does.
const SEEDS: u64 = 100;

const LEAK: &str = "binary_sensor.demo_leak";

/// The room next door, on the same pump and main line: the other controller waters it.
const NEXT: &str = "other-room";
const NEXT_OTHER: &str = "switch.demo_other_controller_next";
const THEIRS: u32 = 9;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn between(&mut self, low: i64, high: i64) -> i64 {
        low + self.below((high - low + 1) as u64) as i64
    }
    fn real(&mut self, low: f64, high: f64) -> f64 {
        low + (self.next() >> 11) as f64 / (1u64 << 53) as f64 * (high - low)
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
    fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u64) as usize].clone()
    }
}

/// What the scenario did, for the guard to judge by.
struct Did {
    /// The process runs.
    alive: bool,
    /// Whether a person last left the kill switch on, and the room live.
    watering: bool,
    live: bool,
    /// A person is making it live just now.
    asking: bool,
    /// The room was live at some time.
    ever_live: bool,
    /// Times the clock was set.
    jumps: u32,
    /// Seconds it was set back, as far as that cannot be told.
    back_s: i64,
    /// Seconds the process was away, until it has run a pass: a clock set back before then hides them.
    away_s: i64,
    /// Something disturbed the plumbing or its connection until then.
    noisy_until: DateTime<Utc>,
    poll_s: i64,
    /// Seconds for which a STOP ALL or a leak may still close what somebody else opened.
    stopping_s: i64,
    log: Vec<String>,
}

type Shared = Arc<Mutex<Did>>;

/// The kinds the day's limit does not hold for.
const EXEMPT: [&str; 5] = [
    "flush_high_ec",
    "p1_ramp",
    "p2_rescue",
    "p3_emergency",
    "watchdog",
];

#[derive(Default)]
struct Watched {
    /// Seconds in which it could have been closed and was not.
    on_s: i64,
    forbidden_s: i64,
}

#[derive(Default)]
struct Day {
    /// Litres of shots the day's limit holds for, and how many.
    capped_l: f64,
    shots: u32,
    daily_vol: f64,
    resets: u32,
    /// The limit now, and when the running shot opened.
    allowed: f64,
    cap: f64,
    flow: f64,
    was_open: bool,
    /// Litres since the valve opened, and what a shot of each kind may give at most.
    shot_l: f64,
    most: BTreeMap<&'static str, f64>,
}

/// The largest shot of each kind these settings ask for, in percent of the substrate.
fn largest(p: &ZoneParams) -> BTreeMap<&'static str, f64> {
    let up = p.ec_adjust_up.iter().chain(&p.ec_adjust_down);
    let salt = up.fold(1.0, |most: f64, (_, by)| most.max(*by));
    let ramp = (p.p1_initial + p.p1_incr * p.p1_max_shots as f64) * salt;
    BTreeMap::from([
        ("p1_ramp", ramp),
        ("p1_extra", ramp),
        ("p2_topup", p.p2_shot_size * salt),
        ("p2_rescue", p.p2_shot_size * 1.5),
        ("p2_dilute", p.p2_shot_size * 1.5),
        ("flush_high_ec", p.p2_shot_size * 2.4),
        ("watchdog", p.p2_shot_size),
        ("min_daily", p.p2_shot_size),
        ("p3_emergency", p.p3_emergency_shot),
        ("p3_hold", p.p3_emergency_shot),
    ])
}

struct Rules {
    did: Shared,
    devices: BTreeMap<String, Watched>,
    dry_s: i64,
    days: BTreeMap<u32, Day>,
    kinds: BTreeMap<u32, String>,
    longest: i64,
    prime: i64,
    allowed: bool,
    writes: usize,
    /// Seconds the switch next door is not off, and seconds its valve is open.
    next_s: i64,
    theirs_s: i64,
    /// Seconds a timer slot asks for.
    slot_s: f64,
}

impl Rules {
    fn new(did: Shared, zones: u32, longest: i64, prime: i64, slot_s: f64) -> Self {
        let mut devices = BTreeMap::new();
        for e in [PUMP.to_string(), MAIN.to_string()]
            .into_iter()
            .chain((1..=zones).map(valve))
        {
            devices.insert(e, Watched::default());
        }
        Self {
            did,
            devices,
            dry_s: 0,
            days: (1..=zones).map(|z| (z, Day::default())).collect(),
            kinds: BTreeMap::new(),
            longest,
            prime,
            allowed: false,
            writes: 0,
            next_s: 0,
            theirs_s: 0,
            slot_s,
        }
    }
}

impl Guard for Rules {
    fn second(&mut self, s: &State) -> Option<String> {
        let mut did = self.did.lock().unwrap();
        did.stopping_s = (did.stopping_s - 1).max(0);
        if s.has(LEAK) && s.reads(LEAK) == "on" {
            did.stopping_s = 900;
        }
        let theirs = s.is_on(&valve(THEIRS));
        let next = s.has(NEXT_OTHER) && s.reads(NEXT_OTHER) != "off";
        self.next_s = if next { self.next_s + 1 } else { 0 };
        self.theirs_s = if theirs { self.theirs_s + 1 } else { 0 };
        let offline = self.devices.keys().any(|e| s.reads(e) == "unavailable");
        let noisy =
            s.time() < did.noisy_until || !did.alive || s.down || offline || !s.faults.is_empty();
        let reachable = did.alive && !s.down;
        // What the controller needs to see it and to close it.
        let window = did.poll_s + 90;
        let mut bad = None;
        let mut open = 0;
        let held = s.reads(HOLD) == "on";
        for (e, w) in &mut self.devices {
            // The other controller's water is not this one's to end.
            if !s.is_on(e) || theirs && [PUMP, MAIN].contains(&e.as_str()) {
                *w = Watched::default();
                continue;
            }
            let is_valve = e.contains("valve");
            open += u32::from(is_valve);
            if reachable && !s.faults.contains_key(e) {
                w.on_s += 1;
                if self.allowed || held && e == PUMP {
                    w.forbidden_s = 0;
                } else {
                    w.forbidden_s += 1;
                }
            }
            if is_valve && w.on_s > self.longest + if noisy { window } else { 4 } {
                bad = Some(format!("{e} open for {} s", w.on_s));
                w.on_s = 0;
            }
            if w.forbidden_s > if noisy { window } else { 25 } {
                bad = Some(format!("{e} on in a room that may not water"));
                w.forbidden_s = 0;
            }
        }
        // Under a hold the pump is the hold's to end, and a valve that reads nothing may be open.
        let unknown = held
            || theirs
            || self
                .days
                .keys()
                .any(|z| s.reads(&valve(*z)) == "unavailable");
        if s.is_on(PUMP) && open == 0 && !unknown {
            self.dry_s += i64::from(reachable && !s.faults.contains_key(PUMP));
            if self.dry_s > if noisy { window } else { self.prime + 10 } {
                bad = Some(format!("the pump on for {} s with no way out", self.dry_s));
                self.dry_s = 0;
            }
        } else {
            self.dry_s = 0;
        }
        let on_now = self
            .devices
            .keys()
            .any(|e| s.is_on(e) && !(held && e == PUMP));
        let on_now = on_now && !theirs;
        if on_now && !noisy && s.has(HELPER) && s.reads(HELPER).is_empty() {
            bad = Some("on with the watchdog not armed".into());
        }
        for (z, day) in &mut self.days {
            let v = valve(*z);
            let on = s.is_on(&v);
            let fed = on && s.is_on(PUMP) && s.is_on(MAIN);
            let capped = self
                .kinds
                .get(z)
                .is_some_and(|k| !EXEMPT.contains(&k.as_str()));
            if on && !day.was_open {
                day.cap = day.allowed;
                day.shots += u32::from(capped);
                day.shot_l = 0.0;
            }
            day.was_open = on;
            if fed {
                day.shot_l += day.flow;
                let kind = self.kinds.get(z).map(String::as_str);
                let most = match kind {
                    Some("timer") => Some(self.slot_s * day.flow),
                    kind => kind.and_then(|k| day.most.get(k)).copied(),
                };
                if let Some(most) = most.filter(|_| !noisy)
                    && day.shot_l > most + 5.0 * day.flow
                {
                    bad = Some(format!(
                        "zone {z}: {:.1} L in one {} shot, {most:.1} L is the most it may be",
                        day.shot_l,
                        kind.unwrap_or_default()
                    ));
                    day.shot_l = 0.0;
                }
            }
            if fed && capped && !noisy {
                day.capped_l += day.flow;
                if day.capped_l > day.cap + f64::from(day.shots) * day.flow * 3.0 + 1e-6 {
                    bad = Some(format!(
                        "zone {z} got {:.1} L of shots its limit of {:.0} L holds for",
                        day.capped_l, day.cap
                    ));
                    day.capped_l = 0.0;
                }
            }
        }
        bad
    }

    fn call(&mut self, s: &State, store: &Store) -> Option<String> {
        let room = store.get_room(ROOM).ok()??;
        let mut did = self.did.lock().unwrap();
        let live = room.control_mode == ControlMode::Live;
        self.allowed = live && room.active && room.watering_enabled;
        let mut bad = None;
        if room.watering_enabled && !did.watering {
            bad = Some("the kill switch went on by itself".to_string());
        }
        did.live |= live && did.asking;
        if live && !did.live {
            bad = Some("the room went live by itself".to_string());
        }
        // What the controller switched off stays off until a person switches it on.
        did.watering &= room.watering_enabled;
        did.live &= live;
        // For longer than this second, and still.
        let next = self.next_s > 1 && s.reads(NEXT_OTHER) != "off";
        let theirs = self.theirs_s > 1 && s.is_on(&valve(THEIRS));
        for (at, w) in &s.writes[self.writes.min(s.writes.len())..] {
            if !did.ever_live || (w.starts_with("on ") && !live) {
                bad = Some(format!("{at}: {w:?} in a room in shadow"));
            }
            if w.starts_with("on ") && (next || theirs) {
                bad = Some(format!("{at}: {w:?} while the other controller waters"));
            }
            if w.starts_with("off ") && theirs && did.stopping_s == 0 {
                let cut = [PUMP, MAIN].iter().any(|e| w.ends_with(e));
                if cut || w.ends_with(&valve(THEIRS)) {
                    bad = Some(format!("{at}: {w:?} under the other controller's water"));
                }
            }
        }
        self.writes = s.writes.len();
        for z in store.list_zones(ROOM).ok()? {
            let day = self.days.entry(z.id).or_default();
            (day.allowed, day.flow) = (z.params.max_daily_volume, z.flow_lps());
            day.most = largest(&z.params);
            for pct in day.most.values_mut() {
                *pct *= z.total_substrate_l() / 100.0;
            }
            if z.live.daily_vol_l < day.daily_vol - 1e-9 {
                day.resets += 1;
                (day.capped_l, day.shots) = (0.0, 0);
                if day.resets > 1 + did.jumps {
                    bad = Some(format!("the day of zone {} began again", z.id));
                }
            }
            day.daily_vol = z.live.daily_vol_l;
        }
        self.kinds.clear();
        for shot in store.list_active_shots().ok()? {
            self.kinds.insert(shot.zone_id, shot.kind);
        }
        bad
    }
}

/// A future that is dropped after so many polls, as a killed process drops it.
struct Cut<'a> {
    fut: Pin<Box<dyn Future<Output = ()> + 'a>>,
    left: u64,
    /// Counted only while something is on.
    wet: Option<&'a Sim>,
}

impl Future for Cut<'_> {
    type Output = bool;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<bool> {
        if self.left == 0 {
            return Poll::Ready(false);
        }
        if self.wet.is_none_or(|sim| !sim.s().on_now().is_empty()) {
            self.left -= 1;
        }
        self.fut.as_mut().poll(cx).map(|()| true)
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn note(did: &Shared, at: DateTime<Utc>, what: impl std::fmt::Display) {
    did.lock().unwrap().log.push(format!("{at}: {what}"));
}

/// Something that goes wrong at `at` and is over some time later.
fn trouble(r: &mut Rng, sim: &Sim, did: &Shared, zones: u32, at: DateTime<Utc>) {
    let long = if r.chance(70) { 90 } else { 1500 };
    let end = at + Duration::seconds(r.between(2, long));
    let zone = r.between(1, i64::from(zones)) as u32;
    let device = r.pick(&[PUMP.to_string(), MAIN.to_string(), valve(zone), valve(zone)]);
    let mut s = sim.s();
    let (noise, over) = (did.clone(), did.clone());
    let noisy = move |did: &Shared, s: &State| {
        let mut d = did.lock().unwrap();
        d.noisy_until = d.noisy_until.max(s.time() + Duration::seconds(200));
    };
    let quiet = noisy;
    match r.below(13) {
        0..=2 => {
            let fault = r.pick(&[
                Fault::WontOpen,
                Fault::WontClose,
                Fault::Refuses,
                Fault::ErrorsButOpens,
                Fault::Late(3),
                Fault::Late(9),
                Fault::Late(25),
            ]);
            note(did, at, format!("{device} {fault:?} until {end}"));
            let d = device.clone();
            s.at(at, move |s, _| {
                noisy(&noise, s);
                s.faults.insert(d, fault);
            });
            s.at(end, move |s, _| {
                s.faults.remove(&device);
                quiet(&over, s);
            });
        }
        3 | 4 => {
            let half = r.chance(30);
            note(
                did,
                at,
                format!("Home Assistant is away until {end} (snapshot only: {half})"),
            );
            s.at(at, move |s, _| {
                noisy(&noise, s);
                if half {
                    s.no_snapshot = true;
                } else {
                    s.down = true;
                }
            });
            s.at(end, move |s, _| {
                (s.down, s.no_snapshot) = (false, false);
                quiet(&over, s);
            });
        }
        5 => {
            note(did, at, format!("{device} unavailable until {end}"));
            let d = device.clone();
            s.at(at, move |s, _| {
                noisy(&noise, s);
                s.put(&d, "unavailable");
            });
            s.at(end, move |s, _| {
                if !s.is_on(&device) {
                    s.put(&device, "off");
                }
                quiet(&over, s);
            });
        }
        12 if s.has(LEAK) => {
            let v = r.pick(&["on", "unavailable", "unavailable"]);
            note(did, at, format!("the leak sensor reads {v} until {end}"));
            s.at(at, move |s, _| s.put(LEAK, v));
            s.at(end, |s, _| s.put(LEAK, "off"));
        }
        6 => {
            let v = r.pick(&["on", "unavailable"]);
            note(did, at, format!("the hold reads {v} until {end}"));
            s.at(at, move |s, _| {
                noisy(&noise, s);
                s.put(HOLD, v);
            });
            s.at(end, move |s, _| {
                s.put(HOLD, "off");
                quiet(&over, s);
            });
        }
        7 => {
            let v = r.pick(&["on", "unavailable", "unknown"]);
            note(
                did,
                at,
                format!("the other controller reads {v} until {end}"),
            );
            s.at(at, move |s, _| {
                noisy(&noise, s);
                s.put(OTHER, v);
            });
            s.at(end, |s, _| s.put(OTHER, "off"));
        }
        8 => {
            let (e, v) = r.pick(&[
                (FEED_EC, "9"),
                (FEED_EC, "unavailable"),
                (FEED_PH, "3"),
                (FEED_PH, "nan"),
                (TANK, "2"),
                (TANK, "unknown"),
                (WASTE, "on"),
                (WASTE, "unavailable"),
            ]);
            note(did, at, format!("{e} reads {v} until {end}"));
            s.at(at, move |s, _| s.put(e, v));
            s.at(end, move |s, _| {
                let well = match e {
                    FEED_EC => "2.4",
                    FEED_PH => "5.9",
                    TANK => "80",
                    _ => "off",
                };
                s.put(e, well);
            });
        }
        _ => {
            let e = if r.chance(80) { vwc(zone) } else { ec(zone) };
            let v = r.pick(&[
                "unavailable",
                "unknown",
                "",
                "nan",
                "inf",
                "-3",
                "0",
                "4",
                "12",
                "35",
                "64",
                "99",
                "1e9",
                "frozen",
            ]);
            let end = end + Duration::seconds(r.between(0, 5400));
            note(did, at, format!("{e} reads {v:?} until {end}"));
            let probe = e.clone();
            s.at(at, move |s, _| {
                if v == "frozen" {
                    s.freeze(&probe);
                } else {
                    s.put(&probe, v);
                    s.cut.push(probe);
                }
            });
            s.at(end, move |s, _| s.mend(&e));
        }
    }
}

/// A person changes something in the store at `at`, whatever runs then.
fn person(r: &mut Rng, sim: &Sim, did: &Shared, zones: u32, at: DateTime<Utc>) {
    let zone = r.between(1, i64::from(zones)) as u32;
    let mut s = sim.s();
    let d = did.clone();
    match r.below(9) {
        0 => {
            note(did, at, "kill switch off");
            s.at(at, move |_, store| {
                d.lock().unwrap().watering = false;
                store
                    .update_room(ROOM, |r| r.watering_enabled = false)
                    .unwrap();
            });
        }
        1 => {
            note(did, at, "room off");
            s.at(at, |_, store| {
                store.update_room(ROOM, |r| r.active = false).unwrap();
            });
        }
        2 => {
            note(did, at, format!("zone {zone} off"));
            s.at(at, move |_, store| {
                store
                    .update_zone(ROOM, zone, |z| z.enabled = false)
                    .unwrap();
            });
        }
        3 => {
            note(did, at, format!("zone {zone} by hand"));
            s.at(at, move |_, store| {
                store
                    .update_zone(ROOM, zone, |z| z.manual_override = true)
                    .unwrap();
            });
        }
        4 => {
            // The engine takes no limit under 10 L, as in Python.
            let cap = r.real(10.0, 250.0);
            note(did, at, format!("zone {zone} may have {cap:.0} L a day"));
            s.at(at, move |_, store| {
                store
                    .update_zone(ROOM, zone, |z| z.params.max_daily_volume = cap)
                    .unwrap();
            });
        }
        _ => {
            note(did, at, "everything back on");
            s.at(at, move |_, store| {
                d.lock().unwrap().watering = true;
                store
                    .update_room(ROOM, |r| {
                        (r.watering_enabled, r.active) = (true, true);
                        r.hardware_fault_latch = None;
                        r.manifold_state.leak_detected = false;
                    })
                    .unwrap();
                for z in store.list_zones(ROOM).unwrap() {
                    store
                        .update_zone(ROOM, z.id, |z| {
                            (z.enabled, z.manual_override) = (true, false)
                        })
                        .unwrap();
                }
            });
        }
    }
}

/// The room next door as the other controller runs it.
fn next_door(sim: &Sim) {
    let mut room = a_room(NEXT);
    room.name = "Next door".into();
    room.hardware.waste_valve_entity = None;
    room.hardware.other_controller_switch_entity = Some(NEXT_OTHER.into());
    sim.store.upsert_room(&room).unwrap();
    sim.store.upsert_zone(&a_zone(NEXT, THEIRS)).unwrap();
    let mut s = sim.s();
    let slab = s.slabs[&1].clone();
    s.slabs.insert(THEIRS, slab);
    s.put(&valve(THEIRS), "off");
    s.put(NEXT_OTHER, "off");
}

/// The other controller waters next door. It looks whether the pump is free, and nobody tells this
/// one; most times its switch is on for a while around it.
fn theirs(r: &mut Rng, sim: &Sim, did: &Shared, zones: u32, at: DateTime<Utc>) {
    let mut s = sim.s();
    let end = at + Duration::seconds(r.between(20, 600));
    if r.chance(70) {
        let (from, to) = (
            at - Duration::seconds(r.between(0, 60)),
            end + Duration::seconds(r.between(0, 600)),
        );
        let v = r.pick(&["on", "on", "on", "unavailable"]);
        note(
            did,
            from,
            format!("the switch next door reads {v} until {to}"),
        );
        s.at(from, move |s, _| s.put(NEXT_OTHER, v));
        s.at(to, |s, _| s.put(NEXT_OTHER, "off"));
    }
    if r.chance(20) {
        return;
    }
    note(did, at, format!("the other controller waters until {end}"));
    let path = [PUMP.to_string(), MAIN.into(), valve(THEIRS)];
    let open = path.clone();
    s.at(at, move |s, _| {
        let ours = (1..=zones).map(valve);
        let free = |e: &String| s.reads(e) == "off";
        if s.faults.is_empty() && open.iter().all(free) && ours.into_iter().all(|v| free(&v)) {
            for e in &open {
                s.put(e, "on");
            }
        }
    });
    s.at(end, move |s, _| {
        if s.is_on(&valve(THEIRS)) {
            for e in path.iter().rev().filter(|e| s.is_on(e)).collect::<Vec<_>>() {
                s.put(e, "off");
            }
        }
    });
}

/// A person at the controller itself, while a pass may run.
async fn act(sim: &Sim, did: &Shared, what: u64, zone: u32, by: i64) {
    let now = sim.now();
    let ctl = &sim.ctl;
    let noisy = |did: &Shared| {
        did.lock().unwrap().noisy_until = sim.now() + Duration::seconds(200);
    };
    match what {
        0 | 1 => {
            note(did, now, "STOP ALL");
            did.lock().unwrap().stopping_s = 900;
            let _ = ctl.stop_all(ROOM).await;
        }
        2 => {
            note(did, now, "to shadow");
            let _ = ctl.set_control_mode(ROOM, ControlMode::Shadow, "").await;
        }
        3 | 4 => {
            note(did, now, "live again");
            {
                let mut d = did.lock().unwrap();
                (d.asking, d.ever_live) = (true, true);
            }
            let done = ctl
                .set_control_mode(ROOM, ControlMode::Live, "Demo room")
                .await;
            drop(sim.s());
            did.lock().unwrap().asking = false;
            if let Err(e) = done {
                note(did, sim.now(), format!("not live: {e}"));
            }
        }
        5 | 6 => {
            note(
                did,
                now,
                format!("a test shot of {} s on zone {zone}", by.abs()),
            );
            let done = ctl
                .run_test_shot(ROOM, zone, by.unsigned_abs().min(900))
                .await;
            note(
                did,
                sim.now(),
                format!("the test shot: {:?}", done.map(|s| s.status)),
            );
        }
        _ => {
            note(did, now, format!("the clock is set by {by} s"));
            noisy(did);
            {
                let mut d = did.lock().unwrap();
                d.jumps += 1;
                d.back_s += if by < 0 { (-by).min(90) + d.away_s } else { 0 };
            }
            sim.world.jump(Duration::seconds(by));
            noisy(did);
        }
    }
}

#[derive(Default)]
struct Seen {
    shots: u64,
    crashes: u64,
    litres: f64,
}

fn day(seed: u64, talk: bool) -> Result<Seen, String> {
    let mut r = Rng(seed);
    let zones = r.between(1, 3) as u32;
    let start = t(
        1,
        r.pick(&[3, 5, 6, 7, 8, 8, 9, 10, 11, 13, 15, 16, 17, 20]),
        r.below(60) as u32,
    );
    let mut sim = Sim::starting(zones, start);
    sim.poll_s = r.pick(&[15, 30, 60, 120]);
    let longest = r.pick(&[60, 180, 420, 900]);
    let prime = r.between(0, 5);
    let begins_live = r.chance(90);
    let did: Shared = Arc::new(Mutex::new(Did {
        alive: true,
        watering: true,
        live: begins_live,
        asking: false,
        ever_live: begins_live,
        jumps: 0,
        back_s: 0,
        away_s: 0,
        noisy_until: start,
        poll_s: sim.poll_s,
        stopping_s: 0,
        log: Vec::new(),
    }));
    let helper = r.chance(50);
    let leak = r.chance(30);
    sim.store
        .update_room(ROOM, |room| {
            room.max_shot_duration_s = longest as f64;
            room.pump_prime_s = prime as f64;
            if leak {
                room.hardware.leak_sensor_entity = Some(LEAK.into());
            }
            if helper {
                room.hardware.watchdog_helper_entity = Some(HELPER.into());
            }
        })
        .unwrap();
    let shared = r.chance(40);
    if shared {
        next_door(&sim);
    }
    if r.chance(70) {
        // It saw the lights come on, so it may be made live again.
        let began = start - Duration::hours(6);
        sim.store
            .update_room(ROOM, |r| {
                r.runtime.day_seen_from_start = Some(began.format("%Y-%m-%d").to_string());
            })
            .unwrap();
    }
    if begins_live {
        sim.store
            .set_control_mode(ROOM, ControlMode::Live, "test")
            .unwrap();
    }
    let timers = r.chance(15);
    for id in 1..=zones {
        let cap = r.pick(&[20.0, 60.0, 200.0]);
        let timed = timers && r.chance(60);
        sim.store
            .update_zone(ROOM, id, |z| {
                z.params.max_daily_volume = cap;
                z.params.min_daily_volume = if cap > 50.0 { 30.0 } else { 0.0 };
                if timed {
                    z.irrigation_mode = IrrigationMode::Timer;
                }
            })
            .unwrap();
    }
    let program = TimerProgram {
        id: "p".into(),
        room_id: ROOM.into(),
        name: "Often".into(),
        kind: TimerKind::Recycle,
        zones: (1..=zones).collect(),
        duration_s: r.real(20.0, 400.0),
        active: true,
        window: TimerWindow::All,
        sync_time: None,
        interval_min: Some(20.0),
        frequency_per_day: None,
        start_at: None,
    };
    if timers {
        sim.store.upsert_timer(&program).unwrap();
    }
    {
        let mut s = sim.s();
        if helper {
            s.put(HELPER, "");
        }
        if leak {
            s.put(LEAK, "off");
        }
        // A death with the water on is the blueprint's to end; here it is only looked at.
        s.dry_run_limit = i64::MAX - 1;
        s.thirst = r.real(0.5, 6.0);
        s.yields = r.chance(50);
        for slab in s.slabs.values_mut() {
            slab.water = r.real(38.0, 65.0);
            slab.ec = r.real(2.0, 7.0);
        }
        let rules = Rules::new(did.clone(), zones, longest, prime, program.duration_s);
        s.guard = Some(Box::new(rules));
    }
    let end_steps = r.between(40, 160);
    let mut seen = Seen::default();
    let mut rt = runtime();
    for _ in 0..end_steps {
        let now = sim.now();
        let soon = |r: &mut Rng| now + Duration::seconds(r.between(0, 300));
        if r.chance(9) {
            let at = soon(&mut r);
            trouble(&mut r, &sim, &did, zones, at);
        }
        if r.chance(6) {
            let at = soon(&mut r);
            person(&mut r, &sim, &did, zones, at);
        }
        if shared && r.chance(10) {
            let at = soon(&mut r) + Duration::seconds(60);
            theirs(&mut r, &sim, &did, zones, at);
        }
        let act_at = r.chance(6).then(|| soon(&mut r));
        let (what, zone) = (r.below(9), r.between(1, i64::from(zones)) as u32);
        let by = r.pick(&[-7200, -3600, -90, -20, 20, 90, 700, 3600, 7200]);
        let wet = r.chance(5);
        let polls = if wet {
            r.below(400)
        } else if r.chance(2) {
            r.below(600)
        } else {
            u64::MAX
        };
        let ended = rt.block_on(async {
            let done = Cell::new(false);
            let both = async {
                tokio::join!(
                    async {
                        sim.pass().await;
                        done.set(true);
                    },
                    async {
                        let Some(at) = act_at else { return };
                        while sim.now() < at && !done.get() {
                            tokio::task::yield_now().await;
                        }
                        act(&sim, &did, what, zone, by).await;
                    }
                );
            };
            Cut {
                fut: Box::pin(both),
                left: polls,
                wet: wet.then_some(&sim),
            }
            .await
        });
        if ended {
            did.lock().unwrap().away_s = 0;
            // What runs beside the passes ends before time moves on without it.
            sim.clock.set(
                (now + Duration::seconds(sim.poll_s))
                    .max(sim.now())
                    .min(sim.now() + Duration::seconds(sim.poll_s)),
            );
        } else {
            seen.crashes += 1;
            let away = r.pick(&[0, 5, 60, 900]);
            note(&did, sim.now(), format!("killed; back in {away} s"));
            did.lock().unwrap().alive = false;
            rt = runtime();
            sim.clock.advance(std::time::Duration::from_secs(away));
            drop(sim.s());
            sim.restart();
            let mut d = did.lock().unwrap();
            d.alive = true;
            d.away_s += away as i64;
            d.noisy_until = sim.now() + Duration::seconds(200);
        }
        drop(sim.s());
        if !sim.s().bad.is_empty() {
            break;
        }
    }
    // Everything mended: within a few passes all is off, and all the water was counted.
    {
        let mut s = sim.s();
        s.faults.clear();
        (s.down, s.no_snapshot) = (false, false);
        s.drop_events();
        for e in [HOLD, OTHER, WASTE] {
            s.put(e, "off");
        }
        if shared {
            if s.is_on(&valve(THEIRS)) {
                for e in [PUMP, MAIN] {
                    s.put(e, "off");
                }
            }
            s.put(&valve(THEIRS), "off");
            s.put(NEXT_OTHER, "off");
        }
        for e in [PUMP.to_string(), MAIN.to_string()]
            .into_iter()
            .chain((1..=zones).map(valve))
        {
            if !s.is_on(&e) {
                s.put(&e, "off");
            }
        }
        for e in s.cut.clone() {
            s.mend(&e);
        }
    }
    did.lock().unwrap().noisy_until = sim.now() + Duration::seconds(200);
    did.lock().unwrap().watering = false;
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = false)
        .unwrap();
    rt.block_on(async {
        let until = sim.now() + Duration::minutes(15);
        sim.until(until).await;
    });
    let mut bad = sim.s().bad.clone();
    let on = sim.s().on_now();
    if !on.is_empty() {
        bad.push(format!("still on at the end: {on:?}"));
    }
    let left = sim.store.list_active_shots().unwrap().len();
    if left > 0 {
        bad.push(format!("{left} shot records left"));
    }
    let shots = sim.shots();
    for z in 1..=zones {
        let mine: Vec<_> = shots.iter().filter(|s| s.zone_id == z).collect();
        let counted: f64 = mine.iter().map(|s| s.commanded_l).sum();
        let slab = sim.s().slabs[&z].clone();
        // A valve that opens but never reads on for its whole read-back counts as one that did not open.
        let unseen = mine.iter().filter(|s| s.status == "failed").count();
        let mut slack = mine.len() as f64 * 2.0 + 1.0 + unseen as f64 * 17.0;
        // Across a restart, or while a valve hangs, only the clock tells how long it was open, and a
        // clock set back a little cannot be told from one that was not.
        slack += did.lock().unwrap().back_s as f64;
        if counted < slab.given - slack * slab.flow_lps {
            bad.push(format!(
                "zone {z}: {counted:.2} L counted in {} shots, {:.2} L given",
                mine.len(),
                slab.given
            ));
        }
        seen.litres += slab.given;
    }
    seen.shots = shots.len() as u64;
    // However often the clock passes a timer's slot, it is given once.
    let times: Vec<_> = shots.iter().map(|s| s.at).collect();
    if let (true, Some(first), Some(last)) = (timers, times.iter().min(), times.iter().max()) {
        let (from, to) = (*first - Duration::hours(3), *last + Duration::hours(3));
        let slots = project_intents(&program, (6.0, 18.0), chrono_tz::UTC, from, to).unwrap();
        for z in 1..=zones {
            let given = (shots.iter())
                .filter(|s| s.zone_id == z && s.kind == "timer" && s.commanded_l > 0.0)
                .filter(|s| !s.reason.starts_with("It ran on"))
                .count();
            let asked = (slots.iter())
                .filter(|s| s.zone_id == z)
                .map(|s| format!("p:{z}:{}", s.at.format("%Y%m%dT%H%M")))
                .filter(|key| sim.store.has_timer_fired(key).unwrap())
                .count();
            if given > asked {
                bad.push(format!("zone {z}: {given} timer shots for {asked} slots"));
            }
        }
    }
    if sim.s().guard.is_some() && did.lock().unwrap().jumps == 0 {
        // What no daily limit holds is held by the time between two shots.
        for z in 1..=zones {
            let free = |s: &&crop_steering_store::models::ShotEvent| {
                s.zone_id == z
                    && !s.reason.starts_with("It ran on")
                    && s.commanded_l > 0.0
                    && (EXEMPT.contains(&s.kind.as_str()) || s.kind.starts_with("blind_copy"))
            };
            let at: Vec<_> = shots.iter().filter(free).collect();
            for w in at.windows(2) {
                if w[1].at - w[0].at < Duration::minutes(5) {
                    bad.push(format!(
                        "zone {z}: {} at {} and {} at {}",
                        w[0].kind, w[0].at, w[1].kind, w[1].at
                    ));
                }
            }
        }
    }
    if talk || !bad.is_empty() {
        let mut out = did.lock().unwrap().log.clone();
        out.extend(sim.s().writes.iter().map(|(at, w)| format!("{at}: > {w}")));
        out.extend(shots.iter().map(|s| {
            format!(
                "{}: = zone {} {} {} {} s {:.2} L ({})",
                s.at, s.zone_id, s.kind, s.status, s.duration_s, s.commanded_l, s.reason
            )
        }));
        if talk {
            // As they were made: a clock set back puts them out of order.
            println!("{}", out.join("\n"));
        }
    }
    if bad.is_empty() {
        Ok(seen)
    } else {
        Err(format!(
            "seed {seed} (poll {} s, {zones} zones, longest {longest} s, prime {prime} s): {}",
            sim.poll_s,
            bad.iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n    ")
        ))
    }
}

#[test]
fn no_random_day_floods_a_table() {
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(seed) = env("RANDOM_DAYS_SEED") {
        let done = day(seed, true).map(|s| s.shots);
        assert!(done.is_ok(), "{}", done.unwrap_err());
        return;
    }
    let secs = env("RANDOM_DAYS_SECS");
    let threads = env("RANDOM_DAYS_THREADS").unwrap_or(3);
    let first = env("RANDOM_DAYS_FROM").unwrap_or(1);
    let next = AtomicU64::new(first);
    let began = std::time::Instant::now();
    let failed = Mutex::new(Vec::new());
    let total = Mutex::new(Seen::default());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    let over = match secs {
                        Some(s) => began.elapsed().as_secs() >= s,
                        None => seed >= first + SEEDS,
                    };
                    if over || failed.lock().unwrap().len() >= 12 {
                        return;
                    }
                    let done = std::panic::catch_unwind(|| day(seed, false))
                        .unwrap_or_else(|_| Err(format!("seed {seed}: panicked")));
                    match done {
                        Ok(s) => {
                            let mut t = total.lock().unwrap();
                            t.shots += s.shots;
                            t.crashes += s.crashes;
                            t.litres += s.litres;
                        }
                        Err(e) => failed.lock().unwrap().push(e),
                    }
                }
            });
        }
    });
    let t = total.into_inner().unwrap();
    println!(
        "seeds {first} to {}: {} shots, {} crashes, {:.0} L, {:.0} s",
        next.into_inner().saturating_sub(threads + 1),
        t.shots,
        t.crashes,
        t.litres,
        began.elapsed().as_secs_f64()
    );
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
