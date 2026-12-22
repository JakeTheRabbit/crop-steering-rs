//! Replays `scripts/parity/oracle.py`'s cases: the same inputs through this engine, and every answer
//! compared with the reference Python engine's, to the last bit of every number and every character
//! of every text.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use crop_steering_engine as engine;
use engine::*;
use serde_json::{Map, Value, json};

/// Where this engine answers differently from Python on purpose. Such a case carries its name in
/// "x", and its expected answer is the one described here, not Python's.
pub const EXCEPTIONS: &[(&str, &str)] = &[
    (
        "vmax-nan",
        "detect_vmax: a reading that is not a number is no reading, as None is; Python lets it into the maximum",
    ),
    (
        "flow-not-finite",
        "to_litres and reconcile: a volume that is not a number is no meter reading; Python answers `ok` for a NaN",
    ),
    (
        "no-size-no-seconds",
        "raw_seconds: no size, substrate or flow gives no run time; Python leaves that check to its caller",
    ),
    (
        "bare-c-f",
        "to_canonical: a temperature in `C` or `F` without the degree sign is read as what it says; Python reads 50 F as 50 degrees C",
    ),
    (
        "unit-not-finite",
        "to_canonical: a reading that is not finite is never recognised; Python passes NaN on",
    ),
    (
        "unusable-lights",
        "photoperiod: lights hours that cannot be used are lights off, so only a rescue can water; Python's shell swaps in other hours first",
    ),
    (
        "repeated-hour",
        "timer_project: a range that begins or ends in the hour a clock change repeats still gives each slot to exactly one range; Python can give it to two or none",
    ),
];

/// What the Rust structs carry that Python's answers do not, none of it a decision: the `summary`
/// sentence of a waiting condition, `UnitConversion::reason`, `PhotoperiodState::entity_disagrees`,
/// `ZoneFusion::unchanged_s`, `OutlierWarning`'s numbers. Python's always-empty `ec_max` and `ec_now`
/// are not carried.
#[derive(Default)]
pub struct Replay {
    params: Map<String, Value>,
    snapshot: Map<String, Value>,
    /// Cases replayed, by function and, for `zone`, by phase and rule.
    pub count: BTreeMap<String, usize>,
    pub rules: BTreeMap<String, usize>,
    pub wrong: BTreeMap<String, usize>,
    /// The first few mismatches of each function.
    pub shown: Vec<String>,
}

// ---------------------------------------------------------------- values
fn f(v: &Value) -> f64 {
    match v.as_str() {
        Some("nan") => f64::NAN,
        Some("inf") => f64::INFINITY,
        Some("-inf") => f64::NEG_INFINITY,
        _ => v.as_f64().unwrap_or_else(|| panic!("not a number: {v}")),
    }
}

fn of(v: &Value) -> Option<f64> {
    (!v.is_null()).then(|| f(v))
}

fn fs(v: &Value) -> Vec<f64> {
    list(v).iter().map(f).collect()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a text: {v}"))
}

fn whole(v: &Value) -> u32 {
    v.as_u64()
        .and_then(|n| n.try_into().ok())
        .unwrap_or_else(|| panic!("not a count: {v}"))
}

fn yes(v: &Value) -> bool {
    v.as_bool().unwrap_or_else(|| panic!("not a flag: {v}"))
}

fn rows(v: &Value) -> Vec<(f64, f64)> {
    list(v).iter().map(|x| (f(&x[0]), f(&x[1]))).collect()
}

fn typed<T: serde::de::DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"))
}

fn n(v: f64) -> Value {
    if v.is_nan() {
        json!("nan")
    } else if v.is_infinite() {
        json!(if v > 0.0 { "inf" } else { "-inf" })
    } else {
        json!(v)
    }
}

fn on(v: Option<f64>) -> Value {
    v.map_or(Value::Null, n)
}

/// The same value: numbers to the bit, an absent field the same as a null one.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x.as_f64().map(f64::to_bits) == y.as_f64().map(f64::to_bits)
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (Value::Object(x), Value::Object(y)) => x.keys().chain(y.keys()).all(|k| {
            same(
                x.get(k).unwrap_or(&Value::Null),
                y.get(k).unwrap_or(&Value::Null),
            )
        }),
        _ => a == b,
    }
}

// ---------------------------------------------------------------- zones
macro_rules! fields {
    ($to:expr, $from:expr; $($read:ident: $($name:ident)*;)*) => {
        $($( $to.$name = $read(&$from[stringify!($name)]); )*)*
    };
}

fn params(v: &Map<String, Value>) -> ZoneParams {
    let mut p = ZoneParams::default();
    fields!(p, v;
        f: p1_target p2_threshold p2_shot_size p1_initial p1_incr p1_time_between_min dryback_target
           p0_max_wait_min ec_target_p0 ec_target_p1 ec_target_p2 p3_emergency_floor p3_emergency_shot
           max_daily_volume field_capacity max_ec watchdog_hours p2_min_interval_min min_daily_volume
           drown_ceiling min_floor_finish_h p1_rise_pts p1_stall_band p0_additional_dryback
           p2_time_between_min ec_settle_min p0_ec_flush_ratio p0_ec_flush_shot p0_min_wait_min
           ec_flush_target p2_dilute_ratio p2_timed_interval_min p2_timed_shot_size p2_timed_first_h
           p2_end_h_before_off;
        of: p3_time_between_min p3_dryback_target;
        whole: p1_max_shots p1_min_shots p1_max_extra_shots p1_stall_shots;
        yes: stacking_on p3_hold p0_stall_exit;
        rows: ec_adjust_up ec_adjust_down;
        typed: p2_mode;
    );
    p
}

fn snapshot(v: &Map<String, Value>) -> ZoneSnapshot {
    let mut s = ZoneSnapshot::default();
    fields!(s, v;
        f: vwc peak_vwc dryback_pct dryback_rate phase_minutes minutes_since_shot daily_vol
           hours_to_lights_on hours_to_lights_off uptime_min;
        of: ec ec_smooth feed_ec ec_settled hours_since_lights_on p1_peak_before_shot vwc_settled
            p1_settled_before_shot p1_expected_rise;
        whole: shot_count p1_extra_shots p1_flat_shots;
        yes: lights_on lights_just_on new_grow_day steering_held backed_up p1_reached
             p1_probe_suspect ec_flushing;
        typed: phase;
    );
    s
}

fn over(base: &Map<String, Value>, change: &Value) -> Map<String, Value> {
    let mut all = base.clone();
    for (k, v) in change.as_object().expect("changes") {
        assert!(all.contains_key(k), "{k}: not a field of the base case");
        all.insert(k.clone(), v.clone());
    }
    all
}

fn waiting(i: &WaitingCondition) -> Value {
    json!({
        "rule": i.rule, "shot": i.shot, "to": i.to, "metric": i.metric, "op": i.op,
        "value": on(i.value), "now": on(i.now), "in_min": on(i.in_min), "shots_left": i.shots_left,
        "dryback": on(i.dryback), "peak": on(i.peak), "rise_min": on(i.rise_min), "size": on(i.size),
        "ceiling": on(i.ceiling), "timed_end": i.timed_end.then_some(true),
    })
}

fn zone(s: &ZoneSnapshot, p: &ZoneParams) -> Value {
    let d = decide::decide(s, p);
    let (rise, need) = decide::p1_rise(s, p);
    json!({
        "d": [d.phase, n(d.p2_threshold), d.fire, n(d.size_pct), d.reason.text, d.reason.kind, d.reason.cap_exempt],
        "n": n(next_shot_size(s, p)),
        "w": waiting_for(s, p).iter().map(waiting).collect::<Vec<_>>(),
        "m": [on(rise), n(need), json!(decide::p1_stall(s, p)), json!(decide::p0_stalled(s, p)),
              n(decide::floor_share(s, p)), on(decide::ec_flush_goal(s, p)), on(decide::p3_hold_level(s, p))],
    })
}

// ---------------------------------------------------------------- one function at a time
fn utc(v: &Value) -> DateTime<Utc> {
    DateTime::from_timestamp_micros(v.as_i64().expect("micros")).expect("time")
}

fn lights(v: &Value) -> Option<(f64, f64)> {
    (!v.is_null()).then(|| (f(&v[0]), f(&v[1])))
}

fn program(v: &Value) -> TimerProgram {
    TimerProgram {
        id: text(&v["id"]).into(),
        room_id: "demo".into(),
        name: "demo".into(),
        kind: typed(&v["type"]),
        zones: typed(&v["zones"]),
        duration_s: f(&v["duration_s"]),
        active: yes(&v["active"]),
        window: typed(&v["window"]),
        sync_time: typed(&v["sync_time"]),
        interval_min: of(&v["interval_min"]),
        frequency_per_day: typed(&v["frequency_per_day"]),
        start_at: typed(&v["start_at"]),
    }
}

fn spans(v: &Value) -> Vec<runoff::Pair> {
    list(v).iter().map(|x| [f(&x[0]), f(&x[1])]).collect()
}

fn fused(i: &Value) -> Value {
    let kinds = &i[7];
    let readings: Vec<TimedReading> = list(&i[0])
        .iter()
        .map(|x| TimedReading {
            entity_id: text(&x[0]).into(),
            value: of(&x[1]),
            reported_age_s: of(&x[2]),
            changed_age_s: None,
            ec_type: kinds.get(text(&x[0])).map_or(EcType::Unknown, typed),
        })
        .collect();
    let mut offsets: BTreeMap<String, f64> = i[1]
        .as_object()
        .expect("offsets")
        .iter()
        .map(|(k, v)| (k.clone(), f(v)))
        .collect();
    let rules = FusionRules {
        lo: f(&i[2]),
        hi: f(&i[3]),
        stale_s: f(&i[4]),
        far: (!i[6].is_null()).then(|| (f(&i[6][0]), f(&i[6][1]))),
    };
    let z = fuse_zone(&readings, &mut offsets, &rules, typed(&i[5]));
    json!([
        on(z.value),
        z.probes,
        z.used,
        z.excluded,
        on(z.spread),
        z.steered_by,
        z.ec_type,
        z.quality,
        offsets
    ])
}

fn day_json(d: &runoff::RunoffDay) -> Value {
    serde_json::to_value(d).expect("day")
}

/// R squared as Python has it when the two are the same but for rounding. It is the one figure Python
/// makes with `x ** 2`, which is the C library's `pow` and rounds one square in two thousand
/// differently on Windows than on Linux. It is shown to people and steers nothing.
fn square_rounding(got: &mut Value, want: &Value) {
    if let (Some(a), Some(b)) = (got["r2"].as_f64(), want["r2"].as_f64())
        && (a - b).abs() <= 1e-14
    {
        got["r2"] = want["r2"].clone();
    }
}

/// Every step the controller takes on a sump's records; returns the first that differs.
fn runoff_steps(i: &Value) -> Result<(), String> {
    let step = |name: &str, got: Value, want: &Value| {
        if same(&got, want) {
            Ok(())
        } else {
            Err(format!("{name}: rust {got}\n    python {want}"))
        }
    };
    let mut st = runoff::fresh();
    st.runs = runoff::merge(&spans(&i["merge"][0]), &spans(&i["merge"][1]));
    step("merge", json!(st.runs), &i["merge"][2])?;
    for x in list(&i["shots"]) {
        runoff::add_shot(&mut st, f(&x[0]), f(&x[1]));
    }
    for (k, v) in i["on"].as_object().expect("units") {
        st.on.insert(k.clone(), spans(v));
    }
    for (t, want) in list(&i["ticks"]).iter().zip(list(&i["closed"])) {
        let closed = runoff::day_tick(&mut st, text(&t[0]), f(&t[1]), of(&t[2]));
        step(
            "day_tick",
            closed.as_ref().map_or(Value::Null, day_json),
            want,
        )?;
    }
    step(
        "closure_volume",
        on(runoff::closure_volume(&st)),
        &i["volume"],
    )?;
    let units: Vec<String> = typed(&i["units"]);
    let fit = runoff::fit(&st, &units, f(&i["fit"][0]));
    let mut shown = serde_json::to_value(&fit).expect("fit");
    if fit.is_some() {
        square_rounding(&mut shown, &i["fit"][1]);
    }
    step("fit", shown, &i["fit"][1])?;
    let e = &i["estimate"];
    let (state, attrs) = runoff::estimate(
        &st,
        &units,
        of(&e[0]),
        "closure",
        fit.as_ref(),
        f(&e[1]),
        f(&e[2]),
        e[3].as_str(),
    );
    let name = match state {
        runoff::RunoffState::Percent(pct) => n(pct),
        runoff::RunoffState::Learning => json!("learning"),
        runoff::RunoffState::Unresolvable => json!("unresolvable"),
    };
    step("estimate state", name, &e[4])?;
    let mut got = serde_json::to_value(&attrs).expect("attributes");
    // Python leaves these two out until there is a volume; here they are empty.
    for key in ["litres_per_hour", "blocks"] {
        if e[5].get(key).is_none() {
            let empty = got[key].as_array().map_or_else(
                || got[key].as_object().is_some_and(Map::is_empty),
                Vec::is_empty,
            );
            if empty {
                got[key] = Value::Null;
            }
        }
    }
    square_rounding(&mut got, &e[5]);
    step("estimate", got, &e[5])?;
    step("words", json!(runoff::words(state, &attrs)), &e[6])?;
    let w = &i["prune"];
    runoff::prune(&mut st, f(&w[0]));
    let on: BTreeMap<_, _> = st.on.iter().map(|(k, v)| (k, v.len())).collect();
    step(
        "prune",
        json!([
            w[0],
            st.runs.len(),
            st.shots.len(),
            on,
            runoff::has_data(&st)
        ]),
        w,
    )
}

fn runoff_load(i: &Value) -> Value {
    let samples = |v: &Value| -> Vec<(f64, Option<f64>)> {
        list(v).iter().map(|x| (f(&x[1]), of(&x[0]))).collect()
    };
    let raw = samples(&i[0]);
    let bridged = runoff::bridge(&raw);
    let on = |v: Option<f64>| v.is_some_and(|w| w > 20.0);
    let end = f(&i[1]);
    json!([
        bridged
            .iter()
            .map(|(t, v)| json!([v, t]))
            .collect::<Vec<_>>(),
        [
            runoff::spans(&raw, on, end),
            runoff::spans(&bridged, on, end)
        ],
        runoff::load(&i[4]),
    ])
}

fn profile(p: SubstrateProfile) -> Value {
    let q = p.numbers();
    let d = p.default_params();
    let curve = |stage| {
        let c = q.curve(stage);
        json!([
            c.peak_offset,
            c.dryback_pct,
            c.first_shot_min,
            c.p1_shot_pct,
            c.p1_gap_min,
            c.p2_shot_pct,
            [c.pore_ec.0, c.pore_ec.1]
        ])
    };
    use defaults::CurveStage::{self, Bulk, Finish, Stretch, Veg};
    let name = |s: CurveStage| match s {
        Veg => "veg",
        Stretch => "stretch",
        Bulk => "bulk",
        Finish => "finish",
    };
    let stages: BTreeMap<_, _> = ["Veg", "Transition", "Bulk", "Ripen"]
        .into_iter()
        .map(|s| (s, CurveStage::from_recipe_stage(s).map(name)))
        .collect();
    let generative: Vec<_> = [Veg, Stretch, Bulk, Finish]
        .into_iter()
        .filter(|s| s.steering() == SteeringMode::Generative)
        .map(name)
        .collect();
    json!({
        "ec_settle_min": q.ec_settle_min, "p1_rise_pts": q.p1_rise_pts,
        "p0_ec_flush_ratio": q.p0_ec_flush_ratio, "p0_ec_flush_shot": q.p0_ec_flush_shot,
        "ec_adjust_up": d.ec_adjust_up, "ec_adjust_down": d.ec_adjust_down, "fc_shift_min": q.fc_shift_min,
        "vwc": {"field_capacity": q.field_capacity, "p1_target_vwc": q.p1_target_vwc,
                "p2_vwc_threshold": q.p2_vwc_threshold, "p3_emergency_vwc_threshold": q.p3_emergency_vwc_threshold},
        "dryback": {"vegetative_dryback_target": q.vegetative_dryback_target,
                    "generative_dryback_target": q.generative_dryback_target},
        "learner": {"p2_shot_range": q.p2_shot_range, "peak_adj_range": q.peak_adj_range, "ec_step": q.ec_step,
                    "peak_step": q.peak_step, "additional_dryback_pct": q.additional_dryback_pct},
        "curve": {"veg": curve(Veg), "stretch": curve(Stretch), "bulk": curve(Bulk), "finish": curve(Finish)},
        "stage_map": stages, "generative_stages": generative,
    })
}

fn answer(name: &str, i: &Value) -> Value {
    match name {
        "ec_pid" => {
            let g = fs(&i[5]);
            let v = fs(&json!(list(i)[..5]));
            let (a, b, c) = ec_pid(v[0], v[1], v[2], v[3], v[4], (g[0], g[1], g[2]), f(&i[6]));
            json!([n(a), n(b), n(c)])
        }
        "ec_adjust" => n(ec_adjust(
            f(&i[0]),
            of(&i[1]),
            f(&i[2]),
            &rows(&i[3]),
            &rows(&i[4]),
        )),
        "settled_reading" => {
            let v: Vec<f64> = list(i).iter().map(|x| of(x).unwrap_or(f64::NAN)).collect();
            on(settled_reading(&v))
        }
        "p1_stall_rewater" => n(decide::p1_stall_rewater(
            f(&i[0]),
            f(&i[1]),
            of(&i[2]).unwrap_or(f64::NAN),
        )),
        "detect_vmax" => {
            let v: Vec<f64> = list(&i[0])
                .iter()
                .map(|x| of(x).unwrap_or(f64::NAN))
                .collect();
            let r = detect_vmax(&v, whole(&i[1]) as usize, f(&i[2]), whole(&i[3]) as usize);
            json!([on(r.vmax), n(r.confidence)])
        }
        "pick_sibling" => {
            let zones: Vec<_> = list(&i[1])
                .iter()
                .map(|x| (whole(&x[0]), f(&x[1])))
                .collect();
            json!(pick_sibling(f(&i[0]), &zones))
        }
        "feed_grace_ok" => json!(feed_grace_ok(f(&i[0]), of(&i[1]), f(&i[2]))),
        "cross_zone_outliers" => {
            let zones: Vec<_> = list(i).iter().map(|x| (whole(&x[0]), f(&x[1]))).collect();
            let out: Vec<_> = cross_zone_outliers(&zones)
                .into_iter()
                .map(|w| (w.zone_id, w.reason))
                .collect();
            json!(out)
        }
        "zone_safety_status" => json!(zone_safety_status(
            of(&i[0]),
            of(&i[1]),
            f(&i[2]),
            f(&i[3]),
            typed(&i[4]),
            of(&i[5])
        )),
        "system_safety_status" => {
            let s = system_safety_status(&typed::<Vec<SafetyLabel>>(i));
            json!([s.status, s.unsafe_count, s.warning_count, s.safe_count])
        }
        "zone_status_label" => {
            let kind: ReasonKind = match text(&i[5]) {
                "p1_flush" => ReasonKind::Idle, // no rule gives it any more, there or here
                _ => typed(&i[5]),
            };
            let reason = Reason::new(text(&i[4]), kind, false);
            json!(zone_status_label(
                typed(&i[0]),
                yes(&i[1]),
                i[2].as_str(),
                yes(&i[3]),
                Some(&reason)
            ))
        }
        "to_litres" => on(to_litres(f(&i[0]), i[1].as_str())),
        "reconcile" => {
            let r = reconcile_flow(f(&i[0]), of(&i[1]));
            json!({"ratio": on(r.ratio), "verdict": r.verdict})
        }
        "zone_demand_lph" => n(zone_demand_lph(whole(&i[0]), whole(&i[1]), f(&i[2]))),
        "capacity_ok" => {
            json!(capacity_ok(
                &fs(&i[0]),
                f(&i[1]),
                of(&i[2]),
                whole(&i[3]) as usize
            ))
        }
        "worst_case_lph" => {
            let zones: HashMap<_, _> = list(&i[0])
                .iter()
                .map(|x| (whole(&x[0]), f(&x[1])))
                .collect();
            let groups: HashMap<_, _> = list(&i[1])
                .iter()
                .map(|x| (whole(&x[0]), typed(&x[1])))
                .collect();
            n(worst_case_lph(&zones, &groups, whole(&i[2]) as usize))
        }
        "order" => {
            let queue: Vec<_> = list(i)
                .iter()
                .enumerate()
                .map(|(at, x)| QueuedIntent {
                    zone_id: at as u32,
                    priority: typed(&x[0]),
                    requested_at_ms: x[1].as_i64().expect("time"),
                    demand_lph: 0.0,
                })
                .collect();
            json!(
                order_intents(&queue)
                    .iter()
                    .map(|q| q.zone_id)
                    .collect::<Vec<_>>()
            )
        }
        "raw_seconds" => on(raw_seconds(f(&i[0]), f(&i[1]), f(&i[2]))),
        "valid_cap" => on(valid_cap(of(i))),
        "shot_seconds" => json!(shot_seconds(f(&i[0]), f(&i[1]))),
        "to_canonical" => {
            let u = to_canonical(typed(&i[0]), f(&i[1]), i[2].as_str());
            json!([on(u.value), u.status])
        }
        "photoperiod" => {
            let tz = text(&i[1]).parse().expect("time zone");
            let last = i[5].as_str();
            let s = compute_photoperiod(
                utc(&i[0]),
                tz,
                f(&i[2]),
                f(&i[3]),
                None,
                i[4].as_bool(),
                last,
            );
            let new_day = zone_new_grow_day(&s, last, typed(&i[6]));
            if usable_lights(f(&i[2]), f(&i[3])).is_none() {
                let dark =
                    !s.lights_on && !s.lights_just_on && !new_day && s.hours_to_lights_off == 0.0;
                return if dark {
                    Value::Null
                } else {
                    json!(format!("{s:?}"))
                };
            }
            json!([
                s.lights_on,
                s.lights_just_on,
                on(s.hours_since_lights_on),
                n(s.hours_to_lights_off),
                n(s.hours_to_lights_on),
                s.grow_day_key,
                new_day
            ])
        }
        "timer_validate" => match validate_program(&program(&i[0]), lights(&i[1])) {
            Ok(p) => json!({"zones": p.zones}),
            Err(e) => json!({"error": e.to_string()}),
        },
        "timer_project" => {
            let p = program(&i[0]);
            let tz = text(&i[2]).parse().expect("time zone");
            let hours = lights(&i[1]).expect("lights");
            match project_intents(&p, hours, tz, utc(&i[3]), utc(&i[4])) {
                Ok(out) => {
                    let fits = out
                        .iter()
                        .all(|x| x.program_id == p.id && x.duration_s == p.duration_s);
                    assert!(fits, "an intent is not its program's");
                    json!(
                        out.iter()
                            .map(|x| (x.at.timestamp_micros(), x.zone_id))
                            .collect::<Vec<_>>()
                    )
                }
                Err(e) => json!({"error": e.to_string()}),
            }
        }
        "fuse_probes" => fused(i),
        "usable_reading" => {
            match usable_reading(of(&i[0]), of(&i[1]), (f(&i[2]), f(&i[3])), SENSOR_MAX_AGE_S) {
                Ok(v) => json!([n(v), null]),
                Err(e) => json!([null, e.code()]),
            }
        }
        "bounds" => json!([
            on(defaults::daily_volume_bound(f(&i[0]), f(&i[1]))),
            n(defaults::starting_daily_volume(f(&i[0]), f(&i[1]))),
            on(defaults::shot_duration_bound(f(&i[0]), f(&i[1]), f(&i[2]))),
        ]),
        "defaults" => json!(
            defaults::DEFAULTS
                .iter()
                .map(|d| (d.key, [on(d.entity), on(d.fallback)]))
                .collect::<BTreeMap<_, _>>()
        ),
        "profiles" => json!({
            "generic": profile(SubstrateProfile::Generic), "rockwool": profile(SubstrateProfile::Rockwool),
            "coco": profile(SubstrateProfile::Coco),
        }),
        "codes" => json!(
            error_code_catalog()
                .iter()
                .filter(|c| !error_codes::OWN_CODES.contains(&c.code))
                .map(|c| json!([c.code, c.severity, c.title, c.summary]))
                .collect::<Vec<_>>()
        ),
        _ => panic!("{name}: the replay does not know this function"),
    }
}

impl Replay {
    fn fail(&mut self, name: &str, what: String) {
        let seen = self.wrong.entry(name.into()).or_default();
        *seen += 1;
        if *seen <= 3 {
            self.shown.push(format!("{name}: {what}"));
        }
    }

    pub fn line(&mut self, line: &str) {
        let c: Value = serde_json::from_str(line).expect("a case is one line of JSON");
        let name = text(&c["f"]).to_string();
        if name == "base" {
            self.params = c["p"].as_object().expect("params").clone();
            self.snapshot = c["s"].as_object().expect("snapshot").clone();
            return;
        }
        if let Some(x) = c.get("x") {
            assert!(
                EXCEPTIONS.iter().any(|(id, _)| *id == text(x)),
                "{x} is not one of the replay's exceptions"
            );
        }
        let (i, want) = (&c["i"], &c["o"]);
        let (got, want) = match name.as_str() {
            "zone" => {
                let p = params(&over(&self.params, &c["p"]));
                let s = snapshot(&over(&self.snapshot, &c["s"]));
                let rule = format!("{} {}", text(&c["d"][0]), text(&c["d"][5]));
                *self.rules.entry(rule).or_default() += 1;
                (
                    zone(&s, &p),
                    json!({"d": c["d"], "n": c["n"], "w": c["w"], "m": c["m"]}),
                )
            }
            "validate_params" => {
                let all = over(&self.params, &i["p"]);
                let r = validate_params(&params(&all));
                let clean = params(&over(&all, &want[0]));
                // A stall band has no limits, so it can still hold a NaN, which equals nothing.
                let mut got = r.params;
                let mut clean = clean;
                if got.p1_stall_band.to_bits() == clean.p1_stall_band.to_bits() {
                    got.p1_stall_band = 0.0;
                    clean.p1_stall_band = 0.0;
                }
                (json!([got == clean, r.warnings]), json!([true, want[1]]))
            }
            "runoff" => match runoff_steps(i) {
                Ok(()) => (Value::Null, Value::Null),
                Err(e) => (json!(e), Value::Null),
            },
            "runoff_load" => (runoff_load(i), json!([i[2], i[3], want])),
            _ => (answer(&name, i), want.clone()),
        };
        *self.count.entry(name.clone()).or_default() += 1;
        if !same(&got, &want) {
            let short: String = line.chars().take(1500).collect();
            self.fail(
                &name,
                format!("\n  rust   {got}\n  python {want}\n  case   {short}"),
            );
        }
    }
}
