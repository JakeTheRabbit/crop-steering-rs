use chrono::{DateTime, Duration, FixedOffset, Timelike, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhotoperiodState {
    pub lights_on: bool,
    pub lights_just_on: bool,
    pub hours_since_lights_on: Option<f64>,
    pub hours_to_lights_off: f64,
    pub hours_to_lights_on: f64,
    /// Stable YYYY-MM-DD key identifying the current grow-day photoperiod.
    pub grow_day_key: String,
    pub new_grow_day: bool,
}

/// Compute exact photoperiod timing and grow-day rollover for a room.
///
/// Handles both daytime photoperiods (e.g. 06:00 -> 18:00) and overnight photoperiods
/// (e.g. 18:00 -> 06:00). If a physical light entity reports `entity_lights_on`, it
/// overrides the schedule for `lights_on`, while the schedule still provides clean
/// countdowns (`hours_to_lights_off` / `hours_to_lights_on`).
pub fn compute_photoperiod(
    now_utc: DateTime<Utc>,
    tz_offset_minutes: i32,
    lights_on_hour: f64,
    lights_off_hour: f64,
    entity_lights_on: Option<bool>,
    prev_lights_on: Option<bool>,
    last_reset_grow_day: Option<&str>,
) -> PhotoperiodState {
    let offset = FixedOffset::east_opt(tz_offset_minutes * 60)
        .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
    let local = now_utc.with_timezone(&offset);
    let cur_h = (local.hour() as f64)
        + (local.minute() as f64) / 60.0
        + (local.second() as f64) / 3600.0;

    let on_h = lights_on_hour.rem_euclid(24.0);
    let off_h = lights_off_hour.rem_euclid(24.0);
    let day_len = (off_h - on_h).rem_euclid(24.0);
    let eff_day_len = if day_len < 0.01 { 12.0 } else { day_len };

    let since_on = (cur_h - on_h).rem_euclid(24.0);
    let schedule_lights_on = since_on < eff_day_len;
    let lights_on = entity_lights_on.unwrap_or(schedule_lights_on);
    let lights_just_on = lights_on && prev_lights_on == Some(false);

    let (hours_since_lights_on, hours_to_lights_off, hours_to_lights_on) = if lights_on {
        let elapsed = if schedule_lights_on { since_on } else { 0.0 };
        let to_off = (eff_day_len - elapsed).max(0.0);
        let to_on = (24.0 - elapsed).max(0.0);
        (Some((elapsed * 100.0).round() / 100.0), to_off, to_on)
    } else {
        let to_on = (on_h - cur_h).rem_euclid(24.0);
        let to_off = to_on + eff_day_len;
        (None, to_off, to_on)
    };

    // Grow-day key anchors to the local date when the current photoperiod's lights turned ON.
    let anchor_local = local - Duration::seconds((since_on * 3600.0).round() as i64);
    let grow_day_key = anchor_local.format("%Y-%m-%d").to_string();
    let new_grow_day =
        lights_on && last_reset_grow_day.is_some_and(|prev| prev != grow_day_key);

    PhotoperiodState {
        lights_on,
        lights_just_on,
        hours_since_lights_on,
        hours_to_lights_off: (hours_to_lights_off * 100.0).round() / 100.0,
        hours_to_lights_on: (hours_to_lights_on * 100.0).round() / 100.0,
        grow_day_key,
        new_grow_day,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daytime_and_overnight_photoperiods() {
        let t = DateTime::parse_from_rfc3339("2026-12-05T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let p = compute_photoperiod(t, 0, 6.0, 18.0, None, Some(true), Some("2026-12-05"));
        assert!(p.lights_on);
        assert_eq!(p.hours_since_lights_on, Some(4.0));
        assert_eq!(p.hours_to_lights_off, 8.0);
        assert!(!p.new_grow_day);

        // Overnight lights (18:00 -> 06:00) at 02:00 UTC still belongs to previous calendar date's grow day
        let night = DateTime::parse_from_rfc3339("2026-12-06T02:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let pn = compute_photoperiod(night, 0, 18.0, 6.0, None, Some(true), Some("2026-12-05"));
        assert!(pn.lights_on);
        assert_eq!(pn.grow_day_key, "2026-12-05");
        assert_eq!(pn.hours_since_lights_on, Some(8.0));
        assert_eq!(pn.hours_to_lights_off, 4.0);
        assert!(!pn.new_grow_day);

        // Rollover detection when previous reset was yesterday
        let next_day = compute_photoperiod(t, 0, 6.0, 18.0, None, Some(false), Some("2026-12-04"));
        assert!(next_day.lights_just_on);
        assert!(next_day.new_grow_day);
    }
}
