use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::pynum;

/// A reading that has not changed for longer than this cannot be told from a dead probe (CS-101).
pub const SENSOR_MAX_AGE_S: f64 = 20.0 * 60.0;
/// A probe that has not reported for longer than this is set aside while another one reports.
pub const PROBE_STALE_S: f64 = 20.0 * 60.0;
/// A reading stamped further ahead than this comes from a clock that is wrong.
pub const MAX_FUTURE_S: f64 = 60.0;
/// Lowest and Highest let one probe steer the zone, so they need this many that agree (CS-502).
pub const PROBE_EXTREME_MIN: usize = 3;

/// How a zone's probes become its one reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ProbeMethod {
    #[default]
    Median,
    Average,
    Lowest,
    Highest,
}

/// What an EC probe measures. Bulk reads lower than pore, so a zone never combines the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EcType {
    #[default]
    Unknown,
    Pore,
    Bulk,
}

/// The sane range of a quantity and how far a probe may read from the others.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FusionRules {
    pub lo: f64,
    pub hi: f64,
    pub stale_s: f64,
    /// A probe further from the median than the larger of this many units and this share of it
    /// agrees with none beside it.
    pub far: Option<(f64, f64)>,
}

pub const VWC_FUSION: FusionRules = FusionRules {
    lo: 0.0,
    hi: 100.0,
    stale_s: PROBE_STALE_S,
    far: Some((15.0, 0.4)),
};
pub const EC_FUSION: FusionRules = FusionRules {
    lo: 0.0,
    hi: 20.0,
    stale_s: PROBE_STALE_S,
    far: Some((1.0, 0.4)),
};

/// One probe at one pass. Ages are real time, so the poll rate never changes what a probe is.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimedReading {
    pub entity_id: String,
    /// In the canonical unit; `None` = no usable number, or set aside for its unit.
    pub value: Option<f64>,
    /// Seconds since the probe last REPORTED (Home Assistant's last_reported): is it alive?
    pub reported_age_s: Option<f64>,
    /// Seconds since its value last CHANGED (last_changed): is it frozen?
    pub changed_age_s: Option<f64>,
    #[serde(default)]
    pub ec_type: EcType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeQuality {
    /// Used, and fresh.
    Good,
    /// Used though it has stopped reporting, because no probe is fresh.
    Suspect,
    /// Left out.
    Bad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeReason {
    Fresh,
    Stale,
    OutOfRange,
    ExcludedOutlier,
}

/// A zone's one reading and how it was made.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneFusion {
    pub value: Option<f64>,
    pub probes: usize,
    pub used: Vec<String>,
    /// Probe -> why it was left out, in words.
    pub excluded: BTreeMap<String, String>,
    /// How far apart the used probes read.
    pub spread: Option<f64>,
    pub method: ProbeMethod,
    /// What the reading was made by: the median when too few probes agree for `method` (CS-502).
    pub steered_by: ProbeMethod,
    pub quality: BTreeMap<String, (ProbeQuality, ProbeReason)>,
    /// Set when the zone has both kinds: `Bulk` means no pore probe reports (CS-504).
    pub ec_type: Option<EcType>,
    /// Seconds since any used probe's value last changed; `None` without a time.
    pub unchanged_s: Option<f64>,
}

fn sane(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite())
}

fn within(v: Option<f64>, r: &FusionRules) -> bool {
    v.is_some_and(|v| r.lo <= v && v <= r.hi)
}

fn reporting(age: Option<f64>, r: &FusionRules) -> bool {
    age.is_none_or(|a| a <= r.stale_s)
}

fn combine(values: &[f64], method: ProbeMethod) -> Option<f64> {
    match method {
        ProbeMethod::Median => pynum::median(values),
        ProbeMethod::Average if values.is_empty() => None,
        ProbeMethod::Average => Some(pynum::sum(values.iter().copied()) / values.len() as f64),
        ProbeMethod::Lowest => values.iter().copied().reduce(pynum::min),
        ProbeMethod::Highest => values.iter().copied().reduce(pynum::max),
    }
}

/// Combine one zone's probes into the reading the zone steers by.
///
/// `offsets` remembers how far each probe read from the zone's reading the last time every probe was
/// used. It belongs to the zone, is updated in place and is worth saving: with a probe missing the
/// others are shifted by theirs, so losing a probe does not step the reading dryback is measured on.
///
/// - Out of range is never used; not reporting is used only when no probe reports.
/// - With three or more left, one far from their median (`FusionRules::far`) is not used.
/// - A frozen probe is not judged here: see `unchanged_s` and `usable_reading`.
pub fn fuse_zone(
    readings: &[TimedReading],
    offsets: &mut BTreeMap<String, f64>,
    rules: &FusionRules,
    method: ProbeMethod,
) -> ZoneFusion {
    // One entry a probe, the last reading of a probe listed twice, in the order first listed.
    let mut rows: Vec<&TimedReading> = Vec::new();
    for r in readings {
        match rows.iter_mut().find(|x| x.entity_id == r.entity_id) {
            Some(x) => *x = r,
            None => rows.push(r),
        }
    }
    let probes = rows.len();
    let why = |r: &TimedReading| {
        if sane(r.value).is_none() {
            "no reading"
        } else if !within(r.value, rules) {
            "out of range"
        } else {
            "not reporting"
        }
    };

    let mut excluded: BTreeMap<String, String> = BTreeMap::new();
    let has = |t: EcType| rows.iter().any(|r| r.ec_type == t);
    let mut ec_type = None;
    if has(EcType::Pore) && has(EcType::Bulk) {
        let pore = rows.iter().any(|r| {
            r.ec_type == EcType::Pore
                && within(r.value, rules)
                && reporting(r.reported_age_s, rules)
        });
        let (steer, aside) = if pore {
            (EcType::Pore, EcType::Bulk)
        } else {
            (EcType::Bulk, EcType::Pore)
        };
        ec_type = Some(steer);
        rows.retain(|r| {
            if r.ec_type != aside {
                return true;
            }
            let reason = if pore {
                "bulk EC, kept apart from pore EC"
            } else {
                why(r)
            };
            excluded.insert(r.entity_id.clone(), reason.into());
            false
        });
    }

    let ids: BTreeSet<&str> = rows.iter().map(|r| r.entity_id.as_str()).collect();
    if !offsets.keys().map(String::as_str).eq(ids.iter().copied()) {
        offsets.clear(); // another set of probes: what this one learned says nothing about it
    }

    let usable: Vec<&TimedReading> = rows
        .iter()
        .copied()
        .filter(|r| within(r.value, rules))
        .collect();
    let mut pool: Vec<&TimedReading> = usable
        .iter()
        .copied()
        .filter(|r| reporting(r.reported_age_s, rules))
        .collect();
    if pool.is_empty() {
        pool = usable;
    }
    let mut far_off: BTreeSet<&str> = BTreeSet::new();
    let values =
        |pool: &[&TimedReading]| -> Vec<f64> { pool.iter().filter_map(|r| r.value).collect() };
    if let Some((units, share)) = rules.far
        && pool.len() >= 3
        && let Some(middle) = pynum::median(&values(&pool))
    {
        let limit = pynum::max(units, share * middle.abs());
        let is_far = |r: &TimedReading| r.value.is_some_and(|v| (v - middle).abs() > limit);
        if !pool.iter().all(|r| is_far(r)) {
            far_off = pool
                .iter()
                .filter(|r| is_far(r))
                .map(|r| r.entity_id.as_str())
                .collect();
            pool.retain(|r| !is_far(r));
        }
    }

    let extreme = matches!(method, ProbeMethod::Lowest | ProbeMethod::Highest);
    let steered_by = if extreme && pool.len() < PROBE_EXTREME_MIN {
        ProbeMethod::Median
    } else {
        method
    };
    let vals = values(&pool);
    let mut out = ZoneFusion {
        probes,
        spread: vals
            .iter()
            .copied()
            .reduce(pynum::max)
            .zip(vals.iter().copied().reduce(pynum::min))
            .map(|(hi, lo)| pynum::round2(hi - lo)),
        method,
        steered_by,
        ec_type,
        unchanged_s: pool
            .iter()
            .filter_map(|r| r.changed_age_s)
            .reduce(pynum::min),
        ..Default::default()
    };
    for r in &rows {
        let id = r.entity_id.as_str();
        let far = far_off.contains(id);
        let used = pool.iter().any(|x| x.entity_id == id);
        if !used {
            let reason = if far { "far from the others" } else { why(r) };
            excluded.insert(id.into(), reason.into());
        }
        let reason = if far {
            ProbeReason::ExcludedOutlier
        } else if sane(r.value).is_some() && !within(r.value, rules) {
            ProbeReason::OutOfRange
        } else if sane(r.value).is_none() || !reporting(r.reported_age_s, rules) {
            ProbeReason::Stale
        } else {
            ProbeReason::Fresh
        };
        let quality = match (used, reason) {
            (false, _) => ProbeQuality::Bad,
            (true, ProbeReason::Fresh) => ProbeQuality::Good,
            (true, _) => ProbeQuality::Suspect,
        };
        out.quality.insert(id.into(), (quality, reason));
    }
    out.excluded = excluded;
    out.used = pool.iter().map(|r| r.entity_id.clone()).collect();
    out.used.sort();

    let fused = if pool.len() == rows.len() {
        let fused = combine(&vals, steered_by);
        offsets.clear();
        if let Some(f) = fused {
            offsets.extend(
                pool.iter()
                    .zip(&vals)
                    .map(|(r, v)| (r.entity_id.clone(), v - f)),
            );
        }
        fused
    } else {
        let shifted: Vec<f64> = pool
            .iter()
            .zip(&vals)
            .map(|(r, v)| v - offsets.get(&r.entity_id).unwrap_or(&0.0))
            .collect();
        combine(&shifted, steered_by).map(|f| pynum::max(rules.lo, pynum::min(rules.hi, f)))
    };
    out.value = fused.map(pynum::round2);
    out
}

/// Why a zone has no usable reading. In every case the zone takes the dead-probe path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingFault {
    NoReading,
    OutOfRange,
    /// Unchanged for longer than `SENSOR_MAX_AGE_S`.
    Flat,
    /// Stamped in the future: the clocks do not agree.
    Future,
    /// No time for the reading, so nothing says how old it is.
    NoTime,
}

impl ReadingFault {
    pub fn code(self) -> &'static str {
        match self {
            ReadingFault::Flat => "CS-101",
            ReadingFault::OutOfRange => "CS-103",
            ReadingFault::NoReading | ReadingFault::Future | ReadingFault::NoTime => "CS-102",
        }
    }
}

/// The reading when it can be steered on. `unchanged_s` is the time since the value last changed
/// (`ZoneFusion::unchanged_s`): a healthy probe under a drinking plant moves within `max_age_s`,
/// however often it is polled.
pub fn usable_reading(
    value: Option<f64>,
    unchanged_s: Option<f64>,
    range: (f64, f64),
    max_age_s: f64,
) -> Result<f64, ReadingFault> {
    let v = sane(value).ok_or(ReadingFault::NoReading)?;
    if v < range.0 || v > range.1 {
        return Err(ReadingFault::OutOfRange);
    }
    match unchanged_s.filter(|a| !a.is_nan()) {
        None => Err(ReadingFault::NoTime),
        Some(a) if a < -MAX_FUTURE_S => Err(ReadingFault::Future),
        Some(a) if a > max_age_s => Err(ReadingFault::Flat),
        Some(_) => Ok(v),
    }
}

/// Has a zone's reading stood still since its last shot (five or more readings, all the same)? The
/// P1 stall rule then does not read a flat ramp as a full slab (`ZoneSnapshot::p1_probe_suspect`).
pub fn unmoved_since_shot(window: &[(f64, f64)], last_shot_s: Option<f64>) -> bool {
    let Some(shot) = last_shot_s else {
        return false;
    };
    let since: Vec<f64> = window
        .iter()
        .filter(|(t, _)| *t > shot)
        .map(|(_, v)| *v)
        .collect();
    since.len() >= 5 && since.iter().all(|v| *v == since[0])
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeReading {
    pub entity_id: String,
    pub value: Option<f64>,
    pub offset: f64,
    pub stale: bool,
    pub flat: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FusedReading {
    pub value: Option<f64>,
    pub used_probes: Vec<String>,
    pub excluded_probes: Vec<(String, String)>,
}

/// Fuse multiple probes in a zone into one outlier-resistant reading.
/// Excludes stale, flat, unavailable, out-of-range, and strong outliers (> max_spread from median when >= 3 probes).
pub fn fuse_probes(
    probes: &[ProbeReading],
    valid_range: (f64, f64),
    max_spread: f64,
) -> FusedReading {
    let mut valid: Vec<(String, f64)> = Vec::new();
    let mut excluded: Vec<(String, String)> = Vec::new();

    for p in probes {
        if p.stale {
            excluded.push((p.entity_id.clone(), "stale".into()));
            continue;
        }
        if p.flat {
            excluded.push((p.entity_id.clone(), "flat reading (CS-101)".into()));
            continue;
        }
        let Some(raw) = p.value.filter(|v| v.is_finite()) else {
            excluded.push((p.entity_id.clone(), "unavailable (CS-102)".into()));
            continue;
        };
        let adj = raw + p.offset;
        if adj < valid_range.0 || adj > valid_range.1 {
            excluded.push((
                p.entity_id.clone(),
                format!(
                    "out of range [{}, {}] (CS-103)",
                    valid_range.0, valid_range.1
                ),
            ));
            continue;
        }
        valid.push((p.entity_id.clone(), adj));
    }

    if valid.is_empty() {
        return FusedReading {
            value: None,
            used_probes: Vec::new(),
            excluded_probes: excluded,
        };
    }

    if valid.len() >= 3 {
        let mut sorted: Vec<f64> = valid.iter().map(|(_, v)| *v).collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let med = sorted[sorted.len() / 2];
        let mut kept = Vec::new();
        for (id, v) in valid {
            if (v - med).abs() > max_spread {
                excluded.push((id, format!("outlier ({v:.1} vs median {med:.1})")));
            } else {
                kept.push((id, v));
            }
        }
        valid = kept;
    }

    if valid.is_empty() {
        return FusedReading {
            value: None,
            used_probes: Vec::new(),
            excluded_probes: excluded,
        };
    }

    let mut vals: Vec<f64> = valid.iter().map(|(_, v)| *v).collect();
    vals.sort_by(|a, b| a.total_cmp(b));
    let mid = vals.len() / 2;
    let fused = if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        (vals[mid - 1] + vals[mid]) / 2.0
    };

    FusedReading {
        value: Some((fused * 100.0).round() / 100.0),
        used_probes: valid.into_iter().map(|(id, _)| id).collect(),
        excluded_probes: excluded,
    }
}

/// Whether the last `min_samples` samples stand still. It counts samples, not time, so its meaning
/// moves with the poll rate: never steer on it. A live zone uses `usable_reading`.
pub fn is_probe_flat(samples: &[f64], min_samples: usize, eps: f64) -> bool {
    if samples.len() < min_samples {
        return false;
    }
    let slice = &samples[samples.len() - min_samples..];
    let Some(first) = slice.first().copied() else {
        return false;
    };
    slice.iter().all(|v| (v - first).abs() <= eps)
}

/// Pick the recipe-closest healthy sibling zone (nearest p1_target; tie -> lowest zone id).
pub fn pick_sibling(blind_p1_target: f64, healthy: &[(u32, f64)]) -> Option<u32> {
    healthy
        .iter()
        .min_by(|&(z1, t1), &(z2, t2)| {
            (t1 - blind_p1_target)
                .abs()
                .total_cmp(&(t2 - blind_p1_target).abs())
                .then_with(|| z1.cmp(z2))
        })
        .map(|&(z, _)| z)
}

/// True iff last-known-good feed EC timestamp is younger than `grace_min` minutes (fail-closed on None).
pub fn feed_grace_ok(now_ts: f64, last_good_ts: Option<f64>, grace_min: f64) -> bool {
    let Some(last) = last_good_ts else {
        return false;
    };
    (now_ts - last) < grace_min * 60.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlierWarning {
    pub zone_id: u32,
    pub daily_vol: f64,
    pub room_median: f64,
    pub reason: String,
}

/// Flag any zone drinking < 40% of the cross-zone median daily volume (when median >= 5L).
pub fn cross_zone_outliers(zones: &[(u32, f64)]) -> Vec<OutlierWarning> {
    if zones.len() < 2 {
        return Vec::new();
    }
    let mut vols: Vec<f64> = zones.iter().map(|(_, v)| *v).collect();
    vols.sort_by(|a, b| a.total_cmp(b));
    let med = vols[vols.len() / 2];
    if med < 5.0 {
        return Vec::new();
    }
    zones
        .iter()
        .filter(|(_, v)| *v < 0.4 * med)
        .map(|&(zone_id, v)| OutlierWarning {
            zone_id,
            daily_vol: v,
            room_median: med,
            reason: format!(
                "Zone {zone_id} {}L vs ~{}L on the other rows — under-drinking (probe/valve/delivery?)",
                pynum::fixed(v, 0),
                pynum::fixed(med, 0)
            ),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VmaxResult {
    pub vmax: Option<f64>,
    pub confidence: f64,
}

/// Detect P1 wet-up ceiling (Vmax) from an ordered series of post-shot VWC readings.
pub fn detect_vmax(
    wetup_vwc: &[f64],
    min_points: usize,
    plateau_delta: f64,
    plateau_runs: usize,
) -> VmaxResult {
    let pts: Vec<f64> = wetup_vwc
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    if pts.len() < min_points {
        return VmaxResult {
            vmax: None,
            confidence: 0.0,
        };
    }
    let deltas: Vec<f64> = pts.windows(2).map(|w| w[1] - w[0]).collect();
    let mut run = 0usize;
    let mut plateau_at = None;
    for (i, &d) in deltas.iter().enumerate() {
        if d <= plateau_delta {
            run += 1;
            if run >= plateau_runs {
                plateau_at = Some(i + 1);
                break;
            }
        } else {
            run = 0;
        }
    }
    let Some(pat) = plateau_at else {
        return VmaxResult {
            vmax: None,
            confidence: 0.0,
        };
    };
    let vmax = pts[..=pat].iter().copied().reduce(pynum::max);
    let split = (pat + 1).saturating_sub(plateau_runs).min(deltas.len());
    let tail = &deltas[split..(pat + 1).clamp(split, deltas.len())];
    let mean = |v: Vec<f64>| {
        let n = v.len() as f64;
        (n > 0.0).then(|| pynum::sum(v) / n)
    };
    let early = deltas[..split]
        .iter()
        .copied()
        .filter(|&d| d > 0.0)
        .collect();
    let early_rate = mean(early).unwrap_or(plateau_delta);
    let tail_rate = mean(tail.iter().map(|d| d.abs()).collect()).unwrap_or(0.0);
    let contrast = if early_rate > 0.0 {
        1.0 - tail_rate / early_rate
    } else {
        0.0
    };
    let unit = |v: f64| pynum::max(0.0, pynum::min(1.0, v));
    let coverage = pynum::min(pts.len() as f64 / 8.0, 1.0);
    let conf = 0.65 * unit(contrast) + 0.35 * coverage;
    VmaxResult {
        vmax: vmax.map(pynum::round1),
        confidence: pynum::round2(unit(conf)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_fusion_excludes_outlier_and_stale() {
        let probes = vec![
            ProbeReading {
                entity_id: "sensor.z1_p1".into(),
                value: Some(58.0),
                offset: 0.0,
                stale: false,
                flat: false,
            },
            ProbeReading {
                entity_id: "sensor.z1_p2".into(),
                value: Some(59.0),
                offset: 0.0,
                stale: false,
                flat: false,
            },
            ProbeReading {
                entity_id: "sensor.z1_p3".into(),
                value: Some(20.0),
                offset: 0.0,
                stale: false,
                flat: false,
            },
            ProbeReading {
                entity_id: "sensor.z1_p4".into(),
                value: Some(58.5),
                offset: 0.0,
                stale: true,
                flat: false,
            },
        ];
        let fused = fuse_probes(&probes, (0.0, 100.0), 10.0);
        assert_eq!(fused.value, Some(58.5));
        assert_eq!(fused.used_probes.len(), 2);
        assert_eq!(fused.excluded_probes.len(), 2);
    }
    fn probe(id: &str, value: f64, reported: f64, changed: f64) -> TimedReading {
        TimedReading {
            entity_id: id.into(),
            value: Some(value),
            reported_age_s: Some(reported),
            changed_age_s: Some(changed),
            ..Default::default()
        }
    }

    /// The bug this replaces: twenty 15 s samples of a slab drying slower than the probe's
    /// resolution made a healthy probe "flat" after five minutes.
    #[test]
    fn a_steady_probe_is_not_flat_until_twenty_minutes_whatever_the_poll_rate() {
        assert!(
            is_probe_flat(&[55.0; 20], 20, 0.01),
            "the old rule, at five minutes"
        );
        let read = |age| {
            let f = fuse_zone(
                &[probe("a", 55.0, 1.0, age)],
                &mut BTreeMap::new(),
                &VWC_FUSION,
                ProbeMethod::Median,
            );
            usable_reading(f.value, f.unchanged_s, (0.0, 100.0), SENSOR_MAX_AGE_S)
        };
        assert_eq!(read(300.0), Ok(55.0));
        assert_eq!(read(1200.0), Ok(55.0));
        assert_eq!(read(1200.1), Err(ReadingFault::Flat));
        assert_eq!(read(-61.0), Err(ReadingFault::Future));
    }

    #[test]
    fn one_live_probe_keeps_the_zone_from_reading_flat() {
        let f = fuse_zone(
            &[probe("a", 55.0, 1.0, 9000.0), probe("b", 57.0, 1.0, 30.0)],
            &mut BTreeMap::new(),
            &VWC_FUSION,
            ProbeMethod::Median,
        );
        assert_eq!((f.value, f.unchanged_s), (Some(56.0), Some(30.0)));
    }

    #[test]
    fn a_probe_that_stops_reporting_does_not_step_the_zone() {
        let mut offsets = BTreeMap::new();
        let both = [probe("a", 40.0, 60.0, 60.0), probe("b", 46.0, 60.0, 60.0)];
        let f = fuse_zone(&both, &mut offsets, &VWC_FUSION, ProbeMethod::Median);
        assert_eq!(f.value, Some(43.0));
        let one = [probe("a", 39.0, 0.0, 0.0), probe("b", 46.0, 1800.0, 1800.0)];
        let f = fuse_zone(&one, &mut offsets, &VWC_FUSION, ProbeMethod::Median);
        assert_eq!(f.value, Some(42.0));
        assert_eq!(f.excluded["b"], "not reporting");
    }

    #[test]
    fn a_dead_zone_never_reads_a_number() {
        let read = |v, age| usable_reading(v, age, (0.0, 100.0), SENSOR_MAX_AGE_S).unwrap_err();
        assert_eq!(read(None, Some(0.0)).code(), "CS-102");
        assert_eq!(read(Some(f64::NAN), Some(0.0)).code(), "CS-102");
        assert_eq!(read(Some(100.5), Some(0.0)).code(), "CS-103");
        assert_eq!(read(Some(50.0), None), ReadingFault::NoTime);
        assert_eq!(read(Some(50.0), Some(f64::NAN)), ReadingFault::NoTime);
    }
}
