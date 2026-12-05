use anyhow::{Result, bail};
use crop_steering_engine::{AlertSeverity, analyze_dryback};
use crop_steering_store::Store;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAdvisoryReport {
    pub source: String, // "anthropic" | "deterministic_advisor"
    pub room_id: String,
    pub summary: String,
    pub observations: Vec<String>,
    pub recommendations: Vec<String>,
    pub calls_used_today: u32,
    pub daily_budget: u32,
}

/// Strictly read-only AI Crop Steering Advisor.
/// - Never switches hardware, never starts shots, never arms plans.
/// - Uses Anthropic-compatible Messages API when `ai_enabled` + API key are set and within daily budget.
/// - Always falls back gracefully to deterministic rule-based agronomy insights when offline or disabled.
pub async fn advise_room(store: &Store, room_id: &str) -> Result<AiAdvisoryReport> {
    let room = store
        .get_room(room_id)?
        .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
    let zones = store.list_zones(room_id)?;
    let mut settings = store.get_settings()?;

    // Build concise telemetry context
    let mut zone_summaries = Vec::new();
    let mut deterministic_obs = Vec::new();
    let mut deterministic_recs = Vec::new();

    for z in &zones {
        let tele = store.list_telemetry(room_id, z.id, 24).unwrap_or_default();
        let pairs: Vec<(Option<f64>, Option<f64>, bool)> = tele
            .iter()
            .map(|t| (t.vwc, t.ec, t.lights_on))
            .collect();
        let stats = analyze_dryback(&pairs, 20.0);

        zone_summaries.push(serde_json::json!({
            "zone": z.id,
            "name": z.name,
            "phase": z.live.phase,
            "vwc": z.live.vwc,
            "ec": z.live.ec,
            "ec_target_p2": z.params.ec_target_p2,
            "p1_target": z.params.p1_target,
            "p2_threshold": z.params.p2_threshold,
            "daily_vol_l": z.live.daily_vol_l,
            "max_daily_l": z.params.max_daily_volume,
            "overnight_dryback_pct": stats.avg_overnight_dryback_pct,
            "daytime_rate_pph": stats.avg_daytime_dryback_rate_pph,
            "suggestion": z.live.last_suggestion
        }));

        if let Some(ec) = z.live.ec
            && ec > z.params.ec_target_p2 * 1.15
        {
            deterministic_obs.push(format!(
                "{}: pore EC {:.2} mS/cm is {:.0}% above P2 target ({:.1}).",
                z.name,
                ec,
                (ec / z.params.ec_target_p2 - 1.0) * 100.0,
                z.params.ec_target_p2
            ));
            deterministic_recs.push(format!(
                "{}: monitor runoff EC; consider lowering feed EC by 0.2 mS/cm or raising P2 shot size +0.5%.",
                z.name
            ));
        }
        if let Some(sug) = &z.live.last_suggestion
            && sug.changed
        {
            deterministic_recs.push(format!("{}: {}", z.name, sug.rationale));
        }
    }

    if deterministic_obs.is_empty() {
        deterministic_obs.push(format!(
            "All {} zones in {} are tracking cleanly inside configured VWC & EC bands.",
            zones.len(),
            room.name
        ));
    }
    if deterministic_recs.is_empty() {
        deterministic_recs.push(
            "No urgent adjustments needed. Continue current steering schedule and verify runoff weekly."
                .into(),
        );
    }

    // Optional live Anthropic call inside strict budget envelope
    if settings.ai_enabled
        && let Some(api_key) = store.get_ai_key()?
    {
        if settings.ai_calls_today >= settings.ai_daily_budget_calls {
            let _ = store.raise_alert(
                "CS-708",
                AlertSeverity::Warning,
                Some(room.id.clone()),
                None,
                "AI budget used",
                "Daily AI advisor call budget reached; using deterministic rules only.",
            );
        } else {
            match call_anthropic(&settings.ai_api_url, &settings.ai_model, &api_key, &room.name, &room.grow_stage, &zone_summaries).await {
                Ok(text) => {
                    settings.ai_calls_today += 1;
                    let _ = store.save_settings(&settings);
                    if settings.ai_calls_today * 10 >= settings.ai_daily_budget_calls * 8 {
                        let _ = store.raise_alert(
                            "CS-706",
                            AlertSeverity::Warning,
                            Some(room.id.clone()),
                            None,
                            "AI call budget almost used",
                            format!(
                                "Used {}/{} AI advisor calls today.",
                                settings.ai_calls_today, settings.ai_daily_budget_calls
                            ),
                        );
                    }
                    return Ok(AiAdvisoryReport {
                        source: "anthropic".into(),
                        room_id: room.id,
                        summary: text,
                        observations: deterministic_obs,
                        recommendations: deterministic_recs,
                        calls_used_today: settings.ai_calls_today,
                        daily_budget: settings.ai_daily_budget_calls,
                    });
                }
                Err(e) => {
                    let _ = store.raise_alert(
                        "CS-709",
                        AlertSeverity::Warning,
                        Some(room.id.clone()),
                        None,
                        "AI assistant not available",
                        format!("Falling back to deterministic advisor: {e}"),
                    );
                }
            }
        }
    }

    Ok(AiAdvisoryReport {
        source: "deterministic_advisor".into(),
        room_id: room.id,
        summary: format!(
            "{} ({} · Day {}/{}) — {} zones analyzed via deterministic steering advisor (no external AI key required).",
            room.name,
            room.grow_stage,
            room.grow_day,
            room.grow_total_days,
            zones.len()
        ),
        observations: deterministic_obs,
        recommendations: deterministic_recs,
        calls_used_today: settings.ai_calls_today,
        daily_budget: settings.ai_daily_budget_calls,
    })
}

async fn call_anthropic(
    url: &str,
    model: &str,
    api_key: &str,
    room_name: &str,
    stage: &str,
    zone_summaries: &[serde_json::Value],
) -> Result<String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let prompt = format!(
        "You are a concise, safety-first crop steering advisor (read-only). Analyze room '{room_name}' (stage: {stage}) from this JSON telemetry and give 3 crisp bullet points covering moisture band, pore EC, and dryback. Never tell the operator to bypass safety limits.\n\n{}",
        serde_json::to_string_pretty(zone_summaries)?
    );
    let resp = client
        .post(url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .json(&serde_json::json!({
            "model": model,
            "max_tokens": 350,
            "messages": [{ "role": "user", "content": prompt }]
        }))
        .send()
        .await?;
    if !resp.status().is_success() {
        bail!("AI API returned HTTP {}", resp.status());
    }
    let body: serde_json::Value = resp.json().await?;
    let text = body
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("No text returned from model.")
        .to_string();
    Ok(text)
}
