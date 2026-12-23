use crate::pynum::{fixed, general};
use crate::types::{Phase, Reason, ReasonKind, SafetyLabel, SystemSafetySummary, ZoneParams};
use serde::{Deserialize, Serialize};

pub const SAFETY_BAND_VWC: f64 = 1.0;
pub const SAFETY_BAND_EC: f64 = 0.2;
pub const SAFETY_HOLD_MIN: f64 = 5.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationResult {
    pub params: ZoneParams,
    pub warnings: Vec<String>,
}

fn clamp_f64(name: &str, v: f64, lo: f64, hi: f64, warns: &mut Vec<String>) -> f64 {
    if !v.is_finite() {
        warns.push(format!(
            "{name}={} not finite -> fail-closed to {}",
            fixed(v, 0),
            general(lo)
        ));
        lo
    } else if v < lo || v > hi {
        let nv = v.clamp(lo, hi);
        warns.push(clamped(name, v, lo, hi, nv));
        nv
    } else {
        v
    }
}

fn clamped(name: &str, v: f64, lo: f64, hi: f64, nv: f64) -> String {
    format!(
        "{name}={} out of [{},{}] -> clamped to {}",
        general(v),
        general(lo),
        general(hi),
        general(nv)
    )
}

fn clamp_u32(name: &str, v: u32, lo: u32, hi: u32, warns: &mut Vec<String>) -> u32 {
    if v < lo || v > hi {
        let nv = v.clamp(lo, hi);
        warns.push(clamped(name, v.into(), lo.into(), hi.into(), nv.into()));
        nv
    } else {
        v
    }
}

/// Clamp out-of-range parameters fail-closed and enforce cross-field safety invariants.
pub fn validate_params(p: &ZoneParams) -> ValidationResult {
    let mut out = p.clone();
    let mut warns = Vec::new();

    out.p1_target = clamp_f64("p1_target", out.p1_target, 20.0, 100.0, &mut warns);
    out.p2_threshold = clamp_f64("p2_threshold", out.p2_threshold, 10.0, 100.0, &mut warns);
    out.ec_target_p0 = clamp_f64("ec_target_p0", out.ec_target_p0, 0.5, 9.0, &mut warns);
    out.ec_target_p1 = clamp_f64("ec_target_p1", out.ec_target_p1, 0.5, 9.0, &mut warns);
    out.ec_target_p2 = clamp_f64("ec_target_p2", out.ec_target_p2, 0.5, 9.0, &mut warns);
    out.dryback_target = clamp_f64("dryback_target", out.dryback_target, 2.0, 60.0, &mut warns);
    out.p3_emergency_floor = clamp_f64(
        "p3_emergency_floor",
        out.p3_emergency_floor,
        10.0,
        65.0,
        &mut warns,
    );
    out.field_capacity = clamp_f64(
        "field_capacity",
        out.field_capacity,
        40.0,
        100.0,
        &mut warns,
    );
    out.max_ec = clamp_f64("max_ec", out.max_ec, 3.0, 15.0, &mut warns);
    out.watchdog_hours = clamp_f64("watchdog_hours", out.watchdog_hours, 0.0, 12.0, &mut warns);
    out.p2_shot_size = clamp_f64("p2_shot_size", out.p2_shot_size, 0.5, 20.0, &mut warns);
    out.p1_initial = clamp_f64("p1_initial", out.p1_initial, 0.5, 15.0, &mut warns);
    out.p1_incr = clamp_f64("p1_incr", out.p1_incr, 0.0, 5.0, &mut warns);
    out.p1_max_shots = clamp_u32("p1_max_shots", out.p1_max_shots, 1, 40, &mut warns);
    out.p1_time_between_min = clamp_f64(
        "p1_time_between_min",
        out.p1_time_between_min,
        1.0,
        120.0,
        &mut warns,
    );
    out.p0_max_wait_min = clamp_f64(
        "p0_max_wait_min",
        out.p0_max_wait_min,
        5.0,
        240.0,
        &mut warns,
    );
    out.p3_emergency_shot = clamp_f64(
        "p3_emergency_shot",
        out.p3_emergency_shot,
        0.5,
        15.0,
        &mut warns,
    );
    out.max_daily_volume = clamp_f64(
        "max_daily_volume",
        out.max_daily_volume,
        10.0,
        2000.0,
        &mut warns,
    );
    out.min_daily_volume = clamp_f64(
        "min_daily_volume",
        out.min_daily_volume,
        0.0,
        500.0,
        &mut warns,
    );
    out.drown_ceiling = clamp_f64("drown_ceiling", out.drown_ceiling, 50.0, 100.0, &mut warns);
    out.min_floor_finish_h = clamp_f64(
        "min_floor_finish_h",
        out.min_floor_finish_h,
        0.0,
        12.0,
        &mut warns,
    );
    out.p1_rise_pts = clamp_f64("p1_rise_pts", out.p1_rise_pts, 0.1, 5.0, &mut warns);
    out.p1_max_extra_shots = clamp_u32(
        "p1_max_extra_shots",
        out.p1_max_extra_shots,
        1,
        30,
        &mut warns,
    );
    out.p1_stall_shots = clamp_u32("p1_stall_shots", out.p1_stall_shots, 0, 10, &mut warns);
    out.p0_additional_dryback = clamp_f64(
        "p0_additional_dryback",
        out.p0_additional_dryback,
        0.0,
        40.0,
        &mut warns,
    );
    out.p2_time_between_min = clamp_f64(
        "p2_time_between_min",
        out.p2_time_between_min,
        0.0,
        120.0,
        &mut warns,
    );
    out.p2_min_interval_min = clamp_f64(
        "p2_min_interval_min",
        out.p2_min_interval_min,
        1.0,
        120.0,
        &mut warns,
    );
    out.p0_min_wait_min = clamp_f64(
        "p0_min_wait_min",
        out.p0_min_wait_min,
        0.0,
        240.0,
        &mut warns,
    );
    out.ec_flush_target = clamp_f64("ec_flush_target", out.ec_flush_target, 0.0, 9.0, &mut warns);
    out.p2_dilute_ratio = clamp_f64("p2_dilute_ratio", out.p2_dilute_ratio, 1.0, 3.0, &mut warns);
    out.p2_timed_interval_min = clamp_f64(
        "p2_timed_interval_min",
        out.p2_timed_interval_min,
        5.0,
        720.0,
        &mut warns,
    );
    out.p2_timed_shot_size = clamp_f64(
        "p2_timed_shot_size",
        out.p2_timed_shot_size,
        0.0,
        20.0,
        &mut warns,
    );
    out.p2_timed_first_h = clamp_f64(
        "p2_timed_first_h",
        out.p2_timed_first_h,
        0.0,
        24.0,
        &mut warns,
    );
    out.p2_end_h_before_off = clamp_f64(
        "p2_end_h_before_off",
        out.p2_end_h_before_off,
        0.0,
        12.0,
        &mut warns,
    );

    // Cross-field invariants
    if out.p0_min_wait_min > out.p0_max_wait_min {
        warns.push(format!(
            "p0_min_wait_min={} > p0_max_wait_min={} -> clamped to {}",
            general(out.p0_min_wait_min),
            general(out.p0_max_wait_min),
            general(out.p0_max_wait_min)
        ));
        out.p0_min_wait_min = out.p0_max_wait_min;
    }
    if out.p1_min_shots > out.p1_max_shots {
        warns.push(format!(
            "p1_min_shots={} > p1_max_shots={} -> clamped to {}",
            general(out.p1_min_shots.into()),
            general(out.p1_max_shots.into()),
            general(out.p1_max_shots.into())
        ));
        out.p1_min_shots = out.p1_max_shots;
    }
    if out.min_daily_volume > out.max_daily_volume {
        warns.push(format!(
            "min_daily_volume={} > max_daily_volume={} -> clamped to {}",
            general(out.min_daily_volume),
            general(out.max_daily_volume),
            general(out.max_daily_volume)
        ));
        out.min_daily_volume = out.max_daily_volume;
    }

    ValidationResult {
        params: out,
        warnings: warns,
    }
}

/// Per-zone safety status with threshold hysteresis and hold time.
pub fn zone_safety_status(
    vwc: Option<f64>,
    ec: Option<f64>,
    field_capacity: f64,
    max_ec: f64,
    prev: Option<SafetyLabel>,
    held_min: Option<f64>,
) -> SafetyLabel {
    let band =
        |label: SafetyLabel, width: f64| -> f64 { if prev == Some(label) { width } else { 0.0 } };

    let label = if vwc.is_some_and(|v| {
        field_capacity != 0.0
            && v >= field_capacity - band(SafetyLabel::OverSaturation, SAFETY_BAND_VWC)
    }) {
        SafetyLabel::OverSaturation
    } else if ec.is_some_and(|e| {
        max_ec != 0.0 && e >= max_ec - band(SafetyLabel::EcLimitExceeded, SAFETY_BAND_EC)
    }) {
        SafetyLabel::EcLimitExceeded
    } else if vwc.is_some_and(|v| {
        field_capacity != 0.0
            && v >= field_capacity - 5.0 - band(SafetyLabel::ApproachingSaturation, SAFETY_BAND_VWC)
    }) {
        SafetyLabel::ApproachingSaturation
    } else if ec.is_some_and(|e| {
        max_ec != 0.0 && e >= max_ec - 1.0 - band(SafetyLabel::ApproachingEcLimit, SAFETY_BAND_EC)
    }) {
        SafetyLabel::ApproachingEcLimit
    } else if ec.is_none_or(|e| !e.is_finite()) {
        SafetyLabel::EcUnknown
    } else {
        SafetyLabel::Safe
    };

    if let (Some(p_label), Some(hm)) = (prev, held_min)
        && hm < SAFETY_HOLD_MIN
        && label.rank() < p_label.rank()
    {
        return p_label;
    }
    label
}

pub fn system_safety_status(labels: &[SafetyLabel]) -> SystemSafetySummary {
    let unsafe_count = labels.iter().filter(|l| l.rank() == 2).count();
    let warning_count = labels.iter().filter(|l| l.rank() == 1).count();
    let safe_count = labels.len().saturating_sub(unsafe_count + warning_count);
    let status = if unsafe_count > 0 {
        "unsafe"
    } else if warning_count > 0 {
        "warning"
    } else {
        "safe"
    };
    SystemSafetySummary {
        status: status.into(),
        unsafe_count,
        warning_count,
        safe_count,
    }
}

pub fn zone_status_label(
    phase: Phase,
    fire: bool,
    blocked: Option<&str>,
    blind: bool,
    reason: Option<&Reason>,
) -> String {
    if blind {
        return "Probe dead — copying".into();
    }
    if let Some(b) = blocked.filter(|b| !b.is_empty()) {
        return format!("Blocked: {b}").chars().take(80).collect();
    }
    if reason.is_some_and(|r| r.text.contains("BLOCK")) {
        return "Blocked — EC/cap".into();
    }
    if fire {
        if reason.is_some_and(|r| r.kind == ReasonKind::P3Hold) {
            return "Holding dryback".into();
        }
        return match phase {
            Phase::P0 => "Flushing",
            Phase::P1 => "Refilling",
            Phase::P2 => "Topping up",
            Phase::P3 => "Emergency",
        }
        .into();
    }
    match phase {
        Phase::P0 => "Drying back",
        Phase::P1 => "Ramping",
        Phase::P2 => "Optimal",
        Phase::P3 => "Overnight dryback",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_clamps_out_of_range_and_cross_invariants() {
        let p = ZoneParams {
            max_ec: 50.0,
            min_daily_volume: 100.0,
            max_daily_volume: 40.0,
            p1_min_shots: 10,
            p1_max_shots: 5,
            ..Default::default()
        };
        let res = validate_params(&p);
        assert_eq!(res.params.max_ec, 15.0);
        assert_eq!(res.params.min_daily_volume, 40.0);
        assert_eq!(res.params.p1_min_shots, 5);
        assert!(!res.warnings.is_empty());
    }
}
