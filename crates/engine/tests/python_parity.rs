//! This engine against the live Python one: a small set of its answers, kept in `fixtures`, so the
//! proof needs no Python. The large run, with any seed, is `scripts/parity/README.md`.

use std::io::{BufRead, BufReader};

mod replay;

use replay::{EXCEPTIONS, Replay};

const FIXTURE: &[u8] = include_bytes!("fixtures/python_engine.jsonl.gz");

fn cases() -> Vec<String> {
    BufReader::new(flate2::read::GzDecoder::new(FIXTURE))
        .lines()
        .collect::<Result<_, _>>()
        .expect("the fixture unpacks")
}

#[test]
fn every_answer_is_the_live_engines() {
    let mut r = Replay::default();
    for line in cases() {
        r.line(&line);
    }
    assert!(r.wrong.is_empty(), "{:?}\n{}", r.wrong, r.shown.join("\n"));
}

/// The fixture must keep reaching every function, every rule in every phase it can fire in, and
/// every exception: a set that shrank to nothing would pass too.
#[test]
fn the_cases_reach_everything() {
    let mut r = Replay::default();
    let cases = cases();
    for line in &cases {
        r.line(line);
    }
    for name in [
        "validate_params",
        "ec_pid",
        "ec_adjust",
        "settled_reading",
        "p1_stall_rewater",
        "detect_vmax",
        "pick_sibling",
        "feed_grace_ok",
        "cross_zone_outliers",
        "zone_safety_status",
        "system_safety_status",
        "zone_status_label",
        "to_litres",
        "reconcile",
        "zone_demand_lph",
        "capacity_ok",
        "worst_case_lph",
        "order",
        "raw_seconds",
        "valid_cap",
        "shot_seconds",
        "to_canonical",
        "photoperiod",
        "timer_validate",
        "timer_project",
        "fuse_probes",
        "usable_reading",
        "runoff",
        "runoff_load",
        "bounds",
        "defaults",
        "profiles",
        "codes",
    ] {
        let least = match name {
            "defaults" | "profiles" | "codes" => 1,
            "runoff" => 6,
            _ => 60,
        };
        assert!(
            r.count.get(name).is_some_and(|n| *n >= least),
            "{name}: {:?}",
            r.count.get(name)
        );
    }
    assert!(r.count["zone"] >= 1000, "{:?}", r.count["zone"]);
    for rule in [
        "P0 idle",
        "P0 p0_ec_flush",
        "P0 flush_high_ec",
        "P0 block_high_ec",
        "P0 hold_high_ec",
        "P0 block_daily_cap",
        "P1 p1_ramp",
        "P1 p1_extra",
        "P1 hold_backed_up",
        "P1 min_daily",
        "P1 watchdog",
        "P1 block_daily_cap",
        "P2 p2_topup",
        "P2 p2_dilute",
        "P2 p2_rescue",
        "P2 p2_timed",
        "P2 watchdog",
        "P2 min_daily",
        "P2 block_daily_cap",
        "P3 p3_emergency",
        "P3 p3_hold",
        "P3 min_daily",
        "P3 idle",
    ] {
        assert!(r.rules.contains_key(rule), "no case ends in {rule}");
    }
    for text in [
        "lights-off -> P3",
        "lights-on -> P0",
        "missed light edge",
        "new grow-day -> P0 (reset)",
        "timed P2 end",
        "P0 emergency bypass",
        "P0 dryback done",
        "P0 stalled",
        "P0 timeout",
        "P1 max shots",
        "P1 stalled at",
        "P1 extra shots",
        "with the daily budget spent",
        "raised the settled reading",
        "raised the peak",
        "predictive P3",
        "P2 flush to EC target",
        "SKIP timed P2 shot",
        "over the daily budget",
        "EC unknown",
        "feed EC unknown",
        "table not draining",
        "feed not dilutive",
    ] {
        assert!(
            cases.iter().any(|c| c.contains(text)),
            "no case says {text:?}"
        );
    }
    for (id, _) in EXCEPTIONS {
        let mark = format!("\"x\":\"{id}\"");
        assert!(
            cases.iter().any(|c| c.contains(&mark)),
            "no case for the exception {id}"
        );
    }
}

/// The comparison itself: an answer off by its last bit, a changed word or an unlisted exception
/// does not pass.
#[test]
fn a_wrong_answer_is_noticed() {
    let cases = cases();
    let find = |name: &str| {
        let head = format!("{{\"f\":\"{name}\"");
        cases.iter().find(|c| c.starts_with(&head)).expect(name)
    };
    let wrong = |line: &str| {
        let mut r = Replay::default();
        r.line(&cases[0]);
        r.line(line);
        r.wrong.values().sum::<usize>()
    };
    let bounds = r#"{"f":"bounds","i":[4.0,10.1,2.0],"o":[161.6,20.0,900.0]}"#;
    assert_eq!(wrong(bounds), 0);
    assert_eq!(wrong(&bounds.replace("161.6", "161.60000000000002")), 1);
    let zone = find("zone");
    assert_eq!(wrong(zone), 0);
    for (a, b) in [
        ("\"d\":[\"P", "\"d\":[\"Q"),
        ("\"rule\":\"", "\"rule\":\"x"),
        ("\"n\":", "\"n\":1"),
    ] {
        assert!(zone.contains(a));
        assert_eq!(wrong(&zone.replacen(a, b, 1)), 1, "{a} -> {b}");
    }
    let odd = bounds.replace("}", ",\"x\":\"because\"}");
    assert!(std::panic::catch_unwind(|| Replay::default().line(&odd)).is_err());
}
