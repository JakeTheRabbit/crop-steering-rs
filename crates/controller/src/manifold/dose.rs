//! One dose: checked, recorded, started, watched until the pump stops, and written down.
use super::run::{Run, Timer};
use super::{Ctx, alert, tank};
use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use crop_steering_engine::{AlertSeverity, Quantity};
use crop_steering_store::models::{DoseEntry, DosingLedger, DosingPump, VolumeRestore};

/// A flow below this is no calibration: firmware that divides by it runs its motor for ever.
const MIN_FLOW_ML_S: f64 = 0.05;
/// No dose may be expected to take longer than this, and none is left running 60 s past it.
pub(super) const MAX_DOSE_S: f64 = 1200.0;
/// The pump's own flow number and the catch test may differ by this share.
const FLOW_AGREES: f64 = 0.25;
const LEDGER_KEEP: usize = 200;

/// A number as `%g` prints it.
pub(super) fn g(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v == 0.0 || !v.is_finite() {
        return format!("{v}");
    }
    let places = (5 - v.abs().log10().floor() as i32).clamp(0, 9) as usize;
    let s = format!("{v:.places$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').into()
    } else {
        s
    }
}

/// Whole mL, half up: what a pump's volume number takes.
pub(super) fn whole_ml(ml: f64) -> f64 {
    (ml + 0.5).floor()
}

/// A dose of `seconds` at the pump's flow, in whole mL, never above its maximum.
pub(super) fn ml_for_seconds(seconds: f64, flow: f64, max_ml: f64) -> f64 {
    whole_ml(seconds * flow).min(max_ml.floor()).max(0.0)
}

pub(super) fn ledger_key(room_id: &str) -> String {
    format!("dosing:{room_id}")
}

pub(super) fn ledger(ctx: Ctx, room_id: &str) -> Result<DosingLedger> {
    Ok(ctx
        .store
        .get_runtime_state(&ledger_key(room_id))?
        .unwrap_or_default())
}

pub(super) fn edit_ledger(
    ctx: Ctx,
    room_id: &str,
    change: impl FnOnce(&mut DosingLedger),
) -> Result<()> {
    let mut book = ledger(ctx, room_id)?;
    change(&mut book);
    // The daily limits add up every dose of the day, however many there were.
    let recent = ctx.clock.now() - chrono::Duration::days(2);
    let mut n = 0;
    book.doses.retain(|d| {
        n += 1;
        n <= LEDGER_KEEP || d.at > recent
    });
    ctx.store.put_runtime_state(&ledger_key(room_id), &book)
}

/// A run that never finished: how much its last dose gave is not known.
pub(super) fn interrupted(ctx: Ctx, room_id: &str, run_id: &str) -> Result<()> {
    edit_ledger(ctx, room_id, |book| {
        for d in book
            .doses
            .iter_mut()
            .filter(|d| d.run_id == run_id && d.result == "running")
        {
            d.result = "interrupted by a restart".into();
            d.given_ml = None;
        }
    })
}

/// Why the setup of a pump cannot be used for a live dose, or None.
fn gap(pump: &DosingPump) -> Option<&'static str> {
    let named = |e: &Option<String>| e.as_deref().is_some_and(|s| s.contains('.'));
    [
        (named(&pump.volume_entity), "volume number"),
        (named(&pump.start_entity), "start button"),
        (named(&pump.setup.dosing_entity), "dosing sensor"),
        (named(&pump.power_entity), "power switch"),
        (
            pump.setup.max_ml.is_some_and(|m| m.is_finite()),
            "largest dose",
        ),
    ]
    .into_iter()
    .find_map(|(ok, what)| (!ok).then_some(what))
}

/// The pump's flow in mL/s, or why it can't be used. Its flow number wins over the catch test.
pub(super) async fn flow(ctx: Ctx<'_>, pump: &DosingPump) -> Result<f64, String> {
    let stored = pump.calibrated_ml_per_s;
    let measured = stored.is_finite() && stored >= MIN_FLOW_ML_S;
    if !measured && pump.setup.calibrated_at.is_none() {
        // Its own flow number says nothing of the pump until a catch test has been held against it.
        return Err(format!(
            "{} is not calibrated (flow {})",
            pump.name,
            g(stored)
        ));
    }
    let (value, reading) = match &pump.setup.flow_entity {
        Some(e) => {
            let reading = match ctx.backend.read_entity(e).await {
                Ok(Some(st)) => st.as_f64().map_or(st.state.clone(), g),
                _ => "missing".into(),
            };
            (ctx.number(e, Quantity::Flow).await, reading)
        }
        None => (Some(stored).filter(|f| f.is_finite()), g(stored)),
    };
    let flow = value
        .filter(|f| *f >= MIN_FLOW_ML_S)
        .ok_or_else(|| format!("{} is not calibrated (flow {reading})", pump.name))?;
    if let Some(days) = pump.setup.calibration_max_age_days {
        let fresh = pump.setup.calibrated_at.is_some_and(|at| {
            let age = ctx.clock.now() - at;
            age.num_minutes() >= -5 && age.num_days() < i64::from(days)
        });
        if !fresh {
            return Err(format!(
                "{} was not calibrated in the last {days} days",
                pump.name
            ));
        }
    }
    if pump.setup.flow_entity.is_some()
        && pump.setup.calibrated_at.is_some()
        && measured
        && (flow - stored).abs() > stored * FLOW_AGREES
    {
        return Err(format!(
            "{} reads a flow of {} mL/s, but its last calibration gave {} mL/s",
            pump.name,
            g(flow),
            g(stored)
        ));
    }
    Ok(flow)
}

pub(super) fn too_long(pump: &DosingPump, ml: f64, flow: f64) -> Option<String> {
    (ml / flow > MAX_DOSE_S).then(|| {
        format!(
            "{} mL of {} would take {:.1} min at {} mL/s, more than {} min",
            g(ml),
            pump.name,
            ml / flow / 60.0,
            g(flow),
            g(MAX_DOSE_S / 60.0)
        )
    })
}

/// Every check of one dose, in the Python controller's order and words -> the pump's flow.
pub(super) async fn check(ctx: Ctx<'_>, pump: &DosingPump, ml: f64) -> Result<f64, String> {
    if ctx.backend.is_demo() {
        let flow = pump.calibrated_ml_per_s;
        if !(flow.is_finite() && flow >= MIN_FLOW_ML_S) {
            return Err(format!(
                "{} is not calibrated (flow {})",
                pump.name,
                g(flow)
            ));
        }
        if !(ml.is_finite() && ml > 0.0 && ml <= 5000.0) {
            return Err(format!(
                "{} mL is not more than 0 and at most 5000 mL",
                g(ml)
            ));
        }
        return match too_long(pump, ml, flow) {
            Some(why) => Err(why),
            None => Ok(flow),
        };
    }
    if let Some(what) = gap(pump) {
        return Err(format!(
            "the setup of pump {} can't be used: it has no {what}",
            pump.name
        ));
    }
    let flow = flow(ctx, pump).await?;
    let max = pump.setup.max_ml.unwrap_or(0.0);
    if !(ml.is_finite() && ml > 0.0 && ml <= max) {
        return Err(format!(
            "{} mL is not more than 0 and at most {} mL",
            g(ml),
            g(max)
        ));
    }
    if let Some(why) = too_long(pump, ml, flow) {
        return Err(why);
    }
    match dosing(ctx, pump).await.0 {
        Some(true) => return Err(format!("{} already reads dosing", pump.name)),
        None => {
            return Err(format!(
                "{}'s dosing state ({}) can't be read",
                pump.name,
                pump.setup.dosing_entity.as_deref().unwrap_or("")
            ));
        }
        Some(false) => {}
    }
    if let Some(why) = by_hand(ctx, pump).await {
        return Err(why);
    }
    other_pump_runs(ctx, pump).await.map_or(Ok(()), Err)?;
    daily_limit(ctx, pump, ml)?;
    Ok(flow)
}

/// A dosing pump's power switch is its motor's own switch.
pub(super) async fn by_hand(ctx: Ctx<'_>, pump: &DosingPump) -> Option<String> {
    let power = pump.power_entity.as_deref()?;
    (ctx.is_on(power).await == Some(true)).then(|| format!("{} is running by hand", pump.name))
}

/// Two chemicals never run together: another pump of the room that reads running refuses this one.
pub(super) async fn other_pump_runs(ctx: Ctx<'_>, pump: &DosingPump) -> Option<String> {
    let Ok(pumps) = ctx.store.list_dosing_pumps(&pump.room_id) else {
        return Some("the room's dosing pumps can't be read".into());
    };
    for other in pumps.iter().filter(|p| p.id != pump.id) {
        if other.setup.dosing_entity.is_some() && dosing(ctx, other).await.0 == Some(true) {
            return Some(format!("{} is dosing already", other.name));
        }
        if let Some(why) = by_hand(ctx, other).await {
            return Some(why);
        }
    }
    None
}

fn daily_limit(ctx: Ctx, pump: &DosingPump, ml: f64) -> Result<(), String> {
    let Some(max) = pump.setup.max_daily_ml else {
        return Ok(());
    };
    let room = ctx
        .store
        .get_room(&pump.room_id)
        .ok()
        .flatten()
        .ok_or("the room can't be read")?;
    let book = ledger(ctx, &pump.room_id).map_err(|_| "the dosing record can't be read")?;
    let today = super::local_day(&room, ctx.clock.now());
    // What was asked for counts when it is not known what went in.
    let used: f64 = book
        .doses
        .iter()
        .filter(|d| d.pump_id == pump.id && super::local_day(&room, d.at) == today)
        .map(|d| d.given_ml.unwrap_or(d.ml))
        .sum();
    if used + ml > max {
        return Err(format!(
            "{} gave {} mL today, and {} mL more would pass its {} mL a day",
            pump.name,
            g(used),
            g(ml),
            g(max)
        ));
    }
    Ok(())
}

fn reads_dosing(pump: &DosingPump, state: &str) -> bool {
    let entity = pump.setup.dosing_entity.as_deref().unwrap_or("");
    if ["binary_sensor.", "switch.", "input_boolean."]
        .iter()
        .any(|d| entity.starts_with(d))
    {
        state.trim().eq_ignore_ascii_case("on")
    } else {
        let prefix = pump
            .setup
            .dosing_prefix
            .as_deref()
            .filter(|p| !p.is_empty());
        state.starts_with(prefix.unwrap_or("Dosing"))
    }
}

fn dead(state: &str) -> bool {
    matches!(
        state.trim().to_ascii_lowercase().as_str(),
        "" | "unknown" | "unavailable" | "none"
    )
}

/// Whether the pump reads dosing (None: nothing usable), and when that last changed.
pub(super) async fn dosing(
    ctx: Ctx<'_>,
    pump: &DosingPump,
) -> (Option<bool>, Option<DateTime<Utc>>) {
    let Some(entity) = pump.setup.dosing_entity.as_deref() else {
        return (None, None);
    };
    let Ok(Some(st)) = ctx.backend.read_entity(entity).await else {
        return (None, None);
    };
    let changed = st
        .last_changed
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc));
    if dead(&st.state) {
        return (None, changed);
    }
    (Some(reads_dosing(pump, &st.state)), changed)
}

/// One dose, checked, given and written down. `Ok` only when the pump was seen to finish it; an
/// error starting "refused" means nothing was pressed.
pub(super) async fn give(run: &mut Run<'_>, pump: &DosingPump, ml: f64) -> Result<()> {
    let ctx = run.ctx;
    let flow = check(ctx, pump, ml)
        .await
        .map_err(|why| anyhow::anyhow!("refused: {why}"))?;
    if !run.demo() {
        if run.rec.kind != "bench"
            && let Some(why) = tank::refuses_dose(ctx, &run.room).await
        {
            bail!("refused: {why}");
        }
        if pump.setup.restore_volume {
            let entity = pump.volume_entity.clone().unwrap_or_default();
            let Some(old) = ctx.number(&entity, Quantity::Volume).await else {
                bail!("refused: {entity} can't be read, so it could not be put back");
            };
            run.remember_volume(VolumeRestore {
                entity_id: entity,
                value_ml: old,
                pump_name: pump.name.clone(),
            })
            .await?;
        }
    }
    let started = ctx.clock.now();
    let entry = DoseEntry {
        at: started,
        run_id: run.rec.id.clone(),
        pump_id: pump.id.clone(),
        pump_name: pump.name.clone(),
        ml,
        given_ml: None,
        result: "running".into(),
    };
    edit_ledger(ctx, &run.room.id, |b| b.doses.insert(0, entry))?;

    let outcome = if run.demo() {
        run.wait(0.0)
            .await
            .map(|()| End {
                result: "finished",
                given: Some(ml),
            })
            .map_err(|error| Failed {
                end: End {
                    result: "stopped",
                    given: None,
                },
                error,
            })
    } else {
        deliver(run, pump, ml, flow).await
    };
    let (result, given, error) = match outcome {
        Ok(end) => (end.result.to_string(), end.given, None),
        Err(Failed { end, error }) => (end.result.to_string(), end.given, Some(error)),
    };
    let refused = result.starts_with("refused");
    edit_ledger(ctx, &run.room.id, |b| {
        if let Some(i) = b
            .doses
            .iter()
            .position(|d| d.run_id == run.rec.id && d.pump_id == pump.id && d.result == "running")
        {
            if refused {
                b.doses.remove(i);
            } else {
                b.doses[i].result = result.clone();
                b.doses[i].given_ml = given;
            }
        }
    })?;
    if !refused {
        draw_stock(ctx, pump, given, started)?;
        run.steps.push(match given {
            Some(v) => format!("{}: {} mL ({result})", pump.name, g(v)),
            None => format!(
                "{}: an unknown amount of {} mL ({result})",
                pump.name,
                g(ml)
            ),
        });
    }
    if !run.demo() && pump.setup.restore_volume {
        // Only once the pump is idle: a number changed mid-dose can change the dose.
        let idle =
            refused || dosing(ctx, pump).await.0 == Some(false) || power_off(ctx, pump).await;
        if idle
            && let Some(old) = run.rec.restore.last().cloned()
            && ctx.set_volume(&old.entity_id, old.value_ml).await
        {
            run.forget_volume()?;
        }
    }
    if let Some(e) = error {
        return Err(e);
    }
    if result != "finished" {
        bail!("{}: {result}", pump.name);
    }
    Ok(())
}

async fn power_off(ctx: Ctx<'_>, pump: &DosingPump) -> bool {
    match pump.power_entity.as_deref() {
        Some(p) => ctx.is_on(p).await == Some(false),
        None => false,
    }
}

/// The stock tank less what went in. The pump is read again: a person may have edited it since.
fn draw_stock(ctx: Ctx, pump: &DosingPump, given: Option<f64>, at: DateTime<Utc>) -> Result<()> {
    if let Some(mut now) = ctx
        .store
        .list_dosing_pumps(&pump.room_id)?
        .into_iter()
        .find(|p| p.id == pump.id)
    {
        now.last_dose_at = Some(at);
        now.stock_remaining_l = (now.stock_remaining_l - given.unwrap_or(0.0) / 1000.0).max(0.0);
        ctx.store.upsert_dosing_pump(&now)?;
    }
    Ok(())
}

struct End {
    result: &'static str,
    given: Option<f64>,
}

struct Failed {
    end: End,
    error: anyhow::Error,
}

/// Set the volume, read it back, press start, and watch the pump dose and stop.
async fn deliver(run: &mut Run<'_>, pump: &DosingPump, ml: f64, flow: f64) -> Result<End, Failed> {
    let ctx = run.ctx;
    let (volume, start, power) = (
        pump.volume_entity.clone().unwrap_or_default(),
        pump.start_entity.clone().unwrap_or_default(),
        pump.power_entity.clone().unwrap_or_default(),
    );
    let refused = |error: anyhow::Error| Failed {
        end: End {
            result: "refused",
            given: None,
        },
        error,
    };
    if !ctx.set_volume(&volume, ml).await {
        return Err(refused(anyhow::anyhow!(
            "refused: {volume} did not read back {} mL, so start was not pressed",
            g(ml)
        )));
    }
    run.check().await.map_err(refused)?;
    let expected = ml / flow;
    let deadline = (expected * 1.25 + 20.0).min(MAX_DOSE_S + 60.0);
    let confirm_by = expected + 15.0;
    let pressed_at = ctx.clock.now();
    let pressed = run.timer();
    run.sent_on(&power).map_err(refused)?;
    // A press that failed may still have reached the pump, so it is watched all the same.
    let press = ctx.backend.press_button(&start).await;
    let (mut seen, mut blind) = (false, false);
    let what = format!(
        "{} was asked for {} mL (about {expected:.0} s)",
        pump.name,
        g(ml)
    );
    loop {
        if let Err(e) = run.check().await {
            let given = partial(ml, flow, run.secs(&pressed));
            cut(run, &power).await;
            return Err(Failed {
                end: End {
                    result: "stopped",
                    given,
                },
                error: e,
            });
        }
        let (now_dosing, changed) = dosing(ctx, pump).await;
        let elapsed = run.secs(&pressed);
        let mut ended = false;
        match now_dosing {
            None => blind = true,
            Some(true) => seen = true,
            Some(false) if seen => ended = true,
            // It moved since the press and no read saw it dose: only the recorder can tell.
            Some(false) if changed.is_some_and(|c| c >= pressed_at) => {
                let (went, was_dead) = recorded(ctx, pump, pressed_at).await;
                seen |= went;
                blind |= was_dead;
                ended = went || was_dead || elapsed >= confirm_by;
            }
            Some(false) => {}
        }
        if elapsed >= deadline && !ended {
            cut(run, &power).await;
            run.alerted = true;
            alert(
                ctx,
                &run.room,
                "CS-801",
                AlertSeverity::Critical,
                "A dosing pump ran past its time",
                format!(
                    "{what} and still dosed after {deadline:.0} s. Its power ({power}) was switched off. The \
                     tank can hold more than was asked for. Check the pump and its calibration before the \
                     next dose."
                ),
            )
            .await;
            return Ok(End {
                result: "ran past its time",
                given: partial(ml, flow, elapsed),
            });
        }
        if ended || (!seen && elapsed >= confirm_by) {
            return Ok(verdict(
                run,
                pump,
                &power,
                &what,
                ml,
                flow,
                &pressed,
                seen,
                blind,
                press.is_err(),
            )
            .await);
        }
        run.nap(1.0).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn verdict(
    run: &mut Run<'_>,
    pump: &DosingPump,
    power: &str,
    what: &str,
    ml: f64,
    flow: f64,
    pressed: &Timer,
    seen: bool,
    blind: bool,
    press_failed: bool,
) -> End {
    let ctx = run.ctx;
    let elapsed = run.secs(pressed);
    let sensor = pump.setup.dosing_entity.as_deref().unwrap_or("");
    let why = if blind {
        Some(format!(
            "{sensor} read unavailable or unknown during the dose"
        ))
    } else if !seen && press_failed {
        Some("its start could not be pressed, and it did not read dosing".into())
    } else if !seen {
        Some(format!("{sensor} did not read dosing in time"))
    } else {
        None
    };
    if let Some(why) = why {
        cut(run, power).await;
        run.alerted = true;
        alert(
            ctx,
            &run.room,
            "CS-802",
            AlertSeverity::Warning,
            "A dose was not confirmed",
            format!(
                "{what}, but {why}. How much went in is not known. Its power ({power}) was switched off. \
                 Check the pump and the tank before the next dose."
            ),
        )
        .await;
        return End {
            result: "not confirmed",
            given: None,
        };
    }
    if elapsed < ml / flow / 2.0 {
        cut(run, power).await;
        run.alerted = true;
        let given = partial(ml, flow, elapsed);
        alert(
            ctx,
            &run.room,
            "CS-802",
            AlertSeverity::Warning,
            "A dose ended early",
            format!(
                "{what} but stopped after {elapsed:.0} s, with about {} mL in the tank. Check the pump, its \
                 calibration and the tank before the next dose.",
                g(given.unwrap_or(0.0))
            ),
        )
        .await;
        return End {
            result: "ended early",
            given,
        };
    }
    // The firmware stops its own motor; a power switch that still reads on is switched off.
    if ctx.is_on(power).await != Some(false) {
        cut(run, power).await;
    }
    End {
        result: "finished",
        given: Some(ml),
    }
}

fn partial(ml: f64, flow: f64, elapsed: f64) -> Option<f64> {
    Some((ml.min(elapsed.max(0.0) * flow) * 10.0).round() / 10.0)
}

/// The pump's power off, now. What does not read off is caught when the run ends.
async fn cut(run: &mut Run<'_>, power: &str) {
    let _ = run.off(&[power.to_string()]).await;
}

/// What the recorder holds since the press: whether the pump went dosing, and whether it dropped
/// out. The first row is the state it was already in.
async fn recorded(ctx: Ctx<'_>, pump: &DosingPump, since: DateTime<Utc>) -> (bool, bool) {
    let entity = pump.setup.dosing_entity.as_deref().unwrap_or("");
    let rows = ctx
        .backend
        .history(entity, since, ctx.clock.now())
        .await
        .unwrap_or_default();
    let mut found = (false, false);
    for (i, (at, state)) in rows.iter().enumerate() {
        if i == 0 && *at <= since {
            continue;
        }
        if dead(state) {
            found.1 = true;
        } else if reads_dosing(pump, state) {
            found.0 = true;
        }
    }
    found
}
