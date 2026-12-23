//! Whole grow-days on the fake room.
mod harness;

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Timelike, Utc};
use crop_steering_ha::clock::Clock;
use harness::*;

fn names(phases: &[(DateTime<Utc>, String)]) -> Vec<&str> {
    phases.iter().map(|p| p.1.as_str()).collect()
}

#[tokio::test]
async fn a_normal_day_runs_its_phases_and_counts_the_water_it_gave() {
    let sim = Sim::new(3);
    sim.until(t(2, 6, 10)).await;
    for z in 1..=3 {
        let phases = sim.phases(z);
        assert_eq!(names(&phases), ["P0", "P1", "P2", "P3", "P0"], "{phases:?}");
        assert_eq!(phases[0].0.hour(), 6);
        assert_eq!((phases[3].0.hour(), phases[3].0.minute()), (18, 0));
        assert_eq!((phases[4].0.hour(), phases[4].0.minute()), (6, 0));
        let live = sim.zone(z).live;
        assert_eq!(
            (live.daily_vol_l, live.shot_count_today, live.p1_shot_count),
            (0.0, 0, 0)
        );
        assert!(
            sim.shots()
                .iter()
                .any(|s| s.zone_id == z && s.kind == "p2_topup")
        );
        assert!(
            sim.given(z) > 60.0 && sim.given(z) <= 200.0,
            "{}",
            sim.given(z)
        );
    }
    for s in sim.shots() {
        assert_eq!(s.status, "completed");
        assert!((6..18).contains(&s.at.hour()), "{} at {}", s.kind, s.at);
        assert!(s.duration_s <= 900);
    }
    // These slabs go over three hours between two top-ups, which the room is told.
    assert_eq!(sim.ever(), ["CS-209"]);
    sim.assert_safe();
    sim.assert_sequence();
    sim.assert_counted();
}

/// The old loop added a minute a pass, whatever the poll interval was.
#[tokio::test]
async fn waits_are_as_long_whatever_the_poll_interval() {
    let mut days = Vec::new();
    for poll_s in [15, 60] {
        let mut sim = Sim::new(1);
        sim.poll_s = poll_s;
        sim.until(t(1, 13, 0)).await;
        sim.assert_safe();
        days.push((sim.phases(1), sim.shots()));
    }
    let [(phases, shots), (slow, slow_shots)] = &days[..] else {
        unreachable!()
    };
    assert_eq!(names(phases), names(slow));
    for (a, b) in phases.iter().zip(slow) {
        assert!((a.0 - b.0).abs() <= Duration::minutes(12), "{a:?} {b:?}");
    }
    assert_eq!(phases[1].0.hour(), 8, "P0 waits its two hours: {phases:?}");
    assert!(shots.len().abs_diff(slow_shots.len()) <= 1);
    for s in shots
        .windows(2)
        .filter(|w| w[0].kind == "p1_ramp" && w[1].kind == "p1_ramp")
    {
        let gap = s[1].at - s[0].at - Duration::seconds(s[0].duration_s as i64);
        assert!(gap >= Duration::minutes(14), "{gap}");
    }
}

#[tokio::test]
async fn p0_ends_on_the_dryback_it_measured() {
    let sim = Sim::new(1);
    sim.params(|p| {
        p.dryback_target = 6.0;
        p.p0_max_wait_min = 600.0;
    });
    sim.until(t(1, 11, 0)).await;
    let phases = sim.phases(1);
    assert_eq!(names(&phases)[..2], ["P0", "P1"]);
    // 6 % of a 55 % peak at 1.6 points an hour is about two hours.
    let took = phases[1].0 - phases[0].0;
    assert!(
        (Duration::minutes(110)..Duration::minutes(140)).contains(&took),
        "{took}"
    );
}

#[tokio::test]
async fn the_days_water_stays_inside_its_limit() {
    let sim = Sim::new(2);
    sim.params(|p| p.max_daily_volume = 130.0);
    sim.s().thirst = 2.0;
    sim.until(t(2, 5, 50)).await;
    for z in 1..=2 {
        let mut total = 0.0;
        let mut routine = 0;
        for s in sim.shots().iter().filter(|s| s.zone_id == z) {
            total += s.commanded_l;
            // The ramp and the rescues are the engine's exceptions, and nothing else is.
            if !matches!(s.kind.as_str(), "p1_ramp" | "watchdog" | "p3_emergency") {
                routine += 1;
                assert!(
                    total <= 130.0 + 1e-6,
                    "{} took the day to {total} L",
                    s.kind
                );
            }
        }
        assert!(routine > 0 && total > 129.0, "{total}");
    }
    assert!(sim.ever().contains(&"CS-205".to_string()));
    sim.assert_safe();
    sim.assert_counted();
}

#[tokio::test]
async fn a_restart_every_hour_changes_nothing_of_the_day() {
    let day = |restarts: bool| async move {
        let mut sim = Sim::new(1);
        for h in 6..18 {
            sim.until(t(1, h, 30)).await;
            if restarts {
                sim.restart();
            }
        }
        sim.assert_safe();
        (sim.phases(1), sim.shots())
    };
    let (phases, shots) = day(false).await;
    let (phases2, shots2) = day(true).await;
    assert_eq!(names(&phases), names(&phases2));
    let line = |v: &[crop_steering_store::models::ShotEvent]| -> Vec<_> {
        v.iter().map(|s| (s.kind.clone(), s.duration_s)).collect()
    };
    assert_eq!(line(&shots), line(&shots2));
    for (a, b) in shots.iter().zip(&shots2) {
        assert!(
            (a.at - b.at).abs() < Duration::minutes(2),
            "{} {}",
            a.at,
            b.at
        );
    }
}

/// Lights-on while the controller was not running.
#[tokio::test]
async fn a_missed_lights_on_still_starts_the_day() {
    let mut sim = Sim::new(1);
    sim.until(t(2, 4, 0)).await;
    assert!(sim.zone(1).live.daily_vol_l > 0.0);
    sim.clock.set(t(2, 7, 30));
    sim.restart();
    sim.until(t(2, 7, 35)).await;
    let live = sim.zone(1).live;
    assert_eq!(live.phase.to_string(), "P0");
    assert_eq!(live.daily_vol_l, 0.0);
    // And only once.
    sim.until(t(2, 14, 0)).await;
    assert_eq!(sim.phases(1).iter().filter(|p| p.1 == "P0").count(), 2);
}

#[tokio::test]
async fn both_clock_changes_of_a_year_give_one_day_each() {
    let tz = chrono_tz::America::New_York;
    for (m, d) in [(3, 7), (10, 31)] {
        let first = NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let local = |day: i64, h: u32, min: u32| {
            let naive = (first + Duration::days(day))
                .and_hms_opt(h, min, 0)
                .unwrap();
            tz.from_local_datetime(&naive).unwrap().with_timezone(&Utc)
        };
        let sim = Sim::starting(1, local(0, 5, 30));
        sim.store
            .set_control_mode(ROOM, crop_steering_store::models::ControlMode::Live, "test")
            .unwrap();
        sim.store
            .update_room(ROOM, |r| r.timezone = "America/New_York".into())
            .unwrap();
        sim.s().tz = tz;
        sim.until(local(2, 7, 0)).await;
        let since = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let mut rows = sim
            .store
            .list_decisions(ROOM, Some(1), since, 100_000)
            .unwrap();
        rows.sort_by_key(|r| r.at);
        let starts: Vec<_> = rows
            .iter()
            .filter(|r| r.phase_before != r.phase && r.phase.to_string() == "P0")
            .map(|r| r.at.with_timezone(&tz).to_rfc3339())
            .collect();
        assert_eq!(starts.len(), 3, "{starts:?}");
        assert!(starts.iter().all(|s| s.contains("T06:0")), "{starts:?}");
        assert_eq!(sim.room().grow_day, 12);
        for s in sim.shots() {
            assert!(
                (6..18).contains(&s.at.with_timezone(&tz).hour()),
                "{}",
                s.at
            );
        }
        sim.assert_safe();
    }
}

#[tokio::test]
async fn a_clock_set_back_or_forward_neither_repeats_nor_loses_water() {
    for step in [
        Duration::hours(-1),
        Duration::minutes(-3),
        Duration::minutes(50),
    ] {
        let sim = Sim::new(1);
        sim.until(t(1, 12, 0)).await;
        let before = sim.zone(1).live;
        let shots = sim.shots().len();
        sim.clock.set(t(1, 12, 0) + step);
        sim.until(t(1, 12, 5) + step).await;
        let after = sim.zone(1).live;
        assert_eq!(after.phase, before.phase);
        assert!(after.daily_vol_l >= before.daily_vol_l);
        assert!(sim.shots().len() <= shots + 1);
        if step < Duration::zero() {
            // The wait since the last shot goes on where it was.
            let waited = after.minutes_since_shot - before.minutes_since_shot;
            assert!(
                (0.0..=9.0).contains(&waited) || after.shot_count_today > before.shot_count_today,
                "{waited}"
            );
        }
        sim.until(t(1, 17, 0)).await;
        assert!(
            sim.shots().len() > shots,
            "watering goes on after a step of {step}"
        );
        assert_eq!(
            names(&sim.phases(1)).iter().filter(|p| **p == "P0").count(),
            1
        );
        sim.assert_safe();
        sim.assert_counted();
    }
}

/// A valve must not stay open an hour because the clock was set back while it was.
#[tokio::test]
async fn a_clock_set_back_mid_shot_does_not_lengthen_the_shot() {
    let sim = Sim::new(1);
    let clock = sim.clock.clone();
    // Whenever a valve is found open after 08:01, the clock goes back an hour, once.
    let done = std::sync::atomic::AtomicBool::new(false);
    let turn_back = async {
        while !sim.s().is_on(&valve(1)) {
            tokio::task::yield_now().await;
        }
        clock.set(clock.now() - Duration::hours(1));
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        std::future::pending::<()>().await;
    };
    tokio::select! {
        () = turn_back => {}
        () = async {
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                sim.pass().await;
                sim.clock.advance(std::time::Duration::from_secs(60));
            }
        } => {}
    }
    let shot = sim.shots().last().cloned().unwrap();
    let slab = sim.s().slabs[&1].clone();
    let ran = slab.given / slab.flow_lps;
    assert!(
        (ran - shot.duration_s as f64).abs() < 5.0,
        "asked {} s, ran {ran} s",
        shot.duration_s
    );
    assert!(done.load(std::sync::atomic::Ordering::SeqCst));
    sim.assert_safe();
}

/// Python smooths the pore EC once a minute, 0.3 of the reading each time. A faster poll must not make
/// the EC steer faster.
#[tokio::test]
async fn the_ec_is_smoothed_by_time_and_not_by_passes() {
    // What Python holds after `min` minutes on a probe that went from 3 to 5.
    let python = |min: i32| (0..min).fold(3.0, |prev, _| 0.3 * 5.0 + 0.7 * prev);
    for (poll_s, min) in [15, 60, 120]
        .into_iter()
        .flat_map(|p| [2, 4, 8].map(|m| (p, m)))
    {
        let mut sim = Sim::new(1);
        sim.poll_s = poll_s;
        let change = t(1, 5, 40) + Duration::seconds(1);
        sim.s().at(change, |s, _| {
            s.put(&ec(1), "5.0");
            s.cut.push(ec(1));
        });
        sim.until(change + Duration::minutes(min)).await;
        let got = sim.zone(1).live.ec_smooth.unwrap();
        let want = python(min as i32);
        assert!(
            (got - want).abs() < 0.03,
            "{poll_s} s, {min} min: {got}, Python {want}"
        );
    }
}
