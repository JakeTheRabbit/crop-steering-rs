use crate::decide::decide;
use crate::shot_length::{raw_seconds, shot_seconds};
use crate::types::{Phase, ZoneParams, ZoneSnapshot};
use crate::validation::validate_params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TwinPoint {
    pub step_index: usize,
    pub label: String,
    pub lights_on: bool,
    pub actual_vwc: Option<f64>,
    pub actual_ec: Option<f64>,
    pub sim_vwc: f64,
    pub sim_ec: f64,
    pub sim_phase: Phase,
    pub sim_shot_l: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TwinSummary {
    pub sim_shots: u32,
    pub sim_daily_vol_l: f64,
    pub sim_ml_per_plant: f64,
    pub sim_overnight_dryback_pct: f64,
    pub sim_end_vwc: f64,
    pub sim_end_ec: f64,
    pub hit_daily_cap: bool,
    pub hit_rescue_floor: bool,
    pub triggered_ec_flush: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TwinResult {
    pub points: Vec<TwinPoint>,
    pub baseline: TwinSummary,
    pub proposed: TwinSummary,
}

#[derive(Debug, Clone)]
pub struct TwinSampleInput {
    pub label: String,
    pub actual_vwc: Option<f64>,
    pub actual_ec: Option<f64>,
    pub lights_on: bool,
}

/// Replay a 24-hour zone history through the exact pure `decide()` engine under BOTH
/// `baseline_params` and `proposed_params` so the grower can compare outcomes before touching plumbing.
#[allow(clippy::too_many_arguments)]
pub fn simulate_what_if(
    samples: &[TwinSampleInput],
    baseline_params: &ZoneParams,
    proposed_params: &ZoneParams,
    substrate_total_l: f64,
    flow_lps: f64,
    plant_count: u32,
    max_shot_duration_s: f64,
    feed_ec: f64,
    step_minutes: f64,
) -> TwinResult {
    let base_run = run_single_pass(
        samples,
        baseline_params,
        substrate_total_l,
        flow_lps,
        plant_count,
        max_shot_duration_s,
        feed_ec,
        step_minutes,
    );
    let prop_run = run_single_pass(
        samples,
        proposed_params,
        substrate_total_l,
        flow_lps,
        plant_count,
        max_shot_duration_s,
        feed_ec,
        step_minutes,
    );

    let points = samples
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let p = &prop_run.0[i];
            TwinPoint {
                step_index: i,
                label: s.label.clone(),
                lights_on: s.lights_on,
                actual_vwc: s.actual_vwc,
                actual_ec: s.actual_ec,
                sim_vwc: p.0,
                sim_ec: p.1,
                sim_phase: p.2,
                sim_shot_l: p.3,
            }
        })
        .collect();

    TwinResult {
        points,
        baseline: base_run.1,
        proposed: prop_run.1,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_single_pass(
    samples: &[TwinSampleInput],
    raw_params: &ZoneParams,
    substrate_total_l: f64,
    flow_lps: f64,
    plant_count: u32,
    max_shot_duration_s: f64,
    feed_ec: f64,
    step_minutes: f64,
) -> (Vec<(f64, f64, Phase, f64)>, TwinSummary) {
    let val = validate_params(raw_params);
    let p = val.params;
    let mut warnings = val.warnings;

    let init_vwc = samples
        .first()
        .and_then(|s| s.actual_vwc)
        .unwrap_or(p.p1_target);
    let init_ec = samples
        .first()
        .and_then(|s| s.actual_ec)
        .unwrap_or(p.ec_target_p2);

    let mut vwc = init_vwc;
    let mut ec = init_ec;
    let mut phase = if samples.first().is_some_and(|s| !s.lights_on) {
        Phase::P3
    } else {
        Phase::P0
    };
    let mut prev_lights = samples.first().is_some_and(|s| s.lights_on);
    let mut peak_vwc = init_vwc;
    let mut dark_peak = init_vwc;
    let mut dark_min = init_vwc;
    let mut phase_minutes = 0.0;
    let mut minutes_since_shot = 90.0;
    let mut daily_vol = 0.0;
    let mut shot_count = 0u32;
    let mut p1_shots = 0u32;
    let mut p1_reached = false;
    let mut p1_extra = 0u32;
    let mut hours_since_on = 0.0;

    let mut hit_daily_cap = false;
    let mut hit_rescue_floor = false;
    let mut triggered_ec_flush = false;

    let mut trace = Vec::with_capacity(samples.len());
    let eff_flow = flow_lps.max(0.001);
    let eff_sub = substrate_total_l.max(1.0);
    let step_h = (step_minutes / 60.0).max(0.05);

    for (idx, sample) in samples.iter().enumerate() {
        let lights_just_on = sample.lights_on && !prev_lights;
        if lights_just_on {
            daily_vol = 0.0;
            p1_shots = 0;
            p1_reached = false;
            p1_extra = 0;
            hours_since_on = 0.0;
            peak_vwc = vwc;
        }
        prev_lights = sample.lights_on;

        // Estimate natural transpiration drop for this step
        let drop_rate = if sample.lights_on { 1.45 } else { 0.85 };
        vwc = (vwc - drop_rate * step_h).max(15.0);
        ec = (ec + drop_rate * step_h * 0.045).min(14.0);
        phase_minutes += step_minutes;
        minutes_since_shot += step_minutes;
        if sample.lights_on {
            hours_since_on += step_h;
        } else {
            dark_peak = dark_peak.max(vwc);
            dark_min = dark_min.min(vwc);
        }

        let dryback_pct = if peak_vwc > 0.0 {
            ((peak_vwc - vwc) / peak_vwc * 100.0).max(0.0)
        } else {
            0.0
        };
        let remaining_steps = samples.len().saturating_sub(idx);
        let approx_to_off = if sample.lights_on {
            (12.0 - hours_since_on).max(0.0)
        } else {
            12.0
        };
        let approx_to_on = if sample.lights_on {
            (24.0 - hours_since_on).max(0.0)
        } else {
            ((remaining_steps as f64) * step_h).min(10.0)
        };

        let snap = ZoneSnapshot {
            vwc,
            ec: Some(ec),
            ec_settled: if minutes_since_shot >= p.ec_settle_min {
                Some(ec)
            } else {
                None
            },
            phase,
            peak_vwc,
            dryback_pct,
            dryback_rate: drop_rate,
            shot_count: p1_shots,
            phase_minutes,
            minutes_since_shot,
            daily_vol,
            ec_smooth: Some(ec),
            lights_on: sample.lights_on,
            lights_just_on,
            hours_to_lights_on: approx_to_on,
            hours_to_lights_off: approx_to_off,
            uptime_min: 180.0,
            feed_ec: Some(feed_ec),
            new_grow_day: lights_just_on,
            steering_held: false,
            hours_since_lights_on: if sample.lights_on {
                Some(hours_since_on)
            } else {
                None
            },
            backed_up: false,
            p1_reached,
            p1_peak_before_shot: None,
            p1_extra_shots: p1_extra,
            vwc_settled: Some(vwc),
            p1_settled_before_shot: None,
            p1_expected_rise: None,
            p1_flat_shots: 0,
            p1_probe_suspect: false,
            ec_flushing: false,
        };

        let dec = decide(&snap, &p);
        if dec.phase != phase {
            phase = dec.phase;
            phase_minutes = 0.0;
            if phase == Phase::P1 {
                p1_shots = 0;
                p1_reached = false;
                p1_extra = 0;
            }
        }
        if phase == Phase::P1 && vwc >= p.p1_target.min(p.field_capacity) {
            p1_reached = true;
        }
        if matches!(dec.reason.kind, crate::types::ReasonKind::BlockDailyCap) {
            hit_daily_cap = true;
        }
        if matches!(dec.reason.kind, crate::types::ReasonKind::P3Emergency) {
            hit_rescue_floor = true;
        }
        if matches!(
            dec.reason.kind,
            crate::types::ReasonKind::FlushHighEc
                | crate::types::ReasonKind::P2Rescue
                | crate::types::ReasonKind::P2Dilute
        ) {
            triggered_ec_flush = true;
        }

        let mut shot_l = 0.0;
        if dec.fire {
            let raw_s = raw_seconds(dec.size_pct, eff_sub, eff_flow).unwrap_or(30.0);
            let secs = shot_seconds(raw_s, max_shot_duration_s.max(5.0));
            shot_l = (secs as f64) * eff_flow;
            daily_vol += shot_l;
            shot_count += 1;
            minutes_since_shot = 0.0;
            if phase == Phase::P1 {
                p1_shots += 1;
                if p1_reached {
                    p1_extra += 1;
                }
            }
            // Substrate uptake physics: saturates cleanly toward field capacity
            let headroom = (p.field_capacity - vwc).max(0.0);
            let vwc_gain = (dec.size_pct * 0.92).min(headroom + 0.8);
            vwc = (vwc + vwc_gain).min(p.field_capacity + 1.0);
            if vwc > peak_vwc {
                peak_vwc = vwc;
            }
            // Dilution proportional to shot size relative to substrate
            ec = (ec - (ec - feed_ec) * (dec.size_pct / 100.0) * 1.45).max(feed_ec);
        }

        trace.push((
            (vwc * 10.0).round() / 10.0,
            (ec * 100.0).round() / 100.0,
            phase,
            (shot_l * 100.0).round() / 100.0,
        ));
    }

    if hit_daily_cap {
        warnings.push("Simulated schedule hit max_daily_volume cap.".into());
    }
    if hit_rescue_floor {
        warnings.push("Simulated schedule dropped to P3 emergency rescue floor.".into());
    }
    if triggered_ec_flush {
        warnings.push("Simulated schedule triggered EC dilution/flush shots.".into());
    }

    let overnight_db = if dark_peak > 0.0 {
        (((dark_peak - dark_min) / dark_peak) * 100.0 * 10.0).round() / 10.0
    } else {
        0.0
    };

    let summary = TwinSummary {
        sim_shots: shot_count,
        sim_daily_vol_l: (daily_vol * 100.0).round() / 100.0,
        sim_ml_per_plant: ((daily_vol * 1000.0) / plant_count.max(1) as f64).round(),
        sim_overnight_dryback_pct: overnight_db,
        sim_end_vwc: (vwc * 10.0).round() / 10.0,
        sim_end_ec: (ec * 100.0).round() / 100.0,
        hit_daily_cap,
        hit_rescue_floor,
        triggered_ec_flush,
        warnings,
    };

    (trace, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digital_twin_simulates_24h_curve_and_compares_strategies() {
        let samples: Vec<TwinSampleInput> = (0..72)
            .map(|i| TwinSampleInput {
                label: format!("{:02}:00", (i * 20 / 60) % 24),
                actual_vwc: Some(64.0),
                actual_ec: Some(5.0),
                lights_on: (24..60).contains(&i),
            })
            .collect();

        let base = ZoneParams::default();
        let mut wet = base.clone();
        wet.p2_threshold = 64.0;
        wet.p1_target = 70.0;

        let res = simulate_what_if(&samples, &base, &wet, 64.0, 0.011, 16, 300.0, 2.5, 20.0);
        assert_eq!(res.points.len(), 72);
        assert!(res.proposed.sim_daily_vol_l >= res.baseline.sim_daily_vol_l);
    }
}
