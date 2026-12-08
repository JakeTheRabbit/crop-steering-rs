/**
 * Static Home Assistant facility parity inventory.
 *
 * The GitHub Pages demo (VITE_STATIC_DEMO=1) renders this module directly.
 * It does not call the API. Replace `PARITY_DOMAINS` with Ben's live HA
 * inventory later and keep these types stable.
 *
 * `module` is a path that exists in this repository. It is null when no
 * crop-steering-rs module covers the domain — callers must not invent one.
 */

export type ParityStatus = "ported" | "partial" | "not_started";

export const PARITY_GROUPS = [
  "Irrigation & safety",
  "Nutrition & water",
  "Plans & recipes",
  "Alerts & history",
  "Intelligence",
  "Climate & environment",
  "Facility & site",
] as const;

export type ParityGroup = (typeof PARITY_GROUPS)[number];

export interface ParityModuleRef {
  path: string;
  role: string;
}

export interface ParityDomain {
  id: string;
  group: ParityGroup;
  /** Home Assistant automation domain shown on the map. */
  name: string;
  /** HA entity domain or automation area this row corresponds to. */
  ha: string;
  status: ParityStatus;
  /** Primary crop-steering-rs module, crate, or path. Null when none exists. */
  module: string | null;
  related: ParityModuleRef[];
  summary: string;
  notes: string;
}

export const PARITY_STATUS_LABEL: Record<ParityStatus, string> = {
  ported: "Ported",
  partial: "Partial",
  not_started: "Not started",
};

export const PARITY_DOMAINS: readonly ParityDomain[] = [
  {
    id: "p0-p3-irrigation",
    group: "Irrigation & safety",
    name: "P0–P3 irrigation & shot timing",
    ha: "switch / valve — zone, main line, pump",
    status: "ported",
    module: "crates/engine/src/decide.rs",
    related: [
      {
        path: "crates/engine/src/shot_length.rs",
        role: "Shot duration from substrate volume, flow, and the max-shot cap",
      },
      {
        path: "crates/engine/src/timers.rs",
        role: "one_off, recycle, and simple timer programs",
      },
      {
        path: "crates/controller/src/actuator.rs",
        role: "Readback-verified shot execution and crash recovery",
      },
    ],
    summary:
      "Daily P0–P3 steering state machine, shot size, and valve timing.",
    notes:
      "decide() owns dryback, ramp, maintenance, and emergency shots. The controller tick schedules them; actuator::execute_shot opens valves only after readback.",
  },
  {
    id: "ec-vwc-fusion",
    group: "Irrigation & safety",
    name: "EC / VWC fusion",
    ha: "sensor — substrate VWC and pore EC",
    status: "ported",
    module: "crates/engine/src/fusion.rs",
    related: [],
    summary:
      "Multi-probe fusion for volumetric water content and pore EC.",
    notes:
      "fuse_probes drops stale and outlier probes, is_probe_flat flags a stuck sensor, pick_sibling covers a blind P1, and detect_vmax learns the substrate plateau.",
  },
  {
    id: "guard-chain",
    group: "Irrigation & safety",
    name: "Guard chain, kill switch & watchdog",
    ha: "automation — CS-617 dead-man blueprint",
    status: "ported",
    module: "crates/controller/src/safety.rs",
    related: [
      {
        path: "crates/engine/src/guards.rs",
        role: "Pump capacity and shot-priority ordering",
      },
      {
        path: "crates/controller/src/actuator.rs",
        role: "Stop All closes zone valves, main line, and pump",
      },
      {
        path: "ha-blueprint/crop_steering_watchdog.yaml",
        role: "External HA watchdog if the host dies mid-shot (CS-617)",
      },
    ],
    summary:
      "Fail-closed guard chain, room kill switch, and the external HA watchdog.",
    notes:
      "evaluate_guards checks room active, fault latch, dosing hold, kill switch, zone enable, manual override, valve mapping, external holds, waste valve, tank level, feed band, and max-shot cap. The blueprint is the independent second guard.",
  },
  {
    id: "dosing-calibration",
    group: "Nutrition & water",
    name: "Dosing & calibration",
    ha: "number + button — peristaltic pumps",
    status: "ported",
    module: "crates/engine/src/learner.rs",
    related: [
      {
        path: "crates/controller/src/lib.rs",
        role: "Operator-confirmed run_dose with the in-process 600s cap (CS-801)",
      },
      {
        path: "crates/server/src/api.rs",
        role: "calibrate_feed and calibrate_pump endpoints",
      },
    ],
    summary:
      "Manual nutrient dosing plus two-point feed probe and pump calibration.",
    notes:
      "compute_two_point_calibration fits feed pH and EC (slope, offset, efficiency). compute_pump_calibration stores mL/s from a catch test. Doses are operator-confirmed. There is no closed-loop nutrient PID in this module.",
  },
  {
    id: "dosing-backstop",
    group: "Nutrition & water",
    name: "Independent dosing backstop",
    ha: "automation — nutrient-pump dead-man",
    status: "not_started",
    module: null,
    related: [],
    summary:
      "A Home Assistant guard that stops dosing pumps if this controller is down.",
    notes:
      "No module. CS-801 rejects an over-long dose inside the controller process, and the CS-617 blueprint watches irrigation valves, the main line, and the irrigation pump. Neither is an independent backstop for nutrient pumps.",
  },
  {
    id: "substrate-curves",
    group: "Nutrition & water",
    name: "Substrate calibration curves",
    ha: "sensor — raw substrate dielectric to VWC",
    status: "not_started",
    module: null,
    related: [],
    summary:
      "Per-sensor curves from raw substrate readings to calibrated VWC.",
    notes:
      "No module. SubstrateProfile is a preset enum (rockwool, coco, generic) used to pick default targets. Feed-probe calibration is a separate two-point line on pH and EC, not a substrate curve.",
  },
  {
    id: "tank-pump-graphic",
    group: "Nutrition & water",
    name: "Tank / pump graphic",
    ha: "dashboard — reservoir and pump schematic",
    status: "not_started",
    module: null,
    related: [],
    summary: "A schematic of the feed tank, pumps, and valves.",
    notes:
      "No module. The dosing page shows numeric tank, EC, pH, and pump cards. It does not draw a tank or pump graphic.",
  },
  {
    id: "water-supply-gates",
    group: "Nutrition & water",
    name: "Water-supply gates",
    ha: "binary_sensor / switch — RO, inlet pressure, fill valve",
    status: "not_started",
    module: null,
    related: [],
    summary:
      "Permissives for source water before the room is allowed to irrigate.",
    notes:
      "No module. Feed-tank minimum (CS-901 / CS-902) is one check inside the irrigation guard chain. Nothing here models RO-ready, inlet pressure, or a fill-valve permissive.",
  },
  {
    id: "grow-plan-recipes",
    group: "Plans & recipes",
    name: "Grow plan & recipes",
    ha: "input — stage schedule and cultivar recipe JSON",
    status: "ported",
    module: "crates/ha/src/recipes_seed.rs",
    related: [
      {
        path: "crates/engine/src/timers.rs",
        role: "Deterministic timer programs and the projected shot schedule",
      },
      {
        path: "crates/store/src/models.rs",
        role: "GrowPlan and StrainRecipe records",
      },
      {
        path: "crates/server/src/api.rs",
        role: "Plan upsert and recipe apply endpoints",
      },
    ],
    summary:
      "Stage-based grow plans, Athena cultivar recipes, and timer programs.",
    notes:
      "recipes_seed.rs builds the hourly Athena profiles. Grow plans store stage windows and steering targets. Timer programs project lights-on, lights-off, and custom windows.",
  },
  {
    id: "commissioning-wizard",
    group: "Plans & recipes",
    name: "Commissioning wizard",
    ha: "config flow — guided room bring-up",
    status: "not_started",
    module: null,
    related: [],
    summary:
      "A guided wizard for a new room: hardware map, probes, catch test, and watering left off.",
    notes:
      "No wizard module. Settings can add a room that starts with watering off, and climate discovery can suggest entity matches. Those are separate actions, not a commissioning flow.",
  },
  {
    id: "alerts-rules",
    group: "Alerts & history",
    name: "Alerts & rules",
    ha: "persistent_notification + webhook",
    status: "ported",
    module: "crates/controller/src/monitors.rs",
    related: [
      {
        path: "crates/engine/src/error_codes.rs",
        role: "CS-1xx–CS-9xx catalog",
      },
    ],
    summary:
      "Active CS-xxx alerts and custom threshold rules with cooldown.",
    notes:
      "evaluate_alert_rules covers vwc_low, ec_high, tank_low, ph_high, and ph_low. dispatch_alert writes the alert log and can call a webhook. Notify targets are a free-text service name; the service catalog is a separate row.",
  },
  {
    id: "changelog-revert",
    group: "Alerts & history",
    name: "Change log & revert",
    ha: "audit — reversible target and setting edits",
    status: "partial",
    module: "crates/store/src/lib.rs",
    related: [],
    summary:
      "Edits are logged. Revert restores zone targets only.",
    notes:
      "record_change stores the actor, summary, and JSON before/after for zone targets, rooms, and zone hardware. revert_change writes the previous payload back only when entity_type is zone_params. Other entries are marked reverted and left in place.",
  },
  {
    id: "notify-catalog",
    group: "Alerts & history",
    name: "HA notify catalog",
    ha: "notify.* service directory",
    status: "partial",
    module: "crates/ha/src/client.rs",
    related: [
      {
        path: "crates/controller/src/monitors.rs",
        role: "Sends rule.notify_target as an opaque service name",
      },
    ],
    summary:
      "Delivery to a named notify service exists. A catalog of installed notify services does not.",
    notes:
      "HardwareBackend::notify calls notify.<service> when the caller passes a target, and also creates a persistent_notification. Nothing lists or discovers the notify services on the Home Assistant instance. Alert rules store whatever string the operator types.",
  },
  {
    id: "analytics-runs-golden",
    group: "Alerts & history",
    name: "Analytics, runs & golden run",
    ha: "history — 24h dryback, run snapshots, golden curve",
    status: "ported",
    module: "crates/engine/src/learner.rs",
    related: [
      {
        path: "crates/store/src/models.rs",
        role: "GrowRun with is_golden and a 24h reference_curve",
      },
      {
        path: "crates/store/src/lib.rs",
        role: "set_golden_run pins one run per comparison set",
      },
      {
        path: "crates/server/src/api.rs",
        role: "room_analytics summarizes the last 24 hours",
      },
    ],
    summary:
      "Overnight dryback stats, harvest-run snapshots, and a pinned golden curve.",
    notes:
      "analyze_dryback computes dryback, drying velocity, and VWC/EC range from telemetry. A golden run stores a 72-point reference curve for the zone chart overlay. Long-window export is a separate row.",
  },
  {
    id: "long-history-csv",
    group: "Alerts & history",
    name: "Long history & CSV export",
    ha: "history — multi-month archive and CSV download",
    status: "partial",
    module: "crates/store/src/lib.rs",
    related: [
      {
        path: "crates/server/src/api.rs",
        role: "room_analytics always queries a 24 hour window",
      },
    ],
    summary:
      "Telemetry rows are stored. A long archive and CSV export are not.",
    notes:
      "append_telemetry writes telemetry_samples and list_telemetry can read any hour window. There is no retention policy, no compaction, and no CSV writer. The analytics API is fixed at 24 hours. Inspector chart presets are display windows, not an export.",
  },
  {
    id: "harvest-store",
    group: "Alerts & history",
    name: "Harvest store",
    ha: "inventory — lot, yield, wet and dry weight",
    status: "not_started",
    module: null,
    related: [],
    summary: "A store for harvest lots and yield, separate from run comparison.",
    notes:
      "No module. GrowRun snapshots (cultivar, average VWC/EC/dryback, total water, golden curve) are the run-comparison feature above. They do not record lot identity or harvest weight.",
  },
  {
    id: "ai-control",
    group: "Intelligence",
    name: "AI control",
    ha: "advisory — per-room judge powers",
    status: "ported",
    module: "crates/controller/src/ai.rs",
    related: [],
    summary:
      "Eight per-room judges, dry-run by default, envelopes, and rescue rollback.",
    notes:
      "run_ai_cycle evaluates advance_phase, ramp_control, set_probe_aside, ec_mode, nudge_setpoints, plan_catch_up, set_targets_from_achievable, and tune_shot_sizes. Dry-run logs would_act without writing. Rescue shots roll back and pause AI (CS-404).",
  },
  {
    id: "mcp",
    group: "Intelligence",
    name: "MCP",
    ha: "stdio — read and preview tools",
    status: "ported",
    module: "crates/mcp/src/main.rs",
    related: [],
    summary:
      "JSON-RPC MCP server for rooms, shots, alerts, error codes, and target preview.",
    notes:
      "The crop-steering-mcp binary exposes list_rooms, get_room_status, list_shots, list_alerts, lookup_error_code, and preview_target_changes. Tools do not operate hardware. That limit is the design of this server, not a missing half.",
  },
  {
    id: "twin",
    group: "Intelligence",
    name: "Digital twin",
    ha: "simulation — 24h what-if replay",
    status: "ported",
    module: "crates/engine/src/twin.rs",
    related: [],
    summary:
      "Replay room telemetry through decide() before any valve moves.",
    notes:
      "simulate_what_if returns the simulated VWC and EC trace plus baseline-versus-proposed water, shots, dryback, and end EC.",
  },
  {
    id: "radar",
    group: "Intelligence",
    name: "Plant stress & hardware radar",
    ha: "diagnostic — zone health score",
    status: "ported",
    module: "crates/engine/src/radar.rs",
    related: [],
    summary:
      "0–100 zone health, stress and hardware findings, and salt mass balance.",
    notes:
      "analyze_zone_radar flags stomatal closure, a weeping valve, hydrophobic channeling, EC drift, and estimates runoff and salt balance. evaluate_catch_test scores an emitter catch.",
  },
  {
    id: "climate-ac",
    group: "Climate & environment",
    name: "Climate PID — AC",
    ha: "climate.* — HVAC setpoint",
    status: "ported",
    module: "crates/engine/src/climate.rs",
    related: [
      {
        path: "crates/controller/src/climate.rs",
        role: "tick_room_climate writes the mapped climate entity",
      },
    ],
    summary: "Closed-loop AC / heat PID with deadband and setpoint trim.",
    notes:
      "evaluate_climate_control runs Kp/Ki/Kd on air temperature, clamps the integral, and emits cool, heat, fan_only, or off plus a trimmed setpoint.",
  },
  {
    id: "climate-dehu",
    group: "Climate & environment",
    name: "Climate PID — dehumidifiers",
    ha: "humidifier.* / switch.* — stage 1, stage 2, humidifier",
    status: "ported",
    module: "crates/engine/src/climate.rs",
    related: [
      {
        path: "crates/controller/src/climate.rs",
        role: "Applies staged dehumidifier and humidifier outputs",
      },
    ],
    summary:
      "Staged dehumidifiers and a humidifier that cannot run at the same time.",
    notes:
      "Stage 1 follows the RH deadband. Stage 2 comes on further above target. The humidifier runs only when both dehumidifier stages are off.",
  },
  {
    id: "climate-co2",
    group: "Climate & environment",
    name: "Climate PID — CO2",
    ha: "switch — CO2 injection valve",
    status: "ported",
    module: "crates/engine/src/climate.rs",
    related: [
      {
        path: "crates/controller/src/climate.rs",
        role: "Drives the mapped CO2 valve",
      },
    ],
    summary: "CO2 injection with lights, exhaust, and ceiling interlocks.",
    notes:
      "Injection requires lights on, stays off at or above the 1800 ppm ceiling, and holds while the exhaust interlock sees the exhaust fan at 25% or more.",
  },
  {
    id: "climate-vent",
    group: "Climate & environment",
    name: "Climate PID — venting",
    ha: "fan.* — exhaust, intake, circulation",
    status: "ported",
    module: "crates/engine/src/climate.rs",
    related: [
      {
        path: "crates/controller/src/climate.rs",
        role: "Writes exhaust, intake, and circulation percentages",
      },
    ],
    summary: "Negative-pressure venting and canopy circulation.",
    notes:
      "Exhaust rises for CO2 purge, high temperature, and high RH, including a night minimum when night venting is enabled. Intake tracks exhaust by intake_ratio. Circulation speed tracks the air-velocity target.",
  },
  {
    id: "climate-dimmer",
    group: "Climate & environment",
    name: "Climate PID — canopy dimmer",
    ha: "light.* — canopy PPFD dimmer",
    status: "ported",
    module: "crates/engine/src/climate.rs",
    related: [
      {
        path: "crates/controller/src/climate.rs",
        role: "Writes light brightness percent",
      },
    ],
    summary: "Canopy dimmer with thermal foldback.",
    notes:
      "Dimmer percent follows target PPFD over max fixture PPFD. At 31.5°C the canopy is capped at 60%. At 34.5°C lights are forced off.",
  },
  {
    id: "light-hours",
    group: "Climate & environment",
    name: "Light hours",
    ha: "schedule — photoperiod and recipe hour",
    status: "ported",
    module: "crates/engine/src/clock.rs",
    related: [
      {
        path: "crates/controller/src/climate.rs",
        role: "resolve_recipe_hour picks the active hourly setpoint",
      },
      {
        path: "crates/ha/src/recipes_seed.rs",
        role: "Hourly lights-on profile inside each recipe stage",
      },
    ],
    summary:
      "Photoperiod clock and per-hour recipe lights, including overnight schedules.",
    notes:
      "compute_photoperiod handles daytime and overnight on/off hours, grow-day rollover, and an optional physical light-entity override. This row is the crop light schedule, not general room lighting scenes.",
  },
  {
    id: "lighting-scenes",
    group: "Climate & environment",
    name: "General lighting scenes",
    ha: "scene.* — work lights and room scenes",
    status: "not_started",
    module: null,
    related: [],
    summary: "Home Assistant scenes other than the canopy photoperiod.",
    notes:
      "No module. Canopy dimming and the photoperiod clock are the climate rows above. Nothing activates scene entities for work lights or other room scenes.",
  },
  {
    id: "chiller-plant",
    group: "Climate & environment",
    name: "Chiller plant",
    ha: "climate / water_heater — process chiller or glycol loop",
    status: "not_started",
    module: null,
    related: [],
    summary: "Dedicated chiller or process-water loop, separate from room AC.",
    notes:
      "No module. Room air conditioning is the climate.* PID above. There is no chiller-plant, glycol, or process-water controller.",
  },
  {
    id: "energy-power",
    group: "Facility & site",
    name: "Energy & power",
    ha: "sensor — kWh, demand, circuit power",
    status: "not_started",
    module: null,
    related: [],
    summary: "Facility energy and power metering.",
    notes:
      "No module. Nothing reads kWh, circuit power, or demand meters.",
  },
  {
    id: "security-presence-cameras",
    group: "Facility & site",
    name: "Security, presence & cameras",
    ha: "camera / device_tracker / alarm_control_panel",
    status: "not_started",
    module: null,
    related: [],
    summary: "Presence, alarm, and camera automations.",
    notes:
      "No module. The tree has no camera, presence, or alarm integration.",
  },
];

export interface ParityCounts {
  total: number;
  ported: number;
  partial: number;
  notStarted: number;
  /** Share of domains whose status is exactly `ported`, 0–100. */
  portedPct: number;
}

export function parityCounts(
  domains: readonly ParityDomain[] = PARITY_DOMAINS,
): ParityCounts {
  const total = domains.length;
  const ported = domains.filter((d) => d.status === "ported").length;
  const partial = domains.filter((d) => d.status === "partial").length;
  const notStarted = domains.filter((d) => d.status === "not_started").length;
  const portedPct = total === 0 ? 0 : Math.round((ported / total) * 100);
  return { total, ported, partial, notStarted, portedPct };
}
