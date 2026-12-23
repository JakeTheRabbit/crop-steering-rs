//! The importer and the comparison, against a Home Assistant that shows a generic Python room.
#[path = "../../ha/tests/support/fake_ha.rs"]
mod fake_ha;

use chrono::{Duration, Utc};
use crop_steering_engine::{Phase, SteeringMode, SubstrateProfile};
use crop_steering_ha::client::HomeAssistantClient;
use crop_steering_server::{compare, import};
use crop_steering_store::Store;
use crop_steering_store::models::{ControlMode, DecisionRecord, OpenedDevice};
use fake_ha::{FakeHa, TOKEN};
use serde_json::{Value, json};

/// Room "demo_room" with two zones, as the Python integration publishes one.
async fn python_room() -> FakeHa {
    let ha = FakeHa::start().await;
    let p = "crop_steering_demo_room_";
    ha.set_with(
        &format!("sensor.{p}engine_config"),
        "ok",
        json!({
            "slug": "demo_room", "room_name": "Demo Room", "prefix": "demo_room_", "active": true,
            "substrate": "coco", "plumbing": "pump_mainline_valves",
            "pump": "switch.demo_pump", "mainline": "switch.demo_mainline",
            "valves": { "2": "switch.demo_relay_1", "1": "switch.demo_relay_3" },
            "active_zone_ids": [1, 2], "zone_names": { "1": "Table A", "2": "Table B" },
            "feed_ec_sensor": "sensor.demo_feed_ec", "feed_ph_sensor": "sensor.demo_feed_ph",
            "light_entity": "light.demo_lights", "enable_flag": format!("switch.{p}engine_enabled"),
            "water_level_sensor": "sensor.demo_tank",
            "feed_calibration": { "ec": { "gain": 1.1, "bias": -0.2 } }
        }),
    );
    ha.set_with(
        "sensor.demo_tank",
        "80",
        json!({ "unit_of_measurement": "%" }),
    );
    for id in ["pump", "mainline", "relay_1", "relay_3"] {
        ha.set(&format!("switch.demo_{id}"), "off");
    }
    ha.set_with(
        &format!("sensor.{p}ai_heartbeat"),
        "healthy",
        json!({ "enable_flag": format!("switch.{p}engine_enabled") }),
    );
    let numbers = [
        ("lights_on_hour", "7"),
        ("lights_off_hour", "19"),
        ("max_shot_duration", "600"),
        ("p1_target_vwc", "62"),
        ("p2_vwc_threshold", "55"),
        ("p2_shot_size", "4"),
        ("generative_dryback_target", "22"),
        ("vegetative_dryback_target", "14"),
        ("substrate_volume", "6"),
        ("drippers_per_plant", "2"),
        ("dripper_flow_rate", "2"),
        ("irrigation_ec_min", "1.2"),
        ("irrigation_ec_max", "3.5"),
        ("max_daily_volume", "120"),
        ("zone_1_plant_count", "10"),
        ("zone_2_plant_count", "8"),
        ("zone_2_p2_vwc_threshold", "51"),
        ("zone_1_min_daily_ml_per_plant", "500"),
    ];
    for (key, value) in numbers {
        ha.set(&format!("number.{p}{key}"), value);
    }
    for z in [1, 2] {
        ha.set(&format!("sensor.{p}vwc_zone_{z}"), "58");
        ha.set(&format!("sensor.{p}ec_zone_{z}"), "3.1");
        ha.set(&format!("select.{p}zone_{z}_irrigation_mode"), "steering");
    }
    ha.set(&format!("select.{p}zone_2_steering_mode"), "Vegetative");
    ha.set(&format!("switch.{p}engine_enabled"), "on");
    ha
}

async fn states(ha: &FakeHa) -> Vec<Value> {
    client(ha).all_states_raw().await.unwrap()
}

fn client(ha: &FakeHa) -> HomeAssistantClient {
    HomeAssistantClient::new(&ha.url, TOKEN).unwrap()
}

#[tokio::test]
async fn an_import_takes_the_python_room_over_in_shadow_with_watering_off() {
    let ha = python_room().await;
    let plan = import::plan(&states(&ha).await, "Pacific/Auckland", None, None).unwrap();
    let r = &plan.room;
    assert_eq!((r.id.as_str(), r.name.as_str()), ("demo_room", "Demo Room"));
    assert_eq!(r.timezone, "Pacific/Auckland");
    assert_eq!((r.lights_on_hour, r.lights_off_hour), (7.0, 19.0));
    assert_eq!(
        (r.substrate, r.max_shot_duration_s),
        (SubstrateProfile::Coco, 600.0)
    );
    assert_eq!((r.feed_ec_min, r.feed_ec_max), (1.2, 3.5));
    assert_eq!(r.hardware.pump_entity.as_deref(), Some("switch.demo_pump"));
    assert_eq!(
        r.hardware.tank_level_entity.as_deref(),
        Some("sensor.demo_tank")
    );
    assert_eq!(
        r.hardware.other_controller_switch_entity.as_deref(),
        Some("switch.crop_steering_demo_room_engine_enabled")
    );
    let cal = r.feed_ec_cal.as_ref().unwrap();
    assert_eq!((cal.slope, cal.offset), (1.1, -0.2));

    let [a, b] = &plan.zones[..] else {
        panic!("{:?}", plan.zones)
    };
    assert_eq!(
        (a.name.as_str(), a.valve_entity.as_deref()),
        ("Table A", Some("switch.demo_relay_3"))
    );
    assert_eq!(
        (a.plant_count, a.substrate_l_per_plant, a.dripper_flow_lph),
        (10, 6.0, 2.0)
    );
    // The zone's own number wins over the room's; the dryback follows the zone's own steering.
    assert_eq!((a.params.p2_threshold, b.params.p2_threshold), (55.0, 51.0));
    assert_eq!(
        (a.params.dryback_target, b.params.dryback_target),
        (22.0, 14.0)
    );
    assert_eq!(a.params.min_daily_volume, 5.0);
    assert_eq!(r.steering_mode, SteeringMode::Generative);
    assert!(a.enabled && b.enabled);
    assert!(plan.missing.is_empty(), "{:?}", plan.missing);

    assert_eq!(b.valve_entity.as_deref(), Some("switch.demo_relay_1"));
    let shown = plan.to_string();
    for part in [
        "not in the order of their names",
        "switch.demo_relay_3",
        "sensor.crop_steering_demo_room_vwc_zone_1",
        "reads 58",
        // 10 plants, 2 drippers of 2 L/h
        "0.67 L/min",
    ] {
        assert!(shown.contains(part), "{part} not in {shown}");
    }

    let store = Store::open_in_memory().unwrap();
    import::write(&store, &plan, false, false).unwrap();
    let saved = store.get_room("demo_room").unwrap().unwrap();
    assert_eq!(saved.control_mode, ControlMode::Shadow);
    assert!(!saved.watering_enabled);
    // Nothing was sent to Home Assistant.
    assert!(ha.commands().is_empty(), "{:?}", ha.commands());

    assert!(import::write(&store, &plan, false, false).is_err());
    let opened = OpenedDevice {
        entity_id: "switch.demo_pump".into(),
        room_id: "demo_room".into(),
        at: Utc::now(),
    };
    store.note_opened(&opened).unwrap();
    let e = import::write(&store, &plan, true, false).unwrap_err();
    assert!(e.to_string().contains("switch.demo_pump"), "{e}");
    store.clear_opened("switch.demo_pump").unwrap();
    import::write(&store, &plan, true, false).unwrap();
    store
        .set_control_mode("demo_room", ControlMode::Live, "test")
        .unwrap();
    assert!(import::write(&store, &plan, true, false).is_err());
}

#[tokio::test]
async fn what_an_import_cannot_find_is_named_and_never_guessed() {
    let ha = python_room().await;
    let p = "crop_steering_demo_room_";
    ha.with(|i| {
        i.states.remove(&format!("number.{p}zone_1_plant_count"));
        i.states.remove(&format!("sensor.{p}vwc_zone_2"));
        i.states.remove(&format!("number.{p}lights_off_hour"));
    });
    let plan = import::plan(&states(&ha).await, "Etc/UTC", None, None).unwrap();
    let text = plan.missing.join("\n");
    for part in [
        "Table A: the number of plants",
        "Table B: its moisture sensor",
        "lights-on and lights-off",
    ] {
        assert!(text.contains(part), "{part} not in {text}");
    }
    // A zone whose shot cannot be sized is off.
    assert!(!plan.zones[0].enabled);
    assert_eq!(plan.zones[0].plant_count, 0);
    // The placeholder hours are not shown as if they were the room's.
    assert!(plan.to_string().contains("lights NOT KNOWN"), "{plan}");

    // Not saved, and says why; saved only on a person's word, switched off.
    let store = Store::open_in_memory().unwrap();
    let e = import::write(&store, &plan, false, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("Table A: the number of plants"), "{e}");
    assert!(store.room_ids().unwrap().is_empty());
    import::write(&store, &plan, false, true).unwrap();
    let room = store.get_room("demo_room").unwrap().unwrap();
    assert!(!room.active && !room.watering_enabled);
}

#[tokio::test]
async fn a_map_that_contradicts_itself_is_not_taken_over() {
    let id = "sensor.crop_steering_demo_room_engine_config";
    let with = async |change: Value| {
        let ha = python_room().await;
        let mut desc = states(&ha)
            .await
            .into_iter()
            .find(|s| s["entity_id"] == id)
            .unwrap()["attributes"]
            .clone();
        for (k, v) in change.as_object().unwrap() {
            desc[k] = v.clone();
        }
        ha.set_with(id, "ok", desc);
        import::plan(&states(&ha).await, "Etc/UTC", None, None)
            .unwrap()
            .missing
            .join("\n")
    };
    for (change, said) in [
        (
            json!({ "valves": { "1": "switch.demo_relay_1", "2": "switch.demo_relay_1" } }),
            "a switch each for Table A and Table B",
        ),
        (
            json!({ "valves": { "1": "switch.demo_relay_9", "2": "switch.demo_relay_1" } }),
            "Home Assistant does not have it",
        ),
        (
            json!({ "valves": { "2": "switch.demo_relay_1" } }),
            "Table A: its valve",
        ),
        (json!({ "mainline": "" }), "the main-line valve"),
        (
            json!({ "plumbing": "valves_only" }),
            "agreement on the pump",
        ),
        (json!({ "plumbing": "new_kind" }), "a plumbing layout"),
    ] {
        let missing = with(change.clone()).await;
        assert!(missing.contains(said), "{change}: {missing}");
    }
}

#[tokio::test]
async fn the_kill_switch_is_the_one_the_running_controller_obeys() {
    let ha = python_room().await;
    ha.set_with(
        "sensor.crop_steering_demo_room_ai_heartbeat",
        "healthy",
        json!({ "enable_flag": "input_boolean.demo_old_flag" }),
    );
    let plan = import::plan(&states(&ha).await, "Etc/UTC", None, None).unwrap();
    assert_eq!(
        plan.room.hardware.other_controller_switch_entity.as_deref(),
        Some("input_boolean.demo_old_flag")
    );
}

#[tokio::test]
async fn what_waters_in_another_way_there_is_named_and_kept_on_the_room() {
    let ha = python_room().await;
    let p = "crop_steering_demo_room_";
    ha.set(&format!("switch.{p}auto_setpoints"), "on");
    ha.set(&format!("switch.{p}steer_on_room_average"), "on");
    let recipe = |ec: Value| {
        ha.set_with(
            &format!("sensor.{p}dosing_config"),
            "ok",
            json!({ "feed": { "ec": ec } }),
        )
    };
    recipe(json!(2.4));
    let read = async || import::plan(&states(&ha).await, "Etc/UTC", None, None).unwrap();
    // With a feed EC probe the recipe's EC is never used.
    let plan = read().await;
    assert_eq!(plan.unported.len(), 1, "{:?}", plan.unported);
    assert!(plan.unported[0].contains("automatic setpoints"));
    assert!(plan.missing.is_empty());
    assert!(plan.room.options.steer_on_room_average);

    let desc = format!("sensor.{p}engine_config");
    ha.with(|h| {
        let row = h.states.get_mut(&desc).unwrap();
        row["attributes"]["feed_ec_sensor"] = Value::Null;
    });
    let plan = read().await;
    assert_eq!(plan.unported.len(), 2, "{:?}", plan.unported);
    assert!(plan.unported[1].contains("2.4"));
    assert!(plan.to_string().contains("MISSING HERE"), "{plan}");
    let store = Store::open_in_memory().unwrap();
    import::write(&store, &plan, false, false).unwrap();
    let saved = store.get_room("demo_room").unwrap().unwrap();
    assert_eq!(saved.runtime.unported, plan.unported);

    ha.set(&format!("switch.{p}auto_setpoints"), "off");
    ha.set(&format!("switch.{p}steer_on_room_average"), "off");
    recipe(Value::Null);
    let plan = read().await;
    assert!(plan.unported.is_empty() && !plan.room.options.steer_on_room_average);
}

#[tokio::test]
async fn a_setting_that_cannot_be_read_now_stops_the_import() {
    let ha = python_room().await;
    ha.set(
        "number.crop_steering_demo_room_p1_target_vwc",
        "unavailable",
    );
    let plan = import::plan(&states(&ha).await, "Etc/UTC", None, None).unwrap();
    assert!(
        plan.unreadable
            .contains("number.crop_steering_demo_room_p1_target_vwc")
    );
    let store = Store::open_in_memory().unwrap();
    assert!(import::write(&store, &plan, false, false).is_err());
    assert!(store.room_ids().unwrap().is_empty());
}

#[tokio::test]
async fn several_rooms_need_a_choice_and_an_unknown_one_is_refused() {
    let ha = python_room().await;
    ha.set_with(
        "sensor.crop_steering_other_engine_config",
        "ok",
        json!({ "slug": "other", "room_name": "Other", "prefix": "other_" }),
    );
    let s = states(&ha).await;
    let e = import::plan(&s, "Etc/UTC", None, None)
        .unwrap_err()
        .to_string();
    assert!(e.contains("demo_room") && e.contains("other"), "{e}");
    assert!(import::plan(&s, "Etc/UTC", Some("nowhere"), None).is_err());
    assert!(import::plan(&s, "Etc/UTC", Some("Demo Room"), None).is_ok());
    assert!(import::plan(&[], "Etc/UTC", None, None).is_err());
}

/// Zone 1 of the demo room beside a Python controller: ours decides every `poll` seconds, Python writes
/// its heartbeat every 60 s by a clock 7 s ahead. Times are minutes ago.
struct Beside {
    ha: FakeHa,
    store: Store,
    now: chrono::DateTime<Utc>,
}

impl Beside {
    async fn new() -> Self {
        let ha = python_room().await;
        let store = Store::open_in_memory().unwrap();
        let plan = import::plan(&states(&ha).await, "Etc/UTC", None, None).unwrap();
        import::write(&store, &plan, false, false).unwrap();
        Self {
            ha,
            store,
            now: Utc::now(),
        }
    }

    fn ago(&self, min: f64) -> chrono::DateTime<Utc> {
        self.now - Duration::milliseconds((min * 60_000.0) as i64)
    }

    fn ours(&self, from: f64, poll: i64, shots: &[f64]) {
        let step = poll as f64 / 60.0;
        let n = (from / step) as i64;
        let log: Vec<_> = (0..=n)
            .rev()
            .map(|k| {
                let min = k as f64 * step;
                let fire = shots.iter().any(|s| (s - min).abs() < step / 2.0);
                DecisionRecord {
                    at: self.ago(min),
                    room_id: "demo_room".into(),
                    zone_id: 1,
                    control_mode: ControlMode::Shadow,
                    inputs: None,
                    phase_before: Phase::P2,
                    phase: if min > 170.0 { Phase::P1 } else { Phase::P2 },
                    p2_threshold: Some(55.0),
                    fire,
                    kind: if fire { "p2_topup" } else { "wait" }.into(),
                    reason: "moisture over the threshold".into(),
                    size_pct: 4.0,
                    duration_s: if fire { 120 } else { 0 },
                    litres: 0.0,
                    blocked_by: None,
                    outcome: if fire { "would_fire" } else { "idle" }.into(),
                }
            })
            .collect();
        self.store.log_decisions(&log).unwrap();
    }

    fn history(&self, id: &str, rows: Vec<(f64, String)>) {
        let rows = rows
            .into_iter()
            .map(|(m, s)| (self.ago(m) + Duration::seconds(7), s))
            .collect();
        self.ha.with(|i| i.history.insert(id.into(), rows));
    }

    /// `down`: from and to when it was stopped. After a start it writes its last shot's time again.
    fn python(&self, shots: &[f64], down: Option<(f64, f64)>) {
        let p = "sensor.crop_steering_demo_room_";
        let mut beats = Vec::new();
        for k in (0..=200).rev() {
            let min = k as f64;
            match down {
                Some((from, to)) if min <= from && min > to => {
                    if min == from {
                        beats.push((min, "stopped".to_string()));
                    }
                }
                _ => beats.push((min, "healthy".to_string())),
            }
        }
        self.history(&format!("{p}ai_heartbeat"), beats);
        self.history(&format!("{p}zone_1_phase"), vec![(200.0, "P2".into())]);
        let mut valve = vec![(200.0, "off".to_string())];
        let mut stamps = vec![(200.0, "unknown".to_string())];
        for s in shots {
            valve.push((*s, "on".into()));
            valve.push((s - 2.0, "off".into()));
            stamps.push((s - 2.0, self.ago(s - 2.0).to_rfc3339()));
        }
        if let Some((_, to)) = down {
            if let Some(last) = shots.iter().copied().filter(|s| *s > to).reduce(f64::min) {
                stamps.push((to, "unavailable".into()));
                stamps.push((to - 0.1, self.ago(last - 2.0).to_rfc3339()));
            }
            stamps.sort_by(|a, b| b.0.total_cmp(&a.0));
        }
        self.history("switch.demo_relay_3", valve);
        self.history(&format!("{p}zone_1_last_irrigation_app"), stamps);
    }

    async fn report(&self) -> String {
        let text = compare::run(&self.store, &client(&self.ha), "demo_room", 4, 10)
            .await
            .unwrap();
        assert!(self.ha.commands().is_empty());
        text
    }
}

#[track_caller]
fn has(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "{part:?} not in\n{text}");
    }
}

#[tokio::test]
async fn the_comparison_names_the_same_the_missed_and_the_extra_shot() {
    let b = Beside::new().await;
    b.ours(180.0, 15, &[100.0, 40.0]);
    b.python(&[98.0, 70.0], None);
    // A valve opened by hand as well.
    b.ha.with(|i| {
        let rows = i.history.get_mut("switch.demo_relay_3").unwrap();
        rows.push((b.now - Duration::minutes(20), "on".into()));
        rows.push((b.now - Duration::minutes(19), "off".into()));
    });
    let text = b.report().await;
    has(
        &text,
        &[
            "Total: 1 shots the same, 1 missed, 1 extra",
            "MISSED",
            "Python gave 120 s",
            "Python recorded no shot",
            "P1 here, P2 in Python",
            // Ours looked for 3 of the 4 hours.
            "3.0 h from both",
            "Total: 1 of 2 zones compared, over 3.0 h each on average of the 4 h asked for",
            // Zone 2 logged nothing: said, not counted as agreement.
            "NOT COMPARED: there is no time in which both have data",
        ],
    );
}

#[tokio::test]
async fn a_fast_poll_beside_a_slow_one_pairs_each_shot_once() {
    let b = Beside::new().await;
    // Two of ours are near Python's one at 128; and at 60 the order decides: 60-55 and 52-45, though
    // 52 and 55 are the closest two.
    b.ours(180.0, 15, &[150.25, 130.0, 126.0, 60.0, 52.0]);
    b.python(&[149.0, 128.0, 55.0, 45.0], None);
    let text = b.report().await;
    has(&text, &["Total: 4 shots the same, 0 missed, 1 extra"]);
    assert_eq!(text.matches("  same ").count(), 4, "{text}");
}

#[tokio::test]
async fn a_restart_of_the_python_controller_is_not_judged() {
    let b = Beside::new().await;
    // Down from 100 to 88 minutes ago: ours at 95 has nothing to be laid beside. The shot before it is
    // reported twice and is one shot.
    b.ours(180.0, 15, &[120.0, 95.0, 50.0]);
    b.python(&[119.0, 50.0], Some((100.0, 88.0)));
    let text = b.report().await;
    has(
        &text,
        &[
            "Total: 2 shots the same, 0 missed, 0 extra",
            "1 shots fall where only one controller has data: not judged",
            "nothing from Python",
            "2.8 h from both",
        ],
    );
    assert_eq!(text.matches("  other ").count(), 0, "{text}");
}

#[tokio::test]
async fn no_data_is_never_an_agreement() {
    // Python's side was never recorded.
    let b = Beside::new().await;
    b.ours(180.0, 15, &[100.0]);
    let text = b.report().await;
    has(
        &text,
        &[
            "no history of the Python controller's heartbeat",
            "NOTHING COMPARED",
        ],
    );
    assert!(!text.contains("the same"), "{text}");

    // It ran, but its valve is not recorded: its shots are not known, so ours is not extra.
    b.python(&[98.0], None);
    b.ha.with(|i| i.history.remove("switch.demo_relay_3"));
    let text = b.report().await;
    has(
        &text,
        &["Shots: NOT COMPARED", "shots not compared in 1 zones"],
    );
    assert!(
        !text.contains("shots the same") && !text.contains("EXTRA"),
        "{text}"
    );

    // Ours never ran.
    let b = Beside::new().await;
    b.python(&[98.0], None);
    let text = b.report().await;
    has(&text, &["0.0 h from this controller", "NOTHING COMPARED"]);
    assert!(
        !text.contains("the same") && !text.contains("MISSED"),
        "{text}"
    );
}
