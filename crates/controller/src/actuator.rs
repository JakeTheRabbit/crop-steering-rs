//! One shot on real plumbing: written down before anything opens, read back at every step, stopped
//! by whoever may stop it, and closed and proven closed however it ends.
use crate::gate::{self, Gate, OtherController, lock};
use crate::safety::{self, is_rescue};
use crate::sensing::{changed_at, mapped};
use crate::state::{self, Water};
use crate::{Io, climate, manifold, monitors, plumbing, watchdog};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration as Span, Utc};
use crop_steering_engine::{FlowVerdict, reconcile_flow, runoff, to_litres};
use crop_steering_ha::clock::Clock;
use crop_steering_ha::{EntityState, HardwareBackend};
use crop_steering_store::Store;
use crop_steering_store::models::{ActiveShotRecord, RescueCheck, Room, ShotEvent, Zone};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tracing::{error, info, warn};
use uuid::Uuid;

/// Read-back of a switch: first look, looks after it, how long, and how long once more. A Zigbee plug
/// can report seconds late, and one that is really stuck must still be found within the minute.
const FIRST_READ_S: f64 = 1.0;
const POLL_S: f64 = 0.5;
const CONFIRM_S: f64 = 6.0;
const CONFIRM_RETRY_S: f64 = 10.0;
/// The stop conditions are asked at least this often while anything is open.
const STOP_CHECK_S: f64 = 2.0;
/// The valves somebody else may open on the same pump are read this often: there can be many.
const OTHERS_CHECK_S: f64 = 10.0;
/// No single request may hold a running shot for longer.
const READ_LIMIT: Duration = Duration::from_secs(2);
const SEND_LIMIT: Duration = Duration::from_secs(10);
const PRIME_MAX_S: f64 = 20.0;
const LEAD_MAX_S: f64 = 10.0;
/// A switch that changed this long before to this long after the shot switched it is the shot's own.
const OWN_WINDOW_S: (i64, i64) = (-5, 60);
/// CS-312 after this many shots in a row cut to the longest allowed.
const CAPPED_RUN: u32 = 3;
const HEARTBEAT_S: f64 = 30.0;

/// The shots this process is running: record id -> why each must stop, once asked. A record that is
/// not here was left by a crash or a cancelled request.
static LIVE: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Mutex::default);

/// Is this process running that shot now?
pub(crate) fn is_running(id: &str) -> bool {
    lock(&LIVE).contains_key(id)
}

struct LiveGuard(String);

impl LiveGuard {
    fn new(id: &str) -> Self {
        lock(&LIVE).insert(id.to_string(), None);
        Self(id.to_string())
    }
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        lock(&LIVE).remove(&self.0);
    }
}

/// Seconds since something began. Real time when sleeps take real time, so setting the clock back
/// or forward never changes how long a valve is open.
pub(crate) struct Watch<'a> {
    clock: &'a dyn Clock,
    wall: DateTime<Utc>,
    real: tokio::time::Instant,
    slept: f64,
}

impl<'a> Watch<'a> {
    pub fn new(clock: &'a dyn Clock) -> Self {
        Self {
            clock,
            wall: clock.now(),
            real: tokio::time::Instant::now(),
            slept: 0.0,
        }
    }

    pub fn secs(&self) -> f64 {
        let real = self.real.elapsed().as_secs_f64();
        if self.slept > 0.0 && real >= self.slept * 0.5 {
            return real.max(self.slept);
        }
        let wall = (self.clock.now() - self.wall).num_milliseconds() as f64 / 1000.0;
        wall.max(self.slept).max(real)
    }

    pub async fn nap(&mut self, secs: f64) {
        let secs = secs.max(0.05);
        self.clock.sleep(Duration::from_secs_f64(secs)).await;
        self.slept += secs;
    }
}

async fn within<T>(limit: Duration, what: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(limit, what)
        .await
        .context("Home Assistant did not answer in time")?
}

async fn read(io: Io<'_>, entity: &str) -> Option<EntityState> {
    within(READ_LIMIT, io.backend.read_entity(entity))
        .await
        .ok()?
}

pub(crate) async fn is_on(io: Io<'_>, entity: &str) -> Option<bool> {
    read(io, entity).await?.is_on()
}

async fn send(io: Io<'_>, entity: &str, on: bool) -> Result<()> {
    within(SEND_LIMIT, io.backend.set_switch(entity, on)).await
}

/// Wait until all of these read off, sending OFF once more to what does not -> what still does not.
pub(crate) async fn confirm_off(io: Io<'_>, entities: &[String]) -> Vec<String> {
    confirm_off_first(io, entities, None).await.0
}

/// `confirm_off`, and how many seconds the first of them took when its first OFF did nothing. With
/// `beside`, what went off and was switched on again for somebody else's valve is left to them.
async fn confirm_off_first(
    io: Io<'_>,
    entities: &[String],
    beside: Option<&Room>,
) -> (Vec<String>, Option<f64>) {
    // The commands were just sent: some may be off by now.
    let sent = io.clock.now() - Span::seconds(5);
    let mut left = entities.to_vec();
    let mut resent = false;
    let mut late = None;
    let mut watch = Watch::new(io.clock);
    for (window, first) in [(CONFIRM_S, FIRST_READ_S), (CONFIRM_RETRY_S, POLL_S)] {
        let end = watch.secs() + window;
        watch.nap(first).await;
        loop {
            let mut still = Vec::new();
            for e in left {
                if is_on(io, &e).await != Some(false) {
                    still.push(e);
                }
            }
            let first_left = entities.first().is_some_and(|e| still.contains(e));
            if resent && !first_left {
                late.get_or_insert(watch.secs());
            }
            left = still;
            if left.is_empty() {
                return (left, late);
            }
            if watch.secs() >= end {
                break;
            }
            watch.nap(POLL_S).await;
        }
        if window == CONFIRM_S {
            if let Some(room) = beside {
                left = still_own(io, room, left, sent).await;
            }
            resent = entities.first().is_some_and(|e| left.contains(e));
            for e in &left {
                let _ = send(io, e, false).await;
            }
        }
    }
    let first_left = entities.first().is_some_and(|e| left.contains(e));
    (left, late.or(first_left.then(|| watch.secs())))
}

/// These without the pump and the line that went off since `sent` and that another valve got back on.
async fn still_own(
    io: Io<'_>,
    room: &Room,
    mut left: Vec<String>,
    sent: DateTime<Utc>,
) -> Vec<String> {
    let feed = [&room.hardware.pump_entity, &room.hardware.main_line_entity];
    for e in feed.into_iter().flatten() {
        if left.contains(e)
            && is_on(io, e).await == Some(true)
            && let Some(other) = plumbing::other_valve(io, room).await
            && went_off(io, e, sent).await.is_some()
        {
            warn!(room = %room.id, "{e} went off and is on again: {other} is open on it");
            left.retain(|x| x != e);
        }
    }
    left
}

/// Switch these off, valve first and a second before what feeds it -> as `confirm_off_first`.
async fn switch_off(
    io: Io<'_>,
    entities: &[String],
    beside: Option<&Room>,
) -> (Vec<String>, Option<f64>) {
    if entities.is_empty() {
        return (Vec::new(), None);
    }
    for (i, e) in entities.iter().enumerate() {
        if i == 1 {
            io.clock.sleep(Duration::from_secs(1)).await;
        }
        if let Err(err) = send(io, e, false).await {
            warn!(entity = %e, error = %err, "off was not taken");
        }
    }
    confirm_off_first(io, entities, beside).await
}

/// A shot, sized and allowed.
#[derive(Debug, Clone)]
pub struct ShotPlan {
    pub kind: String,
    pub reason: String,
    pub size_pct: f64,
    pub duration_s: u64,
    pub litres: f64,
    /// False for a test shot: water, but not one of the day's shots.
    pub steering: bool,
    /// False for a timer's shot: nothing is learned from it.
    pub learn: bool,
    pub p1_stall_now: u32,
    /// Cut to the room's longest shot.
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Stop {
    /// Someone who may stop a shot did: why.
    Operator(String),
    /// Something else took or closed the feed path: which entity.
    External(String),
}

/// What a failed start does to the zone's run of shots that could not start.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Tally {
    Count,
    /// It read on, only too late.
    Reset,
    /// The shot's own time cut the read-back short: not a definite failure.
    Keep,
}

enum End {
    Ran,
    Stopped(Stop),
    NoStart {
        code: &'static str,
        entity: String,
        why: String,
        /// The valve may have been open.
        maybe_open: bool,
        tally: Tally,
    },
    Error(anyhow::Error),
}

struct Shot<'a> {
    io: Io<'a>,
    room: &'a Room,
    zone: &'a Zone,
    plan: &'a ShotPlan,
    rec: ActiveShotRecord,
    watch: Watch<'a>,
    /// Sent ON and not read back yet.
    pending: Option<String>,
    valve_at: Option<f64>,
    valve_opened: Option<DateTime<Utc>>,
    asked: f64,
    /// When the valves of others were last read.
    looked: f64,
    beat: f64,
    leak_blind: Option<f64>,
    leaked: bool,
}

impl Shot<'_> {
    async fn stopped(&mut self) -> Option<Stop> {
        self.asked = self.watch.secs();
        if let Some(why) = self.operator_stop().await {
            return Some(Stop::Operator(why));
        }
        if let Some(why) = self.leak().await {
            return Some(Stop::Operator(why));
        }
        let hw = &self.room.hardware;
        for e in hw
            .external_hold_entities
            .iter()
            .chain(&hw.waste_valve_entity)
            .filter(|e| !e.trim().is_empty())
        {
            if is_on(self.io, e).await == Some(true) {
                return Some(Stop::External(e.clone()));
            }
        }
        if self.asked - self.looked >= OTHERS_CHECK_S {
            self.looked = self.asked;
            return (plumbing::other_valve(self.io, self.room).await).map(Stop::External);
        }
        None
    }

    /// No pass of the room looks at its leak sensor while a shot runs.
    async fn leak(&mut self) -> Option<String> {
        let sensor = self.room.hardware.leak_sensor_entity.clone()?;
        if sensor.trim().is_empty() {
            return None;
        }
        match is_on(self.io, &sensor).await {
            Some(true) => {
                self.leaked = true;
                Some(format!("{sensor} reads water in the sump"))
            }
            Some(false) => {
                self.leak_blind = None;
                None
            }
            None => {
                let since = *self.leak_blind.get_or_insert(self.watch.secs());
                (self.watch.secs() - since >= manifold::LEAK_BLIND_S as f64)
                    .then(|| format!("the leak sensor ({sensor}) cannot be read"))
            }
        }
    }

    async fn operator_stop(&self) -> Option<String> {
        if let Some(Some(why)) = lock(&LIVE).get(&self.rec.id) {
            return Some(why.clone());
        }
        let store = self.io.store;
        let (room, zone) = match (
            store.get_room(&self.room.id),
            store.get_zone(&self.room.id, self.zone.id),
        ) {
            (Ok(Some(r)), Ok(Some(z))) => (r, z),
            (Ok(_), Ok(_)) => return Some("the room or the zone was deleted".into()),
            _ => return Some("the kill switch could not be read".into()),
        };
        let why = if !room.watering_enabled {
            "the kill switch was set to off"
        } else if !room.active {
            "the room was switched off"
        } else if !zone.enabled {
            "this zone was set to off"
        } else if zone.manual_override {
            "manual override was set to on"
        } else if room.dosing_hold {
            "dosing started"
        } else if room.manifold_state.leak_detected {
            "a sump water leak was detected"
        } else if room.hardware_fault_latch.is_some() {
            "a hardware fault latched"
        } else if self.io.backend.is_shadow() {
            "the room is no longer live"
        } else if matches!(
            tokio::time::timeout(READ_LIMIT, gate::other_controller(self.io.backend, &room)).await,
            Ok(OtherController::On)
        ) {
            "the other controller of this room was switched on"
        } else {
            for r in safety::rooms_sharing(store, &room).ok()?.iter().skip(1) {
                let other = gate::other_controller(self.io.backend, r);
                let other = tokio::time::timeout(READ_LIMIT, other).await;
                if matches!(other, Ok(OtherController::On)) {
                    return Some(format!(
                        "the other controller of {}, which shares this plumbing, was switched on",
                        r.name
                    ));
                }
            }
            return None;
        };
        Some(why.into())
    }

    /// Send one switch ON and read it back, then let the rest of `lead_s` pass.
    async fn switch_on(
        &mut self,
        code: &'static str,
        entity: &str,
        lead_s: f64,
        until: Option<f64>,
    ) -> Result<(), End> {
        // It came on since the checks: somebody else's, and not this shot's to close.
        if is_on(self.io, entity).await == Some(true)
            && !plumbing::ours(self.io.store).is_ok_and(|o| o.contains(entity))
        {
            return Err(End::Stopped(Stop::External(entity.into())));
        }
        // Written down with its own time before it can move.
        self.rec
            .opened
            .push((entity.to_string(), self.io.clock.now()));
        if let Err(e) = self.io.store.record_active_shot(&self.rec) {
            self.rec.opened.pop();
            return Err(End::Error(e.context("the shot's record was not saved")));
        }
        self.pending = Some(entity.to_string());
        if let Err(e) = send(self.io, entity, true).await {
            if let Some(stop) = self.stopped().await {
                return Err(End::Stopped(stop));
            }
            return Err(End::NoStart {
                code,
                entity: entity.into(),
                why: format!(
                    "Home Assistant returned an error when {entity} was switched on ({e})."
                ),
                maybe_open: is_on(self.io, entity).await != Some(false),
                tally: Tally::Count,
            });
        }
        let acked = self.watch.secs();
        let first = if lead_s > 0.0 {
            lead_s.min(FIRST_READ_S)
        } else {
            FIRST_READ_S
        };
        let mut maybe_open = false;
        let mut last = None;
        let mut read_on = false;
        'windows: for (window, first) in [(CONFIRM_S, first), (CONFIRM_RETRY_S, POLL_S)] {
            let mut end = self.watch.secs() + window;
            if let Some(u) = until {
                end = end.min(u);
            }
            if let Some(stop) = self.stopped().await {
                return Err(End::Stopped(stop));
            }
            self.watch.nap(first).await;
            loop {
                last = is_on(self.io, entity).await;
                maybe_open |= last != Some(false);
                if last == Some(true) {
                    read_on = true;
                    break 'windows;
                }
                if self.watch.secs() >= end {
                    break;
                }
                if self.watch.secs() - self.asked >= STOP_CHECK_S
                    && let Some(stop) = self.stopped().await
                {
                    return Err(End::Stopped(stop));
                }
                self.watch.nap(POLL_S).await;
            }
            if until.is_some_and(|u| self.watch.secs() >= u) {
                break;
            }
        }
        if !read_on {
            let cut = until.is_some_and(|u| self.watch.secs() >= u);
            return Err(End::NoStart {
                code,
                entity: entity.into(),
                why: format!(
                    "Home Assistant took the command, but {entity} did not read on within {:.0} s.",
                    self.watch.secs() - acked
                ),
                maybe_open: maybe_open || cut,
                tally: match last {
                    Some(true) => Tally::Reset,
                    _ if cut => Tally::Keep,
                    _ => Tally::Count,
                },
            });
        }
        self.pending = None;
        loop {
            let left = lead_s - (self.watch.secs() - acked);
            if left <= 0.0 {
                return Ok(());
            }
            if let Some(stop) = self.stopped().await {
                return Err(End::Stopped(stop));
            }
            self.watch.nap(left.min(STOP_CHECK_S)).await;
        }
    }

    /// The shot, in the watchdog's helper.
    fn what(&self) -> serde_json::Value {
        serde_json::json!({
            "zone": self.zone.id,
            "valve": self.rec.valve_entity,
            "kind": "shot",
        })
    }

    async fn open(&mut self) -> Result<(), End> {
        let bounded = |v: f64, max: f64| {
            if v.is_finite() {
                v.clamp(0.0, max)
            } else {
                max
            }
        };
        let prime = bounded(self.room.pump_prime_s, PRIME_MAX_S);
        let lead = bounded(self.room.main_line_lead_s, LEAD_MAX_S);
        // Each of the two may take its whole read-back.
        let until_valve = prime + lead + 2.0 * (CONFIRM_S + CONFIRM_RETRY_S);
        let secs = until_valve + self.plan.duration_s as f64;
        watchdog::arm_first(self.io, self.room, secs, self.what()).await;
        if let Some(pump) = self.rec.pump_entity.clone() {
            self.switch_on("CS-302", &pump, prime, None).await?;
        }
        if let Some(line) = self.rec.main_line_entity.clone() {
            self.switch_on("CS-303", &line, lead, None).await?;
        }
        // The shot's time runs from here, read-back included: a late report over-counts a short shot,
        // and never lets it run on.
        let valve = self.rec.valve_entity.clone();
        let at = self.watch.secs();
        (self.valve_at, self.valve_opened) = (Some(at), Some(self.io.clock.now()));
        let until = at + (self.plan.duration_s as f64).max(CONFIRM_S);
        self.switch_on("CS-304", &valve, 0.0, Some(until)).await
    }

    /// The valve is open: hold it for the shot's time, looking who wants it closed.
    async fn hold(&mut self) -> Result<(), End> {
        let valve = self.rec.valve_entity.clone();
        let deadline = self.valve_at.unwrap_or(0.0) + self.plan.duration_s as f64;
        // Counted again from the valve, without the prime and its read-backs.
        let left = (deadline - self.watch.secs()).max(1.0);
        watchdog::arm(self.io, self.room, left, self.what()).await;
        while self.watch.secs() < deadline {
            if let Some(stop) = self.stopped().await {
                return Err(End::Stopped(stop));
            }
            // It read on before this: an OFF now is somebody closing it.
            if self.watch.secs() < deadline && is_on(self.io, &valve).await == Some(false) {
                return Err(End::Stopped(Stop::External(valve)));
            }
            if self.watch.secs() - self.beat >= HEARTBEAT_S {
                self.beat = self.watch.secs();
                let now = self.io.clock.now();
                let _ = self
                    .io
                    .store
                    .update_room(&self.room.id, |r| r.last_heartbeat = now);
                // Set back while it runs: a restart would have no other way to tell since when.
                let ran = Span::milliseconds((self.watch.secs() * 1000.0) as i64);
                let by = now - (self.rec.started_at + ran);
                if by < Span::seconds(-5) {
                    self.rec.started_at += by;
                    self.rec.expected_end_at += by;
                    let _ = self.io.store.record_active_shot(&self.rec);
                }
            }
            // A CO2 valve must not stay open past its limit because a shot is running.
            let left = deadline - self.watch.secs();
            if left > 0.5 {
                let limits = climate::enforce_climate_limits(
                    self.io.store,
                    self.io.backend,
                    self.io.clock,
                    &self.room.id,
                );
                let _ = within(Duration::from_secs_f64(left.min(STOP_CHECK_S)), limits).await;
            }
            let left = deadline - self.watch.secs();
            watchdog::extend(self.io, self.room, left, self.what()).await;
            if left > 0.0 {
                self.watch.nap(left.min(STOP_CHECK_S)).await;
            }
        }
        Ok(())
    }

    /// Everything the shot can have on, valve first.
    fn devices(&self) -> Vec<String> {
        sent_on(&self.rec)
    }

    /// Close after something else took the feed path: only what is still this shot's, and never a
    /// pump a hold now owns -> (what does not read off, seconds the valve was open, what was done).
    async fn close_cut_short(&mut self) -> (Vec<String>, f64, String) {
        let elapsed = self.valve_at.map_or(0.0, |t| self.watch.secs() - t);
        let valve = self.rec.valve_entity.clone();
        let mut close = Vec::new();
        let mut kept = Vec::new();
        let mut closed_at = None;
        let other = self.other_valve().await;
        for e in self.devices() {
            let state = read(self.io, &e).await;
            let off = state.as_ref().and_then(EntityState::is_on) == Some(false);
            if off && e == valve {
                closed_at = state.as_ref().and_then(changed_at);
            }
            // An OFF not read back on yet may only be its old state, the ON still to land.
            if off && self.pending.as_ref() != Some(&e) {
                continue;
            }
            let hold =
                Some(&e) == self.rec.pump_entity.as_ref() && hold_on(self.io, self.room).await;
            if hold || (e != valve && other.is_some()) {
                kept.push(e);
                continue;
            }
            close.push(e);
        }
        let (left, late) = switch_off(self.io, &close, self.beside()).await;
        let late = late.filter(|_| close.first() == Some(&valve));
        let open_s = closed_at
            .zip(self.valve_opened)
            .map(|(c, o)| (c - o).num_milliseconds() as f64 / 1000.0)
            .filter(|s| (0.0..=elapsed).contains(s))
            .unwrap_or(elapsed + late.unwrap_or(0.0));
        let mut did = Vec::new();
        if !close.is_empty() {
            did.push(format!("{} switched off.", close.join(", ")));
        }
        if !kept.is_empty() {
            did.push(format!(
                "{} left on, because {} uses it now.",
                kept.join(", "),
                other.as_deref().unwrap_or("a hold")
            ));
        }
        if did.is_empty() {
            did.push("Nothing the shot opened was still on.".into());
        }
        (left, open_s, did.join(" "))
    }

    /// The room whose pump somebody else may take up again. With a leak nobody may.
    fn beside(&self) -> Option<&Room> {
        (!self.leaked).then_some(self.room)
    }

    /// A valve somebody else has open on this pump: cut off now, their shot is counted and gives nothing.
    /// The pump and the line are left to `sweep`. With a leak they are cut all the same.
    async fn other_valve(&self) -> Option<String> {
        if self.leaked {
            return None;
        }
        // Its own valve is shut by now or about to be, so the pump cannot wait long for this.
        let look = async { Ok(plumbing::other_valve(self.io, self.room).await) };
        within(READ_LIMIT, look).await.ok().flatten()
    }

    /// Valve, a second, main line, pump, and read them all back -> what does not read off.
    async fn close(&mut self) -> (Vec<String>, Option<f64>) {
        let valve = self.rec.valve_entity.clone();
        if self.devices().contains(&valve) {
            let _ = send(self.io, &valve, false).await;
        }
        // Up to the command's acknowledgement: when it really closed is not known.
        let open_s = self.valve_at.map(|t| self.watch.secs() - t);
        let mut upstream = self.devices();
        upstream.retain(|e| *e != valve);
        if !upstream.is_empty()
            && let Some(other) = self.other_valve().await
        {
            warn!(room = %self.room.id, left = ?upstream, "left on: {other} is open on it");
            upstream.clear();
        }
        if !upstream.is_empty() {
            self.watch.nap(1.0).await;
        }
        for e in &upstream {
            let _ = send(self.io, e, false).await;
        }
        let sent = self.watch.secs();
        let mut closed = self.devices();
        closed.retain(|e| *e == valve || upstream.contains(e));
        let (left, late) = confirm_off_first(self.io, &closed, self.beside()).await;
        // Its first OFF never landed, so water ran until the second did.
        let late = late.map(|s| sent + s - self.valve_at.unwrap_or(sent));
        (left, open_s.map(|s| late.map_or(s, |l| l.max(s))))
    }
}

/// Those of a shot's devices it switched on. A row of an old version says nothing, so all of them.
pub(crate) fn sent_on(rec: &ActiveShotRecord) -> Vec<String> {
    let old_row = rec.opened.is_empty() && rec.flow_lps <= 0.0;
    let mut all = devices(rec);
    all.retain(|e| old_row || rec.opened.iter().any(|(o, _)| o == e));
    all
}

fn devices(rec: &ActiveShotRecord) -> Vec<String> {
    [
        Some(&rec.valve_entity),
        rec.main_line_entity.as_ref(),
        rec.pump_entity.as_ref(),
    ]
    .into_iter()
    .flatten()
    .cloned()
    .collect()
}

async fn hold_on(io: Io<'_>, room: &Room) -> bool {
    for e in &room.hardware.external_hold_entities {
        if is_on(io, e).await == Some(true) {
            return true;
        }
    }
    false
}

/// A flow meter's total, and when it last reported.
async fn meter(io: Io<'_>, room: &Room) -> Option<(f64, Option<DateTime<Utc>>)> {
    let st = read(io, room.hardware.flow_meter_entity.as_deref()?).await?;
    let litres = to_litres(st.as_f64()?, st.unit_of_measurement.as_deref())?;
    let stamp = st.last_reported.as_deref().or(st.last_updated.as_deref());
    let at = stamp
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc));
    Some((litres, at))
}

/// Run a shot that was just allowed, and count what it gave. The caller holds the turn for its
/// hardware. An error means nothing opened.
pub async fn execute_shot(
    io: Io<'_>,
    room: &Room,
    zone: &Zone,
    plan: &ShotPlan,
) -> Result<ShotEvent> {
    if io.backend.is_demo() {
        return demo_shot(io, room, zone, plan).await;
    }
    if io.backend.is_shadow() {
        bail!("{} is in shadow: nothing is switched", room.name);
    }
    let Some(valve) = zone.valve_entity.clone().filter(|v| !v.trim().is_empty()) else {
        bail!("no valve is mapped for {}", zone.name);
    };
    let started = io.clock.now();
    let rec = ActiveShotRecord {
        id: Uuid::new_v4().to_string(),
        room_id: room.id.clone(),
        zone_id: zone.id,
        pump_entity: room
            .hardware
            .pump_entity
            .clone()
            .filter(|e| !e.trim().is_empty()),
        main_line_entity: room
            .hardware
            .main_line_entity
            .clone()
            .filter(|e| !e.trim().is_empty()),
        valve_entity: valve,
        started_at: started,
        expected_end_at: started + Span::seconds(plan.duration_s as i64),
        duration_s: plan.duration_s,
        opened: Vec::new(),
        flow_lps: zone.flow_lps(),
        kind: plan.kind.clone(),
        counted_to: None,
    };
    let _live = LiveGuard::new(&rec.id);
    io.store
        .record_active_shot(&rec)
        .context("the shot's record was not saved, so nothing opens")?;
    let meter_before = meter(io, room).await;

    let mut shot = Shot {
        io,
        room,
        zone,
        plan,
        rec,
        watch: Watch::new(io.clock),
        pending: None,
        valve_at: None,
        valve_opened: None,
        asked: f64::NEG_INFINITY,
        looked: 0.0,
        beat: 0.0,
        leak_blind: None,
        leaked: false,
    };
    let end = match shot.open().await {
        Ok(()) => {
            let _ = io.store.update_zone(&room.id, zone.id, |z| {
                (z.live.start_failures, z.live.start_failed_at) = (0, None);
                z.live.valve_open = true;
            });
            shot.hold().await.err().unwrap_or(End::Ran)
        }
        Err(end) => end,
    };
    if shot.rec.opened.is_empty() {
        // Nothing was sent, so nothing is switched off: a person may be running the pump.
        io.store.clear_active_shot(&shot.rec.id)?;
        watchdog::settle(io, &room.id).await?;
        match end {
            End::Error(e) => return Err(e),
            _ => bail!("the shot did not start"),
        }
    }

    let mut cut_note = String::new();
    if let End::NoStart { entity, .. } = &end {
        // It may be on all the same: off before anything else.
        let _ = send(io, entity, false).await;
    }
    let closing_at = io.clock.now();
    let (left, open_s) = if let End::Stopped(Stop::External(_)) = &end {
        let (left, open_s, did) = shot.close_cut_short().await;
        cut_note = did;
        (left, shot.valve_at.map(|_| open_s))
    } else {
        shot.close().await
    };
    let closed = left.is_empty();

    // The water first, so nothing below can lose it.
    let open_s = match &end {
        End::NoStart {
            maybe_open: false, ..
        } => None,
        _ => open_s,
    };
    let share = open_s.map_or(0.0, |s| s / plan.duration_s.max(1) as f64);
    let litres = plan.litres * share;
    let ended = io.clock.now();
    let test = !plan.steering;
    if !closed {
        // The record stays until every one of them reads off, and what runs until then is counted from here.
        let opened = shot.valve_opened.unwrap_or(closing_at);
        shot.rec.counted_to =
            Some(opened + Span::milliseconds((open_s.unwrap_or(0.0) * 1000.0) as i64));
    }
    let counted = io.store.count_shot(&shot.rec, closed, |z| {
        z.live.valve_open = !closed;
        match &end {
            End::NoStart {
                tally: Tally::Count,
                ..
            } if !test => {
                z.live.start_failures += 1;
                z.live.start_failed_at = Some(ended);
            }
            End::NoStart {
                tally: Tally::Reset,
                ..
            } => {
                (z.live.start_failures, z.live.start_failed_at) = (0, None);
            }
            _ => {}
        }
        if open_s.is_some() {
            let before = z.live.own_reading().0;
            state::count_water(
                z,
                &Water {
                    kind: plan.kind.clone(),
                    size_pct: plan.size_pct * share,
                    litres,
                    steering: plan.steering,
                    learn: plan.learn,
                    p1_stall_now: plan.p1_stall_now,
                    ended,
                },
            );
            if is_rescue(&plan.kind)
                && let Some(before) = before
            {
                z.live.rescue_check = Some(RescueCheck { at: ended, before });
            }
        }
        z.live.capped_in_a_row = if plan.cut && !test {
            z.live.capped_in_a_row + 1
        } else {
            0
        };
        if z.live.capped_in_a_row >= CAPPED_RUN && room.options.max_run_latch {
            z.live.max_run_latched_at.get_or_insert(ended);
        }
    });
    if !closed {
        latch(io, room, &format!("{} shot", zone.name), &left).await;
    }
    fed_the_sump(io, room, ended, litres);

    if shot.leaked {
        let ctx = manifold::Ctx {
            store: io.store,
            backend: io.backend,
            clock: io.clock,
        };
        manifold::trip_leak(ctx, &room.id).await?;
    }
    // Its record is still there, so no shot runs on this plumbing until a pass has counted it.
    let after = counted.context("the shot's water could not be counted, so it is counted later")?;
    if closed {
        watchdog::settle(io, &room.id).await?;
    }

    let metered = match (&end, closed, meter_before) {
        (End::Ran, true, Some((before, _))) => meter_after(io, room, before, closing_at).await,
        _ => None,
    };
    let (status, note) = tell_end(io, room, &after, plan, &end, open_s, &cut_note).await;
    tell_capped(io, room, &after, plan).await;
    let verdict = tell_flow(io, room, zone, litres, metered).await;

    let mut ev = Store::new_shot_event(
        &room.id,
        zone,
        &plan.kind,
        status,
        &note,
        plan.size_pct * share,
        open_s.unwrap_or(0.0).round() as u64,
        litres,
        metered,
        verdict,
    );
    ev.at = started;
    ev.vwc_after = None;
    io.store.record_shot(&ev)?;
    info!(room = %room.id, zone = zone.id, kind = %plan.kind, status, litres, "shot ended");
    Ok(ev)
}

/// The meter's total once it has reported after the close; None when it does not within a few
/// seconds: a part of a shot is never judged.
async fn meter_after(io: Io<'_>, room: &Room, before: f64, closed: DateTime<Utc>) -> Option<f64> {
    for _ in 0..4 {
        let (after, at) = meter(io, room).await?;
        if at.is_none_or(|t| t >= closed) {
            return (after >= before).then_some(after - before);
        }
        io.clock.sleep(Duration::from_secs(1)).await;
    }
    None
}

async fn tell_flow(
    io: Io<'_>,
    room: &Room,
    zone: &Zone,
    litres: f64,
    metered: Option<f64>,
) -> FlowVerdict {
    let flow = reconcile_flow(litres, metered);
    if flow.verdict == FlowVerdict::Low {
        monitors::alert(
            io,
            room,
            "CS-318",
            Some(zone.id),
            "Less water than expected",
            format!(
                "The flow meter saw {:.2} L of the {litres:.2} L counted for the last shot of {}. Check its line, \
                 drippers and filter, and the meter.",
                metered.unwrap_or(0.0),
                zone.name
            ),
        )
        .await;
    } else if metered.is_some() {
        monitors::clear(io, room, "CS-318", Some(zone.id));
    }
    flow.verdict
}

async fn tell_capped(io: Io<'_>, room: &Room, zone: &Zone, plan: &ShotPlan) {
    if zone.live.capped_in_a_row >= CAPPED_RUN {
        let held = if zone.live.max_run_latched_at.is_some() {
            "The zone gets no more water until this alert is dismissed."
        } else {
            "The zone still gets water."
        };
        monitors::alert(
            io,
            room,
            "CS-312",
            Some(zone.id),
            "Shots keep hitting the longest allowed shot",
            format!(
                "The last {} shots of {} each needed more than the room's longest shot. {held} Check the probe, the \
                 substrate volume and the dripper flow.",
                zone.live.capped_in_a_row, zone.name
            ),
        )
        .await;
    } else if zone.live.max_run_latched_at.is_none() {
        monitors::clear(io, room, "CS-312", Some(zone.id));
    }
    if plan.cut {
        monitors::alert(
            io,
            room,
            "CS-306",
            Some(zone.id),
            "Shot cut to its maximum length",
            format!(
                "A {} shot of {} was cut to {} s.",
                plan.kind, zone.name, plan.duration_s
            ),
        )
        .await;
    } else {
        monitors::clear(io, room, "CS-306", Some(zone.id));
    }
}

/// Alert how a shot ended -> its status and its words.
async fn tell_end(
    io: Io<'_>,
    room: &Room,
    zone: &Zone,
    plan: &ShotPlan,
    end: &End,
    open_s: Option<f64>,
    cut_note: &str,
) -> (&'static str, String) {
    let when = match open_s {
        Some(s) => format!("after {s:.0} s of {} s", plan.duration_s),
        None => format!("before its valve opened (a {} s shot)", plan.duration_s),
    };
    match end {
        End::Ran => (
            if plan.steering { "completed" } else { "test" },
            plan.reason.clone(),
        ),
        End::Stopped(Stop::Operator(why)) => {
            let note = format!("Stopped {when}: {why}");
            monitors::alert(
                io,
                room,
                "CS-305",
                Some(zone.id),
                "Shot stopped early",
                format!(
                    "{}: {note}. The water up to the stop is counted.",
                    zone.name
                ),
            )
            .await;
            ("aborted", format!("{note} ({})", plan.reason))
        }
        End::Stopped(Stop::External(entity)) => {
            let note = if *entity == zone.valve_entity.clone().unwrap_or_default() {
                format!("Stopped {when}: something else closed its valve {entity}")
            } else {
                format!("Stopped {when}: {entity} came on")
            };
            monitors::alert(
                io,
                room,
                "CS-307",
                Some(zone.id),
                "Shot stopped early by an external change",
                format!(
                    "{}: {note}. {cut_note} Only the water of that time is counted.",
                    zone.name
                ),
            )
            .await;
            ("aborted", format!("{note} ({})", plan.reason))
        }
        End::NoStart { code, why, .. } => {
            let water = match open_s {
                None => "No water went to the zone.".to_string(),
                Some(s) => format!("Water may have flowed, so {s:.0} s are counted."),
            };
            let n = zone.live.start_failures;
            let backoff = if n >= safety::BACKOFF_AFTER {
                format!(
                    " {n} shots of this zone in a row could not start, so it is tried at most once every {} min.",
                    safety::BACKOFF_MIN
                )
            } else {
                String::new()
            };
            let title = match *code {
                "CS-302" => "Shot cancelled, the pump did not start",
                "CS-303" => "Shot cancelled, the main-line valve did not open",
                _ => "Shot cancelled, the zone valve did not open",
            };
            monitors::alert(
                io,
                room,
                code,
                Some(zone.id),
                title,
                format!("{why} {water}{backoff}"),
            )
            .await;
            ("failed", format!("{title}: {why} {water}"))
        }
        End::Error(e) => ("failed", format!("Stopped {when}: {e:#}")),
    }
}

/// Something does not read off: no water on this plumbing, in any room, until it does.
async fn latch(io: Io<'_>, room: &Room, what: &str, left: &[String]) {
    let why = format!("{} does not read off after the {what}", left.join(", "));
    let rooms = safety::rooms_sharing(io.store, room).unwrap_or_else(|_| vec![room.clone()]);
    for r in &rooms {
        let saved = io.store.update_room(&r.id, |r| {
            r.hardware_fault_latch.get_or_insert_with(|| why.clone());
            r.watering_enabled = false;
        });
        if let Err(e) = saved {
            error!(room = %r.id, error = %e, "the hardware fault could not be saved");
        }
    }
    tell_fault(io, room, &why).await;
}

async fn tell_fault(io: Io<'_>, room: &Room, why: &str) {
    monitors::alert(
        io,
        room,
        "CS-301",
        None,
        "Hardware fault, no shots",
        format!(
            "{why}. Watering is switched off here and in every room that shares this hardware. It may still run: go \
             and look, and stop it by hand. The off is sent again until it reads off. Then switch watering on again."
        ),
    )
    .await;
}

/// Did the shot switch this on and has nobody switched it since? None: it cannot be told.
async fn is_own(
    io: Io<'_>,
    entity: &str,
    state: &EntityState,
    opened: DateTime<Utc>,
) -> Option<bool> {
    let (lo, hi) = (
        opened + Span::seconds(OWN_WINDOW_S.0),
        opened + Span::seconds(OWN_WINDOW_S.1),
    );
    if opened > io.clock.now() {
        // The clock was set back since, so no time says whose it is. The record does: it was opened
        // here, and never proven off.
        return Some(true);
    }
    let changed = changed_at(state)?;
    if (lo..=hi).contains(&changed) {
        return Some(true);
    }
    // A Home Assistant restart or a reconnect moves the change time too: its history says who.
    let rows = within(
        SEND_LIMIT,
        io.backend
            .history(entity, opened - Span::seconds(60), io.clock.now()),
    )
    .await
    .ok()?;
    let mut on_since = None;
    for (at, value) in &rows {
        let row = EntityState {
            entity_id: entity.into(),
            state: value.clone(),
            ..Default::default()
        };
        match row.is_on() {
            Some(true) => on_since = on_since.or(Some(*at)),
            Some(false) => on_since = None,
            None => {}
        }
    }
    (!rows.is_empty()).then(|| on_since.is_some_and(|t| (lo..=hi).contains(&t)))
}

/// When its history says an entity that was on since `opened` went off.
async fn went_off(io: Io<'_>, entity: &str, opened: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let rows = io.backend.history(entity, opened, io.clock.now());
    let rows = within(SEND_LIMIT, rows).await.ok()?;
    let mut on = false;
    for (at, value) in rows {
        let row = EntityState {
            state: value,
            ..Default::default()
        };
        match row.is_on() {
            Some(true) => on = true,
            Some(false) if on && at > opened => return Some(at),
            _ => {}
        }
    }
    None
}

/// Another valve fed by the same main line or pump is open.
async fn line_in_use(io: Io<'_>, room: &Room, valve: &str) -> Result<bool> {
    for r in safety::rooms_sharing(io.store, room)? {
        for z in io.store.list_zones(&r.id)? {
            if let Some(v) = z.valve_entity.filter(|v| v != valve)
                && is_on(io, &v).await == Some(true)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Move the records of a room's interrupted shots to a clock that was set back, so that what ran since
/// is still water. The last heartbeat is the last moment known of the old time. When its devices were
/// opened stays as it was noted: in the future, it tells `is_own` that no time can say whose they are.
pub(crate) fn follow_clock_back(io: Io<'_>, room_id: &str) -> Result<()> {
    let now = io.clock.now();
    let mut heard = None;
    for mut rec in io.store.list_active_shots()? {
        if rec.room_id != room_id || is_running(&rec.id) {
            continue;
        }
        let last = rec
            .counted_to
            .map_or(rec.started_at, |t| t.max(rec.started_at));
        if last <= now {
            continue;
        }
        if heard.is_none() {
            heard = io.store.get_room(room_id)?.map(|r| r.last_heartbeat);
        }
        let by = now - heard.map_or(last, |h| h.max(last));
        let stamps = [&mut rec.started_at, &mut rec.expected_end_at];
        for at in stamps.into_iter().chain(&mut rec.counted_to) {
            *at += by;
        }
        io.store.record_active_shot(&rec)?;
    }
    Ok(())
}

/// Settle every shot of a room whose close was never proven: at startup and before every pass. It
/// closes what the shot opened, and nothing a person has switched since.
pub(crate) async fn reconcile(io: Io<'_>, gate: &Gate, room_id: &str) -> Result<()> {
    for rec in io.store.list_active_shots()? {
        if rec.room_id != room_id || is_running(&rec.id) {
            continue;
        }
        if let Err(e) = reconcile_one(io, gate, rec).await {
            error!(room = %room_id, error = %e, "an interrupted shot could not be settled");
        }
    }
    Ok(())
}

async fn reconcile_one(io: Io<'_>, gate: &Gate, rec: ActiveShotRecord) -> Result<()> {
    let Some(room) = io.store.get_room(&rec.room_id)? else {
        return Ok(());
    };
    let old_row = rec.opened.is_empty() && rec.flow_lps <= 0.0;
    let order: Vec<(String, DateTime<Utc>)> = devices(&rec)
        .into_iter()
        .filter_map(|e| {
            let at = rec.opened.iter().find(|(o, _)| *o == e).map(|(_, at)| *at);
            at.or(old_row.then_some(rec.started_at)).map(|at| (e, at))
        })
        .collect();
    let mut states = Vec::new();
    let mut answered = order.is_empty();
    for (e, _) in &order {
        let state = within(READ_LIMIT, io.backend.read_entity(e)).await;
        answered |= state.is_ok();
        states.push(state.ok().flatten());
    }
    if !answered {
        return Ok(()); // Home Assistant is not there: next pass
    }

    let mut close = Vec::new();
    let mut theirs = Vec::new();
    let mut unsure = Vec::new();
    for (i, ((e, opened), state)) in order.iter().zip(&states).enumerate() {
        let upstream = || {
            order[i..]
                .iter()
                .map(|(e, _)| e.clone())
                .collect::<Vec<_>>()
        };
        let on = state.as_ref().and_then(EntityState::is_on);
        if on == Some(false) {
            continue;
        }
        let own = match (on, state) {
            (Some(true), Some(s)) => is_own(io, e, s, *opened).await,
            _ => None,
        };
        let is_valve = *e == rec.valve_entity;
        match own {
            None if is_valve && on.is_some() => {
                unsure = upstream();
                break;
            }
            // The pump behind a valve or main line that reads nothing still tells whose it is.
            None => unsure.push(e.clone()),
            Some(true) if is_valve || !line_in_use(io, &room, &rec.valve_entity).await? => {
                if Some(e) == rec.pump_entity.as_ref() && hold_on(io, &room).await {
                    // The hold's while it lasts. It stays among what this controller opened, so the
                    // sweep closes it if the hold leaves it on.
                    break;
                }
                close.push(e.clone());
            }
            Some(_) => {
                theirs = upstream();
                break;
            }
        }
    }

    let (left, _) = switch_off(io, &close, Some(&room)).await;
    let mut rec = rec.clone();
    let on = |s: &Option<EntityState>| s.as_ref().and_then(EntityState::is_on);
    let ran = if let Some(from) = rec.counted_to {
        // Its end was counted while it could not be closed: what ran since then is water too, until the
        // first of them that reads off went off. One that reads nothing may still be on.
        let now = io.clock.now();
        let ended = |s: &Option<EntityState>| match on(s) {
            Some(false) => s.as_ref().and_then(changed_at).unwrap_or(from),
            _ => now,
        };
        let valve = order.iter().position(|(e, _)| *e == rec.valve_entity);
        let known = valve.is_some_and(|i| on(&states[i]).is_some());
        let to = states.iter().map(ended).min().unwrap_or(from).min(now);
        (known && !theirs.contains(&rec.valve_entity) && to > from).then_some((from, to))
    } else {
        let valve = order
            .iter()
            .zip(&states)
            .find(|((e, _), _)| *e == rec.valve_entity);
        let mut ran = None;
        if let Some(((e, opened), state)) = valve.filter(|((e, _), _)| !unsure.contains(e)) {
            ran = Some({
                let opened = if *opened > io.clock.now() {
                    &rec.started_at
                } else {
                    opened
                };
                let shut_at = match on(state) {
                    // Closed by something else: when, unless it never opened. A restart of Home Assistant
                    // moves that time too, so past the shot's end its history has to say it.
                    Some(false) => {
                        let at = state.as_ref().and_then(changed_at).unwrap_or(*opened);
                        let end = *opened + Span::seconds(rec.duration_s as i64);
                        if at > end {
                            went_off(io, e, *opened).await.unwrap_or(end)
                        } else {
                            at
                        }
                    }
                    // Still on: until the pump or the line in front of it went off.
                    _ => {
                        let went =
                            |((_, at), s): (&(String, DateTime<Utc>), &Option<EntityState>)| {
                                let off = on(s) == Some(false);
                                let when = s.as_ref().filter(|_| off).and_then(changed_at)?;
                                Some(when.max(*at))
                            };
                        let now = io.clock.now();
                        let dry = order.iter().zip(&states).filter_map(went).min();
                        dry.map_or(now, |t| t.clamp((*opened).min(now), now))
                    }
                };
                (*opened, shut_at)
            });
        }
        ran
    };
    if let Some((from, to)) = ran {
        let secs = ((to - from).num_milliseconds() as f64 / 1000.0).max(0.0);
        let settled = left.is_empty() && unsure.is_empty();
        count_interrupted(io, &room, &mut rec, secs, to, settled)?;
    }
    if !left.is_empty() {
        latch(io, &room, "interrupted shot", &left).await;
        monitors::alert(
            io,
            &room,
            "CS-308",
            Some(rec.zone_id),
            "The hardware of an interrupted shot is still on",
            format!(
                "A shot that started {} did not end. {} was told to switch off and does not read off. Water can \
                 still flow: go and stop it by hand. The off is sent again on every pass.",
                rec.started_at.format("%Y-%m-%d %H:%M UTC"),
                left.join(", ")
            ),
        )
        .await;
        return Ok(());
    }
    if !unsure.is_empty() {
        monitors::alert(
            io,
            &room,
            "CS-309",
            Some(rec.zone_id),
            "The hardware of an interrupted shot can still be on",
            format!(
                "A shot that started {} did not end, and it cannot be told whether {} is still on from it. Check it \
                 now, and switch it off by hand if water flows. It is looked at again on every pass.",
                rec.started_at.format("%Y-%m-%d %H:%M UTC"),
                unsure.join(", ")
            ),
        )
        .await;
        return Ok(());
    }
    for e in &theirs {
        gate.disown(e)?;
    }
    io.store.clear_active_shot(&rec.id)?;
    io.store
        .update_zone(&rec.room_id, rec.zone_id, |z| z.live.valve_open = false)?;
    watchdog::settle(io, &room.id).await?;
    for code in ["CS-308", "CS-309"] {
        monitors::clear(io, &room, code, Some(rec.zone_id));
    }
    info!(room = %room.id, zone = rec.zone_id, closed = ?close, left_alone = ?theirs, "interrupted shot settled");
    Ok(())
}

/// Keep a shot's water for the sump's account, where there is one.
fn fed_the_sump(io: Io<'_>, room: &Room, ended: DateTime<Utc>, litres: f64) {
    if litres > 0.0 && mapped(&room.hardware.sump_power_entity) {
        let at = ended.timestamp_millis() as f64 / 1000.0;
        let add = |r: &mut Room| runoff::add_shot(&mut r.runoff, at, litres);
        if let Err(e) = io.store.update_room(&room.id, add) {
            error!(room = %room.id, error = %e, "a shot is missing from the sump's account");
        }
    }
}

/// Count the water of a shot whose end nobody saw, up to `ended`, and show it among the shots. `settled`:
/// nothing of it is on any more.
fn count_interrupted(
    io: Io<'_>,
    room: &Room,
    rec: &mut ActiveShotRecord,
    secs: f64,
    ended: DateTime<Utc>,
    settled: bool,
) -> Result<()> {
    let was = rec.counted_to.replace(io.clock.now().max(ended));
    let Some(zone) = io.store.get_zone(&rec.room_id, rec.zone_id)? else {
        return Ok(());
    };
    let flow = if rec.flow_lps > 0.0 {
        rec.flow_lps
    } else {
        zone.flow_lps()
    };
    let litres = secs * flow;
    let size_pct = if zone.total_substrate_l() > 0.0 {
        litres / zone.total_substrate_l() * 100.0
    } else {
        0.0
    };
    if litres > 0.0 {
        io.store.count_shot(rec, settled, |z| {
            state::count_water(
                z,
                &Water {
                    kind: rec.kind.clone(),
                    size_pct,
                    litres,
                    steering: was.is_none() && rec.kind != "test_shot",
                    learn: false,
                    p1_stall_now: 0,
                    ended,
                },
            );
        })?;
        fed_the_sump(io, room, ended, litres);
    } else {
        io.store.record_active_shot(rec)?;
    }
    let words = match was {
        None => "Interrupted: the controller stopped or lost Home Assistant during the shot",
        Some(_) => "It ran on after its shot: Home Assistant did not switch it off",
    };
    let mut ev = Store::new_shot_event(
        &rec.room_id,
        &zone,
        &rec.kind,
        "aborted",
        words,
        size_pct,
        secs.round() as u64,
        litres,
        None,
        FlowVerdict::Unmetered,
    );
    ev.at = was.unwrap_or(rec.started_at);
    if let Err(e) = io.store.record_shot(&ev) {
        // Its water is counted: only its line in the list is missing.
        error!(room = %rec.room_id, zone = rec.zone_id, error = %e, "a shot could not be listed");
    }
    Ok(())
}

/// Release a hardware fault once watering is off in every room on that hardware and all of it reads
/// off. Until then, say it again.
pub(crate) async fn recover_faults(io: Io<'_>, room_id: &str) -> Result<()> {
    let Some(room) = io.store.get_room(room_id)? else {
        return Ok(());
    };
    let Some(why) = room.hardware_fault_latch.clone() else {
        return Ok(());
    };
    let rooms = safety::rooms_sharing(io.store, &room)?;
    let released = async {
        if rooms
            .iter()
            .any(|r| r.watering_enabled || r.manifold_state.leak_detected)
        {
            return Ok(false);
        }
        let mut entities = Vec::new();
        for r in &rooms {
            entities.extend(safety::feed_path(io.store, r)?);
        }
        for e in &entities {
            if is_on(io, e).await != Some(false) {
                return Ok(false);
            }
        }
        anyhow::Ok(!entities.is_empty())
    }
    .await?;
    if !released {
        if !room.manifold_state.leak_detected {
            tell_fault(io, &room, &why).await;
        }
        return Ok(());
    }
    for r in &rooms {
        io.store
            .update_room(&r.id, |r| r.hardware_fault_latch = None)?;
        monitors::clear(io, r, "CS-301", None);
    }
    info!(room = %room_id, "hardware fault released: watering is off and everything reads off");
    Ok(())
}

/// Send OFF again to every device this controller switched on, that no shot or run accounts for and
/// that never read off since. The pump and the main line may still feed a valve somebody else opened: they
/// have the time of that one's shot to go off by themselves.
pub(crate) async fn sweep(io: Io<'_>, gate: &Gate, room_id: &str) -> Result<()> {
    let Some(room) = io.store.get_room(room_id)? else {
        return Ok(());
    };
    let opened = io.store.list_opened()?;
    if !opened.iter().any(|d| d.room_id == room_id) {
        return Ok(());
    }
    let shots = io.store.list_active_shots()?;
    let runs = io.store.list_active_sequences()?;
    let held = hold_on(io, &room).await;
    for d in opened.iter().filter(|d| d.room_id == room_id) {
        let accounted = shots.iter().any(|s| devices(s).contains(&d.entity_id))
            || runs.iter().any(|r| r.off.contains(&d.entity_id));
        // The CO2 valve has its own record and its own limit.
        if accounted || room.hardware.co2_valve_entity.as_ref() == Some(&d.entity_id) {
            continue;
        }
        let state = read(io, &d.entity_id).await;
        let on = state.as_ref().and_then(EntityState::is_on);
        let off = on == Some(false);
        let age = io.clock.now() - d.at;
        if on == Some(true)
            && let Some(s) = &state
            && is_own(io, &d.entity_id, s, d.at).await == Some(false)
        {
            info!(room = %room_id, entity = %d.entity_id, "switched off and on again by somebody else since, so it is left alone");
            gate.disown(&d.entity_id)?;
            continue;
        }
        let hw = &room.hardware;
        let source = [&hw.pump_entity, &hw.main_line_entity]
            .into_iter()
            .any(|e| e.as_ref() == Some(&d.entity_id));
        if on == Some(true)
            && source
            && !room.manifold_state.leak_detected
            && age < Span::minutes(plumbing::TELL_AFTER_MIN)
            && plumbing::other_valve(io, &room).await.is_some()
        {
            continue;
        }
        // Opened in the future: the clock was set back since.
        if off && (age > Span::seconds(OWN_WINDOW_S.1) || age < Span::zero()) {
            gate.disown(&d.entity_id)?;
        } else if !held {
            let _ = send(io, &d.entity_id, false).await;
            let _ = is_on(io, &d.entity_id).await; // the gate forgets it once it reads off
        }
    }
    Ok(())
}

/// STOP ALL: every pump and valve of the room off, the pump first, and watering off until a person
/// switches it on again. It waits for no lock and for no shot.
pub async fn stop_all_room(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
) -> Result<Room> {
    let io = Io {
        store,
        backend,
        clock,
    };
    stop_room(io, room_id, Stopping::All).await
}

/// Before `off` is switched off: end the shots and the manifold runs of every room that use any of it,
/// so none counts water that did not flow, or doses a tank that no longer mixes. With a room, all its shots.
pub(crate) fn end_users(
    store: &Store,
    room_id: Option<&str>,
    off: &[String],
    why: &str,
) -> Result<()> {
    manifold::stop_users(store, off, why);
    for s in store.list_active_shots()? {
        if (room_id == Some(s.room_id.as_str()) || devices(&s).iter().any(|e| off.contains(e)))
            && let Some(said) = lock(&LIVE).get_mut(&s.id)
        {
            said.get_or_insert_with(|| why.into());
        }
    }
    Ok(())
}

/// What a stop of a room closes.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Stopping {
    /// A person's STOP ALL: every pump and valve of the room, whoever opened it.
    All,
    /// The controller lets go of the room by itself: only what this room opened and has not proven off.
    Own(&'static str),
}

pub(crate) async fn stop_room(io: Io<'_>, room_id: &str, what: Stopping) -> Result<Room> {
    let Io { store, backend, .. } = io;
    let room = store.update_room(room_id, |r| {
        r.watering_enabled = false;
        r.dosing_hold = false;
    })?;
    manifold::request_stop(room_id);
    let hw = &room.hardware;
    let zones = store.list_zones(room_id)?;
    let pumps = store.list_dosing_pumps(room_id)?;
    let mut all: Vec<String> = Vec::new();
    let list = [&hw.pump_entity, &hw.pump_power_switch_entity]
        .into_iter()
        .chain(pumps.iter().map(|p| &p.power_entity))
        .chain(
            zones
                .iter()
                .flat_map(|z| [&z.valve_entity, &z.flush_valve_entity]),
        )
        .chain([
            &hw.main_line_entity,
            &hw.flush_valve_entity,
            &hw.recirc_valve_entity,
            &hw.manifold_intake_entity,
            &hw.fill_valve_entity,
            &hw.waste_valve_entity,
        ]);
    for e in list.filter(|e| mapped(e)).flatten() {
        if !all.contains(e) {
            all.push(e.clone());
        }
    }
    let shots = store.list_active_shots()?;
    let opened = store.list_opened()?;
    let words = match what {
        Stopping::All => "STOP ALL was pressed",
        Stopping::Own(why) => why,
    };
    let gas = room.hardware.co2_valve_entity.as_ref();
    if what != Stopping::All {
        let mut own: Vec<String> = (opened.iter())
            .filter(|d| d.room_id == room_id && gas != Some(&d.entity_id))
            .map(|d| d.entity_id.clone())
            .collect();
        own.extend(
            (shots.iter())
                .filter(|s| s.room_id == room_id)
                .flat_map(sent_on),
        );
        all.retain(|e| own.contains(e));
        for e in own {
            if !all.contains(&e) {
                all.push(e);
            }
        }
    }
    end_users(store, Some(room_id), &all, words)?;
    if what != Stopping::All
        && let Some(other) = plumbing::other_valve(io, &room).await
    {
        // Cut off now, a shot of the other controller runs dry. `sweep` sees to them.
        let hw = &room.hardware;
        for e in [&hw.pump_entity, &hw.main_line_entity]
            .into_iter()
            .flatten()
        {
            if all.contains(e) {
                warn!(room = %room_id, "{e} is left on: {other} is open on it");
                all.retain(|x| x != e);
            }
        }
    }
    if backend.is_shadow() {
        // Another controller runs this room's hardware: only what this one opened is its to close.
        all.retain(|e| opened.iter().any(|d| d.entity_id == *e));
    }
    for e in &all {
        if let Err(err) = send(io, e, false).await {
            warn!(entity = %e, error = %err, "STOP ALL: off was not taken");
        }
    }
    climate::stop_gas(io, &room, what == Stopping::All, words).await?;
    let left = if all.is_empty() {
        Vec::new()
    } else {
        confirm_off(io, &all).await
    };
    if !left.is_empty() {
        latch(io, &room, "STOP ALL", &left).await;
    }
    for z in &zones {
        let shut = z.valve_entity.as_ref().is_none_or(|v| !left.contains(v));
        if z.live.valve_open && shut {
            store.update_zone(room_id, z.id, |z| z.live.valve_open = false)?;
        }
    }
    for mut p in pumps.into_iter().filter(|p| p.prime_active) {
        p.prime_active = false;
        store.upsert_dosing_pump(&p)?;
    }
    if left.is_empty() {
        watchdog::settle(io, room_id).await?;
    }
    let room = store.update_room(room_id, |r| {
        let st = &mut r.manifold_state;
        st.active_sequence = None;
        if left.is_empty() {
            st.pump_power_on = false;
            st.pump_master_on = false;
            st.pump_watts = 0.0;
            st.recirc_valve_on = false;
            st.manifold_intake_on = false;
            st.main_line_on = false;
            st.fill_valve_on = false;
            st.waste_valve_on = false;
            st.flush_valve_on = false;
            st.zone_valves_on.clear();
            st.zone_flush_valves_on.clear();
        }
    })?;
    info!(room = %room_id, unproven = ?left, "STOP ALL");
    Ok(room)
}

/// The demo's shot: its slab takes the water up at once.
async fn demo_shot(io: Io<'_>, room: &Room, zone: &Zone, plan: &ShotPlan) -> Result<ShotEvent> {
    let started = io.clock.now();
    let entities = safety::shot_entities(room, zone);
    for e in &entities {
        io.backend.set_switch_with_readback(e, true).await?;
    }
    io.store
        .update_zone(&room.id, zone.id, |z| z.live.valve_open = true)?;
    io.clock.sleep(Duration::from_millis(120)).await;
    for e in entities.iter().rev() {
        io.backend.set_switch_with_readback(e, false).await?;
    }
    let tenth = |v: f64| (v * 10.0).round() / 10.0;
    let feed_ec = room.env.feed_ec;
    let after = io.store.update_zone(&room.id, zone.id, |z| {
        z.live.valve_open = false;
        state::count_water(
            z,
            &Water {
                kind: plan.kind.clone(),
                size_pct: plan.size_pct,
                litres: plan.litres,
                steering: plan.steering,
                learn: plan.learn,
                p1_stall_now: plan.p1_stall_now,
                ended: io.clock.now(),
            },
        );
        if let Some(cur) = z.live.vwc {
            let gain = (plan.size_pct * 0.85).min(6.5);
            let next = tenth((cur + gain).min(z.params.field_capacity + 1.0));
            z.live.vwc = Some(next);
            z.live.peak_vwc = z.live.peak_vwc.max(next);
        }
        if let (Some(ec), Some(feed)) = (z.live.ec, feed_ec) {
            let next = ec - (ec - feed) * (plan.size_pct / 100.0) * 1.4;
            z.live.ec = Some((next * 100.0).round() / 100.0);
            z.live.ec_settled = z.live.ec;
        }
    })?;
    io.store.update_room(&room.id, |r| {
        if let Some(l) = r.env.tank_litres {
            let l = (l - plan.litres).max(0.0);
            r.env.tank_litres = Some(tenth(l));
            r.env.tank_level_pct = Some(tenth(l / r.env.tank_capacity_l.max(1.0) * 100.0));
        }
    })?;
    let metered = plan.litres * 0.99;
    let mut ev = Store::new_shot_event(
        &room.id,
        zone,
        &plan.kind,
        if plan.steering { "completed" } else { "test" },
        &plan.reason,
        plan.size_pct,
        plan.duration_s,
        plan.litres,
        Some(metered),
        reconcile_flow(plan.litres, Some(metered)).verdict,
    );
    ev.at = started;
    ev.vwc_after = after.live.vwc;
    io.store.record_shot(&ev)?;
    Ok(ev)
}
