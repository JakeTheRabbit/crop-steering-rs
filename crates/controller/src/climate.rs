//! Room climate: reads the sensors, decides, and writes only what changed. A reading that is missing or
//! old is never replaced by a guess: whatever depended on it goes to its safe side.
use crate::manifold::{self, Ctx};
use crate::{Io, watchdog};
use anyhow::{Result, bail};
use chrono::{DateTime, Duration, Timelike, Utc};
use crop_steering_engine::{
    AlertSeverity, ClimateDecision, ClimatePidConfig, ClimateSnapshot, ClimateTargets, Quantity,
    UnitStatus, compute_air_vpd, compute_dew_point, compute_dli_from_ppfd, compute_leaf_vpd,
    compute_light_acclimation_pct, compute_mold_risk_index, compute_photoperiod,
    evaluate_climate_control, to_canonical, usable_lights,
};
use crop_steering_ha::clock::Clock;
use crop_steering_ha::{EntityState, HardwareBackend};
use crop_steering_store::Store;
use crop_steering_store::models::{
    ClimateControlConfig, ControlMode, HardwareMapping, HourlySetpoint, Room, StrainRecipe,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::RangeInclusive;

/// A reading older than this is stale.
const STALE_S: i64 = 900;
/// A setting that has not changed is sent again after this long, in case the device lost it.
const REASSERT_S: i64 = 1800;
/// A command that failed is sent again after this long.
const RETRY_S: i64 = 120;
/// The CO2 valve stays shut this long after a full run, and its close is tried again this often.
const CO2_REST_S: i64 = 120;
const CO2_RETRY_S: i64 = 10;
const CO2_REALERT_S: i64 = 1800;
/// Not a CS code: the live controller has none for climate.
pub(crate) const CO2_CODE: &str = "CO2";
pub(crate) const LET_GO_CODE: &str = "CLIMATE";
/// While a shot or a run holds up the climate step, its safety limits read their sensors this often, and
/// a sensor that is slower than this to answer has not answered.
const LIMITS_S: i64 = 10;
const LIMIT_READ: std::time::Duration = std::time::Duration::from_secs(1);
/// The canopy must read too hot this long before the lights are touched.
const HOT_S: i64 = 120;
/// CO2 must read low, or recovered, this long before the lights follow it.
const LOW_CO2_S: i64 = 300;

const AIR_C: RangeInclusive<f64> = -10.0..=60.0;
const RH_PCT: RangeInclusive<f64> = 1.0..=100.0;
/// Outdoor air holds over 400 ppm: under this a CO2 sensor is broken, not a room short of CO2.
const CO2_PPM: RangeInclusive<f64> = 250.0..=10_000.0;

/// Look up the exact hourly setpoint for `(grow_day, local_hour)` from a `StrainRecipe`,
/// checking `day_overrides` first and falling back to the matching `RecipeStage.hourly_profile`.
pub fn resolve_recipe_hour(
    recipe: &StrainRecipe,
    grow_day: u32,
    local_hour: u8,
) -> Option<HourlySetpoint> {
    let h = local_hour % 24;
    if let Some(ov) = recipe.day_overrides.iter().find(|d| d.day == grow_day)
        && let Some(pt) = ov.hours.iter().find(|x| x.hour == h)
    {
        return Some(pt.clone());
    }
    let stage = recipe
        .stages
        .iter()
        .find(|s| grow_day >= s.start_day && grow_day <= s.end_day)
        .or_else(|| recipe.stages.last())?;
    stage.hourly_profile.iter().find(|x| x.hour == h).cloned()
}

/// One command to one climate device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Cmd {
    Switch(bool),
    Ac { mode: String, setpoint_c: f64 },
    Humidity { on: bool, target_pct: f64 },
    Fan(u8),
    Light(u8),
}

impl Cmd {
    /// Close enough to what the device already has.
    fn same(&self, other: &Cmd) -> bool {
        match (self, other) {
            (
                Cmd::Ac {
                    mode: a,
                    setpoint_c: x,
                },
                Cmd::Ac {
                    mode: b,
                    setpoint_c: y,
                },
            ) => a == b && (x - y).abs() < 0.5,
            (
                Cmd::Humidity {
                    on: a,
                    target_pct: x,
                },
                Cmd::Humidity {
                    on: b,
                    target_pct: y,
                },
            ) => a == b && (!a || (x - y).abs() < 1.0),
            (Cmd::Fan(a), Cmd::Fan(b)) => a == b || ((*a > 0) == (*b > 0) && a.abs_diff(*b) < 3),
            _ => self == other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Write {
    cmd: Cmd,
    at: DateTime<Utc>,
    ok: bool,
}

/// An open CO2 valve, written before it is opened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Co2Open {
    entity: String,
    opened_at: DateTime<Utc>,
    boot_id: String,
    /// Opened by a person, so it may run with climate control off.
    #[serde(default)]
    by_hand: bool,
    /// It was told to close and does not read closed.
    #[serde(default)]
    closing_since: Option<DateTime<Utc>>,
    #[serde(default)]
    tried_at: Option<DateTime<Utc>>,
    #[serde(default)]
    alerted_at: Option<DateTime<Utc>>,
}

/// A light dimmed on dry substrate, with what it read before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct DryDim {
    entity: String,
    was: f64,
    set: f64,
    since: DateTime<Utc>,
}

/// What climate control must remember across a restart.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Runtime {
    boot_id: String,
    /// The writes below were dropped, not sent.
    shadow: bool,
    last_tick: Option<DateTime<Utc>>,
    /// When the safety limits last read their sensors between two of those.
    limits_at: Option<DateTime<Utc>>,
    /// The last command to each device.
    writes: BTreeMap<String, Write>,
    /// What did not take the command that lets go of it when the room left this controller's hands.
    left: BTreeMap<String, Write>,
    co2: Option<Co2Open>,
    co2_rest_until: Option<DateTime<Utc>>,
    /// When each compressor last changed over.
    turned: BTreeMap<String, DateTime<Utc>>,
    hot_since: Option<DateTime<Utc>>,
    cutoff_since: Option<DateTime<Utc>>,
    hot: bool,
    cut: bool,
    low_co2_since: Option<DateTime<Utc>>,
    low_co2_ok_since: Option<DateTime<Utc>>,
    low_co2: bool,
    dry_dim: Option<DryDim>,
    dry_since: Option<DateTime<Utc>>,
    wet_since: Option<DateTime<Utc>>,
    /// As it was last read or written here. What differs from it is this task's own change.
    #[serde(skip)]
    base: Option<Box<Runtime>>,
}

/// `mine` where this task changed it since `base`, else what is stored now.
fn newer<T: PartialEq>(base: &T, mine: T, stored: T) -> T {
    if mine == *base { stored } else { mine }
}

/// The same, entry by entry.
fn newer_each<V: PartialEq + Clone>(
    base: &BTreeMap<String, V>,
    mine: &BTreeMap<String, V>,
    mut stored: BTreeMap<String, V>,
) -> BTreeMap<String, V> {
    for key in base.keys().chain(mine.keys()) {
        match mine.get(key) {
            v if v == base.get(key) => {}
            Some(v) => _ = stored.insert(key.clone(), v.clone()),
            None => _ = stored.remove(key),
        }
    }
    stored
}

/// The CO2 valve's record when two tasks changed it. An opening is only forgotten by whoever proved
/// that same opening shut.
fn newer_co2(
    base: &Option<Co2Open>,
    mine: Option<Co2Open>,
    stored: Option<Co2Open>,
) -> Option<Co2Open> {
    if mine == *base {
        return stored;
    }
    let was_open = |now: &Co2Open| {
        (base.as_ref()).is_some_and(|b| b.opened_at == now.opened_at && b.entity == now.entity)
    };
    match (mine, stored) {
        (None, stored) => stored.filter(|s| !was_open(s)),
        (Some(mine), None) => Some(mine).filter(|m| !was_open(m)),
        (Some(mine), Some(stored)) => Some(Co2Open {
            opened_at: stored.opened_at.min(mine.opened_at),
            closing_since: stored.closing_since.or(mine.closing_since),
            tried_at: stored.tried_at.max(mine.tried_at),
            alerted_at: stored.alerted_at.max(mine.alerted_at),
            ..stored
        }),
    }
}

/// This task's changes laid over what is stored now.
fn merged(base: &Runtime, mine: Runtime, stored: Runtime) -> Runtime {
    let b = base;
    Runtime {
        boot_id: newer(&b.boot_id, mine.boot_id, stored.boot_id),
        shadow: newer(&b.shadow, mine.shadow, stored.shadow),
        last_tick: newer(&b.last_tick, mine.last_tick, stored.last_tick),
        limits_at: newer(&b.limits_at, mine.limits_at, stored.limits_at),
        writes: newer_each(&b.writes, &mine.writes, stored.writes),
        left: newer_each(&b.left, &mine.left, stored.left),
        co2: newer_co2(&b.co2, mine.co2, stored.co2),
        co2_rest_until: newer(
            &b.co2_rest_until,
            mine.co2_rest_until,
            stored.co2_rest_until,
        ),
        turned: newer_each(&b.turned, &mine.turned, stored.turned),
        hot_since: newer(&b.hot_since, mine.hot_since, stored.hot_since),
        cutoff_since: newer(&b.cutoff_since, mine.cutoff_since, stored.cutoff_since),
        hot: newer(&b.hot, mine.hot, stored.hot),
        cut: newer(&b.cut, mine.cut, stored.cut),
        low_co2_since: newer(&b.low_co2_since, mine.low_co2_since, stored.low_co2_since),
        low_co2_ok_since: newer(
            &b.low_co2_ok_since,
            mine.low_co2_ok_since,
            stored.low_co2_ok_since,
        ),
        low_co2: newer(&b.low_co2, mine.low_co2, stored.low_co2),
        dry_dim: newer(&b.dry_dim, mine.dry_dim, stored.dry_dim),
        dry_since: newer(&b.dry_since, mine.dry_since, stored.dry_since),
        wet_since: newer(&b.wet_since, mine.wet_since, stored.wet_since),
        base: None,
    }
}

fn key(room_id: &str) -> String {
    format!("climate:{room_id}")
}

fn load(ctx: Ctx, room_id: &str) -> Result<Runtime> {
    let mut rt: Runtime = ctx
        .store
        .get_runtime_state(&key(room_id))?
        .unwrap_or_default();
    rt.base = Some(Box::new(rt.clone()));
    Ok(rt)
}

/// Store what this task changed, and take over what others did. A person's command, a stop and the
/// limits run beside a climate step, which waits for devices: none may write back what it read before.
fn save(ctx: Ctx, room_id: &str, rt: &mut Runtime) -> Result<()> {
    let mut mine = rt.clone();
    let base = mine.base.take().unwrap_or_default();
    *rt = ctx.store.update_runtime_state(&key(room_id), |stored| {
        merged(&base, mine, stored.unwrap_or_default())
    })?;
    rt.base = Some(Box::new(rt.clone()));
    Ok(())
}

/// Whether `since` is at least `secs` ago. A stamp in the future (the clock was set back) counts as
/// long ago, so nothing is held for ever by it.
fn passed(now: DateTime<Utc>, since: DateTime<Utc>, secs: i64) -> bool {
    since > now || (now - since).num_seconds() >= secs
}

/// When an open CO2 valve's longest run ends. None: it is shut.
pub(crate) fn gas_until(store: &Store, room_id: &str) -> Result<Option<DateTime<Utc>>> {
    let rt: Runtime = store.get_runtime_state(&key(room_id))?.unwrap_or_default();
    let (Some(open), Some(room)) = (rt.co2, store.get_room(room_id)?) else {
        return Ok(None);
    };
    Ok(Some(
        open.opened_at + Duration::seconds(co2_max_run_s(&room)),
    ))
}

/// STOP ALL was pressed: no CO2 until a person switches watering on again. Kept apart from the runtime,
/// which a pass that is under way writes back whole.
fn stopped_key(room_id: &str) -> String {
    format!("co2_stopped:{room_id}")
}

fn is_stopped(store: &Store, room_id: &str) -> Result<bool> {
    let key = stopped_key(room_id);
    if store.get_runtime_state::<bool>(&key)? != Some(true) {
        return Ok(false);
    }
    if store.get_room(room_id)?.is_some_and(|r| r.watering_enabled) {
        store.put_runtime_state(&key, &false)?;
        return Ok(false);
    }
    Ok(true)
}

/// Shut the room's CO2 valve now, whenever it was last told to. `all`: a person's STOP ALL, which shuts
/// it whoever opened it and keeps it shut. -> whether it is shut, as far as this controller opened it.
pub(crate) async fn stop_gas(io: Io<'_>, room: &Room, all: bool, why: &str) -> Result<bool> {
    let ctx = Ctx {
        store: io.store,
        backend: io.backend,
        clock: io.clock,
    };
    if ctx.backend.is_demo() {
        return Ok(true);
    }
    let mut rt = load(ctx, &room.id)?;
    let all = all && !ctx.backend.is_shadow();
    if all {
        ctx.store.put_runtime_state(&stopped_key(&room.id), &true)?;
    }
    if rt.co2.is_none()
        && let Some(valve) = room.hardware.co2_valve_entity.as_ref()
        && is_switch(valve)
    {
        let opened = (ctx.store.list_opened()?.iter()).any(|d| d.entity_id == *valve);
        if opened || (all && ctx.is_on(valve).await != Some(false)) {
            rt.co2 = Some(co2_open(valve, ctx.clock.now(), false));
        }
    }
    let Some(open) = rt.co2.as_mut() else {
        return Ok(true);
    };
    open.tried_at = None;
    close_co2(ctx, &room.id, &mut rt, why).await?;
    let shut = rt.co2.is_none();
    if shut {
        ctx.store
            .update_room(&room.id, |r| r.env.co2_injecting = false)?;
    }
    Ok(shut)
}

/// Track how long something has held -> whether it has for `secs`.
fn held(since: &mut Option<DateTime<Utc>>, now: DateTime<Utc>, is: bool, secs: i64) -> bool {
    if !is {
        *since = None;
        return false;
    }
    let at = *since.get_or_insert(now);
    if at > now {
        *since = Some(now);
        return false;
    }
    (now - at).num_seconds() >= secs
}

/// A sensor's reading now: recent, in a unit that is known, and possible. None otherwise.
async fn fresh(
    ctx: Ctx<'_>,
    entity: &Option<String>,
    unit: Unit,
    range: RangeInclusive<f64>,
) -> Option<f64> {
    let st = ctx.backend.read_entity(entity.as_deref()?).await.ok()??;
    if st.reported_age_seconds(ctx.clock.now())? > STALE_S {
        return None;
    }
    let value = st.as_f64()?;
    let named = st
        .unit_of_measurement
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty());
    let value = match unit {
        Unit::Known(q) => {
            let read = to_canonical(q, value, named);
            read.value
                .filter(|_| named.is_none() || read.status == UnitStatus::Recognised)?
        }
        Unit::Named(words) => {
            if named.is_some_and(|n| !words.iter().any(|w| w.eq_ignore_ascii_case(n))) {
                return None;
            }
            value
        }
        Unit::Any => value,
    };
    range.contains(&value).then_some(value)
}

#[derive(Clone, Copy)]
enum Unit {
    Known(Quantity),
    Named(&'static [&'static str]),
    Any,
}

const TEMP: Unit = Unit::Known(Quantity::Temperature);
const ANY: RangeInclusive<f64> = -1e9..=1e9;

/// What the control loop may act on. None: not known, and never a stand-in.
#[derive(Default, Clone, Copy)]
struct Sensed {
    temp: Option<f64>,
    rh: Option<f64>,
    co2: Option<f64>,
    lights_on: Option<bool>,
}

/// The schedule's lights, in the room's own time. None when the hours or the time zone are not usable.
fn scheduled_lights(room: &Room, now: DateTime<Utc>) -> Option<bool> {
    let tz = room.tz().ok()?;
    let (on, off) = usable_lights(room.lights_on_hour, room.lights_off_hour)?;
    Some(compute_photoperiod(now, tz, on, off, None, None, None).lights_on)
}

fn photo_hours(room: &Room) -> f64 {
    (room.lights_off_hour - room.lights_on_hour).rem_euclid(24.0)
}

/// Two sensors: both must answer, and the higher one counts.
async fn co2_ppm(ctx: Ctx<'_>, hw: &HardwareMapping) -> Option<f64> {
    let ppm = Unit::Named(&["ppm"]);
    let mains = fresh(ctx, &hw.co2_entity, ppm, CO2_PPM).await?;
    if hw.co2_secondary_entity.is_none() {
        return Some(mains);
    }
    let second = fresh(ctx, &hw.co2_secondary_entity, ppm, CO2_PPM).await?;
    Some(mains.max(second))
}

/// Read every mapped climate sensor into the room. One that does not answer reads nothing: an old
/// value must never look like a new one.
async fn sense(ctx: Ctx<'_>, room: &mut Room, now: DateTime<Utc>) -> Sensed {
    let hw = room.hardware.clone();
    let mut got = Sensed {
        lights_on: scheduled_lights(room, now),
        temp: fresh(ctx, &hw.air_temp_entity, TEMP, AIR_C).await,
        rh: fresh(ctx, &hw.humidity_entity, Unit::Named(&["%"]), RH_PCT).await,
        co2: None,
    };
    got.co2 = co2_ppm(ctx, &hw).await;
    let env = &mut room.env;
    if hw.air_temp_entity.is_some() {
        env.air_temp_c = got.temp;
    }
    if hw.humidity_entity.is_some() {
        env.humidity_pct = got.rh;
    }
    if hw.co2_entity.is_some() {
        env.co2_ppm = got.co2;
    }
    for (entity, unit, slot) in [
        (&hw.leaf_temp_entity, TEMP, &mut env.leaf_temp_c),
        (&hw.root_temp_entity, TEMP, &mut env.root_temp_c),
        (&hw.dew_point_entity, TEMP, &mut env.dew_point_c),
        (&hw.feed_water_temp_entity, TEMP, &mut env.feed_water_temp_c),
        (&hw.ppfd_entity, Unit::Any, &mut env.ppfd_umol),
        (&hw.dli_entity, Unit::Any, &mut env.dli_mol),
        (&hw.air_velocity_entity, Unit::Any, &mut env.air_velocity_ms),
        (&hw.vpd_entity, Unit::Any, &mut env.vpd_kpa),
        (&hw.leaf_vpd_entity, Unit::Any, &mut env.leaf_vpd_kpa),
    ] {
        if entity.is_some() {
            *slot = fresh(ctx, entity, unit, ANY).await;
        }
    }
    if let Some(e) = &hw.zigbee_bridge_entity {
        env.zigbee_bridge_online = ctx.is_on(e).await;
    }
    if let Some(e) = &hw.ultrasonic_tank_entity {
        let mm = ctx.number(e, Quantity::Distance).await;
        let cfg = &room.manifold;
        let pct = mm
            .and_then(|mm| {
                manifold::level_from_distance(mm, cfg.ultrasonic_full_mm, cfg.ultrasonic_empty_mm)
            })
            .map(|p| (p.clamp(0.0, 100.0) * 10.0).round() / 10.0);
        env.ultrasonic_mm = mm;
        // With a level sensor too, the lower one counts and both must answer.
        env.tank_level_pct = match (&hw.tank_level_entity, pct) {
            (Some(_), Some(p)) => env.tank_level_pct.map(|q| q.min(p)),
            (_, p) => p,
        };
        env.tank_litres = env
            .tank_level_pct
            .map(|p| (p / 100.0 * env.tank_capacity_l * 10.0).round() / 10.0);
    }
    got
}

/// Work out what the sensors do not measure, from what they do.
fn derive(room: &mut Room, demo: bool) {
    let hw = &room.hardware;
    let env = &mut room.env;
    let offset = room.climate.leaf_temp_offset_c;
    let round = |v: f64| (v * 10.0).round() / 10.0;
    if hw.leaf_temp_entity.is_none() && !demo {
        env.leaf_temp_c = env.air_temp_c.map(|t| round(t + offset));
    } else if demo {
        env.leaf_temp_c = env
            .leaf_temp_c
            .or(env.air_temp_c.map(|t| round(t + offset)));
    }
    let air = env.air_temp_c.zip(env.humidity_pct);
    if hw.vpd_entity.is_none() || demo {
        env.vpd_kpa = air.map(|(t, rh)| compute_air_vpd(t, rh));
    }
    if hw.leaf_vpd_entity.is_none() || demo {
        env.leaf_vpd_kpa = air
            .zip(env.leaf_temp_c)
            .map(|((t, rh), leaf)| compute_leaf_vpd(t, leaf, rh));
    }
    if hw.dew_point_entity.is_none() || demo {
        env.dew_point_c = air.map(|(t, rh)| compute_dew_point(t, rh));
    }
    env.mold_risk_pct = air.map(|(t, rh)| compute_mold_risk_index(t, rh));
    if hw.dli_entity.is_none() || demo {
        let hours = (room.lights_off_hour - room.lights_on_hour).rem_euclid(24.0);
        env.dli_mol = env.ppfd_umol.map(|p| compute_dli_from_ppfd(p, hours));
    }
}

/// The recipe's targets for this hour, once climate control is switched on.
fn follow_recipe(ctx: Ctx, room: &mut Room, now: DateTime<Utc>, lights_on: bool) {
    let Some(rid) = room.climate.follow_recipe_id.clone() else {
        return;
    };
    let Ok(tz) = room.tz() else { return };
    let mut hour = now.with_timezone(&tz).hour() as u8;
    if ctx.backend.is_demo() {
        // The demo's day runs fast: the hour follows its lights, not the wall clock.
        let on = room.lights_on_hour.round() as u8 % 24;
        let off = room.lights_off_hour.round() as u8 % 24;
        let lit = if on < off {
            (on..off).contains(&hour)
        } else {
            hour >= on || hour < off
        };
        if lights_on && !lit {
            hour = (on + 6) % 24;
        } else if !lights_on && lit {
            hour = (off + 3) % 24;
        }
    }
    if let Ok(Some(recipe)) = ctx.store.get_recipe(&rid)
        && let Some(hr) = resolve_recipe_hour(&recipe, room.grow_day, hour)
    {
        let c = &mut room.climate;
        c.target_temp_c = hr.temp_c;
        c.target_rh_pct = hr.rh_pct;
        c.target_vpd_kpa = hr.vpd_kpa;
        c.target_co2_ppm = hr.co2_ppm;
        c.target_ppfd = hr.ppfd;
    }
}

fn pid_config(room: &Room) -> ClimatePidConfig {
    let c = &room.climate;
    ClimatePidConfig {
        ac_kp: c.ac_kp,
        ac_ki: c.ac_ki,
        ac_kd: c.ac_kd,
        temp_deadband_c: c.temp_deadband_c,
        rh_deadband_pct: c.rh_deadband_pct,
        co2_deadband_ppm: c.co2_deadband_ppm,
        co2_exhaust_interlock: c.co2_exhaust_interlock,
        max_co2_safety_ppm: c.max_co2_safety_ppm,
        high_temp_dim_c: c.high_temp_dim_c,
        high_temp_cutoff_c: c.high_temp_cutoff_c,
        max_fixture_ppfd: c.max_fixture_ppfd,
        exhaust_min_pct: c.exhaust_min_pct,
        exhaust_max_pct: c.exhaust_max_pct,
        intake_ratio: c.intake_ratio,
        night_vent_enabled: c.night_vent_enabled,
        low_co2_dim_enabled: c.low_co2_dim_enabled,
        low_co2_threshold_ppm: c.low_co2_threshold_ppm,
        low_co2_dim_pct: c.low_co2_dim_pct,
        co2_max_run_min: c.co2_max_run_min,
        acclimation_enabled: c.acclimation_enabled,
        acclimation_start_pct: c.acclimation_start_pct,
        acclimation_end_pct: c.acclimation_end_pct,
        acclimation_days: c.acclimation_days,
        grow_day: room.grow_day,
    }
}

/// The engine's decision on real readings only. It fills a gap with a stand-in, so a missing one is
/// passed as "on target" and whatever it leads to is dropped by the caller. `ppfd` 0 keeps its light
/// rules out: a live room's lights are decided in `lights`.
fn decide(
    room: &Room,
    got: &Sensed,
    lights_on: bool,
    dt_minutes: f64,
    ppfd: f64,
) -> ClimateDecision {
    let c = &room.climate;
    let targets = ClimateTargets {
        lights_on,
        temp_c: c.target_temp_c,
        rh_pct: c.target_rh_pct,
        vpd_kpa: c.target_vpd_kpa,
        co2_ppm: c.target_co2_ppm,
        ppfd,
        air_velocity_ms: c.target_air_velocity_ms,
    };
    let snap = ClimateSnapshot {
        air_temp_c: got.temp,
        leaf_temp_c: room.env.leaf_temp_c,
        humidity_pct: got.rh,
        co2_ppm: got.co2.or(Some(c.target_co2_ppm)),
        ppfd_umol: room.env.ppfd_umol,
        air_velocity_ms: room.env.air_velocity_ms,
        lights_on,
        prev_integral: c.pid_integral,
        prev_error: c.pid_prev_error,
        dt_minutes,
    };
    evaluate_climate_control(&snap, &targets, &pid_config(room))
}

/// Read the room's climate, and with climate control on, run it. With it off nothing is written,
/// but for closing what was left open and letting go of what was held.
pub async fn tick_room_climate(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room: &mut Room,
    now: DateTime<Utc>,
    dt_minutes: f64,
) -> Result<()> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    if backend.is_demo() {
        demo_tick(ctx, room, now, dt_minutes);
        return Ok(());
    }
    let got = sense(ctx, room, now).await;
    derive(room, false);

    let t = clock.now();
    let mut rt = load(ctx, &room.id)?;
    let restarted = rt.boot_id != manifold::boot_id();
    rt.boot_id = manifold::boot_id().into();
    if rt.shadow != backend.is_shadow() {
        // What one mode sent says nothing about the devices in the other.
        rt.shadow = backend.is_shadow();
        rt.writes.clear();
        rt.turned.clear();
    }
    let dt = rt
        .last_tick
        .map_or(1.0, |at| (t - at).num_seconds().max(0) as f64 / 60.0)
        .min(30.0);
    rt.last_tick = Some(t);

    let mut c = Control {
        ctx,
        rt,
        room_id: room.id.clone(),
        now: t,
        notes: Vec::new(),
    };
    let result = if room.climate.enabled && room.active {
        c.run(room, &got, now, dt, restarted).await
    } else {
        c.let_go(room, &got).await
    };
    save(ctx, &room.id, &mut c.rt)?;
    room.env.co2_injecting = c.rt.co2.is_some();
    if room.climate.enabled {
        room.climate.last_decision_reasons = c.notes;
    }
    result
}

struct Control<'a> {
    ctx: Ctx<'a>,
    rt: Runtime,
    room_id: String,
    now: DateTime<Utc>,
    notes: Vec<String>,
}

impl Control<'_> {
    async fn run(
        &mut self,
        room: &mut Room,
        got: &Sensed,
        now: DateTime<Utc>,
        dt: f64,
        restarted: bool,
    ) -> Result<()> {
        follow_recipe(self.ctx, room, now, got.lights_on == Some(true));
        let day = got.lights_on == Some(true);
        let dec = decide(room, got, day, dt, 0.0);
        for (missing, what) in [
            (
                got.temp.is_none(),
                "Air temperature gives no fresh reading: no heating, and cooling stays as it is",
            ),
            (
                got.rh.is_none(),
                "Humidity gives no fresh reading: humidifier and dehumidifiers off",
            ),
            (
                got.co2.is_none() && room.hardware.co2_valve_entity.is_some(),
                "CO2 gives no fresh reading: its valve stays shut",
            ),
            (
                got.lights_on.is_none(),
                "The lights schedule can't be worked out: lights and CO2 are left alone",
            ),
        ] {
            if missing {
                self.notes.push(what.into());
            }
        }
        self.notes.extend(
            (dec.reasons.iter())
                .filter(|r| !r.starts_with("CO2 injecting"))
                .cloned(),
        );
        // CO2 first: nothing below may delay closing it.
        self.co2(room, got, &dec, restarted).await?;

        let hw = room.hardware.clone();
        if got.temp.is_some() {
            room.climate.pid_integral = dec.next_integral;
            room.climate.pid_prev_error = dec.next_error;
            room.env.ac_pid_output_pct = dec.ac_pid_output_pct;
        }
        self.ac(room, got, &dec).await?;
        let rh = got.rh.is_some();
        for (entity, on, flag) in [
            (
                &hw.dehumidifier_1_entity,
                dec.dehu_1_on,
                &mut room.env.dehu_1_on,
            ),
            (
                &hw.dehumidifier_2_entity,
                dec.dehu_2_on,
                &mut room.env.dehu_2_on,
            ),
        ] {
            let Some(e) = entity else {
                *flag = false;
                continue;
            };
            // With no reading it goes off at once; otherwise its compressor gets its rest.
            let min_s = if rh {
                i64::from(room.climate.min_ac_cycle_min.min(60)) * 60
            } else {
                0
            };
            let on = self.turn(e, on && rh, min_s);
            let cmd = Cmd::Humidity {
                on,
                target_pct: dec.dehu_target_rh,
            };
            *flag = self.drive(e, cmd).await? && on;
        }
        if let Some(e) = &hw.humidifier_entity {
            // It makes water: never while a fault or a leak is up.
            let may =
                rh && room.hardware_fault_latch.is_none() && !room.manifold_state.leak_detected;
            let on = self.turn(e, dec.humidifier_on && may, if may { 60 } else { 0 });
            let cmd = Cmd::Humidity {
                on,
                target_pct: room.climate.target_rh_pct,
            };
            room.env.humidifier_on = self.drive(e, cmd).await? && on;
        }
        if let Some(e) = &hw.ceiling_vent_entity {
            room.env.ceiling_vent_on =
                self.drive(e, Cmd::Switch(dec.ceiling_vent_on)).await? && dec.ceiling_vent_on;
        }
        for (entity, pct, shown) in [
            (
                &hw.exhaust_fan_entity,
                dec.exhaust_fan_pct,
                &mut room.env.exhaust_fan_pct,
            ),
            (
                &hw.intake_fan_entity,
                dec.intake_fan_pct,
                &mut room.env.intake_fan_pct,
            ),
            (
                &hw.circ_fan_entity,
                dec.circ_fan_pct,
                &mut room.env.circ_fan_pct,
            ),
        ] {
            if let Some(e) = entity
                && self.drive(e, Cmd::Fan(pct)).await?
            {
                *shown = pct;
            }
        }
        self.lights(room, got).await?;
        self.keep_on(room).await
    }

    /// Hold a compressor's state for its minimum cycle -> the state it may have now.
    fn turn(&mut self, entity: &str, want: bool, min_s: i64) -> bool {
        let is = match self.rt.writes.get(entity).map(|w| &w.cmd) {
            Some(Cmd::Humidity { on, .. }) => *on,
            _ => false,
        };
        if want == is {
            return is;
        }
        if min_s > 0
            && self
                .rt
                .turned
                .get(entity)
                .is_some_and(|at| !passed(self.now, *at, min_s))
        {
            return is;
        }
        self.rt.turned.insert(entity.into(), self.now);
        want
    }

    async fn ac(&mut self, room: &mut Room, got: &Sensed, dec: &ClimateDecision) -> Result<()> {
        let Some(e) = room.hardware.ac_climate_entity.clone() else {
            return Ok(());
        };
        let last = match self.rt.writes.get(&e).map(|w| w.cmd.clone()) {
            Some(Cmd::Ac { mode, setpoint_c }) => Some((mode, setpoint_c)),
            _ => None,
        };
        let target = room.climate.target_temp_c;
        let (mode, sp) = match (&got.temp, &last) {
            // Blind: never heat. Cooling keeps to its own thermostat, since the lights may be on.
            (None, Some((mode, _))) if mode == "heat" => ("fan_only".to_string(), target),
            (None, _) => return Ok(()),
            (Some(_), Some((mode, sp))) if *mode != dec.ac_mode => {
                let min_s = i64::from(room.climate.min_ac_cycle_min.min(60)) * 60;
                if self
                    .rt
                    .turned
                    .get(&e)
                    .is_some_and(|at| !passed(self.now, *at, min_s))
                {
                    self.notes.push(format!(
                        "AC stays on {mode} for its {} min minimum cycle",
                        room.climate.min_ac_cycle_min.min(60)
                    ));
                    (mode.clone(), *sp)
                } else {
                    (dec.ac_mode.clone(), dec.ac_setpoint_c)
                }
            }
            _ => (dec.ac_mode.clone(), dec.ac_setpoint_c),
        };
        if !sp.is_finite() {
            return Ok(());
        }
        // An AC on a plain switch only cools: anything else is off, not on.
        let mode = if e.starts_with("climate.") || mode == "cool" {
            mode
        } else {
            "off".into()
        };
        let sp = sp.clamp(10.0, 35.0);
        if last.as_ref().is_none_or(|(m, _)| *m != mode) {
            self.rt.turned.insert(e.clone(), self.now);
        }
        let cmd = Cmd::Ac {
            mode: mode.clone(),
            setpoint_c: sp,
        };
        if self.drive(&e, cmd).await? {
            room.env.ac_mode = mode;
            room.env.ac_setpoint_c = Some(sp);
        }
        Ok(())
    }

    /// Send a command if the device does not have it already -> whether it took it.
    async fn drive(&mut self, entity: &str, cmd: Cmd) -> Result<bool> {
        if let Some(w) = self.rt.writes.get(entity)
            && w.cmd.same(&cmd)
            && !passed(self.now, w.at, if w.ok { REASSERT_S } else { RETRY_S })
        {
            return Ok(w.ok);
        }
        let b = self.ctx.backend;
        let sent = match &cmd {
            Cmd::Switch(on) => match b.set_switch_with_readback(entity, *on).await {
                Ok(true) => Ok(()),
                Ok(false) => Err(anyhow::anyhow!("it did not read back")),
                Err(e) => Err(e),
            },
            Cmd::Ac { mode, setpoint_c } => b.set_climate(entity, mode, Some(*setpoint_c)).await,
            Cmd::Humidity { on, target_pct } => {
                b.set_humidifier(entity, *on, Some(*target_pct)).await
            }
            Cmd::Fan(pct) => b.set_fan_percentage(entity, *pct).await,
            Cmd::Light(pct) => b.set_light_brightness_pct(entity, *pct > 0, *pct).await,
        };
        if b.is_shadow() != self.rt.shadow {
            // The room changed hands meanwhile, so nobody knows whether this one was sent.
            return Ok(false);
        }
        let ok = sent.is_ok();
        if let Err(e) = sent {
            tracing::warn!(room = %self.room_id, entity, error = %e, "climate command failed");
            self.notes
                .push(format!("{entity} did not take its command"));
        }
        self.rt.writes.insert(
            entity.into(),
            Write {
                cmd,
                at: self.now,
                ok,
            },
        );
        // Kept now: a crash later in this pass must not forget what was sent.
        save(self.ctx, &self.room_id, &mut self.rt)?;
        Ok(ok)
    }

    async fn co2(
        &mut self,
        room: &mut Room,
        got: &Sensed,
        dec: &ClimateDecision,
        restarted: bool,
    ) -> Result<()> {
        let c = &room.climate;
        room.env.co2_tank_empty_warn = got.lights_on == Some(true)
            && c.target_co2_ppm >= 800.0
            && got.co2.is_some_and(|v| v < c.target_co2_ppm - 300.0);
        let Some(valve) = room.hardware.co2_valve_entity.clone() else {
            return self.close_co2("its valve is no longer set up").await;
        };
        if !is_switch(&valve) {
            self.notes.push(format!(
                "{valve} is not a switch or valve, so CO2 is not injected"
            ));
            return Ok(());
        }
        let stopped = is_stopped(self.ctx.store, &room.id)?;
        if stopped {
            self.notes
                .push("CO2 stays shut after STOP ALL until watering is switched on again".into());
        }
        let may = got.lights_on == Some(true)
            && got.co2.is_some()
            && !stopped
            && room.hardware_fault_latch.is_none()
            && !room.manifold_state.leak_detected;
        let want = may && dec.co2_valve_on;
        if let Some(open) = self.rt.co2.clone() {
            if open.entity != valve
                || (!want && !(open.by_hand && may))
                || co2_must_close(&open, room, self.now).is_some()
            {
                return self.close_co2("it is no longer called for").await;
            }
            self.notes.push("CO2 injecting".into());
            return Ok(());
        }
        if self.ctx.backend.is_shadow() {
            if want {
                self.notes
                    .push("CO2 would be injected (the room is in shadow)".into());
            }
            return Ok(());
        }
        // Nothing here opened it, so nothing here would close it.
        if restarted || !want {
            let open = self.ctx.is_on(&valve).await == Some(true);
            // A person may have opened it since this step began: written down before it opens.
            save(self.ctx, &self.room_id, &mut self.rt)?;
            if self.rt.co2.is_some() {
                return Ok(());
            }
            if open {
                self.rt.co2 = Some(co2_open(&valve, self.now, false));
                return self
                    .close_co2("it was open with nothing asking for it")
                    .await;
            }
            if !want {
                return Ok(());
            }
        }
        if self
            .rt
            .co2_rest_until
            .is_some_and(|until| self.now < until && (until - self.now).num_seconds() <= CO2_REST_S)
        {
            self.notes.push("CO2 rests after a full run".into());
            return Ok(());
        }
        self.open_co2(room, &valve, false).await?;
        if self.rt.co2.is_some() {
            self.notes.push("CO2 injecting".into());
        }
        Ok(())
    }

    /// Open the CO2 valve: written down first, and shut again unless it reads open.
    async fn open_co2(&mut self, room: &Room, valve: &str, by_hand: bool) -> Result<bool> {
        let turn = co2_turn(self.ctx, &self.room_id).await;
        // Closed since this step looked, by a person or a limit: that is the later word.
        let rest = load(self.ctx, &self.room_id)?.co2_rest_until;
        if !by_hand && rest != self.rt.co2_rest_until {
            return Ok(false);
        }
        self.rt.co2 = Some(co2_open(valve, self.now, by_hand));
        save(self.ctx, &self.room_id, &mut self.rt)?;
        watchdog::arm_gas(self.ctx.io(), room, valve).await;
        if matches!(
            self.ctx.backend.set_switch_with_readback(valve, true).await,
            Ok(true)
        ) {
            return Ok(true);
        }
        drop(turn);
        self.close_co2("it did not read open").await?;
        Ok(false)
    }

    async fn close_co2(&mut self, why: &str) -> Result<()> {
        close_co2(self.ctx, &self.room_id, &mut self.rt, why).await
    }

    /// Whether the canopy has been hot for long enough to dim or cut the lights.
    fn heat(&mut self, c: &ClimateControlConfig, temp: Option<f64>) {
        let now = self.now;
        let hot = temp.is_some_and(|t| t >= c.high_temp_dim_c);
        let too_hot = temp.is_some_and(|t| t >= c.high_temp_cutoff_c);
        if held(&mut self.rt.hot_since, now, hot, HOT_S) {
            self.rt.hot = true;
        }
        if held(&mut self.rt.cutoff_since, now, too_hot, HOT_S) {
            self.rt.cut = true;
        }
        match temp {
            Some(t) => {
                self.rt.cut &= t > c.high_temp_cutoff_c - 2.0;
                self.rt.hot = self.rt.cut || (self.rt.hot && t > c.high_temp_dim_c - 1.5);
            }
            // The heat can't be seen any more: dimmed, not dark, until it can.
            None if self.rt.cut => (self.rt.cut, self.rt.hot) = (false, true),
            None => {}
        }
    }

    /// Between two climate steps: lights that this controller put on are dimmed or cut when the canopy
    /// gets too hot. It only takes light away; the next step gives it back.
    async fn cool(&mut self, room: &Room) -> Result<()> {
        let Some(e) = room.hardware.light_dimmer_entity.clone() else {
            return Ok(());
        };
        let read = fresh(self.ctx, &room.hardware.air_temp_entity, TEMP, AIR_C);
        let temp = tokio::time::timeout(LIMIT_READ, read).await.ok().flatten();
        self.heat(&room.climate, temp);
        save(self.ctx, &self.room_id, &mut self.rt)?;
        let most = match (self.rt.cut, self.rt.hot) {
            (true, _) => 0,
            (_, true) => 60,
            _ => return Ok(()),
        };
        let has = match self.rt.writes.get(&e).map(|w| &w.cmd) {
            Some(Cmd::Light(pct)) => *pct,
            _ => return Ok(()),
        };
        if has > most && self.drive(&e, Cmd::Light(most)).await? {
            (self.ctx.store).update_room(&room.id, |r| r.env.light_dimmer_pct = most)?;
        }
        Ok(())
    }

    /// The lights by the schedule and the target, dimmed or cut only by readings that hold.
    async fn lights(&mut self, room: &mut Room, got: &Sensed) -> Result<()> {
        let c = room.climate.clone();
        let now = self.now;
        self.heat(&c, got.temp);
        // Dimming follows a CO2 shortage only while enrichment is what the room is set up for.
        let enriching =
            c.low_co2_dim_enabled && c.target_co2_ppm >= 800.0 && got.lights_on == Some(true);
        let low = enriching && got.co2.is_some_and(|v| v < c.low_co2_threshold_ppm);
        let recovered = got.co2.is_none_or(|v| v >= c.low_co2_threshold_ppm + 50.0);
        if held(&mut self.rt.low_co2_since, now, low, LOW_CO2_S) {
            self.rt.low_co2 = true;
        }
        if !enriching
            || held(
                &mut self.rt.low_co2_ok_since,
                now,
                self.rt.low_co2 && recovered,
                LOW_CO2_S,
            )
        {
            self.rt.low_co2 = false;
        }
        let dry = self.is_dry(room, got).await?;

        room.env.low_co2_dimmed = false;
        let Some(e) = room.hardware.light_dimmer_entity.clone() else {
            return Ok(());
        };
        let Some(lit) = got.lights_on else {
            return Ok(());
        };
        let mut pct = 0;
        if lit {
            let Some(base) = base_light_pct(room) else {
                self.notes.push(
                    "The light target or the fixture's PPFD is not set: the lights are left alone"
                        .into(),
                );
                return Ok(());
            };
            pct = base;
            if self.rt.low_co2 && pct > c.low_co2_dim_pct.clamp(25, 95) {
                pct = c.low_co2_dim_pct.clamp(25, 95);
                room.env.low_co2_dimmed = true;
                self.notes.push(format!("Low CO2: lights dimmed to {pct}%"));
            }
            if dry {
                pct = pct.min(dry_level(room) as u8);
                self.notes
                    .push(format!("Dry substrate: lights dimmed to {pct}%"));
            }
            if self.rt.cut {
                pct = 0;
                self.notes
                    .push("Canopy over its cutoff temperature: lights off".into());
            } else if self.rt.hot {
                pct = pct.min(60);
                self.notes
                    .push(format!("Canopy hot: lights dimmed to {pct}%"));
            }
        }
        if self.drive(&e, Cmd::Light(pct)).await? {
            room.env.light_dimmer_pct = pct;
        }
        Ok(())
    }

    /// Whether the room's opt-in dry dimming asks for less light, with climate control on.
    async fn is_dry(&mut self, room: &Room, got: &Sensed) -> Result<bool> {
        let s = DrySettings::of(room);
        let allowed =
            room.climate.dry_dim_enabled && room.watering_enabled && got.lights_on == Some(true);
        if let Some(d) = self.rt.dry_dim.clone() {
            let zones = counted_vwc(self.ctx, &room.id)?;
            let wet = !zones.is_empty() && zones.iter().all(|v| *v >= s.floor + 3.0);
            let recovered = held(&mut self.rt.wet_since, self.now, wet, 600);
            if allowed && !recovered && !passed(self.now, d.since, s.max_s) {
                return Ok(true);
            }
            self.end_dry_dim(room, &d, allowed && !recovered).await?;
            return Ok(false);
        }
        if !self.turned_dry(room, allowed, &s)? {
            return Ok(false);
        }
        let entity = room
            .hardware
            .light_dimmer_entity
            .clone()
            .unwrap_or_default();
        self.begin_dry_dim(room, entity, 100.0, s.level).await?;
        Ok(true)
    }

    fn turned_dry(&mut self, room: &Room, allowed: bool, s: &DrySettings) -> Result<bool> {
        let dry = allowed
            && counted_vwc(self.ctx, &room.id)?
                .iter()
                .any(|v| *v < s.floor);
        Ok(held(&mut self.rt.dry_since, self.now, dry, s.after_s))
    }

    async fn begin_dry_dim(
        &mut self,
        room: &Room,
        entity: String,
        was: f64,
        set: f64,
    ) -> Result<()> {
        self.rt.dry_dim = Some(DryDim {
            entity,
            was,
            set,
            since: self.now,
        });
        (self.rt.dry_since, self.rt.wet_since) = (None, None);
        save(self.ctx, &self.room_id, &mut self.rt)?;
        self.ctx
            .store
            .clear_alert(self.now, "CS-811", Some(&room.id), None)?;
        manifold::alert(
            self.ctx,
            room,
            "CS-810",
            AlertSeverity::Warning,
            "Lights dimmed on dry substrate",
            format!("A table reads under its dry limit, so the lights are dimmed to {set:.0}%. Check the irrigation."),
        )
        .await;
        Ok(())
    }

    async fn end_dry_dim(&mut self, room: &Room, d: &DryDim, too_long: bool) -> Result<()> {
        self.rt.dry_dim = None;
        // The dry clock starts again from here, so a table still dry does not dim at once.
        (self.rt.dry_since, self.rt.wet_since) = (None, None);
        save(self.ctx, &self.room_id, &mut self.rt)?;
        self.ctx
            .store
            .clear_alert(self.now, "CS-810", Some(&room.id), None)?;
        if too_long {
            manifold::alert(
                self.ctx,
                room,
                "CS-811",
                AlertSeverity::Critical,
                "The lights were dimmed too long",
                format!(
                    "The lights have been dimmed on dry substrate since {}, the longest that is allowed, so they \
                     are bright again. A table is still dry: check its water now.",
                    d.since.format("%Y-%m-%d %H:%M UTC")
                ),
            )
            .await;
        }
        Ok(())
    }

    /// Switches a person listed to stay on. Never a pump, a valve or anything that doses.
    async fn keep_on(&mut self, room: &Room) -> Result<()> {
        if room.hardware.keep_on_entities.is_empty() {
            return Ok(());
        }
        let mut never = manifold::water_entities(self.ctx, room)?;
        never.extend(room.hardware.co2_valve_entity.clone());
        never.extend(room.hardware.humidifier_entity.clone());
        never.extend(room.hardware.heater_entity.clone());
        for e in &room.hardware.keep_on_entities {
            if never.contains(e) || e.starts_with("valve.") {
                self.notes
                    .push(format!("{e} is not kept on: it moves water, heat or gas"));
                continue;
            }
            let tried = self
                .rt
                .writes
                .get(e)
                .is_some_and(|w| !passed(self.now, w.at, RETRY_S));
            if !tried && self.ctx.is_on(e).await == Some(false) {
                self.rt.writes.remove(e);
                self.drive(e, Cmd::Switch(true)).await?;
            }
        }
        Ok(())
    }

    /// Climate control is off, or the room is: what it left running is let go of once, and then
    /// nothing is written again.
    async fn let_go(&mut self, room: &mut Room, got: &Sensed) -> Result<()> {
        if let Some(open) = self.rt.co2.clone()
            && let Some(why) = co2_must_close(&open, room, self.now)
        {
            self.close_co2(why).await?;
        }
        let hw = room.hardware.clone();
        for (e, w) in self.rt.writes.clone() {
            let off = match &w.cmd {
                Cmd::Humidity {
                    on: true,
                    target_pct,
                } => Cmd::Humidity {
                    on: false,
                    target_pct: *target_pct,
                },
                Cmd::Ac { mode, setpoint_c } if mode == "heat" => Cmd::Ac {
                    mode: "fan_only".into(),
                    setpoint_c: *setpoint_c,
                },
                // Dimmed or cut by a rule that no longer runs, while the schedule has the lights on.
                Cmd::Light(p)
                    if hw.light_dimmer_entity.as_ref() == Some(&e)
                        && got.lights_on == Some(true) =>
                {
                    match base_light_pct(room) {
                        Some(base)
                            if base > *p
                                && (self.rt.hot
                                    || self.rt.low_co2
                                    || self.rt.dry_dim.is_some()) =>
                        {
                            Cmd::Light(base)
                        }
                        _ => {
                            self.rt.writes.remove(&e);
                            continue;
                        }
                    }
                }
                // Off already, but that off never took.
                Cmd::Humidity { on: false, .. } | Cmd::Ac { .. } if !w.ok => w.cmd.clone(),
                _ => {
                    self.rt.writes.remove(&e);
                    continue;
                }
            };
            if self.drive(&e, off).await? {
                self.rt.writes.remove(&e);
            }
        }
        if self.rt.writes.is_empty() {
            (self.rt.hot, self.rt.cut, self.rt.low_co2) = (false, false, false);
            self.rt.turned.clear();
            (
                room.env.dehu_1_on,
                room.env.dehu_2_on,
                room.env.humidifier_on,
            ) = (false, false, false);
        }
        self.dry_dim_alone(room, got).await
    }

    /// Dry dimming with climate control off: it dims a light it can read, and puts back what it read.
    async fn dry_dim_alone(&mut self, room: &Room, got: &Sensed) -> Result<()> {
        let s = DrySettings::of(room);
        let allowed = room.climate.dry_dim_enabled
            && room.active
            && room.watering_enabled
            && !room.climate.enabled
            && got.lights_on == Some(true)
            && !lights_off_soon(room, self.now);
        if let Some(d) = self.rt.dry_dim.clone() {
            let Some(reads) = read_pct(self.ctx, &d.entity).await else {
                // Not a light that can be read back (it was dimmed by climate control), or offline.
                if !d.entity.starts_with("number.") && !d.entity.starts_with("input_number.") {
                    return self.end_dry_dim(room, &d, false).await;
                }
                return Ok(());
            };
            if (reads - d.set).abs() > 1.5 {
                // Someone else changed it: theirs now.
                return self.end_dry_dim(room, &d, false).await;
            }
            let zones = counted_vwc(self.ctx, &room.id)?;
            let wet = !zones.is_empty() && zones.iter().all(|v| *v >= s.floor + 3.0);
            let recovered = held(&mut self.rt.wet_since, self.now, wet, 600);
            let over = passed(self.now, d.since, s.max_s);
            if allowed && !recovered && !over {
                return Ok(());
            }
            self.ctx.backend.set_number(&d.entity, d.was).await?;
            return self
                .end_dry_dim(room, &d, over && allowed && !recovered)
                .await;
        }
        if !self.turned_dry(room, allowed, &s)? {
            return Ok(());
        }
        let Some(e) = room.hardware.light_dimmer_entity.clone() else {
            return Ok(());
        };
        let Some(was) = read_pct(self.ctx, &e).await else {
            return Ok(());
        };
        if was <= s.level {
            return Ok(());
        }
        self.begin_dry_dim(room, e.clone(), was, s.level).await?;
        self.ctx.backend.set_number(&e, s.level).await
    }
}

fn is_switch(entity: &str) -> bool {
    ["switch.", "valve.", "input_boolean."]
        .iter()
        .any(|d| entity.starts_with(d))
}

/// A dimmer that shows its own level in percent.
async fn read_pct(ctx: Ctx<'_>, entity: &str) -> Option<f64> {
    if !entity.starts_with("number.") && !entity.starts_with("input_number.") {
        return None;
    }
    let st = ctx.backend.read_entity(entity).await.ok()??;
    let pct = st.unit_of_measurement.as_deref().map(str::trim) == Some("%");
    st.as_f64().filter(|v| pct && (0.0..=100.0).contains(v))
}

fn lights_off_soon(room: &Room, now: DateTime<Utc>) -> bool {
    scheduled_lights(room, now + Duration::minutes(5)) != Some(true)
}

struct DrySettings {
    floor: f64,
    level: f64,
    after_s: i64,
    max_s: i64,
}

impl DrySettings {
    fn of(room: &Room) -> Self {
        let c = &room.climate;
        let within = |v: f64, default: f64, low: f64, high: f64| {
            if v.is_finite() {
                v.clamp(low, high)
            } else {
                default
            }
        };
        Self {
            floor: within(c.dry_dim_floor_vwc, 15.0, 1.0, 60.0),
            level: dry_level(room),
            after_s: (within(c.dry_dim_after_min, 10.0, 1.0, 120.0) * 60.0) as i64,
            max_s: (within(c.dry_dim_max_h, 4.0, 0.5, 12.0) * 3600.0) as i64,
        }
    }
}

fn dry_level(room: &Room) -> f64 {
    let v = room.climate.dry_dim_level_pct;
    if v.is_finite() {
        v.clamp(30.0, 90.0).round()
    } else {
        50.0
    }
}

/// The live tables' moisture. A dead probe reads near nothing and looks like a dry pot, so it is out.
fn counted_vwc(ctx: Ctx, room_id: &str) -> Result<Vec<f64>> {
    Ok(ctx
        .store
        .list_zones(room_id)?
        .iter()
        .filter(|z| z.enabled)
        .filter_map(|z| z.live.vwc)
        .filter(|v| v.is_finite() && *v >= 1.0)
        .collect())
}

/// The light level the target asks for, before anything dims it. None when it can't be worked out.
fn base_light_pct(room: &Room) -> Option<u8> {
    let c = &room.climate;
    if !(c.target_ppfd.is_finite() && c.max_fixture_ppfd.is_finite() && c.max_fixture_ppfd > 0.0) {
        return None;
    }
    if c.target_ppfd <= 10.0 {
        return Some(0);
    }
    let pct = (c.target_ppfd / c.max_fixture_ppfd * 100.0)
        .clamp(10.0, 100.0)
        .round() as u8;
    Some(if c.acclimation_enabled {
        pct.min(compute_light_acclimation_pct(
            room.grow_day,
            c.acclimation_start_pct,
            c.acclimation_end_pct,
            c.acclimation_days,
        ))
    } else {
        pct
    })
}

fn co2_open(valve: &str, now: DateTime<Utc>, by_hand: bool) -> Co2Open {
    Co2Open {
        entity: valve.into(),
        opened_at: now,
        boot_id: manifold::boot_id().into(),
        by_hand,
        closing_since: None,
        tried_at: None,
        alerted_at: None,
    }
}

/// The longest one CO2 run may be, in seconds.
fn co2_max_run_s(room: &Room) -> i64 {
    let min = room.climate.co2_max_run_min;
    let min = if min.is_finite() {
        min.clamp(0.25, 30.0)
    } else {
        5.0
    };
    (min * 60.0) as i64
}

fn co2_must_close(open: &Co2Open, room: &Room, now: DateTime<Utc>) -> Option<&'static str> {
    if open.closing_since.is_some() {
        Some("it still does not read closed")
    } else if open.boot_id != manifold::boot_id() {
        Some("the controller restarted while it was open")
    } else if passed(now, open.opened_at, co2_max_run_s(room)) {
        Some("it ran for its longest time")
    } else if !room.active {
        Some("the room is off")
    } else if !room.climate.enabled && !open.by_hand {
        Some("climate control was switched off")
    } else if room.hardware_fault_latch.is_some() || room.manifold_state.leak_detected {
        Some("a hardware fault is latched")
    } else {
        None
    }
}

/// The CO2 valve of a room is opened or shut by one at a time, from the record to the read-back: an ON
/// still under way must not come after an OFF that has already taken its record away.
async fn co2_turn(ctx: Ctx<'_>, room_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
    crate::gate::alone(ctx.store, format!("co2:{room_id}")).await
}

/// Shut the CO2 valve and prove it. The record stays until it reads shut, and a person is told.
async fn close_co2(ctx: Ctx<'_>, room_id: &str, rt: &mut Runtime, why: &str) -> Result<()> {
    if rt.co2.is_none() {
        return Ok(());
    }
    let _turn = co2_turn(ctx, room_id).await;
    let now = ctx.clock.now();
    let Some(open) = rt.co2.as_mut() else {
        return Ok(());
    };
    if open
        .tried_at
        .is_some_and(|at| !passed(now, at, CO2_RETRY_S))
    {
        return Ok(());
    }
    open.tried_at = Some(now);
    open.closing_since.get_or_insert(now);
    let entity = open.entity.clone();
    save(ctx, room_id, rt)?;
    let sent = ctx.backend.set_switch_with_readback(&entity, false).await;
    // What shadow says it did proves nothing.
    let shut = if ctx.backend.is_shadow() || !matches!(sent, Ok(true)) {
        ctx.is_on(&entity).await == Some(false)
    } else {
        true
    };
    if shut {
        rt.co2 = None;
        rt.co2_rest_until = Some(now + Duration::seconds(CO2_REST_S));
        save(ctx, room_id, rt)?;
        ctx.store.clear_alert(now, CO2_CODE, Some(room_id), None)?;
        return watchdog::settle(ctx.io(), room_id).await;
    }
    let Some(open) = rt.co2.as_mut() else {
        return Ok(());
    };
    if open
        .alerted_at
        .is_none_or(|at| passed(now, at, CO2_REALERT_S))
    {
        open.alerted_at = Some(now);
        save(ctx, room_id, rt)?;
        if let Some(room) = ctx.store.get_room(room_id)? {
            manifold::alert_again(
                ctx,
                &room,
                CO2_CODE,
                AlertSeverity::Critical,
                "The CO2 valve does not read closed",
                format!(
                    "{entity} was told to close because {why}, but it does not read closed. It is sent again \
                     until it does. CO2 can suffocate: air the room before you go in, and shut the bottle by hand."
                ),
            )
            .await;
        }
    }
    Ok(())
}

/// Let go of what climate control left running in a room that went out of its hands: the CO2 valve
/// shut and proven, no heat, no humidifier. `backend` must be the gate that lets this through. What
/// does not take is sent again on the next pass.
pub(crate) async fn release(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
) -> Result<()> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    let Some(mut room) = store.get_room(room_id)? else {
        return Ok(());
    };
    let mut rt = load(ctx, room_id)?;
    let now = clock.now();
    if room.control_mode == ControlMode::Live {
        if !rt.left.is_empty() {
            rt.left.clear();
            save(ctx, room_id, &mut rt)?;
            store.clear_alert(now, LET_GO_CODE, Some(room_id), None)?;
        }
        return Ok(());
    }
    if backend.is_shadow() || (rt.shadow && rt.left.is_empty()) {
        return Ok(());
    }
    // What shadow only would have sent is kept apart from what was sent.
    let imagined = match rt.shadow {
        true => std::mem::take(&mut rt.writes),
        false => BTreeMap::new(),
    };
    rt.writes.append(&mut rt.left);
    rt.shadow = false;
    let mut c = Control {
        ctx,
        rt,
        room_id: room_id.into(),
        now,
        notes: Vec::new(),
    };
    c.close_co2("the room is no longer this controller's")
        .await?;
    // To this controller the room is off, whatever it is to the other one.
    room.active = false;
    let got = Sensed {
        lights_on: scheduled_lights(&room, now),
        ..Sensed::default()
    };
    let result = c.let_go(&mut room, &got).await;
    c.rt.left = std::mem::replace(&mut c.rt.writes, imagined);
    c.rt.shadow = true;
    save(ctx, room_id, &mut c.rt)?;
    let (gas, env) = (c.rt.co2.is_some(), room.env.clone());
    store.update_room(room_id, |r| {
        r.env.co2_injecting = gas;
        r.env.dehu_1_on = env.dehu_1_on;
        r.env.dehu_2_on = env.dehu_2_on;
        r.env.humidifier_on = env.humidifier_on;
    })?;
    if c.rt.left.is_empty() {
        store.clear_alert(now, LET_GO_CODE, Some(room_id), None)?;
    } else {
        let left: Vec<&str> = c.rt.left.keys().map(String::as_str).collect();
        manifold::alert(
            ctx,
            &room,
            LET_GO_CODE,
            AlertSeverity::Critical,
            "Climate equipment was not let go of",
            format!(
                "This room is no longer run by this controller, but {} did not take the command that ends what \
                 this controller asked of it. It is sent again every two minutes. Check it by hand.",
                left.join(", ")
            ),
        )
        .await;
    }
    result
}

/// The limits of the room's climate that wait for nothing. The CO2 valve is closed once its time is up,
/// its room is off, the lights are off, the air holds too much or can't be read, or the controller has
/// restarted; the lights are dimmed or cut in a canopy that is too hot. Cheap when there is nothing to
/// watch: call it at startup, on every pass and while anything long runs.
pub async fn enforce_climate_limits(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room_id: &str,
) -> Result<()> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    let mut rt = load(ctx, room_id)?;
    let room = store.get_room(room_id)?;
    let now = clock.now();
    let live = !backend.is_demo() && !backend.is_shadow();
    let watched = (room.as_ref())
        .filter(|r| live && r.climate.enabled && r.active)
        .filter(|r| r.hardware.light_dimmer_entity.is_some());
    if rt.co2.is_none() && watched.is_none() {
        return Ok(());
    }
    // The climate step reads the same sensors, so what it just saw is not read again.
    let read_at = rt.limits_at.max(rt.last_tick);
    let due = read_at.is_none_or(|at| passed(now, at, LIMITS_S));
    if due {
        rt.limits_at = Some(now);
        save(ctx, room_id, &mut rt)?;
    }
    if let Some(open) = &rt.co2 {
        let mut why = match &room {
            Some(room) => co2_must_close(open, room, now),
            None => Some("its room was deleted"),
        };
        if let Some(room) = room.as_ref().filter(|_| why.is_none() && live) {
            why = if scheduled_lights(room, now) != Some(true) {
                Some("the lights are off")
            } else if due {
                let read = co2_ppm(ctx, &room.hardware);
                match tokio::time::timeout(LIMIT_READ, read).await.ok().flatten() {
                    None => Some("the air's CO2 can't be read"),
                    Some(ppm) if ppm < room.climate.max_co2_safety_ppm => None,
                    Some(_) => Some("the air holds more CO2 than its safety limit"),
                }
            } else {
                None
            };
        }
        if let Some(why) = why {
            close_co2(ctx, room_id, &mut rt, why).await?;
            if rt.co2.is_none() && room.is_some() {
                store.update_room(room_id, |r| r.env.co2_injecting = false)?;
            }
        }
    }
    if let Some(room) = watched.filter(|_| due) {
        let mut c = Control {
            ctx,
            rt,
            room_id: room_id.into(),
            now,
            notes: Vec::new(),
        };
        c.cool(room).await?;
    }
    Ok(())
}

/// The climate step of a live room between two shots of one pass, which together can take most of an hour.
pub(crate) async fn between_shots(io: Io<'_>, room_id: &str) -> Result<()> {
    let Some(mut room) = io.store.get_room(room_id)? else {
        return Ok(());
    };
    let now = io.clock.now();
    tick_room_climate(io.store, io.backend, io.clock, &mut room, now, 0.0).await?;
    io.store.upsert_room(&room)
}

/// The demo's climate: its own readings, no hardware, and a room that drifts to its targets.
fn demo_tick(ctx: Ctx, room: &mut Room, now: DateTime<Utc>, dt_minutes: f64) {
    let lit = room.env.lights_on;
    follow_recipe(ctx, room, now, lit);
    derive(room, true);
    let got = Sensed {
        temp: room.env.air_temp_c,
        rh: room.env.humidity_pct,
        co2: room.env.co2_ppm,
        lights_on: Some(lit),
    };
    let ppfd = if lit { room.climate.target_ppfd } else { 0.0 };
    let dec = decide(room, &got, lit, dt_minutes.max(0.5), ppfd);
    room.climate.pid_integral = dec.next_integral;
    room.climate.pid_prev_error = dec.next_error;
    room.climate.last_decision_reasons = dec.reasons.clone();
    if !(room.climate.enabled && room.active && room.hardware_fault_latch.is_none()) {
        return;
    }
    let hours = photo_hours(room);
    let c = &room.climate;
    let env = &mut room.env;
    env.ac_mode = dec.ac_mode;
    env.ac_setpoint_c = Some(dec.ac_setpoint_c);
    env.ac_pid_output_pct = dec.ac_pid_output_pct;
    env.dehu_1_on = dec.dehu_1_on;
    env.dehu_2_on = dec.dehu_2_on;
    env.humidifier_on = dec.humidifier_on;
    env.co2_injecting = dec.co2_valve_on && got.co2.is_some();
    env.ceiling_vent_on = dec.ceiling_vent_on;
    env.low_co2_dimmed = dec.low_co2_dimmed;
    env.co2_tank_empty_warn =
        lit && c.target_co2_ppm >= 800.0 && got.co2.is_some_and(|v| v < c.target_co2_ppm - 300.0);
    env.exhaust_fan_pct = dec.exhaust_fan_pct;
    env.intake_fan_pct = dec.intake_fan_pct;
    env.circ_fan_pct = dec.circ_fan_pct;
    env.light_dimmer_pct = dec.light_dimmer_pct;
    if dt_minutes <= 0.0 {
        return;
    }
    let step = (dt_minutes / 30.0).clamp(0.05, 1.0);
    let round = |v: f64| (v * 10.0).round() / 10.0;
    env.air_temp_c = env
        .air_temp_c
        .map(|t| round(t + (c.target_temp_c - t) * 0.35 * step));
    env.leaf_temp_c = env.air_temp_c.map(|t| round(t + c.leaf_temp_offset_c));
    env.humidity_pct = env
        .humidity_pct
        .map(|rh| round(rh + (c.target_rh_pct - rh) * 0.35 * step));
    let goal = if lit { c.target_co2_ppm } else { 440.0 };
    env.co2_ppm = env.co2_ppm.map(|v| (v + (goal - v) * 0.4 * step).round());
    let ppfd = if dec.lights_on {
        (f64::from(dec.light_dimmer_pct) / 100.0 * c.max_fixture_ppfd).round()
    } else {
        0.0
    };
    env.ppfd_umol = Some(ppfd);
    env.dli_mol = Some(compute_dli_from_ppfd(ppfd, hours));
    derive(room, true);
}

#[derive(Debug, Clone, Deserialize)]
pub struct ManualClimateCommand {
    pub ac_mode: Option<String>,
    pub ac_setpoint_c: Option<f64>,
    pub dehu_1_on: Option<bool>,
    pub dehu_2_on: Option<bool>,
    pub humidifier_on: Option<bool>,
    pub co2_injecting: Option<bool>,
    pub exhaust_fan_pct: Option<u8>,
    pub intake_fan_pct: Option<u8>,
    pub circ_fan_pct: Option<u8>,
    pub lights_on: Option<bool>,
    pub light_dimmer_pct: Option<u8>,
}

/// Send a person's climate commands. The room shows one only once its device took it, and CO2 opened
/// by hand still closes by itself.
pub async fn apply_manual_climate_command(
    store: &Store,
    backend: &dyn HardwareBackend,
    clock: &dyn Clock,
    room: &mut Room,
    cmd: &ManualClimateCommand,
) -> Result<()> {
    let ctx = Ctx {
        store,
        backend,
        clock,
    };
    // Off before anything else, whatever the rest of the command does.
    if cmd.co2_injecting == Some(false) {
        manual_co2_off(ctx, room).await?;
    }
    let hw = room.hardware.clone();
    let env = &mut room.env;
    if cmd.ac_mode.is_some() || cmd.ac_setpoint_c.is_some() {
        let mode = match &cmd.ac_mode {
            Some(m) => m.clone(),
            None if env.ac_mode.is_empty() => {
                bail!("refused: say which AC mode, since the room's is not known")
            }
            None => env.ac_mode.clone(),
        };
        if ![
            "off",
            "cool",
            "heat",
            "heat_cool",
            "auto",
            "dry",
            "fan_only",
        ]
        .contains(&mode.as_str())
        {
            bail!("refused: unknown AC mode {mode:?}");
        }
        let sp = cmd.ac_setpoint_c.or(env.ac_setpoint_c);
        if sp.is_some_and(|t| !(10.0..=35.0).contains(&t)) {
            bail!("refused: the AC setpoint must be 10 to 35 °C");
        }
        if let Some(e) = &hw.ac_climate_entity {
            backend.set_climate(e, &mode, sp).await?;
        }
        (env.ac_mode, env.ac_setpoint_c) = (mode, sp);
    }
    let rh = room.climate.target_rh_pct;
    for (want, entity, shown) in [
        (cmd.dehu_1_on, &hw.dehumidifier_1_entity, &mut env.dehu_1_on),
        (cmd.dehu_2_on, &hw.dehumidifier_2_entity, &mut env.dehu_2_on),
        (
            cmd.humidifier_on,
            &hw.humidifier_entity,
            &mut env.humidifier_on,
        ),
    ] {
        if let Some(on) = want {
            if let Some(e) = entity {
                backend.set_humidifier(e, on, Some(rh)).await?;
            }
            *shown = on;
        }
    }
    for (want, entity, shown) in [
        (
            cmd.exhaust_fan_pct,
            &hw.exhaust_fan_entity,
            &mut env.exhaust_fan_pct,
        ),
        (
            cmd.intake_fan_pct,
            &hw.intake_fan_entity,
            &mut env.intake_fan_pct,
        ),
        (cmd.circ_fan_pct, &hw.circ_fan_entity, &mut env.circ_fan_pct),
    ] {
        if let Some(pct) = want.map(|p| p.min(100)) {
            if let Some(e) = entity {
                backend.set_fan_percentage(e, pct).await?;
            }
            *shown = pct;
        }
    }
    if cmd.lights_on.is_some() || cmd.light_dimmer_pct.is_some() {
        let on = cmd
            .lights_on
            .unwrap_or(cmd.light_dimmer_pct.unwrap_or(0) > 0);
        let pct = if on {
            cmd.light_dimmer_pct
                .unwrap_or(env.light_dimmer_pct.max(20))
                .min(100)
        } else {
            0
        };
        if let Some(e) = hw
            .light_dimmer_entity
            .as_ref()
            .or(hw.lights_entity.as_ref())
        {
            backend.set_light_brightness_pct(e, on, pct).await?;
        }
        env.light_dimmer_pct = pct;
        if backend.is_demo() {
            // Only the demo's lights are its schedule and its PPFD: a live room's are read.
            env.lights_on = on;
            env.ppfd_umol = Some((f64::from(pct) / 100.0 * room.climate.max_fixture_ppfd).round());
        }
    }
    if cmd.co2_injecting == Some(true) {
        manual_co2_on(ctx, room).await?;
    }
    Ok(())
}

async fn manual_co2_off(ctx: Ctx<'_>, room: &mut Room) -> Result<()> {
    if ctx.backend.is_demo() {
        room.env.co2_injecting = false;
        return Ok(());
    }
    let mut rt = load(ctx, &room.id)?;
    if rt.co2.is_none()
        && let Some(valve) = &room.hardware.co2_valve_entity
    {
        rt.co2 = Some(co2_open(valve, ctx.clock.now(), true));
    }
    if let Some(open) = rt.co2.as_mut() {
        open.tried_at = None;
    }
    close_co2(ctx, &room.id, &mut rt, "a person closed it").await?;
    room.env.co2_injecting = rt.co2.is_some();
    if let Some(open) = &rt.co2 {
        bail!("{} was told to close but does not read closed", open.entity);
    }
    Ok(())
}

async fn manual_co2_on(ctx: Ctx<'_>, room: &mut Room) -> Result<()> {
    let max = room.climate.max_co2_safety_ppm;
    if ctx.backend.is_demo() {
        if !room.env.co2_ppm.is_some_and(|v| v < max) {
            bail!("refused: CO2 is not known to be under its {max:.0} ppm safety limit");
        }
        room.env.co2_injecting = true;
        return Ok(());
    }
    let Some(valve) = room
        .hardware
        .co2_valve_entity
        .clone()
        .filter(|e| is_switch(e))
    else {
        bail!("refused: no CO2 valve is set up");
    };
    if !room.active || room.hardware_fault_latch.is_some() || room.manifold_state.leak_detected {
        bail!("refused: the room is off or has a fault latched");
    }
    if ctx.backend.is_shadow() {
        bail!("refused: the room is in shadow, so nothing is sent to its hardware");
    }
    let got = sense(ctx, &mut room.clone(), ctx.clock.now()).await;
    match got.co2 {
        Some(v) if v < max => {}
        // A limit that is no number lands here too.
        Some(v) => bail!("refused: CO2 reads {v:.0} ppm, at or over its {max:.0} ppm safety limit"),
        None => bail!("refused: CO2 gives no fresh reading"),
    }
    let rt = load(ctx, &room.id)?;
    if rt.co2.is_some() {
        bail!("refused: the CO2 valve is open already, or does not read closed");
    }
    let mut c = Control {
        ctx,
        rt,
        room_id: room.id.clone(),
        now: ctx.clock.now(),
        notes: Vec::new(),
    };
    // A person asks for it, so a STOP ALL from before is over for it.
    ctx.store
        .put_runtime_state(&stopped_key(&room.id), &false)?;
    let open = c.open_co2(room, &valve, true).await?;
    save(ctx, &room.id, &mut c.rt)?;
    room.env.co2_injecting = c.rt.co2.is_some();
    if !open {
        bail!("{valve} did not read open, so it was told to close again");
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct HaClimateDiscoveryReport {
    pub scanned_count: usize,
    pub matched_count: usize,
    pub suggested: HardwareMapping,
    pub candidates: Vec<EntityState>,
}

/// Auto-discover Home Assistant environmental sensors & actuators matching a room hint.
pub async fn discover_ha_climate_entities(
    backend: &dyn HardwareBackend,
    current: &HardwareMapping,
    room_hint: &str,
) -> Result<HaClimateDiscoveryReport> {
    let all = backend.search_entities("", None, 500).await?;
    let hint = room_hint.trim().to_ascii_lowercase();
    let tokens: Vec<String> = hint
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 2)
        .map(String::from)
        .collect();

    let score_room = |e: &EntityState| -> usize {
        let hay = format!(
            "{} {}",
            e.entity_id.to_ascii_lowercase(),
            e.friendly_name
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase()
        );
        tokens.iter().filter(|t| hay.contains(t.as_str())).count()
    };

    let pick = |domains: &[&str], keywords: &[&str], exclude: &[&str]| -> Option<String> {
        let mut matches: Vec<(&EntityState, usize)> = all
            .iter()
            .filter(|e| {
                let d = e.entity_id.split('.').next().unwrap_or("");
                if !domains.contains(&d) {
                    return false;
                }
                let hay = format!(
                    "{} {}",
                    e.entity_id.to_ascii_lowercase(),
                    e.friendly_name
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                );
                if exclude.iter().any(|ex| hay.contains(ex)) {
                    return false;
                }
                keywords.iter().any(|kw| hay.contains(kw))
            })
            .map(|e| (e, score_room(e)))
            .collect();
        matches.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.0.entity_id.cmp(&b.0.entity_id))
        });
        matches.first().map(|(e, _)| e.entity_id.clone())
    };

    let mut sug = current.clone();
    let mut matched = 0usize;
    let mut assign = |slot: &mut Option<String>, found: Option<String>| {
        if let Some(id) = found {
            *slot = Some(id);
            matched += 1;
        }
    };

    assign(
        &mut sug.air_temp_entity,
        pick(
            &["sensor"],
            &["air_temp", "room_temp", "temperature", "_temp"],
            &["leaf", "root", "water", "tank", "dew"],
        ),
    );
    assign(
        &mut sug.leaf_temp_entity,
        pick(
            &["sensor"],
            &["leaf_temp", "ir_temp", "canopy_temp"],
            &["vpd"],
        ),
    );
    assign(
        &mut sug.root_temp_entity,
        pick(
            &["sensor"],
            &["root_temp", "substrate_temp", "media_temp"],
            &[],
        ),
    );
    assign(
        &mut sug.humidity_entity,
        pick(&["sensor"], &["humidity", "_rh", "rh_"], &["dehu"]),
    );
    assign(&mut sug.vpd_entity, pick(&["sensor"], &["vpd"], &["leaf"]));
    assign(
        &mut sug.leaf_vpd_entity,
        pick(&["sensor"], &["leaf_vpd", "lvpd"], &[]),
    );
    assign(
        &mut sug.dew_point_entity,
        pick(&["sensor"], &["dew_point", "dewpoint"], &[]),
    );
    assign(&mut sug.co2_entity, pick(&["sensor"], &["co2"], &[]));
    assign(
        &mut sug.ppfd_entity,
        pick(&["sensor"], &["ppfd", "par"], &[]),
    );
    assign(&mut sug.dli_entity, pick(&["sensor"], &["dli"], &[]));
    assign(
        &mut sug.air_velocity_entity,
        pick(&["sensor"], &["velocity", "airflow", "wind"], &[]),
    );

    assign(
        &mut sug.ac_climate_entity,
        pick(
            &["climate"],
            &["ac", "hvac", "split", "cool", "climate", "room"],
            &[],
        ),
    );
    assign(
        &mut sug.dehumidifier_1_entity,
        pick(
            &["humidifier", "switch"],
            &["dehu", "dehumid"],
            &["secondary", "dehu_2", "dehu2"],
        ),
    );
    assign(
        &mut sug.dehumidifier_2_entity,
        pick(
            &["humidifier", "switch"],
            &["dehu_2", "dehu2", "dehu_secondary", "secondary_dehu"],
            &[],
        ),
    );
    assign(
        &mut sug.humidifier_entity,
        pick(
            &["humidifier", "switch"],
            &["humidifier", "fogger", "mist"],
            &["dehu"],
        ),
    );
    assign(
        &mut sug.co2_valve_entity,
        pick(&["switch", "valve"], &["co2"], &[]),
    );
    assign(
        &mut sug.exhaust_fan_entity,
        pick(
            &["fan", "number", "switch"],
            &["exhaust", "extract", "vent_out"],
            &[],
        ),
    );
    assign(
        &mut sug.intake_fan_entity,
        pick(
            &["fan", "number", "switch"],
            &["intake", "supply_fan", "fresh_air"],
            &[],
        ),
    );
    assign(
        &mut sug.circ_fan_entity,
        pick(
            &["fan", "number", "switch"],
            &["circ", "canopy_fan", "oscillat", "wall_fan"],
            &[],
        ),
    );
    assign(
        &mut sug.light_dimmer_entity,
        pick(
            &["light", "number"],
            &["canopy", "grow_light", "dimmer", "led"],
            &[],
        ),
    );

    let candidates: Vec<EntityState> = all
        .into_iter()
        .filter(|e| {
            let d = e.entity_id.split('.').next().unwrap_or("");
            matches!(
                d,
                "climate"
                    | "humidifier"
                    | "fan"
                    | "light"
                    | "sensor"
                    | "switch"
                    | "valve"
                    | "number"
            )
        })
        .take(80)
        .collect();

    Ok(HaClimateDiscoveryReport {
        scanned_count: candidates.len(),
        matched_count: matched,
        suggested: sug,
        candidates,
    })
}
