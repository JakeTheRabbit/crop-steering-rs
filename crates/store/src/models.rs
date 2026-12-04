use chrono::{DateTime, Utc};
use crop_steering_engine::{
    AlertSeverity, FlowVerdict, Phase, SafetyLabel, SteeringMode, SubstrateProfile, TimerProgram,
    WaitingCondition, ZoneParams,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IrrigationMode {
    #[default]
    Steering,
    Timer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareMapping {
    pub pump_entity: Option<String>,
    pub main_line_entity: Option<String>,
    pub waste_valve_entity: Option<String>,
    pub feed_ec_entity: Option<String>,
    pub feed_ph_entity: Option<String>,
    pub tank_level_entity: Option<String>,
    pub flow_meter_entity: Option<String>,
    pub lights_entity: Option<String>,
    pub air_temp_entity: Option<String>,
    pub humidity_entity: Option<String>,
    pub external_hold_entities: Vec<String>,
}

impl Default for HardwareMapping {
    fn default() -> Self {
        Self {
            pump_entity: None,
            main_line_entity: None,
            waste_valve_entity: None,
            feed_ec_entity: None,
            feed_ph_entity: None,
            tank_level_entity: None,
            flow_meter_entity: None,
            lights_entity: None,
            air_temp_entity: None,
            humidity_entity: None,
            external_hold_entities: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
}

impl Default for RoomEnvironment {
    fn default() -> Self {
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
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub id: String,
    pub name: String,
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
    pub hardware: HardwareMapping,
    pub env: RoomEnvironment,
    pub last_heartbeat: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZoneProbeMapping {
    pub entity_id: String,
    pub kind: String, // "vwc" | "ec" | "temp"
    pub offset: f64,
    pub last_value: Option<f64>,
    pub healthy: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZoneLiveState {
    pub phase: Phase,
    pub vwc: Option<f64>,
    pub ec: Option<f64>,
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
}

impl Default for ZoneLiveState {
    fn default() -> Self {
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
    pub probes: Vec<ZoneProbeMapping>,
    pub params: ZoneParams,
    pub live: ZoneLiveState,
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
    pub calibrated_ml_per_s: f64,
    pub stock_remaining_l: f64,
    pub stock_capacity_l: f64,
    pub target_ml_per_100l: f64,
    pub last_dose_at: Option<DateTime<Utc>>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub demo_mode: bool,
    pub ha_url: String,
    pub ha_token_configured: bool,
    pub poll_interval_s: u64,
    pub unit_volume: String, // "L" | "mL/plant"
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            demo_mode: true,
            ha_url: "http://homeassistant.local:8123".into(),
            ha_token_configured: false,
            poll_interval_s: 15,
            unit_volume: "L".into(),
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
