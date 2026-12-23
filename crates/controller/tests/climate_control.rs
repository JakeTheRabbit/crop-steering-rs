//! Room climate on fake devices: what it may write, when, and what a missing reading does.
mod fake;

use crop_steering_controller::Controller;
use crop_steering_controller::climate::{self, ManualClimateCommand};
use crop_steering_ha::clock::Clock;
use crop_steering_store::models::ControlMode;
use fake::*;
use serde_json::{Value, json};
use std::future::Future;
use std::sync::Arc;

const TEMP: &str = "sensor.demo_air_temp";
const RH: &str = "sensor.demo_rh";
const CO2: &str = "sensor.demo_co2";
const GAS: &str = "switch.demo_co2_valve";
const AC: &str = "climate.demo_ac";
const DEHU: &str = "humidifier.demo_dehu";
const MIST: &str = "humidifier.demo_mist";
const EXHAUST: &str = "fan.demo_exhaust";
const LIGHT: &str = "light.demo_canopy";
const HEATER: &str = "switch.demo_heater";

/// A lit room with every climate device, on target.
fn rig() -> Rig {
    let r = Rig::new();
    let some = |s: &str| Some(s.to_string());
    r.edit(|x| {
        let h = &mut x.hardware;
        h.air_temp_entity = some(TEMP);
        h.humidity_entity = some(RH);
        h.co2_entity = some(CO2);
        h.co2_valve_entity = some(GAS);
        h.ac_climate_entity = some(AC);
        h.dehumidifier_1_entity = some(DEHU);
        h.humidifier_entity = some(MIST);
        h.exhaust_fan_entity = some(EXHAUST);
        h.light_dimmer_entity = some(LIGHT);
        h.heater_entity = some(HEATER);
        let c = &mut x.climate;
        c.enabled = true;
        c.target_temp_c = 25.0;
        c.target_rh_pct = 60.0;
        c.target_co2_ppm = 1000.0;
        c.target_ppfd = 800.0;
        c.max_fixture_ppfd = 1000.0;
        c.min_ac_cycle_min = 5;
        c.co2_max_run_min = 5.0;
        c.max_co2_safety_ppm = 1500.0;
        c.high_temp_dim_c = 31.0;
        c.high_temp_cutoff_c = 35.0;
        c.low_co2_threshold_ppm = 600.0;
        c.low_co2_dim_pct = 65;
    });
    r.hw.set_unit(TEMP, "25", "°C");
    r.hw.set_unit(RH, "60", "%");
    r.hw.set_unit(CO2, "1000", "ppm");
    for e in [GAS, AC, DEHU, MIST, EXHAUST, LIGHT, HEATER] {
        r.hw.set(e, "off");
    }
    r
}

fn tick(r: &Rig) {
    let mut room = r.get();
    let now = r.clock.now();
    run(climate::tick_room_climate(
        &r.store, &*r.hw, &*r.clock, &mut room, now, 1.0,
    ))
    .unwrap();
    r.store.upsert_room(&room).unwrap();
}

fn enforce(r: &Rig) {
    run(climate::enforce_climate_limits(
        &r.store, &*r.hw, &*r.clock, &r.room,
    ))
    .unwrap();
}

/// Passes 30 s apart.
fn passes(r: &Rig, n: u32) {
    for _ in 0..n {
        r.advance(30);
        tick(r);
    }
}

fn runtime(r: &Rig) -> Value {
    r.store
        .get_runtime_state(&format!("climate:{}", r.room))
        .unwrap()
        .unwrap_or(Value::Null)
}

fn restart(r: &Rig) {
    let mut rt = runtime(r);
    rt["boot_id"] = json!("the process before");
    if rt["co2"].is_object() {
        rt["co2"]["boot_id"] = json!("the process before");
    }
    r.store
        .put_runtime_state(&format!("climate:{}", r.room), &rt)
        .unwrap();
}

fn command(r: &Rig, cmd: Value) -> Result<(), String> {
    let cmd: ManualClimateCommand = serde_json::from_value(cmd).unwrap();
    let mut room = r.get();
    let out = run(climate::apply_manual_climate_command(
        &r.store, &*r.hw, &*r.clock, &mut room, &cmd,
    ));
    r.store.upsert_room(&room).unwrap();
    out.map_err(|e| e.to_string())
}

#[test]
fn climate_control_that_is_off_writes_nothing() {
    let r = rig();
    r.edit(|x| {
        x.climate.enabled = false;
        x.hardware.keep_on_entities = vec!["switch.demo_fan".into()];
    });
    r.hw.set("switch.demo_fan", "off");
    for (temp, rh, co2) in [
        ("45", "95", "300"),
        ("5", "10", "4000"),
        ("unavailable", "unknown", "0"),
    ] {
        r.hw.set(TEMP, temp);
        r.hw.set(RH, rh);
        r.hw.set(CO2, co2);
        passes(&r, 120);
    }
    assert_eq!(r.hw.calls(), Vec::<String>::new());
    // A room that is switched off is no different.
    let r = rig();
    r.edit(|x| x.active = false);
    r.hw.set(TEMP, "45");
    passes(&r, 60);
    assert_eq!(r.hw.calls(), Vec::<String>::new());
}

#[test]
fn a_steady_room_is_not_written_to_every_pass() {
    let r = rig();
    r.hw.set(TEMP, "28");
    r.hw.set(RH, "72");
    passes(&r, 240);
    for e in [AC, DEHU, MIST, EXHAUST, LIGHT] {
        let n = r.hw.count(&format!(" {e}"));
        assert!(
            (1..=6).contains(&n),
            "{e}: {n} writes in two hours\n{:#?}",
            r.hw.calls()
        );
    }
}

#[test]
fn a_command_that_fails_is_tried_again_but_not_every_pass() {
    let r = rig();
    r.hw.fault(LIGHT, Fault::Errors);
    passes(&r, 40);
    let n = r.hw.count(LIGHT);
    assert!((5..=11).contains(&n), "{n} tries in 20 min");
    assert_ne!(
        r.get().env.light_dimmer_pct,
        80,
        "what was not taken is not shown"
    );
    r.hw.mend();
    passes(&r, 6);
    assert_eq!(r.hw.state(LIGHT), "80");
    assert_eq!(r.get().env.light_dimmer_pct, 80);
}

#[test]
fn co2_opens_only_on_a_real_low_reading() {
    let r = rig();
    r.hw.set(CO2, "700");
    passes(&r, 1);
    assert!(r.hw.is_on(GAS));
    r.hw.set(CO2, "1100");
    passes(&r, 1);
    assert!(!r.hw.is_on(GAS));

    type Setup = fn(&Rig);
    let cases: [(&str, Setup); 9] = [
        ("missing", |r| r.hw.set(CO2, "unavailable")),
        ("zero", |r| r.hw.set(CO2, "0")),
        ("impossible", |r| r.hw.set(CO2, "120")),
        ("percent", |r| r.hw.set_unit(CO2, "700", "%")),
        ("stale", |r| {
            r.hw.frozen(CO2, t0() - chrono::Duration::hours(1))
        }),
        ("not mapped", |r| r.edit(|x| x.hardware.co2_entity = None)),
        ("dark", |r| {
            r.edit(|x| (x.lights_on_hour, x.lights_off_hour) = (18.0, 6.0))
        }),
        ("no time zone", |r| {
            r.edit(|x| x.timezone = "Nowhere/None".into())
        }),
        ("one of two sensors", |r| {
            r.edit(|x| x.hardware.co2_secondary_entity = Some("sensor.demo_co2_b".into()));
        }),
    ];
    for (what, setup) in cases {
        let r = rig();
        r.hw.set(CO2, "700");
        setup(&r);
        passes(&r, 20);
        assert_eq!(r.hw.count(&format!("on {GAS}")), 0, "{what}");
        // And with the gas already on, it shuts on the next pass.
        let r = rig();
        r.hw.set(CO2, "700");
        passes(&r, 1);
        assert!(r.hw.is_on(GAS));
        setup(&r);
        passes(&r, 1);
        assert!(!r.hw.is_on(GAS), "{what}");
    }
}

#[test]
fn co2_is_shut_at_its_longest_run_by_the_time_since_it_opened() {
    let r = rig();
    r.hw.set(CO2, "700");
    type At = Option<chrono::DateTime<chrono::Utc>>;
    let (mut opened, mut shut): (At, At) = (None, None);
    let mut longest = 0;
    // Passes stop; only the limit is looked at, as in the middle of a long shot.
    tick(&r);
    assert!(r.hw.is_on(GAS));
    for i in 0..3600 {
        r.advance(1);
        if i > 400 && i % 30 == 0 {
            tick(&r);
        }
        enforce(&r);
        let now = r.clock.now();
        if r.hw.is_on(GAS) {
            if let Some(at) = shut.take() {
                assert!((now - at).num_seconds() >= 115, "it rests between runs");
            }
            let at = *opened.get_or_insert(now);
            longest = longest.max((now - at).num_seconds());
        } else {
            opened = None;
            shut.get_or_insert(now);
        }
    }
    assert!((295..=302).contains(&longest), "{longest}");
    assert!(r.hw.count(&format!("on {GAS}")) > 3);

    // A clock set back does not lengthen a run.
    let r = rig();
    r.hw.set(CO2, "700");
    tick(&r);
    r.clock.set(t0() - chrono::Duration::hours(2));
    enforce(&r);
    assert!(!r.hw.is_on(GAS));
}

#[test]
fn co2_left_open_by_a_crash_is_shut_at_startup() {
    let r = rig();
    r.hw.set(CO2, "700");
    tick(&r);
    restart(&r);
    enforce(&r);
    assert!(!r.hw.is_on(GAS));
    assert!(!r.get().env.co2_injecting);

    // Open with no record at all: nothing here would shut it, so the first pass does.
    let r = rig();
    r.hw.set(GAS, "on");
    tick(&r);
    assert!(!r.hw.is_on(GAS));

    // A crash at any await of the pass that opens it, or the next that shuts it.
    let mut polls = 0;
    loop {
        polls += 1;
        let r = rig();
        r.hw.set(CO2, "700");
        r.hw.set(TEMP, "28");
        let done = poll_then_drop(polls, async {
            let mut room = r.get();
            let now = r.clock.now();
            climate::tick_room_climate(&r.store, &*r.hw, &*r.clock, &mut room, now, 1.0)
                .await
                .unwrap();
            r.hw.set(CO2, "1200");
            climate::tick_room_climate(&r.store, &*r.hw, &*r.clock, &mut room, now, 1.0)
                .await
                .unwrap();
        })
        .is_some();
        if !runtime(&r).is_null() {
            restart(&r);
        }
        r.advance(11);
        enforce(&r);
        tick(&r);
        r.hw.set(CO2, "1200");
        assert!(
            done || !r.hw.is_on(GAS) || runtime(&r)["co2"].is_object(),
            "{polls}: open with no record"
        );
        r.advance(301);
        enforce(&r);
        assert!(!r.hw.is_on(GAS), "dropped after {polls} polls");
        if done {
            break;
        }
    }
    println!("climate pass: {polls} await points");
    assert!(polls >= 15, "{polls}");
}

#[test]
fn co2_shuts_when_its_room_may_not_have_it() {
    type Setup = fn(&Rig);
    let cases: [(&str, Setup); 5] = [
        ("climate off", |r| r.edit(|x| x.climate.enabled = false)),
        ("room off", |r| r.edit(|x| x.active = false)),
        ("fault", |r| {
            r.edit(|x| x.hardware_fault_latch = Some("stuck".into()))
        }),
        ("leak", |r| {
            r.edit(|x| x.manifold_state.leak_detected = true)
        }),
        ("valve unmapped", |r| {
            r.edit(|x| x.hardware.co2_valve_entity = None)
        }),
    ];
    for (what, setup) in cases {
        let r = rig();
        r.hw.set(CO2, "700");
        tick(&r);
        assert!(r.hw.is_on(GAS));
        setup(&r);
        passes(&r, 1);
        assert!(!r.hw.is_on(GAS), "{what}");
        assert_eq!(runtime(&r)["co2"], Value::Null, "{what}");
    }
}

#[test]
fn a_co2_valve_that_does_not_shut_is_told_and_sent_again() {
    let r = rig();
    r.hw.set(CO2, "700");
    r.hw.fault(GAS, Fault::WontClose);
    tick(&r);
    r.hw.set(CO2, "1200");
    passes(&r, 1);
    assert_eq!(r.codes(), ["CO2"]);
    let sent = r.hw.count(&format!("off {GAS}"));
    // Climate control off, or a restart, does not forget it.
    r.edit(|x| x.climate.enabled = false);
    restart(&r);
    passes(&r, 4);
    assert!(r.hw.count(&format!("off {GAS}")) >= sent + 3);
    let told = r.hw.lock().notes.len();
    passes(&r, 70);
    assert!(
        r.hw.lock().notes.len() > told,
        "told again after half an hour"
    );
    r.hw.mend();
    passes(&r, 1);
    assert!(!r.hw.is_on(GAS));
    assert_eq!(r.codes(), Vec::<String>::new());

    // A valve that never reads open is not left to chance either.
    let r = rig();
    r.hw.set(CO2, "700");
    r.hw.fault(GAS, Fault::Late(60));
    tick(&r);
    assert!(r.hw.count(&format!("off {GAS}")) >= 1);
}

#[test]
fn co2_by_hand_obeys_the_limits() {
    let r = rig();
    r.edit(|x| x.climate.enabled = false);
    r.hw.set(CO2, "700");
    command(&r, json!({"co2_injecting": true})).unwrap();
    assert!(r.hw.is_on(GAS));
    passes(&r, 5);
    assert!(
        r.hw.is_on(GAS),
        "by hand it may run with climate control off"
    );
    passes(&r, 6);
    assert!(!r.hw.is_on(GAS), "but no longer than its longest run");

    command(&r, json!({"co2_injecting": true})).unwrap();
    command(&r, json!({"co2_injecting": false})).unwrap();
    assert!(!r.hw.is_on(GAS));

    type Setup = fn(&Rig);
    let cases: [(&str, Setup); 5] = [
        ("no reading", |r| r.hw.set(CO2, "unavailable")),
        ("over the limit", |r| r.hw.set(CO2, "1600")),
        ("fault", |r| {
            r.edit(|x| x.hardware_fault_latch = Some("stuck".into()))
        }),
        ("limit is no number", |r| {
            r.edit(|x| x.climate.max_co2_safety_ppm = 0.0);
        }),
        ("shadow", |r| r.hw.lock().shadow = true),
    ];
    for (what, setup) in cases {
        let r = rig();
        r.hw.set(CO2, "700");
        setup(&r);
        command(&r, json!({"co2_injecting": true})).expect_err(what);
        assert_eq!(r.hw.count(&format!("on {GAS}")), 0, "{what}");
    }

    let r = rig();
    r.hw.set(GAS, "on");
    r.hw.fault(GAS, Fault::WontClose);
    command(&r, json!({"co2_injecting": false})).unwrap_err();
    assert_eq!(r.codes(), ["CO2"]);
}

#[test]
fn a_blind_room_is_never_heated_or_dried() {
    let r = rig();
    r.hw.set(TEMP, "16");
    r.hw.set(RH, "80");
    passes(&r, 12);
    assert_eq!(r.hw.state(AC), "heat");
    assert_eq!(r.hw.state(DEHU), "on");
    r.hw.set(TEMP, "unavailable");
    r.hw.set(RH, "unavailable");
    passes(&r, 1);
    assert_eq!(r.hw.state(AC), "fan_only");
    assert_eq!(r.hw.state(DEHU), "off");
    assert_eq!(
        r.get().env.air_temp_c,
        None,
        "an old reading is not shown as a new one"
    );
    passes(&r, 60);
    assert_eq!(r.hw.state(AC), "fan_only");

    // Never known at all: nothing is written to the AC.
    let r = rig();
    r.hw.set(TEMP, "unknown");
    passes(&r, 60);
    assert_eq!(r.hw.count(AC), 0);
    // The heater is a switch this controller does not drive.
    assert_eq!(r.hw.count(HEATER), 0);
}

#[test]
fn a_missing_reading_never_moves_the_lights() {
    for lost in [TEMP, CO2, RH] {
        for word in ["unavailable", "0", "-40", "nan"] {
            let r = rig();
            passes(&r, 2);
            assert_eq!(r.hw.state(LIGHT), "80");
            r.hw.set(lost, word);
            passes(&r, 60);
            assert_eq!(r.hw.state(LIGHT), "80", "{lost} {word}");
        }
    }
    // No target or no fixture to work from, or no schedule: left as they are.
    type Setup = fn(&Rig);
    let cases: [(&str, Setup); 3] = [
        ("no fixture", |r| {
            r.edit(|x| x.climate.max_fixture_ppfd = 0.0)
        }),
        ("no hours", |r| {
            r.edit(|x| x.lights_off_hour = x.lights_on_hour)
        }),
        ("no time zone", |r| {
            r.edit(|x| x.timezone = "Nowhere/None".into())
        }),
    ];
    for (what, setup) in cases {
        let r = rig();
        r.hw.set(LIGHT, "73");
        setup(&r);
        passes(&r, 60);
        assert_eq!(r.hw.state(LIGHT), "73", "{what}");
        assert_eq!(r.hw.count(LIGHT), 0, "{what}");
    }
}

#[test]
fn the_lights_follow_heat_that_lasts_and_come_back() {
    let r = rig();
    passes(&r, 2);
    r.hw.set(TEMP, "36");
    passes(&r, 1);
    r.hw.set(TEMP, "25");
    passes(&r, 5);
    assert_eq!(
        r.hw.count(&format!("light {LIGHT}")),
        1,
        "one hot read moves nothing"
    );
    r.hw.set(TEMP, "32");
    passes(&r, 6);
    assert_eq!(r.hw.state(LIGHT), "60");
    // Just under the limit it stays, so it does not flap.
    r.hw.set(TEMP, "30.5");
    passes(&r, 6);
    assert_eq!(r.hw.state(LIGHT), "60");
    r.hw.set(TEMP, "36");
    passes(&r, 6);
    assert_eq!(r.hw.state(LIGHT), "0");
    // The sensor dies in the heat: dim, not dark for the rest of the day.
    r.hw.set(TEMP, "unavailable");
    passes(&r, 2);
    assert_eq!(r.hw.state(LIGHT), "60");
    r.hw.set(TEMP, "25");
    passes(&r, 2);
    assert_eq!(r.hw.state(LIGHT), "80");
}

#[test]
fn a_real_shortage_of_co2_dims_and_a_recovery_ends_it() {
    let r = rig();
    r.hw.set(CO2, "450");
    passes(&r, 8);
    assert_eq!(r.hw.state(LIGHT), "80");
    passes(&r, 6);
    assert_eq!(r.hw.state(LIGHT), "65");
    r.hw.set(CO2, "900");
    passes(&r, 14);
    assert_eq!(r.hw.state(LIGHT), "80");
}

#[test]
fn compressors_get_their_minimum_cycle() {
    let r = rig();
    let mut turned: Vec<(chrono::DateTime<chrono::Utc>, String, String)> = Vec::new();
    for i in 0..240 {
        r.hw.set(TEMP, if i % 2 == 0 { "31" } else { "18" });
        r.hw.set(RH, if i % 2 == 0 { "80" } else { "40" });
        passes(&r, 1);
        for e in [AC, DEHU] {
            let s = r.hw.state(e);
            if turned.iter().rfind(|t| t.1 == e).is_none_or(|t| t.2 != s) {
                turned.push((r.clock.now(), e.into(), s));
            }
        }
    }
    for e in [AC, DEHU] {
        let at: Vec<_> = turned.iter().filter(|t| t.1 == e).map(|t| t.0).collect();
        assert!(at.len() > 3, "{e} still follows the room");
        // The first is what it was before control.
        assert!(
            at[1..]
                .windows(2)
                .all(|w| (w[1] - w[0]).num_seconds() >= 300),
            "{e}: {turned:?}"
        );
    }
}

#[test]
fn the_humidifier_makes_no_water_under_a_fault() {
    let r = rig();
    r.hw.set(RH, "35");
    passes(&r, 3);
    assert_eq!(r.hw.state(MIST), "on");
    r.edit(|x| x.hardware_fault_latch = Some("leak".into()));
    passes(&r, 1);
    assert_eq!(r.hw.state(MIST), "off");
    assert!(r.hw.count(AC) > 0, "the air is still looked after");
}

#[test]
fn an_ac_on_a_plain_switch_is_never_turned_on_to_blow() {
    let r = rig();
    const PLUG: &str = "switch.demo_ac_plug";
    r.edit(|x| x.hardware.ac_climate_entity = Some(PLUG.into()));
    r.hw.set(PLUG, "off");
    r.hw.set(TEMP, "17");
    passes(&r, 30);
    let modes: Vec<_> =
        r.hw.calls()
            .into_iter()
            .filter(|c| c.contains(PLUG))
            .collect();
    assert!(modes.iter().all(|c| c.contains(" off ")), "{modes:?}");
}

#[test]
fn a_recipe_sets_targets_only_with_climate_control_on() {
    use crop_steering_store::models::{HourlySetpoint, StrainRecipe};
    let hours: Vec<HourlySetpoint> = (0..24)
        .map(|h| {
            serde_json::from_value(json!({
                "hour": h, "lights_on": true, "temp_c": 27.5, "rh_pct": 55.0, "vpd_kpa": 1.3,
                "co2_ppm": 900.0, "ppfd": 700.0, "feed_ec": 2.0, "feed_ph": 6.0, "p1_target_vwc": 60.0,
                "p2_threshold_vwc": 50.0, "dryback_target_pct": 10.0, "pore_ec_target": 3.0,
                "p2_shot_size_pct": 3.0, "steering_mode": "vegetative"
            }))
            .unwrap()
        })
        .collect();
    let r = rig();
    let recipe: StrainRecipe = serde_json::from_value(json!({
        "id": "r1", "strain": "Demo", "breeder_or_lineage": "", "archetype": "", "substrate": "rockwool",
        "total_days": 60, "athena_line": "", "description": "", "updated_at": t0(), "stages": [],
        "day_overrides": [{"day": 10, "hours": hours}]
    }))
    .unwrap();
    r.store.upsert_recipe(&recipe).unwrap();
    r.edit(|x| {
        x.climate.follow_recipe_id = Some("r1".into());
        x.climate.enabled = false;
    });
    passes(&r, 5);
    assert_eq!(r.get().climate.target_temp_c, 25.0);
    r.edit(|x| x.climate.enabled = true);
    passes(&r, 1);
    assert_eq!(r.get().climate.target_temp_c, 27.5);
}

#[test]
fn keep_on_never_runs_water_gas_or_heat() {
    let r = rig();
    let keep = [
        "switch.demo_circulator",
        PUMP,
        VALVE,
        FILL,
        GAS,
        HEATER,
        MIST,
        "switch.demo_core_power",
    ];
    r.hw.set("switch.demo_circulator", "off");
    r.edit(|x| x.hardware.keep_on_entities = keep.iter().map(|s| s.to_string()).collect());
    passes(&r, 20);
    assert_eq!(r.hw.count("on switch.demo_circulator"), 1);
    for e in &keep[1..] {
        assert!(!r.hw.is_on(e), "{e}");
    }
}

#[test]
fn switched_off_it_lets_go_once_and_then_writes_nothing() {
    let r = rig();
    r.hw.set(TEMP, "16");
    r.hw.set(RH, "35");
    r.hw.set(CO2, "700");
    passes(&r, 12);
    assert_eq!(
        (r.hw.state(AC), r.hw.state(MIST)),
        ("heat".into(), "on".into())
    );
    r.edit(|x| x.climate.enabled = false);
    passes(&r, 1);
    assert_eq!(
        (r.hw.state(AC), r.hw.state(MIST)),
        ("fan_only".into(), "off".into())
    );
    assert!(!r.hw.is_on(GAS));
    let n = r.hw.calls().len();
    passes(&r, 240);
    assert_eq!(r.hw.calls().len(), n);

    // Dimmed for heat when it was switched off: the light goes back to its target.
    let r = rig();
    r.hw.set(TEMP, "33");
    passes(&r, 8);
    assert_eq!(r.hw.state(LIGHT), "60");
    r.edit(|x| x.climate.enabled = false);
    passes(&r, 1);
    assert_eq!(r.hw.state(LIGHT), "80");
}

const DIMMER: &str = "number.demo_dimmer";

fn dry_rig() -> Rig {
    let r = rig();
    r.edit(|x| {
        x.climate.enabled = false;
        x.climate.dry_dim_enabled = true;
        x.climate.dry_dim_floor_vwc = 20.0;
        x.climate.dry_dim_level_pct = 50.0;
        x.climate.dry_dim_after_min = 10.0;
        x.climate.dry_dim_max_h = 2.0;
        x.hardware.light_dimmer_entity = Some(DIMMER.into());
    });
    r.hw.set_unit(DIMMER, "90", "%");
    vwc(&r, Some(15.0));
    r
}

fn vwc(r: &Rig, v: Option<f64>) {
    r.store.update_zone(&r.room, 1, |z| z.live.vwc = v).unwrap();
}

#[test]
fn dry_substrate_dims_a_light_it_can_read_and_puts_it_back() {
    let r = dry_rig();
    passes(&r, 18);
    assert_eq!(r.hw.state(DIMMER), "90");
    passes(&r, 4);
    assert_eq!(r.hw.state(DIMMER), "50");
    assert_eq!(r.codes(), ["CS-810"]);
    vwc(&r, Some(40.0));
    passes(&r, 24);
    assert_eq!(r.hw.state(DIMMER), "90");
    assert_eq!(r.codes(), Vec::<String>::new());

    // Never longer than its limit, however dry.
    let r = dry_rig();
    passes(&r, 24);
    assert_eq!(r.hw.state(DIMMER), "50");
    passes(&r, 245);
    assert_eq!(r.hw.state(DIMMER), "90");
    assert_eq!(r.codes(), ["CS-811"]);

    // Someone else moved it: it is theirs.
    let r = dry_rig();
    passes(&r, 24);
    r.hw.set(DIMMER, "70");
    passes(&r, 1);
    vwc(&r, Some(40.0));
    passes(&r, 40);
    assert_eq!(r.hw.state(DIMMER), "70");
}

#[test]
fn a_dead_probe_or_an_unreadable_light_dims_nothing() {
    type Setup = fn(&Rig);
    let cases: [(&str, Setup); 6] = [
        ("no probe", |r| vwc(r, None)),
        ("dead probe", |r| vwc(r, Some(0.2))),
        ("not asked for", |r| {
            r.edit(|x| x.climate.dry_dim_enabled = false)
        }),
        ("kill switch", |r| r.edit(|x| x.watering_enabled = false)),
        ("dark", |r| {
            r.edit(|x| (x.lights_on_hour, x.lights_off_hour) = (18.0, 6.0))
        }),
        ("light offline", |r| r.hw.set(DIMMER, "unavailable")),
    ];
    for (what, setup) in cases {
        let r = dry_rig();
        setup(&r);
        passes(&r, 60);
        assert_eq!(r.hw.calls(), Vec::<String>::new(), "{what}");
    }
}

#[test]
fn what_shadow_sent_is_sent_for_real_once_live() {
    let r = rig();
    r.hw.lock().shadow = true;
    r.hw.set(CO2, "700");
    passes(&r, 5);
    assert_eq!(r.hw.count(&format!("on {GAS}")), 0);
    let n = r.hw.count(&format!("light {LIGHT}"));
    r.hw.lock().shadow = false;
    passes(&r, 1);
    assert!(r.hw.count(&format!("light {LIGHT}")) > n);
}

#[test]
fn a_manual_command_is_shown_only_once_taken() {
    let r = rig();
    r.hw.fault(EXHAUST, Fault::Errors);
    command(&r, json!({"exhaust_fan_pct": 70})).unwrap_err();
    assert_ne!(r.get().env.exhaust_fan_pct, 70);
    assert!(
        command(&r, json!({"ac_mode": "boil"}))
            .unwrap_err()
            .contains("unknown AC mode")
    );
    assert!(
        command(&r, json!({"ac_mode": "cool", "ac_setpoint_c": 60.0}))
            .unwrap_err()
            .contains("10 to 35")
    );
    command(&r, json!({"ac_mode": "cool", "ac_setpoint_c": 22.0})).unwrap();
    assert_eq!(r.hw.state(AC), "cool");
}

/// The climate loop behind the controller. Heating, injecting and drying, with the lights dimmed.
fn working(what: &str) -> (Rig, Controller) {
    let r = rig();
    r.edit(|x| {
        x.hardware.other_controller_switch_entity = Some(OTHER.into());
        x.watering_enabled = false;
    });
    r.hw.set(OTHER, "off");
    r.store
        .set_control_mode(&r.room, ControlMode::Live, "test")
        .unwrap();
    let hw: Arc<Fake> = r.hw.clone();
    let clock: Arc<dyn Clock> = r.clock.clone();
    let ctl = Controller::with_clock(r.store.clone(), hw, clock);
    r.hw.set(TEMP, "16");
    r.hw.set(RH, "35");
    r.hw.set(CO2, "700");
    for _ in 0..20 {
        run(ctl.tick_all_rooms(1.0)).unwrap();
        r.advance(15);
        if r.hw.is_on(GAS) && r.hw.state(AC) == "heat" && r.hw.is_on(MIST) {
            return (r, ctl);
        }
    }
    panic!("{what}: the climate never ran: {:?}", r.hw.calls());
}

const OTHER: &str = "switch.demo_other_controller";

#[test]
fn a_room_that_is_let_go_keeps_no_heat_no_gas_and_no_mist() {
    for what in [
        "inactive",
        "shadow",
        "disabled",
        "other controller",
        "bad hours",
    ] {
        let (r, ctl) = working(what);
        match what {
            "inactive" => r.edit(|x| x.active = false),
            "disabled" => r.edit(|x| x.climate.enabled = false),
            "other controller" => r.hw.set(OTHER, "on"),
            "bad hours" => r.edit(|x| (x.lights_on_hour, x.lights_off_hour) = (3.0, 3.0)),
            _ => {
                run(ctl.set_control_mode(&r.room, ControlMode::Shadow, "")).unwrap();
            }
        }
        run(ctl.tick_all_rooms(1.0)).unwrap();
        if what == "bad hours" {
            // Its climate is still run, only its lights and gas are not known to be wanted.
            r.advance(400);
            run(ctl.tick_all_rooms(1.0)).unwrap();
            assert!(!r.hw.is_on(GAS), "{what}");
            assert_eq!(r.hw.state(AC), "heat", "{what}");
            continue;
        }
        assert!(!r.hw.is_on(GAS), "{what}");
        assert_eq!(r.hw.state(AC), "fan_only", "{what}");
        assert!(!r.hw.is_on(MIST), "{what}");
        assert!(!r.get().env.co2_injecting, "{what}");
        // In shadow the room shows what it would do.
        let shadow = r.get().control_mode == ControlMode::Shadow;
        assert!(shadow || !r.get().env.humidifier_on, "{what}");
        let n = r.hw.calls().len();
        for _ in 0..60 {
            r.advance(60);
            run(ctl.tick_all_rooms(1.0)).unwrap();
        }
        assert_eq!(r.hw.calls().len(), n, "{what}: once, and then nothing");
    }
}

#[test]
fn heat_that_does_not_go_off_is_told_and_sent_until_it_does() {
    for what in ["shadow", "inactive"] {
        let (r, ctl) = working(what);
        r.hw.fault(AC, Fault::Errors);
        if what == "shadow" {
            run(ctl.set_control_mode(&r.room, ControlMode::Shadow, "")).unwrap();
        } else {
            r.edit(|x| x.active = false);
        }
        for _ in 0..5 {
            r.advance(60);
            run(ctl.tick_all_rooms(1.0)).unwrap();
        }
        assert_eq!(r.hw.state(AC), "heat", "{what}");
        if what == "shadow" {
            assert!(r.codes().contains(&"CLIMATE".to_string()), "{what}");
        }
        assert!(r.hw.calls().iter().filter(|c| c.contains(AC)).count() < 40);
        r.hw.mend();
        for _ in 0..5 {
            r.advance(60);
            run(ctl.tick_all_rooms(1.0)).unwrap();
        }
        assert_eq!(r.hw.state(AC), "fan_only", "{what}");
        assert!(!r.codes().contains(&"CLIMATE".to_string()), "{what}");
    }
}

#[test]
fn a_room_that_is_let_go_shuts_a_gas_valve_that_hangs_as_soon_as_it_can() {
    let (r, ctl) = working("hangs");
    r.hw.fault(GAS, Fault::WontClose);
    run(ctl.set_control_mode(&r.room, ControlMode::Shadow, "")).unwrap();
    assert!(r.hw.is_on(GAS));
    for _ in 0..5 {
        r.advance(60);
        run(ctl.tick_all_rooms(1.0)).unwrap();
    }
    assert!(r.codes().contains(&"CO2-VALVE".to_string()) || !r.codes().is_empty());
    r.hw.mend();
    for _ in 0..5 {
        r.advance(60);
        run(ctl.tick_all_rooms(1.0)).unwrap();
    }
    assert!(!r.hw.is_on(GAS));
}

/// Starts `second` after `n` polls of `first`, and runs both to their end in turns.
fn beside<A>(
    n: usize,
    first: impl Future<Output = A>,
    second: impl Future<Output = anyhow::Result<()>>,
) -> anyhow::Result<()> {
    let mut second = std::pin::pin!(second);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let (mut polls, mut done) = (0, None);
    drive(first, || {
        polls += 1;
        if polls >= n
            && done.is_none()
            && let std::task::Poll::Ready(v) = second.as_mut().poll(&mut cx)
        {
            done = Some(v);
        }
    });
    done.unwrap_or_else(|| run(second))
}

fn gas_command(on: bool) -> ManualClimateCommand {
    serde_json::from_value(json!({"co2_injecting": on})).unwrap()
}

#[test]
fn a_valve_opened_by_hand_during_a_climate_step_is_not_forgotten() {
    for n in 0..60 {
        let r = rig();
        // The room wants no gas, and its humidifier has to go off: a step with writes to wait for.
        r.hw.set(RH, "40");
        passes(&r, 12);
        assert_eq!(r.hw.state(MIST), "on");
        r.hw.set(RH, "75");
        r.advance(600);
        let (mut stepped, mut asked) = (r.get(), r.get());
        let now = r.clock.now();
        let cmd = gas_command(true);
        let step = climate::tick_room_climate(&r.store, &*r.hw, &*r.clock, &mut stepped, now, 1.0);
        let by_hand =
            climate::apply_manual_climate_command(&r.store, &*r.hw, &*r.clock, &mut asked, &cmd);
        let answer = beside(n, step, by_hand);
        if r.hw.is_on(GAS) {
            assert!(
                runtime(&r)["co2"].is_object(),
                "after {n}: open, unrecorded"
            );
            r.edit(|x| x.climate.enabled = false);
            r.advance(400);
            enforce(&r);
            assert!(!r.hw.is_on(GAS), "after {n}: open past its longest run");
        } else {
            assert!(answer.is_err(), "after {n}: it never stayed open");
        }
    }
}

#[test]
fn a_command_by_hand_does_not_undo_what_a_climate_step_wrote_down() {
    for on in [true, false] {
        let mut stopped = 0;
        for n in 0..60 {
            let r = rig();
            r.hw.set(RH, "40");
            passes(&r, 12);
            r.hw.set(RH, "75");
            r.advance(600);
            if !on {
                command(&r, json!({"co2_injecting": true})).unwrap();
            }
            let (mut stepped, mut asked) = (r.get(), r.get());
            let now = r.clock.now();
            let cmd = gas_command(on);
            let by_hand = climate::apply_manual_climate_command(
                &r.store, &*r.hw, &*r.clock, &mut asked, &cmd,
            );
            let step =
                climate::tick_room_climate(&r.store, &*r.hw, &*r.clock, &mut stepped, now, 1.0);
            let _ = beside(n, step, by_hand);
            if r.hw.count(&format!("off {MIST}")) > 0 {
                stopped += 1;
                let w = &runtime(&r)["writes"][MIST];
                assert!(
                    !w.to_string().contains("\"on\":true"),
                    "on={on} after {n}: {w}"
                );
            }
        }
        assert!(stopped > 0, "the step never had anything to write");
    }
}
