//! Taking a room from the other controller: never a second morning, never a second day's water.
mod harness;

use chrono::Duration;
use crop_steering_controller::ZoneToday;
use crop_steering_engine::Phase;
use crop_steering_ha::clock::Clock;
use crop_steering_store::models::ControlMode;
use harness::*;

const NAME: &str = "Demo room";

#[tokio::test]
async fn a_room_met_in_the_middle_of_its_day_goes_live_only_after_a_lights_on() {
    let sim = Sim::starting(2, t(1, 11, 0));
    sim.until(t(1, 12, 0)).await;
    let e = (sim
        .ctl
        .set_control_mode(ROOM, ControlMode::Live, NAME)
        .await)
        .unwrap_err();
    assert!(e.to_string().contains("lights"), "{e}");
    assert_eq!(sim.room().control_mode, ControlMode::Shadow);
    // Nor in the night before it.
    sim.until(t(2, 3, 0)).await;
    assert!(
        sim.ctl
            .set_control_mode(ROOM, ControlMode::Live, NAME)
            .await
            .is_err()
    );
    assert!(sim.s().writes.is_empty());
    sim.until(t(2, 6, 5)).await;
    let room = sim
        .ctl
        .set_control_mode(ROOM, ControlMode::Live, NAME)
        .await;
    assert_eq!(room.unwrap().control_mode, ControlMode::Live);
}

/// Down over the lights-on: the day is not known, and the next pass finds the lights on all the same.
#[tokio::test]
async fn a_process_that_was_down_at_lights_on_has_not_seen_the_day_begin() {
    let sim = Sim::starting(1, t(1, 5, 0));
    sim.until(t(1, 5, 30)).await;
    sim.world.jump(Duration::hours(5));
    sim.until(t(1, 11, 0)).await;
    assert!(
        sim.ctl
            .set_control_mode(ROOM, ControlMode::Live, NAME)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn it_goes_on_where_the_other_controller_is() {
    let sim = Sim::starting(2, t(1, 5, 30));
    sim.until(t(1, 9, 0)).await;
    let own = sim.zone(2).live;
    let today = [
        ZoneToday {
            zone_id: 1,
            phase: Phase::P2,
            litres: 150.0,
            shots: 9,
            peak_vwc: Some(64.0),
            last_shot_at: Some(t(1, 8, 55)),
        },
        ZoneToday {
            zone_id: 2,
            phase: own.phase,
            litres: 0.5,
            shots: 0,
            peak_vwc: None,
            // Its clock is ahead: not a shot that was.
            last_shot_at: Some(t(1, 10, 0)),
        },
    ];
    sim.ctl.take_over(ROOM, NAME, &today).await.unwrap();
    let live = sim.zone(1).live;
    assert_eq!(
        (live.phase, live.daily_vol_l, live.shot_count_today),
        (Phase::P2, 150.0, 9)
    );
    assert_eq!(
        (live.peak_vwc, live.last_shot_at),
        (64.0, Some(t(1, 8, 55)))
    );
    // The higher counts: a zone this controller watered this morning keeps that water.
    let kept = sim.zone(2).live;
    assert_eq!(
        (kept.daily_vol_l, kept.last_shot_at),
        (own.daily_vol_l, own.last_shot_at)
    );
    sim.until(t(2, 5, 50)).await;
    let phases = sim.phases(1);
    let after: Vec<_> = phases.iter().filter(|p| p.0 >= t(1, 9, 0)).collect();
    assert!(
        after.iter().all(|p| p.1 != "P0" && p.1 != "P1"),
        "no second ramp: {phases:?}"
    );
    let capped = sim.zone(1).params.max_daily_volume - 150.0;
    let routine = sim.shots().into_iter().filter(|s| s.zone_id == 1);
    let litres: f64 = routine
        .filter(|s| !matches!(s.kind.as_str(), "watchdog" | "p3_emergency"))
        .map(|s| s.commanded_l)
        .sum();
    assert!(litres <= capped + 0.01, "{litres} of {capped} L left");
    sim.assert_safe();
}

/// A refusal leaves the shadow's own day as it is.
#[tokio::test]
async fn a_refused_take_over_changes_nothing() {
    let sim = Sim::starting(1, t(1, 5, 30));
    sim.until(t(1, 9, 0)).await;
    sim.s().put(OTHER, "on");
    let before = serde_json::to_value(sim.zone(1)).unwrap();
    let today = [ZoneToday {
        zone_id: 1,
        phase: Phase::P3,
        litres: 150.0,
        shots: 9,
        peak_vwc: None,
        last_shot_at: None,
    }];
    assert!(sim.ctl.take_over(ROOM, NAME, &today).await.is_err());
    assert_eq!(serde_json::to_value(sim.zone(1)).unwrap(), before);
    assert!(sim.s().writes.is_empty() && sim.clock.now() == t(1, 9, 0));
}
