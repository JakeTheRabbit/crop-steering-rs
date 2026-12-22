//! What a zone carries from pass to pass, and how it moves between phases.
use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::decide::{floor_share, p1_stall, p1_stall_rewater};
use crop_steering_engine::pynum::round_to;
use crop_steering_engine::types::{P1_STALL_BAND_PTS, SETTLED_VWC_MIN};
use crop_steering_engine::{
    Phase, PhotoperiodState, ZoneParams, ZoneSnapshot, settled_reading, validate_params,
    zone_new_grow_day,
};
use crop_steering_store::models::{P1StallRecord, PendingGain, Room, Zone, ZoneLiveState};

/// A gain is judged once its shot has settled this long.
const GAIN_SETTLE_MIN: i64 = 20;
const GAIN_ALPHA: f64 = 0.3;
const GAIN_HEADROOM_PTS: f64 = 2.0;
/// Least rise that is not a flat shot, and the share of the learned rise that is.
const FLAT_RISE_PTS: f64 = 0.3;
/// The smoothed EC takes 0.3 of the reading in this time, however often it is read.
const EC_SMOOTH_S: f64 = 60.0;
/// What stands in for "never watered".
pub const NEVER_MIN: f64 = 1e9;

pub fn minutes(since: DateTime<Utc>, now: DateTime<Utc>) -> f64 {
    ((now - since).num_milliseconds() as f64 / 60_000.0).max(0.0)
}

/// A zone starting over: waits are counted from now, which is not a shot that ran.
pub fn fresh_run(now: DateTime<Utc>) -> ZoneLiveState {
    ZoneLiveState {
        phase_started_at: Some(now),
        last_shot_at: Some(now),
        last_shot_is_anchor: true,
        ..ZoneLiveState::default()
    }
}

/// Give a row this controller never ran the times it lacks.
pub fn adopt(live: &mut ZoneLiveState, now: DateTime<Utc>) {
    if live.phase_started_at.is_some() {
        return;
    }
    live.phase_started_at = Some(now);
    live.peak_vwc = 0.0; // the old loop invented it at every rollover: taken from the next reading
    live.vwc_window.clear();
    live.p1_flat_shots = 0;
    live.p1_settled_before_shot = None;
    if live.last_shot_at.is_none() {
        (live.last_shot_at, live.last_shot_is_anchor) = (Some(now), true);
    }
}

/// Move every stamp of a zone, as when the clock was set back, or for the demo's faster time.
pub fn shift(live: &mut ZoneLiveState, by: Duration) {
    let mv = |t: &mut Option<DateTime<Utc>>| {
        if let Some(t) = t {
            *t += by;
        }
    };
    for t in [
        &mut live.phase_started_at,
        &mut live.last_shot_at,
        &mut live.last_ec_steer,
        &mut live.start_failed_at,
        &mut live.blind_since,
        &mut live.backed_up_at,
        &mut live.last_reading_at,
        &mut live.ec_read_at,
    ] {
        mv(t);
    }
    for (t, _) in &mut live.vwc_window {
        *t += by;
    }
    if let Some(p) = &mut live.gain_pending {
        p.at += by;
    }
    if let Some(r) = &mut live.rescue_check {
        r.at += by;
    }
}

pub fn refresh_minutes(live: &mut ZoneLiveState, now: DateTime<Utc>) {
    live.phase_minutes = live.phase_started_at.map_or(0.0, |t| minutes(t, now));
    live.minutes_since_shot = live.last_shot_at.map_or(NEVER_MIN, |t| minutes(t, now));
}

/// The median of the last ten minutes' readings since the last shot.
pub fn settled_vwc(live: &ZoneLiveState) -> Option<f64> {
    let (last, _) = live.vwc_window.last()?;
    let from = *last - Duration::seconds((SETTLED_VWC_MIN * 60.0) as i64);
    let readings: Vec<f64> = live
        .vwc_window
        .iter()
        .filter(|(t, _)| *t > from && live.last_shot_at.is_none_or(|s| *t > s))
        .map(|(_, v)| *v)
        .collect();
    settled_reading(&readings)
}

/// The reading has stood dead still since the last shot, long enough to tell.
fn probe_suspect(live: &ZoneLiveState) -> bool {
    let Some(shot) = live.last_shot_at else {
        return false;
    };
    let since: Vec<&(DateTime<Utc>, f64)> =
        live.vwc_window.iter().filter(|(t, _)| *t > shot).collect();
    let (Some(first), Some(last)) = (since.first(), since.last()) else {
        return false;
    };
    since.len() >= 5
        && last.0 - first.0 >= Duration::minutes(4)
        && since.iter().all(|x| x.1 == first.1)
}

/// The pore EC the EC rules act on: a reading the last shot's feed has left, else the last such one.
fn settle_ec(live: &mut ZoneLiveState, settle_min: f64, now: DateTime<Utc>) -> Option<f64> {
    let ec = live.ec?;
    let since = live.ec_read_at.replace(now);
    let secs = since.map_or(EC_SMOOTH_S, |t| minutes(t, now) * 60.0);
    let settled = live.last_shot_is_anchor
        || live
            .last_shot_at
            .is_none_or(|t| minutes(t, now) >= settle_min);
    if settled {
        live.ec_smooth = Some(match live.ec_smooth.filter(|v| v.is_finite()) {
            Some(prev) => {
                // A gap in the readings is no reason for a bigger step than the slowest poll gives.
                let keep = 0.7_f64.powf(secs.min(2.0 * EC_SMOOTH_S) / EC_SMOOTH_S);
                (1.0 - keep) * ec + keep * prev
            }
            None => ec,
        });
        live.ec_settled = Some(ec);
    }
    live.ec_settled.filter(|v| v.is_finite())
}

/// The room's one steering reading: the mean moisture and EC of the zones that are switched on and read,
/// None where none does.
pub fn room_average(zones: &[Zone]) -> (Option<f64>, Option<f64>) {
    let mean = |of: fn(&ZoneLiveState) -> Option<f64>| {
        let on = zones.iter().filter(|z| z.enabled);
        let read: Vec<f64> = on.filter_map(|z| of(&z.live)).collect();
        (!read.is_empty()).then(|| read.iter().sum::<f64>() / read.len() as f64)
    };
    (mean(|l| l.vwc), mean(|l| l.ec))
}

/// Steer the zone, whose own probes were just read, on the room's average, or None on its own again.
pub fn steer_on(live: &mut ZoneLiveState, average: Option<(f64, Option<f64>)>) {
    let was = live.room_avg;
    live.room_avg = average.is_some();
    (live.own_vwc, live.own_ec) = (None, None);
    if let Some((vwc, ec)) = average {
        (live.own_vwc, live.own_ec) = (live.vwc, live.ec);
        (live.vwc, live.ec) = (Some(vwc), ec);
    }
    if was != live.room_avg {
        // These were another reading's: they start again from this one.
        live.peak_vwc = live.vwc.unwrap_or(0.0);
        live.vwc_window.clear();
        (live.p1_peak_before_shot, live.p1_settled_before_shot) = (None, None);
        (live.gain_pending, live.fullness_pending) = (None, None);
    }
}

/// What a pass knows about the room besides the zone itself.
pub struct Around<'a> {
    pub photo: &'a PhotoperiodState,
    /// The last shot of any zone, in a room steered on its average: its zones fall due together.
    pub room_shot_at: Option<DateTime<Utc>>,
    pub feed_ec: Option<f64>,
    pub uptime_min: f64,
    pub now: DateTime<Utc>,
}

pub fn new_grow_day(live: &ZoneLiveState, photo: &PhotoperiodState) -> bool {
    zone_new_grow_day(photo, live.last_daily_reset.as_deref(), live.phase)
}

/// Will this pass start the zone's day?
pub fn starts_day(live: &ZoneLiveState, photo: &PhotoperiodState) -> bool {
    photo.lights_on
        && live.phase != Phase::P0
        && (new_grow_day(live, photo) || (live.phase == Phase::P3 && photo.lights_just_on))
}

/// The engine's inputs for a zone whose reading was just taken.
pub fn snapshot(zone: &mut Zone, vwc: f64, around: &Around) -> ZoneSnapshot {
    let settle_min = zone.params.ec_settle_min;
    let live = &mut zone.live;
    let ec_settled = settle_ec(live, settle_min, around.now);
    refresh_minutes(live, around.now);
    let photo = around.photo;
    ZoneSnapshot {
        vwc,
        ec: live.ec,
        phase: live.phase,
        peak_vwc: live.peak_vwc,
        dryback_pct: live.dryback_pct,
        dryback_rate: live.dryback_rate,
        shot_count: live.p1_shot_count,
        phase_minutes: live.phase_minutes,
        minutes_since_shot: (around.room_shot_at)
            .map_or(live.minutes_since_shot, |t| minutes(t, around.now)),
        daily_vol: live.daily_vol_l,
        ec_smooth: live.ec.and(live.ec_smooth),
        lights_on: photo.lights_on,
        lights_just_on: photo.lights_just_on,
        hours_to_lights_on: photo.hours_to_lights_on,
        hours_to_lights_off: photo.hours_to_lights_off,
        uptime_min: around.uptime_min,
        feed_ec: around.feed_ec,
        new_grow_day: new_grow_day(live, photo),
        ec_settled,
        steering_held: false,
        hours_since_lights_on: photo.hours_since_lights_on,
        backed_up: live.backed_up,
        p1_reached: live.p1_reached,
        p1_peak_before_shot: live.p1_peak_before_shot,
        p1_extra_shots: live.p1_extra_shots,
        vwc_settled: settled_vwc(live),
        p1_settled_before_shot: live.p1_settled_before_shot,
        p1_expected_rise: live.p1_expected_rise,
        p1_flat_shots: live.p1_flat_shots,
        p1_probe_suspect: probe_suspect(live),
        ec_flushing: live.ec_flushing,
    }
}

/// The zone's settings as this pass uses them.
pub fn params(zone: &Zone, ec_known: bool) -> ZoneParams {
    let mut p = zone.params.clone();
    let live = &zone.live;
    let offset = if ec_known { live.ec_offset } else { 0.0 };
    let top = p.p1_target.min(p.field_capacity) - 1.0;
    p.p2_threshold = (p.p2_threshold + offset)
        .min(top)
        .max(p.p3_emergency_floor + 3.0);
    p.drown_ceiling = (p.field_capacity + 5.0).clamp(50.0, 100.0);
    p.p1_stall_band = match live.shot_gain {
        Some(gain) if gain > 0.0 && p.p2_shot_size > 0.0 => gain * p.p2_shot_size,
        _ => P1_STALL_BAND_PTS,
    };
    validate_params(&p).params
}

/// One half-hourly step of the EC offset toward a point drier, wetter or neutral.
pub fn step_ec_offset(cur: f64, ec_smooth: f64, target: f64, base: f64) -> f64 {
    if target <= 0.0 {
        return cur;
    }
    let want = if ec_smooth < target * 0.90 {
        -1.0
    } else if ec_smooth > target * 1.10 {
        1.0
    } else {
        0.0
    };
    let step = f64::clamp(want - cur, -1.0, 1.0);
    let most = 0.20 * base.max(0.0);
    (cur + step).clamp(-most, most)
}

/// This grow-day's stalled ramp; one from another day is over.
pub fn stall_today<'a>(live: &'a ZoneLiveState, day: &str) -> Option<&'a P1StallRecord> {
    live.p1_stall.as_ref().filter(|s| s.day == day)
}

/// Move a zone to `new` and reset what that phase starts from. `seen` is the pass's inputs, None
/// for a zone without a reading.
pub fn change_phase(
    zone: &mut Zone,
    new: Phase,
    day: &str,
    now: DateTime<Utc>,
    seen: Option<(&ZoneSnapshot, &ZoneParams)>,
) {
    let live = &mut zone.live;
    let was = live.phase;
    if new == Phase::P1 {
        live.p1_reached = false;
        live.p1_peak_before_shot = None;
        live.p1_extra_shots = 0;
        live.p1_settled_before_shot = None;
        live.p1_expected_rise = None;
        live.p1_flat_shots = 0;
        live.p1_wetup_readings.clear();
        live.fullness_shots.clear();
        live.fullness_pending = None;
    }
    if new == Phase::P0 {
        live.p1_stall = None;
    }
    if matches!(new, Phase::P0 | Phase::P3) {
        live.ec_flushing = false;
    }
    if was == Phase::P1
        && new == Phase::P2
        && let Some((s, p)) = seen
    {
        live.p1_day_peak = Some(
            live.p1_day_peak
                .unwrap_or(0.0)
                .max(s.vwc_settled.unwrap_or(s.vwc)),
        );
        if !s.backed_up
            && !s.p1_probe_suspect
            && s.vwc < p.p1_target.min(p.field_capacity)
            && p.p1_stall_shots > 0
            && p1_stall(s, p) >= p.p1_stall_shots
            && let (Some(after), Some(before)) = (s.vwc_settled, s.p1_settled_before_shot)
        {
            let at = after.max(before);
            live.p1_stall = Some(P1StallRecord {
                day: day.to_string(),
                at: round_to(at, 2),
                rewater: p1_stall_rewater(at, p.p2_threshold, p.p1_stall_band),
            });
        }
    }
    if new == Phase::P0 {
        live.daily_vol_l = 0.0;
        live.shot_count_today = 0;
        live.p1_shot_count = 0;
        live.peak_vwc = seen.map_or(0.0, |(s, _)| s.vwc);
        live.dryback_pct = 0.0;
        live.ec_offset = 0.0;
        live.last_ec_steer = None;
        live.last_daily_reset = Some(day.to_string());
        live.p1_day_peak = None;
        live.gain_pending = None;
    }
    if new == Phase::P1 {
        live.p1_shot_count = 0;
        // entering P1 at the target: the shot fired on this pass is an extra one
        live.p1_reached = seen.is_some_and(|(s, p)| s.vwc >= p.p1_target.min(p.field_capacity));
    }
    live.phase = new;
    live.phase_started_at = Some(now);
    live.phase_minutes = 0.0;
}

/// A phase picked by hand or by the AI: the zone moves, today's water stays counted.
pub fn set_phase(zone: &mut Zone, new: Phase, now: DateTime<Utc>) {
    let (vol, shots, reset, offset, steer, peak) = {
        let l = &zone.live;
        (
            l.daily_vol_l,
            l.shot_count_today,
            l.last_daily_reset.clone(),
            l.ec_offset,
            l.last_ec_steer,
            l.p1_day_peak,
        )
    };
    let day = reset.clone().unwrap_or_default();
    change_phase(zone, new, &day, now, None);
    let l = &mut zone.live;
    (l.daily_vol_l, l.shot_count_today, l.last_daily_reset) = (vol, shots, reset);
    (l.ec_offset, l.last_ec_steer, l.p1_day_peak) = (offset, steer, peak);
}

/// What another controller says a zone had since its lights-on.
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneToday {
    pub zone_id: u32,
    pub phase: Phase,
    pub litres: f64,
    pub shots: u32,
    pub peak_vwc: Option<f64>,
    pub last_shot_at: Option<DateTime<Utc>>,
}

/// Go on where the other controller stopped. Its phase is the real one: the shots of this one were only
/// imagined. Of the water, the shots and the peak the higher counts, so no litre is given twice.
pub fn take_over(zone: &mut Zone, today: &ZoneToday, now: DateTime<Utc>) {
    if zone.live.phase != today.phase {
        set_phase(zone, today.phase, now);
    }
    let live = &mut zone.live;
    live.daily_vol_l = live.daily_vol_l.max(today.litres);
    live.shot_count_today = live.shot_count_today.max(today.shots);
    live.p1_shot_count = live.p1_shot_count.max(today.shots);
    live.peak_vwc = live.peak_vwc.max(today.peak_vwc.unwrap_or(0.0));
    if let Some(at) = today.last_shot_at.filter(|at| *at <= now)
        && live.last_shot_at.is_none_or(|own| at > own)
    {
        (live.last_shot_at, live.last_shot_is_anchor) = (Some(at), false);
    }
}

/// The phase changes that need no probe, for a zone without one.
pub fn blind_transition(
    live: &ZoneLiveState,
    p: &ZoneParams,
    photo: &PhotoperiodState,
) -> Option<(Phase, String)> {
    let new_day = new_grow_day(live, photo);
    match live.phase {
        ph if !photo.lights_on && ph != Phase::P3 => {
            Some((Phase::P3, "lights-off (no moisture reading)".into()))
        }
        Phase::P3 if photo.lights_on && (photo.lights_just_on || new_day) => {
            Some((Phase::P0, "lights-on (no moisture reading)".into()))
        }
        Phase::P1 | Phase::P2 if new_day => {
            Some((Phase::P0, "a new grow-day (no moisture reading)".into()))
        }
        Phase::P0 if live.phase_minutes >= p.p0_max_wait_min => Some((
            Phase::P1,
            format!(
                "P0 timeout {:.0} min (no moisture reading)",
                live.phase_minutes
            ),
        )),
        Phase::P1 if live.p1_shot_count >= p.p1_max_shots => Some((
            Phase::P2,
            format!(
                "P1 max shots {}/{} (no moisture reading)",
                live.p1_shot_count, p.p1_max_shots
            ),
        )),
        _ => None,
    }
}

/// Litres of the daily minimum due by now, paced over the lit hours.
pub fn floor_due(p: &ZoneParams, photo: &PhotoperiodState) -> f64 {
    let clock = ZoneSnapshot {
        hours_since_lights_on: photo.hours_since_lights_on,
        hours_to_lights_off: photo.hours_to_lights_off,
        lights_on: photo.lights_on,
        ..Default::default()
    };
    p.min_daily_volume * floor_share(&clock, p)
}

fn settle_gain(live: &mut ZoneLiveState, vwc: f64, field_capacity: f64) {
    let Some(p) = live.gain_pending.take() else {
        return;
    };
    let rise = vwc - p.before;
    let expected = live.shot_gain.unwrap_or(0.0) * p.size_pct;
    let flat = rise < f64::max(FLAT_RISE_PTS, 0.3 * expected);
    // Near the ceiling most of the water runs off, which would shrink the gain a little each shot.
    let roomy = p.before < field_capacity - GAIN_HEADROOM_PTS;
    let per_pct = rise / p.size_pct;
    if p.ramp && !flat && roomy && (0.05..=3.0).contains(&per_pct) {
        let new = match live.shot_gain {
            Some(old) => old + GAIN_ALPHA * (per_pct - old),
            None => per_pct,
        };
        live.shot_gain = Some(round_to(new, 3));
    }
}

/// Learn from the last shot once it has had time to settle.
pub fn tick_gain(live: &mut ZoneLiveState, vwc: f64, field_capacity: f64, now: DateTime<Utc>) {
    if live
        .gain_pending
        .as_ref()
        .is_some_and(|p| now - p.at >= Duration::minutes(GAIN_SETTLE_MIN))
    {
        settle_gain(live, vwc, field_capacity);
    }
}

/// Water that reached a zone.
#[derive(Debug, Clone)]
pub struct Water {
    pub kind: String,
    pub size_pct: f64,
    pub litres: f64,
    /// False for a test shot: water like any other, but not one of the day's shots.
    pub steering: bool,
    /// False for a timer's shot: nothing is learned from it.
    pub learn: bool,
    /// Flat ramp shots in a row before this one, as the pass that decided it counted them.
    pub p1_stall_now: u32,
    /// The feed's end: when the zone's waits count from.
    pub ended: DateTime<Utc>,
}

/// Count water into a zone.
pub fn count_water(zone: &mut Zone, w: &Water) {
    let fc = zone.params.field_capacity;
    let live = &mut zone.live;
    if w.steering {
        if w.learn {
            if let Some(vwc) = live.vwc
                && w.size_pct > 0.0
            {
                settle_gain(live, vwc, fc);
                live.gain_pending = Some(PendingGain {
                    at: w.ended,
                    before: vwc,
                    size_pct: w.size_pct,
                    ramp: matches!(live.phase, Phase::P0 | Phase::P1),
                });
            }
        } else if let Some(vwc) = live.vwc {
            settle_gain(live, vwc, fc);
        }
        if live.phase == Phase::P1 {
            let settled = settled_vwc(live);
            live.p1_flat_shots = if live.p1_reached { 0 } else { w.p1_stall_now };
            live.p1_peak_before_shot = Some(live.peak_vwc).filter(|p| *p > 0.0);
            live.p1_settled_before_shot = settled;
            live.p1_expected_rise = live
                .shot_gain
                .filter(|g| *g > 0.0 && w.size_pct > 0.0)
                .map(|g| round_to(g * w.size_pct, 2));
            if live.p1_reached {
                live.p1_extra_shots += 1;
            }
            if let Some(v) = settled {
                live.p1_wetup_readings.push(v);
                if live.p1_wetup_readings.len() > 24 {
                    live.p1_wetup_readings.remove(0);
                }
            }
        }
        live.p1_shot_count += 1;
        live.shot_count_today += 1;
    }
    live.last_shot_at = Some(w.ended);
    live.last_shot_is_anchor = false;
    live.last_shot_kind = w.kind.clone();
    live.daily_vol_l += w.litres;
    live.minutes_since_shot = 0.0;
}

/// Move a room and its zones to a clock that was set back, keeping every wait as long as it was.
pub fn follow_clock_back(
    room: &mut Room,
    zones: &mut [Zone],
    now: DateTime<Utc>,
) -> Option<Duration> {
    let last = room.runtime.last_pass_at?;
    if now >= last - Duration::seconds(60) {
        return None;
    }
    let by = now - last;
    for t in [
        &mut room.runtime.feed_ec_good_at,
        &mut room.runtime.feed_ph_good_at,
        &mut room.runtime.off_since,
        &mut room.runtime.sump.checked_at,
        &mut room.runtime.last_pass_at,
    ]
    .into_iter()
    .flatten()
    {
        *t += by;
    }
    for z in zones {
        shift(&mut z.live, by);
    }
    Some(by)
}
