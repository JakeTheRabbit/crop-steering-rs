use crate::{EntityState, HardwareBackend};
use anyhow::Result;
use async_trait::async_trait;
use chrono::{Duration, Utc};
use crop_steering_engine::{
    AlertSeverity, FlowVerdict, Phase, SteeringMode, SubstrateProfile, TimerKind, TimerProgram,
    TimerWindow, ZoneSnapshot, decide, next_shot_size, shot_seconds, waiting_for,
};
use crop_steering_store::Store;
use crop_steering_store::models::{
    DosingPump, GrowPlan, GrowPlanStage, HardwareMapping, IrrigationMode, Room, RoomEnvironment,
    ShotEvent, Zone, ZoneLiveState, ZoneProbeMapping,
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
            ("switch.f1_irrigation_pump", "off", None, "Flower 1 Main Pump"),
            ("switch.f1_mainline_valve", "off", None, "Flower 1 Main Line Valve"),
            ("switch.f1_waste_valve", "off", None, "Flower 1 Tank Waste Valve"),
            ("switch.f1_zone_1_valve", "off", None, "Flower 1 Zone 1 Solenoid"),
            ("switch.f1_zone_2_valve", "off", None, "Flower 1 Zone 2 Solenoid"),
            ("switch.f1_zone_3_valve", "off", None, "Flower 1 Zone 3 Solenoid"),
            ("switch.f1_zone_4_valve", "off", None, "Flower 1 Zone 4 Solenoid"),
            ("sensor.f1_feed_ec", "2.65", Some("mS/cm"), "Flower 1 Feed Tank EC"),
            ("sensor.f1_feed_ph", "5.88", Some("pH"), "Flower 1 Feed Tank pH"),
            ("sensor.f1_tank_level", "76.0", Some("%"), "Flower 1 Feed Tank Level"),
            ("sensor.f1_air_temp", "25.6", Some("°C"), "Flower 1 Air Temp"),
            ("sensor.f1_humidity", "60.5", Some("%"), "Flower 1 RH"),
            ("light.f1_canopy", "on", None, "Flower 1 Canopy Lights"),
            ("switch.v1_irrigation_pump", "off", None, "Veg 1 Main Pump"),
            ("switch.v1_zone_1_valve", "off", None, "Veg 1 Zone 1 Solenoid"),
            ("switch.v1_zone_2_valve", "off", None, "Veg 1 Zone 2 Solenoid"),
            ("sensor.v1_feed_ec", "2.10", Some("mS/cm"), "Veg 1 Feed Tank EC"),
            ("sensor.v1_feed_ph", "5.95", Some("pH"), "Veg 1 Feed Tank pH"),
            ("sensor.v1_tank_level", "84.0", Some("%"), "Veg 1 Feed Tank Level"),
            ("sensor.v1_air_temp", "26.4", Some("°C"), "Veg 1 Air Temp"),
            ("sensor.v1_humidity", "68.0", Some("%"), "Veg 1 RH"),
            ("light.v1_canopy", "on", None, "Veg 1 Canopy Lights"),
        ] {
            states.insert(
                id.to_string(),
                EntityState {
                    entity_id: id.to_string(),
                    state: st.to_string(),
                    unit_of_measurement: unit.map(String::from),
                    friendly_name: Some(name.to_string()),
                    last_changed: Some(Utc::now().to_rfc3339()),
                },
            );
        }
        Self {
            states: Arc::new(Mutex::new(states)),
        }
    }

    pub fn set_entity_value(&self, entity_id: &str, value: impl Into<String>, unit: Option<&str>) {
        let mut map = self.states.lock().unwrap();
        let entry = map.entry(entity_id.to_string()).or_insert_with(|| EntityState {
            entity_id: entity_id.to_string(),
            state: String::new(),
            unit_of_measurement: unit.map(String::from),
            friendly_name: Some(entity_id.to_string()),
            last_changed: None,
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
        Ok(map.get(entity_id).cloned())
    }

    async fn set_switch_with_readback(&self, entity_id: &str, turn_on: bool) -> Result<bool> {
        let mut map = self.states.lock().unwrap();
        let st = map.entry(entity_id.to_string()).or_insert_with(|| EntityState {
            entity_id: entity_id.to_string(),
            state: "off".into(),
            unit_of_measurement: None,
            friendly_name: Some(entity_id.to_string()),
            last_changed: None,
        });
        st.state = if turn_on { "on".into() } else { "off".into() };
        st.last_changed = Some(Utc::now().to_rfc3339());
        Ok(true)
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

    async fn notify(&self, _title: &str, _message: &str) -> Result<()> {
        Ok(())
    }

    async fn health_check(&self) -> Result<bool> {
        Ok(true)
    }
}

/// Seed the SQLite store with a realistic, immediately interactive 2-room demo facility.
pub fn seed_demo_data(store: &Store) -> Result<()> {
    if !store.list_rooms()?.is_empty() {
        return Ok(());
    }

    let now = Utc::now();

    // ---- Room 1: Flower Room 1 (Rockwool, Week 5 Bulk, 4 Zones) ----
    let flower = Room {
        id: "flower-1".into(),
        name: "Flower Room 1".into(),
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
        hardware: HardwareMapping {
            pump_entity: Some("switch.f1_irrigation_pump".into()),
            main_line_entity: Some("switch.f1_mainline_valve".into()),
            waste_valve_entity: Some("switch.f1_waste_valve".into()),
            feed_ec_entity: Some("sensor.f1_feed_ec".into()),
            feed_ph_entity: Some("sensor.f1_feed_ph".into()),
            tank_level_entity: Some("sensor.f1_tank_level".into()),
            flow_meter_entity: Some("sensor.f1_flow_meter".into()),
            lights_entity: Some("light.f1_canopy".into()),
            air_temp_entity: Some("sensor.f1_air_temp".into()),
            humidity_entity: Some("sensor.f1_humidity".into()),
            external_hold_entities: vec![],
        },
        env: RoomEnvironment {
            air_temp_c: Some(25.6),
            humidity_pct: Some(60.5),
            vpd_kpa: Some(1.29),
            feed_ec: Some(2.65),
            feed_ph: Some(5.88),
            tank_level_pct: Some(76.0),
            tank_litres: Some(304.0),
            tank_capacity_l: 400.0,
            lights_on: true,
        },
        last_heartbeat: now,
    };
    store.upsert_room(&flower)?;

    let flower_zones = [
        (1u32, "Table A · Permanent Marker", 66.2, 4.9, Phase::P2, 7.2, 6, 18.0),
        (2u32, "Table B · Permanent Marker", 63.8, 5.4, Phase::P2, 6.8, 5, 32.0),
        (3u32, "Table C · Zoap", 61.4, 6.3, Phase::P2, 5.9, 5, 48.0),
        (4u32, "Table D · Cap Junky", 68.1, 4.5, Phase::P1, 4.1, 3, 12.0),
    ];

    for (zid, zname, vwc, ec, phase, daily_l, shots, min_since) in flower_zones {
        let mut params = SubstrateProfile::Rockwool.default_params();
        params.p1_target = 70.0;
        params.p2_threshold = 64.0;
        params.p2_shot_size = 3.5;
        params.ec_target_p2 = 5.0;
        params.max_daily_volume = 24.0;
        params.min_daily_volume = 4.0;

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
        let sub_l = 16.0 * 4.0; // 16 plants x 4L rockwool slab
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
            valve_entity: Some(format!("switch.f1_zone_{zid}_valve")),
            probes: vec![
                ZoneProbeMapping {
                    entity_id: format!("sensor.f1_z{zid}_teros_1_vwc"),
                    kind: "vwc".into(),
                    offset: 0.0,
                    last_value: Some(vwc + 0.3),
                    healthy: true,
                    note: None,
                },
                ZoneProbeMapping {
                    entity_id: format!("sensor.f1_z{zid}_teros_2_vwc"),
                    kind: "vwc".into(),
                    offset: 0.0,
                    last_value: Some(vwc - 0.3),
                    healthy: true,
                    note: None,
                },
                ZoneProbeMapping {
                    entity_id: format!("sensor.f1_z{zid}_teros_1_ec"),
                    kind: "ec".into(),
                    offset: 0.0,
                    last_value: Some(ec),
                    healthy: true,
                    note: None,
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
            },
        };
        store.upsert_zone(&zone)?;

        // Seed 24h of realistic curve telemetry (every 20 minutes = 72 points)
        for i in (0..72).rev() {
            let t = now - Duration::minutes(i * 20);
            let hour_offset = (72 - i) as f64 / 3.0; // 0..24h progression
            let (hist_phase, hist_lights, base_vwc, base_ec) = if hour_offset < 9.0 {
                // Overnight P3 dryback
                let drop = hour_offset * 1.9;
                (Phase::P3, false, (70.0 - drop).max(52.0), ec + 0.5 - hour_offset * 0.04)
            } else if hour_offset < 11.0 {
                // Morning P0 dryback
                let drop = (hour_offset - 9.0) * 1.2;
                (Phase::P0, true, 52.5 - drop, ec + 0.3)
            } else if hour_offset < 14.0 {
                // Morning P1 ramp
                let prog = (hour_offset - 11.0) / 3.0;
                (Phase::P1, true, 50.5 + prog * 20.0, ec + 0.4 - prog * 0.5)
            } else {
                // Afternoon P2 maintenance sawtooth
                let saw = ((hour_offset * 1.7 + zid as f64).sin()) * 2.3;
                (Phase::P2, true, (vwc + saw).clamp(58.0, 71.0), ec + saw * -0.08)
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

        // Seed recent shot events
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

    // Grow plan for Flower Room 1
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

    // Dosing pumps for Flower Room 1
    for (pid, pname, prod, rem, cap, rate) in [
        ("dose-f1-a", "Pump 1 · Core", "Athena Pro Core", 14.5, 20.0, 120.0),
        ("dose-f1-b", "Pump 2 · Bloom", "Athena Pro Bloom", 11.2, 20.0, 200.0),
        ("dose-f1-bal", "Pump 3 · Balance", "Athena Balance (pH Up)", 17.8, 20.0, 45.0),
        ("dose-f1-cln", "Pump 4 · Cleanse", "Athena Cleanse", 16.0, 20.0, 25.0),
    ] {
        store.upsert_dosing_pump(&DosingPump {
            id: pid.into(),
            room_id: flower.id.clone(),
            name: pname.into(),
            product: prod.into(),
            volume_entity: Some(format!("number.{pid}_ml")),
            start_entity: Some(format!("button.{pid}_start")),
            calibrated_ml_per_s: 2.5,
            stock_remaining_l: rem,
            stock_capacity_l: cap,
            target_ml_per_100l: rate,
            last_dose_at: Some(now - Duration::hours(5)),
        })?;
    }

    // ---- Room 2: Veg Room 1 (Coco, 2 Zones) ----
    let veg = Room {
        id: "veg-1".into(),
        name: "Veg Room 1".into(),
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
        hardware: HardwareMapping {
            pump_entity: Some("switch.v1_irrigation_pump".into()),
            feed_ec_entity: Some("sensor.v1_feed_ec".into()),
            feed_ph_entity: Some("sensor.v1_feed_ph".into()),
            tank_level_entity: Some("sensor.v1_tank_level".into()),
            lights_entity: Some("light.v1_canopy".into()),
            air_temp_entity: Some("sensor.v1_air_temp".into()),
            humidity_entity: Some("sensor.v1_humidity".into()),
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
        },
        last_heartbeat: now,
    };
    store.upsert_room(&veg)?;

    for (zid, zname, vwc, ec, mode) in [
        (1u32, "Bench 1 · Mothers", 57.5, 3.1, IrrigationMode::Steering),
        (2u32, "Bench 2 · Clones & Teen", 59.2, 2.8, IrrigationMode::Timer),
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
            valve_entity: Some(format!("switch.v1_zone_{zid}_valve")),
            probes: vec![ZoneProbeMapping {
                entity_id: format!("sensor.v1_z{zid}_vwc"),
                kind: "vwc".into(),
                offset: 0.0,
                last_value: Some(vwc),
                healthy: true,
                note: None,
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
            },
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

    // Timer program for Veg Room Bench 2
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

    // One realistic advisory alert so the Alerts page shines immediately
    store.raise_alert(
        "CS-206",
        AlertSeverity::Warning,
        Some(flower.id),
        Some(3),
        "Pore EC elevated on Table C · Zoap",
        "Pore EC is 6.3 mS/cm (above P2 target 5.0 mS/cm). Next top-up will automatically scale +50% to dilute.",
    )?;

    Ok(())
}
