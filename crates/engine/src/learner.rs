use crate::fusion::detect_vmax;
use crate::types::{SteeringMode, ZoneParams};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TwoPointCalibration {
    pub low_reference: f64,
    pub low_measured: f64,
    pub high_reference: f64,
    pub high_measured: f64,
    pub slope: f64,
    pub offset: f64,
    pub valid: bool,
    pub note: String,
}

/// Compute a 2-point linear sensor calibration (`calibrated = raw * slope + offset`).
/// Validates against degenerate or wildly out-of-spec probe slopes (e.g., dying pH glass).
pub fn compute_two_point_calibration(
    low_ref: f64,
    low_meas: f64,
    high_ref: f64,
    high_meas: f64,
) -> TwoPointCalibration {
    let denom = high_meas - low_meas;
    if !denom.is_finite() || denom.abs() < 1e-4 {
        return TwoPointCalibration {
            low_reference: low_ref,
            low_measured: low_meas,
            high_reference: high_ref,
            high_measured: high_meas,
            slope: 1.0,
            offset: 0.0,
            valid: false,
            note: "Measured high and low readings are identical — check probe immersion.".into(),
        };
    }
    let slope = (high_ref - low_ref) / denom;
    let offset = low_ref - slope * low_meas;
    let valid = slope.is_finite() && offset.is_finite() && (0.75..=1.25).contains(&slope);
    let note = if valid {
        format!(
            "Healthy slope ({:.1}% efficiency). Apply y = {:.4}x {:+.4}.",
            slope * 100.0,
            slope,
            offset
        )
    } else {
        format!(
            "Slope {:.3} outside healthy [0.75, 1.25] range — probe may need cleaning or replacement.",
            slope
        )
    };
    TwoPointCalibration {
        low_reference: low_ref,
        low_measured: low_meas,
        high_reference: high_ref,
        high_measured: high_meas,
        slope: (slope * 10000.0).round() / 10000.0,
        offset: (offset * 10000.0).round() / 10000.0,
        valid,
        note,
    }
}

/// Compute dosing pump flow rate (mL/s) from a timed catch test.
pub fn compute_pump_calibration(measured_ml: f64, run_seconds: f64) -> Option<f64> {
    if !measured_ml.is_finite()
        || !run_seconds.is_finite()
        || measured_ml <= 0.0
        || run_seconds < 2.0
    {
        return None;
    }
    Some(((measured_ml / run_seconds) * 1000.0).round() / 1000.0)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetpointSuggestion {
    pub field_capacity: f64,
    pub p1_target: f64,
    pub p2_threshold: f64,
    pub confidence: f64,
    pub detected_vmax: Option<f64>,
    pub rationale: String,
    pub changed: bool,
}

/// Bounded auto-setpoint learner: inspects recent P1 wet-up readings and suggests
/// small, safe daily adjustments bounded by `max_step_per_day` (default 1.0 VWC pts).
/// Advisory only unless explicitly approved/applied by the operator.
pub fn suggest_setpoints(
    current: &ZoneParams,
    wetup_vwc: &[f64],
    mode: SteeringMode,
    max_step_per_day: f64,
) -> SetpointSuggestion {
    let vmax_res = detect_vmax(wetup_vwc, 4, 0.6, 2);
    let Some(vmax) = vmax_res.vmax else {
        return SetpointSuggestion {
            field_capacity: current.field_capacity,
            p1_target: current.p1_target,
            p2_threshold: current.p2_threshold,
            confidence: vmax_res.confidence,
            detected_vmax: None,
            rationale: "Collecting P1 wet-up plateau points before suggesting adjustments.".into(),
            changed: false,
        };
    };

    if vmax_res.confidence < 0.5 {
        return SetpointSuggestion {
            field_capacity: current.field_capacity,
            p1_target: current.p1_target,
            p2_threshold: current.p2_threshold,
            confidence: vmax_res.confidence,
            detected_vmax: Some(vmax),
            rationale: format!(
                "Observed candidate Vmax {:.1}% but confidence {:.0}% is below 50% threshold.",
                vmax,
                vmax_res.confidence * 100.0
            ),
            changed: false,
        };
    }

    let step = if max_step_per_day > 0.0 {
        max_step_per_day
    } else {
        1.0
    };
    let round1 = |v: f64| (v * 10.0).round() / 10.0;

    let desired_fc = (vmax + 2.0).clamp(45.0, 95.0);
    let fc_delta = (desired_fc - current.field_capacity).clamp(-step, step);
    let next_fc = round1(current.field_capacity + fc_delta);

    let desired_p1 = (vmax - 0.5).clamp(30.0, next_fc - 1.0);
    let p1_delta = (desired_p1 - current.p1_target).clamp(-step, step);
    let next_p1 = round1(current.p1_target + p1_delta);

    let band_drop = match mode {
        SteeringMode::Vegetative => 4.5,
        SteeringMode::Generative => 8.5,
    };
    let desired_p2 = (next_p1 - band_drop).clamp(current.p3_emergency_floor + 3.0, next_p1 - 2.0);
    let p2_delta = (desired_p2 - current.p2_threshold).clamp(-step, step);
    let next_p2 = round1(current.p2_threshold + p2_delta);

    let changed = (next_fc - current.field_capacity).abs() >= 0.2
        || (next_p1 - current.p1_target).abs() >= 0.2
        || (next_p2 - current.p2_threshold).abs() >= 0.2;

    let rationale = if changed {
        format!(
            "Detected wet-up plateau Vmax {:.1}% ({:.0}% confidence). Bounded step (±{:.1} pts/day) suggests FC {:.1}%, P1 {:.1}%, P2 {:.1}%.",
            vmax,
            vmax_res.confidence * 100.0,
            step,
            next_fc,
            next_p1,
            next_p2
        )
    } else {
        format!(
            "Detected Vmax {:.1}% ({:.0}% confidence) aligns cleanly with current targets.",
            vmax,
            vmax_res.confidence * 100.0
        )
    };

    SetpointSuggestion {
        field_capacity: next_fc,
        p1_target: next_p1,
        p2_threshold: next_p2,
        confidence: vmax_res.confidence,
        detected_vmax: Some(vmax),
        rationale,
        changed,
    }
}

/// Maintenance uses the grow day's settled P1 high. Neither a P2 spike
/// nor the configured field capacity can move the dryback reference.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Maintenance {
    pub peak: f64,
    pub drop_points: Option<f64>,
    pub dryback_pct: Option<f64>,
    pub excess_points: Option<f64>,
    pub lift_points: Option<f64>,
    pub rewater: Option<f64>,
}

pub fn maintenance_from_p1(
    p1_peak: Option<f64>,
    vwc: Option<f64>,
    gain: Option<f64>,
    shot_pct: Option<f64>,
    rescue_floor: Option<f64>,
) -> Option<Maintenance> {
    let peak = p1_peak.filter(|v| *v > 0. && *v < 100.)?;
    let delta = vwc.filter(|v| *v > 0. && *v < 100.).map(|v| peak - v);
    let drop_points = delta.map(|d| d.max(0.));
    let lift_points = gain
        .filter(|g| g.is_finite() && *g > 0.)
        .zip(shot_pct.filter(|s| *s > 0. && *s <= 20.))
        .map(|(g, s)| g * s)
        .filter(|lift| *lift > 0. && *lift < peak);
    // Reject a band which would encroach on the rescue margin.
    let rewater = lift_points
        .zip(rescue_floor)
        .filter(|(lift, floor)| *floor > 0. && peak - lift >= floor + 3.)
        .map(|(lift, _)| peak - lift);
    Some(Maintenance {
        peak,
        drop_points,
        dryback_pct: drop_points.map(|d| d * 100. / peak),
        excess_points: delta.map(|d| (-d).max(0.)),
        lift_points,
        rewater,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrybackStats {
    pub avg_overnight_dryback_pct: f64,
    pub avg_daytime_dryback_rate_pph: f64,
    pub min_vwc: f64,
    pub max_vwc: f64,
    pub avg_ec: Option<f64>,
    pub sample_count: usize,
}

/// Summarize dryback & moisture/EC dynamics from ordered telemetry samples `(vwc, ec, lights_on)`.
pub fn analyze_dryback(
    samples: &[(Option<f64>, Option<f64>, bool)],
    step_minutes: f64,
) -> DrybackStats {
    let vwcs: Vec<f64> = samples.iter().filter_map(|(v, _, _)| *v).collect();
    let ecs: Vec<f64> = samples.iter().filter_map(|(_, e, _)| *e).collect();
    if vwcs.is_empty() {
        return DrybackStats {
            avg_overnight_dryback_pct: 0.0,
            avg_daytime_dryback_rate_pph: 0.0,
            min_vwc: 0.0,
            max_vwc: 0.0,
            avg_ec: None,
            sample_count: 0,
        };
    }

    let min_vwc = vwcs.iter().copied().fold(f64::INFINITY, f64::min);
    let max_vwc = vwcs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let avg_ec = if ecs.is_empty() {
        None
    } else {
        Some(((ecs.iter().sum::<f64>() / ecs.len() as f64) * 100.0).round() / 100.0)
    };

    // Estimate overnight dryback from dark-period max -> min
    let dark_vwcs: Vec<f64> = samples
        .iter()
        .filter(|(_, _, on)| !*on)
        .filter_map(|(v, _, _)| *v)
        .collect();
    let overnight_db = if dark_vwcs.len() >= 2 {
        let hi = dark_vwcs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let lo = dark_vwcs.iter().copied().fold(f64::INFINITY, f64::min);
        if hi > 0.0 {
            (((hi - lo) / hi) * 100.0 * 10.0).round() / 10.0
        } else {
            0.0
        }
    } else if max_vwc > 0.0 {
        (((max_vwc - min_vwc) / max_vwc) * 100.0 * 10.0).round() / 10.0
    } else {
        0.0
    };

    // Daytime negative VWC deltas (drying segments between shots)
    let hours_per_step = (step_minutes / 60.0).max(1.0 / 60.0);
    let mut rates = Vec::new();
    for w in samples.windows(2) {
        if w[0].2
            && w[1].2
            && let (Some(a), Some(b)) = (w[0].0, w[1].0)
            && a > b
        {
            let rate = (a - b) / hours_per_step;
            if rate > 0.05 && rate < 15.0 {
                rates.push(rate);
            }
        }
    }
    let avg_rate = if rates.is_empty() {
        0.0
    } else {
        ((rates.iter().sum::<f64>() / rates.len() as f64) * 100.0).round() / 100.0
    };

    DrybackStats {
        avg_overnight_dryback_pct: overnight_db,
        avg_daytime_dryback_rate_pph: avg_rate,
        min_vwc: (min_vwc * 10.0).round() / 10.0,
        max_vwc: (max_vwc * 10.0).round() / 10.0,
        avg_ec,
        sample_count: samples.len(),
    }
}
