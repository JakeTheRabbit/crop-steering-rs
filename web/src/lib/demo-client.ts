import {
  buildDefaultAthenaRecipes,
  buildStageHourlyProfile,
  calcDewPoint,
  calcDli,
  calcLeafVpd,
  calcVpd,
} from "./athena-recipes";
import type {
  AiAdvisoryReport,
  AiAskAnswer,
  AiCycleReport,
  AiDecision,
  AiPowers,
  AlertRecord,
  AlertRule,
  AppSettings,
  CatchTestResult,
  ChangeLogEntry,
  ClimateControlConfig,
  DosingPump,
  ErrorCodeInfo,
  GrowPlan,
  GrowRun,
  HaClimateDiscoveryReport,
  HaEntity,
  HardwareMapping,
  ManualClimateCommand,
  OverviewResponse,
  PlannedIntent,
  RadarFinding,
  Room,
  RoomBundle,
  ShotEvent,
  SpotCheckRecord,
  StrainRecipe,
  SubstrateProfile,
  TelemetrySample,
  TimerProgram,
  TwinPoint,
  TwinResult,
  TwinSummary,
  TwoPointCalibration,
  Zone,
  ZoneAnalyticsRow,
  ZoneDetailResponse,
  ZoneHealthRadar,
  ZoneParams,
} from "./types";

const BLUEPRINT_YAML = `blueprint:
  name: Crop Steering External Dead-Man Watchdog (CS-617)
  description: Independent Home Assistant second guard for crop-steering-rs.
  domain: automation
  input:
    watchdog_helper:
      name: Active Shot Watchdog Helper
      selector:
        entity:
          domain: input_text
    pump_switch:
      name: Irrigation Pump Switch
      default: ""
      selector:
        entity:
          domain: [switch, input_boolean]
    mainline_valve:
      name: Main-Line Valve
      default: ""
      selector:
        entity:
          domain: [switch, valve, input_boolean]
    zone_valves:
      name: Zone Valves in this Room
      selector:
        entity:
          multiple: true
          domain: [switch, valve, input_boolean]
    grace_seconds:
      name: Grace Margin (seconds)
      default: 60
      selector:
        number: { min: 15, max: 300, unit_of_measurement: s }
mode: restart
trigger:
  - platform: state
    entity_id: !input watchdog_helper
condition:
  - condition: template
    value_template: "{{ trigger.to_state.state not in ['', 'unknown', 'unavailable'] }}"
action:
  - delay:
      seconds: "{{ ((trigger.to_state.state | from_json({})).get('duration_s', 300) | int) + (grace_seconds | int) }}"
  - service: homeassistant.turn_off
    target:
      entity_id: !input zone_valves
  - service: homeassistant.turn_off
    target:
      entity_id: !input mainline_valve
  - service: homeassistant.turn_off
    target:
      entity_id: !input pump_switch
  - service: persistent_notification.create
    data:
      title: "Crop Steering Dead-Man Watchdog Triggered (CS-617)"
      message: "Controller did not close shot in time. Home Assistant closed all valves and pump."`;

const ERROR_CODES: ErrorCodeInfo[] = [
  { code: "CS-101", category: "Probes", title: "Flat moisture reading", severity: "warning", summary: "Moisture reading unchanged for >20 passes; probe may be out of cube or stuck.", action: "Check probe seating and integration history." },
  { code: "CS-102", category: "Probes", title: "Probe with no reading", severity: "warning", summary: "Probe unavailable; zone copies closest healthy sibling or uses 90m blind timer.", action: "Check sensor power and HA entity." },
  { code: "CS-203", category: "Shots held", title: "Invalid maximum shot length", severity: "critical", summary: "Room max shot duration is invalid (<5s); controller refuses to fire fail-closed.", action: "Set valid max_shot_duration_s >= 5." },
  { code: "CS-206", category: "Shots held", title: "EC too high, zone held", severity: "warning", summary: "Pore EC exceeded limit and feed cannot dilute (or table backed up).", action: "Lower feed tank EC or check drainage." },
  { code: "CS-207", category: "Shots held", title: "Dry zone, all shots blocked", severity: "critical", summary: "Zone VWC dropped below rescue floor while shots are blocked.", action: "Inspect kill switch, feed bands, tank level, and fault latch." },
  { code: "CS-301", category: "Pumps & valves", title: "Hardware fault latch", severity: "critical", summary: "A pump or valve failed readback; room latched OFF until verified.", action: "Verify hardware is physically OFF, fix switch, clear latch." },
  { code: "CS-308", category: "Pumps & valves", title: "Interrupted shot, hardware on", severity: "critical", summary: "Controller restarted with an active shot still ON; forced OFF and latched.", action: "Verify room plumbing and clear CS-301 latch." },
  { code: "CS-310", category: "Pumps & valves", title: "Table drain blocked", severity: "critical", summary: "Moisture rose without irrigation — table drainage appears backed up.", action: "Inspect drain lines and sump immediately." },
  { code: "CS-316", category: "Pumps & valves", title: "Waste valve not closed", severity: "warning", summary: "Tank waste valve reads open; irrigation held.", action: "Close waste valve." },
  { code: "CS-317", category: "Pumps & valves", title: "Pump runs with every valve shut", severity: "warning", summary: "Pump reads ON while all zone valves are closed.", action: "Check pump relay and pressure switch." },
  { code: "CS-318", category: "Pumps & valves", title: "Less water than expected", severity: "warning", summary: "Flow meter recorded <80% of commanded litres.", action: "Check filter, pump prime, or manual shutoff valve." },
  { code: "CS-321", category: "Pumps & valves", title: "Sump water leak", severity: "critical", summary: "The mapped leak sensor at the sump or on the floor reads wet.", action: "Find and repair the leak, dry the sensor, then clear the fault latch." },
  { code: "CS-503", category: "Zone comparisons", title: "Probe unit not accepted", severity: "warning", summary: "Probe reported ppm/ppt instead of native EC and was excluded.", action: "Switch probe to mS/cm or µS/cm." },
  { code: "CS-617", category: "Watchdog", title: "External HA watchdog closed shot", severity: "critical", summary: "Home Assistant dead-man blueprint closed valves after controller silence.", action: "Inspect controller logs and hardware before clearing." },
  { code: "CS-801", category: "Dosing", title: "Dosing pump overrun", severity: "critical", summary: "Requested dose exceeded 600s safety runtime limit.", action: "Check pump calibration and recipe volume." },
  { code: "CS-808", category: "Dosing", title: "Batch mix outside band", severity: "warning", summary: "Feed tank pH or EC is outside configured safety band.", action: "Correct feed mix before watering." },
  { code: "CS-901", category: "Reservoir & feed", title: "Tank at minimum level", severity: "critical", summary: "Feed tank reached minimum level; irrigation held to protect pump.", action: "Refill feed reservoir." },
];

function defaultParams(substrate: SubstrateProfile): ZoneParams {
  const isRockwool = substrate === "rockwool";
  return {
    p1_target: isRockwool ? 70 : 60,
    p2_threshold: isRockwool ? 64 : 55,
    p2_shot_size: isRockwool ? 3.5 : 5.0,
    p1_initial: 2.0,
    p1_incr: 0.5,
    p1_max_shots: 6,
    p1_time_between_min: 15,
    dryback_target: isRockwool ? 18 : 35,
    p0_max_wait_min: 120,
    ec_target_p0: 3.5,
    ec_target_p1: 4.5,
    ec_target_p2: isRockwool ? 5.0 : 3.2,
    p3_emergency_floor: isRockwool ? 40 : 30,
    p3_emergency_shot: 2.0,
    max_daily_volume: 24,
    field_capacity: isRockwool ? 75 : 65,
    max_ec: 9.0,
    stacking_on: false,
    watchdog_hours: 3.0,
    p2_min_interval_min: 10,
    min_daily_volume: 4.0,
    p1_min_shots: 3,
    drown_ceiling: 90,
    min_floor_finish_h: 3.0,
    p3_time_between_min: 10,
    p1_rise_pts: 0.5,
    p1_max_extra_shots: 3,
    p1_stall_shots: 2,
    p1_stall_band: 1.5,
    p0_additional_dryback: 0,
    p2_time_between_min: 0,
    p3_hold: false,
    p3_dryback_target: null,
    ec_settle_min: isRockwool ? 45 : 60,
    p0_ec_flush_ratio: 2.5,
    p0_ec_flush_shot: 10,
    ec_adjust_up: [[1.5, 2.0], [1.2, 1.5], [1.0, 1.2]],
    ec_adjust_down: [[0.5, 0.5], [0.8, 0.7]],
    p0_min_wait_min: 0,
    p0_stall_exit: false,
    ec_flush_target: 0,
    p2_dilute_ratio: 1.2,
    p2_mode: "moisture",
    p2_timed_interval_min: 60,
    p2_timed_shot_size: 0,
    p2_timed_first_h: 0,
    p2_end_h_before_off: 0,
  };
}

interface DemoState {
  rooms: RoomBundle[];
  telemetry: Record<string, TelemetrySample[]>;
  shots: ShotEvent[];
  alerts: AlertRecord[];
  rules: AlertRule[];
  runs: GrowRun[];
  changes: ChangeLogEntry[];
  aiDecisions: AiDecision[];
  spotChecks: SpotCheckRecord[];
  recipes: StrainRecipe[];
  settings: AppSettings;
}

function buildInitialState(): DemoState {
  const now = Date.now();
  const isoAgo = (mins: number) => new Date(now - mins * 60_000).toISOString();

  const flowerRoom: Room = {
    id: "flower-1",
    name: "Flower A",
    room_type: "flower",
    active: true,
    watering_enabled: true,
    hardware_fault_latch: null,
    dosing_hold: false,
    substrate: "rockwool",
    steering_mode: "vegetative",
    grow_stage: "Bulk",
    grow_day: 34,
    grow_total_days: 63,
    lights_on_hour: 6,
    lights_off_hour: 18,
    max_shot_duration_s: 300,
    pump_prime_s: 2,
    main_line_lead_s: 1,
    feed_ph_min: 5.5,
    feed_ph_max: 6.3,
    feed_ec_min: 1.8,
    feed_ec_max: 3.4,
    tank_min_pct: 15,
    max_concurrent_zones: 1,
    max_flow_lph: 240,
    ai_powers: {
      advance_phase: true,
      ramp_control: true,
      set_probe_aside: true,
      ec_mode: true,
      nudge_setpoints: true,
      plan_catch_up: true,
      set_targets_from_achievable: false,
      tune_shot_sizes: false,
    },
    ai_paused_until: null,
    climate: {
      enabled: true,
      follow_recipe_id: "recipe-permanent-marker",
      target_temp_c: 27.2,
      target_rh_pct: 64.0,
      target_vpd_kpa: 1.3,
      target_co2_ppm: 1400,
      target_ppfd: 1050,
      target_air_velocity_ms: 0.6,
      leaf_temp_offset_c: -1.4,
      max_fixture_ppfd: 1200,
      ac_kp: 18,
      ac_ki: 1.2,
      ac_kd: 4,
      temp_deadband_c: 0.5,
      rh_deadband_pct: 2.5,
      co2_deadband_ppm: 50,
      min_ac_cycle_min: 5,
      co2_exhaust_interlock: true,
      max_co2_safety_ppm: 1800,
      high_temp_dim_c: 31.5,
      high_temp_cutoff_c: 34.5,
      exhaust_min_pct: 10,
      exhaust_max_pct: 100,
      intake_ratio: 0.85,
      night_vent_enabled: true,
      low_co2_dim_enabled: true,
      low_co2_threshold_ppm: 600,
      low_co2_dim_pct: 65,
      co2_max_run_min: 5,
      acclimation_enabled: false,
      acclimation_start_pct: 50,
      acclimation_end_pct: 90,
      acclimation_days: 21,
      last_decision_reasons: [
        "Following Permanent Marker · Day 34 hourly targets",
        "AC cooling gently (PID +28%, trim setpoint 26.8°C)",
        "CO2 injecting to 1400 ppm (exhaust low at 12%)",
      ],
    },
    manifold: {
      mix_min_watts: 100,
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
      batch_recipe_stage: "Flower",
      ultrasonic_full_mm: 50,
      ultrasonic_empty_mm: 800,
    },
    manifold_state: {
      pump_power_on: false,
      pump_master_on: false,
      pump_watts: 0,
      recirc_valve_on: false,
      manifold_intake_on: false,
      main_line_on: false,
      fill_valve_on: false,
      waste_valve_on: false,
      flush_valve_on: false,
      tank_full_sensor: false,
      leak_detected: false,
      zone_valves_on: [],
      zone_flush_valves_on: [],
      tank_last_filled: isoAgo(19 * 60),
      active_sequence: null,
      sequence_log: [
        {
          id: "seq-seed-1",
          at: isoAgo(19 * 60),
          action: "Batch Refill · Flower",
          outcome: "ok",
          steps: [
            "Isolated mainline + 4 table solenoids OFF",
            "RO Fill Valve ON → Tank Full sensor confirmed (11m 20s) → Fill Valve OFF",
            "Recirc (Relay 1-1) + Manifold Intake (Relay 2-4) ON (readback confirmed)",
            "Pump Power + Master ON → 286 W confirmed (>100 W min)",
            "Dosed Balance (180 mL) → Core (480 mL) → Bloom (800 mL) → Cleanse (100 mL)",
            "Post-mix 5 min → pH 5.88 / EC 2.65 mS/cm verified",
            "Pump OFF → Recirc & Manifold Intake OFF",
          ],
        },
      ],
    },
    hardware: {
      pump_entity: "switch.demo_pump",
      pump_power_switch_entity: "switch.demo_pump_power",
      pump_power_sensor_entity: "sensor.demo_pump_watts",
      main_line_entity: "switch.demo_main_line",
      recirc_valve_entity: "switch.demo_recirc_valve",
      manifold_intake_entity: "switch.demo_manifold_intake",
      fill_valve_entity: "switch.demo_fill_valve",
      full_sensor_entity: "sensor.demo_tank_status",
      flush_valve_entity: "switch.demo_flush_valve",
      waste_valve_entity: "switch.demo_waste_valve",
      feed_ec_entity: "sensor.demo_feed_ec",
      feed_ph_entity: "sensor.demo_feed_ph",
      feed_water_temp_entity: "sensor.demo_water_temp",
      tank_level_entity: "sensor.demo_tank_level",
      ultrasonic_tank_entity: "sensor.demo_tank_distance",
      flow_meter_entity: "sensor.demo_flow_meter",
      leak_sensor_entity: "binary_sensor.demo_leak",
      lights_entity: "light.demo_canopy",
      air_temp_entity: "sensor.demo_air_temp",
      humidity_entity: "sensor.demo_humidity",
      external_hold_entities: [],
      watchdog_helper_entity: "input_text.demo_active_shot",
      keep_on_entities: ["switch.demo_exhaust_backup"],
      zigbee_bridge_entity: "binary_sensor.demo_zigbee_bridge",
      leaf_temp_entity: "sensor.demo_leaf_temp",
      root_temp_entity: "sensor.demo_root_temp",
      co2_entity: "sensor.demo_co2",
      co2_secondary_entity: "sensor.demo_co2_second",
      ppfd_entity: "sensor.demo_ppfd",
      dli_entity: "sensor.demo_dli",
      air_velocity_entity: "sensor.demo_air_velocity",
      vpd_entity: "sensor.demo_vpd",
      leaf_vpd_entity: "sensor.demo_leaf_vpd",
      dew_point_entity: null,
      ac_climate_entity: "climate.demo_ac",
      heater_entity: null,
      dehumidifier_1_entity: "humidifier.demo_dehumidifier_1",
      dehumidifier_2_entity: "switch.demo_dehumidifier_2",
      ceiling_vent_entity: "switch.demo_ceiling_vent",
      humidifier_entity: "switch.demo_humidifier",
      co2_valve_entity: "switch.demo_co2_solenoid",
      exhaust_fan_entity: "fan.demo_exhaust_vent",
      intake_fan_entity: "fan.demo_intake_vent",
      circ_fan_entity: "fan.demo_canopy_circ",
      light_dimmer_entity: "light.demo_canopy",
    },
    env: {
      air_temp_c: 27.0,
      humidity_pct: 63.5,
      vpd_kpa: 1.3,
      feed_ec: 2.65,
      feed_ph: 5.88,
      tank_level_pct: 76.0,
      tank_litres: 304.0,
      tank_capacity_l: 400,
      lights_on: true,
      leaf_temp_c: 25.6,
      root_temp_c: 21.6,
      leaf_vpd_kpa: 1.03,
      dew_point_c: 19.5,
      co2_ppm: 1340,
      ppfd_umol: 1040,
      dli_mol: 44.9,
      air_velocity_ms: 0.58,
      ac_mode: "cool",
      ac_setpoint_c: 26.8,
      ac_pid_output_pct: 28,
      dehu_1_on: true,
      dehu_2_on: false,
      humidifier_on: false,
      co2_injecting: true,
      exhaust_fan_pct: 12,
      intake_fan_pct: 10,
      circ_fan_pct: 65,
      light_dimmer_pct: 87,
    },
    last_heartbeat: isoAgo(0),
  };

  const flowerZones: Zone[] = [
    [1, "Table A · Permanent Marker", 66.2, 4.9, "P2", 7.2, 6, 18],
    [2, "Table B · Permanent Marker", 65.1, 5.4, "P2", 6.8, 5, 32],
    [3, "Table C · Zoap", 64.4, 6.3, "P2", 5.9, 5, 48],
    [4, "Table D · Cap Junky", 68.1, 4.5, "P1", 4.1, 3, 12],
  ].map(([id, name, vwc, ec, phase, daily, shots, minSince]) => {
    const p = defaultParams("rockwool");
    return {
      id: id as number,
      room_id: "flower-1",
      name: name as string,
      enabled: true,
      manual_override: false,
      irrigation_mode: "steering",
      plant_count: 16,
      substrate_l_per_plant: 4,
      drippers_per_plant: 2,
      dripper_flow_lph: 1.2,
      valve_entity: `switch.demo_zone_${id}_valve`,
      probes: [
        { entity_id: `sensor.demo_zone_${id}_probe_1_vwc`, kind: "vwc", offset: 0, last_value: (vwc as number) + 0.3, healthy: true, note: null },
        { entity_id: `sensor.demo_zone_${id}_probe_2_vwc`, kind: "vwc", offset: 0, last_value: (vwc as number) - 0.3, healthy: true, note: null },
        { entity_id: `sensor.demo_zone_${id}_probe_1_ec`, kind: "ec", offset: 0, last_value: ec as number, healthy: true, note: null },
      ],
      params: p,
      live: {
        phase: phase as "P1" | "P2",
        vwc: vwc as number,
        ec: ec as number,
        ec_settled: ec as number,
        root_temp_c: 21.4 + (id as number) * 0.2,
        peak_vwc: 70.8,
        dryback_pct: Number((((70.8 - (vwc as number)) / 70.8) * 100).toFixed(1)),
        dryback_rate: 1.45,
        daily_vol_l: daily as number,
        shot_count_today: shots as number,
        p1_shot_count: 3,
        p1_reached: phase === "P2",
        p1_extra_shots: phase === "P2" ? 1 : 0,
        phase_minutes: 95,
        minutes_since_shot: minSince as number,
        last_shot_at: isoAgo(minSince as number),
        safety: "safe",
        status_label: phase === "P1" ? "Ramping" : "Optimal",
        last_reason: phase === "P1" ? "P1 ramp VWC 68<70" : "Holding in optimal P2 steering band",
        blocked_by: null,
        blind_fallback_zone: null,
        waiting_for: [
          { rule: "p2_topup", shot: true, metric: "vwc", op: "<", value: p.p2_threshold, now: vwc as number, summary: `Top-up shot if VWC drops below ${p.p2_threshold}%` },
          { rule: "p2_dilute", shot: true, metric: "ec", op: ">", value: Number((p.ec_target_p2 * p.p2_dilute_ratio).toFixed(1)), now: ec as number, summary: `Dilute flush if pore EC exceeds ${(p.ec_target_p2 * p.p2_dilute_ratio).toFixed(1)} mS/cm` },
          { rule: "lights_off", shot: false, to: "P3", in_min: 330, summary: "Enter P3 overnight dryback before lights off" },
        ],
        next_shot_pct: 3.5,
        next_shot_l: 2.24,
        next_shot_s: 210,
        valve_open: false,
        backed_up: false,
        last_suggestion: {
          field_capacity: 74.0,
          p1_target: 69.5,
          p2_threshold: 64.5,
          confidence: 0.86,
          detected_vmax: 70.0,
          rationale: "Detected wet-up plateau Vmax 70.0% (86% confidence). Bounded step (±1.0 pts/day) suggests FC 74.0%, P1 69.5%, P2 64.5%.",
          changed: true,
        },
      },
    };
  });

  const vegRoom: Room = {
    id: "veg-1",
    name: "Veg A",
    active: true,
    watering_enabled: true,
    hardware_fault_latch: null,
    dosing_hold: false,
    substrate: "coco",
    steering_mode: "vegetative",
    grow_stage: "Veg",
    grow_day: 14,
    grow_total_days: 21,
    lights_on_hour: 4,
    lights_off_hour: 22,
    max_shot_duration_s: 240,
    pump_prime_s: 2,
    main_line_lead_s: 1,
    feed_ph_min: 5.6,
    feed_ph_max: 6.2,
    feed_ec_min: 1.5,
    feed_ec_max: 2.8,
    tank_min_pct: 15,
    max_concurrent_zones: 1,
    max_flow_lph: 180,
    climate: {
      enabled: true,
      follow_recipe_id: null,
      target_temp_c: 26.4,
      target_rh_pct: 68,
      target_vpd_kpa: 1.1,
      target_co2_ppm: 950,
      target_ppfd: 520,
      target_air_velocity_ms: 0.45,
      leaf_temp_offset_c: -1.3,
      max_fixture_ppfd: 800,
      ac_kp: 18,
      ac_ki: 1.2,
      ac_kd: 4,
      temp_deadband_c: 0.5,
      rh_deadband_pct: 2.5,
      co2_deadband_ppm: 50,
      min_ac_cycle_min: 5,
      co2_exhaust_interlock: true,
      max_co2_safety_ppm: 1800,
      high_temp_dim_c: 31.5,
      high_temp_cutoff_c: 34.5,
      exhaust_min_pct: 10,
      exhaust_max_pct: 100,
      intake_ratio: 0.85,
      night_vent_enabled: true,
      last_decision_reasons: ["Climate holding inside veg target deadbands"],
    },
    hardware: {
      pump_entity: "switch.demo_veg_pump",
      main_line_entity: null,
      waste_valve_entity: null,
      feed_ec_entity: "sensor.demo_veg_feed_ec",
      feed_ph_entity: "sensor.demo_veg_feed_ph",
      tank_level_entity: "sensor.demo_veg_tank_level",
      flow_meter_entity: null,
      lights_entity: "light.demo_veg_canopy",
      air_temp_entity: "sensor.demo_veg_air_temp",
      humidity_entity: "sensor.demo_veg_humidity",
      external_hold_entities: [],
      leaf_temp_entity: "sensor.demo_veg_leaf_temp",
      root_temp_entity: "sensor.demo_veg_root_temp",
      co2_entity: "sensor.demo_veg_co2",
      ppfd_entity: "sensor.demo_veg_ppfd",
      air_velocity_entity: "sensor.demo_veg_air_velocity",
      ac_climate_entity: "climate.demo_veg_ac",
      dehumidifier_1_entity: "humidifier.demo_veg_dehumidifier",
      humidifier_entity: "switch.demo_veg_humidifier",
      exhaust_fan_entity: "fan.demo_veg_exhaust",
      light_dimmer_entity: "light.demo_veg_canopy",
    },
    env: {
      air_temp_c: 26.4,
      humidity_pct: 68.0,
      vpd_kpa: 1.1,
      feed_ec: 2.1,
      feed_ph: 5.95,
      tank_level_pct: 84.0,
      tank_litres: 252.0,
      tank_capacity_l: 300,
      lights_on: true,
      leaf_temp_c: 25.1,
      root_temp_c: 22.1,
      leaf_vpd_kpa: 0.84,
      dew_point_c: 20.0,
      co2_ppm: 920,
      ppfd_umol: 520,
      dli_mol: 33.7,
      air_velocity_ms: 0.42,
      ac_mode: "fan_only",
      ac_setpoint_c: 26.4,
      ac_pid_output_pct: 4,
      dehu_1_on: false,
      dehu_2_on: false,
      humidifier_on: true,
      co2_injecting: false,
      exhaust_fan_pct: 18,
      intake_fan_pct: 15,
      circ_fan_pct: 55,
      light_dimmer_pct: 65,
    },
    last_heartbeat: isoAgo(0),
  };

  const vegZones: Zone[] = [
    [1, "Bench 1 · Mothers", 57.5, 3.1, "steering"],
    [2, "Bench 2 · Clones & Teen", 59.2, 2.8, "timer"],
  ].map(([id, name, vwc, ec, mode]) => ({
    id: id as number,
    room_id: "veg-1",
    name: name as string,
    enabled: true,
    manual_override: false,
    irrigation_mode: mode as "steering" | "timer",
    plant_count: 12,
    substrate_l_per_plant: 7.5,
    drippers_per_plant: 2,
    dripper_flow_lph: 1.2,
    valve_entity: `switch.demo_veg_zone_${id}_valve`,
    probes: [{ entity_id: `sensor.demo_veg_zone_${id}_vwc`, kind: "vwc", offset: 0, last_value: vwc as number, healthy: true, note: null }],
    params: defaultParams("coco"),
    live: {
      phase: "P2",
      vwc: vwc as number,
      ec: ec as number,
      ec_settled: ec as number,
      root_temp_c: 22.1,
      peak_vwc: 62.0,
      dryback_pct: 7.3,
      dryback_rate: 1.1,
      daily_vol_l: 4.2,
      shot_count_today: 3,
      p1_shot_count: 2,
      p1_reached: true,
      p1_extra_shots: 1,
      phase_minutes: 140,
      minutes_since_shot: 42,
      last_shot_at: isoAgo(42),
      safety: "safe",
      status_label: "Optimal",
      last_reason: "Optimal coco maintenance band",
      blocked_by: null,
      blind_fallback_zone: null,
      waiting_for: [{ rule: "p2_topup", shot: true, metric: "vwc", op: "<", value: 55, now: vwc as number, summary: "Top-up shot if VWC drops below 55%" }],
      next_shot_pct: 5.0,
      next_shot_l: 4.5,
      next_shot_s: 180,
      valve_open: false,
      backed_up: false,
    },
  }));

  const telemetry: Record<string, TelemetrySample[]> = {};
  for (const b of [
    { room: flowerRoom, zones: flowerZones },
    { room: vegRoom, zones: vegZones },
  ]) {
    for (const z of b.zones) {
      const list: TelemetrySample[] = [];
      for (let i = 71; i >= 0; i--) {
        const hourOffset = (72 - i) / 3;
        let phase: "P0" | "P1" | "P2" | "P3" = "P2";
        let lightsOn = true;
        let vwc = z.live.vwc ?? 60;
        let ec = z.live.ec ?? 4.5;
        if (hourOffset < 9) {
          phase = "P3";
          lightsOn = false;
          vwc = Math.max(52, 70 - hourOffset * 1.9);
          ec = ec + 0.5 - hourOffset * 0.04;
        } else if (hourOffset < 11) {
          phase = "P0";
          vwc = 52.5 - (hourOffset - 9) * 1.2;
          ec = ec + 0.3;
        } else if (hourOffset < 14) {
          phase = "P1";
          const prog = (hourOffset - 11) / 3;
          vwc = 50.5 + prog * 20;
          ec = ec + 0.4 - prog * 0.5;
        } else {
          const saw = Math.sin(hourOffset * 1.7 + z.id) * 2.3;
          vwc = Math.min(71, Math.max(58, vwc + saw));
          ec = ec - saw * 0.08;
        }
        list.push({
          id: 72 - i,
          room_id: b.room.id,
          zone_id: z.id,
          at: isoAgo(i * 20),
          vwc: Number(vwc.toFixed(1)),
          ec: Number(ec.toFixed(2)),
          feed_ec: b.room.env.feed_ec,
          phase,
          lights_on: lightsOn,
        });
      }
      telemetry[`${b.room.id}:${z.id}`] = list;
    }
  }

  const shots: ShotEvent[] = flowerZones.flatMap((z) =>
    [0, 1, 2, 3].map((idx) => ({
      id: `shot-${z.id}-${idx}`,
      room_id: "flower-1",
      zone_id: z.id,
      zone_name: z.name,
      at: isoAgo(z.live.minutes_since_shot + idx * 52),
      phase: idx >= 2 ? "P1" : "P2",
      kind: idx >= 2 ? "p1_ramp" : "p2_topup",
      status: "completed",
      reason: idx >= 2 ? `P1 ramp shot #${4 - idx}` : "P2 top-up VWC < 64%",
      size_pct: idx >= 2 ? 2.5 : 3.5,
      duration_s: idx >= 2 ? 135 : 210,
      commanded_l: idx >= 2 ? 1.45 : 2.24,
      metered_l: idx >= 2 ? 1.43 : 2.21,
      flow_verdict: "ok",
      vwc_before: Number(((z.live.vwc ?? 64) - 2.3).toFixed(1)),
      vwc_after: Number(((z.live.vwc ?? 64) + 1.1).toFixed(1)),
      ec_before: z.live.ec,
    })),
  );
  shots.sort((a, b) => b.at.localeCompare(a.at));

  return {
    rooms: [
      {
        room: flowerRoom,
        zones: flowerZones,
        timers: [],
        plan: {
          id: "plan-flower-1",
          room_id: "flower-1",
          name: "Athena Rockwool · 9-Week Flower",
          substrate: "rockwool",
          armed: true,
          stages: [
            { name: "Transition / Stretch", start_day: 1, end_day: 21, steering: "generative", p1_target: 68, p2_threshold: 58, dryback_target: 35, ec_target_p2: 5.8, p2_shot_size: 2.0 },
            { name: "Bulk", start_day: 22, end_day: 49, steering: "vegetative", p1_target: 70, p2_threshold: 64, dryback_target: 18, ec_target_p2: 5.0, p2_shot_size: 3.5 },
            { name: "Ripen / Finish", start_day: 50, end_day: 63, steering: "generative", p1_target: 66, p2_threshold: 58, dryback_target: 35, ec_target_p2: 3.6, p2_shot_size: 3.0 },
          ],
          updated_at: isoAgo(120),
        },
        dosing_pumps: [
          { id: "demo-dose-bal", room_id: "flower-1", name: "Pump 7 · Balance", product: "Athena Balance (pH Up)", volume_entity: "number.demo_dose_bal_ml", start_entity: "button.demo_dose_bal_start", power_entity: "switch.demo_dose_bal_power", prime_active: false, recipe_role: "balance", batch_ml: 180, calibrated_ml_per_s: 2.5, stock_remaining_l: 17.8, stock_capacity_l: 20, target_ml_per_100l: 45, last_dose_at: isoAgo(300) },
          { id: "demo-dose-core", room_id: "flower-1", name: "Pump 3 · Core", product: "Athena Pro Core", volume_entity: "number.demo_dose_core_ml", start_entity: "button.demo_dose_core_start", power_entity: "switch.demo_dose_core_power", prime_active: false, recipe_role: "core", batch_ml: 480, calibrated_ml_per_s: 2.5, stock_remaining_l: 14.5, stock_capacity_l: 20, target_ml_per_100l: 120, last_dose_at: isoAgo(300) },
          { id: "demo-dose-bloom", room_id: "flower-1", name: "Pump 2 · Bloom", product: "Athena Pro Bloom", volume_entity: "number.demo_dose_bloom_ml", start_entity: "button.demo_dose_bloom_start", power_entity: "switch.demo_dose_bloom_power", prime_active: false, recipe_role: "bloom", batch_ml: 800, calibrated_ml_per_s: 2.5, stock_remaining_l: 11.2, stock_capacity_l: 20, target_ml_per_100l: 200, last_dose_at: isoAgo(300) },
          { id: "demo-dose-fade", room_id: "flower-1", name: "Pump 4 · Fade", product: "Athena Fade (Ripen)", volume_entity: "number.demo_dose_fade_ml", start_entity: "button.demo_dose_fade_start", power_entity: "switch.demo_dose_fade_power", prime_active: false, recipe_role: "fade", batch_ml: 640, calibrated_ml_per_s: 2.5, stock_remaining_l: 18.6, stock_capacity_l: 20, target_ml_per_100l: 160, last_dose_at: isoAgo(300) },
          { id: "demo-dose-grow", room_id: "flower-1", name: "Pump 5 · Grow", product: "Athena Pro Grow", volume_entity: "number.demo_dose_grow_ml", start_entity: "button.demo_dose_grow_start", power_entity: "switch.demo_dose_grow_power", prime_active: false, recipe_role: "grow", batch_ml: 480, calibrated_ml_per_s: 2.5, stock_remaining_l: 15.2, stock_capacity_l: 20, target_ml_per_100l: 120, last_dose_at: isoAgo(300) },
          { id: "demo-dose-cln", room_id: "flower-1", name: "Pump 6 · Cleanse", product: "Athena Cleanse", volume_entity: "number.demo_dose_cln_ml", start_entity: "button.demo_dose_cln_start", power_entity: "switch.demo_dose_cln_power", prime_active: false, recipe_role: "cleanse", batch_ml: 100, calibrated_ml_per_s: 2.5, stock_remaining_l: 16.0, stock_capacity_l: 20, target_ml_per_100l: 25, last_dose_at: isoAgo(300) },
        ],
      },
      {
        room: vegRoom,
        zones: vegZones,
        timers: [
          { id: "timer-veg-clones", room_id: "veg-1", name: "Teen Bench · Lights-on 4x", kind: "simple", zones: [2], duration_s: 45, active: true, window: { kind: "lights_on" }, frequency_per_day: 4 },
        ],
        plan: null,
        dosing_pumps: [],
      },
      {
        room: {
          id: "dry-1",
          name: "Dry Room",
          room_type: "dry_cure",
          active: true,
          watering_enabled: false,
          hardware_fault_latch: null,
          dosing_hold: false,
          substrate: "generic",
          steering_mode: "generative",
          grow_stage: "Dry & Cure",
          grow_day: 6,
          grow_total_days: 14,
          lights_on_hour: 0,
          lights_off_hour: 0,
          max_shot_duration_s: 60,
          pump_prime_s: 0,
          main_line_lead_s: 0,
          feed_ph_min: 5.5,
          feed_ph_max: 6.5,
          feed_ec_min: 0,
          feed_ec_max: 0,
          tank_min_pct: 0,
          max_concurrent_zones: 0,
          max_flow_lph: null,
          climate: {
            enabled: true,
            follow_recipe_id: null,
            target_temp_c: 17.5,
            target_rh_pct: 59.0,
            target_vpd_kpa: 0.82,
            target_co2_ppm: 450,
            target_ppfd: 0,
            target_air_velocity_ms: 0.25,
            leaf_temp_offset_c: -0.3,
            max_fixture_ppfd: 0,
            ac_kp: 18,
            ac_ki: 1.2,
            ac_kd: 4,
            temp_deadband_c: 0.4,
            rh_deadband_pct: 2.0,
            co2_deadband_ppm: 100,
            min_ac_cycle_min: 5,
            co2_exhaust_interlock: false,
            max_co2_safety_ppm: 1800,
            high_temp_dim_c: 30,
            high_temp_cutoff_c: 34,
            exhaust_min_pct: 10,
            exhaust_max_pct: 100,
            intake_ratio: 0.8,
            night_vent_enabled: false,
            dry_temp_min_c: 15.5,
            dry_temp_max_c: 19.5,
            dry_rh_min_pct: 55,
            dry_rh_max_pct: 63,
            last_decision_reasons: ["Holding 60/60 Dry & Cure target band (17.8°C / 59.4% RH)"],
          },
          hardware: {
            pump_entity: null,
            main_line_entity: null,
            waste_valve_entity: null,
            feed_ec_entity: null,
            feed_ph_entity: null,
            tank_level_entity: null,
            flow_meter_entity: null,
            lights_entity: null,
            air_temp_entity: "sensor.demo_dry_air_temp",
            humidity_entity: "sensor.demo_dry_humidity",
            external_hold_entities: [],
            ac_climate_entity: "climate.demo_dry_ac",
            dehumidifier_1_entity: "humidifier.demo_dry_dehumidifier",
            circ_fan_entity: "fan.demo_dry_circ_fan",
          },
          env: {
            air_temp_c: 17.8,
            humidity_pct: 59.4,
            vpd_kpa: 0.83,
            feed_ec: null,
            feed_ph: null,
            tank_level_pct: null,
            tank_litres: null,
            tank_capacity_l: 0,
            lights_on: false,
            leaf_temp_c: 17.5,
            root_temp_c: null,
            leaf_vpd_kpa: 0.79,
            dew_point_c: 9.7,
            co2_ppm: 465,
            ppfd_umol: 0,
            dli_mol: 0,
            air_velocity_ms: 0.24,
            ac_mode: "cool",
            ac_setpoint_c: 17.5,
            ac_pid_output_pct: 18,
            dehu_1_on: true,
            dehu_2_on: false,
            humidifier_on: false,
            co2_injecting: false,
            exhaust_fan_pct: 10,
            intake_fan_pct: 8,
            circ_fan_pct: 35,
            light_dimmer_pct: 0,
            mold_risk_pct: 22.3,
            zigbee_bridge_online: true,
          },
          last_heartbeat: isoAgo(0),
        },
        zones: [],
        timers: [],
        plan: null,
        dosing_pumps: [],
      },
    ],
    telemetry,
    shots,
    alerts: [
      {
        id: "alert-1",
        code: "CS-206",
        severity: "warning",
        room_id: "flower-1",
        zone_id: 3,
        title: "Pore EC elevated on Table C · Zoap",
        message: "Pore EC is 6.3 mS/cm (above P2 target 5.0 mS/cm). Next top-up automatically scales +50% to dilute.",
        active: true,
        created_at: isoAgo(25),
        resolved_at: null,
      },
    ],
    rules: [
      { id: "rule-high-ec", name: "High Pore EC Warning", enabled: true, room_id: "flower-1", metric: "ec_high", threshold: 6.5, severity: "warning", cooldown_min: 30, notify_target: "notify.mobile_app_demo_phone", last_fired_at: null },
      { id: "rule-tank-low", name: "Low Feed Reservoir Alert", enabled: true, room_id: null, metric: "tank_low", threshold: 25, severity: "critical", cooldown_min: 15, notify_target: "notify.mobile_app_demo_phone", last_fired_at: null },
    ],
    runs: [
      {
        id: "run-2026-08",
        room_id: "flower-1",
        name: "Batch #14 · Permanent Marker (Golden Baseline)",
        cultivar: "Permanent Marker",
        substrate: "rockwool",
        started_at: isoAgo(110 * 1440),
        ended_at: isoAgo(47 * 1440),
        total_days: 63,
        avg_vwc: 64.2,
        avg_ec: 5.3,
        avg_dryback_pct: 22.8,
        total_water_l: 1480,
        notes: "Strong generative stack in weeks 1-3, smooth bulk runoff 12%.",
        is_golden: true,
        reference_curve: Array.from({ length: 72 }, (_, i) => {
          const d = new Date(now - (71 - i) * 20 * 60_000);
          const lbl = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
          const h = i / 3;
          let gVwc = 66.8;
          let gEc = 4.95;
          if (h < 9) {
            gVwc = Math.max(52.4, 70.2 - h * 1.95);
            gEc = 5.15 - h * 0.03;
          } else if (h < 11) {
            gVwc = 52.4 - (h - 9) * 1.1;
            gEc = 5.2;
          } else if (h < 14) {
            const p = (h - 11) / 3;
            gVwc = 50.2 + p * 19.8;
            gEc = 5.25 - p * 0.35;
          } else {
            const saw = Math.sin(h * 1.65) * 1.8;
            gVwc = Math.min(70.5, Math.max(61.0, 66.8 + saw));
            gEc = 4.95 - saw * 0.06;
          }
          return [lbl, Number(gVwc.toFixed(1)), Number(gEc.toFixed(2))] as [string, number, number];
        }),
      },
      {
        id: "run-2026-11",
        room_id: "flower-1",
        name: "Batch #15 · Current Run (In Progress)",
        cultivar: "Permanent Marker / Zoap",
        substrate: "rockwool",
        started_at: isoAgo(34 * 1440),
        ended_at: null,
        total_days: 34,
        avg_vwc: 65.4,
        avg_ec: 5.1,
        avg_dryback_pct: 19.6,
        total_water_l: 792,
        notes: "Tighter bulk VWC band (64-70%), monitoring Zone 3 EC buildup.",
        is_golden: false,
        reference_curve: [],
      },
    ],
    spotChecks: [
      {
        id: "spot-z1",
        room_id: "flower-1",
        zone_id: 1,
        zone_name: "Table A · Permanent Marker",
        at: isoAgo(180),
        runoff_ph: 5.95,
        runoff_ec: 4.85,
        runoff_pct: 11.5,
        inline_ec_at_time: 4.9,
        drift_ec: 0.05,
        note: "Clean runoff, probe matches handheld meter within 0.05 mS.",
      },
      {
        id: "spot-z3",
        room_id: "flower-1",
        zone_id: 3,
        zone_name: "Table C · Zoap",
        at: isoAgo(120),
        runoff_ph: 5.72,
        runoff_ec: 5.4,
        runoff_pct: 8.0,
        inline_ec_at_time: 6.3,
        drift_ec: 0.9,
        note: "Handheld reads 0.90 mS lower than inline probe — check pin seating on slab.",
      },
    ],
    recipes: buildDefaultAthenaRecipes(),
    changes: [],
    aiDecisions: [
      {
        id: "aid-1",
        at: isoAgo(12),
        room_id: "flower-1",
        zone_id: 3,
        zone_name: "Table C · Zoap",
        judge: "salt",
        power: "ec_mode",
        provider: "deterministic",
        verdict: "enable_ec_pid_steer",
        confidence: 0.89,
        dual_agreed: true,
        reasoning: "Pore EC 6.30 mS/cm is 26% above P2 target (5.0). Dual-phrasing consensus recommends enabling EC PID steering to dilute gently.",
        outcome: "would_act",
        proposed_changes: { stacking_on: true },
        applied_change_id: null,
        cost_usd: 0,
      },
      {
        id: "aid-2",
        at: isoAgo(14),
        room_id: "flower-1",
        zone_id: 1,
        zone_name: "Table A · Permanent Marker",
        judge: "targets",
        power: "set_targets_from_achievable",
        provider: "deterministic",
        verdict: "align_targets_to_vmax",
        confidence: 0.86,
        dual_agreed: true,
        reasoning: "Detected Vmax 70.0% (86% confidence). Owner full-authority power 'set_targets_from_achievable' is OFF — logged as advice.",
        outcome: "refused_power_off",
        proposed_changes: { field_capacity: { from: 75, to: 74 }, p1_target: { from: 70, to: 69.5 } },
        applied_change_id: null,
        cost_usd: 0,
      },
      {
        id: "aid-3",
        at: isoAgo(16),
        room_id: "flower-1",
        zone_id: null,
        zone_name: null,
        judge: "feed",
        power: null,
        provider: "deterministic",
        verdict: "propose_feed_ec_drop",
        confidence: 0.85,
        dual_agreed: true,
        reasoning: "Table C trending above EC target. Consider lowering next batch feed EC from 2.65 to 2.45 mS/cm (advisory CS-711).",
        outcome: "advice",
        proposed_changes: { suggested_feed_ec: 2.45 },
        applied_change_id: null,
        cost_usd: 0,
      },
    ],
    settings: {
      demo_mode: true,
      ha_url: "http://homeassistant.local:8123",
      ha_token_configured: false,
      poll_interval_s: 15,
      unit_volume: "L",
      webhook_url: "",
      ai_enabled: true,
      ai_provider: "deterministic",
      ai_dry_run: true,
      ai_api_url: "https://api.anthropic.com/v1/messages",
      ai_model: "claude-sonnet-4-20250514",
      ai_daily_budget_calls: 250,
      ai_calls_today: 3,
      ai_daily_budget_usd: 2.0,
      ai_spend_today_usd: 0.0,
      ai_confidence_min: 0.7,
      ai_strict_confidence_min: 0.85,
      ai_strict_gate_active: false,
      ai_key_configured: false,
    },
  };
}

let state: DemoState = buildInitialState();

function findBundle(roomId: string): RoomBundle {
  const b = state.rooms.find((r) => r.room.id === roomId);
  if (!b) throw new Error(`Room ${roomId} not found`);
  return b;
}

function computeDemoRadar(b: RoomBundle, z: Zone): ZoneHealthRadar {
  const findings: RadarFinding[] = [];
  let score = 100;
  const vpd = b.room.env.vpd_kpa ?? 1.25;
  if (b.room.env.lights_on && vpd >= 1.15 && z.live.dryback_rate > 0 && z.live.dryback_rate < 0.35) {
    score -= 28;
    findings.push({
      kind: "stomatal_stress",
      severity: "critical",
      title: "Possible Stomatal Closure / Root Stress",
      detail: `VPD is ${vpd.toFixed(2)} kPa under lights, but VWC uptake dropped to ${z.live.dryback_rate.toFixed(2)} pts/h.`,
    });
  }
  if ((z.live.ec ?? 0) > z.params.ec_target_p2 * 1.2) {
    score -= 15;
    findings.push({
      kind: "salt_velocity",
      severity: "watch",
      title: "Pore EC Stacking Above Band",
      detail: `Pore EC ${z.live.ec?.toFixed(2)} mS/cm is ${Math.round(((z.live.ec ?? 0) / z.params.ec_target_p2 - 1) * 100)}% above target (${z.params.ec_target_p2.toFixed(1)} mS/cm).`,
    });
  }
  const lastCheck = state.spotChecks.find((s) => s.room_id === b.room.id && s.zone_id === z.id);
  if (lastCheck?.runoff_ec != null && z.live.ec != null && Math.abs(z.live.ec - lastCheck.runoff_ec) >= 0.7) {
    score -= 12;
    findings.push({
      kind: "probe_drift",
      severity: "watch",
      title: "Inline vs Handheld EC Drift",
      detail: `Inline probe (${z.live.ec.toFixed(2)} mS) differs by ${(z.live.ec - lastCheck.runoff_ec) >= 0 ? "+" : ""}${(z.live.ec - lastCheck.runoff_ec).toFixed(2)} mS from manual check (${lastCheck.runoff_ec.toFixed(2)} mS).`,
    });
  }
  const subTotal = Math.max(1, z.plant_count * z.substrate_l_per_plant);
  const fEc = b.room.env.feed_ec ?? 2.4;
  const pEc = z.live.ec ?? fEc * 1.6;
  const estRunoff = Number(Math.max(0, Math.min(40, (z.live.daily_vol_l / subTotal) * 100 - 12)).toFixed(1));
  const runoffL = z.live.daily_vol_l * (estRunoff / 100);
  const saltIn = Number((z.live.daily_vol_l * fEc * 0.64).toFixed(1));
  const saltOut = Number((runoffL * pEc * 0.64).toFixed(1));
  const netSalt = Number((saltIn - saltOut).toFixed(1));
  return {
    zone_id: z.id,
    zone_name: z.name,
    health_score: Math.max(0, Math.min(100, score)),
    status: findings.some((f) => f.severity === "critical")
      ? "critical"
      : findings.length > 0
        ? "watch"
        : "healthy",
    findings,
    mass_balance: {
      estimated_runoff_pct: estRunoff,
      salt_in_g_est: saltIn,
      salt_out_g_est: saltOut,
      net_salt_balance_g: netSalt,
      status: netSalt > 3.5 ? "stacking" : netSalt < -2.0 ? "leaching" : "balanced",
    },
  };
}

function runDemoTwinPass(
  samples: TelemetrySample[],
  p: ZoneParams,
  subL: number,
  plantCount: number,
  feedEc: number,
): { trace: { vwc: number; ec: number; phase: "P0" | "P1" | "P2" | "P3"; shotL: number }[]; summary: TwinSummary } {
  let vwc = samples[0]?.vwc ?? p.p1_target;
  let ec = samples[0]?.ec ?? p.ec_target_p2;
  let phase: "P0" | "P1" | "P2" | "P3" = samples[0]?.lights_on ? "P0" : "P3";
  let prevLights = samples[0]?.lights_on ?? false;
  let peak = vwc;
  let darkPeak = vwc;
  let darkMin = vwc;
  let dailyVol = 0;
  let shots = 0;
  let hitCap = false;
  let hitRescue = false;
  let triggeredFlush = false;
  const trace = [];
  for (const s of samples) {
    if (s.lights_on && !prevLights) {
      dailyVol = 0;
      peak = vwc;
      phase = "P0";
    }
    prevLights = s.lights_on;
    const drop = s.lights_on ? 0.5 : 0.28;
    vwc = Math.max(15, vwc - drop);
    ec = Math.min(14, ec + drop * 0.045);
    if (!s.lights_on) {
      phase = "P3";
      darkPeak = Math.max(darkPeak, vwc);
      darkMin = Math.min(darkMin, vwc);
    } else if (phase === "P3") {
      phase = "P0";
    }
    const db = peak > 0 ? ((peak - vwc) / peak) * 100 : 0;
    let shotPct = 0;
    if (phase === "P0" && (db >= p.dryback_target || vwc < p.p2_threshold - 4)) {
      phase = "P1";
      shotPct = p.p1_initial;
    } else if (phase === "P1") {
      if (vwc >= Math.min(p.p1_target, p.field_capacity)) {
        phase = "P2";
      } else {
        shotPct = p.p1_initial + p.p1_incr;
      }
    } else if (phase === "P2") {
      if (vwc <= p.p2_threshold) {
        shotPct = p.p2_shot_size;
        if (ec > p.ec_target_p2 * 1.2) {
          shotPct *= 1.35;
          triggeredFlush = true;
        }
      }
    } else if (phase === "P3" && vwc <= p.p3_emergency_floor) {
      shotPct = p.p3_emergency_shot;
      hitRescue = true;
    }
    let shotL = 0;
    if (shotPct > 0) {
      const candL = (shotPct / 100) * subL;
      if (dailyVol + candL > p.max_daily_volume && !hitRescue) {
        hitCap = true;
      } else {
        shotL = candL;
        dailyVol += shotL;
        shots += 1;
        const headroom = Math.max(0, p.field_capacity - vwc);
        vwc = Math.min(p.field_capacity + 0.8, vwc + Math.min(shotPct * 0.92, headroom + 0.6));
        peak = Math.max(peak, vwc);
        ec = Math.max(feedEc, ec - (ec - feedEc) * (shotPct / 100) * 1.45);
      }
    }
    trace.push({
      vwc: Number(vwc.toFixed(1)),
      ec: Number(ec.toFixed(2)),
      phase,
      shotL: Number(shotL.toFixed(2)),
    });
  }
  const warnings: string[] = [];
  if (hitCap) warnings.push("Simulated schedule hit max_daily_volume cap.");
  if (hitRescue) warnings.push("Simulated schedule dropped to P3 emergency rescue floor.");
  if (triggeredFlush) warnings.push("Simulated schedule triggered EC dilution/flush shots.");
  const overnightDb = darkPeak > 0 ? Number((((darkPeak - darkMin) / darkPeak) * 100).toFixed(1)) : 0;
  return {
    trace,
    summary: {
      sim_shots: shots,
      sim_daily_vol_l: Number(dailyVol.toFixed(2)),
      sim_ml_per_plant: Math.round((dailyVol * 1000) / Math.max(1, plantCount)),
      sim_overnight_dryback_pct: overnightDb,
      sim_end_vwc: Number(vwc.toFixed(1)),
      sim_end_ec: Number(ec.toFixed(2)),
      hit_daily_cap: hitCap,
      hit_rescue_floor: hitRescue,
      triggered_ec_flush: triggeredFlush,
      warnings,
    },
  };
}

export const demoApi = {
  async overview(): Promise<OverviewResponse> {
    return {
      demo_mode: true,
      safety: {
        status: "safe",
        unsafe_count: 0,
        warning_count: state.alerts.filter((a) => a.active).length,
        safe_count: state.rooms.reduce((acc, b) => acc + b.zones.length, 0),
      },
      rooms: structuredClone(state.rooms),
      active_alerts: structuredClone(state.alerts.filter((a) => a.active)),
      recent_shots: structuredClone(state.shots.slice(0, 20)),
    };
  },

  async createRoom(body: { name: string; substrate: SubstrateProfile; zones: number }): Promise<{ room: Room; zones_created: number }> {
    const id = body.name.toLowerCase().replace(/[^a-z0-9]+/g, "-") || `room-${Date.now()}`;
    const room: Room = {
      ...structuredClone(state.rooms[0].room),
      id,
      name: body.name,
      watering_enabled: false,
      substrate: body.substrate,
      grow_stage: "Veg",
      grow_day: 1,
    };
    const zones: Zone[] = Array.from({ length: Math.max(1, Math.min(24, body.zones)) }, (_, idx) => ({
      ...structuredClone(state.rooms[0].zones[0]),
      id: idx + 1,
      room_id: id,
      name: `Zone ${idx + 1}`,
      params: defaultParams(body.substrate),
    }));
    state.rooms.push({ room, zones, timers: [], plan: null, dosing_pumps: [] });
    return { room: structuredClone(room), zones_created: zones.length };
  },

  async patchRoom(
    roomId: string,
    { hardware, ...body }: Partial<Omit<Room, "hardware">> & { hardware?: Partial<HardwareMapping> },
  ): Promise<{ room: Room }> {
    const b = findBundle(roomId);
    Object.assign(b.room, body);
    Object.assign(b.room.hardware, hardware);
    return { room: structuredClone(b.room) };
  },

  async stopRoom(roomId: string): Promise<{ room: Room; stopped: boolean }> {
    const b = findBundle(roomId);
    b.room.watering_enabled = false;
    b.zones.forEach((z) => {
      z.live.valve_open = false;
      z.live.blocked_by = "Watering disabled (room kill switch is off)";
    });
    return { room: structuredClone(b.room), stopped: true };
  },

  async clearFault(roomId: string): Promise<{ room: Room }> {
    const b = findBundle(roomId);
    b.room.hardware_fault_latch = null;
    return { room: structuredClone(b.room) };
  },

  async roomAnalytics(roomId: string): Promise<{ room_id: string; zones: ZoneAnalyticsRow[] }> {
    const b = findBundle(roomId);
    return {
      room_id: roomId,
      zones: b.zones.map((z) => ({
        zone_id: z.id,
        zone_name: z.name,
        daily_vol_l: z.live.daily_vol_l,
        ml_per_plant: Math.round((z.live.daily_vol_l * 1000) / Math.max(1, z.plant_count)),
        stats: {
          avg_overnight_dryback_pct: 21.4,
          avg_daytime_dryback_rate_pph: z.live.dryback_rate,
          min_vwc: 51.2,
          max_vwc: z.live.peak_vwc,
          avg_ec: z.live.ec,
          sample_count: 72,
        },
        suggestion: z.live.last_suggestion ?? null,
      })),
    };
  },

  async roomRadar(roomId: string): Promise<{ room_id: string; room_health_score: number; zones: ZoneHealthRadar[] }> {
    const b = findBundle(roomId);
    const zones = b.zones.map((z) => computeDemoRadar(b, z));
    const avg = zones.length ? Math.round(zones.reduce((a, r) => a + r.health_score, 0) / zones.length) : 100;
    return { room_id: roomId, room_health_score: avg, zones };
  },

  async simulateZone(
    roomId: string,
    zoneId: number,
    proposed: ZoneParams,
  ): Promise<{ room_id: string; zone_id: number; zone_name: string; result: TwinResult }> {
    const b = findBundle(roomId);
    const z = b.zones.find((x) => x.id === zoneId);
    if (!z) throw new Error("Zone not found");
    const samples = state.telemetry[`${roomId}:${zoneId}`] ?? [];
    const subL = z.plant_count * z.substrate_l_per_plant;
    const feedEc = b.room.env.feed_ec ?? 2.4;
    const baseRun = runDemoTwinPass(samples, z.params, subL, z.plant_count, feedEc);
    const propRun = runDemoTwinPass(samples, proposed, subL, z.plant_count, feedEc);
    const points: TwinPoint[] = samples.map((s, i) => {
      const d = new Date(s.at);
      return {
        step_index: i,
        label: `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`,
        lights_on: s.lights_on,
        actual_vwc: s.vwc,
        actual_ec: s.ec,
        sim_vwc: propRun.trace[i].vwc,
        sim_ec: propRun.trace[i].ec,
        sim_phase: propRun.trace[i].phase,
        sim_shot_l: propRun.trace[i].shotL,
      };
    });
    return {
      room_id: roomId,
      zone_id: zoneId,
      zone_name: z.name,
      result: { points, baseline: baseRun.summary, proposed: propRun.summary },
    };
  },

  async listSpotChecks(roomId: string): Promise<{ spot_checks: SpotCheckRecord[] }> {
    return {
      spot_checks: structuredClone(state.spotChecks.filter((s) => s.room_id === roomId)),
    };
  },

  async recordSpotCheck(
    roomId: string,
    zoneId: number,
    body: { runoff_ph?: number | null; runoff_ec?: number | null; runoff_pct?: number | null; note?: string },
  ): Promise<{ spot_check: SpotCheckRecord }> {
    const b = findBundle(roomId);
    const z = b.zones.find((x) => x.id === zoneId);
    if (!z) throw new Error("Zone not found");
    const inlineEc = z.live.ec;
    const driftEc = inlineEc != null && body.runoff_ec != null ? Number((inlineEc - body.runoff_ec).toFixed(2)) : null;
    const rec: SpotCheckRecord = {
      id: `spot-${Date.now()}`,
      room_id: roomId,
      zone_id: zoneId,
      zone_name: z.name,
      at: new Date().toISOString(),
      runoff_ph: body.runoff_ph ?? null,
      runoff_ec: body.runoff_ec ?? null,
      runoff_pct: body.runoff_pct ?? null,
      inline_ec_at_time: inlineEc,
      drift_ec: driftEc,
      note: body.note ?? "",
    };
    state.spotChecks.unshift(rec);
    return { spot_check: structuredClone(rec) };
  },

  async runCatchTest(
    roomId: string,
    zoneId: number,
    body: { measured_ml: number; duration_s: number; apply_to_zone?: boolean },
  ): Promise<{ result: CatchTestResult; applied: boolean; zone: Zone }> {
    const b = findBundle(roomId);
    const z = b.zones.find((x) => x.id === zoneId);
    if (!z) throw new Error("Zone not found");
    const actual = Number(((body.measured_ml / 1000) / (Math.max(5, body.duration_s) / 3600)).toFixed(2));
    const variance = Number((((actual - z.dripper_flow_lph) / Math.max(0.1, z.dripper_flow_lph)) * 100).toFixed(1));
    const status = variance < -15 ? "clogged" : variance > 15 ? "oversized" : "ok";
    const note =
      status === "clogged"
        ? `Emitter delivering ${Math.abs(variance).toFixed(0)}% LESS than spec (${actual} vs ${z.dripper_flow_lph} L/h) — check filter or clogged dripper.`
        : status === "oversized"
          ? `Emitter delivering ${variance.toFixed(0)}% MORE than spec (${actual} vs ${z.dripper_flow_lph} L/h) — update zone dripper flow rate.`
          : `Emitter flow ${actual} L/h is within ±15% of configured ${z.dripper_flow_lph} L/h spec.`;
    let applied = false;
    if (body.apply_to_zone) {
      z.dripper_flow_lph = actual;
      applied = true;
    }
    return {
      result: {
        measured_ml: body.measured_ml,
        duration_s: body.duration_s,
        actual_lph: actual,
        configured_lph: z.dripper_flow_lph,
        variance_pct: variance,
        status,
        note,
      },
      applied,
      zone: structuredClone(z),
    };
  },

  async setGoldenRun(runId: string): Promise<{ run: GrowRun }> {
    const target = state.runs.find((r) => r.id === runId);
    if (!target) throw new Error("Run not found");
    for (const r of state.runs) {
      if (r.room_id === target.room_id) {
        r.is_golden = r.id === runId;
      }
    }
    return { run: structuredClone(target) };
  },

  async listRecipes(): Promise<{ recipes: StrainRecipe[] }> {
    return { recipes: structuredClone(state.recipes) };
  },

  async saveRecipe(recipe: StrainRecipe): Promise<{ recipe: StrainRecipe }> {
    const next: StrainRecipe = {
      ...structuredClone(recipe),
      id: recipe.id || `recipe-${recipe.strain.toLowerCase().replace(/[^a-z0-9]+/g, "-")}-${Date.now().toString(36)}`,
      updated_at: new Date().toISOString(),
    };
    next.stages = next.stages.map((s) => ({
      ...s,
      hourly_profile: s.hourly_profile.length === 24 ? s.hourly_profile : buildStageHourlyProfile(s),
    }));
    const idx = state.recipes.findIndex((r) => r.id === next.id);
    if (idx >= 0) state.recipes[idx] = next;
    else state.recipes.unshift(next);
    return { recipe: structuredClone(next) };
  },

  async deleteRecipe(recipeId: string): Promise<{ deleted: boolean }> {
    const before = state.recipes.length;
    state.recipes = state.recipes.filter((r) => r.id !== recipeId);
    return { deleted: state.recipes.length < before };
  },

  async applyRecipeToRoom(
    recipeId: string,
    roomId: string,
    enableClimateFollow = true,
  ): Promise<{ room: Room; plan: GrowPlan; zones_updated: number }> {
    const recipe = state.recipes.find((r) => r.id === recipeId);
    if (!recipe) throw new Error("Recipe not found");
    const b = findBundle(roomId);
    const plan: GrowPlan = {
      id: `plan-${roomId}`,
      room_id: roomId,
      name: `${recipe.strain} · ${recipe.athena_line}`,
      substrate: recipe.substrate,
      armed: true,
      stages: recipe.stages.map((s) => ({
        name: s.name,
        start_day: s.start_day,
        end_day: s.end_day,
        steering: s.steering_mode,
        p1_target: s.p1_target_vwc,
        p2_threshold: s.p2_threshold_vwc,
        dryback_target: s.dryback_target_pct,
        ec_target_p2: s.pore_ec_target,
        p2_shot_size: s.p2_shot_size_pct,
      })),
      updated_at: new Date().toISOString(),
    };
    b.plan = plan;
    b.room.substrate = recipe.substrate;
    b.room.grow_total_days = recipe.total_days;
    const stage =
      recipe.stages.find((s) => b.room.grow_day >= s.start_day && b.room.grow_day <= s.end_day) ??
      recipe.stages[0];
    if (stage) {
      b.room.grow_stage = stage.name;
      b.room.steering_mode = stage.steering_mode;
      b.room.lights_on_hour = stage.lights_on_hour;
      b.room.lights_off_hour = stage.lights_off_hour;
      if (b.room.climate) {
        b.room.climate.follow_recipe_id = recipe.id;
        if (enableClimateFollow) b.room.climate.enabled = true;
        b.room.climate.target_temp_c = stage.day_temp_c;
        b.room.climate.target_rh_pct = stage.day_rh_pct;
        b.room.climate.target_vpd_kpa = stage.day_vpd_kpa;
        b.room.climate.target_co2_ppm = stage.day_co2_ppm;
        b.room.climate.target_ppfd = stage.target_ppfd;
      }
      for (const z of b.zones) {
        z.params.p1_target = stage.p1_target_vwc;
        z.params.p2_threshold = stage.p2_threshold_vwc;
        z.params.dryback_target = stage.dryback_target_pct;
        z.params.ec_target_p2 = stage.pore_ec_target;
        z.params.p2_shot_size = stage.p2_shot_size_pct;
      }
    }
    return { room: structuredClone(b.room), plan: structuredClone(plan), zones_updated: b.zones.length };
  },

  async patchRoomClimate(
    roomId: string,
    body: { climate?: ClimateControlConfig; hardware?: Partial<HardwareMapping> },
  ): Promise<{ room: Room }> {
    const b = findBundle(roomId);
    if (body.climate) b.room.climate = structuredClone(body.climate);
    Object.assign(b.room.hardware, structuredClone(body.hardware));
    return { room: structuredClone(b.room) };
  },

  async sendClimateCommand(
    roomId: string,
    cmd: ManualClimateCommand,
  ): Promise<{ room: Room }> {
    const b = findBundle(roomId);
    if (cmd.ac_mode !== undefined) b.room.env.ac_mode = cmd.ac_mode;
    if (cmd.ac_setpoint_c !== undefined) b.room.env.ac_setpoint_c = cmd.ac_setpoint_c;
    if (cmd.dehu_1_on !== undefined) b.room.env.dehu_1_on = cmd.dehu_1_on;
    if (cmd.dehu_2_on !== undefined) b.room.env.dehu_2_on = cmd.dehu_2_on;
    if (cmd.humidifier_on !== undefined) b.room.env.humidifier_on = cmd.humidifier_on;
    if (cmd.co2_injecting !== undefined) b.room.env.co2_injecting = cmd.co2_injecting;
    if (cmd.exhaust_fan_pct !== undefined) b.room.env.exhaust_fan_pct = cmd.exhaust_fan_pct;
    if (cmd.intake_fan_pct !== undefined) b.room.env.intake_fan_pct = cmd.intake_fan_pct;
    if (cmd.circ_fan_pct !== undefined) b.room.env.circ_fan_pct = cmd.circ_fan_pct;
    if (cmd.lights_on !== undefined || cmd.light_dimmer_pct !== undefined) {
      const on = cmd.lights_on ?? b.room.env.lights_on;
      const pct = cmd.light_dimmer_pct ?? (on ? (b.room.env.light_dimmer_pct || 80) : 0);
      b.room.env.lights_on = on;
      b.room.env.light_dimmer_pct = on ? pct : 0;
      const maxPpfd = b.room.climate?.max_fixture_ppfd ?? 1200;
      const ppfd = on ? Math.round((pct / 100) * maxPpfd) : 0;
      b.room.env.ppfd_umol = ppfd;
      const photoH = b.room.lights_off_hour > b.room.lights_on_hour
        ? b.room.lights_off_hour - b.room.lights_on_hour
        : 24 - b.room.lights_on_hour + b.room.lights_off_hour;
      b.room.env.dli_mol = calcDli(ppfd, photoH);
    }
    if (b.room.env.air_temp_c != null && b.room.env.humidity_pct != null) {
      b.room.env.vpd_kpa = calcVpd(b.room.env.air_temp_c, b.room.env.humidity_pct);
      const lt = b.room.env.leaf_temp_c ?? Number((b.room.env.air_temp_c - 1.4).toFixed(1));
      b.room.env.leaf_vpd_kpa = calcLeafVpd(b.room.env.air_temp_c, lt, b.room.env.humidity_pct);
      b.room.env.dew_point_c = calcDewPoint(b.room.env.air_temp_c, b.room.env.humidity_pct);
    }
    return { room: structuredClone(b.room) };
  },

  async discoverHaClimate(
    roomId: string,
    _roomHint?: string,
    apply = false,
  ): Promise<{ report: HaClimateDiscoveryReport; applied: boolean; room: Room }> {
    const b = findBundle(roomId);
    const pfx = roomId.startsWith("veg") ? "demo_veg" : "demo";
    const suggested: HardwareMapping = {
      ...b.room.hardware,
      air_temp_entity: `sensor.${pfx}_air_temp`,
      leaf_temp_entity: `sensor.${pfx}_leaf_temp`,
      root_temp_entity: `sensor.${pfx}_root_temp`,
      humidity_entity: `sensor.${pfx}_humidity`,
      vpd_entity: `sensor.${pfx}_vpd`,
      leaf_vpd_entity: `sensor.${pfx}_leaf_vpd`,
      co2_entity: `sensor.${pfx}_co2`,
      ppfd_entity: `sensor.${pfx}_ppfd`,
      dli_entity: `sensor.${pfx}_dli`,
      air_velocity_entity: `sensor.${pfx}_air_velocity`,
      ac_climate_entity: `climate.${pfx}_ac`,
      dehumidifier_1_entity: `humidifier.${pfx}_dehumidifier_1`,
      dehumidifier_2_entity: `switch.${pfx}_dehumidifier_2`,
      humidifier_entity: `switch.${pfx}_humidifier`,
      co2_valve_entity: `switch.${pfx}_co2_solenoid`,
      exhaust_fan_entity: `fan.${pfx}_exhaust_vent`,
      intake_fan_entity: `fan.${pfx}_intake_vent`,
      circ_fan_entity: `fan.${pfx}_canopy_circ`,
      light_dimmer_entity: `light.${pfx}_canopy`,
    };
    if (apply) {
      b.room.hardware = structuredClone(suggested);
    }
    return {
      applied: apply,
      room: structuredClone(b.room),
      report: {
        scanned_count: 24,
        matched_count: 19,
        suggested,
        candidates: [
          { entity_id: `climate.${pfx}_ac`, state: "cool", unit_of_measurement: null, friendly_name: "Mini-Split AC", last_changed: null },
          { entity_id: `humidifier.${pfx}_dehumidifier_1`, state: "on", unit_of_measurement: null, friendly_name: "Dehumidifier 1", last_changed: null },
          { entity_id: `switch.${pfx}_co2_solenoid`, state: "on", unit_of_measurement: null, friendly_name: "CO2 Regulator Solenoid", last_changed: null },
          { entity_id: `fan.${pfx}_exhaust_vent`, state: "12", unit_of_measurement: "%", friendly_name: "Exhaust Vent Fan", last_changed: null },
          { entity_id: `light.${pfx}_canopy`, state: "on", unit_of_measurement: null, friendly_name: "Canopy LED Dimmer", last_changed: null },
        ],
      },
    };
  },

  async aiAdvise(roomId: string): Promise<{ report: AiAdvisoryReport }> {
    const b = findBundle(roomId);
    return {
      report: {
        source: "deterministic_advisor",
        room_id: roomId,
        summary: `${b.room.name} (${b.room.grow_stage} · Day ${b.room.grow_day}/${b.room.grow_total_days}) — ${b.zones.length} zones analyzed cleanly in browser demo mode.`,
        observations: [
          ...b.zones
            .filter((z) => (z.live.ec ?? 0) > z.params.ec_target_p2 * 1.15)
            .map((z) => `${z.name}: pore EC ${z.live.ec?.toFixed(2)} mS/cm is above P2 target (${z.params.ec_target_p2.toFixed(1)}).`),
          `Feed tank is healthy at ${b.room.env.tank_level_pct?.toFixed(0)}% (${b.room.env.feed_ec?.toFixed(2)} mS / pH ${b.room.env.feed_ph?.toFixed(2)}).`,
        ],
        recommendations: [
          "Table C · Zoap: monitor runoff EC; next P2 top-up automatically scales +50% to dilute.",
          "Vmax plateau confidence is 86% across Flower A — review bounded ±1.0 pt setpoint suggestion in Quick Edit.",
        ],
        calls_used_today: state.settings.ai_calls_today,
        daily_budget: state.settings.ai_daily_budget_calls,
      },
    };
  },

  async aiDecisions(roomId?: string, limit = 50): Promise<{ decisions: AiDecision[] }> {
    const list = roomId
      ? state.aiDecisions.filter((d) => d.room_id === roomId)
      : state.aiDecisions;
    return { decisions: structuredClone(list.slice(0, limit)) };
  },

  async patchAiPowers(roomId: string, powers: AiPowers): Promise<{ room: Room }> {
    const b = findBundle(roomId);
    b.room.ai_powers = structuredClone(powers);
    return { room: structuredClone(b.room) };
  },

  async aiResume(roomId: string): Promise<{ room: Room }> {
    const b = findBundle(roomId);
    b.room.ai_paused_until = null;
    return { room: structuredClone(b.room) };
  },

  async aiRunCycle(roomId: string): Promise<{ cycle: AiCycleReport }> {
    const b = findBundle(roomId);
    const powers = b.room.ai_powers ?? {
      advance_phase: true,
      ramp_control: true,
      set_probe_aside: true,
      ec_mode: true,
      nudge_setpoints: true,
      plan_catch_up: true,
      set_targets_from_achievable: false,
      tune_shot_sizes: false,
    };
    const decisions: AiDecision[] = [];
    let acted = 0;
    let wouldAct = 0;
    let refused = 0;

    for (const z of b.zones) {
      if ((z.live.ec ?? 0) > z.params.ec_target_p2 * 1.18) {
        const nextShot = Number(Math.min(6.0, z.params.p2_shot_size + 0.5).toFixed(1));
        let outcome = "would_act";
        let chgId: string | null = null;
        if (!powers.nudge_setpoints) {
          outcome = "refused_power_off";
          refused++;
        } else if (state.settings.ai_dry_run) {
          outcome = "would_act";
          wouldAct++;
        } else {
          const before = JSON.stringify(z.params);
          z.params.p2_shot_size = nextShot;
          chgId = `chg-ai-${Date.now()}-${z.id}`;
          state.changes.unshift({
            id: chgId,
            room_id: roomId,
            zone_id: z.id,
            actor: "ai:setpoints",
            summary: `AI (setpoints) nudged P2 shot size to ${nextShot}% on ${z.name}`,
            entity_type: "zone_params",
            before_json: before,
            after_json: JSON.stringify(z.params),
            reverted: false,
            created_at: new Date().toISOString(),
          });
          outcome = "acted";
          acted++;
        }
        decisions.push({
          id: `aid-${Date.now()}-${z.id}`,
          at: new Date().toISOString(),
          room_id: roomId,
          zone_id: z.id,
          zone_name: z.name,
          judge: "setpoints",
          power: "nudge_setpoints",
          provider: state.settings.ai_provider,
          verdict: "nudge_p2_shot_up",
          confidence: 0.84,
          dual_agreed: true,
          reasoning: `Pore EC ${z.live.ec?.toFixed(2)} mS/cm exceeds P2 target ${z.params.ec_target_p2}. Nudging P2 shot size +0.5% (${z.params.p2_shot_size}% -> ${nextShot}%) restores gentle runoff.`,
          outcome,
          proposed_changes: { p2_shot_size: { from: z.params.p2_shot_size, to: nextShot } },
          applied_change_id: chgId,
          cost_usd: 0,
        });
      }

      if (z.live.last_suggestion?.changed) {
        const sug = z.live.last_suggestion;
        let outcome = "would_act";
        let chgId: string | null = null;
        if (!powers.set_targets_from_achievable) {
          outcome = "refused_power_off";
          refused++;
        } else if (state.settings.ai_dry_run) {
          outcome = "would_act";
          wouldAct++;
        } else {
          const before = JSON.stringify(z.params);
          z.params.field_capacity = sug.field_capacity;
          z.params.p1_target = sug.p1_target;
          z.params.p2_threshold = sug.p2_threshold;
          chgId = `chg-ai-tgt-${Date.now()}-${z.id}`;
          state.changes.unshift({
            id: chgId,
            room_id: roomId,
            zone_id: z.id,
            actor: "ai:targets",
            summary: `AI (targets) aligned ladder to Vmax ${sug.detected_vmax}% on ${z.name}`,
            entity_type: "zone_params",
            before_json: before,
            after_json: JSON.stringify(z.params),
            reverted: false,
            created_at: new Date().toISOString(),
          });
          outcome = "acted";
          acted++;
        }
        decisions.push({
          id: `aid-tgt-${Date.now()}-${z.id}`,
          at: new Date().toISOString(),
          room_id: roomId,
          zone_id: z.id,
          zone_name: z.name,
          judge: "targets",
          power: "set_targets_from_achievable",
          provider: state.settings.ai_provider,
          verdict: "align_targets_to_vmax",
          confidence: sug.confidence,
          dual_agreed: true,
          reasoning: sug.rationale,
          outcome,
          proposed_changes: {
            field_capacity: sug.field_capacity,
            p1_target: sug.p1_target,
            p2_threshold: sug.p2_threshold,
          },
          applied_change_id: chgId,
          cost_usd: 0,
        });
        break;
      }
    }

    state.settings.ai_calls_today += 1;
    state.aiDecisions.unshift(...decisions);
    return {
      cycle: {
        room_id: roomId,
        provider: state.settings.ai_provider,
        dry_run: state.settings.ai_dry_run,
        acted_count: acted,
        would_act_count: wouldAct,
        refused_count: refused,
        decisions,
        calls_used_today: state.settings.ai_calls_today,
        spend_today_usd: state.settings.ai_spend_today_usd,
      },
    };
  },

  async aiAsk(roomId: string, question: string): Promise<{ answer: AiAskAnswer }> {
    const b = findBundle(roomId);
    const facts = b.zones.map(
      (z) => `${z.name} [${z.live.phase}]: VWC ${z.live.vwc}%, EC ${z.live.ec} mS, ${z.live.daily_vol_l}L today`,
    );
    const q = question.toLowerCase();
    const answer = q.includes("ec")
      ? `Table C · Zoap is running 6.3 mS/cm vs 5.0 mS/cm P2 target. With 'ec_mode' or 'nudge_setpoints' enabled in Autonomous mode, AI gently lifts shot size +0.5% and enables EC PID steering to dilute without shocking roots.`
      : q.includes("shot") || q.includes("why")
        ? `The latest shot fired on ${state.shots[0]?.zone_name ?? "Table A"} (${state.shots[0]?.phase ?? "P2"}) for ${state.shots[0]?.duration_s ?? 210}s (${state.shots[0]?.commanded_l ?? 2.24} L): ${state.shots[0]?.reason ?? "P2 top-up"}.`
        : `${b.room.name} (${b.room.grow_stage}, Day ${b.room.grow_day}/${b.room.grow_total_days}) is tracking cleanly. Vmax plateau confidence is 86% across Flower A — switch off Dry Run when ready for autonomous setpoint nudges.`;

    state.aiDecisions.unshift({
      id: `aid-why-${Date.now()}`,
      at: new Date().toISOString(),
      room_id: roomId,
      zone_id: null,
      zone_name: null,
      judge: "why",
      power: null,
      provider: state.settings.ai_provider,
      verdict: "answered",
      confidence: 1.0,
      dual_agreed: true,
      reasoning: `Q: ${question}\nA: ${answer}`,
      outcome: "advice",
      proposed_changes: {},
      applied_change_id: null,
      cost_usd: 0,
    });
    return {
      answer: {
        provider: state.settings.ai_provider,
        room_id: roomId,
        question,
        answer,
        facts_used: facts,
        cost_usd: 0,
      },
    };
  },

  async calibrateFeed(
    _roomId: string,
    body: { probe: "ph" | "ec"; low_reference: number; low_measured: number; high_reference: number; high_measured: number },
  ): Promise<{ calibration: TwoPointCalibration; saved: boolean }> {
    const denom = body.high_measured - body.low_measured;
    const slope = Math.abs(denom) > 1e-4 ? (body.high_reference - body.low_reference) / denom : 1;
    const offset = body.low_reference - slope * body.low_measured;
    const valid = Math.abs(denom) > 1e-4 && slope >= 0.75 && slope <= 1.25;
    return {
      saved: valid,
      calibration: {
        ...body,
        slope: Number(slope.toFixed(4)),
        offset: Number(offset.toFixed(4)),
        valid,
        note: valid
          ? `Healthy slope (${(slope * 100).toFixed(1)}% efficiency). Apply y = ${slope.toFixed(4)}x ${offset >= 0 ? "+" : ""}${offset.toFixed(4)}.`
          : "Slope outside healthy [0.75, 1.25] range — inspect probe.",
      },
    };
  },

  async calibratePump(roomId: string, pumpId: string, measured_ml: number, run_seconds: number): Promise<{ pump: DosingPump; calibrated_ml_per_s: number }> {
    const b = findBundle(roomId);
    const p = b.dosing_pumps.find((x) => x.id === pumpId);
    if (!p) throw new Error("Pump not found");
    const rate = Number((measured_ml / Math.max(2, run_seconds)).toFixed(3));
    p.calibrated_ml_per_s = rate;
    return { pump: structuredClone(p), calibrated_ml_per_s: rate };
  },

  async zoneDetail(roomId: string, zoneId: number): Promise<ZoneDetailResponse> {
    const b = findBundle(roomId);
    const zone = b.zones.find((z) => z.id === zoneId);
    if (!zone) throw new Error("Zone not found");
    const goldenRun = state.runs.find((r) => r.room_id === roomId && r.is_golden) ?? null;
    return {
      room: structuredClone(b.room),
      zone: structuredClone(zone),
      telemetry: structuredClone(state.telemetry[`${roomId}:${zoneId}`] ?? []),
      shots: structuredClone(state.shots.filter((s) => s.room_id === roomId && s.zone_id === zoneId)),
      golden_run: goldenRun ? structuredClone(goldenRun) : null,
      radar: computeDemoRadar(b, zone),
      gate_report: {
        allowed: b.room.watering_enabled && zone.enabled && !zone.manual_override && !b.room.hardware_fault_latch,
        blocked_by: !b.room.watering_enabled ? "Watering disabled (room kill switch is off)" : null,
        code: null,
        checks: [
          { key: "room_active", passed: b.room.active, code: null, message: null },
          { key: "hardware_fault_latch", passed: !b.room.hardware_fault_latch, code: null, message: null },
          { key: "dosing_hold", passed: !b.room.dosing_hold, code: null, message: null },
          { key: "kill_switch", passed: b.room.watering_enabled, code: null, message: null },
          { key: "zone_enabled", passed: zone.enabled, code: null, message: null },
          { key: "manual_override", passed: !zone.manual_override, code: null, message: null },
          { key: "valve_mapped", passed: Boolean(zone.valve_entity), code: null, message: null },
          { key: "waste_valve", passed: true, code: null, message: null },
          { key: "tank_level", passed: true, code: null, message: null },
          { key: "feed_band", passed: true, code: null, message: null },
          { key: "max_shot_cap", passed: b.room.max_shot_duration_s >= 5, code: null, message: null },
        ],
      },
    };
  },

  async patchZoneParams(roomId: string, zoneId: number, params: ZoneParams): Promise<{ zone: Zone; warnings: string[] }> {
    const b = findBundle(roomId);
    const z = b.zones.find((x) => x.id === zoneId);
    if (!z) throw new Error("Zone not found");
    const before = JSON.stringify(z.params);
    z.params = structuredClone(params);
    state.changes.unshift({
      id: `chg-${Date.now()}`,
      room_id: roomId,
      zone_id: zoneId,
      actor: "operator",
      summary: `Updated targets for ${z.name}`,
      entity_type: "zone_params",
      before_json: before,
      after_json: JSON.stringify(z.params),
      reverted: false,
      created_at: new Date().toISOString(),
    });
    return { zone: structuredClone(z), warnings: [] };
  },

  async patchZoneControls(roomId: string, zoneId: number, body: Partial<Zone>): Promise<{ zone: Zone }> {
    const b = findBundle(roomId);
    const z = b.zones.find((x) => x.id === zoneId);
    if (!z) throw new Error("Zone not found");
    Object.assign(z, body);
    return { zone: structuredClone(z) };
  },

  async runTestShot(roomId: string, zoneId: number, duration_s: number): Promise<{ shot: ShotEvent }> {
    const b = findBundle(roomId);
    const z = b.zones.find((x) => x.id === zoneId);
    if (!z) throw new Error("Zone not found");
    const cmdL = Number(((duration_s * z.plant_count * z.drippers_per_plant * z.dripper_flow_lph) / 3600).toFixed(2));
    const before = z.live.vwc ?? 60;
    const after = Math.min(z.params.field_capacity, Number((before + 1.2).toFixed(1)));
    z.live.vwc = after;
    z.live.daily_vol_l = Number((z.live.daily_vol_l + cmdL).toFixed(2));
    z.live.shot_count_today += 1;
    z.live.minutes_since_shot = 0;
    const shot: ShotEvent = {
      id: `test-${Date.now()}`,
      room_id: roomId,
      zone_id: zoneId,
      zone_name: z.name,
      at: new Date().toISOString(),
      phase: z.live.phase,
      kind: "test_shot",
      status: "test",
      reason: `Manual test shot (${duration_s}s)`,
      size_pct: Number(((cmdL / (z.plant_count * z.substrate_l_per_plant)) * 100).toFixed(1)),
      duration_s,
      commanded_l: cmdL,
      metered_l: Number((cmdL * 0.99).toFixed(2)),
      flow_verdict: "ok",
      vwc_before: before,
      vwc_after: after,
      ec_before: z.live.ec,
    };
    state.shots.unshift(shot);
    return { shot };
  },

  async upsertTimer(roomId: string, program: TimerProgram): Promise<{ timer: TimerProgram }> {
    const b = findBundle(roomId);
    const next = { ...program, id: program.id || `timer-${Date.now()}`, room_id: roomId };
    b.timers = [...b.timers.filter((t) => t.id !== next.id), next];
    return { timer: next };
  },

  async deleteTimer(roomId: string, timerId: string): Promise<{ deleted: boolean }> {
    const b = findBundle(roomId);
    b.timers = b.timers.filter((t) => t.id !== timerId);
    return { deleted: true };
  },

  async projectedTimers(roomId: string): Promise<{ intents: PlannedIntent[] }> {
    const b = findBundle(roomId);
    const intents: PlannedIntent[] = [];
    const now = Date.now();
    for (const t of b.timers) {
      const freq = t.frequency_per_day ?? 4;
      for (let i = 0; i < freq; i++) {
        for (const z of t.zones) {
          intents.push({
            program_id: t.id,
            program_name: t.name,
            zone_id: z,
            at: new Date(now + (i + 1) * 3 * 3600_000).toISOString(),
            duration_s: t.duration_s,
          });
        }
      }
    }
    return { intents };
  },

  async savePlan(roomId: string, plan: GrowPlan): Promise<{ plan: GrowPlan }> {
    const b = findBundle(roomId);
    b.plan = structuredClone(plan);
    return { plan: structuredClone(plan) };
  },

  async applyPlanStage(roomId: string, stage_name: string): Promise<{ room: Room; zones_updated: number }> {
    const b = findBundle(roomId);
    const stage = b.plan?.stages.find((s) => s.name === stage_name);
    if (!stage) throw new Error("Stage not found");
    b.room.grow_stage = stage.name;
    b.room.steering_mode = stage.steering;
    for (const z of b.zones) {
      z.params.p1_target = stage.p1_target;
      z.params.p2_threshold = stage.p2_threshold;
      z.params.dryback_target = stage.dryback_target;
      z.params.ec_target_p2 = stage.ec_target_p2;
      z.params.p2_shot_size = stage.p2_shot_size;
    }
    return { room: structuredClone(b.room), zones_updated: b.zones.length };
  },

  async runDose(
    roomId: string,
    pumpId: string,
    dose_ml: number,
    bench_calibration = false,
  ): Promise<{ room: Room; dosed_ml: number }> {
    const b = findBundle(roomId);
    const p = b.dosing_pumps.find((x) => x.id === pumpId);
    if (!p) throw new Error("Pump not found");
    const st = (b.room.manifold_state ??= {
      pump_power_on: false,
      pump_master_on: false,
      pump_watts: 0,
      recirc_valve_on: false,
      manifold_intake_on: false,
      main_line_on: false,
      fill_valve_on: false,
      waste_valve_on: false,
      flush_valve_on: false,
      tank_full_sensor: false,
      leak_detected: false,
      zone_valves_on: [],
      zone_flush_valves_on: [],
      tank_last_filled: null,
      active_sequence: null,
      sequence_log: [],
    });
    if (st.leak_detected) throw new Error("Blocked: active sump water leak detected");
    p.stock_remaining_l = Math.max(0, Number((p.stock_remaining_l - dose_ml / 1000).toFixed(2)));
    p.last_dose_at = new Date().toISOString();
    if (!bench_calibration) {
      if ((p.recipe_role === "balance" || p.product.toLowerCase().includes("balance")) && b.room.env.feed_ph) {
        b.room.env.feed_ph = Number(Math.min(6.4, b.room.env.feed_ph + 0.08).toFixed(2));
      } else if (b.room.env.feed_ec) {
        b.room.env.feed_ec = Number(Math.min(3.8, b.room.env.feed_ec + (dose_ml / 1000) * 0.35).toFixed(2));
      }
    }
    st.sequence_log.unshift({
      id: `seq-${Date.now()}`,
      at: new Date().toISOString(),
      action: `${bench_calibration ? "Bench Calibration" : "Sequenced Dose"} · ${p.name} (${dose_ml} mL)`,
      outcome: "ok",
      steps: bench_calibration
        ? ["Bench Calibration mode: recirculation bypassed (tube disconnected)", `Dosed ${dose_ml} mL via ${p.name}`]
        : [
            `Isolated mainline & ${b.zones.length} table solenoids OFF`,
            "Opened Recirculation + Manifold Intake solenoids (readback ON)",
            "Started Pump Power + Master Relay (286 W confirmed >= 100 W min)",
            `Pre-mix complete (${b.room.manifold?.recirc_premix_s ?? 120}s) → Dosed ${dose_ml} mL via ${p.name}`,
            `Post-mix complete (${b.room.manifold?.recirc_postmix_s ?? 300}s) → Pump OFF → Recirc OFF`,
          ],
    });
    st.sequence_log = st.sequence_log.slice(0, 20);
    return { room: structuredClone(b.room), dosed_ml: dose_ml };
  },

  async runManifoldSequence(
    roomId: string,
    body: { action: string; zone_id?: number; duration_s?: number; skip_fill?: boolean },
  ): Promise<{ room: Room; action: string }> {
    const b = findBundle(roomId);
    const st = (b.room.manifold_state ??= {
      pump_power_on: false,
      pump_master_on: false,
      pump_watts: 0,
      recirc_valve_on: false,
      manifold_intake_on: false,
      main_line_on: false,
      fill_valve_on: false,
      waste_valve_on: false,
      flush_valve_on: false,
      tank_full_sensor: false,
      leak_detected: false,
      zone_valves_on: [],
      zone_flush_valves_on: [],
      tank_last_filled: null,
      active_sequence: null,
      sequence_log: [],
    });
    if (body.action === "all_off") {
      b.room.watering_enabled = false;
      b.room.dosing_hold = false;
      Object.assign(st, {
        pump_power_on: false,
        pump_master_on: false,
        pump_watts: 0,
        recirc_valve_on: false,
        manifold_intake_on: false,
        main_line_on: false,
        fill_valve_on: false,
        waste_valve_on: false,
        flush_valve_on: false,
        zone_valves_on: [],
        zone_flush_valves_on: [],
        active_sequence: null,
      });
      b.zones.forEach((z) => (z.live.valve_open = false));
      return { room: structuredClone(b.room), action: body.action };
    }
    if (st.leak_detected) throw new Error("Blocked: active sump water leak detected");
    if (body.action === "batch_refill") {
      const maxEc = b.room.manifold?.double_dose_max_ec ?? 2.0;
      if (body.skip_fill && (b.room.env.feed_ec ?? 0) >= maxEc) {
        throw new Error(`Double-dose guard: Tank EC is already ${(b.room.env.feed_ec ?? 0).toFixed(2)} mS/cm (>= ${maxEc} mS/cm).`);
      }
      const stage = b.room.manifold?.batch_recipe_stage ?? "Flower";
      if (!body.skip_fill) {
        b.room.env.tank_level_pct = 98;
        b.room.env.tank_litres = Number((0.98 * b.room.env.tank_capacity_l).toFixed(1));
        st.tank_full_sensor = true;
      }
      b.room.env.feed_ec = stage === "Veg" ? 2.25 : stage === "Ripen" ? 2.05 : 2.85;
      b.room.env.feed_ph = 5.9;
      st.tank_last_filled = new Date().toISOString();
      st.sequence_log.unshift({
        id: `seq-${Date.now()}`,
        at: new Date().toISOString(),
        action: `${body.skip_fill ? "Full-Tank Dose" : "Batch Refill"} · ${stage}`,
        outcome: "ok",
        steps: [
          "Isolated mainline & all table solenoids OFF",
          body.skip_fill ? "Skipped RO fill (tank full, EC verified)" : "RO Fill Valve ON → Tank Full confirmed → Fill OFF",
          "Recirc + Manifold Intake ON → Pump Power ON (286 W confirmed)",
          `Ordered ${stage} recipe dosed → Post-mix 5 min → pH 5.90 / EC ${b.room.env.feed_ec} mS verified`,
          "Pump OFF → Recirc & Manifold Intake OFF",
        ],
      });
    } else {
      const secs = body.duration_s ?? 15;
      const zName = b.zones.find((z) => z.id === body.zone_id)?.name;
      st.sequence_log.unshift({
        id: `seq-${Date.now()}`,
        at: new Date().toISOString(),
        action: body.action === "flush_table" ? `Flush ${zName ?? "Table"} (${secs}s)` : `${body.action} (${secs}s)`,
        outcome: "ok",
        steps: [
          "Isolated non-target solenoids OFF",
          `Opened target path → Pump ON (286 W) → Held ${secs}s`,
          "Reverse shutdown: Pump OFF → Solenoids OFF",
        ],
      });
    }
    st.sequence_log = st.sequence_log.slice(0, 20);
    return { room: structuredClone(b.room), action: body.action };
  },

  async toggleSolenoid(
    roomId: string,
    body: { solenoid: string; on: boolean; zone_id?: number },
  ): Promise<{ room: Room }> {
    const b = findBundle(roomId);
    const st = (b.room.manifold_state ??= {
      pump_power_on: false,
      pump_master_on: false,
      pump_watts: 0,
      recirc_valve_on: false,
      manifold_intake_on: false,
      main_line_on: false,
      fill_valve_on: false,
      waste_valve_on: false,
      flush_valve_on: false,
      tank_full_sensor: false,
      leak_detected: false,
      zone_valves_on: [],
      zone_flush_valves_on: [],
      tank_last_filled: null,
      active_sequence: null,
      sequence_log: [],
    });
    const hasPath = (s: typeof st) =>
      s.recirc_valve_on ||
      s.waste_valve_on ||
      s.flush_valve_on ||
      (s.main_line_on && (s.zone_valves_on.length > 0 || s.zone_flush_valves_on.length > 0));
    if (body.on && (body.solenoid === "pump_master" || body.solenoid === "pump_power") && !hasPath(st)) {
      throw new Error("Dead-head protection: open Recirculation, Mainline + Table, Flush, or Waste BEFORE Pump Power!");
    }
    const apply = (s: typeof st) => {
      if (body.solenoid === "pump_power") s.pump_power_on = body.on;
      else if (body.solenoid === "pump_master") s.pump_master_on = body.on;
      else if (body.solenoid === "recirc") s.recirc_valve_on = body.on;
      else if (body.solenoid === "manifold_intake") s.manifold_intake_on = body.on;
      else if (body.solenoid === "fill") s.fill_valve_on = body.on;
      else if (body.solenoid === "main_line") s.main_line_on = body.on;
      else if (body.solenoid === "flush") s.flush_valve_on = body.on;
      else if (body.solenoid === "waste") s.waste_valve_on = body.on;
      else if (body.solenoid === "zone_valve" && body.zone_id) {
        s.zone_valves_on = body.on
          ? Array.from(new Set([...s.zone_valves_on, body.zone_id]))
          : s.zone_valves_on.filter((x) => x !== body.zone_id);
      } else if (body.solenoid === "zone_flush" && body.zone_id) {
        s.zone_flush_valves_on = body.on
          ? Array.from(new Set([...s.zone_flush_valves_on, body.zone_id]))
          : s.zone_flush_valves_on.filter((x) => x !== body.zone_id);
      }
    };
    apply(st);
    if (!body.on && !hasPath(st)) {
      st.pump_master_on = false;
      st.pump_power_on = false;
    }
    st.pump_watts = st.pump_master_on ? 284 : 0;
    return { room: structuredClone(b.room) };
  },

  async setPumpPrime(
    roomId: string,
    body: { pump_id?: string; active: boolean },
  ): Promise<{ ok: boolean }> {
    const b = findBundle(roomId);
    for (const p of b.dosing_pumps) {
      if (!body.pump_id || p.id === body.pump_id) {
        p.prime_active = body.active;
      }
    }
    return { ok: true };
  },

  async setSumpLeak(roomId: string, leaking: boolean): Promise<{ room: Room }> {
    const b = findBundle(roomId);
    const st = (b.room.manifold_state ??= {
      pump_power_on: false,
      pump_master_on: false,
      pump_watts: 0,
      recirc_valve_on: false,
      manifold_intake_on: false,
      main_line_on: false,
      fill_valve_on: false,
      waste_valve_on: false,
      flush_valve_on: false,
      tank_full_sensor: false,
      leak_detected: false,
      zone_valves_on: [],
      zone_flush_valves_on: [],
      tank_last_filled: null,
      active_sequence: null,
      sequence_log: [],
    });
    st.leak_detected = leaking;
    if (leaking) {
      await this.runManifoldSequence(roomId, { action: "all_off" });
      b.room.hardware_fault_latch = "Sump water leak detected — STOP ALL executed (CS-321)";
    }
    return { room: structuredClone(b.room) };
  },

  async listShots(roomId?: string, limit = 100): Promise<{ shots: ShotEvent[] }> {
    const filtered = roomId ? state.shots.filter((s) => s.room_id === roomId) : state.shots;
    return { shots: structuredClone(filtered.slice(0, limit)) };
  },

  async listRuns(roomId?: string): Promise<{ runs: GrowRun[] }> {
    const filtered = roomId ? state.runs.filter((r) => r.room_id === roomId) : state.runs;
    return { runs: structuredClone(filtered) };
  },

  async saveRun(body: { room_id: string; name: string; cultivar: string; notes?: string }): Promise<{ run: GrowRun }> {
    const b = findBundle(body.room_id);
    const run: GrowRun = {
      id: `run-${Date.now()}`,
      room_id: b.room.id,
      name: body.name,
      cultivar: body.cultivar,
      substrate: b.room.substrate,
      started_at: new Date(Date.now() - b.room.grow_day * 86400_000).toISOString(),
      ended_at: new Date().toISOString(),
      total_days: b.room.grow_day,
      avg_vwc: 65.1,
      avg_ec: 5.0,
      avg_dryback_pct: 20.1,
      total_water_l: 810,
      notes: body.notes ?? "",
    };
    state.runs.unshift(run);
    return { run };
  },

  async listAlerts(onlyActive = false): Promise<{ alerts: AlertRecord[] }> {
    return { alerts: structuredClone(onlyActive ? state.alerts.filter((a) => a.active) : state.alerts) };
  },

  async dismissAlert(alertId: string): Promise<{ dismissed: boolean }> {
    const a = state.alerts.find((x) => x.id === alertId);
    if (a) {
      a.active = false;
      a.resolved_at = new Date().toISOString();
    }
    return { dismissed: Boolean(a) };
  },

  async listAlertRules(): Promise<{ rules: AlertRule[] }> {
    return { rules: structuredClone(state.rules) };
  },

  async upsertAlertRule(rule: AlertRule): Promise<{ rule: AlertRule }> {
    const next = { ...rule, id: rule.id || `rule-${Date.now()}` };
    state.rules = [...state.rules.filter((r) => r.id !== next.id), next];
    return { rule: next };
  },

  async deleteAlertRule(ruleId: string): Promise<{ deleted: boolean }> {
    state.rules = state.rules.filter((r) => r.id !== ruleId);
    return { deleted: true };
  },

  async errorCodes(): Promise<{ codes: ErrorCodeInfo[] }> {
    return { codes: ERROR_CODES };
  },

  async listChanges(): Promise<{ changes: ChangeLogEntry[] }> {
    return { changes: structuredClone(state.changes) };
  },

  async revertChange(changeId: string): Promise<{ change: ChangeLogEntry }> {
    const chg = state.changes.find((c) => c.id === changeId);
    if (!chg) throw new Error("Change not found");
    if (!chg.reverted && chg.room_id && chg.zone_id) {
      const b = findBundle(chg.room_id);
      const z = b.zones.find((x) => x.id === chg.zone_id);
      if (z) z.params = JSON.parse(chg.before_json);
      chg.reverted = true;
    }
    return { change: structuredClone(chg) };
  },

  async getSettings(): Promise<{ settings: AppSettings }> {
    return { settings: structuredClone(state.settings) };
  },

  async saveSettings(body: Partial<AppSettings>): Promise<{ settings: AppSettings }> {
    Object.assign(state.settings, body);
    return { settings: structuredClone(state.settings) };
  },

  async searchHaEntities(q: string): Promise<{ entities: HaEntity[] }> {
    const all: HaEntity[] = [
      { entity_id: "switch.demo_pump", state: "off", unit_of_measurement: null, friendly_name: "Flower A Main Pump", last_changed: null },
      { entity_id: "switch.demo_main_line", state: "off", unit_of_measurement: null, friendly_name: "Flower A Main Line Valve", last_changed: null },
      { entity_id: "switch.demo_zone_1_valve", state: "off", unit_of_measurement: null, friendly_name: "Flower A Zone 1 Solenoid", last_changed: null },
      { entity_id: "sensor.demo_feed_ec", state: "2.65", unit_of_measurement: "mS/cm", friendly_name: "Flower A Feed EC", last_changed: null },
      { entity_id: "sensor.demo_feed_ph", state: "5.88", unit_of_measurement: "pH", friendly_name: "Flower A Feed pH", last_changed: null },
      { entity_id: "sensor.demo_tank_level", state: "76.0", unit_of_measurement: "%", friendly_name: "Flower A Tank Level", last_changed: null },
      { entity_id: "input_text.demo_active_shot", state: "", unit_of_measurement: null, friendly_name: "Flower A CS-617 Watchdog Helper", last_changed: null },
    ];
    const s = q.trim().toLowerCase();
    return { entities: s ? all.filter((e) => e.entity_id.includes(s) || (e.friendly_name ?? "").toLowerCase().includes(s)) : all };
  },

  async testHaConnection(): Promise<{ connected: boolean }> {
    return { connected: false };
  },

  async watchdogBlueprint(): Promise<{ filename: string; yaml: string }> {
    return { filename: "crop_steering_watchdog.yaml", yaml: BLUEPRINT_YAML };
  },

  async demoStep(minutes = 30): Promise<{ stepped_minutes: number }> {
    for (const b of state.rooms) {
      for (const z of b.zones) {
        if (z.live.vwc !== null) {
          const drop = (b.room.env.lights_on ? 1.5 : 0.75) * (minutes / 60);
          z.live.vwc = Number(Math.max(30, z.live.vwc - drop).toFixed(1));
          z.live.dryback_pct = Number(Math.max(0, ((z.live.peak_vwc - z.live.vwc) / z.live.peak_vwc) * 100).toFixed(1));
          z.live.minutes_since_shot += minutes;
          if (b.room.watering_enabled && z.enabled && z.live.vwc < z.params.p2_threshold) {
            const before = z.live.vwc;
            z.live.vwc = Number(Math.min(z.params.field_capacity, z.live.vwc + 3.0).toFixed(1));
            z.live.daily_vol_l = Number((z.live.daily_vol_l + 2.24).toFixed(2));
            z.live.shot_count_today += 1;
            z.live.minutes_since_shot = 0;
            state.shots.unshift({
              id: `sim-${Date.now()}-${z.id}`,
              room_id: b.room.id,
              zone_id: z.id,
              zone_name: z.name,
              at: new Date().toISOString(),
              phase: z.live.phase,
              kind: "p2_topup",
              status: "completed",
              reason: `P2 top-up VWC ${before.toFixed(1)}<${z.params.p2_threshold}`,
              size_pct: z.params.p2_shot_size,
              duration_s: 210,
              commanded_l: 2.24,
              metered_l: 2.22,
              flow_verdict: "ok",
              vwc_before: before,
              vwc_after: z.live.vwc,
              ec_before: z.live.ec,
            });
          }
        }
      }
    }
    return { stepped_minutes: minutes };
  },

  async demoToggleLights(roomId: string): Promise<{ lights_on: boolean }> {
    const b = findBundle(roomId);
    b.room.env.lights_on = !b.room.env.lights_on;
    for (const z of b.zones) {
      z.live.phase = b.room.env.lights_on ? "P0" : "P3";
    }
    return { lights_on: b.room.env.lights_on };
  },

  async demoReset(): Promise<{ reset: boolean }> {
    state = buildInitialState();
    return { reset: true };
  },
};
