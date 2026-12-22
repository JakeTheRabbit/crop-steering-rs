use serde::{Deserialize, Serialize};
use std::fmt;

/// Minutes after a shot ends before a pore-EC reading counts as settled.
pub const EC_SETTLE_MIN: f64 = 45.0;
/// Fallback rise (VWC points) an extra P1 shot must achieve to keep P1 open.
pub const P1_RISE_PTS: f64 = 0.5;
/// Fraction of learned expected rise required when gain is known.
pub const P1_RISE_GAIN_FRACTION: f64 = 0.3;
/// Default maximum extra P1 shots after reaching target.
pub const P1_MAX_EXTRA_SHOTS: u32 = 3;
/// Default consecutive flat P1 shots under target before stalling.
pub const P1_STALL_SHOTS: u32 = 2;
/// Default points below stalled peak used as P2 re-water point for the rest of the day.
pub const P1_STALL_BAND_PTS: f64 = 1.5;
/// Window of readings for settled VWC median (minutes).
pub const SETTLED_VWC_MIN: f64 = 10.0;
/// P0 EC flush trigger multiple over EC target.
pub const P0_EC_FLUSH_RATIO: f64 = 2.5;
/// P0 EC flush shot size (% of substrate).
pub const P0_EC_FLUSH_SHOT: f64 = 10.0;
/// Minimum minutes in P0 before stall exit is judged.
pub const P0_STALL_AFTER_MIN: f64 = 30.0;
/// Dryback rate floor (pts/h) below which P0 is considered stalled.
pub const P0_STALL_RATE_FLOOR: f64 = 0.1;
/// Default P2 dilute ratio (pore EC / target).
pub const P2_DILUTE_RATIO: f64 = 1.2;
/// Minimum margin above feed EC for EC flush target.
pub const EC_FLUSH_FEED_MARGIN: f64 = 0.2;

pub const DEFAULT_EC_ADJUST_UP: [(f64, f64); 3] = [(1.5, 2.0), (1.2, 1.5), (1.0, 1.2)];
pub const DEFAULT_EC_ADJUST_DOWN: [(f64, f64); 2] = [(0.5, 0.5), (0.8, 0.7)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Phase {
    P0,
    P1,
    P2,
    P3,
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Phase::P0 => write!(f, "P0"),
            Phase::P1 => write!(f, "P1"),
            Phase::P2 => write!(f, "P2"),
            Phase::P3 => write!(f, "P3"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum P2Mode {
    #[default]
    Moisture,
    Timed,
    TimedGuarded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SteeringMode {
    #[default]
    Vegetative,
    Generative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SubstrateProfile {
    #[default]
    Generic,
    Rockwool,
    Coco,
}

impl SubstrateProfile {
    /// A new room's zone on this substrate, steered vegetatively.
    pub fn default_params(&self) -> ZoneParams {
        let n = self.numbers();
        ZoneParams {
            field_capacity: n.field_capacity,
            p1_target: n.p1_target_vwc,
            p2_threshold: n.p2_vwc_threshold,
            p3_emergency_floor: n.p3_emergency_vwc_threshold,
            dryback_target: n.vegetative_dryback_target,
            ec_settle_min: n.ec_settle_min,
            p1_rise_pts: n.p1_rise_pts,
            p0_ec_flush_ratio: n.p0_ec_flush_ratio,
            p0_ec_flush_shot: n.p0_ec_flush_shot,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonKind {
    Idle,
    BlockHighEc,
    HoldHighEc,
    BlockDailyCap,
    HoldBackedUp,
    FlushHighEc,
    P0EcFlush,
    P1Ramp,
    P1Extra,
    P2Rescue,
    P2Dilute,
    P2Topup,
    P2Timed,
    P3Emergency,
    P3Hold,
    Watchdog,
    MinDaily,
}

impl ReasonKind {
    /// Whether shots of this kind may exceed the zone's daily volume budget.
    pub fn is_cap_exempt(self) -> bool {
        matches!(
            self,
            ReasonKind::FlushHighEc
                | ReasonKind::P1Ramp
                | ReasonKind::P2Rescue
                | ReasonKind::P3Emergency
                | ReasonKind::Watchdog
        )
    }

    /// Whether shots of this kind are exempt from a grow-plan hold.
    pub fn is_plan_hold_exempt(self) -> bool {
        matches!(
            self,
            ReasonKind::P3Emergency | ReasonKind::Watchdog | ReasonKind::MinDaily
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reason {
    pub text: String,
    pub kind: ReasonKind,
    pub cap_exempt: bool,
}

impl Reason {
    pub fn new(text: impl Into<String>, kind: ReasonKind, cap_exempt: bool) -> Self {
        Self {
            text: text.into(),
            kind,
            cap_exempt,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneParams {
    pub p1_target: f64,
    pub p2_threshold: f64,
    pub p2_shot_size: f64,
    pub p1_initial: f64,
    pub p1_incr: f64,
    pub p1_max_shots: u32,
    pub p1_time_between_min: f64,
    pub dryback_target: f64,
    pub p0_max_wait_min: f64,
    pub ec_target_p0: f64,
    pub ec_target_p1: f64,
    pub ec_target_p2: f64,
    pub p3_emergency_floor: f64,
    pub p3_emergency_shot: f64,
    pub max_daily_volume: f64,
    pub field_capacity: f64,
    pub max_ec: f64,
    pub stacking_on: bool,
    pub watchdog_hours: f64,
    pub p2_min_interval_min: f64,
    pub min_daily_volume: f64,
    pub p1_min_shots: u32,
    pub drown_ceiling: f64,
    pub min_floor_finish_h: f64,
    pub p3_time_between_min: Option<f64>,
    pub p1_rise_pts: f64,
    pub p1_max_extra_shots: u32,
    pub p1_stall_shots: u32,
    pub p1_stall_band: f64,
    pub p0_additional_dryback: f64,
    pub p2_time_between_min: f64,
    pub p3_hold: bool,
    pub p3_dryback_target: Option<f64>,
    pub ec_settle_min: f64,
    pub p0_ec_flush_ratio: f64,
    pub p0_ec_flush_shot: f64,
    pub ec_adjust_up: Vec<(f64, f64)>,
    pub ec_adjust_down: Vec<(f64, f64)>,
    pub p0_min_wait_min: f64,
    pub p0_stall_exit: bool,
    pub ec_flush_target: f64,
    pub p2_dilute_ratio: f64,
    pub p2_mode: P2Mode,
    pub p2_timed_interval_min: f64,
    pub p2_timed_shot_size: f64,
    pub p2_timed_first_h: f64,
    pub p2_end_h_before_off: f64,
}

impl Default for ZoneParams {
    fn default() -> Self {
        Self {
            p1_target: 65.0,
            p2_threshold: 60.0,
            p2_shot_size: 5.0,
            p1_initial: 2.0,
            p1_incr: 0.5,
            p1_max_shots: 6,
            p1_time_between_min: 15.0,
            dryback_target: 35.0,
            p0_max_wait_min: 120.0,
            ec_target_p0: 3.0,
            ec_target_p1: 3.0,
            ec_target_p2: 3.2,
            p3_emergency_floor: 40.0,
            p3_emergency_shot: 2.0,
            max_daily_volume: 20.0,
            field_capacity: 70.0,
            max_ec: 9.0,
            stacking_on: false,
            watchdog_hours: 3.0,
            p2_min_interval_min: 10.0,
            min_daily_volume: 0.0,
            p1_min_shots: 3,
            drown_ceiling: 90.0,
            min_floor_finish_h: 3.0,
            p3_time_between_min: Some(10.0),
            p1_rise_pts: P1_RISE_PTS,
            p1_max_extra_shots: P1_MAX_EXTRA_SHOTS,
            p1_stall_shots: P1_STALL_SHOTS,
            p1_stall_band: P1_STALL_BAND_PTS,
            p0_additional_dryback: 0.0,
            p2_time_between_min: 0.0,
            p3_hold: false,
            p3_dryback_target: None,
            ec_settle_min: EC_SETTLE_MIN,
            p0_ec_flush_ratio: P0_EC_FLUSH_RATIO,
            p0_ec_flush_shot: P0_EC_FLUSH_SHOT,
            ec_adjust_up: DEFAULT_EC_ADJUST_UP.to_vec(),
            ec_adjust_down: DEFAULT_EC_ADJUST_DOWN.to_vec(),
            p0_min_wait_min: 0.0,
            p0_stall_exit: false,
            ec_flush_target: 0.0,
            p2_dilute_ratio: P2_DILUTE_RATIO,
            p2_mode: P2Mode::Moisture,
            p2_timed_interval_min: 60.0,
            p2_timed_shot_size: 0.0,
            p2_timed_first_h: 0.0,
            p2_end_h_before_off: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneSnapshot {
    pub vwc: f64,
    pub ec: Option<f64>,
    pub phase: Phase,
    pub peak_vwc: f64,
    pub dryback_pct: f64,
    pub dryback_rate: f64,
    pub shot_count: u32,
    pub phase_minutes: f64,
    pub minutes_since_shot: f64,
    pub daily_vol: f64,
    pub ec_smooth: Option<f64>,
    pub lights_on: bool,
    pub lights_just_on: bool,
    pub hours_to_lights_on: f64,
    pub hours_to_lights_off: f64,
    pub uptime_min: f64,
    pub feed_ec: Option<f64>,
    pub new_grow_day: bool,
    pub ec_settled: Option<f64>,
    pub steering_held: bool,
    pub hours_since_lights_on: Option<f64>,
    pub backed_up: bool,
    pub p1_reached: bool,
    pub p1_peak_before_shot: Option<f64>,
    pub p1_extra_shots: u32,
    pub vwc_settled: Option<f64>,
    pub p1_settled_before_shot: Option<f64>,
    pub p1_expected_rise: Option<f64>,
    pub p1_flat_shots: u32,
    pub p1_probe_suspect: bool,
    pub ec_flushing: bool,
}

/// A zone nothing is known about: no reading, lights off, no gap elapsed. No rule fires on it, so a
/// field a caller forgets to fill can hold a shot but never start one.
impl Default for ZoneSnapshot {
    fn default() -> Self {
        Self {
            vwc: f64::NAN,
            ec: None,
            phase: Phase::P3,
            peak_vwc: 0.0,
            dryback_pct: 0.0,
            dryback_rate: 0.0,
            shot_count: 0,
            phase_minutes: 0.0,
            minutes_since_shot: 0.0,
            daily_vol: 0.0,
            ec_smooth: None,
            lights_on: false,
            lights_just_on: false,
            hours_to_lights_on: 24.0,
            hours_to_lights_off: 0.0,
            uptime_min: 0.0,
            feed_ec: None,
            new_grow_day: false,
            ec_settled: None,
            steering_held: false,
            hours_since_lights_on: None,
            backed_up: false,
            p1_reached: false,
            p1_peak_before_shot: None,
            p1_extra_shots: 0,
            vwc_settled: None,
            p1_settled_before_shot: None,
            p1_expected_rise: None,
            p1_flat_shots: 0,
            p1_probe_suspect: false,
            ec_flushing: false,
        }
    }
}

impl ZoneSnapshot {
    /// A lit zone mid-maintenance with invented readings, for demos and tests only.
    pub fn demo() -> Self {
        Self {
            vwc: 55.0,
            ec: Some(3.5),
            phase: Phase::P2,
            peak_vwc: 65.0,
            dryback_pct: 15.0,
            dryback_rate: 1.2,
            shot_count: 3,
            phase_minutes: 60.0,
            minutes_since_shot: 30.0,
            daily_vol: 4.0,
            ec_smooth: Some(3.5),
            lights_on: true,
            lights_just_on: false,
            hours_to_lights_on: 18.0,
            hours_to_lights_off: 6.0,
            uptime_min: 120.0,
            feed_ec: Some(2.6),
            new_grow_day: false,
            ec_settled: Some(3.5),
            steering_held: false,
            hours_since_lights_on: Some(6.0),
            backed_up: false,
            p1_reached: false,
            p1_peak_before_shot: None,
            p1_extra_shots: 0,
            vwc_settled: None,
            p1_settled_before_shot: None,
            p1_expected_rise: None,
            p1_flat_shots: 0,
            p1_probe_suspect: false,
            ec_flushing: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub phase: Phase,
    pub p2_threshold: f64,
    pub fire: bool,
    pub size_pct: f64,
    pub reason: Reason,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaitingCondition {
    pub rule: String,
    pub shot: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Phase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shots_left: Option<u32>,
    /// The dryback asked for, % of `peak`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dryback: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak: Option<f64>,
    /// The rise, in VWC points, a P1 shot must give to keep the ramp going.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rise_min: Option<f64>,
    /// Shot size, % of substrate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    /// A guarded timed shot is skipped at or over this VWC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ceiling: Option<f64>,
    /// P3 starts at the room's timed P2 end, not at lights-off.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub timed_end: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyLabel {
    Safe,
    EcUnknown,
    ApproachingSaturation,
    ApproachingEcLimit,
    #[serde(rename = "over_saturated", alias = "over_saturation")]
    OverSaturation,
    EcLimitExceeded,
}

impl SafetyLabel {
    pub fn rank(self) -> u8 {
        match self {
            SafetyLabel::OverSaturation | SafetyLabel::EcLimitExceeded => 2,
            SafetyLabel::ApproachingSaturation
            | SafetyLabel::ApproachingEcLimit
            | SafetyLabel::EcUnknown => 1,
            SafetyLabel::Safe => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemSafetySummary {
    pub status: String,
    pub unsafe_count: usize,
    pub warning_count: usize,
    pub safe_count: usize,
}
