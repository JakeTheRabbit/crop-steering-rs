//! Which entity does what. One relay is one device: an entity moved for one purpose never serves another,
//! or closing the one would cut the other. Only a pump and a main line may serve more than one room.
use crate::gate::lock;
use crate::sensing::mapped;
use crate::{Controller, safety};
use anyhow::Result;
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, DosingPump, HardwareMapping, Room, Zone};
use std::collections::BTreeSet;

/// A change of a mapping that is not safe now, in words for the person who asked.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

fn refuse<T>(why: String) -> Result<T> {
    Err(Refused(why).into())
}

/// Who else may use an entity in the same role.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Shares {
    Nobody,
    /// A room on the same pump or main line: these stand on the shared part of the plumbing.
    SamePlumbing,
    AnyRoom,
}

/// One entity in one role.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Use {
    entity: String,
    role: &'static str,
    room: String,
    /// The zone or dosing pump, or empty for the room's own.
    place: String,
    shares: Shares,
}

fn hardware_uses(room: &str, hw: &HardwareMapping) -> Vec<Use> {
    use Shares::*;
    let one = |role, e: &Option<String>, shares| {
        let entity = e.clone().filter(|_| mapped(e))?;
        Some(Use {
            entity,
            role,
            room: room.into(),
            place: String::new(),
            shares,
        })
    };
    let mut out: Vec<Use> = [
        ("pump", &hw.pump_entity, AnyRoom),
        ("main line", &hw.main_line_entity, AnyRoom),
        ("pump power", &hw.pump_power_switch_entity, SamePlumbing),
        ("recirculation valve", &hw.recirc_valve_entity, SamePlumbing),
        ("manifold intake", &hw.manifold_intake_entity, SamePlumbing),
        ("fill valve", &hw.fill_valve_entity, SamePlumbing),
        ("flush valve", &hw.flush_valve_entity, SamePlumbing),
        ("waste valve", &hw.waste_valve_entity, SamePlumbing),
        ("CO2 valve", &hw.co2_valve_entity, Nobody),
        ("air conditioner", &hw.ac_climate_entity, Nobody),
        ("heater", &hw.heater_entity, Nobody),
        ("dehumidifier 1", &hw.dehumidifier_1_entity, Nobody),
        ("dehumidifier 2", &hw.dehumidifier_2_entity, Nobody),
        ("humidifier", &hw.humidifier_entity, Nobody),
        ("ceiling vent", &hw.ceiling_vent_entity, Nobody),
        ("exhaust fan", &hw.exhaust_fan_entity, Nobody),
        ("intake fan", &hw.intake_fan_entity, Nobody),
        ("circulation fan", &hw.circ_fan_entity, Nobody),
        ("light dimmer", &hw.light_dimmer_entity, Nobody),
        ("watchdog helper", &hw.watchdog_helper_entity, Nobody),
        (
            "other controller's switch",
            &hw.other_controller_switch_entity,
            AnyRoom,
        ),
    ]
    .into_iter()
    .filter_map(|(role, e, shares)| one(role, e, shares))
    .collect();
    let kept: BTreeSet<&String> = hw.keep_on_entities.iter().collect();
    out.extend(
        kept.into_iter()
            .filter_map(|e| one("kept-on switch", &Some(e.clone()), AnyRoom)),
    );
    out
}

fn placed(room: &str, place: &str, uses: &[(&'static str, &Option<String>)]) -> Vec<Use> {
    uses.iter()
        .filter(|(_, e)| mapped(e))
        .filter_map(|(role, e)| {
            Some(Use {
                entity: (*e).clone()?,
                role,
                room: room.into(),
                place: place.into(),
                shares: Shares::Nobody,
            })
        })
        .collect()
}

fn zone_uses(room: &str, z: &Zone) -> Vec<Use> {
    placed(
        room,
        &z.name,
        &[
            ("valve", &z.valve_entity),
            ("flush valve", &z.flush_valve_entity),
        ],
    )
}

fn pump_uses(room: &str, p: &DosingPump) -> Vec<Use> {
    placed(
        room,
        &p.name,
        &[
            ("power switch", &p.power_entity),
            ("start button", &p.start_entity),
            ("volume number", &p.volume_entity),
        ],
    )
}

fn room_uses(store: &Store, room: &Room, zones: &[Zone]) -> Result<Vec<Use>> {
    let mut out = hardware_uses(&room.name, &room.hardware);
    out.extend(zones.iter().flat_map(|z| zone_uses(&room.name, z)));
    for p in store.list_dosing_pumps(&room.id)? {
        out.extend(pump_uses(&room.name, &p));
    }
    Ok(out)
}

fn one_plumbing(a: &HardwareMapping, b: &HardwareMapping) -> bool {
    (mapped(&a.pump_entity) && a.pump_entity == b.pump_entity)
        || (mapped(&a.main_line_entity) && a.main_line_entity == b.main_line_entity)
}

fn clash(a: &Use, b: &Use, same_room: bool, one_plumbing: bool) -> Option<String> {
    let may = a.role == b.role
        && a.shares == b.shares
        && !same_room
        && match a.shares {
            Shares::Nobody => false,
            Shares::SamePlumbing => one_plumbing,
            Shares::AnyRoom => true,
        };
    if a.entity != b.entity || may {
        return None;
    }
    let of = if b.place.is_empty() {
        String::new()
    } else {
        format!(" of {}", b.place)
    };
    Some(format!(
        "{} cannot be the {}: it is already the {}{of} in {}",
        a.entity, a.role, b.role, b.room
    ))
}

/// The first entity of the room that does two things. With `before`, only for what changed since: a
/// room saved before this rule must still take every other setting.
fn doubled(store: &Store, room: &Room, zones: &[Zone], before: &[Use]) -> Result<Option<String>> {
    let own = room_uses(store, room, zones)?;
    let checked = |u: &&Use| !before.contains(u);
    for (i, a) in own.iter().enumerate().filter(|(_, u)| checked(u)) {
        for (_, b) in own.iter().enumerate().filter(|(j, _)| *j != i) {
            if let Some(why) = clash(a, b, true, true) {
                return Ok(Some(why));
            }
        }
    }
    for other in store.list_rooms()?.iter().filter(|r| r.id != room.id) {
        let theirs = room_uses(store, other, &store.list_zones(&other.id)?)?;
        let one = one_plumbing(&room.hardware, &other.hardware);
        for a in own.iter().filter(checked) {
            if let Some(why) = theirs.iter().find_map(|b| clash(a, b, false, one)) {
                return Ok(Some(why));
            }
        }
    }
    Ok(None)
}

/// Why the room's mapping keeps it from going live, or None.
pub(crate) fn fault(store: &Store, room: &Room) -> Result<Option<String>> {
    doubled(store, room, &store.list_zones(&room.id)?, &[])
}

/// What this controller may still have on in a room, or None. Its records name entities, so the mapping
/// stays as it is until they are closed.
pub fn still_open(store: &Store, room_id: &str) -> Result<Option<String>> {
    if let Some(d) = (store.list_opened()?.into_iter()).find(|d| d.room_id == room_id) {
        return Ok(Some(format!(
            "{} may still be on: wait until it reads off",
            d.entity_id
        )));
    }
    let shot = (store.list_active_shots()?.iter()).any(|s| s.room_id == room_id);
    let run = (store.list_active_sequences()?.iter()).any(|r| r.room_id == room_id);
    Ok((shot || run)
        .then(|| "A shot or a dose has not been closed yet: wait until it has ended".into()))
}

/// What keeps the shots of another room on this plumbing off this one's.
fn guards(room: &Room, zones: &[Zone]) -> BTreeSet<String> {
    let hw = &room.hardware;
    [
        &hw.pump_entity,
        &hw.main_line_entity,
        &hw.recirc_valve_entity,
        &hw.manifold_intake_entity,
        &hw.flush_valve_entity,
        &hw.other_controller_switch_entity,
    ]
    .into_iter()
    .chain(
        zones
            .iter()
            .flat_map(|z| [&z.valve_entity, &z.flush_valve_entity]),
    )
    .filter(|e| mapped(e))
    .flatten()
    .cloned()
    .collect()
}

impl Controller {
    /// Whether the room may take this mapping now. Called with `mapping` held.
    fn may_map(&self, room: &Room, zones: &[Zone], new: &Room, new_zones: &[Zone]) -> Result<()> {
        let demo = self.backend.is_demo();
        if room.control_mode == ControlMode::Live && !demo {
            return refuse(format!(
                "{} is live: put it in shadow before its mapping is changed",
                room.name
            ));
        }
        if self.turn(room, false).is_err() {
            return refuse(
                "A shot or a dose is running on this plumbing: change the mapping when it has ended"
                    .into(),
            );
        }
        if let Some(why) = still_open(&self.store, &room.id)? {
            return refuse(why);
        }
        if !demo {
            let sharing = safety::rooms_sharing(&self.store, room)?;
            let live = (sharing[1..].iter()).find(|r| r.control_mode == ControlMode::Live);
            if let Some(live) = live
                && let Some(e) = guards(room, zones)
                    .difference(&guards(new, new_zones))
                    .next()
            {
                return refuse(format!(
                    "{e} cannot be unmapped or changed while {}, which uses the same plumbing, is live",
                    live.name
                ));
            }
        }
        let before = room_uses(&self.store, room, zones)?;
        match doubled(&self.store, new, new_zones, &before)? {
            Some(why) => refuse(why),
            None => Ok(()),
        }
    }

    /// Change a room's settings, and with `hardware` its mapping from what the caller saw to another.
    pub fn edit_room(
        &self,
        room_id: &str,
        hardware: Option<(HardwareMapping, HardwareMapping)>,
        f: impl FnOnce(&mut Room),
    ) -> Result<Room> {
        let _one = lock(&self.shared.mapping);
        let room = self.room(room_id)?;
        let new = match hardware {
            Some((saw, new)) if saw != new => {
                if saw != room.hardware {
                    return refuse("The mapping was changed meanwhile: load it again".into());
                }
                let zones = self.store.list_zones(room_id)?;
                let mut after = room.clone();
                after.hardware = new;
                self.may_map(&room, &zones, &after, &zones)?;
                Some(after.hardware)
            }
            _ => None,
        };
        self.store.update_room(room_id, |r| {
            f(r);
            if let Some(hw) = new {
                r.hardware = hw;
            }
        })
    }

    /// Change a zone, its valves too. A zone that is not there yet is added.
    pub fn edit_zone(&self, zone: &Zone, f: impl FnOnce(&mut Zone)) -> Result<Zone> {
        let _one = lock(&self.shared.mapping);
        let room = self.room(&zone.room_id)?;
        let zones = self.store.list_zones(&room.id)?;
        let at = zones.iter().position(|z| z.id == zone.id);
        let mut new = at.map_or(zone, |i| &zones[i]).clone();
        let was = at.map(|_| (new.valve_entity.clone(), new.flush_valve_entity.clone()));
        f(&mut new);
        let valves = (new.valve_entity.clone(), new.flush_valve_entity.clone());
        if was.unwrap_or_default() != valves {
            let mut after = zones.clone();
            match at {
                Some(i) => after[i] = new.clone(),
                None => after.push(new.clone()),
            }
            self.may_map(&room, &zones, &room, &after)?;
        }
        self.store.upsert_zone(&new)?;
        Ok(new)
    }
}
