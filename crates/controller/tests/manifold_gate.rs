//! The manifold and the climate loop behind the controller and its room gate.
mod fake;

use crop_steering_controller::Controller;
use crop_steering_ha::HardwareBackend;
use crop_steering_ha::clock::Clock;
use crop_steering_store::models::ControlMode;
use fake::*;
use std::sync::Arc;
use std::time::Duration;

const GAS: &str = "switch.demo_co2_valve";

fn live() -> (Rig, Controller) {
    let r = Rig::new();
    r.store
        .set_control_mode(&r.room, ControlMode::Live, "test")
        .unwrap();
    let hw: Arc<Fake> = r.hw.clone();
    let clock: Arc<dyn Clock> = r.clock.clone();
    let ctl = Controller::with_clock(r.store.clone(), hw, clock);
    (r, ctl)
}

/// Wait for something, giving the runs a turn.
async fn until(what: &str, is: impl Fn() -> bool) {
    for _ in 0..200_000 {
        if is() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("never: {what}");
}

#[tokio::test]
async fn a_dose_and_a_batch_go_through_the_gate() {
    let (r, ctl) = live();
    ctl.run_dose(&r.room, "balance", 30.0, false).await.unwrap();
    r.assert_safe("dose");
    ctl.run_manifold_sequence(&r.room, "batch_refill", None, None, false)
        .await
        .unwrap();
    r.assert_safe("batch");
    assert_eq!(r.hw.count("press"), 4);
    assert!(r.store.list_opened().unwrap().is_empty());
}

#[tokio::test]
async fn stop_all_ends_a_mix_and_nothing_comes_back_on() {
    let (r, ctl) = live();
    r.edit(|x| x.manifold.recirc_premix_s = 1200);
    let (c, id) = (ctl.clone(), r.room.clone());
    let dose = tokio::spawn(async move { c.run_dose(&id, "balance", 30.0, false).await });
    until("the mix pump runs", || r.hw.is_on(PUMP)).await;
    let at = r.clock.now();
    ctl.stop_all(&r.room).await.unwrap();
    assert!(!r.hw.is_on(PUMP));
    assert!((r.clock.now() - at).num_seconds() <= 10);
    assert!(dose.await.unwrap().is_err());
    assert_eq!(r.hw.count("press"), 0);
    r.assert_safe("STOP ALL");
    let on = r.hw.count("on ");
    ctl.tick_all_rooms(1.0).await.unwrap();
    assert_eq!(r.hw.count("on "), on);
}

#[tokio::test]
async fn a_caller_that_goes_away_does_not_leave_a_fill_running() {
    let (r, ctl) = live();
    r.hw.lock().fill_pct_s = 0.5;
    let _ = tokio::time::timeout(
        Duration::from_millis(1),
        ctl.run_manifold_sequence(&r.room, "fill_tank", None, None, false),
    )
    .await;
    until("the fill ends", || r.records() == 0 && !r.hw.is_on(FILL)).await;
    r.assert_safe("dropped caller");
}

#[tokio::test]
async fn a_room_put_in_shadow_closes_what_it_opened_and_then_leaves_the_rest() {
    let (r, ctl) = live();
    r.edit(|x| x.manifold.recirc_premix_s = 1200);
    let (c, id) = (ctl.clone(), r.room.clone());
    let mix = tokio::spawn(async move { c.run_dose(&id, "balance", 30.0, false).await });
    until("the mix pump runs", || r.hw.is_on(PUMP)).await;
    ctl.set_control_mode(&r.room, ControlMode::Shadow, "")
        .await
        .unwrap();
    assert!(mix.await.unwrap().is_err());
    r.assert_safe("shadow");

    // The other controller waters now. Nothing here is told off or alerted for it.
    r.hw.set(RECIRC, "on");
    r.hw.set(PUMP, "on");
    let calls = r.hw.calls().len();
    for _ in 0..10 {
        r.advance(60);
        ctl.tick_all_rooms(1.0).await.unwrap();
    }
    assert_eq!(r.hw.calls().len(), calls);
    assert!(r.hw.is_on(PUMP));
    assert_eq!(r.records(), 0);
}

#[tokio::test]
async fn a_record_from_before_shadow_does_not_wait_for_the_other_controllers_pump() {
    let (r, ctl) = live();
    r.edit(|x| x.manifold.recirc_premix_s = 1200);
    // Crashed in the mix, and everything went off by hand before the restart into shadow.
    let backend = ctl.room_backend(&r.room);
    {
        let run = crop_steering_controller::manifold::run_sequenced_dose(
            &r.store, &*backend, &*r.clock, &r.room, "balance", 30.0, false,
        );
        tokio::pin!(run);
        for _ in 0..200 {
            let _ = tokio::time::timeout(Duration::ZERO, &mut run).await;
            if r.hw.is_on(PUMP) {
                break;
            }
        }
    }
    assert_eq!(r.records(), 1);
    r.store
        .set_control_mode(&r.room, ControlMode::Shadow, "test")
        .unwrap();
    for e in r.hw.on_now() {
        r.hw.set(&e, "off");
        backend.read_entity(&e).await.unwrap();
        r.store.clear_opened(&e).unwrap();
    }
    let hw: Arc<Fake> = r.hw.clone();
    let clock: Arc<dyn Clock> = r.clock.clone();
    let ctl = Controller::with_clock(r.store.clone(), hw, clock);
    r.hw.set(RECIRC, "on");
    r.hw.set(PUMP, "on");
    ctl.tick_all_rooms(1.0).await.unwrap();
    assert_eq!(r.records(), 0);
    assert!(r.hw.is_on(PUMP));
}

#[tokio::test]
async fn the_co2_limit_holds_through_the_controllers_own_passes() {
    let (r, ctl) = live();
    r.edit(|x| {
        let some = |s: &str| Some(s.to_string());
        x.hardware.air_temp_entity = some("sensor.demo_air");
        x.hardware.humidity_entity = some("sensor.demo_rh");
        x.hardware.co2_entity = some("sensor.demo_co2");
        x.hardware.co2_valve_entity = some(GAS);
        x.climate.enabled = true;
        x.climate.target_co2_ppm = 1000.0;
        x.climate.co2_max_run_min = 2.0;
        x.watering_enabled = false;
    });
    r.hw.set(GAS, "off");
    r.hw.set_unit("sensor.demo_air", "25", "°C");
    r.hw.set_unit("sensor.demo_rh", "60", "%");
    r.hw.set_unit("sensor.demo_co2", "700", "ppm");
    let mut on_for = 0;
    let mut longest = 0;
    for _ in 0..200 {
        ctl.tick_all_rooms(1.0).await.unwrap();
        r.advance(15);
        on_for = if r.hw.is_on(GAS) { on_for + 15 } else { 0 };
        longest = longest.max(on_for);
    }
    assert!((105..=135).contains(&longest), "{longest}");
    // Put in shadow with the gas on: it is still this controller's to shut.
    until_on(&r, &ctl).await;
    ctl.set_control_mode(&r.room, ControlMode::Shadow, "")
        .await
        .unwrap();
    r.advance(130);
    ctl.tick_all_rooms(1.0).await.unwrap();
    assert!(!r.hw.is_on(GAS));
}

async fn until_on(r: &Rig, ctl: &Controller) {
    for _ in 0..100 {
        if r.hw.is_on(GAS) {
            return;
        }
        r.advance(15);
        ctl.tick_all_rooms(1.0).await.unwrap();
    }
    panic!("CO2 never opened");
}

/// The room goes to shadow, or its process dies too, after every await of a run. Whatever it had on
/// is off soon after, chemicals first of all: no other controller knows that pump runs.
fn shadowed_anywhere(
    what: &str,
    setup: impl Fn(&Rig),
    go: impl AsyncFn(&Rig, &dyn HardwareBackend),
) {
    // Round every command, and now and then an await between them.
    let steps: Vec<usize> = {
        let (r, ctl) = live();
        setup(&r);
        let backend = ctl.room_backend(&r.room);
        let (mut at, mut calls, mut steps) = (0, 0, Vec::new());
        drive(go(&r, &*backend), || {
            at += 1;
            let n = r.hw.calls().len();
            if n != calls {
                steps.extend(at.max(3) - 2..=at + 2);
                calls = n;
            } else if at % 29 == 0 {
                steps.push(at);
            }
        });
        steps.push(at + 3);
        steps.sort_unstable();
        steps.dedup();
        steps
    };
    assert!(steps.len() > 5, "{what} took {} steps", steps.len());
    for killed in [false, true] {
        for polls in steps.iter().copied() {
            let (r, ctl) = live();
            setup(&r);
            let backend = ctl.room_backend(&r.room);
            let mut left = polls;
            let flip = || {
                run(ctl.set_control_mode(&r.room, ControlMode::Shadow, "")).unwrap();
            };
            if killed {
                let _ = poll_then_drop(polls, go(&r, &*backend));
                flip();
            } else {
                drive(go(&r, &*backend), || {
                    left = left.saturating_sub(1);
                    if left == 1 {
                        flip();
                    }
                });
            }
            for _ in 0..2 {
                r.advance(5);
                run(ctl.tick_all_rooms(1.0)).unwrap();
            }
            r.assert_safe(&format!(
                "{what}, shadow after {polls} polls, killed {killed}"
            ));
            assert!(r.store.list_opened().unwrap().is_empty(), "{what} {polls}");
        }
    }
}

#[test]
fn shadow_at_any_step_of_a_run_leaves_nothing_on() {
    use crop_steering_controller::manifold as m;
    let sequence = async |r: &Rig, hw: &dyn HardwareBackend, action: &str| {
        let _ = m::run_manifold_sequence(
            &r.store,
            hw,
            &*r.clock,
            &r.room,
            action,
            Some(1),
            Some(5),
            false,
        )
        .await;
    };
    // The last pump of each never stops by itself.
    let hangs = |r: &Rig, id: &str| r.hw.lock().dosers.get_mut(id).unwrap().runs = 500.0;
    shadowed_anywhere(
        "dose",
        |r| hangs(r, "balance"),
        async |r, hw| {
            let _ = m::run_sequenced_dose(&r.store, hw, &*r.clock, &r.room, "balance", 30.0, false)
                .await;
        },
    );
    shadowed_anywhere(
        "batch",
        |r| hangs(r, "bloom"),
        async |r, hw| {
            sequence(r, hw, "batch_refill").await;
        },
    );
    shadowed_anywhere(
        "fill",
        |_| {},
        async |r, hw| sequence(r, hw, "fill_tank").await,
    );
    shadowed_anywhere(
        "flush",
        |_| {},
        async |r, hw| sequence(r, hw, "flush_mainline").await,
    );
    shadowed_anywhere(
        "prime",
        |_| {},
        async |r, hw| {
            let _ =
                m::set_pump_prime(&r.store, hw, &*r.clock, &r.room, Some("balance"), true).await;
        },
    );
}

#[tokio::test]
async fn a_button_no_dosing_pump_starts_with_is_not_pressed() {
    let (r, ctl) = live();
    let hw = ctl.room_backend(&r.room);
    let why = hw
        .press_button("button.demo_other")
        .await
        .unwrap_err()
        .to_string();
    assert!(why.contains("no dosing pump"), "{why}");
    r.pump("core", |p| p.power_entity = None);
    let why = hw
        .press_button(&start_of("core"))
        .await
        .unwrap_err()
        .to_string();
    assert!(why.contains("power switch"), "{why}");
    assert_eq!(r.hw.count("press"), 0);
    hw.press_button(&start_of("bloom")).await.unwrap();
    assert_eq!(
        r.store.list_opened().unwrap()[0].entity_id,
        power_of("bloom")
    );
}

#[tokio::test]
async fn a_caller_that_goes_away_does_not_leave_a_primed_pump_on() {
    let (r, ctl) = live();
    {
        let prime = ctl.set_pump_prime(&r.room, Some("balance"), true);
        tokio::pin!(prime);
        for _ in 0..200 {
            let _ = tokio::time::timeout(Duration::ZERO, &mut prime).await;
            if r.hw.is_on(&power_of("balance")) {
                break;
            }
        }
        assert!(r.hw.is_on(&power_of("balance")));
    }
    until("the prime ends", || r.records() == 0).await;
    r.assert_safe("dropped caller");

    // The same for a hand-opened valve: its request is seen through to its own time limit.
    let _ = tokio::time::timeout(
        Duration::ZERO,
        ctl.toggle_solenoid(&r.room, "recirc", true, None),
    )
    .await;
    until("the valve is open and recorded", || r.hw.is_on(RECIRC)).await;
    ctl.toggle_solenoid(&r.room, "recirc", false, None)
        .await
        .unwrap();
    r.assert_safe("valve");
}

/// Every run keeps the dead-man helper full while anything is on. It never runs out while the run
/// goes on, and it runs out within minutes of the controller's death.
#[test]
fn a_run_keeps_the_watchdog_waiting_and_its_death_does_not() {
    use crop_steering_controller::manifold as m;
    let rig = || {
        let (r, ctl) = live();
        r.edit(|x| {
            x.hardware.watchdog_helper_entity = Some(HELPER.into());
            (x.manifold.recirc_premix_s, x.manifold.recirc_postmix_s) = (400, 300);
        });
        r.hw.lock().fill_pct_s = 0.6;
        r.hw.set(HELPER, "");
        (r, ctl)
    };
    let go = async |r: &Rig, hw: &dyn HardwareBackend, what: &str| match what {
        "dose" => m::run_sequenced_dose(&r.store, hw, &*r.clock, &r.room, "balance", 30.0, false)
            .await
            .map(|_| ()),
        "prime" => m::set_pump_prime(&r.store, hw, &*r.clock, &r.room, Some("core"), true).await,
        _ => m::run_manifold_sequence(
            &r.store,
            hw,
            &*r.clock,
            &r.room,
            what,
            Some(1),
            Some(150),
            false,
        )
        .await
        .map(|_| ()),
    };
    for what in [
        "dose",
        "batch_refill",
        "fill_tank",
        "recirculate",
        "flush_mainline",
        "prime",
    ] {
        let (r, ctl) = rig();
        let hw = ctl.room_backend(&r.room);
        let mut polls = 0;
        drive(go(&r, &*hw, what), || polls += 1).unwrap();
        r.assert_safe(what);
        assert!(
            r.hw.lock().dog_fired.is_empty(),
            "{what}: closed while it ran"
        );
        assert_eq!(r.hw.state(HELPER), "", "{what}");
        for n in 1..8 {
            let (r, ctl) = rig();
            let hw = ctl.room_backend(&r.room);
            poll_then_drop(polls * n / 8, go(&r, &*hw, what));
            if r.hw.on_now().is_empty() {
                continue;
            }
            r.advance(140);
            assert_eq!(r.hw.lock().dog_fired.len(), 1, "{what}, dead at {n}/8");
            run(ctl.tick_all_rooms(1.0)).unwrap();
            r.assert_safe(what);
            assert_eq!(r.hw.state(HELPER), "", "{what}");
        }
    }
}

#[test]
fn switches_put_on_by_hand_share_the_watchdog() {
    let (r, ctl) = live();
    r.edit(|x| x.hardware.watchdog_helper_entity = Some(HELPER.into()));
    r.hw.set(HELPER, "");
    let hand = |what: &str, on: bool| {
        run(crop_steering_controller::manifold::toggle_solenoid(
            &r.store,
            &*ctl.room_backend(&r.room),
            &*r.clock,
            &r.room,
            what,
            on,
            None,
        ))
        .unwrap();
    };
    let limit = i64::from(r.get().manifold.manifold_max_run_min) * 60;
    hand("recirc", true);
    r.advance(30);
    hand("pump_power", true);
    hand("pump_master", true);
    hand("pump_master", false);
    assert_ne!(r.hw.state(HELPER), "", "the valve is still open");
    let secs = || {
        serde_json::from_str::<serde_json::Value>(&r.hw.state(HELPER)).unwrap()["duration_s"]
            .as_i64()
    };
    assert!(secs().unwrap() >= limit);
    for _ in 0..limit / 60 + 3 {
        r.advance(60);
        run(ctl.tick_all_rooms(1.0)).unwrap();
    }
    r.assert_safe("by hand");
    assert_eq!(r.hw.state(HELPER), "");
    assert!(r.hw.lock().dog_fired.is_empty());
}

/// What a run changed it may put back after STOP ALL, though nothing else may be set then.
#[tokio::test]
async fn a_dose_cut_by_stop_all_puts_the_pumps_volume_back_and_sets_nothing_else() {
    let (r, ctl) = live();
    let old = ctl.room_backend(&r.room);
    let (c, id) = (ctl.clone(), r.room.clone());
    let dose = tokio::spawn(async move { c.run_dose(&id, "balance", 30.0, false).await });
    until("it doses", || r.hw.is_on(&dosing_of("balance"))).await;
    assert_eq!(r.hw.state(&volume_of("balance")), "30");
    ctl.stop_all(&r.room).await.unwrap();
    assert!(dose.await.unwrap().is_err());
    // The mix pump is the first to go off, and the dosing pump follows in the same second.
    r.hw.lock().bad.clear();
    r.assert_safe("STOP ALL");
    assert_eq!(r.hw.state(&volume_of("balance")), "25");
    assert!(old.set_number(&volume_of("balance"), 99.0).await.is_err());
    assert!(old.press_button(&start_of("balance")).await.is_err());
    assert_eq!(r.hw.state(&volume_of("balance")), "25");
    assert_eq!(r.hw.count("press"), 1);
}
