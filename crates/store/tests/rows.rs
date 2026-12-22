//! What the store must keep: old rows, everybody's edits, and a bounded decision log.
use chrono::{DateTime, Duration, TimeZone, Utc};
use crop_steering_engine::{AlertSeverity, Phase, ZoneParams};
use crop_steering_store::Store;
use crop_steering_store::models::*;
use serde_json::Value;

fn old_rows() -> Value {
    serde_json::from_str(include_str!("fixtures/rows_before_parity.json")).unwrap()
}

/// A database file as the code before the rebuild wrote it.
fn old_database() -> (Store, std::path::PathBuf) {
    let rows = old_rows();
    let path = std::env::temp_dir().join(format!("crop-old-{}.db", uuid::Uuid::new_v4()));
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE kv_settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL);
         CREATE TABLE rooms (id TEXT PRIMARY KEY, data_json TEXT NOT NULL);
         CREATE TABLE zones (room_id TEXT NOT NULL, id INTEGER NOT NULL, data_json TEXT NOT NULL,
                             PRIMARY KEY (room_id, id));
         CREATE TABLE active_shots (id TEXT PRIMARY KEY, room_id TEXT NOT NULL, zone_id INTEGER NOT NULL,
                                    data_json TEXT NOT NULL);",
    )
    .unwrap();
    let put = |sql: &str, row: &str| conn.execute(sql, [rows[row].to_string()]).unwrap();
    put(
        "INSERT INTO kv_settings VALUES ('app_settings', ?1)",
        "settings",
    );
    put("INSERT INTO rooms VALUES ('flower-1', ?1)", "room");
    put("INSERT INTO zones VALUES ('flower-1', 1, ?1)", "zone");
    put(
        "INSERT INTO active_shots VALUES ('old', 'flower-1', 1, ?1)",
        "active_shot",
    );
    drop(conn);
    (Store::open(&path).unwrap(), path)
}

#[test]
fn a_database_of_the_code_before_loads_and_keeps_its_settings() {
    let (store, path) = old_database();
    let rows = old_rows();
    let room = store.get_room("flower-1").unwrap().unwrap();
    assert_eq!(
        room.control_mode,
        ControlMode::Shadow,
        "no old room may switch anything by itself"
    );
    assert_eq!(room.options, RoomOptions::default());
    assert_eq!(Value::from(room.name.clone()), rows["room"]["name"]);
    assert_eq!(
        Value::from(room.watering_enabled),
        rows["room"]["watering_enabled"]
    );
    let zone = store.get_zone("flower-1", 1).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(zone.params.p2_threshold).unwrap(),
        rows["zone"]["params"]["p2_threshold"]
    );
    assert_eq!(
        Some(zone.live.daily_vol_l),
        rows["zone"]["live"]["daily_vol_l"].as_f64()
    );
    assert!(zone.live.last_shot_at.is_some());
    // What it never kept is unknown, not made up.
    assert_eq!(
        (zone.live.phase_started_at, zone.live.shot_gain),
        (None, None)
    );
    let shot = &store.list_active_shots().unwrap()[0];
    assert!(shot.opened.is_empty() && shot.flow_lps == 0.0 && shot.counted_to.is_none());
    assert_eq!(store.get_settings().unwrap().poll_interval_s, 15);
    // And it is written back without losing a setting.
    store.update_room("flower-1", |r| r.grow_day += 1).unwrap();
    store
        .update_zone("flower-1", 1, |z| z.live.phase = Phase::P2)
        .unwrap();
    let again = Store::open(&path)
        .unwrap()
        .get_room("flower-1")
        .unwrap()
        .unwrap();
    assert_eq!(again.grow_day, room.grow_day + 1);
    assert_eq!(
        serde_json::to_value(&again.hardware).unwrap(),
        serde_json::to_value(&room.hardware).unwrap()
    );
    drop(store);
    let _ = std::fs::remove_file(path);
}

fn seeded() -> Store {
    let store = Store::open_in_memory().unwrap();
    let rows = old_rows();
    store
        .upsert_room(&serde_json::from_value(rows["room"].clone()).unwrap())
        .unwrap();
    store
        .upsert_zone(&serde_json::from_value(rows["zone"].clone()).unwrap())
        .unwrap();
    store
}

#[test]
fn two_holders_of_a_row_keep_each_others_changes() {
    let store = seeded();
    let mut controllers = store.get_room("flower-1").unwrap().unwrap();
    let mut zone = store.get_zone("flower-1", 1).unwrap().unwrap();
    // A person acts while the controller holds its copies.
    store
        .update_room("flower-1", |r| {
            (r.watering_enabled, r.feed_ec_max) = (false, 2.9);
            r.hardware_fault_latch = Some("stuck".into());
        })
        .unwrap();
    store
        .update_zone("flower-1", 1, |z| {
            (z.enabled, z.manual_override, z.params.p1_target) = (false, true, 58.0)
        })
        .unwrap();
    controllers.env.feed_ec = Some(2.2);
    zone.live.phase = Phase::P3;
    zone.live.daily_vol_l = 33.0;
    store.upsert_room(&controllers).unwrap();
    store.upsert_zone(&zone).unwrap();
    let room = store.get_room("flower-1").unwrap().unwrap();
    assert!(!room.watering_enabled && room.hardware_fault_latch.is_some());
    assert_eq!((room.feed_ec_max, room.env.feed_ec), (2.9, Some(2.2)));
    let now = store.get_zone("flower-1", 1).unwrap().unwrap();
    assert!(!now.enabled && now.manual_override);
    assert_eq!(
        (now.params.p1_target, now.live.phase, now.live.daily_vol_l),
        (58.0, Phase::P3, 33.0)
    );
    // The same copy saved again undoes nothing either.
    store
        .update_zone("flower-1", 1, |z| z.live.daily_vol_l = 40.0)
        .unwrap();
    store.upsert_zone(&zone).unwrap();
}

#[test]
fn what_a_holder_took_out_of_a_row_stays_out() {
    let store = seeded();
    store
        .update_zone("flower-1", 1, |z| {
            z.live.vwc_offsets = [("sensor.a".into(), 1.0), ("sensor.b".into(), 2.0)].into()
        })
        .unwrap();
    let mut zone = store.get_zone("flower-1", 1).unwrap().unwrap();
    store
        .update_zone("flower-1", 1, |z| z.enabled = false)
        .unwrap();
    zone.live.vwc_offsets.remove("sensor.a");
    store.upsert_zone(&zone).unwrap();
    let now = store.get_zone("flower-1", 1).unwrap().unwrap();
    assert_eq!(now.live.vwc_offsets, [("sensor.b".into(), 2.0)].into());
    assert!(!now.enabled);
}

#[test]
fn saving_a_room_never_makes_it_live() {
    let store = seeded();
    let mut room = store.get_room("flower-1").unwrap().unwrap();
    room.control_mode = ControlMode::Live;
    store.upsert_room(&room).unwrap();
    assert_eq!(
        store.get_room("flower-1").unwrap().unwrap().control_mode,
        ControlMode::Shadow
    );
    // A new room cannot come in live either, nor can the update call do it.
    room.id = "new".into();
    room.loaded = Loaded::default();
    store.upsert_room(&room).unwrap();
    store
        .update_room("new", |r| r.control_mode = ControlMode::Live)
        .unwrap();
    assert_eq!(
        store.get_room("new").unwrap().unwrap().control_mode,
        ControlMode::Shadow
    );
    store
        .set_control_mode("new", ControlMode::Live, "by a person")
        .unwrap();
    assert_eq!(
        store.get_room("new").unwrap().unwrap().control_mode,
        ControlMode::Live
    );
    // And a stale copy does not put it back.
    store.upsert_room(&room).unwrap();
    assert_eq!(
        store.get_room("new").unwrap().unwrap().control_mode,
        ControlMode::Live
    );
}

fn row(at: DateTime<Utc>) -> DecisionRecord {
    DecisionRecord {
        at,
        room_id: "r".into(),
        zone_id: 1,
        control_mode: ControlMode::Shadow,
        inputs: None,
        phase_before: Phase::P2,
        phase: Phase::P2,
        p2_threshold: None,
        fire: false,
        kind: "idle".into(),
        reason: String::new(),
        size_pct: 0.0,
        duration_s: 0,
        litres: 0.0,
        blocked_by: None,
        outcome: "idle".into(),
    }
}

#[test]
fn decisions_are_kept_a_week() {
    let store = Store::open_in_memory().unwrap();
    let start = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
    let days = |from: i64, to: i64| -> Vec<_> {
        (from * 24 * 6..to * 24 * 6)
            .map(|i| row(start + Duration::minutes(i * 10)))
            .collect()
    };
    for r in days(0, 20) {
        store.log_decisions(&[r]).unwrap();
    }
    let kept = store.list_decisions("r", None, start, 100_000).unwrap();
    let first = kept[0].at;
    let last = kept.last().unwrap().at;
    assert!(
        last - first >= Duration::days(7) && last - first < Duration::days(11),
        "{first} to {last}"
    );
    let since = last - Duration::hours(1);
    let recent = store.list_decisions("r", Some(1), since, 100_000).unwrap();
    assert_eq!(recent.len(), 7);
    assert!(
        store
            .list_decisions("r", Some(2), start, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_undone_change_leaves_later_edits_alone() {
    let store = seeded();
    let before = store.get_zone("flower-1", 1).unwrap().unwrap().params;
    let after = ZoneParams {
        p2_shot_size: before.p2_shot_size + 1.0,
        ..before.clone()
    };
    store
        .update_zone("flower-1", 1, |z| z.params = after.clone())
        .unwrap();
    store
        .record_change(&ChangeLogEntry {
            id: "c".into(),
            room_id: Some("flower-1".into()),
            zone_id: Some(1),
            actor: "ai:setpoints".into(),
            summary: String::new(),
            entity_type: "zone_params".into(),
            before_json: serde_json::to_string(&before).unwrap(),
            after_json: serde_json::to_string(&after).unwrap(),
            reverted: false,
            created_at: Utc::now(),
        })
        .unwrap();
    store
        .update_zone("flower-1", 1, |z| z.params.p1_target = 55.5)
        .unwrap();
    store.revert_change("c").unwrap();
    let now = store.get_zone("flower-1", 1).unwrap().unwrap().params;
    assert_eq!(
        (now.p2_shot_size, now.p1_target),
        (before.p2_shot_size, 55.5)
    );
}

#[test]
fn a_change_that_can_not_be_undone_is_not_marked_undone() {
    let store = seeded();
    let params = serde_json::to_string(&store.get_zone("flower-1", 1).unwrap().unwrap().params);
    let params = params.unwrap();
    let case = |id: &str, kind: &str, zone_id, json: &str| {
        store
            .record_change(&ChangeLogEntry {
                id: id.into(),
                room_id: Some("flower-1".into()),
                zone_id,
                actor: "a person".into(),
                summary: "Something".into(),
                entity_type: kind.into(),
                before_json: json.into(),
                after_json: json.into(),
                reverted: false,
                created_at: Utc::now(),
            })
            .unwrap();
    };
    case("room", "room", None, "{}");
    case("no-zone", "zone_params", None, &params);
    case("gone", "zone_params", Some(9), &params);
    case("broken", "zone_params", Some(1), "{");
    for id in ["room", "no-zone", "gone", "broken"] {
        assert!(store.revert_change(id).is_err(), "{id}");
    }
    assert!(store.list_changes(10).unwrap().iter().all(|c| !c.reverted));
    case("good", "zone_params", Some(1), &params);
    assert!(store.revert_change("good").unwrap().unwrap().reverted);
    assert!(store.revert_change("nobody").unwrap().is_none());
}

#[test]
fn an_alert_is_raised_once_and_a_dismissed_one_keeps_quiet_for_a_while() {
    let store = seeded();
    let t = Utc::now();
    let raise = |at| {
        store
            .raise_alert_at(
                at,
                "CS-312",
                AlertSeverity::Critical,
                Some("flower-1".into()),
                Some(1),
                "t",
                "m",
            )
            .unwrap()
    };
    store
        .update_zone("flower-1", 1, |z| {
            (z.live.max_run_latched_at, z.live.capped_in_a_row) = (Some(t), 3);
        })
        .unwrap();
    let (first, _) = raise(t);
    let (second, _) = raise(t + Duration::minutes(1));
    assert_eq!(first.id, second.id);
    assert_eq!(store.list_alerts(true).unwrap().len(), 1);
    assert!(store.dismiss_alert(&first.id).unwrap());
    let live = store.get_zone("flower-1", 1).unwrap().unwrap().live;
    assert_eq!(
        (live.max_run_latched_at, live.capped_in_a_row),
        (None, 0),
        "the zone waters again"
    );
    raise(Utc::now() + Duration::minutes(5));
    assert_eq!(store.list_alerts(true).unwrap().len(), 0);
    raise(Utc::now() + Duration::minutes(40));
    assert_eq!(store.list_alerts(true).unwrap().len(), 1);
}

#[test]
fn a_fresh_zone_and_room_know_nothing() {
    let live = ZoneLiveState::default();
    assert_eq!(
        (live.vwc, live.ec, live.ec_smooth, live.shot_gain),
        (None, None, None, None)
    );
    assert_eq!(
        (
            live.peak_vwc,
            live.daily_vol_l,
            live.dryback_pct,
            live.dryback_rate
        ),
        (0.0, 0.0, 0.0, 0.0)
    );
    let env = RoomEnvironment::default();
    let readings = [
        env.feed_ec,
        env.feed_ph,
        env.tank_level_pct,
        env.air_temp_c,
        env.humidity_pct,
        env.vpd_kpa,
    ];
    assert_eq!(readings, [None; 6]);
}
