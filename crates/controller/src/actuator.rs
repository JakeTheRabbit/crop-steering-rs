use anyhow::{Result, bail};
use crop_steering_engine::{AlertSeverity, FlowVerdict, reconcile_flow};
use crop_steering_ha::HardwareBackend;
use crop_steering_store::Store;
use crop_steering_store::models::{Room, ShotEvent, Zone};
use std::time::Duration;
use tracing::{error, info, warn};

/// Execute a staged, readback-verified shot:
/// 1. Pump ON (prime) -> 2. Main line ON (lead) -> 3. Zone valve ON
/// 4. Hold for duration (fast-forwarded in demo mode)
/// 5. Reverse close: Zone valve OFF -> Main line OFF -> Pump OFF
/// Any readback failure latches the room's hardware fault flag (CS-301) and closes all switches.
#[allow(clippy::too_many_arguments)]
pub async fn execute_shot(
    store: &Store,
    backend: &dyn HardwareBackend,
    room: &mut Room,
    zone: &mut Zone,
    kind: &str,
    reason: &str,
    size_pct: f64,
    duration_s: u64,
    commanded_l: f64,
    is_test: bool,
) -> Result<ShotEvent> {
    let Some(valve_entity) = zone.valve_entity.clone() else {
        bail!("No valve entity mapped for zone {}", zone.id);
    };

    let mut opened_pump = false;
    let mut opened_main = false;
    let mut opened_valve = false;

    // 1. Pump ON
    if let Some(pump) = room.hardware.pump_entity.as_deref() {
        match backend.set_switch_with_readback(pump, true).await {
            Ok(true) => {
                opened_pump = true;
                if !backend.is_demo() && room.pump_prime_s > 0.0 {
                    tokio::time::sleep(Duration::from_secs_f64(room.pump_prime_s)).await;
                }
            }
            _ => {
                latch_fault(store, room, "CS-302", format!("Pump {pump} failed ON readback"))?;
                bail!("Pump readback failed");
            }
        }
    }

    // 2. Main line ON
    if let Some(main_line) = room.hardware.main_line_entity.as_deref() {
        match backend.set_switch_with_readback(main_line, true).await {
            Ok(true) => {
                opened_main = true;
                if !backend.is_demo() && room.main_line_lead_s > 0.0 {
                    tokio::time::sleep(Duration::from_secs_f64(room.main_line_lead_s)).await;
                }
            }
            _ => {
                safe_close(backend, room, &valve_entity, opened_valve, opened_main, opened_pump).await;
                latch_fault(store, room, "CS-303", format!("Main line {main_line} failed ON readback"))?;
                bail!("Main line readback failed");
            }
        }
    }

    // 3. Zone valve ON
    match backend.set_switch_with_readback(&valve_entity, true).await {
        Ok(true) => {
            opened_valve = true;
            zone.live.valve_open = true;
            let _ = store.upsert_zone(zone);
        }
        _ => {
            safe_close(backend, room, &valve_entity, opened_valve, opened_main, opened_pump).await;
            latch_fault(store, room, "CS-304", format!("Valve {valve_entity} failed ON readback"))?;
            bail!("Valve readback failed");
        }
    }

    // 4. Wait for shot duration (cap to 250ms in demo mode so UI feels snappy)
    if backend.is_demo() {
        tokio::time::sleep(Duration::from_millis(180)).await;
    } else {
        let mut remaining = duration_s;
        while remaining > 0 {
            let step = remaining.min(2);
            tokio::time::sleep(Duration::from_secs(step)).await;
            remaining -= step;
            // Check mid-shot stop conditions
            if let Ok(Some(fresh_room)) = store.get_room(&room.id)
                && !is_test
                && !fresh_room.watering_enabled
            {
                warn!(room = %room.id, zone = zone.id, "Shot aborted mid-run: kill switch turned off");
                break;
            }
        }
    }

    // 5. Reverse close with readback
    let close_ok = safe_close(backend, room, &valve_entity, opened_valve, opened_main, opened_pump).await;
    zone.live.valve_open = false;
    if !close_ok {
        latch_fault(
            store,
            room,
            "CS-301",
            format!("Hardware failed OFF readback closing zone {}", zone.id),
        )?;
    }

    // Update simulated/observed telemetry & flow reconciliation
    let vwc_before = zone.live.vwc;
    let (metered_l, flow_verdict) = if backend.is_demo() {
        let met = commanded_l * 0.99;
        let rec = reconcile_flow(commanded_l, Some(met));
        if let Some(cur) = zone.live.vwc {
            let gain = (size_pct * 0.85).min(6.5);
            let next_vwc = (cur + gain).min(zone.params.field_capacity + 1.0);
            zone.live.vwc = Some((next_vwc * 10.0).round() / 10.0);
            if next_vwc > zone.live.peak_vwc {
                zone.live.peak_vwc = (next_vwc * 10.0).round() / 10.0;
            }
        }
        if let (Some(ec), Some(feed_ec)) = (zone.live.ec, room.env.feed_ec) {
            let diluted = ec - (ec - feed_ec) * (size_pct / 100.0) * 1.4;
            let rounded = (diluted * 100.0).round() / 100.0;
            zone.live.ec = Some(rounded);
            zone.live.ec_settled = Some(rounded);
        }
        if let Some(tl) = room.env.tank_litres {
            let next_tl = (tl - commanded_l).max(0.0);
            room.env.tank_litres = Some((next_tl * 10.0).round() / 10.0);
            room.env.tank_level_pct =
                Some(((next_tl / room.env.tank_capacity_l) * 100.0 * 10.0).round() / 10.0);
        }
        (Some(met), rec.verdict)
    } else {
        (None, FlowVerdict::Unmetered)
    };

    zone.live.daily_vol_l = ((zone.live.daily_vol_l + commanded_l) * 100.0).round() / 100.0;
    zone.live.shot_count_today += 1;
    zone.live.minutes_since_shot = 0.0;
    zone.live.last_shot_at = Some(chrono::Utc::now());

    let mut ev = Store::new_shot_event(
        &room.id,
        zone,
        kind,
        if is_test { "test" } else { "completed" },
        reason,
        size_pct,
        duration_s,
        commanded_l,
        metered_l,
        flow_verdict,
    );
    ev.vwc_before = vwc_before;
    ev.vwc_after = zone.live.vwc;

    store.record_shot(&ev)?;
    store.upsert_zone(zone)?;
    store.upsert_room(room)?;

    info!(
        room = %room.id,
        zone = zone.id,
        kind,
        duration_s,
        commanded_l,
        "Shot completed"
    );

    Ok(ev)
}

async fn safe_close(
    backend: &dyn HardwareBackend,
    room: &Room,
    valve_entity: &str,
    opened_valve: bool,
    opened_main: bool,
    opened_pump: bool,
) -> bool {
    let mut all_ok = true;
    if opened_valve
        && !matches!(backend.set_switch_with_readback(valve_entity, false).await, Ok(true))
    {
        error!(entity = valve_entity, "Failed OFF readback on zone valve");
        all_ok = false;
    }
    if opened_main
        && let Some(main_line) = room.hardware.main_line_entity.as_deref()
        && !matches!(backend.set_switch_with_readback(main_line, false).await, Ok(true))
    {
        error!(entity = main_line, "Failed OFF readback on main line");
        all_ok = false;
    }
    if opened_pump
        && let Some(pump) = room.hardware.pump_entity.as_deref()
        && !matches!(backend.set_switch_with_readback(pump, false).await, Ok(true))
    {
        error!(entity = pump, "Failed OFF readback on pump");
        all_ok = false;
    }
    all_ok
}

fn latch_fault(store: &Store, room: &mut Room, code: &str, msg: String) -> Result<()> {
    room.hardware_fault_latch = Some(msg.clone());
    room.watering_enabled = false;
    store.upsert_room(room)?;
    store.raise_alert(
        code,
        AlertSeverity::Critical,
        Some(room.id.clone()),
        None,
        "Hardware fault latch triggered",
        msg,
    )?;
    Ok(())
}

/// Immediately switch off every zone valve, main line, and pump in a room and disable watering.
pub async fn stop_all_room(
    store: &Store,
    backend: &dyn HardwareBackend,
    room_id: &str,
) -> Result<Room> {
    let mut room = store
        .get_room(room_id)?
        .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
    room.watering_enabled = false;
    room.dosing_hold = false;

    let mut zones = store.list_zones(room_id)?;
    for z in &mut zones {
        if let Some(v) = z.valve_entity.as_deref() {
            let _ = backend.set_switch_with_readback(v, false).await;
        }
        z.live.valve_open = false;
        store.upsert_zone(z)?;
    }
    if let Some(main_line) = room.hardware.main_line_entity.as_deref() {
        let _ = backend.set_switch_with_readback(main_line, false).await;
    }
    if let Some(pump) = room.hardware.pump_entity.as_deref() {
        let _ = backend.set_switch_with_readback(pump, false).await;
    }
    store.upsert_room(&room)?;
    info!(room = %room_id, "STOP ALL executed: valves, mainline, and pump switched OFF");
    Ok(room)
}
