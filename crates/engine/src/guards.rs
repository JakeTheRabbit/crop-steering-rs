use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::pynum;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShotPriority {
    Rescue = 0,
    Steering = 1,
    Timer = 2,
    Manual = 3,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuedIntent {
    pub zone_id: u32,
    pub priority: ShotPriority,
    pub requested_at_ms: i64,
    pub demand_lph: f64,
}

/// Litres per hour a zone draws while its valve is open.
pub fn zone_demand_lph(plant_count: u32, drippers_per_plant: u32, dripper_flow_rate: f64) -> f64 {
    (plant_count as f64) * (drippers_per_plant as f64) * dripper_flow_rate
}

/// True when one more zone fits within concurrency and pump flow limits.
pub fn capacity_ok(
    running_lph: &[f64],
    this_lph: f64,
    max_flow_lph: Option<f64>,
    max_concurrent: usize,
) -> bool {
    if running_lph.len() + 1 > max_concurrent {
        return false;
    }
    match max_flow_lph {
        None => true,
        Some(max_f) => pynum::sum(running_lph.iter().copied()) + this_lph <= max_f,
    }
}

/// Worst-case simultaneous flow across up to `max_concurrent` zones respecting exclusive groups.
pub fn worst_case_lph(
    zones: &HashMap<u32, f64>,
    groups: &HashMap<u32, Option<String>>,
    max_concurrent: usize,
) -> f64 {
    let mut candidates: Vec<f64> = Vec::new();
    let mut largest: HashMap<&str, f64> = HashMap::new();
    for (&zone, &lph) in zones {
        match groups.get(&zone).and_then(|g| g.as_deref()) {
            None => candidates.push(lph),
            Some(group) => {
                largest
                    .entry(group)
                    .and_modify(|cur| {
                        if lph > *cur {
                            *cur = lph;
                        }
                    })
                    .or_insert(lph);
            }
        }
    }
    candidates.extend(largest.values().copied());
    candidates.sort_by(|a, b| b.total_cmp(a));
    pynum::sum(candidates.into_iter().take(max_concurrent))
}

/// Stable ordering: priority (Rescue > Steering > Timer > Manual), then FIFO.
pub fn order_intents(intents: &[QueuedIntent]) -> Vec<QueuedIntent> {
    let mut out = intents.to_vec();
    out.sort_by_key(|i| (i.priority, i.requested_at_ms));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_and_priority_ordering() {
        assert!(capacity_ok(&[40.0], 30.0, Some(100.0), 2));
        assert!(!capacity_ok(&[40.0], 70.0, Some(100.0), 2));
        assert!(!capacity_ok(&[40.0], 10.0, Some(100.0), 1));

        let items = vec![
            QueuedIntent {
                zone_id: 2,
                priority: ShotPriority::Manual,
                requested_at_ms: 10,
                demand_lph: 10.0,
            },
            QueuedIntent {
                zone_id: 1,
                priority: ShotPriority::Rescue,
                requested_at_ms: 20,
                demand_lph: 10.0,
            },
        ];
        let ordered = order_intents(&items);
        assert_eq!(ordered[0].zone_id, 1);
    }
}
