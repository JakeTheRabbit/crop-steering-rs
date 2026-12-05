use chrono::{Duration, Utc};
use crop_steering_controller::{Controller, actuator, ai, monitors, safety};
use crop_steering_engine::{AlertSeverity, TimerKind, TimerProgram, TimerWindow};
use crop_steering_ha::HardwareBackend;
use crop_steering_ha::simulator::{DemoSimulator, seed_demo_data};
use crop_steering_store::Store;
use crop_steering_store::models::{ActiveShotRecord, AlertRule, IrrigationMode};
use std::sync::Arc;

#[tokio::test]
async fn startup_crash_recovery_closes_stuck_hardware_and_raises_cs308() {
    let store = Store::open_in_memory().unwrap();
    seed_demo_data(&store).unwrap();
    let sim = Arc::new(DemoSimulator::new());

    // Simulate a valve & pump left ON after a mid-shot crash
    sim.set_switch_with_readback("switch.f1_irrigation_pump", true)
        .await
        .unwrap();
    sim.set_switch_with_readback("switch.f1_zone_1_valve", true)
        .await
        .unwrap();
    store
        .record_active_shot(&ActiveShotRecord {
            id: "crashed-shot-1".into(),
            room_id: "flower-1".into(),
            zone_id: 1,
            pump_entity: Some("switch.f1_irrigation_pump".into()),
            main_line_entity: Some("switch.f1_mainline_valve".into()),
            valve_entity: "switch.f1_zone_1_valve".into(),
            started_at: Utc::now() - Duration::minutes(3),
            expected_end_at: Utc::now() - Duration::minutes(1),
            duration_s: 120,
        })
        .unwrap();

    let recovered = actuator::recover_interrupted_shots(&store, sim.as_ref())
        .await
        .unwrap();
    assert_eq!(recovered, 1);

    // Hardware must now be forced OFF
    assert_eq!(
        sim.read_entity("switch.f1_zone_1_valve")
            .await
            .unwrap()
            .unwrap()
            .is_on(),
        Some(false)
    );
    assert_eq!(
        sim.read_entity("switch.f1_irrigation_pump")
            .await
            .unwrap()
            .unwrap()
            .is_on(),
        Some(false)
    );

    // Room must be fault-latched with watering disabled and CS-308 raised
    let room = store.get_room("flower-1").unwrap().unwrap();
    assert!(room.hardware_fault_latch.is_some());
    assert!(!room.watering_enabled);
    let alerts = store.list_alerts(true).unwrap();
    assert!(alerts.iter().any(|a| a.code == "CS-308"));
}

#[tokio::test]
async fn safety_guard_chain_blocks_fail_closed_on_every_critical_condition() {
    let store = Store::open_in_memory().unwrap();
    seed_demo_data(&store).unwrap();
    let sim = Arc::new(DemoSimulator::new());

    let mut room = store.get_room("flower-1").unwrap().unwrap();
    let zone = store.get_zone("flower-1", 1).unwrap().unwrap();

    // Baseline passes
    assert!(safety::evaluate_guards(&room, &zone, sim.as_ref(), false).await.allowed);

    // 1. Kill switch off blocks
    room.watering_enabled = false;
    assert!(!safety::evaluate_guards(&room, &zone, sim.as_ref(), false).await.allowed);
    room.watering_enabled = true;

    // 2. Tank low -> CS-901
    room.env.tank_level_pct = Some(8.0);
    let r = safety::evaluate_guards(&room, &zone, sim.as_ref(), false).await;
    assert!(!r.allowed);
    assert_eq!(r.code, Some("CS-901"));
    room.env.tank_level_pct = Some(75.0);

    // 3. Feed pH out of band -> CS-808
    room.env.feed_ph = Some(7.4);
    let r = safety::evaluate_guards(&room, &zone, sim.as_ref(), false).await;
    assert!(!r.allowed);
    assert_eq!(r.code, Some("CS-808"));
    room.env.feed_ph = Some(5.9);

    // 4. Waste valve open -> CS-316
    sim.set_switch_with_readback("switch.f1_waste_valve", true)
        .await
        .unwrap();
    let r = safety::evaluate_guards(&room, &zone, sim.as_ref(), false).await;
    assert!(!r.allowed);
    assert_eq!(r.code, Some("CS-316"));
    sim.set_switch_with_readback("switch.f1_waste_valve", false)
        .await
        .unwrap();

    // 5. Invalid max_shot_duration_s (< 5s) -> CS-203
    room.max_shot_duration_s = 2.0;
    let r = safety::evaluate_guards(&room, &zone, sim.as_ref(), false).await;
    assert!(!r.allowed);
    assert_eq!(r.code, Some("CS-203"));
}

#[tokio::test]
async fn live_timer_executes_once_and_deduplicates_slot() {
    let store = Store::open_in_memory().unwrap();
    seed_demo_data(&store).unwrap();
    let sim = Arc::new(DemoSimulator::new());

    // Set veg-1 zone 2 to Timer mode with a one-off timer right now
    let mut z2 = store.get_zone("veg-1", 2).unwrap().unwrap();
    z2.irrigation_mode = IrrigationMode::Timer;
    let shots_before = z2.live.shot_count_today;
    store.upsert_zone(&z2).unwrap();

    store
        .upsert_timer(&TimerProgram {
            id: "one-off-now".into(),
            room_id: "veg-1".into(),
            name: "Immediate Test Pulse".into(),
            kind: TimerKind::OneOff,
            zones: vec![2],
            duration_s: 30.0,
            active: true,
            window: TimerWindow::All,
            sync_time: None,
            interval_min: None,
            frequency_per_day: None,
            start_at: Some(Utc::now() - Duration::seconds(10)),
        })
        .unwrap();

    let ctrl = Controller::new(store.clone(), sim);
    ctrl.tick_all_rooms(1.0).await.unwrap();
    let after_first = store.get_zone("veg-1", 2).unwrap().unwrap().live.shot_count_today;
    assert_eq!(after_first, shots_before + 1);

    // Second tick within same minute must NOT double-fire
    ctrl.tick_all_rooms(1.0).await.unwrap();
    let after_second = store.get_zone("veg-1", 2).unwrap().unwrap().live.shot_count_today;
    assert_eq!(after_second, shots_before + 1);
}

#[tokio::test]
async fn custom_alert_rule_fires_with_cooldown() {
    let store = Store::open_in_memory().unwrap();
    seed_demo_data(&store).unwrap();
    let sim = Arc::new(DemoSimulator::new());

    store
        .upsert_alert_rule(&AlertRule {
            id: "rule-test-tank".into(),
            name: "Test Tank Rule".into(),
            enabled: true,
            room_id: Some("flower-1".into()),
            metric: "tank_low".into(),
            threshold: 90.0, // Flower 1 is at 76%, triggers immediately
            severity: AlertSeverity::Warning,
            cooldown_min: 30,
            notify_target: None,
            last_fired_at: None,
        })
        .unwrap();

    let room = store.get_room("flower-1").unwrap().unwrap();
    let zones = store.list_zones("flower-1").unwrap();
    monitors::evaluate_alert_rules(&store, sim.as_ref(), &room, &zones)
        .await
        .unwrap();

    let rules = store.list_alert_rules().unwrap();
    let r = rules.iter().find(|r| r.id == "rule-test-tank").unwrap();
    assert!(r.last_fired_at.is_some());
    assert!(store.list_alerts(true).unwrap().iter().any(|a| a.title == "Test Tank Rule"));
}

#[tokio::test]
async fn ai_control_respects_dry_run_powers_and_rolls_back_on_rescue() {
    let store = Store::open_in_memory().unwrap();
    seed_demo_data(&store).unwrap();

    // 1. Default dry_run=true -> logs would_act, never mutates Zone 3 p2_shot_size
    let before_shot = store.get_zone("flower-1", 3).unwrap().unwrap().params.p2_shot_size;
    let dry = ai::run_ai_cycle(&store, "flower-1").await.unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.acted_count, 0);
    assert!(dry.would_act_count >= 1);
    assert_eq!(
        store.get_zone("flower-1", 3).unwrap().unwrap().params.p2_shot_size,
        before_shot
    );

    // 2. Disable dry_run (Autonomous mode) -> acts on enabled powers, refuses disabled full-authority powers
    let mut settings = store.get_settings().unwrap();
    settings.ai_dry_run = false;
    store.save_settings(&settings).unwrap();

    let live = ai::run_ai_cycle(&store, "flower-1").await.unwrap();
    assert!(!live.dry_run);
    assert!(live.acted_count >= 1);
    assert!(
        live.decisions
            .iter()
            .any(|d| d.judge == "targets" && d.outcome == "refused_power_off")
    );
    let after_shot = store.get_zone("flower-1", 3).unwrap().unwrap().params.p2_shot_size;
    assert!(after_shot > before_shot);

    // 3. Rescue rollback automatically reverts AI's change, pauses AI 24h, and raises CS-404
    let mut room = store.get_room("flower-1").unwrap().unwrap();
    let rolled = ai::rollback_ai_on_rescue(&store, &mut room, 3).unwrap();
    assert!(rolled);
    assert!(room.ai_paused_until.is_some());
    assert!(store.list_alerts(true).unwrap().iter().any(|a| a.code == "CS-404"));
}
