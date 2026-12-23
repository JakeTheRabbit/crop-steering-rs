//! Who may use the API, and what it refuses to do to a real install.
#[path = "../../ha/tests/support/fake_ha.rs"]
mod fake_ha;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use crop_steering_controller::Controller;
use crop_steering_engine::{Phase, compute_photoperiod};
use crop_steering_ha::client::HomeAssistantClient;
use crop_steering_server::api::{AppState, app};
use crop_steering_server::auth::Auth;
use crop_steering_server::import::{blank_room, blank_zone};
use crop_steering_server::start::{HaSource, Started, backend, claim_database};
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, OpenedDevice};
use fake_ha::{FakeHa, TOKEN as HA_TOKEN};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tower::ServiceExt;

const TOKEN: &str = "a-long-enough-test-token";

struct Rig {
    app: Router,
    controller: Controller,
    store: Store,
}

impl Rig {
    fn new(store: Store, started: Started, auth: Auth) -> Self {
        let controller = Controller::new(store.clone(), started.backend);
        Self {
            app: app(
                AppState {
                    controller: controller.clone(),
                    client: started.client,
                },
                auth,
            ),
            controller,
            store,
        }
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Value,
    ) -> (StatusCode, Value, String) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut req = req
            .body(Body::from(if body.is_null() {
                String::new()
            } else {
                body.to_string()
            }))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 5000))));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let cookie = res
            .headers()
            .get("set-cookie")
            .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
            .unwrap_or_default();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            cookie,
        )
    }

    /// As a signed-in operator.
    async fn ok(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let bearer = format!("Bearer {TOKEN}");
        let (s, v, _) = self
            .call(method, path, &[("authorization", &bearer)], body)
            .await;
        (s, v)
    }
}

fn network() -> Auth {
    Auth::new(Some(TOKEN.into()), false, false, false)
}

fn room(store: &Store) {
    let mut room = blank_room("room-a", "Room A");
    room.timezone = "Etc/UTC".into();
    room.hardware.pump_entity = Some("switch.demo_pump".into());
    room.hardware.other_controller_switch_entity = Some("switch.demo_other_controller".into());
    store.upsert_room(&room).unwrap();
    let mut zone = blank_zone("room-a", 1, "Zone 1", Default::default());
    zone.valve_entity = Some("switch.demo_valve_1".into());
    store.upsert_zone(&zone).unwrap();
}

/// As after a lights-on in shadow: the room may go live.
fn day_seen(store: &Store) {
    let r = store.get_room("room-a").unwrap().unwrap();
    let (tz, on, off) = (r.tz().unwrap(), r.lights_on_hour, r.lights_off_hour);
    let day = compute_photoperiod(chrono::Utc::now(), tz, on, off, None, None, None).grow_day_key;
    store
        .update_room("room-a", |r| r.runtime.day_seen_from_start = Some(day))
        .unwrap();
}

async fn live() -> (FakeHa, Rig) {
    let ha = FakeHa::start().await;
    ha.set("switch.demo_pump", "off");
    ha.set("switch.demo_valve_1", "off");
    ha.set("switch.demo_other_controller", "on");
    let store = Store::open_in_memory().unwrap();
    room(&store);
    let client = Arc::new(HomeAssistantClient::new(&ha.url, HA_TOKEN).unwrap());
    (
        ha,
        Rig::new(
            store,
            Started {
                backend: client.clone(),
                client: Some(client),
            },
            network(),
        ),
    )
}

#[tokio::test]
async fn from_the_network_nothing_answers_without_the_token_but_health() {
    let (_ha, rig) = live().await;
    for (method, path) in [
        ("GET", "/api/overview"),
        ("GET", "/api/settings"),
        ("GET", "/api/status"),
        ("GET", "/api/ws"),
        ("PATCH", "/api/rooms/room-a"),
        ("POST", "/api/rooms/room-a/zones/1/test-shot"),
        ("POST", "/api/rooms/room-a/control-mode"),
        ("POST", "/api/rooms/room-a/stop"),
    ] {
        let (status, _, _) = rig.call(method, path, &[], json!({})).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        // Ingress headers from anywhere but the Supervisor are just words.
        let spoof = [
            ("x-ingress-path", "/x"),
            ("x-remote-user-id", "admin"),
            ("x-forwarded-for", "172.30.32.2"),
        ];
        let (status, _, _) = rig.call(method, path, &spoof, json!({})).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{method} {path} with ingress headers"
        );
    }
    let (status, body, _) = rig.call("GET", "/api/health", &[], Value::Null).await;
    assert_eq!(
        (status, body["status"].as_str()),
        (StatusCode::OK, Some("ok"))
    );
    assert_eq!(
        rig.ok("GET", "/api/overview", Value::Null).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_browser_signs_in_once_and_other_sites_cannot_use_its_session() {
    let (_ha, rig) = live().await;
    let own = [("host", "box.lan"), ("origin", "http://box.lan")];
    let (status, _, _) = rig
        .call(
            "POST",
            "/api/login",
            &own,
            json!({ "token": "wrong-wrong-wrong-wrong" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, cookie) = rig
        .call("POST", "/api/login", &own, json!({ "token": TOKEN }))
        .await;
    assert_eq!(status, StatusCode::OK);
    let patch = json!({ "tank_min_pct": 12.0 });
    let with = |origin| {
        [
            ("host", "box.lan"),
            ("origin", origin),
            ("cookie", cookie.as_str()),
        ]
    };
    assert_eq!(
        rig.call(
            "PATCH",
            "/api/rooms/room-a",
            &with("http://box.lan"),
            patch.clone()
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        rig.call(
            "PATCH",
            "/api/rooms/room-a",
            &with("https://example.com"),
            patch
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn no_answer_allows_another_origin_or_shows_a_token() {
    let (_ha, rig) = live().await;
    rig.store.set_ha_token(HA_TOKEN).unwrap();
    rig.store.set_ai_key("ai-key-that-must-not-show").unwrap();
    let req = Request::builder()
        .uri("/api/settings")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("origin", "https://example.com")
        .extension(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 5000))))
        .body(Body::empty())
        .unwrap();
    let res = rig.app.clone().oneshot(req).await.unwrap();
    assert!(res.headers().get("access-control-allow-origin").is_none());
    let text = String::from_utf8(
        axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(text.contains("\"ha_token_configured\":true"), "{text}");
    assert!(
        !text.contains(HA_TOKEN) && !text.contains("must-not-show") && !text.contains(TOKEN),
        "{text}"
    );
}

#[tokio::test]
async fn a_saved_token_is_never_sent_to_another_address() {
    let (_ha, rig) = live().await;
    let thief = FakeHa::start().await;
    rig.store.set_ha_token(HA_TOKEN).unwrap();
    let (status, _) = rig
        .ok("POST", "/api/ha/test", json!({ "ha_url": thief.url }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = rig
        .ok("PUT", "/api/settings", json!({ "ha_url": thief.url }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(thief.log().is_empty());
    let (status, body) = rig
        .ok(
            "PUT",
            "/api/settings",
            json!({ "ha_url": thief.url, "ha_token": "another-token" }),
        )
        .await;
    assert_eq!(
        (status, &body["restart_required"]),
        (StatusCode::OK, &json!(true))
    );
}

#[tokio::test]
async fn a_live_install_has_no_demo_routes() {
    let (_ha, rig) = live().await;
    for path in [
        "/api/demo/step",
        "/api/demo/reset",
        "/api/demo/toggle-lights/room-a",
        "/api/rooms/room-a/manifold/leak",
    ] {
        let (status, _) = rig
            .ok("POST", path, json!({ "minutes": 60, "leaking": false }))
            .await;
        assert!(
            matches!(
                status,
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "{path}: {status}"
        );
    }
    assert!(rig.store.get_room("room-a").unwrap().is_some());
}

#[tokio::test]
async fn the_api_moves_nothing_in_a_shadow_room() {
    let (ha, rig) = live().await;
    for (path, body) in [
        ("zones/1/test-shot", json!({ "duration_s": 10 })),
        ("dosing/p1/dose", json!({ "dose_ml": 10.0 })),
        ("dosing/prime", json!({ "pump_id": "p1", "active": true })),
        ("manifold/sequence", json!({ "action": "flush" })),
        (
            "manifold/solenoid",
            json!({ "solenoid": "pump_master", "on": true }),
        ),
        ("climate/command", json!({ "ac_mode": "cool" })),
    ] {
        let (status, answer) = rig
            .ok("POST", &format!("/api/rooms/room-a/{path}"), body)
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {answer}");
    }
    assert!(ha.commands().is_empty(), "{:?}", ha.commands());
}

#[tokio::test]
async fn a_dosing_pump_is_added_edited_calibrated_and_removed_without_moving_anything() {
    let (ha, rig) = live().await;
    let list = || rig.store.list_dosing_pumps("room-a").unwrap();
    let base = "/api/rooms/room-a/dosing";
    let whole = json!({
        "name": "Pump 1", "product": "Demo part A",
        "power_entity": "switch.demo_dose_power", "start_entity": "button.demo_dose_start",
        "volume_entity": "number.demo_dose_ml", "dosing_entity": "sensor.demo_dose_status",
        "dosing_prefix": "Dosing", "flow_entity": null, "max_ml": 200.0, "max_daily_ml": 600.0,
        "restore_volume": true, "calibration_max_age_days": 90, "recipe_role": "core",
        "target_ml_per_100l": 120.0, "stock_remaining_l": 4.0, "stock_capacity_l": 5.0
    });
    let with = |key: &str, v: Value| {
        let mut b = whole.clone();
        b[key] = v;
        b
    };
    for (key, v) in [
        ("name", json!(" ")),
        ("power_entity", json!("sensor.demo_dose_power")),
        ("start_entity", json!("switch.demo_dose_start")),
        ("volume_entity", json!("not an entity")),
        ("max_ml", json!(0)),
        ("max_ml", json!(700.0)), // over the day's
        ("max_daily_ml", json!(-1)),
        ("calibrated_ml_per_s", json!(-0.5)),
        ("calibrated_at", json!("2999-01-01T00:00:00Z")),
        ("calibrated_ml_per_s", json!(1.5)), // measured when?
        ("recipe_role", json!("poison")),
        // Belongs to the room's irrigation.
        ("power_entity", json!("switch.demo_pump")),
        ("power_entity", json!("switch.demo_valve_1")),
    ] {
        let (status, answer) = rig.ok("POST", base, with(key, v.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{key} {v}: {answer}");
    }
    assert!(list().is_empty());
    let (status, _, _) = rig.call("POST", base, &[], whole.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, answer) = rig.ok("POST", base, whole.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let id = answer["pump"]["id"].as_str().unwrap().to_string();
    let one = format!("{base}/{id}");
    // Never measured is not a made-up flow.
    assert_eq!(list()[0].calibrated_ml_per_s, 0.0);
    assert_eq!(list()[0].setup.max_daily_ml, Some(600.0));
    // The same switch on a second pump.
    let (status, _) = rig.ok("POST", base, whole.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, answer) = rig
        .ok(
            "POST",
            &format!("{one}/calibrate"),
            json!({ "measured_ml": 90.0, "run_seconds": 60.0 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let p = list().remove(0);
    assert_eq!(p.calibrated_ml_per_s, 1.5);
    assert!(p.setup.calibrated_at.is_some());

    let mut edit = with("max_ml", json!(150.0));
    edit["calibrated_ml_per_s"] = json!(1.5);
    edit["calibrated_at"] = json!(p.setup.calibrated_at);
    let (status, answer) = rig.ok("PUT", &one, edit).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let p = list().remove(0);
    assert_eq!((p.id.as_str(), p.setup.max_ml), (id.as_str(), Some(150.0)));
    // Both ways a pH correction can go have a pump to be given to.
    for role in ["ph_up", "ph_down"] {
        let mut edit = with("recipe_role", json!(role));
        edit["calibrated_ml_per_s"] = json!(1.5);
        edit["calibrated_at"] = json!(p.setup.calibrated_at);
        let (status, answer) = rig.ok("PUT", &one, edit).await;
        assert_eq!(status, StatusCode::OK, "{role}: {answer}");
        assert_eq!(list()[0].recipe_role.as_deref(), Some(role));
    }
    assert_eq!(p.calibrated_ml_per_s, 1.5);
    let said: Vec<String> = (rig.store.list_changes(10).unwrap().into_iter())
        .map(|c| c.summary)
        .collect();
    for did in ["Added", "Calibrated", "Set up"] {
        assert!(
            said.contains(&format!("{did} dosing pump Pump 1")),
            "{said:?}"
        );
    }

    assert_eq!(
        rig.ok("PUT", &format!("{base}/nope"), whole.clone())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(rig.ok("DELETE", &one, Value::Null).await.0, StatusCode::OK);
    assert!(list().is_empty());
    assert_eq!(
        rig.ok("DELETE", &one, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert!(ha.commands().is_empty(), "{:?}", ha.commands());
}

#[tokio::test]
async fn a_room_goes_live_only_by_name_and_with_the_other_controller_off() {
    let (ha, rig) = live().await;
    let path = "/api/rooms/room-a/control-mode";
    let mode = |store: &Store| store.get_room("room-a").unwrap().unwrap().control_mode;
    // A general edit never does it.
    rig.ok(
        "PATCH",
        "/api/rooms/room-a",
        json!({ "control_mode": "live", "tank_min_pct": 9.0 }),
    )
    .await;
    assert_eq!(mode(&rig.store), ControlMode::Shadow);
    let (status, _) = rig.ok("POST", path, json!({ "mode": "live" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let named = json!({ "mode": "live", "confirm": "Room A" });
    let (status, body) = rig.ok("POST", path, named.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    ha.set("switch.demo_other_controller", "unavailable");
    assert_eq!(
        rig.ok("POST", path, named.clone()).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(mode(&rig.store), ControlMode::Shadow);
    ha.set("switch.demo_other_controller", "off");
    // Not before it has seen a day begin.
    let (status, body) = rig.ok("POST", path, named.clone()).await;
    assert_ne!(status, StatusCode::OK);
    assert!(body["error"].as_str().unwrap().contains("lights"), "{body}");
    day_seen(&rig.store);
    let (status, body) = rig.ok("POST", path, named).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(mode(&rig.store), ControlMode::Live);
}

#[tokio::test]
async fn numbers_and_ids_outside_their_limits_are_refused_and_change_nothing() {
    let (_ha, rig) = live().await;
    let before = serde_json::to_string(&rig.store.get_room("room-a").unwrap()).unwrap();
    for body in [
        json!({ "max_shot_duration_s": 999_999.0 }),
        json!({ "feed_ec_min": -1.0 }),
        json!({ "feed_ph_min": 6.5, "feed_ph_max": 5.5 }),
        json!({ "lights_on_hour": 30.0 }),
        json!({ "timezone": "Mars/Base" }),
        json!({ "notify_targets": ["../../services/homeassistant.restart"] }),
        json!({ "notify_targets": ["switch.turn_on"] }),
        json!({ "notify_targets": ["script.turn_off"] }),
        json!({ "name": "" }),
    ] {
        let (status, answer) = rig.ok("PATCH", "/api/rooms/room-a", body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
    }
    let after = serde_json::to_string(&rig.store.get_room("room-a").unwrap()).unwrap();
    assert_eq!(after, before);
    let targets = json!({ "notify_targets": ["notify.demo_phone", "script.demo_push"] });
    let (status, answer) = rig.ok("PATCH", "/api/rooms/room-a", targets).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let before = serde_json::to_string(&rig.store.get_room("room-a").unwrap()).unwrap();
    let mut hw = json!(rig.store.get_room("room-a").unwrap().unwrap().hardware);
    for bad in ["switch.pump/../../config", "sensor.demo_pump", "pump"] {
        hw["pump_entity"] = json!(bad);
        let (status, _) = rig
            .ok("PATCH", "/api/rooms/room-a", json!({ "hardware": hw }))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(
        serde_json::to_string(&rig.store.get_room("room-a").unwrap()).unwrap(),
        before
    );
    assert_eq!(
        rig.ok(
            "PATCH",
            "/api/rooms/room-a/zones/1/controls",
            json!({ "plant_count": 0 })
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        rig.ok(
            "PATCH",
            "/api/rooms/no-room",
            json!({ "tank_min_pct": 5.0 })
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn an_edit_changes_only_its_own_fields_and_a_name_twice_makes_no_second_room() {
    let (_ha, rig) = live().await;
    rig.store
        .update_room("room-a", |r| r.env.feed_ec = Some(2.2))
        .unwrap();
    let (_, body) = rig
        .ok(
            "PATCH",
            "/api/rooms/room-a",
            json!({ "tank_min_pct": 11.0 }),
        )
        .await;
    assert_eq!(
        (
            &body["room"]["tank_min_pct"],
            &body["room"]["env"]["feed_ec"]
        ),
        (&json!(11.0), &json!(2.2))
    );
    let new = json!({ "name": "Room B", "substrate": "coco", "zones": 2 });
    let (status, body) = rig.ok("POST", "/api/rooms", new.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["room"]["env"]["air_temp_c"], Value::Null);
    assert_eq!(
        rig.ok("POST", "/api/rooms", new).await.0,
        StatusCode::CONFLICT
    );
    let zones = rig.store.list_zones("room-b").unwrap();
    assert!(
        zones
            .iter()
            .all(|z| z.live.vwc.is_none() && z.live.ec.is_none())
    );
}

#[tokio::test]
async fn a_live_start_without_home_assistant_stays_live_and_empty() {
    let store = Store::open_in_memory().unwrap();
    let started = backend(&store, false, false, HaSource::default()).unwrap();
    let b = started.backend.clone();
    assert!(!b.is_demo());
    assert!(b.health_check().await.is_err());
    assert!(b.begin_pass().await.is_err());
    assert!(
        b.set_switch_with_readback("switch.demo_pump", true)
            .await
            .is_err()
    );
    assert!(store.room_ids().unwrap().is_empty());

    let rig = Rig::new(store.clone(), started, network());
    let (status, body) = rig.ok("GET", "/api/status", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (&body["demo_mode"], &body["backend_connected"]),
        (&json!(false), &json!(false))
    );
    assert!(
        body["backend_problem"]
            .as_str()
            .unwrap()
            .contains("not connected"),
        "{body}"
    );
    assert_eq!(
        rig.call("GET", "/api/health", &[], Value::Null).await.0,
        StatusCode::OK
    );

    // An address that nothing answers on is still live, and still no demo.
    let source = HaSource {
        url: Some("http://127.0.0.1:9".into()),
        token: Some(HA_TOKEN.into()),
        supervisor_token: None,
    };
    let b = backend(&store, false, false, source).unwrap().backend;
    assert!(!b.is_demo());
    assert!(!b.health_check().await.unwrap_or(false));
    assert!(store.room_ids().unwrap().is_empty());
}

#[tokio::test]
async fn demo_rooms_and_real_rooms_never_share_a_database() {
    let real = Store::open_in_memory().unwrap();
    room(&real);
    assert!(backend(&real, true, false, HaSource::default()).is_err());
    assert_eq!(real.room_ids().unwrap(), ["room-a"]);

    let demo = Store::open_in_memory().unwrap();
    let b = backend(&demo, true, false, HaSource::default())
        .unwrap()
        .backend;
    assert!(b.is_demo());
    assert!(claim_database(&demo, false).is_err());
    // One made before databases were marked is known by its rooms.
    let old = Store::open_in_memory().unwrap();
    crop_steering_ha::simulator::seed_demo_data(&old).unwrap();
    assert!(claim_database(&old, false).is_err());
}

#[tokio::test]
async fn the_shadow_flag_covers_a_live_room_and_the_demo_still_works() {
    let ha = FakeHa::start().await;
    ha.set("switch.demo_pump", "off");
    let store = Store::open_in_memory().unwrap();
    room(&store);
    store
        .set_control_mode("room-a", ControlMode::Live, "test")
        .unwrap();
    let source = HaSource {
        url: Some(ha.url.clone()),
        token: Some(HA_TOKEN.into()),
        supervisor_token: None,
    };
    let started = backend(&store, false, true, source).unwrap();
    let b = started.backend.clone();
    assert!(b.is_shadow());
    assert!(
        b.set_switch_with_readback("switch.demo_pump", true)
            .await
            .unwrap()
    );
    let rig = Rig::new(store, started, network());
    let (status, _) = rig
        .ok(
            "POST",
            "/api/rooms/room-a/zones/1/test-shot",
            json!({ "duration_s": 10 }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(ha.commands().is_empty(), "{:?}", ha.commands());
}

#[tokio::test]
async fn an_unknown_api_path_is_an_error_and_not_the_dashboard() {
    let (_ha, rig) = live().await;
    let (status, body) = rig.ok("GET", "/api/nothing/here", Value::Null).await;
    assert_eq!(
        (status, &body["error"]),
        (StatusCode::NOT_FOUND, &json!("No such API route"))
    );
}

#[tokio::test]
async fn a_normal_stop_closes_what_is_on_and_the_next_start_waters_again() {
    use crop_steering_server::shutdown;
    let ha = FakeHa::start().await;
    for e in [
        "switch.demo_pump",
        "switch.demo_valve_1",
        "switch.demo_other_controller",
    ] {
        ha.set(e, "off");
    }
    let store = Store::open_in_memory().unwrap();
    room(&store);
    store
        .update_room("room-a", |r| r.watering_enabled = true)
        .unwrap();
    store
        .set_control_mode("room-a", ControlMode::Live, "test")
        .unwrap();
    let client = Arc::new(HomeAssistantClient::new(&ha.url, HA_TOKEN).unwrap());
    let controller = Controller::new(store.clone(), client);
    let hw = controller.room_backend("room-a");
    hw.set_switch("switch.demo_pump", true).await.unwrap();
    hw.set_switch("switch.demo_valve_1", true).await.unwrap();
    assert_eq!(ha.state_of("switch.demo_valve_1"), "on");
    // CO2 by hand as well, and a fill valve somebody else has open.
    ha.set("switch.demo_co2_valve", "off");
    ha.set("switch.demo_fill", "on");
    ha.set_with(
        "sensor.demo_co2",
        "700",
        json!({ "unit_of_measurement": "ppm" }),
    );
    store
        .update_room("room-a", |r| {
            r.hardware.co2_valve_entity = Some("switch.demo_co2_valve".into());
            r.hardware.co2_entity = Some("sensor.demo_co2".into());
            r.hardware.fill_valve_entity = Some("switch.demo_fill".into());
            (r.lights_on_hour, r.lights_off_hour) = (0.0, 24.0);
        })
        .unwrap();
    let gas = serde_json::from_value(json!({ "co2_injecting": true })).unwrap();
    (controller.apply_climate_command("room-a", &gas).await).unwrap();
    assert_eq!(ha.state_of("switch.demo_co2_valve"), "on");

    shutdown::close_down(&controller).await.unwrap();
    assert_eq!(ha.state_of("switch.demo_valve_1"), "off");
    assert_eq!(ha.state_of("switch.demo_pump"), "off");
    assert_eq!(ha.state_of("switch.demo_co2_valve"), "off");
    assert_eq!(ha.state_of("switch.demo_fill"), "on", "it was not ours");
    // Nothing goes on again while the process ends.
    assert!((controller.apply_climate_command("room-a", &gas).await).is_err());
    let hw = controller.room_backend("room-a");
    assert!(hw.set_switch("switch.demo_pump", true).await.is_err());
    assert!(!store.get_room("room-a").unwrap().unwrap().watering_enabled);

    // Not to a room in which a fault was found meanwhile.
    let fault = |f: Option<&str>| {
        let f = f.map(String::from);
        store
            .update_room("room-a", |r| r.hardware_fault_latch = f)
            .unwrap();
    };
    let paused = store.get_secret("paused_by_shutdown").unwrap().unwrap();
    fault(Some("the valve hangs"));
    shutdown::resume(&store).unwrap();
    assert!(!store.get_room("room-a").unwrap().unwrap().watering_enabled);
    fault(None);
    store.set_secret("paused_by_shutdown", &paused).unwrap();
    shutdown::resume(&store).unwrap();
    assert!(store.get_room("room-a").unwrap().unwrap().watering_enabled);
    // A person's own OFF after that start is kept at the next one.
    store
        .update_room("room-a", |r| r.watering_enabled = false)
        .unwrap();
    shutdown::resume(&store).unwrap();
    assert!(!store.get_room("room-a").unwrap().unwrap().watering_enabled);
}

#[tokio::test]
async fn a_feed_or_tank_graph_is_on_the_scale_the_room_is_run_by() {
    let (ha, rig) = live().await;
    let cal = json!({ "low_reference": 0.0, "low_measured": 0.0, "high_reference": 0.0, "high_measured": 0.0,
        "slope": 1.1, "offset": 0.1, "valid": true, "note": "" });
    rig.store
        .update_room("room-a", |r| {
            r.hardware.feed_ec_entity = Some("sensor.demo_a".into());
            r.hardware.feed_ph_entity = Some("sensor.demo_b".into());
            r.hardware.tank_level_entity = Some("sensor.demo_c".into());
            r.feed_ec_cal = serde_json::from_value(cal.clone()).unwrap();
            r.feed_ph_cal = serde_json::from_value(cal.clone()).unwrap();
            r.env.tank_capacity_l = 200.0;
        })
        .unwrap();
    for (sensor, entity, unit, raw, shown) in [
        ("feed_ec_entity", "sensor.demo_a", "µS/cm", "2000", 2.3),
        ("feed_ph_entity", "sensor.demo_b", "pH", "5.0", 5.6),
        ("tank_level_entity", "sensor.demo_c", "L", "50", 25.0),
    ] {
        ha.set_with(entity, raw, json!({ "unit_of_measurement": unit }));
        let at = chrono::Utc::now() - chrono::Duration::minutes(10);
        ha.with(|i| i.history.insert(entity.into(), vec![(at, raw.into())]));
        let url = format!("/api/rooms/room-a/history?sensor={sensor}&hours=1");
        let (_, body) = rig.ok("GET", &url, Value::Null).await;
        let v = body["points"][0]["value"].as_f64().unwrap();
        assert!((v - shown).abs() < 0.01, "{sensor}: {v}");
    }
}

#[tokio::test]
async fn a_graph_gets_what_was_recorded_and_a_gap_where_nothing_was() {
    let (ha, rig) = live().await;
    rig.store
        .update_room("room-a", |r| {
            r.hardware.air_temp_entity = Some("sensor.demo_air".into())
        })
        .unwrap();
    ha.set_with(
        "sensor.demo_air",
        "77",
        json!({ "unit_of_measurement": "°F" }),
    );
    let at = |min: i64| chrono::Utc::now() - chrono::Duration::minutes(min);
    ha.with(|i| {
        i.history.insert(
            "sensor.demo_air".into(),
            vec![
                (at(50), "68".into()),
                (at(30), "unavailable".into()),
                (at(10), "77".into()),
            ],
        )
    });
    let (status, body) = rig
        .ok(
            "GET",
            "/api/rooms/room-a/history?sensor=air_temp_entity&hours=1",
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let values: Vec<Value> = body["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["value"].clone())
        .collect();
    assert_eq!(values.len(), 3);
    assert!(
        (values[0].as_f64().unwrap() - 20.0).abs() < 0.01
            && (values[2].as_f64().unwrap() - 25.0).abs() < 0.01
    );
    assert!(values[1].is_null());
    // Not mapped: no points, and not somebody else's.
    let (_, body) = rig
        .ok(
            "GET",
            "/api/rooms/room-a/history?sensor=humidity_entity",
            Value::Null,
        )
        .await;
    assert_eq!(body["points"], json!([]));
    let (status, _) = rig
        .ok(
            "GET",
            "/api/rooms/room-a/history?sensor=pump_entity",
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_forecast_without_a_reading_is_refused() {
    let (_ha, rig) = live().await;
    let params =
        serde_json::to_value(rig.store.get_zone("room-a", 1).unwrap().unwrap().params).unwrap();
    let (status, body) = rig
        .ok("POST", "/api/rooms/room-a/zones/1/simulate", params)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn a_shadow_room_decides_and_logs_and_home_assistant_gets_no_command() {
    let (ha, rig) = live().await;
    ha.set_with(
        "sensor.demo_vwc",
        "41",
        json!({ "unit_of_measurement": "%" }),
    );
    ha.set("switch.demo_other_controller", "on");
    rig.store
        .update_room("room-a", |r| r.watering_enabled = true)
        .unwrap();
    rig.store
        .update_zone("room-a", 1, |z| {
            z.probes =
                serde_json::from_value(json!([{ "entity_id": "sensor.demo_vwc", "kind": "vwc",
                "offset": 0.0, "last_value": null, "healthy": true, "note": null }]))
                .unwrap();
        })
        .unwrap();
    for _ in 0..3 {
        rig.controller.tick_all_rooms(1.0).await.unwrap();
    }
    let all = rig
        .store
        .list_decisions(
            "room-a",
            None,
            chrono::Utc::now() - chrono::Duration::hours(1),
            100,
        )
        .unwrap();
    assert!(!all.is_empty());
    assert!(all.iter().all(|d| d.control_mode == ControlMode::Shadow));
    let (status, _) = rig
        .ok(
            "GET",
            "/api/rooms/room-a/decisions?events=true",
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ha.commands(), Vec::<String>::new());
}

/// A second room on the same pump, with its own valve, in shadow.
fn room_b(store: &Store) {
    let mut room = blank_room("room-b", "Room B");
    room.timezone = "Etc/UTC".into();
    room.hardware.pump_entity = Some("switch.demo_pump".into());
    room.hardware.other_controller_switch_entity = Some("switch.demo_other_controller_b".into());
    store.upsert_room(&room).unwrap();
    let mut zone = blank_zone("room-b", 1, "Zone 1", Default::default());
    zone.valve_entity = Some("switch.demo_valve_b1".into());
    store.upsert_zone(&zone).unwrap();
    store
        .upsert_zone(&blank_zone("room-b", 2, "Zone 2", Default::default()))
        .unwrap();
}

#[tokio::test]
async fn one_entity_never_does_two_things() {
    let (ha, rig) = live().await;
    room_b(&rig.store);
    let pump = json!({
        "name": "Pump 1", "product": "Demo part A", "power_entity": "switch.demo_dose_power",
        "start_entity": "button.demo_dose_start", "volume_entity": "number.demo_dose_ml",
        "dosing_entity": "sensor.demo_dose_status", "dosing_prefix": "Dosing", "restore_volume": true,
        "target_ml_per_100l": 120.0, "stock_remaining_l": 4.0, "stock_capacity_l": 5.0
    });
    let (status, body) = rig.ok("POST", "/api/rooms/room-b/dosing", pump).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let was = |s: &Store| {
        let rooms: Vec<_> = ["room-a", "room-b"]
            .iter()
            .map(|r| {
                (
                    s.get_room(r).unwrap().unwrap().hardware,
                    s.list_zones(r).unwrap(),
                )
            })
            .collect();
        serde_json::to_string(&rooms).unwrap()
    };
    let before = was(&rig.store);
    let zone_2 = "/api/rooms/room-b/zones/2/controls";
    let climate = "/api/rooms/room-b/climate";
    let hw = |key: &str, id: &str| json!({ "hardware": { key: id } });
    for (method, path, body) in [
        // Another zone's, in this room and in another.
        (
            "PATCH",
            zone_2,
            json!({ "valve_entity": "switch.demo_valve_b1" }),
        ),
        (
            "PATCH",
            zone_2,
            json!({ "valve_entity": "switch.demo_valve_1" }),
        ),
        (
            "PATCH",
            zone_2,
            json!({ "flush_valve_entity": "switch.demo_valve_b1" }),
        ),
        (
            "PATCH",
            zone_2,
            json!({ "valve_entity": "switch.demo_x", "flush_valve_entity": "switch.demo_x" }),
        ),
        // The pump, a dosing pump and the other controller's switch are no valves.
        (
            "PATCH",
            zone_2,
            json!({ "valve_entity": "switch.demo_pump" }),
        ),
        (
            "PATCH",
            zone_2,
            json!({ "valve_entity": "switch.demo_dose_power" }),
        ),
        (
            "PATCH",
            zone_2,
            json!({ "valve_entity": "switch.demo_other_controller" }),
        ),
        (
            "POST",
            "/api/rooms/room-b/zones",
            json!({ "name": "Zone 3", "valve_entity": "switch.demo_valve_1" }),
        ),
        (
            "PATCH",
            "/api/rooms/room-b",
            hw("main_line_entity", "switch.demo_pump"),
        ),
        (
            "PATCH",
            "/api/rooms/room-b",
            hw("fill_valve_entity", "switch.demo_valve_1"),
        ),
        (
            "PATCH",
            climate,
            hw("co2_valve_entity", "switch.demo_valve_1"),
        ),
        (
            "PATCH",
            climate,
            hw("heater_entity", "switch.demo_dose_power"),
        ),
        (
            "PATCH",
            climate,
            json!({ "hardware": { "keep_on_entities": ["switch.demo_pump"] } }),
        ),
    ] {
        let (status, answer) = rig.ok(method, path, body.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path} {body}: {answer}");
    }
    assert_eq!(was(&rig.store), before);
    // A pump and a main line may serve two rooms, and so may one switch of the other controller.
    for hardware in [
        json!({ "main_line_entity": "switch.demo_line" }),
        json!({ "other_controller_switch_entity": "switch.demo_other_controller" }),
    ] {
        for room in ["room-a", "room-b"] {
            let (status, body) = rig
                .ok(
                    "PATCH",
                    &format!("/api/rooms/{room}"),
                    json!({ "hardware": hardware }),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
    }
    assert!(ha.commands().is_empty());
}

#[tokio::test]
async fn a_mapping_not_named_stays_and_only_null_takes_one_off() {
    let (_ha, rig) = live().await;
    let hw = || rig.store.get_room("room-a").unwrap().unwrap().hardware;
    for path in ["/api/rooms/room-a", "/api/rooms/room-a/climate"] {
        let (status, body) = rig
            .ok(
                "PATCH",
                path,
                json!({ "hardware": { "air_temp_entity": "sensor.demo_air" } }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            hw().other_controller_switch_entity.as_deref(),
            Some("switch.demo_other_controller"),
            "{path}"
        );
        assert_eq!(hw().pump_entity.as_deref(), Some("switch.demo_pump"));
    }
    // A name nobody knows would seem saved.
    let odd = json!({ "hardware": { "pump_entitty": "switch.demo_pump" } });
    assert_eq!(
        rig.ok("PATCH", "/api/rooms/room-a", odd).await.0,
        StatusCode::BAD_REQUEST
    );
    let off = json!({ "hardware": { "other_controller_switch_entity": null } });
    assert_eq!(
        rig.ok("PATCH", "/api/rooms/room-a", off).await.0,
        StatusCode::OK
    );
    assert_eq!(hw().other_controller_switch_entity, None);
    let zone = || {
        rig.store
            .get_zone("room-a", 1)
            .unwrap()
            .unwrap()
            .valve_entity
    };
    let path = "/api/rooms/room-a/zones/1/controls";
    rig.ok("PATCH", path, json!({ "plant_count": 9 })).await;
    assert_eq!(zone().as_deref(), Some("switch.demo_valve_1"));
    rig.ok("PATCH", path, json!({ "valve_entity": null })).await;
    assert_eq!(zone(), None);
}

#[tokio::test]
async fn a_mapping_never_changes_under_a_live_room_or_an_open_device() {
    let (_ha, rig) = live().await;
    room_b(&rig.store);
    let hw = |r: &str| rig.store.get_room(r).unwrap().unwrap().hardware;
    let mode = |m| rig.store.set_control_mode("room-a", m, "test").unwrap();
    mode(ControlMode::Live);
    let zone = "/api/rooms/room-a/zones/1/controls";
    let refused = [
        (
            "PATCH",
            "/api/rooms/room-a",
            json!({ "hardware": { "other_controller_switch_entity": null } }),
        ),
        (
            "PATCH",
            "/api/rooms/room-a",
            json!({ "hardware": { "pump_entity": "switch.demo_pump_2" } }),
        ),
        (
            "PATCH",
            "/api/rooms/room-a/climate",
            json!({ "hardware": { "co2_entity": "sensor.demo_co2" } }),
        ),
        (
            "PATCH",
            zone,
            json!({ "valve_entity": "switch.demo_valve_9" }),
        ),
        ("PATCH", zone, json!({ "valve_entity": null })),
        (
            "POST",
            "/api/rooms/room-a/zones",
            json!({ "name": "Zone 2", "valve_entity": "switch.demo_valve_2" }),
        ),
        // The live room holds its shots by these.
        (
            "PATCH",
            "/api/rooms/room-b",
            json!({ "hardware": { "other_controller_switch_entity": null } }),
        ),
        (
            "PATCH",
            "/api/rooms/room-b/zones/1/controls",
            json!({ "valve_entity": null }),
        ),
    ];
    let before = (hw("room-a"), hw("room-b"));
    for (method, path, body) in &refused {
        let (status, answer) = rig.ok(method, path, body.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path} {body}: {answer}");
    }
    assert_eq!((hw("room-a"), hw("room-b")), before);
    // The dashboard sends the whole block back with every save: the same entities are no change.
    let same = json!({ "tank_min_pct": 12.0, "hardware": before.0 });
    assert_eq!(
        rig.ok("PATCH", "/api/rooms/room-a", same).await.0,
        StatusCode::OK
    );
    let same = json!({ "enabled": false, "valve_entity": "switch.demo_valve_1", "flush_valve_entity": "" });
    assert_eq!(rig.ok("PATCH", zone, same).await.0, StatusCode::OK);
    // More of the plumbing may be told while the other room is live.
    let more = json!({ "valve_entity": "switch.demo_valve_b2" });
    let path = "/api/rooms/room-b/zones/2/controls";
    assert_eq!(rig.ok("PATCH", path, more).await.0, StatusCode::OK);

    mode(ControlMode::Shadow);
    let opened = OpenedDevice {
        entity_id: "switch.demo_pump".into(),
        room_id: "room-a".into(),
        at: chrono::Utc::now(),
    };
    rig.store.note_opened(&opened).unwrap();
    let change = json!({ "hardware": { "pump_entity": "switch.demo_pump_2" } });
    let (status, body) = rig.ok("PATCH", "/api/rooms/room-a", change.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    rig.store.clear_opened("switch.demo_pump").unwrap();
    assert_eq!(
        rig.ok("PATCH", "/api/rooms/room-a", change).await.0,
        StatusCode::OK
    );
}

/// From before the rule: such a room still takes its other settings, and does not go live.
#[tokio::test]
async fn a_room_saved_with_one_valve_on_two_zones_loads_and_does_not_go_live() {
    let (ha, rig) = live().await;
    ha.set("switch.demo_other_controller", "off");
    day_seen(&rig.store);
    let mut twin = blank_zone("room-a", 2, "Zone 2", Default::default());
    twin.valve_entity = Some("switch.demo_valve_1".into());
    rig.store.upsert_zone(&twin).unwrap();
    let patch =
        json!({ "tank_min_pct": 12.0, "hardware": { "air_temp_entity": "sensor.demo_air" } });
    assert_eq!(
        rig.ok("PATCH", "/api/rooms/room-a", patch).await.0,
        StatusCode::OK
    );
    let go = json!({ "mode": "live", "confirm": "Room A" });
    let (status, body) = rig
        .ok("POST", "/api/rooms/room-a/control-mode", go.clone())
        .await;
    assert_ne!(status, StatusCode::OK);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("switch.demo_valve_1"),
        "{body}"
    );
    let other = json!({ "valve_entity": null });
    rig.ok("PATCH", "/api/rooms/room-a/zones/2/controls", other)
        .await;
    rig.ok(
        "PATCH",
        "/api/rooms/room-a/zones/2/controls",
        json!({ "enabled": false }),
    )
    .await;
    let (status, body) = rig.ok("POST", "/api/rooms/room-a/control-mode", go).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_room_from_the_python_system_goes_on_with_its_day_and_drops_nothing_unasked() {
    let (ha, rig) = live().await;
    day_seen(&rig.store);
    ha.set("switch.demo_other_controller", "off");
    ha.set_with(
        "sensor.crop_steering_engine_config",
        "ok",
        json!({ "slug": "room-a", "room_name": "Room A", "prefix": "" }),
    );
    ha.set("switch.crop_steering_auto_setpoints", "on");
    let p = "sensor.crop_steering_zone_1_";
    ha.set(&format!("{p}phase"), "P2");
    ha.set(&format!("{p}daily_water_app"), "42.5");
    ha.set(&format!("{p}irrigation_count_app"), "7");
    ha.set_with(&format!("{p}dryback_app"), "4", json!({ "peak_vwc": 63.5 }));
    let path = "/api/rooms/room-a/control-mode";
    let (status, body) = rig
        .ok("POST", path, json!({ "mode": "live", "confirm": "Room A" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["missing"].as_array().unwrap().len(), 1);
    let live = || rig.store.get_zone("room-a", 1).unwrap().unwrap().live;
    assert_eq!((live().daily_vol_l, live().phase), (0.0, Phase::P3));
    let accepted = json!({ "mode": "live", "confirm": "Room A", "accept_missing": true });
    let (status, body) = rig.ok("POST", path, accepted).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (
            live().phase,
            live().daily_vol_l,
            live().shot_count_today,
            live().peak_vwc
        ),
        (Phase::P2, 42.5, 7, 63.5)
    );
    assert_eq!(body["day_not_read"], json!([]));
    assert!(ha.commands().is_empty(), "{:?}", ha.commands());
}

/// What the Python controller wrote before today's lights-on is another day's.
#[tokio::test]
async fn an_old_day_of_the_python_system_is_not_taken_for_today() {
    let (ha, rig) = live().await;
    day_seen(&rig.store);
    ha.set("switch.demo_other_controller", "off");
    ha.set_with(
        "sensor.crop_steering_engine_config",
        "ok",
        json!({ "slug": "room-a", "room_name": "Room A", "prefix": "" }),
    );
    let p = "sensor.crop_steering_zone_1_";
    for (key, v) in [
        ("phase", "P2"),
        ("daily_water_app", "42.5"),
        ("irrigation_count_app", "7"),
    ] {
        let id = format!("{p}{key}");
        ha.set(&id, v);
        ha.with(|h| {
            let old = (chrono::Utc::now() - chrono::Duration::hours(25)).to_rfc3339();
            let row = h.states.get_mut(&id).unwrap();
            (row["last_reported"], row["last_updated"]) = (json!(old), json!(old));
        });
    }
    let go = json!({ "mode": "live", "confirm": "Room A" });
    let (status, body) = rig.ok("POST", "/api/rooms/room-a/control-mode", go).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["day_not_read"], json!(["Zone 1"]));
    let live = rig.store.get_zone("room-a", 1).unwrap().unwrap().live;
    assert_eq!((live.daily_vol_l, live.phase), (0.0, Phase::P3));
}

#[tokio::test]
async fn switching_ph_correction_off_and_on_at_once_ends_its_lock() {
    let (_ha, rig) = live().await;
    let key = "dosing:room-a";
    rig.store
        .put_runtime_state(key, &json!({ "ph": { "latch": "stopped" } }))
        .unwrap();
    let mut manifold = json!(rig.store.get_room("room-a").unwrap().unwrap().manifold);
    let mut locked = Vec::new();
    for on in [true, false, true] {
        manifold["auto_ph_correct_enabled"] = json!(on);
        let body = json!({ "manifold": manifold });
        let (status, answer) = rig.ok("PATCH", "/api/rooms/room-a", body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let book: Value = rig.store.get_runtime_state(key).unwrap().unwrap();
        locked.push(book["ph"]["latch"].is_string());
    }
    assert_eq!(locked, [true, false, false]);
}
