/// Shortest shot duration permitted (seconds), and minimum valid cap.
pub const MIN_SHOT_S: u64 = 5;
/// Default maximum shot duration (seconds) when no room-level cap is configured.
pub const DEFAULT_MAX_SHOT_S: f64 = 900.0;

/// Raw seconds a shot of `size_pct`% of `substrate_l` litres takes at `flow_lps` L/s.
pub fn raw_seconds(size_pct: f64, substrate_l: f64, flow_lps: f64) -> Option<f64> {
    if !size_pct.is_finite()
        || !substrate_l.is_finite()
        || !flow_lps.is_finite()
        || size_pct <= 0.0
        || substrate_l <= 0.0
        || flow_lps <= 0.0
    {
        return None;
    }
    Some((size_pct / 100.0) * substrate_l / flow_lps)
}

/// Validates a room's maximum shot length cap. Returns `None` if invalid (fail-closed: CS-203).
pub fn valid_cap(value: Option<f64>) -> Option<f64> {
    let cap = value?;
    if !cap.is_finite() || cap < MIN_SHOT_S as f64 {
        return None;
    }
    Some(cap)
}

/// Clamped whole-second shot duration, at least `MIN_SHOT_S` and at most `cap`.
pub fn shot_seconds(raw: f64, cap: f64) -> u64 {
    let cap_u = (cap.max(MIN_SHOT_S as f64)) as u64;
    let raw_u = if raw.is_finite() && raw > 0.0 {
        raw as u64
    } else {
        0
    };
    raw_u.min(cap_u).max(MIN_SHOT_S)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shot_seconds_clamps_to_min_and_cap() {
        assert_eq!(shot_seconds(1.2, 900.0), MIN_SHOT_S);
        assert_eq!(shot_seconds(1200.0, 300.0), 300);
        assert_eq!(shot_seconds(45.9, 300.0), 45);
        assert_eq!(valid_cap(Some(2.0)), None);
        assert_eq!(valid_cap(Some(f64::NAN)), None);
        assert_eq!(valid_cap(Some(120.0)), Some(120.0));
    }
}
