//! The dashboard's API. Every write changes only the fields it owns, on the row as it is now, and
//! nothing here moves a room's equipment unless that room is live.
use crate::auth::{self, Auth};
use crate::import::{PythonToday, blank_room, blank_zone, python_today};
use crate::valid::{self, bad, number, whole, words};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use crop_steering_controller::mapping::Refused;
use crop_steering_controller::{Controller, ai, calibrated, climate, manifold, safety};
use crop_steering_engine::{
    Quantity, SteeringMode, SubstrateProfile, TimerProgram, TwinSampleInput, ZoneHealthRadar,
    ZoneParams, analyze_dryback, analyze_zone_radar, compute_two_point_calibration,
    error_code_catalog, evaluate_catch_test, project_intents, simulate_what_if,
    system_safety_status, to_canonical, validate_params, validate_program,
};
use crop_steering_ha::HardwareBackend;
use crop_steering_ha::client::{HomeAssistantClient, valid_entity_id};
use crop_steering_ha::recipes_seed::{build_stage_hourly_profile, ensure_default_recipes_seeded};
use crop_steering_ha::simulator::seed_demo_data;
use crop_steering_store::models::{
    AiPowers, AlertRule, ChangeLogEntry, ClimateControlConfig, ControlMode, DosingPump,
    DosingPumpSetup, GrowPlan, GrowPlanStage, GrowRun, IrrigationMode, ManifoldConfig, RecipeStage,
    Room, RoomBundle, RoomOptions, RoomType, SpotCheckRecord, StrainRecipe, Zone, ZoneProbeMapping,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

const WATCHDOG_BLUEPRINT_YAML: &str =
    include_str!("../../../ha-blueprint/crop_steering_watchdog.yaml");

#[derive(Clone)]
pub struct AppState {
    pub controller: Controller,
    pub client: Option<Arc<HomeAssistantClient>>,
}

impl AppState {
    fn room(&self, id: &str) -> Result<Room, Denied> {
        self.controller
            .store
            .get_room(id)
            .map_err(internal)?
            .ok_or_else(|| err_resp(StatusCode::NOT_FOUND, "Room not found"))
    }

    fn zone(&self, room_id: &str, zone_id: u32) -> Result<Zone, Denied> {
        self.controller
            .store
            .get_zone(room_id, zone_id)
            .map_err(internal)?
            .ok_or_else(|| err_resp(StatusCode::NOT_FOUND, "Zone not found"))
    }

    fn edit_room(&self, id: &str, f: impl FnOnce(&mut Room)) -> Result<Room, Denied> {
        self.room(id)?;
        self.controller.store.update_room(id, f).map_err(internal)
    }

    fn edit_zone(&self, room_id: &str, id: u32, f: impl FnOnce(&mut Zone)) -> Result<Zone, Denied> {
        self.zone(room_id, id)?;
        self.controller
            .store
            .update_zone(room_id, id, f)
            .map_err(internal)
    }

    /// The room with settings of the caller's, and the entities it named mapped as it said.
    fn map_room(
        &self,
        room: &Room,
        hardware: Option<serde_json::Map<String, Value>>,
        f: impl FnOnce(&mut Room),
    ) -> Result<Room, Denied> {
        let saw = room.hardware.clone();
        let hardware = hardware
            .map(|h| valid::patched(&saw, h).map(|new| (saw, new)))
            .transpose()?;
        (self.controller.edit_room(&room.id, hardware, f)).map_err(refused)
    }

    fn client(&self) -> Result<&HomeAssistantClient, Denied> {
        self.client
            .as_deref()
            .ok_or_else(|| err_resp(StatusCode::CONFLICT, "Not connected to Home Assistant"))
    }

    /// The room, if its equipment is this controller's to move.
    fn live_room(&self, id: &str) -> Result<Room, Denied> {
        let room = self.room(id)?;
        if self.controller.backend.is_shadow() {
            return Err(err_resp(
                StatusCode::CONFLICT,
                "This server runs in shadow: it moves no equipment",
            ));
        }
        if room.control_mode != ControlMode::Live {
            return Err(err_resp(
                StatusCode::CONFLICT,
                format!(
                    "{} is in shadow: its equipment belongs to another controller",
                    room.name
                ),
            ));
        }
        Ok(room)
    }

    #[allow(clippy::too_many_arguments)]
    fn log_change<T: Serialize>(
        &self,
        room_id: &str,
        zone_id: Option<u32>,
        actor: &str,
        entity_type: &str,
        summary: String,
        before: &T,
        after: &T,
    ) -> Result<(), Denied> {
        let text = |v: &T| serde_json::to_string(v).map_err(|e| internal(e.into()));
        self.controller
            .store
            .record_change(&ChangeLogEntry {
                id: Uuid::new_v4().to_string(),
                room_id: Some(room_id.to_string()),
                zone_id,
                actor: actor.into(),
                summary,
                entity_type: entity_type.into(),
                before_json: text(before)?,
                after_json: text(after)?,
                reverted: false,
                created_at: Utc::now(),
            })
            .map_err(internal)
    }
}

type Denied = valid::Denied;
type ApiResult<T> = Result<Json<T>, Denied>;

/// Runs a hardware action to its end even when the browser that asked goes away: dropped halfway,
/// it would leave a valve open.
async fn to_the_end<T: Send + 'static>(
    work: impl Future<Output = anyhow::Result<T>> + Send + 'static,
) -> Result<T, Denied> {
    match tokio::spawn(work).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(bad(e.to_string())),
        Err(e) => Err(internal(e.into())),
    }
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> Denied {
    (status, Json(json!({ "error": msg.into() })))
}

/// A mapping that is refused says why; anything else is an error of the server.
fn refused(e: anyhow::Error) -> Denied {
    match e.downcast_ref::<Refused>() {
        Some(why) => err_resp(StatusCode::CONFLICT, why.to_string()),
        None => internal(e),
    }
}

/// The detail goes to the log; a caller gets no paths, addresses or queries.
fn internal(e: anyhow::Error) -> Denied {
    tracing::error!(error = %format!("{e:#}"), "API request failed");
    err_resp(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Internal error: see the server log",
    )
}

/// The whole web server: the API behind `auth`, a bare health answer, and the dashboard's files.
pub fn app(state: AppState, auth: Auth) -> Router {
    let open = Router::new()
        .route("/api/health", get(health))
        .with_state(state.clone())
        .merge(
            Router::new()
                .route("/api/login", post(auth::login))
                .with_state(auth.clone()),
        );
    router(state)
        .layer(axum::middleware::from_fn_with_state(auth, auth::guard))
        .merge(open)
        .fallback(crate::assets::static_handler)
}

fn router(state: AppState) -> Router {
    let demo = Router::new()
        .route("/api/rooms/{room_id}/manifold/leak", post(set_sump_leak))
        .route("/api/demo/step", post(demo_step))
        .route(
            "/api/demo/toggle-lights/{room_id}",
            post(demo_toggle_lights),
        )
        .route("/api/demo/reset", post(demo_reset));
    let routes = Router::new()
        .route("/api/status", get(status))
        .route("/api/overview", get(overview))
        .route("/api/rooms", post(create_room))
        .route(
            "/api/rooms/{room_id}",
            get(get_room_bundle).patch(patch_room),
        )
        .route("/api/rooms/{room_id}/control-mode", post(set_control_mode))
        .route("/api/rooms/{room_id}/decisions", get(list_decisions))
        .route("/api/rooms/{room_id}/runoff", get(room_runoff))
        .route("/api/rooms/{room_id}/history", get(sensor_history))
        .route("/api/rooms/{room_id}/compare", get(compare_room))
        .route("/api/import/python", post(import_python))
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
        .route(
            "/api/rooms/{room_id}/timers/{timer_id}",
            delete(delete_timer),
        )
        .route(
            "/api/rooms/{room_id}/timers/projected",
            get(projected_timers),
        )
        .route("/api/rooms/{room_id}/plan", put(upsert_plan))
        .route(
            "/api/rooms/{room_id}/plan/apply-stage",
            post(apply_plan_stage),
        )
        .route("/api/rooms/{room_id}/dosing", post(create_pump))
        .route(
            "/api/rooms/{room_id}/dosing/{pump_id}",
            put(update_pump).delete(remove_pump),
        )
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
        .route(
            "/api/alert-rules",
            get(list_alert_rules).post(upsert_alert_rule),
        )
        .route("/api/alert-rules/{rule_id}", delete(delete_alert_rule))
        .route("/api/error-codes", get(list_error_codes))
        .route("/api/changes", get(list_changes))
        .route("/api/changes/{change_id}/revert", post(revert_change))
        .route("/api/settings", get(get_settings).put(save_settings))
        .route("/api/ha/entities", get(search_ha_entities))
        .route("/api/ha/test", post(test_ha_connection))
        .route("/api/ha/blueprint", get(get_watchdog_blueprint))
        .route("/api/ws", get(ws_handler));
    // Simulated leaks, time travel and a full reset do not exist on a real install.
    let routes = if state.controller.backend.is_demo() {
        routes.merge(demo)
    } else {
        routes
    };
    routes.with_state(state)
}

/// Open to all, so it says only that the server answers. Home Assistant being down is not a reason
/// to restart it.
async fn health(State(st): State<AppState>) -> ApiResult<Value> {
    st.controller.store.room_ids().map_err(internal)?;
    Ok(Json(
        json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION") }),
    ))
}

async fn status(State(st): State<AppState>) -> ApiResult<Value> {
    let backend = &st.controller.backend;
    let (connected, problem) = match backend.health_check().await {
        Ok(true) => (true, None),
        Ok(false) => (
            false,
            Some("Home Assistant refused the access token".to_string()),
        ),
        Err(e) => (false, Some(e.to_string())),
    };
    Ok(Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "demo_mode": backend.is_demo(),
        "shadow": backend.is_shadow(),
        "backend_connected": connected,
        "backend_problem": problem,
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
        let timers = st
            .controller
            .store
            .list_timers(&room.id)
            .map_err(internal)?;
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
        "shadow": st.controller.backend.is_shadow(),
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
    timezone: Option<String>,
}

async fn create_room(
    State(st): State<AppState>,
    Json(body): Json<CreateRoomBody>,
) -> ApiResult<Value> {
    let name = words("name", &body.name, 60)?;
    let count = whole("zones", body.zones, 1, 24)?;
    let on = number(
        "lights_on_hour",
        body.lights_on_hour.unwrap_or(6.0),
        0.0,
        24.0,
    )?;
    let off = number(
        "lights_off_hour",
        body.lights_off_hour.unwrap_or(18.0),
        0.0,
        24.0,
    )?;
    let slug: String = name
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
    let store = &st.controller.store;
    if store.get_room(&room_id).map_err(internal)?.is_some() {
        return Err(err_resp(
            StatusCode::CONFLICT,
            "A room with this name exists",
        ));
    }
    let mut room = blank_room(&room_id, &name);
    room.substrate = body.substrate;
    room.lights_on_hour = on;
    room.lights_off_hour = off;
    if let Some(tz) = body.timezone {
        room.timezone = zone_name(&tz)?;
    }
    store.upsert_room(&room).map_err(internal)?;
    for zid in 1..=count {
        let zone = blank_zone(
            &room_id,
            zid,
            &format!("Zone {zid}"),
            body.substrate.default_params(),
        );
        store.upsert_zone(&zone).map_err(internal)?;
    }
    Ok(Json(json!({ "room": room, "zones_created": count })))
}

fn zone_name(tz: &str) -> Result<String, Denied> {
    let tz = tz.trim();
    tz.parse::<chrono_tz::Tz>()
        .map(|_| tz.to_string())
        .map_err(|_| {
            bad(format!(
                "{tz:?} is not a time zone name, like Europe/London"
            ))
        })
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
    let room = st.room(&room_id)?;
    let existing = st.controller.store.list_zones(&room_id).map_err(internal)?;
    let next_id = existing.iter().map(|z| z.id).max().unwrap_or(0) + 1;
    whole("zones", next_id, 1, 24)?;
    let mut zone = blank_zone(
        &room_id,
        next_id,
        &words("name", &body.name, 60)?,
        room.substrate.default_params(),
    );
    if let Some(n) = body.plant_count {
        zone.plant_count = whole("plant_count", n, 1, 10_000)?;
    }
    if let Some(l) = body.substrate_l_per_plant {
        zone.substrate_l_per_plant = number("substrate_l_per_plant", l, 0.1, 500.0)?;
    }
    zone.valve_entity = body.valve_entity;
    let zone = valid::block(zone)?;
    let zone = (st.controller.edit_zone(&zone, |_| {})).map_err(refused)?;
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
    let timers = st
        .controller
        .store
        .list_timers(&room_id)
        .map_err(internal)?;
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
    timezone: Option<String>,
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
    /// Only the entities named here change; null takes one off.
    hardware: Option<serde_json::Map<String, Value>>,
    options: Option<RoomOptions>,
}

async fn patch_room(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(mut b): Json<PatchRoomBody>,
) -> ApiResult<Value> {
    let now = st.room(&room_id)?;
    if let Some(v) = &b.name {
        b.name = Some(words("name", v, 60)?);
    }
    if let Some(v) = &b.timezone {
        b.timezone = Some(zone_name(v)?);
    }
    for (name, v, lo, hi) in [
        ("lights_on_hour", b.lights_on_hour, 0.0, 24.0),
        ("lights_off_hour", b.lights_off_hour, 0.0, 24.0),
        ("max_shot_duration_s", b.max_shot_duration_s, 5.0, 3600.0),
        ("pump_prime_s", b.pump_prime_s, 0.0, 30.0),
        ("main_line_lead_s", b.main_line_lead_s, 0.0, 30.0),
        ("feed_ph_min", b.feed_ph_min, 0.0, 14.0),
        ("feed_ph_max", b.feed_ph_max, 0.0, 14.0),
        ("feed_ec_min", b.feed_ec_min, 0.0, 20.0),
        ("feed_ec_max", b.feed_ec_max, 0.0, 20.0),
        ("tank_min_pct", b.tank_min_pct, 0.0, 95.0),
    ] {
        if let Some(v) = v {
            number(name, v, lo, hi)?;
        }
    }
    for (name, lo, hi) in [
        (
            "pH",
            b.feed_ph_min.unwrap_or(now.feed_ph_min),
            b.feed_ph_max.unwrap_or(now.feed_ph_max),
        ),
        (
            "EC",
            b.feed_ec_min.unwrap_or(now.feed_ec_min),
            b.feed_ec_max.unwrap_or(now.feed_ec_max),
        ),
    ] {
        // 0 is "no upper limit".
        if hi > 0.0 && lo > hi {
            return Err(bad(format!("The lowest feed {name} is over the highest")));
        }
    }
    if let Some(day) = b.grow_day {
        whole("grow_day", day, 0, 1000)?;
    }
    if let Some(targets) = &b.notify_targets
        && targets.iter().any(|t| !notify_target(t))
    {
        return Err(bad(
            "notify_targets: each must read like notify.my_phone or script.my_alert",
        ));
    }
    if let Some(o) = &b.options {
        check_options(o)?;
    }
    let manifold = b.manifold.map(valid::block).transpose()?;
    let room = st.map_room(&now, b.hardware, |room| {
        macro_rules! take {
            ($($field:ident),*) => { $(if let Some(v) = b.$field { room.$field = v; })* };
        }
        take!(
            name,
            room_type,
            active,
            watering_enabled,
            substrate,
            steering_mode,
            grow_stage,
            grow_day,
            lights_on_hour,
            lights_off_hour,
            timezone,
            max_shot_duration_s,
            pump_prime_s,
            main_line_lead_s,
            feed_ph_min,
            feed_ph_max,
            feed_ec_min,
            feed_ec_max,
            tank_min_pct,
            notify_targets,
            options
        );
        if let Some(m) = manifold {
            room.manifold = m;
        }
    })?;
    st.controller.settings_saved(&room).map_err(internal)?;
    st.log_change(
        &room_id,
        None,
        "operator",
        "room",
        format!("Updated room {} settings", room.name),
        &now,
        &room,
    )?;
    Ok(Json(json!({ "room": room })))
}

fn notify_target(t: &str) -> bool {
    t.contains('.') && crop_steering_ha::client::alert_service(t).is_some()
}

fn check_options(o: &RoomOptions) -> Result<(), Denied> {
    for (name, v, lo, hi) in [
        ("feed_grace_min", o.feed_grace_min, 0.0, 720.0),
        ("blind_fallback_min", o.blind_fallback_min, 5.0, 720.0),
        ("sump_silent_hours", o.sump_silent_hours, 0.0, 48.0),
        ("sump_run_w", o.sump_run_w, 1.0, 5000.0),
        (
            "runoff_attribution_min",
            o.runoff_attribution_min,
            1.0,
            720.0,
        ),
        ("pump_deadhead_w", o.pump_deadhead_w, 0.0, 5000.0),
        (
            "sump_litres_per_run",
            o.sump_litres_per_run.unwrap_or(1.0),
            0.01,
            1000.0,
        ),
        (
            "sump_pump_flow_lpm",
            o.sump_pump_flow_lpm.unwrap_or(1.0),
            0.01,
            1000.0,
        ),
    ] {
        number(name, v, lo, hi)?;
    }
    Ok(())
}

async fn stop_room(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
    st.room(&room_id)?;
    let (ctl, id) = (st.controller.clone(), room_id.clone());
    let room = to_the_end(async move { ctl.stop_all(&id).await }).await?;
    Ok(Json(json!({ "room": room, "stopped": true })))
}

#[derive(Debug, Deserialize)]
struct ControlModeBody {
    mode: ControlMode,
    /// The room's name, typed by the person taking it live.
    confirm: Option<String>,
    /// Said by a person where no switch shows it: nothing else waters this room now.
    #[serde(default)]
    other_controller_is_off: bool,
    /// Said by a person: what the Python system did for this room and this one does not may go.
    #[serde(default)]
    accept_missing: bool,
}

async fn set_control_mode(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<ControlModeBody>,
) -> ApiResult<Value> {
    let before = st.room(&room_id)?;
    if body.mode == before.control_mode {
        return Ok(Json(json!({ "room": before })));
    }
    let mut python = PythonToday::default();
    if body.mode == ControlMode::Live {
        ready_to_go_live(&st, &before, &body).await?;
        python = python_day(&st, &before).await?;
        if !python.unported.is_empty() && !body.accept_missing {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": format!(
                        "The Python system does this for {} and this one does not. Accept it to go live: {}",
                        before.name,
                        python.unported.join("; ")
                    ),
                    "code": "unported",
                    "missing": python.unported,
                })),
            ));
        }
    }
    let (ctl, id, name) = (st.controller.clone(), room_id.clone(), before.name.clone());
    let mode = body.mode;
    let today = python.zones;
    let room = to_the_end(async move {
        match mode {
            ControlMode::Live => ctl.take_over(&id, &name, &today).await,
            ControlMode::Shadow => ctl.set_control_mode(&id, mode, &name).await,
        }
    })
    .await?;
    let word = match body.mode {
        ControlMode::Live => "LIVE",
        ControlMode::Shadow => "shadow",
    };
    st.log_change(
        &room_id,
        None,
        "operator",
        "control_mode",
        format!("{} is now {word}", room.name),
        &before.control_mode,
        &room.control_mode,
    )?;
    if !python.unported.is_empty() {
        let words = format!("Accepted for {}: {}", room.name, python.unported.join("; "));
        st.log_change(
            &room_id,
            None,
            "operator",
            "control_mode",
            words,
            &python.unported,
            &Vec::new(),
        )?;
        st.edit_room(&room_id, |r| r.runtime.unported.clear())?;
    }
    // Their day here is the one this controller imagined.
    Ok(Json(
        json!({ "room": st.room(&room_id)?, "day_not_read": python.unread }),
    ))
}

/// What the Python system did in this room today, as Home Assistant shows it now. Without its room there,
/// what the import found stands.
async fn python_day(st: &AppState, room: &Room) -> Result<PythonToday, Denied> {
    let found = match &st.client {
        Some(ha) => {
            let states = ha.all_states_raw().await;
            let states = states
                .map_err(|_| err_resp(StatusCode::CONFLICT, "Home Assistant is not answering"))?;
            let zones = st.controller.store.list_zones(&room.id).map_err(internal)?;
            python_today(&states, room, &zones, Utc::now())
        }
        None => None,
    };
    Ok(found.unwrap_or_else(|| PythonToday {
        unported: room.runtime.unported.clone(),
        ..Default::default()
    }))
}

/// Two controllers on one pump is the accident to prevent, so everything here must be known.
async fn ready_to_go_live(
    st: &AppState,
    room: &Room,
    body: &ControlModeBody,
) -> Result<(), Denied> {
    let no = |msg: String| Err(err_resp(StatusCode::CONFLICT, msg));
    if st.controller.backend.is_shadow() {
        return no("This server was started with --shadow: no room can go live".into());
    }
    if body.confirm.as_deref().map(str::trim) != Some(room.name.trim()) {
        return Err(bad("Type the room's name to take it live"));
    }
    if let Some(fault) = &room.hardware_fault_latch {
        return no(format!("Clear the room's fault first: {fault}"));
    }
    if let Err(e) = room.tz() {
        return no(e);
    }
    let zones = st.controller.store.list_zones(&room.id).map_err(internal)?;
    let enabled: Vec<&Zone> = zones.iter().filter(|z| z.enabled).collect();
    if enabled.is_empty() {
        return no("The room has no enabled zone".into());
    }
    for z in enabled {
        if z.valve_entity.is_none() {
            return no(format!("{} has no valve mapped", z.name));
        }
        if !(z.flow_lps() > 0.0 && z.total_substrate_l() > 0.0) {
            return no(format!(
                "{}: set its plants, drippers, dripper flow and substrate",
                z.name
            ));
        }
    }
    if room.hardware.pump_entity.is_none() && room.hardware.main_line_entity.is_none() {
        return no("The room has no pump or mainline mapped".into());
    }
    match &room.hardware.other_controller_switch_entity {
        Some(entity) => match st.controller.backend.read_entity(entity).await {
            Ok(Some(s)) if s.is_on() == Some(false) => {}
            Ok(Some(s)) => {
                return no(format!(
                    "The other controller's switch {entity} reads {}: turn it off first",
                    s.state
                ));
            }
            Ok(None) => {
                return no(format!(
                    "The other controller's switch {entity} does not exist"
                ));
            }
            Err(e) => {
                return no(format!(
                    "The other controller's switch could not be read: {e}"
                ));
            }
        },
        None if !body.other_controller_is_off => {
            return no(
                "Confirm that no other controller waters this room, or map its switch".into(),
            );
        }
        None => {}
    }
    match st.controller.backend.health_check().await {
        Ok(true) => Ok(()),
        _ => no("Home Assistant is not answering".into()),
    }
}

async fn clear_fault(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
    let before = st.room(&room_id)?.hardware_fault_latch;
    let room = st.edit_room(&room_id, |r| r.hardware_fault_latch = None)?;
    if let Some(fault) = &before {
        st.log_change(
            &room_id,
            None,
            "operator",
            "fault",
            format!("Cleared the fault: {fault}"),
            &before,
            &None,
        )?;
    }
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
    let before = st.room(&room_id)?.ai_powers;
    let room = st.edit_room(&room_id, |r| r.ai_powers = powers)?;
    st.log_change(
        &room_id,
        None,
        "operator",
        "room",
        format!("Updated AI Control powers for {}", room.name),
        &before,
        &room.ai_powers,
    )?;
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
    if body.question.trim().is_empty() || body.question.len() > 4000 {
        return Err(bad("Ask a question of up to 4000 characters"));
    }
    st.room(&room_id)?;
    let answer = st
        .controller
        .ask_ai(&room_id, body.question.trim())
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "answer": answer })))
}

async fn ai_resume(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
    let room = st.edit_room(&room_id, |r| r.ai_paused_until = None)?;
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
    st.room(&room_id)?;
    let ec = match body.probe.as_str() {
        "ec" => true,
        "ph" => false,
        _ => return Err(bad("probe must be ph or ec")),
    };
    let hi = if ec { 20.0 } else { 14.0 };
    for v in [
        body.low_reference,
        body.low_measured,
        body.high_reference,
        body.high_measured,
    ] {
        number("Each reading", v, 0.0, hi)?;
    }
    let cal = compute_two_point_calibration(
        body.low_reference,
        body.low_measured,
        body.high_reference,
        body.high_measured,
    );
    if cal.valid {
        let saved = cal.clone();
        st.edit_room(&room_id, |r| {
            if ec {
                r.feed_ec_cal = Some(saved);
            } else {
                r.feed_ph_cal = Some(saved);
            }
        })?;
    }
    Ok(Json(json!({ "calibration": cal, "saved": cal.valid })))
}

/// What a person sets on a dosing pump. A live dose is refused while a part it needs is empty.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PumpBody {
    name: String,
    #[serde(default)]
    product: String,
    power_entity: Option<String>,
    start_entity: Option<String>,
    volume_entity: Option<String>,
    dosing_entity: Option<String>,
    dosing_prefix: Option<String>,
    flow_entity: Option<String>,
    max_ml: Option<f64>,
    max_daily_ml: Option<f64>,
    restore_volume: bool,
    calibrated_ml_per_s: Option<f64>,
    calibrated_at: Option<DateTime<Utc>>,
    calibration_max_age_days: Option<u32>,
    recipe_role: Option<String>,
    #[serde(default)]
    target_ml_per_100l: f64,
    #[serde(default)]
    batch_ml: f64,
    #[serde(default)]
    stock_remaining_l: f64,
    #[serde(default)]
    stock_capacity_l: f64,
}

const PUMP_ROLES: [&str; 8] = [
    "balance", "core", "bloom", "grow", "fade", "cleanse", "ph_up", "ph_down",
];

/// The pump a person described. The controller checks it against the rest of the plumbing and dates it.
fn pump_from(body: PumpBody, before: Option<&DosingPump>) -> Result<DosingPump, Denied> {
    let named = |key: &str, id: Option<String>| -> Result<Option<String>, Denied> {
        let id = id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        match id {
            Some(id) if !valid_entity_id(&id) => {
                Err(bad(format!("{key}: {id:?} is not an entity")))
            }
            id => Ok(id),
        }
    };
    let some =
        |key: &str, v: Option<f64>, lo: f64, hi: f64| v.map(|v| number(key, v, lo, hi)).transpose();
    let role = body.recipe_role.filter(|r| !r.is_empty());
    if let Some(r) = &role
        && !PUMP_ROLES.contains(&r.as_str())
    {
        return Err(bad(format!(
            "recipe_role must be one of {}",
            PUMP_ROLES.join(", ")
        )));
    }
    let max_ml = some("max_ml", body.max_ml, 0.1, 20_000.0)?;
    let max_daily_ml = some("max_daily_ml", body.max_daily_ml, 0.1, 200_000.0)?;
    if let (Some(one), Some(day)) = (max_ml, max_daily_ml)
        && one > day
    {
        return Err(bad("max_ml is more than max_daily_ml"));
    }
    let product = body.product.trim();
    let prefix = body.dosing_prefix.filter(|p| !p.trim().is_empty());
    Ok(DosingPump {
        id: before.map_or_else(String::new, |p| p.id.clone()),
        room_id: before.map_or_else(String::new, |p| p.room_id.clone()),
        name: words("name", &body.name, 60)?,
        product: if product.is_empty() {
            String::new()
        } else {
            words("product", product, 60)?
        },
        volume_entity: named("volume_entity", body.volume_entity)?,
        start_entity: named("start_entity", body.start_entity)?,
        power_entity: named("power_entity", body.power_entity)?,
        prime_active: before.is_some_and(|p| p.prime_active),
        recipe_role: role,
        batch_ml: number("batch_ml", body.batch_ml, 0.0, 20_000.0)?,
        // 0 is "never measured": a dose is refused on it.
        calibrated_ml_per_s: some("calibrated_ml_per_s", body.calibrated_ml_per_s, 0.0, 1000.0)?
            .unwrap_or(0.0),
        stock_remaining_l: number("stock_remaining_l", body.stock_remaining_l, 0.0, 10_000.0)?,
        stock_capacity_l: number("stock_capacity_l", body.stock_capacity_l, 0.0, 10_000.0)?,
        target_ml_per_100l: number("target_ml_per_100l", body.target_ml_per_100l, 0.0, 10_000.0)?,
        last_dose_at: before.and_then(|p| p.last_dose_at),
        setup: DosingPumpSetup {
            dosing_entity: named("dosing_entity", body.dosing_entity)?,
            dosing_prefix: prefix.map(|p| words("dosing_prefix", &p, 40)).transpose()?,
            flow_entity: named("flow_entity", body.flow_entity)?,
            max_ml,
            max_daily_ml,
            restore_volume: body.restore_volume,
            calibrated_at: body.calibrated_at,
            calibration_max_age_days: body
                .calibration_max_age_days
                .map(|d| whole("calibration_max_age_days", d, 1, 3650))
                .transpose()?,
        },
    })
}

fn find_pump(st: &AppState, room_id: &str, pump_id: &str) -> Result<DosingPump, Denied> {
    st.room(room_id)?;
    st.controller
        .store
        .list_dosing_pumps(room_id)
        .map_err(internal)?
        .into_iter()
        .find(|p| p.id == pump_id)
        .ok_or_else(|| err_resp(StatusCode::NOT_FOUND, "Pump not found"))
}

async fn create_pump(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<PumpBody>,
) -> ApiResult<Value> {
    st.room(&room_id)?;
    let pump = pump_from(body, None)?;
    let pump =
        (st.controller.upsert_dosing_pump(&room_id, pump)).map_err(|e| bad(e.to_string()))?;
    log_pump(&st, "Added", None, Some(&pump))?;
    Ok(Json(json!({ "pump": pump })))
}

async fn update_pump(
    State(st): State<AppState>,
    Path((room_id, pump_id)): Path<(String, String)>,
    Json(body): Json<PumpBody>,
) -> ApiResult<Value> {
    let before = find_pump(&st, &room_id, &pump_id)?;
    let pump = pump_from(body, Some(&before))?;
    let pump =
        (st.controller.upsert_dosing_pump(&room_id, pump)).map_err(|e| bad(e.to_string()))?;
    log_pump(&st, "Set up", Some(&before), Some(&pump))?;
    Ok(Json(json!({ "pump": pump })))
}

async fn remove_pump(
    State(st): State<AppState>,
    Path((room_id, pump_id)): Path<(String, String)>,
) -> ApiResult<Value> {
    let before = find_pump(&st, &room_id, &pump_id)?;
    (st.controller.remove_dosing_pump(&room_id, &pump_id)).map_err(|e| bad(e.to_string()))?;
    log_pump(&st, "Removed", Some(&before), None)?;
    Ok(Json(json!({ "ok": true })))
}

fn log_pump(
    st: &AppState,
    did: &str,
    before: Option<&DosingPump>,
    after: Option<&DosingPump>,
) -> Result<(), Denied> {
    let Some(pump) = after.or(before) else {
        return Ok(());
    };
    st.log_change(
        &pump.room_id,
        None,
        "operator",
        "dosing_pump",
        format!("{did} dosing pump {}", pump.name),
        &before,
        &after,
    )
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
    let ml = number("measured_ml", body.measured_ml, 0.0, 100_000.0)?;
    let seconds = number("run_seconds", body.run_seconds, 0.0, 3600.0)?;
    let before = find_pump(&st, &room_id, &pump_id)?;
    let pump = (st.controller)
        .calibrate_dosing_pump(&room_id, &pump_id, ml, seconds)
        .map_err(|e| bad(e.to_string()))?;
    log_pump(&st, "Calibrated", Some(&before), Some(&pump))?;
    let rate = pump.calibrated_ml_per_s;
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
    let before = st.zone(&room_id, zone_id)?.params;
    let checked = validate_params(&incoming);
    let params = checked.params;
    let zone = st.edit_zone(&room_id, zone_id, |z| z.params = params)?;
    st.log_change(
        &room_id,
        Some(zone_id),
        "operator",
        "zone_params",
        format!("Updated targets for {}", zone.name),
        &before,
        &zone.params,
    )?;
    Ok(Json(json!({ "zone": zone, "warnings": checked.warnings })))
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
    /// Not named: as it is. null: not mapped.
    #[serde(default, deserialize_with = "named_or_null")]
    valve_entity: Option<Value>,
    #[serde(default, deserialize_with = "named_or_null")]
    flush_valve_entity: Option<Value>,
    probes: Option<Vec<ProbeBody>>,
}

fn named_or_null<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Debug, Deserialize)]
struct ProbeBody {
    entity_id: String,
    kind: String,
    #[serde(default)]
    offset: f64,
}

async fn patch_zone_controls(
    State(st): State<AppState>,
    Path((room_id, zone_id)): Path<(String, u32)>,
    Json(mut b): Json<ZoneControlsBody>,
) -> ApiResult<Value> {
    let before = st.zone(&room_id, zone_id)?;
    if let Some(v) = &b.name {
        b.name = Some(words("name", v, 60)?);
    }
    if let Some(v) = b.plant_count {
        whole("plant_count", v, 1, 10_000)?;
    }
    if let Some(v) = b.drippers_per_plant {
        whole("drippers_per_plant", v, 1, 100)?;
    }
    if let Some(v) = b.substrate_l_per_plant {
        number("substrate_l_per_plant", v, 0.1, 500.0)?;
    }
    if let Some(v) = b.dripper_flow_lph {
        number("dripper_flow_lph", v, 0.1, 200.0)?;
    }
    let mut probes = None;
    if let Some(list) = b.probes {
        let mut kept = Vec::new();
        for p in list {
            if !["vwc", "ec", "temp"].contains(&p.kind.as_str()) {
                return Err(bad("A probe's kind must be vwc, ec or temp"));
            }
            number("A probe's offset", p.offset, -50.0, 50.0)?;
            // The readings of a probe that stays are kept.
            let old = before
                .probes
                .iter()
                .find(|o| o.entity_id == p.entity_id && o.kind == p.kind);
            kept.push(valid::block(match old {
                Some(old) => ZoneProbeMapping {
                    offset: p.offset,
                    ..old.clone()
                },
                None => ZoneProbeMapping {
                    entity_id: p.entity_id,
                    kind: p.kind,
                    offset: p.offset,
                    last_value: None,
                    healthy: false,
                    note: None,
                    recent_values: vec![],
                },
            })?);
        }
        probes = Some(kept);
    }
    let valve = valid::mapping("valve_entity", b.valve_entity.take())?;
    let flush = valid::mapping("flush_valve_entity", b.flush_valve_entity.take())?;
    let zone = st.controller.edit_zone(&before, |zone| {
        macro_rules! take {
            ($($field:ident),*) => { $(if let Some(v) = b.$field { zone.$field = v; })* };
        }
        take!(
            name,
            enabled,
            manual_override,
            irrigation_mode,
            plant_count,
            substrate_l_per_plant,
            drippers_per_plant,
            dripper_flow_lph
        );
        if let Some(v) = valve {
            zone.valve_entity = v;
        }
        if let Some(v) = flush {
            zone.flush_valve_entity = v;
        }
        if let Some(p) = probes {
            zone.probes = p;
        }
    });
    let zone = zone.map_err(refused)?;
    st.log_change(
        &room_id,
        Some(zone_id),
        "operator",
        "zone_hardware",
        format!("Updated {} controls", zone.name),
        &before,
        &zone,
    )?;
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
    let room = st.live_room(&room_id)?;
    number(
        "duration_s",
        body.duration_s as f64,
        1.0,
        room.max_shot_duration_s.max(1.0),
    )?;
    let ctl = st.controller.clone();
    let shot =
        to_the_end(async move { ctl.run_test_shot(&room_id, zone_id, body.duration_s).await })
            .await?;
    Ok(Json(json!({ "shot": shot })))
}

async fn upsert_timer(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(mut program): Json<TimerProgram>,
) -> ApiResult<Value> {
    let room = st.room(&room_id)?;
    program.room_id = room_id;
    if program.id.trim().is_empty() {
        program.id = format!("timer-{}", Uuid::new_v4());
    }
    // An id is unique across rooms, so one room's save could take over another's timer.
    for other in st.controller.store.room_ids().map_err(internal)? {
        if other != room.id
            && st
                .controller
                .store
                .list_timers(&other)
                .map_err(internal)?
                .iter()
                .any(|t| t.id == program.id)
        {
            return Err(err_resp(
                StatusCode::CONFLICT,
                "This timer belongs to another room",
            ));
        }
    }
    let clean = validate_program(&program, Some((room.lights_on_hour, room.lights_off_hour)))
        .map_err(|e| bad(e.to_string()))?;
    number(
        "duration_s",
        clean.duration_s,
        1.0,
        room.max_shot_duration_s.max(1.0),
    )?;
    let zones = st.controller.store.list_zones(&room.id).map_err(internal)?;
    if let Some(id) = clean
        .zones
        .iter()
        .find(|id| !zones.iter().any(|z| z.id == **id))
    {
        return Err(bad(format!("There is no zone {id} in this room")));
    }
    st.controller.store.upsert_timer(&clean).map_err(internal)?;
    Ok(Json(json!({ "timer": clean })))
}

async fn delete_timer(
    State(st): State<AppState>,
    Path((room_id, timer_id)): Path<(String, String)>,
) -> ApiResult<Value> {
    let store = &st.controller.store;
    if !store
        .list_timers(&room_id)
        .map_err(internal)?
        .iter()
        .any(|t| t.id == timer_id)
    {
        return Err(err_resp(StatusCode::NOT_FOUND, "Timer not found"));
    }
    let deleted = store.delete_timer(&timer_id).map_err(internal)?;
    Ok(Json(json!({ "deleted": deleted })))
}

async fn projected_timers(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
) -> ApiResult<Value> {
    let room = st.room(&room_id)?;
    let tz = room.tz().map_err(bad)?;
    let timers = st
        .controller
        .store
        .list_timers(&room_id)
        .map_err(internal)?;
    let now = Utc::now();
    let end = now + Duration::hours(24);
    let mut intents = Vec::new();
    let mut problems = Vec::new();
    for t in &timers {
        match project_intents(t, (room.lights_on_hour, room.lights_off_hour), tz, now, end) {
            Ok(mut list) => intents.append(&mut list),
            Err(e) => problems.push(format!("{}: {e}", t.id)),
        }
    }
    intents.sort_by_key(|i| (i.at, i.zone_id));
    Ok(Json(json!({ "intents": intents, "problems": problems })))
}

async fn upsert_plan(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(mut plan): Json<GrowPlan>,
) -> ApiResult<Value> {
    st.room(&room_id)?;
    for stage in &plan.stages {
        if stage.start_day > stage.end_day {
            return Err(bad(format!("Stage {} ends before it starts", stage.name)));
        }
        check_stage(stage)?;
    }
    plan.room_id = room_id;
    plan.updated_at = Utc::now();
    if plan.id.trim().is_empty() {
        plan.id = format!("plan-{}", Uuid::new_v4());
    }
    st.controller.store.upsert_plan(&plan).map_err(internal)?;
    Ok(Json(json!({ "plan": plan })))
}

fn stage_params(p: &mut ZoneParams, stage: &GrowPlanStage) {
    p.p1_target = stage.p1_target;
    p.p2_threshold = stage.p2_threshold;
    p.dryback_target = stage.dryback_target;
    p.ec_target_p2 = stage.ec_target_p2;
    p.p2_shot_size = stage.p2_shot_size;
}

/// A plan is applied with nobody watching, so its numbers are refused here, not clamped there.
fn check_stage(stage: &GrowPlanStage) -> Result<(), Denied> {
    let mut p = ZoneParams::default();
    stage_params(&mut p, stage);
    match validate_params(&p).warnings.first() {
        Some(w) => Err(bad(format!("Stage {}: {w}", stage.name))),
        None => Ok(()),
    }
}

fn apply_stage(
    st: &AppState,
    room_id: &str,
    stage: &GrowPlanStage,
    actor: &str,
    what: &str,
) -> Result<usize, Denied> {
    let zones = st.controller.store.list_zones(room_id).map_err(internal)?;
    for z in &zones {
        let new = st.edit_zone(room_id, z.id, |z| {
            stage_params(&mut z.params, stage);
            z.params = validate_params(&z.params).params;
        })?;
        st.log_change(
            room_id,
            Some(z.id),
            actor,
            "zone_params",
            format!("Applied {what} to {}", z.name),
            &z.params,
            &new.params,
        )?;
    }
    Ok(zones.len())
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
    st.room(&room_id)?;
    let Some(plan) = st.controller.store.get_plan(&room_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "No grow plan found"));
    };
    let Some(stage) = plan.stages.iter().find(|s| s.name == body.stage_name) else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Stage not found"));
    };
    let room = st.edit_room(&room_id, |r| {
        r.grow_stage = stage.name.clone();
        r.steering_mode = stage.steering;
    })?;
    let n = apply_stage(
        &st,
        &room_id,
        stage,
        "grow-plan",
        &format!("plan stage '{}'", stage.name),
    )?;
    Ok(Json(json!({ "room": room, "zones_updated": n })))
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
    st.live_room(&room_id)?;
    number("dose_ml", body.dose_ml, 0.1, 20_000.0)?;
    let ctl = st.controller.clone();
    let room = to_the_end(async move {
        ctl.run_dose(&room_id, &pump_id, body.dose_ml, body.bench_calibration)
            .await
    })
    .await?;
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
    st.live_room(&room_id)?;
    if let Some(s) = body.duration_s {
        whole("duration_s", s, 1, 3600)?;
    }
    let ctl = st.controller.clone();
    let action = body.action.clone();
    let room = to_the_end(async move {
        ctl.run_manifold_sequence(
            &room_id,
            &body.action,
            body.zone_id,
            body.duration_s,
            body.skip_fill,
        )
        .await
    })
    .await?;
    Ok(Json(json!({ "room": room, "action": action })))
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
    st.live_room(&room_id)?;
    let ctl = st.controller.clone();
    let room = to_the_end(async move {
        ctl.toggle_solenoid(&room_id, &body.solenoid, body.on, body.zone_id)
            .await
    })
    .await?;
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
    st.live_room(&room_id)?;
    if body.active && body.pump_id.is_none() {
        return Err(bad("Pick one pump to prime"));
    }
    let ctl = st.controller.clone();
    to_the_end(async move {
        ctl.set_pump_prime(&room_id, body.pump_id.as_deref(), body.active)
            .await
    })
    .await?;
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

async fn list_runs(State(st): State<AppState>, Query(q): Query<ShotsQuery>) -> ApiResult<Value> {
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
    let Some(room) = st
        .controller
        .store
        .get_room(&body.room_id)
        .map_err(internal)?
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Room not found"));
    };
    let zones = st
        .controller
        .store
        .list_zones(&body.room_id)
        .map_err(internal)?;
    let vwcs: Vec<f64> = zones.iter().filter_map(|z| z.live.vwc).collect();
    let ecs: Vec<f64> = zones.iter().filter_map(|z| z.live.ec).collect();
    if vwcs.is_empty() || ecs.is_empty() {
        return Err(err_resp(
            StatusCode::CONFLICT,
            "A run needs moisture and EC readings, and this room has none now",
        ));
    }
    let dbs: Vec<f64> = zones
        .iter()
        .filter(|z| z.live.peak_vwc > 0.0)
        .map(|z| z.live.dryback_pct)
        .collect();
    let avg = |xs: &[f64]| {
        if xs.is_empty() {
            0.0
        } else {
            ((xs.iter().sum::<f64>() / xs.len() as f64) * 10.0).round() / 10.0
        }
    };
    let started_at = Utc::now() - Duration::days(room.grow_day as i64);
    // From the shot journal: today's water times the days would be a guess.
    let total_water: f64 = st
        .controller
        .store
        .list_shots(Some(&room.id), None, 100_000)
        .map_err(internal)?
        .iter()
        .filter(|s| s.at >= started_at && s.status != "held" && s.status != "failed")
        .map(|s| s.commanded_l)
        .sum();
    let reference_curve: Vec<(String, f64, f64)> = if let Some(first_zone) = zones.first() {
        st.controller
            .store
            .list_telemetry(&room.id, first_zone.id, 24)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|s| Some((s.at.format("%H:%M").to_string(), s.vwc?, s.ec?)))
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
        started_at,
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
            .filter_map(|s| Some((s.at.format("%H:%M").to_string(), s.vwc?, s.ec?)))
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

async fn room_radar(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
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

    let known =
        telemetry.iter().any(|t| t.vwc.is_some()) && telemetry.iter().any(|t| t.ec.is_some());
    let (samples, step_min): (Vec<TwinSampleInput>, f64) = if telemetry.len() >= 12 && known {
        let span_min = (telemetry[telemetry.len() - 1].at - telemetry[0].at)
            .num_minutes()
            .max(60) as f64;
        let step = (span_min / (telemetry.len() - 1) as f64).clamp(5.0, 60.0);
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
        let (Some(base_vwc), Some(base_ec)) = (zone.live.vwc, zone.live.ec) else {
            return Err(err_resp(
                StatusCode::CONFLICT,
                "A forecast needs this zone's moisture and EC, and they are not known yet",
            ));
        };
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

    // Without a feed probe: the middle of the band the operator set, and the answer says so.
    let assumed_feed_ec = room
        .env
        .feed_ec
        .is_none()
        .then_some((room.feed_ec_min + room.feed_ec_max) / 2.0);
    let result = simulate_what_if(
        &samples,
        &zone.params,
        &proposed,
        zone.total_substrate_l(),
        zone.flow_lps(),
        zone.plant_count,
        room.max_shot_duration_s,
        room.env.feed_ec.or(assumed_feed_ec).unwrap_or_default(),
        step_min,
    );

    Ok(Json(json!({
        "room_id": room_id,
        "zone_id": zone_id,
        "zone_name": zone.name,
        "assumed_feed_ec": assumed_feed_ec,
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
    for (name, v, hi) in [
        ("runoff_ph", body.runoff_ph, 14.0),
        ("runoff_ec", body.runoff_ec, 30.0),
        ("runoff_pct", body.runoff_pct, 100.0),
    ] {
        if let Some(v) = v {
            number(name, v, 0.0, hi)?;
        }
    }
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
    number("measured_ml", body.measured_ml, 0.1, 100_000.0)?;
    let Some(result) =
        evaluate_catch_test(body.measured_ml, body.duration_s, zone.dripper_flow_lph)
    else {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "Enter a positive measured volume (mL) and duration >= 5s",
        ));
    };

    let mut applied = false;
    if body.apply_to_zone && result.actual_lph >= 0.2 && result.actual_lph <= 25.0 {
        let flow = |z: &Zone| json!({ "dripper_flow_lph": z.dripper_flow_lph });
        let before = flow(&zone);
        zone = st.edit_zone(&room_id, zone_id, |z| {
            z.dripper_flow_lph = result.actual_lph
        })?;
        st.log_change(
            &room_id,
            Some(zone_id),
            "floor-catch-test",
            "zone_hardware",
            format!(
                "Updated {} dripper flow to {:.2} L/h from a {} s catch test ({:.0} mL)",
                zone.name, result.actual_lph, body.duration_s, body.measured_ml
            ),
            &before,
            &flow(&zone),
        )?;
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

async fn list_alerts(State(st): State<AppState>, Query(q): Query<AlertsQuery>) -> ApiResult<Value> {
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
    rule.name = words("name", &rule.name, 80)?;
    number("threshold", rule.threshold, -100.0, 10_000.0)?;
    if rule
        .notify_target
        .as_deref()
        .is_some_and(|t| t.trim().is_empty())
    {
        rule.notify_target = None;
    }
    if rule
        .notify_target
        .as_deref()
        .is_some_and(|t| !notify_target(t))
    {
        return Err(bad(
            "notify_target must read like notify.my_phone or script.my_alert",
        ));
    }
    if let Some(id) = &rule.room_id {
        st.room(id)?;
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
    let store = &st.controller.store;
    let Some(change) = store
        .list_changes(1000)
        .map_err(internal)?
        .into_iter()
        .find(|c| c.id == change_id)
    else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Change not found"));
    };
    if change.entity_type != "zone_params" {
        return Err(bad("Only a change of a zone's targets can be undone here"));
    }
    let reverted = store.revert_change(&change_id).map_err(internal)?;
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
    settings.demo_mode = st.controller.backend.is_demo();
    Ok(Json(json!({ "settings": settings })))
}

#[derive(Debug, Deserialize)]
struct SaveSettingsBody {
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

fn web_address(name: &str, v: &str) -> Result<String, Denied> {
    let v = v.trim().trim_end_matches('/');
    let rest = v
        .strip_prefix("https://")
        .or_else(|| v.strip_prefix("http://"));
    match rest {
        Some(r) if !r.is_empty() && !r.contains('@') && !r.contains(char::is_whitespace) => {
            Ok(v.into())
        }
        _ => Err(bad(format!(
            "{name} must be an http:// or https:// address without a user name"
        ))),
    }
}

async fn save_settings(
    State(st): State<AppState>,
    Json(mut b): Json<SaveSettingsBody>,
) -> ApiResult<Value> {
    let store = &st.controller.store;
    let now = store.get_settings().map_err(internal)?;
    let secret = |v: Option<String>| v.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let (token, ai_key) = (secret(b.ha_token), secret(b.ai_api_key));
    // A saved secret goes only to the address it was saved for.
    let mut restart = token.is_some();
    if let Some(v) = &b.ha_url {
        let url = web_address("ha_url", v)?;
        if url != now.ha_url.trim_end_matches('/') {
            if token.is_none() && store.get_ha_token().map_err(internal)?.is_some() {
                return Err(bad(
                    "Enter the access token again: the saved one belongs to another address",
                ));
            }
            restart = true;
        }
        b.ha_url = Some(url);
    }
    if let Some(v) = &b.ai_api_url {
        let url = web_address("ai_api_url", v)?;
        if url != now.ai_api_url.trim_end_matches('/')
            && ai_key.is_none()
            && store.get_ai_key().map_err(internal)?.is_some()
        {
            return Err(bad(
                "Enter the AI key again: the saved one belongs to another address",
            ));
        }
        b.ai_api_url = Some(url);
    }
    if let Some(v) = &b.webhook_url
        && !v.trim().is_empty()
    {
        b.webhook_url = Some(web_address("webhook_url", v)?);
    }
    if let Some(v) = &b.ai_provider
        && !["deterministic", "anthropic", "openai_compatible"].contains(&v.as_str())
    {
        return Err(bad(
            "ai_provider must be deterministic, anthropic or openai_compatible",
        ));
    }
    for (name, v, lo, hi) in [
        (
            "poll_interval_s",
            b.poll_interval_s.map(|v| v as f64),
            5.0,
            120.0,
        ),
        (
            "ai_daily_budget_calls",
            b.ai_daily_budget_calls.map(f64::from),
            1.0,
            5000.0,
        ),
        ("ai_daily_budget_usd", b.ai_daily_budget_usd, 0.0, 1000.0),
        ("ai_confidence_min", b.ai_confidence_min, 0.5, 0.99),
        (
            "ai_strict_confidence_min",
            b.ai_strict_confidence_min,
            0.6,
            0.99,
        ),
    ] {
        if let Some(v) = v {
            number(name, v, lo, hi)?;
        }
    }
    if let Some(t) = &token {
        store.set_ha_token(t).map_err(internal)?;
    }
    if let Some(k) = &ai_key {
        store.set_ai_key(k).map_err(internal)?;
    }
    let mut settings = store
        .update_settings(|s| {
            macro_rules! take {
                ($($field:ident),*) => { $(if let Some(v) = b.$field { s.$field = v; })* };
            }
            take!(
                ha_url,
                poll_interval_s,
                unit_volume,
                webhook_url,
                ai_enabled,
                ai_provider,
                ai_dry_run,
                ai_api_url,
                ai_model,
                ai_daily_budget_calls,
                ai_daily_budget_usd,
                ai_confidence_min,
                ai_strict_confidence_min,
                ai_strict_gate_active
            );
            s.ha_token_configured |= token.is_some();
            s.ai_key_configured |= ai_key.is_some();
        })
        .map_err(internal)?;
    settings.demo_mode = st.controller.backend.is_demo();
    // The connection is made once, at the start.
    Ok(Json(
        json!({ "settings": settings, "restart_required": restart }),
    ))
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
    let url = web_address("ha_url", &body.ha_url)?;
    let token = match body.ha_token.filter(|t| !t.trim().is_empty()) {
        Some(t) => t,
        None => {
            let saved = st.controller.store.get_settings().map_err(internal)?.ha_url;
            if url != saved.trim_end_matches('/') {
                return Err(bad(
                    "Enter the access token: the saved one belongs to another address",
                ));
            }
            st.controller
                .store
                .get_ha_token()
                .map_err(internal)?
                .ok_or_else(|| bad("No HA token provided or saved"))?
        }
    };
    let client = HomeAssistantClient::new(url, token).map_err(|e| bad(e.to_string()))?;
    let (ok, problem) = match client.health_check().await {
        Ok(true) => (true, None),
        Ok(false) => (
            false,
            Some("Home Assistant refused the access token".to_string()),
        ),
        Err(e) => (false, Some(e.to_string())),
    };
    Ok(Json(json!({ "connected": ok, "problem": problem })))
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
        .map_err(|e| err_resp(StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(json!({ "entities": entities })))
}

#[derive(Debug, Deserialize, Serialize)]
struct DemoStepBody {
    minutes: Option<f64>,
}

async fn demo_step(State(st): State<AppState>, Json(body): Json<DemoStepBody>) -> ApiResult<Value> {
    let mins = body.minutes.unwrap_or(30.0).clamp(1.0, 240.0);
    st.controller.tick_all_rooms(mins).await.map_err(internal)?;
    Ok(Json(json!({ "stepped_minutes": mins })))
}

async fn demo_toggle_lights(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
) -> ApiResult<Value> {
    let room = st.edit_room(&room_id, |r| r.env.lights_on = !r.env.lights_on)?;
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

fn plan_stage(s: &RecipeStage) -> GrowPlanStage {
    GrowPlanStage {
        name: s.name.clone(),
        start_day: s.start_day,
        end_day: s.end_day,
        steering: s.steering_mode,
        p1_target: s.p1_target_vwc,
        p2_threshold: s.p2_threshold_vwc,
        dryback_target: s.dryback_target_pct,
        ec_target_p2: s.pore_ec_target,
        p2_shot_size: s.p2_shot_size_pct,
    }
}

fn check_recipe(recipe: &StrainRecipe) -> Result<(), Denied> {
    words("strain", &recipe.strain, 80)?;
    for s in &recipe.stages {
        check_stage(&plan_stage(s))?;
        for (name, v, lo, hi) in [
            ("day_temp_c", s.day_temp_c, 5.0, 45.0),
            ("day_rh_pct", s.day_rh_pct, 0.0, 100.0),
            ("day_co2_ppm", s.day_co2_ppm, 0.0, 5000.0),
            ("lights_on_hour", f64::from(s.lights_on_hour), 0.0, 24.0),
            ("lights_off_hour", f64::from(s.lights_off_hour), 0.0, 24.0),
        ] {
            number(name, v, lo, hi)?;
        }
    }
    Ok(())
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
    check_recipe(&recipe)?;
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
    check_recipe(&recipe)?;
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
    let store = &st.controller.store;
    let Some(recipe) = store.get_recipe(&recipe_id).map_err(internal)? else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Strain recipe not found"));
    };
    let room = st.room(&body.room_id)?;
    check_recipe(&recipe)?;

    let plan = GrowPlan {
        id: format!("plan-{}", room.id),
        room_id: room.id.clone(),
        name: format!("{} · {}", recipe.strain, recipe.athena_line),
        substrate: recipe.substrate,
        armed: true,
        stages: recipe.stages.iter().map(plan_stage).collect(),
        updated_at: Utc::now(),
    };
    store.upsert_plan(&plan).map_err(internal)?;

    let current = recipe
        .stages
        .iter()
        .find(|s| room.grow_day >= s.start_day && room.grow_day <= s.end_day)
        .or_else(|| recipe.stages.first());
    let room = st.edit_room(&room.id, |room| {
        room.substrate = recipe.substrate;
        room.grow_total_days = recipe.total_days;
        room.climate.follow_recipe_id = Some(recipe.id.clone());
        if body.enable_climate_follow {
            room.climate.enabled = true;
        }
        if let Some(stage) = current {
            room.grow_stage = stage.name.clone();
            room.steering_mode = stage.steering_mode;
            room.lights_on_hour = f64::from(stage.lights_on_hour);
            room.lights_off_hour = f64::from(stage.lights_off_hour);
            room.climate.target_temp_c = stage.day_temp_c;
            room.climate.target_rh_pct = stage.day_rh_pct;
            room.climate.target_vpd_kpa = stage.day_vpd_kpa;
            room.climate.target_co2_ppm = stage.day_co2_ppm;
            room.climate.target_ppfd = stage.target_ppfd;
        }
    })?;
    let updated = match current {
        Some(s) => apply_stage(
            &st,
            &room.id,
            &plan_stage(s),
            "strain-recipe",
            &format!("{} ({})", recipe.strain, s.name),
        )?,
        None => 0,
    };
    Ok(Json(
        json!({ "room": room, "plan": plan, "zones_updated": updated }),
    ))
}

// ---- Room Climate Control & Home Assistant Auto-Discovery ----

#[derive(Debug, Deserialize)]
struct PatchClimateBody {
    climate: Option<ClimateControlConfig>,
    /// Only the entities named here change; null takes one off.
    hardware: Option<serde_json::Map<String, Value>>,
}

async fn patch_room_climate(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(body): Json<PatchClimateBody>,
) -> ApiResult<Value> {
    let climate = body.climate.map(valid::block).transpose()?;
    if let Some(c) = &climate {
        for (name, v, lo, hi) in [
            ("target_temp_c", c.target_temp_c, 5.0, 45.0),
            ("target_rh_pct", c.target_rh_pct, 0.0, 100.0),
            ("target_vpd_kpa", c.target_vpd_kpa, 0.0, 5.0),
            ("target_co2_ppm", c.target_co2_ppm, 0.0, 5000.0),
            ("max_co2_safety_ppm", c.max_co2_safety_ppm, 400.0, 5000.0),
            ("high_temp_dim_c", c.high_temp_dim_c, 15.0, 60.0),
            ("high_temp_cutoff_c", c.high_temp_cutoff_c, 15.0, 60.0),
            ("exhaust_min_pct", c.exhaust_min_pct, 0.0, 100.0),
            ("exhaust_max_pct", c.exhaust_max_pct, 0.0, 100.0),
            ("co2_max_run_min", c.co2_max_run_min, 0.0, 120.0),
        ] {
            number(name, v, lo, hi)?;
        }
    }
    let now = st.room(&room_id)?;
    let room = st.map_room(&now, body.hardware, |room| {
        if let Some(mut c) = climate {
            // The loop's own memory is not the caller's to set.
            c.pid_integral = room.climate.pid_integral;
            c.pid_prev_error = room.climate.pid_prev_error;
            c.last_decision_reasons = std::mem::take(&mut room.climate.last_decision_reasons);
            room.climate = c;
        }
    })?;
    Ok(Json(json!({ "room": room })))
}

async fn send_climate_command(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Json(cmd): Json<climate::ManualClimateCommand>,
) -> ApiResult<Value> {
    st.live_room(&room_id)?;
    if let Some(t) = cmd.ac_setpoint_c {
        number("ac_setpoint_c", t, 5.0, 45.0)?;
    }
    if let Some(mode) = &cmd.ac_mode
        && ![
            "off",
            "cool",
            "heat",
            "heat_cool",
            "auto",
            "dry",
            "fan_only",
        ]
        .contains(&mode.as_str())
    {
        return Err(bad("ac_mode is not one Home Assistant knows"));
    }
    let ctl = st.controller.clone();
    let room = to_the_end(async move { ctl.apply_climate_command(&room_id, &cmd).await }).await?;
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
    let mut room = st.room(&room_id)?;
    let hint = body.room_hint.unwrap_or_else(|| room.name.clone());
    let report = climate::discover_ha_climate_entities(
        st.controller.backend.as_ref(),
        &room.hardware,
        &hint,
    )
    .await
    .map_err(|e| err_resp(StatusCode::BAD_GATEWAY, e.to_string()))?;
    if body.apply {
        let found = valid::block(report.suggested.clone())?;
        let saw = room.hardware.clone();
        room = (st
            .controller
            .edit_room(&room_id, Some((saw, found)), |_| {}))
        .map_err(refused)?;
    }
    Ok(Json(
        json!({ "report": report, "applied": body.apply, "room": room }),
    ))
}

#[derive(Debug, Deserialize)]
struct DecisionsQuery {
    zone_id: Option<u32>,
    hours: Option<i64>,
    limit: Option<usize>,
    /// Leave out the passes in which a zone simply waited.
    #[serde(default)]
    events: bool,
}

/// What the controller decided, newest first: in shadow, every shot it would have given.
async fn list_decisions(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Query(q): Query<DecisionsQuery>,
) -> ApiResult<Value> {
    st.room(&room_id)?;
    let since = Utc::now() - Duration::hours(q.hours.unwrap_or(24).clamp(1, 24 * 31));
    let mut list = st
        .controller
        .store
        .list_decisions(&room_id, q.zone_id, since, 200_000)
        .map_err(internal)?;
    if q.events {
        list.retain(|d| d.outcome != "idle" || d.phase != d.phase_before);
    }
    list.reverse();
    list.truncate(q.limit.unwrap_or(200).min(2000));
    Ok(Json(json!({ "decisions": list })))
}

#[derive(Debug, Deserialize)]
struct HistoryQuery {
    /// A sensor's field in the room's hardware mapping.
    sensor: String,
    hours: Option<i64>,
}

/// What Home Assistant recorded for one mapped sensor. A time it was unavailable is a null.
async fn sensor_history(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<Value> {
    let quantity = match q.sensor.as_str() {
        "air_temp_entity"
        | "leaf_temp_entity"
        | "root_temp_entity"
        | "dew_point_entity"
        | "feed_water_temp_entity" => Some(Quantity::Temperature),
        "feed_ec_entity" => Some(Quantity::Ec),
        "humidity_entity"
        | "vpd_entity"
        | "leaf_vpd_entity"
        | "co2_entity"
        | "ppfd_entity"
        | "air_velocity_entity"
        | "feed_ph_entity"
        | "tank_level_entity"
        | "sump_power_entity" => None,
        _ => return Err(bad("This sensor has no history here")),
    };
    let room = st.room(&room_id)?;
    let mapping = serde_json::to_value(&room.hardware).map_err(|e| internal(e.into()))?;
    let Some(entity) = mapping[&q.sensor].as_str() else {
        return Ok(Json(json!({ "entity_id": null, "points": [] })));
    };
    let down = |e: anyhow::Error| err_resp(StatusCode::BAD_GATEWAY, e.to_string());
    let backend = &st.controller.backend;
    let unit = backend
        .read_entity(entity)
        .await
        .map_err(down)?
        .and_then(|s| s.unit_of_measurement);
    let now = Utc::now();
    let since = now - Duration::hours(q.hours.unwrap_or(24).clamp(1, 744));
    let rows = backend.history(entity, since, now).await.map_err(down)?;
    let step = rows.len() / 2000 + 1;
    let points: Vec<Value> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, (at, state))| {
            let raw = state.trim().parse::<f64>().ok().filter(|v| v.is_finite());
            let value = match quantity {
                Some(q) => raw.and_then(|v| to_canonical(q, v, unit.as_deref()).value),
                None => raw,
            };
            // On the scale the room is run by.
            let value = value.and_then(|v| match q.sensor.as_str() {
                "feed_ec_entity" => Some(calibrated(v, &room.feed_ec_cal)),
                "feed_ph_entity" => Some(calibrated(v, &room.feed_ph_cal)),
                "tank_level_entity" => {
                    manifold::level_from_sensor(v, unit.as_deref(), room.env.tank_capacity_l)
                }
                _ => Some(v),
            });
            (value.is_none() || i % step == 0)
                .then(|| json!({ "ts": at.timestamp_millis(), "value": value }))
        })
        .collect();
    Ok(Json(json!({ "entity_id": entity, "points": points })))
}

/// Beside what the Python controller did, as text.
async fn compare_room(
    State(st): State<AppState>,
    Path(room_id): Path<String>,
    Query(q): Query<TelemetryQuery>,
) -> ApiResult<Value> {
    st.room(&room_id)?;
    let hours = q.hours.unwrap_or(24).clamp(1, 744);
    let report = crate::compare::run(&st.controller.store, st.client()?, &room_id, hours, 10)
        .await
        .map_err(|e| err_resp(StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(json!({ "report": report })))
}

#[derive(Debug, Deserialize)]
struct ImportBody {
    room: Option<String>,
    /// The Python add-on's options.json.
    options: Option<Value>,
    /// Save it. Otherwise it is only shown.
    #[serde(default)]
    write: bool,
    #[serde(default)]
    replace: bool,
    /// Save it with something missing, switched off.
    #[serde(default)]
    incomplete: bool,
}

async fn import_python(
    State(st): State<AppState>,
    Json(body): Json<ImportBody>,
) -> ApiResult<Value> {
    let ha = st.client()?;
    let down = |e: anyhow::Error| err_resp(StatusCode::BAD_GATEWAY, e.to_string());
    let states = ha.all_states_raw().await.map_err(down)?;
    let config = ha.config().await.map_err(down)?;
    let zone = config
        .get("time_zone")
        .and_then(Value::as_str)
        .unwrap_or("");
    let plan = crate::import::plan(&states, zone, body.room.as_deref(), body.options.as_ref())
        .map_err(|e| bad(e.to_string()))?;
    if body.write {
        crate::import::write(&st.controller.store, &plan, body.replace, body.incomplete)
            .map_err(|e| err_resp(StatusCode::CONFLICT, e.to_string()))?;
    }
    let missing: Vec<_> = plan.missing.iter().chain(&plan.unported).collect();
    Ok(Json(
        json!({ "room_id": plan.room.id, "saved": body.write, "report": plan.to_string(), "missing": missing }),
    ))
}

async fn room_runoff(State(st): State<AppState>, Path(room_id): Path<String>) -> ApiResult<Value> {
    let room = st.room(&room_id)?;
    Ok(Json(json!({
        "sump_power_entity": room.hardware.sump_power_entity,
        "sump": room.runtime.sump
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
