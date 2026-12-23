use serde::{Deserialize, Serialize};

/// Saturation Vapor Pressure (kPa) via Tetens equation.
pub fn svp_kpa(temp_c: f64) -> f64 {
    0.6108 * ((17.27 * temp_c) / (temp_c + 237.3)).exp()
}

/// Air Vapor Pressure Deficit (kPa).
pub fn compute_air_vpd(temp_c: f64, rh_pct: f64) -> f64 {
    let rh = rh_pct.clamp(5.0, 100.0);
    let vpd = svp_kpa(temp_c) * (1.0 - rh / 100.0);
    (vpd.max(0.0) * 100.0).round() / 100.0
}

/// Leaf Vapor Pressure Deficit (kPa): `SVP(T_leaf) - AVP(T_air, RH)`.
pub fn compute_leaf_vpd(air_temp_c: f64, leaf_temp_c: f64, rh_pct: f64) -> f64 {
    let rh = rh_pct.clamp(5.0, 100.0);
    let avp = svp_kpa(air_temp_c) * (rh / 100.0);
    let lvpd = (svp_kpa(leaf_temp_c) - avp).max(0.0);
    (lvpd * 100.0).round() / 100.0
}

/// Dew point (°C) via Magnus-Tetens approximation.
pub fn compute_dew_point(temp_c: f64, rh_pct: f64) -> f64 {
    let rh = rh_pct.clamp(5.0, 100.0);
    let a = 17.27;
    let b = 237.7;
    let alpha = (a * temp_c) / (b + temp_c) + (rh / 100.0).ln();
    let dp = (b * alpha) / (a - alpha);
    (dp * 10.0).round() / 10.0
}

/// Daily Light Integral (`mol/m²/day`) from average PPFD (`µmol/m²/s`) and photoperiod hours.
pub fn compute_dli_from_ppfd(ppfd_umol: f64, photoperiod_hours: f64) -> f64 {
    let dli = (ppfd_umol.max(0.0) * photoperiod_hours.clamp(0.0, 24.0) * 3600.0) / 1_000_000.0;
    (dli * 10.0).round() / 10.0
}

/// Mold Risk Index (0–100%) based on relative humidity, dew-point proximity, and temperature.
/// Matches practical cannabis flower & dry-vault condensation/botrytis thresholds.
pub fn compute_mold_risk_index(temp_c: f64, rh_pct: f64) -> f64 {
    let rh = rh_pct.clamp(10.0, 100.0);
    let dp = compute_dew_point(temp_c, rh);
    let dp_margin = (temp_c - dp).max(0.0);
    // Below 55% RH mold risk is near zero; ramps sharply above 62% and near dew point
    let rh_component = if rh <= 55.0 {
        (rh / 55.0) * 10.0
    } else if rh <= 65.0 {
        10.0 + ((rh - 55.0) / 10.0) * 28.0
    } else if rh <= 75.0 {
        38.0 + ((rh - 65.0) / 10.0) * 36.0
    } else {
        74.0 + ((rh - 75.0) / 25.0) * 26.0
    };
    let margin_boost = if dp_margin < 4.0 {
        (4.0 - dp_margin) * 6.5
    } else {
        0.0
    };
    ((rh_component + margin_boost).clamp(0.0, 100.0) * 10.0).round() / 10.0
}

/// Linear multi-day light acclimation dimmer cap (e.g. 50% -> 90% over 21 days).
pub fn compute_light_acclimation_pct(
    grow_day: u32,
    start_pct: f64,
    end_pct: f64,
    ramp_days: u32,
) -> u8 {
    let s = start_pct.clamp(10.0, 100.0);
    let e = end_pct.clamp(s, 100.0);
    if ramp_days <= 1 {
        return e.round() as u8;
    }
    let progress = ((grow_day.saturating_sub(1)) as f64 / (ramp_days - 1) as f64).clamp(0.0, 1.0);
    (s + (e - s) * progress).round().clamp(10.0, 100.0) as u8
}

/// Ultrasonic tank distance (mm) -> % full (e.g. 50mm = 100% full, 800mm = 0% empty).
pub fn compute_ultrasonic_tank_pct(distance_mm: f64, full_mm: f64, empty_mm: f64) -> f64 {
    if empty_mm <= full_mm {
        return 0.0;
    }
    let pct = ((empty_mm - distance_mm) / (empty_mm - full_mm) * 100.0).clamp(0.0, 100.0);
    (pct * 10.0).round() / 10.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClimateTargets {
    pub lights_on: bool,
    pub temp_c: f64,
    pub rh_pct: f64,
    pub vpd_kpa: f64,
    pub co2_ppm: f64,
    pub ppfd: f64,
    pub air_velocity_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClimateSnapshot {
    pub air_temp_c: Option<f64>,
    pub leaf_temp_c: Option<f64>,
    pub humidity_pct: Option<f64>,
    pub co2_ppm: Option<f64>,
    pub ppfd_umol: Option<f64>,
    pub air_velocity_ms: Option<f64>,
    pub lights_on: bool,
    pub prev_integral: f64,
    pub prev_error: f64,
    pub dt_minutes: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClimatePidConfig {
    pub ac_kp: f64,
    pub ac_ki: f64,
    pub ac_kd: f64,
    pub temp_deadband_c: f64,
    pub rh_deadband_pct: f64,
    pub co2_deadband_ppm: f64,
    pub co2_exhaust_interlock: bool,
    pub max_co2_safety_ppm: f64,
    pub high_temp_dim_c: f64,
    pub high_temp_cutoff_c: f64,
    pub max_fixture_ppfd: f64,
    pub exhaust_min_pct: f64,
    pub exhaust_max_pct: f64,
    pub intake_ratio: f64,
    pub night_vent_enabled: bool,
    #[serde(default)]
    pub low_co2_dim_enabled: bool,
    #[serde(default = "default_low_co2_ppm")]
    pub low_co2_threshold_ppm: f64,
    #[serde(default = "default_low_co2_dim")]
    pub low_co2_dim_pct: u8,
    #[serde(default = "default_co2_max_run")]
    pub co2_max_run_min: f64,
    #[serde(default)]
    pub acclimation_enabled: bool,
    #[serde(default = "default_accl_start")]
    pub acclimation_start_pct: f64,
    #[serde(default = "default_accl_end")]
    pub acclimation_end_pct: f64,
    #[serde(default = "default_accl_days")]
    pub acclimation_days: u32,
    #[serde(default = "default_grow_day")]
    pub grow_day: u32,
}

fn default_low_co2_ppm() -> f64 {
    600.0
}
fn default_low_co2_dim() -> u8 {
    65
}
fn default_co2_max_run() -> f64 {
    5.0
}
fn default_accl_start() -> f64 {
    50.0
}
fn default_accl_end() -> f64 {
    90.0
}
fn default_accl_days() -> u32 {
    21
}
fn default_grow_day() -> u32 {
    1
}

impl Default for ClimatePidConfig {
    fn default() -> Self {
        Self {
            ac_kp: 18.0,
            ac_ki: 1.2,
            ac_kd: 4.0,
            temp_deadband_c: 0.5,
            rh_deadband_pct: 2.5,
            co2_deadband_ppm: 50.0,
            co2_exhaust_interlock: true,
            max_co2_safety_ppm: 1800.0,
            high_temp_dim_c: 31.5,
            high_temp_cutoff_c: 34.5,
            max_fixture_ppfd: 1200.0,
            exhaust_min_pct: 10.0,
            exhaust_max_pct: 100.0,
            intake_ratio: 0.85,
            night_vent_enabled: true,
            low_co2_dim_enabled: true,
            low_co2_threshold_ppm: 600.0,
            low_co2_dim_pct: 65,
            co2_max_run_min: 5.0,
            acclimation_enabled: false,
            acclimation_start_pct: 50.0,
            acclimation_end_pct: 90.0,
            acclimation_days: 21,
            grow_day: 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClimateDecision {
    pub ac_mode: String, // "cool" | "heat" | "fan_only" | "off"
    pub ac_setpoint_c: f64,
    pub ac_pid_output_pct: f64, // -100..=+100 (+ = cooling, - = heating)
    pub next_integral: f64,
    pub next_error: f64,
    pub dehu_1_on: bool,
    pub dehu_2_on: bool,
    pub dehu_target_rh: f64,
    pub humidifier_on: bool,
    pub co2_valve_on: bool,
    pub ceiling_vent_on: bool,
    pub low_co2_dimmed: bool,
    pub exhaust_fan_pct: u8,
    pub intake_fan_pct: u8,
    pub circ_fan_pct: u8,
    pub lights_on: bool,
    pub light_dimmer_pct: u8,
    pub reasons: Vec<String>,
}

/// Closed-loop PID & safety-interlocked climate controller for AC, dehumidifiers,
/// humidifier, CO2 injection, exhaust/intake venting, canopy fans, and thermal light dimming.
pub fn evaluate_climate_control(
    snap: &ClimateSnapshot,
    targets: &ClimateTargets,
    cfg: &ClimatePidConfig,
) -> ClimateDecision {
    let mut reasons = Vec::new();
    let dt_min = snap.dt_minutes.clamp(0.25, 30.0);

    // 1. AC / Heating PID
    let temp = snap.air_temp_c.unwrap_or(targets.temp_c);
    let err = temp - targets.temp_c; // positive = too warm -> need cooling
    let integral = (snap.prev_integral + err * (dt_min / 5.0)).clamp(-25.0, 25.0);
    let deriv = (err - snap.prev_error) / (dt_min / 5.0).max(0.2);
    let raw_pid = cfg.ac_kp * err + cfg.ac_ki * integral + cfg.ac_kd * deriv;
    let pid_out = (raw_pid.clamp(-100.0, 100.0) * 10.0).round() / 10.0;

    let (ac_mode, ac_setpoint_c) = if err > cfg.temp_deadband_c {
        let trim = (pid_out / 100.0 * 1.5).clamp(0.0, 2.0);
        let sp = ((targets.temp_c - trim) * 10.0).round() / 10.0;
        reasons.push(format!(
            "AC cooling: {:.1}°C > {:.1}°C target (PID {:+.0}%, trim setpoint {:.1}°C)",
            temp, targets.temp_c, pid_out, sp
        ));
        ("cool".to_string(), sp)
    } else if err < -cfg.temp_deadband_c {
        let trim = ((-pid_out) / 100.0 * 1.5).clamp(0.0, 2.0);
        let sp = ((targets.temp_c + trim) * 10.0).round() / 10.0;
        reasons.push(format!(
            "AC heating: {:.1}°C < {:.1}°C target (PID {:+.0}%, setpoint {:.1}°C)",
            temp, targets.temp_c, pid_out, sp
        ));
        ("heat".to_string(), sp)
    } else {
        (
            "fan_only".to_string(),
            (targets.temp_c * 10.0).round() / 10.0,
        )
    };

    // 2. Dehumidifier Staging (Stage 1 + Stage 2) & Humidifier (mutually exclusive)
    let rh = snap.humidity_pct.unwrap_or(targets.rh_pct);
    let dehu_1_on = rh > targets.rh_pct + cfg.rh_deadband_pct;
    let dehu_2_on = rh > targets.rh_pct + cfg.rh_deadband_pct + 4.0;
    let humidifier_on = !dehu_1_on && rh < targets.rh_pct - cfg.rh_deadband_pct;
    if dehu_2_on {
        reasons.push(format!(
            "Dehumidifiers Stage 1+2 ON: RH {:.1}% > {:.1}% target",
            rh, targets.rh_pct
        ));
    } else if dehu_1_on {
        reasons.push(format!(
            "Dehumidifier Stage 1 ON: RH {:.1}% > {:.1}% target",
            rh, targets.rh_pct
        ));
    } else if humidifier_on {
        reasons.push(format!(
            "Humidifier ON: RH {:.1}% < {:.1}% target",
            rh, targets.rh_pct
        ));
    }

    // 3. Room Venting / Exhaust & Negative-Pressure Intake
    let co2 = snap.co2_ppm.unwrap_or(420.0);
    let mut exhaust_pct = if !targets.lights_on && cfg.night_vent_enabled {
        cfg.exhaust_min_pct.max(20.0)
    } else {
        cfg.exhaust_min_pct
    };

    let mut ceiling_vent_on = false;
    if co2 >= cfg.max_co2_safety_ppm {
        exhaust_pct = cfg.exhaust_max_pct;
        ceiling_vent_on = true;
        reasons.push(format!(
            "Emergency CO2 purge: {:.0} ppm >= {:.0} ppm safety ceiling -> Ceiling Vent OPEN + Exhaust {:.0}%",
            co2, cfg.max_co2_safety_ppm, exhaust_pct
        ));
    } else if temp >= cfg.high_temp_dim_c {
        exhaust_pct = cfg.exhaust_max_pct;
        ceiling_vent_on = true;
        reasons.push(format!(
            "High-temp vent purge: {:.1}°C >= {:.1}°C -> Ceiling Vent OPEN + Exhaust {:.0}%",
            temp, cfg.high_temp_dim_c, exhaust_pct
        ));
    } else if rh > targets.rh_pct + 9.0 {
        exhaust_pct = (exhaust_pct + 45.0).min(cfg.exhaust_max_pct);
        reasons.push(format!(
            "High-RH vent assist: RH {:.1}% -> Exhaust {:.0}%",
            rh, exhaust_pct
        ));
    }
    let exhaust_u8 = exhaust_pct.clamp(0.0, 100.0).round() as u8;
    let intake_u8 = ((exhaust_u8 as f64) * cfg.intake_ratio.clamp(0.0, 1.0)).round() as u8;

    // 4. CO2 Injection with Lights-ON, Exhaust-OFF & Safety Cutoff Interlocks
    let co2_valve_on = if !targets.lights_on || co2 >= cfg.max_co2_safety_ppm {
        false
    } else if cfg.co2_exhaust_interlock && exhaust_u8 >= 25 {
        if co2 < targets.co2_ppm - cfg.co2_deadband_ppm {
            reasons.push(format!(
                "CO2 held by exhaust interlock (exhaust at {}%)",
                exhaust_u8
            ));
        }
        false
    } else if co2 < targets.co2_ppm - cfg.co2_deadband_ppm {
        reasons.push(format!(
            "CO2 injecting: {:.0} ppm < {:.0} ppm target",
            co2, targets.co2_ppm
        ));
        true
    } else {
        false
    };

    // 5. Canopy Lighting, Light Acclimation Ramp, Low-CO2 Auto-Dim & Thermal Safety
    let mut lights_on = targets.lights_on && targets.ppfd > 10.0;
    let mut dimmer = if lights_on && cfg.max_fixture_ppfd > 0.0 {
        ((targets.ppfd / cfg.max_fixture_ppfd) * 100.0)
            .clamp(10.0, 100.0)
            .round() as u8
    } else {
        0
    };
    if lights_on && cfg.acclimation_enabled {
        let cap = compute_light_acclimation_pct(
            cfg.grow_day,
            cfg.acclimation_start_pct,
            cfg.acclimation_end_pct,
            cfg.acclimation_days,
        );
        if dimmer > cap {
            dimmer = cap;
            reasons.push(format!(
                "Light acclimation ramp (Day {}/{}): capped to {}%",
                cfg.grow_day, cfg.acclimation_days, cap
            ));
        }
    }
    let mut low_co2_dimmed = false;
    if lights_on
        && cfg.low_co2_dim_enabled
        && targets.co2_ppm >= 800.0
        && co2 < cfg.low_co2_threshold_ppm
    {
        let cap = cfg.low_co2_dim_pct.clamp(25, 95);
        if dimmer > cap {
            dimmer = cap;
            low_co2_dimmed = true;
            reasons.push(format!(
                "Low-CO2 auto-dim: {:.0} ppm < {:.0} ppm -> Lights dimmed to {}%",
                co2, cfg.low_co2_threshold_ppm, dimmer
            ));
        }
    }
    if lights_on && temp >= cfg.high_temp_cutoff_c {
        lights_on = false;
        dimmer = 0;
        reasons.push(format!(
            "Thermal canopy protection: {:.1}°C >= {:.1}°C cutoff -> Lights OFF",
            temp, cfg.high_temp_cutoff_c
        ));
    } else if lights_on && temp >= cfg.high_temp_dim_c {
        dimmer = dimmer.min(60);
        reasons.push(format!(
            "Thermal canopy dim: {:.1}°C >= {:.1}°C -> Lights dimmed to {}%",
            temp, cfg.high_temp_dim_c, dimmer
        ));
    }

    // 6. Canopy Air Circulation Fans (target m/s -> % speed)
    let circ_pct = if let Some(vel) = snap.air_velocity_ms {
        let ratio = targets.air_velocity_ms / vel.max(0.1);
        (55.0 * ratio).clamp(35.0, 100.0).round() as u8
    } else {
        ((targets.air_velocity_ms / 1.0) * 75.0)
            .clamp(35.0, 100.0)
            .round() as u8
    };

    if reasons.is_empty() {
        reasons.push("Climate holding inside target deadbands".into());
    }

    ClimateDecision {
        ac_mode,
        ac_setpoint_c,
        ac_pid_output_pct: pid_out,
        next_integral: integral,
        next_error: err,
        dehu_1_on,
        dehu_2_on,
        dehu_target_rh: targets.rh_pct.clamp(30.0, 80.0),
        humidifier_on,
        co2_valve_on,
        ceiling_vent_on,
        low_co2_dimmed,
        exhaust_fan_pct: exhaust_u8,
        intake_fan_pct: intake_u8,
        circ_fan_pct: circ_pct,
        lights_on,
        light_dimmer_pct: dimmer,
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psychrometrics_and_climate_pid_interlocks() {
        let vpd = compute_air_vpd(27.0, 62.0);
        assert!(vpd > 1.25 && vpd < 1.45);
        let lvpd = compute_leaf_vpd(27.0, 25.5, 62.0);
        assert!(lvpd < vpd);
        let dli = compute_dli_from_ppfd(1000.0, 12.0);
        assert_eq!(dli, 43.2);

        let targets = ClimateTargets {
            lights_on: true,
            temp_c: 27.0,
            rh_pct: 60.0,
            vpd_kpa: 1.35,
            co2_ppm: 1300.0,
            ppfd: 1000.0,
            air_velocity_ms: 0.6,
        };
        let cfg = ClimatePidConfig::default();

        // Warm + humid + low CO2 -> cools, dehu ON, CO2 injects (exhaust low)
        let d1 = evaluate_climate_control(
            &ClimateSnapshot {
                air_temp_c: Some(29.0),
                leaf_temp_c: Some(27.5),
                humidity_pct: Some(68.0),
                co2_ppm: Some(900.0),
                ppfd_umol: Some(1000.0),
                air_velocity_ms: Some(0.55),
                lights_on: true,
                prev_integral: 0.0,
                prev_error: 0.0,
                dt_minutes: 1.0,
            },
            &targets,
            &cfg,
        );
        assert_eq!(d1.ac_mode, "cool");
        assert!(d1.ac_pid_output_pct > 20.0);
        assert!(d1.dehu_1_on && d1.dehu_2_on);
        assert!(!d1.humidifier_on);
        assert!(d1.co2_valve_on);

        // High-temp emergency -> exhaust 100%, CO2 blocked by exhaust interlock, lights dimmed <= 60%
        let d2 = evaluate_climate_control(
            &ClimateSnapshot {
                air_temp_c: Some(32.5),
                leaf_temp_c: Some(31.0),
                humidity_pct: Some(58.0),
                co2_ppm: Some(800.0),
                ppfd_umol: Some(1000.0),
                air_velocity_ms: Some(0.55),
                lights_on: true,
                prev_integral: 0.0,
                prev_error: 0.0,
                dt_minutes: 1.0,
            },
            &targets,
            &cfg,
        );
        assert_eq!(d2.exhaust_fan_pct, 100);
        assert!(d2.ceiling_vent_on);
        assert!(!d2.co2_valve_on);
        assert!(d2.light_dimmer_pct <= 60);

        // Mold risk, ultrasonic tank calibration, and 21-day acclimation ramp
        assert!(compute_mold_risk_index(18.5, 58.0) < 25.0);
        assert!(compute_mold_risk_index(24.0, 78.0) > 75.0);
        assert_eq!(compute_ultrasonic_tank_pct(50.0, 50.0, 800.0), 100.0);
        assert_eq!(compute_ultrasonic_tank_pct(800.0, 50.0, 800.0), 0.0);
        assert_eq!(compute_ultrasonic_tank_pct(425.0, 50.0, 800.0), 50.0);
        assert_eq!(compute_light_acclimation_pct(1, 50.0, 90.0, 21), 50);
        assert_eq!(compute_light_acclimation_pct(11, 50.0, 90.0, 21), 70);
        assert_eq!(compute_light_acclimation_pct(21, 50.0, 90.0, 21), 90);

        // Low-CO2 auto-dimming when CO2 drops below 600 ppm under lights
        let d3 = evaluate_climate_control(
            &ClimateSnapshot {
                air_temp_c: Some(26.5),
                leaf_temp_c: Some(25.0),
                humidity_pct: Some(58.0),
                co2_ppm: Some(450.0),
                ppfd_umol: Some(1000.0),
                air_velocity_ms: Some(0.55),
                lights_on: true,
                prev_integral: 0.0,
                prev_error: 0.0,
                dt_minutes: 1.0,
            },
            &targets,
            &cfg,
        );
        assert!(d3.low_co2_dimmed);
        assert_eq!(d3.light_dimmer_pct, 65);
    }
}
