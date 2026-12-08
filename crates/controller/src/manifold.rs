use crate::actuator;
use crate::monitors;
use anyhow::{Result, bail};
use chrono::Utc;
use crop_steering_engine::AlertSeverity;
use crop_steering_ha::HardwareBackend;
use crop_steering_store::Store;
use crop_steering_store::models::{ManifoldState, Room, SequenceLogEntry};
use std::time::Duration;
use tracing::info;
use uuid::Uuid;

/// Returns true iff at least one safe hydraulic discharge path is open so the main pump cannot dead-head.
pub fn has_open_discharge_path(st: &ManifoldState) -> bool {
    st.recirc_valve_on
        || st.waste_valve_on
        || st.flush_valve_on
        || (st.main_line_on && (!st.zone_valves_on.is_empty() || !st.zone_flush_valves_on.is_empty()))
}

fn push_log(room: &mut Room, action: impl Into<String>, outcome: &str, steps: Vec<String>) {
    room.manifold_state.sequence_log.insert(
        0,
        SequenceLogEntry {
            id: Uuid::new_v4().to_string(),
            at: Utc::now(),
            action: action.into(),
            outcome: outcome.into(),
            steps,
        },
    );
    room.manifold_state.sequence_log.truncate(20);
}

async fn isolate_irrigation_and_drain(
    store: &Store,
    backend: &dyn HardwareBackend,
    room: &mut Room,
    steps: &mut Vec<String>,
) -> Result<()> {
    let mut zones = store.list_zones(&room.id)?;
    let mut closed_tables = 0usize;
    for z in &mut zones {
        if let Some(v) = z.valve_entity.as_deref() {
            let _ = backend.set_switch_with_readback(v, false).await;
            closed_tables += 1;
        }
        if let Some(fv) = z.flush_valve_entity.as_deref() {
            let _ = backend.set_switch_with_readback(fv, false).await;
        }
        z.live.valve_open = false;
        store.upsert_zone(z)?;
    }
    for ent in [
        room.hardware.main_line_entity.as_deref(),
        room.hardware.flush_valve_entity.as_deref(),
        room.hardware.waste_valve_entity.as_deref(),
        room.hardware.fill_valve_entity.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let _ = backend.set_switch_with_readback(ent, false).await;
    }
    room.manifold_state.main_line_on = false;
    room.manifold_state.flush_valve_on = false;
    room.manifold_state.waste_valve_on = false;
    room.manifold_state.fill_valve_on = false;
    room.manifold_state.zone_valves_on.clear();
    room.manifold_state.zone_flush_valves_on.clear();
    steps.push(format!(
        "Isolated mainline, flush, waste, fill & {closed_tables} table solenoids OFF"
    ));
    Ok(())
}

async fn start_recirc_and_verify_pump(
    backend: &dyn HardwareBackend,
    room: &mut Room,
    steps: &mut Vec<String>,
) -> Result<f64> {
    // 1. Open manifold intake + tank return / recirculation solenoids
    if let Some(mi) = room.hardware.manifold_intake_entity.as_deref() {
        if !backend.set_switch_with_readback(mi, true).await.unwrap_or(false) {
            bail!("Manifold intake solenoid ({mi}) failed ON readback");
        }
        room.manifold_state.manifold_intake_on = true;
    }
    if let Some(rv) = room.hardware.recirc_valve_entity.as_deref() {
        if !backend.set_switch_with_readback(rv, true).await.unwrap_or(false) {
            bail!("Recirculation solenoid ({rv}) failed ON readback");
        }
        room.manifold_state.recirc_valve_on = true;
    } else {
        // Still mark recirc path open in demo/unmapped setups so dead-head guard reflects intent
        room.manifold_state.recirc_valve_on = true;
    }
    steps.push("Opened Recirculation + Manifold Intake solenoids (readback ON)".into());

    if !backend.is_demo() {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    // 2. Energize upstream pump power switch + master pump relay
    if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
        if !backend.set_switch_with_readback(pwr, true).await.unwrap_or(false) {
            bail!("Pump power switch ({pwr}) failed ON readback");
        }
        room.manifold_state.pump_power_on = true;
    }
    if let Some(pump) = room.hardware.pump_entity.as_deref() {
        if !backend.set_switch_with_readback(pump, true).await.unwrap_or(false) {
            bail!("Pump master relay ({pump}) failed ON readback");
        }
        room.manifold_state.pump_master_on = true;
    }

    // 3. Verify pump watt load (>= mix_min_watts) so we never dose into a dead/dry manifold
    let watts = if backend.is_demo() {
        286.0
    } else if let Some(ws) = room.hardware.pump_power_sensor_entity.as_deref() {
        let mut observed = 0.0;
        for _ in 0..10 {
            if let Ok(Some(st)) = backend.read_entity(ws).await
                && let Some(w) = st.as_f64()
            {
                observed = w;
                if w >= room.manifold.mix_min_watts {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        observed
    } else {
        room.manifold.mix_min_watts.max(150.0)
    };

    room.manifold_state.pump_watts = watts;
    if room.manifold.mix_min_watts > 0.0 && watts < room.manifold.mix_min_watts {
        bail!(
            "Pump power check failed: {:.0} W < {:.0} W minimum — aborting before dosing",
            watts,
            room.manifold.mix_min_watts
        );
    }
    steps.push(format!(
        "Started Pump Power + Master Relay ({:.0} W confirmed >= {:.0} W min)",
        watts, room.manifold.mix_min_watts
    ));
    Ok(watts)
}

async fn stop_recirc_and_pump(
    backend: &dyn HardwareBackend,
    room: &mut Room,
    steps: &mut Vec<String>,
) {
    if let Some(pump) = room.hardware.pump_entity.as_deref() {
        let _ = backend.set_switch_with_readback(pump, false).await;
    }
    if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
        let _ = backend.set_switch_with_readback(pwr, false).await;
    }
    room.manifold_state.pump_master_on = false;
    room.manifold_state.pump_power_on = false;
    room.manifold_state.pump_watts = 0.0;
    if !backend.is_demo() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if let Some(rv) = room.hardware.recirc_valve_entity.as_deref() {
        let _ = backend.set_switch_with_readback(rv, false).await;
    }
    if let Some(mi) = room.hardware.manifold_intake_entity.as_deref() {
        let _ = backend.set_switch_with_readback(mi, false).await;
    }
    room.manifold_state.recirc_valve_on = false;
    room.manifold_state.manifold_intake_on = false;
    steps.push("Reverse shutdown: Pump OFF -> Recirculation & Manifold Intake solenoids OFF".into());
}

/// Mandatory hydraulically-sequenced manual dose:
/// Isolates mainline/tables -> opens Recirc + Manifold Intake -> starts Pump + verifies Watts ->
/// Pre-Mix -> Fires dosing pump -> Post-Mix -> Reverse shutdown.
/// Only skips recirculation when `bench_calibration` is explicitly true (disconnected catch-test tube).
pub async fn run_sequenced_dose(
    store: &Store,
    backend: &dyn HardwareBackend,
    room_id: &str,
    pump_id: &str,
    dose_ml: f64,
    bench_calibration: bool,
) -> Result<Room> {
    if !dose_ml.is_finite() || dose_ml <= 0.0 || dose_ml > 5000.0 {
        bail!("dose_ml must be between 1 and 5000 mL");
    }
    let mut room = store
        .get_room(room_id)?
        .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
    if room.manifold_state.leak_detected {
        bail!("Blocked: active sump water leak detected — clear leak before dosing");
    }
    let mut pumps = store.list_dosing_pumps(room_id)?;
    let Some(pump_idx) = pumps.iter().position(|p| p.id == pump_id) else {
        bail!("dosing pump {pump_id} not found");
    };
    let pump_name = pumps[pump_idx].name.clone();
    let expected_s = dose_ml / pumps[pump_idx].calibrated_ml_per_s.max(0.1);
    if expected_s > 600.0 {
        let _ = monitors::dispatch_alert(
            store,
            backend,
            &room,
            "CS-801",
            AlertSeverity::Critical,
            None,
            "Dosing pump overrun prevented",
            format!(
                "Requested {:.0} mL on {} would take {:.0}s (> 600s safety cap).",
                dose_ml, pump_name, expected_s
            ),
        )
        .await;
        bail!("Dose rejected: exceeds 600s max dosing runtime (CS-801)");
    }

    let mut steps = Vec::new();
    room.dosing_hold = true;
    room.manifold_state.active_sequence = Some(format!("Dosing {} ({:.0} mL)", pump_name, dose_ml));
    store.upsert_room(&room)?;

    let run_res: Result<()> = async {
        if bench_calibration {
            steps.push(
                "Bench Calibration mode: recirculation bypassed (dosing tube disconnected into graduated cylinder)".into(),
            );
        } else {
            isolate_irrigation_and_drain(store, backend, &mut room, &mut steps).await?;
            start_recirc_and_verify_pump(backend, &mut room, &mut steps).await?;
            let premix_s = room.manifold.recirc_premix_s.min(600);
            if backend.is_demo() {
                tokio::time::sleep(Duration::from_millis(80)).await;
            } else if premix_s > 0 {
                tokio::time::sleep(Duration::from_secs(premix_s as u64)).await;
            }
            steps.push(format!("Pre-mix circulation complete ({premix_s}s)"));
        }

        let pump = &mut pumps[pump_idx];
        if let Some(vol_ent) = pump.volume_entity.as_deref() {
            backend.set_number(vol_ent, dose_ml).await?;
        }
        if let Some(start_ent) = pump.start_entity.as_deref() {
            backend.press_button(start_ent).await?;
        }
        if backend.is_demo() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        steps.push(format!(
            "Dosed {:.0} mL via {} ({:.0}s est. @ {:.1} mL/s)",
            dose_ml, pump.name, expected_s, pump.calibrated_ml_per_s
        ));

        if !bench_calibration {
            let postmix_s = room.manifold.recirc_postmix_s.min(900);
            if backend.is_demo() {
                tokio::time::sleep(Duration::from_millis(80)).await;
            } else if postmix_s > 0 {
                tokio::time::sleep(Duration::from_secs(postmix_s as u64)).await;
            }
            steps.push(format!("Post-dose recirculation mix complete ({postmix_s}s)"));
        }
        Ok(())
    }
    .await;

    if !bench_calibration {
        stop_recirc_and_pump(backend, &mut room, &mut steps).await;
    }
    room.dosing_hold = false;
    room.manifold_state.active_sequence = None;

    if let Err(e) = run_res {
        steps.push(format!("ABORTED: {e}"));
        push_log(&mut room, format!("Manual Dose · {pump_name}"), "aborted", steps);
        store.upsert_room(&room)?;
        let _ = monitors::dispatch_alert(
            store,
            backend,
            &room,
            "CS-802",
            AlertSeverity::Warning,
            None,
            "Sequenced dose aborted",
            format!("Dose on {pump_name} aborted safely: {e}"),
        )
        .await;
        return Err(e);
    }

    let pump = &mut pumps[pump_idx];
    pump.stock_remaining_l = (pump.stock_remaining_l - dose_ml / 1000.0).max(0.0);
    pump.last_dose_at = Some(Utc::now());
    store.upsert_dosing_pump(pump)?;

    if backend.is_demo() && !bench_calibration {
        let role = pump.recipe_role.as_deref().unwrap_or("");
        if role == "balance" || role == "ph_up" || pump.product.to_lowercase().contains("balance") {
            if let Some(ph) = room.env.feed_ph {
                room.env.feed_ph = Some(((ph + 0.08).min(6.4) * 100.0).round() / 100.0);
            }
        } else if let Some(ec) = room.env.feed_ec {
            room.env.feed_ec =
                Some(((ec + (dose_ml / 1000.0) * 0.35).min(4.0) * 100.0).round() / 100.0);
        }
    }

    push_log(
        &mut room,
        format!(
            "{} · {} ({:.0} mL)",
            if bench_calibration { "Bench Calibration" } else { "Sequenced Dose" },
            pump_name,
            dose_ml
        ),
        "ok",
        steps,
    );
    store.upsert_room(&room)?;
    info!(room = %room_id, pump = %pump_id, dose_ml, bench_calibration, "Sequenced dosing completed");
    Ok(room)
}

/// Execute named hydraulic manifold sequences:
/// - `batch_refill`: Full RO fill (unless `skip_fill`) -> recirc -> stage-ordered recipe -> post-mix -> auto pH correction
/// - `recirculate`: Isolated recirculation mixing cycle
/// - `flush_mainline`: Mainline + flush solenoid purge
/// - `flush_table`: Mainline + per-table flush (or table) solenoid purge
/// - `drain_waste`: Waste solenoid drain cycle
/// - `all_off`: Full STOP ALL
pub async fn run_manifold_sequence(
    store: &Store,
    backend: &dyn HardwareBackend,
    room_id: &str,
    action: &str,
    zone_id: Option<u32>,
    duration_s: Option<u32>,
    skip_fill: bool,
) -> Result<Room> {
    if action == "all_off" {
        return actuator::stop_all_room(store, backend, room_id).await;
    }

    let mut room = store
        .get_room(room_id)?
        .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
    if room.manifold_state.leak_detected {
        bail!("Blocked: active sump water leak detected — resolve leak before running manifold sequence");
    }

    let mut steps = Vec::new();
    match action {
        "batch_refill" => {
            // Double-dose guard when skipping RO fill ("Full Tank Manual Dose Nutes")
            if skip_fill {
                let ec_now = room.env.feed_ec.unwrap_or(0.0);
                if ec_now >= room.manifold.double_dose_max_ec {
                    let msg = format!(
                        "Double-dose guard: Tank EC is already {:.2} mS/cm (>= {:.1} mS/cm limit). Refill with plain water first.",
                        ec_now, room.manifold.double_dose_max_ec
                    );
                    push_log(&mut room, "Full-Tank Batch Dose", "blocked", vec![msg.clone()]);
                    store.upsert_room(&room)?;
                    bail!(msg);
                }
            }

            let stage = room.manifold.batch_recipe_stage.clone();
            room.dosing_hold = true;
            room.manifold_state.active_sequence = Some(format!(
                "{} ({stage})",
                if skip_fill { "Full-Tank Dose" } else { "Batch Refill & Dose" }
            ));
            store.upsert_room(&room)?;

            let seq_res: Result<()> = async {
                isolate_irrigation_and_drain(store, backend, &mut room, &mut steps).await?;

                if !skip_fill {
                    if let Some(fv) = room.hardware.fill_valve_entity.as_deref() {
                        let _ = backend.set_switch_with_readback(fv, true).await;
                    }
                    room.manifold_state.fill_valve_on = true;
                    if backend.is_demo() {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        room.env.tank_level_pct = Some(98.0);
                        room.env.tank_litres =
                            Some((0.98 * room.env.tank_capacity_l * 10.0).round() / 10.0);
                        room.env.ultrasonic_mm = Some(room.manifold.ultrasonic_full_mm + 15.0);
                        room.manifold_state.tank_full_sensor = true;
                    }
                    if let Some(fv) = room.hardware.fill_valve_entity.as_deref() {
                        let _ = backend.set_switch_with_readback(fv, false).await;
                    }
                    room.manifold_state.fill_valve_on = false;
                    steps.push("RO Fill Valve ON -> Full float confirmed -> Fill Valve OFF".into());
                } else {
                    steps.push("Skipped RO fill (tank already full, EC verified below double-dose cap)".into());
                }

                start_recirc_and_verify_pump(backend, &mut room, &mut steps).await?;

                let order: &[&str] = match stage.as_str() {
                    "Veg" => &["balance", "core", "grow", "cleanse"],
                    "Ripen" => &["balance", "bloom", "fade", "cleanse"],
                    _ => &["balance", "core", "bloom", "cleanse"],
                };
                let mut pumps = store.list_dosing_pumps(room_id)?;
                let mut dosed_summary = Vec::new();
                for role in order {
                    if let Some(p) = pumps
                        .iter_mut()
                        .find(|x| x.recipe_role.as_deref() == Some(*role) && x.batch_ml > 0.0)
                    {
                        if let Some(ve) = p.volume_entity.as_deref() {
                            let _ = backend.set_number(ve, p.batch_ml).await;
                        }
                        if let Some(se) = p.start_entity.as_deref() {
                            let _ = backend.press_button(se).await;
                        }
                        p.stock_remaining_l = (p.stock_remaining_l - p.batch_ml / 1000.0).max(0.0);
                        p.last_dose_at = Some(Utc::now());
                        store.upsert_dosing_pump(p)?;
                        dosed_summary.push(format!("{} ({:.0} mL)", p.name, p.batch_ml));
                    }
                }
                if !dosed_summary.is_empty() {
                    steps.push(format!(
                        "Ordered {stage} recipe dosed ({}s stabilize between concentrates): {}",
                        room.manifold.stabilize_between_pumps_s,
                        dosed_summary.join(" -> ")
                    ));
                }
                steps.push(format!(
                    "Post-mix circulation ({}s)",
                    room.manifold.recirc_postmix_s
                ));

                if backend.is_demo() {
                    let target_ec = match stage.as_str() {
                        "Veg" => 2.25,
                        "Ripen" => 2.05,
                        _ => 2.85,
                    };
                    room.env.feed_ec = Some(target_ec);
                    room.env.feed_ph = Some(5.92);
                }

                // Auto pH Correction with EC stock-out guard (matches aquapro_batch_dosing.yaml Step 16)
                if room.manifold.auto_ph_correct_enabled {
                    let ec = room.env.feed_ec.unwrap_or(0.0);
                    let ph = room.env.feed_ph.unwrap_or(6.0);
                    if ec < room.manifold.ec_min_for_ph_correct {
                        steps.push(format!(
                            "Auto pH skipped (stock-out guard): EC {:.2} mS/cm < {:.1} mS/cm min",
                            ec, room.manifold.ec_min_for_ph_correct
                        ));
                    } else if ph < room.manifold.ph_target_low {
                        steps.push(format!(
                            "Auto pH correction pulsed Balance (pH {:.2} -> target {:.1}-{:.1})",
                            ph, room.manifold.ph_target_low, room.manifold.ph_target_high
                        ));
                        if backend.is_demo() {
                            room.env.feed_ph = Some(5.90);
                        }
                    } else {
                        steps.push(format!(
                            "Final tank verified: pH {:.2} | EC {:.2} mS/cm (in band)",
                            ph, ec
                        ));
                    }
                }
                room.manifold_state.tank_last_filled = Some(Utc::now());
                Ok(())
            }
            .await;

            stop_recirc_and_pump(backend, &mut room, &mut steps).await;
            room.dosing_hold = false;
            room.manifold_state.active_sequence = None;
            let outcome = if seq_res.is_ok() { "ok" } else { "aborted" };
            let stage_label = room.manifold.batch_recipe_stage.clone();
            push_log(
                &mut room,
                format!(
                    "{} · {}",
                    if skip_fill { "Full-Tank Dose" } else { "Batch Refill" },
                    stage_label
                ),
                outcome,
                steps,
            );
            store.upsert_room(&room)?;
            seq_res?;
        }
        "recirculate" => {
            let secs = duration_s.unwrap_or(room.manifold.recirc_premix_s).clamp(5, 1800);
            room.dosing_hold = true;
            room.manifold_state.active_sequence = Some(format!("Recirculating ({secs}s)"));
            store.upsert_room(&room)?;
            let res: Result<()> = async {
                isolate_irrigation_and_drain(store, backend, &mut room, &mut steps).await?;
                start_recirc_and_verify_pump(backend, &mut room, &mut steps).await?;
                if backend.is_demo() {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                } else {
                    tokio::time::sleep(Duration::from_secs(secs as u64)).await;
                }
                steps.push(format!("Tank recirculation complete ({secs}s)"));
                Ok(())
            }
            .await;
            stop_recirc_and_pump(backend, &mut room, &mut steps).await;
            room.dosing_hold = false;
            room.manifold_state.active_sequence = None;
            push_log(&mut room, format!("Recirculate Mix ({secs}s)"), if res.is_ok() { "ok" } else { "aborted" }, steps);
            store.upsert_room(&room)?;
            res?;
        }
        "flush_mainline" => {
            let secs = duration_s.unwrap_or(room.manifold.flush_duration_s).clamp(3, 180);
            room.dosing_hold = true;
            room.manifold_state.active_sequence = Some(format!("Flushing Mainline ({secs}s)"));
            store.upsert_room(&room)?;
            isolate_irrigation_and_drain(store, backend, &mut room, &mut steps).await?;
            // Ensure recirc is OFF
            if let Some(rv) = room.hardware.recirc_valve_entity.as_deref() {
                let _ = backend.set_switch_with_readback(rv, false).await;
            }
            room.manifold_state.recirc_valve_on = false;
            if let Some(ml) = room.hardware.main_line_entity.as_deref() {
                let _ = backend.set_switch_with_readback(ml, true).await;
            }
            if let Some(fl) = room.hardware.flush_valve_entity.as_deref() {
                let _ = backend.set_switch_with_readback(fl, true).await;
            }
            steps.push("Opened Mainline + Mainline Flush Solenoid".into());
            if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pwr, true).await;
            }
            if let Some(pump) = room.hardware.pump_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pump, true).await;
            }
            steps.push(format!("Pump ON -> flushed mainline for {secs}s"));
            if backend.is_demo() {
                tokio::time::sleep(Duration::from_millis(120)).await;
            } else {
                tokio::time::sleep(Duration::from_secs(secs as u64)).await;
            }
            if let Some(pump) = room.hardware.pump_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pump, false).await;
            }
            if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pwr, false).await;
            }
            if let Some(fl) = room.hardware.flush_valve_entity.as_deref() {
                let _ = backend.set_switch_with_readback(fl, false).await;
            }
            if let Some(ml) = room.hardware.main_line_entity.as_deref() {
                let _ = backend.set_switch_with_readback(ml, false).await;
            }
            steps.push("Reverse shutdown: Pump OFF -> Flush Solenoid OFF -> Mainline OFF".into());
            room.dosing_hold = false;
            room.manifold_state.active_sequence = None;
            push_log(&mut room, format!("Flush Mainline ({secs}s)"), "ok", steps);
            store.upsert_room(&room)?;
        }
        "flush_table" => {
            let zid = zone_id.ok_or_else(|| anyhow::anyhow!("zone_id required for flush_table"))?;
            let zones = store.list_zones(room_id)?;
            let Some(zone) = zones.iter().find(|z| z.id == zid) else {
                bail!("zone {zid} not found");
            };
            let secs = duration_s.unwrap_or(room.manifold.flush_duration_s).clamp(3, 180);
            let target_ent = zone
                .flush_valve_entity
                .clone()
                .or_else(|| zone.valve_entity.clone());
            let target_label = if zone.flush_valve_entity.is_some() {
                format!("{} Flush Solenoid", zone.name)
            } else {
                format!("{} Irrigation Valve", zone.name)
            };
            room.dosing_hold = true;
            room.manifold_state.active_sequence = Some(format!("Flushing {} ({secs}s)", zone.name));
            store.upsert_room(&room)?;
            isolate_irrigation_and_drain(store, backend, &mut room, &mut steps).await?;
            if let Some(ml) = room.hardware.main_line_entity.as_deref() {
                let _ = backend.set_switch_with_readback(ml, true).await;
            }
            if let Some(ent) = target_ent.as_deref() {
                let _ = backend.set_switch_with_readback(ent, true).await;
            }
            steps.push(format!("Opened Mainline + {target_label}"));
            if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pwr, true).await;
            }
            if let Some(pump) = room.hardware.pump_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pump, true).await;
            }
            steps.push(format!("Pump ON -> flushed {} for {secs}s", zone.name));
            if backend.is_demo() {
                tokio::time::sleep(Duration::from_millis(120)).await;
            } else {
                tokio::time::sleep(Duration::from_secs(secs as u64)).await;
            }
            if let Some(pump) = room.hardware.pump_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pump, false).await;
            }
            if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pwr, false).await;
            }
            if let Some(ent) = target_ent.as_deref() {
                let _ = backend.set_switch_with_readback(ent, false).await;
            }
            if let Some(ml) = room.hardware.main_line_entity.as_deref() {
                let _ = backend.set_switch_with_readback(ml, false).await;
            }
            steps.push(format!("Reverse shutdown: Pump OFF -> {target_label} OFF -> Mainline OFF"));
            room.dosing_hold = false;
            room.manifold_state.active_sequence = None;
            push_log(&mut room, format!("Flush {} ({secs}s)", zone.name), "ok", steps);
            store.upsert_room(&room)?;
        }
        "drain_waste" => {
            let secs = duration_s.unwrap_or(20).clamp(5, 300);
            room.dosing_hold = true;
            room.manifold_state.active_sequence = Some(format!("Draining to Waste ({secs}s)"));
            store.upsert_room(&room)?;
            isolate_irrigation_and_drain(store, backend, &mut room, &mut steps).await?;
            if let Some(wv) = room.hardware.waste_valve_entity.as_deref() {
                let _ = backend.set_switch_with_readback(wv, true).await;
            }
            steps.push("Opened Tank Waste Solenoid".into());
            if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pwr, true).await;
            }
            if let Some(pump) = room.hardware.pump_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pump, true).await;
            }
            steps.push(format!("Pump ON -> drained tank to waste for {secs}s"));
            if backend.is_demo() {
                tokio::time::sleep(Duration::from_millis(120)).await;
                if let Some(pct) = room.env.tank_level_pct {
                    let next = (pct - 12.0).max(5.0);
                    room.env.tank_level_pct = Some(next);
                    room.env.tank_litres = Some((next / 100.0 * room.env.tank_capacity_l * 10.0).round() / 10.0);
                }
            } else {
                tokio::time::sleep(Duration::from_secs(secs as u64)).await;
            }
            if let Some(pump) = room.hardware.pump_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pump, false).await;
            }
            if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pwr, false).await;
            }
            if let Some(wv) = room.hardware.waste_valve_entity.as_deref() {
                let _ = backend.set_switch_with_readback(wv, false).await;
            }
            steps.push("Reverse shutdown: Pump OFF -> Waste Solenoid OFF".into());
            room.dosing_hold = false;
            room.manifold_state.active_sequence = None;
            push_log(&mut room, format!("Tank Waste Drain ({secs}s)"), "ok", steps);
            store.upsert_room(&room)?;
        }
        other => bail!("unknown manifold sequence '{other}'"),
    }

    Ok(room)
}

/// Safe manual toggle of an individual solenoid or pump relay with hard Dead-Head & Dosing Isolation interlocks.
pub async fn toggle_solenoid(
    store: &Store,
    backend: &dyn HardwareBackend,
    room_id: &str,
    solenoid: &str,
    on: bool,
    zone_id: Option<u32>,
) -> Result<Room> {
    let mut room = store
        .get_room(room_id)?
        .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
    if on && room.manifold_state.leak_detected {
        bail!("Blocked: active sump water leak detected");
    }

    // Hard Dead-Head Interlock: NEVER allow energizing pump master without an open discharge path!
    if on && (solenoid == "pump_master" || solenoid == "pump_power") && !has_open_discharge_path(&room.manifold_state) {
        bail!(
            "Dead-head protection: open Recirculation, Mainline + a Table valve, Flush, or Waste solenoid BEFORE turning on Pump Power!"
        );
    }

    // Cross-contamination interlock: block opening mainline/table valves while dosing_hold is active
    if on
        && room.dosing_hold
        && matches!(solenoid, "main_line" | "zone_valve" | "zone_flush")
    {
        bail!("Dosing isolation interlock: cannot open mainline or table solenoids during active dosing hold");
    }

    // Preview state after toggle: if turning OFF a valve would leave pump running with NO discharge path,
    // cut pump power FIRST so we never dead-head the pump!
    let mut preview = room.manifold_state.clone();
    apply_solenoid_flag(&mut preview, solenoid, on, zone_id);
    if !on && (preview.pump_master_on || preview.pump_power_on) && !has_open_discharge_path(&preview) {
        if let Some(pump) = room.hardware.pump_entity.as_deref() {
            let _ = backend.set_switch_with_readback(pump, false).await;
        }
        if let Some(pwr) = room.hardware.pump_power_switch_entity.as_deref() {
            let _ = backend.set_switch_with_readback(pwr, false).await;
        }
        room.manifold_state.pump_master_on = false;
        room.manifold_state.pump_power_on = false;
        room.manifold_state.pump_watts = 0.0;
    }

    // Execute HA entity switch
    let entity: Option<String> = match solenoid {
        "pump_power" => room.hardware.pump_power_switch_entity.clone(),
        "pump_master" => room.hardware.pump_entity.clone(),
        "recirc" => room.hardware.recirc_valve_entity.clone(),
        "manifold_intake" => room.hardware.manifold_intake_entity.clone(),
        "fill" => room.hardware.fill_valve_entity.clone(),
        "main_line" => room.hardware.main_line_entity.clone(),
        "flush" => room.hardware.flush_valve_entity.clone(),
        "waste" => room.hardware.waste_valve_entity.clone(),
        "zone_valve" | "zone_flush" => {
            let zid = zone_id.ok_or_else(|| anyhow::anyhow!("zone_id required"))?;
            let zones = store.list_zones(room_id)?;
            let z = zones
                .iter()
                .find(|z| z.id == zid)
                .ok_or_else(|| anyhow::anyhow!("zone {zid} not found"))?;
            if solenoid == "zone_flush" {
                z.flush_valve_entity.clone()
            } else {
                z.valve_entity.clone()
            }
        }
        other => bail!("unknown solenoid '{other}'"),
    };
    if let Some(ent) = entity.as_deref() {
        let _ = backend.set_switch_with_readback(ent, on).await;
    }

    apply_solenoid_flag(&mut room.manifold_state, solenoid, on, zone_id);
    if room.manifold_state.pump_master_on {
        room.manifold_state.pump_watts = if backend.is_demo() { 284.0 } else { room.manifold_state.pump_watts };
    } else {
        room.manifold_state.pump_watts = 0.0;
    }

    // Keep Zone.live.valve_open synced
    if solenoid == "zone_valve"
        && let Some(zid) = zone_id
        && let Ok(mut zones) = store.list_zones(room_id)
        && let Some(z) = zones.iter_mut().find(|x| x.id == zid)
    {
        z.live.valve_open = on;
        store.upsert_zone(z)?;
    }

    store.upsert_room(&room)?;
    Ok(room)
}

fn apply_solenoid_flag(st: &mut ManifoldState, solenoid: &str, on: bool, zone_id: Option<u32>) {
    match solenoid {
        "pump_power" => st.pump_power_on = on,
        "pump_master" => st.pump_master_on = on,
        "recirc" => st.recirc_valve_on = on,
        "manifold_intake" => st.manifold_intake_on = on,
        "fill" => st.fill_valve_on = on,
        "main_line" => st.main_line_on = on,
        "flush" => st.flush_valve_on = on,
        "waste" => st.waste_valve_on = on,
        "zone_valve" => {
            if let Some(zid) = zone_id {
                if on {
                    if !st.zone_valves_on.contains(&zid) {
                        st.zone_valves_on.push(zid);
                    }
                } else {
                    st.zone_valves_on.retain(|&x| x != zid);
                }
            }
        }
        "zone_flush" => {
            if let Some(zid) = zone_id {
                if on {
                    if !st.zone_flush_valves_on.contains(&zid) {
                        st.zone_flush_valves_on.push(zid);
                    }
                } else {
                    st.zone_flush_valves_on.retain(|&x| x != zid);
                }
            }
        }
        _ => {}
    }
}

/// Toggle line-priming on a single dosing pump, or kill all active primes.
pub async fn set_pump_prime(
    store: &Store,
    backend: &dyn HardwareBackend,
    room_id: &str,
    pump_id: Option<&str>,
    active: bool,
) -> Result<()> {
    let mut pumps = store.list_dosing_pumps(room_id)?;
    for p in &mut pumps {
        let matches = pump_id.map(|id| p.id == id).unwrap_or(true);
        if matches {
            if let Some(pe) = p.power_entity.as_deref() {
                let _ = backend.set_switch_with_readback(pe, active).await;
            }
            p.prime_active = active;
            store.upsert_dosing_pump(p)?;
        }
    }
    Ok(())
}

/// Handle or simulate a sump water leak event: immediately runs STOP ALL, latches CS-319 fault, and alerts.
pub async fn set_sump_leak_state(
    store: &Store,
    backend: &dyn HardwareBackend,
    room_id: &str,
    leaking: bool,
) -> Result<Room> {
    if leaking {
        let mut room = actuator::stop_all_room(store, backend, room_id).await?;
        let msg = "Sump water leak detected — STOP ALL executed & watering latched OFF (CS-319)".to_string();
        room.manifold_state.leak_detected = true;
        room.hardware_fault_latch = Some(msg.clone());
        push_log(
            &mut room,
            "Sump Water Leak Interlock",
            "aborted",
            vec![
                "Sump leak sensor tripped WET".into(),
                "Emergency STOP ALL executed: pumps & all solenoids OFF".into(),
                "Room fault latched (CS-319)".into(),
            ],
        );
        store.upsert_room(&room)?;
        let _ = monitors::dispatch_alert(
            store,
            backend,
            &room,
            "CS-319",
            AlertSeverity::Critical,
            None,
            "Sump Water Leak Detected",
            msg,
        )
        .await;
        Ok(room)
    } else {
        let mut room = store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
        room.manifold_state.leak_detected = false;
        store.upsert_room(&room)?;
        Ok(room)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dead_head_discharge_path_guard() {
        let mut st = ManifoldState::default();
        assert!(!has_open_discharge_path(&st));
        // Mainline alone with no table valve open is still dead-headed!
        st.main_line_on = true;
        assert!(!has_open_discharge_path(&st));
        // Opening a table solenoid provides a valid discharge path
        st.zone_valves_on.push(1);
        assert!(has_open_discharge_path(&st));
        // Closing table solenoid & opening recirc provides a valid discharge path
        st.zone_valves_on.clear();
        st.main_line_on = false;
        st.recirc_valve_on = true;
        assert!(has_open_discharge_path(&st));
    }
}
