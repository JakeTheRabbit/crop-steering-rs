//! The dead-man helper Home Assistant's watchdog blueprint waits on (CS-617): full before anything of
//! a shot can move, empty only once all of it reads off.
mod harness;

use chrono::Duration;
use crop_steering_store::models::ControlMode;
use harness::*;

/// A room with the helper mapped, a minute before its first shot (08:00, 300 s).
async fn ready() -> Sim {
    let sim = Sim::new(1);
    sim.store
        .update_room(ROOM, |r| {
            r.hardware.watchdog_helper_entity = Some(HELPER.into());
        })
        .unwrap();
    sim.s().put(HELPER, "");
    sim.until(t(1, 7, 59)).await;
    sim
}

fn texts(sim: &Sim) -> Vec<(chrono::DateTime<chrono::Utc>, serde_json::Value)> {
    let parse = |v: &str| serde_json::from_str(v).unwrap_or(serde_json::Value::Null);
    let s = sim.s();
    s.texts.iter().map(|(t, v)| (*t, parse(v))).collect()
}

#[tokio::test]
async fn it_is_full_from_before_the_pump_until_all_reads_off() {
    let sim = ready().await;
    sim.until(t(1, 17, 0)).await;
    let shots = sim.shots();
    assert!(shots.len() > 3);
    sim.assert_safe();
    assert!(sim.s().dog_fired.is_empty());
    let texts = texts(&sim);
    assert_eq!(texts.len(), shots.len() * 3);
    for (three, shot) in texts.chunks(3).zip(&shots) {
        let (first, open, end) = (&three[0].1, &three[1].1, &three[2].1);
        let secs = shot.duration_s as i64;
        assert_eq!((&first["room"], &first["zone"]), (&ROOM.into(), &1.into()));
        // The prime, the lead and their read-backs, on top of the shot.
        assert!(
            first["duration_s"].as_i64().unwrap() >= secs + 3 + 32,
            "{first}"
        );
        assert!(
            (secs - 5..=secs + 1).contains(&open["duration_s"].as_i64().unwrap()),
            "{open}"
        );
        assert!(end.is_null());
    }
    let first_on = sim.s().writes[0].0;
    assert!(texts[0].0 <= first_on);
}

#[tokio::test]
async fn it_stays_full_while_a_valve_does_not_read_off() {
    let sim = ready().await;
    sim.s().faults.insert(valve(1), Fault::WontClose);
    sim.until(t(1, 8, 30)).await;
    assert!(sim.room().hardware_fault_latch.is_some());
    assert!(!texts(&sim).last().unwrap().1.is_null());
    assert_eq!(
        sim.s().dog_fired.len(),
        1,
        "Home Assistant closes it as well"
    );
    sim.s().faults.clear();
    sim.until(t(1, 8, 32)).await;
    assert!(!sim.s().is_on(&valve(1)));
    assert!(texts(&sim).last().unwrap().1.is_null());
}

#[tokio::test]
async fn a_shot_cut_off_by_a_crash_leaves_it_full_until_it_is_settled() {
    // Killed while the pump primes, and with the valve open.
    for at in [t(1, 8, 0) + Duration::seconds(1), t(1, 8, 2)] {
        let mut sim = ready().await;
        sim.killed_at(at, sim.until(t(1, 9, 0))).await;
        assert!(sim.s().is_on(PUMP));
        assert!(!texts(&sim).last().unwrap().1.is_null());
        sim.clock.set(t(1, 8, 12));
        assert_eq!(sim.s().dog_fired.len(), 1);
        sim.restart();
        sim.pass().await;
        assert!(texts(&sim).last().unwrap().1.is_null());
        let unarmed = |b: &&String| b.contains("not armed");
        assert_eq!(sim.s().bad.iter().find(unarmed), None);
    }
}

#[tokio::test]
async fn it_is_emptied_after_a_stop_or_shadow_and_again_when_that_failed() {
    for case in ["stop", "shadow", "refused"] {
        let sim = ready().await;
        let act = async {
            sim.wait(t(1, 8, 2)).await;
            match case {
                "stop" => {
                    sim.ctl.stop_all(ROOM).await.unwrap();
                }
                "shadow" => {
                    sim.ctl
                        .set_control_mode(ROOM, ControlMode::Shadow, "")
                        .await
                        .unwrap();
                }
                _ => {
                    sim.s().faults.insert(HELPER.into(), Fault::Refuses);
                }
            }
        };
        tokio::join!(act, sim.until(t(1, 8, 5)));
        assert_eq!(sim.s().on_now(), Vec::<String>::new());
        if case == "refused" {
            assert!(!texts(&sim).last().unwrap().1.is_null());
            sim.s().faults.clear();
            sim.until(t(1, 8, 7)).await;
        }
        assert!(texts(&sim).last().unwrap().1.is_null(), "{case}");
        assert_eq!(sim.s().bad, Vec::<String>::new(), "{case}");
        assert!(sim.s().dog_fired.is_empty(), "{case}");
    }
}

#[tokio::test]
async fn a_helper_that_cannot_be_written_is_told_and_holds_no_water() {
    let sim = ready().await;
    sim.s().faults.insert(HELPER.into(), Fault::Refuses);
    sim.until(t(1, 8, 10)).await;
    assert_eq!(sim.shots()[0].status, "completed");
    assert!(sim.codes().contains(&"WATCHDOG".to_string()));
    sim.s().faults.clear();
    sim.until(t(1, 10, 0)).await;
    assert!(!sim.codes().contains(&"WATCHDOG".to_string()));
}

#[tokio::test]
async fn it_fits_the_helper_whatever_the_names_are() {
    let sim = ready().await;
    let long = format!("switch.demo_{}", "x".repeat(240));
    sim.s().put(&long, "off");
    sim.store
        .update_zone(ROOM, 1, |z| z.valve_entity = Some(long.clone()))
        .unwrap();
    sim.until(t(1, 8, 10)).await; // the fake refuses more than 255
    let first = &texts(&sim)[0].1;
    assert!(first["duration_s"].as_i64().unwrap() > 0 && first["valve"].is_null());
}
