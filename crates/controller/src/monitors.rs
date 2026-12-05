use anyhow::Result;
use chrono::{Duration, Utc};
use crop_steering_engine::{AlertSeverity, cross_zone_outliers, is_probe_flat, pick_sibling};
use crop_steering_ha::HardwareBackend;
use crop_steering_store::Store;
use crop_steering_store::models::{AlertRule, Room, Zone};
use tracing::warn;

/// Run live plumbing, probe, and cross-zone safety monitors on a room every pass.
pub async fn run_room_monitors(
    store: &Store,
    backend: &dyn HardwareBackend,
    room: &Room,
    zones: &mut [Zone],
) -> Result<()> {
    // 1. Pump running with every zone valve shut (CS-317)
    if !backend.is_demo()
        && let Some(pump_ent) = room.hardware.pump_entity.as_deref()
        && let Ok(Some(pump_st)) = backend.read_entity(pump_ent).await
        && pump_st.is_on() == Some(true)
    {
        let mut any_valve_on = false;
        for z in zones.iter() {
            if let Some(v) = z.valve_entity.as_deref()
                && let Ok(Some(vst)) = backend.read_entity(v).await
                && vst.is_on() == Some(true)
            {
                any_valve_on = true;
                break;
            }
        }
        if !any_valve_on {
            dispatch_alert(
                store,
                backend,
                room,
                "CS-317",
                AlertSeverity::Warning,
                None,
                "Pump runs with every valve shut",
                format!("Pump {pump_ent} reads ON while all zone valves are closed."),
            )
            .await?;
        }
    }

    // 2. Drain backup detection (CS-310): VWC rises > 2.5 pts without a shot in the last 30 min
    for z in zones.iter_mut() {
        if let Some(vwc) = z.live.vwc {
            z.live.vwc_recent_window.push(vwc);
            if z.live.vwc_recent_window.len() > 20 {
                z.live.vwc_recent_window.remove(0);
            }
            if z.live.minutes_since_shot > 30.0 && z.live.vwc_recent_window.len() >= 5 {
                let oldest = z.live.vwc_recent_window[z.live.vwc_recent_window.len() - 5];
                if vwc - oldest >= 2.5 {
                    if !z.live.backed_up {
                        z.live.backed_up = true;
                        dispatch_alert(
                            store,
                            backend,
                            room,
                            "CS-310",
                            AlertSeverity::Critical,
                            Some(z.id),
                            "Table drain blocked",
                            format!(
                                "{} moisture rose +{:.1}% with no watering in {:.0} min — table may be backed up.",
                                z.name,
                                vwc - oldest,
                                z.live.minutes_since_shot
                            ),
                        )
                        .await?;
                    }
                } else if z.live.backed_up && vwc <= oldest {
                    z.live.backed_up = false;
                }
            }
        }

        // 3. Flat probe check (CS-101) across rolling samples
        for probe in &mut z.probes {
            if probe.kind == "vwc" && is_probe_flat(&probe.recent_values, 20, 0.01) {
                probe.healthy = false;
                probe.note = Some("Flat reading (>20 samples) CS-101".into());
                dispatch_alert(
                    store,
                    backend,
                    room,
                    "CS-101",
                    AlertSeverity::Warning,
                    Some(z.id),
                    "Flat moisture reading",
                    format!("Probe {} on {} has not changed across 20 passes.", probe.entity_id, z.name),
                )
                .await?;
            }
        }
    }

    // 4. Blind-probe sibling fallback resolution
    let healthy_siblings: Vec<(u32, f64)> = zones
        .iter()
        .filter(|z| z.live.vwc.is_some())
        .map(|z| (z.id, z.params.p1_target))
        .collect();
    for z in zones.iter_mut() {
        if z.live.vwc.is_none() {
            let sib = pick_sibling(z.params.p1_target, &healthy_siblings);
            z.live.blind_fallback_zone = sib;
            dispatch_alert(
                store,
                backend,
                room,
                "CS-102",
                AlertSeverity::Warning,
                Some(z.id),
                "Probe with no reading",
                match sib {
                    Some(s) => format!("{} VWC unavailable — following healthy sibling Zone {s}.", z.name),
                    None => format!("{} VWC unavailable — no healthy sibling; using 90m blind safety fallback.", z.name),
                },
            )
            .await?;
        } else {
            z.live.blind_fallback_zone = None;
        }
    }

    // 5. Cross-zone under-drinking check (CS-501)
    let vols: Vec<(u32, f64)> = zones
        .iter()
        .filter(|z| z.enabled)
        .map(|z| (z.id, z.live.daily_vol_l))
        .collect();
    for warn_item in cross_zone_outliers(&vols) {
        let _ = store.raise_alert(
            "CS-501",
            AlertSeverity::Info,
            Some(room.id.clone()),
            Some(warn_item.zone_id),
            "Low water compared to room",
            warn_item.reason,
        );
    }

    // 6. Custom user alert rules
    evaluate_alert_rules(store, backend, room, zones).await?;

    Ok(())
}

/// Evaluate user-defined alert rules with cooldown enforcement and push/webhook routing.
pub async fn evaluate_alert_rules(
    store: &Store,
    backend: &dyn HardwareBackend,
    room: &Room,
    zones: &[Zone],
) -> Result<()> {
    let mut rules = store.list_alert_rules()?;
    let now = Utc::now();

    for rule in &mut rules {
        if !rule.enabled {
            continue;
        }
        if let Some(rid) = rule.room_id.as_deref()
            && rid != room.id
        {
            continue;
        }
        if let Some(last) = rule.last_fired_at
            && now - last < Duration::minutes(rule.cooldown_min.max(1) as i64)
        {
            continue;
        }

        if let Some((zone_id, msg)) = check_rule(rule, room, zones) {
            rule.last_fired_at = Some(now);
            store.upsert_alert_rule(rule)?;
            let _ = store.raise_alert(
                "RULE",
                rule.severity,
                Some(room.id.clone()),
                zone_id,
                rule.name.clone(),
                msg.clone(),
            );
            let _ = backend
                .notify(rule.notify_target.as_deref(), &rule.name, &msg)
                .await;
            send_webhook(store, &rule.name, &msg).await;
        }
    }
    Ok(())
}

fn check_rule(rule: &AlertRule, room: &Room, zones: &[Zone]) -> Option<(Option<u32>, String)> {
    match rule.metric.as_str() {
        "tank_low" => {
            let pct = room.env.tank_level_pct?;
            if pct <= rule.threshold {
                Some((
                    None,
                    format!(
                        "{} tank level is {:.1}% (<= {:.1}% threshold)",
                        room.name, pct, rule.threshold
                    ),
                ))
            } else {
                None
            }
        }
        "ph_high" => {
            let ph = room.env.feed_ph?;
            if ph >= rule.threshold {
                Some((
                    None,
                    format!("{} feed pH {:.2} >= {:.2}", room.name, ph, rule.threshold),
                ))
            } else {
                None
            }
        }
        "ph_low" => {
            let ph = room.env.feed_ph?;
            if ph <= rule.threshold {
                Some((
                    None,
                    format!("{} feed pH {:.2} <= {:.2}", room.name, ph, rule.threshold),
                ))
            } else {
                None
            }
        }
        "vwc_low" => {
            for z in zones {
                if let Some(v) = z.live.vwc
                    && v <= rule.threshold
                {
                    return Some((
                        Some(z.id),
                        format!(
                            "{} ({}) VWC {:.1}% <= {:.1}%",
                            z.name, room.name, v, rule.threshold
                        ),
                    ));
                }
            }
            None
        }
        "ec_high" => {
            for z in zones {
                if let Some(e) = z.live.ec
                    && e >= rule.threshold
                {
                    return Some((
                        Some(z.id),
                        format!(
                            "{} ({}) pore EC {:.2} mS/cm >= {:.2}",
                            z.name, room.name, e, rule.threshold
                        ),
                    ));
                }
            }
            None
        }
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn dispatch_alert(
    store: &Store,
    backend: &dyn HardwareBackend,
    room: &Room,
    code: &str,
    severity: AlertSeverity,
    zone_id: Option<u32>,
    title: impl Into<String>,
    message: impl Into<String>,
) -> Result<()> {
    let title_s = title.into();
    let msg_s = message.into();
    let (_rec, is_new) = store.raise_alert(
        code,
        severity,
        Some(room.id.clone()),
        zone_id,
        title_s.clone(),
        msg_s.clone(),
    )?;
    if is_new {
        let full_title = format!("[{code}] {title_s}");
        if room.notify_targets.is_empty() {
            let _ = backend.notify(None, &full_title, &msg_s).await;
        } else {
            for tgt in &room.notify_targets {
                let _ = backend.notify(Some(tgt), &full_title, &msg_s).await;
            }
        }
        send_webhook(store, &full_title, &msg_s).await;
    }
    Ok(())
}

async fn send_webhook(store: &Store, title: &str, message: &str) {
    let url = match store.get_settings() {
        Ok(s) if !s.webhook_url.trim().is_empty() => s.webhook_url,
        _ => return,
    };
    let client = reqwest::Client::new();
    let payload = serde_json::json!({
        "title": title,
        "message": message,
        "text": format!("**{title}**\n{message}")
    });
    if let Err(e) = client.post(&url).json(&payload).send().await {
        warn!(error = %e, "Webhook alert dispatch failed");
    }
}
