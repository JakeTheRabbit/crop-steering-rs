//! The one place a command can reach hardware through.
//!
//! Every backend the controller hands out is a `RoomGate`. Whatever calls it (a shot, a dose, the
//! climate loop, the API, the AI), nothing moves for a room that is not live, or while another
//! controller waters the room, or after a STOP ALL that came later than the hand-out.
use crate::{plumbing, safety, watchdog};
use anyhow::{Result, bail};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use crop_steering_ha::clock::Clock;
use crop_steering_ha::{EntityState, HardwareBackend};
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, DosingPump, OpenedDevice, Room};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

type OneAtATime = HashMap<(usize, String), Arc<tokio::sync::Mutex<()>>>;
static ONE_AT_A_TIME: LazyLock<Mutex<OneAtATime>> = LazyLock::new(Mutex::default);

/// Wait until nobody else does `what` with this store, and keep it until the guard is dropped.
pub(crate) async fn alone(store: &Store, what: String) -> tokio::sync::OwnedMutexGuard<()> {
    let one = lock(&ONE_AT_A_TIME)
        .entry((store.id(), what))
        .or_default()
        .clone();
    one.lock_owned().await
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the other controller's kill switch says about this room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtherController {
    /// None mapped, or it reads off.
    Off,
    On,
    Unreadable,
}

pub struct Gate {
    inner: Arc<dyn HardwareBackend>,
    store: Store,
    clock: Arc<dyn Clock>,
    /// Water and gas devices this controller switched on and has not proven off. True once an OFF
    /// was sent.
    opened: Mutex<HashMap<String, bool>>,
    /// STOP ALL counts here: a sequence begun before it may switch nothing more on.
    stops: Mutex<HashMap<String, u64>>,
    /// The process is stopping: nothing goes on any more.
    closing: AtomicBool,
}

/// Volume numbers of dosing pumps that are being put back to what they were.
static RESTORING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// While it lives, putting this number back passes a STOP ALL and a change to shadow: a run changed it,
/// and ends only once it has its old value again.
pub(crate) struct Restoring(String);

impl Restoring {
    pub fn new(entity: &str) -> Self {
        lock(&RESTORING).insert(entity.to_string());
        Self(entity.to_string())
    }
}

impl Drop for Restoring {
    fn drop(&mut self) {
        lock(&RESTORING).remove(&self.0);
    }
}

pub(crate) async fn other_controller(
    backend: &dyn HardwareBackend,
    room: &Room,
) -> OtherController {
    let entity = match room.hardware.other_controller_switch_entity.as_deref() {
        Some(e) if !e.trim().is_empty() => e,
        _ => return OtherController::Off,
    };
    match backend.read_entity(entity).await {
        Ok(Some(s)) => match s.is_on() {
            Some(true) => OtherController::On,
            Some(false) => OtherController::Off,
            None => OtherController::Unreadable,
        },
        _ => OtherController::Unreadable,
    }
}

enum Write<'a> {
    On(&'a str),
    Off(&'a str),
    /// A number, a mode or a button: it can start something, so it is held to what an ON is.
    Set(&'a str),
}

impl Gate {
    pub fn new(store: Store, inner: Arc<dyn HardwareBackend>, clock: Arc<dyn Clock>) -> Arc<Self> {
        let opened = store
            .list_opened()
            .unwrap_or_else(|e| {
                tracing::error!(error = %format!("{e:#}"), "the devices left on could not be read");
                Vec::new()
            })
            .into_iter()
            .map(|d| (d.entity_id, false))
            .collect();
        Arc::new(Self {
            inner,
            store,
            clock,
            opened: Mutex::new(opened),
            stops: Mutex::default(),
            closing: AtomicBool::new(false),
        })
    }

    /// The backend for one room, valid until the next STOP ALL of that room.
    pub fn room(self: &Arc<Self>, room_id: &str) -> Arc<dyn HardwareBackend> {
        Arc::new(RoomGate {
            gate: self.clone(),
            stops: Some(self.stops(room_id)),
            room_id: Some(room_id.to_string()),
            releasing: false,
            by_person: false,
        })
    }

    /// As `room`, for an OFF a person asked for: it closes the room's water whoever opened it.
    pub fn by_person(self: &Arc<Self>, room_id: &str) -> Arc<dyn HardwareBackend> {
        Arc::new(RoomGate {
            gate: self.clone(),
            stops: Some(self.stops(room_id)),
            room_id: Some(room_id.to_string()),
            releasing: false,
            by_person: true,
        })
    }

    /// For letting go of what this controller left running in a room it no longer runs: everything
    /// but an ON passes, whatever mode the room is in and whoever has it now.
    pub fn releasing(self: &Arc<Self>, room_id: &str) -> Arc<dyn HardwareBackend> {
        Arc::new(RoomGate {
            gate: self.clone(),
            stops: Some(self.stops(room_id)),
            room_id: Some(room_id.to_string()),
            releasing: true,
            by_person: false,
        })
    }

    /// For callers that name no room: a command passes only when every room that maps the entity is
    /// live, and an entity no room maps is refused.
    pub fn unassigned(self: &Arc<Self>) -> Arc<dyn HardwareBackend> {
        Arc::new(RoomGate {
            gate: self.clone(),
            stops: None,
            room_id: None,
            releasing: false,
            by_person: false,
        })
    }

    pub fn writes_reach_hardware(&self) -> bool {
        !self.inner.is_shadow()
    }

    pub fn stop(&self, room_id: &str) {
        *lock(&self.stops).entry(room_id.to_string()).or_default() += 1;
    }

    /// For the end of the process: from here on nothing is switched on or set.
    pub fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
    }

    fn stops(&self, room_id: &str) -> u64 {
        lock(&self.stops).get(room_id).copied().unwrap_or(0)
    }

    pub fn is_opened(&self, entity: &str) -> bool {
        lock(&self.opened).contains_key(entity)
    }

    pub async fn other_controller(&self, room: &Room) -> OtherController {
        other_controller(self.inner.as_ref(), room).await
    }

    /// Forget a device: somebody else has it now.
    pub fn disown(&self, entity: &str) -> Result<()> {
        self.store.clear_opened(entity)?;
        lock(&self.opened).remove(entity);
        Ok(())
    }

    fn proven_off(&self, entity: &str) {
        let mut opened = lock(&self.opened);
        if opened.get(entity) == Some(&true) && self.store.clear_opened(entity).is_ok() {
            opened.remove(entity);
        }
    }
}

/// Water and gas devices of a room: what must be proven off again once it was switched on.
pub(crate) fn water_entities(store: &Store, room: &Room) -> Result<HashSet<String>> {
    let hw = &room.hardware;
    let mut out: HashSet<String> = [
        &hw.pump_entity,
        &hw.pump_power_switch_entity,
        &hw.main_line_entity,
        &hw.recirc_valve_entity,
        &hw.manifold_intake_entity,
        &hw.fill_valve_entity,
        &hw.flush_valve_entity,
        &hw.waste_valve_entity,
        &hw.co2_valve_entity,
    ]
    .into_iter()
    .flatten()
    .cloned()
    .collect();
    for z in store.list_zones(&room.id)? {
        out.extend(z.valve_entity);
        out.extend(z.flush_valve_entity);
    }
    for p in store.list_dosing_pumps(&room.id)? {
        out.extend(p.power_entity);
    }
    Ok(out)
}

/// The devices water runs through: `water_entities` without the CO2 valve, which is one room's alone.
fn feeds(store: &Store, room: &Room) -> Result<HashSet<String>> {
    let mut out = water_entities(store, room)?;
    if let Some(gas) = &room.hardware.co2_valve_entity {
        out.remove(gas);
    }
    Ok(out)
}

fn mentions(v: &Value, entity: &str) -> bool {
    match v {
        Value::String(s) => s == entity,
        Value::Array(a) => a.iter().any(|x| mentions(x, entity)),
        Value::Object(o) => o.values().any(|x| mentions(x, entity)),
        _ => false,
    }
}

/// The rooms that map an entity anywhere in their hardware, zones or dosing pumps.
pub(crate) fn rooms_mapping(store: &Store, entity: &str) -> Result<Vec<Room>> {
    let mut out = Vec::new();
    for room in store.list_rooms()? {
        let hit = mentions(&serde_json::to_value(&room.hardware)?, entity)
            || store.list_zones(&room.id)?.iter().any(|z| {
                [&z.valve_entity, &z.flush_valve_entity]
                    .into_iter()
                    .flatten()
                    .any(|e| e == entity)
            })
            || store
                .list_dosing_pumps(&room.id)?
                .iter()
                .any(|p| serde_json::to_value(p).is_ok_and(|v| mentions(&v, entity)));
        if hit {
            out.push(room);
        }
    }
    Ok(out)
}

pub struct RoomGate {
    gate: Arc<Gate>,
    room_id: Option<String>,
    stops: Option<u64>,
    releasing: bool,
    by_person: bool,
}

impl RoomGate {
    fn rooms(&self, entity: &str) -> Result<Vec<Room>> {
        match &self.room_id {
            Some(id) => Ok(self.gate.store.get_room(id)?.into_iter().collect()),
            None => rooms_mapping(&self.gate.store, entity),
        }
    }

    /// Whether this command goes to the hardware. False: dropped, as in shadow. Err: refused.
    async fn passes(&self, write: Write<'_>) -> Result<bool> {
        if self.gate.inner.is_demo() {
            return Ok(true);
        }
        let entity = match write {
            Write::On(e) | Write::Off(e) | Write::Set(e) => e,
        };
        if self.releasing {
            return Ok(!matches!(write, Write::On(_)));
        }
        let off = matches!(write, Write::Off(_));
        // What this controller opened it may always close, whatever mode the room is in now.
        if off && self.gate.is_opened(entity) {
            return Ok(true);
        }
        let rooms = self.rooms(entity)?;
        if !self.permits(entity, &rooms, !off)? {
            return Ok(false);
        }
        if off {
            return self.may_close(entity, &rooms).await;
        }
        let mut others = rooms.clone();
        if matches!(write, Write::On(_)) {
            // One pump, two controllers: the switch of every room on it counts.
            for room in &rooms {
                if feeds(&self.gate.store, room)?.contains(entity) {
                    others.extend(safety::rooms_sharing(&self.gate.store, room)?);
                }
            }
        }
        for room in &others {
            match self.gate.other_controller(room).await {
                OtherController::Off => {}
                OtherController::On => {
                    bail!(
                        "the other controller of {} is on: {entity} not switched",
                        room.name
                    )
                }
                OtherController::Unreadable => bail!(
                    "the other controller's switch of {} cannot be read: {entity} not switched",
                    room.name
                ),
            }
        }
        // Reading that took time, and a person may have used it.
        self.permits(entity, &self.rooms(entity)?, true)
    }

    /// An OFF for what this controller did not open. Water of somebody else's is left on, and said to be:
    /// taken for closed, it would hold the next shot for no reason anybody could see.
    async fn may_close(&self, entity: &str, rooms: &[Room]) -> Result<bool> {
        if self.by_person || plumbing::ours(&self.gate.store)?.contains(entity) {
            return Ok(true);
        }
        for room in rooms {
            if !feeds(&self.gate.store, room)?.contains(entity) {
                continue;
            }
            let state = self.gate.inner.read_entity(entity).await?;
            if state.and_then(|s| s.is_on()) != Some(false) {
                bail!("{entity} was not switched on by this controller, so it is not switched off");
            }
        }
        Ok(true)
    }

    /// `starts`: it can start something, so it needs more than an OFF does.
    fn permits(&self, entity: &str, rooms: &[Room], starts: bool) -> Result<bool> {
        if rooms.is_empty() {
            bail!("{entity} is not mapped to a room, so it is not switched");
        }
        if rooms.iter().any(|r| r.control_mode != ControlMode::Live) {
            return Ok(false);
        }
        if starts && self.gate.closing.load(Ordering::SeqCst) {
            bail!("the controller is stopping: {entity} is not switched");
        }
        if let (Some(id), Some(at_start)) = (&self.room_id, self.stops)
            && starts
            && self.gate.stops(id) != at_start
        {
            bail!("STOP ALL was pressed: {entity} stays off");
        }
        Ok(true)
    }

    /// Is this number on record as changed by a run, and being put back now?
    fn puts_back(&self, entity: &str) -> Result<bool> {
        Ok(lock(&RESTORING).contains(entity)
            && (self.gate.store.list_active_sequences()?.iter())
                .any(|r| r.restore.iter().any(|v| v.entity_id == entity)))
    }

    fn before_on(&self, entity: &str) -> Result<()> {
        if self.gate.inner.is_demo() {
            return Ok(());
        }
        for room in self.rooms(entity)? {
            if water_entities(&self.gate.store, &room)?.contains(entity) {
                return self.note_opened(entity, room.id);
            }
        }
        Ok(())
    }

    /// On disk first: a crash between the two must still find it.
    fn note_opened(&self, entity: &str, room_id: String) -> Result<()> {
        self.gate.store.note_opened(&OpenedDevice {
            entity_id: entity.to_string(),
            room_id,
            at: self.gate.clock.now(),
        })?;
        lock(&self.gate.opened).insert(entity.to_string(), false);
        Ok(())
    }

    /// A button is pressed only to start a dosing pump, and the pump's power is then this
    /// controller's to switch off, whatever becomes of the room.
    fn before_press(&self, button: &str) -> Result<()> {
        if self.gate.inner.is_demo() {
            return Ok(());
        }
        for room in self.rooms(button)? {
            let pumps = self.gate.store.list_dosing_pumps(&room.id)?;
            let is_start = |p: &&DosingPump| p.start_entity.as_deref() == Some(button);
            if let Some(pump) = pumps.iter().find(is_start) {
                return match pump
                    .power_entity
                    .as_deref()
                    .filter(|e| !e.trim().is_empty())
                {
                    Some(power) => self.note_opened(power, room.id),
                    None => bail!(
                        "{button} is not pressed: {} has no power switch to stop it with",
                        pump.name
                    ),
                };
            }
        }
        bail!("{button} is not pressed: no dosing pump of the room starts with it")
    }

    fn sent_off(&self, entity: &str) {
        if let Some(sent) = lock(&self.gate.opened).get_mut(entity) {
            *sent = true;
        }
    }

    async fn switch_passes(&self, entity: &str, on: bool) -> Result<bool> {
        let write = if on {
            Write::On(entity)
        } else {
            Write::Off(entity)
        };
        let pass = self.passes(write).await?;
        if pass && on {
            self.before_on(entity)?;
        } else if pass {
            self.sent_off(entity);
        }
        Ok(pass)
    }
}

#[async_trait]
impl HardwareBackend for RoomGate {
    fn is_demo(&self) -> bool {
        self.gate.inner.is_demo()
    }

    fn is_shadow(&self) -> bool {
        self.gate.inner.is_shadow()
            || !self.gate.inner.is_demo()
                && !self.releasing
                && self.room_id.as_deref().is_some_and(|id| {
                    !matches!(self.gate.store.get_room(id), Ok(Some(r)) if r.control_mode == ControlMode::Live)
                })
    }

    async fn begin_pass(&self) -> Result<()> {
        self.gate.inner.begin_pass().await
    }

    fn end_pass(&self) {
        self.gate.inner.end_pass();
    }

    async fn read_entity(&self, entity_id: &str) -> Result<Option<EntityState>> {
        let state = self.gate.inner.read_entity(entity_id).await?;
        if state.as_ref().is_some_and(|s| s.is_on() == Some(false)) {
            self.gate.proven_off(entity_id);
        }
        Ok(state)
    }

    async fn set_switch_with_readback(&self, entity_id: &str, turn_on: bool) -> Result<bool> {
        if !self.switch_passes(entity_id, turn_on).await? {
            return Ok(true);
        }
        let read = self
            .gate
            .inner
            .set_switch_with_readback(entity_id, turn_on)
            .await?;
        if read && !turn_on {
            self.gate.proven_off(entity_id);
        }
        Ok(read)
    }

    async fn set_switch(&self, entity_id: &str, on: bool) -> Result<()> {
        if !self.switch_passes(entity_id, on).await? {
            return Ok(());
        }
        self.gate.inner.set_switch(entity_id, on).await
    }

    async fn history(
        &self,
        entity_id: &str,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<(DateTime<Utc>, String)>> {
        self.gate.inner.history(entity_id, since, until).await
    }

    async fn set_number(&self, entity_id: &str, value: f64) -> Result<()> {
        if !self.puts_back(entity_id)? && !self.passes(Write::Set(entity_id)).await? {
            return Ok(());
        }
        self.gate.inner.set_number(entity_id, value).await
    }

    async fn press_button(&self, entity_id: &str) -> Result<()> {
        if !self.passes(Write::On(entity_id)).await? {
            return Ok(());
        }
        self.before_press(entity_id)?;
        // The pump runs from here on: what was read before the press is not true any more.
        self.gate.inner.end_pass();
        self.gate.inner.press_button(entity_id).await
    }

    async fn set_input_text(&self, entity_id: &str, value: &str) -> Result<()> {
        // It moves nothing. A full watchdog helper is emptied by whoever filled it, in shadow too:
        // left full, Home Assistant closes a room another controller now waters.
        let ours = value.is_empty()
            && (self.room_id.as_deref())
                .is_some_and(|id| watchdog::is_ours(&self.gate.store, id, entity_id));
        if !ours && !self.passes(Write::Off(entity_id)).await? {
            return Ok(());
        }
        self.gate.inner.set_input_text(entity_id, value).await
    }

    async fn set_climate(
        &self,
        entity_id: &str,
        hvac_mode: &str,
        temperature_c: Option<f64>,
    ) -> Result<()> {
        let write = if hvac_mode == "off" {
            Write::Off(entity_id)
        } else {
            Write::Set(entity_id)
        };
        if !self.passes(write).await? {
            return Ok(());
        }
        self.gate
            .inner
            .set_climate(entity_id, hvac_mode, temperature_c)
            .await
    }

    async fn set_humidifier(
        &self,
        entity_id: &str,
        on: bool,
        target_rh: Option<f64>,
    ) -> Result<()> {
        let write = if on {
            Write::Set(entity_id)
        } else {
            Write::Off(entity_id)
        };
        if !self.passes(write).await? {
            return Ok(());
        }
        self.gate
            .inner
            .set_humidifier(entity_id, on, target_rh)
            .await
    }

    async fn set_fan_percentage(&self, entity_id: &str, percentage: u8) -> Result<()> {
        if !self.passes(Write::Set(entity_id)).await? {
            return Ok(());
        }
        self.gate
            .inner
            .set_fan_percentage(entity_id, percentage)
            .await
    }

    async fn set_light_brightness_pct(
        &self,
        entity_id: &str,
        on: bool,
        brightness_pct: u8,
    ) -> Result<()> {
        if !self.passes(Write::Set(entity_id)).await? {
            return Ok(());
        }
        self.gate
            .inner
            .set_light_brightness_pct(entity_id, on, brightness_pct)
            .await
    }

    async fn search_entities(
        &self,
        query: &str,
        domain: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EntityState>> {
        self.gate.inner.search_entities(query, domain, limit).await
    }

    /// Silent for a room in shadow: the live controller beside it already tells the grower, and
    /// this one keeps its alerts in the store.
    async fn notify(&self, target: Option<&str>, title: &str, message: &str) -> Result<()> {
        if self.room_id.is_some() && self.is_shadow() {
            return Ok(());
        }
        self.gate.inner.notify(target, title, message).await
    }

    async fn health_check(&self) -> Result<bool> {
        self.gate.inner.health_check().await
    }
}

/// A backend Home Assistant did not answer for: every read fails at once, so a pass runs on what
/// it knows without waiting on the network, and nothing can be switched.
pub(crate) struct Unreadable {
    pub shadow: bool,
}

#[async_trait]
impl HardwareBackend for Unreadable {
    fn is_demo(&self) -> bool {
        false
    }
    fn is_shadow(&self) -> bool {
        self.shadow
    }
    async fn read_entity(&self, _entity_id: &str) -> Result<Option<EntityState>> {
        bail!("Home Assistant cannot be read")
    }
    async fn set_switch_with_readback(&self, entity_id: &str, _turn_on: bool) -> Result<bool> {
        bail!("Home Assistant cannot be read: {entity_id} not switched")
    }
    async fn set_number(&self, entity_id: &str, _value: f64) -> Result<()> {
        bail!("Home Assistant cannot be read: {entity_id} not set")
    }
    async fn press_button(&self, entity_id: &str) -> Result<()> {
        bail!("Home Assistant cannot be read: {entity_id} not pressed")
    }
    async fn set_input_text(&self, entity_id: &str, _value: &str) -> Result<()> {
        bail!("Home Assistant cannot be read: {entity_id} not set")
    }
    async fn search_entities(
        &self,
        _query: &str,
        _domain: Option<&str>,
        _limit: usize,
    ) -> Result<Vec<EntityState>> {
        bail!("Home Assistant cannot be read")
    }
    async fn notify(&self, _target: Option<&str>, _title: &str, _message: &str) -> Result<()> {
        bail!("Home Assistant cannot be read")
    }
    async fn health_check(&self) -> Result<bool> {
        Ok(false)
    }
}
