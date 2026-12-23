//! A room steered on its average, as the Python controller does it (test_room_average_steering.py): every zone
//! decides on one reading, each waters through its own valve, and what watches a zone keeps its own probe.
mod harness;

use chrono::Duration;
use crop_steering_engine::Phase;
use crop_steering_store::models::ControlMode;
use harness::*;

/// Two zones in P2 at noon, their re-water point at 57 %, last watered `ago`.
fn noon(on: bool, water: [f64; 2], ago: [Duration; 2]) -> Sim {
    let sim = Sim::starting(2, t(1, 12, 0));
    sim.store
        .set_control_mode(ROOM, ControlMode::Live, "test")
        .unwrap();
    sim.store
        .update_room(ROOM, |r| {
            r.options.steer_on_room_average = on;
            r.prev_lights_on = Some(true);
        })
        .unwrap();
    for (i, id) in [1, 2].into_iter().enumerate() {
        {
            let mut s = sim.s();
            let slab = s.slabs.get_mut(&id).unwrap();
            (slab.water, slab.dry_lit) = (water[i], 0.0);
        }
        sim.store
            .update_zone(ROOM, id, |z| {
                z.live.phase = Phase::P2;
                z.live.phase_started_at = Some(t(1, 9, 0));
                z.live.last_shot_at = Some(t(1, 12, 0) - ago[i]);
                z.live.last_daily_reset = Some("2026-06-01".into());
                z.live.peak_vwc = 63.0;
                z.params.p1_time_between_min = 15.0;
            })
            .unwrap();
    }
    sim
}

const HOUR: Duration = Duration::hours(1);

fn watered(sim: &Sim) -> [usize; 2] {
    let shots = sim.shots();
    [1, 2].map(|z| shots.iter().filter(|s| s.zone_id == z).count())
}

fn steered_on(sim: &Sim, id: u32) -> (f64, f64) {
    let rows = sim.rows(id);
    let first = rows.iter().min_by_key(|r| r.at).unwrap();
    let seen = first.inputs.as_ref().unwrap();
    (seen.vwc, seen.ec.unwrap())
}

#[tokio::test]
async fn without_the_option_each_zone_decides_on_its_own_probe() {
    let sim = noon(false, [50.0, 60.0], [HOUR, HOUR]);
    sim.pass().await;
    assert_eq!(watered(&sim), [1, 0]);
    assert_eq!((steered_on(&sim, 1).0, steered_on(&sim, 2).0), (50.0, 60.0));
    assert!(!sim.zone(1).live.room_avg);
}

#[tokio::test]
async fn on_the_average_a_dry_room_waters_every_zone_through_its_own_valve() {
    let sim = noon(true, [50.0, 60.0], [HOUR, HOUR]);
    for (id, ec) in [(1, 3.0), (2, 4.0)] {
        sim.s().slabs.get_mut(&id).unwrap().ec = ec;
    }
    sim.pass().await;
    assert_eq!(watered(&sim), [1, 1], "the room reads 55, under its 57");
    for id in [1, 2] {
        assert_eq!(steered_on(&sim, id), (55.0, 3.5));
        assert!(sim.given(id) > 0.0);
    }
    sim.assert_safe();
    sim.assert_counted();
}

#[tokio::test]
async fn on_the_average_one_dry_probe_does_not_water_its_zone_alone() {
    let sim = noon(true, [50.0, 66.0], [HOUR, HOUR]);
    sim.pass().await;
    assert_eq!(watered(&sim), [0, 0], "the room reads 58");
}

#[tokio::test]
async fn a_zone_with_a_dead_probe_follows_the_room_and_is_told_of() {
    let sim = noon(true, [50.0, 55.0], [HOUR, HOUR]);
    sim.s().kill(&vwc(1));
    sim.pass().await;
    assert_eq!(watered(&sim), [1, 1]);
    assert_eq!(steered_on(&sim, 1).0, 55.0);
    let alerts = sim.store.list_alerts(true).unwrap();
    let mine: Vec<_> = alerts.iter().filter(|a| a.zone_id == Some(1)).collect();
    assert!(mine.iter().any(|a| a.code == "CS-102"), "{alerts:?}");
    sim.s().mend(&vwc(1));
    sim.clock.set(sim.now() + Duration::minutes(1));
    sim.pass().await;
    let alerts = sim.store.list_alerts(true).unwrap();
    assert!(alerts.iter().all(|a| a.code != "CS-102"), "{alerts:?}");
}

#[tokio::test]
async fn a_zone_switched_off_is_left_out_of_the_average() {
    let sim = noon(true, [50.0, 66.0], [HOUR, HOUR]);
    sim.store
        .update_zone(ROOM, 2, |z| z.enabled = false)
        .unwrap();
    sim.pass().await;
    assert_eq!(watered(&sim), [1, 0]);
    assert_eq!(steered_on(&sim, 1).0, 50.0);
}

#[tokio::test]
async fn no_reading_in_the_room_leaves_every_zone_without_a_probe() {
    let sim = noon(true, [50.0, 60.0], [HOUR, HOUR]);
    for id in [1, 2] {
        sim.s().kill(&vwc(id));
    }
    sim.pass().await;
    for id in [1, 2] {
        assert_eq!(sim.zone(id).live.vwc, None);
        assert!(sim.rows(id).iter().all(|r| r.inputs.is_none()));
    }
}

#[tokio::test]
async fn the_peak_starts_again_when_the_steering_reading_changes() {
    let sim = noon(true, [66.0, 60.0], [HOUR, HOUR]);
    sim.store
        .update_zone(ROOM, 1, |z| {
            z.live.peak_vwc = 79.0;
            z.live.p1_peak_before_shot = Some(78.0);
            z.live.vwc_window = vec![(t(1, 11, 55), 78.0)];
        })
        .unwrap();
    sim.pass().await;
    let live = sim.zone(1).live;
    assert_eq!(
        (live.vwc, live.peak_vwc, live.room_avg),
        (Some(63.0), 63.0, true)
    );
    assert_eq!((live.vwc_window.len(), live.p1_peak_before_shot), (1, None));
    // The room's own peak, later in the day, is kept while the option stays on.
    sim.store
        .update_zone(ROOM, 1, |z| z.live.peak_vwc = 65.0)
        .unwrap();
    sim.clock.set(sim.now() + Duration::minutes(1));
    sim.pass().await;
    assert_eq!(sim.zone(1).live.peak_vwc, 65.0);
    sim.store
        .update_room(ROOM, |r| r.options.steer_on_room_average = false)
        .unwrap();
    sim.clock.set(sim.now() + Duration::minutes(1));
    sim.pass().await;
    let live = sim.zone(1).live;
    assert_eq!(
        (live.vwc, live.peak_vwc, live.room_avg),
        (Some(66.0), 66.0, false)
    );
}

#[tokio::test]
async fn on_the_average_the_gap_between_shots_counts_from_the_rooms_last_shot() {
    for (on, wanted) in [(false, [120.0, 5.0]), (true, [5.0, 5.0])] {
        let sim = noon(on, [62.0, 62.0], [HOUR * 2, Duration::minutes(5)]);
        sim.pass().await;
        for (i, id) in [1, 2].into_iter().enumerate() {
            let row = sim.rows(id).remove(0);
            let since = row.inputs.unwrap().minutes_since_shot;
            assert!((since - wanted[i]).abs() < 0.1, "{on} zone {id}: {since}");
        }
    }
}

/// Zone 1 stands in its runoff and rises with no water while the room's average falls.
#[tokio::test]
async fn the_drain_watch_keeps_the_zones_own_probe() {
    let sim = noon(true, [58.0, 64.0], [HOUR * 2, HOUR * 2]);
    for (id, dry) in [(1, -12.0), (2, 18.0)] {
        sim.s().slabs.get_mut(&id).unwrap().dry_lit = dry;
    }
    sim.params(|p| (p.p2_threshold, p.watchdog_hours) = (45.0, 0.0));
    sim.until(t(1, 14, 0)).await;
    assert!(sim.zone(1).live.backed_up);
    assert!(!sim.zone(2).live.backed_up);
}

#[tokio::test]
async fn a_saved_state_from_before_the_option_keeps_its_peak() {
    let sim = noon(false, [60.0, 60.0], [HOUR, HOUR]);
    let zone = sim.zone(1);
    let mut old = serde_json::to_value(&zone).unwrap();
    old["live"].as_object_mut().unwrap().remove("room_avg");
    let mut old: crop_steering_store::models::Zone = serde_json::from_value(old).unwrap();
    old.live.peak_vwc = 62.0;
    sim.store.upsert_zone(&old).unwrap();
    sim.pass().await;
    assert_eq!(sim.zone(1).live.peak_vwc, 62.0);
}

#[tokio::test]
async fn in_shadow_a_room_on_its_average_sends_nothing() {
    let sim = noon(true, [50.0, 60.0], [HOUR, HOUR]);
    sim.store
        .set_control_mode(ROOM, ControlMode::Shadow, "test")
        .unwrap();
    sim.until(t(1, 13, 0)).await;
    assert!(
        sim.rows(2)
            .iter()
            .any(|r| r.inputs.as_ref().unwrap().vwc < 60.0)
    );
    let s = sim.s();
    assert!(s.writes.is_empty() && s.notes.is_empty(), "{:?}", s.writes);
}

#[tokio::test]
async fn the_sump_balance_counts_the_water_each_zone_really_holds() {
    for dead in [false, true] {
        let sim = noon(true, [50.0, 60.0], [HOUR, HOUR]);
        sim.store
            .update_room(ROOM, |r| {
                r.hardware.sump_power_entity = Some(SUMP.into());
                // The day began just now: its water is only known then.
                r.lights_on_hour = 11.75;
                r.runoff = Default::default();
            })
            .unwrap();
        // The dry zone is the big one, so the average of the two is not the room's water.
        sim.store
            .update_zone(ROOM, 1, |z| z.plant_count = 126)
            .unwrap();
        {
            let mut s = sim.s();
            s.put(SUMP, "0");
            s.unit(SUMP, "W");
            if dead {
                s.kill(&vwc(2));
            }
        }
        sim.pass().await;
        let day = sim.room().runoff.day.expect("a balance day is open");
        if dead {
            assert_eq!(
                day.substrate_l, None,
                "a zone nobody can read is not guessed"
            );
        } else {
            let want = 8.3 * (126.0 * 0.50 + 63.0 * 0.60);
            let got = day.substrate_l.unwrap();
            assert!((got - want).abs() < 0.01, "{got} L, not {want}");
        }
    }
}
