//! The CO2 valve is part of the room: a stop shuts it, Home Assistant's watchdog knows of it, and its
//! limits hold while a shot runs.
mod harness;

use chrono::{DateTime, Duration, Utc};
use harness::*;
use serde_json::Value;

const GAS: &str = "switch.demo_co2_valve";
const PPM: &str = "sensor.demo_co2";

/// A room that calls for CO2, half an hour before its lights.
fn gassed(zones: u32) -> Sim {
    let sim = Sim::new(zones);
    sim.store
        .update_room(ROOM, |r| {
            r.hardware.co2_entity = Some(PPM.into());
            r.hardware.co2_valve_entity = Some(GAS.into());
            r.climate.enabled = true;
            r.climate.target_co2_ppm = 1000.0;
            r.climate.max_co2_safety_ppm = 1500.0;
            r.climate.co2_max_run_min = 20.0;
        })
        .unwrap();
    let mut s = sim.s();
    s.put(GAS, "off");
    s.put(PPM, "700");
    s.unit(PPM, "ppm");
    drop(s);
    sim
}

fn with_helper(sim: &Sim) {
    sim.store
        .update_room(ROOM, |r| {
            r.hardware.watchdog_helper_entity = Some(HELPER.into());
        })
        .unwrap();
    sim.s().put(HELPER, "");
}

/// When Home Assistant would close the room, by what the helper holds. None: it is empty.
fn closes_at(sim: &Sim) -> Option<DateTime<Utc>> {
    let v: Value = serde_json::from_str(sim.s().reads(HELPER)).ok()?;
    let at = DateTime::from_timestamp(v["at"].as_i64()?, 0)?;
    Some(at + Duration::seconds(v["duration_s"].as_i64()?))
}

#[tokio::test]
async fn a_stop_shuts_the_co2_valve_and_it_stays_shut_until_watering_is_on_again() {
    let sim = gassed(1);
    sim.until(t(1, 6, 5)).await;
    assert!(sim.s().is_on(GAS));
    sim.ctl.stop_all(ROOM).await.unwrap();
    assert!(!sim.s().is_on(GAS));
    sim.until(t(1, 6, 30)).await;
    assert!(!sim.s().is_on(GAS), "opened again after STOP ALL");
    assert!(!sim.room().env.co2_injecting);
    sim.store
        .update_room(ROOM, |r| r.watering_enabled = true)
        .unwrap();
    sim.until(t(1, 6, 35)).await;
    assert!(sim.s().is_on(GAS));
}

#[tokio::test]
async fn a_stop_right_after_a_failed_close_sends_it_again_at_once() {
    let sim = gassed(1);
    sim.until(t(1, 6, 5)).await;
    sim.s().faults.insert(GAS.into(), Fault::WontClose);
    sim.s().put(PPM, "1200");
    sim.pass().await;
    assert!(sim.s().is_on(GAS));
    sim.s().faults.clear();
    sim.ctl.stop_all(ROOM).await.unwrap();
    assert!(!sim.s().is_on(GAS));
}

#[tokio::test]
async fn the_watchdog_is_armed_for_as_long_as_the_gas_may_run() {
    let sim = gassed(1);
    with_helper(&sim);
    sim.until(t(1, 6, 5)).await;
    let s = sim.s();
    assert!(s.is_on(GAS));
    let armed = s.texts[0].0;
    let opened = s.writes.iter().find(|w| w.1 == format!("on {GAS}"));
    let opened = opened.unwrap().0;
    drop(s);
    assert!(armed <= opened, "the helper is full before the gas flows");
    let limit = opened + Duration::minutes(20);
    let at = closes_at(&sim).unwrap();
    assert!(
        (limit..=limit + Duration::minutes(2)).contains(&at),
        "{at} for {limit}"
    );
    // Its own limit shuts it first, and then nothing is left to close.
    sim.until(limit + Duration::minutes(1)).await;
    assert!(!sim.s().is_on(GAS));
    assert_eq!(closes_at(&sim), None);
    assert!(sim.s().dog_fired.is_empty());
}

#[tokio::test]
async fn a_shot_beside_the_gas_leaves_the_watchdog_right_for_both() {
    let sim = gassed(1);
    with_helper(&sim);
    // The gas opens at 07:58, the 300 s shot starts at 08:00.
    sim.s().put(PPM, "1200");
    sim.until(t(1, 7, 58)).await;
    sim.s().put(PPM, "700");
    sim.until(t(1, 8, 0)).await;
    assert!(sim.s().is_on(GAS));
    let seen = async {
        sim.wait(t(1, 8, 2)).await;
        assert!(sim.s().is_on(&valve(1)));
        assert!(
            closes_at(&sim).unwrap() <= t(1, 8, 6),
            "the shot's own time"
        );
    };
    tokio::join!(seen, sim.pass());
    // The shot is over and the gas still runs: the helper is full, with the gas's time.
    assert!(sim.s().is_on(GAS));
    let at = closes_at(&sim).unwrap();
    assert!((t(1, 8, 17)..=t(1, 8, 21)).contains(&at), "{at}");
    sim.s().put(PPM, "1200");
    sim.until(t(1, 8, 8)).await;
    assert!(!sim.s().is_on(GAS));
    assert_eq!(closes_at(&sim), None);
    assert!(sim.s().dog_fired.is_empty());
}

/// Its close is told and sent again by itself; Home Assistant must not end every shot over it.
#[tokio::test]
async fn a_gas_valve_that_hangs_costs_no_shot_its_time() {
    let sim = gassed(1);
    with_helper(&sim);
    sim.until(t(1, 6, 5)).await;
    sim.s().faults.insert(GAS.into(), Fault::WontClose);
    sim.s().put(PPM, "1200");
    sim.until(t(1, 8, 0)).await;
    let fired = sim.s().dog_fired.len();
    assert_eq!(fired, 1, "Home Assistant had its try at it");
    sim.until(t(1, 9, 0)).await;
    assert!(sim.shots().iter().any(|s| s.status == "completed"));
    assert_eq!(sim.s().dog_fired.len(), fired);
    assert!(sim.s().is_on(GAS));
}

/// Shadow writes nothing, not even for gas that is on.
#[tokio::test]
async fn a_stop_in_shadow_leaves_the_gas_of_the_other_controller() {
    let sim = gassed(1);
    with_helper(&sim);
    sim.ctl
        .set_control_mode(ROOM, crop_steering_store::models::ControlMode::Shadow, "")
        .await
        .unwrap();
    sim.until(t(1, 6, 5)).await;
    sim.s().put(GAS, "on");
    sim.ctl.stop_all(ROOM).await.unwrap();
    sim.until(t(1, 6, 10)).await;
    let s = sim.s();
    assert!(s.is_on(GAS));
    assert_eq!(s.writes, []);
    assert_eq!(s.texts, []);
}
