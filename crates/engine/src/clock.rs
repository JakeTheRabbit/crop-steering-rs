use chrono::{
    DateTime, Days, Duration, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc,
};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::types::Phase;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhotoperiodState {
    /// What the room's schedule says. Watering follows this and nothing else.
    pub lights_on: bool,
    /// The schedule turned on since the last pass (`prev_lights_on` was false). A first pass after a
    /// restart is never an edge; `new_grow_day` catches an edge that was missed.
    pub lights_just_on: bool,
    /// Hours since the last scheduled lights-on, day and night (the daily floor is paced on it).
    pub hours_since_lights_on: Option<f64>,
    pub hours_to_lights_off: f64,
    pub hours_to_lights_on: f64,
    /// YYYY-MM-DD of the lights-on that began the current grow-day, in the room's own time.
    pub grow_day_key: String,
    /// Lights on, and the last dated reset is from an earlier grow-day. False without any dated
    /// reset: that depends on the zone's phase, see `zone_new_grow_day`.
    pub new_grow_day: bool,
    /// The mapped light reads the opposite of the schedule. Something to tell a person about: a work
    /// light at midnight must not start the day's ramp.
    #[serde(default)]
    pub entity_disagrees: bool,
}

/// The hours when they are two different hours of the day, else `None`: the same hour gives no
/// lights-off, and nothing sane follows from the others.
pub fn usable_lights(on: f64, off: f64) -> Option<(f64, f64)> {
    let ok = |h: f64| (0.0..24.0).contains(&h);
    (ok(on) && ok(off) && on != off).then_some((on, off))
}

/// Wall-clock hours as the live controller reads them: whole minutes.
fn wall_hours(t: &NaiveDateTime) -> f64 {
    f64::from(t.hour()) + f64::from(t.minute()) / 60.0
}

fn hours_to(h: f64, target: f64) -> f64 {
    let d = target - h;
    if d >= 0.0 { d } else { d + 24.0 }
}

fn schedule_on(h: f64, on: f64, off: f64) -> bool {
    if on <= off {
        on <= h && h < off
    } else {
        h >= on || h < off
    }
}

/// The grow-day a local time belongs to: today once lights-on has passed, else yesterday.
fn grow_day(local: &NaiveDateTime, on: f64) -> NaiveDate {
    if wall_hours(local) >= on {
        local.date()
    } else {
        local.date() - Days::new(1)
    }
}

/// Photoperiod timing and grow-day rollover for a room, on the room's own wall clock.
///
/// Every figure is wall-clock arithmetic, as the schedule on the wall is: across a daylight-saving
/// change the lights still turn at the hour that was set. Hours that are not usable (the same hour
/// twice, outside 0-24, not a number) read as lights off, so only a rescue can water.
pub fn compute_photoperiod(
    now_utc: DateTime<Utc>,
    tz: Tz,
    lights_on_hour: f64,
    lights_off_hour: f64,
    entity_lights_on: Option<bool>,
    prev_lights_on: Option<bool>,
    last_reset_grow_day: Option<&str>,
) -> PhotoperiodState {
    let local = now_utc.with_timezone(&tz).naive_local();
    let h = wall_hours(&local);
    let anchor = if lights_on_hour.is_finite() {
        lights_on_hour
    } else {
        0.0
    };
    let key = grow_day(&local, anchor).format("%Y-%m-%d").to_string();
    let Some((on, off)) = usable_lights(lights_on_hour, lights_off_hour) else {
        return PhotoperiodState {
            lights_on: false,
            lights_just_on: false,
            hours_since_lights_on: None,
            hours_to_lights_off: 0.0,
            hours_to_lights_on: 24.0,
            grow_day_key: key,
            new_grow_day: false,
            entity_disagrees: false,
        };
    };
    let lights_on = schedule_on(h, on, off);
    let to_on = hours_to(h, on);
    let new_grow_day = lights_on && last_reset_grow_day.is_some_and(|d| before(d, &key));
    PhotoperiodState {
        lights_on,
        lights_just_on: lights_on && prev_lights_on == Some(false),
        hours_since_lights_on: Some((24.0 - to_on) % 24.0),
        hours_to_lights_off: hours_to(h, off),
        hours_to_lights_on: to_on,
        grow_day_key: key,
        new_grow_day,
        entity_disagrees: entity_lights_on.is_some_and(|e| e != lights_on),
    }
}

/// Is `day` an earlier date than `key`? A date that does not parse is no evidence of a new day.
fn before(day: &str, key: &str) -> bool {
    match (day.parse::<NaiveDate>(), key.parse::<NaiveDate>()) {
        (Ok(d), Ok(k)) => d < k,
        _ => false,
    }
}

/// Has this zone still to start the current grow-day? Per zone, because one that has never had a
/// dated reset counts only from P3: a missing date must not restart a zone already running its day.
pub fn zone_new_grow_day(
    photo: &PhotoperiodState,
    last_reset_grow_day: Option<&str>,
    phase: Phase,
) -> bool {
    photo.lights_on
        && match last_reset_grow_day {
            None => phase == Phase::P3,
            Some(d) => before(d, &photo.grow_day_key),
        }
}

/// The instant of a grow-day's lights-on. An hour a daylight-saving change skips counts on from the
/// time before it, as the clock would have shown.
pub fn grow_day_lights_on(day: NaiveDate, tz: Tz, lights_on_hour: f64) -> Option<DateTime<Utc>> {
    if !lights_on_hour.is_finite() {
        return None;
    }
    let naive = day.and_time(NaiveTime::MIN)
        + Duration::microseconds((lights_on_hour * 3.6e9).round_ties_even() as i64);
    if let Some(at) = local_instant(tz, naive) {
        return Some(at);
    }
    let earlier = naive - Duration::hours(3);
    local_instant(tz, earlier).map(|t| t + Duration::hours(3))
}

/// The UTC instant of a wall-clock time, or `None` for one a daylight-saving change skips. A time
/// that happens twice is its first occurrence.
pub(crate) fn local_instant(tz: Tz, naive: NaiveDateTime) -> Option<DateTime<Utc>> {
    match naive.and_local_timezone(tz) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t.with_timezone(&Utc)),
        LocalResult::None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Pacific::Auckland;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    /// A naive Auckland wall time as UTC.
    fn nz(s: &str) -> DateTime<Utc> {
        local_instant(Auckland, s.parse().unwrap()).unwrap()
    }

    #[test]
    fn day_lights_use_the_rooms_own_clock() {
        // 08:30 in Auckland (NZDT) is 19:30 UTC the day before.
        let p = compute_photoperiod(
            utc("2026-12-04T19:30:00Z"),
            Auckland,
            6.0,
            18.0,
            None,
            Some(true),
            Some("2026-12-04"),
        );
        assert!(p.lights_on && !p.lights_just_on);
        assert_eq!(p.hours_since_lights_on, Some(2.5));
        assert_eq!(p.hours_to_lights_off, 9.5);
        assert_eq!(p.grow_day_key, "2026-12-05");
        assert!(p.new_grow_day);
    }

    #[test]
    fn overnight_lights_belong_to_the_day_they_came_on() {
        let at = |t, prev| {
            compute_photoperiod(nz(t), Auckland, 22.0, 10.0, None, prev, Some("2026-12-05"))
        };
        let late = at("2026-12-06T02:00:00", Some(true));
        assert!(late.lights_on && !late.new_grow_day);
        assert_eq!(late.grow_day_key, "2026-12-05");
        assert_eq!(late.hours_since_lights_on, Some(4.0));
        assert_eq!(late.hours_to_lights_off, 8.0);

        let off = at("2026-12-06T10:00:00", Some(true));
        assert!(!off.lights_on && !off.new_grow_day);
        assert_eq!(off.hours_to_lights_on, 12.0);

        let edge = at("2026-12-06T22:00:00", Some(false));
        assert!(edge.lights_just_on && edge.new_grow_day);
        assert_eq!(edge.grow_day_key, "2026-12-06");
    }

    #[test]
    fn daylight_saving_keeps_the_hour_that_was_set() {
        // Auckland springs forward 2026-09-27 02:00 and falls back 2026-04-05 03:00.
        for day in [
            "2026-09-26",
            "2026-09-27",
            "2026-09-28",
            "2026-04-04",
            "2026-04-05",
        ] {
            let before = compute_photoperiod(
                nz(&format!("{day}T05:59:00")),
                Auckland,
                6.0,
                18.0,
                None,
                Some(false),
                None,
            );
            let at = compute_photoperiod(
                nz(&format!("{day}T06:00:00")),
                Auckland,
                6.0,
                18.0,
                None,
                Some(false),
                None,
            );
            assert!(!before.lights_on, "{day}");
            assert!(at.lights_on && at.lights_just_on, "{day}");
            assert_eq!(at.grow_day_key, day);
        }
    }

    #[test]
    fn a_restart_or_missed_edge_still_starts_the_day_once() {
        let mid = nz("2026-12-06T13:00:00");
        // Restarted mid-day with today's reset saved: nothing restarts.
        let same = compute_photoperiod(mid, Auckland, 6.0, 18.0, None, None, Some("2026-12-06"));
        assert!(same.lights_on && !same.lights_just_on && !same.new_grow_day);
        // Down since yesterday: no edge was seen, the date says so.
        let missed = compute_photoperiod(mid, Auckland, 6.0, 18.0, None, None, Some("2026-12-05"));
        assert!(!missed.lights_just_on && missed.new_grow_day);
        // A saved date after today (the hours were moved) is not a new day.
        let ahead = compute_photoperiod(mid, Auckland, 6.0, 18.0, None, None, Some("2026-12-07"));
        assert!(!ahead.new_grow_day);
        // Never reset: only a zone in P3 starts its day.
        let fresh = compute_photoperiod(mid, Auckland, 6.0, 18.0, None, None, None);
        assert!(!fresh.new_grow_day);
        assert!(zone_new_grow_day(&fresh, None, Phase::P3));
        assert!(!zone_new_grow_day(&fresh, None, Phase::P2));
        assert!(zone_new_grow_day(&fresh, Some("2026-12-05"), Phase::P2));
    }

    #[test]
    fn a_light_that_disagrees_is_reported_and_never_starts_the_day() {
        let night = nz("2026-12-06T01:00:00");
        let p = compute_photoperiod(night, Auckland, 6.0, 18.0, Some(true), Some(false), None);
        assert!(!p.lights_on && !p.lights_just_on && p.entity_disagrees);
    }

    #[test]
    fn unusable_hours_read_as_lights_off() {
        for (on, off) in [(6.0, 6.0), (f64::NAN, 18.0), (6.0, 25.0), (-1.0, 12.0)] {
            let p = compute_photoperiod(
                nz("2026-12-06T12:00:00"),
                Auckland,
                on,
                off,
                Some(true),
                Some(false),
                Some("2026-12-01"),
            );
            assert!(!p.lights_on && !p.new_grow_day, "{on}-{off}");
        }
    }

    #[test]
    fn lights_on_instant_survives_a_skipped_hour() {
        let day = "2026-09-27".parse().unwrap();
        // 02:30 does not exist that morning: it is 03:30 NZDT.
        assert_eq!(
            grow_day_lights_on(day, Auckland, 2.5),
            Some(utc("2026-09-26T14:30:00Z"))
        );
        assert_eq!(
            grow_day_lights_on(day, Auckland, 6.0),
            Some(utc("2026-09-26T17:00:00Z"))
        );
    }
}
