//! The sump this room's tables drain to, from its pump's power: silent (CS-311), stuck on (CS-320),
//! and the runoff worked out from its runs (CS-314). Nothing here waters or holds anything.
use crate::sensing::mapped;
use crate::{Io, monitors};
use anyhow::Result;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use crop_steering_engine::runoff::{self, Pair, RunoffBook, RunoffDay, RunoffFit, RunoffState};
use crop_steering_engine::{Quantity, grow_day_lights_on, to_canonical};
use crop_steering_store::models::{Room, Zone};

const CHECK: Duration = Duration::minutes(5);
const STUCK: Duration = Duration::minutes(30);
const RUNOFF_CHECK_S: f64 = 600.0;
/// The first read of a room goes back this far; each one after overlaps the last by ten minutes.
const FIRST_READ: Duration = Duration::hours(48);
const OVERLAP_S: f64 = 600.0;
/// The balance is looked at every ten minutes, or once the shots of a pass are done: later than this the
/// substrate no longer holds what it held at lights-on.
const DAY_EDGE: Duration = Duration::minutes(30);
const FIT_EVERY: Duration = Duration::minutes(30);

#[derive(Default)]
pub(crate) struct SumpMemory {
    checked: Option<DateTime<Utc>>,
    fit: Option<(DateTime<Utc>, Option<RunoffFit>)>,
}

fn secs(t: DateTime<Utc>) -> f64 {
    t.timestamp_millis() as f64 / 1000.0
}

fn at(secs: f64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis((secs * 1000.0) as i64)
}

fn due(last: Option<DateTime<Utc>>, every: Duration, now: DateTime<Utc>) -> bool {
    last.is_none_or(|t| t > now || now - t >= every)
}

/// When the pump drew more than `run_w` since `since`; None when Home Assistant gives no history.
async fn pump_runs(io: Io<'_>, room: &Room, since: DateTime<Utc>) -> Option<Vec<Pair>> {
    let entity = room.hardware.sump_power_entity.as_deref()?;
    let now = io.clock.now();
    let rows = io.backend.history(entity, since, now).await.ok()?;
    if rows.is_empty() {
        return None;
    }
    // History carries no unit: the sensor's own, as it reads now.
    let unit = io
        .backend
        .read_entity(entity)
        .await
        .ok()
        .flatten()
        .and_then(|s| s.unit_of_measurement);
    let samples: Vec<(f64, Option<f64>)> = rows
        .iter()
        .map(|(t, v)| {
            let watts = v
                .trim()
                .parse()
                .ok()
                .and_then(|v| to_canonical(Quantity::Power, v, unit.as_deref()).value);
            (secs(*t), watts)
        })
        .collect();
    let run_w = room.options.sump_run_w;
    Some(runoff::spans(
        &runoff::bridge(&samples),
        |w| w.is_some_and(|w| w > run_w),
        secs(now),
    ))
}

/// The machines that add their own water to the sump.
fn units(room: &Room) -> Vec<String> {
    let hw = &room.hardware;
    [
        &hw.ac_climate_entity,
        &hw.dehumidifier_1_entity,
        &hw.dehumidifier_2_entity,
    ]
    .into_iter()
    .filter(|e| mapped(e))
    .flatten()
    .cloned()
    .collect()
}

async fn unit_runs(io: Io<'_>, unit: &str, since: DateTime<Utc>) -> Vec<Pair> {
    let now = io.clock.now();
    let rows = io
        .backend
        .history(unit, since, now)
        .await
        .unwrap_or_default();
    let climate = unit.starts_with("climate.");
    let samples: Vec<(f64, Option<f64>)> = rows
        .iter()
        .map(|(t, v)| {
            let v = v.trim().to_ascii_lowercase();
            let on = if climate {
                ["cool", "dry", "heat_cool", "auto"].contains(&v.as_str())
            } else {
                ["on", "true", "open", "1"].contains(&v.as_str())
            };
            (secs(*t), Some(f64::from(u8::from(on))))
        })
        .collect();
    runoff::spans(&samples, |v| v == Some(1.0), secs(now))
}

/// Litres one run empties, and where the figure is from.
fn litres_per_run(room: &Room, book: &RunoffBook) -> (Option<f64>, &'static str) {
    let positive = |v: Option<f64>| v.filter(|v| v.is_finite() && *v > 0.0);
    if let Some(l) = positive(room.options.sump_litres_per_run) {
        return (Some(l), "sump_litres_per_run");
    }
    let mut runs: Vec<f64> = book
        .runs
        .iter()
        .map(|r| r[1] - r[0])
        .filter(|s| *s > 0.0)
        .collect();
    runs.sort_by(f64::total_cmp);
    if let (Some(flow), Some(median)) = (
        positive(room.options.sump_pump_flow_lpm),
        runs.get(runs.len() / 2),
    ) {
        return (Some(flow * median / 60.0), "pump flow x run time");
    }
    match runoff::closure_volume(book) {
        Some(v) => (Some(v), "sealed-room closure"),
        None => (None, "unknown"),
    }
}

/// Litres of water in the room's substrate, by each zone's own probe; None while one has no reading.
fn substrate_water(zones: &[Zone]) -> Option<f64> {
    zones
        .iter()
        .map(|z| Some(z.live.own_reading().0? / 100.0 * z.total_substrate_l()))
        .sum()
}

pub(crate) async fn watch(
    io: Io<'_>,
    mem: &mut SumpMemory,
    room: &Room,
    zones: &[Zone],
    day: &str,
) -> Result<()> {
    if !mapped(&room.hardware.sump_power_entity) {
        return Ok(());
    }
    let now = io.clock.now();
    if due(mem.checked, CHECK, now) {
        mem.checked = Some(now);
        check(io, room).await?;
    }
    let start = room
        .tz()
        .ok()
        .zip(day.parse::<NaiveDate>().ok())
        .and_then(|(tz, day)| grow_day_lights_on(day, tz, room.lights_on_hour));
    let Some(start) = start else {
        return Ok(());
    };
    let last = room.runoff.cursor;
    if last.is_none_or(|c| c > secs(now) || secs(now) - c >= RUNOFF_CHECK_S) {
        balance(io, mem, room, zones, day, start).await?;
    }
    Ok(())
}

/// CS-311 and CS-320.
async fn check(io: Io<'_>, room: &Room) -> Result<()> {
    let now = io.clock.now();
    let silent_h = Some(room.options.sump_silent_hours)
        .filter(|h| h.is_finite() && *h > 0.0)
        .unwrap_or(3.0);
    let silent = Duration::milliseconds((silent_h.min(24.0 * 14.0) * 3.6e6) as i64);
    let back = silent.max(STUCK * 2); // enough for CS-320 under a short silent time
    let Some(runs) = pump_runs(io, room, now - back).await else {
        return Ok(()); // no evidence either way
    };
    let (now_s, run_w) = (secs(now), room.options.sump_run_w);
    let watts = monitors::watts(io, &room.hardware.sump_power_entity).await;
    let running = watts.map(|w| w > run_w);
    let last = runs.last().copied();
    // Unavailable now is no evidence, so an alert already up stays.
    if let Some(running) = running {
        match last {
            Some([a, b]) if running && b >= now_s && now_s - a >= STUCK.num_seconds() as f64 => {
                monitors::alert(
                    io,
                    room,
                    "CS-320",
                    None,
                    "The sump pump does not stop",
                    format!(
                        "The sump pump has been on for at least {:.0} min. A normal run takes a few minutes: the float \
                         is probably stuck, or the pump moves no water. Check it now.",
                        (now_s - a) / 60.0
                    ),
                )
                .await;
            }
            _ => monitors::clear(io, room, "CS-320", None),
        }
    }
    if runs.iter().any(|r| r[1] > secs(now - silent)) {
        monitors::clear(io, room, "CS-311", None);
    } else {
        monitors::alert(
            io,
            room,
            "CS-311",
            None,
            "The sump pump has not run",
            format!(
                "The sump pump drew no power for {silent_h} h. The runoff can not go out, and the tables will stand in \
                 it. Check its power, its float switch and that it pumps."
            ),
        )
        .await;
    }
    io.store.update_room(&room.id, |r| {
        let s = &mut r.runtime.sump;
        s.checked_at = Some(now);
        s.running = running;
        if let Some([a, _]) = last {
            s.last_run_at = at(a).max(s.last_run_at);
        }
    })?;
    Ok(())
}

async fn balance(
    io: Io<'_>,
    mem: &mut SumpMemory,
    room: &Room,
    zones: &[Zone],
    day: &str,
    start: DateTime<Utc>,
) -> Result<()> {
    let now = io.clock.now();
    let now_s = secs(now);
    let since = match room.runoff.cursor.and_then(|c| at(c - OVERLAP_S)) {
        Some(t) if t < now => t,
        _ => now - FIRST_READ,
    };
    let Some(runs) = pump_runs(io, room, since).await else {
        return Ok(()); // the cursor stays: the next read covers this time too
    };
    let units = units(room);
    let mut ran = Vec::new();
    for unit in &units {
        ran.push(unit_runs(io, unit, since).await);
    }
    // The water at lights-on, which ends one day's balance and begins the next. Read long after, it is
    // another time's: that day then has none.
    let water = (start..=start + DAY_EDGE)
        .contains(&now)
        .then(|| substrate_water(zones))
        .flatten();
    let mut closed = None;
    let saved = io.store.update_room(&room.id, |r| {
        let book = &mut r.runoff;
        book.runs = runoff::merge(&book.runs, &runs);
        for (unit, spans) in units.iter().zip(&ran) {
            let kept = book.on.entry(unit.clone()).or_default();
            *kept = runoff::merge(kept, spans);
        }
        book.cursor = Some(now_s);
        runoff::prune(book, now_s);
        closed = runoff::day_tick(book, day, secs(start), water);
    })?;
    let book = &saved.runoff;
    let (volume, source) = litres_per_run(room, book);
    if let Some(day) = closed {
        tell_closure(io, room, &day, volume, source).await;
    }
    if mem
        .fit
        .as_ref()
        .is_none_or(|(t, _)| due(Some(*t), FIT_EVERY, now))
    {
        let delay = room.options.runoff_attribution_min;
        mem.fit = Some((now, runoff::fit(book, &units, delay)));
    }
    let up = io.store.list_alerts(true)?;
    let mut held = Vec::new();
    if up
        .iter()
        .any(|a| a.code == "CS-311" && a.room_id.as_deref() == Some(&room.id))
    {
        held.push("the sump pump has not run (CS-311)");
    }
    if runoff::stuck_between(book, secs(start), now_s) {
        held.push("the sump pump did not stop for a time today (CS-320)");
    }
    if zones.iter().any(|z| z.live.backed_up) {
        held.push("a table is backing up (CS-310)");
    }
    let held = held.join("; ");
    let (state, attrs) = runoff::estimate(
        book,
        &units,
        volume,
        source,
        mem.fit.as_ref().and_then(|(_, f)| f.as_ref()),
        now_s,
        secs(start),
        Some(&held),
    );
    let estimate = match state {
        RunoffState::Percent(p) => serde_json::json!((p * 10.0).round() / 10.0),
        RunoffState::Learning => serde_json::json!("learning"),
        RunoffState::Unresolvable => serde_json::json!("unresolvable"),
    };
    let detail = serde_json::to_value(&attrs)?;
    io.store.update_room(&room.id, |r| {
        let s = &mut r.runtime.sump;
        s.runs_today = attrs.runs_today as u32;
        s.litres_per_run = volume;
        s.litres_per_run_source = source.into();
        s.estimate = estimate;
        s.detail = detail;
    })?;
    Ok(())
}

async fn tell_closure(io: Io<'_>, room: &Room, day: &RunoffDay, volume: Option<f64>, source: &str) {
    let (Some(error), Some(volume), Some(want)) = (
        runoff::closure_error_pct(day, volume),
        volume,
        runoff::balance_litres(day),
    ) else {
        return;
    };
    if error.abs() <= runoff::CLOSURE_ALERT_PCT {
        monitors::clear(io, room, "CS-314", None);
        return;
    }
    monitors::alert(
        io,
        room,
        "CS-314",
        None,
        "The sump water balance does not close",
        format!(
            "On {} the sump took about {:.0} L ({} runs of {volume:.1} L, {source}); a sealed room should have sent it \
             {want:.0} L. That is {error:+.0} %. Look for a leak, a missed run, a stuck float or a wrong litres per run.",
            day.date,
            day.runs as f64 * volume,
            day.runs
        ),
    )
    .await;
}
