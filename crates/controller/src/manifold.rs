//! The batch tank and its manifold: dosing pumps, mixing, fill, flush, waste, manual switches and
//! the sump leak stop.
//!
//! Every run is recorded before anything moves and its record goes only once all of it reads off, so
//! a restart, a cancelled request or a panic leaves a record that `service_room` closes.
use crate::{Io, actuator, monitors, plumbing, watchdog};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use crop_steering_engine::{AlertSeverity, Quantity};
use crop_steering_ha::HardwareBackend;
use crop_steering_ha::clock::Clock;
use crop_steering_store::Store;
use crop_steering_store::models::{
    ActiveSequenceRecord, DosingPump, ManifoldState, MixCheck, Room, Zone,
};
use std::collections::BTreeSet;

mod dose;
mod ph;
mod run;
mod tank;

pub(crate) use run::boot_id;
pub use run::request_stop;
pub(crate) use run::stop_users;
use run::{BLIND_S, CONFIRM_S, Plan, Run};
pub use tank::{level_from_distance, level_from_sensor};

/// The mapped leak sensor reads wet.
pub const LEAK_CODE: &str = "CS-321";
/// A leak sensor may read nothing for this long before it holds the room's water: a missed read is
/// no leak.
pub(crate) const LEAK_BLIND_S: i64 = 60;
/// The leak sensor reads nothing. Its own code, so taking this one down never mutes a real leak.
const LEAK_BLIND_CODE: &str = "LEAK-SENSOR";
/// A raw valve or pump switched on by hand goes off by itself after at most this.
const MANUAL_WASTE_S: f64 = 300.0;
const MANUAL_FLUSH_S: f64 = 180.0;
/// A pump primed by hand runs at most this long.
const PRIME_S: f64 = 30.0;
/// The fill valve must read on within this.
const FILL_OPEN_S: f64 = 10.0;
/// A finished batch's tank is read this long after its mix stopped.
const MIX_SETTLE_S: i64 = 300;
/// The refill reminder: reads in a row, seconds between them, points over it that end it.
const REMIND_READS: u32 = 3;
const REMIND_CHECK_S: i64 = 55;
const REMIND_CLEAR_PCT: f64 = 5.0;

/// What every step needs: the records, the hardware and the time.
#[derive(Clone, Copy)]
pub(crate) struct Ctx<'a> {
    pub(crate) store: &'a Store,
    pub(crate) backend: &'a dyn HardwareBackend,
    pub(crate) clock: &'a dyn Clock,
}

impl<'a> Ctx<'a> {
    pub(crate) fn io(&self) -> Io<'a> {
        Io {
            store: self.store,
            backend: self.backend,
            clock: self.clock,
        }
    }
}

/// Alert once per code and room while it lasts.
pub(crate) async fn alert(
    ctx: Ctx<'_>,
    room: &Room,
    code: &str,
    severity: AlertSeverity,
    title: &str,
    message: String,
) {
    if let Err(e) =
        monitors::tell(ctx.io(), room, code, severity, None, title.into(), message).await
    {
        tracing::error!(room = %room.id, code, error = %e, "alert could not be raised");
    }
}

/// Alert again, though one with this code may be up from another event.
pub(crate) async fn alert_again(
    ctx: Ctx<'_>,
    room: &Room,
    code: &str,
    severity: AlertSeverity,
    title: &str,
    message: String,
) {
    if let Err(e) = ctx
        .store
        .clear_alert(ctx.clock.now(), code, Some(&room.id), None)
    {
        tracing::error!(room = %room.id, code, error = %e, "alert could not be cleared");
    }
    alert(ctx, room, code, severity, title, message).await;
}

/// Every pump, valve and dosing pump of a room.
pub(crate) fn water_entities(ctx: Ctx, room: &Room) -> Result<Vec<String>> {
    run::manifold_entities(ctx, room)
}

fn load_room(ctx: Ctx, room_id: &str) -> Result<Room> {
    ctx.store
        .get_room(room_id)?
        .with_context(|| format!("room {room_id} not found"))
}

/// The room's own calendar day. A zone that can't be known falls back to UTC: only daily limits
/// use it, and they still reset once a day.
fn local_day(room: &Room, at: DateTime<Utc>) -> String {
    match room.tz() {
        Ok(tz) => at.with_timezone(&tz).date_naive().to_string(),
        Err(_) => at.date_naive().to_string(),
    }
}

fn refuse_if_faulted(room: &Room) -> Result<()> {
    if room.manifold_state.leak_detected {
        bail!("refused: a sump water leak is detected; clear it first");
    }
    if room.hardware_fault_latch.is_some() {
        bail!("refused: the room has a hardware fault latched");
    }
    Ok(())
}

/// Refuse while something outside holds the tank, or a leak can't be ruled out.
async fn refuse_if_held(ctx: Ctx<'_>, room: &Room) -> Result<()> {
    if ctx.backend.is_shadow() {
        bail!("refused: the room is in shadow, so nothing is sent to its hardware");
    }
    for e in &room.hardware.external_hold_entities {
        match ctx.is_on(e).await {
            Some(false) => {}
            Some(true) => bail!("refused: {e} is on already: something else is dosing"),
            None => bail!("refused: {e} can't be read"),
        }
    }
    if let Some(e) = &room.hardware.leak_sensor_entity {
        match ctx.is_on(e).await {
            Some(false) => {}
            Some(true) => bail!("refused: {e} reads water in the sump"),
            None => bail!("refused: the leak sensor ({e}) can't be read"),
        }
    }
    Ok(())
}

/// Refuse while the other controller of any room on this plumbing may be at work, or something of it is
/// on that this controller did not switch on.
async fn refuse_if_used(ctx: Ctx<'_>, room: &Room) -> Result<()> {
    let rooms = run::held_rooms(ctx, room)?;
    if let Some(why) = plumbing::others(ctx.io(), &rooms[1..]).await {
        bail!("refused: {why}");
    }
    let mut all = BTreeSet::new();
    for r in &rooms {
        all.extend(run::manifold_entities(ctx, r)?);
    }
    if let Some(why) = plumbing::in_use(ctx.io(), &all).await? {
        bail!("refused: {why}");
    }
    Ok(())
}

/// Whether the room's tank can be mixed. A dose never goes into a tank that is not.
fn mixes(ctx: Ctx, room: &Room) -> Result<(), String> {
    if ctx.backend.is_demo() {
        return Ok(());
    }
    let hw = &room.hardware;
    if hw.pump_entity.is_none() {
        return Err("the batch tank has no mixing pump set up, and a dose is never made into a tank that is \
                    not mixed"
            .into());
    }
    if hw.recirc_valve_entity.is_none() {
        return Err(
            "no recirculation valve is set up, so the mix pump would run against closed valves"
                .into(),
        );
    }
    let min_w = room.manifold.mix_min_watts;
    if !(min_w.is_finite() && min_w >= 0.0) {
        return Err("the mix pump's minimum power is not a number".into());
    }
    if min_w > 0.0 && hw.pump_power_sensor_entity.is_none() {
        return Err("the mix pump has a minimum power but no power sensor to read it".into());
    }
    Ok(())
}

/// Open the tank's own loop, then start the pump into it and prove it moves water.
async fn mix(run: &mut Run<'_>) -> Result<()> {
    let r: Result<()> = async {
        let hw = run.room.hardware.clone();
        for valve in [&hw.recirc_valve_entity, &hw.manifold_intake_entity]
            .into_iter()
            .flatten()
        {
            run.on(valve, CONFIRM_S).await?;
        }
        run.wait(2.0).await?;
        run.start_pump("Recirculation open, mix pump on").await
    }
    .await;
    if let Err(e) = r {
        // A stop asked for by a person is not a broken pump.
        if run.check().await.is_ok() {
            run.alerted = true;
            alert(
                run.ctx,
                &run.room,
                "CS-805",
                AlertSeverity::Warning,
                "The mix pump did not start",
                format!(
                    "The controller could not mix the tank: {e}. Nothing more is dosed, and the pump and its \
                     valves are switched off. Check the pump, its power sensor and the mix valves."
                ),
            )
            .await;
        }
        return Err(e);
    }
    Ok(())
}

/// Note a refusal in the room's log and hand it back.
fn refused(ctx: Ctx, room_id: &str, action: &str, why: impl std::fmt::Display) -> anyhow::Error {
    let words = why.to_string();
    let entry = run::log_entry(ctx, action, "blocked", vec![words.clone()]);
    if let Err(e) = ctx.store.update_room(room_id, |r| run::push_log(r, entry)) {
        return e;
    }
    if words.starts_with("refused") {
        anyhow::anyhow!(words)
    } else {
        anyhow::anyhow!("refused: {words}")
    }
}

/// One dose by hand, into a tank that is mixed before, while and after it. `bench_calibration`: the
/// tube is in a measuring cylinder, so nothing but the dosing pump moves.
pub async fn run_sequenced_dose(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
    pump_id: &str,
    dose_ml: f64,
    bench_calibration: bool,
) -> Result<Room> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    let room = load_room(ctx, room_id)?;
    let Some(pump) = store
        .list_dosing_pumps(room_id)?
        .into_iter()
        .find(|p| p.id == pump_id)
    else {
        bail!("dosing pump {pump_id} not found");
    };
    let action = format!(
        "{} · {} ({} mL)",
        if bench_calibration {
            "Bench Calibration"
        } else {
            "Sequenced Dose"
        },
        pump.name,
        dose::g(dose_ml)
    );
    let ready = async {
        refuse_if_faulted(&room).map_err(|e| e.to_string())?;
        if !bench_calibration {
            mixes(ctx, &room)?;
            if let Some(why) = tank::refuses_dose(ctx, &room).await {
                return Err(why);
            }
        }
        dose::check(ctx, &pump, dose_ml).await
    }
    .await;
    let flow = match ready {
        Ok(flow) => flow,
        Err(why) => {
            if why.contains("would take") {
                alert(
                    ctx,
                    &room,
                    "CS-801",
                    AlertSeverity::Critical,
                    "Dosing pump overrun prevented",
                    format!("A dose was refused before it started: {why}."),
                )
                .await;
            }
            return Err(refused(ctx, room_id, &action, why));
        }
    };
    let m = &room.manifold;
    let (premix, postmix) = (m.recirc_premix_s.min(1800), m.recirc_postmix_s.min(1800));
    let plan = Plan {
        kind: if bench_calibration { "bench" } else { "dose" },
        label: format!("Dosing {} ({} mL)", pump.name, dose::g(dose_ml)),
        budget_s: f64::from(premix + postmix) + dose_ml / flow * 1.25 + 20.0 + 600.0,
        off: bench_calibration.then(|| pump.power_entity.clone().into_iter().collect()),
    };
    let mut run = match Run::begin(ctx, room_id, plan).await {
        Ok(run) => run,
        Err(e) => return Err(refused(ctx, room_id, &action, e)),
    };
    let done = async {
        if bench_calibration {
            run.steps.push(
                "Bench calibration: only the dosing pump runs, its tube in a measuring cylinder"
                    .into(),
            );
            return dose::give(&mut run, &pump, dose_ml).await;
        }
        run.isolate().await?;
        mix(&mut run).await?;
        run.wait(f64::from(premix)).await?;
        run.steps.push(format!("Mixed {premix} s before the dose"));
        dose::give(&mut run, &pump, dose_ml).await?;
        run.wait(f64::from(postmix)).await?;
        run.steps.push(format!("Mixed {postmix} s after the dose"));
        if run.demo() {
            demo_dose(ctx, room_id, &pump, dose_ml)?;
        }
        run.stop_pump().await
    }
    .await;
    run.end(action, done).await
}

/// What a dose does to the demo's tank.
fn demo_dose(ctx: Ctx, room_id: &str, pump: &DosingPump, ml: f64) -> Result<()> {
    let role = pump.recipe_role.as_deref().unwrap_or("");
    let round = |v: f64| (v * 100.0).round() / 100.0;
    ctx.store.update_room(room_id, |r| {
        if role == "balance" || role == "ph_up" || pump.product.to_lowercase().contains("balance") {
            r.env.feed_ph = r.env.feed_ph.map(|ph| round((ph + 0.08).min(6.4)));
        } else if role == "ph_down" {
            r.env.feed_ph = r.env.feed_ph.map(|ph| round((ph - 0.08).max(5.0)));
        } else {
            r.env.feed_ec = r
                .env
                .feed_ec
                .map(|ec| round((ec + ml / 1000.0 * 0.35).min(4.0)));
        }
    })?;
    Ok(())
}

/// Named runs of the manifold: `batch_refill`, `fill_tank`, `recirculate`, `flush_mainline`,
/// `flush_table`, `drain_waste` and `all_off`.
#[allow(clippy::too_many_arguments)]
pub async fn run_manifold_sequence(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
    action: &str,
    zone_id: Option<u32>,
    duration_s: Option<u32>,
    skip_fill: bool,
) -> Result<Room> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    match action {
        "all_off" => {
            request_stop(room_id);
            actuator::stop_all_room(store, backend, clock, room_id).await
        }
        "batch_refill" => batch(ctx, room_id, skip_fill).await,
        "fill_tank" => fill_tank(ctx, room_id).await,
        "recirculate" => recirculate(ctx, room_id, duration_s).await,
        "flush_mainline" | "flush_table" | "drain_waste" => {
            discharge(ctx, room_id, action, zone_id, duration_s).await
        }
        other => bail!("unknown manifold sequence '{other}'"),
    }
}

/// The doses of a stage, in the order they must go in.
fn recipe_order(stage: &str) -> Option<&'static [&'static str]> {
    match stage.trim().to_ascii_lowercase().as_str() {
        "veg" => Some(&["balance", "core", "grow", "cleanse"]),
        "flower" | "bloom" => Some(&["balance", "core", "bloom", "cleanse"]),
        "ripen" => Some(&["balance", "bloom", "fade", "cleanse"]),
        _ => None,
    }
}

/// Why a batch must not start, else its doses and how long they may take.
async fn batch_plan(
    ctx: Ctx<'_>,
    room: &Room,
    fresh: bool,
) -> Result<(Vec<(DosingPump, f64)>, f64), String> {
    refuse_if_faulted(room).map_err(|e| e.to_string())?;
    let m = &room.manifold;
    if fresh
        && !ctx.backend.is_demo()
        && let tank::Full::Unknown(why) = tank::full(ctx, room).await
    {
        return Err(why);
    }
    mixes(ctx, room)?;
    if fresh {
        tank_before(ctx, room).await?;
    } else {
        if !ctx.backend.is_demo() && !is_filled(ctx, room).await? {
            return Err("the tank does not read full, and its doses are for a full tank".into());
        }
        no_double_dose(ctx, room).await?;
    }
    let order = recipe_order(&m.batch_recipe_stage).ok_or_else(|| {
        format!(
            "the recipe stage {:?} is not one of Veg, Flower, Ripen",
            m.batch_recipe_stage
        )
    })?;
    let pumps = ctx
        .store
        .list_dosing_pumps(&room.id)
        .map_err(|e| format!("the dosing pumps can't be read ({e})"))?;
    let (mut plan, mut seconds) = (Vec::new(), 0.0);
    for role in order {
        let Some(pump) = pumps
            .iter()
            .find(|p| p.recipe_role.as_deref() == Some(*role) && p.batch_ml != 0.0)
        else {
            continue;
        };
        if !(pump.batch_ml.is_finite() && pump.batch_ml > 0.0) {
            return Err(format!("the recipe amount for {} can't be read", pump.name));
        }
        let ml = dose::whole_ml(pump.batch_ml);
        if ml <= 0.0 {
            continue;
        }
        if let Some(max) = pump.setup.max_ml.filter(|max| ml > *max) {
            return Err(format!(
                "{} mL of {} is more than its {} mL",
                dose::g(ml),
                pump.name,
                dose::g(max)
            ));
        }
        let flow = if ctx.backend.is_demo() {
            dose::check(ctx, pump, ml).await?
        } else {
            dose::flow(ctx, pump).await?
        };
        if let Some(why) = dose::too_long(pump, ml, flow) {
            return Err(why);
        }
        seconds += (ml / flow * 1.25 + 20.0).min(dose::MAX_DOSE_S + 60.0);
        plan.push((pump.clone(), ml));
    }
    Ok((plan, seconds))
}

/// A tank already full enough for a whole recipe.
async fn is_filled(ctx: Ctx<'_>, room: &Room) -> Result<bool, String> {
    if let tank::Level::Pct { low, .. } = tank::level(ctx, room).await
        && low >= 90.0
    {
        return Ok(true);
    }
    match tank::full(ctx, room).await {
        tank::Full::Yes => Ok(true),
        tank::Full::No => Ok(false),
        tank::Full::Unknown(why) => Err(why),
    }
}

/// What a refill starts from.
enum Before {
    /// Near enough to nothing for a whole recipe.
    Empty,
    /// A part of an older batch, at this EC: only the water that is added gets a recipe.
    PartUsed { pct: f64, ec: f64 },
}

/// A tank up to this far above its minimum is a used-up one, but never one with more than a fifth in it.
const NEAR_EMPTY_OVER_PCT: f64 = 5.0;
const NEAR_EMPTY_MOST_PCT: f64 = 20.0;
/// The most EC a refill's own water may bring into the mix.
const WATER_EC: f64 = 0.5;

/// Read the tank before its refill, or say why what goes in could not be worked out.
async fn tank_before(ctx: Ctx<'_>, room: &Room) -> Result<Before, String> {
    if ctx.backend.is_demo() {
        return Ok(Before::Empty);
    }
    let pct = match tank::level(ctx, room).await {
        tank::Level::Pct { high, .. } => high.max(0.0),
        tank::Level::Unreadable(why) => return Err(why),
        tank::Level::NotMapped => {
            return Err(
                "the tank has no level sensor, so how much water a refill adds is not known. Fill the tank with \
                 plain water and use the full-tank dose"
                    .into(),
            );
        }
    };
    let ec = tank::probe(ctx, room, Quantity::Ec).await;
    let near = room.tank_min_pct.max(tank::MIN_PCT) + NEAR_EMPTY_OVER_PCT;
    match ec {
        Some(ec) if pct > near.min(NEAR_EMPTY_MOST_PCT) => Ok(Before::PartUsed { pct, ec }),
        None if pct > near.min(NEAR_EMPTY_MOST_PCT) || room.hardware.feed_ec_entity.is_some() => {
            Err(format!(
                "the tank is at {pct:.0}% and its EC can't be read, so what is in it is not known"
            ))
        }
        _ => Ok(Before::Empty),
    }
}

/// The share of a whole recipe that the water just added needs.
async fn added_share(ctx: Ctx<'_>, room: &Room, before: &Before) -> Result<f64> {
    let Before::PartUsed { pct, .. } = before else {
        return Ok(1.0);
    };
    match tank::level(ctx, room).await {
        tank::Level::Pct { low, .. } => Ok(((low.min(100.0) - pct) / 100.0).clamp(0.0, 1.0)),
        tank::Level::Unreadable(why) => bail!(why),
        tank::Level::NotMapped => bail!("the tank's level is not known any more"),
    }
}

/// The tank is mixed, so the probe reads all of it: no more salt in it than what it held before.
async fn no_double_dose_after(ctx: Ctx<'_>, room: &Room, before: &Before) -> Result<(), String> {
    let (pct, ec) = match before {
        Before::PartUsed { pct, ec } => (*pct, *ec),
        Before::Empty if room.hardware.feed_ec_entity.is_none() => return Ok(()),
        Before::Empty => return no_double_dose(ctx, room).await,
    };
    let max = (ec * pct / 100.0 + WATER_EC).max(room.manifold.double_dose_max_ec);
    double_dose(tank::probe(ctx, room, Quantity::Ec).await, max)
}

/// A whole recipe never goes on top of another one: the tank's EC must read, and read low.
async fn no_double_dose(ctx: Ctx<'_>, room: &Room) -> Result<(), String> {
    let max = room.manifold.double_dose_max_ec;
    double_dose(tank::probe(ctx, room, Quantity::Ec).await, max)
}

fn double_dose(ec: Option<f64>, max: f64) -> Result<(), String> {
    match ec {
        Some(ec) if ec < max => Ok(()),
        Some(ec) => Err(format!(
            "Double-dose guard: Tank EC is already {ec:.2} mS/cm (>= {max:.1} mS/cm limit). Refill with plain water first."
        )),
        None => Err("Double-dose guard: the tank's EC can't be read, so what is in it is not known. Refill with plain water first.".into()),
    }
}

async fn batch(ctx: Ctx<'_>, room_id: &str, skip_fill: bool) -> Result<Room> {
    let room = load_room(ctx, room_id)?;
    let m = &room.manifold;
    // No fresh water goes in when the tank reads full already, so its EC is then checked too.
    let fresh = !skip_fill
        && (ctx.backend.is_demo()
            || (room.hardware.fill_valve_entity.is_some()
                && !matches!(tank::full(ctx, &room).await, tank::Full::Yes)));
    let action = format!(
        "{} · {}",
        if skip_fill {
            "Full-Tank Dose"
        } else {
            "Batch Refill"
        },
        m.batch_recipe_stage
    );
    let (plan, dose_s) = match batch_plan(ctx, &room, fresh).await {
        Ok(p) => p,
        Err(why) => return Err(refused(ctx, room_id, &action, why)),
    };
    let premix = m.recirc_premix_s.min(1800);
    let postmix = m.recirc_postmix_s.min(1800);
    let between = m.stabilize_between_pumps_s.min(1800);
    let ph_s = 3.0 * (dose::MAX_DOSE_S + 60.0 + 30.0 * 60.0);
    let budget_s = fill_timeout_s(&room)
        + f64::from(premix + postmix)
        + f64::from(between) * plan.len() as f64
        + dose_s
        + if m.auto_ph_correct_enabled { ph_s } else { 0.0 }
        + 900.0;
    let mut run = match Run::begin(
        ctx,
        room_id,
        Plan {
            kind: "batch",
            label: action.clone(),
            budget_s,
            off: None,
        },
    )
    .await
    {
        Ok(run) => run,
        Err(e) => return Err(refused(ctx, room_id, &action, e)),
    };
    let done: Result<()> = async {
        run.isolate().await?;
        let mut refill = None;
        if fresh {
            let before = tank_before(ctx, &run.room)
                .await
                .map_err(anyhow::Error::msg)?;
            fill(&mut run).await?;
            let share = added_share(ctx, &run.room, &before).await?;
            if let Before::PartUsed { pct, .. } = &before {
                run.steps.push(format!(
                    "The tank held {pct:.0}% before, so the water added gets {:.0}% of the recipe",
                    share * 100.0
                ));
            }
            refill = Some((before, share));
        } else {
            run.steps
                .push("No fill: the tank reads full already".into());
        }
        mix(&mut run).await?;
        run.wait(f64::from(premix)).await?;
        run.steps
            .push(format!("Mixed {premix} s before the first dose"));
        if !run.demo() {
            // Mixed now, so the probe reads the whole tank: a last look before a whole recipe goes in.
            let room = load_room(ctx, room_id)?;
            match &refill {
                Some((before, _)) => no_double_dose_after(ctx, &room, before).await,
                None => no_double_dose(ctx, &room).await,
            }
            .map_err(anyhow::Error::msg)?;
        }
        let share = refill.map_or(1.0, |(_, share)| share);
        let doses = (plan.iter())
            .map(|(pump, ml)| (pump, dose::whole_ml(ml * share)))
            .filter(|(_, ml)| *ml > 0.0);
        for (i, (pump, ml)) in doses.enumerate() {
            if i > 0 {
                run.wait(f64::from(between)).await?;
                run.steps
                    .push(format!("Mixed {between} s between concentrates"));
            }
            dose::give(&mut run, pump, ml)
                .await
                .with_context(|| pump.name.clone())
                .map_err(|e| anyhow::anyhow!("{e:#}"))?;
        }
        if run.demo() {
            demo_batch(ctx, room_id)?;
        }
        run.wait(f64::from(postmix)).await?;
        run.steps
            .push(format!("Mixed {postmix} s after the last dose"));
        ph::after_batch(&mut run).await?;
        run.stop_pump().await
    }
    .await;
    let ok = done.is_ok();
    let started_at = run.rec.started_at;
    let room = run.end(action, done).await?;
    if !ok {
        return Ok(room);
    }
    let now = ctx.clock.now();
    dose::edit_ledger(ctx, room_id, |b| {
        b.mix = (!bands(&room).is_empty()).then(|| MixCheck {
            batch_at: started_at,
            due: now + chrono::Duration::seconds(MIX_SETTLE_S),
            verdict: None,
            why: None,
        });
    })?;
    Ok(room)
}

fn demo_batch(ctx: Ctx, room_id: &str) -> Result<()> {
    ctx.store.update_room(room_id, |r| {
        r.env.feed_ec = Some(match r.manifold.batch_recipe_stage.as_str() {
            "Veg" => 2.25,
            "Ripen" => 2.05,
            _ => 2.85,
        });
        r.env.feed_ph = Some(5.92);
    })?;
    Ok(())
}

fn fill_timeout_s(room: &Room) -> f64 {
    let min = match room.manifold.fill_timeout_min {
        0 => 15,
        m => m.min(240),
    };
    f64::from(min) * 60.0
}

async fn fill_alert(run: &mut Run<'_>, what: &str) {
    run.alerted = true;
    alert(
        run.ctx,
        &run.room,
        "CS-804",
        AlertSeverity::Warning,
        "The batch tank did not fill",
        format!(
            "The controller could not fill the tank: {what}. It stops here and the fill valve is closed. Check \
             the water supply, the fill valve and the full sensor."
        ),
    )
    .await;
}

/// Fill until the tank reads full. Only a proven-shut waste valve, a sensor that answers and a time
/// limit let the valve open, and it is read back off before anything else happens.
async fn fill(run: &mut Run<'_>) -> Result<()> {
    let ctx = run.ctx;
    if run.demo() {
        run.wait(0.0).await?;
        ctx.store.update_room(&run.room.id, |r| {
            r.env.tank_level_pct = Some(98.0);
            r.env.tank_litres = Some((0.98 * r.env.tank_capacity_l * 10.0).round() / 10.0);
            r.env.ultrasonic_mm = Some(r.manifold.ultrasonic_full_mm + 15.0);
            r.manifold_state.tank_full_sensor = true;
            r.manifold_state.tank_last_filled = Some(ctx.clock.now());
        })?;
        run.steps.push("Tank filled (demo)".into());
        return Ok(());
    }
    let hw = run.room.hardware.clone();
    let Some(valve) = hw.fill_valve_entity else {
        bail!("no fill valve is set up");
    };
    match tank::full(ctx, &run.room).await {
        tank::Full::Yes => {
            run.steps
                .push("No fill: the tank reads full already".into());
            return Ok(());
        }
        tank::Full::Unknown(why) => {
            fill_alert(run, &why).await;
            bail!(why);
        }
        tank::Full::No => {}
    }
    if let Some(waste) = &hw.waste_valve_entity
        && ctx.is_on(waste).await != Some(false)
    {
        bail!("the waste valve ({waste}) does not read off, so the tank is not filled");
    }
    let opened = run.timer();
    if let Err(e) = run.on(&valve, FILL_OPEN_S).await {
        if run.check().await.is_ok() {
            fill_alert(run, &format!("the fill valve did not open ({e})")).await;
        }
        return Err(e);
    }
    let limit = fill_timeout_s(&run.room);
    let mut blind = None;
    let failed = loop {
        match tank::full(ctx, &run.room).await {
            tank::Full::Yes => break None,
            tank::Full::No => blind = None,
            tank::Full::Unknown(why) => {
                let since = blind.get_or_insert_with(|| run.timer());
                if run.secs(since) >= BLIND_S {
                    break Some(format!("while filling, {why}"));
                }
            }
        }
        if let Some(waste) = &hw.waste_valve_entity
            && ctx.is_on(waste).await == Some(true)
        {
            break Some(format!("the waste valve ({waste}) opened while filling"));
        }
        if run.secs(&opened) >= limit {
            break Some(format!(
                "the tank did not read full within {:.0} min",
                limit / 60.0
            ));
        }
        run.check().await?;
        run.nap(2.0).await;
    };
    let closed = run.off(std::slice::from_ref(&valve)).await;
    if let Some(why) = failed {
        fill_alert(run, &why).await;
        bail!(why);
    }
    closed.context("after filling")?;
    let (now, secs) = (ctx.clock.now(), run.secs(&opened));
    ctx.store.update_room(&run.room.id, |r| {
        r.manifold_state.tank_last_filled = Some(now);
        r.manifold_state.tank_full_sensor = true;
    })?;
    run.steps.push(format!(
        "Tank reads full after {secs:.0} s, fill valve reads off"
    ));
    Ok(())
}

async fn fill_tank(ctx: Ctx<'_>, room_id: &str) -> Result<Room> {
    let room = load_room(ctx, room_id)?;
    if !ctx.backend.is_demo() && room.hardware.fill_valve_entity.is_none() {
        bail!("refused: no fill valve is set up");
    }
    let plan = Plan {
        kind: "fill",
        label: "Filling the tank".into(),
        budget_s: fill_timeout_s(&room) + 300.0,
        off: None,
    };
    let mut run = match Run::begin(ctx, room_id, plan).await {
        Ok(run) => run,
        Err(e) => return Err(refused(ctx, room_id, "Fill Tank", e)),
    };
    let done = async {
        run.isolate().await?;
        fill(&mut run).await
    }
    .await;
    run.end("Fill Tank".into(), done).await
}

/// Why the pump must not run now: the tank is empty, or can't be known not to be.
async fn runs_dry(ctx: Ctx<'_>, room: &Room) -> Option<String> {
    match tank::level(ctx, room).await {
        tank::Level::Pct { low, .. } if low <= tank::MIN_PCT => Some(format!(
            "the tank is at {low:.0}%, and the pump would run dry"
        )),
        tank::Level::Unreadable(why) => Some(why),
        _ => None,
    }
}

async fn recirculate(ctx: Ctx<'_>, room_id: &str, duration_s: Option<u32>) -> Result<Room> {
    let room = load_room(ctx, room_id)?;
    let max = room.manifold.manifold_max_run_min.clamp(1, 60) * 60;
    let secs = duration_s
        .unwrap_or(room.manifold.recirc_premix_s)
        .clamp(5, max);
    let action = format!("Recirculate Mix ({secs}s)");
    if let Err(why) = mixes(ctx, &room) {
        return Err(refused(ctx, room_id, &action, why));
    }
    if let Some(why) = runs_dry(ctx, &room).await {
        return Err(refused(ctx, room_id, &action, why));
    }
    let plan = Plan {
        kind: "recirculate",
        label: format!("Recirculating ({secs}s)"),
        budget_s: f64::from(secs) + 300.0,
        off: None,
    };
    let mut run = match Run::begin(ctx, room_id, plan).await {
        Ok(run) => run,
        Err(e) => return Err(refused(ctx, room_id, &action, e)),
    };
    let done = async {
        run.isolate().await?;
        mix(&mut run).await?;
        run.wait(f64::from(secs)).await?;
        run.steps.push(format!("Tank mixed for {secs} s"));
        run.stop_pump().await
    }
    .await;
    run.end(action, done).await
}

/// Pump the tank out through one proven-open path: the main line's flush, a table's flush or waste.
async fn discharge(
    ctx: Ctx<'_>,
    room_id: &str,
    action: &str,
    zone_id: Option<u32>,
    duration_s: Option<u32>,
) -> Result<Room> {
    let room = load_room(ctx, room_id)?;
    let demo = ctx.backend.is_demo();
    let hw = &room.hardware;
    let flush_s = duration_s
        .unwrap_or(room.manifold.flush_duration_s)
        .clamp(3, 180);
    // (what it says, the valves to open in order, seconds, the path it can't do without)
    let (name, valves, secs, missing) = match action {
        "flush_mainline" => (
            format!("Flush Mainline ({flush_s}s)"),
            vec![hw.main_line_entity.clone(), hw.flush_valve_entity.clone()],
            flush_s,
            hw.flush_valve_entity
                .is_none()
                .then(|| "no main line flush valve is set up, so the pump would run against closed valves".to_string()),
        ),
        "flush_table" => {
            let zid = zone_id.context("zone_id required for flush_table")?;
            let zone = ctx
                .store
                .get_zone(room_id, zid)?
                .with_context(|| format!("zone {zid} not found"))?;
            let missing = zone.flush_valve_entity.is_none().then(|| {
                format!(
                    "{} has no flush valve: water through its irrigation valve must be a shot, so it is counted",
                    zone.name
                )
            });
            (
                format!("Flush {} ({flush_s}s)", zone.name),
                vec![hw.main_line_entity.clone(), zone.flush_valve_entity],
                flush_s,
                missing,
            )
        }
        _ => {
            let secs = duration_s.unwrap_or(20).clamp(5, 300);
            (
                format!("Tank Waste Drain ({secs}s)"),
                vec![hw.waste_valve_entity.clone()],
                secs,
                hw.waste_valve_entity
                    .is_none()
                    .then(|| "no waste valve is set up".to_string()),
            )
        }
    };
    if !demo {
        let why = missing.or_else(|| hw.pump_entity.is_none().then(|| "no pump is set up".into()));
        let why = match why {
            Some(w) => Some(w),
            None => runs_dry(ctx, &room).await,
        };
        if let Some(why) = why {
            return Err(refused(ctx, room_id, &name, why));
        }
    }
    let plan = Plan {
        kind: "discharge",
        label: name.clone(),
        budget_s: f64::from(secs) + 300.0,
        off: None,
    };
    let mut run = match Run::begin(ctx, room_id, plan).await {
        Ok(run) => run,
        Err(e) => return Err(refused(ctx, room_id, &name, e)),
    };
    let done: Result<()> = async {
        run.isolate().await?;
        let valves: Vec<String> = valves.into_iter().flatten().collect();
        for v in &valves {
            run.on(v, CONFIRM_S).await?;
        }
        run.steps.push(format!("{} read on", valves.join(", ")));
        // The time runs from the pump's start, so proving its power does not lengthen the flush.
        let pumping = run.timer();
        run.start_pump("Pump on").await?;
        if demo {
            run.wait(0.0).await?;
        }
        while !demo && run.secs(&pumping) < f64::from(secs) {
            run.check().await?;
            if let Some(why) = runs_dry(ctx, &run.room).await {
                if action == "drain_waste" && !why.contains("can't be read") {
                    run.steps
                        .push("The tank reads empty, so the drain ended early".into());
                    break;
                }
                bail!(why);
            }
            let left = f64::from(secs) - run.secs(&pumping);
            run.nap(left.min(1.0)).await;
        }
        run.steps
            .push(format!("Pumped for {:.0} s", run.secs(&pumping)));
        if demo && action == "drain_waste" {
            ctx.store.update_room(room_id, |r| {
                if let Some(pct) = r.env.tank_level_pct {
                    let next = (pct - 12.0).max(5.0);
                    r.env.tank_level_pct = Some(next);
                    r.env.tank_litres =
                        Some((next / 100.0 * r.env.tank_capacity_l * 10.0).round() / 10.0);
                }
            })?;
        }
        run.stop_pump().await
    }
    .await;
    run.end(name, done).await
}

/// Whether the flags show the pump a way out. The demo's rule; live hardware is read (`open_path`).
pub fn has_open_discharge_path(st: &ManifoldState) -> bool {
    st.recirc_valve_on
        || st.waste_valve_on
        || (st.main_line_on
            && (st.flush_valve_on
                || !st.zone_valves_on.is_empty()
                || !st.zone_flush_valves_on.is_empty()))
}

/// Whether the pump has a way out now, read from the valves, without counting `closing`.
async fn open_path_without(ctx: Ctx<'_>, room: &Room, closing: Option<&str>) -> Result<(), String> {
    let hw = &room.hardware;
    let zones = ctx
        .store
        .list_zones(&room.id)
        .map_err(|e| format!("the tables can't be read ({e})"))?;
    let open = async |e: &Option<String>| match e.as_deref() {
        Some(e) if Some(e) != closing => ctx.is_on(e).await == Some(true),
        _ => false,
    };
    if open(&hw.recirc_valve_entity).await || open(&hw.waste_valve_entity).await {
        return Ok(());
    }
    if hw.main_line_entity.is_none() || open(&hw.main_line_entity).await {
        if open(&hw.flush_valve_entity).await {
            return Ok(());
        }
        for z in &zones {
            if open(&z.valve_entity).await || open(&z.flush_valve_entity).await {
                return Ok(());
            }
        }
    }
    Err("no recirculation, waste, flush or table valve reads open for the pump".into())
}

async fn open_path(ctx: Ctx<'_>, room: &Room) -> Result<(), String> {
    open_path_without(ctx, room, None).await
}

/// The entity a switch of the manifold drives, as the setup maps it.
fn solenoid_entity(
    room: &Room,
    zones: &[Zone],
    solenoid: &str,
    zone_id: Option<u32>,
) -> Result<Option<String>> {
    let hw = &room.hardware;
    Ok(match solenoid {
        "pump_power" => hw.pump_power_switch_entity.clone(),
        "pump_master" => hw.pump_entity.clone(),
        "recirc" => hw.recirc_valve_entity.clone(),
        "manifold_intake" => hw.manifold_intake_entity.clone(),
        "fill" => hw.fill_valve_entity.clone(),
        "main_line" => hw.main_line_entity.clone(),
        "flush" => hw.flush_valve_entity.clone(),
        "waste" => hw.waste_valve_entity.clone(),
        "zone_valve" | "zone_flush" => {
            let zid = zone_id.context("zone_id required")?;
            let z = zones
                .iter()
                .find(|z| z.id == zid)
                .with_context(|| format!("zone {zid} not found"))?;
            if solenoid == "zone_flush" {
                z.flush_valve_entity.clone()
            } else {
                z.valve_entity.clone()
            }
        }
        other => bail!("unknown solenoid '{other}'"),
    })
}

/// What must read off before a valve may be opened by hand.
fn conflicts(room: &Room, zones: &[Zone], solenoid: &str) -> Vec<String> {
    let hw = &room.hardware;
    let lines = || {
        [&hw.main_line_entity, &hw.flush_valve_entity]
            .into_iter()
            .chain(
                zones
                    .iter()
                    .flat_map(|z| [&z.valve_entity, &z.flush_valve_entity]),
            )
    };
    let list: Vec<&Option<String>> = match solenoid {
        "waste" => std::iter::once(&hw.fill_valve_entity)
            .chain(lines())
            .collect(),
        "recirc" => vec![&hw.main_line_entity],
        "main_line" => vec![&hw.recirc_valve_entity, &hw.waste_valve_entity],
        "flush" | "zone_valve" | "zone_flush" => vec![&hw.waste_valve_entity],
        _ => Vec::new(),
    };
    list.into_iter().flatten().cloned().collect()
}

/// How long a valve or pump may stay on by hand.
fn manual_limit_s(room: &Room, solenoid: &str) -> f64 {
    let most = f64::from(room.manifold.manifold_max_run_min.clamp(1, 60)) * 60.0;
    match solenoid {
        "waste" => MANUAL_WASTE_S,
        "flush" | "zone_flush" => MANUAL_FLUSH_S,
        "zone_valve" if room.max_shot_duration_s.is_finite() => {
            room.max_shot_duration_s.clamp(1.0, most)
        }
        _ => most,
    }
}

/// One valve or pump by hand. ON obeys the interlocks and goes off by itself; OFF is never refused,
/// and stops whatever run is going.
pub async fn toggle_solenoid(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
    solenoid: &str,
    on: bool,
    zone_id: Option<u32>,
) -> Result<Room> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    let room = load_room(ctx, room_id)?;
    let zones = store.list_zones(room_id)?;
    let entity = solenoid_entity(&room, &zones, solenoid, zone_id)?;
    if backend.is_demo() {
        return demo_toggle(ctx, room, solenoid, on, zone_id, entity).await;
    }
    let Some(entity) = entity else {
        bail!("refused: no {solenoid} is set up in this room");
    };
    if on {
        manual_on(ctx, &room, &zones, solenoid, zone_id, &entity).await?;
    } else {
        request_stop(room_id);
        manual_off(ctx, &room, solenoid, &entity).await?;
    }
    load_room(ctx, room_id)
}

async fn manual_on(
    ctx: Ctx<'_>,
    room: &Room,
    zones: &[Zone],
    solenoid: &str,
    zone_id: Option<u32>,
    entity: &str,
) -> Result<()> {
    if solenoid == "fill" {
        bail!(
            "refused: the fill valve is not opened by hand, since nothing would close it when the tank is full; \
             use Fill Tank"
        );
    }
    refuse_if_faulted(room)?;
    refuse_if_held(ctx, room).await?;
    for other in conflicts(room, zones, solenoid) {
        if ctx.is_on(&other).await != Some(false) {
            bail!("refused: {other} does not read off, and the two must never be open together");
        }
    }
    let pump = matches!(solenoid, "pump_master" | "pump_power");
    if pump {
        if let Err(why) = open_path(ctx, room).await {
            bail!("refused: dead-head protection: {why}. Open one first");
        }
        if let Some(why) = runs_dry(ctx, room).await {
            bail!("refused: {why}");
        }
    }
    refuse_if_used(ctx, room).await?;
    let limit_s = manual_limit_s(room, solenoid);
    let label = format!("{solenoid} by hand");
    let mut rec = run::begin_manual(ctx, room, &label, solenoid, zone_id, entity)?;
    let what = serde_json::json!({"kind": "manual", "what": solenoid});
    let secs = limit_s + watchdog::BY_HAND_SLACK_S;
    watchdog::arm_first(ctx.io(), room, secs, what).await;
    let sent = ctx.backend.set_switch_with_readback(entity, true).await;
    let mut waited = 0.0;
    let mut proven = matches!(sent, Ok(true));
    while !proven && sent.is_ok() && waited < CONFIRM_S {
        ctx.clock.sleep(std::time::Duration::from_millis(500)).await;
        waited += 0.5;
        proven = ctx.is_on(entity).await == Some(true);
    }
    if !proven {
        let list = rec.off.clone();
        run::close_record(ctx, &mut rec, &list).await?;
        bail!("{entity} did not read on, so it was switched off again");
    }
    rec.deadline_at =
        Some(ctx.clock.now() + chrono::Duration::milliseconds((limit_s * 1000.0) as i64));
    ctx.store.record_active_sequence(&rec)?;
    ctx.note_switched(&rec.held_rooms, entity, true)?;
    let entry = run::log_entry(
        ctx,
        &format!("{solenoid} on by hand"),
        "ok",
        vec![format!(
            "{entity} reads on, and goes off by itself within {limit_s:.0} s"
        )],
    );
    ctx.store
        .update_room(&room.id, |r| run::push_log(r, entry))?;
    Ok(())
}

async fn manual_off(ctx: Ctx<'_>, room: &Room, solenoid: &str, entity: &str) -> Result<()> {
    if ctx.backend.is_shadow() {
        // Its hardware is another controller's: nothing is recorded as ours to close.
        return shadow_off(ctx, &[entity.to_string()]).await;
    }
    by_hand_is_over(ctx, room, &[entity.to_string()])?;
    let hw = &room.hardware;
    let mut list = Vec::new();
    // Closing the pump's last way out: the pump goes off first.
    if !matches!(solenoid, "pump_master" | "pump_power" | "fill")
        && open_path_without(ctx, room, Some(entity)).await.is_err()
    {
        list.extend(
            [&hw.pump_entity, &hw.pump_power_switch_entity]
                .into_iter()
                .flatten()
                .cloned(),
        );
    }
    list.push(entity.to_string());
    let words = format!("{} was switched off by hand", list.join(", "));
    actuator::end_users(ctx.store, None, &list, &words)?;
    let mut rec = run::manual_record(ctx, room, &format!("{solenoid} off by hand"), list.clone());
    ctx.store.record_active_sequence(&rec)?;
    by_hand_is_over(ctx, room, &list)?;
    if !run::close_record(ctx, &mut rec, &list).await? {
        bail!(
            "{} was told to switch off but does not read off; it is sent again until it does",
            rec.left.join(", ")
        );
    }
    for mut other in by_hand_is_over(ctx, room, &list)? {
        run::close_record(ctx, &mut other, &[]).await?;
    }
    Ok(())
}

/// End the time of every switch put on by hand that `list` covers, before anything is sent: whatever
/// happens to this request, the next pass closes them.
fn by_hand_is_over(ctx: Ctx, room: &Room, list: &[String]) -> Result<Vec<ActiveSequenceRecord>> {
    let mut over = Vec::new();
    for mut rec in ctx.store.list_active_sequences()? {
        if rec.kind == "manual"
            && rec.solenoid.is_some()
            && rec.room_id == room.id
            && rec.off.iter().all(|e| list.contains(e))
        {
            rec.deadline_at = Some(ctx.clock.now());
            ctx.store.record_active_sequence(&rec)?;
            over.push(rec);
        }
    }
    Ok(over)
}

async fn shadow_off(ctx: Ctx<'_>, list: &[String]) -> Result<()> {
    let left = run::switch_off(ctx, list).await;
    if left.is_empty() {
        return Ok(());
    }
    bail!(
        "the room is in shadow, so {} was not switched off: use the controller that runs it",
        left.join(", ")
    )
}

/// The demo has no valves to read: its flags are the plumbing.
async fn demo_toggle(
    ctx: Ctx<'_>,
    room: Room,
    solenoid: &str,
    on: bool,
    zone_id: Option<u32>,
    entity: Option<String>,
) -> Result<Room> {
    if on {
        refuse_if_faulted(&room)?;
        if matches!(solenoid, "pump_master" | "pump_power")
            && !has_open_discharge_path(&room.manifold_state)
        {
            bail!(
                "Dead-head protection: open Recirculation, Mainline + a Table valve, Flush, or Waste solenoid BEFORE turning on Pump Power!"
            );
        }
        if room.dosing_hold && matches!(solenoid, "main_line" | "zone_valve" | "zone_flush") {
            bail!(
                "Dosing isolation interlock: cannot open mainline or table solenoids during active dosing hold"
            );
        }
    }
    if let Some(e) = &entity
        && !ctx.backend.set_switch_with_readback(e, on).await?
    {
        bail!("{e} did not read {}", if on { "on" } else { "off" });
    }
    if solenoid == "zone_valve"
        && let Some(zid) = zone_id
    {
        ctx.store
            .update_zone(&room.id, zid, |z| z.live.valve_open = on)?;
    }
    ctx.store.update_room(&room.id, |r| {
        let st = &mut r.manifold_state;
        let list = |l: &mut Vec<u32>| {
            l.retain(|z| Some(*z) != zone_id);
            if on {
                l.extend(zone_id);
            }
        };
        match solenoid {
            "pump_power" => st.pump_power_on = on,
            "pump_master" => st.pump_master_on = on,
            "recirc" => st.recirc_valve_on = on,
            "manifold_intake" => st.manifold_intake_on = on,
            "fill" => st.fill_valve_on = on,
            "main_line" => st.main_line_on = on,
            "flush" => st.flush_valve_on = on,
            "waste" => st.waste_valve_on = on,
            "zone_valve" => list(&mut st.zone_valves_on),
            _ => list(&mut st.zone_flush_valves_on),
        }
        if !on && !has_open_discharge_path(st) {
            (st.pump_master_on, st.pump_power_on) = (false, false);
        }
        st.pump_watts = if st.pump_master_on { 284.0 } else { 0.0 };
    })
}

/// Prime one dosing pump: it runs while this call lasts, at most 30 s. `active` false stops every
/// prime of the room (or one pump's) at once, whatever else runs.
pub async fn set_pump_prime(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
    pump_id: Option<&str>,
    active: bool,
) -> Result<()> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    let pumps = store.list_dosing_pumps(room_id)?;
    if !active {
        request_stop(room_id);
        let list: Vec<String> = pumps
            .iter()
            .filter(|p| pump_id.is_none_or(|id| p.id == id))
            .filter_map(|p| p.power_entity.clone())
            .collect();
        if backend.is_shadow() {
            return shadow_off(ctx, &list).await;
        }
        stop_users(store, &list, "its dosing pump was switched off by hand");
        let room = load_room(ctx, room_id)?;
        let mut rec = run::manual_record(ctx, &room, "Prime off", list.clone());
        rec.kind = "prime".into();
        if !list.is_empty() {
            store.record_active_sequence(&rec)?;
        }
        if !run::close_record(ctx, &mut rec, &list).await? {
            bail!(
                "{} was told to switch off but does not read off",
                rec.left.join(", ")
            );
        }
        return Ok(());
    }
    let Some(pump) = pump_id.and_then(|id| pumps.iter().find(|p| p.id == id)) else {
        bail!("refused: name the one pump to prime; two chemicals never run together");
    };
    let room = load_room(ctx, room_id)?;
    let action = format!("Prime · {}", pump.name);
    if backend.is_demo() {
        if let Some(power) = &pump.power_entity {
            backend.set_switch_with_readback(power, true).await?;
        }
        return set_prime_flag(ctx, room_id, Some(&pump.id), true);
    }
    let Some(power) = pump.power_entity.clone() else {
        return Err(refused(
            ctx,
            room_id,
            &action,
            format!("{} has no power switch", pump.name),
        ));
    };
    let why = if !room.watering_enabled {
        Some("the room's kill switch is off".to_string())
    } else if pump.setup.dosing_entity.is_some() && dose::dosing(ctx, pump).await.0 != Some(false) {
        Some(format!("{} reads dosing, or can't be read", pump.name))
    } else if ctx.is_on(&power).await != Some(false) {
        Some(format!("{power} does not read off"))
    } else {
        dose::other_pump_runs(ctx, pump).await
    };
    if let Some(why) = why {
        return Err(refused(ctx, room_id, &action, why));
    }
    let plan = Plan {
        kind: "prime",
        label: format!("Priming {}", pump.name),
        budget_s: PRIME_S + 60.0,
        off: Some(vec![power.clone()]),
    };
    let mut run = match Run::begin(ctx, room_id, plan).await {
        Ok(run) => run,
        Err(e) => return Err(refused(ctx, room_id, &action, e)),
    };
    let done = async {
        set_prime_flag(ctx, room_id, Some(&pump.id), true)?;
        let started = run.timer();
        run.on(&power, CONFIRM_S).await?;
        let left = PRIME_S - run.secs(&started);
        run.wait(left).await?;
        run.steps.push(format!("{} ran {PRIME_S:.0} s", pump.name));
        Ok(())
    }
    .await;
    match run.end(action, done).await {
        // Stopped by hand is how a prime usually ends.
        Err(e) if e.to_string() == "stop requested" => Ok(()),
        r => r.map(|_| ()),
    }
}

/// Show whether pumps are being primed. `pump_id` None: all of the room's.
fn set_prime_flag(ctx: Ctx, room_id: &str, pump_id: Option<&str>, on: bool) -> Result<()> {
    for mut p in ctx.store.list_dosing_pumps(room_id)? {
        if pump_id.is_none_or(|id| p.id == id) && p.prime_active != on {
            p.prime_active = on;
            ctx.store.upsert_dosing_pump(&p)?;
        }
    }
    Ok(())
}

/// The sump is wet: the room latched off, whatever runs told to stop, and every pump and valve of it
/// switched off until each reads off.
pub(crate) async fn trip_leak(ctx: Ctx<'_>, room_id: &str) -> Result<Room> {
    let why =
        format!("Sump water leak detected: the room is stopped and latched off ({LEAK_CODE})");
    let room = ctx.store.update_room(room_id, |r| {
        r.manifold_state.leak_detected = true;
        r.watering_enabled = false;
        r.hardware_fault_latch.get_or_insert_with(|| why.clone());
    })?;
    request_stop(room_id);
    let state = if ctx.backend.is_shadow() {
        "The room is in shadow, so nothing was switched off: stop its water with the controller that runs it"
            .to_string()
    } else {
        let list = run::manifold_entities(ctx, &room)?;
        let words = format!("a leak in {} switched its water off", room.name);
        actuator::end_users(ctx.store, Some(room_id), &list, &words)?;
        let mut rec = run::manual_record(ctx, &room, "Sump leak stop", list.clone());
        rec.kind = "leak".into();
        ctx.store.record_active_sequence(&rec)?;
        if run::close_record(ctx, &mut rec, &list).await? {
            "Every pump and valve of the room reads off".to_string()
        } else {
            format!(
                "{} does not read off and is switched off again on every pass",
                rec.left.join(", ")
            )
        }
    };
    alert_again(
        ctx,
        &room,
        LEAK_CODE,
        AlertSeverity::Critical,
        "Sump Water Leak Detected",
        format!("{why}. {state}. Find the leak and dry the sensor, then clear the leak and the room's fault."),
    )
    .await;
    let entry = run::log_entry(
        ctx,
        "Sump Water Leak Interlock",
        "aborted",
        vec![why, state],
    );
    ctx.store.update_room(room_id, |r| run::push_log(r, entry))
}

/// Report a leak, or clear one. Only a person clears it, and only once a mapped sensor reads dry; the
/// room's fault latch stays until it is cleared too.
pub async fn set_sump_leak_state(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
    leaking: bool,
) -> Result<Room> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    let room = load_room(ctx, room_id)?;
    if leaking {
        return trip_leak(ctx, room_id).await;
    }
    if !backend.is_demo()
        && let Some(e) = &room.hardware.leak_sensor_entity
        && ctx.is_on(e).await != Some(false)
    {
        bail!("refused: {e} does not read dry");
    }
    store.clear_alert(clock.now(), LEAK_CODE, Some(room_id), None)?;
    store.update_room(room_id, |r| r.manifold_state.leak_detected = false)
}

/// The room's tank and manifold, looked after: call it at startup and on every pass. It stops the
/// room on a leak, closes what a crash, a cancelled request or a manual switch left on, and reads a
/// finished batch's tank.
pub async fn service_room(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
) -> Result<()> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    let room = load_room(ctx, room_id)?;
    // Each part runs whatever the one before it met.
    let leak = watch_leak(ctx, &room).await;
    let records = close_orphans(ctx, room_id).await;
    let rest = async {
        if backend.is_demo() || backend.is_shadow() {
            return Ok(());
        }
        let room = load_room(ctx, room_id)?;
        judge_mix(ctx, &room).await?;
        remind(ctx, &room).await
    }
    .await;
    leak.and(records).and(rest)
}

/// The standing pH watch: call it on every pass, apart from the pass itself, since a correction
/// takes many minutes. It does nothing unless the room's watch is switched on.
pub async fn service_ph(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
) -> Result<()> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    let room = load_room(ctx, room_id)?;
    ph::service(ctx, &room).await
}

/// A person saved the room's settings. With pH correction off its lock ends now: it may be on again
/// before the next pass.
pub fn settings_saved(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room: &Room,
) -> Result<()> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    ph::unlock(ctx, room)
}

async fn watch_leak(ctx: Ctx<'_>, room: &Room) -> Result<()> {
    if ctx.backend.is_demo() {
        return Ok(());
    }
    let read = match &room.hardware.leak_sensor_entity {
        Some(e) => ctx.is_on(e).await,
        None => Some(false),
    };
    let st = &room.manifold_state;
    if read == Some(true) {
        if !st.leak_detected || room.hardware_fault_latch.is_none() {
            trip_leak(ctx, &room.id).await?;
        }
        return Ok(());
    }
    let now = ctx.clock.now();
    // Never read: a leak can't be ruled out from the start.
    let recent = |t: DateTime<Utc>| (0..LEAK_BLIND_S).contains(&(now - t).num_seconds());
    let unreadable = read.is_none() && !st.leak_read_at.is_some_and(recent);
    if unreadable {
        alert(
            ctx,
            room,
            LEAK_BLIND_CODE,
            AlertSeverity::Critical,
            "The leak sensor can't be read",
            "The sump's leak sensor gives no reading, so a leak can't be ruled out. Nothing is watered, dosed, \
             filled or flushed until it reads again. Check the sensor, or take it out of the room's setup."
                .into(),
        )
        .await;
    } else if read.is_some() {
        ctx.store
            .clear_alert(now, LEAK_BLIND_CODE, Some(&room.id), None)?;
    }
    ctx.store.update_room(&room.id, |r| {
        r.manifold_state.leak_sensor_unreadable = unreadable;
        if read.is_some() {
            r.manifold_state.leak_read_at = Some(now);
        }
    })?;
    Ok(())
}

/// Close every record of this room that no run in this process owns.
async fn close_orphans(ctx: Ctx<'_>, room_id: &str) -> Result<()> {
    let mut first_error = Ok(());
    for rec in ctx.store.list_active_sequences()? {
        let deleted = rec.room_id != room_id && ctx.store.get_room(&rec.room_id)?.is_none();
        if (rec.room_id != room_id && !deleted) || run::is_live(&rec.id) {
            continue;
        }
        if let Err(e) = run::recover(ctx, rec).await {
            first_error = Err(e);
        }
    }
    first_error?;
    let room = load_room(ctx, room_id)?;
    let records = ctx.store.list_active_sequences()?;
    let primed: Vec<String> = ctx
        .store
        .list_dosing_pumps(room_id)?
        .into_iter()
        .filter(|p| p.prime_active && !ctx.backend.is_demo())
        .filter_map(|p| p.power_entity)
        .collect();
    let mine = |r: &&ActiveSequenceRecord| {
        r.room_id == room_id || r.held_rooms.iter().any(|h| h == room_id)
    };
    if records.iter().any(|r| mine(&r)) {
        return Ok(());
    }
    // A hold or a prime with no record is from before there were records: nothing says what it left on.
    if room.dosing_hold || !primed.is_empty() {
        let mut rec = run::manual_record(
            ctx,
            &room,
            "A dose or batch from before this version",
            Vec::new(),
        );
        rec.opened = None;
        rec.kind = if room.dosing_hold { "sweep" } else { "prime" }.into();
        if !room.dosing_hold {
            rec.off = primed;
        }
        ctx.store.record_active_sequence(&rec)?;
        run::recover(ctx, rec).await?;
    }
    Ok(())
}

/// The bands a finished batch's tank is checked against: each mapped probe with a band.
fn bands(room: &Room) -> Vec<(Quantity, &'static str, (f64, f64))> {
    let hw = &room.hardware;
    [
        (
            &hw.feed_ec_entity,
            Quantity::Ec,
            "EC",
            (room.feed_ec_min, room.feed_ec_max),
        ),
        (
            &hw.feed_ph_entity,
            Quantity::Ph,
            "pH",
            (room.feed_ph_min, room.feed_ph_max),
        ),
    ]
    .into_iter()
    .filter(|(e, _, _, (lo, hi))| e.is_some() && (*lo > 0.0 || *hi > 0.0))
    .map(|(_, q, name, band)| (q, name, band))
    .collect()
}

/// Read a finished batch's tank once it has settled, and say when it is off its band.
async fn judge_mix(ctx: Ctx<'_>, room: &Room) -> Result<()> {
    let Some(mix) = dose::ledger(ctx, &room.id)?.mix else {
        return Ok(());
    };
    if mix.verdict.is_some() || ctx.clock.now() < mix.due || room.dosing_hold {
        return Ok(());
    }
    let (mut unread, mut off) = (Vec::new(), Vec::new());
    for (quantity, name, (lo, hi)) in bands(room) {
        match tank::probe(ctx, room, quantity).await {
            None => unread.push(format!("its {name} probe gives no usable reading")),
            Some(v) if (lo > 0.0 && v < lo) || (hi > 0.0 && v > hi) => off.push(format!(
                "its {name} reads {v:.2}, outside the feed {name} band of the room ({})",
                ph::band_words((lo, hi))
            )),
            Some(_) => {}
        }
    }
    let verdict = if !unread.is_empty() {
        "not read"
    } else if !off.is_empty() {
        "off target"
    } else {
        "good"
    };
    let blind = !unread.is_empty();
    unread.extend(off);
    let why = unread.join("; ");
    dose::edit_ledger(ctx, &room.id, |b| {
        if let Some(m) = b.mix.as_mut().filter(|m| m.batch_at == mix.batch_at) {
            m.verdict = Some(verdict.into());
            m.why = (!why.is_empty()).then(|| why.clone());
        }
    })?;
    if verdict != "good" {
        alert_again(
            ctx,
            room,
            "CS-808",
            AlertSeverity::Warning,
            if blind {
                "The mix of a batch was not checked"
            } else {
                "The mix of a batch is outside its band"
            },
            format!(
                "The batch that started {} finished. The controller read its tank after the mix stopped: {why}. \
                 The batch is not marked good. Check the tank and its probes before the next batch.",
                mix.batch_at.format("%Y-%m-%d %H:%M UTC")
            ),
        )
        .await;
    }
    Ok(())
}

/// Nothing refills a tank by itself: tell a person once it reads low, and again each day.
async fn remind(ctx: Ctx<'_>, room: &Room) -> Result<()> {
    let at = room.manifold.remind_pct;
    let book = dose::ledger(ctx, &room.id)?;
    let now = ctx.clock.now();
    let end = |book: &crop_steering_store::models::DosingLedger| -> Result<()> {
        if book.reminded_at.is_some() {
            ctx.store.clear_alert(now, "CS-906", Some(&room.id), None)?;
            dose::edit_ledger(ctx, &room.id, |b| b.reminded_at = None)?;
        }
        Ok(())
    };
    if !(at.is_finite() && at > 0.0) {
        return end(&book);
    }
    if room.dosing_hold
        || book
            .remind_read_at
            .is_some_and(|t| (0..REMIND_CHECK_S).contains(&(now - t).num_seconds()))
    {
        return Ok(());
    }
    // A level that reads nothing changes nothing.
    let tank::Level::Pct { low: pct, .. } = tank::level(ctx, room).await else {
        return Ok(());
    };
    let reads = if pct <= at {
        book.remind_reads.saturating_add(1)
    } else {
        0
    };
    dose::edit_ledger(ctx, &room.id, |b| {
        (b.remind_reads, b.remind_read_at) = (reads, Some(now));
    })?;
    if pct >= at + REMIND_CLEAR_PCT {
        return end(&book);
    }
    let told_today = book
        .reminded_at
        .is_some_and(|t| (0..86_400).contains(&(now - t).num_seconds()));
    if reads < REMIND_READS || told_today {
        return Ok(());
    }
    dose::edit_ledger(ctx, &room.id, |b| b.reminded_at = Some(now))?;
    alert_again(
        ctx,
        room,
        "CS-906",
        AlertSeverity::Warning,
        "Refill the batch tank",
        format!(
            "The batch tank reads {pct:.0}%, at or below its refill reminder ({at:.0}%). Refill it by hand, or \
             make a batch. Nothing refills it automatically. This comes again each day until it reads {:.0}%.",
            at + REMIND_CLEAR_PCT
        ),
    )
    .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dead_head_discharge_path_guard() {
        let mut st = ManifoldState::default();
        assert!(!has_open_discharge_path(&st));
        // The main line alone, or its flush behind a shut main line, is still dead-headed.
        st.main_line_on = true;
        assert!(!has_open_discharge_path(&st));
        (st.main_line_on, st.flush_valve_on) = (false, true);
        assert!(!has_open_discharge_path(&st));
        st.main_line_on = true;
        assert!(has_open_discharge_path(&st));
        st.flush_valve_on = false;
        st.zone_valves_on.push(1);
        assert!(has_open_discharge_path(&st));
        st.zone_valves_on.clear();
        st.main_line_on = false;
        st.recirc_valve_on = true;
        assert!(has_open_discharge_path(&st));
    }
}
