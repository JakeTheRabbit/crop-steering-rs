//! Comprehensive parity test suite ported from the original 26 Python engine test modules.

use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::*;
use std::collections::HashMap;

fn base_params() -> ZoneParams {
    ZoneParams {
        p1_target: 65.0,
        p2_threshold: 55.0,
        p2_shot_size: 4.0,
        p1_initial: 2.0,
        p1_incr: 0.5,
        p1_max_shots: 6,
        p1_time_between_min: 15.0,
        dryback_target: 20.0,
        p0_max_wait_min: 90.0,
        ec_target_p0: 4.0,
        ec_target_p1: 5.0,
        ec_target_p2: 5.0,
        p3_emergency_floor: 35.0,
        p3_emergency_shot: 2.0,
        max_daily_volume: 30.0,
        field_capacity: 70.0,
        max_ec: 9.0,
        p1_min_shots: 0,
        ..Default::default()
    }
}

fn base_snap() -> ZoneSnapshot {
    ZoneSnapshot {
        vwc: 58.0,
        ec: Some(4.8),
        ec_settled: Some(4.8),
        phase: Phase::P2,
        peak_vwc: 65.0,
        dryback_pct: 10.8,
        dryback_rate: 1.5,
        shot_count: 3,
        phase_minutes: 60.0,
        minutes_since_shot: 50.0,
        daily_vol: 8.0,
        ec_smooth: Some(4.8),
        lights_on: true,
        lights_just_on: false,
        hours_to_lights_on: 18.0,
        hours_to_lights_off: 6.0,
        uptime_min: 120.0,
        feed_ec: Some(2.6),
        new_grow_day: false,
        steering_held: false,
        hours_since_lights_on: Some(6.0),
        backed_up: false,
        p1_reached: false,
        p1_peak_before_shot: None,
        p1_extra_shots: 0,
        vwc_settled: None,
        p1_settled_before_shot: None,
        p1_expected_rise: None,
        p1_flat_shots: 0,
        p1_probe_suspect: false,
        ec_flushing: false,
    }
}

#[test]
fn p0_waits_for_min_wait_unless_emergency_bypass() {
    let mut p = base_params();
    p.p0_min_wait_min = 45.0;
    p.dryback_target = 10.0;
    let mut s = base_snap();
    s.phase = Phase::P0;
    s.phase_minutes = 20.0;
    s.dryback_pct = 15.0; // dryback reached, but min wait not done
    s.vwc = 50.0;

    let d = decide(&s, &p);
    assert_eq!(d.phase, Phase::P0);
    assert!(!d.fire);

    // Emergency bypass ignores p0_min_wait_min
    s.vwc = 34.0;
    let d_em = decide(&s, &p);
    assert_eq!(d_em.phase, Phase::P1);
    assert!(d_em.fire);
}

#[test]
fn p0_additional_dryback_overrides_shared_dryback() {
    let mut p = base_params();
    p.dryback_target = 35.0;
    p.p0_additional_dryback = 3.0;
    let mut s = base_snap();
    s.phase = Phase::P0;
    s.dryback_pct = 3.5;
    s.phase_minutes = 25.0;
    let d = decide(&s, &p);
    assert_eq!(d.phase, Phase::P1);
}

#[test]
fn p0_stall_exit_triggers_only_when_drying_too_slow() {
    let mut p = base_params();
    p.p0_stall_exit = true;
    p.p0_max_wait_min = 90.0;
    let mut s = base_snap();
    s.phase = Phase::P0;
    s.phase_minutes = 40.0;
    s.dryback_pct = 2.0;
    s.dryback_rate = 0.05; // < 0.1 floor -> stalled
    let d = decide(&s, &p);
    assert_eq!(d.phase, Phase::P1);

    // Suspect probe prevents false stall exit
    s.p1_probe_suspect = true;
    let d_susp = decide(&s, &p);
    assert_eq!(d_susp.phase, Phase::P0);
}

#[test]
fn p0_ec_flush_fires_when_extreme_and_dilutive() {
    let p = base_params();
    let mut s = base_snap();
    s.phase = Phase::P0;
    s.dryback_pct = 5.0;
    s.phase_minutes = 20.0;
    s.ec = Some(10.5);
    s.ec_settled = Some(10.5);
    // Above max_ec (9.0) triggers anti-lockout first; test between 2.5*ec_target_p0 and max_ec:
    let mut p2 = p.clone();
    p2.max_ec = 12.0;
    s.ec = Some(10.5); // 10.5 / 4.0 = 2.625 > 2.5
    s.ec_settled = Some(10.5);
    let d = decide(&s, &p2);
    assert_eq!(d.phase, Phase::P0);
    assert!(d.fire);
    assert_eq!(d.reason.kind, ReasonKind::P0EcFlush);
}

#[test]
fn p1_extra_shot_and_plateau_graduation() {
    let mut p = base_params();
    p.p1_rise_pts = 0.5;
    p.p1_max_extra_shots = 3;
    let mut s = base_snap();
    s.phase = Phase::P1;
    s.vwc = 65.5;
    s.p1_reached = true;
    s.p1_extra_shots = 0;
    s.minutes_since_shot = 20.0;

    // First extra shot at target fires
    let d1 = decide(&s, &p);
    assert_eq!(d1.phase, Phase::P1);
    assert!(d1.fire);
    assert_eq!(d1.reason.kind, ReasonKind::P1Extra);
    assert!(!d1.reason.cap_exempt);

    // After extra shot with settled rise < 0.5 -> graduates to P2
    s.p1_extra_shots = 1;
    s.vwc_settled = Some(65.7);
    s.p1_settled_before_shot = Some(65.5); // rise = 0.2 < 0.5
    let d2 = decide(&s, &p);
    assert_eq!(d2.phase, Phase::P2);
    assert!(!d2.fire);
}

#[test]
fn p1_stall_under_target_lowers_p2_rewater_threshold() {
    let mut p = base_params();
    p.p1_stall_shots = 2;
    p.p1_stall_band = 2.0;
    p.p2_threshold = 58.0;
    let mut s = base_snap();
    s.phase = Phase::P1;
    s.vwc = 56.0;
    s.p1_reached = false;
    s.minutes_since_shot = 20.0;
    s.p1_flat_shots = 1;
    s.vwc_settled = Some(56.1);
    s.p1_settled_before_shot = Some(56.0); // rise 0.1 < 0.5 -> stall count = 2

    let d = decide(&s, &p);
    assert_eq!(d.phase, Phase::P2);
    assert_eq!(d.p2_threshold, 54.1); // 56.1 - 2.0
}

#[test]
fn p1_backed_up_holds_extra_shot() {
    let p = base_params();
    let mut s = base_snap();
    s.phase = Phase::P1;
    s.vwc = 66.0;
    s.p1_reached = true;
    s.backed_up = true;
    s.minutes_since_shot = 20.0;
    let d = decide(&s, &p);
    assert!(!d.fire);
    assert_eq!(d.reason.kind, ReasonKind::HoldBackedUp);
}

#[test]
fn p2_timed_and_timed_guarded_modes() {
    let mut p = base_params();
    p.p2_mode = P2Mode::TimedGuarded;
    p.p2_timed_interval_min = 60.0;
    p.p2_timed_shot_size = 3.0;
    p.p2_threshold = 55.0;
    p.p1_target = 65.0;

    let mut s = base_snap();
    s.phase = Phase::P2;
    s.vwc = 66.0; // above ceiling min(65, 68) = 65 -> skip timed slot
    s.minutes_since_shot = 65.0;
    let d_skip = decide(&s, &p);
    assert!(!d_skip.fire);
    assert!(d_skip.reason.text.contains("SKIP timed P2"));

    // Inside band -> fires timed shot
    s.vwc = 60.0;
    let d_fire = decide(&s, &p);
    assert!(d_fire.fire);
    assert_eq!(d_fire.reason.kind, ReasonKind::P2Timed);
    assert_eq!(d_fire.size_pct, 3.0);

    // Below floor -> moisture floor rescue top-up fires even before timer interval
    s.vwc = 52.0;
    s.minutes_since_shot = 10.0;
    let d_floor = decide(&s, &p);
    assert!(d_floor.fire);
    assert_eq!(d_floor.reason.kind, ReasonKind::P2Topup);
}

#[test]
fn p2_time_between_shots_gates_topup_only() {
    let mut p = base_params();
    p.p2_time_between_min = 25.0;
    let mut s = base_snap();
    s.phase = Phase::P2;
    s.vwc = 50.0;
    s.minutes_since_shot = 10.0;
    let d = decide(&s, &p);
    assert!(!d.fire);

    s.minutes_since_shot = 26.0;
    let d2 = decide(&s, &p);
    assert!(d2.fire);
    assert_eq!(d2.reason.kind, ReasonKind::P2Topup);
}

#[test]
fn p2_ec_flush_goal_continues_diluting_until_target() {
    let mut p = base_params();
    p.ec_flush_target = 4.0;
    let mut s = base_snap();
    s.phase = Phase::P2;
    s.ec_flushing = true;
    s.ec = Some(5.2);
    s.ec_settled = Some(5.2);
    s.feed_ec = Some(2.5);
    s.vwc = 60.0;
    s.minutes_since_shot = 50.0;
    let d = decide(&s, &p);
    assert!(d.fire);
    assert_eq!(d.reason.kind, ReasonKind::P2Dilute);
    assert!(d.reason.text.contains("flush to EC target"));
}

#[test]
fn p2_predictive_p3_and_timed_p2_end() {
    let mut p = base_params();
    p.p2_end_h_before_off = 2.0;
    let mut s = base_snap();
    s.phase = Phase::P2;
    s.hours_to_lights_off = 1.5;
    let d = decide(&s, &p);
    assert_eq!(d.phase, Phase::P3);
    assert!(d.reason.text.contains("timed P2 end"));

    // Predictive P3 when p2_end_h_before_off == 0
    p.p2_end_h_before_off = 0.0;
    p.dryback_target = 25.0; // target_vwc = 65 * 0.75 = 48.75 -> remaining = 11.25 pts
    s.vwc = 60.0;
    s.dryback_rate = 1.0; // needs 11.25h
    s.hours_to_lights_off = 2.0;
    s.hours_to_lights_on = 10.0; // <= 11.25h -> enter predictive P3
    let d_pred = decide(&s, &p);
    assert_eq!(d_pred.phase, Phase::P3);
    assert!(d_pred.reason.text.contains("predictive P3"));
}

#[test]
fn p3_hold_and_time_between_shots() {
    let mut p = base_params();
    p.p3_hold = true;
    p.p3_dryback_target = Some(20.0); // 65 * 0.8 = 52.0%
    p.p3_time_between_min = Some(15.0);
    let mut s = base_snap();
    s.phase = Phase::P3;
    s.lights_on = false;
    s.vwc = 50.0;
    s.minutes_since_shot = 10.0; // inside gap
    assert!(!decide(&s, &p).fire);

    s.minutes_since_shot = 20.0;
    let d = decide(&s, &p);
    assert!(d.fire);
    assert_eq!(d.reason.kind, ReasonKind::P3Hold);
    assert!(!d.reason.cap_exempt);

    // Held plan stops p3_hold, but never stops p3_emergency
    s.steering_held = true;
    assert!(!decide(&s, &p).fire);
    s.vwc = 34.0;
    let d_em = decide(&s, &p);
    assert!(d_em.fire);
    assert_eq!(d_em.reason.kind, ReasonKind::P3Emergency);
}

#[test]
fn missing_ec_and_unknown_feed_ec_behave_safely() {
    let p = base_params();
    let mut s = base_snap();
    s.ec = None;
    s.ec_settled = None;
    s.vwc = 52.0;
    let d = decide(&s, &p);
    assert!(d.fire);
    assert!(d.reason.text.contains("EC unknown"));

    // Known high EC but unknown feed EC -> never flushes blindly, notes it
    s.ec = Some(9.8);
    s.ec_settled = Some(9.8);
    s.feed_ec = None;
    let d2 = decide(&s, &p);
    assert!(d2.reason.text.contains("feed EC unknown"));
}

#[test]
fn new_grow_day_resets_stale_daytime_phase_to_p0() {
    let p = base_params();
    let mut s = base_snap();
    s.phase = Phase::P2;
    s.lights_on = true;
    s.new_grow_day = true;
    let d = decide(&s, &p);
    assert_eq!(d.phase, Phase::P0);
    assert!(d.reason.text.contains("new grow-day"));
}

#[test]
fn anti_lockout_blocks_when_feed_not_dilutive_or_backed_up() {
    let p = base_params();
    let mut s = base_snap();
    s.ec = Some(9.5);
    s.ec_settled = Some(9.5);
    s.feed_ec = Some(10.0); // feed higher than pore EC -> cannot dilute
    let d = decide(&s, &p);
    assert!(!d.fire);
    assert_eq!(d.reason.kind, ReasonKind::BlockHighEc);

    s.feed_ec = Some(2.5);
    s.backed_up = true; // table not draining
    let d2 = decide(&s, &p);
    assert!(!d2.fire);
    assert_eq!(d2.reason.kind, ReasonKind::BlockHighEc);
    assert!(d2.reason.text.contains("table not draining"));
}

#[test]
fn ec_pid_anti_windup_and_direction() {
    // High EC -> positive offset (raises P2 threshold to water sooner & dilute)
    let (out_hi, int_hi, _) = ec_pid(6.5, 5.0, 50.0, 0.0, 0.0, (1.0, 0.2, 0.1), 0.20);
    assert!(out_hi > 0.0);
    assert!(int_hi > 0.0);

    // Extreme error clamps to +/- 20% of base_threshold (+/- 10.0)
    let (out_clamped, _, _) = ec_pid(20.0, 5.0, 50.0, 100.0, 0.0, (2.0, 1.0, 0.0), 0.20);
    assert_eq!(out_clamped, 10.0);
}

#[test]
fn next_shot_size_and_waiting_for_cover_all_phases() {
    let p = base_params();
    for phase in [Phase::P0, Phase::P1, Phase::P2, Phase::P3] {
        let mut s = base_snap();
        s.phase = phase;
        s.lights_on = phase != Phase::P3;
        let sz = next_shot_size(&s, &p);
        assert!(sz > 0.0);
        let conds = waiting_for(&s, &p);
        assert!(!conds.is_empty());
    }
}

#[test]
fn sibling_selection_outliers_vmax_and_learner() {
    // Nearest p1_target wins; tie breaks by lowest zone id
    let sib = pick_sibling(65.0, &[(3, 66.0), (2, 66.0), (4, 70.0)]);
    assert_eq!(sib, Some(2));

    // Cross-zone outlier detection
    let warns = cross_zone_outliers(&[(1, 12.0), (2, 11.5), (3, 3.0)]);
    assert_eq!(warns.len(), 1);
    assert_eq!(warns[0].zone_id, 3);

    // Vmax detection & bounded learner
    let wetup = [50.0, 54.0, 58.0, 61.5, 62.0, 62.2];
    let vmax = detect_vmax(&wetup, 4, 0.6, 2);
    assert_eq!(vmax.vmax, Some(62.2));
    assert!(vmax.confidence >= 0.5);

    let suggestion = suggest_setpoints(&base_params(), &wetup, SteeringMode::Vegetative, 1.0);
    assert!(suggestion.changed);
    assert!((suggestion.field_capacity - base_params().field_capacity).abs() <= 1.0);
}

#[test]
fn worst_case_lph_respects_exclusive_groups() {
    let zones = HashMap::from([(1, 50.0), (2, 40.0), (3, 35.0), (4, 30.0)]);
    let groups = HashMap::from([
        (1, Some("manifold_a".into())),
        (2, Some("manifold_a".into())),
        (3, None),
        (4, None),
    ]);
    // Only max(50, 40)=50 from manifold_a competes with 35 and 30 -> top 2 = 85
    assert_eq!(worst_case_lph(&zones, &groups, 2), 85.0);
}

#[test]
fn two_point_calibration_and_pump_cal() {
    let cal = compute_two_point_calibration(4.0, 4.1, 7.0, 7.1);
    assert!(cal.valid);
    assert!((cal.slope - 1.0).abs() < 1e-4);
    assert!((cal.offset + 0.1).abs() < 1e-4);

    let bad = compute_two_point_calibration(4.0, 5.5, 7.0, 5.5);
    assert!(!bad.valid);

    assert_eq!(compute_pump_calibration(150.0, 60.0), Some(2.5));
}

#[test]
fn safety_status_hysteresis_and_hold() {
    let s1 = zone_safety_status(Some(70.5), Some(4.0), 70.0, 9.0, None, None);
    assert_eq!(s1, SafetyLabel::OverSaturation);
    // Dropping to 69.5 stays OverSaturation because SAFETY_BAND_VWC = 1.0
    let s2 = zone_safety_status(Some(69.5), Some(4.0), 70.0, 9.0, Some(s1), Some(10.0));
    assert_eq!(s2, SafetyLabel::OverSaturation);
    // Dropping to 60.0 within hold time (< 5 min) still holds previous rank
    let s3 = zone_safety_status(Some(60.0), Some(4.0), 70.0, 9.0, Some(s1), Some(2.0));
    assert_eq!(s3, SafetyLabel::OverSaturation);
    // After hold time expires, clears to Safe
    let s4 = zone_safety_status(Some(60.0), Some(4.0), 70.0, 9.0, Some(s1), Some(6.0));
    assert_eq!(s4, SafetyLabel::Safe);
}

#[test]
fn timer_recycle_across_midnight_window() {
    let prog = TimerProgram {
        id: "t-night".into(),
        room_id: "r1".into(),
        name: "Overnight pulse".into(),
        kind: TimerKind::Recycle,
        zones: vec![1],
        duration_s: 20.0,
        active: true,
        window: TimerWindow::Custom {
            from: "22:00".into(),
            to: "02:00".into(),
        },
        sync_time: Some("22:30".into()),
        interval_min: Some(90.0),
        frequency_per_day: None,
        start_at: None,
    };
    let start = DateTime::parse_from_rfc3339("2026-12-05T21:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let end = start + Duration::hours(8);
    let intents = project_intents(&prog, (6.0, 18.0), chrono_tz::Tz::UTC, start, end).unwrap();
    // 22:30, 00:00, 01:30 = 3 shots
    assert_eq!(intents.len(), 3);
}
