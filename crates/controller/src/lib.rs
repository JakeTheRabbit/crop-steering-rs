pub mod actuator;
pub mod ai;
pub mod climate;
pub mod monitors;
pub mod safety;

use anyhow::Result;
use chrono::{Duration as ChronoDuration, Utc};
use crop_steering_engine::{
    AlertSeverity, Phase, ProbeReading, Quantity, QueuedIntent, ReasonKind, ShotPriority,
    ZoneSnapshot, capacity_ok, compute_photoperiod, decide, ec_pid, fuse_probes, next_shot_size,
    order_intents, project_intents, settled_reading, shot_seconds, suggest_setpoints, to_canonical,
    validate_params, waiting_for, zone_demand_lph, zone_safety_status, zone_status_label,
};
use crop_steering_ha::HardwareBackend;
use crop_steering_store::Store;
use crop_steering_store::models::{IrrigationMode, Room, ShotEvent};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::broadcast;
use tracing::{info, warn};

const STALE_PROBE_SECONDS: i64 = 1800; // 30 min stale probe cutoff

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

    /// Spawn the background control loop (runs startup crash-recovery CS-308/309 first).
    pub fn spawn(self) {
        tokio::spawn(async move {
            match actuator::recover_interrupted_shots(&self.store, self.backend.as_ref()).await {
                Ok(n) if n > 0 => {
                    warn!(recovered = n, "Recovered interrupted shot(s) from prior run");
                }
                Err(e) => warn!(error = %e, "Startup crash-recovery check failed"),
                _ => {}
            }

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

    /// Advance all active rooms by `sim_minutes`.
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

        // 1. Sense room-level HA entities (if live)
        let mut entity_lights_on: Option<bool> = if self.backend.is_demo() {
            Some(room.env.lights_on)
        } else {
            None
        };

        if !self.backend.is_demo() {
            if let Some(ent) = room.hardware.feed_ec_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
                && let Some(v) = st.as_f64()
            {
                let conv = to_canonical(Quantity::Ec, v, st.unit_of_measurement.as_deref());
                room.env.feed_ec = conv.value.map(|val| match &room.feed_ec_cal {
                    Some(cal) if cal.valid => ((val * cal.slope + cal.offset) * 100.0).round() / 100.0,
                    _ => val,
                });
            }
            if let Some(ent) = room.hardware.feed_ph_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
                && let Some(v) = st.as_f64()
            {
                room.env.feed_ph = Some(match &room.feed_ph_cal {
                    Some(cal) if cal.valid => ((v * cal.slope + cal.offset) * 100.0).round() / 100.0,
                    _ => v,
                });
            }
            if let Some(ent) = room.hardware.tank_level_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
            {
                room.env.tank_level_pct = st.as_f64();
                room.env.tank_litres = room
                    .env
                    .tank_level_pct
                    .map(|p| ((p / 100.0) * room.env.tank_capacity_l * 10.0).round() / 10.0);
            }
            if let Some(ent) = room.hardware.air_temp_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
                && let Some(v) = st.as_f64()
            {
                room.env.air_temp_c =
                    to_canonical(Quantity::Temperature, v, st.unit_of_measurement.as_deref()).value;
            }
            if let Some(ent) = room.hardware.humidity_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
            {
                room.env.humidity_pct = st.as_f64();
            }
            if let (Some(t), Some(rh)) = (room.env.air_temp_c, room.env.humidity_pct) {
                let svp = 0.61078 * ((17.27 * t) / (t + 237.3)).exp();
                let vpd = svp * (1.0 - rh / 100.0);
                room.env.vpd_kpa = Some((vpd * 100.0).round() / 100.0);
            }
            if let Some(ent) = room.hardware.lights_entity.as_deref()
                && let Ok(Some(st)) = self.backend.read_entity(ent).await
            {
                entity_lights_on = st.is_on();
            }
        }

        // 2. Real timezone-aware photoperiod clock & grow-day rollover
        let photo = compute_photoperiod(
            now,
            room.tz_offset_minutes,
            room.lights_on_hour,
            room.lights_off_hour,
            entity_lights_on,
            room.prev_lights_on,
            room.last_reset_grow_day.as_deref(),
        );
        room.env.lights_on = photo.lights_on;
        room.prev_lights_on = Some(photo.lights_on);

        // 2b. Poll extended environmental sensors, sync active Strain Recipe hour, and run closed-loop climate PID
        let _ = climate::tick_room_climate(&self.store, self.backend.as_ref(), room, now, sim_minutes).await;

        let mut zones = self.store.list_zones(&room.id)?;

        if photo.new_grow_day {
            info!(room = %room.id, day = %photo.grow_day_key, "New grow-day rollover");
            room.last_reset_grow_day = Some(photo.grow_day_key.clone());
            room.grow_day = room.grow_day.saturating_add(1);
            // Reset per-day zone counters & clear daily flags
            for z in &mut zones {
                z.live.daily_vol_l = 0.0;
                z.live.shot_count_today = 0;
                z.live.p1_shot_count = 0;
                z.live.p1_reached = false;
                z.live.p1_extra_shots = 0;
                z.live.p1_flat_shots = 0;
                z.live.ec_flushing = false;
                z.live.p1_wetup_readings.clear();
                if let Some(v) = z.live.vwc {
                    z.live.peak_vwc = v;
                }
            }
            // Auto-advance armed GrowPlan stage if grow_day entered a new stage
            if let Ok(Some(plan)) = self.store.get_plan(&room.id)
                && plan.armed
                && let Some(stage) = plan
                    .stages
                    .iter()
                    .find(|s| room.grow_day >= s.start_day && room.grow_day <= s.end_day)
                && stage.name != room.grow_stage
            {
                room.grow_stage = stage.name.clone();
                room.steering_mode = stage.steering;
                for z in &mut zones {
                    z.params.p1_target = stage.p1_target;
                    z.params.p2_threshold = stage.p2_threshold;
                    z.params.dryback_target = stage.dryback_target;
                    z.params.ec_target_p2 = stage.ec_target_p2;
                    z.params.p2_shot_size = stage.p2_shot_size;
                    z.params = validate_params(&z.params).params;
                }
            }
            // Reset AI daily counters
            if let Ok(mut st) = self.store.get_settings() {
                st.ai_calls_today = 0;
                st.ai_spend_today_usd = 0.0;
                let _ = self.store.save_settings(&st);
            }
        }

        // 3. Sense per-zone probes (live HA fusion or realistic demo physics)
        for zone in &mut zones {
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
                        let stale = st
                            .age_seconds(now)
                            .is_some_and(|age| age > STALE_PROBE_SECONDS);
                        let raw = st.as_f64();
                        let qty = if probe.kind == "ec" {
                            Quantity::Ec
                        } else {
                            Quantity::Vwc
                        };
                        let conv = raw.map(|v| {
                            to_canonical(qty, v, st.unit_of_measurement.as_deref())
                        });
                        if let Some(c) = &conv
                            && c.status == crop_steering_engine::UnitStatus::Refused
                        {
                            let _ = monitors::dispatch_alert(
                                &self.store,
                                self.backend.as_ref(),
                                room,
                                "CS-503",
                                AlertSeverity::Warning,
                                Some(zone.id),
                                "Probe unit not accepted",
                                format!(
                                    "{}: {}",
                                    probe.entity_id,
                                    c.reason.as_deref().unwrap_or("unconvertible unit")
                                ),
                            )
                            .await;
                        }
                        let val = conv.and_then(|c| c.value);
                        probe.last_value = val;
                        if let Some(v) = val {
                            probe.recent_values.push(v);
                            if probe.recent_values.len() > 25 {
                                probe.recent_values.remove(0);
                            }
                        }
                        let flat = crop_steering_engine::is_probe_flat(&probe.recent_values, 20, 0.01);
                        probe.healthy = val.is_some() && !stale && !flat;
                        let reading = ProbeReading {
                            entity_id: probe.entity_id.clone(),
                            value: val,
                            offset: probe.offset,
                            stale,
                            flat,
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
                    if let Some(v) = fused.value
                        && v > zone.live.peak_vwc
                    {
                        zone.live.peak_vwc = v;
                    }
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
        }

        // 4. Run plumbing, flat-probe, sibling fallback, drain-backup & custom alert-rule monitors
        monitors::run_room_monitors(&self.store, self.backend.as_ref(), room, &mut zones).await?;

        // 5. Evaluate Steering Decisions + Due Timer Intents, then schedule through Priority Queue!
        struct PendingShot {
            zone_id: u32,
            priority: ShotPriority,
            kind: String,
            reason: String,
            size_pct: f64,
            duration_s: u64,
            commanded_l: f64,
            clamped: bool,
            timer_fire_key: Option<String>,
        }

        let mut pending: Vec<PendingShot> = Vec::new();
        let mut sibling_fired: HashMap<u32, (String, f64)> = HashMap::new();

        // First pass: pure Steering decisions for every zone
        for zone in &mut zones {
            let mut validated = validate_params(&zone.params).params;
            if validated.stacking_on
                && let Some(ec_s) = zone.live.ec_settled
                && zone.live.phase == Phase::P2
            {
                let (off, new_int, err) = ec_pid(
                    ec_s,
                    validated.ec_target_p2,
                    validated.p2_threshold,
                    zone.live.ec_pid_integral,
                    zone.live.ec_pid_prev_error,
                    (0.5, 0.05, 0.1),
                    0.15,
                );
                zone.live.ec_pid_integral = new_int;
                zone.live.ec_pid_prev_error = err;
                zone.live.ec_offset = off;
                validated.p2_threshold =
                    (validated.p2_threshold + off).clamp(validated.p3_emergency_floor + 3.0, validated.p1_target - 1.0);
            }

            let vwc_settled = settled_reading(&zone.live.vwc_recent_window);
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
                lights_on: photo.lights_on,
                lights_just_on: photo.lights_just_on,
                hours_to_lights_on: photo.hours_to_lights_on,
                hours_to_lights_off: photo.hours_to_lights_off,
                uptime_min: 180.0,
                feed_ec: room.env.feed_ec,
                new_grow_day: photo.new_grow_day,
                steering_held: false,
                hours_since_lights_on: photo.hours_since_lights_on,
                backed_up: zone.live.backed_up,
                p1_reached: zone.live.p1_reached,
                p1_peak_before_shot: None,
                p1_extra_shots: zone.live.p1_extra_shots,
                vwc_settled,
                p1_settled_before_shot: zone.live.p1_settled_before_shot,
                p1_expected_rise: None,
                p1_flat_shots: zone.live.p1_flat_shots,
                p1_probe_suspect: zone.live.vwc.is_none(),
                ec_flushing: zone.live.ec_flushing,
            };

            let decision = decide(&snap, &validated);
            if decision.phase != zone.live.phase {
                zone.live.phase = decision.phase;
                zone.live.phase_minutes = 0.0;
                if decision.phase == Phase::P1 {
                    zone.live.p1_shot_count = 0;
                    zone.live.p1_reached = false;
                    zone.live.p1_extra_shots = 0;
                }
                if decision.phase == Phase::P3 {
                    zone.live.ec_flushing = false;
                }
            }
            if zone.live.phase == Phase::P1
                && zone.live.vwc.is_some_and(|v| v >= validated.p1_target.min(validated.field_capacity))
            {
                zone.live.p1_reached = true;
            }
            if zone.live.ec_flushing
                && let Some(ec_now) = zone.live.ec_settled
                && ec_now <= validated.ec_flush_target.max(room.env.feed_ec.unwrap_or(0.0) + 0.2)
            {
                zone.live.ec_flushing = false;
            }

            // Update bounded auto-setpoint suggestion when wetup data exists
            if zone.live.p1_wetup_readings.len() >= 4 {
                zone.live.last_suggestion = Some(suggest_setpoints(
                    &zone.params,
                    &zone.live.p1_wetup_readings,
                    room.steering_mode,
                    room.setpoint_max_step_per_day,
                ));
            }

            let report = safety::evaluate_guards(room, zone, self.backend.as_ref(), false).await;
            zone.live.blocked_by = report.blocked_by.clone();
            zone.live.safety = zone_safety_status(
                zone.live.vwc,
                zone.live.ec,
                validated.field_capacity,
                validated.max_ec,
                Some(zone.live.safety),
                Some(10.0),
            );
            zone.live.waiting_for = waiting_for(&snap, &validated);
            let next_pct = next_shot_size(&snap, &validated);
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

            if decision.fire && zone.irrigation_mode == IrrigationMode::Steering {
                if report.allowed {
                    if let Some((secs, cmd_l, clamped)) =
                        safety::size_shot(room, zone, decision.size_pct)
                    {
                        let priority = match decision.reason.kind {
                            ReasonKind::P3Emergency
                            | ReasonKind::FlushHighEc
                            | ReasonKind::P2Rescue
                            | ReasonKind::Watchdog => ShotPriority::Rescue,
                            _ => ShotPriority::Steering,
                        };
                        let kind = format!("{:?}", decision.reason.kind).to_lowercase();
                        sibling_fired.insert(zone.id, (kind.clone(), decision.size_pct));
                        pending.push(PendingShot {
                            zone_id: zone.id,
                            priority,
                            kind,
                            reason: decision.reason.text.clone(),
                            size_pct: decision.size_pct,
                            duration_s: secs,
                            commanded_l: cmd_l,
                            clamped,
                            timer_fire_key: None,
                        });
                    }
                } else if let Some(why) = &report.blocked_by
                    && zone.live.vwc.is_some_and(|v| v <= validated.p3_emergency_floor)
                {
                    let _ = monitors::dispatch_alert(
                        &self.store,
                        self.backend.as_ref(),
                        room,
                        "CS-207",
                        AlertSeverity::Critical,
                        Some(zone.id),
                        "Dry zone, all shots blocked",
                        format!("{} VWC below rescue floor while held: {why}", zone.name),
                    )
                    .await;
                }
            } else if zone.live.vwc.is_none()
                && zone.irrigation_mode == IrrigationMode::Steering
                && report.allowed
            {
                // Blind-probe fallback: copy firing sibling OR 90-min blind safety shot
                let blind_shot = if let Some(sib_id) = zone.live.blind_fallback_zone
                    && let Some((_, sz)) = sibling_fired.get(&sib_id)
                {
                    Some((format!("Blind fallback copying sibling Zone {sib_id}"), *sz))
                } else if zone.live.blind_fallback_zone.is_none()
                    && photo.lights_on
                    && zone.live.minutes_since_shot >= 90.0
                    && zone.live.daily_vol_l < validated.max_daily_volume
                {
                    Some(("Blind fallback 90m safety shot".into(), validated.p2_shot_size))
                } else {
                    None
                };

                if let Some((why, sz)) = blind_shot
                    && let Some((secs, cmd_l, clamped)) = safety::size_shot(room, zone, sz)
                {
                    pending.push(PendingShot {
                        zone_id: zone.id,
                        priority: ShotPriority::Steering,
                        kind: "blind_fallback".into(),
                        reason: why,
                        size_pct: sz,
                        duration_s: secs,
                        commanded_l: cmd_l,
                        clamped,
                        timer_fire_key: None,
                    });
                }
            }
        }

        // Second pass: live TimerProgram projection & execution for Timer-mode zones
        let timers = self.store.list_timers(&room.id)?;
        let win_start = now - ChronoDuration::minutes(2);
        let win_end = now + ChronoDuration::seconds(30);
        for prog in &timers {
            if !prog.active {
                continue;
            }
            if let Ok(intents) = project_intents(
                prog,
                (room.lights_on_hour, room.lights_off_hour),
                win_start,
                win_end,
            ) {
                for intent in intents {
                    let fire_key = format!(
                        "{}:{}:{}",
                        intent.program_id,
                        intent.zone_id,
                        intent.at.format("%Y%m%dT%H%M")
                    );
                    if self.store.has_timer_fired(&fire_key)? {
                        continue;
                    }
                    if let Some(z) = zones.iter().find(|z| z.id == intent.zone_id)
                        && z.irrigation_mode == IrrigationMode::Timer
                    {
                        let report =
                            safety::evaluate_guards(room, z, self.backend.as_ref(), false).await;
                        if report.allowed && z.live.daily_vol_l < z.params.max_daily_volume {
                            let capped_s = shot_seconds(intent.duration_s, room.max_shot_duration_s);
                            let cmd_l = (capped_s as f64) * z.flow_lps();
                            let sz_pct = if z.total_substrate_l() > 0.0 {
                                (cmd_l / z.total_substrate_l()) * 100.0
                            } else {
                                1.0
                            };
                            pending.push(PendingShot {
                                zone_id: z.id,
                                priority: ShotPriority::Timer,
                                kind: "timer".into(),
                                reason: format!("Timer program '{}'", intent.program_name),
                                size_pct: (sz_pct * 10.0).round() / 10.0,
                                duration_s: capped_s,
                                commanded_l: cmd_l,
                                clamped: intent.duration_s > room.max_shot_duration_s,
                                timer_fire_key: Some(fire_key),
                            });
                        }
                    }
                }
            }
        }

        // 6. Priority-ordered pump-capacity queue execution (Rescue > Steering > Timer)
        let queued: Vec<QueuedIntent> = pending
            .iter()
            .enumerate()
            .map(|(idx, p)| {
                let demand = zones
                    .iter()
                    .find(|z| z.id == p.zone_id)
                    .map(|z| {
                        zone_demand_lph(z.plant_count, z.drippers_per_plant, z.dripper_flow_lph)
                    })
                    .unwrap_or(0.0);
                QueuedIntent {
                    zone_id: p.zone_id,
                    priority: p.priority,
                    requested_at_ms: idx as i64,
                    demand_lph: demand,
                }
            })
            .collect();

        let ordered = order_intents(&queued);
        let running_lph: Vec<f64> = Vec::new();

        for item in ordered {
            if !capacity_ok(
                &running_lph,
                item.demand_lph,
                room.max_flow_lph,
                room.max_concurrent_zones.max(1),
            ) {
                let _ = monitors::dispatch_alert(
                    &self.store,
                    self.backend.as_ref(),
                    room,
                    "CS-214",
                    AlertSeverity::Warning,
                    Some(item.zone_id),
                    "Zone needs more than its pump",
                    format!(
                        "Zone {} flow demand {:.0} L/h exceeds room pump limit.",
                        item.zone_id, item.demand_lph
                    ),
                )
                .await;
                continue;
            }
            if let Some(ps) = pending.iter().find(|p| p.zone_id == item.zone_id)
                && let Some(zone) = zones.iter_mut().find(|z| z.id == ps.zone_id)
            {
                if ps.clamped {
                    let _ = self.store.raise_alert(
                        "CS-306",
                        AlertSeverity::Warning,
                        Some(room.id.clone()),
                        Some(zone.id),
                        "Shot cut to maximum length",
                        format!("{} shot was capped to {}s", zone.name, ps.duration_s),
                    );
                }
                if let Some(fk) = &ps.timer_fire_key {
                    let _ = self.store.mark_timer_fired(fk);
                }
                match actuator::execute_shot(
                    &self.store,
                    self.backend.as_ref(),
                    room,
                    zone,
                    &ps.kind,
                    &ps.reason,
                    ps.size_pct,
                    ps.duration_s,
                    ps.commanded_l,
                    false,
                )
                .await
                {
                    Ok(shot) => {
                        if ps.kind == "p3emergency" {
                            let _ = ai::rollback_ai_on_rescue(&self.store, room, zone.id);
                        }
                        let _ = self.events.send(ControllerEvent::ShotCompleted { shot });
                    }
                    Err(err) => {
                        warn!(room = %room.id, zone = zone.id, error = %err, "Shot failed");
                    }
                }
            }
        }

        // Persist updated zones + telemetry
        for zone in &zones {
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

    /// Execute an operator-confirmed dosing pump action (real HA number+button entities with overrun guard CS-801).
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

        let expected_s = dose_ml / pump.calibrated_ml_per_s.max(0.1);
        if expected_s > 600.0 {
            let _ = monitors::dispatch_alert(
                &self.store,
                self.backend.as_ref(),
                &room,
                "CS-801",
                AlertSeverity::Critical,
                None,
                "Dosing pump overrun prevented",
                format!(
                    "Requested {:.0} mL on {} would take {:.0}s (> 600s max safety limit).",
                    dose_ml, pump.name, expected_s
                ),
            )
            .await;
            anyhow::bail!("Dose rejected: exceeds 600s max dosing runtime (CS-801)");
        }

        room.dosing_hold = true;
        self.store.upsert_room(&room)?;

        let result: Result<()> = async {
            if let Some(vol_ent) = pump.volume_entity.as_deref() {
                self.backend.set_number(vol_ent, dose_ml).await?;
            }
            if let Some(start_ent) = pump.start_entity.as_deref() {
                self.backend.press_button(start_ent).await?;
            }
            if self.backend.is_demo() {
                tokio::time::sleep(std::time::Duration::from_millis(180)).await;
            }
            Ok(())
        }
        .await;

        room.dosing_hold = false;
        if let Err(e) = result {
            let _ = self.store.upsert_room(&room);
            let _ = monitors::dispatch_alert(
                &self.store,
                self.backend.as_ref(),
                &room,
                "CS-802",
                AlertSeverity::Warning,
                None,
                "Dose not confirmed",
                format!("Dosing command on {} failed: {e}", pump.name),
            )
            .await;
            return Err(e);
        }

        pump.stock_remaining_l = (pump.stock_remaining_l - dose_ml / 1000.0).max(0.0);
        pump.last_dose_at = Some(Utc::now());
        self.store.upsert_dosing_pump(pump)?;

        if self.backend.is_demo() {
            if pump.product.to_lowercase().contains("balance") {
                if let Some(ph) = room.env.feed_ph {
                    room.env.feed_ph = Some(((ph + 0.08).min(6.4) * 100.0).round() / 100.0);
                }
            } else if let Some(ec) = room.env.feed_ec {
                room.env.feed_ec =
                    Some(((ec + (dose_ml / 1000.0) * 0.3).min(4.0) * 100.0).round() / 100.0);
            }
        }
        self.store.upsert_room(&room)?;

        info!(room = %room_id, pump = %pump_id, dose_ml, "Dosing pump run completed");
        let _ = self.events.send(ControllerEvent::StateUpdated {
            room_id: room_id.to_string(),
            at: Utc::now().to_rfc3339(),
        });
        Ok(room)
    }
}
