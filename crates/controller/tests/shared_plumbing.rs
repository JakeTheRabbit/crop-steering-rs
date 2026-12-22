//! One pump, two controllers: the first install shares its supply with a room the other controller goes
//! on running. Nothing here goes on while that one may be watering, and nothing it switched on goes off.
mod harness;

use chrono::{DateTime, Duration, Utc};
use crop_steering_store::models::{ActiveShotRecord, ControlMode};
use harness::*;

const NEXT: &str = "other-room";
/// The kill switch the other controller has for the room next door.
const NEXT_OTHER: &str = "switch.demo_other_controller_next";
const THEIRS: u32 = 9;

/// A room next door on the same pump and main line, run by the other controller.
fn next_door(sim: &Sim) {
    let mut room = a_room(NEXT);
    room.name = "Next door".into();
    room.hardware.waste_valve_entity = None;
    room.hardware.other_controller_switch_entity = Some(NEXT_OTHER.into());
    sim.store.upsert_room(&room).unwrap();
    sim.store.upsert_zone(&a_zone(NEXT, THEIRS)).unwrap();
    let mut s = sim.s();
    let slab = s.slabs[&1].clone();
    s.slabs.insert(THEIRS, slab);
    s.put(&valve(THEIRS), "off");
    s.put(NEXT_OTHER, "off");
}

/// When the first shot opens its valve in such a world. `first_shot` ends as a killed process does, so
/// the world of a test is another one.
async fn first_valve() -> DateTime<Utc> {
    let sim = Sim::new(1);
    next_door(&sim);
    sim.first_shot().await
}

fn commands(sim: &Sim) -> usize {
    sim.s().writes.len()
}

fn since(sim: &Sim, from: DateTime<Utc>) -> Vec<String> {
    let s = sim.s();
    let late = s.writes.iter().filter(|w| w.0 >= from);
    late.map(|w| w.1.clone()).collect()
}

/// The other controller opens and closes a valve of its own on the pump, as nobody told this one.
fn their_shot(sim: &Sim, from: DateTime<Utc>, to: DateTime<Utc>) {
    let mut s = sim.s();
    s.at(from, |s, _| {
        for e in [PUMP, MAIN, &valve(THEIRS)] {
            s.put(e, "on");
        }
    });
    s.at(to, |s, _| {
        for e in [&valve(THEIRS), MAIN, PUMP] {
            s.put(e, "off");
        }
    });
}

#[tokio::test]
async fn no_room_goes_live_on_plumbing_the_other_controller_may_use() {
    let sim = Sim::shadow(1);
    next_door(&sim);
    let live = async || {
        sim.ctl
            .set_control_mode(ROOM, ControlMode::Live, "Demo room")
            .await
    };
    for state in ["on", "unavailable"] {
        sim.s().put(NEXT_OTHER, state);
        let no = live().await.unwrap_err().to_string();
        assert!(no.contains("Next door"), "{no}");
    }
    sim.s().put(NEXT_OTHER, "off");
    for e in [PUMP.to_string(), MAIN.into(), valve(1), valve(THEIRS)] {
        for state in ["on", "unavailable"] {
            sim.s().put(&e, state);
            let no = live().await.unwrap_err().to_string();
            assert!(no.contains(&e), "{no}");
        }
        sim.s().put(&e, "off");
    }
    // A room goes live only on a day this controller saw begin.
    sim.until(t(1, 6, 5)).await;
    live().await.unwrap();
    assert_eq!(commands(&sim), 0);
}

#[tokio::test]
async fn a_live_room_waits_while_the_room_next_door_is_the_other_controllers() {
    for state in ["on", "unavailable"] {
        let sim = Sim::new(1);
        next_door(&sim);
        sim.s()
            .at(t(1, 5, 45), move |s, _| s.put(NEXT_OTHER, state));
        sim.until(t(1, 10, 0)).await;
        assert_eq!(commands(&sim), 0, "{state}");
        assert!(sim.codes().contains(&"PLUMBING".to_string()));
        let shot = sim.ctl.run_test_shot(ROOM, 1, 30).await.unwrap_err();
        assert!(shot.to_string().contains("Next door"), "{shot}");
        sim.s().put(NEXT_OTHER, "off");
        sim.until(t(1, 12, 0)).await;
        assert!(sim.given(1) > 5.0, "{state}");
        assert!(!sim.codes().contains(&"PLUMBING".to_string()));
        sim.assert_safe();
    }
}

#[tokio::test]
async fn what_somebody_else_has_on_is_left_on_and_nothing_goes_on_beside_it() {
    let sim = Sim::new(1);
    next_door(&sim);
    let (from, to) = (t(1, 6, 0), t(1, 9, 0));
    their_shot(&sim, from, to);
    sim.until(to - Duration::minutes(1)).await;
    assert_eq!(since(&sim, from), Vec::<String>::new());
    assert!(sim.s().is_on(PUMP) && sim.s().is_on(&valve(THEIRS)));
    assert!(sim.codes().contains(&"PLUMBING".to_string()));
    let shot = sim.ctl.run_test_shot(ROOM, 1, 30).await.unwrap_err();
    assert!(shot.to_string().contains("did not switch it on"), "{shot}");
    sim.until(t(1, 12, 0)).await;
    assert!(sim.given(1) > 5.0);
    sim.assert_safe();
}

#[tokio::test]
async fn a_single_device_of_the_plumbing_that_is_on_or_silent_holds_the_shots() {
    for e in [PUMP.to_string(), MAIN.into(), valve(1), valve(THEIRS)] {
        for state in ["on", "unavailable"] {
            let sim = Sim::new(1);
            next_door(&sim);
            sim.s().dry_run_limit = 1_000_000;
            let dev = e.clone();
            sim.s().at(t(1, 5, 45), move |s, _| s.put(&dev, state));
            sim.until(t(1, 8, 0)).await;
            assert_eq!(commands(&sim), 0, "{e} {state}");
            assert_eq!(sim.s().reads(&e), state);
        }
    }
}

/// The other one starts while a shot runs: this shot closes its own valve and leaves the pump to the
/// valve that is open now, and the pump goes off once that one has shut.
#[tokio::test]
async fn a_shot_that_is_joined_by_another_ends_and_does_not_cut_its_pump() {
    for closes_pump in [true, false] {
        let sim = Sim::new(1);
        next_door(&sim);
        let at = first_valve().await + Duration::seconds(20);
        let to = at + Duration::minutes(6);
        sim.s().bad.clear();
        their_shot(&sim, at, to);
        if !closes_pump {
            sim.s().drop_events();
            let mut s = sim.s();
            s.at(at, |s, _| s.put(&valve(THEIRS), "on"));
            s.at(to, |s, _| s.put(&valve(THEIRS), "off"));
        }
        sim.until(to - Duration::seconds(30)).await;
        assert!(!sim.s().is_on(&valve(1)));
        assert!(sim.s().is_on(PUMP) && sim.s().is_on(MAIN) && sim.s().is_on(&valve(THEIRS)));
        assert!(
            !since(&sim, at)
                .iter()
                .any(|w| w.contains(PUMP) || w.contains(MAIN))
        );
        // Both open for the time it takes to notice.
        let both = sim.s().bad.len();
        assert!((1..=15).contains(&both), "{both} s");
        sim.s().bad.clear();
        sim.s().dry_run_limit = 90;
        sim.until(to + Duration::minutes(3)).await;
        assert!(
            !sim.s().is_on(PUMP) && !sim.s().is_on(MAIN),
            "{closes_pump}"
        );
        assert_eq!(sim.s().bad, Vec::<String>::new());
    }
}

/// Nobody is there to close it: a pump this controller switched on does not run for ever.
#[tokio::test]
async fn a_pump_left_to_another_valve_is_cut_after_the_time_of_a_long_shot() {
    let sim = Sim::new(1);
    next_door(&sim);
    let at = first_valve().await + Duration::seconds(20);
    sim.s().at(at, |s, _| s.put(&valve(THEIRS), "on"));
    sim.until(at + Duration::minutes(10)).await;
    assert!(sim.s().is_on(PUMP));
    sim.until(at + Duration::minutes(18)).await;
    assert!(!sim.s().is_on(PUMP) && !sim.s().is_on(MAIN));
    assert!(sim.s().is_on(&valve(THEIRS)), "it is not this controller's");
}

/// The pump went off and on again: it is the other controller's now, for as long as it likes.
#[tokio::test]
async fn a_pump_switched_on_again_by_somebody_else_is_theirs() {
    let sim = Sim::new(1);
    next_door(&sim);
    let at = first_valve().await + Duration::seconds(20);
    sim.s().at(at, |s, _| s.put(&valve(THEIRS), "on"));
    let again = at + Duration::seconds(150);
    sim.s().at(again, |s, _| {
        for state in ["off", "on"] {
            s.put(PUMP, state);
            s.put(MAIN, state);
        }
    });
    sim.until(at + Duration::minutes(40)).await;
    assert!(sim.s().is_on(PUMP) && sim.s().is_on(MAIN));
    assert!(!since(&sim, again).iter().any(|w| w.contains(PUMP)));
}

#[tokio::test]
async fn the_switch_next_door_ends_a_running_shot() {
    let sim = Sim::new(1);
    next_door(&sim);
    let at = first_valve().await + Duration::seconds(10);
    sim.s().at(at, |s, _| s.put(NEXT_OTHER, "on"));
    sim.until(at + Duration::minutes(2)).await;
    assert_eq!(sim.s().on_now(), [NEXT_OTHER]);
    let closed = sim
        .s()
        .writes
        .iter()
        .find(|w| w.1 == format!("off {}", valve(1)))
        .unwrap()
        .0;
    assert!((closed - at).num_seconds() <= 10, "{closed}");
}

#[tokio::test]
async fn stop_all_is_a_persons_and_closes_the_room_whoever_opened_it() {
    let sim = Sim::new(1);
    for e in [PUMP, MAIN, &valve(1)] {
        sim.s().put(e, "on");
    }
    sim.ctl.stop_all(ROOM).await.unwrap();
    assert_eq!(sim.s().on_now(), Vec::<String>::new());
}

/// The gate by itself: whatever calls it, no pump or valve moves for the other controller.
#[tokio::test]
async fn the_gate_refuses_an_on_while_another_controller_may_water() {
    let sim = Sim::new(1);
    next_door(&sim);
    let b = sim.ctl.room_backend(ROOM);
    for switch in [OTHER, NEXT_OTHER] {
        for state in ["on", "unavailable"] {
            sim.s().put(switch, state);
            for e in [PUMP, &valve(1)] {
                assert!(b.set_switch(e, true).await.is_err(), "{switch} {state} {e}");
                assert!(b.set_switch_with_readback(e, true).await.is_err());
            }
            assert!(sim.store.list_opened().unwrap().is_empty());
        }
        sim.s().put(switch, "off");
    }
    assert_eq!(commands(&sim), 0);
    b.set_switch(PUMP, true).await.unwrap();
    assert!(sim.s().is_on(PUMP));
}

#[tokio::test]
async fn the_gate_leaves_on_what_it_did_not_switch_on() {
    let sim = Sim::new(1);
    let b = sim.ctl.room_backend(ROOM);
    sim.s().put(PUMP, "on");
    assert!(b.set_switch(PUMP, false).await.is_err());
    assert!(b.set_switch_with_readback(PUMP, false).await.is_err());
    assert!(sim.s().is_on(PUMP));
    // One that reads off takes an OFF all the same, as before.
    b.set_switch(MAIN, false).await.unwrap();
    assert_eq!(since(&sim, t(1, 0, 0)), [format!("off {MAIN}")]);
}

#[tokio::test]
async fn an_older_handle_sets_and_presses_nothing_after_stop_all() {
    let sim = Sim::new(1);
    let old = sim.ctl.room_backend(ROOM);
    sim.ctl.stop_all(ROOM).await.unwrap();
    let before = commands(&sim);
    assert!(old.set_number("number.demo_volume", 30.0).await.is_err());
    assert!(old.press_button("button.demo_start").await.is_err());
    assert_eq!(commands(&sim), before);
}

/// Each of these belongs to the room next door only, and holds this one.
#[tokio::test]
async fn trouble_next_door_holds_this_room() {
    type Set = fn(&Sim);
    let cases: [(&str, Set); 3] = [
        ("has a hardware fault", |sim| {
            let fault = |r: &mut crop_steering_store::models::Room| {
                r.hardware_fault_latch = Some("the pump does not read off".into());
            };
            sim.store.update_room(NEXT, fault).unwrap();
        }),
        ("is dosing on this plumbing", |sim| {
            sim.store
                .update_room(NEXT, |r| r.dosing_hold = true)
                .unwrap();
        }),
        ("not accounted for yet", |sim| {
            // Nobody can say whether its valve is still open from it.
            let at = t(1, 5, 20);
            sim.s().put(&valve(THEIRS), "unavailable");
            let rec = ActiveShotRecord {
                id: "theirs".into(),
                room_id: NEXT.into(),
                zone_id: THEIRS,
                pump_entity: Some(PUMP.into()),
                main_line_entity: Some(MAIN.into()),
                valve_entity: valve(THEIRS),
                started_at: at,
                expected_end_at: at + Duration::seconds(60),
                duration_s: 60,
                opened: vec![(valve(THEIRS), at)],
                flow_lps: 0.04,
                kind: "P2".into(),
                counted_to: None,
            };
            sim.store.record_active_shot(&rec).unwrap();
        }),
    ];
    for (words, set) in cases {
        let sim = Sim::new(1);
        next_door(&sim);
        sim.clock.set(t(1, 8, 0));
        set(&sim);
        let shot = sim.ctl.run_test_shot(ROOM, 1, 30).await.unwrap_err();
        assert!(shot.to_string().contains(words), "{shot}");
        assert_eq!(commands(&sim), 0, "{words}");
    }
}

#[tokio::test]
async fn in_shadow_none_of_it_moves_or_holds_anything() {
    let sim = Sim::shadow(1);
    next_door(&sim);
    sim.s().put(NEXT_OTHER, "on");
    for h in 6..12 {
        their_shot(&sim, t(1, h, 10), t(1, h, 20));
    }
    sim.until(t(1, 12, 0)).await;
    assert_eq!(commands(&sim), 0);
    assert_eq!(sim.s().texts.len(), 0);
    assert!(!sim.ever().contains(&"PLUMBING".to_string()));
    let would = sim
        .rows(1)
        .iter()
        .filter(|r| r.outcome == "would_fire")
        .count();
    assert!(would > 0, "the shadow still decides");
}

/// Handing the room back must not close what the other controller has on by then.
#[tokio::test]
async fn a_room_handed_back_leaves_the_other_controllers_water_and_helper_alone() {
    let sim = Sim::new(1);
    let map = |r: &mut crop_steering_store::models::Room| {
        r.hardware.watchdog_helper_entity = Some(HELPER.into());
    };
    sim.store.update_room(ROOM, map).unwrap();
    sim.s().put(HELPER, "");
    let at = first_valve().await + Duration::minutes(12);
    // No pass sees the switch before its shot is under way.
    sim.s().at(at, |s, _| {
        s.put(OTHER, "on");
        for e in [PUMP, MAIN, &valve(1), WASTE] {
            s.put(e, "on");
        }
        s.put(HELPER, "{\"by\":\"the other one\"}");
    });
    sim.until(at + Duration::minutes(5)).await;
    assert_eq!(sim.room().control_mode, ControlMode::Shadow);
    let s = sim.s();
    let sent: Vec<_> = s.writes.iter().filter(|w| w.0 >= at).collect();
    assert!(sent.is_empty(), "{sent:?}");
    assert!(s.texts.iter().all(|x| x.0 < at));
    assert_eq!(s.on_now().len(), 4);
    assert_eq!(s.reads(HELPER), "{\"by\":\"the other one\"}");
}

/// Joined in its last seconds, before it looked: it ends as it was going to, and still leaves the pump.
#[tokio::test]
async fn a_shot_that_ends_beside_another_valve_leaves_the_pump_and_is_no_fault() {
    let probe = Sim::new(1);
    next_door(&probe);
    let first = first_valve().await;
    probe.until(first + Duration::minutes(20)).await;
    let end = first + Duration::seconds(probe.shots()[0].duration_s as i64);
    let sim = Sim::new(1);
    next_door(&sim);
    their_shot(&sim, end - Duration::seconds(2), end + Duration::minutes(4));
    sim.until(end + Duration::minutes(3)).await;
    assert!(!sim.s().is_on(&valve(1)));
    assert!(sim.s().is_on(PUMP) && sim.s().is_on(MAIN));
    assert_eq!(sim.room().hardware_fault_latch, None);
    assert_eq!(sim.shots()[0].status, "completed");
    sim.until(end + Duration::minutes(8)).await;
    assert_eq!(sim.s().on_now(), Vec::<String>::new());
}

#[tokio::test]
async fn a_stop_all_next_door_ends_the_shot_it_takes_the_pump_from() {
    let sim = Sim::new(1);
    next_door(&sim);
    let at = first_valve().await + Duration::seconds(23);
    let stop = async {
        sim.wait(at).await;
        sim.ctl.stop_all(NEXT).await.unwrap();
        assert!(!sim.s().is_on(PUMP) && !sim.s().is_on(MAIN));
        sim.wait(at + Duration::seconds(10)).await;
        assert_eq!(sim.s().on_now(), Vec::<String>::new(), "its valve as well");
    };
    tokio::join!(sim.until(at + Duration::minutes(2)), stop);
    let shot = sim.shots().remove(0);
    assert!(shot.reason.contains("STOP ALL"), "{}", shot.reason);
    assert!(shot.commanded_l < sim.given(1) + 5.0 * sim.zone(1).flow_lps());
    sim.assert_counted();
}

#[tokio::test]
async fn a_leak_next_door_ends_the_shot_it_takes_the_pump_from() {
    let sim = Sim::new(1);
    next_door(&sim);
    // This controller runs both rooms.
    (sim.store.set_control_mode(NEXT, ControlMode::Live, "test")).unwrap();
    (sim.store.update_room(NEXT, |r| r.watering_enabled = false)).unwrap();
    (sim.store
        .update_room(ROOM, |r| r.hardware.sump_power_entity = Some(SUMP.into())))
    .unwrap();
    let at = first_valve().await + Duration::seconds(23);
    let leak = async {
        sim.wait(at).await;
        sim.ctl.set_sump_leak(NEXT, true).await.unwrap();
        assert!(!sim.s().is_on(PUMP) && !sim.s().is_on(MAIN));
    };
    tokio::join!(sim.until(at + Duration::minutes(2)), leak);
    assert_eq!(sim.s().on_now(), Vec::<String>::new());
    let shot = sim.shots().remove(0);
    assert!(
        shot.reason.contains("a leak in Next door"),
        "{}",
        shot.reason
    );
    assert!(shot.commanded_l < sim.given(1) + 5.0 * sim.zone(1).flow_lps());
    sim.assert_counted();
    let told: f64 = sim.room().runoff.shots.iter().map(|s| s[1]).sum();
    assert!((told - shot.commanded_l).abs() < 0.05, "{told}");
}

#[tokio::test]
async fn a_pump_switched_off_by_hand_ends_the_shot_that_uses_it() {
    let at = first_valve().await + Duration::seconds(23);
    for room in [ROOM, NEXT] {
        let sim = Sim::new(1);
        next_door(&sim);
        (sim.store.set_control_mode(NEXT, ControlMode::Live, "test")).unwrap();
        (sim.store.update_room(NEXT, |r| r.watering_enabled = false)).unwrap();
        let off = async {
            sim.wait(at).await;
            let pump = "pump_master";
            (sim.ctl.toggle_solenoid(room, pump, false, None).await).unwrap();
        };
        tokio::join!(sim.until(at + Duration::minutes(1)), off);
        assert_eq!(sim.s().on_now(), Vec::<String>::new());
        let shot = sim.shots().remove(0);
        assert!(shot.reason.contains("by hand"), "{room}: {}", shot.reason);
        assert!(shot.commanded_l < sim.given(1) + 5.0 * sim.zone(1).flow_lps());
    }
}

#[tokio::test]
async fn a_pump_the_other_controller_takes_up_the_second_it_is_let_go_stays_on() {
    let shot = async |from: Option<DateTime<Utc>>| {
        let sim = Sim::new(1);
        next_door(&sim);
        if let Some(from) = from {
            their_shot(&sim, from, from + Duration::minutes(5));
        }
        let end = from.map_or(t(1, 12, 0), |f| f + Duration::minutes(4));
        sim.until(end).await;
        sim
    };
    let off = format!("off {PUMP}");
    let alone = shot(None).await;
    let let_go = alone.s().writes.iter().find(|w| w.1 == off).unwrap().0;
    // Before the off is read back.
    let from = let_go + Duration::milliseconds(300);
    let sim = shot(Some(from)).await;
    assert_eq!(since(&sim, from), Vec::<String>::new());
    assert!(sim.s().is_on(PUMP) && sim.s().is_on(MAIN) && sim.s().is_on(&valve(THEIRS)));
    assert_eq!(sim.room().hardware_fault_latch, None);
    assert_eq!(sim.shots()[0].status, "completed");
    sim.until(from + Duration::minutes(8)).await;
    assert!(sim.store.list_opened().unwrap().is_empty());
}
