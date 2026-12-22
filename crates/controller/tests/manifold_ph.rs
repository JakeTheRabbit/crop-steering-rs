//! pH auto-correct: after a batch and as a standing watch.
mod fake;

use crop_steering_controller::manifold;
use crop_steering_ha::clock::Clock;
use fake::*;

fn watched() -> Rig {
    let r = Rig::new();
    r.edit(|x| {
        x.manifold.ph_watch_enabled = true;
        x.manifold.max_ph_attempts = 3;
        x.manifold.ph_mix_min = 5.0;
        x.manifold.ph_daily_max = 3;
    });
    r.pump("balance", |p| p.recipe_role = Some("ph_up".into()));
    r.pump("core", |p| p.recipe_role = Some("ph_down".into()));
    r.hw.set(PH, "5.6");
    moves(&r, "balance", 0.3);
    r
}

fn moves(r: &Rig, pump: &'static str, by: f64) {
    r.hw.lock().dosers.get_mut(pump).unwrap().ph_move = Some(by);
}

fn tick(r: &Rig) {
    run(manifold::service_ph(&r.store, &*r.hw, &*r.clock, &r.room)).unwrap();
}

/// A pass a minute.
fn minutes(r: &Rig, n: u32) {
    for _ in 0..n {
        r.advance(60);
        service(r);
        let _ = run(manifold::service_ph(&r.store, &*r.hw, &*r.clock, &r.room));
    }
}

#[test]
fn the_watch_doses_only_after_five_steady_minutes_and_mixes_before_it_reads() {
    let r = watched();
    minutes(&r, 5);
    assert_eq!(r.hw.count("press"), 0);
    minutes(&r, 2);
    assert_eq!(r.hw.count("press button.demo_balance_start"), 1);
    assert_eq!(r.hw.state(PH), "5.90");
    r.assert_safe("corrected");
    // The pump mixed for 5 min after the dose before anything was judged.
    let calls = r.hw.lock().calls.clone();
    let press = calls.iter().find(|c| c.1.starts_with("press")).unwrap().0;
    let off = calls
        .iter()
        .rfind(|c| c.1 == format!("off {PUMP}"))
        .unwrap()
        .0;
    assert!((off - press).num_seconds() >= 300);
    minutes(&r, 60);
    assert_eq!(
        r.hw.count("press"),
        1,
        "a tank inside its band is left alone"
    );
}

#[test]
fn a_reading_that_is_missing_jumps_or_is_absurd_never_doses() {
    for (what, readings) in [
        ("missing", ["unavailable"; 3]),
        ("absurd", ["1.2", "0.0", "13.9"]),
        ("jumps", ["5.6", "7.2", "4.0"]),
        ("comes and goes", ["5.6", "unavailable", "5.6"]),
    ] {
        let r = watched();
        for i in 0..40 {
            r.hw.set(PH, readings[i % 3]);
            minutes(&r, 1);
        }
        assert_eq!(r.hw.count("press"), 0, "{what}");
    }
    // A frozen probe is not a steady one.
    let r = watched();
    r.hw.frozen(PH, t0());
    minutes(&r, 16);
    let early = r.hw.count("press");
    let r = watched();
    r.hw.frozen(PH, t0() - chrono::Duration::hours(1));
    minutes(&r, 30);
    assert_eq!(r.hw.count("press"), 0);
    assert!(early <= 1);
}

#[test]
fn a_dose_that_does_nothing_overshoots_or_can_not_be_read_locks() {
    for (what, step, words) in [
        ("nothing", 0.0, "did not move the pH"),
        ("overshoot", 1.2, "past the other side"),
    ] {
        let r = watched();
        moves(&r, "balance", step);
        minutes(&r, 120);
        assert_eq!(r.hw.count("press"), 1, "{what}");
        assert!(ledger(&r).ph.latch.unwrap().contains(words), "{what}");
        assert!(r.codes().contains(&"CS-809".to_string()));
        r.assert_safe(what);
        // Off and on again by a person unlocks it.
        r.hw.set(PH, "5.6");
        moves(&r, "balance", 0.3);
        r.edit(|x| x.manifold.ph_watch_enabled = false);
        minutes(&r, 2);
        r.edit(|x| x.manifold.ph_watch_enabled = true);
        minutes(&r, 8);
        assert_eq!(r.hw.count("press"), 2, "{what}");
    }
    // The probe drops out while the dose mixes.
    let r = watched();
    minutes(&r, 5);
    r.advance(60);
    let mut cut = false;
    let _ = drive(
        manifold::service_ph(&r.store, &*r.hw, &*r.clock, &r.room),
        || {
            if !cut && r.hw.count("press") == 1 {
                cut = true;
                r.hw.after(20, PH, "unavailable");
            }
        },
    );
    assert!(cut);
    assert!(ledger(&r).ph.latch.unwrap().contains("could not be read"));
    assert_eq!(r.hw.count("press"), 1);
}

#[test]
fn tries_and_the_day_are_limited_even_through_a_crash() {
    let r = watched();
    moves(&r, "balance", 0.06);
    minutes(&r, 600);
    assert_eq!(r.hw.count("press"), 3, "three tries, then locked");

    // A crash in the middle of each dose still counts it.
    let r = watched();
    for _ in 0..8 {
        minutes(&r, 5);
        r.advance(60);
        let pressed = r.hw.count("press");
        let _runtime = in_runtime();
        let mut fut = Box::pin(manifold::service_ph(&r.store, &*r.hw, &*r.clock, &r.room));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        while fut.as_mut().poll(&mut cx).is_pending() && r.hw.count("press") == pressed {}
        drop(fut);
        service(&r);
        r.assert_safe("crashed mid-correction");
    }
    assert!(r.hw.count("press") <= 3, "{}", r.hw.count("press"));
}

#[test]
fn the_watch_waits_while_the_plumbing_is_in_use() {
    type Setup = fn(&Rig);
    let cases: [(&str, Setup); 7] = [
        ("off", |r| r.edit(|x| x.manifold.ph_watch_enabled = false)),
        ("kill switch", |r| r.edit(|x| x.watering_enabled = false)),
        ("fault", |r| {
            r.edit(|x| x.hardware_fault_latch = Some("stuck".into()))
        }),
        ("outside hold", |r| r.hw.set(HOLD, "on")),
        ("pump in use", |r| r.hw.set(PUMP, "on")),
        ("pump blind", |r| r.hw.set(PUMP, "unavailable")),
        ("shadow", |r| r.hw.lock().shadow = true),
    ];
    for (what, setup) in cases {
        let r = watched();
        setup(&r);
        for _ in 0..20 {
            r.advance(60);
            tick(&r);
        }
        assert_eq!(r.hw.count("press"), 0, "{what}");
        assert_eq!(r.codes(), Vec::<String>::new(), "{what}");
    }
}

#[test]
fn switched_off_in_the_middle_it_stops() {
    let r = watched();
    minutes(&r, 5);
    r.advance(60);
    let mut off = false;
    let _ = drive(
        manifold::service_ph(&r.store, &*r.hw, &*r.clock, &r.room),
        || {
            if !off && r.hw.is_on(PUMP) {
                off = true;
                r.edit(|x| x.manifold.ph_watch_enabled = false);
            }
        },
    );
    assert!(off);
    assert_eq!(r.hw.count("press"), 0);
    r.assert_safe("switched off");
}

#[test]
fn a_correction_dropped_at_any_await_is_closed() {
    let n = sweep(
        "pH correction",
        |r| {
            r.edit(|x| {
                x.manifold.ph_watch_enabled = true;
                x.manifold.ph_mix_min = 2.0;
            });
            r.pump("balance", |p| p.recipe_role = Some("ph_up".into()));
            r.hw.set(PH, "5.6");
            moves(r, "balance", 0.3);
            for _ in 0..5 {
                r.advance(60);
                tick(r);
            }
            r.advance(60);
        },
        async |r: &Rig| {
            manifold::service_ph(&r.store, &*r.hw, &*r.clock, &r.room)
                .await
                .unwrap();
        },
    );
    println!("pH correction: {n} await points");
    assert!(n > 100, "{n}");
}

/// A batch whose tank ends off its pH band.
fn batch_with(ph: &str, ec: &str) -> Rig {
    batch_moved(ph, ec, 0.3)
}

fn batch_moved(ph: &str, ec: &str, by: f64) -> Rig {
    let r = Rig::new();
    r.edit(|x| x.manifold.auto_ph_correct_enabled = true);
    r.pump("core", |p| {
        p.recipe_role = Some("ph_up".into());
        p.batch_ml = 0.0;
    });
    moves(&r, "core", by);
    r.hw.set(PH, ph);
    let mut done = false;
    drive(
        manifold::run_manifold_sequence(
            &r.store,
            &*r.hw,
            &*r.clock,
            &r.room,
            "batch_refill",
            None,
            None,
            false,
        ),
        || {
            if !done && r.hw.count("press") == 2 {
                done = true;
                r.hw.set_unit(EC, ec, "mS/cm");
            }
        },
    )
    .unwrap();
    r
}

#[test]
fn a_batch_corrects_its_ph_only_on_real_readings() {
    let r = batch_with("5.6", "2.8");
    assert_eq!(
        r.hw.count("press button.demo_core_start"),
        1,
        "{:?}",
        r.get().manifold_state.sequence_log[0]
    );
    r.assert_safe("corrected batch");
    for (ph, ec, words) in [
        ("5.4", "0.2", "a stock tank may be empty"),
        ("5.4", "unavailable", "EC can't be read"),
        ("unavailable", "2.8", "pH can't be read"),
        ("6.0", "2.8", "inside its band"),
    ] {
        let r = batch_with(ph, ec);
        assert_eq!(r.hw.count("press button.demo_core_start"), 0, "{words}");
        let log = &r.get().manifold_state.sequence_log[0];
        assert!(
            log.steps.iter().any(|s| s.contains(words)),
            "{words}: {:?}",
            log.steps
        );
    }
}

#[test]
fn a_batch_that_could_not_correct_its_ph_stays_locked() {
    let r = batch_moved("5.6", "2.8", 0.0);
    r.edit(|x| x.manifold.ph_watch_enabled = true);
    let gave = r.hw.count("press button.demo_core_start");
    assert_eq!(gave, 1, "one dose that did nothing");
    assert!(ledger(&r).ph.latch.is_some());
    minutes(&r, 60);
    assert_eq!(r.hw.count("press button.demo_core_start"), gave);
    assert!(ledger(&r).ph.latch.is_some());
    // The next fill unlocks it.
    r.edit(|x| x.manifold_state.tank_last_filled = Some(r.clock.now()));
    minutes(&r, 8);
    assert_eq!(r.hw.count("press button.demo_core_start"), gave + 1);
}

#[test]
fn only_water_that_went_in_unlocks_the_ph() {
    for (what, skip, level) in [
        ("full tank dose", true, 100.0),
        ("a refill of a full tank", false, 100.0),
        ("a refill", false, 12.0),
    ] {
        let r = batch_moved("5.6", "2.8", 0.0);
        let filled = r.get().manifold_state.tank_last_filled;
        assert!(ledger(&r).ph.latch.is_some() && filled.is_some());
        r.advance(3600);
        r.hw.set_unit(EC, "0.4", "mS/cm");
        r.hw.set(PH, "6.0");
        r.hw.lock().tank_pct = level;
        seq(&r, "batch_refill", skip).unwrap();
        let watered = level < 100.0;
        let now = r.get().manifold_state.tank_last_filled;
        assert_eq!(now != filled, watered, "{what}");
        r.edit(|x| x.manifold.ph_watch_enabled = true);
        r.hw.set(PH, "5.6");
        let before = r.hw.count("press button.demo_core_start");
        minutes(&r, 8);
        let gave = r.hw.count("press button.demo_core_start") - before;
        assert_eq!(gave > 0, watered, "{what}");
    }
}

#[test]
fn a_ph_that_went_to_the_other_side_meanwhile_gets_no_dose() {
    let r = watched();
    r.hw.set(PH, "6.8");
    let mut turned = false;
    for _ in 0..8 {
        r.advance(60);
        service(&r);
        let _ = drive(
            manifold::service_ph(&r.store, &*r.hw, &*r.clock, &r.room),
            || {
                if !turned && r.hw.is_on(PUMP) {
                    turned = true;
                    r.hw.set(PH, "5.2");
                }
            },
        );
        if turned {
            break;
        }
    }
    assert!(turned);
    assert_eq!(r.hw.count("press"), 0);
    assert!(ledger(&r).ph.latch.is_none(), "nothing failed");
    r.assert_safe("turned");
    // The side it is on now is corrected once it has been steady there.
    minutes(&r, 8);
    assert_eq!(r.hw.count("press button.demo_core_start"), 0);
    assert!(r.hw.count("press button.demo_balance_start") > 0);
}

#[test]
fn a_probe_lost_before_the_dose_means_no_dose() {
    for (what, reads) in [("lost", "unavailable"), ("absurd", "0.4")] {
        let r = watched();
        minutes(&r, 5);
        r.advance(60);
        let mut lost = false;
        let _ = drive(
            manifold::service_ph(&r.store, &*r.hw, &*r.clock, &r.room),
            || {
                if !lost && r.hw.is_on(PUMP) {
                    lost = true;
                    r.hw.set(PH, reads);
                }
            },
        );
        assert!(lost, "{what}");
        assert_eq!(r.hw.count("press"), 0, "{what}");
        assert!(ledger(&r).ph.latch.is_none(), "{what}: nothing was given");
        r.assert_safe(what);
        r.hw.set(PH, "5.6");
        minutes(&r, 8);
        assert_eq!(r.hw.count("press"), 1, "{what}: it reads again");
    }
}

#[test]
fn a_helper_that_is_on_or_off_shows_a_dose_too() {
    let r = Rig::new();
    let helper = "input_boolean.demo_dosing";
    r.pump("balance", |p| p.setup.dosing_entity = Some(helper.into()));
    r.hw.set(helper, "off");
    let mut told = false;
    drive(
        manifold::run_sequenced_dose(&r.store, &*r.hw, &*r.clock, &r.room, "balance", 30.0, false),
        || {
            if !told && r.hw.count("press") == 1 {
                told = true;
                r.hw.set(helper, "on");
                r.hw.after(3, helper, "off");
            }
        },
    )
    .unwrap();
    assert_eq!(ledger(&r).doses[0].given_ml, Some(30.0));
    r.hw.set(helper, "on");
    dose(&r, "balance", 30.0).unwrap_err();
}

#[test]
fn a_status_text_shows_a_dose_too() {
    let r = Rig::new();
    r.pump("balance", |p| {
        p.setup.dosing_entity = Some("sensor.demo_status".into())
    });
    r.hw.set("sensor.demo_status", "Idle");
    let mut told = false;
    drive(
        manifold::run_sequenced_dose(&r.store, &*r.hw, &*r.clock, &r.room, "balance", 30.0, false),
        || {
            if !told && r.hw.count("press") == 1 {
                told = true;
                r.hw.set("sensor.demo_status", "Dosing 30 mL");
                r.hw.after(3, "sensor.demo_status", "Idle");
            }
        },
    )
    .unwrap();
    assert_eq!(ledger(&r).doses[0].given_ml, Some(30.0));
    assert!((r.clock.now() - t0()).num_seconds() < 60);
}
