pub mod actuator;
pub mod safety;

use anyhow::Result;
use chrono::Utc;
use crop_steering_engine::{
    AlertSeverity, Phase, ProbeReading, Quantity, ZoneSnapshot, decide, fuse_probes,
    next_shot_size, shot_seconds, to_canonical, validate_params, waiting_for, zone_safety_status,
    zone_status_label,
};
use crop_steering_ha::HardwareBackend;
use crop_steering_store::Store;
use crop_steering_store::models::{IrrigationMode, Room, ShotEvent};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::broadcast;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControllerEvent {
    StateUpdated { room_id: String, at: String },
    ShotCompleted { shot: ShotEvent },
    RoomStopped { room_id: String },
}

#[derive(Clone)]
pub struct Controller {
    pub store: Store,
    pub backend: Arc<dyn HardwareBackend>,
    pub events: broadcast::Sender<ControllerEvent>,
}

impl Controller {
    pub fn new(store: Store, backend: Arc<dyn HardwareBackend>) -> Self {
        let (events, _) = broadcast::channel(128);
        Self {
            store,
            backend,
            events,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ControllerEvent> {
        self.events.subscribe()
    }

    /// Spawn the background control loop.
    pub fn spawn(self) {
        tokio::spawn(async move {
            loop {
                let interval = self
                    .store
                    .get_settings()
                    .map(|s| s.poll_interval_s.clamp(5, 120))
                    .unwrap_or(15);
                if let Err(e) = self.tick_all_rooms(1.0).await {
                    warn!(error = %e, "Controller tick failed");
                }
                tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
            }
        });
    }

    /// Advance all active rooms by `sim_minutes` (1.0 in normal loop, or e.g. 30.0 when user clicks "Simulate +30m").
    pub async fn tick_all_rooms(&self, sim_minutes: f64) -> Result<()> {
        let rooms = self.store.list_rooms()?;
        for mut room in rooms {
            if let Err(e) = self.tick_room(&mut room, sim_minutes).await {
                warn!(room = %room.id, error = %e, "Room tick failed");
            }
        }
        Ok(())
    }

    async fn tick_room(&self, room: &mut Room, sim_minutes: f64) -> Result<()> {
        let now = Utc::now();
        room.last_heartbeat = now;

        // Read live room-level sensors when connected to real HA
        if !self.backend.is_demo() {
            if let Some(ent) = room.hardware.feed_ec_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
                && let Some(v) = st.as_f64()
            {
                let conv = to_canonical(Quantity::Ec, v, st.unit_of_measurement.as_deref());
                room.env.feed_ec = conv.value;
            }
            if let Some(ent) = room.hardware.feed_ph_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
                && let Some(v) = st.as_f64()
            {
                room.env.feed_ph = Some(v);
            }
            if let Some(ent) = room.hardware.tank_level_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
            {
                room.env.tank_level_pct = st.as_f64();
            }
            if let Some(ent) = room.hardware.lights_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
                && let Some(on) = st.is_on()
            {
                room.env.lights_on = on;
            }
        }

        let mut zones = self.store.list_zones(&room.id)?;
        for zone in &mut zones {
            // 1. Sense: live HA probe fusion or gentle simulated transpiration in demo mode
            if self.backend.is_demo() {
                if let Some(vwc) = zone.live.vwc {
                    let rate_per_hr = if room.env.lights_on { 1.45 } else { 0.75 };
                    let drop = rate_per_hr * (sim_minutes / 60.0);
                    let next_vwc = (vwc - drop).max(25.0);
                    zone.live.vwc = Some((next_vwc * 10.0).round() / 10.0);
                    if zone.live.peak_vwc > 0.0 {
                        zone.live.dryback_pct = (((zone.live.peak_vwc - next_vwc)
                            / zone.live.peak_vwc
                            * 100.0)
                            .max(0.0)
                            * 10.0)
                            .round()
                            / 10.0;
                    }
                    // Slight EC rise as substrate dries
                    if let Some(ec) = zone.live.ec {
                        let next_ec = (ec + drop * 0.045).min(12.0);
                        let r = (next_ec * 100.0).round() / 100.0;
                        zone.live.ec = Some(r);
                        zone.live.ec_settled = Some(r);
                    }
                }
                zone.live.minutes_since_shot += sim_minutes;
                zone.live.phase_minutes += sim_minutes;
            } else {
                let mut vwc_probes = Vec::new();
                let mut ec_probes = Vec::new();
                for probe in &mut zone.probes {
                    if let Ok(Some(st)) = self.backend.read_entity(&probe.entity_id).await {
                        let raw = st.as_f64();
                        let qty = if probe.kind == "ec" {
                            Quantity::Ec
                        } else {
                            Quantity::Vwc
                        };
                        let val = raw.and_then(|v| {
                            to_canonical(qty, v, st.unit_of_measurement.as_deref()).value
                        });
                        probe.last_value = val;
                        probe.healthy = val.is_some();
                        let reading = ProbeReading {
                            entity_id: probe.entity_id.clone(),
                            value: val,
                            offset: probe.offset,
                            stale: false,
                            flat: false,
                        };
                        if probe.kind == "ec" {
                            ec_probes.push(reading);
                        } else if probe.kind == "vwc" {
                            vwc_probes.push(reading);
                        }
                    }
                }
                if !vwc_probes.is_empty() {
                    let fused = fuse_probes(&vwc_probes, (0.0, 100.0), 12.0);
                    zone.live.vwc = fused.value;
                }
                if !ec_probes.is_empty() {
                    let fused = fuse_probes(&ec_probes, (0.0, 20.0), 2.5);
                    zone.live.ec = fused.value;
                    if zone.live.minutes_since_shot >= zone.params.ec_settle_min {
                        zone.live.ec_settled = fused.value;
                    }
                }
                zone.live.minutes_since_shot += sim_minutes;
                zone.live.phase_minutes += sim_minutes;
            }

            // 2. Decide (pure Rust engine)
            let validated = validate_params(&zone.params);
            let snap = ZoneSnapshot {
                vwc: zone.live.vwc.unwrap_or(50.0),
                ec: zone.live.ec,
                ec_settled: zone.live.ec_settled,
                phase: zone.live.phase,
                peak_vwc: zone.live.peak_vwc,
                dryback_pct: zone.live.dryback_pct,
                dryback_rate: zone.live.dryback_rate,
                shot_count: zone.live.p1_shot_count,
                phase_minutes: zone.live.phase_minutes,
                minutes_since_shot: zone.live.minutes_since_shot,
                daily_vol: zone.live.daily_vol_l,
                ec_smooth: zone.live.ec,
                lights_on: room.env.lights_on,
                lights_just_on: false,
                hours_to_lights_on: if room.env.lights_on { 16.0 } else { 4.0 },
                hours_to_lights_off: if room.env.lights_on { 5.0 } else { 16.0 },
                uptime_min: 180.0,
                feed_ec: room.env.feed_ec,
                new_grow_day: false,
                steering_held: false,
                hours_since_lights_on: if room.env.lights_on { Some(7.0) } else { None },
                backed_up: false,
                p1_reached: zone.live.p1_reached,
                p1_peak_before_shot: None,
                p1_extra_shots: zone.live.p1_extra_shots,
                vwc_settled: zone.live.vwc,
                p1_settled_before_shot: None,
                p1_expected_rise: None,
                p1_flat_shots: 0,
                p1_probe_suspect: zone.live.vwc.is_none(),
                ec_flushing: false,
            };

            let decision = decide(&snap, &validated.params);
            if decision.phase != zone.live.phase {
                zone.live.phase = decision.phase;
                zone.live.phase_minutes = 0.0;
                if decision.phase == Phase::P1 {
                    zone.live.p1_shot_count = 0;
                    zone.live.p1_reached = false;
                    zone.live.p1_extra_shots = 0;
                }
            }

            // 3. Check guards
            let report = safety::evaluate_guards(room, zone, self.backend.as_ref(), false).await;
            zone.live.blocked_by = report.blocked_by.clone();
            zone.live.safety = zone_safety_status(
                zone.live.vwc,
                zone.live.ec,
                validated.params.field_capacity,
                validated.params.max_ec,
                Some(zone.live.safety),
                Some(10.0),
            );
            zone.live.waiting_for = waiting_for(&snap, &validated.params);
            let next_pct = next_shot_size(&snap, &validated.params);
            let next_l = (next_pct / 100.0) * zone.total_substrate_l();
            let flow_lps = zone.flow_lps().max(0.0001);
            zone.live.next_shot_pct = (next_pct * 10.0).round() / 10.0;
            zone.live.next_shot_l = (next_l * 100.0).round() / 100.0;
            zone.live.next_shot_s = shot_seconds(next_l / flow_lps, room.max_shot_duration_s);
            zone.live.status_label = zone_status_label(
                decision.phase,
                decision.fire,
                report.blocked_by.as_deref(),
                zone.live.vwc.is_none(),
                Some(&decision.reason),
            );
            if !decision.reason.text.is_empty() {
                zone.live.last_reason = decision.reason.text.clone();
            }

            // 4. Act if due and in Steering mode
            if decision.fire && zone.irrigation_mode == IrrigationMode::Steering {
                if report.allowed {
                    if let Some((secs, cmd_l, clamped)) =
                        safety::size_shot(room, zone, decision.size_pct)
                    {
                        if clamped {
                            let _ = self.store.raise_alert(
                                "CS-306",
                                AlertSeverity::Warning,
                                Some(room.id.clone()),
                                Some(zone.id),
                                "Shot cut to maximum length",
                                format!("Zone {} shot was capped to {}s", zone.id, secs),
                            );
                        }
                        let kind = format!("{:?}", decision.reason.kind).to_lowercase();
                        match actuator::execute_shot(
                            &self.store,
                            self.backend.as_ref(),
                            room,
                            zone,
                            &kind,
                            &decision.reason.text,
                            decision.size_pct,
                            secs,
                            cmd_l,
                            false,
                        )
                        .await
                        {
                            Ok(shot) => {
                                let _ = self.events.send(ControllerEvent::ShotCompleted { shot });
                            }
                            Err(err) => {
                                warn!(room = %room.id, zone = zone.id, error = %err, "Shot failed");
                            }
                        }
                    }
                } else if let Some(why) = &report.blocked_by {
                    // Record held event if critical dry zone
                    if zone.live.vwc.is_some_and(|v| v <= zone.params.p3_emergency_floor) {
                        let _ = self.store.raise_alert(
                            "CS-207",
                            AlertSeverity::Critical,
                            Some(room.id.clone()),
                            Some(zone.id),
                            "Dry zone, all shots blocked",
                            format!("Zone {} VWC below rescue floor while held: {why}", zone.id),
                        );
                    }
                }
            }

            // Record telemetry sample periodically (when simulating >5m or ~every 5m)
            if sim_minutes >= 5.0 || (zone.live.phase_minutes as u64).is_multiple_of(5) {
                let _ = self.store.append_telemetry(
                    &room.id,
                    zone.id,
                    now,
                    zone.live.vwc,
                    zone.live.ec,
                    room.env.feed_ec,
                    zone.live.phase,
                    room.env.lights_on,
                );
            }

            self.store.upsert_zone(zone)?;
        }

        self.store.upsert_room(room)?;
        let _ = self.events.send(ControllerEvent::StateUpdated {
            room_id: room.id.clone(),
            at: now.to_rfc3339(),
        });
        Ok(())
    }

    /// Execute an operator-confirmed manual test shot on a zone.
    pub async fn run_test_shot(
        &self,
        room_id: &str,
        zone_id: u32,
        duration_s: u64,
    ) -> Result<ShotEvent> {
        let mut room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
        let mut zone = self
            .store
            .get_zone(room_id, zone_id)?
            .ok_or_else(|| anyhow::anyhow!("zone {zone_id} not found"))?;

        let report = safety::evaluate_guards(&room, &zone, self.backend.as_ref(), true).await;
        if !report.allowed {
            anyhow::bail!(
                "Test shot blocked by safety guard: {}",
                report.blocked_by.unwrap_or_else(|| "unknown".into())
            );
        }

        let capped_s = shot_seconds(duration_s as f64, room.max_shot_duration_s);
        let commanded_l = (capped_s as f64) * zone.flow_lps();
        let size_pct = if zone.total_substrate_l() > 0.0 {
            (commanded_l / zone.total_substrate_l()) * 100.0
        } else {
            1.0
        };

        let shot = actuator::execute_shot(
            &self.store,
            self.backend.as_ref(),
            &mut room,
            &mut zone,
            "test_shot",
            &format!("Manual test shot ({capped_s}s)"),
            size_pct,
            capped_s,
            commanded_l,
            true,
        )
        .await?;
        let _ = self
            .events
            .send(ControllerEvent::ShotCompleted { shot: shot.clone() });
        Ok(shot)
    }

    pub async fn stop_all(&self, room_id: &str) -> Result<Room> {
        let room = actuator::stop_all_room(&self.store, self.backend.as_ref(), room_id).await?;
        let _ = self.events.send(ControllerEvent::RoomStopped {
            room_id: room_id.to_string(),
        });
        Ok(room)
    }

    /// Execute an operator-confirmed dosing pump action (bounded and logged).
    pub async fn run_dose(&self, room_id: &str, pump_id: &str, dose_ml: f64) -> Result<Room> {
        if !dose_ml.is_finite() || dose_ml <= 0.0 || dose_ml > 5000.0 {
            anyhow::bail!("dose_ml must be between 1 and 5000 mL");
        }
        let mut room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
        let mut pumps = self.store.list_dosing_pumps(room_id)?;
        let Some(pump) = pumps.iter_mut().find(|p| p.id == pump_id) else {
            anyhow::bail!("dosing pump {pump_id} not found");
        };

        room.dosing_hold = true;
        self.store.upsert_room(&room)?;

        // Simulate or trigger pump safely
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        pump.stock_remaining_l = (pump.stock_remaining_l - dose_ml / 1000.0).max(0.0);
        pump.last_dose_at = Some(Utc::now());
        self.store.upsert_dosing_pump(pump)?;

        if self.backend.is_demo() {
            if pump.product.to_lowercase().contains("balance") {
                if let Some(ph) = room.env.feed_ph {
                    room.env.feed_ph = Some(((ph + 0.08).min(6.4) * 100.0).round() / 100.0);
                }
            } else if let Some(ec) = room.env.feed_ec {
                room.env.feed_ec = Some(((ec + (dose_ml / 1000.0) * 0.3).min(4.0) * 100.0).round() / 100.0);
            }
        }
        room.dosing_hold = false;
        self.store.upsert_room(&room)?;

        info!(room = %room_id, pump = %pump_id, dose_ml, "Dosing pump run completed");
        let _ = self.events.send(ControllerEvent::StateUpdated {
            room_id: room_id.to_string(),
            at: Utc::now().to_rfc3339(),
        });
        Ok(room)
    }
}
