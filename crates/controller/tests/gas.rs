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
    assert!(sim.s().is_on(GAS));
    let armed = sim.s().texts[0].0;
    let opened = sent(&sim, &format!("on {GAS}"), t(1, 0, 0)).unwrap();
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

const TEMP: &str = "sensor.demo_air_temp";
const DIMMER: &str = "light.demo_dimmer";

/// A gassed room that starts its long first shot under open gas -> when that shot's valve opened.
async fn gas_beside_a_shot(zones: u32, more: impl Fn(&Sim)) -> (Sim, DateTime<Utc>) {
    let make = || {
        let sim = gassed(zones);
        sim.params(|p| p.p1_initial = 3.0);
        sim.store
            .update_room(ROOM, |r| r.climate.co2_max_run_min = 30.0)
            .unwrap();
        more(&sim);
        sim
    };
    let twin = make();
    let at = twin.first_shot().await;
    assert!(twin.s().is_on(GAS), "no gas when the shot starts");
    (make(), at)
}

/// The first command of these after `from`.
fn sent(sim: &Sim, what: &str, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let s = sim.s();
    let mut late = s.writes.iter().filter(|w| w.0 >= from);
    late.find(|w| w.1 == what).map(|w| w.0)
}

#[tokio::test]
async fn too_much_co2_shuts_the_valve_while_a_shot_runs() {
    for reads in ["1800", "unavailable"] {
        let (sim, at) = gas_beside_a_shot(1, |_| {}).await;
        let high = at + Duration::seconds(30);
        sim.s().at(high, move |s, _| s.put(PPM, reads));
        sim.until(at + Duration::minutes(8)).await;
        let shut = sent(&sim, &format!("off {GAS}"), high).expect("never shut");
        let closed = sent(&sim, &format!("off {}", valve(1)), high).unwrap();
        assert!(shut < closed, "the shot ended first: {shut} {closed}");
        assert!((shut - high).num_seconds() <= 15, "{reads}: {shut}");
        // The shot is not the worse for it.
        assert_eq!(sim.shots()[0].status, "completed");
        sim.assert_counted();
    }
}

/// Two sensors: the higher one counts, and both must answer.
#[tokio::test]
async fn the_second_co2_sensor_counts_while_a_shot_runs() {
    const SECOND: &str = "sensor.demo_co2_2";
    let (sim, at) = gas_beside_a_shot(1, |sim| {
        sim.store
            .update_room(ROOM, |r| {
                r.hardware.co2_secondary_entity = Some(SECOND.into())
            })
            .unwrap();
        let mut s = sim.s();
        s.put(SECOND, "700");
        s.unit(SECOND, "ppm");
    })
    .await;
    let high = at + Duration::seconds(30);
    sim.s().at(high, |s, _| s.put(SECOND, "1800"));
    sim.until(at + Duration::minutes(8)).await;
    let shut = sent(&sim, &format!("off {GAS}"), high).expect("never shut");
    assert!((shut - high).num_seconds() <= 15, "{shut}");
}

#[tokio::test]
async fn lights_off_shuts_the_co2_valve_while_a_shot_runs() {
    let (sim, at) = gas_beside_a_shot(1, |_| {}).await;
    // The schedule is changed so that the lights go off in the middle of the shot.
    let off = t(1, 8, 2);
    assert!((60..=119).contains(&(off - at).num_seconds()), "{at}");
    let hour = 8.0 + 2.0 / 60.0;
    sim.s().at(at + Duration::seconds(5), move |_, store| {
        store
            .update_room(ROOM, |r| r.lights_off_hour = hour)
            .unwrap();
    });
    sim.until(at + Duration::minutes(8)).await;
    let shut = sent(&sim, &format!("off {GAS}"), at).expect("never shut");
    assert!(
        (0..=5).contains(&(shut - off).num_seconds()),
        "{shut} {off}"
    );
}

#[tokio::test]
async fn a_hot_canopy_cuts_the_lights_while_a_shot_runs() {
    let (sim, at) = gas_beside_a_shot(1, |sim| {
        sim.store
            .update_room(ROOM, |r| {
                r.hardware.air_temp_entity = Some(TEMP.into());
                r.hardware.light_dimmer_entity = Some(DIMMER.into());
                r.climate.target_ppfd = 800.0;
                r.climate.max_fixture_ppfd = 1000.0;
                (r.climate.high_temp_dim_c, r.climate.high_temp_cutoff_c) = (32.0, 36.0);
            })
            .unwrap();
        let mut s = sim.s();
        s.put(TEMP, "25");
        s.unit(TEMP, "°C");
        s.put(DIMMER, "on");
    })
    .await;
    let hot = at + Duration::seconds(30);
    sim.s().at(hot, |s, _| s.put(TEMP, "39"));
    sim.until(at + Duration::minutes(8)).await;
    let cut = sent(&sim, &format!("light {DIMMER} 0"), hot).expect("never cut");
    let closed = sent(&sim, &format!("off {}", valve(1)), hot).unwrap();
    assert!(cut < closed, "the shot ended first: {cut} {closed}");
    assert!((115..=150).contains(&(cut - hot).num_seconds()), "{cut}");
}

/// The shots of a pass can take most of an hour: the climate step is not left out all that time.
#[tokio::test]
async fn the_climate_is_run_between_the_shots_of_a_pass() {
    const HUMID: &str = "switch.demo_humidifier";
    const RH: &str = "sensor.demo_rh";
    let (sim, at) = gas_beside_a_shot(4, |sim| {
        sim.store
            .update_room(ROOM, |r| {
                r.hardware.humidifier_entity = Some(HUMID.into());
                r.hardware.humidity_entity = Some(RH.into());
                r.hardware.air_temp_entity = Some(TEMP.into());
                r.climate.target_rh_pct = 65.0;
            })
            .unwrap();
        let mut s = sim.s();
        for (e, v, unit) in [(RH, "65", "%"), (TEMP, "25", "°C")] {
            s.put(e, v);
            s.unit(e, unit);
        }
        s.put(HUMID, "off");
    })
    .await;
    let dry = at + Duration::seconds(30);
    sim.s().at(dry, |s, _| s.put(RH, "35"));
    sim.until(at + Duration::minutes(30)).await;
    let on = sent(&sim, &format!("on {HUMID}"), dry).expect("never on");
    let first = sent(&sim, &format!("off {}", valve(1)), dry).unwrap();
    let last = sent(&sim, &format!("on {}", valve(4)), dry).unwrap();
    assert!(last - at < Duration::minutes(28), "not one pass");
    assert!((first..=last).contains(&on), "{on} {first} {last}");
}

#[tokio::test]
async fn gas_opened_by_hand_as_a_shot_ends_keeps_its_watchdog() {
    let mut beside = 0;
    for n in 0..60 {
        let sim = gassed(1);
        with_helper(&sim);
        (sim.store.update_room(ROOM, |r| r.climate.enabled = false)).unwrap();
        sim.pass().await;
        sim.s().yields = true;
        let over = std::cell::Cell::new(false);
        let shot = async {
            sim.ctl.run_test_shot(ROOM, 1, 30).await.unwrap();
            over.set(true);
        };
        let by_hand = async {
            while !sim.s().is_on(&valve(1)) {
                tokio::task::yield_now().await;
            }
            while sim.s().is_on(PUMP) {
                tokio::task::yield_now().await;
            }
            for _ in 0..n {
                tokio::task::yield_now().await;
            }
            beside += usize::from(!over.get());
            let on = serde_json::from_value(serde_json::json!({"co2_injecting": true})).unwrap();
            sim.ctl.apply_climate_command(ROOM, &on).await.unwrap();
        };
        tokio::join!(shot, by_hand);
        assert!(sim.s().is_on(GAS));
        let at = closes_at(&sim);
        assert!(at.is_some_and(|t| t > sim.now()), "after {n}: {at:?}");
    }
    assert!(beside > 5, "{beside}");
}

#[tokio::test]
async fn gas_shut_by_hand_while_it_opens_is_shut_or_on_record() {
    let hand = |on: bool| serde_json::from_value(serde_json::json!({"co2_injecting": on})).unwrap();
    let mut shut = 0;
    for n in 0..60 {
        let sim = gassed(1);
        with_helper(&sim);
        (sim.store.update_room(ROOM, |r| r.climate.enabled = false)).unwrap();
        sim.pass().await;
        sim.s().yields = true;
        let (on, off) = (hand(true), hand(false));
        let open = sim.ctl.apply_climate_command(ROOM, &on);
        let close = async {
            for _ in 0..n {
                tokio::task::yield_now().await;
            }
            sim.ctl.apply_climate_command(ROOM, &off).await
        };
        let _ = tokio::join!(open, close);
        if sim.s().is_on(GAS) {
            let kept: Value = (sim.store.get_runtime_state(&format!("climate:{ROOM}")))
                .unwrap()
                .unwrap();
            assert!(kept["co2"].is_object(), "after {n}: open, unrecorded");
            assert!(closes_at(&sim).is_some(), "after {n}: no watchdog");
        } else {
            shut += 1;
        }
    }
    assert!(shut > 5, "{shut}");
}
