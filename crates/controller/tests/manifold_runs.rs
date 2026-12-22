//! Doses, batches, fills and flushes on fake plumbing.
mod fake;

use crop_steering_controller::{actuator, manifold};
use crop_steering_ha::clock::Clock;
use crop_steering_store::models::ControlMode;
use fake::*;

#[test]
fn a_batch_closes_fills_mixes_and_doses_in_order() {
    let r = Rig::new();
    r.hw.lock().tank_pct = 12.0;
    seq(&r, "batch_refill", false).unwrap();
    r.assert_safe("batch");
    let calls = r.hw.calls();
    let at = |c: &str| {
        calls
            .iter()
            .position(|x| x == c)
            .unwrap_or_else(|| panic!("no {c} in {calls:#?}"))
    };
    let order = [
        format!("off {MAIN}"),
        format!("on {FILL}"),
        format!("on {RECIRC}"),
        format!("on {PUMP}"),
        "press button.demo_balance_start".into(),
        "press button.demo_core_start".into(),
        "press button.demo_bloom_start".into(),
    ];
    assert!(
        order.windows(2).all(|w| at(&w[0]) < at(&w[1])),
        "{calls:#?}"
    );
    let given: Vec<_> = ledger(&r)
        .doses
        .iter()
        .map(|d| (d.pump_id.clone(), d.given_ml, d.result.clone()))
        .collect();
    assert_eq!(
        given,
        [("bloom", 20.0), ("core", 20.0), ("balance", 30.0)].map(|(p, ml)| (
            p.into(),
            Some(ml),
            "finished".into()
        ))
    );
    assert!(r.get().manifold_state.tank_last_filled.is_some());
    assert_eq!(r.codes(), Vec::<String>::new());
    // The mix waits are real time, and so is the wait between concentrates.
    let times: Vec<_> =
        r.hw.lock()
            .calls
            .iter()
            .filter(|c| c.1.starts_with("press"))
            .map(|c| c.0)
            .collect();
    assert!((times[1] - times[0]).num_seconds() >= 3 + 4, "{times:?}");
}

#[test]
fn a_dose_dropped_at_any_await_is_closed_by_the_next_pass() {
    let n = sweep(
        "dose",
        |_| {},
        async |r| {
            manifold::run_sequenced_dose(
                &r.store, &*r.hw, &*r.clock, &r.room, "balance", 30.0, false,
            )
            .await
            .unwrap();
        },
    );
    println!("dose: {n} await points");
    assert!(n > 100);
}

#[test]
fn a_batch_dropped_at_any_await_is_closed_by_the_next_pass() {
    let n = sweep(
        "batch",
        |_| {},
        async |r| {
            manifold::run_manifold_sequence(
                &r.store,
                &*r.hw,
                &*r.clock,
                &r.room,
                "batch_refill",
                None,
                None,
                false,
            )
            .await
            .unwrap();
        },
    );
    println!("batch: {n} await points");
    assert!(n > 200);
}

#[test]
fn every_other_run_dropped_at_any_await_is_closed_by_the_next_pass() {
    for action in [
        "fill_tank",
        "recirculate",
        "flush_mainline",
        "flush_table",
        "drain_waste",
    ] {
        let n = sweep(
            action,
            |_| {},
            async |r| {
                manifold::run_manifold_sequence(
                    &r.store,
                    &*r.hw,
                    &*r.clock,
                    &r.room,
                    action,
                    Some(1),
                    Some(6),
                    false,
                )
                .await
                .unwrap();
            },
        );
        println!("{action}: {n} await points");
        assert!(n > 40, "{action}: {n}");
    }
    let n = sweep(
        "prime",
        |r| r.hw.lock().bench = true,
        async |r| {
            manifold::set_pump_prime(&r.store, &*r.hw, &*r.clock, &r.room, Some("core"), true)
                .await
                .unwrap();
        },
    );
    println!("prime: {n} await points");
}

#[test]
fn an_interrupted_dose_is_told_and_not_continued() {
    let r = Rig::new();
    let mut polls = 0;
    // Dropped while the pump doses.
    while !r.hw.is_on(&dosing_of("balance")) {
        polls += 5;
        let fresh = Rig::new();
        poll_then_drop(
            polls,
            manifold::run_sequenced_dose(
                &fresh.store,
                &*fresh.hw,
                &*fresh.clock,
                &fresh.room,
                "balance",
                30.0,
                false,
            ),
        );
        if fresh.hw.is_on(&dosing_of("balance")) {
            assert_eq!(fresh.records(), 1);
            service(&fresh);
            fresh.assert_safe("interrupted");
            assert_eq!(fresh.codes(), ["CS-803"]);
            let d = &ledger(&fresh).doses[0];
            assert_eq!(
                (d.result.as_str(), d.given_ml),
                ("interrupted by a restart", None)
            );
            assert_eq!(fresh.hw.count("press"), 1);
            return;
        }
        assert!(polls < 5000, "never dosing");
    }
}

#[test]
fn what_does_not_close_keeps_the_room_held_until_it_does() {
    let r = Rig::new();
    r.hw.fault(PUMP, Fault::WontClose);
    let e = seq(&r, "recirculate", false).unwrap_err();
    assert!(e.contains(PUMP), "{e}");
    assert!(r.get().dosing_hold);
    assert_eq!(r.records(), 1);
    assert_eq!(r.codes(), ["CS-806"]);
    assert!(
        dose(&r, "balance", 30.0)
            .unwrap_err()
            .contains("not switched off yet")
    );
    r.advance(60);
    service(&r);
    assert!(r.get().dosing_hold);
    r.hw.mend();
    r.advance(60);
    service(&r);
    assert!(!r.hw.is_on(PUMP));
    assert!(!r.get().dosing_hold);
    assert_eq!(r.records(), 0);
}

#[test]
fn a_late_read_back_is_waited_for() {
    let r = Rig::new();
    for e in [PUMP, RECIRC, INTAKE, FILL] {
        r.hw.fault(e, Fault::Late(3));
    }
    seq(&r, "batch_refill", false).unwrap();
    r.assert_safe("late");
}

#[test]
fn a_switch_that_never_answers_stops_the_run_safely() {
    for (entity, code) in [
        (RECIRC, "CS-805"),
        (INTAKE, "CS-805"),
        (POWER, "CS-805"),
        (PUMP, "CS-805"),
        (FILL, "CS-804"),
    ] {
        for fault in [Fault::Stuck, Fault::Errors] {
            let r = Rig::new();
            r.hw.fault(entity, fault);
            seq(&r, "batch_refill", false).unwrap_err();
            assert_eq!(r.hw.count("press"), 0, "{entity} {fault:?}: dosed");
            assert_eq!(r.hw.on_now(), Vec::<String>::new(), "{entity} {fault:?}");
            if fault == Fault::Stuck {
                assert_eq!(r.codes(), [code], "{entity} {fault:?}");
            }
            r.hw.mend();
            service(&r);
            r.assert_safe(&format!("{entity} {fault:?}"));
        }
    }
}

#[test]
fn a_fill_stops_when_the_tank_can_not_be_seen_or_does_not_fill() {
    // (what happens, seconds after it opened that the valve must be shut by)
    let r = Rig::new();
    r.hw.lock().fill_pct_s = 0.0;
    let e = seq(&r, "fill_tank", false).unwrap_err();
    assert!(e.contains("did not read full within 2 min"), "{e}");
    r.assert_safe("no water");
    assert_eq!(r.codes(), ["CS-804"]);

    let r = Rig::new();
    r.hw.lock().fill_pct_s = 0.5;
    r.hw.after(10, FULL, "unavailable");
    let e = seq(&r, "fill_tank", false).unwrap_err();
    assert!(e.contains("can't be read"), "{e}");
    assert!((r.clock.now() - t0()).num_seconds() < 45);
    r.assert_safe("sensor lost");

    for (e, v) in [
        (FULL, "unavailable"),
        (LEVEL, "unknown"),
        (FULL, "problem"),
        (LEAK, "unavailable"),
    ] {
        let r = Rig::new();
        r.hw.set(e, v);
        seq(&r, "fill_tank", false).unwrap_err();
        assert_eq!(r.hw.count(&format!("on {FILL}")), 0, "{e} {v}");
        r.assert_safe(e);
    }

    let r = Rig::new();
    r.hw.lock().tank_pct = 100.0;
    seq(&r, "fill_tank", false).unwrap();
    assert_eq!(r.hw.count(&format!("on {FILL}")), 0);
}

#[test]
fn a_fill_never_runs_with_the_waste_valve_open() {
    let r = Rig::new();
    r.hw.set(WASTE, "on");
    r.hw.fault(WASTE, Fault::Stuck);
    seq(&r, "fill_tank", false).unwrap_err();
    assert_eq!(r.hw.count(&format!("on {FILL}")), 0);

    let r = Rig::new();
    r.hw.lock().fill_pct_s = 0.5;
    r.hw.after(12, WASTE, "on");
    let e = seq(&r, "fill_tank", false).unwrap_err();
    assert!(e.contains("waste valve"), "{e}");
    assert!(!r.hw.is_on(FILL));
}

#[test]
fn an_ultrasonic_sensor_reads_a_distance() {
    // Small is full.
    assert_eq!(
        manifold::level_from_distance(50.0, 50.0, 800.0),
        Some(100.0)
    );
    assert_eq!(manifold::level_from_distance(800.0, 50.0, 800.0), Some(0.0));
    assert_eq!(
        manifold::level_from_distance(425.0, 50.0, 800.0),
        Some(50.0)
    );
    // No echo, a calibration the wrong way round, and a distance outside the tank are no reading.
    for (mm, full, empty) in [
        (0.0, 50.0, 800.0),
        (-1.0, 50.0, 800.0),
        (400.0, 800.0, 50.0),
        (3000.0, 50.0, 800.0),
        (f64::NAN, 50.0, 800.0),
    ] {
        assert_eq!(
            manifold::level_from_distance(mm, full, empty),
            None,
            "{mm} {full} {empty}"
        );
    }
    let r = Rig::new();
    r.edit(|x| {
        x.hardware.tank_level_entity = None;
        x.hardware.ultrasonic_tank_entity = Some("sensor.demo_mm".into());
    });
    r.hw.set_unit("sensor.demo_mm", "0", "mm");
    assert!(
        dose(&r, "balance", 30.0)
            .unwrap_err()
            .contains("can't be read")
    );
    r.hw.set("sensor.demo_mm", "760");
    assert!(dose(&r, "balance", 30.0).unwrap_err().contains("minimum"));
    r.hw.set("sensor.demo_mm", "200");
    dose(&r, "balance", 30.0).unwrap();
}

#[test]
fn a_dose_needs_a_tank_that_is_known_and_not_empty() {
    for (pct, words) in [
        ("5", "minimum"),
        ("unavailable", "can't be read"),
        ("150", "can't be read"),
    ] {
        let r = Rig::new();
        if let Ok(p) = pct.parse() {
            r.hw.lock().tank_pct = p;
            r.edit(|x| x.hardware.full_sensor_entity = None);
        } else {
            r.hw.set(LEVEL, pct);
        }
        let e = dose(&r, "balance", 30.0).unwrap_err();
        assert!(e.starts_with("refused") && e.contains(words), "{pct}: {e}");
        assert_eq!(r.hw.calls(), Vec::<String>::new());
    }
}

#[test]
fn the_pump_must_draw_its_power_before_and_during_a_dose() {
    // Draws nothing.
    let r = Rig::new();
    r.hw.lock().watts = 20.0;
    let e = dose(&r, "balance", 30.0).unwrap_err();
    assert!(e.contains("did not draw 100 W"), "{e}");
    assert_eq!(
        (r.hw.count("press"), r.codes()),
        (0, vec!["CS-805".to_string()])
    );
    r.assert_safe("no watts");

    // The power sensor gives nothing: no proof, no dose.
    let r = Rig::new();
    r.hw.set(WATTS, "unavailable");
    dose(&r, "balance", 30.0).unwrap_err();
    assert_eq!(r.hw.count("press"), 0);
    r.assert_safe("blind watts");

    // No power sensor at all, though a minimum is set.
    let r = Rig::new();
    r.edit(|x| x.hardware.pump_power_sensor_entity = None);
    let e = dose(&r, "balance", 30.0).unwrap_err();
    assert!(e.contains("no power sensor to read it"), "{e}");
    assert_eq!(r.hw.calls(), Vec::<String>::new());

    // It stops drawing mid-mix.
    let r = Rig::new();
    r.edit(|x| x.manifold.recirc_premix_s = 120);
    r.hw.after(60, WATTS, "unavailable");
    let e = dose(&r, "balance", 30.0).unwrap_err();
    assert!(e.contains("power"), "{e}");
    assert_eq!(r.hw.count("press"), 0);
    assert!((r.clock.now() - t0()).num_seconds() < 100);
    r.assert_safe("lost watts");

    // Or draws too little: a dip is let pass, ten seconds of it is not.
    for (secs, ends) in [(5, false), (600, true)] {
        let r = Rig::new();
        r.edit(|x| x.manifold.recirc_premix_s = 120);
        let e = drive(
            manifold::run_sequenced_dose(
                &r.store, &*r.hw, &*r.clock, &r.room, "balance", 30.0, false,
            ),
            || {
                let at = (r.clock.now() - t0()).num_seconds();
                r.hw.lock().watts = if (60..60 + secs).contains(&at) {
                    20.0
                } else {
                    280.0
                };
            },
        );
        assert_eq!(e.is_err(), ends, "{secs} s");
        assert_eq!(r.hw.count("press"), usize::from(!ends));
        if ends {
            assert!((r.clock.now() - t0()).num_seconds() < 90);
        }
        r.assert_safe("low watts");
    }
}

#[test]
fn a_dose_never_goes_in_without_a_mixing_loop() {
    for f in [
        (|x| x.hardware.recirc_valve_entity = None) as fn(&mut crop_steering_store::models::Room),
        |x| x.hardware.pump_entity = None,
    ] {
        let r = Rig::new();
        r.edit(f);
        assert!(
            dose(&r, "balance", 30.0)
                .unwrap_err()
                .starts_with("refused")
        );
        assert!(
            seq(&r, "batch_refill", false)
                .unwrap_err()
                .starts_with("refused")
        );
        assert_eq!(r.hw.calls(), Vec::<String>::new());
    }
}

#[test]
fn a_dose_that_runs_past_its_time_is_cut() {
    let r = Rig::new();
    r.hw.lock().dosers.get_mut("balance").unwrap().runs = 100.0;
    let e = dose(&r, "balance", 100.0).unwrap_err();
    assert!(e.contains("ran past its time"), "{e}");
    assert_eq!(r.codes(), ["CS-801"]);
    let d = &ledger(&r).doses[0];
    assert_eq!(d.result, "ran past its time");
    r.assert_safe("overrun");
    // 100 mL at 10 mL/s is 10 s: cut at 10 x 1.25 + 20.
    let s = r.hw.lock();
    let at = |c: &str| s.calls.iter().find(|x| x.1 == c).unwrap().0;
    let ran =
        (at("off switch.demo_balance_power") - at("press button.demo_balance_start")).num_seconds();
    assert!((32..=36).contains(&ran), "{ran}");
}

#[test]
fn a_dose_that_never_shows_or_ends_early_is_not_counted_as_given() {
    let r = Rig::new();
    r.hw.lock().dosers.get_mut("balance").unwrap().runs = 0.0;
    assert!(
        dose(&r, "balance", 100.0)
            .unwrap_err()
            .contains("not confirmed")
    );
    assert_eq!(ledger(&r).doses[0].given_ml, None);
    let stock = |r: &Rig| {
        r.store
            .list_dosing_pumps(&r.room)
            .unwrap()
            .iter()
            .find(|p| p.id == "balance")
            .unwrap()
            .stock_remaining_l
    };
    assert_eq!(stock(&r), 10.0);
    assert_eq!(r.codes(), ["CS-802"]);
    r.assert_safe("not confirmed");

    let r = Rig::new();
    r.hw.lock().dosers.get_mut("balance").unwrap().runs = 0.2;
    assert!(
        dose(&r, "balance", 100.0)
            .unwrap_err()
            .contains("ended early")
    );
    let given = ledger(&r).doses[0].given_ml.unwrap();
    assert!((10.0..=40.0).contains(&given), "{given}");
    assert!((stock(&r) - (10.0 - given / 1000.0)).abs() < 1e-9);
    r.assert_safe("early");
}

#[test]
fn a_blink_faster_than_the_reads_is_found_in_the_recorder() {
    // 2 mL at 10 mL/s doses for 0.2 s, between two reads.
    let r = Rig::new();
    dose(&r, "balance", 2.0).unwrap();
    assert_eq!(ledger(&r).doses[0].result, "finished");
}

#[test]
fn a_stop_ends_a_run_within_two_seconds() {
    for how in [
        "request",
        "kill switch",
        "fault",
        "leak sensor",
        "stop all's room write",
        "room off",
    ] {
        let r = Rig::new();
        r.edit(|x| x.manifold.recirc_premix_s = 600);
        let mut polls = 0;
        // Find a moment in the middle of the mix, then stop and see how long it goes on.
        let fut = manifold::run_sequenced_dose(
            &r.store, &*r.hw, &*r.clock, &r.room, "balance", 30.0, false,
        );
        let _runtime = in_runtime();
        let mut fut = std::pin::pin!(fut);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let mut stopped_at = None;
        let end = loop {
            polls += 1;
            assert!(polls < 100_000);
            if let std::task::Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                break v;
            }
            if stopped_at.is_none() && (r.clock.now() - t0()).num_seconds() >= 60 {
                stopped_at = Some(r.clock.now());
                match how {
                    "request" => manifold::request_stop(&r.room),
                    "kill switch" => r.edit(|x| x.watering_enabled = false),
                    "fault" => r.edit(|x| x.hardware_fault_latch = Some("stuck".into())),
                    "leak sensor" => r.hw.set(LEAK, "on"),
                    "room off" => r.edit(|x| x.active = false),
                    _ => r.edit(|x| {
                        x.dosing_hold = false;
                        x.manifold_state.active_sequence = None;
                    }),
                }
            }
        };
        assert!(end.is_err(), "{how}");
        let off_at =
            r.hw.lock()
                .calls
                .iter()
                .rfind(|c| c.1 == format!("off {PUMP}"))
                .unwrap()
                .0;
        assert!(
            (off_at - stopped_at.unwrap()).num_seconds() <= 2,
            "{how}: {off_at}"
        );
        assert_eq!(r.hw.count("press"), 0, "{how}");
        r.assert_safe(how);
        if how == "leak sensor" {
            let room = r.get();
            assert!(room.manifold_state.leak_detected && room.hardware_fault_latch.is_some());
            assert!(!room.watering_enabled);
            assert!(r.codes().contains(&"CS-321".to_string()));
        }
    }
}

#[test]
fn a_clock_set_back_never_lengthens_a_run() {
    let r = Rig::new();
    r.edit(|x| x.manifold.recirc_premix_s = 60);
    let fut =
        manifold::run_sequenced_dose(&r.store, &*r.hw, &*r.clock, &r.room, "balance", 30.0, false);
    let _runtime = in_runtime();
    let mut fut = std::pin::pin!(fut);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let mut polls = 0usize;
    let mut set_back = false;
    while fut.as_mut().poll(&mut cx).is_pending() {
        polls += 1;
        if !set_back && (r.clock.now() - t0()).num_seconds() >= 20 {
            set_back = true;
            r.clock.set(t0() - chrono::Duration::hours(1));
        }
        assert!(polls < 3000, "the run waits for the clock to catch up");
    }
    assert!(set_back);
}

#[test]
fn an_operators_edit_during_a_run_is_kept() {
    let r = Rig::new();
    let fut = manifold::run_manifold_sequence(
        &r.store,
        &*r.hw,
        &*r.clock,
        &r.room,
        "recirculate",
        None,
        Some(60),
        false,
    );
    let _runtime = in_runtime();
    let mut fut = std::pin::pin!(fut);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let mut edited = false;
    while fut.as_mut().poll(&mut cx).is_pending() {
        if !edited && r.hw.is_on(PUMP) {
            edited = true;
            r.edit(|x| {
                x.feed_ph_max = 6.3;
                x.name = "Renamed".into();
            });
        }
    }
    let room = r.get();
    assert_eq!((room.feed_ph_max, room.name.as_str()), (6.3, "Renamed"));
}

#[test]
fn a_whole_recipe_never_goes_on_top_of_another() {
    // Full tank, no fill: its EC must read, and read low.
    for (ec, ok) in [("0.4", true), ("2.6", false), ("unavailable", false)] {
        let r = Rig::new();
        r.hw.lock().tank_pct = 100.0;
        r.hw.set(EC, ec);
        let got = seq(&r, "batch_refill", true);
        assert_eq!(got.is_ok(), ok, "{ec}: {got:?}");
        assert_eq!(r.hw.count("press") > 0, ok, "{ec}");
    }
    // A stale EC is no EC.
    let r = Rig::new();
    r.hw.lock().tank_pct = 100.0;
    r.hw.frozen(EC, t0() - chrono::Duration::hours(1));
    assert!(
        seq(&r, "batch_refill", true)
            .unwrap_err()
            .contains("can't be read")
    );
    // Asked to fill, but the tank reads full already: no fresh water went in, so the same check holds.
    let r = Rig::new();
    r.hw.lock().tank_pct = 100.0;
    r.hw.set(EC, "2.6");
    assert!(
        seq(&r, "batch_refill", false)
            .unwrap_err()
            .contains("Double-dose")
    );
    // Not full, and told there is no need to fill.
    let r = Rig::new();
    assert!(
        seq(&r, "batch_refill", true)
            .unwrap_err()
            .contains("full tank")
    );
    assert_eq!(r.hw.calls(), Vec::<String>::new());
}

#[test]
fn the_waters_other_users_are_never_disturbed() {
    // A shot in flight on the same plumbing.
    let r = Rig::new();
    let shot = serde_json::from_value(serde_json::json!({
        "id": "s", "room_id": r.room, "zone_id": 1, "pump_entity": PUMP, "main_line_entity": MAIN,
        "valve_entity": VALVE, "started_at": t0(), "expected_end_at": t0(), "duration_s": 30,
        "flow_lps": 0.01, "opened": []
    }))
    .unwrap();
    r.store.record_active_shot(&shot).unwrap();
    assert!(
        dose(&r, "balance", 30.0)
            .unwrap_err()
            .contains("shot is in flight")
    );
    assert_eq!(r.hw.calls(), Vec::<String>::new());

    // Another room on the same pump is held for as long as the tank is made.
    let r = Rig::new();
    let mut other = a_room(&format!("{}-b", r.room));
    other.hardware.main_line_entity = Some("switch.demo_main_b".into());
    r.hw.set("switch.demo_main_b", "off");
    r.store.upsert_room(&other).unwrap();
    let fut = manifold::run_manifold_sequence(
        &r.store,
        &*r.hw,
        &*r.clock,
        &r.room,
        "recirculate",
        None,
        Some(30),
        false,
    );
    let _runtime = in_runtime();
    let mut fut = std::pin::pin!(fut);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let held = |r: &Rig| r.store.get_room(&other.id).unwrap().unwrap().dosing_hold;
    let mut seen = false;
    while fut.as_mut().poll(&mut cx).is_pending() {
        if r.hw.is_on(PUMP) && !seen {
            seen = true;
            assert!(held(&r));
        }
    }
    assert!(seen && !held(&r));
}

#[test]
fn an_outside_hold_or_a_blind_one_refuses() {
    for (e, v) in [
        (HOLD, "on"),
        (HOLD, "unavailable"),
        (LEAK, "on"),
        (LEAK, "unknown"),
    ] {
        let r = Rig::new();
        r.hw.set(e, v);
        for action in [
            "batch_refill",
            "recirculate",
            "flush_mainline",
            "drain_waste",
        ] {
            let got = seq(&r, action, false).unwrap_err();
            assert!(got.starts_with("refused"), "{e} {v} {action}: {got}");
        }
        assert!(
            dose(&r, "balance", 30.0)
                .unwrap_err()
                .starts_with("refused")
        );
        assert_eq!(r.hw.calls(), Vec::<String>::new(), "{e} {v}");
        assert!(!r.get().dosing_hold);
    }
}

#[test]
fn two_chemicals_never_run_together() {
    let r = Rig::new();
    r.hw.set(&power_of("core"), "on");
    let e = dose(&r, "balance", 30.0).unwrap_err();
    assert!(e.contains("Core is running by hand"), "{e}");
    r.hw.set(&power_of("core"), "off");
    r.hw.set(&dosing_of("core"), "on");
    let e = dose(&r, "balance", 30.0).unwrap_err();
    assert!(e.contains("Core is dosing already"), "{e}");
    assert!(
        run(manifold::set_pump_prime(
            &r.store, &*r.hw, &*r.clock, &r.room, None, true
        ))
        .is_err()
    );
    assert_eq!(r.hw.calls(), Vec::<String>::new());
}

#[test]
fn a_dose_has_a_daily_limit_and_a_calibration_age() {
    let r = Rig::new();
    r.pump("balance", |p| p.setup.max_daily_ml = Some(70.0));
    dose(&r, "balance", 30.0).unwrap();
    dose(&r, "balance", 30.0).unwrap();
    assert!(
        dose(&r, "balance", 30.0)
            .unwrap_err()
            .contains("70 mL a day")
    );
    r.advance(24 * 3600);
    dose(&r, "balance", 30.0).unwrap();

    let r = Rig::new();
    r.pump("balance", |p| p.setup.calibration_max_age_days = Some(30));
    assert!(
        dose(&r, "balance", 30.0)
            .unwrap_err()
            .contains("not calibrated in the last 30 days")
    );
    r.pump("balance", |p| {
        p.setup.calibrated_at = Some(t0() - chrono::Duration::days(10))
    });
    dose(&r, "balance", 30.0).unwrap();
    r.pump("balance", |p| p.calibrated_ml_per_s = 5.0);
    assert!(
        dose(&r, "balance", 30.0)
            .unwrap_err()
            .contains("its last calibration gave 5 mL/s")
    );
}

#[test]
fn a_day_of_many_doses_still_counts_them_all() {
    let r = Rig::new();
    r.pump("balance", |p| p.setup.max_daily_ml = Some(100.0));
    let mut book = ledger(&r);
    dose(&r, "balance", 30.0).unwrap();
    let mut one = ledger(&r).doses.remove(0);
    (one.ml, one.given_ml) = (0.25, Some(0.25));
    let day = chrono::Duration::days(1);
    book.doses = vec![one.clone(); 300];
    one.at -= day * 5;
    book.doses.extend(vec![one; 300]);
    let key = format!("dosing:{}", r.room);
    r.store.put_runtime_state(&key, &book).unwrap();
    dose(&r, "balance", 20.0).unwrap();
    // 75 mL of small doses and 20: another 20 is over.
    let e = dose(&r, "balance", 20.0).unwrap_err();
    assert!(e.contains("gave 95 mL today"), "{e}");
    assert_eq!(ledger(&r).doses.len(), 301, "days long gone are dropped");
}

#[test]
fn units_are_read_and_not_guessed() {
    // A flow in mL/min.
    let r = Rig::new();
    r.hw.set_unit(&flow_of("balance"), "600", "mL/min");
    run(manifold::run_sequenced_dose(
        &r.store, &*r.hw, &*r.clock, &r.room, "balance", 1500.0, false,
    ))
    .ok();
    assert!(
        r.hw.count("press") == 1,
        "{:?}",
        r.get().manifold_state.sequence_log
    );
    // A volume number in litres.
    let r = Rig::new();
    r.hw.set_unit(&volume_of("balance"), "0.025", "L");
    dose(&r, "balance", 30.0).ok();
    assert_eq!(
        r.hw.count(&format!("set {} 0.03", volume_of("balance"))),
        1,
        "{:?}",
        r.hw.calls()
    );
    assert_eq!(r.hw.state(&volume_of("balance")), "0.025");
    // A unit nobody knows.
    let r = Rig::new();
    r.hw.set_unit(&flow_of("balance"), "10", "furlongs");
    assert!(
        dose(&r, "balance", 30.0)
            .unwrap_err()
            .contains("not calibrated")
    );
}

#[test]
fn a_pump_that_is_not_set_up_is_refused_not_pretended() {
    for f in [
        (|p| p.volume_entity = None) as fn(&mut crop_steering_store::models::DosingPump),
        |p| p.start_entity = None,
        |p| p.power_entity = None,
        |p| p.setup.dosing_entity = None,
        |p| p.setup.max_ml = None,
    ] {
        let r = Rig::new();
        r.pump("balance", f);
        assert!(
            dose(&r, "balance", 30.0)
                .unwrap_err()
                .contains("can't be used")
        );
        assert_eq!(r.hw.calls(), Vec::<String>::new());
        assert!(ledger(&r).doses.is_empty());
    }
}

#[test]
fn a_volume_that_does_not_take_is_never_pressed() {
    let r = Rig::new();
    r.hw.fault(&volume_of("balance"), Fault::Stuck);
    let e = dose(&r, "balance", 30.0).unwrap_err();
    assert!(e.contains("did not read back 30 mL"), "{e}");
    assert_eq!(r.hw.count("press"), 0);
    assert!(ledger(&r).doses.is_empty());
}

#[test]
fn a_flush_or_drain_needs_a_proven_way_out() {
    for (action, valve) in [
        ("flush_mainline", FLUSH),
        ("flush_table", TABLE_FLUSH),
        ("drain_waste", WASTE),
    ] {
        let r = Rig::new();
        seq(&r, action, false).unwrap();
        r.assert_safe(action);
        // The valve does not open: the pump never starts.
        let r = Rig::new();
        r.hw.fault(valve, Fault::Stuck);
        seq(&r, action, false).unwrap_err();
        assert_eq!(r.hw.count(&format!("on {PUMP}")), 0, "{action}");
        r.assert_safe(action);
    }
    let r = Rig::new();
    r.edit(|x| {
        x.hardware.flush_valve_entity = None;
        x.hardware.waste_valve_entity = None;
    });
    let mut z = r.store.get_zone(&r.room, 1).unwrap().unwrap();
    z.flush_valve_entity = None;
    r.store.upsert_zone(&z).unwrap();
    for action in ["flush_mainline", "flush_table", "drain_waste"] {
        assert!(
            seq(&r, action, false).unwrap_err().starts_with("refused"),
            "{action}"
        );
    }
    assert_eq!(r.hw.calls(), Vec::<String>::new());
}

#[test]
fn a_leak_stops_the_room_and_only_a_person_clears_it() {
    let r = Rig::new();
    r.hw.set(VALVE, "on");
    r.hw.set(MAIN, "on");
    r.hw.set(PUMP, "on");
    r.hw.set(POWER, "on");
    r.hw.set(LEAK, "on");
    service(&r);
    assert_eq!(r.hw.on_now(), Vec::<String>::new());
    let room = r.get();
    assert!(room.manifold_state.leak_detected && room.hardware_fault_latch.is_some());
    assert!(!room.watering_enabled);
    assert_eq!(r.codes(), ["CS-321"]);
    let clear = |r: &Rig| {
        run(manifold::set_sump_leak_state(
            &r.store, &*r.hw, &*r.clock, &r.room, false,
        ))
    };
    assert!(clear(&r).is_err(), "cleared while wet");
    r.hw.set(LEAK, "unavailable");
    assert!(clear(&r).is_err(), "cleared blind");
    service(&r);
    assert!(r.get().manifold_state.leak_sensor_unreadable);
    r.hw.set(LEAK, "off");
    service(&r);
    assert!(
        r.get().manifold_state.leak_detected,
        "a dry sensor cleared it"
    );
    clear(&r).unwrap();
    let room = r.get();
    assert!(!room.manifold_state.leak_detected && room.hardware_fault_latch.is_some());
}

#[test]
fn a_blind_leak_sensor_is_told() {
    let r = Rig::new();
    service(&r);
    r.hw.set(LEAK, "unavailable");
    r.advance(30);
    service(&r);
    assert_eq!(r.codes(), Vec::<String>::new(), "one missed read");
    r.advance(60);
    service(&r);
    assert_eq!(r.codes(), ["LEAK-SENSOR"]);
    // A real leak is still told over it.
    r.hw.set(LEAK, "on");
    service(&r);
    let alerts = r.store.list_alerts(true).unwrap();
    assert!(
        alerts.iter().any(|a| a.title.contains("Leak Detected")),
        "{alerts:?}"
    );
}

#[test]
fn a_leak_that_can_not_be_stopped_is_stopped_again() {
    let r = Rig::new();
    r.hw.set(PUMP, "on");
    r.hw.set(RECIRC, "on");
    r.hw.fault(PUMP, Fault::WontClose);
    run(manifold::set_sump_leak_state(
        &r.store, &*r.hw, &*r.clock, &r.room, true,
    ))
    .unwrap();
    assert_eq!(r.records(), 1);
    r.hw.mend();
    r.advance(60);
    service(&r);
    assert_eq!((r.records(), r.hw.on_now().len()), (0, 0));
}

#[test]
fn an_old_hold_with_no_record_is_swept_closed() {
    // A database from before runs were recorded: a crash mid-dose left the hold and a pump.
    let r = Rig::new();
    r.edit(|x| {
        x.dosing_hold = true;
        x.manifold_state.active_sequence = Some("Dosing Balance (30 mL)".into());
    });
    r.hw.set(PUMP, "on");
    r.hw.set(RECIRC, "on");
    r.hw.set(&power_of("balance"), "on");
    service(&r);
    r.hw.lock().bad.clear();
    r.assert_safe("swept");
    assert_eq!(r.codes(), ["CS-803"]);
}

#[test]
fn a_finished_batch_is_read_and_judged() {
    for (ec, ph, verdict, codes) in [
        ("2.0", "6.1", "good", vec![]),
        ("9.0", "6.1", "off target", vec!["CS-808"]),
        ("2.0", "unavailable", "not read", vec!["CS-808"]),
    ] {
        let r = Rig::new();
        seq(&r, "batch_refill", false).unwrap();
        r.hw.set(EC, ec);
        r.hw.set(PH, ph);
        service(&r);
        assert_eq!(ledger(&r).mix.unwrap().verdict, None, "judged too soon");
        r.advance(301);
        service(&r);
        assert_eq!(ledger(&r).mix.unwrap().verdict.as_deref(), Some(verdict));
        assert_eq!(r.codes(), codes);
    }
}

#[test]
fn a_low_tank_reminds_a_person_once_a_day() {
    let r = Rig::new();
    r.edit(|x| x.manifold.remind_pct = 35.0);
    let pass = |r: &Rig| {
        r.advance(60);
        service(r);
    };
    let told = |r: &Rig| {
        r.hw.lock()
            .notes
            .iter()
            .filter(|n| n.contains("CS-906"))
            .count()
    };
    pass(&r);
    pass(&r);
    assert_eq!(told(&r), 0);
    pass(&r);
    assert_eq!(told(&r), 1);
    for _ in 0..30 {
        pass(&r);
    }
    assert_eq!(told(&r), 1);
    r.advance(24 * 3600);
    pass(&r);
    assert_eq!(told(&r), 2);
    r.hw.lock().tank_pct = 60.0;
    pass(&r);
    assert_eq!(r.codes(), Vec::<String>::new());
}

#[test]
fn shadow_starts_nothing() {
    let r = Rig::new();
    r.hw.lock().shadow = true;
    assert!(dose(&r, "balance", 30.0).unwrap_err().contains("shadow"));
    assert!(
        seq(&r, "batch_refill", false)
            .unwrap_err()
            .contains("shadow")
    );
    assert!(
        run(manifold::set_pump_prime(
            &r.store,
            &*r.hw,
            &*r.clock,
            &r.room,
            Some("core"),
            true
        ))
        .is_err()
    );
    assert_eq!(r.hw.calls(), Vec::<String>::new());
    assert!(!r.get().dosing_hold);
}

#[test]
fn the_demo_still_shows_a_whole_batch() {
    let r = Rig::new();
    r.hw.lock().demo = true;
    r.edit(|x| {
        x.env.feed_ec = Some(0.5);
        x.env.feed_ph = Some(6.0);
        x.env.tank_level_pct = Some(40.0);
    });
    seq(&r, "batch_refill", false).unwrap();
    let room = r.get();
    assert_eq!(
        (room.env.tank_level_pct, room.env.feed_ec),
        (Some(98.0), Some(2.85))
    );
    assert!(!room.dosing_hold && r.records() == 0);
    assert!(
        (r.clock.now() - t0()).num_seconds() < 30,
        "the demo waits in real time"
    );
    assert!(
        seq(&r, "batch_refill", true)
            .unwrap_err()
            .contains("Double-dose")
    );
}

#[test]
fn rows_from_before_these_settings_still_load() {
    use crop_steering_store::models::{
        ClimateControlConfig, DosingPump, ManifoldConfig, ManifoldState,
    };
    fn old<T: serde::Serialize + serde::de::DeserializeOwned>(v: &T, new: &[&str]) -> T {
        let mut json = serde_json::to_value(v).unwrap();
        for k in new {
            assert!(json.as_object_mut().unwrap().remove(*k).is_some(), "{k}");
        }
        serde_json::from_value(json).unwrap()
    }
    let config = old(
        &ManifoldConfig::default(),
        &[
            "full_state",
            "ph_watch_enabled",
            "ph_dose_s",
            "ph_mix_min",
            "ph_daily_max",
            "ph_margin",
            "remind_pct",
        ],
    );
    // Nothing starts by itself on an old room.
    assert!(!config.ph_watch_enabled && config.remind_pct == 0.0);
    let state = old(&ManifoldState::default(), &["leak_sensor_unreadable"]);
    assert!(!state.leak_sensor_unreadable);
    let climate = old(
        &ClimateControlConfig::default(),
        &[
            "dry_dim_enabled",
            "dry_dim_floor_vwc",
            "dry_dim_level_pct",
            "dry_dim_after_min",
            "dry_dim_max_h",
        ],
    );
    assert!(!climate.enabled && !climate.dry_dim_enabled);

    let r = Rig::new();
    let pump: DosingPump = old(
        &dosing_pump(&r.room, "balance", "balance", 30.0),
        &["dosing_entity", "flow_entity", "max_ml", "restore_volume"],
    );
    r.store.upsert_dosing_pump(&pump).unwrap();
    let e = dose(&r, "balance", 30.0).unwrap_err();
    assert!(e.contains("it has no dosing sensor"), "{e}");
    assert_eq!(r.hw.calls(), Vec::<String>::new());
}

/// Something else has a part of the plumbing on: no dose, no fill and no valve by hand goes on beside it,
/// and it is left as it is.
#[test]
fn nothing_runs_beside_what_somebody_else_has_on() {
    for (e, state) in [
        (MAIN, "on"),
        (PUMP, "on"),
        (VALVE, "on"),
        (WASTE, "on"),
        (FILL, "unavailable"),
        (RECIRC, "unknown"),
    ] {
        let r = Rig::new();
        r.hw.set(e, state);
        for no in [
            dose(&r, "balance", 30.0).unwrap_err(),
            seq(&r, "batch_refill", false).unwrap_err(),
            seq(&r, "fill_tank", false).unwrap_err(),
            seq(&r, "flush_table", false).unwrap_err(),
        ] {
            assert!(no.contains(e), "{e} {state}: {no}");
        }
        assert_eq!(r.hw.calls(), Vec::<String>::new(), "{e} {state}");
        assert_eq!(r.hw.state(e), state);
        assert_eq!(r.records(), 0);
    }
}

/// Another valve opens on the plumbing while the tank mixes: the run ends, closes what it had on and
/// leaves the other's.
#[test]
fn a_run_ends_when_somebody_else_opens_a_valve() {
    let r = Rig::new();
    r.edit(|x| x.manifold.recirc_premix_s = 300);
    r.hw.after(60, TABLE_FLUSH, "on");
    let no = dose(&r, "balance", 30.0).unwrap_err();
    assert!(no.contains(TABLE_FLUSH), "{no}");
    assert!((r.clock.now() - t0()).num_seconds() < 90);
    assert_eq!(r.hw.on_now(), [TABLE_FLUSH]);
    assert_eq!(
        r.hw.count(&format!("off {TABLE_FLUSH}")),
        1,
        "only while it read off"
    );
    assert_eq!(r.hw.count("press"), 0);
    assert_eq!(r.records(), 0);
}

fn given(r: &Rig) -> Vec<(String, f64)> {
    let doses = ledger(r).doses;
    let one = |d: &crop_steering_store::models::DoseEntry| (d.pump_id.clone(), d.ml);
    doses.iter().rev().map(one).collect()
}

/// A recipe is for a whole tank of water. What was in the tank has its share already.
#[test]
fn a_recipe_is_whole_only_for_a_tank_that_was_near_empty() {
    for (before, want) in [
        (9.0, [30.0, 20.0, 20.0]),
        (14.0, [30.0, 20.0, 20.0]),
        (33.0, [20.0, 13.0, 13.0]),
        (60.0, [12.0, 8.0, 8.0]),
        (90.0, [3.0, 2.0, 2.0]),
    ] {
        let r = Rig::new();
        r.hw.lock().tank_pct = before;
        seq(&r, "batch_refill", false).unwrap();
        r.assert_safe("batch");
        let ml: Vec<f64> = given(&r).iter().map(|d| d.1).collect();
        assert_eq!(ml, want, "from {before}%");
    }
}

#[test]
fn a_part_used_tank_is_refilled_and_dosed_by_what_was_added() {
    // 40 % of a strong mix, thinned to 1.0 by the water.
    let r = Rig::new();
    r.hw.lock().tank_pct = 40.0;
    r.hw.set(EC, "2.5");
    r.hw.after(8, EC, "1.2");
    seq(&r, "batch_refill", false).unwrap();
    assert_eq!(given(&r)[0].1, 18.0);
    // It does not get thinner: more salt than was in it, from somewhere.
    let r = Rig::new();
    r.hw.lock().tank_pct = 40.0;
    r.hw.set(EC, "2.5");
    let no = seq(&r, "batch_refill", false).unwrap_err();
    assert!(no.contains("EC"), "{no}");
    assert_eq!(r.hw.count("press"), 0);
    r.assert_safe("too strong");
}

#[test]
fn a_batch_never_goes_into_a_tank_it_can_not_read() {
    // Before anything moves.
    for level in [33.0, 9.0] {
        let r = Rig::new();
        r.hw.lock().tank_pct = level;
        r.hw.set(EC, "unavailable");
        let no = seq(&r, "batch_refill", false).unwrap_err();
        assert!(no.contains("EC can't be read"), "{no}");
        assert_eq!(r.hw.count("on "), 0);
    }
    // After the fill, with the tank mixed.
    for level in [33.0, 9.0] {
        let r = Rig::new();
        r.hw.lock().tank_pct = level;
        r.hw.after(3, EC, "unavailable");
        let no = seq(&r, "batch_refill", false).unwrap_err();
        assert!(no.contains("EC can't be read"), "{no}");
        assert_eq!(r.hw.count("press"), 0);
        r.assert_safe("no EC");
    }
    // Only a float says when it is full: how much went in is not known.
    let r = Rig::new();
    r.edit(|x| x.hardware.tank_level_entity = None);
    let no = seq(&r, "batch_refill", false).unwrap_err();
    assert!(no.contains("level"), "{no}");
    assert_eq!(r.hw.count("on "), 0);
}

#[test]
fn a_tank_that_reads_litres_is_as_good_as_one_in_percent() {
    let litres = |pct: f64| {
        let r = Rig::new();
        r.hw.lock().tank_pct = pct;
        r.hw.set_unit(LEVEL, &format!("{}", pct * 2.0), "L");
        r
    };
    let r = litres(33.0);
    seq(&r, "recirculate", false).unwrap();
    seq(&r, "fill_tank", false).unwrap();
    let full = r.hw.lock().tank_pct;
    assert!((99.0..=110.0).contains(&full), "{full}");
    r.assert_safe("litres");
    // 14 L is 7 %.
    let r = litres(7.0);
    seq(&r, "recirculate", false).unwrap_err();
    assert_eq!(r.hw.count("on "), 0);
    // Litres of a tank of no known size, and a unit that is no level.
    let r = litres(33.0);
    r.edit(|x| x.env.tank_capacity_l = 0.0);
    seq(&r, "recirculate", false).unwrap_err();
    let r = Rig::new();
    r.hw.set_unit(LEVEL, "60", "cm");
    seq(&r, "recirculate", false).unwrap_err();
    assert_eq!(r.hw.count("on "), 0);
}

#[test]
fn what_the_room_next_door_switches_off_ends_a_batch_that_needs_it() {
    for how in ["leak", "stop all", "pump off by hand", "nothing"] {
        let r = Rig::new();
        r.hw.lock().tank_pct = 12.0;
        r.edit(|x| x.manifold.mix_min_watts = 0.0);
        let next = format!("{}-next", r.room);
        let mut room = a_room(&next);
        room.hardware.leak_sensor_entity = None;
        r.store.upsert_room(&room).unwrap();
        (r.store.set_control_mode(&next, ControlMode::Live, "test")).unwrap();
        let mut done = false;
        let batch = manifold::run_manifold_sequence(
            &r.store,
            &*r.hw,
            &*r.clock,
            &r.room,
            "batch_refill",
            None,
            None,
            false,
        );
        let answer = drive(batch, || {
            if done || r.hw.count("press") < 1 {
                return;
            }
            done = true;
            let (s, hw, c) = (&r.store, &*r.hw, &*r.clock);
            match how {
                "leak" => {
                    run(manifold::set_sump_leak_state(s, hw, c, &next, true)).unwrap();
                }
                "stop all" => {
                    run(actuator::stop_all_room(s, hw, c, &next)).unwrap();
                }
                "nothing" => {}
                _ => {
                    let pump = "pump_master";
                    run(manifold::toggle_solenoid(
                        s, hw, c, &next, pump, false, None,
                    ))
                    .unwrap();
                }
            }
        });
        assert!(done);
        let presses = r.hw.count("press");
        if how == "nothing" {
            answer.unwrap();
            assert_eq!(presses, 3);
            continue;
        }
        assert!(answer.is_err(), "{how}: it went on");
        assert_eq!(presses, 1, "{how}: dosed on without its pump");
        assert_eq!(r.hw.on_now(), Vec::<String>::new(), "{how}");
    }
}
