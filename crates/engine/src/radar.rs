use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RadarSeverity {
    Healthy,
    Watch,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RadarFinding {
    pub kind: String, // stomatal_stress | weeping_valve | channeling | salt_velocity | probe_drift
    pub severity: RadarSeverity,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MassBalanceEstimate {
    pub estimated_runoff_pct: f64,
    pub salt_in_g_est: f64,
    pub salt_out_g_est: f64,
    pub net_salt_balance_g: f64,
    pub status: String, // "stacking" | "balanced" | "leaching"
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneHealthRadar {
    pub zone_id: u32,
    pub zone_name: String,
    pub health_score: u32, // 0..=100
    pub status: RadarSeverity,
    pub findings: Vec<RadarFinding>,
    pub mass_balance: MassBalanceEstimate,
}

/// Analyze biological root-zone stress, weeping solenoids, channeling, salt velocity, and runoff mass balance.
#[allow(clippy::too_many_arguments)]
pub fn analyze_zone_radar(
    zone_id: u32,
    zone_name: &str,
    lights_on: bool,
    vpd_kpa: Option<f64>,
    daytime_dryback_rate_pph: f64,
    dark_vwc_samples: &[f64],
    dark_shots_count: u32,
    shot_vwc_gains: &[(f64, f64)], // (size_pct, observed_vwc_gain)
    daily_vol_l: f64,
    substrate_total_l: f64,
    feed_ec: Option<f64>,
    pore_ec: Option<f64>,
    ec_target: f64,
    last_manual_ec: Option<f64>,
) -> ZoneHealthRadar {
    let mut findings = Vec::new();
    let mut score: i32 = 100;

    // 1. Stomatal Closure / Root-Zone Stress Detector (High VPD + Lights ON + Stalled Uptake)
    if lights_on
        && let Some(vpd) = vpd_kpa
        && vpd >= 1.15
        && daytime_dryback_rate_pph > 0.0
        && daytime_dryback_rate_pph < 0.35
    {
        score -= 28;
        findings.push(RadarFinding {
            kind: "stomatal_stress".into(),
            severity: RadarSeverity::Critical,
            title: "Possible Stomatal Closure / Root Stress".into(),
            detail: format!(
                "VPD is {:.2} kPa under lights, but VWC uptake dropped to {:.2} pts/h (<0.35). Check root oxygenation, Pythium, or high salt.",
                vpd, daytime_dryback_rate_pph
            ),
        });
    }

    // 2. Weeping / Leaking Solenoid Detector (VWC rising overnight with 0 commanded shots)
    if dark_shots_count == 0 && dark_vwc_samples.len() >= 3 {
        let first = dark_vwc_samples[0];
        let last = dark_vwc_samples[dark_vwc_samples.len() - 1];
        if last - first >= 0.8 {
            score -= 32;
            findings.push(RadarFinding {
                kind: "weeping_valve".into(),
                severity: RadarSeverity::Critical,
                title: "Weeping / Leaking Solenoid Suspected".into(),
                detail: format!(
                    "Overnight VWC crept up +{:.1}% during lights-off with zero commanded shots. Inspect solenoid diaphragm or check valve.",
                    last - first
                ),
            });
        }
    }

    // 3. Hydrophobic Channeling / Clogged Emitter Detector (shots barely move VWC)
    if shot_vwc_gains.len() >= 2 {
        let ratios: Vec<f64> = shot_vwc_gains
            .iter()
            .filter(|(sz, _)| *sz >= 1.5)
            .map(|(sz, gain)| gain / (sz * 0.85))
            .collect();
        if !ratios.is_empty() {
            let avg_eff = ratios.iter().sum::<f64>() / ratios.len() as f64;
            if avg_eff < 0.40 {
                score -= 20;
                findings.push(RadarFinding {
                    kind: "channeling".into(),
                    severity: RadarSeverity::Watch,
                    title: "Low Shot Uptake (Channeling or Clogged Emitter)".into(),
                    detail: format!(
                        "Recent shots averaged only {:.0}% of expected VWC lift. Run a 30s Floor Catch Test to verify emitter flow.",
                        avg_eff * 100.0
                    ),
                });
            }
        }
    }

    // 4. Salt Stacking Watch
    if let Some(ec) = pore_ec
        && ec_target > 0.0
        && ec > ec_target * 1.2
    {
        score -= 15;
        findings.push(RadarFinding {
            kind: "salt_velocity".into(),
            severity: RadarSeverity::Watch,
            title: "Pore EC Stacking Above Band".into(),
            detail: format!(
                "Pore EC {:.2} mS/cm is {:.0}% above target ({:.1} mS/cm). Monitor runoff EC or enable AI EC steering.",
                ec,
                (ec / ec_target - 1.0) * 100.0,
                ec_target
            ),
        });
    }

    // 5. Manual Handheld vs Inline Probe Drift Check
    if let (Some(inline_ec), Some(handheld_ec)) = (pore_ec, last_manual_ec)
        && (inline_ec - handheld_ec).abs() >= 0.7
    {
        score -= 12;
        findings.push(RadarFinding {
            kind: "probe_drift".into(),
            severity: RadarSeverity::Watch,
            title: "Inline vs Handheld EC Drift".into(),
            detail: format!(
                "Inline probe ({:.2} mS) differs by {:+.2} mS from your last manual runoff check ({:.2} mS). Consider recalibrating.",
                inline_ec,
                inline_ec - handheld_ec,
                handheld_ec
            ),
        });
    }

    // 6. Virtual Runoff & Salt Mass-Balance Estimate (EC mS/cm ≈ 0.64 g/L TDS)
    let f_ec = feed_ec.unwrap_or(2.2);
    let p_ec = pore_ec.unwrap_or(f_ec * 1.6);
    let vol_ratio = if substrate_total_l > 0.0 {
        daily_vol_l / substrate_total_l
    } else {
        0.0
    };
    let est_runoff_pct = ((vol_ratio * 100.0 - 12.0).clamp(0.0, 40.0) * 10.0).round() / 10.0;
    let runoff_l = daily_vol_l * (est_runoff_pct / 100.0);
    let salt_in_g = (daily_vol_l * f_ec * 0.64 * 10.0).round() / 10.0;
    let salt_out_g = (runoff_l * p_ec * 0.64 * 10.0).round() / 10.0;
    let net_salt = ((salt_in_g - salt_out_g) * 10.0).round() / 10.0;
    let balance_status = if net_salt > 3.5 {
        "stacking"
    } else if net_salt < -2.0 {
        "leaching"
    } else {
        "balanced"
    };

    let final_score = score.clamp(0, 100) as u32;
    let status = if findings
        .iter()
        .any(|f| f.severity == RadarSeverity::Critical)
    {
        RadarSeverity::Critical
    } else if !findings.is_empty() {
        RadarSeverity::Watch
    } else {
        RadarSeverity::Healthy
    };

    ZoneHealthRadar {
        zone_id,
        zone_name: zone_name.to_string(),
        health_score: final_score,
        status,
        findings,
        mass_balance: MassBalanceEstimate {
            estimated_runoff_pct: est_runoff_pct,
            salt_in_g_est: salt_in_g,
            salt_out_g_est: salt_out_g,
            net_salt_balance_g: net_salt,
            status: balance_status.into(),
        },
    }
}

/// Pure catch-test emitter flow calculator: returns actual L/h per dripper and % variance vs configured spec.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatchTestResult {
    pub measured_ml: f64,
    pub duration_s: u64,
    pub actual_lph: f64,
    pub configured_lph: f64,
    pub variance_pct: f64,
    pub status: String, // "ok" | "clogged" | "oversized"
    pub note: String,
}

pub fn evaluate_catch_test(
    measured_ml: f64,
    duration_s: u64,
    configured_lph: f64,
) -> Option<CatchTestResult> {
    if !measured_ml.is_finite() || measured_ml <= 0.0 || duration_s < 5 {
        return None;
    }
    let actual_lph = (measured_ml / 1000.0) / (duration_s as f64 / 3600.0);
    let variance_pct = if configured_lph > 0.0 {
        ((actual_lph - configured_lph) / configured_lph) * 100.0
    } else {
        0.0
    };
    let (status, note) = if variance_pct < -15.0 {
        (
            "clogged",
            format!(
                "Emitter delivering {:.0}% LESS than spec ({:.2} vs {:.2} L/h) — check filter, pressure regulator, or clogged dripper.",
                variance_pct.abs(),
                actual_lph,
                configured_lph
            ),
        )
    } else if variance_pct > 15.0 {
        (
            "oversized",
            format!(
                "Emitter delivering {:.0}% MORE than spec ({:.2} vs {:.2} L/h) — update zone dripper flow rate for accurate shot sizing.",
                variance_pct, actual_lph, configured_lph
            ),
        )
    } else {
        (
            "ok",
            format!(
                "Emitter flow {:.2} L/h is within ±15% of configured {:.2} L/h spec.",
                actual_lph, configured_lph
            ),
        )
    };

    Some(CatchTestResult {
        measured_ml,
        duration_s,
        actual_lph: (actual_lph * 100.0).round() / 100.0,
        configured_lph,
        variance_pct: (variance_pct * 10.0).round() / 10.0,
        status: status.into(),
        note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_weeping_valve_and_stomatal_stress_and_catch_test() {
        let radar = analyze_zone_radar(
            1,
            "Table A",
            true,
            Some(1.35),
            0.20,                // stalled under high VPD -> stomatal stress
            &[52.0, 52.6, 53.3], // rising overnight with 0 shots -> weeping valve
            0,
            &[(3.5, 0.6), (3.5, 0.5)], // low gain -> channeling
            9.0,
            64.0,
            Some(2.5),
            Some(6.2),
            5.0,
            Some(5.2), // 1.0 mS drift vs handheld
        );
        assert_eq!(radar.status, RadarSeverity::Critical);
        assert!(radar.findings.iter().any(|f| f.kind == "stomatal_stress"));
        assert!(radar.findings.iter().any(|f| f.kind == "weeping_valve"));
        assert!(radar.findings.iter().any(|f| f.kind == "channeling"));
        assert!(radar.findings.iter().any(|f| f.kind == "probe_drift"));

        let ct = evaluate_catch_test(10.0, 30, 1.2).unwrap();
        assert_eq!(ct.actual_lph, 1.2);
        assert_eq!(ct.status, "ok");

        let clogged = evaluate_catch_test(6.0, 30, 1.2).unwrap();
        assert_eq!(clogged.status, "clogged");
    }
}
