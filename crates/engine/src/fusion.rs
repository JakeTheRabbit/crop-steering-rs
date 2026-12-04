use serde::{Deserialize, Serialize};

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
                format!("out of range [{}, {}] (CS-103)", valid_range.0, valid_range.1),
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

/// Detect whether a sequence of probe samples has remained flat (change < eps across >= min_samples).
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
                .then_with(|| z1.cmp(&z2))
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
                "Zone {zone_id} {v:.0}L vs ~{med:.0}L on other rows — under-drinking (probe/valve/delivery?)"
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
    let pts: Vec<f64> = wetup_vwc.iter().copied().filter(|v| v.is_finite()).collect();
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
    let vmax = pts[..=pat]
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let split = pat.saturating_sub(plateau_runs - 1);
    let early: Vec<f64> = deltas[..split].iter().copied().filter(|&d| d > 0.0).collect();
    let tail = &deltas[split..=pat.min(deltas.len() - 1)];
    let early_rate = if early.is_empty() {
        plateau_delta
    } else {
        early.iter().sum::<f64>() / early.len() as f64
    };
    let tail_rate = if tail.is_empty() {
        0.0
    } else {
        tail.iter().map(|d| d.abs()).sum::<f64>() / tail.len() as f64
    };
    let contrast = if early_rate > 0.0 {
        (1.0 - tail_rate / early_rate).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let coverage = (pts.len() as f64 / 8.0).min(1.0);
    let conf = (0.65 * contrast + 0.35 * coverage).clamp(0.0, 1.0);
    VmaxResult {
        vmax: Some((vmax * 10.0).round() / 10.0),
        confidence: (conf * 100.0).round() / 100.0,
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
}
