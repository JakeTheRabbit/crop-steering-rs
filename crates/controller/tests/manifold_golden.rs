//! The Python controller's own record of every dosing refusal (dose_guards_golden.json: its result,
//! history, device calls, alert codes and pH block), replayed against this controller.
mod fake;

use crop_steering_controller::manifold;
use fake::*;
use serde_json::Value;

/// Python cases with nothing to replay here, and why.
const NOT_HERE: [(&str, &str); 5] = [
    ("dose/ml_text", "a dose is a number by type"),
    ("dose/ml_bool", "a dose is a number by type"),
    (
        "batch/recipe_unknown_pump",
        "a recipe is the pumps' own roles, so it can't name one that is not set up",
    ),
    (
        "batch/recipe_ml_dead",
        "recipe amounts are stored numbers, not entities",
    ),
    (
        "ph/duplicate",
        "another controller in the room is the room gate's to refuse",
    ),
];

/// Python's names for the same things.
fn python(s: &str) -> String {
    s.replace("demo_hold", "tank_hold").replace("demo_", "")
}

fn words(want: &str) -> String {
    // The runner's step name, which this controller does not say.
    want.replace("stopped: dose: ", "")
}

/// What was set and pressed on the dosing pumps, in order.
fn pump_calls(want: &Value) -> Vec<String> {
    let calls = want["calls"].as_array().unwrap();
    calls
        .iter()
        .filter_map(|c| {
            let entity = c[2]
                .as_str()?
                .replace("input_number.", "number.")
                .replace("script.", "button.");
            match (c[0].as_str()?, c[3].as_f64()) {
                ("number" | "input_number", Some(v)) => Some(format!("set {entity} {v}")),
                ("button" | "script", _) => Some(format!("press {entity}")),
                _ => None,
            }
        })
        .collect()
}

fn rig(name: &str) -> Rig {
    let r = Rig::new();
    r.edit(|x| {
        x.manifold.recirc_premix_s = 120;
        x.manifold.stabilize_between_pumps_s = 120;
        x.manifold.recirc_postmix_s = 300;
        x.manifold.mix_min_watts = 200.0;
        x.manifold.ph_watch_enabled = name.starts_with("ph/");
        x.manifold.ph_mix_min = 5.0;
        x.manifold.ph_dose_s = 5.0;
        x.manifold.ph_daily_max = 3;
        x.manifold.max_ph_attempts = 2;
        x.manifold_state.tank_last_filled = Some(t0() - chrono::Duration::hours(3));
    });
    if name.starts_with("batch/") {
        // Python gives a whole recipe to any refill. Here only a tank that was near empty gets one.
        r.hw.lock().tank_pct = 12.0;
    }
    r.pump("balance", |p| p.batch_ml = 300.0);
    r.pump("bloom", |p| {
        p.batch_ml = 150.0;
        p.setup.restore_volume = false;
    });
    r.pump("core", |p| p.batch_ml = 0.0);
    r
}

fn set_up(r: &Rig, name: &str) {
    let latch = |day: Option<&str>, doses: u32, why: Option<&str>, age_h: i64| {
        let mut book = ledger(r);
        book.ph.day = day.map(Into::into);
        book.ph.doses = doses;
        book.ph.latch = why.map(Into::into);
        book.ph.latch_fill = Some(t0() - chrono::Duration::hours(age_h));
        r.store
            .put_runtime_state(&format!("dosing:{}", r.room), &book)
            .unwrap();
    };
    let moves =
        |pump: &'static str, by: f64| r.hw.lock().dosers.get_mut(pump).unwrap().ph_move = Some(by);
    if name.starts_with("ph/") {
        r.hw.set(PH, "5.6");
        r.pump("balance", |p| p.recipe_role = Some("ph_up".into()));
    }
    match name.split_once('/').unwrap().1 {
        "uncalibrated_zero" => r.hw.set(&flow_of("balance"), "0"),
        "uncalibrated_missing" => r.pump("balance", |p| {
            p.setup.flow_entity = Some("number.not_there".into())
        }),
        "too_long" => r.hw.set(&flow_of("balance"), "1"),
        "already_dosing" | "dose_refused" => r.hw.set(&dosing_of("balance"), "on"),
        "dosing_unreadable" => r.hw.set(&dosing_of("balance"), "unavailable"),
        "by_hand" => r.hw.set(&power_of("balance"), "on"),
        "fault" => r.edit(|x| x.hardware_fault_latch = Some("valve stuck".into())),
        "hold_on" => r.hw.set(HOLD, "on"),
        "hold_dead" => r.hw.set(HOLD, "unavailable"),
        "full_dead" => r.hw.set(FULL, "unavailable"),
        "mix_power_no_sensor" => r.edit(|x| x.hardware.pump_power_sensor_entity = None),
        "no_mix_pump" => r.edit(|x| x.hardware.pump_entity = None),
        "recipe_over_max" => r.pump("bloom", |p| p.batch_ml = 5000.0),
        "recipe_uncalibrated" => r.hw.set(&flow_of("bloom"), "0"),
        "recipe_too_long" => r.hw.set(&flow_of("balance"), "0.2"),
        "recipe_skips_zero_never_reads_its_flow" => {
            r.pump("bloom", |p| p.batch_ml = 0.0);
            r.hw.set(&flow_of("bloom"), "0");
        }
        "no_role" => r.pump("balance", |p| p.recipe_role = Some("balance".into())),
        "uncalibrated" => r.hw.set(&flow_of("balance"), "0"),
        "mixing" => r.hw.set(PUMP, "on"),
        "daily_used" => latch(Some("2026-03-02"), 3, None, 3),
        "dose_under_1_ml" => r.pump("balance", |p| p.setup.max_ml = Some(0.0)),
        "latched" => latch(None, 0, Some("a dose did not move the pH"), 3),
        "latched_fill_unavailable" => {
            latch(None, 0, Some("a dose did not move the pH"), 3);
            r.edit(|x| x.manifold_state.tank_last_filled = None);
        }
        "latched_then_filled" => {
            latch(None, 0, Some("a dose did not move the pH"), 30);
            moves("balance", 0.3);
        }
        "ok" if name.starts_with("ph/") => moves("balance", 0.3),
        "down" => {
            r.hw.set(PH, "6.9");
            r.hw.set(&volume_of("core"), "0");
            r.pump("core", |p| p.recipe_role = Some("ph_down".into()));
            moves("core", -0.6);
        }
        "ok" | "amount_zero" | "amount_over" | "ml_nan" => {}
        other => panic!("{other} is not set up"),
    }
}

#[test]
fn every_python_refusal_is_the_same_here() {
    let golden: Value = serde_json::from_str(include_str!("dose_guards_golden.json")).unwrap();
    let mut replayed = 0;
    for (name, want) in golden.as_object().unwrap() {
        if NOT_HERE.iter().any(|(n, _)| n == name) {
            continue;
        }
        let r = rig(name);
        set_up(&r, name);
        let before = r.hw.calls().len();
        let mut result = Ok(());
        if name.starts_with("dose/") {
            let ml = match name.as_str() {
                "dose/amount_zero" => 0.0,
                "dose/amount_over" => 5000.0,
                "dose/too_long" => 1500.0,
                "dose/ml_nan" => f64::NAN,
                _ => 50.0,
            };
            result = dose(&r, "balance", ml);
        } else if name.starts_with("batch/") {
            result = seq(&r, "batch_refill", false);
        } else {
            for _ in 0..7 {
                r.advance(60);
                run(manifold::service_ph(&r.store, &*r.hw, &*r.clock, &r.room)).unwrap();
            }
        }
        let calls = r.hw.calls().split_off(before);
        if name.starts_with("ph/") {
            // Python's history of the correction, and the day's count, lock and words.
            let ph = ledger(&r).ph;
            let gave = want["history"].as_array().unwrap().len();
            assert_eq!(ledger(&r).doses.len(), gave, "{name}");
            if let Some(block) = want["ph"].as_object() {
                assert_eq!(
                    u64::from(ph.doses),
                    block["doses"].as_u64().unwrap(),
                    "{name}"
                );
                assert_eq!(
                    ph.latch.is_some(),
                    !block["latch"].is_null(),
                    "{name}: {:?}",
                    ph.latch
                );
                let told: Vec<_> = block["told"]
                    .as_object()
                    .map(|t| t.keys().cloned().collect())
                    .unwrap_or_default();
                let ours: Vec<_> = ph
                    .told
                    .iter()
                    .map(|t| t.split_once(' ').unwrap().1.to_string())
                    .collect();
                assert_eq!(ours, told, "{name}");
            } else {
                assert_eq!(calls, Vec::<String>::new(), "{name}: Python did nothing");
            }
        } else {
            let want = words(want["result"].as_str().unwrap());
            match result {
                Ok(()) => assert_eq!("finished", want, "{name}"),
                Err(e) => assert_eq!(python(&e), want, "{name}"),
            }
        }
        // Refused by Python: nothing at all moves. Otherwise the same volumes, presses and put-backs.
        let refused = want["calls"].as_array().unwrap().is_empty();
        if refused {
            assert_eq!(calls, Vec::<String>::new(), "{name}");
        }
        let ours: Vec<_> = calls
            .iter()
            .filter(|c| c.starts_with("set ") || c.starts_with("press "))
            .map(|c| python(c).replace("core", "acid"))
            .collect();
        assert_eq!(ours, pump_calls(want), "{name}");
        let codes: Vec<_> = want["codes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        for c in &codes {
            assert!(
                r.codes().contains(&c.to_string()),
                "{name}: {codes:?} not in {:?}",
                r.codes()
            );
        }
        assert_eq!(r.records(), 0, "{name}");
        replayed += 1;
    }
    println!(
        "{replayed} of {} replayed",
        golden.as_object().unwrap().len()
    );
    assert_eq!(replayed + NOT_HERE.len(), golden.as_object().unwrap().len());
}
