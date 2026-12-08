use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use crop_steering_controller::{Controller, ai, climate, safety};
use crop_steering_engine::{
    SteeringMode, SubstrateProfile, TimerProgram, TwinSampleInput, ZoneHealthRadar, ZoneParams,
    analyze_dryback, analyze_zone_radar, compute_pump_calibration, compute_two_point_calibration,
    error_code_catalog, evaluate_catch_test, project_intents, simulate_what_if,
    system_safety_status, validate_params, validate_program,
};
use crop_steering_ha::HardwareBackend;
use crop_steering_ha::client::HomeAssistantClient;
use crop_steering_ha::recipes_seed::{build_stage_hourly_profile, ensure_default_recipes_seeded};
use crop_steering_ha::simulator::seed_demo_data;
use crop_steering_store::models::{
    AiPowers, AlertRule, AppSettings, ChangeLogEntry, ClimateControlConfig, GrowPlan,
    GrowPlanStage, GrowRun, HardwareMapping, IrrigationMode, ManifoldConfig, ManifoldState, Room,
    RoomBundle, RoomEnvironment, RoomType, SpotCheckRecord, StrainRecipe, Zone, ZoneLiveState,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

const WATCHDOG_BLUEPRINT_YAML: &str = include_str!("../../../ha-blueprint/crop_steering_watchdog.yaml");

#[derive(Clone)]
pub struct AppState {
    pub controller: Controller,
}

type ApiResult<T> = Result<Json<T>, (StatusCode, Json<Value>)>;

fn err_resp(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": msg.into() })))
}

fn internal(e: anyhow::Error) -> (StatusCode, Json<Value>) {
    err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/overview", get(overview))
        .route("/api/rooms", post(create_room))
        .route("/api/rooms/{room_id}", get(get_room_bundle).patch(patch_room))
        .route("/api/rooms/{room_id}/zones", post(add_zone))
        .route("/api/rooms/{room_id}/stop", post(stop_room))
        .route("/api/rooms/{room_id}/clear-fault", post(clear_fault))
        .route("/api/rooms/{room_id}/analytics", get(room_analytics))
        .route("/api/rooms/{room_id}/radar", get(room_radar))
        .route("/api/rooms/{room_id}/climate", patch(patch_room_climate))
        .route(
            "/api/rooms/{room_id}/climate/command",
            post(send_climate_command),
        )
        .route(
            "/api/rooms/{room_id}/ha/discover-climate",
            post(discover_room_climate),
        )
        .route("/api/rooms/{room_id}/spot-checks", get(list_spot_checks))
        .route("/api/rooms/{room_id}/ai-advise", post(ai_advise))
        .route("/api/rooms/{room_id}/ai/run", post(ai_run_cycle))
        .route("/api/rooms/{room_id}/ai/powers", patch(patch_ai_powers))
        .route("/api/rooms/{room_id}/ai/ask", post(ai_ask))
        .route("/api/rooms/{room_id}/ai/resume", post(ai_resume))
        .route("/api/ai/decisions", get(list_ai_decisions))
        .route("/api/rooms/{room_id}/calibrate/feed", post(calibrate_feed))
        .route("/api/rooms/{room_id}/zones/{zone_id}", get(get_zone_detail))
        .route(
            "/api/rooms/{room_id}/zones/{zone_id}/simulate",
            post(simulate_zone),
        )
        .route(
            "/api/rooms/{room_id}/zones/{zone_id}/spot-checks",
            post(record_spot_check),
        )
        .route(
            "/api/rooms/{room_id}/zones/{zone_id}/catch-test",
            post(run_catch_test),
        )
        .route(
            "/api/rooms/{room_id}/zones/{zone_id}/params",
            patch(patch_zone_params),
        )
        .route(
            "/api/rooms/{room_id}/zones/{zone_id}/controls",
            patch(patch_zone_controls),
        )
        .route(
            "/api/rooms/{room_id}/zones/{zone_id}/test-shot",
            post(run_test_shot),
        )
        .route("/api/rooms/{room_id}/timers", post(upsert_timer))
        .route("/api/rooms/{room_id}/timers/{timer_id}", delete(delete_timer))
        .route("/api/rooms/{room_id}/timers/projected", get(projected_timers))
        .route("/api/rooms/{room_id}/plan", put(upsert_plan))
        .route("/api/rooms/{room_id}/plan/apply-stage", post(apply_plan_stage))
        .route("/api/rooms/{room_id}/dosing/{pump_id}/dose", post(run_dose))
        .route(
            "/api/rooms/{room_id}/dosing/{pump_id}/calibrate",
            post(calibrate_pump),
        )
        .route("/api/rooms/{room_id}/dosing/prime", post(set_pump_prime))
        .route(
            "/api/rooms/{room_id}/manifold/sequence",
            post(run_manifold_sequence),
        )
        .route(
            "/api/rooms/{room_id}/manifold/solenoid",
            post(toggle_solenoid),
        )
        .route("/api/rooms/{room_id}/manifold/leak", post(set_sump_leak))
        .route("/api/shots", get(list_shots))
        .route("/api/runs", get(list_runs).post(save_run))
        .route("/api/runs/{run_id}/golden", post(set_golden_run))
        .route("/api/recipes", get(list_recipes).post(save_recipe))
        .route(
            "/api/recipes/{recipe_id}",
            put(update_recipe).delete(delete_recipe),
        )
        .route("/api/recipes/{recipe_id}/apply", post(apply_recipe_to_room))
        .route("/api/alerts", get(list_alerts))
        .route("/api/alerts/{alert_id}/dismiss", post(dismiss_alert))
        .route("/api/alert-rules", get(list_alert_rules).post(upsert_alert_rule))
        .route("/api/alert-rules/{rule_id}", delete(delete_alert_rule))
        .route("/api/error-codes", get(list_error_codes))
        .route("/api/changes", get(list_changes))
        .route("/api/changes/{change_id}/revert", post(revert_change))
        .route("/api/settings", get(get_settings).put(save_settings))
        .route("/api/ha/entities", get(search_ha_entities))
        .route("/api/ha/test", post(test_ha_connection))
        .route("/api/ha/blueprint", get(get_watchdog_blueprint))
        .route("/api/demo/step", post(demo_step))
        .route("/api/demo/toggle-lights/{room_id}", post(demo_toggle_lights))
        .route("/api/demo/reset", post(demo_reset))
        .route("/api/ws", get(ws_handler))
        .with_state(state)
}

async fn health(State(st): State<AppState>) -> ApiResult<Value> {
    let ha_ok = st.controller.backend.health_check().await.unwrap_or(false);
    Ok(Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "demo_mode": st.controller.backend.is_demo(),
        "backend_connected": ha_ok,
        "now": Utc::now().to_rfc3339()
    })))
}

async fn overview(State(st): State<AppState>) -> ApiResult<Value> {
    let rooms = st.controller.store.list_rooms().map_err(internal)?;
    let alerts = st.controller.store.list_alerts(true).map_err(internal)?;
    let recent_shots = st
        .controller
        .store
        .list_shots(None, None, 20)
        .map_err(internal)?;

    let mut bundles = Vec::new();
    let mut all_labels = Vec::new();
    for room in rooms {
        let zones = st.controller.store.list_zones(&room.id).map_err(internal)?;
        for z in &zones {
            all_labels.push(z.live.safety);
        }
        let timers = st.controller.store.list_timers(&room.id).map_err(internal)?;
        let plan = st.controller.store.get_plan(&room.id).map_err(internal)?;
        let dosing_pumps = st
            .controller
            .store
            .list_dosing_pumps(&room.id)
            .map_err(internal)?;
        bundles.push(RoomBundle {
            room,
            zones,
            timers,
            plan,
            dosing_pumps,
        });
    }

    let safety_summary = system_safety_status(&all_labels);
    Ok(Json(json!({
        "demo_mode": st.controller.backend.is_demo(),
        "safety": safety_summary,
        "rooms": bundles,
        "active_alerts": alerts,
        "recent_shots": recent_shots
    })))
}

#[derive(Debug, Deserialize)]
struct CreateRoomBody {
    name: String,
    substrate: SubstrateProfile,
    zones: u32,
    lights_on_hour: Option<f64>,
    lights_off_hour: Option<f64>,
}

async fn create_room(
    State(st): State<AppState>,
    Json(body): Json<CreateRoomBody>,
) -> ApiResult<Value> {
    let slug: String = body
        .name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    let room_id = if slug.is_empty() {
        format!("room-{}", &Uuid::new_v4().to_string()[..6])
    } else {
        slug
    };
    let now = Utc::now();
    let room = Room {
        id: room_id.clone(),
        name: body.name.trim().to_string(),
        room_type: RoomType::Flower,
        active: true,
        watering_enabled: false, // Safety-first: new rooms always start with Watering OFF!
        hardware_fault_latch: None,
        dosing_hold: false,
        substrate: body.substrate,
        steering_mode: SteeringMode::Vegetative,
        grow_stage: "Veg".into(),
        grow_day: 1,
        grow_total_days: 63,
        lights_on_hour: body.lights_on_hour.unwrap_or(6.0),
        lights_off_hour: body.lights_off_hour.unwrap_or(18.0),
        tz_offset_minutes: 0,
        last_reset_grow_day: Some(now.format("%Y-%m-%d").to_string()),
        prev_lights_on: Some(true),
        max_shot_duration_s: 300.0,
        pump_prime_s: 2.0,
        main_line_lead_s: 1.0,
        feed_ph_min: 5.5,
        feed_ph_max: 6.5,
        feed_ec_min: 0.0,
        feed_ec_max: 0.0,
        tank_min_pct: 15.0,
        max_concurrent_zones: 1,
        max_flow_lph: None,
        setpoint_max_step_per_day: 1.0,
        notify_targets: vec![],
        feed_ph_cal: None,
        feed_ec_cal: None,
        ai_powers: AiPowers::default(),
        ai_paused_until: None,
        climate: ClimateControlConfig::default(),
        manifold: ManifoldConfig::default(),
        manifold_state: ManifoldState::default(),
        hardware: HardwareMapping::default(),
        env: RoomEnvironment::default(),
        last_heartbeat: now,
    };
    st.controller.store.upsert_room(&room).map_err(internal)?;

    let count = body.zones.clamp(1, 24);
    for zid in 1..=count {
        let zone = Zone {
            id: zid,
            room_id: room_id.clone(),
            name: format!("Zone {zid}"),
            enabled: true,
            manual_override: false,
            irrigation_mode: IrrigationMode::Steering,
            plant_count: 8,
            substrate_l_per_plant: 4.0,
            drippers_per_plant: 2,
            dripper_flow_lph: 1.2,
            valve_entity: None,
            flush_valve_entity: None,
            probes: vec![],
            params: body.substrate.default_params(),
            live: ZoneLiveState::default(),
        };
        st.controller.store.upsert_zone(&zone).map_err(internal)?;
    }

    Ok(Json(json!({ "room": room, "zones_created": count })))
}

#[derive(Debug, Deserialize)]
struct AddZoneBody {
    name: String,
    valve_entity: Option<String>,
    plant_count: Option<u32>,
    substrate_l_per_plant: Option<f64>,
}

async fn add_zone(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<AddZoneBody>,
) -> ApiResult<Value> {
    let Some(room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let existing = st.controller.store.list_zones(&room_id).map_err(internal)?;
    let next_id = existing.iter().map(|z| z.id).max().unwrap_or(0) + 1;
    let zone = Zone {
        id: next_id,
        room_id,
        name: body.name,
        enabled: true,
        manual_override: false,
        irrigation_mode: IrrigationMode::Steering,
        plant_count: body.plant_count.unwrap_or(8).max(1),
        substrate_l_per_plant: body.substrate_l_per_plant.unwrap_or(4.0).max(0.5),
        drippers_per_plant: 2,
        dripper_flow_lph: 1.2,
        valve_entity: body.valve_entity,
        flush_valve_entity: None,
        probes: vec![],
        params: room.substrate.default_params(),
        live: ZoneLiveState::default(),
    };
    st.controller.store.upsert_zone(&zone).map_err(internal)?;
    Ok(Json(json!({ "zone": zone })))
}

async fn get_room_bundle(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
) -> ApiResult<Value> {
    let Some(room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let zones = st.controller.store.list_zones(&room_id).map_err(internal)?;
    let timers = st.controller.store.list_timers(&room_id).map_err(internal)?;
    let plan = st.controller.store.get_plan(&room_id).map_err(internal)?;
    let dosing_pumps = st
        .controller
        .store
        .list_dosing_pumps(&room_id)
        .map_err(internal)?;
    let shots = st
        .controller
        .store
        .list_shots(Some(&room_id), None, 40)
        .map_err(internal)?;
    Ok(Json(json!({
        "room": room,
        "zones": zones,
        "timers": timers,
        "plan": plan,
        "dosing_pumps": dosing_pumps,
        "shots": shots
    })))
}

#[derive(Debug, Deserialize)]
struct PatchRoomBody {
    name: Option<String>,
    room_type: Option<RoomType>,
    active: Option<bool>,
    watering_enabled: Option<bool>,
    substrate: Option<SubstrateProfile>,
    steering_mode: Option<SteeringMode>,
    grow_stage: Option<String>,
    grow_day: Option<u32>,
    lights_on_hour: Option<f64>,
    lights_off_hour: Option<f64>,
    tz_offset_minutes: Option<i32>,
    max_shot_duration_s: Option<f64>,
    pump_prime_s: Option<f64>,
    main_line_lead_s: Option<f64>,
    feed_ph_min: Option<f64>,
    feed_ph_max: Option<f64>,
    feed_ec_min: Option<f64>,
    feed_ec_max: Option<f64>,
    tank_min_pct: Option<f64>,
    notify_targets: Option<Vec<String>>,
    manifold: Option<ManifoldConfig>,
    hardware: Option<HardwareMapping>,
}

async fn patch_room(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<PatchRoomBody>,
) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let before = serde_json::to_string(&room).unwrap_or_default();
    if let Some(v) = body.name {
        room.name = v;
    }
    if let Some(v) = body.room_type {
        room.room_type = v;
    }
    if let Some(v) = body.active {
        room.active = v;
    }
    if let Some(v) = body.watering_enabled {
        room.watering_enabled = v;
    }
    if let Some(v) = body.substrate {
        room.substrate = v;
    }
    if let Some(v) = body.steering_mode {
        room.steering_mode = v;
    }
    if let Some(v) = body.grow_stage {
        room.grow_stage = v;
    }
    if let Some(v) = body.grow_day {
        room.grow_day = v;
    }
    if let Some(v) = body.lights_on_hour {
        room.lights_on_hour = v.clamp(0.0, 23.5);
    }
    if let Some(v) = body.lights_off_hour {
        room.lights_off_hour = v.clamp(0.0, 23.5);
    }
    if let Some(v) = body.tz_offset_minutes {
        room.tz_offset_minutes = v.clamp(-720, 840);
    }
    if let Some(v) = body.max_shot_duration_s {
        room.max_shot_duration_s = v.clamp(5.0, 3600.0);
    }
    if let Some(v) = body.pump_prime_s {
        room.pump_prime_s = v.clamp(0.0, 30.0);
    }
    if let Some(v) = body.main_line_lead_s {
        room.main_line_lead_s = v.clamp(0.0, 30.0);
    }
    if let Some(v) = body.feed_ph_min {
        room.feed_ph_min = v;
    }
    if let Some(v) = body.feed_ph_max {
        room.feed_ph_max = v;
    }
    if let Some(v) = body.feed_ec_min {
        room.feed_ec_min = v;
    }
    if let Some(v) = body.feed_ec_max {
        room.feed_ec_max = v;
    }
    if let Some(v) = body.tank_min_pct {
        room.tank_min_pct = v.clamp(0.0, 95.0);
    }
    if let Some(v) = body.notify_targets {
        room.notify_targets = v;
    }
    if let Some(m) = body.manifold {
        room.manifold = m;
    }
    if let Some(hw) = body.hardware {
        room.hardware = hw;
    }
    let after = serde_json::to_string(&room).unwrap_or_default();
    st.controller.store.upsert_room(&room).map_err(internal)?;
    let _ = st.controller.store.record_change(&ChangeLogEntry {
        id: Uuid::new_v4().to_string(),
        room_id: Some(room.id.clone()),
        zone_id: None,
        actor: "operator".into(),
        summary: format!("Updated room {} settings", room.name),
        entity_type: "room".into(),
        before_json: before,
        after_json: after,
        reverted: false,
        created_at: Utc::now(),
    });
    Ok(Json(json!({ "room": room })))
}

async fn stop_room(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
    let room = st.controller.stop_all(&room_id).await.map_err(internal)?;
    Ok(Json(json!({ "room": room, "stopped": true })))
}

async fn clear_fault(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    room.hardware_fault_latch = None;
    st.controller.store.upsert_room(&room).map_err(internal)?;
    Ok(Json(json!({ "room": room })))
}

async fn room_analytics(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
) -> ApiResult<Value> {
    let zones = st.controller.store.list_zones(&room_id).map_err(internal)?;
    let mut rows = Vec::new();
    for z in zones {
        let tele = st
            .controller
            .store
            .list_telemetry(&room_id, z.id, 24)
            .map_err(internal)?;
        let pairs: Vec<(Option<f64>, Option<f64>, bool)> =
            tele.iter().map(|t| (t.vwc, t.ec, t.lights_on)).collect();
        let stats = analyze_dryback(&pairs, 20.0);
        rows.push(json!({
            "zone_id": z.id,
            "zone_name": z.name,
            "daily_vol_l": z.live.daily_vol_l,
            "ml_per_plant": ((z.live.daily_vol_l * 1000.0) / z.plant_count.max(1) as f64).round(),
            "stats": stats,
            "suggestion": z.live.last_suggestion
        }));
    }
    Ok(Json(json!({ "room_id": room_id, "zones": rows })))
}

async fn ai_advise(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
    let report = ai::advise_room(&st.controller.store, &room_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "report": report })))
}

async fn ai_run_cycle(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
    let report = ai::run_ai_cycle(&st.controller.store, &room_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "cycle": report })))
}

async fn patch_ai_powers(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(powers): Json<AiPowers>,
) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let before = serde_json::to_string(&room.ai_powers).unwrap_or_default();
    room.ai_powers = powers;
    let after = serde_json::to_string(&room.ai_powers).unwrap_or_default();
    st.controller.store.upsert_room(&room).map_err(internal)?;
    let _ = st.controller.store.record_change(&ChangeLogEntry {
        id: Uuid::new_v4().to_string(),
        room_id: Some(room.id.clone()),
        zone_id: None,
        actor: "operator".into(),
        summary: format!("Updated AI Control powers for {}", room.name),
        entity_type: "room".into(),
        before_json: before,
        after_json: after,
        reverted: false,
        created_at: Utc::now(),
    });
    Ok(Json(json!({ "room": room })))
}

#[derive(Debug, Deserialize)]
struct AiAskBody {
    question: String,
}

async fn ai_ask(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<AiAskBody>,
) -> ApiResult<Value> {
    if body.question.trim().is_empty() {
        return Err(err_resp(StatusCode::BAD_REQUEST, "question cannot be empty"));
    }
    let answer = ai::ask_ai(&st.controller.store, &room_id, body.question.trim())
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "answer": answer })))
}

async fn ai_resume(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    room.ai_paused_until = None;
    st.controller.store.upsert_room(&room).map_err(internal)?;
    Ok(Json(json!({ "room": room })))
}

async fn list_ai_decisions(
    State(st): State<AppState>,
    Query(q): Query<ShotsQuery>,
) -> ApiResult<Value> {
    let limit = q.limit.unwrap_or(50).min(200);
    let decisions = st
        .controller
        .store
        .list_ai_decisions(q.room_id.as_deref(), limit)
        .map_err(internal)?;
    Ok(Json(json!({ "decisions": decisions })))
}

#[derive(Debug, Deserialize)]
struct FeedCalBody {
    probe: String, // "ph" | "ec"
    low_reference: f64,
    low_measured: f64,
    high_reference: f64,
    high_measured: f64,
}

async fn calibrate_feed(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<FeedCalBody>,
) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let cal = compute_two_point_calibration(
        body.low_reference,
        body.low_measured,
        body.high_reference,
        body.high_measured,
    );
    if cal.valid {
        if body.probe == "ec" {
            room.feed_ec_cal = Some(cal.clone());
        } else {
            room.feed_ph_cal = Some(cal.clone());
        }
        st.controller.store.upsert_room(&room).map_err(internal)?;
    }
    Ok(Json(json!({ "calibration": cal, "saved": cal.valid })))
}

#[derive(Debug, Deserialize)]
struct PumpCalBody {
    measured_ml: f64,
    run_seconds: f64,
}

async fn calibrate_pump(
    State(st): State<AppState>,
    Path((room_id, pump_id)): Path<(String, String)>,
    Json(body): Json<PumpCalBody>,
) -> ApiResult<Value> {
    let Some(rate) = compute_pump_calibration(body.measured_ml, body.run_seconds) else {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "Provide measured_ml > 0 and run_seconds >= 2",
        ));
    };
    let mut pumps = st
        .controller
        .store
        .list_dosing_pumps(&room_id)
        .map_err(internal)?;
    let Some(pump) = pumps.iter_mut().find(|p| p.id == pump_id) else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Pump not found"));
    };
    pump.calibrated_ml_per_s = rate;
    st.controller
        .store
        .upsert_dosing_pump(pump)
        .map_err(internal)?;
    Ok(Json(json!({ "pump": pump, "calibrated_ml_per_s": rate })))
}

#[derive(Debug, Deserialize)]
struct TelemetryQuery {
    hours: Option<i64>,
}

async fn get_zone_detail(
    State(st): State<AppState>,
    Path((room_id, zone_id)): Path<(String, u32)>,
    Query(q): Query<TelemetryQuery>,
) -> ApiResult<Value> {
    let Some(room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let Some(zone) = st
        .controller
        .store
        .get_zone(&room_id, zone_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Zone not found"));
    };
    let hours = q.hours.unwrap_or(24).clamp(1, 168);
    let telemetry = st
        .controller
        .store
        .list_telemetry(&room_id, zone_id, hours)
        .map_err(internal)?;
    let shots = st
        .controller
        .store
        .list_shots(Some(&room_id), Some(zone_id), 50)
        .map_err(internal)?;
    let gate_report =
        safety::evaluate_guards(&room, &zone, st.controller.backend.as_ref(), false).await;
    let golden_run = st
        .controller
        .store
        .list_runs(Some(&room_id))
        .map_err(internal)?
        .into_iter()
        .find(|r| r.is_golden);
    let radar = compute_zone_radar_helper(&st, &room, &zone).map_err(internal)?;

    Ok(Json(json!({
        "room": room,
        "zone": zone,
        "telemetry": telemetry,
        "shots": shots,
        "gate_report": gate_report,
        "golden_run": golden_run,
        "radar": radar
    })))
}

async fn patch_zone_params(
    State(st): State<AppState>,
    Path((room_id, zone_id)): Path<(String, u32)>,
    Json(incoming): Json<ZoneParams>,
) -> ApiResult<Value> {
    let Some(mut zone) = st
        .controller
        .store
        .get_zone(&room_id, zone_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Zone not found"));
    };
    let before = serde_json::to_string(&zone.params).unwrap_or_default();
    let validated = validate_params(&incoming);
    zone.params = validated.params.clone();
    let after = serde_json::to_string(&zone.params).unwrap_or_default();
    st.controller.store.upsert_zone(&zone).map_err(internal)?;
    let _ = st.controller.store.record_change(&ChangeLogEntry {
        id: Uuid::new_v4().to_string(),
        room_id: Some(room_id),
        zone_id: Some(zone_id),
        actor: "operator".into(),
        summary: format!("Updated targets for {}", zone.name),
        entity_type: "zone_params".into(),
        before_json: before,
        after_json: after,
        reverted: false,
        created_at: Utc::now(),
    });
    let _ = st.controller.tick_all_rooms(0.0).await;
    Ok(Json(json!({
        "zone": zone,
        "warnings": validated.warnings
    })))
}

#[derive(Debug, Deserialize)]
struct ZoneControlsBody {
    name: Option<String>,
    enabled: Option<bool>,
    manual_override: Option<bool>,
    irrigation_mode: Option<IrrigationMode>,
    plant_count: Option<u32>,
    substrate_l_per_plant: Option<f64>,
    drippers_per_plant: Option<u32>,
    dripper_flow_lph: Option<f64>,
    valve_entity: Option<String>,
    flush_valve_entity: Option<String>,
}

async fn patch_zone_controls(
    State(st): State<AppState>,
    Path((room_id, zone_id)): Path<(String, u32)>,
    Json(body): Json<ZoneControlsBody>,
) -> ApiResult<Value> {
    let Some(mut zone) = st
        .controller
        .store
        .get_zone(&room_id, zone_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Zone not found"));
    };
    if let Some(v) = body.name {
        zone.name = v;
    }
    if let Some(v) = body.enabled {
        zone.enabled = v;
    }
    if let Some(v) = body.manual_override {
        zone.manual_override = v;
    }
    if let Some(v) = body.irrigation_mode {
        zone.irrigation_mode = v;
    }
    if let Some(v) = body.plant_count {
        zone.plant_count = v.max(1);
    }
    if let Some(v) = body.substrate_l_per_plant {
        zone.substrate_l_per_plant = v.max(0.5);
    }
    if let Some(v) = body.drippers_per_plant {
        zone.drippers_per_plant = v.max(1);
    }
    if let Some(v) = body.dripper_flow_lph {
        zone.dripper_flow_lph = v.max(0.1);
    }
    if let Some(v) = body.valve_entity {
        zone.valve_entity = if v.trim().is_empty() { None } else { Some(v) };
    }
    if let Some(v) = body.flush_valve_entity {
        zone.flush_valve_entity = if v.trim().is_empty() { None } else { Some(v) };
    }
    st.controller.store.upsert_zone(&zone).map_err(internal)?;
    Ok(Json(json!({ "zone": zone })))
}

#[derive(Debug, Deserialize)]
struct TestShotBody {
    duration_s: u64,
}

async fn run_test_shot(
    State(st): State<AppState>,
    Path((room_id, zone_id)): Path<(String, u32)>,
    Json(body): Json<TestShotBody>,
) -> ApiResult<Value> {
    let shot = st
        .controller
        .run_test_shot(&room_id, zone_id, body.duration_s)
        .await
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "shot": shot })))
}

async fn upsert_timer(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(mut program): Json<TimerProgram>,
) -> ApiResult<Value> {
    let Some(room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    program.room_id = room_id;
    if program.id.trim().is_empty() {
        program.id = format!("timer-{}", Uuid::new_v4());
    }
    let clean = validate_program(&program, Some((room.lights_on_hour, room.lights_off_hour)))
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    st.controller.store.upsert_timer(&clean).map_err(internal)?;
    Ok(Json(json!({ "timer": clean })))
}

async fn delete_timer(
    State(st): State<AppState>,
    Path((_room_id, timer_id)): Path<(String, String)>,
) -> ApiResult<Value> {
    let deleted = st
        .controller
        .store
        .delete_timer(&timer_id)
        .map_err(internal)?;
    Ok(Json(json!({ "deleted": deleted })))
}

async fn projected_timers(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
) -> ApiResult<Value> {
    let Some(room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let timers = st.controller.store.list_timers(&room_id).map_err(internal)?;
    let now = Utc::now();
    let end = now + Duration::hours(24);
    let mut intents = Vec::new();
    for t in &timers {
        if let Ok(mut list) =
            project_intents(t, (room.lights_on_hour, room.lights_off_hour), now, end)
        {
            intents.append(&mut list);
        }
    }
    intents.sort_by_key(|i| (i.at, i.zone_id));
    Ok(Json(json!({ "intents": intents })))
}

async fn upsert_plan(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(mut plan): Json<GrowPlan>,
) -> ApiResult<Value> {
    plan.room_id = room_id;
    plan.updated_at = Utc::now();
    if plan.id.trim().is_empty() {
        plan.id = format!("plan-{}", Uuid::new_v4());
    }
    st.controller.store.upsert_plan(&plan).map_err(internal)?;
    Ok(Json(json!({ "plan": plan })))
}

#[derive(Debug, Deserialize)]
struct ApplyStageBody {
    stage_name: String,
}

async fn apply_plan_stage(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<ApplyStageBody>,
) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let Some(plan) = st.controller.store.get_plan(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "No grow plan found"));
    };
    let Some(stage) = plan.stages.iter().find(|s| s.name == body.stage_name) else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Stage not found"));
    };

    room.grow_stage = stage.name.clone();
    room.steering_mode = stage.steering;
    st.controller.store.upsert_room(&room).map_err(internal)?;

    let mut zones = st.controller.store.list_zones(&room_id).map_err(internal)?;
    for z in &mut zones {
        let before = serde_json::to_string(&z.params).unwrap_or_default();
        z.params.p1_target = stage.p1_target;
        z.params.p2_threshold = stage.p2_threshold;
        z.params.dryback_target = stage.dryback_target;
        z.params.ec_target_p2 = stage.ec_target_p2;
        z.params.p2_shot_size = stage.p2_shot_size;
        let validated = validate_params(&z.params);
        z.params = validated.params;
        st.controller.store.upsert_zone(z).map_err(internal)?;
        let _ = st.controller.store.record_change(&ChangeLogEntry {
            id: Uuid::new_v4().to_string(),
            room_id: Some(room_id.clone()),
            zone_id: Some(z.id),
            actor: "grow-plan".into(),
            summary: format!("Applied plan stage '{}' to {}", stage.name, z.name),
            entity_type: "zone_params".into(),
            before_json: before,
            after_json: serde_json::to_string(&z.params).unwrap_or_default(),
            reverted: false,
            created_at: Utc::now(),
        });
    }
    Ok(Json(json!({ "room": room, "zones_updated": zones.len() })))
}

#[derive(Debug, Deserialize)]
struct DoseBody {
    dose_ml: f64,
    #[serde(default)]
    bench_calibration: bool,
}

async fn run_dose(
    State(st): State<AppState>,
    Path((room_id, pump_id)): Path<(String, String)>,
    Json(body): Json<DoseBody>,
) -> ApiResult<Value> {
    let room = st
        .controller
        .run_dose(&room_id, &pump_id, body.dose_ml, body.bench_calibration)
        .await
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "room": room, "dosed_ml": body.dose_ml })))
}

#[derive(Debug, Deserialize)]
struct ManifoldSequenceBody {
    action: String,
    zone_id: Option<u32>,
    duration_s: Option<u32>,
    #[serde(default)]
    skip_fill: bool,
}

async fn run_manifold_sequence(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<ManifoldSequenceBody>,
) -> ApiResult<Value> {
    let room = st
        .controller
        .run_manifold_sequence(
            &room_id,
            &body.action,
            body.zone_id,
            body.duration_s,
            body.skip_fill,
        )
        .await
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "room": room, "action": body.action })))
}

#[derive(Debug, Deserialize)]
struct SolenoidToggleBody {
    solenoid: String,
    on: bool,
    zone_id: Option<u32>,
}

async fn toggle_solenoid(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<SolenoidToggleBody>,
) -> ApiResult<Value> {
    let room = st
        .controller
        .toggle_solenoid(&room_id, &body.solenoid, body.on, body.zone_id)
        .await
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "room": room })))
}

#[derive(Debug, Deserialize)]
struct PumpPrimeBody {
    pump_id: Option<String>,
    active: bool,
}

async fn set_pump_prime(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<PumpPrimeBody>,
) -> ApiResult<Value> {
    st.controller
        .set_pump_prime(&room_id, body.pump_id.as_deref(), body.active)
        .await
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
struct SumpLeakBody {
    leaking: bool,
}

async fn set_sump_leak(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<SumpLeakBody>,
) -> ApiResult<Value> {
    let room = st
        .controller
        .set_sump_leak(&room_id, body.leaking)
        .await
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "room": room })))
}

#[derive(Debug, Deserialize)]
struct ShotsQuery {
    room_id: Option<String>,
    zone_id: Option<u32>,
    limit: Option<usize>,
}

async fn list_shots(State(st): State<AppState>, Query(q): Query<ShotsQuery>) -> ApiResult<Value> {
    let limit = q.limit.unwrap_or(100).min(500);
    let shots = st
        .controller
        .store
        .list_shots(q.room_id.as_deref(), q.zone_id, limit)
        .map_err(internal)?;
    Ok(Json(json!({ "shots": shots })))
}

async fn list_runs(
    State(st): State<AppState>,
    Query(q): Query<ShotsQuery>,
) -> ApiResult<Value> {
    let runs = st
        .controller
        .store
        .list_runs(q.room_id.as_deref())
        .map_err(internal)?;
    Ok(Json(json!({ "runs": runs })))
}

#[derive(Debug, Deserialize)]
struct SaveRunBody {
    room_id: String,
    name: String,
    cultivar: String,
    notes: Option<String>,
}

async fn save_run(State(st): State<AppState>, Json(body): Json<SaveRunBody>) -> ApiResult<Value> {
    let Some(room) = st.controller.store.get_room(&body.room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let zones = st.controller.store.list_zones(&body.room_id).map_err(internal)?;
    let vwcs: Vec<f64> = zones.iter().filter_map(|z| z.live.vwc).collect();
    let ecs: Vec<f64> = zones.iter().filter_map(|z| z.live.ec).collect();
    let dbs: Vec<f64> = zones.iter().map(|z| z.live.dryback_pct).collect();
    let avg = |xs: &[f64]| {
        if xs.is_empty() {
            0.0
        } else {
            ((xs.iter().sum::<f64>() / xs.len() as f64) * 10.0).round() / 10.0
        }
    };
    let total_water = zones.iter().map(|z| z.live.daily_vol_l).sum::<f64>() * (room.grow_day.max(1) as f64);
    let reference_curve: Vec<(String, f64, f64)> = if let Some(first_zone) = zones.first() {
        st.controller
            .store
            .list_telemetry(&room.id, first_zone.id, 24)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|s| {
                Some((
                    s.at.format("%H:%M").to_string(),
                    s.vwc?,
                    s.ec.unwrap_or(0.0),
                ))
            })
            .collect()
    } else {
        vec![]
    };
    let run = GrowRun {
        id: format!("run-{}", &Uuid::new_v4().to_string()[..8]),
        room_id: room.id,
        name: body.name,
        cultivar: body.cultivar,
        substrate: room.substrate,
        started_at: Utc::now() - Duration::days(room.grow_day as i64),
        ended_at: Some(Utc::now()),
        total_days: room.grow_day,
        avg_vwc: avg(&vwcs),
        avg_ec: avg(&ecs),
        avg_dryback_pct: avg(&dbs),
        total_water_l: (total_water * 10.0).round() / 10.0,
        notes: body.notes.unwrap_or_default(),
        is_golden: false,
        reference_curve,
    };
    st.controller.store.upsert_run(&run).map_err(internal)?;
    Ok(Json(json!({ "run": run })))
}

async fn set_golden_run(
    State(st): State<AppState>,
    Path(run_id): Path<String>,
) -> ApiResult<Value> {
    let Some(mut run) = st
        .controller
        .store
        .set_golden_run(&run_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Grow run not found"));
    };
    // Backfill reference curve from room's primary zone if run had no saved curve
    if run.reference_curve.is_empty()
        && let Ok(zones) = st.controller.store.list_zones(&run.room_id)
        && let Some(z) = zones.first()
    {
        let curve: Vec<(String, f64, f64)> = st
            .controller
            .store
            .list_telemetry(&run.room_id, z.id, 24)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|s| {
                Some((
                    s.at.format("%H:%M").to_string(),
                    s.vwc?,
                    s.ec.unwrap_or(0.0),
                ))
            })
            .collect();
        if !curve.is_empty() {
            run.reference_curve = curve;
            st.controller.store.upsert_run(&run).map_err(internal)?;
        }
    }
    Ok(Json(json!({ "run": run })))
}

// ---- Digital Twin, Plant Stress Radar & Floor Mode ----

fn compute_zone_radar_helper(
    st: &AppState,
    room: &Room,
    zone: &Zone,
) -> anyhow::Result<ZoneHealthRadar> {
    let samples = st.controller.store.list_telemetry(&room.id, zone.id, 24)?;
    let dark_vwc: Vec<f64> = samples
        .iter()
        .filter(|s| !s.lights_on)
        .filter_map(|s| s.vwc)
        .collect();
    let shots = st
        .controller
        .store
        .list_shots(Some(&room.id), Some(zone.id), 25)?;
    let dark_shots_count = shots
        .iter()
        .filter(|s| s.phase == crop_steering_engine::Phase::P3 && s.status == "completed")
        .count() as u32;
    let shot_gains: Vec<(f64, f64)> = shots
        .iter()
        .filter(|s| s.status == "completed")
        .filter_map(|s| Some((s.size_pct, s.vwc_after? - s.vwc_before?)))
        .collect();
    let last_manual_ec = st
        .controller
        .store
        .list_spot_checks(Some(&room.id), Some(zone.id), 1)?
        .into_iter()
        .next()
        .and_then(|sc| sc.runoff_ec);

    Ok(analyze_zone_radar(
        zone.id,
        &zone.name,
        room.env.lights_on,
        room.env.vpd_kpa,
        zone.live.dryback_rate,
        &dark_vwc,
        dark_shots_count,
        &shot_gains,
        zone.live.daily_vol_l,
        zone.total_substrate_l(),
        room.env.feed_ec,
        zone.live.ec,
        zone.params.ec_target_p2,
        last_manual_ec,
    ))
}

async fn room_radar(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
) -> ApiResult<Value> {
    let Some(room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let zones = st.controller.store.list_zones(&room_id).map_err(internal)?;
    let mut radars = Vec::with_capacity(zones.len());
    for z in &zones {
        radars.push(compute_zone_radar_helper(&st, &room, z).map_err(internal)?);
    }
    let avg_score = if radars.is_empty() {
        100
    } else {
        (radars.iter().map(|r| r.health_score as f64).sum::<f64>() / radars.len() as f64).round()
            as u32
    };
    Ok(Json(json!({
        "room_id": room_id,
        "room_health_score": avg_score,
        "zones": radars
    })))
}

async fn simulate_zone(
    State(st): State<AppState>,
    Path((room_id, zone_id)): Path<(String, u32)>,
    Json(proposed): Json<ZoneParams>,
) -> ApiResult<Value> {
    let Some(room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let Some(zone) = st
        .controller
        .store
        .get_zone(&room_id, zone_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Zone not found"));
    };

    let telemetry = st
        .controller
        .store
        .list_telemetry(&room_id, zone_id, 24)
        .map_err(internal)?;

    let (samples, step_min): (Vec<TwinSampleInput>, f64) = if telemetry.len() >= 12 {
        let step = if telemetry.len() >= 2 {
            let span_min = (telemetry.last().unwrap().at - telemetry.first().unwrap().at)
                .num_minutes()
                .max(60) as f64;
            (span_min / (telemetry.len() - 1) as f64).clamp(5.0, 60.0)
        } else {
            20.0
        };
        let list = telemetry
            .iter()
            .map(|t| TwinSampleInput {
                label: t.at.format("%H:%M").to_string(),
                actual_vwc: t.vwc,
                actual_ec: t.ec,
                lights_on: t.lights_on,
            })
            .collect();
        (list, step)
    } else {
        let base_vwc = zone.live.vwc.unwrap_or(zone.params.p1_target);
        let base_ec = zone.live.ec.unwrap_or(zone.params.ec_target_p2);
        let list = (0..72)
            .map(|i| {
                let h = (i * 20) as f64 / 60.0;
                TwinSampleInput {
                    label: format!("{:02}:{:02}", (i * 20 / 60) % 24, (i * 20) % 60),
                    actual_vwc: Some(base_vwc),
                    actual_ec: Some(base_ec),
                    lights_on: h >= room.lights_on_hour && h < room.lights_off_hour,
                }
            })
            .collect();
        (list, 20.0)
    };

    let result = simulate_what_if(
        &samples,
        &zone.params,
        &proposed,
        zone.total_substrate_l(),
        zone.flow_lps(),
        zone.plant_count,
        room.max_shot_duration_s,
        room.env.feed_ec.unwrap_or(2.4),
        step_min,
    );

    Ok(Json(json!({
        "room_id": room_id,
        "zone_id": zone_id,
        "zone_name": zone.name,
        "result": result
    })))
}

async fn list_spot_checks(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
) -> ApiResult<Value> {
    let checks = st
        .controller
        .store
        .list_spot_checks(Some(&room_id), None, 50)
        .map_err(internal)?;
    Ok(Json(json!({ "spot_checks": checks })))
}

#[derive(Debug, Deserialize)]
struct RecordSpotCheckBody {
    runoff_ph: Option<f64>,
    runoff_ec: Option<f64>,
    runoff_pct: Option<f64>,
    note: Option<String>,
}

async fn record_spot_check(
    State(st): State<AppState>,
    Path((room_id, zone_id)): Path<(String, u32)>,
    Json(body): Json<RecordSpotCheckBody>,
) -> ApiResult<Value> {
    let Some(zone) = st
        .controller
        .store
        .get_zone(&room_id, zone_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Zone not found"));
    };
    let inline_ec = zone.live.ec;
    let drift_ec = match (inline_ec, body.runoff_ec) {
        (Some(inl), Some(man)) => Some(((inl - man) * 100.0).round() / 100.0),
        _ => None,
    };
    let rec = SpotCheckRecord {
        id: format!("spot-{}", &Uuid::new_v4().to_string()[..8]),
        room_id,
        zone_id,
        zone_name: zone.name,
        at: Utc::now(),
        runoff_ph: body.runoff_ph,
        runoff_ec: body.runoff_ec,
        runoff_pct: body.runoff_pct,
        inline_ec_at_time: inline_ec,
        drift_ec,
        note: body.note.unwrap_or_default(),
    };
    st.controller
        .store
        .record_spot_check(&rec)
        .map_err(internal)?;
    Ok(Json(json!({ "spot_check": rec })))
}

#[derive(Debug, Deserialize)]
struct CatchTestBody {
    measured_ml: f64,
    duration_s: u64,
    #[serde(default)]
    apply_to_zone: bool,
}

async fn run_catch_test(
    State(st): State<AppState>,
    Path((room_id, zone_id)): Path<(String, u32)>,
    Json(body): Json<CatchTestBody>,
) -> ApiResult<Value> {
    let Some(mut zone) = st
        .controller
        .store
        .get_zone(&room_id, zone_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Zone not found"));
    };
    let Some(result) = evaluate_catch_test(body.measured_ml, body.duration_s, zone.dripper_flow_lph)
    else {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "Enter a positive measured volume (mL) and duration >= 5s",
        ));
    };

    let mut applied = false;
    if body.apply_to_zone && result.actual_lph >= 0.2 && result.actual_lph <= 25.0 {
        let before = json!({ "dripper_flow_lph": zone.dripper_flow_lph }).to_string();
        zone.dripper_flow_lph = result.actual_lph;
        let after = json!({ "dripper_flow_lph": zone.dripper_flow_lph }).to_string();
        st.controller.store.upsert_zone(&zone).map_err(internal)?;
        let _ = st.controller.store.record_change(&ChangeLogEntry {
            id: Uuid::new_v4().to_string(),
            room_id: Some(room_id),
            zone_id: Some(zone_id),
            actor: "floor-catch-test".into(),
            summary: format!(
                "Updated {} dripper flow to {:.2} L/h from 30s catch test ({:.0} mL)",
                zone.name, result.actual_lph, body.measured_ml
            ),
            entity_type: "zone_hardware".into(),
            before_json: before,
            after_json: after,
            reverted: false,
            created_at: Utc::now(),
        });
        applied = true;
    }

    Ok(Json(json!({
        "result": result,
        "applied": applied,
        "zone": zone
    })))
}

#[derive(Debug, Deserialize)]
struct AlertsQuery {
    only_active: Option<bool>,
}

async fn list_alerts(
    State(st): State<AppState>,
    Query(q): Query<AlertsQuery>,
) -> ApiResult<Value> {
    let alerts = st
        .controller
        .store
        .list_alerts(q.only_active.unwrap_or(false))
        .map_err(internal)?;
    Ok(Json(json!({ "alerts": alerts })))
}

async fn dismiss_alert(
    State(st): State<AppState>,
    Path(alert_id): Path<String>,
) -> ApiResult<Value> {
    let ok = st
        .controller
        .store
        .dismiss_alert(&alert_id)
        .map_err(internal)?;
    Ok(Json(json!({ "dismissed": ok })))
}

async fn list_alert_rules(State(st): State<AppState>) -> ApiResult<Value> {
    let rules = st.controller.store.list_alert_rules().map_err(internal)?;
    Ok(Json(json!({ "rules": rules })))
}

async fn upsert_alert_rule(
    State(st): State<AppState>,
    Json(mut rule): Json<AlertRule>,
) -> ApiResult<Value> {
    if rule.id.trim().is_empty() {
        rule.id = format!("rule-{}", &Uuid::new_v4().to_string()[..8]);
    }
    st.controller
        .store
        .upsert_alert_rule(&rule)
        .map_err(internal)?;
    Ok(Json(json!({ "rule": rule })))
}

async fn delete_alert_rule(
    State(st): State<AppState>,
    Path(rule_id): Path<String>,
) -> ApiResult<Value> {
    let deleted = st
        .controller
        .store
        .delete_alert_rule(&rule_id)
        .map_err(internal)?;
    Ok(Json(json!({ "deleted": deleted })))
}

async fn list_error_codes() -> ApiResult<Value> {
    Ok(Json(json!({ "codes": error_code_catalog() })))
}

async fn list_changes(State(st): State<AppState>) -> ApiResult<Value> {
    let changes = st.controller.store.list_changes(100).map_err(internal)?;
    Ok(Json(json!({ "changes": changes })))
}

async fn revert_change(
    State(st): State<AppState>,
    Path(change_id): Path<String>,
) -> ApiResult<Value> {
    let reverted = st
        .controller
        .store
        .revert_change(&change_id)
        .map_err(internal)?;
    Ok(Json(json!({ "change": reverted })))
}

async fn get_settings(State(st): State<AppState>) -> ApiResult<Value> {
    let mut settings = st.controller.store.get_settings().map_err(internal)?;
    settings.ha_token_configured = st
        .controller
        .store
        .get_ha_token()
        .map_err(internal)?
        .is_some();
    settings.ai_key_configured = st
        .controller
        .store
        .get_ai_key()
        .map_err(internal)?
        .is_some();
    Ok(Json(json!({ "settings": settings })))
}

#[derive(Debug, Deserialize)]
struct SaveSettingsBody {
    demo_mode: Option<bool>,
    ha_url: Option<String>,
    ha_token: Option<String>,
    poll_interval_s: Option<u64>,
    unit_volume: Option<String>,
    webhook_url: Option<String>,
    ai_enabled: Option<bool>,
    ai_provider: Option<String>,
    ai_dry_run: Option<bool>,
    ai_api_url: Option<String>,
    ai_model: Option<String>,
    ai_daily_budget_calls: Option<u32>,
    ai_daily_budget_usd: Option<f64>,
    ai_confidence_min: Option<f64>,
    ai_strict_confidence_min: Option<f64>,
    ai_strict_gate_active: Option<bool>,
    ai_api_key: Option<String>,
}

async fn save_settings(
    State(st): State<AppState>,
    Json(body): Json<SaveSettingsBody>,
) -> ApiResult<Value> {
    let mut settings: AppSettings = st.controller.store.get_settings().map_err(internal)?;
    if let Some(v) = body.demo_mode {
        settings.demo_mode = v;
    }
    if let Some(v) = body.ha_url {
        settings.ha_url = v;
    }
    if let Some(tok) = body.ha_token
        && !tok.trim().is_empty()
    {
        st.controller
            .store
            .set_ha_token(tok.trim())
            .map_err(internal)?;
        settings.ha_token_configured = true;
    }
    if let Some(v) = body.poll_interval_s {
        settings.poll_interval_s = v.clamp(5, 120);
    }
    if let Some(v) = body.unit_volume {
        settings.unit_volume = v;
    }
    if let Some(v) = body.webhook_url {
        settings.webhook_url = v;
    }
    if let Some(v) = body.ai_enabled {
        settings.ai_enabled = v;
    }
    if let Some(v) = body.ai_provider {
        settings.ai_provider = v;
    }
    if let Some(v) = body.ai_dry_run {
        settings.ai_dry_run = v;
    }
    if let Some(v) = body.ai_api_url {
        settings.ai_api_url = v;
    }
    if let Some(v) = body.ai_model {
        settings.ai_model = v;
    }
    if let Some(v) = body.ai_daily_budget_calls {
        settings.ai_daily_budget_calls = v.clamp(1, 5000);
    }
    if let Some(v) = body.ai_daily_budget_usd {
        settings.ai_daily_budget_usd = v.clamp(0.0, 1000.0);
    }
    if let Some(v) = body.ai_confidence_min {
        settings.ai_confidence_min = v.clamp(0.5, 0.99);
    }
    if let Some(v) = body.ai_strict_confidence_min {
        settings.ai_strict_confidence_min = v.clamp(0.6, 0.99);
    }
    if let Some(v) = body.ai_strict_gate_active {
        settings.ai_strict_gate_active = v;
    }
    if let Some(key) = body.ai_api_key
        && !key.trim().is_empty()
    {
        st.controller
            .store
            .set_ai_key(key.trim())
            .map_err(internal)?;
        settings.ai_key_configured = true;
    }
    st.controller
        .store
        .save_settings(&settings)
        .map_err(internal)?;
    Ok(Json(json!({ "settings": settings })))
}

#[derive(Debug, Deserialize)]
struct TestHaBody {
    ha_url: String,
    ha_token: Option<String>,
}

async fn test_ha_connection(
    State(st): State<AppState>,
    Json(body): Json<TestHaBody>,
) -> ApiResult<Value> {
    let token = match body.ha_token.filter(|t| !t.trim().is_empty()) {
        Some(t) => t,
        None => st
            .controller
            .store
            .get_ha_token()
            .map_err(internal)?
            .ok_or_else(|| err_resp(StatusCode::BAD_REQUEST, "No HA token provided or saved"))?,
    };
    let client = HomeAssistantClient::new(body.ha_url, token).map_err(internal)?;
    let ok = client.health_check().await.unwrap_or(false);
    Ok(Json(json!({ "connected": ok })))
}

async fn get_watchdog_blueprint() -> ApiResult<Value> {
    Ok(Json(json!({
        "filename": "crop_steering_watchdog.yaml",
        "yaml": WATCHDOG_BLUEPRINT_YAML
    })))
}

#[derive(Debug, Deserialize)]
struct EntitySearchQuery {
    q: Option<String>,
    domain: Option<String>,
    limit: Option<usize>,
}

async fn search_ha_entities(
    State(st): State<AppState>,
    Query(query): Query<EntitySearchQuery>,
) -> ApiResult<Value> {
    let entities = st
        .controller
        .backend
        .search_entities(
            query.q.as_deref().unwrap_or(""),
            query.domain.as_deref(),
            query.limit.unwrap_or(30).min(100),
        )
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "entities": entities })))
}

#[derive(Debug, Deserialize, Serialize)]
struct DemoStepBody {
    minutes: Option<f64>,
}

async fn demo_step(
    State(st): State<AppState>,
    Json(body): Json<DemoStepBody>,
) -> ApiResult<Value> {
    let mins = body.minutes.unwrap_or(30.0).clamp(1.0, 240.0);
    st.controller.tick_all_rooms(mins).await.map_err(internal)?;
    Ok(Json(json!({ "stepped_minutes": mins })))
}

async fn demo_toggle_lights(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    room.env.lights_on = !room.env.lights_on;
    st.controller.store.upsert_room(&room).map_err(internal)?;
    st.controller.tick_all_rooms(1.0).await.map_err(internal)?;
    Ok(Json(json!({ "lights_on": room.env.lights_on })))
}

async fn demo_reset(State(st): State<AppState>) -> ApiResult<Value> {
    st.controller
        .store
        .clear_all_for_reset()
        .map_err(internal)?;
    seed_demo_data(&st.controller.store).map_err(internal)?;
    Ok(Json(json!({ "reset": true })))
}

// ---- Strain Recipe Library ----

async fn list_recipes(State(st): State<AppState>) -> ApiResult<Value> {
    let _ = ensure_default_recipes_seeded(&st.controller.store);
    let recipes = st.controller.store.list_recipes().map_err(internal)?;
    Ok(Json(json!({ "recipes": recipes })))
}

async fn save_recipe(
    State(st): State<AppState>,
    Json(mut recipe): Json<StrainRecipe>,
) -> ApiResult<Value> {
    if recipe.id.trim().is_empty() {
        let slug: String = recipe
            .strain
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        recipe.id = format!(
            "recipe-{}-{}",
            if slug.is_empty() { "strain" } else { &slug },
            &Uuid::new_v4().to_string()[..5]
        );
    }
    for stage in &mut recipe.stages {
        if stage.hourly_profile.len() != 24 {
            stage.hourly_profile = build_stage_hourly_profile(stage);
        }
    }
    recipe.updated_at = Utc::now();
    st.controller
        .store
        .upsert_recipe(&recipe)
        .map_err(internal)?;
    Ok(Json(json!({ "recipe": recipe })))
}

async fn update_recipe(
    State(st): State<AppState>,
    Path(recipe_id): Path<String>,
    Json(mut recipe): Json<StrainRecipe>,
) -> ApiResult<Value> {
    recipe.id = recipe_id;
    for stage in &mut recipe.stages {
        if stage.hourly_profile.len() != 24 {
            stage.hourly_profile = build_stage_hourly_profile(stage);
        }
    }
    recipe.updated_at = Utc::now();
    st.controller
        .store
        .upsert_recipe(&recipe)
        .map_err(internal)?;
    Ok(Json(json!({ "recipe": recipe })))
}

async fn delete_recipe(
    State(st): State<AppState>,
    Path(recipe_id): Path<String>,
) -> ApiResult<Value> {
    let deleted = st
        .controller
        .store
        .delete_recipe(&recipe_id)
        .map_err(internal)?;
    Ok(Json(json!({ "deleted": deleted })))
}

#[derive(Debug, Deserialize)]
struct ApplyRecipeBody {
    room_id: String,
    #[serde(default)]
    enable_climate_follow: bool,
}

async fn apply_recipe_to_room(
    State(st): State<AppState>,
    Path(recipe_id): Path<String>,
    Json(body): Json<ApplyRecipeBody>,
) -> ApiResult<Value> {
    let Some(recipe) = st
        .controller
        .store
        .get_recipe(&recipe_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Strain recipe not found"));
    };
    let Some(mut room) = st
        .controller
        .store
        .get_room(&body.room_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };

    // Convert recipe stages into room's GrowPlan
    let plan = GrowPlan {
        id: format!("plan-{}", room.id),
        room_id: room.id.clone(),
        name: format!("{} · {}", recipe.strain, recipe.athena_line),
        substrate: recipe.substrate,
        armed: true,
        stages: recipe
            .stages
            .iter()
            .map(|s| GrowPlanStage {
                name: s.name.clone(),
                start_day: s.start_day,
                end_day: s.end_day,
                steering: s.steering_mode,
                p1_target: s.p1_target_vwc,
                p2_threshold: s.p2_threshold_vwc,
                dryback_target: s.dryback_target_pct,
                ec_target_p2: s.pore_ec_target,
                p2_shot_size: s.p2_shot_size_pct,
            })
            .collect(),
        updated_at: Utc::now(),
    };
    st.controller.store.upsert_plan(&plan).map_err(internal)?;

    // Align room metadata & active day stage
    room.substrate = recipe.substrate;
    room.grow_total_days = recipe.total_days;
    room.climate.follow_recipe_id = Some(recipe.id.clone());
    if body.enable_climate_follow {
        room.climate.enabled = true;
    }

    let current_stage = recipe
        .stages
        .iter()
        .find(|s| room.grow_day >= s.start_day && room.grow_day <= s.end_day)
        .or_else(|| recipe.stages.first());

    let mut zones = st.controller.store.list_zones(&room.id).map_err(internal)?;
    if let Some(stage) = current_stage {
        room.grow_stage = stage.name.clone();
        room.steering_mode = stage.steering_mode;
        room.lights_on_hour = stage.lights_on_hour as f64;
        room.lights_off_hour = stage.lights_off_hour as f64;
        room.climate.target_temp_c = stage.day_temp_c;
        room.climate.target_rh_pct = stage.day_rh_pct;
        room.climate.target_vpd_kpa = stage.day_vpd_kpa;
        room.climate.target_co2_ppm = stage.day_co2_ppm;
        room.climate.target_ppfd = stage.target_ppfd;

        for z in &mut zones {
            let before = serde_json::to_string(&z.params).unwrap_or_default();
            z.params.p1_target = stage.p1_target_vwc;
            z.params.p2_threshold = stage.p2_threshold_vwc;
            z.params.dryback_target = stage.dryback_target_pct;
            z.params.ec_target_p2 = stage.pore_ec_target;
            z.params.p2_shot_size = stage.p2_shot_size_pct;
            z.params = validate_params(&z.params).params;
            st.controller.store.upsert_zone(z).map_err(internal)?;
            let _ = st.controller.store.record_change(&ChangeLogEntry {
                id: Uuid::new_v4().to_string(),
                room_id: Some(room.id.clone()),
                zone_id: Some(z.id),
                actor: "strain-recipe".into(),
                summary: format!("Applied {} ({}) to {}", recipe.strain, stage.name, z.name),
                entity_type: "zone_params".into(),
                before_json: before,
                after_json: serde_json::to_string(&z.params).unwrap_or_default(),
                reverted: false,
                created_at: Utc::now(),
            });
        }
    }

    let _ = climate::tick_room_climate(
        &st.controller.store,
        st.controller.backend.as_ref(),
        &mut room,
        Utc::now(),
        0.0,
    )
    .await;
    st.controller.store.upsert_room(&room).map_err(internal)?;

    Ok(Json(json!({
        "room": room,
        "plan": plan,
        "zones_updated": zones.len()
    })))
}

// ---- Room Climate Control & Home Assistant Auto-Discovery ----

#[derive(Debug, Deserialize)]
struct PatchClimateBody {
    climate: Option<ClimateControlConfig>,
    hardware: Option<HardwareMapping>,
}

async fn patch_room_climate(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<PatchClimateBody>,
) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    if let Some(c) = body.climate {
        room.climate = c;
    }
    if let Some(h) = body.hardware {
        room.hardware = h;
    }
    let _ = climate::tick_room_climate(
        &st.controller.store,
        st.controller.backend.as_ref(),
        &mut room,
        Utc::now(),
        0.0,
    )
    .await;
    st.controller.store.upsert_room(&room).map_err(internal)?;
    Ok(Json(json!({ "room": room })))
}

async fn send_climate_command(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(cmd): Json<climate::ManualClimateCommand>,
) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    climate::apply_manual_climate_command(st.controller.backend.as_ref(), &mut room, &cmd)
        .await
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    st.controller.store.upsert_room(&room).map_err(internal)?;
    Ok(Json(json!({ "room": room })))
}

#[derive(Debug, Deserialize)]
struct DiscoverClimateBody {
    room_hint: Option<String>,
    #[serde(default)]
    apply: bool,
}

async fn discover_room_climate(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<DiscoverClimateBody>,
) -> ApiResult<Value> {
    let Some(mut room) = st.controller.store.get_room(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let hint = body.room_hint.unwrap_or_else(|| room.name.clone());
    let report = climate::discover_ha_climate_entities(
        st.controller.backend.as_ref(),
        &room.hardware,
        &hint,
    )
    .await
    .map_err(internal)?;

    if body.apply {
        room.hardware = report.suggested.clone();
        let _ = climate::tick_room_climate(
            &st.controller.store,
            st.controller.backend.as_ref(),
            &mut room,
            Utc::now(),
            0.0,
        )
        .await;
        st.controller.store.upsert_room(&room).map_err(internal)?;
    }
    Ok(Json(json!({
        "report": report,
        "applied": body.apply,
        "room": room
    })))
}

async fn ws_handler(ws: WebSocketUpgrade, State(st): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, st))
}

async fn handle_socket(mut socket: WebSocket, st: AppState) {
    let mut rx = st.controller.subscribe();
    let _ = socket
        .send(Message::Text(
            json!({ "type": "connected", "demo_mode": st.controller.backend.is_demo() })
                .to_string()
                .into(),
        ))
        .await;

    loop {
        tokio::select! {
            ev = rx.recv() => {
                match ev {
                    Ok(event) => {
                        if let Ok(txt) = serde_json::to_string(&event)
                            && socket.send(Message::Text(txt.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            msg = socket.next() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(p))) => {
                        let _ = socket.send(Message::Pong(p)).await;
                    }
                    _ => {}
                }
            }
        }
    }
}
