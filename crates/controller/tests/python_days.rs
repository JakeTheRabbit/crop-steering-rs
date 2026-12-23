//! The same scripted days through this controller and the live Python one (python_parity/dump_days.py).
mod harness;

use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use crop_steering_engine::Phase;
use harness::*;
use serde_json::Value;
use std::collections::BTreeMap;

/// How far a time may lie from Python's.
const SLACK: Duration = Duration::seconds(2);

fn when(v: &Value) -> DateTime<Utc> {
    v.as_str()
        .unwrap()
        .parse::<NaiveDateTime>()
        .unwrap()
        .and_utc()
}

#[derive(Debug, Clone, PartialEq)]
struct Shot {
    at: DateTime<Utc>,
    zone: u32,
    kind: String,
    /// The valve really stood open this long.
    seconds: i64,
}

fn python_shots(day: &Value) -> Vec<Shot> {
    let rows = day["shots"].as_array().unwrap();
    rows.iter()
        .map(|s| Shot {
            at: when(&s[0]),
            zone: s[1].as_u64().unwrap() as u32,
            kind: s[2].as_str().unwrap().into(),
            seconds: s[3].as_i64().unwrap(),
        })
        .collect()
}

fn own_shots(sim: &Sim) -> Vec<Shot> {
    let writes = sim.s().writes.clone();
    let mut kinds = sim.shots().into_iter();
    let mut out: Vec<Shot> = Vec::new();
    for (at, what) in writes {
        if let Some(zone) = what.strip_prefix("on switch.demo_valve_") {
            let kind = kinds.next().unwrap().kind;
            out.push(Shot {
                at,
                zone: zone.parse().unwrap(),
                kind,
                seconds: 0,
            });
        } else if what.starts_with("off switch.demo_valve_") {
            let last = out.last_mut().unwrap();
            last.seconds = (at - last.at).num_seconds();
        }
    }
    out
}

async fn same_day(text: &str) {
    let day: Value = serde_json::from_str(text).unwrap();
    let slabs = day["slabs"].as_object().unwrap();
    let mut sim = Sim::starting(slabs.len() as u32, when(&day["start"]));
    sim.poll_s = day["poll_s"].as_i64().unwrap();
    sim.store
        .update_room(ROOM, |r| r.hardware.tank_level_entity = None)
        .unwrap();
    sim.store
        .set_control_mode(ROOM, crop_steering_store::models::ControlMode::Live, "test")
        .unwrap();
    for (id, slab) in slabs {
        let id: u32 = id.parse().unwrap();
        let read = |k: &str| slab[k].as_f64().unwrap();
        let mut s = sim.s();
        let own = s.slabs.get_mut(&id).unwrap();
        (own.water, own.ec, own.full) = (read("water"), read("ec"), read("full"));
        (own.dry_lit, own.dry_dark, own.uptake) =
            (read("dry_lit"), read("dry_dark"), read("uptake"));
        drop(s);
        // The settings Python worked out from Home Assistant's, as they were at the start of its day.
        sim.store
            .update_zone(ROOM, id, |z| {
                let mut p = serde_json::to_value(&z.params).unwrap();
                for (k, v) in day["params"][id.to_string()].as_object().unwrap() {
                    if p.get(k).is_some() && !v.is_null() {
                        p[k] = v.clone();
                    }
                }
                z.params = serde_json::from_value(p).unwrap();
                // Python began without a state file: in P2, never watered. (A zone new here waits from its first
                // pass, as Python's do from the moment a room is switched on.)
                z.live.phase = Phase::P2;
                z.live.phase_started_at = Some(when(&day["start"]));
            })
            .unwrap();
    }
    for e in day["events"].as_array().unwrap() {
        let entity = e[1].as_str().unwrap().to_string();
        let value = e[2].as_str().map(String::from);
        sim.s().at(when(&e[0]), move |s, _| match value.as_deref() {
            None => s.mend(&entity),
            Some("unavailable") if entity.contains("vwc") => s.kill(&entity),
            Some(v) => s.put(&entity, v),
        });
    }
    // Pass by pass, so that a phase has the time of the pass that changed it, as Python's have.
    let ids: Vec<u32> = slabs.keys().map(|k| k.parse().unwrap()).collect();
    let mut phases: BTreeMap<u32, Vec<(DateTime<Utc>, String)>> =
        ids.iter().map(|id| (*id, vec![])).collect();
    while sim.now() < when(&day["end"]) {
        let began = sim.now();
        let was: Vec<_> = ids.iter().map(|id| sim.zone(*id).live.phase).collect();
        sim.pass().await;
        for (id, was) in ids.iter().zip(was) {
            let phase = sim.zone(*id).live.phase;
            if phase != was {
                phases.get_mut(id).unwrap().push((began, phase.to_string()));
            }
        }
        sim.clock
            .set(sim.now().max(began + Duration::seconds(sim.poll_s)));
        drop(sim.s());
    }
    sim.assert_safe();
    sim.assert_counted();

    let (own, theirs) = (own_shots(&sim), python_shots(&day));
    let line = |s: &Shot| {
        format!(
            "{} z{} {} {} s",
            s.at.format("%d %H:%M:%S"),
            s.zone,
            s.kind,
            s.seconds
        )
    };
    let both = || {
        let mut out = String::from("\nhere | Python\n");
        for i in 0..own.len().max(theirs.len()) {
            let side = |v: &[Shot]| v.get(i).map_or(String::new(), line);
            out += &format!("{:<45}| {}\n", side(&own), side(&theirs));
        }
        for z in day["phases"].as_object().unwrap().keys() {
            out += &format!("z{z} here {:?}\n", phases[&z.parse().unwrap()]);
            out += &format!("z{z} Python {}\n", day["phases"][z]);
        }
        out
    };
    assert_eq!(own.len(), theirs.len(), "{}", both());
    for (a, b) in own.iter().zip(&theirs) {
        let same = a.zone == b.zone && a.kind == b.kind && (a.seconds - b.seconds).abs() <= 2;
        assert!(
            same && (a.at - b.at).abs() <= SLACK,
            "{} <> {}{}",
            line(a),
            line(b),
            both()
        );
    }
    for (id, theirs) in day["phases"].as_object().unwrap() {
        let own = &phases[&id.parse().unwrap()];
        let theirs = theirs.as_array().unwrap();
        assert_eq!(own.len(), theirs.len(), "zone {id}{}", both());
        for (a, b) in own.iter().zip(theirs) {
            assert!(
                a.1 == b[1].as_str().unwrap() && (a.0 - when(&b[0])).abs() <= SLACK,
                "{a:?} {b}{}",
                both()
            );
        }
    }
}

#[tokio::test]
async fn a_normal_day_is_pythons() {
    same_day(include_str!("python_parity/normal.json")).await;
}

#[tokio::test]
async fn a_day_whose_ramp_stalls_is_pythons() {
    same_day(include_str!("python_parity/stalled_p1.json")).await;
}

#[tokio::test]
async fn a_day_of_high_ec_is_pythons() {
    same_day(include_str!("python_parity/high_ec.json")).await;
}

#[tokio::test]
async fn a_day_with_dead_probes_is_pythons() {
    same_day(include_str!("python_parity/dead_probe.json")).await;
}

#[tokio::test]
async fn a_day_with_feed_water_out_of_its_band_is_pythons() {
    same_day(include_str!("python_parity/feed_out_of_band.json")).await;
}
