//! The irrigation controller: it reads each room, decides, and moves the plumbing of the rooms it is
//! allowed to.
pub mod actuator;
pub mod ai;
pub mod climate;
pub mod gate;
pub mod manifold;
pub mod mapping;
pub mod monitors;
mod pass;
mod plumbing;
mod pumps;
pub mod safety;
mod sensing;
mod state;
mod sump;
mod turns;
mod watchdog;

pub use sensing::calibrated;

use actuator::Stopping;
use anyhow::{Context, Result, bail};
use crop_steering_ha::HardwareBackend;
use crop_steering_ha::clock::{Clock, SystemClock};
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, Room, ShotEvent, Zone};
use gate::{Gate, OtherController, lock};
use pass::Memory;
use serde::{Deserialize, Serialize};
pub use state::ZoneToday;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tracing::{error, warn};
use turns::{Turn, Turns};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControllerEvent {
    StateUpdated { room_id: String, at: String },
    ShotCompleted { shot: Box<ShotEvent> },
    RoomStopped { room_id: String },
}

/// What everything that reads or moves hardware is handed.
#[derive(Clone, Copy)]
pub struct Io<'a> {
    pub store: &'a Store,
    pub backend: &'a dyn HardwareBackend,
    pub clock: &'a dyn Clock,
}

pub(crate) struct Shared {
    pub gate: Arc<Gate>,
    pub turns: Arc<Turns>,
    /// One room is read at a time, so that all its readings are of one moment. Shots run outside it.
    pub sense: tokio::sync::Mutex<()>,
    /// Held from the check of a mapping to its save, and while a room goes live on the one it was checked with.
    mapping: Mutex<()>,
    rooms: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Memory>>>>,
}

#[derive(Clone)]
pub struct Controller {
    pub store: Store,
    /// Reads anything. A command through it passes only for an entity whose rooms are all live; a
    /// room's own commands go through `room_backend`.
    pub backend: Arc<dyn HardwareBackend>,
    pub clock: Arc<dyn Clock>,
    pub events: broadcast::Sender<ControllerEvent>,
    pub(crate) shared: Arc<Shared>,
}

impl Controller {
    pub fn new(store: Store, backend: Arc<dyn HardwareBackend>) -> Self {
        Self::with_clock(store, backend, Arc::new(SystemClock))
    }

    pub fn with_clock(
        store: Store,
        backend: Arc<dyn HardwareBackend>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let gate = Gate::new(store.clone(), backend, clock.clone());
        let (events, _) = broadcast::channel(128);
        Self {
            store,
            backend: gate.unassigned(),
            clock,
            events,
            shared: Arc::new(Shared {
                gate,
                turns: Arc::default(),
                sense: tokio::sync::Mutex::new(()),
                mapping: Mutex::default(),
                rooms: Mutex::default(),
            }),
        }
    }

    /// The only backend a room's hardware may be moved through: nothing passes while the room is in
    /// shadow, while its other controller is on, or after a STOP ALL that came later than this call.
    pub fn room_backend(&self, room_id: &str) -> Arc<dyn HardwareBackend> {
        self.shared.gate.room(room_id)
    }

    /// For a person's own OFF, which may close what somebody else opened.
    fn by_person(&self, room_id: &str, off: bool) -> Arc<dyn HardwareBackend> {
        if off {
            self.shared.gate.by_person(room_id)
        } else {
            self.room_backend(room_id)
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ControllerEvent> {
        self.events.subscribe()
    }

    pub(crate) fn tell(&self, event: ControllerEvent) {
        let _ = self.events.send(event); // an error only means nobody listens
    }

    fn updated(&self, room_id: &str) {
        self.tell(ControllerEvent::StateUpdated {
            room_id: room_id.to_string(),
            at: self.clock.now().to_rfc3339(),
        });
    }

    fn memory(&self, room_id: &str) -> Arc<tokio::sync::Mutex<Memory>> {
        lock(&self.shared.rooms)
            .entry(room_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(Memory::new(self.clock.now()))))
            .clone()
    }

    fn room(&self, room_id: &str) -> Result<Room> {
        self.store
            .get_room(room_id)?
            .with_context(|| format!("room {room_id} not found"))
    }

    /// Run every room's pass at the poll interval. A room still busy with its shots misses its turn
    /// and holds up no other.
    pub fn spawn(self) {
        tokio::spawn(async move {
            loop {
                let secs = self
                    .store
                    .get_settings()
                    .map_or(15, |s| s.poll_interval_s)
                    .clamp(5, 120);
                match self.store.room_ids() {
                    Ok(ids) => {
                        for id in ids {
                            let Ok(mut mem) = self.memory(&id).try_lock_owned() else {
                                continue;
                            };
                            let ctl = self.clone();
                            tokio::spawn(async move { ctl.pass(&mut mem, &id, 1.0).await });
                        }
                    }
                    Err(e) => error!(error = %format!("{e:#}"), "the rooms could not be read"),
                }
                self.clock.sleep(Duration::from_secs(secs)).await;
            }
        });
    }

    /// One pass of every room, one after another. `sim_minutes` is how far the demo's slabs move on.
    pub async fn tick_all_rooms(&self, sim_minutes: f64) -> Result<()> {
        for id in self.store.room_ids()? {
            let mem = self.memory(&id);
            let mut mem = mem.lock().await;
            self.pass(&mut mem, &id, sim_minutes).await;
        }
        Ok(())
    }

    /// A pass whose error stays in its room (CS-212).
    async fn pass(&self, mem: &mut Memory, room_id: &str, sim_minutes: f64) {
        let result = pass::run(self, mem, room_id, sim_minutes).await;
        let backend = self.room_backend(room_id);
        let io = Io {
            store: &self.store,
            backend: backend.as_ref(),
            clock: self.clock.as_ref(),
        };
        let room = match self.store.get_room(room_id) {
            Ok(Some(room)) => room,
            Ok(None) => return,
            Err(e) => {
                return error!(room = room_id, error = %format!("{e:#}"), "the room could not be read");
            }
        };
        match result {
            Ok(()) => monitors::clear(io, &room, "CS-212", None),
            Err(e) => {
                error!(room = room_id, error = %format!("{e:#}"), "the room's pass failed");
                let words = format!(
                    "The pass of this room stopped on an error, so it gets no shots: {e:#}"
                );
                monitors::alert(io, &room, "CS-212", None, "Controller error in room", words).await;
            }
        }
    }

    /// Put a room under this controller, or back to only watching. Live needs the room's name typed
    /// exactly, and the room's other controller switched off.
    pub async fn set_control_mode(
        &self,
        room_id: &str,
        mode: ControlMode,
        confirm_name: &str,
    ) -> Result<Room> {
        self.change_mode(room_id, mode, confirm_name, &[]).await
    }

    /// Take a room live in the middle of the day another controller began, going on where that one is.
    pub async fn take_over(
        &self,
        room_id: &str,
        confirm_name: &str,
        today: &[ZoneToday],
    ) -> Result<Room> {
        self.change_mode(room_id, ControlMode::Live, confirm_name, today)
            .await
    }

    async fn change_mode(
        &self,
        room_id: &str,
        mode: ControlMode,
        confirm_name: &str,
        today: &[ZoneToday],
    ) -> Result<Room> {
        let room = self.room(room_id)?;
        let valves = |zones: Vec<Zone>| -> Vec<_> {
            (zones.into_iter())
                .map(|z| (z.id, z.valve_entity, z.flush_valve_entity))
                .collect()
        };
        let checked = valves(self.store.list_zones(room_id)?);
        if mode == ControlMode::Live {
            if confirm_name != room.name {
                bail!(
                    "type the room's name, {}, exactly to let this controller move its equipment",
                    room.name
                );
            }
            if !self.shared.gate.writes_reach_hardware() {
                bail!("this controller was started in shadow: it switches nothing in any room");
            }
            match self.shared.gate.other_controller(&room).await {
                OtherController::Off => {}
                OtherController::On => bail!(
                    "the other controller of {} is on: switch it off first",
                    room.name
                ),
                OtherController::Unreadable => {
                    bail!(
                        "the other controller's switch of {} cannot be read, so it may be on",
                        room.name
                    )
                }
            }
            let io = Io {
                store: &self.store,
                backend: self.backend.as_ref(),
                clock: self.clock.as_ref(),
            };
            let sharing = safety::rooms_sharing(&self.store, &room)?;
            if let Some(why) = plumbing::others(io, &sharing[1..]).await {
                bail!("{why}: two controllers must never use one pump");
            }
            let path = plumbing::shot_path(&self.store, &sharing)?;
            if let Some(why) = plumbing::in_use(io, &path).await? {
                bail!("{why}: wait until everything on this plumbing reads off");
            }
            if !pass::day_is_known(&room, self.clock.now())? {
                bail!(
                    "this controller did not see today's lights-on in {}, so it would start the day again: a second \
                     ramp and a second day's water. Leave the room in shadow until its lights have come on once",
                    room.name
                );
            }
        }
        // No pass is reading the room while its day is taken over.
        let _sense = match mode {
            ControlMode::Live => Some(self.shared.sense.lock().await),
            ControlMode::Shadow => None,
        };
        let note = match mode {
            ControlMode::Live => "Made live by a person",
            ControlMode::Shadow => "Put in shadow by a person",
        };
        let was = room.control_mode;
        {
            let _one = lock(&self.shared.mapping);
            if mode == ControlMode::Live {
                if self.room(room_id)?.hardware != room.hardware
                    || valves(self.store.list_zones(room_id)?) != checked
                {
                    bail!("the room's mapping was changed meanwhile: check it and try again");
                }
                if let Some(why) = mapping::fault(&self.store, &room)? {
                    bail!("{why}");
                }
                let now = self.clock.now();
                for t in today {
                    self.store
                        .update_zone(room_id, t.zone_id, |z| state::take_over(z, t, now))?;
                }
            }
            self.store.set_control_mode(room_id, mode, note)?;
        }
        if mode == ControlMode::Shadow && was == ControlMode::Live {
            // A shot sees it by itself and closes; a dose is asked to.
            manifold::request_stop(room_id);
        }
        self.updated(room_id);
        self.room(room_id)
    }

    /// The hardware a shot or a manifold run of this room can touch, for as long as the turn is kept.
    fn turn(&self, room: &Room, shot: bool) -> Result<Turn> {
        let mut entities: HashSet<String> = gate::water_entities(&self.store, room)?
            .into_iter()
            .collect();
        entities.extend(safety::feed_path(&self.store, room)?);
        self.shared.turns.now(shot, entities).context(
            "Busy: a shot or a dose is running on this plumbing. Try again when it has ended",
        )
    }

    fn allowed(&self, room_id: &str) -> Result<Room> {
        let room = self.room(room_id)?;
        if !self.backend.is_demo() && room.control_mode != ControlMode::Live {
            bail!(
                "{} is in shadow: this controller switches nothing in it",
                room.name
            );
        }
        Ok(room)
    }

    /// Give a zone a shot a person asked for. It passes every guard a shot of the controller does.
    pub async fn run_test_shot(
        &self,
        room_id: &str,
        zone_id: u32,
        duration_s: u64,
    ) -> Result<ShotEvent> {
        let room = self.allowed(room_id)?;
        let turn = self.turn(&room, true)?;
        // On its own task: a caller that goes away must not take the running shot with it.
        let (ctl, id) = (self.clone(), room_id.to_string());
        let shot = tokio::spawn(async move {
            let _turn = turn;
            ctl.test_shot(&id, zone_id, duration_s).await
        })
        .await
        .context("the test shot stopped on an error")??;
        self.tell(ControllerEvent::ShotCompleted {
            shot: Box::new(shot.clone()),
        });
        if shot.status == "failed" {
            bail!("{}", shot.reason);
        }
        Ok(shot)
    }

    async fn test_shot(&self, room_id: &str, zone_id: u32, duration_s: u64) -> Result<ShotEvent> {
        let backend = self.room_backend(room_id);
        let io = Io {
            store: &self.store,
            backend: backend.as_ref(),
            clock: self.clock.as_ref(),
        };
        let mut room = self.room(room_id)?;
        let zone = self
            .store
            .get_zone(room_id, zone_id)?
            .with_context(|| format!("zone {zone_id} not found"))?;
        sensing::feed_and_tank(io, &mut room).await;
        let around = plumbing::look(io, &room).await?;
        let report = safety::before_shot(io, &room, &zone, "test_shot", &around).await?;
        if !report.allowed {
            bail!(
                "Test shot blocked: {}",
                report
                    .blocked_by
                    .unwrap_or_else(|| "a guard holds it".into())
            );
        }
        let sized = safety::size_shot(&room, &zone, 0.0, Some(duration_s as f64), false)
            .map_err(|(code, why)| anyhow::anyhow!("Test shot blocked: {why} ({code})"))?;
        let plan = actuator::ShotPlan {
            kind: "test_shot".into(),
            reason: format!("Manual test shot ({} s)", sized.duration_s),
            size_pct: sized.size_pct,
            duration_s: sized.duration_s,
            litres: sized.litres,
            steering: false,
            learn: false,
            p1_stall_now: 0,
            cut: sized.cut,
        };
        actuator::execute_shot(io, &room, &zone, &plan).await
    }

    /// Everything of the room off, now. It waits for nothing: whatever runs loses the right to switch
    /// anything on before the first OFF is sent.
    pub async fn stop_all(&self, room_id: &str) -> Result<Room> {
        self.shared.gate.stop(room_id);
        let backend = self.shared.gate.by_person(room_id);
        let clock = self.clock.as_ref();
        let room = actuator::stop_all_room(&self.store, backend.as_ref(), clock, room_id).await?;
        self.tell(ControllerEvent::RoomStopped {
            room_id: room_id.to_string(),
        });
        Ok(room)
    }

    /// Let go of a room without a person asking: what it opened is closed, and nothing that somebody else
    /// switched on is touched.
    pub(crate) async fn stop_own(&self, room_id: &str, why: &'static str) -> Result<Room> {
        self.shared.gate.stop(room_id);
        let backend = self.room_backend(room_id);
        let io = Io {
            store: &self.store,
            backend: backend.as_ref(),
            clock: self.clock.as_ref(),
        };
        let room = actuator::stop_room(io, room_id, Stopping::Own(why)).await?;
        self.tell(ControllerEvent::RoomStopped {
            room_id: room_id.to_string(),
        });
        Ok(room)
    }

    /// Before the process ends: nothing goes on any more, and every room's water and CO2 is closed and
    /// proven closed, sent again until it is. The caller limits the time.
    pub async fn close_down(&self) -> Result<()> {
        self.shared.gate.close();
        let mut stopped = HashSet::new();
        loop {
            let opened = self.store.list_opened()?;
            let shots = self.store.list_active_shots()?;
            let mut busy: BTreeSet<String> = (opened.into_iter().map(|d| d.room_id))
                .chain(shots.iter().map(|s| s.room_id.clone()))
                .collect();
            for id in self.store.room_ids()? {
                if climate::gas_until(&self.store, &id)?.is_some() {
                    busy.insert(id);
                }
            }
            let rooms = self.store.room_ids()?;
            busy.retain(|id| rooms.contains(id));
            if busy.is_empty() {
                return Ok(());
            }
            for id in &busy {
                if stopped.insert(id.clone()) {
                    warn!(room = %id, "closing what the room has on before exit");
                }
                if let Err(e) = self.stop_own(id, "the controller is stopping").await {
                    error!(room = %id, error = %format!("{e:#}"), "the room could not be stopped");
                }
            }
            self.clock.sleep(Duration::from_secs(1)).await;
        }
    }

    /// Give a dose a person confirmed, with its whole mixing sequence, unless `bench_calibration` is
    /// for a graduated cylinder outside the tank.
    pub async fn run_dose(
        &self,
        room_id: &str,
        pump_id: &str,
        dose_ml: f64,
        bench_calibration: bool,
    ) -> Result<Room> {
        let room = self.allowed(room_id)?;
        let turn = Some(self.turn(&room, false)?);
        let (ctl, id, pump) = (self.clone(), room_id.to_string(), pump_id.to_string());
        self.apart(room_id, turn, async move {
            let (backend, clock) = (ctl.room_backend(&id), ctl.clock.as_ref());
            manifold::run_sequenced_dose(
                &ctl.store,
                backend.as_ref(),
                clock,
                &id,
                &pump,
                dose_ml,
                bench_calibration,
            )
            .await
        })
        .await
    }

    pub async fn run_manifold_sequence(
        &self,
        room_id: &str,
        action: &str,
        zone_id: Option<u32>,
        duration_s: Option<u32>,
        skip_fill: bool,
    ) -> Result<Room> {
        if action == "all_off" {
            return self.stop_all(room_id).await;
        }
        let room = self.allowed(room_id)?;
        let turn = Some(self.turn(&room, false)?);
        let (ctl, id, action) = (self.clone(), room_id.to_string(), action.to_string());
        self.apart(room_id, turn, async move {
            let (backend, clock) = (ctl.room_backend(&id), ctl.clock.as_ref());
            manifold::run_manifold_sequence(
                &ctl.store,
                backend.as_ref(),
                clock,
                &id,
                &action,
                zone_id,
                duration_s,
                skip_fill,
            )
            .await
        })
        .await
    }

    /// Run a sequence on its own task, so that a request that is dropped does not leave it half done.
    async fn apart<T: Send + 'static>(
        &self,
        room_id: &str,
        turn: Option<Turn>,
        what: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        let done = tokio::spawn(async move {
            let _turn = turn;
            what.await
        })
        .await
        .context("the sequence stopped on an error")?;
        self.updated(room_id);
        done
    }

    /// Switch one valve or the pump by hand. Off needs no turn: it must work while anything runs.
    pub async fn toggle_solenoid(
        &self,
        room_id: &str,
        solenoid: &str,
        on: bool,
        zone_id: Option<u32>,
    ) -> Result<Room> {
        let room = self.allowed(room_id)?;
        let turn = on.then(|| self.turn(&room, false)).transpose()?;
        let (ctl, id, solenoid) = (self.clone(), room_id.to_string(), solenoid.to_string());
        self.apart(room_id, turn, async move {
            let (backend, clock) = (ctl.by_person(&id, !on), ctl.clock.as_ref());
            manifold::toggle_solenoid(
                &ctl.store,
                backend.as_ref(),
                clock,
                &id,
                &solenoid,
                on,
                zone_id,
            )
            .await
        })
        .await
    }

    pub async fn set_pump_prime(
        &self,
        room_id: &str,
        pump_id: Option<&str>,
        active: bool,
    ) -> Result<()> {
        let room = self.allowed(room_id)?;
        let turn = active.then(|| self.turn(&room, false)).transpose()?;
        let (ctl, id, pump) = (
            self.clone(),
            room_id.to_string(),
            pump_id.map(str::to_string),
        );
        self.apart(room_id, turn, async move {
            let (backend, clock) = (ctl.by_person(&id, !active), ctl.clock.as_ref());
            manifold::set_pump_prime(
                &ctl.store,
                backend.as_ref(),
                clock,
                &id,
                pump.as_deref(),
                active,
            )
            .await
        })
        .await
    }

    /// A person saved the room's settings.
    pub fn settings_saved(&self, room: &Room) -> Result<()> {
        let (backend, clock) = (self.room_backend(&room.id), self.clock.as_ref());
        manifold::settings_saved(&self.store, backend.as_ref(), clock, room)
    }

    pub async fn set_sump_leak(&self, room_id: &str, leaking: bool) -> Result<Room> {
        if leaking {
            self.shared.gate.stop(room_id);
        }
        let (backend, clock) = (self.by_person(room_id, leaking), self.clock.as_ref());
        let done =
            manifold::set_sump_leak_state(&self.store, backend.as_ref(), clock, room_id, leaking)
                .await;
        self.updated(room_id);
        done
    }

    /// Answer a person's question about the room. It changes nothing.
    pub async fn ask_ai(&self, room_id: &str, question: &str) -> Result<ai::AiAskAnswer> {
        ai::ask_ai(&self.store, self.clock.as_ref(), room_id, question).await
    }

    /// A climate command a person gave, through the room's own gate.
    pub async fn apply_climate_command(
        &self,
        room_id: &str,
        cmd: &climate::ManualClimateCommand,
    ) -> Result<Room> {
        let mut room = self.allowed(room_id)?;
        let (backend, clock) = (self.room_backend(room_id), self.clock.as_ref());
        climate::apply_manual_climate_command(&self.store, backend.as_ref(), clock, &mut room, cmd)
            .await?;
        self.store.upsert_room(&room)?;
        self.updated(room_id);
        self.room(room_id)
    }
}
