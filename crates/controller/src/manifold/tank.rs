//! What the batch tank reads: its level, and whether it is full.
use super::Ctx;
use crop_steering_engine::{Quantity, UnitStatus, to_canonical};
use crop_steering_store::models::Room;

/// Never pump or dose out of a tank at or below this, whatever the room's minimum says.
pub(super) const MIN_PCT: f64 = 8.0;
/// A level outside this is a sensor with no echo or a wrong calibration, not a tank.
const PLAUSIBLE_PCT: std::ops::RangeInclusive<f64> = -10.0..=120.0;

pub(super) enum Level {
    NotMapped,
    Unreadable(String),
    /// The lowest and highest of the mapped sensors.
    Pct {
        low: f64,
        high: f64,
    },
}

pub(super) enum Full {
    Yes,
    No,
    Unknown(String),
}

/// 100 % at the full distance, 0 % at the empty one. The sensor looks down, so a small distance is
/// a full tank. None when the calibration or the reading makes no sense.
pub fn level_from_distance(mm: f64, full_mm: f64, empty_mm: f64) -> Option<f64> {
    if !(mm.is_finite() && mm > 0.0 && full_mm >= 0.0 && empty_mm > full_mm) {
        return None;
    }
    let pct = (empty_mm - mm) / (empty_mm - full_mm) * 100.0;
    PLAUSIBLE_PCT.contains(&pct).then_some(pct)
}

/// What the level sensor says, in percent: it reads percent, or litres of a tank whose size is set.
pub fn level_from_sensor(value: f64, unit: Option<&str>, capacity_l: f64) -> Option<f64> {
    let unit = unit.map_or("", str::trim);
    if matches!(unit, "" | "%") {
        return Some(value);
    }
    let read = to_canonical(Quantity::Volume, value, Some(unit));
    let ml = read
        .value
        .filter(|_| read.status == UnitStatus::Recognised && capacity_l > 0.0)?;
    Some(ml / 1000.0 / capacity_l * 100.0)
}

/// The tank level read now, never the room's remembered one. Every mapped sensor must answer.
pub(super) async fn level(ctx: Ctx<'_>, room: &Room) -> Level {
    if ctx.backend.is_demo() {
        return room
            .env
            .tank_level_pct
            .map_or(Level::NotMapped, |p| Level::Pct { low: p, high: p });
    }
    let mut seen: Vec<f64> = Vec::new();
    if let Some(e) = &room.hardware.ultrasonic_tank_entity {
        let cfg = &room.manifold;
        let pct = ctx.number(e, Quantity::Distance).await.and_then(|mm| {
            level_from_distance(mm, cfg.ultrasonic_full_mm, cfg.ultrasonic_empty_mm)
        });
        match pct {
            Some(p) => seen.push(p),
            None => return Level::Unreadable(format!("the tank level ({e}) can't be read")),
        }
    }
    if let Some(e) = &room.hardware.tank_level_entity {
        let pct = match ctx.backend.read_entity(e).await {
            Ok(Some(st)) => st
                .as_f64()
                .and_then(|v| {
                    level_from_sensor(
                        v,
                        st.unit_of_measurement.as_deref(),
                        room.env.tank_capacity_l,
                    )
                })
                .filter(|p| PLAUSIBLE_PCT.contains(p)),
            _ => None,
        };
        match pct {
            Some(p) => seen.push(p),
            None => return Level::Unreadable(format!("the tank level ({e}) can't be read")),
        }
    }
    match (
        seen.iter().copied().reduce(f64::min),
        seen.iter().copied().reduce(f64::max),
    ) {
        (Some(low), Some(high)) => Level::Pct { low, high },
        _ => Level::NotMapped,
    }
}

/// Whether the tank reads full. Either sensor saying full is enough; every mapped one must answer.
pub(super) async fn full(ctx: Ctx<'_>, room: &Room) -> Full {
    let mut known = false;
    let mut is_full = false;
    if let Some(e) = &room.hardware.full_sensor_entity {
        let want = match room.manifold.full_state.trim() {
            "" => "on",
            s => s,
        };
        let state = match ctx.backend.read_entity(e).await {
            Ok(Some(st)) => st.state.trim().to_ascii_lowercase(),
            _ => String::new(),
        };
        if matches!(state.as_str(), "" | "unknown" | "unavailable" | "none") {
            return Full::Unknown("the tank's full sensor can't be read".into());
        }
        let hit = state == want.to_ascii_lowercase();
        // With on/off words, any other word is a sensor that is not set up, and it would never read full.
        if !hit
            && matches!(want.to_ascii_lowercase().as_str(), "on" | "off")
            && !matches!(state.as_str(), "on" | "off")
        {
            return Full::Unknown(format!(
                "the tank's full sensor reads {state:?}, not on or off (set what it reads when full)"
            ));
        }
        (known, is_full) = (true, hit);
    }
    match level(ctx, room).await {
        Level::Pct { high, .. } => (known, is_full) = (true, is_full || high >= 100.0),
        Level::Unreadable(why) => return Full::Unknown(why),
        Level::NotMapped => {}
    }
    match (known, is_full) {
        (true, true) => Full::Yes,
        (true, false) => Full::No,
        (false, _) => Full::Unknown("the tank has no full sensor and no level sensor".into()),
    }
}

/// Why a dose must not go into this tank, or None: its water must be known and above its minimum.
pub(super) async fn refuses_dose(ctx: Ctx<'_>, room: &Room) -> Option<String> {
    let min = room.tank_min_pct.max(MIN_PCT);
    match level(ctx, room).await {
        Level::Pct { low, .. } if low > min => None,
        Level::Pct { low, .. } => Some(format!(
            "the tank is at {low:.0}% ({:.0} L), at or below its {min:.0}% minimum",
            (low.max(0.0) / 100.0) * room.env.tank_capacity_l
        )),
        Level::Unreadable(why) => Some(why),
        Level::NotMapped if ctx.backend.is_demo() => None,
        Level::NotMapped => match full(ctx, room).await {
            Full::Yes => None,
            Full::No => Some("the tank's level is not known: only a full sensor is mapped, and it does not read full".into()),
            Full::Unknown(why) => Some(why),
        },
    }
}

/// A feed probe older than this is stale.
const PROBE_MAX_AGE_S: i64 = 900;

/// A tank probe read now, calibrated, in mS/cm or pH. None: no usable or no recent reading.
pub(super) async fn probe(ctx: Ctx<'_>, room: &Room, quantity: Quantity) -> Option<f64> {
    if ctx.backend.is_demo() {
        return match quantity {
            Quantity::Ec => room.env.feed_ec,
            _ => room.env.feed_ph,
        };
    }
    let (entity, cal) = match quantity {
        Quantity::Ec => (&room.hardware.feed_ec_entity, &room.feed_ec_cal),
        _ => (&room.hardware.feed_ph_entity, &room.feed_ph_cal),
    };
    let st = ctx.backend.read_entity(entity.as_deref()?).await.ok()??;
    if st
        .reported_age_seconds(ctx.clock.now())
        .is_none_or(|age| age > PROBE_MAX_AGE_S)
    {
        return None;
    }
    let read = to_canonical(quantity, st.as_f64()?, st.unit_of_measurement.as_deref());
    let value = read.value.filter(|_| {
        matches!(
            read.status,
            UnitStatus::Recognised | UnitStatus::Unrecognised
        )
    })?;
    let value = match cal {
        Some(c) if c.valid => value * c.slope + c.offset,
        _ => value,
    };
    let plausible = match quantity {
        Quantity::Ec => (0.0..=20.0).contains(&value),
        _ => (0.0..=14.0).contains(&value),
    };
    plausible.then_some(value)
}
