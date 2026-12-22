//! pH auto-correct of the batch tank: small doses, each mixed and read again, and locked after any
//! end but reaching the band.
use super::run::{Plan, Run};
use super::{Ctx, alert_again, dose, tank};
use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use crop_steering_engine::{AlertSeverity, Quantity};
use crop_steering_store::models::{DosingPump, PhLedger, Room};

const PLAUSIBLE: std::ops::RangeInclusive<f64> = 3.0..=10.0;
/// More than this between two reads is a probe fault.
const MAX_JUMP: f64 = 1.0;
/// The tank must read off its band this long before a correction.
const STEADY_S: i64 = 300;
/// A dose that moves the pH by less than this points at a fault.
const MIN_MOVE: f64 = 0.05;
const READ_EVERY_S: i64 = 55;
/// Reads further apart than this are not one steady look.
const GAP_S: i64 = 180;
/// Never chase the other direction right after a correction.
const TURN_S: i64 = 1800;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Way {
    Up,
    Down,
}

impl Way {
    fn name(self) -> &'static str {
        match self {
            Way::Up => "up",
            Way::Down => "down",
        }
    }
    fn role(self) -> &'static str {
        match self {
            Way::Up => "ph_up",
            Way::Down => "ph_down",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Verdict {
    Done,
    Again,
    NoResponse,
    Overshot,
    NotRead,
    NotEnough,
    /// Off the other side of its band before any dose. Nothing was given, so nothing failed.
    Turned,
    /// Not readable just before the first dose, so none was given either.
    Blind,
}

impl Verdict {
    fn words(self) -> &'static str {
        match self {
            Verdict::Done => "the tank is inside its band",
            Verdict::NoResponse => "a dose did not move the pH",
            Verdict::Overshot => "the pH went past the other side of its band",
            Verdict::Turned => {
                "the pH was off the other side of its band by then, so nothing was given"
            }
            Verdict::Blind => {
                "the probe could not be read just before the dose, so nothing was given"
            }
            Verdict::NotRead => "the probe could not be read after the mix",
            Verdict::Again | Verdict::NotEnough => "the doses did not bring the tank into its band",
        }
    }
}

/// The side of the band the tank is off, if any. A bound of 0 or less is no bound.
fn side(ph: f64, lo: f64, hi: f64) -> Option<Way> {
    if lo > 0.0 && ph < lo {
        Some(Way::Up)
    } else if hi > 0.0 && ph > hi {
        Some(Way::Down)
    } else {
        None
    }
}

fn usable(ph: f64) -> bool {
    PLAUSIBLE.contains(&ph)
}

/// The pH a correction stops at: inside the band by the margin, never past its middle.
fn target(way: Way, lo: f64, hi: f64, margin: f64) -> f64 {
    let mid = (lo > 0.0 && hi > lo).then_some((lo + hi) / 2.0);
    match way {
        Way::Up => mid.map_or(lo + margin, |m| (lo + margin).min(m)),
        Way::Down => mid.map_or(hi - margin, |m| (hi - margin).max(m)),
    }
}

/// What one dose did.
fn verdict(way: Way, before: f64, after: Option<f64>, lo: f64, hi: f64, margin: f64) -> Verdict {
    let Some(after) = after.filter(|v| usable(*v)) else {
        return Verdict::NotRead;
    };
    let goal = target(way, lo, hi, margin);
    let (past, reached, moved) = match way {
        Way::Up => (hi > 0.0 && after > hi, after >= goal, after - before),
        Way::Down => (lo > 0.0 && after < lo, after <= goal, before - after),
    };
    if past {
        Verdict::Overshot
    } else if reached {
        Verdict::Done
    } else if moved < MIN_MOVE {
        Verdict::NoResponse
    } else {
        Verdict::Again
    }
}

/// A setting inside its range; its default when it is no number.
fn setting(value: f64, default: f64, low: f64, high: f64) -> f64 {
    if value.is_finite() {
        value.clamp(low, high)
    } else {
        default
    }
}

struct Settings {
    dose_s: f64,
    mix_min: f64,
    margin: f64,
    tries: u32,
    daily_max: u32,
}

fn settings(room: &Room) -> Settings {
    let m = &room.manifold;
    Settings {
        dose_s: setting(m.ph_dose_s, 5.0, 1.0, 30.0),
        mix_min: setting(m.ph_mix_min, 5.0, 2.0, 30.0),
        margin: setting(m.ph_margin, 0.1, 0.0, 0.5),
        tries: m.max_ph_attempts.clamp(1, 3),
        daily_max: m.ph_daily_max.clamp(1, 10),
    }
}

fn edit(ctx: Ctx, room_id: &str, change: impl FnOnce(&mut PhLedger)) -> Result<()> {
    dose::edit_ledger(ctx, room_id, |b| change(&mut b.ph))
}

fn used_today(ledger: &PhLedger, today: &str) -> u32 {
    if ledger.day.as_deref() == Some(today) {
        ledger.doses
    } else {
        0
    }
}

/// Locked after a failure until a person switches pH correction off or the tank is filled again.
fn locked(ctx: Ctx, room: &Room, ledger: &PhLedger) -> Result<bool> {
    if ledger.latch.is_none() {
        return Ok(false);
    }
    let fill = room.manifold_state.tank_last_filled;
    if fill.is_none() || fill == ledger.latch_fill {
        return Ok(true);
    }
    edit(ctx, &room.id, |p| p.latch = None)?;
    Ok(false)
}

/// A person switched pH correction off: its lock ends.
pub(super) fn unlock(ctx: Ctx, room: &Room) -> Result<()> {
    let m = &room.manifold;
    if m.ph_watch_enabled
        || m.auto_ph_correct_enabled
        || dose::ledger(ctx, &room.id)?.ph.latch.is_none()
    {
        return Ok(());
    }
    edit(ctx, &room.id, |p| p.latch = None)
}

/// The tank needs correcting and can't be: said once a day.
async fn refuse(ctx: Ctx<'_>, room: &Room, ph: f64, band: (f64, f64), why: &str) -> Result<()> {
    let today = super::local_day(room, ctx.clock.now());
    let told = format!("{today} {why}");
    if dose::ledger(ctx, &room.id)?.ph.told.as_deref() == Some(told.as_str()) {
        return Ok(());
    }
    edit(ctx, &room.id, |p| p.told = Some(told))?;
    alert_again(
        ctx,
        room,
        "CS-809",
        AlertSeverity::Warning,
        "pH auto-correct can't correct the batch tank",
        format!(
            "The batch tank reads pH {ph:.2}, outside its band ({}). pH auto-correct is on, but it did not \
             dose: {why}. Correct the tank by hand, or fix the reason. This alert comes again tomorrow while \
             it lasts.",
            band_words(band)
        ),
    )
    .await;
    Ok(())
}

pub(super) fn band_words((lo, hi): (f64, f64)) -> String {
    let word = |v: f64, none: &str| if v > 0.0 { dose::g(v) } else { none.into() };
    format!("{} to {}", word(lo, "no minimum"), word(hi, "no maximum"))
}

struct Ready {
    pump: DosingPump,
    ml: f64,
    tries: u32,
    s: Settings,
}

enum Prepared {
    Go(Box<Ready>),
    /// Something a person must fix.
    Refused(String),
    Locked,
}

async fn prepare(ctx: Ctx<'_>, room: &Room, way: Way) -> Result<Prepared> {
    let ledger = dose::ledger(ctx, &room.id)?.ph;
    if locked(ctx, room, &ledger)? {
        return Ok(Prepared::Locked);
    }
    let refused = |why: String| Ok(Prepared::Refused(why));
    let Some(pump) = ctx
        .store
        .list_dosing_pumps(&room.id)?
        .into_iter()
        .find(|p| p.recipe_role.as_deref() == Some(way.role()))
    else {
        return refused(format!(
            "no dosing pump has the pH {} role (Equipment > Dosing, Dosing setup)",
            way.name()
        ));
    };
    if let Err(why) = super::mixes(ctx, room) {
        return refused(why.replace("the mix pump has", "the mixing pump has"));
    }
    let flow = match dose::flow(ctx, &pump).await {
        Ok(f) => f,
        Err(why) => return refused(why),
    };
    let s = settings(room);
    let today = super::local_day(room, ctx.clock.now());
    let left = s.daily_max.saturating_sub(used_today(&ledger, &today));
    if left == 0 {
        return refused(format!(
            "the {} doses a day it may give are used",
            s.daily_max
        ));
    }
    let ml = dose::ml_for_seconds(s.dose_s, flow, pump.setup.max_ml.unwrap_or(0.0));
    if ml <= 0.0 {
        return refused(format!(
            "a {} s dose of {} is less than 1 mL",
            dose::g(s.dose_s),
            pump.name
        ));
    }
    Ok(Prepared::Go(Box::new(Ready {
        pump,
        ml,
        tries: s.tries.min(left),
        s,
    })))
}

/// The doses of one correction, into a tank that is being mixed. `watched`: the standing watch asked.
async fn doses(
    run: &mut Run<'_>,
    r: &Ready,
    way: Way,
    (lo, hi): (f64, f64),
    watched: bool,
    readings: &mut Vec<Option<f64>>,
) -> Result<Verdict> {
    let ctx = run.ctx;
    // The hold and the mix took time: only what the tank reads now is dosed on.
    let Some(mut before) = tank::probe(ctx, &run.room, Quantity::Ph)
        .await
        .filter(|v| usable(*v))
    else {
        readings.push(None);
        return Ok(Verdict::Blind);
    };
    let now = side(before, lo, hi);
    if now != Some(way) {
        readings.push(Some(before));
        return Ok(now.map_or(Verdict::Done, |_| Verdict::Turned));
    }
    for _ in 0..r.tries {
        run.check().await?;
        let room = super::load_room(ctx, &run.room.id)?;
        let on = if watched {
            room.manifold.ph_watch_enabled
        } else {
            room.manifold.auto_ph_correct_enabled
        };
        if !on {
            bail!("pH auto-correct was switched off");
        }
        if !room.active || !room.watering_enabled {
            bail!("the room or its kill switch was switched off");
        }
        // Counted before it fires: a crash mid-dose must not give the day another one.
        let today = super::local_day(&run.room, ctx.clock.now());
        edit(ctx, &run.room.id, |p| {
            p.doses = used_today(p, &today) + 1;
            p.day = Some(today);
        })?;
        if let Err(e) = dose::give(run, &r.pump, r.ml).await {
            if e.to_string().starts_with("refused") {
                edit(ctx, &run.room.id, |p| p.doses = p.doses.saturating_sub(1))?;
            }
            bail!("{}: {e}", r.pump.name);
        }
        run.wait(r.s.mix_min * 60.0).await?;
        let after = tank::probe(ctx, &run.room, Quantity::Ph).await;
        readings.push(after);
        match verdict(way, before, after, lo, hi, r.s.margin) {
            Verdict::Again => before = after.unwrap_or(before),
            end => return Ok(end),
        }
    }
    Ok(Verdict::NotEnough)
}

/// Lock after a failure, or note the direction of a success, and say so.
#[allow(clippy::too_many_arguments)]
async fn settle(
    run_room: &Room,
    ctx: Ctx<'_>,
    pump: &str,
    way: Way,
    band: (f64, f64),
    from: f64,
    outcome: Result<Verdict, String>,
    readings: &[Option<f64>],
) -> Result<()> {
    let now = ctx.clock.now();
    let result = match outcome {
        Ok(Verdict::Done) => {
            return edit(ctx, &run_room.id, |p| {
                p.last_way = Some(way.name().into());
                p.last_done_at = Some(now);
            });
        }
        Ok(Verdict::Turned | Verdict::Blind) => return Ok(()),
        Ok(v) => format!("finished: {}", v.words()),
        Err(why) => format!("stopped: {why}"),
    };
    let fill = super::load_room(ctx, &run_room.id)?
        .manifold_state
        .tank_last_filled;
    edit(ctx, &run_room.id, |p| {
        p.latch = Some(result.clone());
        p.latch_fill = fill;
    })?;
    let read: Vec<String> = std::iter::once(Some(from))
        .chain(readings.iter().copied())
        .map(|v| v.map_or("not readable".into(), |v| format!("{v:.2}")))
        .collect();
    alert_again(
        ctx,
        run_room,
        "CS-809",
        AlertSeverity::Warning,
        "The batch tank's pH was not corrected",
        format!(
            "pH auto-correct started at pH {from:.2}, outside its band ({}), with {pump}. It {result}. The pH \
             read {}. pH auto-correct is now locked for this tank: it doses no more until a person switches it \
             off and on again, or the tank is filled again. Check the probe, the pump and the tank, and correct \
             the tank by hand.",
            band_words(band),
            read.join(", then ")
        ),
    )
    .await;
    Ok(())
}

/// The correction at the end of a batch, its tank still mixing. A tank that can't be corrected is
/// said and does not fail the batch; a pump that misbehaves does.
pub(super) async fn after_batch(run: &mut Run<'_>) -> Result<()> {
    let ctx = run.ctx;
    let room = super::load_room(ctx, &run.room.id)?;
    let m = &room.manifold;
    if !m.auto_ph_correct_enabled {
        return Ok(());
    }
    let band = (m.ph_target_low, m.ph_target_high);
    let Some(ec) = tank::probe(ctx, &room, Quantity::Ec).await else {
        run.steps
            .push("pH correction skipped: the tank's EC can't be read".into());
        return Ok(());
    };
    if m.ec_min_for_ph_correct.is_nan() || ec < m.ec_min_for_ph_correct {
        run.steps.push(format!(
            "pH correction skipped: EC {ec:.2} mS/cm is under {:.1}, so a stock tank may be empty",
            m.ec_min_for_ph_correct
        ));
        return Ok(());
    }
    let Some(ph) = tank::probe(ctx, &room, Quantity::Ph)
        .await
        .filter(|v| usable(*v))
    else {
        run.steps
            .push("pH correction skipped: the tank's pH can't be read".into());
        return Ok(());
    };
    let Some(way) = side(ph, band.0, band.1) else {
        run.steps.push(format!(
            "Tank reads pH {ph:.2}, EC {ec:.2} mS/cm: pH inside its band"
        ));
        return Ok(());
    };
    let ready = match prepare(ctx, &room, way).await? {
        Prepared::Go(r) => r,
        Prepared::Locked => {
            run.steps.push(
                "pH correction is locked until a person switches it off or the tank is filled"
                    .into(),
            );
            return Ok(());
        }
        Prepared::Refused(why) => {
            run.steps.push(format!("pH {ph:.2} not corrected: {why}"));
            return refuse(ctx, &room, ph, band, &why).await;
        }
    };
    let mut readings = Vec::new();
    let end = doses(run, &ready, way, band, false, &mut readings).await;
    let words = match &end {
        Ok(v) => Ok(*v),
        Err(e) => Err(e.to_string()),
    };
    if let Ok(v) = &end {
        run.steps
            .push(format!("pH correction from {ph:.2}: {}", v.words()));
    }
    settle(
        &room,
        ctx,
        &ready.pump.name,
        way,
        band,
        ph,
        words,
        &readings,
    )
    .await?;
    end.map(|_| ())
}

/// One read of the standing watch -> the way to correct once the tank has been off its band,
/// plausibly and steadily, long enough.
fn watch(p: &mut PhLedger, ph: Option<f64>, lo: f64, hi: f64, now: DateTime<Utc>) -> Option<Way> {
    let gap = p
        .watch_read_at
        .is_none_or(|at| !(0..=GAP_S).contains(&(now - at).num_seconds()));
    p.watch_read_at = Some(now);
    let last = p.watch_last.take().filter(|_| !gap);
    let ph = ph.filter(|v| usable(*v));
    let jumped = matches!((ph, last), (Some(a), Some(b)) if (a - b).abs() > MAX_JUMP);
    p.watch_last = ph;
    let way = ph.filter(|_| !jumped).and_then(|v| side(v, lo, hi));
    let Some(way) = way else {
        (p.watch_side, p.watch_since) = (None, None);
        return None;
    };
    if last.is_none() || p.watch_side.as_deref() != Some(way.name()) {
        (p.watch_side, p.watch_since) = (Some(way.name().into()), Some(now));
    }
    p.watch_since
        .is_some_and(|at| (now - at).num_seconds() >= STEADY_S)
        .then_some(way)
}

fn unwatch(p: &mut PhLedger) {
    (p.watch_last, p.watch_side, p.watch_since) = (None, None, None);
}

/// The standing pH watch of one room, once a pass. A correction takes many minutes.
pub(super) async fn service(ctx: Ctx<'_>, room: &Room) -> Result<()> {
    if ctx.backend.is_demo() || ctx.backend.is_shadow() {
        return Ok(());
    }
    let ledger = dose::ledger(ctx, &room.id)?.ph;
    let now = ctx.clock.now();
    if !room.manifold.ph_watch_enabled {
        if ledger.watch_last.is_some() || ledger.watch_since.is_some() {
            edit(ctx, &room.id, unwatch)?;
        }
        return unlock(ctx, room);
    }
    if ledger
        .watch_read_at
        .is_some_and(|at| (0..READ_EVERY_S).contains(&(now - at).num_seconds()))
    {
        return Ok(());
    }
    let (lo, hi) = (room.feed_ph_min, room.feed_ph_max);
    let idle = room.active
        && room.watering_enabled
        && room.hardware_fault_latch.is_none()
        && !room.dosing_hold
        && ctx.store.list_active_sequences()?.is_empty();
    if !idle || room.hardware.feed_ph_entity.is_none() || (lo <= 0.0 && hi <= 0.0) {
        return edit(ctx, &room.id, unwatch);
    }
    let ph = tank::probe(ctx, room, Quantity::Ph).await;
    let mut way = None;
    edit(ctx, &room.id, |p| way = watch(p, ph, lo, hi, now))?;
    let (Some(way), Some(ph)) = (way, ph) else {
        return Ok(());
    };
    if ledger.last_way.as_deref().is_some_and(|w| w != way.name())
        && ledger
            .last_done_at
            .is_some_and(|at| (now - at).num_seconds() < TURN_S)
    {
        return Ok(());
    }
    let ready = match prepare(ctx, room, way).await? {
        Prepared::Go(r) => r,
        Prepared::Locked => return Ok(()),
        Prepared::Refused(why) => return refuse(ctx, room, ph, (lo, hi), &why).await,
    };
    // The pump is in use, or can't be seen to be free: waited out without a word.
    for e in [
        &room.hardware.pump_entity,
        &room.hardware.pump_power_switch_entity,
    ]
    .into_iter()
    .flatten()
    {
        if ctx.is_on(e).await != Some(false) {
            return Ok(());
        }
    }
    let held = super::refuse_if_held(ctx, room).await;
    if held.is_err() || super::refuse_if_used(ctx, room).await.is_err() {
        return Ok(());
    }
    edit(ctx, &room.id, unwatch)?;
    let each = dose::MAX_DOSE_S + 60.0 + ready.s.mix_min * 60.0;
    let mut run = Run::begin(
        ctx,
        &room.id,
        Plan {
            kind: "correct",
            label: "pH correction".into(),
            budget_s: f64::from(ready.tries) * each + 900.0,
            off: None,
        },
    )
    .await?;
    let mut readings = Vec::new();
    let end = async {
        run.isolate().await?;
        super::mix(&mut run).await?;
        let end = doses(&mut run, &ready, way, (lo, hi), true, &mut readings).await?;
        run.stop_pump().await?;
        Ok::<_, anyhow::Error>(end)
    }
    .await;
    let words = match &end {
        Ok(v) => Ok(*v),
        Err(e) => Err(e.to_string()),
    };
    run.steps.push(match &words {
        Ok(v) => format!("pH correction from {ph:.2}: {}", v.words()),
        Err(why) => format!("pH correction from {ph:.2} stopped: {why}"),
    });
    // CS-809 says it, whatever the end was.
    run.alerted = true;
    let closed = run
        .end(
            format!("pH correction ({})", ready.pump.name),
            end.map(|_| ()),
        )
        .await;
    settle(
        room,
        ctx,
        &ready.pump.name,
        way,
        (lo, hi),
        ph,
        words,
        &readings,
    )
    .await?;
    closed.map(|_| ())
}
