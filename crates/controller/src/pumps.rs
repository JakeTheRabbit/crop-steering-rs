//! Adding, changing, calibrating and removing dosing pumps. A pump doses nothing live until it has its
//! controls, a dosing sensor, a largest dose and a calibration with its date.
use crate::Controller;
use crate::gate::rooms_mapping;
use anyhow::{Context, Result, bail};
use chrono::Duration;
use crop_steering_engine::compute_pump_calibration;
use crop_steering_store::Store;
use crop_steering_store::models::{DosingPump, Room};
use uuid::Uuid;

fn trimmed(e: &mut Option<String>) {
    *e = (e.take())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
}

fn controls(p: &DosingPump) -> [&Option<String>; 3] {
    [&p.power_entity, &p.start_entity, &p.volume_entity]
}

fn number(what: &str, v: f64, low: f64, high: f64) -> Result<()> {
    if !(v.is_finite() && (low..=high).contains(&v)) {
        bail!("{what} must be a number from {low} to {high}");
    }
    Ok(())
}

fn check(store: &Store, room: &Room, pump: &mut DosingPump) -> Result<()> {
    pump.name = pump.name.trim().to_string();
    if pump.name.is_empty() {
        bail!("a dosing pump needs a name");
    }
    for e in [
        &mut pump.power_entity,
        &mut pump.start_entity,
        &mut pump.volume_entity,
        &mut pump.setup.dosing_entity,
        &mut pump.setup.flow_entity,
    ] {
        trimmed(e);
    }
    for (what, e, domains) in [
        (
            "the power switch",
            &pump.power_entity,
            &["switch", "input_boolean"][..],
        ),
        (
            "the start button",
            &pump.start_entity,
            &["button", "input_button", "script"],
        ),
        (
            "the volume number",
            &pump.volume_entity,
            &["number", "input_number"],
        ),
        (
            "the dosing sensor",
            &pump.setup.dosing_entity,
            &["binary_sensor", "sensor", "switch", "input_boolean"],
        ),
        (
            "the flow number",
            &pump.setup.flow_entity,
            &["number", "input_number", "sensor"],
        ),
    ] {
        let Some(e) = e else { continue };
        let ok = e
            .split_once('.')
            .is_some_and(|(d, name)| domains.contains(&d) && !name.is_empty());
        if !ok {
            bail!(
                "{what} cannot be {e}: it must be a {}",
                domains.join(" or ")
            );
        }
    }
    number("the flow", pump.calibrated_ml_per_s, 0.0, 1000.0)?;
    number("the stock", pump.stock_remaining_l, 0.0, 10_000.0)?;
    number("the stock's capacity", pump.stock_capacity_l, 0.0, 10_000.0)?;
    number("the dose per 100 L", pump.target_ml_per_100l, 0.0, 10_000.0)?;
    number("the batch dose", pump.batch_ml, 0.0, 20_000.0)?;
    if let Some(v) = pump.setup.max_ml {
        number("the largest dose", v, 0.1, 20_000.0)?;
    }
    if let Some(v) = pump.setup.max_daily_ml {
        number("the daily limit", v, 0.1, 200_000.0)?;
    }
    // One control on two things would run both with every dose.
    let mine: Vec<&String> = controls(pump).into_iter().flatten().collect();
    if (1..mine.len()).any(|i| mine[..i].contains(&mine[i])) {
        bail!("the pump's power switch, start button and volume number must be three entities");
    }
    for e in mine {
        for other in rooms_mapping(store, e)? {
            let pumps = store.list_dosing_pumps(&other.id)?;
            let own = other.id == room.id
                && pumps
                    .iter()
                    .any(|p| p.id == pump.id && controls(p).into_iter().flatten().any(|x| x == e));
            let elsewhere = (pumps.iter())
                .filter(|p| p.id != pump.id)
                .find(|p| serde_json::to_string(p).is_ok_and(|j| j.contains(&format!("\"{e}\""))));
            if let Some(p) = elsewhere {
                bail!("{e} already belongs to {} in {}", p.name, other.name);
            }
            let hardware = serde_json::to_string(&other.hardware)?;
            let valve = store.list_zones(&other.id)?.iter().any(|z| {
                z.valve_entity.as_ref() == Some(e) || z.flush_valve_entity.as_ref() == Some(e)
            });
            if !own || valve || hardware.contains(&format!("\"{e}\"")) {
                bail!("{e} is already used in {}", other.name);
            }
        }
    }
    Ok(())
}

impl Controller {
    fn dosing_pump(&self, room_id: &str, pump_id: &str) -> Result<Option<DosingPump>> {
        let pumps = self.store.list_dosing_pumps(room_id)?;
        Ok(pumps.into_iter().find(|p| p.id == pump_id))
    }

    /// Not while it may run: what is on is known to the controller by the entities saved now.
    fn at_rest(&self, pump: &DosingPump) -> Result<()> {
        if (pump.power_entity.as_deref()).is_some_and(|e| self.shared.gate.is_opened(e)) {
            bail!(
                "{} may still be running: wait until it reads off",
                pump.name
            );
        }
        Ok(())
    }

    /// Add a dosing pump, or change the one with this id. An empty id makes a new pump. The flow a
    /// person measured needs the date it was measured on; other controls end the old calibration.
    /// -> the pump as it is saved. A new one doses nothing until it has a dosing sensor, a largest dose
    /// and a calibration, by `calibrate_dosing_pump` or typed in.
    pub fn upsert_dosing_pump(&self, room_id: &str, mut pump: DosingPump) -> Result<DosingPump> {
        let room = self.room(room_id)?;
        let _turn = self.turn(&room, false)?;
        pump.id = pump.id.trim().to_string();
        pump.room_id = room_id.to_string();
        let before = self.dosing_pump(room_id, &pump.id)?;
        if pump.id.is_empty() {
            pump.id = format!("pump-{}", Uuid::new_v4());
        } else if before.is_none() {
            for id in self.store.room_ids()? {
                if id != room_id && self.dosing_pump(&id, &pump.id)?.is_some() {
                    bail!("another room has a dosing pump with this id");
                }
            }
        }
        check(&self.store, &room, &mut pump)?;
        let dated = pump.setup.calibrated_at;
        if dated.is_some_and(|at| at > self.clock.now() + Duration::minutes(5)) {
            bail!("the calibration's date is in the future");
        }
        match &before {
            None => {
                (pump.last_dose_at, pump.prime_active) = (None, false);
                if pump.calibrated_ml_per_s > 0.0 && dated.is_none() {
                    bail!("a measured flow needs the date it was measured on");
                }
            }
            Some(old) => {
                self.at_rest(old)?;
                (pump.last_dose_at, pump.prime_active) = (old.last_dose_at, old.prime_active);
                let same_date = dated == old.setup.calibrated_at;
                let new_flow = pump.calibrated_ml_per_s != old.calibrated_ml_per_s;
                if new_flow && pump.calibrated_ml_per_s > 0.0 && dated.is_none() {
                    bail!("a measured flow needs the date it was measured on");
                }
                let other = controls(old) != controls(&pump)
                    || old.setup.flow_entity != pump.setup.flow_entity;
                if other && same_date && !new_flow {
                    // The old measurement was of other plumbing.
                    (pump.calibrated_ml_per_s, pump.setup.calibrated_at) = (0.0, None);
                }
            }
        }
        self.store.upsert_dosing_pump(&pump)?;
        self.updated(room_id);
        Ok(pump)
    }

    /// Take a dosing pump out of the room -> false when there is none with this id.
    pub fn remove_dosing_pump(&self, room_id: &str, pump_id: &str) -> Result<bool> {
        let room = self.room(room_id)?;
        let _turn = self.turn(&room, false)?;
        let Some(pump) = self.dosing_pump(room_id, pump_id)? else {
            return Ok(false);
        };
        self.at_rest(&pump)?;
        let gone = self.store.delete_dosing_pump(room_id, pump_id)?;
        self.updated(room_id);
        Ok(gone)
    }

    /// Save a catch test: what the pump gave in how long.
    pub fn calibrate_dosing_pump(
        &self,
        room_id: &str,
        pump_id: &str,
        measured_ml: f64,
        run_seconds: f64,
    ) -> Result<DosingPump> {
        let flow = compute_pump_calibration(measured_ml, run_seconds)
            .filter(|f| *f > 0.0 && *f <= 1000.0)
            .context("a catch test needs more than 0 mL in 2 seconds or longer")?;
        let room = self.room(room_id)?;
        let _turn = self.turn(&room, false)?;
        let mut pump = self
            .dosing_pump(room_id, pump_id)?
            .with_context(|| format!("dosing pump {pump_id} not found"))?;
        pump.calibrated_ml_per_s = flow;
        pump.setup.calibrated_at = Some(self.clock.now());
        self.store.upsert_dosing_pump(&pump)?;
        self.updated(room_id);
        Ok(pump)
    }
}
