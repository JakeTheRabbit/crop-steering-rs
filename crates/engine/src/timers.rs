use chrono::{DateTime, Duration, NaiveDateTime, NaiveTime, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::clock::local_instant;
use crate::pynum;

#[derive(Debug, Error)]
pub enum TimerError {
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimerKind {
    OneOff,
    Recycle,
    Simple,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimerWindow {
    All,
    LightsOn,
    LightsOff,
    Custom { from: String, to: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimerProgram {
    pub id: String,
    pub room_id: String,
    pub name: String,
    pub kind: TimerKind,
    pub zones: Vec<u32>,
    pub duration_s: f64,
    pub active: bool,
    pub window: TimerWindow,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_per_day: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedIntent {
    pub program_id: String,
    pub program_name: String,
    pub zone_id: u32,
    pub at: DateTime<Utc>,
    pub duration_s: f64,
}

/// `int(text)` as Python reads it: spaces, a sign and single underscores between digits are fine.
fn py_int(text: &str) -> Option<i64> {
    let t = text.trim();
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    let clean = digits
        .split('_')
        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
    clean.then(|| t.replace('_', "").parse().ok()).flatten()
}

fn parse_hhmm(hhmm: &str) -> Result<f64, TimerError> {
    let parsed = hhmm
        .split_once(':')
        .and_then(|(h, m)| Some((py_int(h)?, py_int(m)?)));
    match parsed {
        Some((h, m)) if (0..24).contains(&h) && (0..60).contains(&m) => Ok((h * 60 + m) as f64),
        _ => Err(TimerError::Invalid(format!(
            "time must be HH:MM, got {}",
            pynum::repr(hhmm)
        ))),
    }
}

fn window_bounds(w: &TimerWindow, lights: (f64, f64)) -> Result<(f64, f64), TimerError> {
    if matches!(w, TimerWindow::LightsOn | TimerWindow::LightsOff)
        && !(lights.0.is_finite() && lights.1.is_finite())
    {
        return Err(TimerError::Invalid(
            "the room's lights hours cannot be read".into(),
        ));
    }
    let (on, off) = (lights.0 * 60.0, lights.1 * 60.0);
    let (a, b) = match w {
        TimerWindow::All => return Ok((0.0, 1440.0)),
        TimerWindow::LightsOn => (on, off),
        TimerWindow::LightsOff => (off, on),
        TimerWindow::Custom { from, to } => (parse_hhmm(from)?, parse_hhmm(to)?),
    };
    let len = (b - a).rem_euclid(1440.0);
    Ok((a, if len == 0.0 { 1440.0 } else { len }))
}

pub fn validate_program(
    program: &TimerProgram,
    lights: Option<(f64, f64)>,
) -> Result<TimerProgram, TimerError> {
    if program.zones.is_empty() {
        return Err(TimerError::Invalid("pick at least one zone".into()));
    }
    if !program.duration_s.is_finite() {
        return Err(TimerError::Invalid(
            "duration must be a number of seconds".into(),
        ));
    }
    if program.duration_s <= 0.0 {
        return Err(TimerError::Invalid(
            "duration must be greater than 0".into(),
        ));
    }
    if let TimerWindow::Custom { from, to } = &program.window
        && parse_hhmm(from)? == parse_hhmm(to)?
    {
        return Err(TimerError::Invalid("End must be after start".into()));
    }
    if let Some(sync) = &program.sync_time {
        parse_hhmm(sync)?;
    }

    match program.kind {
        TimerKind::Recycle => {
            let interval = program
                .interval_min
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    TimerError::Invalid("interval must be a number of minutes".into())
                })?;
            if interval < 1.0 {
                return Err(TimerError::Invalid(
                    "interval must be at least 1 minute".into(),
                ));
            }
            if let Some(sync) = &program.sync_time
                && (matches!(program.window, TimerWindow::Custom { .. }) || lights.is_some())
            {
                let (w_from, length) =
                    window_bounds(&program.window, lights.unwrap_or((0.0, 0.0)))?;
                let offset = (parse_hhmm(sync)? - w_from).rem_euclid(1440.0);
                if offset >= length {
                    return Err(TimerError::Invalid(
                        "sync time must be inside the window".into(),
                    ));
                }
            }
        }
        TimerKind::Simple => {
            let freq = program.frequency_per_day.ok_or_else(|| {
                TimerError::Invalid("frequency must be a whole number per day".into())
            })?;
            if freq < 1 {
                return Err(TimerError::Invalid(
                    "frequency must be at least 1 per day".into(),
                ));
            }
        }
        TimerKind::OneOff => {
            if program.start_at.is_none() {
                return Err(TimerError::Invalid(
                    "start_at must be an ISO datetime".into(),
                ));
            }
        }
    }

    let mut clean = program.clone();
    let mut deduped = Vec::new();
    for z in &program.zones {
        if !deduped.contains(z) {
            deduped.push(*z);
        }
    }
    clean.zones = deduped;
    Ok(clean)
}

/// `timedelta(minutes=m)`: whole microseconds, ties to even.
fn minutes(m: f64) -> Duration {
    Duration::microseconds((m.trunc() as i64) * 60_000_000)
        + Duration::microseconds((m.fract() * 60_000_000.0).round_ties_even() as i64)
}

/// The program's slots in `[start, end)`, on the room's own wall clock: a 06:00 slot is 06:00 in
/// `tz` on every day of the year. A time a daylight-saving change skips has no slot that day, and
/// one it repeats has its slot at the first occurrence only.
pub fn project_intents(
    program: &TimerProgram,
    lights: (f64, f64),
    tz: Tz,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<Vec<PlannedIntent>, TimerError> {
    let p = validate_program(program, None)?;
    if !p.active {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    let mut emit = |at: DateTime<Utc>| {
        if at >= start && at < end {
            for &zone_id in &p.zones {
                out.push(PlannedIntent {
                    program_id: p.id.clone(),
                    program_name: p.name.clone(),
                    zone_id,
                    at,
                    duration_s: p.duration_s,
                });
            }
        }
    };

    if p.kind == TimerKind::OneOff {
        if let Some(at) = p.start_at {
            emit(at);
        }
        out.sort_by_key(|i| (i.at, i.zone_id));
        return Ok(out);
    }

    let (w_from, length) = window_bounds(&p.window, lights)?;
    let mut offsets = Vec::new();
    match p.kind {
        TimerKind::Recycle => {
            let interval = p.interval_min.unwrap_or(60.0);
            let mut first = 0.0;
            if let Some(sync) = &p.sync_time {
                let candidate = (parse_hhmm(sync)? - w_from).rem_euclid(1440.0);
                if candidate < length {
                    first = candidate;
                }
            }
            let mut t = first;
            while t < length {
                offsets.push(t);
                t += interval;
            }
        }
        TimerKind::Simple => {
            let freq = p.frequency_per_day.unwrap_or(1).max(1);
            for i in 0..freq {
                offsets.push((i as f64) * length / (freq as f64));
            }
        }
        TimerKind::OneOff => unreachable!(),
    }

    let end_day = end.with_timezone(&tz).date_naive();
    let mut day = start.with_timezone(&tz).date_naive() - Duration::days(1);
    while day <= end_day {
        let base = NaiveDateTime::new(day, NaiveTime::MIN) + minutes(w_from);
        for &off in &offsets {
            if let Some(at) = local_instant(tz, base + minutes(off)) {
                emit(at);
            }
        }
        day += Duration::days(1);
    }

    out.sort_by_key(|i| (i.at, i.zone_id));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_timer_projects_even_intervals() {
        let prog = TimerProgram {
            id: "t1".into(),
            room_id: "r1".into(),
            name: "Veg 4x".into(),
            kind: TimerKind::Simple,
            zones: vec![1, 2],
            duration_s: 45.0,
            active: true,
            window: TimerWindow::LightsOn,
            sync_time: None,
            interval_min: None,
            frequency_per_day: Some(4),
            start_at: None,
        };
        let start = DateTime::parse_from_rfc3339("2026-12-05T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let end = start + Duration::hours(24);
        let intents = project_intents(&prog, (6.0, 18.0), Tz::UTC, start, end).unwrap();
        assert_eq!(intents.len(), 8); // 4 shots x 2 zones
    }

    fn daily(from: &str, to: &str) -> TimerProgram {
        TimerProgram {
            id: "t".into(),
            room_id: "r".into(),
            name: "daily".into(),
            kind: TimerKind::Simple,
            zones: vec![1],
            duration_s: 30.0,
            active: true,
            window: TimerWindow::Custom {
                from: from.into(),
                to: to.into(),
            },
            sync_time: None,
            interval_min: None,
            frequency_per_day: Some(1),
            start_at: None,
        }
    }

    fn slots(p: &TimerProgram, start: &str, end: &str) -> Vec<String> {
        let tz = chrono_tz::Pacific::Auckland;
        project_intents(
            p,
            (6.0, 18.0),
            tz,
            start.parse().unwrap(),
            end.parse().unwrap(),
        )
        .unwrap()
        .iter()
        .map(|i| i.at.with_timezone(&tz).format("%d %H:%M").to_string())
        .collect()
    }

    #[test]
    fn a_six_oclock_slot_is_six_in_the_room_on_both_sides_of_daylight_saving() {
        let p = daily("06:00", "07:00");
        assert_eq!(
            slots(&p, "2026-09-25T12:00:00Z", "2026-09-28T11:00:00Z"),
            ["26 06:00", "27 06:00", "28 06:00"]
        );
    }

    #[test]
    fn a_skipped_time_has_no_slot_and_a_repeated_one_has_one() {
        // 02:30 does not exist on 27 September; it happens twice on 5 April.
        let p = daily("02:30", "07:00");
        assert_eq!(
            slots(&p, "2026-09-25T12:00:00Z", "2026-09-28T11:00:00Z"),
            ["26 02:30", "28 02:30"]
        );
        assert_eq!(
            slots(&p, "2026-04-04T12:00:00Z", "2026-04-05T12:00:00Z"),
            ["05 02:30"]
        );
    }
}
