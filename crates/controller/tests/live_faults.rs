//! What must not happen when something breaks, or somebody acts, in the middle of a day.
mod harness;

use chrono::Duration;
use crop_steering_store::models::{ControlMode, IrrigationMode, ZoneLiveState};
use harness::*;

/// The first shot of a day runs from 08:00 for 300 s; this is inside it.
fn mid_shot() -> chrono::DateTime<chrono::Utc> {
    t(1, 8, 2)
}

async fn ready(zones: u32) -> Sim {
    let sim = Sim::new(zones);
    sim.until(t(1, 7, 59)).await;
    assert_eq!(sim.shots().len(), 0);
    sim
}

// ---- probes

#[tokio::test]
async fn a_dead_probe_waits_then_follows_its_sibling() {
    let sim = Sim::new(2);
    sim.until(t(1, 11, 0)).await;
    sim.s().kill(&vwc(1));
    let before = sim.shots().len();
    sim.until(t(1, 11, 14)).await;
    assert_eq!(
        sim.zone(1).live.vwc,
        None,
        "no number stands in for a dead probe"
    );
    assert_eq!(
        sim.shots()
            .iter()
            .skip(before)
            .filter(|s| s.zone_id == 1)
            .count(),
        0
    );
    assert!(sim.codes().contains(&"CS-102".to_string()));
    sim.until(t(1, 17, 59)).await;
    let later: Vec<_> = sim.shots().split_off(before);
    let kinds = |z: u32| {
        later
            .iter()
            .filter(|s| s.zone_id == z)
            .map(|s| s.kind.clone())
            .collect::<Vec<_>>()
    };
    assert!(!kinds(2).is_empty());
    assert_eq!(kinds(1).len(), kinds(2).len());
    assert!(
        kinds(1).iter().all(|k| k.starts_with("blind_copy")),
        "{:?}",
        kinds(1)
    );
    sim.s().mend(&vwc(1));
    sim.until(t(1, 18, 20)).await;
    assert!(sim.zone(1).live.vwc.is_some());
    assert!(!sim.codes().contains(&"CS-102".to_string()));
    sim.assert_safe();
    sim.assert_counted();
}

#[tokio::test]
async fn a_frozen_probe_is_not_steered_on() {
    let sim = Sim::new(1);
    sim.until(t(1, 11, 0)).await;
    let last = sim.zone(1).live.vwc;
    sim.s().freeze(&vwc(1));
    sim.until(t(1, 11, 18)).await;
    assert!(sim.zone(1).live.vwc.is_some() && last.is_some());
    sim.until(t(1, 11, 30)).await;
    assert_eq!(sim.zone(1).live.vwc, None);
    assert!(
        sim.codes().contains(&"CS-101".to_string()),
        "{:?}",
        sim.codes()
    );
    // Alone, it gets the slow schedule and no more.
    let before = sim.shots().len();
    sim.until(t(1, 17, 59)).await;
    let later = sim.shots().split_off(before);
    assert!(
        !later.is_empty() && later.iter().all(|s| s.kind == "blind_fallback"),
        "{later:?}"
    );
    let every = sim.room().options.blind_fallback_min;
    for w in later.windows(2) {
        assert!((w[1].at - w[0].at).num_minutes() as f64 >= every);
    }
    sim.until(t(2, 5, 0)).await;
    assert_eq!(
        sim.shots().len(),
        before + later.len(),
        "nothing in the dark"
    );
    sim.assert_safe();
}

#[tokio::test]
async fn a_zone_that_was_never_read_is_never_watered() {
    let sim = Sim::new(1);
    sim.s().kill(&vwc(1));
    sim.until(t(1, 17, 0)).await;
    assert_eq!(sim.all_given(), 0.0);
    assert_eq!(sim.s().writes.len(), 0);
    let live = sim.zone(1).live;
    assert_eq!(
        (live.vwc, live.status_label.as_str()),
        (None, "No probe reading yet")
    );
}

// ---- Home Assistant

#[tokio::test]
async fn an_hour_without_home_assistant_gives_no_water_and_no_guess() {
    let sim = Sim::new(2);
    sim.until(t(1, 9, 0)).await;
    let before = sim.shots().len();
    sim.s().down = true;
    sim.until(t(1, 10, 0)).await;
    assert_eq!(sim.shots().len(), before);
    assert_eq!(sim.zone(1).live.vwc, None);
    sim.s().down = false;
    sim.until(t(1, 17, 59)).await;
    assert!(sim.shots().len() > before);
    assert!(sim.zone(1).live.vwc.is_some());
    sim.assert_safe();
    sim.assert_counted();
}

#[tokio::test]
async fn home_assistant_lost_mid_shot_is_closed_as_soon_as_it_is_back() {
    let sim = ready(1).await;
    sim.s().at(mid_shot(), |s, _| s.down = true);
    sim.s().at(t(1, 8, 20), |s, _| s.down = false);
    sim.until(t(1, 8, 25)).await;
    sim.assert_safe();
    let room = sim.room();
    assert!(
        !room.watering_enabled,
        "water ran unseen: a person looks first"
    );
    assert!(sim.ever().contains(&"CS-301".to_string()));
    assert_eq!(
        room.hardware_fault_latch, None,
        "released once all of it reads off"
    );
    // All of it is in the day's water, the part after the shot's own end too.
    let (given, counted) = (sim.given(1), sim.zone(1).live.daily_vol_l);
    assert!(
        (given - counted).abs() < 5.0,
        "given {given}, counted {counted}"
    );
    sim.until(t(1, 12, 0)).await;
    assert_eq!(sim.shots().iter().filter(|s| s.at > t(1, 8, 25)).count(), 0);
}

// ---- restarts

#[tokio::test]
async fn a_shot_cut_off_by_a_crash_is_closed_and_counted() {
    let mut sim = ready(1).await;
    sim.until(t(1, 8, 0)).await;
    assert!(sim.killed_at(mid_shot(), sim.pass()).await);
    assert_eq!(sim.s().on_now().len(), 3);
    assert_eq!(sim.store.list_active_shots().unwrap().len(), 1);
    sim.clock.set(t(1, 8, 4));
    sim.restart();
    sim.pass().await;
    sim.assert_safe();
    let (given, counted) = (sim.given(1), sim.zone(1).live.daily_vol_l);
    assert!(
        given > 9.0 && (given - counted).abs() < 0.3,
        "given {given}, counted {counted}"
    );
    assert_eq!(sim.shots().len(), 1);
    assert_eq!(sim.shots()[0].status, "aborted");
    sim.until(t(1, 12, 0)).await;
    assert!(sim.shots().len() > 2, "and the day goes on");
    sim.assert_safe();
}

/// A shot the code before this one was running when it was replaced.
#[tokio::test]
async fn a_shot_of_the_old_version_is_closed_too() {
    let sim = ready(1).await;
    let started = t(1, 8, 0);
    let old = serde_json::json!({
        "id": "old", "room_id": ROOM, "zone_id": 1, "pump_entity": PUMP, "main_line_entity": MAIN,
        "valve_entity": valve(1), "started_at": started, "expected_end_at": started, "duration_s": 300
    });
    sim.store
        .record_active_shot(&serde_json::from_value(old).unwrap())
        .unwrap();
    sim.clock.set(started + Duration::seconds(3));
    for e in [PUMP.to_string(), MAIN.to_string(), valve(1)] {
        sim.s().put(&e, "on");
    }
    sim.clock.set(t(1, 8, 3));
    sim.pass().await;
    assert_eq!(
        sim.store
            .list_active_shots()
            .unwrap()
            .iter()
            .filter(|s| s.id == "old")
            .count(),
        0
    );
    let first = &sim.s().writes[0].clone();
    assert_eq!(first.1, format!("off {}", valve(1)));
    assert!(sim.zone(1).live.daily_vol_l > 7.0);
    sim.assert_safe();
}

#[tokio::test]
async fn after_a_crash_a_valve_a_person_has_taken_over_is_left_alone() {
    let mut sim = ready(1).await;
    sim.until(t(1, 8, 0)).await;
    assert!(sim.killed_at(mid_shot(), sim.pass()).await);
    sim.clock.set(t(1, 9, 0));
    for (h, state) in [(9, "off"), (10, "on")] {
        sim.clock.set(t(1, h, 0));
        for e in [PUMP.to_string(), MAIN.to_string(), valve(1)] {
            sim.s().put(&e, state);
        }
    }
    sim.clock.set(t(1, 10, 5));
    sim.restart();
    sim.pass().await;
    assert_eq!(sim.s().on_now().len(), 3, "somebody waters by hand");
    assert_eq!(sim.store.list_active_shots().unwrap().len(), 0);
}

// ---- people

#[tokio::test]
async fn the_kill_switch_ends_the_shot_and_the_queue_and_stays_off() {
    let sim = ready(3).await;
    sim.s().at(mid_shot(), |_, store| {
        store
            .update_room(ROOM, |r| r.watering_enabled = false)
            .unwrap();
    });
    sim.until(t(1, 8, 10)).await;
    assert!(
        !sim.room().watering_enabled,
        "the pass put watering back on"
    );
    let shots = sim.shots();
    assert_eq!(shots.len(), 1);
    assert_eq!(shots[0].status, "aborted");
    assert!(
        (115..130).contains(&shots[0].duration_s),
        "{}",
        shots[0].duration_s
    );
    assert!(sim.codes().contains(&"CS-305".to_string()));
    sim.assert_safe();
    sim.assert_counted();
    sim.until(t(1, 12, 0)).await;
    assert_eq!(sim.shots().len(), 1);
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = true)
        .unwrap();
    sim.until(t(1, 12, 30)).await;
    assert!(sim.shots().len() > 1);
}

#[tokio::test]
async fn stop_all_wins_over_a_running_shot_and_stays() {
    let sim = ready(3).await;
    sim.until(t(1, 8, 0)).await;
    tokio::join!(sim.pass(), async {
        sim.wait(mid_shot()).await;
        assert_eq!(sim.s().on_now().len(), 3);
        sim.ctl.stop_all(ROOM).await.unwrap();
        assert_eq!(sim.s().on_now(), Vec::<String>::new());
    });
    assert!(sim.now() < t(1, 8, 3), "{}", sim.now());
    let shot = sim.shots().remove(0);
    assert!(shot.reason.contains("STOP ALL"), "{}", shot.reason);
    sim.until(t(1, 9, 0)).await;
    let room = sim.room();
    assert!(!room.watering_enabled);
    assert_eq!(room.hardware_fault_latch, None);
    assert_eq!(sim.shots().len(), 1);
    assert_eq!(
        sim.s()
            .writes
            .iter()
            .filter(|w| w.1.starts_with("on "))
            .count(),
        3
    );
    sim.assert_safe();
}

/// What a person saves while a pass runs, and what the pass counts meanwhile, both stay.
#[tokio::test]
async fn an_edit_during_a_shot_is_not_lost_and_loses_nothing() {
    let sim = ready(2).await;
    let page = (sim.room(), sim.zone(1));
    sim.s().at(mid_shot(), move |_, store| {
        let (mut room, mut zone) = page;
        // As the API does it: a copy read a while ago, changed and saved whole.
        room.max_shot_duration_s = 600.0;
        zone.params.p2_threshold = 53.0;
        zone.name = "Renamed".into();
        store.upsert_room(&room).unwrap();
        store.upsert_zone(&zone).unwrap();
    });
    sim.until(t(1, 8, 20)).await;
    let (room, zone) = (sim.room(), sim.zone(1));
    assert_eq!(room.max_shot_duration_s, 600.0);
    assert_eq!(
        (zone.params.p2_threshold, zone.name.as_str()),
        (53.0, "Renamed")
    );
    assert_eq!(zone.live.phase.to_string(), "P1");
    assert_eq!(zone.live.shot_count_today, 1);
    assert!(zone.live.daily_vol_l > 12.0);
    assert!(zone.live.last_shot_at.is_some_and(|t| t > mid_shot()));
}

#[tokio::test]
async fn a_zone_switched_off_mid_queue_gets_no_shot() {
    let sim = ready(2).await;
    sim.s().at(mid_shot(), |_, store| {
        store.update_zone(ROOM, 2, |z| z.enabled = false).unwrap();
    });
    sim.until(t(1, 8, 10)).await;
    assert_eq!(sim.shots().len(), 1);
    assert!(!sim.zone(2).enabled);
    assert_eq!(sim.given(2), 0.0);
}

#[tokio::test]
async fn a_phase_a_person_picks_mid_shot_stays() {
    let sim = ready(2).await;
    sim.s().at(mid_shot(), |_, store| {
        store
            .update_zone(ROOM, 2, |z| z.live.phase = crop_steering_engine::Phase::P3)
            .unwrap();
    });
    sim.pass().await;
    sim.until(t(1, 8, 0)).await;
    sim.pass().await;
    assert_eq!(sim.zone(2).live.phase.to_string(), "P3");
    assert_eq!(sim.given(2), 0.0, "its shot was decided for another phase");
}

// ---- switches

#[tokio::test]
async fn a_pump_that_does_not_start_opens_nothing_after_it() {
    for fault in [Fault::WontOpen, Fault::Refuses] {
        let sim = ready(1).await;
        sim.s().faults.insert(PUMP.into(), fault);
        sim.until(t(1, 10, 0)).await;
        assert_eq!(sim.all_given(), 0.0);
        let opened: Vec<_> = sim
            .s()
            .writes
            .iter()
            .filter(|w| w.1.starts_with("on ") && !w.1.ends_with(PUMP))
            .cloned()
            .collect();
        assert_eq!(opened, []);
        assert!(sim.codes().contains(&"CS-302".to_string()));
        assert_eq!(sim.zone(1).live.daily_vol_l, 0.0);
        // Three tries, then one in half an hour.
        let tries = sim.shots().len();
        assert!(
            (4..=7).contains(&tries),
            "{fault:?}: {tries} tries in two hours"
        );
        sim.s().faults.clear();
        sim.until(t(1, 11, 0)).await;
        assert!(sim.all_given() > 0.0);
        assert_eq!(sim.zone(1).live.start_failures, 0);
        sim.assert_safe();
    }
}

/// The bug of the old loop: the command failed, the pump ran all the same, and nothing switched it off.
#[tokio::test]
async fn a_pump_that_starts_though_its_command_failed_is_switched_off() {
    let sim = ready(1).await;
    sim.s().dry_run_limit = 30;
    sim.s().faults.insert(PUMP.into(), Fault::ErrorsButOpens);
    sim.until(t(1, 8, 2)).await;
    sim.assert_safe();
    assert!(sim.s().writes.iter().any(|w| w.1 == format!("off {PUMP}")));
    assert!(sim.codes().contains(&"CS-302".to_string()));
    assert_eq!(sim.all_given(), 0.0);
}

#[tokio::test]
async fn a_main_line_or_valve_that_does_not_open_leaves_nothing_on() {
    for (entity, code) in [(MAIN.to_string(), "CS-303"), (valve(1), "CS-304")] {
        let sim = ready(1).await;
        sim.s().dry_run_limit = 40;
        sim.s().faults.insert(entity, Fault::WontOpen);
        sim.until(t(1, 8, 2)).await;
        assert!(sim.codes().contains(&code.to_string()), "{:?}", sim.codes());
        assert_eq!(sim.all_given(), 0.0);
        assert_eq!(sim.zone(1).live.daily_vol_l, 0.0);
        sim.assert_safe();
    }
}

#[tokio::test]
async fn a_valve_that_stays_open_latches_until_a_person_clears_it() {
    let sim = ready(2).await;
    sim.s().dry_run_limit = 1_000_000;
    sim.s().faults.insert(valve(1), Fault::WontClose);
    sim.until(t(1, 8, 30)).await;
    let room = sim.room();
    assert!(room.hardware_fault_latch.is_some() && !room.watering_enabled);
    assert_eq!(
        sim.store.list_active_shots().unwrap().len(),
        1,
        "the record stays while it is open"
    );
    assert_eq!(
        sim.s().on_now(),
        [valve(1)],
        "the pump and the line are off"
    );
    assert!(sim.codes().contains(&"CS-301".to_string()));
    let offs = sim
        .s()
        .writes
        .iter()
        .filter(|w| w.1 == format!("off {}", valve(1)))
        .count();
    assert!(offs > 10, "the off is sent again: {offs}");
    assert_eq!(sim.shots().len(), 1);
    // Switching watering on again does not water through a latched fault.
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = true)
        .unwrap();
    sim.until(t(1, 9, 0)).await;
    assert!(sim.shots().len() == 1 && sim.room().hardware_fault_latch.is_some());
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = false)
        .unwrap();
    sim.s().faults.clear();
    sim.until(t(1, 9, 5)).await;
    let room = sim.room();
    assert!(
        room.hardware_fault_latch.is_none() && !room.watering_enabled,
        "proven off, and still off"
    );
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = true)
        .unwrap();
    sim.until(t(1, 9, 30)).await;
    assert!(sim.shots().len() > 1);
    sim.assert_safe();
}

#[tokio::test]
async fn a_slow_switch_is_waited_for_and_a_very_slow_one_is_not() {
    let sim = ready(1).await;
    sim.s().faults.insert(valve(1), Fault::Late(4));
    sim.until(t(1, 8, 10)).await;
    assert_eq!(sim.shots()[0].status, "completed");
    sim.assert_safe();
    sim.assert_counted();

    let sim = ready(1).await;
    sim.s().dry_run_limit = 40;
    sim.s().faults.insert(valve(1), Fault::Late(25));
    sim.until(t(1, 8, 2)).await;
    assert_eq!(sim.shots()[0].status, "failed");
    sim.until(t(1, 8, 8)).await;
    assert_eq!(sim.s().on_now(), Vec::<String>::new());
    assert_eq!(sim.store.list_active_shots().unwrap().len(), 0);
}

#[tokio::test]
async fn a_valve_that_somebody_closes_ends_the_shot_with_the_water_it_gave() {
    let sim = ready(1).await;
    sim.s().dry_run_limit = 10;
    sim.s().at(mid_shot(), |s, _| s.put(&valve(1), "off"));
    sim.until(t(1, 8, 5)).await;
    assert_eq!(sim.shots()[0].status, "aborted");
    assert!(sim.codes().contains(&"CS-307".to_string()));
    sim.assert_safe();
    sim.assert_counted();
}

#[tokio::test]
async fn a_hold_that_starts_mid_shot_keeps_the_pump_it_uses() {
    let sim = ready(1).await;
    sim.s().dry_run_limit = 1_000_000;
    sim.s().at(mid_shot(), |s, _| s.put(HOLD, "on"));
    sim.until(t(1, 9, 0)).await;
    assert_eq!(
        sim.s().on_now(),
        [PUMP],
        "the valve and the line are closed, the pump is the hold's"
    );
    assert_eq!(sim.shots().len(), 1);
    sim.s().put(HOLD, "off");
    sim.s().put(PUMP, "off");
    sim.until(t(1, 9, 30)).await;
    assert!(sim.shots().len() > 1);
    sim.assert_counted();
}

// ---- what holds a shot

#[tokio::test]
async fn whatever_cannot_be_read_holds_the_water() {
    let cases: [(&str, &str); 5] = [
        (WASTE, "waste"),
        (HOLD, "hold"),
        (TANK, "Tank"),
        (OTHER, "other controller"),
        (PUMP, "offline"),
    ];
    for (entity, words) in cases {
        for gone in [true, false] {
            let sim = ready(1).await;
            if gone {
                sim.s().gone(entity);
            } else {
                sim.s().put(entity, "unavailable");
            }
            sim.until(t(1, 9, 0)).await;
            assert_eq!(sim.all_given(), 0.0, "{entity}");
            assert_eq!(sim.s().writes, [], "{entity}");
            let why = sim.zone(1).live.blocked_by.unwrap_or_default();
            assert!(
                why.to_lowercase().contains(&words.to_lowercase()),
                "{entity}: {why}"
            );
        }
    }
}

#[tokio::test]
async fn feed_water_out_of_its_band_holds_at_once_and_a_dead_probe_after_its_grace() {
    let sim = ready(1).await;
    sim.s().put(FEED_PH, "7.2");
    sim.until(t(1, 9, 0)).await;
    assert_eq!(sim.all_given(), 0.0);
    assert!(
        sim.zone(1)
            .live
            .blocked_by
            .unwrap()
            .contains("pH 7.20 outside")
    );
    // A probe that dies after a bad reading is not bridged by it.
    sim.s().put(FEED_PH, "unavailable");
    sim.until(t(1, 9, 30)).await;
    assert_eq!(sim.all_given(), 0.0);
    sim.s().put(FEED_PH, "5.9");
    sim.until(t(1, 9, 40)).await;
    assert!(sim.all_given() > 0.0);

    let sim = Sim::new(1);
    sim.until(t(1, 9, 0)).await;
    sim.s().put(FEED_EC, "unavailable");
    let grace = sim.room().options.feed_grace_min as i64;
    let before = sim.shots().len();
    sim.until(t(1, 9, 0) + Duration::minutes(grace)).await;
    let inside = sim.shots().len();
    assert!(grace < 20 || inside > before, "watered inside the grace");
    sim.until(t(1, 13, 0)).await;
    assert!(
        sim.shots()
            .iter()
            .all(|s| s.at <= t(1, 9, 1) + Duration::minutes(grace))
    );
    assert_eq!(
        sim.room().env.feed_ec,
        None,
        "the last good value is not shown as a reading"
    );
    assert!(
        sim.zone(1)
            .live
            .blocked_by
            .unwrap()
            .contains("Feed EC cannot be read")
    );
}

#[tokio::test]
async fn a_feed_probe_that_keeps_sending_the_same_value_is_alive() {
    let sim = Sim::new(1);
    sim.until(t(1, 13, 0)).await;
    let env = sim.room().env;
    assert!(env.feed_ec.is_some() && env.feed_ph.is_some());
    assert!(
        sim.shots().iter().any(|s| s.at > t(1, 9, 52)),
        "{:?}",
        sim.shots().last()
    );
}

#[tokio::test]
async fn a_feed_probe_that_stopped_does_not_hold_the_gate_open() {
    let sim = Sim::new(1);
    sim.until(t(1, 9, 0)).await;
    sim.s().freeze(FEED_PH);
    sim.until(t(1, 13, 0)).await;
    // Twenty minutes old it is no reading, and thirty minutes after its last good one the grace ends.
    assert_eq!(sim.room().env.feed_ph, None);
    assert!(
        sim.shots().iter().all(|s| s.at <= t(1, 9, 52)),
        "{:?}",
        sim.shots().last()
    );
    assert!(
        sim.zone(1)
            .live
            .blocked_by
            .unwrap()
            .contains("Feed pH cannot be read")
    );
}

#[tokio::test]
async fn feed_water_that_goes_bad_between_two_shots_holds_the_second() {
    let sim = ready(2).await;
    sim.s().at(mid_shot(), |s, _| s.put(FEED_EC, "9.9"));
    sim.until(t(1, 8, 20)).await;
    assert_eq!(sim.shots().len(), 1);
    assert_eq!(sim.given(2), 0.0);
}

// ---- rooms and turns

/// A second room, with its own plumbing or on the first one's pump and line.
fn second_room(sim: &Sim, shared: bool) {
    let mut room = a_room("other-room");
    room.name = "Other room".into();
    let mut zone = a_zone("other-room", 9);
    if !shared {
        room.hardware.pump_entity = Some("switch.other_pump".into());
        room.hardware.main_line_entity = Some("switch.other_main".into());
    }
    room.hardware.waste_valve_entity = None;
    zone.id = 9;
    sim.store.upsert_room(&room).unwrap();
    sim.store.upsert_zone(&zone).unwrap();
    sim.store
        .set_control_mode("other-room", ControlMode::Live, "test")
        .unwrap();
    let mut s = sim.s();
    let mut slab = s.slabs[&1].clone();
    if !shared {
        (slab.pump, slab.main) = ("switch.other_pump".into(), "switch.other_main".into());
        for e in ["switch.other_pump", "switch.other_main"] {
            s.put(e, "off");
        }
    }
    s.slabs.insert(9, slab);
    s.put(&valve(9), "off");
}

#[tokio::test]
async fn two_rooms_on_one_pump_take_turns_and_share_a_fault() {
    let sim = Sim::new(1);
    second_room(&sim, true);
    sim.until(t(1, 12, 0)).await;
    assert!(sim.given(1) > 50.0 && sim.given(9) > 50.0);
    sim.assert_safe();
    sim.s().dry_run_limit = 1_000_000;
    sim.s().faults.insert(valve(1), Fault::WontClose);
    sim.until(t(1, 17, 0)).await;
    for id in [ROOM, "other-room"] {
        let room = sim.store.get_room(id).unwrap().unwrap();
        assert!(
            room.hardware_fault_latch.is_some() && !room.watering_enabled,
            "{id}"
        );
    }
}

#[tokio::test]
async fn one_rooms_trouble_is_not_the_others() {
    let sim = Sim::new(1);
    second_room(&sim, false);
    // Its hours cannot be used, and its own probes are gone.
    sim.store
        .update_room(ROOM, |r| r.lights_off_hour = r.lights_on_hour)
        .unwrap();
    sim.until(t(1, 10, 0)).await;
    assert_eq!(sim.given(1), 0.0);
    assert!(sim.given(9) > 20.0);
    assert!(sim.codes().contains(&"CS-401".to_string()));
}

/// The loop the server runs: a long shot in one room holds up no other, and a pump is one shot's.
#[tokio::test]
async fn rooms_run_beside_each_other() {
    let sim = Sim::new(3);
    second_room(&sim, false);
    // Every sleeper moves the one clock, so the seconds between two steps of a shot are not real here.
    sim.s().dry_run_limit = 120;
    sim.store
        .update_settings(|s| s.poll_interval_s = 20)
        .unwrap();
    sim.ctl.clone().spawn();
    tokio::time::timeout(std::time::Duration::from_secs(60), sim.wait(t(1, 14, 0)))
        .await
        .unwrap();
    let shots = sim.shots();
    let long = shots.iter().max_by_key(|s| s.duration_s).unwrap();
    let end = long.at + Duration::seconds(long.duration_s as i64);
    let seen = sim
        .store
        .list_decisions("other-room", Some(9), long.at, 100_000)
        .unwrap();
    assert!(
        seen.iter().filter(|r| r.at < end).count() > 3,
        "the other room was read during that shot"
    );
    assert!((1..=3).all(|z| sim.given(z) > 50.0) && sim.given(9) > 50.0);
    assert_eq!(sim.s().bad, Vec::<String>::new());
}

#[tokio::test]
async fn a_test_shot_and_a_pass_never_drive_together() {
    let sim = ready(2).await;
    sim.until(t(1, 8, 0)).await;
    tokio::join!(sim.pass(), async {
        sim.wait(mid_shot()).await;
        let busy = sim.ctl.run_test_shot(ROOM, 2, 30).await.unwrap_err();
        assert!(busy.to_string().contains("Busy"), "{busy}");
    });
    sim.assert_safe();
    // And the other way round: a pass beside a test shot opens nothing.
    let sim = ready(2).await;
    sim.clock.set(t(1, 8, 0));
    let (shot, ()) = tokio::join!(sim.ctl.run_test_shot(ROOM, 2, 60), async {
        while sim.s().on_now().is_empty() {
            tokio::task::yield_now().await;
        }
        sim.pass().await;
    });
    assert_eq!(shot.unwrap().status, "test");
    assert_eq!(sim.shots().len(), 1);
    sim.until(t(1, 8, 20)).await;
    assert!(sim.given(1) > 0.0, "its shot comes in a later pass");
    sim.assert_safe();
    sim.assert_counted();
}

#[tokio::test]
async fn a_test_shot_passes_every_guard() {
    type Change = fn(&Sim);
    let cases: [(&str, Change); 7] = [
        ("kill switch", |s| {
            drop(
                s.store
                    .update_room(ROOM, |r| r.watering_enabled = false)
                    .unwrap(),
            )
        }),
        ("fault", |s| {
            drop(
                s.store
                    .update_room(ROOM, |r| r.hardware_fault_latch = Some("x".into()))
                    .unwrap(),
            )
        }),
        ("disabled", |s| {
            drop(s.store.update_zone(ROOM, 1, |z| z.enabled = false).unwrap())
        }),
        ("override", |s| {
            drop(
                s.store
                    .update_zone(ROOM, 1, |z| z.manual_override = true)
                    .unwrap(),
            )
        }),
        ("feed ec", |s| s.s().put(FEED_EC, "0.2")),
        ("tank", |s| s.s().put(TANK, "3")),
        ("daily-cap", |s| {
            drop(
                s.store
                    .update_zone(ROOM, 1, |z| z.live.daily_vol_l = 200.0)
                    .unwrap(),
            )
        }),
    ];
    for (why, change) in cases {
        let sim = ready(1).await;
        change(&sim);
        let e = sim
            .ctl
            .run_test_shot(ROOM, 1, 30)
            .await
            .unwrap_err()
            .to_string();
        assert!(e.to_lowercase().contains(why), "{why}: {e}");
        assert_eq!(sim.s().writes, []);
    }
    let sim = ready(1).await;
    let shot = sim.ctl.run_test_shot(ROOM, 1, 5000).await.unwrap();
    assert_eq!(
        (shot.status.as_str(), shot.duration_s),
        ("test", 900),
        "held to the longest shot"
    );
    let live = sim.zone(1).live;
    assert!(live.daily_vol_l > 30.0 && live.shot_count_today == 0);
    sim.assert_safe();
}

#[tokio::test]
async fn three_shots_cut_short_hold_the_zone_when_the_room_says_so() {
    for latch in [false, true] {
        let sim = Sim::new(1);
        sim.store
            .update_room(ROOM, |r| {
                r.options.max_run_latch = latch;
                r.max_shot_duration_s = 120.0;
            })
            .unwrap();
        sim.until(t(1, 12, 0)).await;
        let codes = sim.codes();
        assert!(
            codes.contains(&"CS-312".to_string()) && codes.contains(&"CS-306".to_string()),
            "{codes:?}"
        );
        assert!(sim.shots().iter().all(|s| s.duration_s <= 120));
        // The size is the water given, not the water asked for: the gain is learned from it.
        let substrate = sim.zone(1).total_substrate_l();
        for s in sim.shots() {
            let given = s.commanded_l / substrate * 100.0;
            assert!((s.size_pct - given).abs() < 0.05, "{s:?}: {given} %");
        }
        if !latch {
            assert!(sim.shots().len() > 3);
            continue;
        }
        assert_eq!(sim.shots().len(), 3);
        let card = sim
            .store
            .list_alerts(true)
            .unwrap()
            .into_iter()
            .find(|a| a.code == "CS-312")
            .unwrap();
        sim.store.dismiss_alert(&card.id).unwrap();
        sim.until(t(1, 12, 20)).await;
        assert!(sim.shots().len() > 3, "dismissed: it waters again");
    }
}

#[tokio::test]
async fn a_room_with_nothing_growing_gets_nothing_and_starts_fresh_after_a_day() {
    let sim = Sim::new(1);
    sim.until(t(1, 13, 0)).await;
    sim.store.update_room(ROOM, |r| r.active = false).unwrap();
    let shots = sim.shots().len();
    sim.until(t(1, 13, 2)).await;
    sim.clock.set(t(3, 9, 0));
    sim.until(t(3, 9, 2)).await;
    assert_eq!(sim.shots().len(), shots);
    sim.store.update_room(ROOM, |r| r.active = true).unwrap();
    sim.pass().await;
    let live = sim.zone(1).live;
    assert_eq!((live.daily_vol_l, live.shot_gain), (0.0, None));
}

// ---- new rooms and other ways to water

#[tokio::test]
async fn a_new_room_knows_nothing_and_waters_nothing() {
    let env = crop_steering_store::models::RoomEnvironment::default();
    assert_eq!(
        (env.feed_ec, env.feed_ph, env.tank_level_pct),
        (None, None, None)
    );
    assert_eq!(a_room("new").control_mode, ControlMode::Shadow);
    let live = ZoneLiveState::default();
    assert_eq!(
        (live.vwc, live.ec, live.last_shot_at, live.last_reading_at),
        (None, None, None, None)
    );
    // Sizes that make no shot hold it.
    let sim = ready(1).await;
    sim.store
        .update_zone(ROOM, 1, |z| z.plant_count = 0)
        .unwrap();
    sim.until(t(1, 9, 0)).await;
    assert_eq!(sim.all_given(), 0.0);
    assert!(sim.zone(1).live.blocked_by.unwrap().contains("Shot size"));
}

#[tokio::test]
async fn a_latched_fault_is_not_released_while_a_device_cannot_be_read() {
    for dark in [PUMP.to_string(), MAIN.into(), valve(2)] {
        let sim = ready(2).await;
        sim.s().put(&dark, "unavailable");
        sim.store
            .update_room(ROOM, |r| {
                r.hardware_fault_latch = Some("a valve stayed open".into());
                r.watering_enabled = false;
            })
            .unwrap();
        sim.until(t(1, 9, 0)).await;
        assert!(sim.room().hardware_fault_latch.is_some(), "{dark}");
        sim.s().put(&dark, "off");
        sim.until(t(1, 9, 5)).await;
        let room = sim.room();
        assert_eq!(room.hardware_fault_latch, None, "{dark}");
        assert!(!room.watering_enabled);
        assert_eq!(sim.shots().len(), 0);
    }
}

fn every_hour(sim: &Sim) {
    sim.store
        .update_zone(ROOM, 1, |z| z.irrigation_mode = IrrigationMode::Timer)
        .unwrap();
    let program = crop_steering_engine::TimerProgram {
        id: "p1".into(),
        room_id: ROOM.into(),
        name: "Every hour".into(),
        kind: crop_steering_engine::TimerKind::Recycle,
        zones: vec![1],
        duration_s: 60.0,
        active: true,
        window: crop_steering_engine::TimerWindow::LightsOn,
        sync_time: None,
        interval_min: Some(60.0),
        frequency_per_day: None,
        start_at: None,
    };
    sim.store.upsert_timer(&program).unwrap();
}

/// Two zones on one program whose 10:00 slot is five minutes each, one after the other.
async fn two_on_a_timer(window: crop_steering_engine::TimerWindow) -> Sim {
    on_a_timer(Sim::new(2), window).await
}

async fn on_a_timer(sim: Sim, window: crop_steering_engine::TimerWindow) -> Sim {
    every_hour(&sim);
    sim.store
        .update_zone(ROOM, 2, |z| z.irrigation_mode = IrrigationMode::Timer)
        .unwrap();
    let mut program = sim.store.list_timers(ROOM).unwrap().remove(0);
    (program.zones, program.duration_s) = (vec![1, 2], 300.0);
    program.window = window;
    sim.store.upsert_timer(&program).unwrap();
    sim.until(t(1, 9, 59)).await;
    sim
}

fn from_ten(sim: &Sim) -> Vec<u32> {
    let shots = sim.shots().into_iter();
    shots
        .filter(|s| s.at >= t(1, 10, 0))
        .map(|s| s.zone_id)
        .collect()
}

#[tokio::test]
async fn a_timer_switched_off_or_changed_meanwhile_gives_no_more() {
    type Change = fn(&mut crop_steering_engine::TimerProgram);
    let cases: [(&str, Option<Change>, usize); 5] = [
        ("left alone", Some(|_| ()), 2),
        ("switched off", Some(|p| p.active = false), 1),
        ("deleted", None, 1),
        ("zone taken out", Some(|p| p.zones = vec![1]), 1),
        ("moved", Some(|p| p.interval_min = Some(45.0)), 1),
    ];
    for (what, change, given) in cases {
        let sim = two_on_a_timer(crop_steering_engine::TimerWindow::LightsOn).await;
        // While the first zone is watered.
        sim.s().at(t(1, 10, 3), move |_, store| {
            let mut p = store.list_timers(ROOM).unwrap().remove(0);
            match change {
                Some(change) => {
                    change(&mut p);
                    store.upsert_timer(&p).unwrap();
                }
                None => _ = store.delete_timer(&p.id).unwrap(),
            }
        });
        sim.until(t(1, 10, 14)).await;
        assert_eq!(from_ten(&sim).len(), given, "{what}");
        sim.assert_safe();
    }
}

#[tokio::test]
async fn a_timer_slot_is_not_given_once_its_window_has_closed() {
    for (to, given) in [("10:30", 2), ("10:04", 1)] {
        let window = crop_steering_engine::TimerWindow::Custom {
            from: "06:00".into(),
            to: to.into(),
        };
        let sim = two_on_a_timer(window.clone()).await;
        sim.until(t(1, 10, 20)).await;
        assert_eq!(from_ten(&sim).len(), given, "a window to {to}");

        let shadow = on_a_timer(Sim::shadow(2), window).await;
        shadow.until(t(1, 10, 20)).await;
        let would = [1, 2].into_iter().flat_map(|zone| shadow.rows(zone));
        let would = would.filter(|r| r.at >= t(1, 10, 0) && r.outcome == "would_fire");
        assert_eq!(would.count(), given, "in shadow, a window to {to}");
    }
}

#[tokio::test]
async fn a_slot_that_waits_for_the_pump_ends_with_its_timer() {
    for off in [false, true] {
        let sim = two_on_a_timer(crop_steering_engine::TimerWindow::LightsOn).await;
        sim.store
            .update_zone(ROOM, 2, |z| z.irrigation_mode = IrrigationMode::Steering)
            .unwrap();
        if off {
            sim.s().at(t(1, 10, 2), |_, store| {
                let mut p = store.list_timers(ROOM).unwrap().remove(0);
                p.active = false;
                store.upsert_timer(&p).unwrap();
            });
        }
        // A test shot holds the pump past the slot.
        let (shot, ()) = tokio::join!(sim.ctl.run_test_shot(ROOM, 2, 60), sim.until(t(1, 10, 5)));
        shot.unwrap();
        assert!(from_ten(&sim).len() == 1, "only the test shot so far");
        sim.until(t(1, 10, 14)).await;
        let timed = sim.shots().into_iter();
        let timed = timed.filter(|s| s.at >= t(1, 10, 0) && s.kind == "timer");
        assert_eq!(timed.count(), usize::from(!off), "switched off: {off}");
        let refused = sim
            .rows(1)
            .into_iter()
            .any(|r| r.kind == "timer" && r.at > t(1, 10, 3));
        assert_eq!(refused, !off, "nothing is asked for once it is off");
    }
}

#[tokio::test]
async fn both_tank_sensors_must_answer_and_the_lower_one_counts() {
    const DEPTH: &str = "sensor.demo_tank_mm";
    for (what, depth, level, allowed) in [
        ("both full", "300", "80", true),
        ("distance reads empty", "1950", "80", false),
        ("distance is dead", "unavailable", "80", false),
        ("level reads empty", "300", "1", false),
        ("level is dead", "300", "unavailable", false),
    ] {
        let sim = ready(1).await;
        sim.store
            .update_room(ROOM, |r| {
                r.hardware.ultrasonic_tank_entity = Some(DEPTH.into());
                (
                    r.manifold.ultrasonic_full_mm,
                    r.manifold.ultrasonic_empty_mm,
                ) = (200.0, 2000.0);
            })
            .unwrap();
        {
            let mut s = sim.s();
            s.put(DEPTH, depth);
            s.unit(DEPTH, "mm");
            s.put(TANK, level);
        }
        let shot = sim.ctl.run_test_shot(ROOM, 1, 30).await;
        assert_eq!(shot.is_ok(), allowed, "{what}: {shot:?}");
        assert_eq!(sim.given(1) > 0.0, allowed, "{what}");
    }
}

#[tokio::test]
async fn a_slot_the_clock_passes_twice_is_given_once() {
    for restart in [false, true] {
        let mut sim = Sim::new(1);
        every_hour(&sim);
        sim.until(t(1, 9, 30)).await;
        assert_eq!(sim.shots().len(), 4, "06:00 to 09:00");
        sim.world.jump(-Duration::minutes(40));
        if restart {
            sim.restart();
        }
        sim.until(t(1, 9, 50)).await;
        assert_eq!(sim.shots().len(), 4, "after a restart: {restart}");
        sim.until(t(1, 10, 30)).await;
        assert_eq!(sim.shots().len(), 5, "10:00 is a new one");
        sim.assert_safe();
        sim.assert_counted();
    }
}

#[tokio::test]
async fn a_timer_gives_its_slots_once_and_only_in_time() {
    let mut sim = Sim::new(1);
    every_hour(&sim);
    sim.until(t(1, 9, 30)).await;
    let shots = sim.shots();
    let at: Vec<_> = shots
        .iter()
        .map(|s| (s.kind.as_str(), s.duration_s))
        .collect();
    assert_eq!(at, [("timer", 60); 4], "06:00 to 09:00");
    // Held for ten minutes: given late. Held for longer: dropped.
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = false)
        .unwrap();
    sim.until(t(1, 10, 10)).await;
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = true)
        .unwrap();
    sim.until(t(1, 10, 30)).await;
    let given = sim.shots().len();
    assert!(given <= 5);
    sim.restart();
    sim.clock.set(t(1, 10, 0));
    sim.until(t(1, 10, 45)).await;
    assert_eq!(
        sim.shots().len(),
        given,
        "a clock set back gives no slot twice"
    );
    sim.assert_safe();
    sim.assert_counted();
}

// ---- the leak sensor

const LEAK: &str = "binary_sensor.demo_leak";

fn with_leak_sensor(state: &str) -> Sim {
    let sim = Sim::new(1);
    sim.store
        .update_room(ROOM, |r| r.hardware.leak_sensor_entity = Some(LEAK.into()))
        .unwrap();
    sim.s().put(LEAK, state);
    sim
}

#[tokio::test]
async fn an_alert_of_what_goes_on_outlives_the_room_being_switched_off() {
    // A leak, and with it a run whose valve does not close.
    let sim = with_leak_sensor("off");
    sim.until(t(1, 9, 0)).await;
    sim.s().put(WASTE, "on");
    sim.s().faults.insert(WASTE.into(), Fault::WontClose);
    let stuck = serde_json::from_value(serde_json::json!({
        "id": "run-1", "room_id": ROOM, "kind": "drain", "label": "Drain", "started_at": sim.now(),
        "off": [WASTE], "opened": [WASTE]
    }))
    .unwrap();
    sim.store.record_active_sequence(&stuck).unwrap();
    sim.s().put(LEAK, "on");
    sim.pass().await;
    for code in ["CS-321", "CS-806"] {
        assert!(
            sim.codes().contains(&code.to_string()),
            "{code}: {:?}",
            sim.codes()
        );
    }
    // An alert of the plants is over with the room.
    let id = Some(ROOM.to_string());
    sim.store
        .raise_alert_at(
            sim.now(),
            "CS-209",
            crop_steering_engine::AlertSeverity::Warning,
            id,
            None,
            "Dry",
            "Dry",
        )
        .unwrap();
    sim.store.update_room(ROOM, |r| r.active = false).unwrap();
    for _ in 0..3 {
        sim.clock.set(sim.now() + Duration::minutes(1));
        sim.pass().await;
        for code in ["CS-321", "CS-806"] {
            assert!(
                sim.codes().contains(&code.to_string()),
                "{code}: {:?}",
                sim.codes()
            );
        }
        assert!(!sim.codes().contains(&"CS-209".to_string()));
    }
}

#[tokio::test]
async fn a_ph_lock_ends_when_a_person_switches_the_correction_off() {
    let sim = Sim::new(1);
    let key = format!("dosing:{ROOM}");
    let mut book: crop_steering_store::models::DosingLedger = Default::default();
    book.ph.latch = Some("stopped".into());
    sim.store.put_runtime_state(&key, &book).unwrap();
    let locked = || {
        let book: crop_steering_store::models::DosingLedger =
            sim.store.get_runtime_state(&key).unwrap().unwrap();
        book.ph.latch.is_some()
    };
    sim.store
        .update_room(ROOM, |r| r.manifold.auto_ph_correct_enabled = true)
        .unwrap();
    sim.pass().await;
    assert!(locked(), "still on");
    sim.store
        .update_room(ROOM, |r| r.manifold.auto_ph_correct_enabled = false)
        .unwrap();
    sim.pass().await;
    assert!(!locked());
}

#[tokio::test]
async fn a_leak_sensor_that_cannot_be_read_holds_the_water() {
    let sim = with_leak_sensor("unavailable");
    sim.until(t(1, 12, 0)).await;
    assert_eq!(sim.all_given(), 0.0);
    assert!(sim.codes().contains(&"LEAK-SENSOR".to_string()));
    let zone = sim.zone(1);
    assert!(zone.live.blocked_by.unwrap().contains("leak sensor"));
    sim.s().put(LEAK, "off");
    sim.until(t(1, 13, 0)).await;
    assert!(sim.all_given() > 0.0);
    assert!(!sim.codes().contains(&"LEAK-SENSOR".to_string()));
    sim.assert_safe();
}

#[tokio::test]
async fn a_leak_that_is_latched_holds_the_water_whoever_released_the_fault() {
    let sim = with_leak_sensor("off");
    sim.store
        .update_room(ROOM, |r| r.manifold_state.leak_detected = true)
        .unwrap();
    sim.until(t(1, 12, 0)).await;
    assert_eq!(sim.all_given(), 0.0);
}

#[tokio::test]
async fn a_shot_ends_on_a_leak_at_once_and_on_a_dead_leak_sensor_after_a_minute() {
    // (what it reads from the middle of a shot, for how long, how long the shot may go on, the code)
    for (reads, secs, most, code) in [
        ("on", 1000, 10, "CS-321"),
        ("unavailable", 1000, 70, "LEAK-SENSOR"),
        ("unavailable", 25, 10_000, ""),
    ] {
        let sim = with_leak_sensor("off");
        sim.s().at(mid_shot(), move |s, _| s.put(LEAK, reads));
        let back = mid_shot() + Duration::seconds(secs);
        sim.s().at(back, |s, _| s.put(LEAK, "off"));
        sim.until(t(1, 8, 4)).await;
        let shot = sim.shots().remove(0);
        let end = shot.at + Duration::seconds(shot.duration_s as i64);
        let after = (end - mid_shot()).num_seconds();
        assert!(after <= most, "{reads} {secs}: went on {after} s");
        if code.is_empty() {
            assert_eq!(shot.status, "completed", "a missed read cuts no shot");
            continue;
        }
        assert_eq!(shot.status, "aborted", "{reads}");
        sim.until(t(1, 8, 10)).await;
        assert!(sim.codes().contains(&code.to_string()), "{:?}", sim.codes());
        assert_eq!(sim.shots().len(), 1);
        sim.assert_safe();
        sim.assert_counted();
        let room = sim.room();
        assert_eq!(room.hardware_fault_latch.is_some(), reads == "on");
        assert_eq!(room.watering_enabled, reads != "on");
    }
}

/// Its shot was over before the hold began, so nobody else would ever switch it off.
#[tokio::test]
async fn a_pump_that_hung_is_closed_once_the_hold_that_took_it_ends() {
    let mut sim = Sim::new(1);
    sim.poll_s = 30;
    let at = sim.first_shot().await;
    sim.s().dry_run_limit = 100_000;
    sim.s().faults.insert(PUMP.into(), Fault::WontClose);
    sim.until(at + Duration::minutes(30)).await;
    assert_eq!(sim.s().on_now(), [PUMP]);
    sim.s().put(HOLD, "on");
    sim.s().faults.clear();
    sim.until(sim.now() + Duration::minutes(5)).await;
    assert_eq!(sim.s().on_now(), [PUMP], "the hold's while it lasts");
    sim.s().put(HOLD, "off");
    sim.until(sim.now() + Duration::minutes(2)).await;
    assert_eq!(sim.s().on_now(), Vec::<String>::new());
}

#[tokio::test]
async fn water_that_runs_on_is_counted_while_the_pump_reads_nothing() {
    let mut sim = Sim::new(1);
    sim.poll_s = 30;
    let at = sim.first_shot().await;
    sim.s().faults.insert(valve(1), Fault::WontClose);
    for e in [PUMP, MAIN] {
        sim.s().faults.insert(e.into(), Fault::WontClose);
    }
    sim.until(at + Duration::minutes(12)).await;
    // The pump runs on, but its plug drops off the network.
    let mut now = sim.now();
    let given = sim.given(1);
    sim.s().put(PUMP, "unavailable");
    sim.until(now + Duration::minutes(5)).await;
    now = sim.now();
    sim.s().faults.clear();
    sim.s().put(PUMP, "off");
    sim.until(now + Duration::minutes(5)).await;
    assert!(sim.s().on_now().is_empty());
    let flow = sim.zone(1).flow_lps();
    // The model stops the water with an unavailable pump; nothing here can know that it did.
    let counted = sim.counted(1);
    assert!(counted >= given + 290.0 * flow, "{counted} of {given}");
}

#[tokio::test]
async fn water_is_counted_until_an_off_that_was_lost_is_sent_again() {
    // The same day once without the fault says when its first shot ends.
    let twin = Sim::new(1);
    twin.until(t(1, 8, 20)).await;
    let first = &twin.shots()[0];
    let end = first.at + Duration::seconds(3 + first.duration_s as i64);
    let sim = Sim::new(1);
    sim.s().at(end - Duration::seconds(6), |s, _| s.down = true);
    sim.s()
        .at(end + Duration::seconds(5), |s, _| s.down = false);
    sim.until(end + Duration::minutes(5)).await;
    assert!(sim.s().on_now().is_empty());
    let (counted, given) = (sim.counted(1), sim.given(1));
    assert!(counted + 0.1 >= given, "{counted} of {given}");
}

#[tokio::test]
async fn a_clock_set_back_does_not_stop_the_off_from_being_sent() {
    let sim = Sim::new(1);
    let at = sim.first_shot().await;
    sim.s().faults.insert(valve(1), Fault::WontClose);
    sim.until(at + Duration::minutes(20)).await;
    assert_eq!(sim.s().on_now(), [valve(1)]);
    sim.world.jump(Duration::hours(-2));
    sim.s().faults.clear();
    sim.until(sim.now() + Duration::minutes(3)).await;
    assert_eq!(sim.s().on_now(), Vec::<String>::new());
}

/// The zone it copies asks on every pass for a shot it never gets.
#[tokio::test]
async fn a_blind_zone_does_not_copy_a_zone_that_is_off() {
    let sim = Sim::new(2);
    sim.until(t(1, 11, 0)).await;
    sim.store
        .update_zone(ROOM, 2, |z| z.enabled = false)
        .unwrap();
    {
        let mut s = sim.s();
        s.kill(&vwc(1));
        s.slabs.get_mut(&2).unwrap().water = 30.0;
    }
    let n = sim.shots().len();
    sim.until(t(1, 12, 0)).await;
    let shots = sim.shots().split_off(n);
    assert!(shots.len() <= 1, "{shots:?}");
}

/// A room in shadow waits out the shots it only imagines, and that must not hold up a real OFF.
#[tokio::test]
async fn what_hangs_is_closed_in_shadow_while_a_shot_is_only_imagined() {
    let sim = Sim::shadow(1);
    let shot = loop {
        sim.until(sim.now() + Duration::minutes(1)).await;
        let rows = sim.rows(1);
        if let Some(r) = rows.iter().find(|r| r.outcome == "would_fire") {
            break r.clone();
        }
    };
    let ends = shot.at + Duration::seconds(shot.duration_s as i64);
    let mode = |to| sim.ctl.set_control_mode(ROOM, to, "Demo room");
    mode(ControlMode::Live).await.unwrap();
    let hang = async {
        while sim.s().on_now().len() < 3 {
            tokio::task::yield_now().await;
        }
        sim.s().faults.insert(PUMP.into(), Fault::WontClose);
        let _ = mode(ControlMode::Shadow).await;
    };
    let _ = tokio::join!(sim.ctl.run_test_shot(ROOM, 1, 30), hang);
    assert_eq!(sim.room().control_mode, ControlMode::Shadow);
    assert_eq!(sim.s().on_now(), [PUMP]);
    sim.s().faults.clear();
    sim.until(sim.now() + Duration::seconds(70)).await;
    assert!(sim.now() < ends, "{shot:?}");
    assert_eq!(sim.s().on_now(), Vec::<String>::new());
}

#[tokio::test]
async fn water_that_runs_on_is_counted_over_a_clock_set_back() {
    let sim = Sim::new(1);
    let at = sim.first_shot().await;
    for e in [valve(1), MAIN.into(), PUMP.into()] {
        sim.s().faults.insert(e, Fault::WontClose);
    }
    sim.until(at + Duration::minutes(10)).await;
    sim.world.jump(Duration::hours(-3));
    sim.until(sim.now() + Duration::minutes(10)).await;
    sim.s().faults.clear();
    sim.until(sim.now() + Duration::minutes(3)).await;
    assert!(sim.s().on_now().is_empty());
    let (counted, given) = (sim.counted(1), sim.given(1));
    assert!(
        (given - counted).abs() < 70.0 * sim.zone(1).flow_lps(),
        "{counted} of {given}"
    );
}

#[tokio::test]
async fn an_interrupted_shot_is_closed_though_the_room_can_not_be_read_whole() {
    let mut sim = ready(1).await;
    sim.until(t(1, 8, 0)).await;
    assert!(sim.killed_at(mid_shot(), sim.pass()).await);
    assert_eq!(sim.s().on_now().len(), 3);
    sim.s().no_snapshot = true;
    sim.restart();
    sim.pass().await;
    assert_eq!(sim.s().on_now(), Vec::<String>::new());
}

#[tokio::test]
async fn the_pump_goes_off_behind_a_valve_or_main_line_that_reads_nothing() {
    for blind in [MAIN.to_string(), valve(1)] {
        let mut sim = ready(1).await;
        sim.until(t(1, 8, 0)).await;
        assert!(sim.killed_at(mid_shot(), sim.pass()).await);
        sim.s().put(&blind, "unavailable");
        sim.restart();
        sim.pass().await;
        assert_eq!(sim.s().on_now(), Vec::<String>::new(), "{blind}");
    }
}

#[tokio::test]
async fn a_shot_the_clock_was_set_back_in_is_counted_after_a_crash() {
    let mut sim = ready(1).await;
    sim.until(t(1, 8, 0)).await;
    let killed = async {
        sim.wait(mid_shot()).await;
        sim.world.jump(Duration::hours(-1));
        sim.wait(mid_shot() - Duration::minutes(59)).await;
    };
    tokio::select! {
        () = sim.pass() => panic!("the shot is over"),
        () = killed => {}
    }
    sim.restart();
    sim.pass().await;
    assert_eq!(sim.s().on_now(), Vec::<String>::new());
    let (counted, given) = (sim.counted(1), sim.given(1));
    let slack = 20.0 * sim.zone(1).flow_lps();
    assert!((given - counted).abs() < slack, "{counted} of {given}");
}

#[tokio::test]
async fn a_daily_limit_lowered_during_one_shot_holds_the_next_in_the_queue() {
    let sim = ready(2).await;
    for z in [1, 2] {
        sim.store
            .update_zone(ROOM, z, |z| {
                z.live.phase = crop_steering_engine::Phase::P2;
            })
            .unwrap();
    }
    sim.s().at(mid_shot(), |_, store| {
        store
            .update_zone(ROOM, 2, |z| z.params.max_daily_volume = 10.0)
            .unwrap();
    });
    sim.until(t(1, 8, 20)).await;
    let mine: Vec<_> = sim.shots().into_iter().filter(|s| s.zone_id == 2).collect();
    assert_eq!(mine.len(), 1, "{mine:?}");
    assert!((9.0..=10.1).contains(&sim.counted(2)), "{mine:?}");
}

#[tokio::test]
async fn a_valve_closed_by_others_long_after_its_shot_counts_until_then() {
    let mut sim = ready(1).await;
    sim.until(t(1, 8, 0)).await;
    assert!(sim.killed_at(mid_shot(), sim.pass()).await);
    sim.clock.set(t(1, 8, 30));
    for e in [valve(1), MAIN.into(), PUMP.into()] {
        sim.s().put(&e, "off");
    }
    sim.clock.set(t(1, 9, 0));
    sim.restart();
    sim.pass().await;
    let (counted, given) = (sim.counted(1), sim.given(1));
    assert!((given - counted).abs() < 1.0, "{counted} of {given}");
}

/// The disk takes everything but a zone's water count. A shot whose water was not counted keeps its record,
/// and is counted once, later: forgotten, the same shot would be given again on the next pass.
#[tokio::test]
async fn water_that_can_not_be_counted_is_counted_later_and_exactly_once() {
    for (hangs, restarts) in [(false, false), (true, false), (false, true)] {
        let path = std::env::temp_dir().join(format!("crop-count-{}.db", uuid()));
        let store = crop_steering_store::Store::open(&path).unwrap();
        let sql = rusqlite::Connection::open(&path).unwrap();
        let mut sim = Sim::on(store, 1, t(1, 5, 30));
        sim.store
            .set_control_mode(ROOM, ControlMode::Live, "test")
            .unwrap();
        sim.until(t(1, 7, 50)).await;
        let count = "$.live.daily_vol_l";
        sql.execute_batch(&format!(
            "CREATE TRIGGER full BEFORE UPDATE ON zones WHEN json_extract(NEW.data_json, '{count}') > \
             json_extract(OLD.data_json, '{count}') BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        ))
        .unwrap();
        if hangs {
            sim.s().dry_run_limit = 1_000_000;
            let from = t(1, 8, 0);
            sim.s().at(from, |s, _| {
                s.faults.insert(valve(1), Fault::WontClose);
            });
        }
        sim.until(t(1, 8, 20)).await;
        assert!(sim.given(1) > 1.0);
        let opened = |sim: &Sim| {
            let on = format!("on {}", valve(1));
            sim.s().writes.iter().filter(|w| w.1 == on).count()
        };
        assert_eq!(opened(&sim), 1, "the same shot again");
        assert_eq!(sim.store.list_active_shots().unwrap().len(), 1);
        assert_eq!(sim.zone(1).live.daily_vol_l, 0.0);
        assert_eq!(sim.shots().len(), 0);
        if restarts {
            sim.restart();
        }
        if hangs {
            sim.s().faults.clear();
        }
        let given = sim.given(1);
        sql.execute_batch("DROP TRIGGER full").unwrap();
        sim.pass().await;
        let vol = sim.zone(1).live.daily_vol_l;
        assert!(
            (vol - given).abs() < 0.2,
            "{hangs} {restarts}: {vol} of {given}"
        );
        assert_eq!(sim.shots().len(), 1);
        sim.until(t(1, 12, 0)).await;
        if !hangs {
            sim.assert_counted();
        }
        assert_eq!(sim.store.list_active_shots().unwrap().len(), 0);
        drop((sim, sql));
        let _ = std::fs::remove_file(&path);
    }
}

fn uuid() -> String {
    format!("{:?}-{}", std::thread::current().id(), std::process::id()).replace(['(', ')'], "")
}
