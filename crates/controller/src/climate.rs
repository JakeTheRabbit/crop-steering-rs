use anyhow::Result;
use chrono::{DateTime, Duration, Timelike, Utc};
use crop_steering_engine::{
    ClimatePidConfig, ClimateSnapshot, ClimateTargets, Quantity, compute_air_vpd,
    compute_dew_point, compute_dli_from_ppfd, compute_leaf_vpd, compute_mold_risk_index,
    compute_ultrasonic_tank_pct, evaluate_climate_control, to_canonical,
};
use crop_steering_ha::{EntityState, HardwareBackend};
use crop_steering_store::Store;
use crop_steering_store::models::{HardwareMapping, HourlySetpoint, Room, StrainRecipe};
use serde::{Deserialize, Serialize};

/// Look up the exact hourly setpoint for `(grow_day, local_hour)` from a `StrainRecipe`,
/// checking `day_overrides` first and falling back to the matching `RecipeStage.hourly_profile`.
pub fn resolve_recipe_hour(
    recipe: &StrainRecipe,
    grow_day: u32,
    local_hour: u8,
) -> Option<HourlySetpoint> {
    let h = local_hour % 24;
    if let Some(ov) = recipe.day_overrides.iter().find(|d| d.day == grow_day)
        && let Some(pt) = ov.hours.iter().find(|x| x.hour == h)
    {
        return Some(pt.clone());
    }
    let stage = recipe
        .stages
        .iter()
        .find(|s| grow_day >= s.start_day && grow_day <= s.end_day)
        .or_else(|| recipe.stages.last())?;
    stage.hourly_profile.iter().find(|x| x.hour == h).cloned()
}

/// Poll all extended environmental sensors from Home Assistant, compute derived metrics
/// (Air VPD, Leaf VPD, Dew Point, DLI), sync targets from the active Strain Recipe if enabled,
/// evaluate closed-loop PID & safety interlocks, and drive mapped HA actuators.
pub async fn tick_room_climate(
    store: &Store,
    backend: &dyn HardwareBackend,
    room: &mut Room,
    now: DateTime<Utc>,
    dt_minutes: f64,
) -> Result<()> {
    // 1. Read extended HA environmental sensors when connected to live HA
    if !backend.is_demo() {
        if let Some(ent) = room.hardware.leaf_temp_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
            && let Some(v) = st.as_f64()
        {
            room.env.leaf_temp_c =
                to_canonical(Quantity::Temperature, v, st.unit_of_measurement.as_deref()).value;
        }
        if let Some(ent) = room.hardware.root_temp_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
            && let Some(v) = st.as_f64()
        {
            room.env.root_temp_c =
                to_canonical(Quantity::Temperature, v, st.unit_of_measurement.as_deref()).value;
        }
        if let Some(ent) = room.hardware.co2_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
        {
            room.env.co2_ppm = st.as_f64();
        }
        if let Some(ent) = room.hardware.ppfd_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
        {
            room.env.ppfd_umol = st.as_f64();
        }
        if let Some(ent) = room.hardware.dli_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
        {
            room.env.dli_mol = st.as_f64();
        }
        if let Some(ent) = room.hardware.air_velocity_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
        {
            room.env.air_velocity_ms = st.as_f64();
        }
        if let Some(ent) = room.hardware.vpd_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
        {
            room.env.vpd_kpa = st.as_f64();
        }
        if let Some(ent) = room.hardware.leaf_vpd_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
        {
            room.env.leaf_vpd_kpa = st.as_f64();
        }
        if let Some(ent) = room.hardware.dew_point_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
            && let Some(v) = st.as_f64()
        {
            room.env.dew_point_c =
                to_canonical(Quantity::Temperature, v, st.unit_of_measurement.as_deref()).value;
        }
    }

    // 2. Sync climate targets from active Strain Recipe (exact Day + Local Hour) when auto-following
    let local_time = now + Duration::minutes(room.tz_offset_minutes as i64);
    let mut local_hour = local_time.hour() as u8;
    // In demo simulator mode, align resolved recipe hour with simulated lights_on state so daylight targets shine
    if backend.is_demo() {
        let on_h = room.lights_on_hour.round() as u8 % 24;
        let off_h = room.lights_off_hour.round() as u8 % 24;
        let hour_is_lit = if on_h < off_h {
            local_hour >= on_h && local_hour < off_h
        } else {
            local_hour >= on_h || local_hour < off_h
        };
        if room.env.lights_on && !hour_is_lit {
            local_hour = ((on_h as u16 + 6) % 24) as u8;
        } else if !room.env.lights_on && hour_is_lit {
            local_hour = ((off_h as u16 + 3) % 24) as u8;
        }
    }
    if let Some(rid) = room.climate.follow_recipe_id.as_deref()
        && let Ok(Some(recipe)) = store.get_recipe(rid)
        && let Some(hr) = resolve_recipe_hour(&recipe, room.grow_day, local_hour)
    {
        room.climate.target_temp_c = hr.temp_c;
        room.climate.target_rh_pct = hr.rh_pct;
        room.climate.target_vpd_kpa = hr.vpd_kpa;
        room.climate.target_co2_ppm = hr.co2_ppm;
        room.climate.target_ppfd = hr.ppfd;
    }

    // 3. Derived psychrometrics & DLI fallback calculation
    if let (Some(t), Some(rh)) = (room.env.air_temp_c, room.env.humidity_pct) {
        if room.hardware.vpd_entity.is_none() || backend.is_demo() {
            room.env.vpd_kpa = Some(compute_air_vpd(t, rh));
        }
        let leaf_t = room
            .env
            .leaf_temp_c
            .unwrap_or_else(|| ((t + room.climate.leaf_temp_offset_c) * 10.0).round() / 10.0);
        room.env.leaf_temp_c = Some(leaf_t);
        if room.hardware.leaf_vpd_entity.is_none() || backend.is_demo() {
            room.env.leaf_vpd_kpa = Some(compute_leaf_vpd(t, leaf_t, rh));
        }
        if room.hardware.dew_point_entity.is_none() || backend.is_demo() {
            room.env.dew_point_c = Some(compute_dew_point(t, rh));
        }
        room.env.mold_risk_pct = Some(compute_mold_risk_index(t, rh));
    }

    // Ultrasonic tank depth (mm -> % -> L) & live hardware watchdogs (sump leak, keep-ON switches, Zigbee bridge)
    if !backend.is_demo() {
        if let Some(ent) = room.hardware.ultrasonic_tank_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
            && let Some(mm) = st.as_f64()
        {
            room.env.ultrasonic_mm = Some(mm);
            let pct = compute_ultrasonic_tank_pct(
                mm,
                room.manifold.ultrasonic_full_mm,
                room.manifold.ultrasonic_empty_mm,
            );
            room.env.tank_level_pct = Some(pct);
            room.env.tank_litres =
                Some(((pct / 100.0) * room.env.tank_capacity_l * 10.0).round() / 10.0);
        }
        if let Some(ent) = room.hardware.feed_water_temp_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
            && let Some(v) = st.as_f64()
        {
            room.env.feed_water_temp_c =
                to_canonical(Quantity::Temperature, v, st.unit_of_measurement.as_deref()).value;
        }
        if let Some(ent) = room.hardware.zigbee_bridge_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
        {
            room.env.zigbee_bridge_online = st.is_on();
        }
        if let Some(ent) = room.hardware.leak_sensor_entity.as_deref()
            && let Ok(Some(st)) = backend.read_entity(ent).await
        {
            let leaking = st.is_on() == Some(true);
            room.manifold_state.leak_detected = leaking;
            if leaking && room.hardware_fault_latch.is_none() {
                let msg = format!("Sump water leak detected on {ent} — STOP ALL triggered");
                room.hardware_fault_latch = Some(msg.clone());
                room.watering_enabled = false;
                let _ = store.raise_alert(
                    "CS-319",
                    crop_steering_engine::AlertSeverity::Critical,
                    Some(room.id.clone()),
                    None,
                    "Sump Water Leak Detected",
                    msg,
                );
            }
        }
        // Keep-ON anti-tamper guard (e.g. backup exhaust sonoff switch)
        for keep_ent in &room.hardware.keep_on_entities {
            if let Ok(Some(st)) = backend.read_entity(keep_ent).await
                && st.is_on() == Some(false)
            {
                let _ = backend.set_switch_with_readback(keep_ent, true).await;
            }
        }
    }

    let photo_hours = if room.lights_off_hour > room.lights_on_hour {
        room.lights_off_hour - room.lights_on_hour
    } else {
        (24.0 - room.lights_on_hour) + room.lights_off_hour
    };
    if let Some(ppfd) = room.env.ppfd_umol
        && (room.hardware.dli_entity.is_none() || backend.is_demo())
    {
        room.env.dli_mol = Some(compute_dli_from_ppfd(ppfd, photo_hours));
    }

    // 4. Evaluate closed-loop PID & safety-interlocked climate controller
    let targets = ClimateTargets {
        lights_on: room.env.lights_on,
        temp_c: room.climate.target_temp_c,
        rh_pct: room.climate.target_rh_pct,
        vpd_kpa: room.climate.target_vpd_kpa,
        co2_ppm: room.climate.target_co2_ppm,
        ppfd: if room.env.lights_on {
            room.climate.target_ppfd
        } else {
            0.0
        },
        air_velocity_ms: room.climate.target_air_velocity_ms,
    };
    let snap = ClimateSnapshot {
        air_temp_c: room.env.air_temp_c,
        leaf_temp_c: room.env.leaf_temp_c,
        humidity_pct: room.env.humidity_pct,
        co2_ppm: room.env.co2_ppm,
        ppfd_umol: room.env.ppfd_umol,
        air_velocity_ms: room.env.air_velocity_ms,
        lights_on: room.env.lights_on,
        prev_integral: room.climate.pid_integral,
        prev_error: room.climate.pid_prev_error,
        dt_minutes: dt_minutes.max(0.5),
    };
    let cfg = ClimatePidConfig {
        ac_kp: room.climate.ac_kp,
        ac_ki: room.climate.ac_ki,
        ac_kd: room.climate.ac_kd,
        temp_deadband_c: room.climate.temp_deadband_c,
        rh_deadband_pct: room.climate.rh_deadband_pct,
        co2_deadband_ppm: room.climate.co2_deadband_ppm,
        co2_exhaust_interlock: room.climate.co2_exhaust_interlock,
        max_co2_safety_ppm: room.climate.max_co2_safety_ppm,
        high_temp_dim_c: room.climate.high_temp_dim_c,
        high_temp_cutoff_c: room.climate.high_temp_cutoff_c,
        max_fixture_ppfd: room.climate.max_fixture_ppfd,
        exhaust_min_pct: room.climate.exhaust_min_pct,
        exhaust_max_pct: room.climate.exhaust_max_pct,
        intake_ratio: room.climate.intake_ratio,
        night_vent_enabled: room.climate.night_vent_enabled,
        low_co2_dim_enabled: room.climate.low_co2_dim_enabled,
        low_co2_threshold_ppm: room.climate.low_co2_threshold_ppm,
        low_co2_dim_pct: room.climate.low_co2_dim_pct,
        co2_max_run_min: room.climate.co2_max_run_min,
        acclimation_enabled: room.climate.acclimation_enabled,
        acclimation_start_pct: room.climate.acclimation_start_pct,
        acclimation_end_pct: room.climate.acclimation_end_pct,
        acclimation_days: room.climate.acclimation_days,
        grow_day: room.grow_day,
    };

    let dec = evaluate_climate_control(&snap, &targets, &cfg);
    room.climate.pid_integral = dec.next_integral;
    room.climate.pid_prev_error = dec.next_error;
    room.climate.last_decision_reasons = dec.reasons.clone();

    if room.climate.enabled && room.active && room.hardware_fault_latch.is_none() {
        room.env.ac_mode = dec.ac_mode.clone();
        room.env.ac_setpoint_c = Some(dec.ac_setpoint_c);
        room.env.ac_pid_output_pct = dec.ac_pid_output_pct;
        room.env.dehu_1_on = dec.dehu_1_on;
        room.env.dehu_2_on = dec.dehu_2_on;
        room.env.humidifier_on = dec.humidifier_on;
        room.env.co2_injecting = dec.co2_valve_on;
        room.env.ceiling_vent_on = dec.ceiling_vent_on;
        room.env.low_co2_dimmed = dec.low_co2_dimmed;
        room.env.co2_tank_empty_warn = room.env.lights_on
            && room.climate.target_co2_ppm >= 800.0
            && room.env.co2_ppm.unwrap_or(room.climate.target_co2_ppm)
                < room.climate.target_co2_ppm - 300.0;
        room.env.exhaust_fan_pct = dec.exhaust_fan_pct;
        room.env.intake_fan_pct = dec.intake_fan_pct;
        room.env.circ_fan_pct = dec.circ_fan_pct;
        room.env.light_dimmer_pct = dec.light_dimmer_pct;

        // Drive Home Assistant actuators
        if let Some(ent) = room.hardware.ceiling_vent_entity.as_deref() {
            let _ = backend
                .set_switch_with_readback(ent, dec.ceiling_vent_on)
                .await;
        }
        if let Some(ent) = room.hardware.ac_climate_entity.as_deref() {
            let _ = backend
                .set_climate(ent, &dec.ac_mode, Some(dec.ac_setpoint_c))
                .await;
        }
        if let Some(ent) = room.hardware.dehumidifier_1_entity.as_deref() {
            let _ = backend
                .set_humidifier(ent, dec.dehu_1_on, Some(dec.dehu_target_rh))
                .await;
        }
        if let Some(ent) = room.hardware.dehumidifier_2_entity.as_deref() {
            let _ = backend
                .set_humidifier(ent, dec.dehu_2_on, Some(dec.dehu_target_rh))
                .await;
        }
        if let Some(ent) = room.hardware.humidifier_entity.as_deref() {
            let _ = backend
                .set_humidifier(ent, dec.humidifier_on, Some(room.climate.target_rh_pct))
                .await;
        }
        if let Some(ent) = room.hardware.co2_valve_entity.as_deref() {
            let _ = backend
                .set_switch_with_readback(ent, dec.co2_valve_on)
                .await;
        }
        if let Some(ent) = room.hardware.exhaust_fan_entity.as_deref() {
            let _ = backend.set_fan_percentage(ent, dec.exhaust_fan_pct).await;
        }
        if let Some(ent) = room.hardware.intake_fan_entity.as_deref() {
            let _ = backend.set_fan_percentage(ent, dec.intake_fan_pct).await;
        }
        if let Some(ent) = room.hardware.circ_fan_entity.as_deref() {
            let _ = backend.set_fan_percentage(ent, dec.circ_fan_pct).await;
        }
        if let Some(ent) = room.hardware.light_dimmer_entity.as_deref() {
            let _ = backend
                .set_light_brightness_pct(ent, dec.lights_on, dec.light_dimmer_pct)
                .await;
        }

        // Advance demo climate physics gently toward active targets
        if backend.is_demo() && dt_minutes > 0.0 {
            let step = (dt_minutes / 30.0).clamp(0.05, 1.0);
            if let Some(t) = room.env.air_temp_c {
                let next_t = t + (room.climate.target_temp_c - t) * 0.35 * step;
                let r_t = (next_t * 10.0).round() / 10.0;
                room.env.air_temp_c = Some(r_t);
                room.env.leaf_temp_c =
                    Some(((r_t + room.climate.leaf_temp_offset_c) * 10.0).round() / 10.0);
            }
            if let Some(rh) = room.env.humidity_pct {
                let next_rh = rh + (room.climate.target_rh_pct - rh) * 0.35 * step;
                room.env.humidity_pct = Some((next_rh * 10.0).round() / 10.0);
            }
            if let Some(c) = room.env.co2_ppm {
                let target_c = if room.env.lights_on {
                    room.climate.target_co2_ppm
                } else {
                    440.0
                };
                let next_c = c + (target_c - c) * 0.4 * step;
                room.env.co2_ppm = Some(next_c.round());
            }
            let ppfd = if dec.lights_on {
                ((dec.light_dimmer_pct as f64 / 100.0) * room.climate.max_fixture_ppfd).round()
            } else {
                0.0
            };
            room.env.ppfd_umol = Some(ppfd);
            room.env.dli_mol = Some(compute_dli_from_ppfd(ppfd, photo_hours));
            if let (Some(t), Some(rh)) = (room.env.air_temp_c, room.env.humidity_pct) {
                room.env.vpd_kpa = Some(compute_air_vpd(t, rh));
                let lt = room.env.leaf_temp_c.unwrap_or(t - 1.4);
                room.env.leaf_vpd_kpa = Some(compute_leaf_vpd(t, lt, rh));
                room.env.dew_point_c = Some(compute_dew_point(t, rh));
            }
        }
    }

    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub struct ManualClimateCommand {
    pub ac_mode: Option<String>,
    pub ac_setpoint_c: Option<f64>,
    pub dehu_1_on: Option<bool>,
    pub dehu_2_on: Option<bool>,
    pub humidifier_on: Option<bool>,
    pub co2_injecting: Option<bool>,
    pub exhaust_fan_pct: Option<u8>,
    pub intake_fan_pct: Option<u8>,
    pub circ_fan_pct: Option<u8>,
    pub lights_on: Option<bool>,
    pub light_dimmer_pct: Option<u8>,
}

/// Apply direct confirmed manual environmental commands to Home Assistant actuators.
pub async fn apply_manual_climate_command(
    backend: &dyn HardwareBackend,
    room: &mut Room,
    cmd: &ManualClimateCommand,
) -> Result<()> {
    if let Some(mode) = &cmd.ac_mode {
        room.env.ac_mode = mode.clone();
        if let Some(sp) = cmd.ac_setpoint_c {
            room.env.ac_setpoint_c = Some(sp);
        }
        if let Some(ent) = room.hardware.ac_climate_entity.as_deref() {
            backend.set_climate(ent, mode, room.env.ac_setpoint_c).await?;
        }
    } else if let Some(sp) = cmd.ac_setpoint_c {
        room.env.ac_setpoint_c = Some(sp);
        if let Some(ent) = room.hardware.ac_climate_entity.as_deref() {
            let mode = if room.env.ac_mode.is_empty() {
                "cool"
            } else {
                &room.env.ac_mode
            };
            backend.set_climate(ent, mode, Some(sp)).await?;
        }
    }

    if let Some(on) = cmd.dehu_1_on {
        room.env.dehu_1_on = on;
        if let Some(ent) = room.hardware.dehumidifier_1_entity.as_deref() {
            backend
                .set_humidifier(ent, on, Some(room.climate.target_rh_pct))
                .await?;
        }
    }
    if let Some(on) = cmd.dehu_2_on {
        room.env.dehu_2_on = on;
        if let Some(ent) = room.hardware.dehumidifier_2_entity.as_deref() {
            backend
                .set_humidifier(ent, on, Some(room.climate.target_rh_pct))
                .await?;
        }
    }
    if let Some(on) = cmd.humidifier_on {
        room.env.humidifier_on = on;
        if let Some(ent) = room.hardware.humidifier_entity.as_deref() {
            backend
                .set_humidifier(ent, on, Some(room.climate.target_rh_pct))
                .await?;
        }
    }
    if let Some(on) = cmd.co2_injecting {
        // Hard safety: refuse manual CO2 injection above safety ceiling
        let safe_on = on && room.env.co2_ppm.unwrap_or(0.0) < room.climate.max_co2_safety_ppm;
        room.env.co2_injecting = safe_on;
        if let Some(ent) = room.hardware.co2_valve_entity.as_deref() {
            let _ = backend.set_switch_with_readback(ent, safe_on).await?;
        }
    }
    if let Some(pct) = cmd.exhaust_fan_pct {
        let clamped = pct.min(100);
        room.env.exhaust_fan_pct = clamped;
        if let Some(ent) = room.hardware.exhaust_fan_entity.as_deref() {
            backend.set_fan_percentage(ent, clamped).await?;
        }
    }
    if let Some(pct) = cmd.intake_fan_pct {
        let clamped = pct.min(100);
        room.env.intake_fan_pct = clamped;
        if let Some(ent) = room.hardware.intake_fan_entity.as_deref() {
            backend.set_fan_percentage(ent, clamped).await?;
        }
    }
    if let Some(pct) = cmd.circ_fan_pct {
        let clamped = pct.min(100);
        room.env.circ_fan_pct = clamped;
        if let Some(ent) = room.hardware.circ_fan_entity.as_deref() {
            backend.set_fan_percentage(ent, clamped).await?;
        }
    }
    if cmd.lights_on.is_some() || cmd.light_dimmer_pct.is_some() {
        let on = cmd.lights_on.unwrap_or(room.env.lights_on);
        let pct = cmd
            .light_dimmer_pct
            .unwrap_or(if on { room.env.light_dimmer_pct.max(20) } else { 0 })
            .min(100);
        room.env.lights_on = on;
        room.env.light_dimmer_pct = if on { pct } else { 0 };
        room.env.ppfd_umol = Some(if on {
            ((pct as f64 / 100.0) * room.climate.max_fixture_ppfd).round()
        } else {
            0.0
        });
        if let Some(ent) = room
            .hardware
            .light_dimmer_entity
            .as_deref()
            .or(room.hardware.lights_entity.as_deref())
        {
            backend.set_light_brightness_pct(ent, on, pct).await?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct HaClimateDiscoveryReport {
    pub scanned_count: usize,
    pub matched_count: usize,
    pub suggested: HardwareMapping,
    pub candidates: Vec<EntityState>,
}

/// Auto-discover Home Assistant environmental sensors & actuators matching a room hint.
pub async fn discover_ha_climate_entities(
    backend: &dyn HardwareBackend,
    current: &HardwareMapping,
    room_hint: &str,
) -> Result<HaClimateDiscoveryReport> {
    let all = backend.search_entities("", None, 500).await?;
    let hint = room_hint.trim().to_ascii_lowercase();
    let tokens: Vec<String> = hint
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 2)
        .map(String::from)
        .collect();

    let score_room = |e: &EntityState| -> usize {
        let hay = format!(
            "{} {}",
            e.entity_id.to_ascii_lowercase(),
            e.friendly_name.as_deref().unwrap_or("").to_ascii_lowercase()
        );
        tokens.iter().filter(|t| hay.contains(t.as_str())).count()
    };

    let pick = |domains: &[&str], keywords: &[&str], exclude: &[&str]| -> Option<String> {
        let mut matches: Vec<(&EntityState, usize)> = all
            .iter()
            .filter(|e| {
                let d = e.entity_id.split('.').next().unwrap_or("");
                if !domains.contains(&d) {
                    return false;
                }
                let hay = format!(
                    "{} {}",
                    e.entity_id.to_ascii_lowercase(),
                    e.friendly_name.as_deref().unwrap_or("").to_ascii_lowercase()
                );
                if exclude.iter().any(|ex| hay.contains(ex)) {
                    return false;
                }
                keywords.iter().any(|kw| hay.contains(kw))
            })
            .map(|e| (e, score_room(e)))
            .collect();
        matches.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.entity_id.cmp(&b.0.entity_id)));
        matches.first().map(|(e, _)| e.entity_id.clone())
    };

    let mut sug = current.clone();
    let mut matched = 0usize;
    let mut assign = |slot: &mut Option<String>, found: Option<String>| {
        if let Some(id) = found {
            *slot = Some(id);
            matched += 1;
        }
    };

    assign(&mut sug.air_temp_entity, pick(&["sensor"], &["air_temp", "room_temp", "temperature", "_temp"], &["leaf", "root", "water", "tank", "dew"]));
    assign(&mut sug.leaf_temp_entity, pick(&["sensor"], &["leaf_temp", "ir_temp", "canopy_temp"], &["vpd"]));
    assign(&mut sug.root_temp_entity, pick(&["sensor"], &["root_temp", "substrate_temp", "media_temp"], &[]));
    assign(&mut sug.humidity_entity, pick(&["sensor"], &["humidity", "_rh", "rh_"], &["dehu"]));
    assign(&mut sug.vpd_entity, pick(&["sensor"], &["vpd"], &["leaf"]));
    assign(&mut sug.leaf_vpd_entity, pick(&["sensor"], &["leaf_vpd", "lvpd"], &[]));
    assign(&mut sug.dew_point_entity, pick(&["sensor"], &["dew_point", "dewpoint"], &[]));
    assign(&mut sug.co2_entity, pick(&["sensor"], &["co2"], &[]));
    assign(&mut sug.ppfd_entity, pick(&["sensor"], &["ppfd", "par"], &[]));
    assign(&mut sug.dli_entity, pick(&["sensor"], &["dli"], &[]));
    assign(&mut sug.air_velocity_entity, pick(&["sensor"], &["velocity", "airflow", "wind"], &[]));

    assign(&mut sug.ac_climate_entity, pick(&["climate"], &["ac", "hvac", "split", "cool", "climate", "room"], &[]));
    assign(&mut sug.dehumidifier_1_entity, pick(&["humidifier", "switch"], &["dehu", "dehumid"], &["secondary", "dehu_2", "dehu2"]));
    assign(&mut sug.dehumidifier_2_entity, pick(&["humidifier", "switch"], &["dehu_2", "dehu2", "dehu_secondary", "secondary_dehu"], &[]));
    assign(&mut sug.humidifier_entity, pick(&["humidifier", "switch"], &["humidifier", "fogger", "mist"], &["dehu"]));
    assign(&mut sug.co2_valve_entity, pick(&["switch", "valve", "number"], &["co2"], &[]));
    assign(&mut sug.exhaust_fan_entity, pick(&["fan", "number", "switch"], &["exhaust", "extract", "vent_out"], &[]));
    assign(&mut sug.intake_fan_entity, pick(&["fan", "number", "switch"], &["intake", "supply_fan", "fresh_air"], &[]));
    assign(&mut sug.circ_fan_entity, pick(&["fan", "number", "switch"], &["circ", "canopy_fan", "oscillat", "wall_fan"], &[]));
    assign(&mut sug.light_dimmer_entity, pick(&["light", "number"], &["canopy", "grow_light", "dimmer", "led"], &[]));

    let candidates: Vec<EntityState> = all
        .into_iter()
        .filter(|e| {
            let d = e.entity_id.split('.').next().unwrap_or("");
            matches!(d, "climate" | "humidifier" | "fan" | "light" | "sensor" | "switch" | "valve" | "number")
        })
        .take(80)
        .collect();

    Ok(HaClimateDiscoveryReport {
        scanned_count: candidates.len(),
        matched_count: matched,
        suggested: sug,
        candidates,
    })
}
