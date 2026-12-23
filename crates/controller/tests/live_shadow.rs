//! Who may move a room's hardware, what a room in shadow writes down, and the watches beside the loop.
mod harness;

use chrono::Duration;
use crop_steering_controller::ai;
use crop_steering_store::models::ControlMode;
use harness::*;

/// Every fault there is, over a whole day, and not one command.
#[tokio::test]
async fn a_day_in_shadow_with_everything_going_wrong_writes_nothing() {
    let mut sim = Sim::shadow(3);
    {
        let mut s = sim.s();
        // Another controller waters zone 1 meanwhile, and its hardware misbehaves.
        for h in [8, 10, 13, 16] {
            s.at(t(1, h, 30), |s, _| {
                for e in [PUMP.to_string(), MAIN.to_string(), valve(1)] {
                    s.put(&e, "on");
                }
            });
            s.at(t(1, h, 34), |s, _| {
                for e in [valve(1), MAIN.to_string(), PUMP.to_string()] {
                    s.put(&e, "off");
                }
            });
        }
        s.at(t(1, 9, 0), |s, _| s.kill(&vwc(2)));
        s.at(t(1, 9, 30), |s, _| s.down = true);
        s.at(t(1, 10, 0), |s, _| s.down = false);
        s.at(t(1, 11, 0), |s, _| s.freeze(&vwc(3)));
        s.at(t(1, 12, 0), |s, _| s.put(WASTE, "on"));
        s.at(t(1, 12, 30), |s, _| s.put(WASTE, "unavailable"));
        s.at(t(1, 13, 0), |s, _| s.put(WASTE, "off"));
        s.at(t(1, 13, 0), |s, _| s.put(FEED_EC, "9"));
        s.at(t(1, 13, 30), |s, _| s.put(FEED_EC, "2.4"));
        s.at(t(1, 14, 0), |s, _| s.put(TANK, "2"));
        s.at(t(1, 14, 30), |s, _| s.put(TANK, "80"));
        s.at(t(1, 15, 0), |s, _| s.put(OTHER, "on"));
        s.at(t(1, 15, 0), |s, _| s.put(HOLD, "on"));
        s.at(t(1, 15, 30), |s, _| s.put(HOLD, "off"));
        s.at(t(1, 20, 0), |s, _| {
            for e in [PUMP.to_string(), MAIN.to_string(), valve(3)] {
                s.put(&e, "on");
            }
        });
        s.at(t(1, 20, 5), |s, _| {
            for e in [valve(3), MAIN.to_string(), PUMP.to_string()] {
                s.put(&e, "off");
            }
        });
    }
    sim.until(t(1, 14, 20)).await;
    sim.restart();
    sim.until(t(1, 16, 0)).await;
    // STOP ALL too: another controller runs this room, so nothing of it is ours to close.
    sim.ctl.stop_all(ROOM).await.unwrap();
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = true)
        .unwrap();
    assert!(sim.ctl.run_test_shot(ROOM, 1, 30).await.is_err());
    assert!(
        sim.ctl
            .toggle_solenoid(ROOM, "pump", true, None)
            .await
            .is_err()
    );
    assert!(
        sim.ctl
            .toggle_solenoid(ROOM, "pump", false, None)
            .await
            .is_err()
    );
    assert!(
        sim.ctl.backend.set_switch(PUMP, true).await.is_ok(),
        "taken, and dropped"
    );
    assert!(
        sim.ctl
            .room_backend(ROOM)
            .set_switch(PUMP, true)
            .await
            .is_ok()
    );
    sim.until(t(2, 7, 0)).await;
    assert_eq!(sim.s().writes, []);
    assert_eq!(
        sim.s().notes,
        Vec::<String>::new(),
        "the live controller tells the grower"
    );
    assert_eq!(sim.shots().len(), 0);
    assert_eq!(sim.room().control_mode, ControlMode::Shadow);
    // And yet it decided all day.
    for z in 1..=3 {
        let fired = sim
            .rows(z)
            .iter()
            .filter(|r| r.outcome == "would_fire")
            .count();
        assert!(fired > 3, "zone {z}: {fired}");
    }
}

#[tokio::test]
async fn shadow_decides_what_live_does() {
    // The same slab for both: the shadow's water is really given, by the other controller, as it asks.
    let live = Sim::new(1);
    live.until(t(1, 17, 0)).await;
    let shadow = Sim::shadow(1);
    let start = shadow.now();
    for m in 0..(t(1, 17, 0) - start).num_minutes() {
        shadow
            .clock
            .set((start + Duration::minutes(m)).max(shadow.now()));
        let known = shadow
            .rows(1)
            .iter()
            .filter(|r| r.outcome == "would_fire")
            .count();
        shadow.pass().await;
        let rows = shadow.rows(1);
        let fired: Vec<_> = rows.iter().filter(|r| r.outcome == "would_fire").collect();
        if fired.len() > known {
            let row = fired.iter().max_by_key(|r| r.at).unwrap();
            let mut s = shadow.s();
            for e in [PUMP.to_string(), MAIN.to_string(), valve(1)] {
                s.at(row.at, move |s, _| s.put(&e, "on"));
            }
            for e in [valve(1), MAIN.to_string(), PUMP.to_string()] {
                s.at(
                    row.at + Duration::seconds(row.duration_s as i64),
                    move |s, _| s.put(&e, "off"),
                );
            }
        }
    }
    let of = |sim: &Sim, outcome: &str| {
        let mut rows = sim.rows(1);
        rows.sort_by_key(|r| r.at);
        rows.into_iter()
            .filter(|r| r.outcome == outcome)
            .map(|r| (r.at, r.kind, r.duration_s))
            .collect::<Vec<_>>()
    };
    let (did, would) = (of(&live, "fired"), of(&shadow, "would_fire"));
    assert_eq!(did.len(), would.len(), "{did:?}\n{would:?}");
    for (a, b) in did.iter().zip(&would) {
        assert_eq!((&a.1, a.2), (&b.1, b.2));
        assert!((a.0 - b.0).abs() <= Duration::minutes(3), "{} {}", a.0, b.0);
    }
    assert_eq!(shadow.s().writes, []);
}

#[tokio::test]
async fn going_live_needs_the_name_and_the_other_controller_off() {
    let sim = Sim::shadow(1);
    let live = ControlMode::Live;
    assert!(
        sim.ctl
            .set_control_mode(ROOM, live, "demo room")
            .await
            .is_err()
    );
    for state in ["on", "unavailable"] {
        sim.s().put(OTHER, state);
        assert!(
            sim.ctl
                .set_control_mode(ROOM, live, "Demo room")
                .await
                .is_err(),
            "{state}"
        );
    }
    sim.s().gone(OTHER);
    assert!(
        sim.ctl
            .set_control_mode(ROOM, live, "Demo room")
            .await
            .is_err()
    );
    // Saving a room, as the settings page does, never makes it live.
    let mut room = sim.room();
    room.control_mode = live;
    sim.store.upsert_room(&room).unwrap();
    assert_eq!(sim.room().control_mode, ControlMode::Shadow);
    sim.s().put(OTHER, "off");
    // It has to see one morning in shadow: a day it did not see begin has no known water.
    let early = sim.ctl.set_control_mode(ROOM, live, "Demo room").await;
    let why = early.unwrap_err().to_string();
    assert!(why.contains("lights-on"), "{why}");
    sim.until(t(1, 6, 5)).await;
    let room = sim
        .ctl
        .set_control_mode(ROOM, live, "Demo room")
        .await
        .unwrap();
    assert_eq!(room.control_mode, live);
}

#[tokio::test]
async fn the_other_controller_coming_on_ends_the_shot_and_takes_the_room() {
    let sim = Sim::new(2);
    sim.s().at(t(1, 8, 2), |s, _| s.put(OTHER, "on"));
    sim.until(t(1, 8, 6)).await;
    let room = sim.room();
    assert_eq!(room.control_mode, ControlMode::Shadow);
    assert!(!room.watering_enabled);
    assert!(sim.codes().contains(&"CS-609".to_string()));
    assert_eq!(sim.shots().len(), 1);
    assert_eq!(sim.shots()[0].status, "aborted");
    sim.assert_safe();
    sim.assert_counted();
    let writes = sim.s().writes.len();
    // Off again: it stays in shadow until a person says so.
    sim.s().put(OTHER, "off");
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = true)
        .unwrap();
    sim.until(t(1, 12, 0)).await;
    assert_eq!(sim.s().writes.len(), writes);
}

#[tokio::test]
async fn back_to_shadow_mid_shot_closes_the_shot() {
    let sim = Sim::new(1);
    sim.until(t(1, 8, 0)).await;
    tokio::join!(sim.pass(), async {
        sim.wait(t(1, 8, 2)).await;
        sim.ctl
            .set_control_mode(ROOM, ControlMode::Shadow, "")
            .await
            .unwrap();
    });
    assert!(sim.now() < t(1, 8, 3));
    sim.assert_safe();
    sim.assert_counted();
}

#[tokio::test]
async fn the_decision_log_keeps_inputs_and_outcomes() {
    let sim = Sim::new(1);
    sim.until(t(1, 9, 0)).await;
    let rows = sim.rows(1);
    let mut fired: Vec<_> = rows.iter().filter(|r| r.outcome == "fired").collect();
    fired.sort_by_key(|r| r.at);
    assert_eq!(fired.len(), sim.shots().len());
    for (r, s) in fired.iter().zip(&sim.shots()) {
        let i = r.inputs.as_ref().unwrap();
        assert_eq!((r.duration_s, r.litres), (s.duration_s, s.commanded_l));
        assert!(i.vwc > 40.0 && i.lights_on && r.fire && r.kind == s.kind);
    }
    assert!(
        rows.iter()
            .any(|r| r.outcome == "idle" && r.reason.contains("P0"))
    );
}

// ---- AI

fn ai_room(sim: &Sim) {
    sim.store
        .update_settings(|s| {
            (s.ai_enabled, s.ai_dry_run, s.demo_mode) = (true, false, false);
        })
        .unwrap();
    sim.store
        .update_room(ROOM, |r| {
            (r.ai_powers.nudge_setpoints, r.ai_powers.ec_mode) = (true, true);
        })
        .unwrap();
    sim.s().slabs.get_mut(&1).unwrap().ec = 9.0;
}

#[tokio::test]
async fn the_ai_changes_nothing_where_this_controller_does_not_water() {
    let of = |sim: &Sim| {
        let p = sim.zone(1).params;
        (p.p2_shot_size, p.stacking_on)
    };
    for case in ["shadow", "kill switch", "dry run", "room off", "live"] {
        let sim = if case == "shadow" {
            Sim::shadow(1)
        } else {
            Sim::new(1)
        };
        ai_room(&sim);
        sim.until(t(1, 6, 30)).await;
        match case {
            "kill switch" => drop(
                sim.store
                    .update_room(ROOM, |r| r.watering_enabled = false)
                    .unwrap(),
            ),
            "dry run" => drop(sim.store.update_settings(|s| s.ai_dry_run = true).unwrap()),
            "room off" => drop(sim.store.update_room(ROOM, |r| r.active = false).unwrap()),
            _ => {}
        }
        let before = of(&sim);
        let report = ai::cycle(&sim.store, sim.clock.as_ref(), ROOM)
            .await
            .unwrap();
        if case == "live" {
            assert!(report.acted_count > 0);
            assert_ne!(of(&sim), before);
        } else {
            assert_eq!(report.acted_count, 0, "{case}");
            assert!(report.would_act_count > 0, "{case}");
            assert_eq!(of(&sim), before, "{case}");
        }
    }
}

#[tokio::test]
async fn an_ai_change_never_leaves_the_engines_limits() {
    let sim = Sim::new(1);
    ai_room(&sim);
    sim.until(t(1, 6, 30)).await;
    for _ in 0..40 {
        ai::cycle(&sim.store, sim.clock.as_ref(), ROOM)
            .await
            .unwrap();
    }
    let p = sim.zone(1).params;
    assert_eq!(crop_steering_engine::validate_params(&p).params, p);
    assert!(p.p2_shot_size <= 6.0);
}

#[tokio::test]
async fn a_rescue_undoes_the_ais_changes_and_keeps_a_persons() {
    let sim = Sim::new(1);
    ai_room(&sim);
    sim.until(t(1, 6, 30)).await;
    let before = sim.zone(1).params.p2_shot_size;
    for _ in 0..3 {
        ai::cycle(&sim.store, sim.clock.as_ref(), ROOM)
            .await
            .unwrap();
    }
    assert!(sim.zone(1).params.p2_shot_size > before);
    sim.store
        .update_zone(ROOM, 1, |z| z.params.p1_target = 61.0)
        .unwrap();
    // Everything dries out in the dark until the rescue.
    sim.clock.set(t(1, 18, 30));
    {
        let mut s = sim.s();
        let slab = s.slabs.get_mut(&1).unwrap();
        (slab.dry_dark, slab.ec) = (6.0, 3.0);
    }
    sim.until(t(1, 23, 0)).await;
    assert!(
        sim.shots().iter().any(|s| s.kind == "p3_emergency"),
        "{:?}",
        sim.shots()
    );
    let p = sim.zone(1).params;
    assert_eq!((p.p2_shot_size, p.p1_target), (before, 61.0));
    assert!(sim.room().ai_paused_until.is_some_and(|t| t > sim.now()));
    assert!(sim.codes().contains(&"CS-404".to_string()));
    let report = ai::cycle(&sim.store, sim.clock.as_ref(), ROOM)
        .await
        .unwrap();
    assert_eq!(report.acted_count, 0);
}

#[tokio::test]
async fn a_hanging_ai_provider_costs_its_call_and_holds_up_nothing() {
    // A provider that takes the connection and never answers.
    let quiet = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", quiet.local_addr().unwrap());
    let sim = Sim::new(1);
    ai_room(&sim);
    sim.until(t(1, 6, 30)).await;
    sim.store
        .update_settings(|s| {
            s.ai_provider = "openai_compatible".into();
            (s.ai_api_url, s.ai_daily_budget_calls) = (url, 1);
        })
        .unwrap();
    sim.store.set_ai_key("key").unwrap();
    let before = sim.zone(1).params;
    let hung = {
        let (store, clock) = (sim.store.clone(), sim.clock.clone());
        tokio::spawn(async move { ai::cycle(&store, clock.as_ref(), ROOM).await })
    };
    let began = std::time::Instant::now();
    sim.until(t(1, 9, 0)).await;
    assert!(began.elapsed().as_secs() < 20 && !sim.shots().is_empty());
    assert!(!hung.is_finished());
    hung.abort();
    assert_eq!(sim.zone(1).params, before);
    // Its call is spent: no second one that day.
    let report = ai::cycle(&sim.store, sim.clock.as_ref(), ROOM)
        .await
        .unwrap();
    assert_eq!(
        (report.provider.as_str(), report.calls_used_today),
        ("budget_exhausted", 1)
    );
    sim.clock.set(t(2, 6, 0));
    assert_eq!(sim.store.get_settings().unwrap().ai_calls_today, 1);
}

// ---- the sump

fn sump_room(sim: &Sim) {
    sim.store
        .update_room(ROOM, |r| {
            r.hardware.sump_power_entity = Some(SUMP.into());
            r.options.sump_silent_hours = 5.0;
            r.options.sump_litres_per_run = Some(12.0);
        })
        .unwrap();
    let mut s = sim.s();
    s.put(SUMP, "0");
    s.unit(SUMP, "W");
}

fn run_sump(sim: &Sim, at: chrono::DateTime<chrono::Utc>, min: i64) {
    let mut s = sim.s();
    s.at(at, |s, _| s.put(SUMP, "350"));
    s.at(at + Duration::minutes(min), |s, _| s.put(SUMP, "0"));
}

#[tokio::test]
async fn a_day_the_sump_was_watched_from_the_middle_gives_no_balance() {
    let sim = Sim::starting(1, t(1, 12, 0));
    sim.store
        .set_control_mode(ROOM, ControlMode::Live, "test")
        .unwrap();
    sump_room(&sim);
    sim.until(t(1, 13, 0)).await;
    let day = sim.room().runoff.day.unwrap();
    assert_eq!(day.substrate_l, None, "noon is not lights-on: {day:?}");
    sim.until(t(3, 7, 0)).await;
    let book = sim.room().runoff;
    let whole: Vec<bool> = (book.days.iter())
        .map(|d| d.delta_substrate_l.is_some())
        .collect();
    assert_eq!(whole, [false, true], "{:?}", book.days);
    // Away over lights-on: neither the day before nor the day after was measured at its edge.
    sim.until(t(4, 5, 0)).await;
    sim.clock.set(t(4, 9, 0));
    sim.until(t(4, 10, 0)).await;
    let book = sim.room().runoff;
    assert_eq!(book.days.last().unwrap().delta_substrate_l, None);
    assert_eq!(book.day.unwrap().substrate_l, None);
}

#[tokio::test]
async fn the_sump_is_told_of_the_water_of_an_interrupted_shot_once() {
    for case in ["ended", "killed", "killed and stuck", "stuck"] {
        let mut sim = Sim::new(1);
        sump_room(&sim);
        sim.until(t(1, 8, 0)).await;
        if case.contains("stuck") {
            sim.s().faults.insert(valve(1), Fault::WontClose);
        }
        if case.contains("killed") {
            assert!(sim.killed_at(t(1, 8, 2), sim.pass()).await);
            sim.restart();
        }
        sim.until(t(1, 8, 9)).await;
        sim.s().faults.clear();
        sim.until(t(1, 8, 15)).await;
        let told: f64 = sim.room().runoff.shots.iter().map(|s| s[1]).sum();
        let counted = sim.counted(1);
        assert!(counted > 0.0);
        assert!((told - counted).abs() < 0.05, "{case}: {told} of {counted}");
    }
}

#[tokio::test]
async fn sump_runs_are_counted_once_and_its_faults_are_told() {
    let sim = Sim::new(1);
    sump_room(&sim);
    for h in [7, 9, 11] {
        run_sump(&sim, t(1, h, 20), 2);
    }
    sim.until(t(1, 13, 0)).await;
    let status = sim.room().runtime.sump;
    assert_eq!(status.runs_today, 3, "{status:?}");
    assert_eq!(status.litres_per_run, Some(12.0));
    assert_eq!(status.running, Some(false));
    assert_eq!(sim.room().runoff.runs.len(), 3);
    assert!(
        !sim.codes()
            .iter()
            .any(|c| c.starts_with("CS-31") || c == "CS-320")
    );
    // Silent for this room's own five hours.
    sim.until(t(1, 16, 15)).await;
    assert!(!sim.codes().contains(&"CS-311".to_string()));
    sim.until(t(1, 16, 35)).await;
    assert!(sim.codes().contains(&"CS-311".to_string()));
    // Then it runs and does not stop.
    run_sump(&sim, t(1, 17, 0), 50);
    sim.until(t(1, 17, 25)).await;
    assert!(!sim.codes().contains(&"CS-311".to_string()));
    assert!(!sim.codes().contains(&"CS-320".to_string()));
    sim.until(t(1, 17, 40)).await;
    assert!(sim.codes().contains(&"CS-320".to_string()));
    sim.until(t(1, 18, 10)).await;
    assert!(!sim.codes().contains(&"CS-320".to_string()));
    // A day it stuck gives no runoff figure.
    assert!(!sim.room().runtime.sump.estimate.is_number());
}

// ---- overshoot

#[tokio::test]
async fn overshoot_runs_p1_past_full_and_p2_from_the_peak_and_is_off_by_default() {
    assert!(!a_room("x").options.overshoot);
    let peak = |sim: &Sim| {
        let rows = sim.rows(1);
        let vwc = rows.iter().filter_map(|r| r.inputs.as_ref()).map(|i| i.vwc);
        vwc.fold(0.0, f64::max)
    };
    let plain = Sim::new(1);
    plain.until(t(1, 17, 59)).await;
    let sim = Sim::new(1);
    sim.store
        .update_room(ROOM, |r| r.options.overshoot = true)
        .unwrap();
    sim.until(t(1, 17, 59)).await;
    assert!(peak(&sim) > 65.0 && peak(&sim) >= peak(&plain));
    let live = sim.zone(1).live;
    assert_eq!(live.phase.to_string(), "P2");
    assert!(
        live.p1_day_peak.is_some_and(|p| p > 65.0),
        "{:?}",
        live.p1_day_peak
    );
    let used = |sim: &Sim| {
        let rows = sim.rows(1);
        let last = rows
            .iter()
            .filter(|r| r.phase.to_string() == "P2")
            .max_by_key(|r| r.at);
        last.and_then(|r| r.p2_threshold)
    };
    assert!(
        used(&sim).unwrap() > used(&plain).unwrap() + 2.0,
        "{:?} {:?}",
        used(&sim),
        used(&plain)
    );
    assert!(sim.shots().iter().any(|s| s.kind == "p2_topup"));
    let routine: f64 = sim
        .shots()
        .iter()
        .filter(|s| s.kind != "watchdog")
        .map(|s| s.commanded_l)
        .sum();
    assert!(routine <= 200.0, "{routine}");
    sim.assert_safe();
    sim.assert_counted();
}

/// Reading the other controller's switch takes time, and in it a person may take the room back.
#[tokio::test]
async fn a_switch_on_its_way_does_not_pass_a_stop_or_a_change_to_shadow() {
    for stop in [true, false] {
        let sim = Sim::new(1);
        sim.s().yields = true;
        let gate = sim.ctl.room_backend(ROOM);
        let (sent, ()) = tokio::join!(gate.set_switch(PUMP, true), async {
            if stop {
                sim.ctl.stop_all(ROOM).await.unwrap();
            } else {
                sim.store
                    .set_control_mode(ROOM, ControlMode::Shadow, "test")
                    .unwrap();
            }
        });
        assert_eq!(sent.is_err(), stop);
        let on = |w: &(chrono::DateTime<chrono::Utc>, String)| w.1.starts_with("on ");
        assert!(!sim.s().writes.iter().any(on), "stop: {stop}");
    }
}
