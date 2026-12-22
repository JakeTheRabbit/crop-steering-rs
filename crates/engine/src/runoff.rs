//! The sump as a water balance: a room-wide runoff estimate from the sump pump's power, never a
//! reading of runoff.
//!
//! Every sump cycle empties one pit volume V, so the time between two runs gives the pit's inflow.
//! In a sealed room three things fill it: runoff (in the minutes after shots), condensate from each
//! AC and dehumidifier (following its run time) and a small baseline. Per interval between runs:
//!
//! `1 pit / hours = sum_k beta_k * (share unit k ran) + r' * (litres fed per hour, delayed) + c`
//!
//! fitted by non-negative least squares over the last `KEEP_DAYS` days. `r' * V` is the runoff
//! fraction. Over a sealed grow-day, sump litres = fed litres - the change in substrate water,
//! which gives V without a bucket test and is a daily check against a leak or a stuck float.
//!
//! Pure and read-only: nothing here waters, holds or moves a setting. Times are unix seconds.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pynum;

pub const KEEP_DAYS: usize = 14;
pub const KEEP_S: f64 = KEEP_DAYS as f64 * 86400.0;
/// An interval longer than this is a missed cycle or a stopped pump, not one pit.
pub const MAX_GAP_H: f64 = 6.0;
/// A run longer than this is a pump that does not stop (CS-320), not one pit.
pub const MAX_RUN_S: f64 = 1800.0;
/// A plug unavailable for no longer than this did not end the run it was in.
pub const MAX_DROPOUT_S: f64 = 300.0;
/// Intervals before a fit is reported.
pub const MIN_INTERVALS: usize = 24;
/// Complete grow-days before the closure calibrates the pit volume.
pub const MIN_CLOSURE_DAYS: usize = 3;
/// A grow-day whose sump litres miss fed minus the substrate change by more: CS-314.
pub const CLOSURE_ALERT_PCT: f64 = 30.0;
pub const DELAYS_MIN: [u32; 12] = [0, 5, 10, 15, 20, 30, 45, 60, 90, 120, 180, 240];
/// Today's runoff and condensate come in blocks of this many hours.
pub const BLOCK_H: f64 = 6.0;
pub const MAX_ITEMS: usize = 4000;

/// `[start, end]` of a run, or `[time, litres]` of a shot.
pub type Pair = [f64; 2];

/// What the room keeps between passes. A saved book of any shape loads (`load`), so a damaged one
/// costs its bad entries and never the room.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "Value")]
pub struct RunoffBook {
    /// Sump pump runs.
    pub runs: Vec<Pair>,
    pub shots: Vec<Pair>,
    /// Run spans of each AC and dehumidifier, by entity.
    pub on: BTreeMap<String, Vec<Pair>>,
    /// Up to when the plug's history has been read.
    pub cursor: Option<f64>,
    /// Closed grow-days, oldest first.
    pub days: Vec<RunoffDay>,
    pub day: Option<OpenDay>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunoffDay {
    pub date: String,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub runs: u64,
    pub fed_l: Option<f64>,
    /// The pump did not stop at some time that day, so its runs say nothing of the litres.
    pub stuck: bool,
    pub substrate_start_l: Option<f64>,
    pub substrate_end_l: Option<f64>,
    pub delta_substrate_l: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closure_error_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenDay {
    pub date: String,
    pub start: f64,
    pub substrate_l: Option<f64>,
}

impl From<Value> for RunoffBook {
    fn from(saved: Value) -> Self {
        load(&saved)
    }
}

pub fn fresh() -> RunoffBook {
    RunoffBook::default()
}

fn num(v: Option<&Value>) -> Option<f64> {
    v?.as_f64().filter(|n| n.is_finite())
}

fn pairs(v: Option<&Value>) -> Vec<Pair> {
    let read = |x: &Value| match x.as_array().map(Vec::as_slice) {
        Some([a, b]) => Some([num(Some(a))?, num(Some(b))?]),
        _ => None,
    };
    v.and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(read).collect())
        .unwrap_or_default()
}

fn keep_last<T>(mut items: Vec<T>, n: usize) -> Vec<T> {
    if items.len() > n {
        items.drain(..items.len() - n);
    }
    items
}

fn read_day(v: &Value) -> Option<RunoffDay> {
    let d = v.as_object()?;
    Some(RunoffDay {
        date: d.get("date")?.as_str()?.to_string(),
        start: num(d.get("start")),
        end: num(d.get("end")),
        runs: d.get("runs").and_then(Value::as_u64).unwrap_or(0),
        fed_l: num(d.get("fed_l")),
        stuck: d.get("stuck").and_then(Value::as_bool).unwrap_or(false),
        substrate_start_l: num(d.get("substrate_start_l")),
        substrate_end_l: num(d.get("substrate_end_l")),
        delta_substrate_l: num(d.get("delta_substrate_l")),
        closure_error_pct: num(d.get("closure_error_pct")),
    })
}

/// A saved record, anything of the wrong shape dropped (never fails the load); an old file has none.
pub fn load(saved: &Value) -> RunoffBook {
    let mut out = fresh();
    let Some(s) = saved.as_object() else {
        return out;
    };
    out.runs = keep_last(merge(&[], &pairs(s.get("runs"))), MAX_ITEMS);
    out.shots = keep_last(pairs(s.get("shots")), MAX_ITEMS);
    if let Some(on) = s.get("on").and_then(Value::as_object) {
        out.on = on
            .iter()
            .filter(|(_, v)| v.is_array())
            .map(|(k, v)| (k.clone(), keep_last(merge(&[], &pairs(Some(v))), MAX_ITEMS)))
            .collect();
    }
    out.cursor = num(s.get("cursor"));
    let days: Vec<RunoffDay> = s
        .get("days")
        .and_then(Value::as_array)
        .map(|d| d.iter().filter_map(read_day).collect())
        .unwrap_or_default();
    out.days = keep_last(days, KEEP_DAYS);
    // An older file counted a run once for each read that saw it on.
    if let Some(first) = out.runs.first().map(|r| r[0]) {
        for i in 0..out.days.len() {
            if let (Some(a), Some(b)) = (out.days[i].start, out.days[i].end)
                && first <= a
            {
                out.days[i].runs = runs_between(&out, a, b);
                out.days[i].stuck = stuck_between(&out, a, b);
            }
        }
    }
    out.day = s.get("day").and_then(Value::as_object).and_then(|d| {
        Some(OpenDay {
            date: d.get("date")?.as_str()?.to_string(),
            start: num(d.get("start"))?,
            substrate_l: num(d.get("substrate_l")),
        })
    });
    out
}

pub fn has_data(st: &RunoffBook) -> bool {
    !(st.runs.is_empty() && st.shots.is_empty() && st.days.is_empty() && st.on.is_empty())
}

pub fn prune(st: &mut RunoffBook, now_s: f64) {
    let lo = now_s - KEEP_S;
    let tidy = |items: &mut Vec<Pair>, at: usize| {
        items.retain(|x| x[at] >= lo);
        *items = keep_last(std::mem::take(items), MAX_ITEMS);
    };
    tidy(&mut st.runs, 1);
    tidy(&mut st.shots, 0);
    st.on.values_mut().for_each(|v| tidy(v, 1));
}

// ---------------------------------------------------------------- readings in

/// `[start, end]` while `on(value)` held, from history samples oldest first. The last span still on
/// ends at `end_s`.
pub fn spans(
    samples: &[(f64, Option<f64>)],
    on: impl Fn(Option<f64>) -> bool,
    end_s: f64,
) -> Vec<Pair> {
    let mut out = Vec::new();
    let mut start = None;
    for &(t, value) in samples {
        if on(value) {
            start.get_or_insert(t);
        } else if let Some(s) = start.take() {
            out.push([s, t]);
        }
    }
    if let Some(s) = start {
        out.push([s, end_s]);
    }
    out
}

/// The samples without the plug's dropouts (`None`) of up to `MAX_DROPOUT_S`. A longer one stays
/// and ends the run: nobody knows what the pump did then.
pub fn bridge(samples: &[(f64, Option<f64>)]) -> Vec<(f64, Option<f64>)> {
    let mut out = Vec::with_capacity(samples.len());
    let mut back: Option<f64> = None; // when the next reading came
    for &(t, value) in samples.iter().rev() {
        if value.is_none() && back.is_some_and(|b| b - t <= MAX_DROPOUT_S) {
            continue;
        }
        if value.is_some() {
            back = Some(t);
        }
        out.push((t, value));
    }
    out.reverse();
    out
}

/// Spans from a new read added to those kept, overlapping ones joined. A read starts at its own
/// `since`, so a run still on then comes back with a later start than the one kept: the same run.
pub fn merge(old: &[Pair], new: &[Pair]) -> Vec<Pair> {
    let mut all: Vec<Pair> = old
        .iter()
        .chain(new)
        .copied()
        .filter(|x| x[0].is_finite() && x[1].is_finite())
        .collect();
    all.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let mut out: Vec<Pair> = Vec::with_capacity(all.len());
    for [start, end] in all {
        match out.last_mut() {
            Some(last) if start <= last[1] => last[1] = pynum::max(last[1], end),
            _ => out.push([start, end]),
        }
    }
    out
}

pub fn add_shot(st: &mut RunoffBook, t_s: f64, litres: f64) {
    if t_s.is_finite() && litres.is_finite() && litres > 0.0 {
        st.shots.push([t_s, litres]);
        st.shots = keep_last(std::mem::take(&mut st.shots), MAX_ITEMS);
    }
}

// ---------------------------------------------------------------- the fit

fn on_seconds(sp: &[Pair], a: f64, b: f64) -> f64 {
    pynum::sum(
        sp.iter()
            .map(|&[s, e]| pynum::max(0.0, pynum::min(e, b) - pynum::max(s, a))),
    )
}

/// One interval between two pump runs, start to start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Interval {
    pub a: f64,
    pub b: f64,
    pub h: f64,
    /// The share of the interval each unit ran, in the order the units were given.
    pub on: Vec<f64>,
    pub fed_l: f64,
}

/// The intervals no longer than `MAX_GAP_H`. One next to a run longer than `MAX_RUN_S` is left out:
/// that run did not empty one pit.
pub fn intervals(st: &RunoffBook, units: &[String], delay_s: f64) -> Vec<Interval> {
    let mut shots = st.shots.clone();
    shots.sort_by(|x, y| x[0].total_cmp(&y[0]).then(x[1].total_cmp(&y[1])));
    let mut cum = vec![0.0];
    for s in &shots {
        cum.push(cum[cum.len() - 1] + s[1]);
    }
    let fed_by = |t: f64| cum[shots.partition_point(|s| s[0] + delay_s <= t)];
    let none = Vec::new();
    st.runs
        .windows(2)
        .filter_map(|w| {
            let ([a, a_end], [b, b_end]) = (w[0], w[1]);
            let dt = b - a;
            if dt <= 0.0 || dt > MAX_GAP_H * 3600.0 || pynum::max(a_end - a, b_end - b) > MAX_RUN_S
            {
                return None;
            }
            Some(Interval {
                a,
                b,
                h: dt / 3600.0,
                on: units
                    .iter()
                    .map(|u| on_seconds(st.on.get(u).unwrap_or(&none), a, b) / dt)
                    .collect(),
                fed_l: fed_by(b) - fed_by(a),
            })
        })
        .collect()
}

type Matrix = Vec<Vec<f64>>;

/// Gaussian elimination with partial pivoting; `None` when singular.
fn solve(m: &[Vec<f64>], v: &[f64]) -> Option<Vec<f64>> {
    let n = v.len();
    let mut a: Matrix = m
        .iter()
        .zip(v)
        .map(|(row, &y)| row.iter().copied().chain([y]).collect())
        .collect();
    for c in 0..n {
        let mut p = c;
        for r in c + 1..n {
            if a[r][c].abs() > a[p][c].abs() {
                p = r;
            }
        }
        if a[p][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, p);
        let pivot = a[c].clone();
        for (r, row) in a.iter_mut().enumerate() {
            if r != c {
                let f = row[c] / pivot[c];
                for (x, y) in row.iter_mut().zip(&pivot) {
                    *x -= f * y;
                }
            }
        }
    }
    Some((0..n).map(|i| a[i][n] / a[i][i]).collect())
}

/// Element (k, k) of the inverse of `m`.
fn inverse_diag(m: &[Vec<f64>], k: usize) -> Option<f64> {
    let e: Vec<f64> = (0..m.len()).map(|i| f64::from(i == k)).collect();
    solve(m, &e).map(|col| col[k])
}

/// X'WX, X'Wy and y'Wy of a weighted least-squares problem.
pub fn gram(x: &[Vec<f64>], y: &[f64], w: &[f64]) -> (Matrix, Vec<f64>, f64) {
    let n = x.first().map_or(0, Vec::len);
    let xx = (0..n)
        .map(|a| {
            (0..n)
                .map(|b| pynum::sum(x.iter().zip(w).map(|(xi, wi)| wi * xi[a] * xi[b])))
                .collect()
        })
        .collect();
    let xy = (0..n)
        .map(|a| pynum::sum(x.iter().zip(y).zip(w).map(|((xi, yi), wi)| wi * xi[a] * yi)))
        .collect();
    let yy = pynum::sum(y.iter().zip(w).map(|(yi, wi)| wi * yi * yi));
    (xx, xy, yy)
}

fn pick(m: &[Vec<f64>], cols: &[usize]) -> Matrix {
    cols.iter()
        .map(|&a| cols.iter().map(|&b| m[a][b]).collect())
        .collect()
}

/// Non-negative least squares from the normal equations (Lawson-Hanson active set).
/// Returns the coefficients, the residual sum and the free columns.
pub fn nnls(xx: &[Vec<f64>], xy: &[f64], yy: f64) -> Option<(Vec<f64>, f64, Vec<usize>)> {
    const EPS: f64 = 1e-12;
    let n = xy.len();
    if n == 0 {
        return None;
    }
    let max_outer = (10 * n).max(50);
    let mut passive = vec![false; n];
    let mut x = vec![0.0; n];
    for _ in 0..max_outer {
        let mut best: Option<(f64, usize)> = None;
        for j in 0..n {
            let w = xy[j] - pynum::sum((0..n).map(|k| xx[j][k] * x[k]));
            if !passive[j] && w > EPS && best.is_none_or(|(b, _)| w >= b) {
                best = Some((w, j));
            }
        }
        let Some((_, t)) = best else { break };
        passive[t] = true;
        for _ in 0..max_outer {
            let cols: Vec<usize> = (0..n).filter(|&j| passive[j]).collect();
            let rhs: Vec<f64> = cols.iter().map(|&a| xy[a]).collect();
            let Some(sol) = solve(&pick(xx, &cols), &rhs) else {
                passive[t] = false;
                break;
            };
            let mut s = vec![0.0; n];
            for (&j, v) in cols.iter().zip(sol) {
                s[j] = v;
            }
            if cols.iter().all(|&j| s[j] > 0.0) {
                x = s;
                break;
            }
            let alpha = cols
                .iter()
                .filter(|&&j| s[j] <= 0.0 && x[j] - s[j] > 0.0)
                .map(|&j| x[j] / (x[j] - s[j]))
                .reduce(pynum::min)
                .unwrap_or(0.0);
            for j in 0..n {
                x[j] += alpha * (s[j] - x[j]);
                if passive[j] && x[j] <= EPS {
                    x[j] = 0.0;
                    passive[j] = false;
                }
            }
        }
    }
    let cols: Vec<usize> = (0..n).filter(|&j| x[j] > 0.0).collect();
    if cols.is_empty() {
        return None;
    }
    let cross = pynum::sum(x.iter().zip(xy).map(|(c, v)| c * v));
    let square = pynum::sum(
        (0..n)
            .flat_map(|a| (0..n).map(move |b| (a, b)))
            .map(|(a, b)| x[a] * x[b] * xx[a][b]),
    );
    let res = yy - 2.0 * cross + square;
    Some((x, pynum::max(res, 0.0), cols))
}

/// The pit's inflow split over the units, the feed and a baseline, at the best drain delay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunoffFit {
    /// Pits an hour while each unit runs.
    pub beta: Vec<f64>,
    pub r_pit_per_l: f64,
    pub base_pit_per_h: f64,
    pub r_se: Option<f64>,
    pub r2: Option<f64>,
    pub delay_min: u32,
    pub n: usize,
}

/// `None` with fewer than `MIN_INTERVALS` intervals.
pub fn fit(st: &RunoffBook, units: &[String], max_delay_min: f64) -> Option<RunoffFit> {
    struct Best {
        coef: Vec<f64>,
        res: f64,
        free: Vec<usize>,
        r2: Option<f64>,
        delay: u32,
        n: usize,
        xx: Matrix,
    }
    let mut delays: Vec<u32> = DELAYS_MIN
        .into_iter()
        .filter(|&d| f64::from(d) <= max_delay_min)
        .collect();
    if delays.is_empty() {
        delays.push(0);
    }
    let mut best: Option<Best> = None;
    for delay in delays {
        let rows = intervals(st, units, f64::from(delay) * 60.0);
        if rows.len() < MIN_INTERVALS {
            return None;
        }
        let x: Matrix = rows
            .iter()
            .map(|r| r.on.iter().copied().chain([r.fed_l / r.h, 1.0]).collect())
            .collect();
        let y: Vec<f64> = rows.iter().map(|r| 1.0 / r.h).collect();
        // Each interval weighs as long as it lasted.
        let w: Vec<f64> = rows.iter().map(|r| r.h).collect();
        let (xx, xy, yy) = gram(&x, &y, &w);
        let Some((coef, res, free)) = nnls(&xx, &xy, yy) else {
            continue;
        };
        let mean =
            pynum::sum(y.iter().zip(&w).map(|(yi, wi)| yi * wi)) / pynum::sum(w.iter().copied());
        let total = pynum::sum(y.iter().zip(&w).map(|(yi, wi)| wi * (yi - mean).powi(2)));
        if best.as_ref().is_none_or(|b| res < b.res) {
            best = Some(Best {
                r2: (total > 0.0).then(|| 1.0 - res / total),
                coef,
                res,
                free,
                delay,
                n: rows.len(),
                xx,
            });
        }
    }
    let best = best?;
    let k = units.len(); // the feed's column
    let r_se = best
        .free
        .iter()
        .position(|&c| c == k)
        .filter(|_| best.n > best.free.len())
        .and_then(|at| inverse_diag(&pick(&best.xx, &best.free), at))
        .filter(|d| *d > 0.0)
        .map(|d| (d * (best.res / (best.n - best.free.len()) as f64)).sqrt());
    Some(RunoffFit {
        beta: best.coef[..k].to_vec(),
        r_pit_per_l: best.coef[k],
        base_pit_per_h: best.coef[k + 1],
        r_se,
        r2: best.r2,
        delay_min: best.delay,
        n: best.n,
    })
}

// ---------------------------------------------------------------- the grow-day closure

pub fn runs_between(st: &RunoffBook, a: f64, b: f64) -> u64 {
    st.runs.iter().filter(|r| a <= r[0] && r[0] < b).count() as u64
}

/// Whether a run longer than `MAX_RUN_S` touches a to b: its runs then say nothing of the litres.
pub fn stuck_between(st: &RunoffBook, a: f64, b: f64) -> bool {
    st.runs
        .iter()
        .any(|&[s, e]| e - s > MAX_RUN_S && s < b && e > a)
}

pub fn fed_between(st: &RunoffBook, a: f64, b: f64) -> f64 {
    pynum::sum(
        st.shots
            .iter()
            .filter(|s| a <= s[0] && s[0] < b)
            .map(|s| s[1]),
    )
}

/// At each pass: the open grow-day, and the one before closed when `day` is new; returns the closed
/// day. A run still on when its day closed can turn out not to stop, so closed days are looked at
/// again.
pub fn day_tick(
    st: &mut RunoffBook,
    day: &str,
    start_s: f64,
    substrate_l: Option<f64>,
) -> Option<RunoffDay> {
    for i in 0..st.days.len() {
        if let (Some(a), Some(b)) = (st.days[i].start, st.days[i].end)
            && stuck_between(st, a, b)
        {
            st.days[i].stuck = true;
        }
    }
    let ended = st.day.take_if(|cur| cur.date != day);
    let closed = ended.map(|cur| RunoffDay {
        runs: runs_between(st, cur.start, start_s),
        fed_l: Some(fed_between(st, cur.start, start_s)),
        stuck: stuck_between(st, cur.start, start_s),
        substrate_start_l: cur.substrate_l,
        substrate_end_l: substrate_l,
        delta_substrate_l: cur.substrate_l.zip(substrate_l).map(|(s0, s1)| s1 - s0),
        date: cur.date,
        start: Some(cur.start),
        end: Some(start_s),
        closure_error_pct: None,
    });
    if let Some(c) = &closed {
        st.days.retain(|d| d.date != c.date);
        st.days.push(c.clone());
        st.days = keep_last(std::mem::take(&mut st.days), KEEP_DAYS);
    }
    if st.day.is_none() {
        st.day = Some(OpenDay {
            date: day.to_string(),
            start: start_s,
            substrate_l,
        });
    }
    closed
}

/// What the sump should have taken that grow-day in a sealed room: fed - the substrate's change.
pub fn balance_litres(d: &RunoffDay) -> Option<f64> {
    Some(d.fed_l? - d.delta_substrate_l?)
}

/// The pit volume the sealed-room closure gives: the median of (fed - substrate change) / runs over
/// complete days without a stuck pump, or `None` with fewer than `MIN_CLOSURE_DAYS`.
pub fn closure_volume(st: &RunoffBook) -> Option<f64> {
    let vals: Vec<f64> = st
        .days
        .iter()
        .filter(|d| d.runs > 0 && !d.stuck)
        .filter_map(|d| {
            balance_litres(d)
                .filter(|b| *b > 0.0)
                .map(|b| b / d.runs as f64)
        })
        .collect();
    if vals.len() < MIN_CLOSURE_DAYS {
        return None;
    }
    pynum::median(&vals)
}

pub fn closure_error_pct(d: &RunoffDay, volume: Option<f64>) -> Option<f64> {
    let volume = volume.filter(|v| *v != 0.0)?;
    let want = balance_litres(d).filter(|w| *w > 0.0 && !d.stuck)?;
    Some((d.runs as f64 * volume - want) / want * 100.0)
}

// ---------------------------------------------------------------- what is published

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunoffState {
    /// Runoff, % of the water fed.
    Percent(f64),
    Learning,
    Unresolvable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunoffBlock {
    pub from: f64,
    pub to: f64,
    pub runs: u64,
    pub fed_l: f64,
    pub runoff_l: f64,
    pub condensate_l: f64,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunoffAttributes {
    pub scope: String,
    pub unit_of_measurement: String,
    pub litres_per_run: Option<f64>,
    pub litres_per_run_source: String,
    pub runs_today: u64,
    pub fed_today_l: f64,
    pub days: Vec<RunoffDay>,
    pub why: Option<String>,
    pub r2: Option<f64>,
    pub drain_delay_min: Option<u32>,
    pub intervals: Option<usize>,
    pub runoff_share_of_pit_pct: Option<f64>,
    pub runoff_pct: Option<f64>,
    pub band_pct: Option<f64>,
    /// Litres an hour while each unit runs.
    pub litres_per_hour: BTreeMap<String, f64>,
    pub baseline_l_per_h: Option<f64>,
    pub sump_today_l: Option<f64>,
    pub runoff_today_l: Option<f64>,
    pub transpiration_today_l: Option<f64>,
    pub blocks: Vec<RunoffBlock>,
}

/// The room's runoff estimate and what it was made from; `why` says what is missing without one.
#[allow(clippy::too_many_arguments)]
pub fn estimate(
    st: &RunoffBook,
    units: &[String],
    volume: Option<f64>,
    volume_source: &str,
    f: Option<&RunoffFit>,
    now_s: f64,
    today_start_s: f64,
    unresolvable: Option<&str>,
) -> (RunoffState, RunoffAttributes) {
    let runs_today = runs_between(st, today_start_s, now_s);
    let fed_today_l = fed_between(st, today_start_s, now_s);
    let known = volume.filter(|v| *v != 0.0);
    let mut days = st.days[st.days.len().saturating_sub(7)..].to_vec();
    if known.is_some() {
        for d in &mut days {
            d.closure_error_pct = closure_error_pct(d, known);
        }
    }
    let mut attrs = RunoffAttributes {
        scope: "room-wide estimate, per grow-day (one sump serves the room)".into(),
        unit_of_measurement: "%".into(),
        litres_per_run: volume,
        litres_per_run_source: volume_source.into(),
        runs_today,
        fed_today_l,
        days,
        ..Default::default()
    };
    if let Some(why) = unresolvable.filter(|w| !w.is_empty()) {
        attrs.why = Some(why.into());
        return (RunoffState::Unresolvable, attrs);
    }
    let Some(f) = f else {
        attrs.why = Some(format!(
            "fewer than {MIN_INTERVALS} pump cycles recorded yet"
        ));
        return (RunoffState::Learning, attrs);
    };
    attrs.r2 = f.r2;
    attrs.drain_delay_min = Some(f.delay_min);
    attrs.intervals = Some(f.n);
    let Some(volume) = known else {
        let fed = pynum::sum(
            intervals(st, units, f64::from(f.delay_min) * 60.0)
                .iter()
                .map(|x| x.fed_l),
        );
        attrs.runoff_share_of_pit_pct = (f.n > 0).then(|| f.r_pit_per_l * fed / f.n as f64 * 100.0);
        attrs.why = Some(format!(
            "the litres per sump run are unknown: set them (bucket test or pump flow), or wait for \
             {MIN_CLOSURE_DAYS} complete grow-days of the sealed-room closure"
        ));
        return (RunoffState::Learning, attrs);
    };
    let runoff = f.r_pit_per_l * volume;
    let sump_today = runs_today as f64 * volume;
    let runoff_today = runoff * fed_today_l;
    let mut t = today_start_s;
    while t < now_s {
        let e = pynum::min(t + BLOCK_H * 3600.0, now_s);
        let fed = fed_between(st, t, e);
        let runs = runs_between(st, t, e);
        attrs.blocks.push(RunoffBlock {
            from: t,
            to: e,
            runs,
            fed_l: fed,
            runoff_l: runoff * fed,
            condensate_l: pynum::max(0.0, runs as f64 * volume - runoff * fed),
        });
        t = e;
    }
    attrs.runoff_pct = Some(runoff * 100.0);
    attrs.band_pct = f.r_se.map(|se| 2.0 * se * volume * 100.0);
    attrs.litres_per_hour = units
        .iter()
        .cloned()
        .zip(f.beta.iter().map(|b| b * volume))
        .collect();
    attrs.baseline_l_per_h = Some(f.base_pit_per_h * volume);
    attrs.sump_today_l = Some(sump_today);
    attrs.runoff_today_l = Some(runoff_today);
    attrs.transpiration_today_l = Some(pynum::max(0.0, sump_today - runoff_today));
    (RunoffState::Percent(runoff * 100.0), attrs)
}

/// One sentence for the AI assistant's evidence and the why answers.
pub fn words(state: RunoffState, attrs: &RunoffAttributes) -> String {
    let name = match state {
        RunoffState::Percent(pct) => {
            let band = attrs
                .band_pct
                .map(|b| format!(" (+/- {})", pynum::fixed(b, 0)))
                .unwrap_or_default();
            let r2 = attrs
                .r2
                .map_or_else(|| "unknown".into(), |r| pynum::fixed(r, 2));
            return format!(
                "room-wide runoff estimate from the sump water balance: {}%{band} of the water fed, \
                 fit R2 {r2}; a hint with an error band, not a measured catch",
                pynum::fixed(pct, 0)
            );
        }
        RunoffState::Learning => "learning",
        RunoffState::Unresolvable => "unresolvable",
    };
    format!(
        "room-wide runoff estimate: {name} ({})",
        attrs.why.as_deref().unwrap_or("")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ON: fn(Option<f64>) -> bool = |w| w.is_some_and(|w| w > 20.0);

    #[test]
    fn a_short_dropout_does_not_end_a_run_and_a_long_one_does() {
        let short = [
            (0.0, Some(90.0)),
            (60.0, None),
            (300.0, Some(90.0)),
            (400.0, Some(0.0)),
        ];
        assert_eq!(spans(&bridge(&short), ON, 500.0), [[0.0, 400.0]]);
        let long = [
            (0.0, Some(90.0)),
            (60.0, None),
            (361.0, Some(90.0)),
            (400.0, Some(0.0)),
        ];
        assert_eq!(
            spans(&bridge(&long), ON, 500.0),
            [[0.0, 60.0], [361.0, 400.0]]
        );
        // Still unavailable: nobody knows, so the run ended when it was last seen.
        let gone = [(0.0, Some(90.0)), (60.0, None)];
        assert_eq!(spans(&bridge(&gone), ON, 500.0), [[0.0, 60.0]]);
    }

    #[test]
    fn a_long_run_read_in_pieces_is_one_run() {
        let kept = merge(&[], &[[0.0, 600.0]]);
        let kept = merge(&kept, &[[500.0, 1200.0]]);
        assert_eq!(merge(&kept, &[[1100.0, 2000.0]]), [[0.0, 2000.0]]);
    }

    #[test]
    fn a_stuck_pump_never_calibrates_the_pit() {
        let mut st = fresh();
        let day = 86400.0;
        for d in 0..4 {
            let start = f64::from(d) * day;
            for k in 0..10 {
                let t = start + f64::from(k) * 3600.0;
                st.runs.push([t, t + 120.0]);
            }
            add_shot(&mut st, start + 100.0, 200.0);
            day_tick(&mut st, &format!("2026-01-0{}", d + 1), start, Some(500.0));
        }
        day_tick(&mut st, "2026-01-05", 4.0 * day, Some(500.0));
        assert_eq!(closure_volume(&st), Some(20.0));
        for i in 0..2 {
            let t = f64::from(i) * day + 12.0 * 3600.0;
            st.runs.push([t, t + MAX_RUN_S + 1.0]);
        }
        day_tick(&mut st, "2026-01-05", 4.0 * day, Some(500.0));
        assert_eq!(st.days.iter().filter(|d| d.stuck).count(), 2);
        assert_eq!(closure_volume(&st), None);
    }

    #[test]
    fn a_damaged_book_loads_what_is_good() {
        let book: RunoffBook = serde_json::from_value(json!({
            "runs": [[1, 2], [5], "x", [3, null], [1.5, 4]],
            "shots": {"no": 1}, "on": {"climate.ac": [[1, 2]], "bad": 3},
            "cursor": "soon", "days": [{"date": 5}, {"date": "2026-01-01"}], "day": [1],
        }))
        .unwrap();
        assert_eq!(book.runs, [[1.0, 4.0]]);
        assert!(book.shots.is_empty() && book.cursor.is_none() && book.day.is_none());
        assert_eq!(book.on.len(), 1);
        assert_eq!(book.days.len(), 1);
        assert_eq!(
            serde_json::from_value::<RunoffBook>(json!(null)).unwrap(),
            fresh()
        );
        let round: RunoffBook =
            serde_json::from_str(&serde_json::to_string(&book).unwrap()).unwrap();
        assert_eq!(round, book);
    }
}
