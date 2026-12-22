//! Who else uses the pump, the lines and the valves of a room: the other controller of any room on them,
//! and whatever is on that this controller did not switch on. A room that only the other controller knows
//! shows itself by nothing but that.
use crate::gate::{OtherController, other_controller};
use crate::sensing::mapped;
use crate::{Io, actuator, safety};
use anyhow::Result;
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, Room};
use std::collections::{BTreeSet, HashSet};

/// The alert for plumbing somebody else has used for `TELL_AFTER_MIN`.
pub(crate) const CODE: &str = "PLUMBING";
/// Longer than one shot of the other controller takes.
pub(crate) const TELL_AFTER_MIN: i64 = 15;

/// What stands around a room, asked once a pass and again right before each shot.
pub(crate) struct Around {
    /// This room first.
    pub sharing: Vec<Room>,
    /// This room's own other controller.
    pub other: OtherController,
    /// Another room's: why its shots and this one's could meet.
    pub others: Option<String>,
    /// What of the plumbing is on, or may be, and is not this controller's.
    pub in_use: Option<String>,
}

pub(crate) async fn look(io: Io<'_>, room: &Room) -> Result<Around> {
    let sharing = safety::rooms_sharing(io.store, room)?;
    let mut around = Around {
        sharing,
        other: OtherController::Off,
        others: None,
        in_use: None,
    };
    if io.backend.is_demo() {
        return Ok(around);
    }
    around.other = other_controller(io.backend, room).await;
    // In shadow the other controller waters, and this one only imagines.
    if room.control_mode == ControlMode::Live && !io.backend.is_shadow() {
        around.others = others(io, &around.sharing[1..]).await;
        around.in_use = in_use(io, &shot_path(io.store, &around.sharing)?).await?;
    }
    Ok(around)
}

/// Why the other controller of one of these rooms may be watering, or None.
pub(crate) async fn others(io: Io<'_>, rooms: &[Room]) -> Option<String> {
    for r in rooms {
        match other_controller(io.backend, r).await {
            OtherController::Off => {}
            OtherController::On => {
                return Some(format!(
                    "The other controller of {}, which shares this plumbing, is on",
                    r.name
                ));
            }
            OtherController::Unreadable => {
                return Some(format!(
                    "The other controller's switch of {}, which shares this plumbing, cannot be read",
                    r.name
                ));
            }
        }
    }
    None
}

/// The valves that let water out of these rooms' pumps, and with `sources` the pumps and main lines too.
fn path(store: &Store, rooms: &[Room], sources: bool) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for r in rooms {
        let hw = &r.hardware;
        let mut add = |e: &Option<String>| out.extend(e.clone().filter(|_| mapped(e)));
        if sources {
            add(&hw.pump_entity);
            add(&hw.main_line_entity);
        }
        for e in [
            &hw.recirc_valve_entity,
            &hw.manifold_intake_entity,
            &hw.flush_valve_entity,
        ] {
            add(e);
        }
        for z in store.list_zones(&r.id)? {
            add(&z.valve_entity);
            add(&z.flush_valve_entity);
        }
    }
    Ok(out)
}

/// Everything that must be off, or this controller's own, before a shot in one of these rooms.
pub(crate) fn shot_path(store: &Store, rooms: &[Room]) -> Result<BTreeSet<String>> {
    path(store, rooms, true)
}

/// What this controller may have on, by its own records.
pub(crate) fn ours(store: &Store) -> Result<HashSet<String>> {
    let mut out: HashSet<String> = (store.list_opened()?.into_iter())
        .map(|d| d.entity_id)
        .collect();
    for s in store.list_active_shots()? {
        out.extend(actuator::sent_on(&s));
    }
    for r in store.list_active_sequences()? {
        out.extend(r.opened.unwrap_or(r.off));
    }
    Ok(out)
}

/// What of these is on, or cannot be read, and is not this controller's.
pub(crate) async fn in_use(io: Io<'_>, entities: &BTreeSet<String>) -> Result<Option<String>> {
    let ours = ours(io.store)?;
    let mut blind = None;
    for e in entities.iter().filter(|e| !ours.contains(*e)) {
        match on(io, e).await {
            Some(false) => {}
            Some(true) => {
                return Ok(Some(format!(
                    "{e} is on, and this controller did not switch it on"
                )));
            }
            None => {
                blind.get_or_insert_with(|| format!("{e} cannot be read, so it may be on"));
            }
        }
    }
    Ok(blind)
}

/// A valve somebody else has open on the plumbing of these rooms: its pump and line are not to be cut.
pub(crate) async fn other_valve(io: Io<'_>, room: &Room) -> Option<String> {
    let rooms = safety::rooms_sharing(io.store, room).ok()?;
    let ours = ours(io.store).ok()?;
    for e in path(io.store, &rooms, false).ok()? {
        if !ours.contains(&e) && on(io, &e).await == Some(true) {
            return Some(e);
        }
    }
    None
}

async fn on(io: Io<'_>, entity: &str) -> Option<bool> {
    actuator::is_on(io, entity).await
}
