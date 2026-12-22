use crate::{EntityState, HardwareBackend};
use anyhow::Result;
use async_trait::async_trait;
use chrono::{Duration, Utc};
use crop_steering_engine::{
    AlertSeverity, FlowVerdict, Phase, SteeringMode, SubstrateProfile, TimerKind, TimerProgram,
    TimerWindow, ZoneSnapshot, decide, next_shot_size, shot_seconds, suggest_setpoints,
    waiting_for,
};
use crop_steering_store::Store;
use crop_steering_store::models::{
    AiDecision, AiPowers, AlertRule, ClimateControlConfig, ControlMode, DosingPump, GrowPlan,
    GrowPlanStage, GrowRun, HardwareMapping, IrrigationMode, ManifoldConfig, ManifoldState, Room,
    RoomEnvironment, RoomType, SequenceLogEntry, ShotEvent, SpotCheckRecord, Zone, ZoneLiveState,
    ZoneProbeMapping,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// Built-in physics-based demo backend that simulates valves, pumps, probes, and realistic plant transpiration.
#[derive(Clone)]
pub struct DemoSimulator {
    states: Arc<Mutex<HashMap<String, EntityState>>>,
}

impl Default for DemoSimulator {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoSimulator {
    pub fn new() -> Self {
        let mut states = HashMap::new();
        for (id, st, unit, name) in [
            ("switch.demo_pump", "off", None, "Flower A Main Pump"),
            (
                "switch.demo_main_line",
                "off",
                None,
                "Flower A Main Line Valve",
            ),
            (
                "switch.demo_waste_valve",
                "off",
                None,
                "Flower A Tank Waste Valve",
            ),
            (
                "switch.demo_zone_1_valve",
                "off",
                None,
                "Flower A Zone 1 Solenoid",
            ),
            (
                "switch.demo_zone_2_valve",
                "off",
                None,
                "Flower A Zone 2 Solenoid",
            ),
            (
                "switch.demo_zone_3_valve",
                "off",
                None,
                "Flower A Zone 3 Solenoid",
            ),
            (
                "switch.demo_zone_4_valve",
                "off",
                None,
                "Flower A Zone 4 Solenoid",
            ),
            (
                "sensor.demo_feed_ec",
                "2.65",
                Some("mS/cm"),
                "Flower A Feed Tank EC",
            ),
            (
                "sensor.demo_feed_ph",
                "5.88",
                Some("pH"),
                "Flower A Feed Tank pH",
            ),
            (
                "sensor.demo_tank_level",
                "76.0",
                Some("%"),
                "Flower A Feed Tank Level",
            ),
            (
                "sensor.demo_flow_meter",
                "1420.5",
                Some("L"),
                "Flower A Totalizer Flow Meter",
            ),
            (
                "sensor.demo_air_temp",
                "25.6",
                Some("°C"),
                "Flower A Air Temp",
            ),
            (
                "sensor.demo_leaf_temp",
                "24.2",
                Some("°C"),
                "Flower A IR Leaf Temp",
            ),
            (
                "sensor.demo_root_temp",
                "21.6",
                Some("°C"),
                "Flower A Root Zone Temp",
            ),
            ("sensor.demo_humidity", "60.5", Some("%"), "Flower A RH"),
            ("sensor.demo_vpd", "1.29", Some("kPa"), "Flower A Air VPD"),
            (
                "sensor.demo_leaf_vpd",
                "1.03",
                Some("kPa"),
                "Flower A Leaf VPD",
            ),
            (
                "sensor.demo_co2",
                "1340",
                Some("ppm"),
                "Flower A CO2 Sensor",
            ),
            (
                "sensor.demo_ppfd",
                "1040",
                Some("µmol/m²/s"),
                "Flower A Canopy PPFD",
            ),
            (
                "sensor.demo_dli",
                "44.9",
                Some("mol/m²/d"),
                "Flower A Daily Light Integral",
            ),
            (
                "sensor.demo_air_velocity",
                "0.58",
                Some("m/s"),
                "Flower A Canopy Air Velocity",
            ),
            ("climate.demo_ac", "cool", None, "Flower A Mini-Split AC"),
            (
                "humidifier.demo_dehumidifier_1",
                "on",
                None,
                "Flower A Dehumidifier 1",
            ),
            (
                "switch.demo_dehumidifier_2",
                "off",
                None,
                "Flower A Dehumidifier 2",
            ),
            (
                "switch.demo_humidifier",
                "off",
                None,
                "Flower A Ultrasonic Humidifier",
            ),
            (
                "switch.demo_co2_solenoid",
                "off",
                None,
                "Flower A CO2 Regulator Solenoid",
            ),
            (
                "fan.demo_exhaust_vent",
                "15",
                Some("%"),
                "Flower A Exhaust Vent Fan",
            ),
            (
                "fan.demo_intake_vent",
                "12",
                Some("%"),
                "Flower A Filtered Intake Fan",
            ),
            (
                "fan.demo_canopy_circ",
                "65",
                Some("%"),
                "Flower A Canopy Circulation Fans",
            ),
            (
                "light.demo_canopy",
                "on",
                None,
                "Flower A Canopy LED Dimmer",
            ),
            (
                "input_text.demo_active_shot",
                "",
                None,
                "Flower A Dead-Man Watchdog Helper",
            ),
            ("switch.demo_veg_pump", "off", None, "Veg A Main Pump"),
            (
                "switch.demo_veg_zone_1_valve",
                "off",
                None,
                "Veg A Zone 1 Solenoid",
            ),
            (
                "switch.demo_veg_zone_2_valve",
                "off",
                None,
                "Veg A Zone 2 Solenoid",
            ),
            (
                "sensor.demo_veg_feed_ec",
                "2.10",
                Some("mS/cm"),
                "Veg A Feed Tank EC",
            ),
            (
                "sensor.demo_veg_feed_ph",
                "5.95",
                Some("pH"),
                "Veg A Feed Tank pH",
            ),
            (
                "sensor.demo_veg_tank_level",
                "84.0",
                Some("%"),
                "Veg A Feed Tank Level",
            ),
            (
                "sensor.demo_veg_air_temp",
                "26.4",
                Some("°C"),
                "Veg A Air Temp",
            ),
            (
                "sensor.demo_veg_leaf_temp",
                "25.1",
                Some("°C"),
                "Veg A IR Leaf Temp",
            ),
            (
                "sensor.demo_veg_root_temp",
                "22.1",
                Some("°C"),
                "Veg A Root Zone Temp",
            ),
            ("sensor.demo_veg_humidity", "68.0", Some("%"), "Veg A RH"),
            (
                "sensor.demo_veg_co2",
                "920",
                Some("ppm"),
                "Veg A CO2 Sensor",
            ),
            (
                "sensor.demo_veg_ppfd",
                "520",
                Some("µmol/m²/s"),
                "Veg A Canopy PPFD",
            ),
            (
                "sensor.demo_veg_air_velocity",
                "0.42",
                Some("m/s"),
                "Veg A Canopy Air Velocity",
            ),
            ("climate.demo_veg_ac", "cool", None, "Veg A Room AC"),
            (
                "humidifier.demo_veg_dehumidifier",
                "off",
                None,
                "Veg A Dehumidifier",
            ),
            ("switch.demo_veg_humidifier", "on", None, "Veg A Humidifier"),
            (
                "fan.demo_veg_exhaust",
                "20",
                Some("%"),
                "Veg A Exhaust Vent",
            ),
            ("light.demo_veg_canopy", "on", None, "Veg A Canopy Lights"),
        ] {
            states.insert(
                id.to_string(),
                EntityState {
                    entity_id: id.to_string(),
                    state: st.to_string(),
                    unit_of_measurement: unit.map(String::from),
                    friendly_name: Some(name.to_string()),
                    last_changed: Some(Utc::now().to_rfc3339()),
                    ..Default::default()
                },
            );
        }
        Self {
            states: Arc::new(Mutex::new(states)),
        }
    }

    pub fn set_entity_value(&self, entity_id: &str, value: impl Into<String>, unit: Option<&str>) {
        let mut map = self.states.lock().unwrap();
        let entry = map
            .entry(entity_id.to_string())
            .or_insert_with(|| EntityState {
                entity_id: entity_id.to_string(),
                state: String::new(),
                unit_of_measurement: unit.map(String::from),
                friendly_name: Some(entity_id.to_string()),
                ..Default::default()
            });
        entry.state = value.into();
        entry.last_changed = Some(Utc::now().to_rfc3339());
    }
}

#[async_trait]
impl HardwareBackend for DemoSimulator {
    fn is_demo(&self) -> bool {
        true
    }

    async fn read_entity(&self, entity_id: &str) -> Result<Option<EntityState>> {
        let map = self.states.lock().unwrap();
        Ok(map.get(entity_id).cloned().map(|mut state| {
            state.last_reported = Some(Utc::now().to_rfc3339());
            state
        }))
    }

    async fn set_switch_with_readback(&self, entity_id: &str, turn_on: bool) -> Result<bool> {
        self.set_entity_value(entity_id, if turn_on { "on" } else { "off" }, None);
        Ok(true)
    }

    async fn set_number(&self, entity_id: &str, value: f64) -> Result<()> {
        self.set_entity_value(entity_id, format!("{value:.2}"), Some("mL"));
        Ok(())
    }

    async fn press_button(&self, entity_id: &str) -> Result<()> {
        self.set_entity_value(entity_id, Utc::now().to_rfc3339(), None);
        Ok(())
    }

    async fn set_input_text(&self, entity_id: &str, value: &str) -> Result<()> {
        self.set_entity_value(entity_id, value.to_string(), None);
        Ok(())
    }

    async fn set_climate(
        &self,
        entity_id: &str,
        hvac_mode: &str,
        _temperature_c: Option<f64>,
    ) -> Result<()> {
        self.set_entity_value(entity_id, hvac_mode.to_string(), None);
        Ok(())
    }

    async fn set_humidifier(
        &self,
        entity_id: &str,
        on: bool,
        _target_rh: Option<f64>,
    ) -> Result<()> {
        self.set_entity_value(entity_id, if on { "on" } else { "off" }, None);
        Ok(())
    }

    async fn set_fan_percentage(&self, entity_id: &str, percentage: u8) -> Result<()> {
        self.set_entity_value(entity_id, percentage.min(100).to_string(), Some("%"));
        Ok(())
    }

    async fn set_light_brightness_pct(
        &self,
        entity_id: &str,
        on: bool,
        brightness_pct: u8,
    ) -> Result<()> {
        self.set_entity_value(
            entity_id,
            if on && brightness_pct > 0 {
                "on"
            } else {
                "off"
            },
            None,
        );
        Ok(())
    }

    async fn search_entities(
        &self,
        query: &str,
        domain: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EntityState>> {
        let map = self.states.lock().unwrap();
        let q = query.trim().to_ascii_lowercase();
        let mut out: Vec<EntityState> = map
            .values()
            .filter(|e| {
                if let Some(d) = domain
                    && !e.entity_id.starts_with(&format!("{d}."))
                {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                e.entity_id.to_ascii_lowercase().contains(&q)
                    || e.friendly_name
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&q)
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
        out.truncate(limit);
        Ok(out)
    }

    async fn notify(&self, _target: Option<&str>, _title: &str, _message: &str) -> Result<()> {
        Ok(())
    }

    async fn health_check(&self) -> Result<bool> {
        Ok(true)
    }
}

/// Seed the SQLite store with a realistic, immediately interactive 2-room demo facility.
pub fn seed_demo_data(store: &Store) -> Result<()> {
    crate::recipes_seed::ensure_default_recipes_seeded(store)?;
    if !store.list_rooms()?.is_empty() {
        return Ok(());
    }

    let now = Utc::now();
    let demo_tz = "Etc/GMT".parse().map_err(|e| anyhow::anyhow!("{e}"))?;
    let flower_day_key = crop_steering_engine::compute_photoperiod(
        now,
        demo_tz,
        6.0,
        18.0,
        Some(true),
        Some(true),
        None,
    )
    .grow_day_key;
    let veg_day_key = crop_steering_engine::compute_photoperiod(
        now,
        demo_tz,
        4.0,
        22.0,
        Some(true),
        Some(true),
        None,
    )
    .grow_day_key;

    // ---- Room 1: Flower A (Rockwool, Week 5 Bulk, 4 Zones) ----
    let flower = Room {
        id: "flower-1".into(),
        name: "Flower A".into(),
        room_type: RoomType::Flower,
        active: true,
        watering_enabled: true,
        hardware_fault_latch: None,
        dosing_hold: false,
        substrate: SubstrateProfile::Rockwool,
        steering_mode: SteeringMode::Vegetative,
        grow_stage: "Bulk".into(),
        grow_day: 34,
        grow_total_days: 63,
        lights_on_hour: 6.0,
        lights_off_hour: 18.0,
        tz_offset_minutes: 0,
        last_reset_grow_day: Some(flower_day_key),
        prev_lights_on: Some(true),
        max_shot_duration_s: 300.0,
        pump_prime_s: 2.0,
        main_line_lead_s: 1.0,
        feed_ph_min: 5.5,
        feed_ph_max: 6.3,
        feed_ec_min: 1.8,
        feed_ec_max: 3.4,
        tank_min_pct: 15.0,
        max_concurrent_zones: 1,
        max_flow_lph: Some(240.0),
        setpoint_max_step_per_day: 1.0,
        notify_targets: vec!["notify.mobile_app_demo_phone".into()],
        feed_ph_cal: None,
        feed_ec_cal: None,
        ai_powers: AiPowers::default(),
        ai_paused_until: None,
        climate: ClimateControlConfig {
            enabled: true,
            follow_recipe_id: Some("recipe-permanent-marker".into()),
            target_temp_c: 27.2,
            target_rh_pct: 64.0,
            target_vpd_kpa: 1.30,
            target_co2_ppm: 1400.0,
            target_ppfd: 1050.0,
            target_air_velocity_ms: 0.60,
            acclimation_enabled: false,
            ..Default::default()
        },
        manifold: ManifoldConfig {
            batch_recipe_stage: "Flower".into(),
            ..Default::default()
        },
        manifold_state: ManifoldState {
            tank_full_sensor: false,
            tank_last_filled: Some(now - Duration::hours(19)),
            sequence_log: vec![SequenceLogEntry {
                id: "seq-seed-1".into(),
                at: now - Duration::hours(19),
                action: "Batch Refill · Flower".into(),
                outcome: "ok".into(),
                steps: vec![
                    "Isolated mainline + 4 table solenoids OFF".into(),
                    "RO Fill Valve ON → Tank Full sensor confirmed (11m 20s) → Fill Valve OFF"
                        .into(),
                    "Recirc (Relay 1-1) + Manifold Intake (Relay 2-4) ON (readback confirmed)"
                        .into(),
                    "Pump Power + Master ON → 286 W confirmed (>100 W min)".into(),
                    "Dosed Balance (180 mL) → Core (480 mL) → Bloom (800 mL) → Cleanse (100 mL)"
                        .into(),
                    "Post-mix 5 min → pH 5.88 / EC 2.65 mS/cm verified".into(),
                    "Pump OFF → Recirc & Manifold Intake OFF".into(),
                ],
            }],
            ..Default::default()
        },
        hardware: HardwareMapping {
            pump_entity: Some("switch.demo_pump".into()),
            pump_power_switch_entity: Some("switch.demo_pump_power".into()),
            pump_power_sensor_entity: Some("sensor.demo_pump_watts".into()),
            main_line_entity: Some("switch.demo_main_line".into()),
            recirc_valve_entity: Some("switch.demo_recirc_valve".into()),
            manifold_intake_entity: Some("switch.demo_manifold_intake".into()),
            fill_valve_entity: Some("switch.demo_fill_valve".into()),
            full_sensor_entity: Some("sensor.demo_tank_status".into()),
            flush_valve_entity: Some("switch.demo_flush_valve".into()),
            waste_valve_entity: Some("switch.demo_waste_valve".into()),
            feed_ec_entity: Some("sensor.demo_feed_ec".into()),
            feed_ph_entity: Some("sensor.demo_feed_ph".into()),
            feed_water_temp_entity: Some("sensor.demo_water_temp".into()),
            tank_level_entity: Some("sensor.demo_tank_level".into()),
            ultrasonic_tank_entity: Some("sensor.demo_tank_distance".into()),
            flow_meter_entity: Some("sensor.demo_flow_meter".into()),
            leak_sensor_entity: Some("binary_sensor.demo_leak".into()),
            lights_entity: Some("light.demo_canopy".into()),
            air_temp_entity: Some("sensor.demo_air_temp".into()),
            humidity_entity: Some("sensor.demo_humidity".into()),
            external_hold_entities: vec![],
            watchdog_helper_entity: Some("input_text.demo_active_shot".into()),
            keep_on_entities: vec!["switch.demo_exhaust_backup".into()],
            zigbee_bridge_entity: Some("binary_sensor.demo_zigbee_bridge".into()),
            leaf_temp_entity: Some("sensor.demo_leaf_temp".into()),
            root_temp_entity: Some("sensor.demo_root_temp".into()),
            co2_entity: Some("sensor.demo_co2".into()),
            co2_secondary_entity: Some("sensor.demo_co2_second".into()),
            ppfd_entity: Some("sensor.demo_ppfd".into()),
            dli_entity: Some("sensor.demo_dli".into()),
            air_velocity_entity: Some("sensor.demo_air_velocity".into()),
            vpd_entity: Some("sensor.demo_vpd".into()),
            leaf_vpd_entity: Some("sensor.demo_leaf_vpd".into()),
            dew_point_entity: None,
            ac_climate_entity: Some("climate.demo_ac".into()),
            heater_entity: None,
            dehumidifier_1_entity: Some("humidifier.demo_dehumidifier_1".into()),
            dehumidifier_2_entity: Some("switch.demo_dehumidifier_2".into()),
            humidifier_entity: Some("switch.demo_humidifier".into()),
            co2_valve_entity: Some("switch.demo_co2_solenoid".into()),
            ceiling_vent_entity: Some("switch.demo_ceiling_vent".into()),
            exhaust_fan_entity: Some("fan.demo_exhaust_vent".into()),
            intake_fan_entity: Some("fan.demo_intake_vent".into()),
            circ_fan_entity: Some("fan.demo_canopy_circ".into()),
            light_dimmer_entity: Some("light.demo_canopy".into()),
            ..Default::default()
        },
        env: RoomEnvironment {
            air_temp_c: Some(27.0),
            humidity_pct: Some(63.5),
            vpd_kpa: Some(1.30),
            feed_ec: Some(2.65),
            feed_ph: Some(5.88),
            tank_level_pct: Some(76.0),
            tank_litres: Some(304.0),
            tank_capacity_l: 400.0,
            lights_on: true,
            leaf_temp_c: Some(25.6),
            root_temp_c: Some(21.6),
            leaf_vpd_kpa: Some(1.03),
            dew_point_c: Some(19.5),
            co2_ppm: Some(1340.0),
            ppfd_umol: Some(1040.0),
            dli_mol: Some(44.9),
            air_velocity_ms: Some(0.58),
            ac_mode: "cool".into(),
            ac_setpoint_c: Some(26.8),
            ac_pid_output_pct: 28.0,
            dehu_1_on: true,
            dehu_2_on: false,
            humidifier_on: false,
            co2_injecting: true,
            exhaust_fan_pct: 12,
            intake_fan_pct: 10,
            circ_fan_pct: 65,
            light_dimmer_pct: 87,
            feed_water_temp_c: Some(20.6),
            ultrasonic_mm: Some(230.0),
            mold_risk_pct: Some(crop_steering_engine::compute_mold_risk_index(27.0, 63.5)),
            ceiling_vent_on: false,
            low_co2_dimmed: false,
            co2_tank_empty_warn: false,
            zigbee_bridge_online: Some(true),
        },
        last_heartbeat: now,
        timezone: "Etc/GMT".into(),
        // The simulator is the only equipment here, so the demo waters.
        control_mode: ControlMode::Live,
        options: Default::default(),
        runtime: Default::default(),
        runoff: Default::default(),
        loaded: Default::default(),
    };
    store.upsert_room(&flower)?;
    store.set_control_mode(&flower.id, ControlMode::Live, "Demo room")?;

    let flower_zones = [
        (
            1u32,
            "Table A · Permanent Marker",
            66.2,
            4.9,
            Phase::P2,
            7.2,
            6,
            18.0,
        ),
        (
            2u32,
            "Table B · Permanent Marker",
            65.1,
            5.4,
            Phase::P2,
            6.8,
            5,
            32.0,
        ),
        (3u32, "Table C · Zoap", 64.4, 6.3, Phase::P2, 5.9, 5, 48.0),
        (
            4u32,
            "Table D · Cap Junky",
            68.1,
            4.5,
            Phase::P1,
            4.1,
            3,
            12.0,
        ),
    ];

    for (zid, zname, vwc, ec, phase, daily_l, shots, min_since) in flower_zones {
        let mut params = SubstrateProfile::Rockwool.default_params();
        params.p1_target = 70.0;
        params.p2_threshold = 64.0;
        params.p2_shot_size = 3.5;
        params.ec_target_p2 = 5.0;
        params.max_daily_volume = 24.0;
        params.min_daily_volume = 4.0;

        let wetup = vec![54.0, 58.2, 62.5, 66.8, 69.4, 69.8, 70.0];
        let suggestion = suggest_setpoints(&params, &wetup, flower.steering_mode, 1.0);

        let snap = ZoneSnapshot {
            vwc,
            ec: Some(ec),
            ec_settled: Some(ec),
            phase,
            peak_vwc: 70.8,
            dryback_pct: ((70.8 - vwc) / 70.8 * 100.0).max(0.0),
            dryback_rate: 1.5,
            shot_count: shots,
            phase_minutes: 95.0,
            minutes_since_shot: min_since,
            daily_vol: daily_l,
            feed_ec: flower.env.feed_ec,
            lights_on: true,
            hours_to_lights_off: 5.5,
            hours_to_lights_on: 17.5,
            hours_since_lights_on: Some(6.5),
            ..Default::default()
        };
        let dec = decide(&snap, &params);
        let wait = waiting_for(&snap, &params);
        let next_pct = next_shot_size(&snap, &params);
        let sub_l = 16.0 * 4.0;
        let flow_lps = (16.0 * 2.0 * 1.2) / 3600.0;
        let next_l = (next_pct / 100.0) * sub_l;
        let next_s = shot_seconds(next_l / flow_lps, flower.max_shot_duration_s);

        let zone = Zone {
            id: zid,
            room_id: flower.id.clone(),
            name: zname.into(),
            enabled: true,
            manual_override: false,
            irrigation_mode: IrrigationMode::Steering,
            plant_count: 16,
            substrate_l_per_plant: 4.0,
            drippers_per_plant: 2,
            dripper_flow_lph: 1.2,
            valve_entity: Some(format!("switch.demo_zone_{zid}_valve")),
            flush_valve_entity: Some(format!("switch.demo_zone_{zid}_flush_valve")),
            probes: vec![
                ZoneProbeMapping {
                    entity_id: format!("sensor.demo_zone_{zid}_probe_1_vwc"),
                    kind: "vwc".into(),
                    offset: 0.0,
                    last_value: Some(vwc + 0.3),
                    healthy: true,
                    note: None,
                    recent_values: vec![vwc + 0.6, vwc + 0.4, vwc + 0.3],
                },
                ZoneProbeMapping {
                    entity_id: format!("sensor.demo_zone_{zid}_probe_2_vwc"),
                    kind: "vwc".into(),
                    offset: 0.0,
                    last_value: Some(vwc - 0.3),
                    healthy: true,
                    note: None,
                    recent_values: vec![vwc, vwc - 0.1, vwc - 0.3],
                },
                ZoneProbeMapping {
                    entity_id: format!("sensor.demo_zone_{zid}_probe_1_ec"),
                    kind: "ec".into(),
                    offset: 0.0,
                    last_value: Some(ec),
                    healthy: true,
                    note: None,
                    recent_values: vec![ec - 0.05, ec, ec],
                },
            ],
            params: params.clone(),
            live: ZoneLiveState {
                phase,
                vwc: Some(vwc),
                ec: Some(ec),
                ec_settled: Some(ec),
                root_temp_c: Some(21.4 + (zid as f64) * 0.2),
                peak_vwc: 70.8,
                dryback_pct: ((70.8 - vwc) / 70.8 * 100.0 * 10.0).round() / 10.0,
                dryback_rate: 1.45,
                daily_vol_l: daily_l,
                shot_count_today: shots,
                p1_shot_count: 3,
                p1_reached: phase == Phase::P2,
                p1_extra_shots: if phase == Phase::P2 { 1 } else { 0 },
                phase_minutes: 95.0,
                minutes_since_shot: min_since,
                last_shot_at: Some(now - Duration::minutes(min_since as i64)),
                safety: crop_steering_engine::zone_safety_status(
                    Some(vwc),
                    Some(ec),
                    params.field_capacity,
                    params.max_ec,
                    None,
                    None,
                ),
                status_label: crop_steering_engine::zone_status_label(
                    dec.phase,
                    dec.fire,
                    None,
                    false,
                    Some(&dec.reason),
                ),
                last_reason: if dec.reason.text.is_empty() {
                    "Holding in optimal steering band".into()
                } else {
                    dec.reason.text.clone()
                },
                blocked_by: None,
                blind_fallback_zone: None,
                waiting_for: wait,
                next_shot_pct: (next_pct * 10.0).round() / 10.0,
                next_shot_l: (next_l * 100.0).round() / 100.0,
                next_shot_s: next_s,
                valve_open: false,
                backed_up: false,
                ec_flushing: false,
                p1_flat_shots: 0,
                p1_settled_before_shot: Some(vwc - 0.8),
                p1_wetup_readings: wetup,
                vwc_recent_window: vec![vwc + 0.5, vwc + 0.3, vwc + 0.1, vwc],
                ec_pid_integral: 0.0,
                ec_pid_prev_error: 0.0,
                ec_offset: 0.0,
                last_suggestion: Some(suggestion),
                ..ZoneLiveState::demo()
            },
            loaded: Default::default(),
        };
        store.upsert_zone(&zone)?;

        for i in (0..72).rev() {
            let t = now - Duration::minutes(i * 20);
            let hour_offset = (72 - i) as f64 / 3.0;
            let (hist_phase, hist_lights, base_vwc, base_ec) = if hour_offset < 9.0 {
                let drop = hour_offset * 1.9;
                (
                    Phase::P3,
                    false,
                    (70.0 - drop).max(52.0),
                    ec + 0.5 - hour_offset * 0.04,
                )
            } else if hour_offset < 11.0 {
                let drop = (hour_offset - 9.0) * 1.2;
                (Phase::P0, true, 52.5 - drop, ec + 0.3)
            } else if hour_offset < 14.0 {
                let prog = (hour_offset - 11.0) / 3.0;
                (Phase::P1, true, 50.5 + prog * 20.0, ec + 0.4 - prog * 0.5)
            } else {
                let saw = ((hour_offset * 1.7 + zid as f64).sin()) * 2.3;
                (
                    Phase::P2,
                    true,
                    (vwc + saw).clamp(58.0, 71.0),
                    ec + saw * -0.08,
                )
            };
            store.append_telemetry(
                &flower.id,
                zid,
                t,
                Some((base_vwc * 10.0).round() / 10.0),
                Some((base_ec * 100.0).round() / 100.0),
                flower.env.feed_ec,
                hist_phase,
                hist_lights,
            )?;
        }

        for s_idx in 0..shots {
            let mins_ago = (min_since as i64) + (s_idx as i64) * 52;
            let is_p1 = s_idx >= shots.saturating_sub(3);
            let shot_phase = if is_p1 { Phase::P1 } else { Phase::P2 };
            let kind = if is_p1 { "p1_ramp" } else { "p2_topup" };
            let cmd_l = if is_p1 { 1.45 } else { 2.24 };
            let met_l = cmd_l * (0.96 + ((zid + s_idx) % 7) as f64 * 0.01);
            let ev = ShotEvent {
                id: Uuid::new_v4().to_string(),
                room_id: flower.id.clone(),
                zone_id: zid,
                zone_name: zname.into(),
                at: now - Duration::minutes(mins_ago),
                phase: shot_phase,
                kind: kind.into(),
                status: "completed".into(),
                reason: if is_p1 {
                    format!("P1 ramp shot #{}", shots - s_idx)
                } else {
                    format!("P2 top-up VWC < {:.0}%", params.p2_threshold)
                },
                size_pct: if is_p1 { 2.5 } else { 3.5 },
                duration_s: if is_p1 { 135 } else { 210 },
                commanded_l: (cmd_l * 100.0).round() / 100.0,
                metered_l: Some((met_l * 100.0).round() / 100.0),
                flow_verdict: FlowVerdict::Ok,
                vwc_before: Some((vwc - 2.4).max(48.0)),
                vwc_after: Some(vwc + 1.1),
                ec_before: Some(ec),
            };
            store.record_shot(&ev)?;
        }
    }

    store.upsert_plan(&GrowPlan {
        id: "plan-flower-1".into(),
        room_id: flower.id.clone(),
        name: "Athena Rockwool · 9-Week Flower".into(),
        substrate: SubstrateProfile::Rockwool,
        armed: true,
        stages: vec![
            GrowPlanStage {
                name: "Transition / Stretch".into(),
                start_day: 1,
                end_day: 21,
                steering: SteeringMode::Generative,
                p1_target: 68.0,
                p2_threshold: 58.0,
                dryback_target: 35.0,
                ec_target_p2: 5.8,
                p2_shot_size: 2.0,
            },
            GrowPlanStage {
                name: "Bulk".into(),
                start_day: 22,
                end_day: 49,
                steering: SteeringMode::Vegetative,
                p1_target: 70.0,
                p2_threshold: 64.0,
                dryback_target: 18.0,
                ec_target_p2: 5.0,
                p2_shot_size: 3.5,
            },
            GrowPlanStage {
                name: "Ripen / Finish".into(),
                start_day: 50,
                end_day: 63,
                steering: SteeringMode::Generative,
                p1_target: 66.0,
                p2_threshold: 58.0,
                dryback_target: 35.0,
                ec_target_p2: 3.6,
                p2_shot_size: 3.0,
            },
        ],
        updated_at: now,
    })?;

    for (pid, pname, prod, role, rem, cap, rate, batch_ml) in [
        (
            "demo-dose-bal",
            "Pump 7 · Balance",
            "Athena Balance (pH Up)",
            "balance",
            17.8,
            20.0,
            45.0,
            180.0,
        ),
        (
            "demo-dose-core",
            "Pump 3 · Core",
            "Athena Pro Core",
            "core",
            14.5,
            20.0,
            120.0,
            480.0,
        ),
        (
            "demo-dose-bloom",
            "Pump 2 · Bloom",
            "Athena Pro Bloom",
            "bloom",
            11.2,
            20.0,
            200.0,
            800.0,
        ),
        (
            "demo-dose-fade",
            "Pump 4 · Fade",
            "Athena Fade (Ripen)",
            "fade",
            18.6,
            20.0,
            160.0,
            640.0,
        ),
        (
            "demo-dose-grow",
            "Pump 5 · Grow",
            "Athena Pro Grow",
            "grow",
            15.2,
            20.0,
            120.0,
            480.0,
        ),
        (
            "demo-dose-cln",
            "Pump 6 · Cleanse",
            "Athena Cleanse",
            "cleanse",
            16.0,
            20.0,
            25.0,
            100.0,
        ),
    ] {
        store.upsert_dosing_pump(&DosingPump {
            id: pid.into(),
            room_id: flower.id.clone(),
            name: pname.into(),
            product: prod.into(),
            volume_entity: Some(format!("number.{pid}_ml")),
            start_entity: Some(format!("button.{pid}_start")),
            power_entity: Some(format!("switch.{pid}_power")),
            prime_active: false,
            recipe_role: Some(role.into()),
            batch_ml,
            calibrated_ml_per_s: 2.5,
            stock_remaining_l: rem,
            stock_capacity_l: cap,
            target_ml_per_100l: rate,
            last_dose_at: Some(now - Duration::hours(5)),
            setup: Default::default(),
        })?;
    }

    // Build a clean 72-point 24h Golden Batch reference curve (HH:MM, vwc, ec)
    let golden_curve: Vec<(String, f64, f64)> = (0..72)
        .map(|i| {
            let t = now - Duration::minutes((71 - i) * 20);
            let hour_offset = i as f64 / 3.0;
            let (g_vwc, g_ec) = if hour_offset < 9.0 {
                (
                    (70.2 - hour_offset * 1.95).max(52.4),
                    5.15 - hour_offset * 0.03,
                )
            } else if hour_offset < 11.0 {
                (52.4 - (hour_offset - 9.0) * 1.1, 5.2)
            } else if hour_offset < 14.0 {
                let prog = (hour_offset - 11.0) / 3.0;
                (50.2 + prog * 19.8, 5.25 - prog * 0.35)
            } else {
                let saw = ((hour_offset * 1.65).sin()) * 1.8;
                ((66.8 + saw).clamp(61.0, 70.5), 4.95 - saw * 0.06)
            };
            (
                t.format("%H:%M").to_string(),
                (g_vwc * 10.0).round() / 10.0,
                (g_ec * 100.0).round() / 100.0,
            )
        })
        .collect();

    // Historical Grow Runs for Run Comparison & Golden Ghost Overlay
    store.upsert_run(&GrowRun {
        id: "run-2026-08".into(),
        room_id: flower.id.clone(),
        name: "Batch #14 · Permanent Marker (Golden Baseline)".into(),
        cultivar: "Permanent Marker".into(),
        substrate: SubstrateProfile::Rockwool,
        started_at: now - Duration::days(110),
        ended_at: Some(now - Duration::days(47)),
        total_days: 63,
        avg_vwc: 64.2,
        avg_ec: 5.3,
        avg_dryback_pct: 22.8,
        total_water_l: 1480.0,
        notes: "Strong generative stack in weeks 1-3, smooth bulk runoff 12%.".into(),
        is_golden: true,
        reference_curve: golden_curve,
    })?;
    store.upsert_run(&GrowRun {
        id: "run-2026-11".into(),
        room_id: flower.id.clone(),
        name: "Batch #15 · Current Run (In Progress)".into(),
        cultivar: "Permanent Marker / Zoap".into(),
        substrate: SubstrateProfile::Rockwool,
        started_at: now - Duration::days(34),
        ended_at: None,
        total_days: 34,
        avg_vwc: 65.4,
        avg_ec: 5.1,
        avg_dryback_pct: 19.6,
        total_water_l: 792.0,
        notes: "Tighter bulk VWC band (64-70%), monitoring Zone 3 EC buildup.".into(),
        is_golden: false,
        reference_curve: vec![],
    })?;

    // Seed manual handheld runoff spot-checks for Floor Mode & Radar drift verification
    store.record_spot_check(&SpotCheckRecord {
        id: "spot-z1".into(),
        room_id: flower.id.clone(),
        zone_id: 1,
        zone_name: "Table A · Permanent Marker".into(),
        at: now - Duration::hours(3),
        runoff_ph: Some(5.95),
        runoff_ec: Some(4.85),
        runoff_pct: Some(11.5),
        inline_ec_at_time: Some(4.90),
        drift_ec: Some(0.05),
        note: "Clean runoff, probe matches handheld meter within 0.05 mS.".into(),
    })?;
    store.record_spot_check(&SpotCheckRecord {
        id: "spot-z3".into(),
        room_id: flower.id.clone(),
        zone_id: 3,
        zone_name: "Table C · Zoap".into(),
        at: now - Duration::hours(2),
        runoff_ph: Some(5.72),
        runoff_ec: Some(5.40),
        runoff_pct: Some(8.0),
        inline_ec_at_time: Some(6.30),
        drift_ec: Some(0.90),
        note: "Handheld reads 0.90 mS lower than inline probe — check pin seating on slab.".into(),
    })?;

    // ---- Room 2: Veg A (Coco, 2 Zones) ----
    let veg = Room {
        id: "veg-1".into(),
        name: "Veg A".into(),
        room_type: RoomType::Veg,
        active: true,
        watering_enabled: true,
        hardware_fault_latch: None,
        dosing_hold: false,
        substrate: SubstrateProfile::Coco,
        steering_mode: SteeringMode::Vegetative,
        grow_stage: "Veg".into(),
        grow_day: 14,
        grow_total_days: 21,
        lights_on_hour: 4.0,
        lights_off_hour: 22.0,
        tz_offset_minutes: 0,
        last_reset_grow_day: Some(veg_day_key),
        prev_lights_on: Some(true),
        max_shot_duration_s: 240.0,
        pump_prime_s: 2.0,
        main_line_lead_s: 1.0,
        feed_ph_min: 5.6,
        feed_ph_max: 6.2,
        feed_ec_min: 1.5,
        feed_ec_max: 2.8,
        tank_min_pct: 15.0,
        max_concurrent_zones: 1,
        max_flow_lph: Some(180.0),
        setpoint_max_step_per_day: 1.0,
        notify_targets: vec![],
        feed_ph_cal: None,
        feed_ec_cal: None,
        ai_powers: AiPowers::default(),
        ai_paused_until: None,
        climate: ClimateControlConfig {
            enabled: true,
            follow_recipe_id: None,
            target_temp_c: 26.4,
            target_rh_pct: 68.0,
            target_vpd_kpa: 1.10,
            target_co2_ppm: 950.0,
            target_ppfd: 520.0,
            target_air_velocity_ms: 0.45,
            max_fixture_ppfd: 800.0,
            co2_max_run_min: 3.0,
            ..Default::default()
        },
        manifold: ManifoldConfig {
            batch_recipe_stage: "Veg".into(),
            ..Default::default()
        },
        manifold_state: ManifoldState::default(),
        hardware: HardwareMapping {
            pump_entity: Some("switch.demo_veg_pump".into()),
            feed_ec_entity: Some("sensor.demo_veg_feed_ec".into()),
            feed_ph_entity: Some("sensor.demo_veg_feed_ph".into()),
            tank_level_entity: Some("sensor.demo_veg_tank_level".into()),
            lights_entity: Some("light.demo_veg_canopy".into()),
            air_temp_entity: Some("sensor.demo_veg_air_temp".into()),
            humidity_entity: Some("sensor.demo_veg_humidity".into()),
            leaf_temp_entity: Some("sensor.demo_veg_leaf_temp".into()),
            root_temp_entity: Some("sensor.demo_veg_root_temp".into()),
            co2_entity: Some("sensor.demo_veg_co2".into()),
            ppfd_entity: Some("sensor.demo_veg_ppfd".into()),
            air_velocity_entity: Some("sensor.demo_veg_air_velocity".into()),
            ac_climate_entity: Some("climate.demo_veg_ac".into()),
            dehumidifier_1_entity: Some("humidifier.demo_veg_dehumidifier".into()),
            humidifier_entity: Some("switch.demo_veg_humidifier".into()),
            exhaust_fan_entity: Some("fan.demo_veg_exhaust".into()),
            light_dimmer_entity: Some("light.demo_veg_canopy".into()),
            ..Default::default()
        },
        env: RoomEnvironment {
            air_temp_c: Some(26.4),
            humidity_pct: Some(68.0),
            vpd_kpa: Some(1.10),
            feed_ec: Some(2.10),
            feed_ph: Some(5.95),
            tank_level_pct: Some(84.0),
            tank_litres: Some(252.0),
            tank_capacity_l: 300.0,
            lights_on: true,
            leaf_temp_c: Some(25.1),
            root_temp_c: Some(22.1),
            leaf_vpd_kpa: Some(0.84),
            dew_point_c: Some(20.0),
            co2_ppm: Some(920.0),
            ppfd_umol: Some(520.0),
            dli_mol: Some(33.7),
            air_velocity_ms: Some(0.42),
            ac_mode: "fan_only".into(),
            ac_setpoint_c: Some(26.4),
            ac_pid_output_pct: 4.0,
            dehu_1_on: false,
            dehu_2_on: false,
            humidifier_on: true,
            co2_injecting: false,
            exhaust_fan_pct: 18,
            intake_fan_pct: 15,
            circ_fan_pct: 55,
            light_dimmer_pct: 65,
            feed_water_temp_c: Some(21.2),
            mold_risk_pct: Some(crop_steering_engine::compute_mold_risk_index(26.4, 68.0)),
            ..RoomEnvironment::demo()
        },
        last_heartbeat: now,
        timezone: "Etc/GMT".into(),
        // The simulator is the only equipment here, so the demo waters.
        control_mode: ControlMode::Live,
        options: Default::default(),
        runtime: Default::default(),
        runoff: Default::default(),
        loaded: Default::default(),
    };
    store.upsert_room(&veg)?;
    store.set_control_mode(&veg.id, ControlMode::Live, "Demo room")?;

    for (zid, zname, vwc, ec, mode) in [
        (
            1u32,
            "Bench 1 · Mothers",
            57.5,
            3.1,
            IrrigationMode::Steering,
        ),
        (
            2u32,
            "Bench 2 · Clones & Teen",
            59.2,
            2.8,
            IrrigationMode::Timer,
        ),
    ] {
        let params = SubstrateProfile::Coco.default_params();
        let snap = ZoneSnapshot {
            vwc,
            ec: Some(ec),
            ec_settled: Some(ec),
            phase: Phase::P2,
            peak_vwc: 62.0,
            dryback_pct: 7.3,
            dryback_rate: 1.1,
            shot_count: 3,
            phase_minutes: 140.0,
            minutes_since_shot: 42.0,
            daily_vol: 4.2,
            feed_ec: veg.env.feed_ec,
            lights_on: true,
            hours_to_lights_off: 7.5,
            hours_to_lights_on: 13.5,
            hours_since_lights_on: Some(10.5),
            ..Default::default()
        };
        let dec = decide(&snap, &params);
        let zone = Zone {
            id: zid,
            room_id: veg.id.clone(),
            name: zname.into(),
            enabled: true,
            manual_override: false,
            irrigation_mode: mode,
            plant_count: 12,
            substrate_l_per_plant: 7.5,
            drippers_per_plant: 2,
            dripper_flow_lph: 1.2,
            valve_entity: Some(format!("switch.demo_veg_zone_{zid}_valve")),
            flush_valve_entity: None,
            probes: vec![ZoneProbeMapping {
                entity_id: format!("sensor.demo_veg_zone_{zid}_vwc"),
                kind: "vwc".into(),
                offset: 0.0,
                last_value: Some(vwc),
                healthy: true,
                note: None,
                recent_values: vec![vwc + 0.3, vwc + 0.1, vwc],
            }],
            params: params.clone(),
            live: ZoneLiveState {
                phase: Phase::P2,
                vwc: Some(vwc),
                ec: Some(ec),
                ec_settled: Some(ec),
                root_temp_c: Some(22.1),
                peak_vwc: 62.0,
                dryback_pct: 7.3,
                dryback_rate: 1.1,
                daily_vol_l: 4.2,
                shot_count_today: 3,
                p1_shot_count: 2,
                p1_reached: true,
                p1_extra_shots: 1,
                phase_minutes: 140.0,
                minutes_since_shot: 42.0,
                last_shot_at: Some(now - Duration::minutes(42)),
                safety: crop_steering_engine::zone_safety_status(
                    Some(vwc),
                    Some(ec),
                    params.field_capacity,
                    params.max_ec,
                    None,
                    None,
                ),
                status_label: "Optimal".into(),
                last_reason: if dec.reason.text.is_empty() {
                    "Optimal coco maintenance band".into()
                } else {
                    dec.reason.text
                },
                blocked_by: None,
                blind_fallback_zone: None,
                waiting_for: waiting_for(&snap, &params),
                next_shot_pct: 5.0,
                next_shot_l: 4.5,
                next_shot_s: 180,
                valve_open: false,
                ..ZoneLiveState::demo()
            },
            loaded: Default::default(),
        };
        store.upsert_zone(&zone)?;

        for i in (0..48).rev() {
            let t = now - Duration::minutes(i * 30);
            let wave = ((i as f64) * 0.4).sin() * 2.5;
            store.append_telemetry(
                &veg.id,
                zid,
                t,
                Some(((vwc + wave) * 10.0).round() / 10.0),
                Some(((ec - wave * 0.06) * 100.0).round() / 100.0),
                veg.env.feed_ec,
                Phase::P2,
                true,
            )?;
        }
    }

    store.upsert_timer(&TimerProgram {
        id: "timer-veg-clones".into(),
        room_id: veg.id.clone(),
        name: "Teen Bench · Lights-on 4x".into(),
        kind: TimerKind::Simple,
        zones: vec![2],
        duration_s: 45.0,
        active: true,
        window: TimerWindow::LightsOn,
        sync_time: None,
        interval_min: None,
        frequency_per_day: Some(4),
        start_at: None,
    })?;

    // ---- Room 3: Dry Room (DryCure — 60/60 climate & Mold Risk, no irrigation) ----
    let dry_room = Room {
        id: "dry-1".into(),
        name: "Dry Room".into(),
        room_type: RoomType::DryCure,
        active: true,
        watering_enabled: false,
        hardware_fault_latch: None,
        dosing_hold: false,
        substrate: SubstrateProfile::Generic,
        steering_mode: SteeringMode::Generative,
        grow_stage: "Dry & Cure".into(),
        grow_day: 6,
        grow_total_days: 14,
        lights_on_hour: 0.0,
        lights_off_hour: 0.0,
        tz_offset_minutes: 0,
        last_reset_grow_day: Some(now.format("%Y-%m-%d").to_string()),
        prev_lights_on: Some(false),
        max_shot_duration_s: 60.0,
        pump_prime_s: 0.0,
        main_line_lead_s: 0.0,
        feed_ph_min: 5.5,
        feed_ph_max: 6.5,
        feed_ec_min: 0.0,
        feed_ec_max: 0.0,
        tank_min_pct: 0.0,
        max_concurrent_zones: 0,
        max_flow_lph: None,
        setpoint_max_step_per_day: 1.0,
        notify_targets: vec!["notify.mobile_app_demo_phone".into()],
        feed_ph_cal: None,
        feed_ec_cal: None,
        ai_powers: AiPowers::default(),
        ai_paused_until: None,
        climate: ClimateControlConfig {
            enabled: true,
            follow_recipe_id: None,
            target_temp_c: 17.5,
            target_rh_pct: 59.0,
            target_vpd_kpa: 0.82,
            target_co2_ppm: 450.0,
            target_ppfd: 0.0,
            target_air_velocity_ms: 0.25,
            dry_temp_min_c: 15.5,
            dry_temp_max_c: 19.5,
            dry_rh_min_pct: 55.0,
            dry_rh_max_pct: 63.0,
            ..Default::default()
        },
        manifold: ManifoldConfig::default(),
        manifold_state: ManifoldState::default(),
        hardware: HardwareMapping {
            air_temp_entity: Some("sensor.demo_dry_air_temp".into()),
            humidity_entity: Some("sensor.demo_dry_humidity".into()),
            co2_entity: Some("sensor.demo_dry_co2".into()),
            ac_climate_entity: Some("climate.demo_dry_ac".into()),
            dehumidifier_1_entity: Some("humidifier.demo_dry_dehumidifier".into()),
            circ_fan_entity: Some("fan.demo_dry_circ_fan".into()),
            ..Default::default()
        },
        env: RoomEnvironment {
            air_temp_c: Some(17.8),
            humidity_pct: Some(59.4),
            vpd_kpa: Some(crop_steering_engine::compute_air_vpd(17.8, 59.4)),
            feed_ec: None,
            feed_ph: None,
            tank_level_pct: None,
            tank_litres: None,
            tank_capacity_l: 0.0,
            lights_on: false,
            leaf_temp_c: Some(17.5),
            root_temp_c: None,
            leaf_vpd_kpa: Some(crop_steering_engine::compute_leaf_vpd(17.8, 17.5, 59.4)),
            dew_point_c: Some(crop_steering_engine::compute_dew_point(17.8, 59.4)),
            co2_ppm: Some(465.0),
            ppfd_umol: Some(0.0),
            dli_mol: Some(0.0),
            air_velocity_ms: Some(0.24),
            ac_mode: "cool".into(),
            ac_setpoint_c: Some(17.5),
            ac_pid_output_pct: 18.0,
            dehu_1_on: true,
            dehu_2_on: false,
            humidifier_on: false,
            co2_injecting: false,
            exhaust_fan_pct: 10,
            intake_fan_pct: 8,
            circ_fan_pct: 35,
            light_dimmer_pct: 0,
            feed_water_temp_c: None,
            ultrasonic_mm: None,
            mold_risk_pct: Some(crop_steering_engine::compute_mold_risk_index(17.8, 59.4)),
            ceiling_vent_on: false,
            low_co2_dimmed: false,
            co2_tank_empty_warn: false,
            zigbee_bridge_online: Some(true),
        },
        last_heartbeat: now,
        timezone: "Etc/GMT".into(),
        // The simulator is the only equipment here, so the demo waters.
        control_mode: ControlMode::Live,
        options: Default::default(),
        runtime: Default::default(),
        runoff: Default::default(),
        loaded: Default::default(),
    };
    store.upsert_room(&dry_room)?;
    store.set_control_mode(&dry_room.id, ControlMode::Live, "Demo room")?;

    // Sample Custom Alert Rules
    store.upsert_alert_rule(&AlertRule {
        id: "rule-high-ec".into(),
        name: "High Pore EC Warning".into(),
        enabled: true,
        room_id: Some(flower.id.clone()),
        metric: "ec_high".into(),
        threshold: 6.5,
        severity: AlertSeverity::Warning,
        cooldown_min: 30,
        notify_target: Some("notify.mobile_app_demo_phone".into()),
        last_fired_at: None,
    })?;
    store.upsert_alert_rule(&AlertRule {
        id: "rule-tank-low".into(),
        name: "Low Feed Reservoir Alert".into(),
        enabled: true,
        room_id: None,
        metric: "tank_low".into(),
        threshold: 25.0,
        severity: AlertSeverity::Critical,
        cooldown_min: 15,
        notify_target: Some("notify.mobile_app_demo_phone".into()),
        last_fired_at: None,
    })?;

    store.raise_alert(
        "CS-206",
        AlertSeverity::Warning,
        Some(flower.id.clone()),
        Some(3),
        "Pore EC elevated on Table C · Zoap",
        "Pore EC is 6.3 mS/cm (above P2 target 5.0 mS/cm). Next top-up will automatically scale +50% to dilute.",
    )?;

    // Seed initial AI Judge Decisions so the AI Control Ledger shines immediately
    for (judge, power, zid, zname, verdict, conf, outcome, reason, changes) in [
        (
            "salt",
            Some("ec_mode"),
            Some(3u32),
            Some("Table C · Zoap"),
            "enable_ec_pid_steer",
            0.89,
            "would_act",
            "Pore EC 6.30 mS/cm is 26% above P2 target (5.0). Dual-phrasing consensus recommends enabling EC PID steering to dilute gently.",
            serde_json::json!({ "stacking_on": true }),
        ),
        (
            "targets",
            Some("set_targets_from_achievable"),
            Some(1u32),
            Some("Table A · Permanent Marker"),
            "align_targets_to_vmax",
            0.86,
            "refused_power_off",
            "Detected Vmax 70.0% (86% confidence). Owner full-authority power 'set_targets_from_achievable' is OFF — logged as advice.",
            serde_json::json!({ "field_capacity": { "from": 75.0, "to": 74.0 }, "p1_target": { "from": 70.0, "to": 69.5 } }),
        ),
        (
            "feed",
            None,
            None,
            None,
            "propose_feed_ec_drop",
            0.85,
            "advice",
            "Table C trending above EC target. Consider lowering next batch feed EC from 2.65 to 2.45 mS/cm (advisory CS-711).",
            serde_json::json!({ "suggested_feed_ec": 2.45 }),
        ),
    ] {
        store.record_ai_decision(&AiDecision {
            id: Uuid::new_v4().to_string(),
            at: now - Duration::minutes(12),
            room_id: flower.id.clone(),
            zone_id: zid,
            zone_name: zname.map(String::from),
            judge: judge.into(),
            power: power.map(String::from),
            provider: "deterministic".into(),
            verdict: verdict.into(),
            confidence: conf,
            dual_agreed: true,
            reasoning: reason.into(),
            outcome: outcome.into(),
            proposed_changes: changes,
            applied_change_id: None,
            cost_usd: 0.0,
        })?;
    }

    Ok(())
}
