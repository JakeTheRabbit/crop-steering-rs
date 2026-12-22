use crate::pynum::{fixed, general, max, median, min, round1, round2};
use crate::types::{
    Decision, EC_FLUSH_FEED_MARGIN, P0_STALL_AFTER_MIN, P0_STALL_RATE_FLOOR, P1_RISE_GAIN_FRACTION,
    P1_STALL_BAND_PTS, P2Mode, Phase, Reason, ReasonKind, WaitingCondition, ZoneParams,
    ZoneSnapshot,
};

/// Median of a run of finite moisture readings, or `None` if empty.
pub fn settled_reading(readings: &[f64]) -> Option<f64> {
    let vals: Vec<f64> = readings.iter().copied().filter(|v| v.is_finite()).collect();
    median(&vals)
}

/// Returns `(rise, needed)` for the last P1 shot.
pub fn p1_rise(s: &ZoneSnapshot, p: &ZoneParams) -> (Option<f64>, f64) {
    let rise = match (s.vwc_settled, s.p1_settled_before_shot) {
        (Some(cur), Some(prev)) => Some(cur - prev),
        _ => s.p1_peak_before_shot.map(|prev| s.peak_vwc - prev),
    };
    let mut need = p.p1_rise_pts;
    if let Some(exp) = s.p1_expected_rise
        && exp.is_finite()
        && exp > 0.0
    {
        need = max(need, P1_RISE_GAIN_FRACTION * exp);
    }
    (rise, need)
}

/// Consecutive P1 ramp shots (including the last) whose rise was below required `need`.
pub fn p1_stall(s: &ZoneSnapshot, p: &ZoneParams) -> u32 {
    if s.vwc_settled.is_none() || s.p1_settled_before_shot.is_none() {
        return 0;
    }
    let (rise, need) = p1_rise(s, p);
    if rise.is_some_and(|r| r < need) {
        s.p1_flat_shots.saturating_add(1)
    } else {
        0
    }
}

/// Re-water threshold for the rest of a grow-day after P1 stalled at `stalled_at`.
pub fn p1_stall_rewater(stalled_at: f64, p2_threshold: f64, band: f64) -> f64 {
    let eff_band = if band.is_finite() && band > 0.0 {
        band
    } else {
        P1_STALL_BAND_PTS
    };
    round1(max(0.0, min(p2_threshold, stalled_at - eff_band)))
}

/// Effective P0 dryback percentage below peak.
pub fn p0_dryback(p: &ZoneParams) -> f64 {
    if p.p0_additional_dryback > 0.0 {
        p.p0_additional_dryback
    } else {
        p.dryback_target
    }
}

/// True when P0 dryback is stalled and `p0_stall_exit` is enabled.
pub fn p0_stalled(s: &ZoneSnapshot, p: &ZoneParams) -> bool {
    if !p.p0_stall_exit
        || s.phase_minutes < P0_STALL_AFTER_MIN
        || s.p1_probe_suspect
        || s.backed_up
        || s.peak_vwc <= 0.0
    {
        return false;
    }
    let rate = if s.dryback_rate.is_finite() {
        s.dryback_rate
    } else {
        0.0
    };
    if rate < P0_STALL_RATE_FLOOR {
        return true;
    }
    let remaining = max(0.0, s.vwc - s.peak_vwc * (1.0 - p0_dryback(p) / 100.0));
    s.phase_minutes + remaining / rate * 60.0 > p.p0_max_wait_min
}

/// Pore-EC goal for an active flush episode, never below `feed_ec + EC_FLUSH_FEED_MARGIN`.
pub fn ec_flush_goal(s: &ZoneSnapshot, p: &ZoneParams) -> Option<f64> {
    if p.ec_flush_target <= 0.0 {
        return None;
    }
    let feed = s.feed_ec.filter(|v| v.is_finite()).unwrap_or(0.0);
    Some(max(p.ec_flush_target, feed + EC_FLUSH_FEED_MARGIN))
}

pub fn p2_timed_size(p: &ZoneParams) -> f64 {
    if p.p2_timed_shot_size > 0.0 {
        p.p2_timed_shot_size
    } else {
        p.p2_shot_size
    }
}

pub fn p2_timed_ceiling(p: &ZoneParams) -> f64 {
    min(p.p1_target, p.field_capacity - 2.0)
}

/// Linear fraction (0..=1) of min-daily floor due by now.
pub fn floor_share(s: &ZoneSnapshot, p: &ZoneParams) -> f64 {
    let Some(hours_since_on) = s.hours_since_lights_on else {
        return 1.0;
    };
    let window = hours_since_on + s.hours_to_lights_off - p.min_floor_finish_h;
    if window <= 0.0 {
        return 1.0;
    }
    min(1.0, max(0.0, hours_since_on / window))
}

pub fn p3_dryback(p: &ZoneParams) -> f64 {
    p.p3_dryback_target.unwrap_or(p.dryback_target)
}

pub fn p3_hold_level(s: &ZoneSnapshot, p: &ZoneParams) -> Option<f64> {
    if !p.p3_hold || s.peak_vwc <= 0.0 {
        return None;
    }
    Some(s.peak_vwc * (1.0 - p3_dryback(p) / 100.0))
}

/// Scale shot size by pore EC relative to target.
pub fn ec_adjust(
    size: f64,
    ec: Option<f64>,
    target: f64,
    up: &[(f64, f64)],
    down: &[(f64, f64)],
) -> f64 {
    let Some(ec_val) = ec.filter(|v| v.is_finite()) else {
        return size;
    };
    if target <= 0.0 {
        return size;
    }
    let ratio = ec_val / target;
    for &(over, mult) in up {
        if ratio > over {
            return size * mult;
        }
    }
    for &(under, mult) in down {
        if ratio < under {
            return size * mult;
        }
    }
    size
}

/// Pure PID controller on pore-EC error returning `(offset, new_integral, error)`.
pub fn ec_pid(
    ec_smooth: f64,
    ec_target: f64,
    base_threshold: f64,
    mut integral: f64,
    prev_error: f64,
    gains: (f64, f64, f64),
    clamp_frac: f64,
) -> (f64, f64, f64) {
    let (kp, ki, kd) = gains;
    let error = ec_smooth - ec_target;
    integral += error;
    let lim = clamp_frac * base_threshold;
    if ki > 0.0 {
        integral = max(-lim / ki, min(lim / ki, integral));
    }
    let out = kp * error + ki * integral + kd * (error - prev_error);
    let out = max(-lim, min(lim, out));
    (round2(out), integral, error)
}

fn join_reason(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => String::new(),
        (false, true) => a.to_string(),
        (true, false) => b.to_string(),
        (false, false) => format!("{a} | {b}"),
    }
}

/// Pure P0–P3 irrigation decision step.
pub fn decide(s: &ZoneSnapshot, p: &ZoneParams) -> Decision {
    let mut phase = s.phase;
    let mut p2_thr = p.p2_threshold;
    let mut treason = String::new();

    let settled = s.ec_settled.is_some_and(|v| v.is_finite());
    let ec = if settled { s.ec_settled } else { s.ec };
    let ec_val = ec.filter(|v| v.is_finite());

    // ---- PHASE TRANSITIONS ----
    if !s.lights_on && phase != Phase::P3 {
        phase = Phase::P3;
        treason = "lights-off -> P3".into();
    } else if phase == Phase::P3 && (s.lights_just_on || (s.lights_on && s.new_grow_day)) {
        phase = Phase::P0;
        treason = if s.lights_just_on {
            "lights-on -> P0".into()
        } else {
            "new grow-day -> P0 (missed light edge)".into()
        };
    } else if matches!(phase, Phase::P1 | Phase::P2) && s.lights_on && s.new_grow_day {
        phase = Phase::P0;
        treason = "new grow-day -> P0 (reset)".into();
    } else if matches!(phase, Phase::P1 | Phase::P2)
        && p.p2_end_h_before_off > 0.0
        && s.hours_to_lights_off <= p.p2_end_h_before_off
    {
        phase = Phase::P3;
        treason = format!(
            "timed P2 end {}h<={}h to lights-off",
            fixed(s.hours_to_lights_off, 1),
            general(p.p2_end_h_before_off)
        );
    } else if phase == Phase::P0 {
        if s.vwc <= p.p3_emergency_floor {
            phase = Phase::P1;
            treason = format!(
                "P0 emergency bypass VWC {}<=floor {}",
                fixed(s.vwc, 0),
                fixed(p.p3_emergency_floor, 0)
            );
        } else if s.phase_minutes < p.p0_min_wait_min {
            // Minimum wait holds P0 open
        } else if s.dryback_pct >= p0_dryback(p) {
            phase = Phase::P1;
            treason = format!("P0 dryback done {}%", fixed(s.dryback_pct, 0));
        } else if p0_stalled(s, p) {
            phase = Phase::P1;
            treason = format!(
                "P0 stalled: dryback {} pts/h too slow to finish",
                fixed(s.dryback_rate, 2)
            );
        } else if s.phase_minutes >= p.p0_max_wait_min {
            phase = Phase::P1;
            treason = format!("P0 timeout {}min", fixed(s.phase_minutes, 0));
        }
    } else if phase == Phase::P1 {
        let p1_ceiling = min(p.p1_target, p.field_capacity);
        let reached = s.p1_reached || s.vwc >= p1_ceiling;
        let (rise, need) = p1_rise(s, p);
        let waited = s.minutes_since_shot >= p.p1_time_between_min;
        let stall_count = p1_stall(s, p);

        if s.shot_count >= p.p1_max_shots {
            phase = Phase::P2;
            treason = format!("P1 max shots {}/{}", s.shot_count, p.p1_max_shots);
        } else if !reached
            && p.p1_stall_shots > 0
            && waited
            && !s.backed_up
            && !s.p1_probe_suspect
            && s.shot_count >= p.p1_min_shots
            && stall_count >= p.p1_stall_shots
        {
            let at = max(
                s.vwc_settled.unwrap_or(s.vwc),
                s.p1_settled_before_shot.unwrap_or(s.vwc),
            );
            phase = Phase::P2;
            treason = format!(
                "P1 stalled at {}%: {} shots did not raise moisture",
                fixed(at, 1),
                stall_count
            );
            p2_thr = p1_stall_rewater(at, p2_thr, p.p1_stall_band);
        } else if reached && s.p1_extra_shots >= p.p1_max_extra_shots && waited {
            phase = Phase::P2;
            treason = format!(
                "P1 extra shots {}/{}",
                s.p1_extra_shots, p.p1_max_extra_shots
            );
        } else if reached && s.daily_vol >= p.max_daily_volume {
            phase = Phase::P2;
            treason = format!(
                "P1 at its target with the daily budget spent ({}/{}L)",
                fixed(s.daily_vol, 0),
                fixed(p.max_daily_volume, 0)
            );
        } else if reached
            && s.shot_count >= p.p1_min_shots
            && s.p1_extra_shots >= 1
            && waited
            && rise.is_some_and(|r| r < need)
        {
            let r = max(rise.unwrap_or(0.0), 0.0);
            let what = if s.vwc_settled.is_some() && s.p1_settled_before_shot.is_some() {
                "settled reading"
            } else {
                "peak"
            };
            phase = Phase::P2;
            treason = format!(
                "P1 full: the last shot raised the {} {} (< {})",
                what,
                fixed(r, 1),
                general(round2(need))
            );
        }
    } else if phase == Phase::P2
        && p.p2_end_h_before_off <= 0.0
        && s.uptime_min >= 10.0
        && s.vwc >= p.p3_emergency_floor
        && s.hours_to_lights_off <= 3.0
    {
        let rate = if s.dryback_rate > 0.0 {
            s.dryback_rate
        } else {
            0.1
        };
        let target_vwc = s.peak_vwc * (1.0 - p3_dryback(p) / 100.0);
        let remaining_points = max(0.0, s.vwc - target_vwc);
        let hours_needed = if s.peak_vwc > 0.0 {
            remaining_points / rate
        } else {
            f64::INFINITY
        };
        if hours_needed <= 12.0 && s.hours_to_lights_on <= hours_needed {
            phase = Phase::P3;
            treason = format!(
                "predictive P3 (need {}h, {}h to on)",
                fixed(hours_needed, 1),
                fixed(s.hours_to_lights_on, 1)
            );
        }
    }

    // ---- IRRIGATION DECISION ----
    let mut fire = false;
    let mut size = 0.0_f64;
    let mut ir = String::new();
    let mut kind = ReasonKind::Idle;

    let ec_gap = if settled {
        max(p.p2_min_interval_min, p.ec_settle_min)
    } else {
        p.p2_min_interval_min
    };
    let ec_gap_ok = s.minutes_since_shot >= ec_gap;
    let feed_val = s.feed_ec.filter(|v| v.is_finite());
    let dilutive = feed_val.zip(ec_val).is_some_and(|(feed, ec)| feed < ec) && !s.backed_up;
    let flush_ok = dilutive && s.vwc < p.field_capacity - 2.0;

    // PRIORITY 1: ANTI-LOCKOUT HIGH EC FLUSH
    if let Some(ec_now) = ec_val
        && ec_now >= p.max_ec
        && (flush_ok || !dilutive)
        && (feed_val.is_some() || s.backed_up)
    {
        if !dilutive {
            let why = if s.backed_up {
                "table not draining"
            } else {
                "feed not dilutive"
            };
            let msg = join_reason(
                &treason,
                &format!("BLOCK high EC {} — {} (self-clears)", fixed(ec_now, 1), why),
            );
            return Decision {
                phase,
                p2_threshold: round1(p2_thr),
                fire: false,
                size_pct: 0.0,
                reason: Reason::new(msg, ReasonKind::BlockHighEc, false),
            };
        }
        if ec_gap_ok {
            if !s.steering_held {
                let excess = max(ec_now - p.max_ec, 0.0);
                size = p.p2_shot_size * (1.5 + min(excess, 3.0) * 0.3);
                fire = true;
                ir = format!(
                    "FLUSH high EC {}>={} (anti-lockout)",
                    fixed(ec_now, 1),
                    fixed(p.max_ec, 1)
                );
                kind = ReasonKind::FlushHighEc;
            }
        } else {
            let msg = join_reason(
                &treason,
                &format!(
                    "HOLD high EC {} — flush draining ({}/{}min)",
                    fixed(ec_now, 1),
                    fixed(s.minutes_since_shot, 0),
                    fixed(ec_gap, 0)
                ),
            );
            return Decision {
                phase,
                p2_threshold: round1(p2_thr),
                fire: false,
                size_pct: 0.0,
                reason: Reason::new(msg, ReasonKind::HoldHighEc, false),
            };
        }
    }

    // PRIORITY 2: NORMAL PER-PHASE RULES
    if !fire && !s.steering_held {
        match phase {
            Phase::P0 => {
                if let Some(ec_now) = ec_val
                    && p.ec_target_p0 > 0.0
                    && ec_now / p.ec_target_p0 > p.p0_ec_flush_ratio
                    && dilutive
                    && ec_gap_ok
                {
                    fire = true;
                    size = p.p0_ec_flush_shot;
                    ir = format!("P0 EC flush {}", fixed(ec_now, 1));
                    kind = ReasonKind::P0EcFlush;
                }
            }
            Phase::P1 => {
                let p1_ceiling = min(p.p1_target, p.field_capacity);
                let reached = s.p1_reached || s.vwc >= p1_ceiling;
                if s.minutes_since_shot >= p.p1_time_between_min {
                    let raw = min(
                        p.p1_initial + p.p1_incr * s.shot_count as f64,
                        p.p1_initial + p.p1_incr * p.p1_max_shots as f64,
                    );
                    let (rise, _) = p1_rise(s, p);
                    if !reached {
                        ir = format!("P1 ramp VWC {}<{}", fixed(s.vwc, 0), fixed(p1_ceiling, 0));
                        kind = ReasonKind::P1Ramp;
                    } else if s.backed_up {
                        ir = "HOLD P1 extra shot: the table is not draining".into();
                        kind = ReasonKind::HoldBackedUp;
                    } else if s.p1_extra_shots == 0 || rise.is_none() {
                        ir = format!("P1 extra shot at the target {}", fixed(p1_ceiling, 0));
                        kind = ReasonKind::P1Extra;
                    } else {
                        ir = format!(
                            "P1 extra shot: the last one raised the peak {}",
                            fixed(rise.unwrap_or(0.0), 1)
                        );
                        kind = ReasonKind::P1Extra;
                    }
                    if kind != ReasonKind::HoldBackedUp {
                        fire = true;
                        size = ec_adjust(
                            raw,
                            ec_val,
                            p.ec_target_p1,
                            &p.ec_adjust_up,
                            &p.ec_adjust_down,
                        );
                    }
                }
            }
            Phase::P2 => {
                let goal = if s.ec_flushing {
                    ec_flush_goal(s, p)
                } else {
                    None
                };
                let timed = matches!(p.p2_mode, P2Mode::Timed | P2Mode::TimedGuarded);
                let topup_due = s.vwc < p2_thr && s.minutes_since_shot >= p.p2_time_between_min;
                let topup = ec_adjust(
                    p.p2_shot_size,
                    ec_val,
                    p.ec_target_p2,
                    &p.ec_adjust_up,
                    &p.ec_adjust_down,
                );
                if let Some(ec_now) = ec_val
                    && ec_now >= p.max_ec - 1.0
                    && flush_ok
                    && ec_gap_ok
                {
                    fire = true;
                    size = p.p2_shot_size * 1.5;
                    ir = format!("P2 rescue flush EC {}", fixed(ec_now, 1));
                    kind = ReasonKind::P2Rescue;
                } else if let Some(ec_now) = ec_val
                    && p.ec_target_p2 > 0.0
                    && ec_now / p.ec_target_p2 > p.p2_dilute_ratio
                    && dilutive
                    && ec_gap_ok
                {
                    fire = true;
                    size = p.p2_shot_size * 1.5;
                    ir = format!("P2 dilute EC {}", fixed(ec_now, 1));
                    kind = ReasonKind::P2Dilute;
                } else if let (Some(g), Some(ec_now)) = (goal, ec_val)
                    && ec_now > g
                    && flush_ok
                    && ec_gap_ok
                {
                    fire = true;
                    size = p.p2_shot_size * 1.5;
                    ir = format!("P2 flush to EC target {}>{}", fixed(ec_now, 1), fixed(g, 1));
                    kind = ReasonKind::P2Dilute;
                } else if timed {
                    let ceiling = p2_timed_ceiling(p);
                    let slot_open = s
                        .hours_since_lights_on
                        .is_none_or(|h| h >= p.p2_timed_first_h);
                    if p.p2_mode == P2Mode::TimedGuarded && topup_due {
                        fire = true;
                        size = topup;
                        ir = format!("P2 top-up VWC {}<{}", fixed(s.vwc, 0), fixed(p2_thr, 0));
                        kind = ReasonKind::P2Topup;
                    } else if slot_open && s.minutes_since_shot >= p.p2_timed_interval_min {
                        if p.p2_mode == P2Mode::TimedGuarded && s.vwc >= ceiling {
                            ir = format!(
                                "SKIP timed P2 shot: VWC {}>={} (ceiling)",
                                fixed(s.vwc, 1),
                                fixed(ceiling, 1)
                            );
                        } else {
                            fire = true;
                            size = p2_timed_size(p);
                            kind = ReasonKind::P2Timed;
                            ir = format!(
                                "P2 timed shot every {}min ({}min since the last)",
                                general(p.p2_timed_interval_min),
                                fixed(s.minutes_since_shot, 0)
                            );
                        }
                    }
                } else if topup_due {
                    fire = true;
                    size = topup;
                    ir = format!("P2 top-up VWC {}<{}", fixed(s.vwc, 0), fixed(p2_thr, 0));
                    kind = ReasonKind::P2Topup;
                }
            }
            Phase::P3 => {}
        }
    }

    let p3_gap = p.p3_time_between_min.unwrap_or(0.0);
    if !fire && phase == Phase::P3 && s.vwc < p.p3_emergency_floor && s.minutes_since_shot >= p3_gap
    {
        fire = true;
        size = p.p3_emergency_shot;
        ir = format!(
            "P3 emergency VWC {}<{}",
            fixed(s.vwc, 0),
            fixed(p.p3_emergency_floor, 0)
        );
        kind = ReasonKind::P3Emergency;
    }

    if let Some(hold) = p3_hold_level(s, p)
        && !fire
        && phase == Phase::P3
        && !s.steering_held
        && s.vwc < hold
        && s.minutes_since_shot >= p3_gap
    {
        fire = true;
        size = p.p3_emergency_shot;
        ir = format!(
            "P3 hold dryback VWC {}<{} ({}% of peak {})",
            fixed(s.vwc, 1),
            fixed(hold, 1),
            general(p3_dryback(p)),
            fixed(s.peak_vwc, 1)
        );
        kind = ReasonKind::P3Hold;
    }

    // PRIORITY 3: LIGHTS-ON WATERING WATCHDOG
    let watchdog_due = p.watchdog_hours > 0.0
        && s.lights_on
        && phase != Phase::P0
        && s.minutes_since_shot > p.watchdog_hours * 60.0
        && s.vwc < p2_thr;
    let watchdog_ir = format!(
        "WATCHDOG {}h no water (VWC {}<{})",
        fixed(s.minutes_since_shot / 60.0, 1),
        fixed(s.vwc, 0),
        fixed(p2_thr, 0)
    );
    if !fire && watchdog_due {
        fire = true;
        size = p.p2_shot_size;
        ir = watchdog_ir.clone();
        kind = ReasonKind::Watchdog;
    }

    // PRIORITY 4: MINIMUM DAILY VOLUME FLOOR
    let floor_due = p.min_daily_volume * floor_share(s, p);
    if !fire
        && p.min_daily_volume > 0.0
        && s.lights_on
        && phase != Phase::P0
        && s.daily_vol < floor_due
        && s.vwc < p.drown_ceiling
        && s.minutes_since_shot >= p.p2_min_interval_min
    {
        fire = true;
        size = p.p2_shot_size;
        ir = format!(
            "MIN-DAILY floor {}<{} of {}L (guaranteed)",
            fixed(s.daily_vol, 1),
            fixed(floor_due, 1),
            fixed(p.min_daily_volume, 1)
        );
        kind = ReasonKind::MinDaily;
    }

    // SAFETY: DAILY BUDGET CAP
    if fire && !kind.is_cap_exempt() && s.daily_vol >= p.max_daily_volume {
        if watchdog_due {
            fire = true;
            size = p.p2_shot_size;
            ir = format!("{watchdog_ir} — over the daily budget");
            kind = ReasonKind::Watchdog;
        } else {
            fire = false;
            ir = format!(
                "BLOCK daily-cap {}/{}L (budget; emergencies exempt)",
                fixed(s.daily_vol, 0),
                fixed(p.max_daily_volume, 0)
            );
            kind = ReasonKind::BlockDailyCap;
        }
    }

    let mut reason_text = join_reason(&treason, &ir);
    if ec_val.is_none() {
        reason_text = join_reason(
            &reason_text,
            "EC unknown: base VWC watering; salt protection unverified",
        );
    } else if let Some(ec_now) = ec_val.filter(|v| feed_val.is_none() && *v >= p.max_ec) {
        reason_text = join_reason(
            &reason_text,
            &format!("high EC {} not flushed: feed EC unknown", fixed(ec_now, 1)),
        );
    }

    Decision {
        phase,
        p2_threshold: round1(p2_thr),
        fire,
        size_pct: round1(size),
        reason: Reason::new(reason_text, kind, fire && kind.is_cap_exempt()),
    }
}

/// Routine next shot size (% of substrate) for reservoir planning.
pub fn next_shot_size(s: &ZoneSnapshot, p: &ZoneParams) -> f64 {
    let ec = if s.ec_settled.is_some_and(|v| v.is_finite()) {
        s.ec_settled
    } else {
        s.ec
    };
    let phase = decide(s, p).phase;
    match phase {
        Phase::P0 | Phase::P1 => {
            let count = if s.phase == Phase::P1 && phase == Phase::P1 {
                s.shot_count
            } else {
                0
            };
            let raw = min(
                p.p1_initial + p.p1_incr * count as f64,
                p.p1_initial + p.p1_incr * p.p1_max_shots as f64,
            );
            ec_adjust(raw, ec, p.ec_target_p1, &p.ec_adjust_up, &p.ec_adjust_down)
        }
        Phase::P2 => {
            if matches!(p.p2_mode, P2Mode::Timed | P2Mode::TimedGuarded) {
                p2_timed_size(p)
            } else {
                ec_adjust(
                    p.p2_shot_size,
                    ec,
                    p.ec_target_p2,
                    &p.ec_adjust_up,
                    &p.ec_adjust_down,
                )
            }
        }
        Phase::P3 => p.p3_emergency_shot,
    }
}

fn wait(rule: &str, shot: bool, to: Option<Phase>, summary: String) -> WaitingCondition {
    WaitingCondition {
        rule: rule.into(),
        shot,
        to,
        summary: Some(summary),
        ..Default::default()
    }
}

impl WaitingCondition {
    fn reading(mut self, metric: &str, op: &str, value: f64, now: f64) -> Self {
        self.metric = Some(metric.into());
        self.op = Some(op.into());
        self.value = Some(round2(value));
        self.now = Some(round2(now));
        self
    }

    fn after(mut self, minutes: f64) -> Self {
        self.in_min = Some(round1(max(0.0, minutes)));
        self
    }

    /// The time left of a minimum gap between shots; no gap set, no wait to show.
    fn after_gap(self, gap: f64, since_shot: f64) -> Self {
        if gap > 0.0 {
            self.after(gap - since_shot)
        } else {
            self
        }
    }
}

/// What would move this zone next, by the rules `decide` applies; whichever comes first acts.
///
/// It says what the engine checks, not what will happen: the controller's gates, the EC flush and
/// rescue rules, the watchdog, the daily minimum and P2's early move to P3 are not in it.
pub fn waiting_for(s: &ZoneSnapshot, p: &ZoneParams) -> Vec<WaitingCondition> {
    let ec = if s.ec_settled.is_some_and(f64::is_finite) {
        s.ec_settled
    } else {
        s.ec
    };
    let ec_val = ec.filter(|v| v.is_finite());
    let since = s.minutes_since_shot;
    let mut items = Vec::new();

    match s.phase {
        Phase::P0 => {
            items.push(
                wait(
                    "p0_timeout",
                    false,
                    Some(Phase::P1),
                    "Start P1 ramp at P0 timeout".into(),
                )
                .after(max(p.p0_max_wait_min, p.p0_min_wait_min) - s.phase_minutes),
            );
            items.push(
                wait(
                    "p0_bypass",
                    false,
                    Some(Phase::P1),
                    "Emergency bypass into P1 if VWC hits rescue floor".into(),
                )
                .reading("vwc", "<=", p.p3_emergency_floor, s.vwc),
            );
            if s.peak_vwc > 0.0 {
                let target = s.peak_vwc * (1.0 - p0_dryback(p) / 100.0);
                let left = p.p0_min_wait_min - s.phase_minutes;
                let text = format!(
                    "Enter P1 when VWC dries to {:.1}% ({:.0}% dryback from {:.1}% peak)",
                    target,
                    p0_dryback(p),
                    s.peak_vwc
                );
                items.push(WaitingCondition {
                    in_min: (left > 0.0).then(|| round1(left)),
                    dryback: Some(round2(p0_dryback(p))),
                    peak: Some(round1(s.peak_vwc)),
                    ..wait("p0_dryback", false, Some(Phase::P1), text)
                        .reading("vwc", "<=", target, s.vwc)
                });
            }
        }
        Phase::P1 => {
            let ceiling = min(p.p1_target, p.field_capacity);
            let reached = s.p1_reached || s.vwc >= ceiling;
            if s.shot_count < p.p1_max_shots && !s.steering_held && !reached {
                let text = format!("Next P1 ramp shot toward {ceiling:.1}% VWC");
                items.push(
                    wait("p1_ramp", true, None, text)
                        .reading("vwc", "<", ceiling, s.vwc)
                        .after(p.p1_time_between_min - since),
                );
            }
            // At the target: one more shot, then P2 once a shot no longer gives the rise it needs.
            let extra_left = u32::from(s.p1_extra_shots == 0);
            let text = format!("Graduate to P2 once slab plateaus at {ceiling:.1}%");
            items.push(WaitingCondition {
                shots_left: Some(p.p1_min_shots.saturating_sub(s.shot_count).max(extra_left)),
                rise_min: Some(round2(p1_rise(s, p).1)),
                ..wait("p1_done", false, Some(Phase::P2), text).reading("vwc", ">=", ceiling, s.vwc)
            });
            let text = "Graduate to P2 at max P1 ramp shots".into();
            items.push(WaitingCondition {
                shots_left: Some(p.p1_max_shots.saturating_sub(s.shot_count)),
                ..wait("p1_max_shots", false, Some(Phase::P2), text)
            });
        }
        Phase::P2 => {
            if !s.steering_held {
                if p.p2_mode != P2Mode::Timed {
                    let text = format!("Top-up shot if VWC drops below {:.1}%", p.p2_threshold);
                    items.push(
                        wait("p2_topup", true, None, text)
                            .reading("vwc", "<", p.p2_threshold, s.vwc)
                            .after_gap(p.p2_time_between_min, since),
                    );
                }
                if matches!(p.p2_mode, P2Mode::Timed | P2Mode::TimedGuarded) {
                    let slot = p.p2_timed_interval_min - since;
                    let left = s
                        .hours_since_lights_on
                        .map_or(slot, |h| max(slot, (p.p2_timed_first_h - h) * 60.0));
                    let text = format!("Timed P2 shot ({:.1}% substrate)", p2_timed_size(p));
                    items.push(WaitingCondition {
                        size: Some(round2(p2_timed_size(p))),
                        ceiling: (p.p2_mode == P2Mode::TimedGuarded)
                            .then(|| round2(p2_timed_ceiling(p))),
                        ..wait("p2_timed", true, None, text).after(left)
                    });
                }
                if let Some(ec_now) = ec_val
                    && p.ec_target_p2 > 0.0
                {
                    let dilute_at = p.ec_target_p2 * p.p2_dilute_ratio;
                    let text = format!("Dilute flush if pore EC exceeds {dilute_at:.1} mS/cm");
                    items.push(
                        wait("p2_dilute", true, None, text).reading("ec", ">", dilute_at, ec_now),
                    );
                }
            }
            let timed_end = p.p2_end_h_before_off > 0.0;
            let end_in = if timed_end {
                s.hours_to_lights_off - p.p2_end_h_before_off
            } else {
                s.hours_to_lights_off
            };
            let text = "Enter P3 overnight dryback before lights off".into();
            items.push(WaitingCondition {
                timed_end,
                ..wait("lights_off", false, Some(Phase::P3), text).after(end_in * 60.0)
            });
        }
        Phase::P3 => {
            let gap = p.p3_time_between_min.unwrap_or(0.0);
            let text = format!(
                "Overnight rescue shot if VWC drops below {:.1}%",
                p.p3_emergency_floor
            );
            items.push(
                wait("p3_emergency", true, None, text)
                    .reading("vwc", "<", p.p3_emergency_floor, s.vwc)
                    .after_gap(gap, since),
            );
            if let Some(hold) = p3_hold_level(s, p)
                && !s.steering_held
            {
                let text = format!("Hold overnight dryback above {hold:.1}% VWC");
                items.push(WaitingCondition {
                    dryback: Some(p3_dryback(p)),
                    ..wait("p3_hold", true, None, text)
                        .reading("vwc", "<", hold, s.vwc)
                        .after_gap(gap, since)
                });
            }
            let text = "Start P0 morning dryback at lights-on".into();
            items.push(
                wait("lights_on", false, Some(Phase::P0), text).after(s.hours_to_lights_on * 60.0),
            );
        }
    }

    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p0_transitions_to_p1_on_dryback_and_fires_ramp() {
        let p = ZoneParams::default();
        let s = ZoneSnapshot {
            phase: Phase::P0,
            vwc: 42.0,
            peak_vwc: 65.0,
            dryback_pct: 36.0,
            minutes_since_shot: 120.0,
            ..ZoneSnapshot::demo()
        };
        let d = decide(&s, &p);
        assert_eq!(d.phase, Phase::P1);
        assert!(d.fire);
        assert_eq!(d.reason.kind, ReasonKind::P1Ramp);
    }

    #[test]
    fn p2_topup_blocked_by_daily_cap_unless_watchdog() {
        let p = ZoneParams {
            max_daily_volume: 20.0,
            p2_threshold: 60.0,
            watchdog_hours: 3.0,
            ..Default::default()
        };
        let s = ZoneSnapshot {
            phase: Phase::P2,
            vwc: 55.0,
            daily_vol: 21.0,
            minutes_since_shot: 45.0,
            ..ZoneSnapshot::demo()
        };
        let d = decide(&s, &p);
        assert!(!d.fire);
        assert_eq!(d.reason.kind, ReasonKind::BlockDailyCap);

        // After watchdog_hours, watchdog overrides budget cap
        let mut s2 = s;
        s2.minutes_since_shot = 200.0;
        let d2 = decide(&s2, &p);
        assert!(d2.fire);
        assert_eq!(d2.reason.kind, ReasonKind::Watchdog);
        assert!(d2.reason.cap_exempt);
    }

    #[test]
    fn anti_lockout_high_ec_flushes_and_holds_during_settle() {
        let p = ZoneParams {
            max_ec: 9.0,
            field_capacity: 70.0,
            ec_settle_min: 45.0,
            ..Default::default()
        };
        let s = ZoneSnapshot {
            phase: Phase::P2,
            vwc: 60.0,
            ec: Some(9.5),
            ec_settled: Some(9.5),
            feed_ec: Some(2.5),
            minutes_since_shot: 50.0,
            ..ZoneSnapshot::demo()
        };
        let d = decide(&s, &p);
        assert!(d.fire);
        assert_eq!(d.reason.kind, ReasonKind::FlushHighEc);
        assert!(d.reason.cap_exempt);

        // Within settle gap -> holds high EC
        let mut s_wait = s;
        s_wait.minutes_since_shot = 15.0;
        let d_wait = decide(&s_wait, &p);
        assert!(!d_wait.fire);
        assert_eq!(d_wait.reason.kind, ReasonKind::HoldHighEc);
    }

    #[test]
    fn p3_emergency_fires_even_when_steering_held() {
        let p = ZoneParams {
            p3_emergency_floor: 40.0,
            p3_emergency_shot: 2.5,
            ..Default::default()
        };
        let s = ZoneSnapshot {
            phase: Phase::P3,
            lights_on: false,
            vwc: 38.0,
            steering_held: true,
            minutes_since_shot: 30.0,
            ..ZoneSnapshot::demo()
        };
        let d = decide(&s, &p);
        assert!(d.fire);
        assert_eq!(d.reason.kind, ReasonKind::P3Emergency);
        assert_eq!(d.size_pct, 2.5);
    }

    #[test]
    fn min_daily_floor_paces_linearly_and_ignores_vwc_threshold() {
        let p = ZoneParams {
            min_daily_volume: 10.0,
            max_daily_volume: 30.0,
            p2_threshold: 50.0,
            min_floor_finish_h: 2.0,
            ..Default::default()
        };
        let s = ZoneSnapshot {
            phase: Phase::P2,
            vwc: 64.0, // above p2_threshold, below drown_ceiling
            daily_vol: 2.0,
            hours_since_lights_on: Some(5.0),
            hours_to_lights_off: 7.0, // window = 10h, share = 0.5 -> floor_due = 5.0L
            minutes_since_shot: 20.0,
            ..ZoneSnapshot::demo()
        };
        let d = decide(&s, &p);
        assert!(d.fire);
        assert_eq!(d.reason.kind, ReasonKind::MinDaily);
    }
}
