//! What a pass reads. A reading that failed is None: nothing keeps yesterday's number in its place.
use crate::Io;
use crate::manifold::level_from_distance;
use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::{
    EC_FUSION, FusionRules, ProbeMethod, ProbeQuality, Quantity, ReadingFault, SENSOR_MAX_AGE_S,
    TimedReading, TwoPointCalibration, UnitStatus, VWC_FUSION, feed_grace_ok, fuse_zone,
    to_canonical, usable_reading,
};
use crop_steering_ha::{EntityState, HardwareBackend};
use crop_steering_store::models::{Room, Zone, ZoneProbeMapping};
use std::collections::BTreeMap;

/// The dryback rate is measured over the readings of this long.
const WINDOW_MIN: i64 = 30;
/// Readings closer together than this replace each other: a fast poll adds no evidence.
const WINDOW_STEP_S: i64 = 10;

/// Seconds since a Home Assistant stamp, below zero for one in the future.
fn age_s(stamp: Option<&str>, now: DateTime<Utc>) -> Option<f64> {
    let at = DateTime::parse_from_rfc3339(stamp?).ok()?;
    Some((now - at.with_timezone(&Utc)).num_milliseconds() as f64 / 1000.0)
}

/// When it last reported, the same value or a new one.
fn reported(st: &EntityState) -> Option<&str> {
    (st.last_reported.as_deref())
        .or(st.last_updated.as_deref())
        .or(st.last_changed.as_deref())
}

pub(crate) fn changed_at(state: &EntityState) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(state.last_changed.as_deref()?)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

pub(crate) async fn read(
    backend: &dyn HardwareBackend,
    entity: &Option<String>,
) -> Option<EntityState> {
    let entity = entity.as_deref().filter(|e| !e.trim().is_empty())?;
    backend.read_entity(entity).await.ok().flatten()
}

pub(crate) fn mapped(entity: &Option<String>) -> bool {
    entity.as_deref().is_some_and(|e| !e.trim().is_empty())
}

async fn number(
    backend: &dyn HardwareBackend,
    entity: &Option<String>,
    quantity: Quantity,
    range: (f64, f64),
) -> Option<f64> {
    let st = read(backend, entity).await?;
    let v = to_canonical(quantity, st.as_f64()?, st.unit_of_measurement.as_deref()).value?;
    (range.0..=range.1).contains(&v).then_some(v)
}

/// A feed probe's number, or None once it has reported nothing for 20 minutes: a probe that stopped must
/// not hold the gate open with its last value, and one that keeps sending the same value has not stopped.
async fn live_number(
    io: Io<'_>,
    entity: &Option<String>,
    quantity: Quantity,
    range: (f64, f64),
) -> Option<f64> {
    let st = read(io.backend, entity).await?;
    let age = age_s(reported(&st), io.clock.now())?;
    if !(-60.0..=SENSOR_MAX_AGE_S).contains(&age) {
        return None;
    }
    let v = to_canonical(quantity, st.as_f64()?, st.unit_of_measurement.as_deref()).value?;
    (range.0..=range.1).contains(&v).then_some(v)
}

fn calibrated(v: f64, cal: &Option<TwoPointCalibration>) -> f64 {
    match cal {
        Some(c) if c.valid => ((v * c.slope + c.offset) * 100.0).round() / 100.0,
        _ => v,
    }
}

fn in_band(v: f64, lo: f64, hi: f64) -> bool {
    (lo <= 0.0 || v >= lo) && (hi <= 0.0 || v <= hi)
}

/// Feed water and tank, which every shot is held to.
pub async fn feed_and_tank(io: Io<'_>, room: &mut Room) {
    if io.backend.is_demo() {
        return;
    }
    let (b, now) = (io.backend, io.clock.now());
    room.env.feed_ec = live_number(io, &room.hardware.feed_ec_entity, Quantity::Ec, (0.0, 20.0))
        .await
        .map(|v| calibrated(v, &room.feed_ec_cal));
    if let Some(v) = room.env.feed_ec
        && in_band(v, room.feed_ec_min, room.feed_ec_max)
    {
        room.runtime.feed_ec_good_at = Some(now);
        room.runtime.feed_ec_good = Some(v);
    }
    room.env.feed_ph = live_number(io, &room.hardware.feed_ph_entity, Quantity::Ph, (0.0, 14.0))
        .await
        .map(|v| calibrated(v, &room.feed_ph_cal));
    if room
        .env
        .feed_ph
        .is_some_and(|v| in_band(v, room.feed_ph_min, room.feed_ph_max))
    {
        room.runtime.feed_ph_good_at = Some(now);
    }

    // Every mapped sensor must answer, and the lowest one counts.
    let mut levels = Vec::new();
    if mapped(&room.hardware.tank_level_entity) {
        let level = read(b, &room.hardware.tank_level_entity)
            .await
            .and_then(|st| {
                let v = st.as_f64()?;
                match st.unit_of_measurement.as_deref().map(str::trim) {
                    Some("L" | "l") if room.env.tank_capacity_l > 0.0 => {
                        Some(v / room.env.tank_capacity_l * 100.0)
                    }
                    Some("L" | "l") => None,
                    _ => Some(v),
                }
            });
        levels.push(level.filter(|p| (-10.0..=130.0).contains(p)));
    }
    if mapped(&room.hardware.ultrasonic_tank_entity) {
        let mm = number(
            b,
            &room.hardware.ultrasonic_tank_entity,
            Quantity::Distance,
            (0.0, 20_000.0),
        )
        .await;
        let m = &room.manifold;
        levels.push(
            mm.and_then(|mm| level_from_distance(mm, m.ultrasonic_full_mm, m.ultrasonic_empty_mm)),
        );
    }
    let all: Option<Vec<f64>> = levels.into_iter().collect();
    room.env.tank_level_pct = all.and_then(|l| l.into_iter().reduce(f64::min));
    room.env.tank_litres = room
        .env
        .tank_level_pct
        .filter(|_| room.env.tank_capacity_l > 0.0)
        .map(|p| (p / 100.0 * room.env.tank_capacity_l * 10.0).round() / 10.0);
    if let Some(p) = room.env.tank_level_pct {
        let floor = room.tank_min_pct + if room.runtime.tank_low { 4.0 } else { 0.0 };
        room.runtime.tank_low = if room.runtime.tank_low {
            p < floor
        } else {
            p <= floor
        };
    }
}

/// The feed EC the EC rules may use: measured, else the last good one inside its grace.
pub fn feed_ec_known(room: &Room, now: DateTime<Utc>) -> Option<f64> {
    room.env.feed_ec.or_else(|| {
        in_grace(
            room.runtime.feed_ec_good_at,
            room.options.feed_grace_min,
            now,
        )
        .then_some(room.runtime.feed_ec_good)
        .flatten()
    })
}

pub fn in_grace(good_at: Option<DateTime<Utc>>, grace_min: f64, now: DateTime<Utc>) -> bool {
    let secs = |t: DateTime<Utc>| t.timestamp_millis() as f64 / 1000.0;
    feed_grace_ok(secs(now), good_at.map(secs), grace_min)
}

/// Air readings, and what the mapped light reads (None: not mapped or not readable).
pub async fn climate_and_lights(io: Io<'_>, room: &mut Room) -> Option<bool> {
    if io.backend.is_demo() {
        return Some(room.env.lights_on);
    }
    let b = io.backend;
    if mapped(&room.hardware.air_temp_entity) {
        room.env.air_temp_c = number(
            b,
            &room.hardware.air_temp_entity,
            Quantity::Temperature,
            (-40.0, 80.0),
        )
        .await;
    }
    if mapped(&room.hardware.humidity_entity) {
        room.env.humidity_pct = read(b, &room.hardware.humidity_entity)
            .await
            .and_then(|s| s.as_f64())
            .filter(|v| (0.0..=100.0).contains(v));
    }
    room.env.vpd_kpa = match (room.env.air_temp_c, room.env.humidity_pct) {
        (Some(t), Some(rh)) => {
            Some((crop_steering_engine::compute_air_vpd(t, rh) * 100.0).round() / 100.0)
        }
        _ => None,
    };
    read(b, &room.hardware.lights_entity)
        .await
        .and_then(|s| s.is_on())
}

/// Why a zone gives no moisture reading, or a probe is set aside.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeTrouble {
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct ZoneReading {
    /// Why the zone has no usable moisture reading.
    pub blind: Option<ProbeTrouble>,
    pub notes: Vec<ProbeTrouble>,
}

async fn quantity(
    io: Io<'_>,
    probes: &mut [ZoneProbeMapping],
    kind: &str,
    quantity: Quantity,
    rules: &FusionRules,
    offsets: &mut BTreeMap<String, f64>,
    notes: &mut Vec<ProbeTrouble>,
) -> Result<f64, ReadingFault> {
    let now = io.clock.now();
    let mut readings = Vec::new();
    for p in probes.iter_mut().filter(|p| p.kind == kind) {
        let state = io.backend.read_entity(&p.entity_id).await.ok().flatten();
        let conv = state.as_ref().and_then(|s| {
            Some(to_canonical(
                quantity,
                s.as_f64()?,
                s.unit_of_measurement.as_deref(),
            ))
        });
        if let Some(c) = conv.as_ref().filter(|c| c.status == UnitStatus::Refused) {
            notes.push(ProbeTrouble {
                code: "CS-503",
                message: format!(
                    "{}: {}",
                    p.entity_id,
                    c.reason
                        .as_deref()
                        .unwrap_or("its unit cannot be converted")
                ),
            });
        }
        p.last_value = conv.and_then(|c| c.value).map(|v| v + p.offset);
        let stamp = |f: fn(&EntityState) -> Option<&str>| age_s(state.as_ref().and_then(f), now);
        readings.push(TimedReading {
            entity_id: p.entity_id.clone(),
            value: p.last_value,
            reported_age_s: stamp(reported),
            changed_age_s: stamp(|s| s.last_changed.as_deref()),
            ..Default::default()
        });
    }
    let fused = fuse_zone(&readings, offsets, rules, ProbeMethod::Median);
    let result = usable_reading(
        fused.value,
        fused.unchanged_s,
        (rules.lo, rules.hi),
        SENSOR_MAX_AGE_S,
    );
    for p in probes.iter_mut().filter(|p| p.kind == kind) {
        let frozen = readings
            .iter()
            .find(|r| r.entity_id == p.entity_id)
            .and_then(|r| r.changed_age_s)
            .is_some_and(|a| a > SENSOR_MAX_AGE_S);
        p.healthy = !frozen
            && matches!(
                fused.quality.get(&p.entity_id),
                Some((ProbeQuality::Good, _))
            );
        p.note = if frozen {
            Some("has not changed for 20 min (CS-101)".into())
        } else {
            fused.excluded.get(&p.entity_id).cloned()
        };
    }
    // Out of range is a fault of its own: every probe answered, and none can be steered on.
    if result == Err(ReadingFault::NoReading)
        && !readings.is_empty()
        && readings.iter().all(|r| r.value.is_some())
    {
        return Err(ReadingFault::OutOfRange);
    }
    result
}

/// Read a zone's probes into `live.vwc` and `live.ec`: None unless there is a usable reading now.
pub async fn zone(io: Io<'_>, zone: &mut Zone) -> ZoneReading {
    let mut out = ZoneReading::default();
    let live = &mut zone.live;
    let vwc = quantity(
        io,
        &mut zone.probes,
        "vwc",
        Quantity::Vwc,
        &VWC_FUSION,
        &mut live.vwc_offsets,
        &mut out.notes,
    )
    .await;
    live.vwc = vwc.ok();
    live.ec = quantity(
        io,
        &mut zone.probes,
        "ec",
        Quantity::Ec,
        &EC_FUSION,
        &mut live.ec_offsets,
        &mut out.notes,
    )
    .await
    .ok();
    live.root_temp_c = None;
    for p in zone.probes.iter_mut().filter(|p| p.kind == "temp") {
        let v = number(
            io.backend,
            &Some(p.entity_id.clone()),
            Quantity::Temperature,
            (-10.0, 60.0),
        )
        .await
        .map(|v| v + p.offset);
        (p.last_value, p.healthy) = (v, v.is_some());
        live.root_temp_c = live.root_temp_c.or(v);
    }
    if let Err(fault) = vwc {
        let what = match fault {
            _ if !zone.probes.iter().any(|p| p.kind == "vwc") => {
                out.blind = Some(ProbeTrouble {
                    code: "CS-603",
                    message: "no moisture probe is mapped to this zone.".into(),
                });
                return out;
            }
            ReadingFault::Flat => "its reading has not changed for 20 min",
            ReadingFault::OutOfRange => "its reading is outside 0 to 100 %",
            ReadingFault::NoReading => "it gives no reading",
            ReadingFault::Future => "its reading is stamped in the future: check the clocks",
            ReadingFault::NoTime => "its reading has no time, so its age is not known",
        };
        out.blind = Some(ProbeTrouble {
            code: fault.code(),
            message: format!("the moisture probe cannot be used: {what}."),
        });
    }
    out
}

/// Take a reading into the zone's peak, window, dryback and rate.
pub fn take_reading(zone: &mut Zone, vwc: f64, now: DateTime<Utc>) {
    let live = &mut zone.live;
    live.last_reading_at = Some(now);
    live.peak_vwc = live.peak_vwc.max(vwc);
    // The last one stands in for the step it began: replacing it while it is fresh would never let a
    // fast poll's window grow.
    if let [.., (before, _), (last, _)] = live.vwc_window[..]
        && (last - before).abs() < Duration::seconds(WINDOW_STEP_S)
    {
        live.vwc_window.pop();
    }
    live.vwc_window.push((now, vwc));
    live.vwc_window
        .retain(|(t, _)| *t > now - Duration::minutes(WINDOW_MIN) && *t <= now);
    live.dryback_pct = if live.peak_vwc > 0.0 {
        (live.peak_vwc - vwc) / live.peak_vwc * 100.0
    } else {
        0.0
    };
    live.dryback_rate = match live.vwc_window.first() {
        Some((t0, v0)) if live.vwc_window.len() >= 3 && now > *t0 => {
            ((v0 - vwc) / ((now - *t0).num_milliseconds() as f64 / 3.6e6)).max(0.0)
        }
        _ => 0.0,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use crop_steering_store::models::ZoneLiveState;

    fn blank() -> Zone {
        Zone {
            id: 1,
            room_id: "r".into(),
            name: "Z1".into(),
            enabled: true,
            manual_override: false,
            irrigation_mode: Default::default(),
            plant_count: 1,
            substrate_l_per_plant: 1.0,
            drippers_per_plant: 1,
            dripper_flow_lph: 1.0,
            valve_entity: None,
            flush_valve_entity: None,
            probes: vec![],
            params: Default::default(),
            live: ZoneLiveState::default(),
            loaded: Default::default(),
        }
    }

    #[test]
    fn the_rate_is_per_hour_whatever_the_poll_interval() {
        let t0 = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
        for step in [5, 15, 60] {
            let mut z = blank();
            for s in (0..3600).step_by(step) {
                // 2 points an hour
                take_reading(
                    &mut z,
                    60.0 - s as f64 / 1800.0,
                    t0 + Duration::seconds(s as i64),
                );
            }
            assert!(
                (z.live.dryback_rate - 2.0).abs() < 1e-6,
                "{step}: {}",
                z.live.dryback_rate
            );
            assert!(z.live.dryback_pct > 3.0);
            assert!(z.live.vwc_window.len() <= 181);
        }
    }
}
