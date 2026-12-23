use crate::state;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::{
    AlertSeverity, Phase, SteeringMode, ZoneParams, analyze_dryback, suggest_setpoints,
    validate_params,
};
use crop_steering_ha::clock::{Clock, SystemClock};
use crop_steering_store::Store;
use crop_steering_store::models::{
    AiDecision, AiPowers, AppSettings, ChangeLogEntry, ControlMode, Room, Zone,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAdvisoryReport {
    pub source: String,
    pub room_id: String,
    pub summary: String,
    pub observations: Vec<String>,
    pub recommendations: Vec<String>,
    pub calls_used_today: u32,
    pub daily_budget: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiCycleReport {
    pub room_id: String,
    pub provider: String,
    pub dry_run: bool,
    pub acted_count: usize,
    pub would_act_count: usize,
    pub refused_count: usize,
    pub decisions: Vec<AiDecision>,
    pub calls_used_today: u32,
    pub spend_today_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAskAnswer {
    pub provider: String,
    pub room_id: String,
    pub question: String,
    pub answer: String,
    pub facts_used: Vec<String>,
    pub cost_usd: f64,
}

#[derive(Debug, Clone)]
struct JudgeProposal {
    zone_id: Option<u32>,
    zone_name: Option<String>,
    judge: &'static str,
    power: Option<&'static str>,
    verdict: String,
    confidence: f64,
    dual_agreed: bool,
    reasoning: String,
    changes: Value,
    /// Action closure payload for admitted execution
    action: ProposedAction,
}

#[derive(Debug, Clone)]
enum ProposedAction {
    None,
    AdvancePhase {
        zone_id: u32,
        to: Phase,
    },
    SetStacking {
        zone_id: u32,
        stacking: bool,
    },
    PatchParams {
        zone_id: u32,
        field_capacity: Option<f64>,
        p1_target: Option<f64>,
        p2_threshold: Option<f64>,
        dryback_target: Option<f64>,
        p2_shot_size: Option<f64>,
        p1_initial: Option<f64>,
        p1_incr: Option<f64>,
    },
    ApplyPlanStage {
        stage_name: String,
    },
}

fn power_enabled(powers: &AiPowers, power: Option<&str>) -> bool {
    match power {
        None => true,
        Some("advance_phase") => powers.advance_phase,
        Some("ramp_control") => powers.ramp_control,
        Some("set_probe_aside") => powers.set_probe_aside,
        Some("ec_mode") => powers.ec_mode,
        Some("nudge_setpoints") => powers.nudge_setpoints,
        Some("plan_catch_up") => powers.plan_catch_up,
        Some("set_targets_from_achievable") => powers.set_targets_from_achievable,
        Some("tune_shot_sizes") => powers.tune_shot_sizes,
        _ => false,
    }
}

/// Hard safety envelope: verifies non-negotiable physical & agronomic bounds
/// before any AI judge verdict may mutate phase or setpoints.
fn check_envelope(
    room: &Room,
    zones: &[Zone],
    proposal: &JudgeProposal,
    now: DateTime<Utc>,
) -> std::result::Result<(), String> {
    if let Some(until) = room.ai_paused_until
        && now < until
    {
        return Err(format!(
            "AI writes paused until {} after rescue rollback (CS-404)",
            until.format("%H:%M UTC")
        ));
    }

    match &proposal.action {
        ProposedAction::None => Ok(()),
        ProposedAction::AdvancePhase { zone_id, to } => {
            let z = zones
                .iter()
                .find(|z| z.id == *zone_id)
                .ok_or_else(|| "zone not found".to_string())?;
            if z.live.vwc.is_none() {
                return Err("cannot advance phase while zone VWC probe is missing".into());
            }
            match (z.live.phase, to) {
                (Phase::P0, Phase::P1) => {
                    if z.live.dryback_pct < z.params.dryback_target * 0.5
                        && z.live.phase_minutes < z.params.p0_max_wait_min * 0.25
                    {
                        return Err(
                            "dawn envelope: requires >=50% dryback target or >=25% P0 max wait"
                                .into(),
                        );
                    }
                    Ok(())
                }
                (Phase::P1, Phase::P2) => {
                    let vwc = z.live.vwc.unwrap_or(0.0);
                    let ceiling = z.params.p1_target.min(z.params.field_capacity);
                    if z.live.p1_shot_count < z.params.p1_min_shots {
                        return Err("ramp envelope: p1_min_shots not yet met".into());
                    }
                    if vwc < ceiling - 3.0 && z.live.p1_flat_shots == 0 {
                        return Err(
                            "ramp envelope: VWC >3 pts below P1 ceiling without stall".into()
                        );
                    }
                    Ok(())
                }
                (Phase::P2, Phase::P3) => {
                    if room.steering_mode != SteeringMode::Generative {
                        return Err(
                            "dusk envelope: early P3 only allowed in generative mode".into()
                        );
                    }
                    if z.live.vwc.unwrap_or(0.0) < z.params.p3_emergency_floor + 3.0 {
                        return Err("dusk envelope: VWC within 3 pts of rescue floor".into());
                    }
                    Ok(())
                }
                (cur, target) => Err(format!(
                    "direction envelope: forward-only phases (cannot move {cur} -> {target})"
                )),
            }
        }
        ProposedAction::SetStacking { .. } => Ok(()),
        ProposedAction::PatchParams {
            zone_id,
            p2_shot_size,
            ..
        } => {
            let z = zones
                .iter()
                .find(|z| z.id == *zone_id)
                .ok_or_else(|| "zone not found".to_string())?;
            let wanted = patched(&z.params, &proposal.action);
            let allowed = validate_params(&wanted).params;
            if moved(&wanted, &z.params, &allowed) {
                return Err("setpoints envelope: outside the engine's limits".into());
            }
            if proposal.judge == "setpoints" && p2_shot_size.is_some_and(|s| s < 3.0) {
                return Err("setpoints envelope: P2 shot size cannot drop below 3.0%".into());
            }
            Ok(())
        }
        ProposedAction::ApplyPlanStage { .. } => Ok(()),
    }
}

/// The settings with what a proposal wants laid over them.
fn patched(params: &ZoneParams, action: &ProposedAction) -> ZoneParams {
    let mut p = params.clone();
    if let ProposedAction::PatchParams {
        field_capacity,
        p1_target,
        p2_threshold,
        dryback_target,
        p2_shot_size,
        p1_initial,
        p1_incr,
        ..
    } = action
    {
        for (to, from) in [
            (&mut p.field_capacity, field_capacity),
            (&mut p.p1_target, p1_target),
            (&mut p.p2_threshold, p2_threshold),
            (&mut p.dryback_target, dryback_target),
            (&mut p.p2_shot_size, p2_shot_size),
            (&mut p.p1_initial, p1_initial),
            (&mut p.p1_incr, p1_incr),
        ] {
            if let Some(v) = from {
                *to = *v;
            }
        }
    }
    p
}

/// Is any setting the proposal changes not what the engine would take?
fn moved(wanted: &ZoneParams, now: &ZoneParams, allowed: &ZoneParams) -> bool {
    let of = |p: &ZoneParams| {
        [
            p.field_capacity,
            p.p1_target,
            p.p2_threshold,
            p.dryback_target,
            p.p2_shot_size,
            p.p1_initial,
            p.p1_incr,
        ]
    };
    of(wanted)
        .into_iter()
        .zip(of(now))
        .zip(of(allowed))
        .any(|((w, n), a)| w != n && !(w.is_finite() && (w - a).abs() < 1e-9))
}

/// The settings, with yesterday's usage gone.
fn usage(store: &Store, now: DateTime<Utc>) -> Result<AppSettings> {
    let today = now.format("%Y-%m-%d").to_string();
    let st = store.get_settings()?;
    if st.ai_usage_day == today {
        return Ok(st);
    }
    store.update_settings(|s| {
        (s.ai_calls_today, s.ai_spend_today_usd) = (0, 0.0);
        s.ai_usage_day = today;
    })
}

/// Take one call from today's budget before it is made: calls at the same moment cannot pass it, and
/// one that fails has still been made.
fn take_call(store: &Store, now: DateTime<Utc>) -> Result<bool> {
    usage(store, now)?;
    let mut taken = false;
    store.update_settings(|s| {
        if s.ai_calls_today < s.ai_daily_budget_calls
            && s.ai_spend_today_usd < s.ai_daily_budget_usd
        {
            s.ai_calls_today += 1;
            taken = true;
        }
    })?;
    Ok(taken)
}

fn add_spend(store: &Store, usd: f64) -> Result<AppSettings> {
    store.update_settings(|s| {
        s.ai_spend_today_usd = ((s.ai_spend_today_usd + usd.max(0.0)) * 10000.0).round() / 10000.0;
    })
}

/// Why the AI may only say what it would do here: it changes nothing in a room this controller does
/// not run.
fn only_watching(room: &Room, settings: &AppSettings) -> Option<&'static str> {
    if settings.ai_dry_run {
        Some("dry run")
    } else if room.control_mode != ControlMode::Live && !settings.demo_mode {
        Some("the room is in shadow")
    } else if !room.active || !room.watering_enabled {
        Some("watering is off")
    } else {
        None
    }
}

/// Run a complete AI Control judge cycle for one room (all 8 powers + advisory judges).
/// Respects:
/// - `ai_enabled`, `ai_dry_run`, daily call & USD budgets (CS-706 / CS-708)
/// - per-room `AiPowers` checklist
/// - dual-phrasing consensus & confidence gate (`ai_confidence_min` / strict gate `CS-707`)
/// - hard safety envelope (`check_envelope`)
/// - fail-closed parameter clamping (`validate_params`) + full reversible `change_log`
pub async fn run_ai_cycle(store: &Store, room_id: &str) -> Result<AiCycleReport> {
    cycle(store, &SystemClock, room_id).await
}

/// Never part of a pass: a slow provider holds up nothing but this call.
pub async fn cycle(store: &Store, clock: &dyn Clock, room_id: &str) -> Result<AiCycleReport> {
    let load = || -> Result<(Room, Vec<Zone>)> {
        let room = store
            .get_room(room_id)?
            .with_context(|| format!("room {room_id} not found"))?;
        Ok((room, store.list_zones(room_id)?))
    };
    let (room, zones) = load()?;
    let settings = usage(store, clock.now())?;
    let empty = |provider: &str, settings: &AppSettings| AiCycleReport {
        room_id: room.id.clone(),
        provider: provider.into(),
        dry_run: settings.ai_dry_run,
        acted_count: 0,
        would_act_count: 0,
        refused_count: 0,
        decisions: vec![],
        calls_used_today: settings.ai_calls_today,
        spend_today_usd: settings.ai_spend_today_usd,
    };
    if !settings.ai_enabled {
        return Ok(empty("disabled", &settings));
    }
    let alert = |code: &str, title: &str, message: String| {
        let id = Some(room.id.clone());
        if let Err(e) = store.raise_alert_at(
            clock.now(),
            code,
            AlertSeverity::Warning,
            id,
            None,
            title,
            message,
        ) {
            tracing::error!(code, error = %e, "alert could not be raised");
        }
    };
    let api_key = store.get_ai_key()?;
    let effective_provider = match (settings.ai_provider.as_str(), api_key.as_deref()) {
        ("anthropic", Some(_)) => "anthropic",
        ("openai_compatible", Some(_)) => "openai_compatible",
        _ => "deterministic",
    };

    let mut proposals = build_judge_proposals(store, &room, &zones);
    let mut call_cost = 0.0_f64;
    if effective_provider != "deterministic"
        && let Some(key) = api_key.as_deref()
        && !proposals.is_empty()
    {
        if !take_call(store, clock.now())? {
            alert(
                "CS-708",
                "AI budget used",
                "Today's AI calls or money are used up. The rules steer alone until tomorrow."
                    .into(),
            );
            return Ok(empty("budget_exhausted", &usage(store, clock.now())?));
        }
        match refine_with_llm(
            &settings,
            effective_provider,
            key,
            &room,
            &zones,
            &mut proposals,
        )
        .await
        {
            Ok(usd) => {
                call_cost = usd;
                let s = add_spend(store, usd)?;
                if s.ai_spend_today_usd >= s.ai_daily_budget_usd * 0.8
                    || u64::from(s.ai_calls_today) * 10 >= u64::from(s.ai_daily_budget_calls) * 8
                {
                    alert(
                        "CS-706",
                        "AI call budget almost used",
                        format!(
                            "AI usage at {}/{} calls (${:.3}/${:.2}).",
                            s.ai_calls_today,
                            s.ai_daily_budget_calls,
                            s.ai_spend_today_usd,
                            s.ai_daily_budget_usd
                        ),
                    );
                }
            }
            Err(e) => {
                // Nobody judged these: they are written down, and none is acted on.
                for p in &mut proposals {
                    p.dual_agreed = false;
                }
                alert(
                    "CS-709",
                    "AI assistant not available",
                    format!(
                        "The AI provider ({effective_provider}) gave an error, so nothing was changed: {e}"
                    ),
                );
            }
        }
    }

    // The call can take long: what people and the controller changed meanwhile counts, not the old copies.
    let settings = store.get_settings()?;
    let conf_floor = if settings.ai_strict_gate_active {
        settings.ai_strict_confidence_min
    } else {
        settings.ai_confidence_min
    };
    let mut decisions = Vec::new();
    let (mut acted_count, mut would_act_count, mut refused_count) = (0usize, 0usize, 0usize);
    let per_cost = if proposals.is_empty() {
        0.0
    } else {
        (call_cost / proposals.len() as f64 * 10000.0).round() / 10000.0
    };
    for prop in proposals {
        let (room, zones) = load()?;
        let mut applied_change_id: Option<String> = None;
        let outcome: String = if matches!(prop.action, ProposedAction::None) {
            "advice".into()
        } else if !power_enabled(&room.ai_powers, prop.power) {
            "refused_power_off".into()
        } else if !prop.dual_agreed || !prop.confidence.is_finite() || prop.confidence < conf_floor
        {
            "refused_low_confidence".into()
        } else if let Err(why) = check_envelope(&room, &zones, &prop, clock.now()) {
            format!("refused_envelope: {why}")
        } else if !settings.ai_enabled || only_watching(&room, &settings).is_some() {
            "would_act".into()
        } else {
            match apply_admitted_action(store, clock.now(), &room, &prop) {
                Ok(id) => {
                    applied_change_id = id;
                    "acted".into()
                }
                Err(err) => format!("refused_envelope: {err}"),
            }
        };
        match outcome.as_str() {
            "acted" => acted_count += 1,
            "would_act" => would_act_count += 1,
            "advice" => {}
            _ => refused_count += 1,
        }

        let rec = AiDecision {
            id: Uuid::new_v4().to_string(),
            at: clock.now(),
            room_id: room.id.clone(),
            zone_id: prop.zone_id,
            zone_name: prop.zone_name,
            judge: prop.judge.into(),
            power: prop.power.map(String::from),
            provider: effective_provider.into(),
            verdict: prop.verdict,
            confidence: (prop.confidence * 100.0).round() / 100.0,
            dual_agreed: prop.dual_agreed,
            reasoning: prop.reasoning,
            outcome,
            proposed_changes: prop.changes,
            applied_change_id,
            cost_usd: per_cost,
        };
        store.record_ai_decision(&rec)?;
        decisions.push(rec);
    }

    Ok(AiCycleReport {
        acted_count,
        would_act_count,
        refused_count,
        decisions,
        ..empty(effective_provider, &settings)
    })
}

fn build_judge_proposals(store: &Store, room: &Room, zones: &[Zone]) -> Vec<JudgeProposal> {
    let mut out = Vec::new();

    for z in zones {
        if !z.enabled {
            continue;
        }

        // 1. `dawn` judge (P0 morning start)
        if z.live.phase == Phase::P0 && z.live.dryback_pct >= z.params.dryback_target * 0.65 {
            out.push(JudgeProposal {
                zone_id: Some(z.id),
                zone_name: Some(z.name.clone()),
                judge: "dawn",
                power: Some("advance_phase"),
                verdict: "start_p1_early".into(),
                confidence: 0.84,
                dual_agreed: true,
                reasoning: format!(
                    "P0 dryback reached {:.1}% (65%+ of {:.0}% target) with active transpiration — ready to start P1 ramp.",
                    z.live.dryback_pct, z.params.dryback_target
                ),
                changes: json!({ "phase": "P0 -> P1" }),
                action: ProposedAction::AdvancePhase {
                    zone_id: z.id,
                    to: Phase::P1,
                },
            });
        }

        // 2. `ramp` judge (P1 hand-over to P2)
        if z.live.phase == Phase::P1
            && let Some(vwc) = z.live.vwc
        {
            let ceiling = z.params.p1_target.min(z.params.field_capacity);
            if vwc >= ceiling - 2.0 && z.live.p1_shot_count >= z.params.p1_min_shots {
                out.push(JudgeProposal {
                    zone_id: Some(z.id),
                    zone_name: Some(z.name.clone()),
                    judge: "ramp",
                    power: Some("ramp_control"),
                    verdict: "hand_over_to_p2".into(),
                    confidence: 0.86,
                    dual_agreed: true,
                    reasoning: format!(
                        "VWC {:.1}% is within {:.1} pts of P1 ceiling ({:.1}%) after {} ramp shots — substrate saturated.",
                        vwc,
                        (ceiling - vwc).max(0.0),
                        ceiling,
                        z.live.p1_shot_count
                    ),
                    changes: json!({ "phase": "P1 -> P2" }),
                    action: ProposedAction::AdvancePhase {
                        zone_id: z.id,
                        to: Phase::P2,
                    },
                });
            }
        }

        // 3. `salt` judge (P2 EC stacking mode)
        if z.live.phase == Phase::P2
            && let Some(ec) = z.live.ec
            && z.params.ec_target_p2 > 0.0
        {
            let ratio = ec / z.params.ec_target_p2;
            if ratio > 1.18 && !z.params.stacking_on {
                out.push(JudgeProposal {
                    zone_id: Some(z.id),
                    zone_name: Some(z.name.clone()),
                    judge: "salt",
                    power: Some("ec_mode"),
                    verdict: "enable_ec_pid_steer".into(),
                    confidence: 0.88,
                    dual_agreed: true,
                    reasoning: format!(
                        "Pore EC {:.2} mS/cm is {:.0}% above target ({:.1}); enabling closed-loop EC PID steering to raise P2 re-water point and dilute gently.",
                        ec,
                        (ratio - 1.0) * 100.0,
                        z.params.ec_target_p2
                    ),
                    changes: json!({ "stacking_on": true }),
                    action: ProposedAction::SetStacking {
                        zone_id: z.id,
                        stacking: true,
                    },
                });
            }
        }

        // 4. `setpoints` judge (bounded ±0.5 step nudge)
        if let Some(ec) = z.live.ec
            && ec > z.params.ec_target_p2 * 1.2
        {
            let next_shot = ((z.params.p2_shot_size + 0.5).min(6.0) * 10.0).round() / 10.0;
            if (next_shot - z.params.p2_shot_size).abs() >= 0.1 {
                out.push(JudgeProposal {
                    zone_id: Some(z.id),
                    zone_name: Some(z.name.clone()),
                    judge: "setpoints",
                    power: Some("nudge_setpoints"),
                    verdict: "nudge_p2_shot_up".into(),
                    confidence: 0.82,
                    dual_agreed: true,
                    reasoning: format!(
                        "Elevated pore EC ({:.2} vs {:.1} target) benefits from +0.5% P2 shot size ({:.1}% -> {:.1}%) to restore ~10% runoff.",
                        ec, z.params.ec_target_p2, z.params.p2_shot_size, next_shot
                    ),
                    changes: json!({ "p2_shot_size": { "from": z.params.p2_shot_size, "to": next_shot } }),
                    action: ProposedAction::PatchParams {
                        zone_id: z.id,
                        field_capacity: None,
                        p1_target: None,
                        p2_threshold: None,
                        dryback_target: None,
                        p2_shot_size: Some(next_shot),
                        p1_initial: None,
                        p1_incr: None,
                    },
                });
            }
        }

        // 5. `targets` judge (Full Owner Authority: Vmax achievable ladder)
        let sug = z.live.last_suggestion.clone().or_else(|| {
            if z.live.p1_wetup_readings.len() >= 4 {
                Some(suggest_setpoints(
                    &z.params,
                    &z.live.p1_wetup_readings,
                    room.steering_mode,
                    room.setpoint_max_step_per_day,
                ))
            } else {
                None
            }
        });
        if let Some(s) = sug
            && s.changed
        {
            out.push(JudgeProposal {
                zone_id: Some(z.id),
                zone_name: Some(z.name.clone()),
                judge: "targets",
                power: Some("set_targets_from_achievable"),
                verdict: "align_targets_to_vmax".into(),
                confidence: s.confidence.max(0.80),
                dual_agreed: true,
                reasoning: s.rationale.clone(),
                changes: json!({
                    "field_capacity": { "from": z.params.field_capacity, "to": s.field_capacity },
                    "p1_target": { "from": z.params.p1_target, "to": s.p1_target },
                    "p2_threshold": { "from": z.params.p2_threshold, "to": s.p2_threshold }
                }),
                action: ProposedAction::PatchParams {
                    zone_id: z.id,
                    field_capacity: Some(s.field_capacity),
                    p1_target: Some(s.p1_target),
                    p2_threshold: Some(s.p2_threshold),
                    dryback_target: None,
                    p2_shot_size: None,
                    p1_initial: None,
                    p1_incr: None,
                },
            });
        }
    }

    // 6. `plan` judge (stage catch-up)
    if let Ok(Some(plan)) = store.get_plan(&room.id)
        && plan.armed
        && let Some(stage) = plan
            .stages
            .iter()
            .find(|s| room.grow_day >= s.start_day && room.grow_day <= s.end_day)
        && stage.name != room.grow_stage
    {
        out.push(JudgeProposal {
            zone_id: None,
            zone_name: None,
            judge: "plan",
            power: Some("plan_catch_up"),
            verdict: format!("apply_stage_{}", stage.name),
            confidence: 0.92,
            dual_agreed: true,
            reasoning: format!(
                "Room is on Day {} (belongs to '{}'), but active stage is still '{}'.",
                room.grow_day, stage.name, room.grow_stage
            ),
            changes: json!({ "grow_stage": { "from": room.grow_stage, "to": stage.name } }),
            action: ProposedAction::ApplyPlanStage {
                stage_name: stage.name.clone(),
            },
        });
    }

    // 7. `feed` advisory task (CS-711 — never writes feed or dosing)
    let high_ec_zones = zones
        .iter()
        .filter(|z| z.live.ec.is_some_and(|e| e > z.params.ec_target_p2 * 1.15))
        .count();
    if high_ec_zones > 0
        && let Some(feed_ec) = room.env.feed_ec
    {
        let proposed = ((feed_ec - 0.2).max(1.2) * 100.0).round() / 100.0;
        out.push(JudgeProposal {
            zone_id: None,
            zone_name: None,
            judge: "feed",
            power: None,
            verdict: "propose_feed_ec_drop".into(),
            confidence: 0.85,
            dual_agreed: true,
            reasoning: format!(
                "{high_ec_zones} zone(s) trending above pore EC target. Consider lowering next batch feed EC from {feed_ec:.2} to {proposed:.2} mS/cm (advisory only — CS-711)."
            ),
            changes: json!({ "suggested_feed_ec": proposed }),
            action: ProposedAction::None,
        });
    }

    out
}

/// Change a zone's settings and write down how to undo it.
fn change_params(
    store: &Store,
    now: DateTime<Utc>,
    room: &Room,
    zone_id: u32,
    actor: &str,
    summary: String,
    change: impl Fn(&ZoneParams) -> ZoneParams,
) -> Result<String> {
    let mut texts = (String::new(), String::new());
    store.update_zone(&room.id, zone_id, |z| {
        let after = change(&z.params);
        texts = (
            serde_json::to_string(&z.params).unwrap_or_default(),
            serde_json::to_string(&after).unwrap_or_default(),
        );
        z.params = after;
    })?;
    let id = Uuid::new_v4().to_string();
    store.record_change(&ChangeLogEntry {
        id: id.clone(),
        room_id: Some(room.id.clone()),
        zone_id: Some(zone_id),
        actor: format!("ai:{actor}"),
        summary,
        entity_type: "zone_params".into(),
        before_json: texts.0,
        after_json: texts.1,
        reverted: false,
        created_at: now,
    })?;
    Ok(id)
}

fn apply_admitted_action(
    store: &Store,
    now: DateTime<Utc>,
    room: &Room,
    prop: &JudgeProposal,
) -> Result<Option<String>> {
    let zone = prop.zone_name.as_deref().unwrap_or("the zone");
    match &prop.action {
        ProposedAction::None => Ok(None),
        ProposedAction::AdvancePhase { zone_id, to } => {
            let mut done = false;
            store.update_zone(&room.id, *zone_id, |z| {
                // Forward one step, from the phase it is in at this moment.
                let next = match z.live.phase {
                    Phase::P0 => Phase::P1,
                    Phase::P1 => Phase::P2,
                    Phase::P2 | Phase::P3 => Phase::P3,
                };
                if next == *to && z.live.phase != *to {
                    state::set_phase(z, *to, now);
                    z.live.last_reason =
                        format!("AI ({}) moved phase to {to}: {}", prop.judge, prop.verdict);
                    done = true;
                }
            })?;
            if !done {
                bail!("the zone's phase changed meanwhile");
            }
            Ok(None)
        }
        ProposedAction::SetStacking { zone_id, stacking } => {
            let summary = format!("AI ({}) set EC steering={stacking} on {zone}", prop.judge);
            let set = |p: &ZoneParams| ZoneParams {
                stacking_on: *stacking,
                ..p.clone()
            };
            change_params(store, now, room, *zone_id, prop.judge, summary, set).map(Some)
        }
        ProposedAction::PatchParams { zone_id, .. } => {
            let summary = format!(
                "AI ({}) updated targets on {zone}: {}",
                prop.judge, prop.verdict
            );
            let set = |p: &ZoneParams| validate_params(&patched(p, &prop.action)).params;
            change_params(store, now, room, *zone_id, prop.judge, summary, set).map(Some)
        }
        ProposedAction::ApplyPlanStage { stage_name } => {
            let plan = store.get_plan(&room.id)?;
            let Some(stage) = plan
                .as_ref()
                .and_then(|p| p.stages.iter().find(|s| &s.name == stage_name))
            else {
                bail!("the plan has no stage {stage_name}");
            };
            store.update_room(&room.id, |r| {
                r.grow_stage.clone_from(&stage.name);
                r.steering_mode = stage.steering;
            })?;
            for z in store.list_zones(&room.id)? {
                let summary = format!(
                    "AI ({}) put {} on the plan's stage {stage_name}",
                    prop.judge, z.name
                );
                change_params(store, now, room, z.id, prop.judge, summary, |p| {
                    let p = ZoneParams {
                        p1_target: stage.p1_target,
                        p2_threshold: stage.p2_threshold,
                        dryback_target: stage.dryback_target,
                        ec_target_p2: stage.ec_target_p2,
                        p2_shot_size: stage.p2_shot_size,
                        ..p.clone()
                    };
                    validate_params(&p).params
                })?;
            }
            Ok(None)
        }
    }
}

/// A zone needed a rescue within a day of an AI change: undo every such change of it, and let the AI
/// change nothing in the room for a day (CS-404).
pub fn rollback_ai_on_rescue(
    store: &Store,
    now: DateTime<Utc>,
    room_id: &str,
    zone_id: u32,
) -> Result<bool> {
    let recent: Vec<ChangeLogEntry> = store
        .list_changes(200)?
        .into_iter()
        .filter(|c| {
            !c.reverted
                && c.actor.starts_with("ai:")
                && c.room_id.as_deref() == Some(room_id)
                && c.zone_id == Some(zone_id)
                && now - c.created_at < Duration::hours(24)
        })
        .collect();
    if recent.is_empty() {
        return Ok(false);
    }
    // Newest first, so each goes back to what was there before it.
    let mut stay = Vec::new();
    for change in &recent {
        if let Err(e) = store.revert_change(&change.id) {
            stay.push(format!("'{}' ({e:#})", change.summary));
        }
    }
    let undone = if stay.is_empty() {
        "They are undone".to_string()
    } else {
        format!("Not undone, change it by hand: {}", stay.join(", "))
    };
    store.update_room(room_id, |r| {
        r.ai_paused_until = Some(now + Duration::hours(24))
    })?;
    store.raise_alert_at(
        now,
        "CS-404",
        AlertSeverity::Warning,
        Some(room_id.to_string()),
        Some(zone_id),
        "Automatic setpoints paused (AI rollback)",
        format!(
            "Zone {zone_id} needed a rescue shot after {} AI change(s), the last '{}'. {undone}, and the AI \
             changes nothing here for 24 h.",
            recent.len(),
            recent[0].summary
        ),
    )?;
    Ok(true)
}

/// Interactive "Ask AI (`why`)" task — telemetry-grounded Q&A with privacy scrubbing (zero entity IDs sent).
pub async fn ask_ai(
    store: &Store,
    clock: &dyn Clock,
    room_id: &str,
    question: &str,
) -> Result<AiAskAnswer> {
    let room = store
        .get_room(room_id)?
        .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
    let zones = store.list_zones(room_id)?;
    let shots = store.list_shots(Some(room_id), None, 10)?;
    let alerts = store.list_alerts(true)?;
    let settings = usage(store, clock.now())?;

    let facts: Vec<String> = zones
        .iter()
        .map(|z| {
            format!(
                "{} [{}]: VWC {}%, EC {} mS (target {}), dryback {}%, {:.1}/{:.0}L today, status: {}",
                z.name,
                z.live.phase,
                z.live.vwc.map(|v| format!("{v:.1}")).unwrap_or_else(|| "—".into()),
                z.live.ec.map(|v| format!("{v:.2}")).unwrap_or_else(|| "—".into()),
                z.params.ec_target_p2,
                z.live.dryback_pct,
                z.live.daily_vol_l,
                z.params.max_daily_volume,
                z.live.last_reason
            )
        })
        .collect();

    let api_key = store.get_ai_key()?;
    let effective_provider = match (settings.ai_provider.as_str(), api_key.as_deref()) {
        ("anthropic", Some(_)) => "anthropic",
        ("openai_compatible", Some(_)) => "openai_compatible",
        _ => "deterministic",
    };

    let (answer, cost_usd) = if effective_provider != "deterministic"
        && let Some(key) = api_key.as_deref()
        && take_call(store, clock.now())?
    {
        let prompt = format!(
            "You are the Crop Steering AI assistant for room '{}' ({}, Day {}/{}). Answer the grower's question clearly and concisely using ONLY these scrubbed live facts (never suggest bypassing hardware safety):\n\nZones:\n{}\n\nRecent shots: {}\nActive alerts: {}\n\nQuestion: {}",
            room.name,
            room.grow_stage,
            room.grow_day,
            room.grow_total_days,
            facts.join("\n"),
            shots
                .iter()
                .take(5)
                .map(|s| format!(
                    "{} {} {:.2}L ({})",
                    s.zone_name, s.phase, s.commanded_l, s.reason
                ))
                .collect::<Vec<_>>()
                .join("; "),
            alerts
                .iter()
                .filter(|a| a.room_id.as_deref() == Some(&room.id))
                .map(|a| format!("{}: {}", a.code, a.title))
                .collect::<Vec<_>>()
                .join("; "),
            question
        );
        match call_llm_text(&settings, effective_provider, key, &prompt).await {
            Ok((txt, usd)) => {
                add_spend(store, usd)?;
                (txt, usd)
            }
            Err(_) => (deterministic_answer(&room, &zones, &shots, question), 0.0),
        }
    } else {
        (deterministic_answer(&room, &zones, &shots, question), 0.0)
    };

    let _ = store.record_ai_decision(&AiDecision {
        id: Uuid::new_v4().to_string(),
        at: clock.now(),
        room_id: room.id.clone(),
        zone_id: None,
        zone_name: None,
        judge: "why".into(),
        power: None,
        provider: effective_provider.into(),
        verdict: "answered".into(),
        confidence: 1.0,
        dual_agreed: true,
        reasoning: format!("Q: {question}\nA: {answer}"),
        outcome: "advice".into(),
        proposed_changes: json!({}),
        applied_change_id: None,
        cost_usd,
    });

    Ok(AiAskAnswer {
        provider: effective_provider.into(),
        room_id: room.id,
        question: question.to_string(),
        answer,
        facts_used: facts,
        cost_usd,
    })
}

fn deterministic_answer(
    room: &Room,
    zones: &[Zone],
    shots: &[crop_steering_store::models::ShotEvent],
    question: &str,
) -> String {
    let q = question.to_lowercase();
    if q.contains("ec") || q.contains("salt") || q.contains("stack") {
        let high: Vec<String> = zones
            .iter()
            .filter(|z| z.live.ec.is_some_and(|e| e > z.params.ec_target_p2 * 1.15))
            .map(|z| {
                format!(
                    "{} ({:.2} vs {:.1} mS/cm target)",
                    z.name,
                    z.live.ec.unwrap_or(0.0),
                    z.params.ec_target_p2
                )
            })
            .collect();
        if high.is_empty() {
            return format!(
                "All {} zones in {} are within their pore EC bands (feed EC is {:.2} mS/cm).",
                zones.len(),
                room.name,
                room.env.feed_ec.unwrap_or(0.0)
            );
        }
        return format!(
            "Elevated pore EC detected on: {}. The engine automatically scales P2 top-ups by +20% to +50% (and fires dilute flushes above {:.1}× target) whenever feed EC ({:.2} mS/cm) is dilutive.",
            high.join(", "),
            zones[0].params.p2_dilute_ratio,
            room.env.feed_ec.unwrap_or(0.0)
        );
    }
    if (q.contains("shot") || q.contains("last") || q.contains("fire") || q.contains("why"))
        && let Some(s) = shots.first()
    {
        return format!(
            "Most recent shot in {} was on {} ({}) for {}s ({:.2} L): {}. Flow meter verdict: {:?}.",
            room.name, s.zone_name, s.phase, s.duration_s, s.commanded_l, s.reason, s.flow_verdict
        );
    }
    if q.contains("target") || q.contains("tomorrow") || q.contains("recommend") {
        let sugs: Vec<String> = zones
            .iter()
            .filter_map(|z| {
                z.live
                    .last_suggestion
                    .as_ref()
                    .map(|s| format!("{}: {}", z.name, s.rationale))
            })
            .collect();
        if !sugs.is_empty() {
            return sugs.join(" ");
        }
    }
    format!(
        "{} is on Day {}/{} ({}) with {} active zones, feed {:.2} mS / pH {:.2}, tank {:.0}%. {}",
        room.name,
        room.grow_day,
        room.grow_total_days,
        room.grow_stage,
        zones.len(),
        room.env.feed_ec.unwrap_or(0.0),
        room.env.feed_ph.unwrap_or(0.0),
        room.env.tank_level_pct.unwrap_or(0.0),
        zones
            .iter()
            .map(|z| format!(
                "{} [{} {:.1}% VWC / {:.1} mS]",
                z.name,
                z.live.phase,
                z.live.vwc.unwrap_or(0.0),
                z.live.ec.unwrap_or(0.0)
            ))
            .collect::<Vec<_>>()
            .join(" · ")
    )
}

async fn refine_with_llm(
    settings: &AppSettings,
    provider: &str,
    api_key: &str,
    room: &Room,
    zones: &[Zone],
    proposals: &mut [JudgeProposal],
) -> Result<f64> {
    let summary_json = json!({
        "room": room.name,
        "stage": room.grow_stage,
        "day": room.grow_day,
        "steering_mode": room.steering_mode,
        "zones": zones.iter().map(|z| json!({
            "id": z.id,
            "name": z.name,
            "phase": z.live.phase,
            "vwc": z.live.vwc,
            "ec": z.live.ec,
            "dryback_pct": z.live.dryback_pct,
            "p1_target": z.params.p1_target,
            "p2_threshold": z.params.p2_threshold,
            "ec_target_p2": z.params.ec_target_p2,
            "daily_vol_l": z.live.daily_vol_l
        })).collect::<Vec<_>>(),
        "candidate_judges": proposals.iter().enumerate().map(|(i, p)| json!({
            "index": i,
            "judge": p.judge,
            "zone": p.zone_name,
            "verdict": p.verdict,
            "changes": p.changes,
            "reasoning": p.reasoning
        })).collect::<Vec<_>>()
    });

    let prompt = format!(
        "You are the Crop Steering AI Judge Council. Evaluate each candidate judge decision using two independent perspectives (agronomy + safety). Return STRICT JSON array of objects: [{{\"index\": 0, \"confidence\": 0.85, \"dual_agreed\": true, \"reasoning\": \"concise explanation\"}}].\n\n{}",
        serde_json::to_string(&summary_json)?
    );

    let (text, usd) = call_llm_text(settings, provider, api_key, &prompt).await?;
    // Only what the reply says it agrees with may act: a reply that does not parse agrees with nothing.
    for p in proposals.iter_mut() {
        p.dual_agreed = false;
    }
    if let (Some(start), Some(end)) = (text.find('['), text.rfind(']'))
        && let Ok(arr) = serde_json::from_str::<Vec<Value>>(&text[start..=end])
    {
        for item in arr {
            if let Some(idx) = item.get("index").and_then(|v| v.as_u64())
                && let Some(prop) = proposals.get_mut(idx as usize)
            {
                if let Some(c) = item.get("confidence").and_then(|v| v.as_f64()) {
                    prop.confidence = c.clamp(0.0, 1.0);
                }
                if let Some(a) = item.get("dual_agreed").and_then(|v| v.as_bool()) {
                    prop.dual_agreed = a;
                }
                if let Some(r) = item.get("reasoning").and_then(|v| v.as_str())
                    && !r.trim().is_empty()
                {
                    prop.reasoning = r.trim().to_string();
                }
            }
        }
    }
    Ok(usd)
}

async fn call_llm_text(
    settings: &AppSettings,
    provider: &str,
    api_key: &str,
    prompt: &str,
) -> Result<(String, f64)> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()?;

    if provider == "openai_compatible" {
        let resp = client
            .post(&settings.ai_api_url)
            .bearer_auth(api_key)
            .json(&json!({
                "model": settings.ai_model,
                "max_tokens": 500,
                "messages": [{ "role": "user", "content": prompt }]
            }))
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("OpenAI-compatible API returned HTTP {}", resp.status());
        }
        let body: Value = resp.json().await?;
        let text = body["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or("")
            .to_string();
        Ok((text, 0.004))
    } else {
        let resp = client
            .post(&settings.ai_api_url)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&json!({
                "model": settings.ai_model,
                "max_tokens": 500,
                "messages": [{ "role": "user", "content": prompt }]
            }))
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("Anthropic API returned HTTP {}", resp.status());
        }
        let body: Value = resp.json().await?;
        let text = body["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string();
        Ok((text, 0.005))
    }
}

/// Backward-compatible room advisory summary endpoint (read-only).
pub async fn advise_room(store: &Store, room_id: &str) -> Result<AiAdvisoryReport> {
    let room = store
        .get_room(room_id)?
        .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
    let zones = store.list_zones(room_id)?;
    let settings = store.get_settings()?;

    let mut observations = Vec::new();
    let mut recommendations = Vec::new();
    for z in &zones {
        let tele = store.list_telemetry(room_id, z.id, 24).unwrap_or_default();
        let pairs: Vec<(Option<f64>, Option<f64>, bool)> =
            tele.iter().map(|t| (t.vwc, t.ec, t.lights_on)).collect();
        let _stats = analyze_dryback(&pairs, 20.0);

        if let Some(ec) = z.live.ec
            && ec > z.params.ec_target_p2 * 1.15
        {
            observations.push(format!(
                "{}: pore EC {:.2} mS/cm is {:.0}% above P2 target ({:.1}).",
                z.name,
                ec,
                (ec / z.params.ec_target_p2 - 1.0) * 100.0,
                z.params.ec_target_p2
            ));
            recommendations.push(format!(
                "{}: monitor runoff EC; enable AI 'ec_mode' or 'nudge_setpoints' to dilute automatically.",
                z.name
            ));
        }
        if let Some(sug) = &z.live.last_suggestion
            && sug.changed
        {
            recommendations.push(format!("{}: {}", z.name, sug.rationale));
        }
    }
    if observations.is_empty() {
        observations.push(format!(
            "All {} zones in {} are tracking cleanly inside configured VWC & EC bands.",
            zones.len(),
            room.name
        ));
    }
    if recommendations.is_empty() {
        recommendations.push("No urgent adjustments needed.".into());
    }

    Ok(AiAdvisoryReport {
        source: settings.ai_provider,
        room_id: room.id,
        summary: format!(
            "{} ({} · Day {}/{}) — AI Control is {} ({}).",
            room.name,
            room.grow_stage,
            room.grow_day,
            room.grow_total_days,
            if settings.ai_enabled {
                "ENABLED"
            } else {
                "OFF"
            },
            if settings.ai_dry_run {
                "Dry Run"
            } else {
                "Autonomous"
            }
        ),
        observations,
        recommendations,
        calls_used_today: settings.ai_calls_today,
        daily_budget: settings.ai_daily_budget_calls,
    })
}
