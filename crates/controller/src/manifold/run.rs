//! One hydraulic or dosing run: recorded before anything moves, watched while it runs, switched
//! off and read back however it ends.
use super::{Ctx, alert};
use crate::gate::Restoring;
use crate::{climate, plumbing, watchdog};
use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use crop_steering_engine::{AlertSeverity, Quantity, UnitStatus, to_canonical};
use crop_steering_store::Store;
use crop_steering_store::models::{
    ActiveSequenceRecord, HardwareMapping, Room, SequenceLogEntry, VolumeRestore, Zone,
};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use uuid::Uuid;

/// A switch is read back for this long, as the Python controller does.
pub(super) const CONFIRM_S: f64 = 6.0;
const CONFIRM_POLL_S: f64 = 0.5;
/// Hardware sensors are read this often while something runs.
const SENSE_S: f64 = 2.0;
/// A sensor a run depends on may read nothing for this long.
pub(super) const BLIND_S: f64 = 15.0;
/// The watchdog is told this often that a run goes on, and closes the room this long after it last was.
const BEAT_S: f64 = 45.0;
const BEAT_LASTS_S: f64 = 120.0;
/// Who else uses the plumbing is looked at this often: that can be many valves.
const OUTSIDE_S: f64 = 10.0;
/// The pump may draw less than its minimum for this long once it is mixing.
const LOW_WATTS_S: f64 = 10.0;
/// Hardware that does not read off is alerted again this often.
const REALERT_S: i64 = 1800;
const LOG_KEEP: usize = 20;

/// The runs this process is driving now: record id -> room and, once asked, why to stop. A record
/// that is not here was left by a crash, a cancelled request or a panic.
static LIVE: LazyLock<Mutex<HashMap<String, Live>>> = LazyLock::new(Mutex::default);
/// Two runs never both pass the "nothing else runs" check.
static BEGIN: Mutex<()> = Mutex::new(());

struct Live {
    store: usize,
    room_id: String,
    /// Everything it may use.
    uses: Vec<String>,
    stop: Option<String>,
}

fn live() -> MutexGuard<'static, HashMap<String, Live>> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// This process, so a record can tell a restart from a pass.
pub(crate) fn boot_id() -> &'static str {
    static BOOT: OnceLock<String> = OnceLock::new();
    BOOT.get_or_init(|| Uuid::new_v4().to_string())
}

/// Tell whatever runs in the room to stop. Takes no lock a run holds, so STOP ALL never waits for
/// a mix to finish.
pub fn request_stop(room_id: &str) {
    for run in live().values_mut().filter(|r| r.room_id == room_id) {
        run.stop.get_or_insert_with(|| "stop requested".into());
    }
}

/// The same for the runs of any room that use something of `off`.
pub(crate) fn stop_users(store: &Store, off: &[String], why: &str) {
    let store = store.id();
    for run in live().values_mut().filter(|r| r.store == store) {
        if run.uses.iter().any(|e| off.contains(e)) {
            run.stop.get_or_insert_with(|| why.into());
        }
    }
}

struct LiveGuard(String);

impl Drop for LiveGuard {
    fn drop(&mut self) {
        live().remove(&self.0);
    }
}

pub(super) fn is_live(id: &str) -> bool {
    live().contains_key(id)
}

/// When something began, on the wall clock and on the seconds slept since: a clock set back never
/// lets a pump run longer.
pub(super) struct Timer {
    at: DateTime<Utc>,
    slept: f64,
}

/// The mixing pump's power, watched for as long as the tank must stay mixed.
struct PumpWatch {
    sensor: String,
    min_w: f64,
    low: Option<Timer>,
    blind: Option<Timer>,
}

pub(super) struct Run<'a> {
    pub ctx: Ctx<'a>,
    /// The room as it was set up when the run began; never written back.
    pub room: Room,
    pub rec: ActiveSequenceRecord,
    pub steps: Vec<String>,
    /// The first dosing alert raised, so its end is not said twice.
    pub alerted: bool,
    outside: Option<Timer>,
    slept: f64,
    began: Timer,
    budget_s: f64,
    sensed: Option<Timer>,
    leak_blind: Option<Timer>,
    watch: Option<PumpWatch>,
    beat: Option<Timer>,
    leaked: bool,
    _live: LiveGuard,
}

/// Every entity a room's manifold can have on, in the order to switch it off: chemicals first,
/// then the pump, so nothing is pumped at a closed line for long.
pub(super) fn manifold_entities(ctx: Ctx, room: &Room) -> Result<Vec<String>> {
    let hw = &room.hardware;
    let mut out: Vec<String> = ctx
        .store
        .list_dosing_pumps(&room.id)?
        .into_iter()
        .filter_map(|p| p.power_entity)
        .collect();
    out.extend(
        [
            &hw.fill_valve_entity,
            &hw.pump_entity,
            &hw.pump_power_switch_entity,
        ]
        .into_iter()
        .flatten()
        .cloned(),
    );
    out.extend(line_entities(room, &ctx.store.list_zones(&room.id)?));
    out.extend(
        [
            &hw.flush_valve_entity,
            &hw.waste_valve_entity,
            &hw.recirc_valve_entity,
            &hw.manifold_intake_entity,
        ]
        .into_iter()
        .flatten()
        .cloned(),
    );
    Ok(dedup(out))
}

/// The table valves, table flushes and main line of a room.
fn line_entities(room: &Room, zones: &[Zone]) -> Vec<String> {
    zones
        .iter()
        .flat_map(|z| [&z.valve_entity, &z.flush_valve_entity])
        .chain([&room.hardware.main_line_entity])
        .flatten()
        .cloned()
        .collect()
}

fn dedup(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for e in list {
        if !e.trim().is_empty() && !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

/// This room and every room that shares any of its plumbing: a mix would feed or starve them.
pub(super) fn held_rooms(ctx: Ctx, room: &Room) -> Result<Vec<Room>> {
    let own = manifold_entities(ctx, room)?;
    let mut out = vec![room.clone()];
    for other in ctx.store.list_rooms()? {
        if other.id != room.id
            && manifold_entities(ctx, &other)?
                .iter()
                .any(|e| own.contains(e))
        {
            out.push(other);
        }
    }
    Ok(out)
}

/// What to begin a run with.
pub(super) struct Plan<'p> {
    pub kind: &'p str,
    pub label: String,
    /// The run is ended when it is still going after this long.
    pub budget_s: f64,
    /// Everything it may switch on. None: the room's whole manifold.
    pub off: Option<Vec<String>>,
}

impl<'a> Run<'a> {
    /// Record the run and hold the rooms it can disturb, or say why it must not start. Nothing has
    /// moved when this returns an error.
    pub async fn begin(ctx: Ctx<'a>, room_id: &str, plan: Plan<'_>) -> Result<Run<'a>> {
        let room = super::load_room(ctx, room_id)?;
        if !ctx.backend.is_demo() {
            super::refuse_if_held(ctx, &room).await?;
            super::refuse_if_used(ctx, &room).await?;
        }
        let _one_at_a_time = BEGIN.lock().unwrap_or_else(PoisonError::into_inner);
        let room = super::load_room(ctx, room_id)?;
        super::refuse_if_faulted(&room)?;
        let held = held_rooms(ctx, &room)?;
        let held_ids: Vec<String> = held.iter().map(|r| r.id.clone()).collect();
        let whole = manifold_entities(ctx, &room)?;
        for other in ctx.store.list_active_sequences()? {
            if is_live(&other.id) {
                bail!("refused: {} is running", other.label);
            }
            if held_ids.contains(&other.room_id) || other.off.iter().any(|e| whole.contains(e)) {
                bail!(
                    "refused: {} is not switched off yet ({})",
                    other.label,
                    if other.left.is_empty() {
                        other.off.join(", ")
                    } else {
                        other.left.join(", ")
                    }
                );
            }
        }
        if let Some(other) = held.iter().find(|r| r.dosing_hold) {
            bail!("refused: {} is held for dosing already", other.name);
        }
        if ctx
            .store
            .list_active_shots()?
            .iter()
            .any(|s| held_ids.contains(&s.room_id))
        {
            bail!("refused: a shot is in flight on this plumbing");
        }

        let now = ctx.clock.now();
        let rec = ActiveSequenceRecord {
            id: Uuid::new_v4().to_string(),
            room_id: room.id.clone(),
            kind: plan.kind.into(),
            label: plan.label.clone(),
            started_at: now,
            deadline_at: None,
            boot_id: boot_id().into(),
            off: plan.off.map_or(whole, dedup),
            opened: Some(Vec::new()),
            held_rooms: held_ids.clone(),
            watering_at_start: room.watering_enabled,
            restore: Vec::new(),
            left: Vec::new(),
            alerted_at: None,
            solenoid: None,
            zone_id: None,
        };
        ctx.store.record_active_sequence(&rec)?;
        live().insert(
            rec.id.clone(),
            Live {
                store: ctx.store.id(),
                room_id: room.id.clone(),
                uses: rec.off.clone(),
                stop: None,
            },
        );
        let guard = LiveGuard(rec.id.clone());
        for id in &held_ids {
            let label = (id == &room.id).then(|| plan.label.clone());
            ctx.store.update_room(id, |r| {
                r.dosing_hold = true;
                if label.is_some() {
                    r.manifold_state.active_sequence = label;
                }
            })?;
        }
        Ok(Run {
            ctx,
            room,
            rec,
            steps: Vec::new(),
            alerted: false,
            outside: None,
            slept: 0.0,
            began: Timer {
                at: now,
                slept: 0.0,
            },
            budget_s: plan.budget_s,
            sensed: None,
            leak_blind: None,
            watch: None,
            beat: None,
            leaked: false,
            _live: guard,
        })
    }

    pub fn demo(&self) -> bool {
        self.ctx.backend.is_demo()
    }

    pub fn timer(&self) -> Timer {
        Timer {
            at: self.ctx.clock.now(),
            slept: self.slept,
        }
    }

    pub fn secs(&self, t: &Timer) -> f64 {
        ((self.ctx.clock.now() - t.at).num_milliseconds() as f64 / 1000.0).max(self.slept - t.slept)
    }

    /// Sleep without looking at anything: for read-backs that must finish.
    pub async fn nap(&mut self, secs: f64) {
        let secs = secs.max(0.05);
        self.ctx.clock.sleep(Duration::from_secs_f64(secs)).await;
        self.slept += secs;
    }

    /// Wait, looking every second whether the run must end. The demo shows the step and moves on.
    pub async fn wait(&mut self, secs: f64) -> Result<()> {
        if self.demo() {
            self.nap(0.08).await;
            return self.check().await;
        }
        let t = self.timer();
        loop {
            self.check().await?;
            let left = secs - self.secs(&t);
            if left <= 0.0 {
                return Ok(());
            }
            self.nap(left.min(1.0)).await;
        }
    }

    /// End the run now if it must end: a stop, the kill switch, a fault, a leak, its time, or a
    /// tank that is no longer being mixed.
    pub async fn check(&mut self) -> Result<()> {
        self.asked_to_stop()?;
        self.look().await?;
        // Asked while it looked: what follows can be a dose.
        self.asked_to_stop()
    }

    fn asked_to_stop(&self) -> Result<()> {
        match live().get(&self.rec.id).and_then(|l| l.stop.clone()) {
            Some(why) => bail!(why),
            None => Ok(()),
        }
    }

    async fn look(&mut self) -> Result<()> {
        if self.secs(&self.began) > self.budget_s {
            bail!("it ran past its watchdog");
        }
        let Some(room) = self.ctx.store.get_room(&self.room.id)? else {
            bail!("the room was deleted");
        };
        if room.manifold_state.leak_detected {
            bail!("a sump water leak was detected");
        }
        if let Some(fault) = room.hardware_fault_latch {
            bail!("a hardware fault latched: {fault}");
        }
        if self.rec.watering_at_start && !room.watering_enabled {
            bail!("the room's kill switch was switched off");
        }
        if self.room.active && !room.active {
            bail!("the room was switched off");
        }
        if !room.dosing_hold || room.manifold_state.active_sequence.is_none() {
            bail!("stop requested");
        }
        if self.demo() {
            return Ok(());
        }
        if self.ctx.backend.is_shadow() {
            bail!("the room is no longer live");
        }
        self.beat().await;
        if self.sensed.as_ref().is_some_and(|t| self.secs(t) < SENSE_S) {
            return Ok(());
        }
        self.sensed = Some(self.timer());
        // A long mix must not keep a CO2 valve open past its limit.
        climate::enforce_climate_limits(
            self.ctx.store,
            self.ctx.backend,
            self.ctx.clock,
            &self.room.id,
        )
        .await?;
        self.check_leak().await?;
        self.check_outside().await?;
        self.check_watts().await
    }

    /// Somebody else opened a valve on this plumbing, or their controller was switched on.
    async fn check_outside(&mut self) -> Result<()> {
        if self
            .outside
            .as_ref()
            .is_some_and(|t| self.secs(t) < OUTSIDE_S)
        {
            return Ok(());
        }
        self.outside = Some(self.timer());
        let io = self.ctx.io();
        let rooms = held_rooms(self.ctx, &self.room)?;
        if let Some(why) = plumbing::others(io, &rooms[1..]).await {
            bail!(why);
        }
        for room in &rooms {
            if let Some(e) = plumbing::other_valve(io, room).await {
                bail!("{e} was opened by somebody else");
            }
        }
        Ok(())
    }

    /// Every switch goes on through `check`, so the first of these is before any of them.
    async fn beat(&mut self) {
        if self.beat.as_ref().is_some_and(|t| self.secs(t) < BEAT_S) {
            return;
        }
        let first = self.beat.replace(self.timer()).is_none();
        let what = serde_json::json!({"kind": self.rec.kind, "what": self.rec.label});
        let io = self.ctx.io();
        if first {
            watchdog::arm_first(io, &self.room, BEAT_LASTS_S, what).await;
        } else {
            watchdog::arm(io, &self.room, BEAT_LASTS_S, what).await;
        }
    }

    async fn check_leak(&mut self) -> Result<()> {
        let Some(sensor) = self.room.hardware.leak_sensor_entity.clone() else {
            return Ok(());
        };
        match self.ctx.is_on(&sensor).await {
            Some(true) => {
                self.leaked = true;
                bail!("{sensor} reads water in the sump");
            }
            Some(false) => self.leak_blind = None,
            None => {
                let t = self.leak_blind.take().unwrap_or_else(|| self.timer());
                let blind = self.secs(&t);
                self.leak_blind = Some(t);
                if blind >= BLIND_S {
                    bail!("the leak sensor ({sensor}) can't be read");
                }
            }
        }
        Ok(())
    }

    async fn check_watts(&mut self) -> Result<()> {
        let Some(mut w) = self.watch.take() else {
            return Ok(());
        };
        let watts = self.ctx.number(&w.sensor, Quantity::Power).await;
        let result = match watts {
            Some(v) if v >= w.min_w => {
                (w.low, w.blind) = (None, None);
                Ok(())
            }
            Some(v) => {
                w.blind = None;
                let t = w.low.take().unwrap_or_else(|| self.timer());
                let low = self.secs(&t);
                w.low = Some(t);
                if low >= LOW_WATTS_S {
                    Err(format!(
                        "the pump draws {v:.0} W, less than {:.0} W",
                        w.min_w
                    ))
                } else {
                    Ok(())
                }
            }
            None => {
                let t = w.blind.take().unwrap_or_else(|| self.timer());
                let blind = self.secs(&t);
                w.blind = Some(t);
                if blind >= BLIND_S {
                    Err(format!("the pump's power ({}) can't be read", w.sensor))
                } else {
                    Ok(())
                }
            }
        };
        self.watch = Some(w);
        result.map_err(anyhow::Error::msg)
    }

    /// Switch something on and read it back on. It is in the record already, so whatever happens
    /// here it is switched off again.
    pub async fn on(&mut self, entity: &str, within_s: f64) -> Result<()> {
        self.check().await?;
        if !self.rec.off.iter().any(|e| e == entity) {
            bail!("{entity} is not in the run's record, so it is not switched on");
        }
        if !self.demo()
            && self.ctx.is_on(entity).await == Some(true)
            && !plumbing::ours(self.ctx.store)?.contains(entity)
        {
            bail!("{entity} is on already, and this controller did not switch it on");
        }
        self.sent_on(entity)?;
        if !self
            .ctx
            .backend
            .set_switch_with_readback(entity, true)
            .await?
        {
            let t = self.timer();
            while self.ctx.is_on(entity).await != Some(true) {
                if self.secs(&t) >= within_s {
                    bail!("{entity} did not read on");
                }
                self.nap(CONFIRM_POLL_S).await;
                self.check().await?;
            }
        }
        self.ctx.note_switched(&self.rec.held_rooms, entity, true)
    }

    /// Something is about to be on that the run must switch off at its end. On record before it is sent.
    pub fn sent_on(&mut self, entity: &str) -> Result<()> {
        let opened = self.rec.opened.get_or_insert_default();
        if !opened.iter().any(|e| e == entity) {
            opened.push(entity.into());
            self.ctx.store.record_active_sequence(&self.rec)?;
        }
        Ok(())
    }

    /// Switch these off and read them back. An error names what did not read off.
    pub async fn off(&mut self, entities: &[String]) -> Result<()> {
        let left = switch_off(self.ctx, entities).await;
        for e in entities.iter().filter(|e| !left.contains(e)) {
            if let Some(opened) = &mut self.rec.opened {
                opened.retain(|x| x != e);
            }
            self.ctx.note_switched(&self.rec.held_rooms, e, false)?;
        }
        self.ctx.store.record_active_sequence(&self.rec)?;
        if left.is_empty() {
            Ok(())
        } else {
            bail!("{} did not read off", left.join(", "))
        }
    }

    pub async fn remember_volume(&mut self, restore: VolumeRestore) -> Result<()> {
        self.rec.restore.push(restore);
        self.ctx.store.record_active_sequence(&self.rec)
    }

    pub fn forget_volume(&mut self) -> Result<()> {
        self.rec.restore.pop();
        self.ctx.store.record_active_sequence(&self.rec)
    }

    /// Close every line the run could feed by accident, in every room on this plumbing.
    pub async fn isolate(&mut self) -> Result<()> {
        let mut list = Vec::new();
        for room in held_rooms(self.ctx, &self.room)? {
            let hw = &room.hardware;
            list.extend(
                [
                    &hw.pump_entity,
                    &hw.pump_power_switch_entity,
                    &hw.fill_valve_entity,
                ]
                .into_iter()
                .flatten()
                .cloned(),
            );
            list.extend(line_entities(&room, &self.ctx.store.list_zones(&room.id)?));
            list.extend(
                [
                    &hw.flush_valve_entity,
                    &hw.waste_valve_entity,
                    &hw.recirc_valve_entity,
                    &hw.manifold_intake_entity,
                ]
                .into_iter()
                .flatten()
                .cloned(),
            );
        }
        let list = dedup(list);
        if !self.demo() {
            let all = list.iter().cloned().collect();
            if let Some(why) = plumbing::in_use(self.ctx.io(), &all).await? {
                bail!(why);
            }
        }
        self.off(&list).await?;
        self.steps.push(format!(
            "Pump, main line, tables, fill, waste and flush read off ({} switches)",
            list.len()
        ));
        Ok(())
    }

    /// Start the pump against a path that already reads open, and prove it moves water.
    pub async fn start_pump(&mut self, what: &str) -> Result<()> {
        let hw = self.room.hardware.clone();
        let min_w = self.room.manifold.mix_min_watts;
        let sensor = hw.pump_power_sensor_entity.clone();
        if !self.demo()
            && min_w > 0.0
            && let Some(s) = &sensor
            && let Some(before) = self.ctx.number(s, Quantity::Power).await
            && before >= min_w
        {
            bail!(
                "{s} reads {before:.0} W before the pump was started, so it can't show the pump runs"
            );
        }
        if let Some(power) = &hw.pump_power_switch_entity {
            self.on(power, CONFIRM_S).await?;
        }
        if let Some(pump) = &hw.pump_entity {
            self.on(pump, CONFIRM_S).await?;
        }
        if self.demo() {
            self.set_watts(286.0)?;
            self.steps.push(format!("{what} (demo)"));
            return Ok(());
        }
        let Some(sensor) = sensor.filter(|_| min_w > 0.0) else {
            self.steps.push(what.into());
            return Ok(());
        };
        // Three reads in a row over the minimum: a start-up surge is not a running pump.
        let t = self.timer();
        let mut good = 0;
        let mut seen;
        loop {
            seen = self.ctx.number(&sensor, Quantity::Power).await;
            good = if seen.is_some_and(|w| w >= min_w) {
                good + 1
            } else {
                0
            };
            if good >= 3 {
                break;
            }
            // Python's 20 s, plus the time the three reads take.
            if self.secs(&t) >= 24.0 || (good == 0 && self.secs(&t) >= 20.0) {
                bail!(
                    "the pump did not draw {min_w:.0} W within 20 s ({sensor} reads {})",
                    seen.map_or("nothing usable".into(), |w| format!("{w:.0} W"))
                );
            }
            self.nap(SENSE_S).await;
            self.check().await?;
        }
        let watts = seen.unwrap_or(0.0);
        self.set_watts(watts)?;
        self.watch = Some(PumpWatch {
            sensor,
            min_w,
            low: None,
            blind: None,
        });
        self.steps
            .push(format!("{what} ({watts:.0} W, at least {min_w:.0} W)"));
        Ok(())
    }

    fn set_watts(&self, watts: f64) -> Result<()> {
        self.ctx
            .store
            .update_room(&self.room.id, |r| r.manifold_state.pump_watts = watts)?;
        Ok(())
    }

    /// Pump off first, then the path it fed.
    pub async fn stop_pump(&mut self) -> Result<()> {
        self.watch = None;
        let hw = self.room.hardware.clone();
        let list: Vec<String> = [
            hw.pump_entity,
            hw.pump_power_switch_entity,
            hw.recirc_valve_entity,
            hw.manifold_intake_entity,
        ]
        .into_iter()
        .flatten()
        .collect();
        self.off(&list).await?;
        self.steps
            .push("Pump, then recirculation and intake read off".into());
        Ok(())
    }

    /// Settle the run however it ended: everything off and read back, the volume numbers put back,
    /// the hold released. What does not read off keeps its record and its hold.
    pub async fn end(mut self, action: String, result: Result<()>) -> Result<Room> {
        let list = own_part(&self.rec);
        let closed = close_record(self.ctx, &mut self.rec, &list).await;
        if self.leaked {
            super::trip_leak(self.ctx, &self.room.id).await?;
        }
        let outcome = match (&result, closed) {
            (Ok(()), Ok(true)) => "ok",
            _ => "aborted",
        };
        if let Err(e) = &result {
            self.steps.push(format!("Stopped: {e}"));
        }
        let entry = log_entry(self.ctx, &action, outcome, std::mem::take(&mut self.steps));
        let room = self
            .ctx
            .store
            .update_room(&self.room.id, |r| push_log(r, entry))?;
        if let Err(e) = result {
            if !self.alerted {
                alert(
                    self.ctx,
                    &room,
                    "CS-806",
                    AlertSeverity::Warning,
                    "A batch or dose stopped",
                    format!(
                        "{action} stopped: {e}. Everything it had on was switched off{}. Check the tank \
                         before the next dose.",
                        if self.rec.left.is_empty() { "" } else { ", but not all of it reads off" }
                    ),
                )
                .await;
            }
            return Err(e);
        }
        if !self.rec.left.is_empty() {
            bail!("{} did not read off", self.rec.left.join(", "));
        }
        Ok(room)
    }
}

pub(super) fn log_entry(
    ctx: Ctx,
    action: &str,
    outcome: &str,
    steps: Vec<String>,
) -> SequenceLogEntry {
    SequenceLogEntry {
        id: Uuid::new_v4().to_string(),
        at: ctx.clock.now(),
        action: action.into(),
        outcome: outcome.into(),
        steps,
    }
}

pub(super) fn push_log(room: &mut Room, entry: SequenceLogEntry) {
    room.manifold_state.sequence_log.insert(0, entry);
    room.manifold_state.sequence_log.truncate(LOG_KEEP);
}

/// What a record's run switched on, in the record's order: the pump before the path it feeds. Whatever
/// else is on was switched on by somebody else, and stays.
fn own_part(rec: &ActiveSequenceRecord) -> Vec<String> {
    let mut list = rec.off.clone();
    if let Some(opened) = &rec.opened {
        list.retain(|e| opened.contains(e));
    }
    list
}

/// Switch these off whatever they read, read them back, send once more to what does not read off
/// -> what still does not. An error is never a reason to skip the next one.
pub(super) async fn switch_off(ctx: Ctx<'_>, entities: &[String]) -> Vec<String> {
    let mut left = dedup(entities.to_vec());
    if ctx.backend.is_shadow() {
        left = ours(ctx, left);
    }
    for _ in 0..2 {
        let mut unproven = Vec::new();
        for e in left {
            let sent = ctx.backend.set_switch_with_readback(&e, false).await;
            // What shadow says it did proves nothing: only a read does.
            let off = matches!(sent, Ok(true))
                && (!ctx.backend.is_shadow() || ctx.is_on(&e).await == Some(false));
            if !off {
                unproven.push(e);
            }
        }
        left = unproven;
        let mut waited = 0.0;
        while !left.is_empty() && waited < CONFIRM_S {
            ctx.clock
                .sleep(Duration::from_secs_f64(CONFIRM_POLL_S))
                .await;
            waited += CONFIRM_POLL_S;
            let mut still = Vec::new();
            for e in left {
                if ctx.is_on(&e).await != Some(false) {
                    still.push(e);
                }
            }
            left = still;
        }
        if left.is_empty() {
            break;
        }
    }
    left
}

/// What of these this controller may have left on. In shadow another controller runs the hardware, so
/// a device this one did not open is not its to wait for.
fn ours(ctx: Ctx, list: Vec<String>) -> Vec<String> {
    match ctx.store.list_opened() {
        Ok(own) => list
            .into_iter()
            .filter(|e| own.iter().any(|d| d.entity_id == *e))
            .collect(),
        Err(_) => list,
    }
}

/// Switch off `list`, and once every part of the record reads off put its volumes back, release
/// its rooms and clear it. -> whether it is closed.
pub(super) async fn close_record(
    ctx: Ctx<'_>,
    rec: &mut ActiveSequenceRecord,
    list: &[String],
) -> Result<bool> {
    let left = switch_off(ctx, list).await;
    for e in list.iter().filter(|e| !left.contains(e)) {
        ctx.note_switched(&rec.held_rooms, e, false)?;
    }
    let now = ctx.clock.now();
    if !left.is_empty() {
        let again = rec
            .alerted_at
            .is_none_or(|at| (now - at).num_seconds() >= REALERT_S || at > now);
        rec.left = left.clone();
        if again {
            rec.alerted_at = Some(now);
        }
        ctx.store.record_active_sequence(rec)?;
        if again && let Some(room) = ctx.store.get_room(&rec.room_id)? {
            let code = if rec.kind == "leak" {
                super::LEAK_CODE
            } else if matches!(rec.kind.as_str(), "dose" | "prime") {
                "CS-801"
            } else {
                "CS-806"
            };
            super::alert_again(
                ctx,
                &room,
                code,
                AlertSeverity::Critical,
                "Hardware does not read off",
                format!(
                    "{} ended, and {} was told to switch off but does not read off. Watering stays held and \
                     the off is sent again on every pass until it does. If it still runs, stop it by hand.",
                    rec.label,
                    left.join(", ")
                ),
            )
            .await;
        }
        return Ok(false);
    }
    for r in std::mem::take(&mut rec.restore) {
        let _putting_back = Restoring::new(&r.entity_id);
        if !ctx.set_volume(&r.entity_id, r.value_ml).await
            && let Some(room) = ctx.store.get_room(&rec.room_id)?
        {
            alert(
                ctx,
                &room,
                "CS-806",
                AlertSeverity::Warning,
                "A dosing pump's volume was not put back",
                format!(
                    "The volume number of {} ({}) could not be set back to {} mL. The pump may keep its \
                     batch recipe there: set it by hand before the next batch.",
                    r.pump_name,
                    r.entity_id,
                    super::dose::g(r.value_ml)
                ),
            )
            .await;
        }
    }
    rec.left.clear();
    if rec.kind == "prime" {
        super::set_prime_flag(ctx, &rec.room_id, None, false)?;
    }
    ctx.store.clear_active_sequence(&rec.id)?;
    release(ctx, rec)?;
    watchdog::settle(ctx.io(), &rec.room_id).await?;
    Ok(true)
}

/// Let the record's rooms water again, unless another record still holds them.
fn release(ctx: Ctx, rec: &ActiveSequenceRecord) -> Result<()> {
    let others = ctx.store.list_active_sequences()?;
    for id in &rec.held_rooms {
        if others.iter().any(|o| o.held_rooms.contains(id)) {
            continue;
        }
        if ctx.store.get_room(id)?.is_some() {
            ctx.store.update_room(id, |r| {
                r.dosing_hold = false;
                r.manifold_state.active_sequence = None;
            })?;
        }
    }
    Ok(())
}

impl Ctx<'_> {
    /// On, off, or None for anything that is not a plain answer.
    pub async fn is_on(&self, entity: &str) -> Option<bool> {
        self.backend.read_entity(entity).await.ok()??.is_on()
    }

    /// A device number in its canonical unit. A unit the table does not know is taken as canonical
    /// only when the device names none.
    pub async fn number(&self, entity: &str, quantity: Quantity) -> Option<f64> {
        let st = self.backend.read_entity(entity).await.ok()??;
        let unit = st.unit_of_measurement.as_deref();
        let read = to_canonical(quantity, st.as_f64()?, unit);
        let unitless = unit.is_none_or(|u| u.trim().is_empty());
        (read.status == UnitStatus::Recognised || unitless)
            .then_some(read.value)
            .flatten()
    }

    /// Set a pump's volume number to `ml`, in the number's own unit, and read it back.
    pub async fn set_volume(&self, entity: &str, ml: f64) -> bool {
        let Ok(Some(st)) = self.backend.read_entity(entity).await else {
            return false;
        };
        let unit = st.unit_of_measurement.unwrap_or_default();
        let per_unit = if unit.trim().is_empty() {
            1.0
        } else {
            let one = to_canonical(Quantity::Volume, 1.0, Some(&unit));
            match one.value.filter(|_| one.status == UnitStatus::Recognised) {
                Some(v) if v > 0.0 => v,
                _ => return false,
            }
        };
        if self
            .backend
            .set_number(entity, ml / per_unit)
            .await
            .is_err()
        {
            return false;
        }
        let mut waited = 0.0;
        loop {
            if self
                .number(entity, Quantity::Volume)
                .await
                .is_some_and(|v| (v - ml).abs() <= 0.5)
            {
                return true;
            }
            if waited >= CONFIRM_S {
                return false;
            }
            self.clock
                .sleep(Duration::from_secs_f64(CONFIRM_POLL_S))
                .await;
            waited += CONFIRM_POLL_S;
        }
    }

    /// Show a switch that was just proven on or off, in every room that maps it.
    pub fn note_switched(&self, rooms: &[String], entity: &str, on: bool) -> Result<()> {
        for id in rooms {
            if self.store.get_room(id)?.is_none() {
                continue;
            }
            let zones = self.store.list_zones(id)?;
            for z in &zones {
                if z.valve_entity.as_deref() == Some(entity) && z.live.valve_open != on {
                    self.store
                        .update_zone(id, z.id, |z| z.live.valve_open = on)?;
                }
            }
            self.store.update_room(id, |r| {
                let is = |mapped: &Option<String>| mapped.as_deref() == Some(entity);
                let HardwareMapping {
                    pump_entity,
                    pump_power_switch_entity,
                    main_line_entity,
                    recirc_valve_entity,
                    manifold_intake_entity,
                    fill_valve_entity,
                    flush_valve_entity,
                    waste_valve_entity,
                    ..
                } = &r.hardware;
                let st = &mut r.manifold_state;
                for (mapped, flag) in [
                    (pump_entity, &mut st.pump_master_on),
                    (pump_power_switch_entity, &mut st.pump_power_on),
                    (main_line_entity, &mut st.main_line_on),
                    (recirc_valve_entity, &mut st.recirc_valve_on),
                    (manifold_intake_entity, &mut st.manifold_intake_on),
                    (fill_valve_entity, &mut st.fill_valve_on),
                    (flush_valve_entity, &mut st.flush_valve_on),
                    (waste_valve_entity, &mut st.waste_valve_on),
                ] {
                    if is(mapped) {
                        *flag = on;
                    }
                }
                for z in &zones {
                    for (mapped, list) in [
                        (&z.valve_entity, &mut st.zone_valves_on),
                        (&z.flush_valve_entity, &mut st.zone_flush_valves_on),
                    ] {
                        if is(mapped) {
                            list.retain(|x| *x != z.id);
                            if on {
                                list.push(z.id);
                            }
                        }
                    }
                }
                if !st.pump_master_on {
                    st.pump_watts = 0.0;
                }
            })?;
        }
        Ok(())
    }
}

/// A record of one or more switches put on or off by hand. Not written yet.
pub(super) fn manual_record(
    ctx: Ctx,
    room: &Room,
    label: &str,
    off: Vec<String>,
) -> ActiveSequenceRecord {
    let now = ctx.clock.now();
    ActiveSequenceRecord {
        id: Uuid::new_v4().to_string(),
        room_id: room.id.clone(),
        kind: "manual".into(),
        label: label.into(),
        started_at: now,
        deadline_at: Some(now),
        boot_id: boot_id().into(),
        opened: Some(dedup(off.clone())),
        off: dedup(off),
        held_rooms: vec![room.id.clone()],
        watering_at_start: room.watering_enabled,
        restore: Vec::new(),
        left: Vec::new(),
        alerted_at: None,
        solenoid: None,
        zone_id: None,
    }
}

/// Record a switch about to go on by hand, and hold the rooms on its plumbing. Refused while a run or
/// a shot uses any of it, or while something else does not read off.
pub(super) fn begin_manual(
    ctx: Ctx,
    room: &Room,
    label: &str,
    solenoid: &str,
    zone_id: Option<u32>,
    entity: &str,
) -> Result<ActiveSequenceRecord> {
    let _one_at_a_time = BEGIN.lock().unwrap_or_else(PoisonError::into_inner);
    let held: Vec<String> = held_rooms(ctx, room)?.into_iter().map(|r| r.id).collect();
    let records = ctx.store.list_active_sequences()?;
    let ours = |r: &ActiveSequenceRecord| r.held_rooms.iter().any(|h| held.contains(h));
    if let Some(other) = records.iter().find(|r| ours(r) && r.kind != "manual") {
        bail!(
            "refused: {} is running or not switched off yet",
            other.label
        );
    }
    if let Some(other) = records.iter().find(|r| ours(r) && !r.left.is_empty()) {
        bail!("refused: {} does not read off yet", other.left.join(", "));
    }
    for id in &held {
        let by_hand = records.iter().any(|r| r.held_rooms.contains(id));
        if !by_hand && ctx.store.get_room(id)?.is_some_and(|r| r.dosing_hold) {
            bail!("refused: the room is held for dosing");
        }
    }
    if (ctx.store.list_active_shots()?.iter()).any(|s| held.contains(&s.room_id)) {
        bail!("refused: a shot is in flight on this plumbing");
    }
    let mut rec = manual_record(ctx, room, label, vec![entity.into()]);
    rec.held_rooms = held;
    rec.solenoid = Some(solenoid.into());
    rec.zone_id = zone_id;
    // Until it reads on and gets its real limit: a request cancelled here is closed soon after.
    rec.deadline_at = Some(rec.started_at + chrono::Duration::seconds(30));
    ctx.store.record_active_sequence(&rec)?;
    for id in &rec.held_rooms {
        ctx.store.update_room(id, |r| r.dosing_hold = true)?;
    }
    Ok(rec)
}

/// Close a record no run in this process owns: switched off, read back, and never resumed. A manual
/// switch inside its time is left on.
pub(super) async fn recover(ctx: Ctx<'_>, mut rec: ActiveSequenceRecord) -> Result<bool> {
    let Some(room) = ctx.store.get_room(&rec.room_id)? else {
        let list = own_part(&rec);
        return close_record(ctx, &mut rec, &list).await;
    };
    let by_hand = rec.kind == "manual";
    let why = if by_hand && rec.left.is_empty() {
        match manual_must_close(ctx, &room, &rec).await {
            Some(why) => why,
            None => return Ok(false),
        }
    } else {
        String::new()
    };
    let first = rec.alerted_at.is_none() && rec.left.is_empty();
    if rec.off.is_empty() {
        rec.off = manifold_entities(ctx, &room)?;
        ctx.store.record_active_sequence(&rec)?;
    }
    for id in &rec.held_rooms {
        if ctx.store.get_room(id)?.is_some_and(|r| !r.dosing_hold) {
            ctx.store.update_room(id, |r| r.dosing_hold = true)?;
        }
    }
    let mut list = own_part(&rec);
    if by_hand {
        // Never close the pump's last way out while it runs.
        let last_way = !matches!(rec.solenoid.as_deref(), Some("pump_master" | "pump_power"))
            && super::open_path_without(ctx, &room, rec.off.first().map(String::as_str))
                .await
                .is_err();
        if last_way {
            let hw = &room.hardware;
            let ours = plumbing::ours(ctx.store)?;
            list = [&hw.pump_entity, &hw.pump_power_switch_entity]
                .into_iter()
                .flatten()
                .filter(|e| ours.contains(*e))
                .cloned()
                .chain(list)
                .collect();
        }
    }
    let closed = close_record(ctx, &mut rec, &list).await?;
    if !first || rec.kind == "leak" {
        return Ok(closed);
    }
    let end = if closed {
        "Everything it had on reads off".to_string()
    } else {
        format!("Not off yet: {}", rec.left.join(", "))
    };
    if by_hand {
        let entry = log_entry(ctx, &format!("{} ended", rec.label), "ok", vec![why, end]);
        ctx.store
            .update_room(&rec.room_id, |r| push_log(r, entry))?;
        return Ok(closed);
    }
    super::dose::interrupted(ctx, &rec.room_id, &rec.id)?;
    let steps = vec!["It did not finish and is not continued".into(), end.clone()];
    let entry = log_entry(ctx, &format!("{} interrupted", rec.label), "aborted", steps);
    ctx.store
        .update_room(&rec.room_id, |r| push_log(r, entry))?;
    super::alert_again(
        ctx,
        &room,
        "CS-803",
        AlertSeverity::Warning,
        "A dose or batch was interrupted",
        format!(
            "{} started {} and did not finish: the controller restarted or the request was cancelled. It is not \
             continued. {end}. Check the tank before the next dose.",
            rec.label,
            rec.started_at.format("%Y-%m-%d %H:%M UTC"),
        ),
    )
    .await;
    Ok(closed)
}

/// Whether a manual switch must go off now, and why.
async fn manual_must_close(
    ctx: Ctx<'_>,
    room: &Room,
    rec: &ActiveSequenceRecord,
) -> Option<String> {
    let now = ctx.clock.now();
    if rec.boot_id != boot_id() {
        return Some("the controller restarted".into());
    }
    if rec.deadline_at.is_none_or(|at| now >= at) || now < rec.started_at {
        return Some("its time is up".into());
    }
    if let Some(fault) = &room.hardware_fault_latch {
        return Some(format!("a hardware fault latched: {fault}"));
    }
    if room.manifold_state.leak_detected {
        return Some("a sump water leak was detected".into());
    }
    if rec.watering_at_start && !room.watering_enabled {
        return Some("the room's kill switch was switched off".into());
    }
    if !ctx.backend.is_demo()
        && matches!(rec.solenoid.as_deref(), Some("pump_master" | "pump_power"))
    {
        return match super::runs_dry(ctx, room).await {
            Some(why) => Some(why),
            None => super::open_path(ctx, room).await.err(),
        };
    }
    None
}
