use chrono::{DateTime, Utc};
use crop_steering_engine::{
    AlertSeverity, FlowVerdict, Phase, SafetyLabel, SetpointSuggestion, SteeringMode,
    SubstrateProfile, TimerProgram, TwoPointCalibration, WaitingCondition, ZoneParams,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RoomType {
    #[default]
    Flower,
    Veg,
    Propagation,
    DryCure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IrrigationMode {
    #[default]
    Steering,
    Timer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HardwareMapping {
    pub pump_entity: Option<String>,
    #[serde(default)]
    pub pump_power_switch_entity: Option<String>,
    #[serde(default)]
    pub pump_power_sensor_entity: Option<String>,
    pub main_line_entity: Option<String>,
    #[serde(default)]
    pub recirc_valve_entity: Option<String>,
    #[serde(default)]
    pub manifold_intake_entity: Option<String>,
    #[serde(default)]
    pub fill_valve_entity: Option<String>,
    #[serde(default)]
    pub full_sensor_entity: Option<String>,
    #[serde(default)]
    pub flush_valve_entity: Option<String>,
    pub waste_valve_entity: Option<String>,
    pub feed_ec_entity: Option<String>,
    pub feed_ph_entity: Option<String>,
    #[serde(default)]
    pub feed_water_temp_entity: Option<String>,
    pub tank_level_entity: Option<String>,
    #[serde(default)]
    pub ultrasonic_tank_entity: Option<String>,
    pub flow_meter_entity: Option<String>,
    #[serde(default)]
    pub leak_sensor_entity: Option<String>,
    pub lights_entity: Option<String>,
    pub air_temp_entity: Option<String>,
    pub humidity_entity: Option<String>,
    #[serde(default)]
    pub external_hold_entities: Vec<String>,
    /// Optional HA input_text entity for the external dead-man watchdog blueprint (CS-617).
    #[serde(default)]
    pub watchdog_helper_entity: Option<String>,
    /// Critical switches kept ON automatically (anti-tamper guard, e.g. backup exhaust).
    #[serde(default)]
    pub keep_on_entities: Vec<String>,
    /// Optional Zigbee2MQTT bridge health binary_sensor.
    #[serde(default)]
    pub zigbee_bridge_entity: Option<String>,
    // ---- Extended Environmental Sensors (HA) ----
    #[serde(default)]
    pub leaf_temp_entity: Option<String>,
    #[serde(default)]
    pub root_temp_entity: Option<String>,
    #[serde(default)]
    pub co2_entity: Option<String>,
    #[serde(default)]
    pub co2_secondary_entity: Option<String>,
    #[serde(default)]
    pub ppfd_entity: Option<String>,
    #[serde(default)]
    pub dli_entity: Option<String>,
    #[serde(default)]
    pub air_velocity_entity: Option<String>,
    #[serde(default)]
    pub vpd_entity: Option<String>,
    #[serde(default)]
    pub leaf_vpd_entity: Option<String>,
    #[serde(default)]
    pub dew_point_entity: Option<String>,
    // ---- Extended Environmental Controls / Actuators (HA) ----
    #[serde(default)]
    pub ac_climate_entity: Option<String>,
    #[serde(default)]
    pub heater_entity: Option<String>,
    #[serde(default)]
    pub dehumidifier_1_entity: Option<String>,
    #[serde(default)]
    pub dehumidifier_2_entity: Option<String>,
    #[serde(default)]
    pub humidifier_entity: Option<String>,
    #[serde(default)]
    pub co2_valve_entity: Option<String>,
    #[serde(default)]
    pub ceiling_vent_entity: Option<String>,
    #[serde(default)]
    pub exhaust_fan_entity: Option<String>,
    #[serde(default)]
    pub intake_fan_entity: Option<String>,
    #[serde(default)]
    pub circ_fan_entity: Option<String>,
    #[serde(default)]
    pub light_dimmer_entity: Option<String>,
    /// Power sensor (W) of the sump pump this room's tables drain to (CS-311, CS-320, runoff).
    #[serde(default)]
    pub sump_power_entity: Option<String>,
    /// The kill switch of another controller that waters this room. This one may only go live,
    /// and stay live, while it reads off.
    #[serde(default)]
    pub other_controller_switch_entity: Option<String>,
}

/// Default: nothing read yet.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoomEnvironment {
    pub air_temp_c: Option<f64>,
    pub humidity_pct: Option<f64>,
    pub vpd_kpa: Option<f64>,
    pub feed_ec: Option<f64>,
    pub feed_ph: Option<f64>,
    pub tank_level_pct: Option<f64>,
    pub tank_litres: Option<f64>,
    pub tank_capacity_l: f64,
    pub lights_on: bool,
    // ---- Extended Environmental Readings ----
    #[serde(default)]
    pub leaf_temp_c: Option<f64>,
    #[serde(default)]
    pub root_temp_c: Option<f64>,
    #[serde(default)]
    pub leaf_vpd_kpa: Option<f64>,
    #[serde(default)]
    pub dew_point_c: Option<f64>,
    #[serde(default)]
    pub co2_ppm: Option<f64>,
    #[serde(default)]
    pub ppfd_umol: Option<f64>,
    #[serde(default)]
    pub dli_mol: Option<f64>,
    #[serde(default)]
    pub air_velocity_ms: Option<f64>,
    // ---- Live Environmental Actuator Feedback ----
    #[serde(default)]
    pub ac_mode: String,
    #[serde(default)]
    pub ac_setpoint_c: Option<f64>,
    #[serde(default)]
    pub ac_pid_output_pct: f64,
    #[serde(default)]
    pub dehu_1_on: bool,
    #[serde(default)]
    pub dehu_2_on: bool,
    #[serde(default)]
    pub humidifier_on: bool,
    #[serde(default)]
    pub co2_injecting: bool,
    #[serde(default)]
    pub exhaust_fan_pct: u8,
    #[serde(default)]
    pub intake_fan_pct: u8,
    #[serde(default)]
    pub circ_fan_pct: u8,
    #[serde(default)]
    pub light_dimmer_pct: u8,
    #[serde(default)]
    pub feed_water_temp_c: Option<f64>,
    #[serde(default)]
    pub ultrasonic_mm: Option<f64>,
    #[serde(default)]
    pub mold_risk_pct: Option<f64>,
    #[serde(default)]
    pub ceiling_vent_on: bool,
    #[serde(default)]
    pub low_co2_dimmed: bool,
    #[serde(default)]
    pub co2_tank_empty_warn: bool,
    #[serde(default)]
    pub zigbee_bridge_online: Option<bool>,
}

impl RoomEnvironment {
    /// The demo facility's starting climate. Never for a room with real equipment.
    pub fn demo() -> Self {
        Self {
            air_temp_c: Some(25.4),
            humidity_pct: Some(61.0),
            vpd_kpa: Some(1.26),
            feed_ec: Some(2.6),
            feed_ph: Some(5.9),
            tank_level_pct: Some(74.0),
            tank_litres: Some(296.0),
            tank_capacity_l: 400.0,
            lights_on: true,
            leaf_temp_c: Some(24.0),
            root_temp_c: Some(21.4),
            leaf_vpd_kpa: Some(1.01),
            dew_point_c: Some(17.3),
            co2_ppm: Some(1280.0),
            ppfd_umol: Some(980.0),
            dli_mol: Some(42.3),
            air_velocity_ms: Some(0.55),
            ac_mode: "cool".into(),
            ac_setpoint_c: Some(25.5),
            ac_pid_output_pct: 22.0,
            dehu_1_on: true,
            dehu_2_on: false,
            humidifier_on: false,
            co2_injecting: false,
            exhaust_fan_pct: 15,
            intake_fan_pct: 12,
            circ_fan_pct: 65,
            light_dimmer_pct: 85,
            feed_water_temp_c: Some(20.4),
            ultrasonic_mm: Some(245.0),
            mold_risk_pct: Some(26.8),
            ceiling_vent_on: false,
            low_co2_dimmed: false,
            co2_tank_empty_warn: false,
            zigbee_bridge_online: Some(true),
        }
    }
}

/// Hydraulic manifold & batch-dosing sequence configuration per room.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifoldConfig {
    /// Minimum pump wattage required within 20s to confirm pump is actually moving water (default 100W).
    pub mix_min_watts: f64,
    /// Pre-mix circulation seconds before firing any dosing pump (default 120s).
    pub recirc_premix_s: u32,
    /// Stabilize delay between sequential concentrate pumps in a batch (default 90s).
    pub stabilize_between_pumps_s: u32,
    /// Post-dose circulation mix seconds before shutting down pump (default 300s).
    pub recirc_postmix_s: u32,
    /// Default flush pulse seconds for mainline or table flush (default 15s).
    pub flush_duration_s: u32,
    /// Max RO tank fill minutes before timeout (default 15 min).
    pub fill_timeout_min: u32,
    /// Max circulation manifold runtime before auto-shutoff warning/kill (default 30 min).
    pub manifold_max_run_min: u32,
    /// Auto-trigger batch refill when tank hits empty sensor (default false for safety).
    pub auto_refill_enabled: bool,
    /// Run closed-loop Balance/pH-Up correction after batch mix (default true).
    pub auto_ph_correct_enabled: bool,
    pub ph_target_low: f64,
    pub ph_target_high: f64,
    /// Skip pH correction & alert stock-out if EC < threshold after dosing (default 2.5 mS/cm).
    pub ec_min_for_ph_correct: f64,
    /// Refuse Full-Tank Manual Dose if tank EC already >= threshold (prevents double-dosing; default 2.0).
    pub double_dose_max_ec: f64,
    pub max_ph_attempts: u32,
    /// Active batch recipe stage: "Veg" | "Flower" | "Ripen"
    pub batch_recipe_stage: String,
    /// Ultrasonic sensor calibration: distance in mm when tank is 100% full vs 0% empty.
    pub ultrasonic_full_mm: f64,
    pub ultrasonic_empty_mm: f64,
    /// What the full sensor reads when the tank is full.
    #[serde(default = "default_full_state")]
    pub full_state: String,
    /// Watch the tank's pH between batches and correct it (opt-in).
    #[serde(default)]
    pub ph_watch_enabled: bool,
    /// One pH dose, in seconds of the pump's flow (1 to 30).
    #[serde(default = "default_ph_dose_s")]
    pub ph_dose_s: f64,
    /// Minutes of mixing after each pH dose before the tank is read again (2 to 30).
    #[serde(default = "default_ph_mix_min")]
    pub ph_mix_min: f64,
    /// pH doses in one day (1 to 10).
    #[serde(default = "default_ph_daily_max")]
    pub ph_daily_max: u32,
    /// How far inside the band a correction stops (0 to 0.5).
    #[serde(default = "default_ph_margin")]
    pub ph_margin: f64,
    /// Tell a person to refill at or below this level. 0: off.
    #[serde(default)]
    pub remind_pct: f64,
}

fn default_full_state() -> String {
    "on".into()
}
fn default_ph_dose_s() -> f64 {
    5.0
}
fn default_ph_mix_min() -> f64 {
    5.0
}
fn default_ph_daily_max() -> u32 {
    3
}
fn default_ph_margin() -> f64 {
    0.1
}

impl Default for ManifoldConfig {
    fn default() -> Self {
        Self {
            mix_min_watts: 100.0,
            recirc_premix_s: 120,
            stabilize_between_pumps_s: 90,
            recirc_postmix_s: 300,
            flush_duration_s: 15,
            fill_timeout_min: 15,
            manifold_max_run_min: 30,
            auto_refill_enabled: false,
            auto_ph_correct_enabled: true,
            ph_target_low: 5.8,
            ph_target_high: 6.2,
            ec_min_for_ph_correct: 2.5,
            double_dose_max_ec: 2.0,
            max_ph_attempts: 5,
            batch_recipe_stage: "Flower".into(),
            ultrasonic_full_mm: 50.0,
            ultrasonic_empty_mm: 800.0,
            full_state: default_full_state(),
            ph_watch_enabled: false,
            ph_dose_s: default_ph_dose_s(),
            ph_mix_min: default_ph_mix_min(),
            ph_daily_max: default_ph_daily_max(),
            ph_margin: default_ph_margin(),
            remind_pct: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SequenceLogEntry {
    pub id: String,
    pub at: DateTime<Utc>,
    pub action: String,
    pub outcome: String, // "ok" | "aborted" | "blocked"
    pub steps: Vec<String>,
}

/// Live readback state of every solenoid, pump relay, leak sensor, and active hydraulic sequence.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ManifoldState {
    pub pump_power_on: bool,
    pub pump_master_on: bool,
    pub pump_watts: f64,
    pub recirc_valve_on: bool,
    pub manifold_intake_on: bool,
    pub main_line_on: bool,
    pub fill_valve_on: bool,
    pub waste_valve_on: bool,
    pub flush_valve_on: bool,
    pub tank_full_sensor: bool,
    pub leak_detected: bool,
    /// The mapped leak sensor gives no reading, so a leak cannot be ruled out.
    #[serde(default)]
    pub leak_sensor_unreadable: bool,
    /// When it last read wet or dry.
    #[serde(default)]
    pub leak_read_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub zone_valves_on: Vec<u32>,
    #[serde(default)]
    pub zone_flush_valves_on: Vec<u32>,
    pub tank_last_filled: Option<DateTime<Utc>>,
    pub active_sequence: Option<String>,
    #[serde(default)]
    pub sequence_log: Vec<SequenceLogEntry>,
}

/// Per-room Closed-Loop Climate & Environmental Automation configuration (AC PID, Dehus, CO2, Venting, Dimming).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClimateControlConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub follow_recipe_id: Option<String>,
    pub target_temp_c: f64,
    pub target_rh_pct: f64,
    pub target_vpd_kpa: f64,
    pub target_co2_ppm: f64,
    pub target_ppfd: f64,
    pub target_air_velocity_ms: f64,
    pub leaf_temp_offset_c: f64,
    pub max_fixture_ppfd: f64,
    pub ac_kp: f64,
    pub ac_ki: f64,
    pub ac_kd: f64,
    pub temp_deadband_c: f64,
    pub rh_deadband_pct: f64,
    pub co2_deadband_ppm: f64,
    pub min_ac_cycle_min: u32,
    pub co2_exhaust_interlock: bool,
    pub max_co2_safety_ppm: f64,
    pub high_temp_dim_c: f64,
    pub high_temp_cutoff_c: f64,
    pub exhaust_min_pct: f64,
    pub exhaust_max_pct: f64,
    pub intake_ratio: f64,
    #[serde(default)]
    pub night_vent_enabled: bool,
    #[serde(default = "default_true")]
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
    #[serde(default = "default_dry_t_min")]
    pub dry_temp_min_c: f64,
    #[serde(default = "default_dry_t_max")]
    pub dry_temp_max_c: f64,
    #[serde(default = "default_dry_rh_min")]
    pub dry_rh_min_pct: f64,
    #[serde(default = "default_dry_rh_max")]
    pub dry_rh_max_pct: f64,
    /// Dim the lights while a table reads dry (opt-in; works with climate control off).
    #[serde(default)]
    pub dry_dim_enabled: bool,
    #[serde(default = "default_dry_dim_floor")]
    pub dry_dim_floor_vwc: f64,
    #[serde(default = "default_dry_dim_level")]
    pub dry_dim_level_pct: f64,
    #[serde(default = "default_dry_dim_after")]
    pub dry_dim_after_min: f64,
    #[serde(default = "default_dry_dim_max")]
    pub dry_dim_max_h: f64,
    #[serde(default)]
    pub pid_integral: f64,
    #[serde(default)]
    pub pid_prev_error: f64,
    #[serde(default)]
    pub last_decision_reasons: Vec<String>,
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
fn default_dry_t_min() -> f64 {
    15.5
}
fn default_dry_t_max() -> f64 {
    19.5
}
fn default_dry_rh_min() -> f64 {
    55.0
}
fn default_dry_dim_floor() -> f64 {
    15.0
}
fn default_dry_dim_level() -> f64 {
    50.0
}
fn default_dry_dim_after() -> f64 {
    10.0
}
fn default_dry_dim_max() -> f64 {
    4.0
}
fn default_dry_rh_max() -> f64 {
    63.0
}

impl Default for ClimateControlConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            follow_recipe_id: Some("recipe-permanent-marker".into()),
            target_temp_c: 27.2,
            target_rh_pct: 63.0,
            target_vpd_kpa: 1.33,
            target_co2_ppm: 1350.0,
            target_ppfd: 1020.0,
            target_air_velocity_ms: 0.6,
            leaf_temp_offset_c: -1.4,
            max_fixture_ppfd: 1200.0,
            ac_kp: 18.0,
            ac_ki: 1.2,
            ac_kd: 4.0,
            temp_deadband_c: 0.5,
            rh_deadband_pct: 2.5,
            co2_deadband_ppm: 50.0,
            min_ac_cycle_min: 5,
            co2_exhaust_interlock: true,
            max_co2_safety_ppm: 1800.0,
            high_temp_dim_c: 31.5,
            high_temp_cutoff_c: 34.5,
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
            dry_temp_min_c: 15.5,
            dry_temp_max_c: 19.5,
            dry_rh_min_pct: 55.0,
            dry_rh_max_pct: 63.0,
            dry_dim_enabled: false,
            dry_dim_floor_vwc: default_dry_dim_floor(),
            dry_dim_level_pct: default_dry_dim_level(),
            dry_dim_after_min: default_dry_dim_after(),
            dry_dim_max_h: default_dry_dim_max(),
            pid_integral: 0.0,
            pid_prev_error: 0.0,
            last_decision_reasons: vec!["Climate holding inside target deadbands".into()],
        }
    }
}

fn default_step_max() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

/// Per-room AI Control authority checklist (8 granular powers).
/// Safety hardware (pumps, valves, kill switch, daily cap, rescue floor, watchdog) is ALWAYS code-owned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPowers {
    /// Start morning P1 ramp (`dawn`) or night P3 dryback (`dusk`) early.
    #[serde(default = "default_true")]
    pub advance_phase: bool,
    /// End morning P1 ramp early when substrate is full or stalled (`ramp`).
    #[serde(default = "default_true")]
    pub ramp_control: bool,
    /// Quarantine a stuck/drifting probe so zone copies healthy sibling (`probe`, CS-704).
    #[serde(default = "default_true")]
    pub set_probe_aside: bool,
    /// Toggle/adjust EC stacking steering mode (`salt`).
    #[serde(default = "default_true")]
    pub ec_mode: bool,
    /// Bounded ±0.5 step nudge on P2 shot size or re-water threshold (`setpoints`).
    #[serde(default = "default_true")]
    pub nudge_setpoints: bool,
    /// Catch up behind-schedule grow-plan day (`plan`).
    #[serde(default = "default_true")]
    pub plan_catch_up: bool,
    /// Full owner authority: write FC, P1 target, P2 threshold, rescue floor, dryback (`targets`).
    #[serde(default)]
    pub set_targets_from_achievable: bool,
    /// Full owner authority: write P1 ramp & P2 maintenance shot sizes (`shotsize`).
    #[serde(default)]
    pub tune_shot_sizes: bool,
}

impl Default for AiPowers {
    fn default() -> Self {
        Self {
            advance_phase: true,
            ramp_control: true,
            set_probe_aside: true,
            ec_mode: true,
            nudge_setpoints: true,
            plan_catch_up: true,
            set_targets_from_achievable: false,
            tune_shot_sizes: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiDecision {
    pub id: String,
    pub at: DateTime<Utc>,
    pub room_id: String,
    pub zone_id: Option<u32>,
    pub zone_name: Option<String>,
    pub judge: String, // dawn | ramp | salt | dusk | probe | setpoints | targets | shotsize | stage | feed | why
    pub power: Option<String>,
    pub provider: String, // anthropic | openai_compatible | deterministic
    pub verdict: String,
    pub confidence: f64,
    pub dual_agreed: bool,
    pub reasoning: String,
    /// Outcome after hard safety envelope: acted | would_act | refused_envelope | refused_power_off | refused_low_confidence | advice
    pub outcome: String,
    pub proposed_changes: serde_json::Value,
    pub applied_change_id: Option<String>,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub room_type: RoomType,
    pub active: bool,
    pub watering_enabled: bool,
    pub hardware_fault_latch: Option<String>,
    pub dosing_hold: bool,
    pub substrate: SubstrateProfile,
    pub steering_mode: SteeringMode,
    pub grow_stage: String,
    pub grow_day: u32,
    pub grow_total_days: u32,
    pub lights_on_hour: f64,
    pub lights_off_hour: f64,
    #[serde(default)]
    pub tz_offset_minutes: i32,
    #[serde(default)]
    pub last_reset_grow_day: Option<String>,
    #[serde(default)]
    pub prev_lights_on: Option<bool>,
    pub max_shot_duration_s: f64,
    pub pump_prime_s: f64,
    pub main_line_lead_s: f64,
    pub feed_ph_min: f64,
    pub feed_ph_max: f64,
    pub feed_ec_min: f64,
    pub feed_ec_max: f64,
    pub tank_min_pct: f64,
    pub max_concurrent_zones: usize,
    pub max_flow_lph: Option<f64>,
    #[serde(default = "default_step_max")]
    pub setpoint_max_step_per_day: f64,
    #[serde(default)]
    pub notify_targets: Vec<String>,
    #[serde(default)]
    pub feed_ph_cal: Option<TwoPointCalibration>,
    #[serde(default)]
    pub feed_ec_cal: Option<TwoPointCalibration>,
    #[serde(default)]
    pub ai_powers: AiPowers,
    #[serde(default)]
    pub ai_paused_until: Option<DateTime<Utc>>,
    #[serde(default)]
    pub climate: ClimateControlConfig,
    #[serde(default)]
    pub manifold: ManifoldConfig,
    #[serde(default)]
    pub manifold_state: ManifoldState,
    pub hardware: HardwareMapping,
    pub env: RoomEnvironment,
    pub last_heartbeat: DateTime<Utc>,
    /// IANA time zone name. Empty: the fixed offset in `tz_offset_minutes` (rows from before it).
    #[serde(default)]
    pub timezone: String,
    /// The sump's runs, the litres fed and the closed grow-days behind the runoff estimate.
    #[serde(default)]
    pub runoff: crop_steering_engine::RunoffBook,
    /// Changed only by `Store::set_control_mode`; `upsert_room` keeps the stored one.
    #[serde(default)]
    pub control_mode: ControlMode,
    #[serde(default)]
    pub options: RoomOptions,
    /// Kept by the controller, never set by an operator.
    #[serde(default)]
    pub runtime: RoomRuntime,
    /// The row this copy was loaded from: `upsert_room` writes only what changed since.
    #[serde(skip)]
    pub loaded: Loaded<Room>,
}

/// The row a copy was read from, so that saving it writes only the fields the holder changed and
/// never undoes what an operator or another task wrote meanwhile.
#[derive(Debug, Clone)]
pub struct Loaded<T>(pub(crate) Option<std::sync::Arc<T>>);

impl<T> Default for Loaded<T> {
    fn default() -> Self {
        Self(None)
    }
}

/// Whether this controller may move a room's equipment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ControlMode {
    /// Every decision is made and logged, nothing is switched.
    #[default]
    Shadow,
    Live,
}

/// Room settings an operator chooses. Every one has the live Python controller's default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomOptions {
    /// Minutes shots go on after the last good feed reading once the probe stops answering.
    pub feed_grace_min: f64,
    /// Minutes between shots on a zone with no probe and no healthy sibling.
    pub blind_fallback_min: f64,
    /// CS-311: hours the sump pump may stand still in this room.
    pub sump_silent_hours: f64,
    /// Watts above which the sump pump counts as running.
    pub sump_run_w: f64,
    /// Litres one sump run empties, from a bucket test. None: from the pump flow, else learned.
    pub sump_litres_per_run: Option<f64>,
    pub sump_pump_flow_lpm: Option<f64>,
    pub runoff_attribution_min: f64,
    /// Tables that drain freely are not watched for CS-310.
    pub free_drain: bool,
    /// CS-312: stop a zone after three shots in a row were cut to the longest allowed shot.
    pub max_run_latch: bool,
    /// Rescue shots go on when the feed probe has been dead longer than its grace.
    pub rescue_ignores_dead_feed: bool,
    /// P1 may run past field capacity, and P2 re-waters from the peak P1 reached.
    pub overshoot: bool,
    /// How overshoot finds a full slab. `max_p1_litres` 0: the zone's daily limit.
    pub fullness: crop_steering_engine::FullnessConfig,
    /// Watts the feed pump draws against shut valves (CS-317).
    pub pump_deadhead_w: f64,
    /// CS-209: hours without a shot, lights on and a zone in P1 or P2, 1 to 12.
    pub idle_hours: f64,
    /// CS-211: hours a zone's shots may be held before it is told. 0: never.
    pub held_alert_hours: f64,
    /// Every zone decides on the mean reading of the enabled zones, each with its own settings.
    pub steer_on_room_average: bool,
}

impl Default for RoomOptions {
    fn default() -> Self {
        Self {
            feed_grace_min: 30.0,
            blind_fallback_min: 90.0,
            sump_silent_hours: 3.0,
            sump_run_w: 20.0,
            sump_litres_per_run: None,
            sump_pump_flow_lpm: None,
            runoff_attribution_min: 90.0,
            free_drain: false,
            max_run_latch: false,
            rescue_ignores_dead_feed: false,
            overshoot: false,
            fullness: crop_steering_engine::FullnessConfig::default(),
            pump_deadhead_w: 20.0,
            idle_hours: 3.0,
            held_alert_hours: 0.0,
            steer_on_room_average: false,
        }
    }
}

/// What the sump is doing, for the room page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SumpStatus {
    pub checked_at: Option<DateTime<Utc>>,
    pub running: Option<bool>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub runs_today: u32,
    pub litres_per_run: Option<f64>,
    pub litres_per_run_source: String,
    /// "learning", "unresolvable", or the runoff percentage as a number.
    pub estimate: serde_json::Value,
    pub detail: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomRuntime {
    /// The grow-day whose lights-on this controller saw. Without it the day's ramp and water are not known.
    pub day_seen_from_start: Option<String>,
    /// What the Python room this one was imported from does and this controller does not: a person
    /// accepts it before the room goes live.
    pub unported: Vec<String>,
    /// When the feed EC / pH last read inside its band: what the grace window counts from.
    pub feed_ec_good_at: Option<DateTime<Utc>>,
    pub feed_ph_good_at: Option<DateTime<Utc>>,
    /// The last feed EC inside its band, trusted for the grace window only.
    pub feed_ec_good: Option<f64>,
    /// The tank minimum's latch: held at the minimum until it reads four points over it.
    pub tank_low: bool,
    /// When this room was switched off.
    pub off_since: Option<DateTime<Utc>>,
    /// The room's last completed pass.
    pub last_pass_at: Option<DateTime<Utc>>,
    /// Why the room is in shadow, or what stopped it last.
    pub control_note: String,
    pub sump: SumpStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZoneProbeMapping {
    pub entity_id: String,
    pub kind: String, // "vwc" | "ec" | "temp"
    pub offset: f64,
    pub last_value: Option<f64>,
    pub healthy: bool,
    pub note: Option<String>,
    #[serde(default)]
    pub recent_values: Vec<f64>,
}

/// P1 gave up on its target today: where it stopped and the point P2 re-waters from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct P1StallRecord {
    pub day: String,
    pub at: f64,
    pub rewater: f64,
}

/// A rescue shot whose effect has not been judged yet (CS-315).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RescueCheck {
    pub at: DateTime<Utc>,
    pub before: f64,
}

/// A steering shot whose retained moisture has not been read yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingGain {
    pub at: DateTime<Utc>,
    pub before: f64,
    pub size_pct: f64,
    pub ramp: bool,
}

impl ZoneLiveState {
    /// The zone's own moisture and EC, whatever steers it: for what watches the zone itself.
    pub fn own_reading(&self) -> (Option<f64>, Option<f64>) {
        if self.room_avg {
            (self.own_vwc, self.own_ec)
        } else {
            (self.vwc, self.ec)
        }
    }
}

/// Default: a zone nothing is known about, waiting in P3 for the next lights-on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZoneLiveState {
    pub phase: Phase,
    /// What the zone is steered on: its own probes, or the room's average while `room_avg` is set.
    pub vwc: Option<f64>,
    pub ec: Option<f64>,
    /// The peak and the window below were built on the room's average.
    #[serde(default)]
    pub room_avg: bool,
    /// The zone's own probes, kept apart while the room's average steers it.
    #[serde(default)]
    pub own_vwc: Option<f64>,
    #[serde(default)]
    pub own_ec: Option<f64>,
    pub ec_settled: Option<f64>,
    pub root_temp_c: Option<f64>,
    pub peak_vwc: f64,
    pub dryback_pct: f64,
    pub dryback_rate: f64,
    pub daily_vol_l: f64,
    pub shot_count_today: u32,
    pub p1_shot_count: u32,
    pub p1_reached: bool,
    pub p1_extra_shots: u32,
    pub phase_minutes: f64,
    pub minutes_since_shot: f64,
    pub last_shot_at: Option<DateTime<Utc>>,
    pub safety: SafetyLabel,
    pub status_label: String,
    pub last_reason: String,
    pub blocked_by: Option<String>,
    pub blind_fallback_zone: Option<u32>,
    pub waiting_for: Vec<WaitingCondition>,
    pub next_shot_pct: f64,
    pub next_shot_l: f64,
    pub next_shot_s: u64,
    pub valve_open: bool,
    #[serde(default)]
    pub backed_up: bool,
    #[serde(default)]
    pub ec_flushing: bool,
    #[serde(default)]
    pub p1_flat_shots: u32,
    #[serde(default)]
    pub p1_settled_before_shot: Option<f64>,
    #[serde(default)]
    pub p1_wetup_readings: Vec<f64>,
    #[serde(default)]
    pub vwc_recent_window: Vec<f64>,
    #[serde(default)]
    pub ec_pid_integral: f64,
    #[serde(default)]
    pub ec_pid_prev_error: f64,
    #[serde(default)]
    pub ec_offset: f64,
    #[serde(default)]
    pub last_suggestion: Option<SetpointSuggestion>,
    // ---- Kept by the controller across restarts ----
    /// When the zone entered its phase. None: this row was never run by this controller.
    #[serde(default)]
    pub phase_started_at: Option<DateTime<Utc>>,
    /// `last_shot_at` is where waits are counted from, not a shot that ran.
    #[serde(default)]
    pub last_shot_is_anchor: bool,
    /// Readings with their times: dryback rate and settled moisture come from it.
    #[serde(default)]
    pub vwc_window: Vec<(DateTime<Utc>, f64)>,
    #[serde(default)]
    pub ec_smooth: Option<f64>,
    /// The last pass that read the EC, settled or not: `ec_smooth` moves by the time since.
    #[serde(default)]
    pub ec_read_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub p1_peak_before_shot: Option<f64>,
    #[serde(default)]
    pub p1_expected_rise: Option<f64>,
    #[serde(default)]
    pub p1_stall: Option<P1StallRecord>,
    /// The grow-day the daily counters belong to.
    #[serde(default)]
    pub last_daily_reset: Option<String>,
    #[serde(default)]
    pub last_ec_steer: Option<DateTime<Utc>>,
    /// Shots in a row that failed to start, and when the last one did.
    #[serde(default)]
    pub start_failures: u32,
    #[serde(default)]
    pub start_failed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub capped_in_a_row: u32,
    #[serde(default)]
    pub max_run_latched_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub blind_since: Option<DateTime<Utc>>,
    #[serde(default)]
    pub rescue_check: Option<RescueCheck>,
    #[serde(default)]
    pub rescue_misses: u32,
    /// VWC points a 1 % shot lifts this zone while it has room, learned from its ramps.
    #[serde(default)]
    pub shot_gain: Option<f64>,
    #[serde(default)]
    pub gain_pending: Option<PendingGain>,
    /// Water arriving with no shot (CS-310): since when, and the last time it still rose.
    #[serde(default)]
    pub backed_up_at: Option<DateTime<Utc>>,
    /// The highest moisture of this grow-day's P1, which overshoot mode re-waters from.
    #[serde(default)]
    pub p1_day_peak: Option<f64>,
    /// The last usable moisture reading. None: never read, so nothing waters the zone blind.
    #[serde(default)]
    pub last_reading_at: Option<DateTime<Utc>>,
    /// How far each probe reads from the zone's reading, so losing one does not step it.
    #[serde(default)]
    pub vwc_offsets: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    pub ec_offsets: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    pub last_shot_kind: String,
    /// Overshoot mode: this P1's settled shots, and the last one until its probes settle.
    #[serde(default)]
    pub fullness_shots: Vec<crop_steering_engine::P1Shot>,
    #[serde(default)]
    pub fullness_pending: Option<crop_steering_engine::P1Shot>,
}

impl Default for ZoneLiveState {
    fn default() -> Self {
        Self {
            phase: Phase::P3,
            vwc: None,
            ec: None,
            room_avg: false,
            own_vwc: None,
            own_ec: None,
            ec_settled: None,
            root_temp_c: None,
            peak_vwc: 0.0,
            dryback_pct: 0.0,
            dryback_rate: 0.0,
            daily_vol_l: 0.0,
            shot_count_today: 0,
            p1_shot_count: 0,
            p1_reached: false,
            p1_extra_shots: 0,
            phase_minutes: 0.0,
            minutes_since_shot: 0.0,
            last_shot_at: None,
            safety: SafetyLabel::EcUnknown,
            status_label: "Waiting for its first reading".into(),
            last_reason: String::new(),
            blocked_by: None,
            blind_fallback_zone: None,
            waiting_for: Vec::new(),
            next_shot_pct: 0.0,
            next_shot_l: 0.0,
            next_shot_s: 0,
            valve_open: false,
            backed_up: false,
            ec_flushing: false,
            p1_flat_shots: 0,
            p1_settled_before_shot: None,
            p1_wetup_readings: Vec::new(),
            vwc_recent_window: Vec::new(),
            ec_pid_integral: 0.0,
            ec_pid_prev_error: 0.0,
            ec_offset: 0.0,
            last_suggestion: None,
            phase_started_at: None,
            last_shot_is_anchor: false,
            vwc_window: Vec::new(),
            ec_smooth: None,
            ec_read_at: None,
            p1_peak_before_shot: None,
            p1_expected_rise: None,
            p1_stall: None,
            last_daily_reset: None,
            last_ec_steer: None,
            start_failures: 0,
            start_failed_at: None,
            capped_in_a_row: 0,
            max_run_latched_at: None,
            blind_since: None,
            rescue_check: None,
            rescue_misses: 0,
            shot_gain: None,
            gain_pending: None,
            backed_up_at: None,
            p1_day_peak: None,
            last_reading_at: None,
            vwc_offsets: Default::default(),
            ec_offsets: Default::default(),
            last_shot_kind: String::new(),
            fullness_shots: Vec::new(),
            fullness_pending: None,
        }
    }
}

impl ZoneLiveState {
    /// The demo facility's starting zone. Never for a zone with real equipment.
    pub fn demo() -> Self {
        Self {
            phase: Phase::P2,
            vwc: Some(58.0),
            ec: Some(3.8),
            ec_settled: Some(3.8),
            root_temp_c: Some(21.5),
            peak_vwc: 64.5,
            dryback_pct: 10.1,
            dryback_rate: 1.4,
            daily_vol_l: 6.4,
            shot_count_today: 5,
            p1_shot_count: 4,
            p1_reached: true,
            p1_extra_shots: 1,
            phase_minutes: 145.0,
            minutes_since_shot: 24.0,
            last_shot_at: Some(Utc::now()),
            safety: SafetyLabel::Safe,
            status_label: "Optimal".into(),
            last_reason: "Holding in P2 maintenance band".into(),
            blocked_by: None,
            blind_fallback_zone: None,
            waiting_for: Vec::new(),
            next_shot_pct: 4.0,
            next_shot_l: 1.6,
            next_shot_s: 60,
            valve_open: false,
            backed_up: false,
            ec_flushing: false,
            p1_flat_shots: 0,
            p1_settled_before_shot: None,
            p1_wetup_readings: Vec::new(),
            vwc_recent_window: Vec::new(),
            ec_pid_integral: 0.0,
            ec_pid_prev_error: 0.0,
            ec_offset: 0.0,
            last_suggestion: None,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Zone {
    pub id: u32,
    pub room_id: String,
    pub name: String,
    pub enabled: bool,
    pub manual_override: bool,
    pub irrigation_mode: IrrigationMode,
    pub plant_count: u32,
    pub substrate_l_per_plant: f64,
    pub drippers_per_plant: u32,
    pub dripper_flow_lph: f64,
    pub valve_entity: Option<String>,
    #[serde(default)]
    pub flush_valve_entity: Option<String>,
    pub probes: Vec<ZoneProbeMapping>,
    pub params: ZoneParams,
    pub live: ZoneLiveState,
    /// The row this copy was loaded from: `upsert_zone` writes only what changed since.
    #[serde(skip)]
    pub loaded: Loaded<Zone>,
}

impl Room {
    /// The room's time zone: its IANA name, else the fixed offset of a row from before the name.
    /// An unknown name is an error, never a guess: lights and grow-days are worked out from it.
    pub fn tz(&self) -> Result<chrono_tz::Tz, String> {
        let name = self.timezone.trim();
        if !name.is_empty() {
            return name
                .parse()
                .map_err(|_| format!("unknown time zone {name:?}"));
        }
        if self.tz_offset_minutes % 60 != 0 {
            return Err(format!(
                "no fixed zone {} min from UTC: give the room its time zone name",
                self.tz_offset_minutes
            ));
        }
        // Etc/GMT signs run backwards.
        let name = match self.tz_offset_minutes / 60 {
            0 => "Etc/GMT".to_string(),
            h if h > 0 => format!("Etc/GMT-{h}"),
            h => format!("Etc/GMT+{}", -h),
        };
        name.parse()
            .map_err(|_| format!("no time zone {} min from UTC", self.tz_offset_minutes))
    }
}

impl Zone {
    pub fn total_substrate_l(&self) -> f64 {
        (self.plant_count as f64) * self.substrate_l_per_plant
    }

    pub fn flow_lps(&self) -> f64 {
        crop_steering_engine::zone_demand_lph(
            self.plant_count,
            self.drippers_per_plant,
            self.dripper_flow_lph,
        ) / 3600.0
    }
}

/// Persisted BEFORE opening any switch so a crash or power-loss can recover cleanly (CS-308/CS-309).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveShotRecord {
    pub id: String,
    pub room_id: String,
    pub zone_id: u32,
    pub pump_entity: Option<String>,
    pub main_line_entity: Option<String>,
    pub valve_entity: String,
    pub started_at: DateTime<Utc>,
    pub expected_end_at: DateTime<Utc>,
    pub duration_s: u64,
    /// Each device this shot commanded on, and when. Only these are closed after a restart.
    #[serde(default)]
    pub opened: Vec<(String, DateTime<Utc>)>,
    /// Litres per second, so water that ran before a crash can still be counted. 0 in a row from
    /// before `opened` was kept: which devices were on is then not known.
    #[serde(default)]
    pub flow_lps: f64,
    #[serde(default)]
    pub kind: String,
    /// Its water up to here is in the zone's counters already.
    #[serde(default)]
    pub counted_to: Option<DateTime<Utc>>,
}

/// A water or gas device this controller switched on and has not yet proven off.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenedDevice {
    pub entity_id: String,
    pub room_id: String,
    pub at: DateTime<Utc>,
}

/// One zone in one controller pass: what it saw, decided, and did or would have done.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub at: DateTime<Utc>,
    pub room_id: String,
    pub zone_id: u32,
    pub control_mode: ControlMode,
    /// The engine's inputs; None for a zone with no usable moisture reading.
    pub inputs: Option<crop_steering_engine::ZoneSnapshot>,
    pub phase_before: Phase,
    pub phase: Phase,
    pub p2_threshold: Option<f64>,
    pub fire: bool,
    pub kind: String,
    pub reason: String,
    pub size_pct: f64,
    pub duration_s: u64,
    pub litres: f64,
    pub blocked_by: Option<String>,
    /// "idle" | "held" | "fired" | "would_fire" | "failed"
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShotEvent {
    pub id: String,
    pub room_id: String,
    pub zone_id: u32,
    pub zone_name: String,
    pub at: DateTime<Utc>,
    pub phase: Phase,
    pub kind: String,
    pub status: String, // "completed" | "held" | "aborted" | "test"
    pub reason: String,
    pub size_pct: f64,
    pub duration_s: u64,
    pub commanded_l: f64,
    pub metered_l: Option<f64>,
    pub flow_verdict: FlowVerdict,
    pub vwc_before: Option<f64>,
    pub vwc_after: Option<f64>,
    pub ec_before: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetrySample {
    pub id: i64,
    pub room_id: String,
    pub zone_id: u32,
    pub at: DateTime<Utc>,
    pub vwc: Option<f64>,
    pub ec: Option<f64>,
    pub feed_ec: Option<f64>,
    pub phase: Phase,
    pub lights_on: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRecord {
    pub id: String,
    pub code: String,
    pub severity: AlertSeverity,
    pub room_id: Option<String>,
    pub zone_id: Option<u32>,
    pub title: String,
    pub message: String,
    pub active: bool,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    /// When it last went out as a notification.
    #[serde(default)]
    pub pushed_at: Option<DateTime<Utc>>,
    /// A person took it down. The same alert stays quiet for a while.
    #[serde(default)]
    pub dismissed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub room_id: Option<String>,
    pub metric: String, // "vwc_low" | "ec_high" | "tank_low" | "ph_high" | "ph_low"
    pub threshold: f64,
    pub severity: AlertSeverity,
    pub cooldown_min: u64,
    pub notify_target: Option<String>,
    pub last_fired_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrowRun {
    pub id: String,
    pub room_id: String,
    pub name: String,
    pub cultivar: String,
    pub substrate: SubstrateProfile,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub total_days: u32,
    pub avg_vwc: f64,
    pub avg_ec: f64,
    pub avg_dryback_pct: f64,
    pub total_water_l: f64,
    pub notes: String,
    #[serde(default)]
    pub is_golden: bool,
    /// 24h reference curve `(HH:MM, vwc, ec)` for Golden-Run ghost overlay.
    #[serde(default)]
    pub reference_curve: Vec<(String, f64, f64)>,
}

/// Manual handheld runoff & probe spot-check logged from Floor Mode.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpotCheckRecord {
    pub id: String,
    pub room_id: String,
    pub zone_id: u32,
    pub zone_name: String,
    pub at: DateTime<Utc>,
    pub runoff_ph: Option<f64>,
    pub runoff_ec: Option<f64>,
    pub runoff_pct: Option<f64>,
    pub inline_ec_at_time: Option<f64>,
    pub drift_ec: Option<f64>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrowPlanStage {
    pub name: String,
    pub start_day: u32,
    pub end_day: u32,
    pub steering: SteeringMode,
    pub p1_target: f64,
    pub p2_threshold: f64,
    pub dryback_target: f64,
    pub ec_target_p2: f64,
    pub p2_shot_size: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrowPlan {
    pub id: String,
    pub room_id: String,
    pub name: String,
    pub substrate: SubstrateProfile,
    pub armed: bool,
    pub stages: Vec<GrowPlanStage>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DosingPump {
    pub id: String,
    pub room_id: String,
    pub name: String,
    pub product: String,
    pub volume_entity: Option<String>,
    pub start_entity: Option<String>,
    #[serde(default)]
    pub power_entity: Option<String>,
    #[serde(default)]
    pub prime_active: bool,
    /// Optional recipe role: "balance" | "core" | "bloom" | "grow" | "fade" | "cleanse" | "ph_up" | "ph_down"
    #[serde(default)]
    pub recipe_role: Option<String>,
    /// Default batch dose volume (mL) for this pump during a full tank refill batch.
    #[serde(default)]
    pub batch_ml: f64,
    pub calibrated_ml_per_s: f64,
    pub stock_remaining_l: f64,
    pub stock_capacity_l: f64,
    pub target_ml_per_100l: f64,
    pub last_dose_at: Option<DateTime<Utc>>,
    #[serde(flatten)]
    pub setup: DosingPumpSetup,
}

/// What a live dose needs to know about a pump. A pump with a gap here is refused, never guessed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DosingPumpSetup {
    /// Reads on (or a status starting with `dosing_prefix`) while the pump's motor runs.
    #[serde(default)]
    pub dosing_entity: Option<String>,
    #[serde(default)]
    pub dosing_prefix: Option<String>,
    /// The pump's own flow number; wins over `calibrated_ml_per_s`.
    #[serde(default)]
    pub flow_entity: Option<String>,
    /// The most one dose may ask for, in mL.
    #[serde(default)]
    pub max_ml: Option<f64>,
    /// The most this pump may give in one local day, in mL. None: no daily limit.
    #[serde(default)]
    pub max_daily_ml: Option<f64>,
    /// Put the volume number back after a dose (firmware may keep its batch recipe there).
    #[serde(default = "default_true")]
    pub restore_volume: bool,
    #[serde(default)]
    pub calibrated_at: Option<DateTime<Utc>>,
    /// Refuse a dose on a calibration older than this. None: no age limit.
    #[serde(default)]
    pub calibration_max_age_days: Option<u32>,
}

impl Default for DosingPumpSetup {
    fn default() -> Self {
        Self {
            dosing_entity: None,
            dosing_prefix: None,
            flow_entity: None,
            max_ml: None,
            max_daily_ml: None,
            restore_volume: true,
            calibrated_at: None,
            calibration_max_age_days: None,
        }
    }
}

/// A dosing or manifold run, saved before anything moves and cleared only once all of it reads
/// off, so a crash, a cancelled request or a panic can always be closed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveSequenceRecord {
    pub id: String,
    pub room_id: String,
    pub kind: String,
    pub label: String,
    pub started_at: DateTime<Utc>,
    /// A manual valve or pump is switched off at this time.
    #[serde(default)]
    pub deadline_at: Option<DateTime<Utc>>,
    /// The process that wrote it.
    #[serde(default)]
    pub boot_id: String,
    /// Everything it may switch on, in the order it is switched off.
    #[serde(default)]
    pub off: Vec<String>,
    /// What it did switch on and has not proven off. None in a record of an old version: all of `off`.
    #[serde(default)]
    pub opened: Option<Vec<String>>,
    /// Rooms whose watering it holds.
    #[serde(default)]
    pub held_rooms: Vec<String>,
    #[serde(default)]
    pub watering_at_start: bool,
    #[serde(default)]
    pub restore: Vec<VolumeRestore>,
    /// What did not read off.
    #[serde(default)]
    pub left: Vec<String>,
    #[serde(default)]
    pub alerted_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub solenoid: Option<String>,
    #[serde(default)]
    pub zone_id: Option<u32>,
}

/// A pump's volume number to put back after a dose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VolumeRestore {
    pub entity_id: String,
    pub value_ml: f64,
    pub pump_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoseEntry {
    pub at: DateTime<Utc>,
    pub run_id: String,
    pub pump_id: String,
    pub pump_name: String,
    pub ml: f64,
    /// None: how much went in is not known.
    pub given_ml: Option<f64>,
    pub result: String,
}

/// A room's dosing record: what went in, pH auto-correct's limits and lock, and the mix check.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DosingLedger {
    /// Newest first.
    #[serde(default)]
    pub doses: Vec<DoseEntry>,
    #[serde(default)]
    pub ph: PhLedger,
    #[serde(default)]
    pub mix: Option<MixCheck>,
    #[serde(default)]
    pub remind_reads: u32,
    #[serde(default)]
    pub remind_read_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub reminded_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PhLedger {
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub doses: u32,
    /// Why pH auto-correct is locked. A person or a new fill unlocks it.
    #[serde(default)]
    pub latch: Option<String>,
    #[serde(default)]
    pub latch_fill: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_way: Option<String>,
    #[serde(default)]
    pub last_done_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub told: Option<String>,
    #[serde(default)]
    pub watch_last: Option<f64>,
    #[serde(default)]
    pub watch_side: Option<String>,
    #[serde(default)]
    pub watch_since: Option<DateTime<Utc>>,
    #[serde(default)]
    pub watch_read_at: Option<DateTime<Utc>>,
}

/// A finished batch's tank, read once its mix has settled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixCheck {
    pub batch_at: DateTime<Utc>,
    pub due: DateTime<Utc>,
    /// None until judged, then "good", "off target" or "not read".
    #[serde(default)]
    pub verdict: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeLogEntry {
    pub id: String,
    pub room_id: Option<String>,
    pub zone_id: Option<u32>,
    pub actor: String,
    pub summary: String,
    pub entity_type: String, // "zone_params" | "room" | "timer" | "plan"
    pub before_json: String,
    pub after_json: String,
    pub reverted: bool,
    pub created_at: DateTime<Utc>,
}

fn default_ai_url() -> String {
    "https://api.anthropic.com/v1/messages".into()
}
fn default_ai_model() -> String {
    "claude-sonnet-4-20250514".into()
}
fn default_ai_budget() -> u32 {
    250
}
fn default_ai_provider() -> String {
    "deterministic".into()
}
fn default_ai_budget_usd() -> f64 {
    2.0
}
fn default_ai_conf() -> f64 {
    0.70
}
fn default_ai_strict_conf() -> f64 {
    0.85
}
fn default_ai_dry_run() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub demo_mode: bool,
    pub ha_url: String,
    pub ha_token_configured: bool,
    pub poll_interval_s: u64,
    pub unit_volume: String, // "L" | "mL/plant"
    #[serde(default)]
    pub webhook_url: String,
    #[serde(default)]
    pub ai_enabled: bool,
    /// "deterministic" | "anthropic" | "openai_compatible"
    #[serde(default = "default_ai_provider")]
    pub ai_provider: String,
    /// When true, AI judges run, log decisions as "would_act", and never mutate setpoints or phases.
    #[serde(default = "default_ai_dry_run")]
    pub ai_dry_run: bool,
    #[serde(default = "default_ai_url")]
    pub ai_api_url: String,
    #[serde(default = "default_ai_model")]
    pub ai_model: String,
    #[serde(default = "default_ai_budget")]
    pub ai_daily_budget_calls: u32,
    #[serde(default)]
    pub ai_calls_today: u32,
    #[serde(default = "default_ai_budget_usd")]
    pub ai_daily_budget_usd: f64,
    #[serde(default)]
    pub ai_spend_today_usd: f64,
    #[serde(default = "default_ai_conf")]
    pub ai_confidence_min: f64,
    #[serde(default = "default_ai_strict_conf")]
    pub ai_strict_confidence_min: f64,
    #[serde(default)]
    pub ai_strict_gate_active: bool,
    /// The UTC date the two usage counters belong to.
    #[serde(default)]
    pub ai_usage_day: String,
    #[serde(default)]
    pub ai_key_configured: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            demo_mode: true,
            ha_url: "http://homeassistant.local:8123".into(),
            ha_token_configured: false,
            poll_interval_s: 15,
            unit_volume: "L".into(),
            webhook_url: String::new(),
            ai_enabled: true,
            ai_provider: default_ai_provider(),
            ai_dry_run: true,
            ai_api_url: default_ai_url(),
            ai_model: default_ai_model(),
            ai_daily_budget_calls: default_ai_budget(),
            ai_calls_today: 0,
            ai_daily_budget_usd: default_ai_budget_usd(),
            ai_spend_today_usd: 0.0,
            ai_confidence_min: default_ai_conf(),
            ai_strict_confidence_min: default_ai_strict_conf(),
            ai_strict_gate_active: false,
            ai_usage_day: String::new(),
            ai_key_configured: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomBundle {
    pub room: Room,
    pub zones: Vec<Zone>,
    pub timers: Vec<TimerProgram>,
    pub plan: Option<GrowPlan>,
    pub dosing_pumps: Vec<DosingPump>,
}

// ---- Strain Recipe Library (Hourly per Day × Full Environment & Steering Control) ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HourlySetpoint {
    pub hour: u8, // 0..=23
    pub lights_on: bool,
    pub ppfd: f64,
    pub temp_c: f64,
    pub rh_pct: f64,
    pub vpd_kpa: f64,
    pub co2_ppm: f64,
    pub feed_ec: f64,
    pub feed_ph: f64,
    pub p1_target_vwc: f64,
    pub p2_threshold_vwc: f64,
    pub dryback_target_pct: f64,
    pub pore_ec_target: f64,
    pub p2_shot_size_pct: f64,
    pub steering_mode: SteeringMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecipeStage {
    pub id: String,
    pub name: String,
    pub start_day: u32,
    pub end_day: u32,
    pub steering_mode: SteeringMode,
    pub lights_on_hour: u8,
    pub lights_off_hour: u8,
    pub sunrise_ramp_h: u8,
    pub sunset_ramp_h: u8,
    pub day_temp_c: f64,
    pub night_temp_c: f64,
    pub day_rh_pct: f64,
    pub night_rh_pct: f64,
    pub day_vpd_kpa: f64,
    pub night_vpd_kpa: f64,
    pub day_co2_ppm: f64,
    pub night_co2_ppm: f64,
    pub target_ppfd: f64,
    pub feed_ec: f64,
    pub feed_ph: f64,
    pub p1_target_vwc: f64,
    pub p2_threshold_vwc: f64,
    pub dryback_target_pct: f64,
    pub pore_ec_target: f64,
    pub p2_shot_size_pct: f64,
    #[serde(default)]
    pub athena_formula_note: String,
    /// Full 24-hour (`0..=23`) setpoint schedule for every day in this stage.
    #[serde(default)]
    pub hourly_profile: Vec<HourlySetpoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DayHourlyOverride {
    pub day: u32,
    #[serde(default)]
    pub note: String,
    pub hours: Vec<HourlySetpoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrainRecipe {
    pub id: String,
    pub strain: String,
    pub breeder_or_lineage: String,
    pub archetype: String,
    pub substrate: SubstrateProfile,
    pub total_days: u32,
    pub athena_line: String,
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub stages: Vec<RecipeStage>,
    #[serde(default)]
    pub day_overrides: Vec<DayHourlyOverride>,
    pub updated_at: DateTime<Utc>,
}
