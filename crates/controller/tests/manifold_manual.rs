//! Valves and pumps switched by hand, and priming.
mod fake;

use crop_steering_controller::manifold;
use crop_steering_ha::clock::Clock;
use crop_steering_store::models::ActiveShotRecord;
use fake::*;

fn toggle(r: &Rig, solenoid: &str, on: bool) -> Result<(), String> {
    run(manifold::toggle_solenoid(
        &r.store,
        &*r.hw,
        &*r.clock,
        &r.room,
        solenoid,
        on,
        Some(1),
    ))
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn prime(r: &Rig, pump: Option<&str>, on: bool) -> Result<(), String> {
    run(manifold::set_pump_prime(
        &r.store, &*r.hw, &*r.clock, &r.room, pump, on,
    ))
    .map_err(|e| e.to_string())
}

#[test]
fn a_switch_put_on_by_hand_holds_watering_and_goes_off_by_itself() {
    for (solenoid, entity, limit) in [
        ("waste", WASTE, 300),
        ("zone_flush", TABLE_FLUSH, 180),
        ("recirc", RECIRC, 900),
    ] {
        let r = Rig::new();
        r.edit(|x| x.manifold.manifold_max_run_min = 15);
        toggle(&r, solenoid, true).unwrap();
        assert!(r.hw.is_on(entity) && r.get().dosing_hold, "{solenoid}");
        let mut on_for = 0;
        while r.hw.is_on(entity) {
            assert!(
                on_for < limit + 10,
                "{solenoid} is still on after {on_for} s"
            );
            r.advance(5);
            on_for += 5;
            service(&r);
        }
        assert!(on_for >= limit - 5, "{solenoid} went off after {on_for} s");
        r.assert_safe(solenoid);
        assert_eq!(r.codes(), Vec::<String>::new());
    }
}

#[test]
fn the_pump_by_hand_needs_an_open_way_and_never_outlives_it() {
    let r = Rig::new();
    // The room's flags say a way is open. The valves say it is not.
    r.edit(|x| x.manifold_state.recirc_valve_on = true);
    for s in ["pump_power", "pump_master"] {
        let e = toggle(&r, s, true).unwrap_err();
        assert!(e.contains("dead-head"), "{e}");
    }
    r.hw.set(FLUSH, "on");
    assert!(
        toggle(&r, "pump_master", true)
            .unwrap_err()
            .contains("dead-head"),
        "the flush is behind a shut main line"
    );
    r.hw.set(FLUSH, "off");

    toggle(&r, "recirc", true).unwrap();
    toggle(&r, "pump_power", true).unwrap();
    toggle(&r, "pump_master", true).unwrap();
    assert!(r.hw.is_on(PUMP));
    // Closing the last way out switches the pump off first.
    toggle(&r, "recirc", false).unwrap();
    r.assert_safe("last way closed");
    service(&r);
    r.assert_safe("last way closed, next pass");

    // A valve that shuts by itself takes the pump with it on the next pass.
    toggle(&r, "recirc", true).unwrap();
    toggle(&r, "pump_power", true).unwrap();
    toggle(&r, "pump_master", true).unwrap();
    r.hw.set(RECIRC, "off");
    r.hw.lock().bad.clear();
    service(&r);
    assert!(!r.hw.is_on(PUMP) && !r.hw.is_on(POWER));

    // So does an empty tank.
    let r = Rig::new();
    r.hw.lock().tank_pct = 5.0;
    toggle(&r, "recirc", true).unwrap();
    assert!(
        toggle(&r, "pump_master", true)
            .unwrap_err()
            .contains("run dry")
    );
    r.hw.lock().tank_pct = 40.0;
    toggle(&r, "pump_master", true).unwrap();
    r.hw.lock().tank_pct = 5.0;
    service(&r);
    assert!(!r.hw.is_on(PUMP));
}

#[test]
fn two_valves_that_must_not_meet_never_do() {
    // (what is open, or can't be read, what is asked for)
    for (open, asked) in [
        (FILL, "waste"),
        (MAIN, "waste"),
        (VALVE, "waste"),
        (WASTE, "main_line"),
        (RECIRC, "main_line"),
        (MAIN, "recirc"),
        (WASTE, "zone_valve"),
        (WASTE, "flush"),
        (WASTE, "zone_flush"),
    ] {
        for state in ["on", "unavailable", "unknown"] {
            let r = Rig::new();
            r.hw.set(open, state);
            let e = toggle(&r, asked, true).unwrap_err();
            assert!(
                e.contains("does not read off"),
                "{open} {state} {asked}: {e}"
            );
            assert_eq!(r.hw.calls(), Vec::<String>::new(), "{open} {state} {asked}");
            assert!(!r.get().dosing_hold);
        }
    }
}

#[test]
fn nothing_goes_on_by_hand_that_can_not_be_watched_or_allowed() {
    let r = Rig::new();
    assert!(
        toggle(&r, "fill", true)
            .unwrap_err()
            .contains("use Fill Tank")
    );
    type Setup = fn(&Rig);
    let cases: [(&str, Setup); 7] = [
        ("fault", |r| {
            r.edit(|x| x.hardware_fault_latch = Some("stuck".into()))
        }),
        ("leak", |r| {
            r.edit(|x| x.manifold_state.leak_detected = true)
        }),
        ("wet sump", |r| r.hw.set(LEAK, "on")),
        ("blind sump", |r| r.hw.set(LEAK, "unavailable")),
        ("outside hold", |r| r.hw.set(HOLD, "on")),
        ("not mapped", |r| {
            r.edit(|x| x.hardware.waste_valve_entity = None)
        }),
        ("shadow", |r| r.hw.lock().shadow = true),
    ];
    for (what, setup) in cases {
        let r = Rig::new();
        setup(&r);
        toggle(&r, "waste", true).expect_err(what);
        assert_eq!(r.hw.calls(), Vec::<String>::new(), "{what}");
        assert_eq!(r.records(), 0, "{what}");
    }
    let r = Rig::new();
    let shot: ActiveShotRecord = serde_json::from_value(serde_json::json!({
        "id": "s", "room_id": r.room, "zone_id": 1, "started_at": t0(), "expected_end_at": t0(),
        "duration_s": 60, "valve_entity": VALVE,
        "main_line_entity": MAIN, "pump_entity": PUMP
    }))
    .unwrap();
    r.store.record_active_shot(&shot).unwrap();
    assert!(
        toggle(&r, "waste", true)
            .unwrap_err()
            .contains("a shot is in flight")
    );
}

#[test]
fn a_switch_that_does_not_read_on_is_switched_off_again() {
    for fault in [Fault::Stuck, Fault::Errors, Fault::Late(60)] {
        let r = Rig::new();
        r.hw.fault(WASTE, fault);
        toggle(&r, "waste", true).unwrap_err();
        assert!(r.hw.count(&format!("off {WASTE}")) >= 1, "{fault:?}");
        r.hw.mend();
        r.advance(120);
        service(&r);
        r.assert_safe(&format!("{fault:?}"));
    }
}

#[test]
fn an_off_that_is_not_proven_is_told_and_sent_again() {
    let r = Rig::new();
    toggle(&r, "waste", true).unwrap();
    r.hw.fault(WASTE, Fault::WontClose);
    let e = toggle(&r, "waste", false).unwrap_err();
    assert!(e.contains("does not read off"), "{e}");
    assert_eq!(r.codes(), ["CS-806"]);
    assert!(r.get().dosing_hold);
    let sent = r.hw.count(&format!("off {WASTE}"));
    service(&r);
    assert!(r.hw.count(&format!("off {WASTE}")) > sent);
    assert!(r.get().dosing_hold);
    r.hw.mend();
    service(&r);
    r.assert_safe("mended");
}

#[test]
fn off_is_never_refused_and_stops_the_run_it_belongs_to() {
    let r = Rig::new();
    r.edit(|x| x.hardware_fault_latch = Some("stuck".into()));
    r.hw.set(PUMP, "on");
    toggle(&r, "pump_master", false).unwrap();
    assert!(!r.hw.is_on(PUMP));

    let r = Rig::new();
    r.edit(|x| x.manifold.recirc_premix_s = 600);
    let mut asked = false;
    let end = drive(
        manifold::run_sequenced_dose(&r.store, &*r.hw, &*r.clock, &r.room, "balance", 30.0, false),
        || {
            if !asked && (r.clock.now() - t0()).num_seconds() > 60 {
                asked = true;
                toggle(&r, "recirc", false).unwrap();
            }
        },
    );
    assert!(end.is_err());
    assert_eq!(r.hw.count("press"), 0);
    r.assert_safe("a run whose valve was closed by hand");
}

#[test]
fn a_restart_or_the_kill_switch_closes_what_was_on_by_hand() {
    let r = Rig::new();
    toggle(&r, "waste", true).unwrap();
    let mut rec = r.store.list_active_sequences().unwrap().remove(0);
    rec.boot_id = "the process before".into();
    r.store.record_active_sequence(&rec).unwrap();
    service(&r);
    r.assert_safe("restart");

    let r = Rig::new();
    toggle(&r, "waste", true).unwrap();
    service(&r);
    assert!(r.hw.is_on(WASTE), "inside its time it stays on");
    r.edit(|x| x.watering_enabled = false);
    service(&r);
    r.assert_safe("kill switch");
}

#[test]
fn a_toggle_dropped_at_any_await_is_closed() {
    let mut polls = 0;
    loop {
        polls += 1;
        let r = Rig::new();
        let go =
            manifold::toggle_solenoid(&r.store, &*r.hw, &*r.clock, &r.room, "waste", true, None);
        let ended = poll_then_drop(polls, go).is_some();
        // What was not proven on yet is closed within half a minute, the rest at its own time.
        r.advance(if ended { 301 } else { 31 });
        service(&r);
        r.assert_safe(&format!("dropped after {polls} polls"));
        if ended {
            break;
        }
    }
    assert!(polls > 8, "{polls}");
    let mut polls = 0;
    loop {
        polls += 1;
        let r = Rig::new();
        toggle(&r, "waste", true).unwrap();
        let go =
            manifold::toggle_solenoid(&r.store, &*r.hw, &*r.clock, &r.room, "waste", false, None);
        let ended = poll_then_drop(polls, go).is_some();
        service(&r);
        r.assert_safe(&format!("off, dropped after {polls} polls"));
        if ended {
            break;
        }
    }
    assert!(polls > 3, "{polls}");
}

#[test]
fn a_prime_is_one_pump_for_at_most_thirty_seconds() {
    let r = Rig::new();
    let e = prime(&r, None, true).unwrap_err();
    assert!(e.contains("one pump"), "{e}");
    let mut most = 0;
    let mut on_at = None;
    drive(
        manifold::set_pump_prime(&r.store, &*r.hw, &*r.clock, &r.room, Some("core"), true),
        || {
            if r.hw.is_on(&power_of("core")) {
                let at = *on_at.get_or_insert(r.clock.now());
                most = most.max((r.clock.now() - at).num_seconds());
            }
        },
    )
    .unwrap();
    assert!((25..=31).contains(&most), "{most}");
    r.assert_safe("prime");
    assert_eq!(r.hw.count("on switch.demo_balance_power"), 0);

    // Stopped by hand.
    let r = Rig::new();
    let mut asked = None;
    drive(
        manifold::set_pump_prime(&r.store, &*r.hw, &*r.clock, &r.room, Some("core"), true),
        || {
            if asked.is_none() && (r.clock.now() - t0()).num_seconds() >= 5 {
                asked = Some(r.clock.now());
                prime(&r, Some("core"), false).unwrap();
                assert!(!r.hw.is_on(&power_of("core")));
            }
        },
    )
    .unwrap();
    assert!((r.clock.now() - asked.unwrap()).num_seconds() <= 3);
    r.assert_safe("prime stopped");
}

#[test]
fn a_prime_never_joins_another_chemical_or_a_run() {
    type Setup = fn(&Rig);
    let cases: [(&str, Setup); 5] = [
        ("another pump runs", |r| {
            r.hw.set(&power_of("balance"), "on")
        }),
        ("another pump doses", |r| {
            r.hw.set(&dosing_of("balance"), "on")
        }),
        ("its own state is blind", |r| {
            r.hw.set(&power_of("core"), "unavailable")
        }),
        ("the kill switch is off", |r| {
            r.edit(|x| x.watering_enabled = false)
        }),
        ("a hold", |r| r.edit(|x| x.dosing_hold = true)),
    ];
    for (what, setup) in cases {
        let r = Rig::new();
        setup(&r);
        prime(&r, Some("core"), true).expect_err(what);
        assert_eq!(r.hw.count("on "), 0, "{what}");
    }
}

#[test]
fn a_prime_pump_that_does_not_stop_is_told() {
    let r = Rig::new();
    r.hw.fault(&power_of("core"), Fault::WontClose);
    prime(&r, Some("core"), true).unwrap_err();
    assert!(r.codes().contains(&"CS-801".to_string()), "{:?}", r.codes());
    assert!(r.get().dosing_hold);
    r.hw.mend();
    service(&r);
    r.assert_safe("mended");
}
