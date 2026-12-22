//! Pure, zero-I/O crop steering decision engine.
//!
//! Covers the full P0–P3 daily irrigation state machine, EC steering and anti-lockout
//! flushing, shot duration capping, flow reconciliation, pump capacity guards, timer
//! projection, probe fusion, canonical unit conversion, and the CS-xxx error catalog.

pub mod climate;
pub mod clock;
pub mod decide;
pub mod defaults;
pub mod error_codes;
pub mod flow;
pub mod fullness;
pub mod fusion;
pub mod guards;
pub mod learner;
pub mod pynum;
pub mod radar;
pub mod runoff;
pub mod shot_length;
pub mod timers;
pub mod twin;
pub mod types;
pub mod units;
pub mod validation;

pub use climate::{
    ClimateDecision, ClimatePidConfig, ClimateSnapshot, ClimateTargets, compute_air_vpd,
    compute_dew_point, compute_dli_from_ppfd, compute_leaf_vpd, compute_light_acclimation_pct,
    compute_mold_risk_index, compute_ultrasonic_tank_pct, evaluate_climate_control, svp_kpa,
};
pub use clock::{
    PhotoperiodState, compute_photoperiod, grow_day_lights_on, usable_lights, zone_new_grow_day,
};
pub use decide::{decide, ec_adjust, ec_pid, next_shot_size, settled_reading, waiting_for};
pub use error_codes::{AlertSeverity, ErrorCodeInfo, error_code_catalog, lookup_error_code};
pub use flow::{FlowReconciliation, FlowVerdict, reconcile as reconcile_flow, to_litres};
pub use fullness::{
    FullnessConfig, FullnessInput, FullnessStep, P1Shot, ProbeStep, StopReason, fullness_step,
};
pub use fusion::{
    EC_FUSION, EcType, FusedReading, FusionRules, OutlierWarning, ProbeMethod, ProbeQuality,
    ProbeReading, ProbeReason, ReadingFault, SENSOR_MAX_AGE_S, TimedReading, VWC_FUSION,
    VmaxResult, ZoneFusion, cross_zone_outliers, detect_vmax, feed_grace_ok, fuse_probes,
    fuse_zone, is_probe_flat, pick_sibling, unmoved_since_shot, usable_reading,
};
pub use guards::{
    QueuedIntent, ShotPriority, capacity_ok, order_intents, worst_case_lph, zone_demand_lph,
};
pub use learner::{
    DrybackStats, SetpointSuggestion, TwoPointCalibration, analyze_dryback,
    compute_pump_calibration, compute_two_point_calibration, suggest_setpoints,
};
pub use radar::{
    CatchTestResult, MassBalanceEstimate, RadarFinding, RadarSeverity, ZoneHealthRadar,
    analyze_zone_radar, evaluate_catch_test,
};
pub use runoff::RunoffBook;
pub use shot_length::{DEFAULT_MAX_SHOT_S, MIN_SHOT_S, raw_seconds, shot_seconds, valid_cap};
pub use timers::{
    PlannedIntent, TimerKind, TimerProgram, TimerWindow, project_intents, validate_program,
};
pub use twin::{TwinPoint, TwinResult, TwinSampleInput, TwinSummary, simulate_what_if};
pub use types::{
    Decision, P2Mode, Phase, Reason, ReasonKind, SafetyLabel, SteeringMode, SubstrateProfile,
    SystemSafetySummary, WaitingCondition, ZoneParams, ZoneSnapshot,
};
pub use units::{Quantity, UnitConversion, UnitStatus, to_canonical};
pub use validation::{
    ValidationResult, system_safety_status, validate_params, zone_safety_status, zone_status_label,
};
