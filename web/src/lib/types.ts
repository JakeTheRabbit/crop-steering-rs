export type Phase = "P0" | "P1" | "P2" | "P3";
export type P2Mode = "moisture" | "timed" | "timed_guarded";
export type SteeringMode = "vegetative" | "generative";
export type SubstrateProfile = "generic" | "rockwool" | "coco";
export type RoomType = "flower" | "veg" | "propagation" | "dry_cure";
export type IrrigationMode = "steering" | "timer";
export type AlertSeverity = "info" | "warning" | "critical";
export type SafetyLabel =
  | "safe"
  | "ec_unknown"
  | "approaching_saturation"
  | "approaching_ec_limit"
  | "over_saturated"
  | "ec_limit_exceeded";

export interface TwoPointCalibration {
  low_reference: number;
  low_measured: number;
  high_reference: number;
  high_measured: number;
  slope: number;
  offset: number;
  valid: boolean;
  note: string;
}

export interface SetpointSuggestion {
  field_capacity: number;
  p1_target: number;
  p2_threshold: number;
  confidence: number;
  detected_vmax: number | null;
  rationale: string;
  changed: boolean;
}

export interface HardwareMapping {
  sump_power_entity?: string | null;
  other_controller_switch_entity?: string | null;
  pump_entity: string | null;
  pump_power_switch_entity?: string | null;
  pump_power_sensor_entity?: string | null;
  main_line_entity: string | null;
  recirc_valve_entity?: string | null;
  manifold_intake_entity?: string | null;
  fill_valve_entity?: string | null;
  full_sensor_entity?: string | null;
  flush_valve_entity?: string | null;
  waste_valve_entity: string | null;
  feed_ec_entity: string | null;
  feed_ph_entity: string | null;
  feed_water_temp_entity?: string | null;
  tank_level_entity: string | null;
  ultrasonic_tank_entity?: string | null;
  flow_meter_entity: string | null;
  leak_sensor_entity?: string | null;
  lights_entity: string | null;
  air_temp_entity: string | null;
  humidity_entity: string | null;
  external_hold_entities: string[];
  watchdog_helper_entity?: string | null;
  keep_on_entities?: string[];
  zigbee_bridge_entity?: string | null;
  // Extended Environmental Sensors (HA)
  leaf_temp_entity?: string | null;
  root_temp_entity?: string | null;
  co2_entity?: string | null;
  co2_secondary_entity?: string | null;
  ppfd_entity?: string | null;
  dli_entity?: string | null;
  air_velocity_entity?: string | null;
  vpd_entity?: string | null;
  leaf_vpd_entity?: string | null;
  dew_point_entity?: string | null;
  // Extended Environmental Actuators (HA)
  ac_climate_entity?: string | null;
  heater_entity?: string | null;
  dehumidifier_1_entity?: string | null;
  dehumidifier_2_entity?: string | null;
  humidifier_entity?: string | null;
  co2_valve_entity?: string | null;
  ceiling_vent_entity?: string | null;
  exhaust_fan_entity?: string | null;
  intake_fan_entity?: string | null;
  circ_fan_entity?: string | null;
  light_dimmer_entity?: string | null;
}

export interface ManifoldConfig {
  mix_min_watts: number;
  recirc_premix_s: number;
  stabilize_between_pumps_s: number;
  recirc_postmix_s: number;
  flush_duration_s: number;
  fill_timeout_min: number;
  manifold_max_run_min: number;
  auto_refill_enabled: boolean;
  auto_ph_correct_enabled: boolean;
  ph_target_low: number;
  ph_target_high: number;
  ec_min_for_ph_correct: number;
  double_dose_max_ec: number;
  max_ph_attempts: number;
  batch_recipe_stage: string;
  ultrasonic_full_mm: number;
  ultrasonic_empty_mm: number;
}

export interface SequenceLogEntry {
  id: string;
  at: string;
  action: string;
  outcome: "ok" | "aborted" | "blocked" | string;
  steps: string[];
}

export interface ManifoldState {
  pump_power_on: boolean;
  pump_master_on: boolean;
  pump_watts: number;
  recirc_valve_on: boolean;
  manifold_intake_on: boolean;
  main_line_on: boolean;
  fill_valve_on: boolean;
  waste_valve_on: boolean;
  flush_valve_on: boolean;
  tank_full_sensor: boolean;
  leak_detected: boolean;
  zone_valves_on: number[];
  zone_flush_valves_on: number[];
  tank_last_filled: string | null;
  active_sequence: string | null;
  sequence_log: SequenceLogEntry[];
}

export interface RoomEnvironment {
  air_temp_c: number | null;
  humidity_pct: number | null;
  vpd_kpa: number | null;
  feed_ec: number | null;
  feed_ph: number | null;
  tank_level_pct: number | null;
  tank_litres: number | null;
  tank_capacity_l: number;
  lights_on: boolean;
  // Extended Environmental Readings
  leaf_temp_c?: number | null;
  root_temp_c?: number | null;
  leaf_vpd_kpa?: number | null;
  dew_point_c?: number | null;
  co2_ppm?: number | null;
  ppfd_umol?: number | null;
  dli_mol?: number | null;
  air_velocity_ms?: number | null;
  // Live Actuator Feedback
  ac_mode?: string;
  ac_setpoint_c?: number | null;
  ac_pid_output_pct?: number;
  dehu_1_on?: boolean;
  dehu_2_on?: boolean;
  humidifier_on?: boolean;
  co2_injecting?: boolean;
  exhaust_fan_pct?: number;
  intake_fan_pct?: number;
  circ_fan_pct?: number;
  light_dimmer_pct?: number;
  feed_water_temp_c?: number | null;
  ultrasonic_mm?: number | null;
  mold_risk_pct?: number | null;
  ceiling_vent_on?: boolean;
  low_co2_dimmed?: boolean;
  co2_tank_empty_warn?: boolean;
  zigbee_bridge_online?: boolean | null;
}

export interface ClimateControlConfig {
  enabled: boolean;
  follow_recipe_id: string | null;
  target_temp_c: number;
  target_rh_pct: number;
  target_vpd_kpa: number;
  target_co2_ppm: number;
  target_ppfd: number;
  target_air_velocity_ms: number;
  leaf_temp_offset_c: number;
  max_fixture_ppfd: number;
  ac_kp: number;
  ac_ki: number;
  ac_kd: number;
  temp_deadband_c: number;
  rh_deadband_pct: number;
  co2_deadband_ppm: number;
  min_ac_cycle_min: number;
  co2_exhaust_interlock: boolean;
  max_co2_safety_ppm: number;
  high_temp_dim_c: number;
  high_temp_cutoff_c: number;
  exhaust_min_pct: number;
  exhaust_max_pct: number;
  intake_ratio: number;
  night_vent_enabled: boolean;
  low_co2_dim_enabled?: boolean;
  low_co2_threshold_ppm?: number;
  low_co2_dim_pct?: number;
  co2_max_run_min?: number;
  acclimation_enabled?: boolean;
  acclimation_start_pct?: number;
  acclimation_end_pct?: number;
  acclimation_days?: number;
  dry_temp_min_c?: number;
  dry_temp_max_c?: number;
  dry_rh_min_pct?: number;
  dry_rh_max_pct?: number;
  pid_integral?: number;
  pid_prev_error?: number;
  last_decision_reasons?: string[];
}

export interface ManualClimateCommand {
  ac_mode?: string;
  ac_setpoint_c?: number;
  dehu_1_on?: boolean;
  dehu_2_on?: boolean;
  humidifier_on?: boolean;
  co2_injecting?: boolean;
  exhaust_fan_pct?: number;
  intake_fan_pct?: number;
  circ_fan_pct?: number;
  lights_on?: boolean;
  light_dimmer_pct?: number;
}

export interface HaClimateDiscoveryReport {
  scanned_count: number;
  matched_count: number;
  suggested: HardwareMapping;
  candidates: HaEntity[];
}

export interface HourlySetpoint {
  hour: number;
  lights_on: boolean;
  ppfd: number;
  temp_c: number;
  rh_pct: number;
  vpd_kpa: number;
  co2_ppm: number;
  feed_ec: number;
  feed_ph: number;
  p1_target_vwc: number;
  p2_threshold_vwc: number;
  dryback_target_pct: number;
  pore_ec_target: number;
  p2_shot_size_pct: number;
  steering_mode: SteeringMode;
}

export interface RecipeStage {
  id: string;
  name: string;
  start_day: number;
  end_day: number;
  steering_mode: SteeringMode;
  lights_on_hour: number;
  lights_off_hour: number;
  sunrise_ramp_h: number;
  sunset_ramp_h: number;
  day_temp_c: number;
  night_temp_c: number;
  day_rh_pct: number;
  night_rh_pct: number;
  day_vpd_kpa: number;
  night_vpd_kpa: number;
  day_co2_ppm: number;
  night_co2_ppm: number;
  target_ppfd: number;
  feed_ec: number;
  feed_ph: number;
  p1_target_vwc: number;
  p2_threshold_vwc: number;
  dryback_target_pct: number;
  pore_ec_target: number;
  p2_shot_size_pct: number;
  athena_formula_note: string;
  hourly_profile: HourlySetpoint[];
}

export interface DayHourlyOverride {
  day: number;
  note: string;
  hours: HourlySetpoint[];
}

export interface StrainRecipe {
  id: string;
  strain: string;
  breeder_or_lineage: string;
  archetype: string;
  substrate: SubstrateProfile;
  total_days: number;
  athena_line: string;
  description: string;
  tags: string[];
  stages: RecipeStage[];
  day_overrides: DayHourlyOverride[];
  updated_at: string;
}

export interface AiPowers {
  advance_phase: boolean;
  ramp_control: boolean;
  set_probe_aside: boolean;
  ec_mode: boolean;
  nudge_setpoints: boolean;
  plan_catch_up: boolean;
  set_targets_from_achievable: boolean;
  tune_shot_sizes: boolean;
}

export interface AiDecision {
  id: string;
  at: string;
  room_id: string;
  zone_id: number | null;
  zone_name: string | null;
  judge: string;
  power: string | null;
  provider: string;
  verdict: string;
  confidence: number;
  dual_agreed: boolean;
  reasoning: string;
  outcome: string;
  proposed_changes: Record<string, unknown>;
  applied_change_id: string | null;
  cost_usd: number;
}

export interface AiCycleReport {
  room_id: string;
  provider: string;
  dry_run: boolean;
  acted_count: number;
  would_act_count: number;
  refused_count: number;
  decisions: AiDecision[];
  calls_used_today: number;
  spend_today_usd: number;
}

export interface AiAskAnswer {
  provider: string;
  room_id: string;
  question: string;
  answer: string;
  facts_used: string[];
  cost_usd: number;
}

export type ControlMode = "shadow" | "live";

export interface RawPoint {
  ts: number;
  value: number | null;
}

export interface SumpStatus {
  checked_at: string | null;
  running: boolean | null;
  last_run_at: string | null;
  runs_today: number;
  litres_per_run: number | null;
  litres_per_run_source: string;
  /** "learning", "unresolvable", or the runoff percentage. */
  estimate: number | string | null;
}

export interface RoomRuntime {
  last_pass_at: string | null;
  control_note: string;
  /** The grow-day this controller saw begin: a room goes live only on such a day. */
  day_seen_from_start?: string | null;
  sump: SumpStatus;
}

export interface RunoffResponse {
  sump_power_entity: string | null;
  sump: SumpStatus | null;
}

/** One pass's decision for one zone. */
export interface DecisionRecord {
  at: string;
  room_id: string;
  zone_id: number;
  control_mode: ControlMode;
  phase_before: Phase;
  phase: Phase;
  fire: boolean;
  kind: string;
  reason: string;
  size_pct: number;
  duration_s: number;
  litres: number;
  blocked_by: string | null;
  outcome: "idle" | "held" | "fired" | "would_fire" | "failed";
}

export interface ServerStatus {
  version: string;
  demo_mode: boolean;
  shadow: boolean;
  backend_connected: boolean;
  backend_problem: string | null;
  now: string;
}

export interface Room {
  id: string;
  name: string;
  room_type?: RoomType;
  active: boolean;
  watering_enabled: boolean;
  hardware_fault_latch: string | null;
  dosing_hold: boolean;
  substrate: SubstrateProfile;
  steering_mode: SteeringMode;
  grow_stage: string;
  grow_day: number;
  grow_total_days: number;
  lights_on_hour: number;
  lights_off_hour: number;
  tz_offset_minutes?: number;
  max_shot_duration_s: number;
  pump_prime_s: number;
  main_line_lead_s: number;
  feed_ph_min: number;
  feed_ph_max: number;
  feed_ec_min: number;
  feed_ec_max: number;
  tank_min_pct: number;
  max_concurrent_zones: number;
  max_flow_lph: number | null;
  notify_targets?: string[];
  feed_ph_cal?: TwoPointCalibration | null;
  feed_ec_cal?: TwoPointCalibration | null;
  ai_powers?: AiPowers;
  ai_paused_until?: string | null;
  climate?: ClimateControlConfig;
  manifold?: ManifoldConfig;
  manifold_state?: ManifoldState;
  hardware: HardwareMapping;
  env: RoomEnvironment;
  last_heartbeat: string;
  timezone?: string;
  control_mode?: ControlMode;
  runtime?: RoomRuntime;
}

export interface ZoneParams {
  p1_target: number;
  p2_threshold: number;
  p2_shot_size: number;
  p1_initial: number;
  p1_incr: number;
  p1_max_shots: number;
  p1_time_between_min: number;
  dryback_target: number;
  p0_max_wait_min: number;
  ec_target_p0: number;
  ec_target_p1: number;
  ec_target_p2: number;
  p3_emergency_floor: number;
  p3_emergency_shot: number;
  max_daily_volume: number;
  field_capacity: number;
  max_ec: number;
  stacking_on: boolean;
  watchdog_hours: number;
  p2_min_interval_min: number;
  min_daily_volume: number;
  p1_min_shots: number;
  drown_ceiling: number;
  min_floor_finish_h: number;
  p3_time_between_min: number | null;
  p1_rise_pts: number;
  p1_max_extra_shots: number;
  p1_stall_shots: number;
  p1_stall_band: number;
  p0_additional_dryback: number;
  p2_time_between_min: number;
  p3_hold: boolean;
  p3_dryback_target: number | null;
  ec_settle_min: number;
  p0_ec_flush_ratio: number;
  p0_ec_flush_shot: number;
  ec_adjust_up: [number, number][];
  ec_adjust_down: [number, number][];
  p0_min_wait_min: number;
  p0_stall_exit: boolean;
  ec_flush_target: number;
  p2_dilute_ratio: number;
  p2_mode: P2Mode;
  p2_timed_interval_min: number;
  p2_timed_shot_size: number;
  p2_timed_first_h: number;
  p2_end_h_before_off: number;
}

export interface WaitingCondition {
  rule: string;
  shot: boolean;
  to?: Phase;
  metric?: string;
  op?: string;
  value?: number;
  now?: number;
  in_min?: number;
  shots_left?: number;
  summary?: string;
}

export interface ZoneProbeMapping {
  entity_id: string;
  kind: string;
  offset: number;
  last_value: number | null;
  healthy: boolean;
  note: string | null;
}

export interface ZoneLiveState {
  phase: Phase;
  /** The room's average steers the zone, and `own_vwc` and `own_ec` are its own probes. */
  room_avg?: boolean;
  own_vwc?: number | null;
  own_ec?: number | null;
  vwc: number | null;
  ec: number | null;
  ec_settled: number | null;
  root_temp_c: number | null;
  peak_vwc: number;
  dryback_pct: number;
  dryback_rate: number;
  daily_vol_l: number;
  shot_count_today: number;
  p1_shot_count: number;
  p1_reached: boolean;
  p1_extra_shots: number;
  phase_minutes: number;
  minutes_since_shot: number;
  last_shot_at: string | null;
  /** True while last_shot_at only marks when watching began, not a real shot. */
  last_shot_is_anchor?: boolean;
  safety: SafetyLabel;
  status_label: string;
  last_reason: string;
  blocked_by: string | null;
  blind_fallback_zone: number | null;
  waiting_for: WaitingCondition[];
  next_shot_pct: number;
  next_shot_l: number;
  next_shot_s: number;
  valve_open: boolean;
  backed_up?: boolean;
  /** Moisture readings with their times, oldest first. */
  vwc_window?: [string, number][];
  last_suggestion?: SetpointSuggestion | null;
}

export interface Zone {
  id: number;
  room_id: string;
  name: string;
  enabled: boolean;
  manual_override: boolean;
  irrigation_mode: IrrigationMode;
  plant_count: number;
  substrate_l_per_plant: number;
  drippers_per_plant: number;
  dripper_flow_lph: number;
  valve_entity: string | null;
  flush_valve_entity?: string | null;
  probes: ZoneProbeMapping[];
  params: ZoneParams;
  live: ZoneLiveState;
}

export interface ShotEvent {
  id: string;
  room_id: string;
  zone_id: number;
  zone_name: string;
  at: string;
  phase: Phase;
  kind: string;
  status: string;
  reason: string;
  size_pct: number;
  duration_s: number;
  commanded_l: number;
  metered_l: number | null;
  flow_verdict: "ok" | "low" | "high" | "unmetered";
  vwc_before: number | null;
  vwc_after: number | null;
  ec_before: number | null;
}

export interface TelemetrySample {
  id: number;
  room_id: string;
  zone_id: number;
  at: string;
  vwc: number | null;
  ec: number | null;
  feed_ec: number | null;
  phase: Phase;
  lights_on: boolean;
}

export interface AlertRecord {
  id: string;
  code: string;
  severity: AlertSeverity;
  room_id: string | null;
  zone_id: number | null;
  title: string;
  message: string;
  active: boolean;
  created_at: string;
  resolved_at: string | null;
}

export interface AlertRule {
  id: string;
  name: string;
  enabled: boolean;
  room_id: string | null;
  metric: "vwc_low" | "ec_high" | "tank_low" | "ph_high" | "ph_low" | string;
  threshold: number;
  severity: AlertSeverity;
  cooldown_min: number;
  notify_target: string | null;
  last_fired_at: string | null;
}

export interface ErrorCodeInfo {
  code: string;
  category: string;
  title: string;
  severity: AlertSeverity;
  summary: string;
  action: string;
}

export interface GrowRun {
  id: string;
  room_id: string;
  name: string;
  cultivar: string;
  substrate: SubstrateProfile;
  started_at: string;
  ended_at: string | null;
  total_days: number;
  avg_vwc: number;
  avg_ec: number;
  avg_dryback_pct: number;
  total_water_l: number;
  notes: string;
  is_golden?: boolean;
  reference_curve?: [string, number, number][];
}

export interface TwinPoint {
  step_index: number;
  label: string;
  lights_on: boolean;
  actual_vwc: number | null;
  actual_ec: number | null;
  sim_vwc: number;
  sim_ec: number;
  sim_phase: Phase;
  sim_shot_l: number;
}

export interface TwinSummary {
  sim_shots: number;
  sim_daily_vol_l: number;
  sim_ml_per_plant: number;
  sim_overnight_dryback_pct: number;
  sim_end_vwc: number;
  sim_end_ec: number;
  hit_daily_cap: boolean;
  hit_rescue_floor: boolean;
  triggered_ec_flush: boolean;
  warnings: string[];
}

export interface TwinResult {
  points: TwinPoint[];
  baseline: TwinSummary;
  proposed: TwinSummary;
}

export type RadarSeverity = "healthy" | "watch" | "critical";

export interface RadarFinding {
  kind: string;
  severity: RadarSeverity;
  title: string;
  detail: string;
}

export interface MassBalanceEstimate {
  estimated_runoff_pct: number;
  salt_in_g_est: number;
  salt_out_g_est: number;
  net_salt_balance_g: number;
  status: "stacking" | "balanced" | "leaching" | string;
}

export interface ZoneHealthRadar {
  zone_id: number;
  zone_name: string;
  health_score: number;
  status: RadarSeverity;
  findings: RadarFinding[];
  mass_balance: MassBalanceEstimate;
}

export interface CatchTestResult {
  measured_ml: number;
  duration_s: number;
  actual_lph: number;
  configured_lph: number;
  variance_pct: number;
  status: "ok" | "clogged" | "oversized" | string;
  note: string;
}

export interface SpotCheckRecord {
  id: string;
  room_id: string;
  zone_id: number;
  zone_name: string;
  at: string;
  runoff_ph: number | null;
  runoff_ec: number | null;
  runoff_pct: number | null;
  inline_ec_at_time: number | null;
  drift_ec: number | null;
  note: string;
}

export interface DrybackStats {
  avg_overnight_dryback_pct: number;
  avg_daytime_dryback_rate_pph: number;
  min_vwc: number;
  max_vwc: number;
  avg_ec: number | null;
  sample_count: number;
}

export interface ZoneAnalyticsRow {
  zone_id: number;
  zone_name: string;
  daily_vol_l: number;
  ml_per_plant: number;
  stats: DrybackStats;
  suggestion: SetpointSuggestion | null;
}

export interface AiAdvisoryReport {
  source: string;
  room_id: string;
  summary: string;
  observations: string[];
  recommendations: string[];
  calls_used_today: number;
  daily_budget: number;
}

export interface TimerProgram {
  id: string;
  room_id: string;
  name: string;
  kind: "one_off" | "recycle" | "simple";
  zones: number[];
  duration_s: number;
  active: boolean;
  window:
    | { kind: "all" }
    | { kind: "lights_on" }
    | { kind: "lights_off" }
    | { kind: "custom"; from: string; to: string };
  sync_time?: string | null;
  interval_min?: number | null;
  frequency_per_day?: number | null;
  start_at?: string | null;
}

export interface PlannedIntent {
  program_id: string;
  program_name: string;
  zone_id: number;
  at: string;
  duration_s: number;
}

export interface GrowPlanStage {
  name: string;
  start_day: number;
  end_day: number;
  steering: SteeringMode;
  p1_target: number;
  p2_threshold: number;
  dryback_target: number;
  ec_target_p2: number;
  p2_shot_size: number;
}

export interface GrowPlan {
  id: string;
  room_id: string;
  name: string;
  substrate: SubstrateProfile;
  armed: boolean;
  stages: GrowPlanStage[];
  updated_at: string;
}

export interface DosingPump {
  id: string;
  room_id: string;
  name: string;
  product: string;
  volume_entity: string | null;
  start_entity: string | null;
  power_entity?: string | null;
  prime_active?: boolean;
  recipe_role?: string | null;
  batch_ml?: number;
  calibrated_ml_per_s: number;
  stock_remaining_l: number;
  stock_capacity_l: number;
  target_ml_per_100l: number;
  last_dose_at: string | null;
  /** Reads on, or a text starting with dosing_prefix, while the pump runs. */
  dosing_entity?: string | null;
  dosing_prefix?: string | null;
  flow_entity?: string | null;
  max_ml?: number | null;
  max_daily_ml?: number | null;
  restore_volume?: boolean;
  calibrated_at?: string | null;
  calibration_max_age_days?: number | null;
}

export interface ChangeLogEntry {
  id: string;
  room_id: string | null;
  zone_id: number | null;
  actor: string;
  summary: string;
  entity_type: string;
  before_json: string;
  after_json: string;
  reverted: boolean;
  created_at: string;
}

export interface GateCheck {
  key: string;
  passed: boolean;
  code: string | null;
  message: string | null;
}

export interface GateReport {
  allowed: boolean;
  blocked_by: string | null;
  code: string | null;
  checks: GateCheck[];
}

export interface RoomBundle {
  room: Room;
  zones: Zone[];
  timers: TimerProgram[];
  plan: GrowPlan | null;
  dosing_pumps: DosingPump[];
}

export interface OverviewResponse {
  demo_mode: boolean;
  /** The server was started with --shadow: no room can go live. */
  shadow?: boolean;
  safety: {
    status: string;
    unsafe_count: number;
    warning_count: number;
    safe_count: number;
  };
  rooms: RoomBundle[];
  active_alerts: AlertRecord[];
  recent_shots: ShotEvent[];
}

export interface ZoneDetailResponse {
  room: Room;
  zone: Zone;
  telemetry: TelemetrySample[];
  shots: ShotEvent[];
  gate_report: GateReport;
  golden_run?: GrowRun | null;
  radar?: ZoneHealthRadar | null;
}

export interface AppSettings {
  demo_mode: boolean;
  ha_url: string;
  ha_token_configured: boolean;
  poll_interval_s: number;
  unit_volume: string;
  webhook_url: string;
  ai_enabled: boolean;
  ai_provider: string;
  ai_dry_run: boolean;
  ai_api_url: string;
  ai_model: string;
  ai_daily_budget_calls: number;
  ai_calls_today: number;
  ai_daily_budget_usd: number;
  ai_spend_today_usd: number;
  ai_confidence_min: number;
  ai_strict_confidence_min: number;
  ai_strict_gate_active: boolean;
  ai_key_configured: boolean;
}

export interface HaEntity {
  entity_id: string;
  state: string;
  unit_of_measurement: string | null;
  friendly_name: string | null;
  last_changed: string | null;
}
