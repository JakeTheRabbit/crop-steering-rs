//! A pass around its shots: one reading of the room, rooms without lights, and the watches that tell
//! when nothing was watered.
mod harness;

use chrono::Duration;
use crop_steering_store::models::RoomType;
use harness::*;

#[tokio::test]
async fn a_pass_that_could_not_read_the_room_whole_waters_nothing() {
    let sim = Sim::new(1);
    sim.until(t(1, 11, 0)).await;
    assert!(!sim.shots().is_empty());
    let n = sim.shots().len();
    sim.s().no_snapshot = true;
    sim.until(t(1, 17, 0)).await;
    assert_eq!(sim.shots().len(), n, "not the slow schedule either");
    let held = sim.zone(1).live.blocked_by.unwrap();
    assert!(held.contains("Home Assistant"), "{held}");
    sim.s().no_snapshot = false;
    sim.until(t(1, 17, 30)).await;
    assert!(sim.shots().len() > n);
    sim.assert_safe();
}

#[tokio::test]
async fn every_pass_ends_the_reading_it_began() {
    type Setup = fn(&Sim);
    let cases: [(&str, Setup); 6] = [
        ("normal", |_| {}),
        ("down", |s| s.s().down = true),
        ("inactive", |s| {
            s.store.update_room(ROOM, |r| r.active = false).unwrap();
        }),
        ("no time zone", |s| {
            s.store
                .update_room(ROOM, |r| r.timezone = "Nowhere/None".into())
                .unwrap();
        }),
        ("handed back", |s| s.s().put(OTHER, "on")),
        ("deleted", |s| assert!(s.store.delete_room(ROOM).unwrap())),
    ];
    for (what, setup) in cases {
        let sim = Sim::new(1);
        sim.pass().await;
        setup(&sim);
        let n = sim.s().begun;
        for _ in 0..3 {
            sim.clock.advance(std::time::Duration::from_secs(60));
            sim.pass().await;
            assert!(!sim.s().open, "{what}");
        }
        if what != "deleted" {
            assert_eq!(sim.s().begun, n + 3, "{what}");
        }
    }
    // Cut off after every one of its reads.
    let mut cut = 0;
    loop {
        let sim = Sim::new(1);
        sim.s().yields = true;
        let mut pass = Box::pin(sim.pass());
        let mut done = false;
        for _ in 0..=cut {
            done = futures_ready(&mut pass).await;
            if done {
                break;
            }
        }
        drop(pass);
        assert!(!sim.s().open, "cut off after {cut} turns");
        if done {
            break;
        }
        cut += 1;
    }
    assert!(cut > 10);
}

/// One poll of a future -> whether it ended.
async fn futures_ready(f: &mut std::pin::Pin<Box<impl Future<Output = ()>>>) -> bool {
    std::future::poll_fn(|cx| std::task::Poll::Ready(f.as_mut().poll(cx).is_ready())).await
}

#[tokio::test]
async fn a_drying_room_has_no_lights_and_no_alert_about_them() {
    for kind in [RoomType::DryCure, RoomType::Flower] {
        let sim = Sim::new(1);
        sim.store
            .update_room(ROOM, |r| {
                (r.lights_on_hour, r.lights_off_hour) = (0.0, 0.0);
                r.room_type = kind;
                r.hardware.humidity_entity = Some("sensor.demo_rh".into());
                r.hardware.dehumidifier_1_entity = Some("humidifier.demo_dry".into());
                r.climate.enabled = true;
                r.climate.target_rh_pct = 58.0;
            })
            .unwrap();
        {
            let mut s = sim.s();
            s.put("sensor.demo_rh", "80");
            s.unit("sensor.demo_rh", "%");
            s.put("humidifier.demo_dry", "off");
        }
        sim.until(sim.now() + Duration::hours(12)).await;
        assert_eq!(sim.all_given(), 0.0);
        let told = sim.ever().contains(&"CS-401".to_string());
        assert_eq!(told, kind == RoomType::Flower, "{kind:?}");
        assert!(
            sim.s().is_on("humidifier.demo_dry"),
            "{kind:?}: its climate goes on"
        );
    }
}

#[tokio::test]
async fn a_question_is_counted_and_dated_by_the_controllers_clock() {
    let sim = Sim::new(1);
    let day = |sim: &Sim| sim.store.get_settings().unwrap().ai_usage_day;
    sim.ctl.ask_ai(ROOM, "Why?").await.unwrap();
    let told = sim.store.list_ai_decisions(Some(ROOM), 1).unwrap();
    assert_eq!(told[0].at, sim.now());
    let first = day(&sim);
    sim.clock.advance(std::time::Duration::from_secs(30 * 3600));
    sim.ctl.ask_ai(ROOM, "And now?").await.unwrap();
    assert_ne!(day(&sim), first);
}

// ---- CS-209 and CS-211

fn alerted(sim: &Sim, code: &str) -> usize {
    sim.s().notes.iter().filter(|n| n.contains(code)).count()
}

#[tokio::test]
async fn hours_without_a_shot_are_told_once_every_so_long() {
    // Slabs that hardly lose water: nothing calls for a shot in P2.
    let sim = Sim::new(1);
    sim.params(|p| p.min_daily_volume = 0.0);
    sim.until(t(1, 10, 20)).await;
    {
        let mut s = sim.s();
        s.thirst = 0.1;
        let slab = s.slabs.get_mut(&1).unwrap();
        (slab.water, slab.ec) = (61.0, 3.0);
    }
    let last = sim.shots().last().unwrap().at;
    sim.until(last + Duration::minutes(175)).await;
    assert_eq!(alerted(&sim, "CS-209"), 0);
    assert_eq!(sim.shots().last().unwrap().at, last);
    sim.until(last + Duration::minutes(200)).await;
    assert_eq!(alerted(&sim, "CS-209"), 1);
    let alert = |sim: &Sim| {
        let list = sim.store.list_alerts(true).unwrap();
        list.into_iter().find(|a| a.code == "CS-209")
    };
    assert!(
        alert(&sim)
            .unwrap()
            .message
            .contains("No zone asked for water")
    );
    sim.until(last + Duration::minutes(350)).await;
    assert_eq!(alerted(&sim, "CS-209"), 1, "not every half hour");
    // Lights-off ends it.
    sim.until(t(1, 18, 2)).await;
    assert!(alert(&sim).is_none());
}

#[tokio::test]
async fn the_no_shot_alert_names_the_hold_and_goes_with_the_next_shot() {
    let sim = Sim::new(1);
    sim.store
        .update_room(ROOM, |r| r.options.idle_hours = 1.0)
        .unwrap();
    sim.until(t(1, 9, 0)).await;
    sim.s().put(HOLD, "on");
    sim.until(t(1, 11, 30)).await;
    assert_eq!(alerted(&sim, "CS-209"), 2);
    let list = sim.store.list_alerts(true).unwrap();
    let a = list.iter().find(|a| a.code == "CS-209").unwrap();
    assert!(a.message.contains(HOLD), "{}", a.message);
    sim.s().put(HOLD, "off");
    sim.until(t(1, 11, 40)).await;
    assert!(!sim.codes().contains(&"CS-209".to_string()));

    sim.store
        .update_room(ROOM, |r| r.watering_enabled = false)
        .unwrap();
    sim.until(t(1, 13, 0)).await;
    let list = sim.store.list_alerts(true).unwrap();
    let a = list.iter().find(|a| a.code == "CS-209").unwrap();
    assert!(a.message.contains("kill switch"), "{}", a.message);
    sim.store.update_room(ROOM, |r| r.active = false).unwrap();
    sim.until(t(1, 15, 0)).await;
    assert!(!sim.codes().contains(&"CS-209".to_string()));
}

#[tokio::test]
async fn shots_held_too_long_are_told_when_the_room_asks_for_it() {
    for (hours, person, want) in [(0.0, false, false), (1.0, false, true), (1.0, true, false)] {
        let sim = Sim::new(1);
        sim.store
            .update_room(ROOM, |r| {
                r.options.held_alert_hours = hours;
                r.options.idle_hours = 12.0;
            })
            .unwrap();
        sim.until(t(1, 9, 0)).await;
        if person {
            sim.store
                .update_zone(ROOM, 1, |z| z.manual_override = true)
                .unwrap();
        } else {
            sim.s().put(HOLD, "on");
        }
        sim.until(t(1, 9, 55)).await;
        assert_eq!(alerted(&sim, "CS-211"), 0);
        sim.until(t(1, 12, 0)).await;
        let what = format!("{hours} h, by a person: {person}");
        assert_eq!(alerted(&sim, "CS-211") >= 2, want, "{what}");
        if want {
            let list = sim.store.list_alerts(true).unwrap();
            let a = list.iter().find(|a| a.code == "CS-211").unwrap();
            assert!(
                a.zone_id == Some(1) && a.message.contains(HOLD),
                "{}",
                a.message
            );
            sim.s().put(HOLD, "off");
            sim.until(t(1, 12, 10)).await;
            assert!(!sim.codes().contains(&"CS-211".to_string()));
        }
    }
}
