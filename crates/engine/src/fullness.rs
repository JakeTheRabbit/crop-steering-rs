//! Watering to full, by what the slab does and not by a number someone typed.
//!
//! Field capacity is not a fixed figure: it is what the slabs reach after solid P1 shots, when the
//! moisture stops rising. The peak found there is what P2 re-waters under (see
//! `learner::maintenance_from_p1`). Plants differ in size, so a plateau at the probes does not prove
//! the driest slab is full: an overshoot carries runoff to all of them.
//!
//! This goes beyond the Python engine, so it does nothing until `FullnessConfig::enabled` is set.
//! It sizes shots and never fires one: every gate and cap of the controller still applies.

use serde::{Deserialize, Serialize};

use crate::pynum;

/// A P1 of this many shots ends whatever else says go on: a valve that gives a drop a shot never
/// reaches the litres cap.
pub const MAX_P1_SHOTS: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FullnessConfig {
    pub enabled: bool,
    /// A shot that lifts a probe by less than this many VWC points left it flat.
    pub flat_rise_pts: f64,
    /// Flat shots in a row, on every trusted probe, that make a plateau.
    pub flat_shots_needed: u32,
    /// Water given past the plateau, % of the substrate.
    pub overshoot_pct: f64,
    /// The largest single overshoot shot, % of the substrate.
    pub overshoot_shot_pct: f64,
    /// All water of this P1, the ramp included, stays within this.
    pub max_p1_litres: f64,
    /// Fewer trusted probes than this are no evidence of a full slab.
    pub min_probes: usize,
}

impl Default for FullnessConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            flat_rise_pts: 0.5,
            flat_shots_needed: 2,
            overshoot_pct: 5.0,
            overshoot_shot_pct: 2.5,
            max_p1_litres: 0.0, // no water until a limit is set for the zone
            min_probes: 1,
        }
    }
}

impl FullnessConfig {
    fn usable(&self) -> bool {
        self.flat_rise_pts.is_finite()
            && self.flat_rise_pts > 0.0
            && self.flat_shots_needed > 0
            && self.overshoot_pct.is_finite()
            && self.overshoot_pct >= 0.0
            && self.overshoot_shot_pct.is_finite()
            && self.overshoot_shot_pct > 0.0
            && self.max_p1_litres.is_finite()
            && self.max_p1_litres > 0.0
            && self.min_probes > 0
    }
}

/// One probe's settled readings around one shot. `None` = no reading then.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeStep {
    pub entity_id: String,
    pub before: Option<f64>,
    pub after: Option<f64>,
}

/// One P1 shot of this ramp that ended and settled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct P1Shot {
    pub litres: f64,
    /// Every probe trusted for the zone at P1's start, one entry each.
    pub probes: Vec<ProbeStep>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FullnessInput<'a> {
    /// This P1's shots so far, oldest first.
    pub shots: &'a [P1Shot],
    pub substrate_l: f64,
    /// The next ramp shot the ordinary P1 rule would give, litres.
    pub next_ramp_l: f64,
    /// Has the sump shown runoff since P1 began? `None` = nothing measures it.
    pub runoff_seen: Option<bool>,
    /// The table is not draining (CS-310).
    pub backed_up: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// Not enabled, or settings that cannot be used.
    Off,
    /// A size, a substrate or a shot that is not a number above 0.
    BadInput,
    BackedUp,
    /// A probe that was read in this P1 is missing, or fewer than `min_probes` are.
    ProbeMissing,
    /// The next shot does not fit in `max_p1_litres`.
    LitresCap,
    /// `MAX_P1_SHOTS`.
    ShotLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum FullnessStep {
    /// Still taking water: give the ordinary ramp shot.
    KeepRamping,
    /// The plateau is reached: give this much more, for runoff at every plant.
    Overshoot { size_pct: f64, litres: f64 },
    /// Full. `runoff_confirmed` false: tell the grower, never water for it.
    Done {
        p1_peak: f64,
        runoff_confirmed: bool,
    },
    /// No more water. `p1_peak` is the peak when the plateau was reached before the stop.
    Stop {
        reason: StopReason,
        p1_peak: Option<f64>,
    },
}

/// Do all these shots leave every probe flat? Each probe is judged on its own trace: the mean of one
/// probe rising and one falling is flat, and neither slab is full.
fn plateau(shots: &[P1Shot], flat_rise: f64) -> bool {
    shots.iter().all(|shot| {
        shot.probes.iter().all(|p| {
            p.before
                .zip(p.after)
                .is_some_and(|(before, after)| after - before < flat_rise)
        })
    })
}

/// What to do after the last settled P1 shot. Pure, and decided from the whole ramp each time, so a
/// restart loses nothing and no counter can drift.
///
/// Every shot asked for fits in what is left of `max_p1_litres`, and each one given uses some of it
/// up, so the ramp always ends.
pub fn fullness_step(input: &FullnessInput, cfg: &FullnessConfig) -> FullnessStep {
    use FullnessStep::{Done, KeepRamping, Overshoot, Stop};
    let stop = |reason| Stop {
        reason,
        p1_peak: None,
    };
    if !cfg.enabled || !cfg.usable() {
        return stop(StopReason::Off);
    }
    if input.backed_up {
        return stop(StopReason::BackedUp);
    }
    let positive = |v: f64| v.is_finite() && v > 0.0;
    if !positive(input.substrate_l)
        || !positive(input.next_ramp_l)
        || !input.shots.iter().all(|s| positive(s.litres))
    {
        return stop(StopReason::BadInput);
    }
    let left = cfg.max_p1_litres - pynum::sum(input.shots.iter().map(|s| s.litres));
    let ramp = || {
        if input.next_ramp_l > left {
            stop(StopReason::LitresCap)
        } else if input.shots.len() >= MAX_P1_SHOTS {
            stop(StopReason::ShotLimit)
        } else {
            KeepRamping
        }
    };
    let Some((first, last)) = input.shots.first().zip(input.shots.last()) else {
        return ramp();
    };
    // The probes P1 began with are the ones it ends on: losing the dry one would look like a plateau.
    let read = |v: Option<f64>| v.is_some_and(f64::is_finite);
    let same = |shot: &P1Shot| {
        shot.probes.len() == first.probes.len()
            && first.probes.iter().all(|p| {
                shot.probes
                    .iter()
                    .any(|q| q.entity_id == p.entity_id && read(q.before) && read(q.after))
            })
    };
    if first.probes.len() < cfg.min_probes || !input.shots.iter().all(same) {
        return stop(StopReason::ProbeMissing);
    }

    // Everything after the first plateau is overshoot, so a probe that twitches later cannot send
    // the zone back to ramping.
    let need = cfg.flat_shots_needed as usize;
    let full_at =
        (need..=input.shots.len()).find(|&n| plateau(&input.shots[n - need..n], cfg.flat_rise_pts));
    let Some(full_at) = full_at else {
        return ramp();
    };
    let settled: Vec<f64> = last.probes.iter().filter_map(|p| p.after).collect();
    let Some(p1_peak) = pynum::median(&settled) else {
        return stop(StopReason::ProbeMissing);
    };
    let want = cfg.overshoot_pct / 100.0 * input.substrate_l;
    let owed = want - pynum::sum(input.shots[full_at..].iter().map(|s| s.litres));
    // Shots run whole seconds: a remainder under a twentieth is that rounding, not a shot.
    if owed <= want * 0.05 {
        return Done {
            p1_peak,
            runoff_confirmed: input.runoff_seen == Some(true),
        };
    }
    let litres = pynum::min(owed, cfg.overshoot_shot_pct / 100.0 * input.substrate_l);
    let reason = if litres > left {
        StopReason::LitresCap
    } else if input.shots.len() >= MAX_P1_SHOTS {
        StopReason::ShotLimit
    } else {
        return Overshoot {
            size_pct: litres / input.substrate_l * 100.0,
            litres,
        };
    };
    Stop {
        reason,
        p1_peak: Some(p1_peak),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learner::maintenance_from_p1;

    const SUBSTRATE_L: f64 = 100.0;

    fn cfg() -> FullnessConfig {
        FullnessConfig {
            enabled: true,
            max_p1_litres: 60.0,
            ..Default::default()
        }
    }

    /// A 3 L shot with (before, after) per probe.
    fn shot(probes: &[(f64, f64)]) -> P1Shot {
        P1Shot {
            litres: 3.0,
            probes: probes
                .iter()
                .enumerate()
                .map(|(i, &(b, a))| ProbeStep {
                    entity_id: format!("sensor.p{i}"),
                    before: Some(b),
                    after: Some(a),
                })
                .collect(),
        }
    }

    fn step(shots: &[P1Shot], runoff_seen: Option<bool>, cfg: &FullnessConfig) -> FullnessStep {
        fullness_step(
            &FullnessInput {
                shots,
                substrate_l: SUBSTRATE_L,
                next_ramp_l: 3.0,
                runoff_seen,
                backed_up: false,
            },
            cfg,
        )
    }

    fn stopped(s: FullnessStep) -> StopReason {
        match s {
            FullnessStep::Stop { reason, .. } => reason,
            other => panic!("still going: {other:?}"),
        }
    }

    #[test]
    fn ramps_to_the_plateau_then_overshoots_then_hands_over_the_peak() {
        let mut shots = vec![shot(&[(50.0, 56.0)]), shot(&[(56.0, 60.0)])];
        assert_eq!(step(&shots, None, &cfg()), FullnessStep::KeepRamping);
        shots.push(shot(&[(60.0, 60.3)]));
        assert_eq!(step(&shots, None, &cfg()), FullnessStep::KeepRamping);
        shots.push(shot(&[(60.3, 60.4)]));
        for _ in 0..2 {
            let next = step(&shots, None, &cfg());
            let FullnessStep::Overshoot { size_pct, litres } = next else {
                panic!("{next:?}");
            };
            assert_eq!((size_pct, litres), (2.5, 2.5));
            shots.push(P1Shot {
                litres,
                ..shot(&[(60.4, 61.2)]) // a rise now does not restart the ramp
            });
        }
        let done = |runoff_confirmed| FullnessStep::Done {
            p1_peak: 61.2,
            runoff_confirmed,
        };
        assert_eq!(step(&shots, Some(true), &cfg()), done(true));
        // No sign of runoff: say so, and water no more.
        assert_eq!(step(&shots, Some(false), &cfg()), done(false));
        assert_eq!(step(&shots, None, &cfg()), done(false));
        let band = maintenance_from_p1(Some(61.2), Some(60.0), Some(1.0), Some(3.0), Some(40.0));
        assert_eq!(band.unwrap().rewater, Some(58.2));
    }

    #[test]
    fn probes_far_apart_never_average_into_a_plateau() {
        // One rises as much as the other falls: the mean is flat, the dry slab is not full.
        let shots = vec![
            shot(&[(40.0, 43.0), (70.0, 67.0)]),
            shot(&[(43.0, 46.0), (67.0, 64.0)]),
        ];
        assert_eq!(step(&shots, None, &cfg()), FullnessStep::KeepRamping);
    }

    #[test]
    fn one_flat_shot_between_rises_is_no_plateau() {
        let shots = vec![
            shot(&[(50.0, 50.1)]),
            shot(&[(50.1, 55.0)]),
            shot(&[(55.0, 55.1)]),
        ];
        assert_eq!(step(&shots, None, &cfg()), FullnessStep::KeepRamping);
    }

    #[test]
    fn stops_on_a_missing_probe_a_full_table_or_when_not_asked() {
        let mut shots = vec![shot(&[(40.0, 45.0), (60.0, 60.1)]), shot(&[(60.1, 60.2)])];
        assert_eq!(
            stopped(step(&shots, None, &cfg())),
            StopReason::ProbeMissing
        );
        shots[1] = shot(&[(45.0, f64::NAN), (60.1, 60.2)]);
        assert_eq!(
            stopped(step(&shots, None, &cfg())),
            StopReason::ProbeMissing
        );
        let two = FullnessConfig {
            min_probes: 2,
            ..cfg()
        };
        let one_probe = [shot(&[(50.0, 55.0)])];
        assert_eq!(
            stopped(step(&one_probe, None, &two)),
            StopReason::ProbeMissing
        );
        let input = FullnessInput {
            shots: &one_probe,
            substrate_l: SUBSTRATE_L,
            next_ramp_l: 3.0,
            runoff_seen: None,
            backed_up: true,
        };
        assert_eq!(stopped(fullness_step(&input, &cfg())), StopReason::BackedUp);
        assert_eq!(
            stopped(step(&one_probe, None, &FullnessConfig::default())),
            StopReason::Off
        );
        let no_cap = FullnessConfig {
            enabled: true,
            ..Default::default()
        };
        assert_eq!(stopped(step(&one_probe, None, &no_cap)), StopReason::Off);
    }

    #[test]
    fn the_cap_before_the_overshoot_still_gives_the_peak() {
        let tight = FullnessConfig {
            max_p1_litres: 7.0,
            ..cfg()
        };
        let shots = vec![shot(&[(60.0, 60.1)]), shot(&[(60.1, 60.2)])];
        assert_eq!(
            step(&shots, None, &tight),
            FullnessStep::Stop {
                reason: StopReason::LitresCap,
                p1_peak: Some(60.2)
            }
        );
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }

        fn between(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.next()
        }
    }

    /// Any probes, any settings, any shot cut short: the water stays within the cap and the ramp ends.
    #[test]
    fn never_passes_the_cap_and_always_ends() {
        let mut r = Rng(0x9e37_79b9_7f4a_7c15);
        let (mut done, mut capped, mut limited) = (0, 0, 0);
        for _ in 0..50_000 {
            let cfg = FullnessConfig {
                enabled: true,
                flat_rise_pts: r.between(0.05, 3.0),
                flat_shots_needed: r.between(1.0, 5.0) as u32,
                overshoot_pct: r.between(0.0, 12.0),
                overshoot_shot_pct: r.between(0.1, 6.0),
                max_p1_litres: r.between(1.0, 80.0),
                min_probes: 1,
            };
            let substrate_l = r.between(10.0, 600.0);
            let probes = r.between(1.0, 4.0) as usize;
            let (rise, weak) = (r.between(0.0, 6.0), r.next() < 0.1);
            let mut shots: Vec<P1Shot> = Vec::new();
            let mut total = 0.0;
            for turn in 0.. {
                assert!(turn <= MAX_P1_SHOTS, "never ended");
                let next_ramp_l = r.between(0.01, 0.06) * substrate_l;
                let input = FullnessInput {
                    shots: &shots,
                    substrate_l,
                    next_ramp_l,
                    runoff_seen: [None, Some(false), Some(true)][(r.next() * 3.0) as usize],
                    backed_up: r.next() < 0.002,
                };
                let asked = match fullness_step(&input, &cfg) {
                    FullnessStep::KeepRamping => next_ramp_l,
                    FullnessStep::Overshoot { litres, size_pct } => {
                        assert!(litres > 0.0 && size_pct <= cfg.overshoot_shot_pct + 1e-9);
                        litres
                    }
                    FullnessStep::Done { p1_peak, .. } => {
                        assert!(p1_peak.is_finite());
                        done += 1;
                        break;
                    }
                    FullnessStep::Stop { reason, .. } => {
                        capped += usize::from(reason == StopReason::LitresCap);
                        limited += usize::from(reason == StopReason::ShotLimit);
                        break;
                    }
                };
                let litres = if weak {
                    asked * 0.001
                } else {
                    asked * r.between(0.5, 1.0)
                };
                total += litres;
                assert!(total <= cfg.max_p1_litres + 1e-9, "{total} over the cap");
                let base = 40.0 + turn as f64;
                let mut s = shot(&vec![(base, base); probes]);
                s.litres = litres;
                for p in &mut s.probes {
                    p.after = (r.next() > 0.002).then(|| base + r.between(-1.0, rise));
                }
                shots.push(s);
            }
        }
        assert!(
            done > 1000 && capped > 1000 && limited > 100,
            "{done} {capped} {limited}"
        );
    }
}
