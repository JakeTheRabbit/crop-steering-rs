//! The setting defaults, limits and substrate profiles, as the live system has them
//! (crop_steering_engine/defaults.py). `scripts/parity` compares every number here with it.

use crate::pynum;
use crate::types::{SteeringMode, SubstrateProfile};

/// A setting's two values, which differ on purpose for some: what a new room starts at, and what the
/// controller uses when the setting cannot be read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettingDefault {
    pub key: &'static str,
    /// `None`: the setting is offered no starting value.
    pub entity: Option<f64>,
    /// `None`: the controller never falls back to a fixed value for it.
    pub fallback: Option<f64>,
}

const fn d(key: &'static str, entity: Option<f64>, fallback: Option<f64>) -> SettingDefault {
    SettingDefault {
        key,
        entity,
        fallback,
    }
}

pub const DEFAULTS: &[SettingDefault] = &[
    d("substrate_volume", Some(10.0), None),
    d("dripper_flow_rate", Some(1.2), None),
    d("drippers_per_plant", Some(2.0), Some(1.0)),
    d("plant_count", Some(4.0), Some(0.0)),
    d("max_shot_duration", Some(900.0), None),
    d("pump_prime_time", Some(2.0), Some(2.0)),
    d("main_line_lead_time", Some(1.0), Some(1.0)),
    d("max_daily_volume", Some(20.0), Some(150.0)),
    d("min_daily_ml_per_plant", Some(0.0), None),
    d("field_capacity", Some(70.0), Some(70.0)),
    d("maximum_ec", Some(9.0), Some(9.0)),
    d("watchdog_hours", Some(3.0), Some(3.0)),
    d("vegetative_dryback_target", Some(35.0), Some(20.0)),
    d("generative_dryback_target", Some(45.0), Some(20.0)),
    d("p0_maximum_wait_time", Some(120.0), Some(45.0)),
    d("p0_additional_dryback", None, Some(0.0)),
    d("p0_dryback_drop_percent", Some(15.0), None),
    d("p0_minimum_wait", Some(0.0), Some(0.0)),
    d("p1_target_vwc", Some(65.0), Some(60.0)),
    d("p1_initial_shot_size", Some(2.0), Some(2.0)),
    d("p1_shot_size_increment", Some(0.5), Some(0.5)),
    d("p1_time_between_shots", Some(15.0), Some(15.0)),
    d("p1_maximum_shots", Some(6.0), Some(12.0)),
    d("p1_minimum_shots", Some(3.0), Some(0.0)),
    d("p1_rise_pts", Some(0.5), Some(0.5)),
    d("p1_maximum_extra_shots", Some(3.0), Some(3.0)),
    d("p2_vwc_threshold", Some(60.0), Some(45.0)),
    d("p2_shot_size", Some(5.0), Some(5.0)),
    d("p2_time_between_shots", Some(0.0), Some(0.0)),
    d("ec_min_interval", Some(10.0), Some(10.0)),
    d("ec_flush_target", Some(0.0), Some(0.0)),
    d("p2_timed_interval_min", Some(60.0), Some(60.0)),
    d("p2_timed_shot_size", Some(0.0), Some(0.0)),
    d("p2_timed_first_hours", Some(0.0), Some(0.0)),
    d("p2_end_hours_before_off", Some(0.0), Some(0.0)),
    d("p2_ec_high_threshold", Some(1.2), None),
    d("p2_dilute_ratio", Some(1.2), Some(1.2)),
    d("p2_ec_low_threshold", Some(0.8), None),
    d("setpoint_max_step_per_day", Some(1.0), None),
    d("p3_emergency_vwc_threshold", Some(40.0), Some(40.0)),
    d("p3_emergency_shot_size", Some(2.0), Some(2.0)),
    d("p3_time_between_shots", Some(10.0), Some(10.0)),
    d("ec_target_veg_p0", Some(3.0), Some(4.0)),
    d("ec_target_veg_p1", Some(3.0), Some(5.0)),
    d("ec_target_veg_p2", Some(3.2), Some(6.0)),
    d("ec_target_veg_p3", Some(3.0), None),
    d("ec_target_gen_p0", Some(4.0), Some(4.0)),
    d("ec_target_gen_p1", Some(5.0), Some(5.0)),
    d("ec_target_gen_p2", Some(6.0), Some(6.0)),
    d("ec_target_gen_p3", Some(4.5), None),
    d("irrigation_ph_min", Some(5.5), None),
    d("irrigation_ph_max", Some(6.5), None),
    d("irrigation_ec_min", Some(0.0), None),
    d("irrigation_ec_max", Some(0.0), None),
    d("lights_on_hour", Some(12.0), None),
    d("lights_off_hour", Some(0.0), None),
    d("sump_power_threshold_w", Some(20.0), None),
    d("sump_litres_per_run", Some(0.0), None),
    d("sump_pump_flow_lpm", Some(0.0), None),
    d("runoff_attribution_min", Some(90.0), None),
    d("hvac_run_power_w", Some(50.0), None),
    d("cwsi_lower_baseline", Some(0.0), None),
    d("cwsi_upper_baseline", Some(0.0), None),
];

pub fn setting_default(key: &str) -> Option<&'static SettingDefault> {
    DEFAULTS.iter().find(|s| s.key == key)
}

/// The most a zone's daily limit may be set to, litres: four times its substrate, never under 20.
/// `None` when its size cannot be read: then there is no limit to hold a setting to, and no guess.
pub fn daily_volume_bound(plants: f64, litres_per_plant: f64) -> Option<f64> {
    let [n, l] = sizes([plants, litres_per_plant])?;
    Some(pynum::round1(pynum::max(20.0, n * l * 4.0)))
}

/// What a new zone's daily limit starts at: half its substrate to the nearest litre, never under
/// the plain default (which a zone of unknown size gets) nor over what the engine accepts.
pub fn starting_daily_volume(plants: f64, litres_per_plant: f64) -> f64 {
    match sizes([plants, litres_per_plant]) {
        Some([n, l]) => pynum::min(2000.0, pynum::max(20.0, (n * l * 0.5 + 0.5).floor())),
        None => 20.0,
    }
}

/// The longest a room's shot limit may be set to, seconds, for one zone: the time its drippers take
/// to give the substrate volume once, never under 900. A room takes its slowest zone's.
pub fn shot_duration_bound(
    litres_per_plant: f64,
    drippers_per_plant: f64,
    dripper_lph: f64,
) -> Option<f64> {
    let [l, n, lph] = sizes([litres_per_plant, drippers_per_plant, dripper_lph])?;
    Some(pynum::max(900.0, (l * 3600.0 / (n * lph)).floor()))
}

fn sizes<const N: usize>(v: [f64; N]) -> Option<[f64; N]> {
    v.iter().all(|n| n.is_finite() && *n > 0.0).then_some(v)
}

/// The day planner's recipe for one stage of the crop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageCurve {
    /// Peak offset from the knee, VWC points.
    pub peak_offset: f64,
    /// Overnight dryback, % of the peak.
    pub dryback_pct: f64,
    pub first_shot_min: f64,
    pub p1_shot_pct: f64,
    pub p1_gap_min: f64,
    pub p2_shot_pct: f64,
    pub pore_ec: (f64, f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveStage {
    Veg,
    Stretch,
    Bulk,
    Finish,
}

impl CurveStage {
    /// From a recipe's stage name.
    pub fn from_recipe_stage(name: &str) -> Option<Self> {
        match name {
            "Veg" => Some(Self::Veg),
            "Transition" => Some(Self::Stretch),
            "Bulk" => Some(Self::Bulk),
            "Ripen" => Some(Self::Finish),
            _ => None,
        }
    }

    /// Stretch and finish are steered generatively: a deeper dryback.
    pub fn steering(self) -> SteeringMode {
        match self {
            Self::Stretch | Self::Finish => SteeringMode::Generative,
            Self::Veg | Self::Bulk => SteeringMode::Vegetative,
        }
    }
}

/// What the numbers that depend on the substrate are, by what the room grows in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProfileNumbers {
    pub ec_settle_min: f64,
    pub p1_rise_pts: f64,
    pub p0_ec_flush_ratio: f64,
    pub p0_ec_flush_shot: f64,
    /// Moving field capacity by this much or more moves the re-water point with it.
    pub fc_shift_min: f64,
    pub field_capacity: f64,
    pub p1_target_vwc: f64,
    pub p2_vwc_threshold: f64,
    pub p3_emergency_vwc_threshold: f64,
    pub vegetative_dryback_target: f64,
    pub generative_dryback_target: f64,
    /// Bounds the learner steers within.
    pub p2_shot_range: (f64, f64),
    pub peak_adj_range: (f64, f64),
    pub ec_step: [f64; 5],
    pub peak_step: f64,
    pub additional_dryback_pct: f64,
    pub veg: StageCurve,
    pub stretch: StageCurve,
    pub bulk: StageCurve,
    pub finish: StageCurve,
}

impl ProfileNumbers {
    pub fn curve(&self, stage: CurveStage) -> StageCurve {
        match stage {
            CurveStage::Veg => self.veg,
            CurveStage::Stretch => self.stretch,
            CurveStage::Bulk => self.bulk,
            CurveStage::Finish => self.finish,
        }
    }
}

const fn curve(v: [f64; 6], pore_ec: (f64, f64)) -> StageCurve {
    StageCurve {
        peak_offset: v[0],
        dryback_pct: v[1],
        first_shot_min: v[2],
        p1_shot_pct: v[3],
        p1_gap_min: v[4],
        p2_shot_pct: v[5],
        pore_ec,
    }
}

const GENERIC: ProfileNumbers = ProfileNumbers {
    ec_settle_min: 45.0,
    p1_rise_pts: 0.5,
    p0_ec_flush_ratio: 2.5,
    p0_ec_flush_shot: 10.0,
    fc_shift_min: 1.0,
    field_capacity: 70.0,
    p1_target_vwc: 65.0,
    p2_vwc_threshold: 60.0,
    p3_emergency_vwc_threshold: 40.0,
    vegetative_dryback_target: 35.0,
    generative_dryback_target: 45.0,
    p2_shot_range: (1.0, 4.0),
    peak_adj_range: (-2.0, 2.0),
    ec_step: [1.0, 0.5, 0.0, -0.5, -1.0],
    peak_step: 0.5,
    additional_dryback_pct: 3.0,
    veg: curve([1.0, 25.0, 60.0, 3.0, 20.0, 3.0], (3.0, 5.0)),
    stretch: curve([0.0, 45.0, 90.0, 3.0, 20.0, 1.5], (4.0, 10.0)),
    bulk: curve([1.0, 35.0, 60.0, 4.0, 20.0, 3.0], (3.5, 6.0)),
    finish: curve([1.0, 45.0, 90.0, 3.0, 20.0, 3.0], (3.0, 4.0)),
};

const ROCKWOOL: ProfileNumbers = ProfileNumbers {
    field_capacity: 75.0,
    p1_target_vwc: 70.0,
    p2_vwc_threshold: 65.0,
    vegetative_dryback_target: 15.0,
    generative_dryback_target: 35.0,
    veg: curve([1.0, 15.0, 60.0, 3.0, 20.0, 3.0], (2.5, 3.5)),
    stretch: curve([0.0, 35.0, 90.0, 3.0, 20.0, 1.5], (4.5, 6.0)),
    bulk: curve([1.0, 15.0, 60.0, 4.0, 20.0, 3.0], (4.5, 6.0)),
    finish: curve([1.0, 35.0, 90.0, 3.0, 20.0, 3.0], (3.0, 4.0)),
    ..GENERIC
};

const COCO: ProfileNumbers = ProfileNumbers {
    ec_settle_min: 60.0,
    field_capacity: 65.0,
    p1_target_vwc: 60.0,
    p2_vwc_threshold: 55.0,
    p3_emergency_vwc_threshold: 30.0,
    ..GENERIC
};

impl SubstrateProfile {
    pub fn numbers(self) -> &'static ProfileNumbers {
        match self {
            SubstrateProfile::Generic => &GENERIC,
            SubstrateProfile::Rockwool => &ROCKWOOL,
            SubstrateProfile::Coco => &COCO,
        }
    }
}
