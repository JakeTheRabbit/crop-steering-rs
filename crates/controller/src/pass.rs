//! One room's control pass: read, decide, act, and write down why.
use crate::gate::{self, OtherController, Unreadable};
use crate::monitors::{self, Asked, Watches};
use crate::state::{self, Around, Water};
use crate::sump::{self, SumpMemory};
use crate::turns::Turn;
use crate::{
    Controller, ControllerEvent, Io, actuator, ai, climate, manifold, plumbing, safety, sensing,
    watchdog,
};
use anyhow::Result;
use chrono::{DateTime, Duration, LocalResult, NaiveDate, TimeZone, Timelike, Utc};
use crop_steering_engine::decide::{ec_flush_goal, p1_stall};
use crop_steering_engine::learner::maintenance_from_p1;
use crop_steering_engine::{
    Decision, FullnessInput, FullnessStep, P1Shot, Phase, PhotoperiodState, PlannedIntent,
    ProbeStep, Reason, ReasonKind, StopReason, TimerProgram, TimerWindow, ZoneParams, ZoneSnapshot,
    compute_photoperiod, decide, fullness_step, next_shot_size, pick_sibling, project_intents,
    runoff, suggest_setpoints, usable_lights, validate_params, waiting_for, zone_demand_lph,
    zone_safety_status, zone_status_label,
};
use crop_steering_ha::HardwareBackend;
use crop_steering_store::models::{
    ControlMode, DecisionRecord, IrrigationMode, Room, RoomType, Zone,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use tracing::{error, info, warn};

/// A dead probe is given this long to come back before anything is watered without it.
const BLIND_GRACE_MIN: f64 = 15.0;
/// A timer slot that could not be given in this time is dropped.
const TIMER_OWED: Duration = Duration::minutes(15);
const EC_STEP: Duration = Duration::minutes(30);
/// A room switched back on within this long carries on where it was; later, it is a new crop.
const ROOM_RESUME: Duration = Duration::hours(24);
/// Lights-on seen this late is still the start of the day.
const DAY_START_H: f64 = 0.25;
const TELEMETRY_EVERY: Duration = Duration::minutes(5);
/// Overshoot mode: a shot's probes are read this long after it.
const FULLNESS_SETTLE_MIN: f64 = 10.0;

/// What a room keeps between passes. A restart starts it again.
pub(crate) struct Memory {
    watches: Watches,
    sump: SumpMemory,
    /// The last decided pass: the timer slots since then are owed.
    timer_since: Option<DateTime<Utc>>,
    owed: HashMap<u32, Owed>,
    /// In shadow, from when to when it would be running its shots.
    busy: Option<(DateTime<Utc>, DateTime<Utc>)>,
    /// A place in the queue for the hardware, kept until the next pass.
    waiting: Option<(HashSet<String>, Turn)>,
    telemetry_at: Option<DateTime<Utc>>,
}

impl Memory {
    pub fn new(now: DateTime<Utc>) -> Self {
        Self {
            watches: Watches::new(now),
            sump: SumpMemory::default(),
            timer_since: None,
            owed: HashMap::new(),
            busy: None,
            waiting: None,
            telemetry_at: None,
        }
    }
}

#[derive(Clone)]
struct Owed {
    slot: PlannedIntent,
    expires: DateTime<Utc>,
}

impl Owed {
    fn key(&self) -> String {
        let s = &self.slot;
        format!(
            "{}:{}:{}",
            s.program_id,
            s.zone_id,
            s.at.format("%Y%m%dT%H%M")
        )
    }

    fn of(program: &TimerProgram, room: &Room, slot: PlannedIntent) -> Owed {
        let late = slot.at + TIMER_OWED;
        let expires = window_end(program, room, slot.at).map_or(late, |end| late.min(end));
        Owed { slot, expires }
    }

    /// Bring the slot up to date with its program, which people change. -> why it is not given any more.
    fn over(
        &mut self,
        store: &crop_steering_store::Store,
        room: &Room,
        now: DateTime<Utc>,
    ) -> Result<Option<&'static str>> {
        let at = self.slot.at;
        let hours = (room.lights_on_hour, room.lights_off_hour);
        let programs = store.list_timers(&room.id)?;
        let still = programs
            .iter()
            .find(|p| p.id == self.slot.program_id)
            .zip(room.tz().ok())
            .and_then(|(p, tz)| {
                let slots = project_intents(p, hours, tz, at, at + Duration::microseconds(1));
                let mine = |s: &PlannedIntent| s.zone_id == self.slot.zone_id;
                Some(Owed::of(p, room, slots.ok()?.into_iter().find(mine)?))
            });
        let Some(still) = still else {
            return Ok(Some("its timer was changed or switched off meanwhile"));
        };
        *self = still;
        Ok((now >= self.expires).then_some("its timer slot was not given in time"))
    }
}

/// What one zone's pass came to.
#[derive(Clone)]
struct Decided {
    fire: bool,
    size_pct: f64,
    kind: String,
    text: String,
    engine_kind: ReasonKind,
    cap_exempt: bool,
    stall_now: u32,
    /// The zone's settings as this pass used them.
    p: ZoneParams,
    inputs: Option<ZoneSnapshot>,
    phase_before: Phase,
    phase: Phase,
    timer: Option<Owed>,
    blocked_by: Option<String>,
}

impl Decided {
    fn hold(&mut self, kind: &str, text: String) {
        self.fire = false;
        self.size_pct = 0.0;
        self.kind = kind.into();
        self.text = text;
        self.cap_exempt = false;
    }

    fn row(&self, room: &Room, zone: &Zone, at: DateTime<Utc>, outcome: &str) -> DecisionRecord {
        DecisionRecord {
            at,
            room_id: room.id.clone(),
            zone_id: zone.id,
            control_mode: room.control_mode,
            inputs: self.inputs.clone(),
            phase_before: self.phase_before,
            phase: zone.live.phase,
            p2_threshold: Some(self.p.p2_threshold),
            fire: self.fire,
            kind: self.kind.clone(),
            reason: self.text.clone(),
            size_pct: self.size_pct,
            duration_s: 0,
            litres: 0.0,
            blocked_by: self.blocked_by.clone(),
            outcome: outcome.into(),
        }
    }
}

fn kind_name(kind: ReasonKind) -> String {
    match serde_json::to_value(kind) {
        Ok(serde_json::Value::String(s)) => s,
        _ => format!("{kind:?}"),
    }
}

/// The shots a zone on a timer still gets from the engine, and those a sibling passes on as a rescue.
fn is_rescue_or_floor(kind: &str) -> bool {
    matches!(kind, "p3_emergency" | "watchdog" | "min_daily")
}

struct Snapshot<'a>(&'a dyn HardwareBackend);

impl Drop for Snapshot<'_> {
    fn drop(&mut self) {
        self.0.end_pass();
    }
}

fn logged(room_id: &str, what: &str, r: Result<()>) {
    if let Err(e) = r {
        error!(room = room_id, error = %format!("{e:#}"), "{what} failed");
    }
}

/// One pass. An error is this room's alone; whatever it had on is settled by the next one.
pub(crate) async fn run(
    ctl: &Controller,
    mem: &mut Memory,
    room_id: &str,
    sim_minutes: f64,
) -> Result<()> {
    let waiting = mem.waiting.take();
    let now = ctl.clock.now();
    let backend = ctl.room_backend(room_id);
    let io = Io {
        store: &ctl.store,
        backend: backend.as_ref(),
        clock: ctl.clock.as_ref(),
    };
    logged(
        room_id,
        "the interrupted shots",
        actuator::follow_clock_back(io, room_id),
    );
    if let Some((from, until)) = mem.busy.take()
        && (from..until).contains(&now)
        && backend.is_shadow()
    {
        mem.busy = Some((from, until));
        let _one = ctl.shared.sense.lock().await;
        tidy(ctl, io, room_id).await;
        ctl.store.update_room(room_id, |r| r.last_heartbeat = now)?;
        return Ok(());
    }
    // Taken now: a STOP ALL from here on keeps every shot of this pass off.
    let backend = ctl.room_backend(room_id);
    let decided = {
        let _one = ctl.shared.sense.lock().await;
        sense_and_decide(ctl, mem, backend.clone(), room_id, sim_minutes).await?
    };
    if let Some((room, zones, decided)) = decided {
        let io = Io {
            store: &ctl.store,
            backend: backend.as_ref(),
            clock: ctl.clock.as_ref(),
        };
        let day = room.last_reset_grow_day.clone();
        // A room marked live in a process started in shadow is in shadow too.
        if io.backend.is_demo() || !io.backend.is_shadow() {
            shoot(ctl, io, mem, waiting, &room, zones, decided).await?;
        } else {
            would_shoot(io, mem, &room, zones, decided)?;
        }
        let at = ctl.clock.now();
        let room = ctl.store.update_room(room_id, |r| r.last_heartbeat = at)?;
        if !io.backend.is_demo() {
            let zones = ctl.store.list_zones(room_id)?;
            let day = day.unwrap_or_default();
            logged(
                room_id,
                "the sump watch",
                sump::watch(io, &mut mem.sump, &room, &zones, &day).await,
            );
            ph_watch(ctl, &room).await;
        }
    }
    ctl.tell(ControllerEvent::StateUpdated {
        room_id: room_id.to_string(),
        at: ctl.clock.now().to_rfc3339(),
    });
    Ok(())
}

/// The pH watch takes minutes, so it runs beside the passes, holding the plumbing it uses.
async fn ph_watch(ctl: &Controller, room: &Room) {
    if room.control_mode != ControlMode::Live || !room.active {
        return;
    }
    if !room.manifold.ph_watch_enabled {
        // It moves nothing, so it takes no turn: it forgets what it saw, and a lock ends.
        let (backend, clock) = (ctl.room_backend(&room.id), ctl.clock.as_ref());
        let done = manifold::service_ph(&ctl.store, backend.as_ref(), clock, &room.id).await;
        return logged(&room.id, "the pH watch", done);
    }
    let Ok(entities) = gate::water_entities(&ctl.store, room) else {
        return;
    };
    let Some(turn) = ctl.shared.turns.now(false, entities.into_iter().collect()) else {
        return;
    };
    let (ctl, id) = (ctl.clone(), room.id.clone());
    tokio::spawn(async move {
        let _turn = turn;
        let backend = ctl.room_backend(&id);
        let done =
            manifold::service_ph(&ctl.store, backend.as_ref(), ctl.clock.as_ref(), &id).await;
        logged(&id, "the pH watch", done);
    });
}

type Plan = (Room, Vec<Zone>, BTreeMap<u32, Decided>);

/// Close what was left on, and let go of what is not this controller's: before every pass, and while a
/// room in shadow waits out a shot it only imagines.
async fn tidy(ctl: &Controller, io: Io<'_>, room_id: &str) {
    if !io.backend.is_demo() {
        let gate = &ctl.shared.gate;
        logged(
            room_id,
            "settling a shot",
            actuator::reconcile(io, gate, room_id).await,
        );
        logged(
            room_id,
            "the fault check",
            actuator::recover_faults(io, room_id).await,
        );
        logged(
            room_id,
            "the off sweep",
            actuator::sweep(io, gate, room_id).await,
        );
    }
    logged(
        room_id,
        "the manifold check",
        manifold::service_room(io.store, io.backend, io.clock, room_id).await,
    );
    logged(
        room_id,
        "the watchdog helper",
        watchdog::settle(io, room_id).await,
    );
    logged(
        room_id,
        "the CO2 limit",
        climate::enforce_climate_limits(io.store, io.backend, io.clock, room_id).await,
    );
    let gate = ctl.shared.gate.releasing(room_id);
    logged(
        room_id,
        "letting go of the climate",
        climate::release(io.store, gate.as_ref(), io.clock, room_id).await,
    );
}

async fn sense_and_decide(
    ctl: &Controller,
    mem: &mut Memory,
    backend: Arc<dyn HardwareBackend>,
    room_id: &str,
    sim_minutes: f64,
) -> Result<Option<Plan>> {
    let (store, clock) = (&ctl.store, ctl.clock.as_ref());
    let demo = backend.is_demo();
    // A snapshot would hide what a running shot must see, so there is none beside one.
    let mut readable = true;
    if !ctl.shared.turns.busy()
        && let Err(e) = backend.begin_pass().await
    {
        warn!(room = room_id, error = %format!("{e:#}"), "Home Assistant could not be read");
        readable = false;
    }
    let _snapshot = Snapshot(ctl.backend.as_ref());
    // Without the whole reading nothing is watered, but what is on can still be read by itself and closed.
    let io = Io {
        store,
        backend: backend.as_ref(),
        clock,
    };
    tidy(ctl, io, room_id).await;
    let backend: Arc<dyn HardwareBackend> = if readable {
        backend
    } else {
        Arc::new(Unreadable {
            shadow: backend.is_shadow(),
        })
    };
    let io = Io {
        store,
        backend: backend.as_ref(),
        clock,
    };

    let Some(mut room) = store.get_room(room_id)? else {
        return Ok(None);
    };
    let mut zones = store.list_zones(room_id)?;
    zones.sort_by_key(|z| z.id);
    let now = clock.now();
    if let Some(by) = state::follow_clock_back(&mut room, &mut zones, now) {
        warn!(
            room = room_id,
            seconds = by.num_seconds(),
            "the clock was set back: every wait moves with it"
        );
        mem.watches.shift(by);
    }
    for z in &mut zones {
        state::adopt(&mut z.live, now);
        if !room.options.max_run_latch {
            z.live.max_run_latched_at = None;
        }
    }

    let other = if demo {
        OtherController::Off
    } else {
        gate::other_controller(io.backend, &room).await
    };
    if room.control_mode == ControlMode::Live && !demo && other == OtherController::On {
        hand_back(ctl, io, &room).await?;
        return Ok(None);
    }

    room.last_heartbeat = now;
    let last_pass = room.runtime.last_pass_at.replace(now);
    if !room.active {
        // What climate control left running is let go of, once.
        let climate =
            climate::tick_room_climate(store, io.backend, clock, &mut room, now, sim_minutes).await;
        logged(room_id, "the climate loop", climate);
        idle(io, mem, &mut room, &mut zones, now)?;
        return Ok(None);
    }
    if let Some(off) = room.runtime.off_since.take()
        && !(Duration::zero()..ROOM_RESUME).contains(&(now - off))
    {
        info!(
            room = room_id,
            "the room was off for a day or more: a new run starts"
        );
        for z in &mut zones {
            z.live = state::fresh_run(now);
        }
    }

    sensing::feed_and_tank(io, &mut room).await;
    let light = sensing::climate_and_lights(io, &mut room).await;
    let Some(photo) = photoperiod(io, &mut room, light, now).await else {
        // Without the hours nothing can be decided, and a guess would start or end the day.
        mem.timer_since = None;
        // Its air needs no lights hours: only its CO2 and its lights do.
        let climate =
            climate::tick_room_climate(store, io.backend, clock, &mut room, now, sim_minutes).await;
        logged(room_id, "the climate loop", climate);
        let why = if room.room_type == RoomType::DryCure && room.tz().is_ok() {
            "a drying room is not watered"
        } else {
            "the room's lights hours or time zone cannot be used"
        };
        for z in &mut zones {
            z.live.blocked_by = Some(why.into());
            z.live.status_label = "Blocked".into();
            state::refresh_minutes(&mut z.live, now);
            store.upsert_zone(z)?;
        }
        store.upsert_room(&room)?;
        return Ok(None);
    };
    room.env.lights_on = photo.lights_on;
    if demo {
        demo_drift(&room, &mut zones, sim_minutes, last_pass, now);
    }
    let climate =
        climate::tick_room_climate(store, io.backend, clock, &mut room, now, sim_minutes).await;
    logged(room_id, "the climate loop", climate);
    roll_over(ctl, &mut room, &mut zones, &photo)?;
    // A process that was down at lights-on finds them on later: that is not the day's start.
    if photo.lights_just_on
        && photo
            .hours_since_lights_on
            .is_some_and(|h| h <= DAY_START_H)
    {
        room.runtime.day_seen_from_start = Some(photo.grow_day_key.clone());
    }
    room.prev_lights_on = Some(photo.lights_on);

    let uptime_min = if demo {
        180.0
    } else {
        mem.watches.uptime_min(now)
    };
    let mut readings = Vec::new();
    for z in &mut zones {
        let reading = if demo {
            sensing::ZoneReading::default()
        } else {
            sensing::zone(io, z).await
        };
        if reading.blind.is_some() {
            z.live.vwc = None;
        }
        readings.push(reading);
    }
    let average =
        (room.options.steer_on_room_average && !demo).then(|| state::room_average(&zones));
    let room_shot_at = average.and_then(|_| {
        let on = zones.iter().filter(|z| z.enabled);
        on.filter_map(|z| z.live.last_shot_at).max()
    });
    let around = Around {
        photo: &photo,
        room_shot_at,
        feed_ec: sensing::feed_ec_known(&room, now),
        uptime_min,
        now,
    };
    let mut decided: BTreeMap<u32, Decided> = BTreeMap::new();
    let mut healthy: Vec<(u32, f64)> = Vec::new();
    let mut blind: Vec<(usize, sensing::ProbeTrouble)> = Vec::new();
    for (i, (z, mut reading)) in zones.iter_mut().zip(readings).enumerate() {
        for note in &reading.notes {
            monitors::alert(
                io,
                &room,
                note.code,
                Some(z.id),
                "Probe unit not accepted",
                &note.message,
            )
            .await;
        }
        if reading.notes.is_empty() {
            monitors::clear(io, &room, "CS-503", Some(z.id));
        }
        let mut follows = None;
        match average {
            Some((Some(vwc), ec)) => {
                state::steer_on(&mut z.live, Some((vwc, ec)));
                follows = reading.blind.take();
            }
            // With no reading in the whole room every zone goes on without one.
            Some((None, _)) => {
                (z.live.own_vwc, z.live.own_ec) = (z.live.vwc.take(), z.live.ec);
            }
            None => state::steer_on(&mut z.live, None),
        }
        match (z.live.vwc, reading.blind) {
            (Some(vwc), None) => {
                let d = seen(io, mem, &room, z, vwc, &around).await;
                if let Some(why) = &follows {
                    let words = format!("{}: {}", z.name, why.message);
                    let title = "The zone's own probe is out: it follows the room's average";
                    monitors::alert(io, &room, why.code, Some(z.id), title, words).await;
                }
                if average.is_some() {
                    clear_blind(io, &room, z.id, follows.map(|why| why.code));
                }
                // One that gets no shots asks for the same one on every pass, and its copy would too.
                if z.enabled && !z.manual_override && z.live.start_failures == 0 {
                    healthy.push((z.id, d.p.p1_target));
                }
                decided.insert(z.id, d);
            }
            (_, why) => {
                z.live.vwc = None;
                blind.push((
                    i,
                    why.unwrap_or(sensing::ProbeTrouble {
                        code: "CS-102",
                        message: "the zone gives no moisture reading.".into(),
                    }),
                ));
            }
        }
    }
    let shut_drains: HashSet<u32> = zones
        .iter()
        .filter(|z| z.live.backed_up)
        .map(|z| z.id)
        .collect();
    for (i, why) in blind {
        let z = &mut zones[i];
        let d = without_probe(&room, z, &photo, &healthy, &decided, &shut_drains, now);
        let message = format!("{}: {}", z.name, why.message);
        monitors::alert(
            io,
            &room,
            why.code,
            Some(z.id),
            "The zone is watered without its probe",
            message,
        )
        .await;
        clear_blind(io, &room, z.id, Some(why.code));
        decided.insert(z.id, d);
    }
    timers(io, mem, &room, &zones, &mut decided, now)?;

    let around = plumbing::look(io, &room).await?;
    for z in &mut zones {
        let Some(d) = decided.get_mut(&z.id) else {
            continue;
        };
        judge(io, &room, z, d, &photo, &around).await?;
        if !readable {
            let why = Some("Home Assistant could not be read in this pass".to_string());
            z.live.blocked_by.clone_from(&why);
            d.blocked_by = why;
        }
    }
    if !demo {
        monitors::outliers(io, &room, &zones).await;
        mem.watches
            .deadhead(io, &room, &zones, ctl.shared.turns.busy())
            .await;
        mem.watches.idle(io, &room, &zones, &photo).await;
        let asked: Vec<Asked> = decided
            .iter()
            .filter(|(_, d)| d.fire)
            .map(|(id, d)| Asked {
                zone_id: *id,
                held: d.blocked_by.clone(),
                by_person: !room.watering_enabled
                    || (zones.iter()).any(|z| z.id == *id && (!z.enabled || z.manual_override)),
            })
            .collect();
        mem.watches.held(io, &room, &zones, &asked).await;
        mem.watches.others(io, &room, &around).await;
    }
    logged(
        room_id,
        "the alert rules",
        monitors::rules(io, &room, &zones).await,
    );

    let due = mem
        .telemetry_at
        .is_none_or(|t| t > now || now - t >= TELEMETRY_EVERY);
    if due || sim_minutes >= 5.0 {
        mem.telemetry_at = Some(now);
        for z in &zones {
            let (vwc, ec) = z.live.own_reading();
            store.append_telemetry(
                room_id,
                z.id,
                now,
                vwc,
                ec,
                room.env.feed_ec,
                z.live.phase,
                room.env.lights_on,
            )?;
        }
    }
    for z in &zones {
        store.upsert_zone(z)?;
    }
    store.upsert_room(&room)?;
    let held: Vec<DecisionRecord> = zones
        .iter()
        .filter_map(|z| Some((z, decided.get(&z.id)?)))
        .filter(|(_, d)| !d.fire || d.blocked_by.is_some())
        .map(|(z, d)| d.row(&room, z, now, if d.fire { "held" } else { "idle" }))
        .collect();
    store.log_decisions(&held)?;
    decided.retain(|_, d| d.fire && d.blocked_by.is_none());
    // What anybody changed while this pass read is in the store only.
    let Some(room) = store.get_room(room_id)? else {
        return Ok(None);
    };
    Ok(Some((room, store.list_zones(room_id)?, decided)))
}

/// The other controller was switched on: what this one opened is closed, and it only watches again.
async fn hand_back(ctl: &Controller, io: Io<'_>, room: &Room) -> Result<()> {
    let why = "The other controller of this room was switched on";
    warn!(room = %room.id, "{why}: back to shadow");
    // First: from here on nothing passes but the closing of what this controller opened. The other one
    // may be watering through the same pump and valves already.
    ctl.store
        .set_control_mode(&room.id, ControlMode::Shadow, why)?;
    let closed = ctl.stop_own(&room.id, why).await;
    // Through the controller's own backend: a room in shadow tells nobody.
    let tell = Io {
        backend: ctl.backend.as_ref(),
        ..io
    };
    monitors::alert(
        tell,
        room,
        "CS-609",
        None,
        "Two controllers for this room",
        format!(
            "{why}. This one closed what it had opened itself, switched its watering off and is back in shadow: it \
             waters nothing until a person makes it live again."
        ),
    )
    .await;
    closed?;
    let gate = ctl.shared.gate.releasing(&room.id);
    climate::release(&ctl.store, gate.as_ref(), io.clock, &room.id).await
}

/// A room with nothing growing: no shots, no alerts.
fn idle(
    io: Io<'_>,
    mem: &mut Memory,
    room: &mut Room,
    zones: &mut [Zone],
    now: DateTime<Utc>,
) -> Result<()> {
    mem.timer_since = None;
    mem.owed.clear();
    mem.watches.room_off(now);
    if room.runtime.off_since.is_none() {
        room.runtime.off_since = Some(now);
        let stuck = (io.store.list_active_sequences()?.iter())
            .any(|r| r.room_id == room.id && !r.left.is_empty());
        for a in io.store.list_alerts(true)? {
            // A fault, a leak or hardware that may still run is not over because the room is.
            let lasts = match a.code.as_str() {
                "CS-301" | "CS-308" | "CS-309" => true,
                manifold::LEAK_CODE | climate::CO2_CODE | climate::LET_GO_CODE => true,
                "CS-801" | "CS-806" => stuck,
                _ => false,
            };
            if a.room_id.as_deref() == Some(&room.id) && !lasts {
                io.store
                    .clear_alert(now, &a.code, Some(&room.id), a.zone_id)?;
            }
        }
    }
    for z in zones {
        z.live.status_label = "Room off".into();
        z.live.blocked_by = Some("Room is off (nothing growing)".into());
        io.store.upsert_zone(z)?;
    }
    io.store.upsert_room(room)
}

/// The room's day, or None when its time zone or its hours cannot be used.
async fn photoperiod(
    io: Io<'_>,
    room: &mut Room,
    light: Option<bool>,
    now: DateTime<Utc>,
) -> Option<PhotoperiodState> {
    let tz = room.tz();
    match &tz {
        Ok(_) => monitors::clear(io, room, "CS-405", None),
        Err(e) => {
            let words =
                format!("{e}. Nothing is watered until the room has a time zone that exists.");
            monitors::alert(
                io,
                room,
                "CS-405",
                None,
                "The room's time zone cannot be used",
                words,
            )
            .await;
        }
    }
    if usable_lights(room.lights_on_hour, room.lights_off_hour).is_none() {
        if room.room_type == RoomType::DryCure {
            // Nothing grows there: it has no lights to give hours.
            monitors::clear(io, room, "CS-401", None);
            return None;
        }
        let words = "Lights on and lights off must be two different hours from 0 to 24. Nothing is watered until \
                     they are.";
        monitors::alert(
            io,
            room,
            "CS-401",
            None,
            "The lights hours cannot be used",
            words,
        )
        .await;
        return None;
    }
    monitors::clear(io, room, "CS-401", None);
    let (on, off) = (room.lights_on_hour, room.lights_off_hour);
    let mut photo = compute_photoperiod(now, tz.ok()?, on, off, light, room.prev_lights_on, None);
    if io.backend.is_demo() {
        // The demo's light has its own switch.
        photo.lights_on = room.env.lights_on;
        photo.lights_just_on = photo.lights_on && room.prev_lights_on == Some(false);
    }
    Some(photo)
}

/// The demo's slabs dry by themselves, at the speed it is asked to run.
fn demo_drift(
    room: &Room,
    zones: &mut [Zone],
    minutes: f64,
    last: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) {
    let real = last.map_or(0.0, |t| state::minutes(t, now)).min(minutes);
    let skipped = Duration::milliseconds(((minutes - real) * 60_000.0) as i64);
    for z in zones {
        state::shift(&mut z.live, -skipped);
        let drop = if room.env.lights_on { 1.45 } else { 0.75 } * minutes / 60.0;
        z.live.vwc = z.live.vwc.map(|v| (v - drop).max(25.0));
        z.live.ec = z.live.ec.map(|v| (v + drop * 0.045).min(12.0));
    }
}

/// Whether this controller has run the room since the lights-on that began the current grow-day. A drying
/// room has no lights and no day.
pub(crate) fn day_is_known(room: &Room, now: DateTime<Utc>) -> Result<bool> {
    let (on, off) = (room.lights_on_hour, room.lights_off_hour);
    if room.room_type == RoomType::DryCure && usable_lights(on, off).is_none() {
        return Ok(true);
    }
    let tz = room.tz().map_err(anyhow::Error::msg)?;
    let photo = compute_photoperiod(now, tz, on, off, None, None, None);
    Ok(room.runtime.day_seen_from_start == Some(photo.grow_day_key))
}

/// Once per grow-day, for the room: its day count and an armed plan's next stage.
fn roll_over(
    ctl: &Controller,
    room: &mut Room,
    zones: &mut [Zone],
    photo: &PhotoperiodState,
) -> Result<()> {
    let day = |s: &str| s.parse::<NaiveDate>().ok();
    let Some(today) = day(&photo.grow_day_key).filter(|_| photo.lights_on) else {
        return Ok(());
    };
    let Some(last) = room.last_reset_grow_day.as_deref().and_then(day) else {
        room.last_reset_grow_day = Some(photo.grow_day_key.clone());
        return Ok(());
    };
    if last >= today {
        return Ok(());
    }
    room.last_reset_grow_day = Some(photo.grow_day_key.clone());
    room.grow_day = room
        .grow_day
        .saturating_add((today - last).num_days() as u32);
    info!(room = %room.id, day = %photo.grow_day_key, "a new grow-day");
    if let Some(plan) = ctl.store.get_plan(&room.id)?
        && plan.armed
        && let Some(stage) = plan
            .stages
            .iter()
            .find(|s| (s.start_day..=s.end_day).contains(&room.grow_day))
        && stage.name != room.grow_stage
    {
        room.grow_stage.clone_from(&stage.name);
        room.steering_mode = stage.steering;
        for z in zones {
            z.params.p1_target = stage.p1_target;
            z.params.p2_threshold = stage.p2_threshold;
            z.params.dryback_target = stage.dryback_target;
            z.params.ec_target_p2 = stage.ec_target_p2;
            z.params.p2_shot_size = stage.p2_shot_size;
            z.params = validate_params(&z.params).params;
        }
    }
    Ok(())
}

fn clear_blind(io: Io<'_>, room: &Room, zone_id: u32, but: Option<&str>) {
    for code in ["CS-101", "CS-102", "CS-103", "CS-603"] {
        if but != Some(code) {
            monitors::clear(io, room, code, Some(zone_id));
        }
    }
}

/// A zone with a moisture reading: what the engine says, on the state it carries.
async fn seen(
    io: Io<'_>,
    mem: &mut Memory,
    room: &Room,
    z: &mut Zone,
    vwc: f64,
    around: &Around<'_>,
) -> Decided {
    let (photo, now) = (around.photo, around.now);
    let day = photo.grow_day_key.as_str();
    if z.live.blind_since.take().is_some() {
        clear_blind(io, room, z.id, None);
    }
    if state::starts_day(&z.live, photo) {
        // Yesterday's EC steer must not shape the pass that starts the day.
        (z.live.ec_offset, z.live.last_ec_steer) = (0.0, None);
    }
    sensing::take_reading(z, vwc, now);
    let phase_before = z.live.phase;
    let mut snap = state::snapshot(z, vwc, around);
    let mut p = state::params(z, z.live.ec.is_some());
    let ceiling = p.p1_target.min(p.field_capacity);
    if z.live.phase == Phase::P1 && vwc >= ceiling {
        z.live.p1_reached = true;
    }
    // What watches the zone itself keeps its own probe: an average hides one dry or flooded table.
    let own = z.live.own_reading().0;
    if let (false, Some(own)) = (io.backend.is_demo(), own) {
        mem.watches.backup(io, room, z, own).await;
    }
    snap.backed_up = z.live.backed_up;
    if z.live.backed_up {
        p.min_daily_volume = 0.0;
    }
    let stall_now = if z.live.phase == Phase::P1 {
        p1_stall(&snap, &p)
    } else {
        0
    };
    if matches!(z.live.phase, Phase::P2 | Phase::P3)
        && let Some(stall) = state::stall_today(&z.live, day)
    {
        p.p2_threshold = p.p2_threshold.min(stall.rewater);
    }
    if let Some(own) = own {
        monitors::judge_rescue(io, room, z, own, false).await;
    }
    if z.live.ec.is_none() {
        let words = format!(
            "{} has no usable EC reading. Its shots go on, on the moisture alone, and salt that builds up is not \
             seen or flushed.",
            z.name
        );
        monitors::alert(
            io,
            room,
            "CS-104",
            Some(z.id),
            "Zone EC not available",
            words,
        )
        .await;
    } else {
        monitors::clear(io, room, "CS-104", Some(z.id));
    }

    if room.options.overshoot
        && z.live.phase == Phase::P2
        && let Some(band) = maintenance_from_p1(
            z.live.p1_day_peak,
            Some(vwc),
            z.live.shot_gain,
            Some(p.p2_shot_size),
            Some(p.p3_emergency_floor),
        )
        && let Some(rewater) = band.rewater
    {
        p.p2_threshold = rewater;
    }
    let mut d = decide(&snap, &p);
    if d.fire && !d.reason.cap_exempt && safety::budget_spent(z, p.max_daily_volume) {
        // Asked again as with the budget spent: the watchdog, or P1 done at its ceiling, may still act.
        snap.daily_vol = snap.daily_vol.max(p.max_daily_volume);
        d = decide(&snap, &p);
    }
    if room.options.overshoot && z.live.phase == Phase::P1 {
        d = to_full(room, z, &snap, &p, d, now);
    }

    let flushed = d.fire
        && matches!(
            d.reason.kind,
            ReasonKind::FlushHighEc
                | ReasonKind::P0EcFlush
                | ReasonKind::P2Rescue
                | ReasonKind::P2Dilute
        );
    let done = snap
        .ec_settled
        .zip(ec_flush_goal(&snap, &p))
        .is_some_and(|(ec, goal)| ec <= goal);
    z.live.ec_flushing = p.ec_flush_target > 0.0 && (z.live.ec_flushing || flushed) && !done;

    let mut shown = snap.clone();
    if d.phase != z.live.phase {
        info!(room = %room.id, zone = z.id, from = %z.live.phase, to = %d.phase, why = %d.reason.text, "phase");
        state::change_phase(z, d.phase, day, now, Some((&snap, &p)));
        (shown.phase, shown.phase_minutes) = (d.phase, 0.0);
        if d.phase == Phase::P0 {
            shown.peak_vwc = vwc;
        }
        if d.phase == Phase::P1 {
            shown.shot_count = 0;
        }
    }
    z.live.waiting_for = waiting_for(&shown, &p);
    let next = next_shot_size(&shown, &p);
    z.live.next_shot_pct = (next * 10.0).round() / 10.0;

    if p.stacking_on
        && z.live.phase == Phase::P2
        && p.ec_target_p2 > 0.0
        && snap.ec.is_some()
        && let Some(ec) = snap.ec_smooth
        && z.live
            .last_ec_steer
            .is_none_or(|t| now - t >= EC_STEP || t > now)
    {
        z.live.ec_offset =
            state::step_ec_offset(z.live.ec_offset, ec, p.ec_target_p2, z.params.p2_threshold);
        z.live.last_ec_steer = Some(now);
    }
    state::tick_gain(&mut z.live, vwc, p.field_capacity, now);
    if z.live.p1_wetup_readings.len() >= 4 {
        let step = room.setpoint_max_step_per_day;
        let readings = &z.live.p1_wetup_readings;
        z.live.last_suggestion = Some(suggest_setpoints(
            &z.params,
            readings,
            room.steering_mode,
            step,
        ));
    }
    Decided {
        fire: d.fire,
        size_pct: d.size_pct,
        kind: kind_name(d.reason.kind),
        text: d.reason.text,
        engine_kind: d.reason.kind,
        cap_exempt: d.reason.cap_exempt,
        stall_now,
        p,
        inputs: Some(snap),
        phase_before,
        phase: z.live.phase,
        timer: None,
        blocked_by: None,
    }
}

fn probe_steps(z: &Zone) -> Vec<ProbeStep> {
    z.probes
        .iter()
        .filter(|p| p.kind == "vwc" && p.healthy)
        .map(|p| ProbeStep {
            entity_id: p.entity_id.clone(),
            before: p.last_value,
            after: None,
        })
        .collect()
}

/// Overshoot mode: P1 runs until the slabs stop taking water, then a set amount past that. Lights-off,
/// a new day, the EC blocks and the drowning limit stay the engine's.
fn to_full(
    room: &Room,
    z: &mut Zone,
    s: &ZoneSnapshot,
    p: &ZoneParams,
    d: Decision,
    now: DateTime<Utc>,
) -> Decision {
    let live = &mut z.live;
    if live.minutes_since_shot >= FULLNESS_SETTLE_MIN
        && let Some(mut shot) = live.fullness_pending.take()
    {
        for step in &mut shot.probes {
            step.after = z
                .probes
                .iter()
                .find(|q| q.entity_id == step.entity_id && q.healthy)
                .and_then(|q| q.last_value);
        }
        live.fullness_shots.push(shot);
    }
    let engines = matches!(d.phase, Phase::P0 | Phase::P3)
        || matches!(
            d.reason.kind,
            ReasonKind::BlockHighEc
                | ReasonKind::HoldHighEc
                | ReasonKind::FlushHighEc
                | ReasonKind::BlockDailyCap
        )
        || s.vwc >= p.drown_ceiling;
    if engines {
        return d;
    }
    let hold = |phase: Phase, text: String| Decision {
        phase,
        fire: false,
        size_pct: 0.0,
        reason: Reason::new(text, ReasonKind::Idle, false),
        ..d.clone()
    };
    if live.fullness_pending.is_some() {
        return hold(Phase::P1, "OVERSHOOT: the last shot is settling".into());
    }
    let substrate_l = f64::from(z.plant_count) * z.substrate_l_per_plant;
    let mut cfg = room.options.fullness;
    cfg.enabled = true;
    if cfg.max_p1_litres <= 0.0 {
        cfg.max_p1_litres = p.max_daily_volume;
    }
    let ramp_pct = next_shot_size(s, p);
    let measured =
        sensing::mapped(&room.hardware.sump_power_entity) && room.runtime.sump.checked_at.is_some();
    let secs = |t: DateTime<Utc>| t.timestamp_millis() as f64 / 1000.0;
    let runoff_seen = live
        .phase_started_at
        .filter(|_| measured)
        .map(|t| runoff::runs_between(&room.runoff, secs(t), secs(now)) > 0);
    let input = FullnessInput {
        shots: &live.fullness_shots,
        substrate_l,
        next_ramp_l: ramp_pct / 100.0 * substrate_l,
        runoff_seen,
        backed_up: s.backed_up,
    };
    let waits = !live.fullness_shots.is_empty() && s.minutes_since_shot < p.p1_time_between_min;
    let shot = |size_pct: f64, text: String, kind: ReasonKind| {
        if waits {
            let left = p.p1_time_between_min - s.minutes_since_shot;
            return hold(Phase::P1, format!("OVERSHOOT: next shot in {left:.0} min"));
        }
        Decision {
            phase: Phase::P1,
            fire: true,
            size_pct,
            reason: Reason::new(text, kind, kind.is_cap_exempt()),
            ..d.clone()
        }
    };
    match fullness_step(&input, &cfg) {
        FullnessStep::KeepRamping => shot(
            ramp_pct,
            "OVERSHOOT ramp: still taking water".into(),
            ReasonKind::P1Ramp,
        ),
        FullnessStep::Overshoot { size_pct, .. } => shot(
            size_pct,
            "OVERSHOOT: full, watering past it".into(),
            ReasonKind::P1Extra,
        ),
        FullnessStep::Done {
            p1_peak,
            runoff_confirmed,
        } => {
            live.p1_day_peak = Some(p1_peak);
            let seen = if runoff_confirmed {
                "runoff seen"
            } else {
                "no runoff seen"
            };
            hold(
                Phase::P2,
                format!("OVERSHOOT done at {p1_peak:.1} %, {seen}"),
            )
        }
        FullnessStep::Stop {
            reason: StopReason::Off | StopReason::BadInput | StopReason::ProbeMissing,
            ..
        } => d,
        FullnessStep::Stop { reason, p1_peak } => {
            live.p1_day_peak = p1_peak.or(live.p1_day_peak);
            hold(Phase::P2, format!("OVERSHOOT stopped: {reason:?}"))
        }
    }
}

/// A zone that copies another gets no second shot sooner: the other one's may not have run, and then it
/// asks again on the next pass.
const COPY_GAP_MIN: f64 = 5.0;

/// A zone without a reading: the clock's phase changes, then what a sibling gets, or a slow schedule,
/// and its daily minimum.
fn without_probe(
    room: &Room,
    z: &mut Zone,
    photo: &PhotoperiodState,
    healthy: &[(u32, f64)],
    decided: &BTreeMap<u32, Decided>,
    shut_drains: &HashSet<u32>,
    now: DateTime<Utc>,
) -> Decided {
    let p = state::params(z, false);
    let phase_before = z.live.phase;
    z.live.waiting_for.clear();
    state::refresh_minutes(&mut z.live, now);
    if let Some((to, why)) = state::blind_transition(&z.live, &p, photo) {
        info!(room = %room.id, zone = z.id, from = %phase_before, to = %to, %why, "phase");
        state::change_phase(z, to, &photo.grow_day_key, now, None);
    }
    let phase = z.live.phase;
    let live = &mut z.live;
    let out_min = state::minutes(*live.blind_since.get_or_insert(now), now);
    let mut d = Decided {
        fire: false,
        size_pct: 0.0,
        kind: "blind_wait".into(),
        text: format!("no moisture reading for {out_min:.0} min: waiting {BLIND_GRACE_MIN:.0} min"),
        engine_kind: ReasonKind::Idle,
        cap_exempt: false,
        stall_now: 0,
        p: p.clone(),
        inputs: None,
        phase_before,
        phase,
        timer: None,
        blocked_by: None,
    };
    if live.last_reading_at.is_none() {
        // Nothing is known about this zone: it may stand full of water.
        d.text = "no moisture reading yet: nothing is watered before the first one".into();
        return d;
    }
    if out_min < BLIND_GRACE_MIN {
        return d;
    }
    let since = live.minutes_since_shot;
    let floor_due = state::floor_due(&p, photo);
    let sibling = pick_sibling(p.p1_target, healthy).and_then(|id| Some((id, decided.get(&id)?)));
    match &sibling {
        Some((id, s)) => {
            let rescue = is_rescue_or_floor(&s.kind);
            if s.fire
                && s.kind == "min_daily"
                && p.min_daily_volume > 0.0
                && live.daily_vol_l >= floor_due
            {
                d.hold(
                    "blind_copy",
                    format!("COPY zone {id} skips its daily minimum: this zone has its share"),
                );
            } else if s.fire
                && (since < COPY_GAP_MIN
                    || !rescue
                        && live.last_shot_kind == "min_daily"
                        && since < p.p2_min_interval_min)
            {
                d.hold(
                    "blind_copy",
                    format!("COPY zone {id} waits: last shot {since:.0} min ago"),
                );
            } else {
                (d.fire, d.size_pct) = (s.fire, s.size_pct);
                d.kind = if rescue {
                    "blind_copy_rescue"
                } else {
                    "blind_copy"
                }
                .into();
                d.text = format!("COPY zone {id} (no moisture reading)");
            }
        }
        None => {
            d.fire = photo.lights_on
                && matches!(live.phase, Phase::P1 | Phase::P2)
                && since >= room.options.blind_fallback_min;
            d.size_pct = p.p2_shot_size;
            d.kind = "blind_fallback".into();
            d.text = "FALLBACK schedule (no moisture reading)".into();
        }
    }
    let drains =
        !shut_drains.contains(&z.id) && !sibling.is_some_and(|(id, _)| shut_drains.contains(&id));
    if !d.fire
        && p.min_daily_volume > 0.0
        && photo.lights_on
        && live.phase != Phase::P0
        && drains
        && live.daily_vol_l < floor_due
        && since >= p.p2_min_interval_min
    {
        (d.fire, d.size_pct, d.kind) = (true, p.p2_shot_size, "min_daily".into());
        d.text = format!(
            "MIN-DAILY {:.1} of {floor_due:.1} L due (no moisture reading)",
            live.daily_vol_l
        );
    }
    d
}

/// When the program window a slot belongs to ends.
fn window_end(program: &TimerProgram, room: &Room, at: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let clock = |s: &str| {
        let (h, m) = s.split_once(':')?;
        Some(h.trim().parse::<f64>().ok()? * 60.0 + m.trim().parse::<f64>().ok()?)
    };
    let (on, off) = (room.lights_on_hour * 60.0, room.lights_off_hour * 60.0);
    let (from, to) = match &program.window {
        TimerWindow::All => return None,
        TimerWindow::LightsOn => (on, off),
        TimerWindow::LightsOff => (off, on),
        TimerWindow::Custom { from, to } => (clock(from)?, clock(to)?),
    };
    let tz = room.tz().ok()?;
    let local = at.with_timezone(&tz).naive_local();
    let length = Some((to - from).rem_euclid(1440.0))
        .filter(|l| *l > 0.0)
        .unwrap_or(1440.0);
    let into = (f64::from(local.num_seconds_from_midnight()) / 60.0 - from).rem_euclid(1440.0);
    let end = local + Duration::seconds(((length - into) * 60.0) as i64);
    match tz.from_local_datetime(&end) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t.with_timezone(&Utc)),
        LocalResult::None => None,
    }
}

/// Zones watered by a timer: of the engine's shots only the rescues and the daily minimum, and the
/// latest slot due since the last pass.
fn timers(
    io: Io<'_>,
    mem: &mut Memory,
    room: &Room,
    zones: &[Zone],
    decided: &mut BTreeMap<u32, Decided>,
    now: DateTime<Utc>,
) -> Result<()> {
    let since = mem.timer_since.replace(now);
    let on_timer = |id: u32| {
        zones
            .iter()
            .any(|z| z.id == id && z.irrigation_mode == IrrigationMode::Timer)
    };
    mem.owed.retain(|id, _| on_timer(*id));
    if let (Some(since), Ok(tz)) = (since, room.tz()) {
        let tick = Duration::microseconds(1); // the projection is [start, end), this is (since, now]
        for program in io.store.list_timers(&room.id)? {
            let hours = (room.lights_on_hour, room.lights_off_hour);
            let slots = match project_intents(&program, hours, tz, since + tick, now + tick) {
                Ok(slots) => slots,
                Err(e) => {
                    warn!(room = %room.id, program = %program.name, error = %e, "a timer program cannot be used");
                    continue;
                }
            };
            for slot in slots.into_iter().filter(|s| on_timer(s.zone_id)) {
                let owed = Owed::of(&program, room, slot);
                // A clock set back must not give the same slot twice.
                let newer = mem
                    .owed
                    .get(&owed.slot.zone_id)
                    .is_none_or(|o| o.slot.at <= owed.slot.at);
                if newer && !io.store.has_timer_fired(&owed.key())? {
                    mem.owed.insert(owed.slot.zone_id, owed);
                }
            }
        }
    }
    for (id, mut owed) in std::mem::take(&mut mem.owed) {
        match owed.over(io.store, room, now)? {
            Some(why) => {
                warn!(room = %room.id, zone = id, at = %owed.slot.at, "a slot is not given: {why}")
            }
            None => _ = mem.owed.insert(id, owed),
        }
    }
    for z in zones
        .iter()
        .filter(|z| z.irrigation_mode == IrrigationMode::Timer)
    {
        let Some(d) = decided.get_mut(&z.id) else {
            continue;
        };
        if d.fire && !is_rescue_or_floor(&d.kind) && d.kind != "blind_copy_rescue" {
            let kind = d.kind.clone();
            d.hold(
                "mode_timer",
                format!("TIMER: the engine's {kind} shot is not given"),
            );
        }
        if !d.fire
            && let Some(owed) = mem.owed.remove(&z.id)
        {
            let substrate = z.total_substrate_l();
            d.fire = true;
            d.size_pct = if substrate > 0.0 {
                owed.slot.duration_s * z.flow_lps() / substrate * 100.0
            } else {
                0.0
            };
            d.kind = "timer".into();
            d.text = format!("Timer program '{}'", owed.slot.program_name);
            d.cap_exempt = false;
            d.timer = Some(owed);
        }
    }
    Ok(())
}

/// What stops the shot, and what the room's page shows.
async fn judge(
    io: Io<'_>,
    room: &Room,
    z: &mut Zone,
    d: &mut Decided,
    photo: &PhotoperiodState,
    around: &plumbing::Around,
) -> Result<()> {
    let blind = z.live.vwc.is_none();
    if blind && d.fire && z.live.daily_vol_l >= d.p.max_daily_volume {
        // Whatever the sibling's shot was, this zone's own budget holds it.
        let text = format!(
            "BLOCK daily-cap {:.0}/{:.0}L (no moisture reading)",
            z.live.daily_vol_l, d.p.max_daily_volume
        );
        d.hold("block_daily_cap", text);
    }
    let report =
        safety::before_shot(io, room, z, if d.fire { &d.kind } else { "" }, around).await?;
    z.live.blocked_by.clone_from(&report.blocked_by);
    if d.fire {
        d.blocked_by.clone_from(&report.blocked_by);
    }

    let mut capped = d.kind == "block_daily_cap" || d.text.contains("daily-cap");
    if d.fire && d.blocked_by.is_none() {
        let asked = d.timer.as_ref().map(|t| t.slot.duration_s);
        if let Err((code, words)) =
            safety::size_shot(room, &with_params(z, &d.p), d.size_pct, asked, d.cap_exempt)
        {
            capped |= code == "CS-205";
            if code != "CS-205" {
                monitors::alert(
                    io,
                    room,
                    code,
                    Some(z.id),
                    "No shot can be made",
                    words.clone(),
                )
                .await;
            }
            d.blocked_by = Some(words);
        }
    }
    if capped {
        let words = format!(
            "{} has had its {:.1} L for today: {}",
            z.name, z.live.daily_vol_l, d.text
        );
        monitors::alert(
            io,
            room,
            "CS-205",
            Some(z.id),
            "Daily water limit reached",
            words,
        )
        .await;
    } else {
        monitors::clear(io, room, "CS-205", Some(z.id));
    }
    if !d.fire && d.text.contains("BLOCK") && !capped {
        let words = format!(
            "The EC of {} is above its limit and a flush cannot bring it down now, so no shot runs, rescues \
             included. Check the feed EC and the EC probe. ({})",
            z.name, d.text
        );
        monitors::alert(
            io,
            room,
            "CS-206",
            Some(z.id),
            "Zone EC too high, no shots",
            words,
        )
        .await;
    } else {
        monitors::clear(io, room, "CS-206", Some(z.id));
    }
    let since = z.live.minutes_since_shot;
    if let (Some(vwc), Some(block)) = (z.live.vwc, &d.blocked_by)
        && photo.lights_on
        && d.p.watchdog_hours > 0.0
        && since > d.p.watchdog_hours * 60.0
        && vwc < d.p.p2_threshold
    {
        let had = if safety::never_watered(since) {
            "has not been watered".into()
        } else {
            format!("has had no shot for {:.1} h", since / 60.0)
        };
        let words = format!(
            "{} reads {vwc:.0} %, below its re-water point of {:.0} %, and {had}. Blocked by: {block}",
            z.name, d.p.p2_threshold
        );
        monitors::alert(
            io,
            room,
            "CS-207",
            Some(z.id),
            "Dry zone, all shots blocked",
            words,
        )
        .await;
    } else {
        monitors::clear(io, room, "CS-207", Some(z.id));
    }

    let (substrate, flow) = (z.total_substrate_l(), z.flow_lps());
    if blind {
        z.live.next_shot_pct = 0.0;
    }
    z.live.next_shot_l = (z.live.next_shot_pct / 100.0 * substrate * 100.0).round() / 100.0;
    z.live.next_shot_s =
        safety::size_shot(room, z, z.live.next_shot_pct, None, true).map_or(0, |s| s.duration_s);
    if d.fire && room.max_flow_lph.is_some_and(|max| flow * 3600.0 > max) {
        let demand = zone_demand_lph(z.plant_count, z.drippers_per_plant, z.dripper_flow_lph);
        let words = format!(
            "{} needs {demand:.0} L/h, more than the pump is set to give. It is still watered.",
            z.name
        );
        monitors::alert(
            io,
            room,
            "CS-214",
            Some(z.id),
            "Zone needs more than its pump",
            words,
        )
        .await;
    }
    z.live.safety = zone_safety_status(
        z.live.vwc,
        z.live.ec,
        d.p.field_capacity,
        d.p.max_ec,
        Some(z.live.safety),
        Some(10.0),
    );
    let reason = Reason::new(d.text.clone(), d.engine_kind, d.cap_exempt);
    let block = z.live.blocked_by.as_deref();
    z.live.status_label = if blind && block.is_none() && z.live.last_reading_at.is_none() {
        "No probe reading yet".into()
    } else {
        zone_status_label(z.live.phase, d.fire, block, blind, Some(&reason))
    };
    if !d.text.is_empty() {
        z.live.last_reason.clone_from(&d.text);
    }
    Ok(())
}

/// The zone with the pass's own daily limit, which sizing holds it to.
fn with_params(z: &Zone, p: &ZoneParams) -> Zone {
    let mut z = z.clone();
    // A limit lowered since the decision holds at once.
    let now = state::params(&z, z.live.ec.is_some()).max_daily_volume;
    z.params.max_daily_volume = p.max_daily_volume.min(now);
    z
}

/// Rescues first, then the zones in their order, timers last.
fn in_order(decided: BTreeMap<u32, Decided>) -> Vec<(u32, Decided)> {
    let mut list: Vec<_> = decided.into_iter().collect();
    list.sort_by_key(|(id, d)| {
        let rank = match d.kind.as_str() {
            k if safety::is_rescue(k) || k == "blind_copy_rescue" => 0,
            "timer" => 2,
            _ => 1,
        };
        (rank, *id)
    });
    list
}

async fn shoot(
    ctl: &Controller,
    io: Io<'_>,
    mem: &mut Memory,
    waiting: Option<(HashSet<String>, Turn)>,
    room: &Room,
    zones: Vec<Zone>,
    decided: BTreeMap<u32, Decided>,
) -> Result<()> {
    if decided.is_empty() {
        return Ok(());
    }
    let path = safety::feed_path(io.store, room)?;
    let turn = match waiting {
        Some((entities, turn)) if entities == path => turn,
        _ => ctl.shared.turns.queue(true, path.clone()),
    };
    if !turn.ready() {
        // Not waited for here: this room's readings, gates and alerts go on meanwhile.
        let mut rows = Vec::new();
        for (id, mut d) in decided {
            let Some(z) = zones.iter().find(|z| z.id == id) else {
                continue;
            };
            if let Some(owed) = d.timer.take() {
                mem.owed.entry(id).or_insert(owed);
            }
            d.blocked_by = Some("Waiting for its turn: other hardware is running".into());
            rows.push(d.row(room, z, io.clock.now(), "held"));
        }
        io.store.log_decisions(&rows)?;
        mem.waiting = Some((path, turn));
        return Ok(());
    }
    for (i, (id, d)) in in_order(decided).into_iter().enumerate() {
        if i > 0 && !io.backend.is_demo() && !io.backend.is_shadow() {
            let climate = climate::between_shots(io, &room.id).await;
            logged(&room.id, "the climate loop", climate);
        }
        // One zone's trouble is not the next one's.
        if let Err(e) = shoot_one(ctl, io, &room.id, id, d).await {
            error!(room = %room.id, zone = id, error = %format!("{e:#}"), "a shot could not be given");
        }
    }
    Ok(())
}

async fn shoot_one(
    ctl: &Controller,
    io: Io<'_>,
    room_id: &str,
    zone_id: u32,
    mut d: Decided,
) -> Result<()> {
    // As they are now: another shot may have taken minutes, and people act meanwhile.
    let (Some(mut room), Some(zone)) = (
        io.store.get_room(room_id)?,
        io.store.get_zone(room_id, zone_id)?,
    ) else {
        return Ok(());
    };
    sensing::feed_and_tank(io, &mut room).await;
    let around = plumbing::look(io, &room).await?;
    let report = safety::before_shot(io, &room, &zone, &d.kind, &around).await?;
    let mut held = report.blocked_by;
    let timer_zone = zone.irrigation_mode == IrrigationMode::Timer;
    if held.is_none()
        && timer_zone != (d.kind == "timer")
        && !(timer_zone && is_rescue_or_floor(&d.kind))
    {
        held = (d.kind != "blind_copy_rescue")
            .then(|| "how the zone is watered was changed".to_string());
    }
    if held.is_none() && zone.live.phase != d.phase {
        held = Some("its phase was changed meanwhile".into());
    }
    if held.is_none()
        && let Some(owed) = &mut d.timer
    {
        held = (owed.over(io.store, &room, io.clock.now())?).map(String::from);
    }
    let asked = d.timer.as_ref().map(|t| t.slot.duration_s);
    let sized = safety::size_shot(
        &room,
        &with_params(&zone, &d.p),
        d.size_pct,
        asked,
        d.cap_exempt,
    );
    let (sized, held) = match (held, sized) {
        (Some(why), _) => (None, why),
        (None, Err((_, why))) => (None, why),
        (None, Ok(s)) => (Some(s), String::new()),
    };
    if let Some(owed) = &d.timer {
        // Given or refused, a slot is asked for once.
        io.store.mark_timer_fired(&owed.key())?;
    }
    let Some(sized) = sized else {
        d.blocked_by = Some(held.clone());
        io.store
            .update_zone(room_id, zone_id, |z| z.live.blocked_by = Some(held))?;
        return io
            .store
            .log_decisions(&[d.row(&room, &zone, io.clock.now(), "held")]);
    };
    if safety::is_rescue(&d.kind)
        && let Some(vwc) = zone.live.own_reading().0
    {
        // The last one, judged before this one changes the moisture.
        let mut z = zone.clone();
        monitors::judge_rescue(io, &room, &mut z, vwc, true).await;
        io.store.update_zone(room_id, zone_id, |s| {
            s.live.rescue_check = z.live.rescue_check;
            s.live.rescue_misses = z.live.rescue_misses;
        })?;
    }
    let plan = actuator::ShotPlan {
        kind: d.kind.clone(),
        reason: d.text.clone(),
        size_pct: sized.size_pct,
        duration_s: sized.duration_s,
        litres: sized.litres,
        steering: true,
        learn: d.kind != "timer",
        p1_stall_now: d.stall_now,
        cut: sized.cut,
    };
    let before = probe_steps(&zone);
    let started = io.clock.now();
    let mut row = d.row(&room, &zone, started, "failed");
    (row.size_pct, row.duration_s, row.litres) = (sized.size_pct, sized.duration_s, sized.litres);
    let shot = match actuator::execute_shot(io, &room, &zone, &plan).await {
        Ok(shot) => shot,
        Err(e) => {
            row.blocked_by = Some(format!("{e:#}"));
            io.store.log_decisions(&[row])?;
            return Err(e);
        }
    };
    (row.size_pct, row.duration_s, row.litres) = (shot.size_pct, shot.duration_s, shot.commanded_l);
    if shot.commanded_l > 0.0 {
        row.outcome = "fired".into();
        if room.options.overshoot && zone.live.phase == Phase::P1 {
            io.store.update_zone(room_id, zone_id, |z| {
                // One fired before the last one settled leaves that one unjudged, which ends the ramp's evidence.
                let last = z.live.fullness_pending.replace(P1Shot {
                    litres: shot.commanded_l,
                    probes: before,
                });
                z.live.fullness_shots.extend(last);
            })?;
        }
    } else {
        row.blocked_by = Some(shot.reason.clone());
    }
    io.store.log_decisions(&[row])?;
    if safety::is_rescue(&d.kind) && shot.commanded_l > 0.0 {
        ai::rollback_ai_on_rescue(io.store, io.clock.now(), room_id, zone_id)?;
    }
    ctl.tell(ControllerEvent::ShotCompleted {
        shot: Box::new(shot),
    });
    Ok(())
}

/// Shadow: the same shots, sized and counted as if they ran, and nothing switched.
fn would_shoot(
    io: Io<'_>,
    mem: &mut Memory,
    room: &Room,
    zones: Vec<Zone>,
    decided: BTreeMap<u32, Decided>,
) -> Result<()> {
    let began = io.clock.now();
    let mut at = began;
    let mut rows = Vec::new();
    for (id, mut d) in in_order(decided) {
        let Some(zone) = zones.iter().find(|z| z.id == id) else {
            continue;
        };
        if let Some(owed) = d.timer.as_ref().filter(|o| at >= o.expires) {
            io.store.mark_timer_fired(&owed.key())?;
            d.blocked_by = Some("its timer slot was not given in time".into());
            rows.push(d.row(room, zone, at, "held"));
            continue;
        }
        let asked = d.timer.as_ref().map(|t| t.slot.duration_s);
        let sized = match safety::size_shot(
            room,
            &with_params(zone, &d.p),
            d.size_pct,
            asked,
            d.cap_exempt,
        ) {
            Ok(s) => s,
            Err((_, why)) => {
                d.blocked_by = Some(why);
                rows.push(d.row(room, zone, at, "held"));
                continue;
            }
        };
        if let Some(owed) = &d.timer {
            io.store.mark_timer_fired(&owed.key())?;
        }
        let lead = [room.pump_prime_s, room.main_line_lead_s]
            .iter()
            .filter(|s| s.is_finite())
            .sum::<f64>();
        let started = at + Duration::seconds(lead.clamp(0.0, 30.0) as i64);
        at = started + Duration::seconds(sized.duration_s as i64);
        let litres = sized.litres;
        io.store.update_zone(&room.id, id, |z| {
            state::count_water(
                z,
                &Water {
                    kind: d.kind.clone(),
                    size_pct: sized.size_pct,
                    litres,
                    steering: true,
                    // Its own water never arrived: the rise is another controller's.
                    learn: false,
                    p1_stall_now: d.stall_now,
                    ended: at,
                },
            );
        })?;
        let mut row = d.row(room, zone, started, "would_fire");
        (row.size_pct, row.duration_s, row.litres) = (sized.size_pct, sized.duration_s, litres);
        rows.push(row);
        mem.busy = Some((began, at));
    }
    io.store.log_decisions(&rows)
}
