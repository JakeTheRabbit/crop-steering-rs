//! What the controller tells people, and the watches that only tell (or hold the daily minimum).
use crate::Io;
use crate::plumbing::{self, Around};
use crate::sensing::{self, mapped};
use crate::state::minutes;
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use crop_steering_engine::{
    AlertSeverity, Phase, PhotoperiodState, Quantity, cross_zone_outliers, lookup_error_code,
    to_canonical,
};
use crop_steering_ha::HardwareBackend;
use crop_steering_ha::clock::{Clock, SystemClock};
use crop_steering_store::Store;
use crop_steering_store::models::{AlertRule, Room, Zone};
use std::collections::HashMap;
use tracing::{error, warn};

/// An alert that stays up is sent again this often.
const REMIND: Duration = Duration::minutes(30);
/// How long one notification may take: it is sent between passes, never with a valve open.
const NOTIFY_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// CS-310: a rise of this much within the window, with no water for the grace before it.
const BACKUP_RISE_PTS: f64 = 3.0;
const BACKUP_WINDOW: Duration = Duration::minutes(60);
const BACKUP_GRACE: Duration = Duration::minutes(45);
const BACKUP_CLEAR: Duration = Duration::minutes(60);
const DEADHEAD: Duration = Duration::seconds(60);
/// CS-315: a rescue is judged after this long, on this much rise; this many misses tell.
const RESCUE_SETTLE_MIN: f64 = 15.0;
const RESCUE_RISE_PTS: f64 = 0.5;
const RESCUE_MISSES: u32 = 4;

/// Raise an alert, or keep the one that is up. Its severity is the error code's own. -> whether the
/// people it is for have it.
pub(crate) async fn alert(
    io: Io<'_>,
    room: &Room,
    code: &str,
    zone_id: Option<u32>,
    title: impl Into<String>,
    message: impl Into<String>,
) -> bool {
    let severity = lookup_error_code(code).map_or(AlertSeverity::Warning, |c| c.severity);
    match tell(
        io,
        room,
        code,
        severity,
        zone_id,
        title.into(),
        message.into(),
    )
    .await
    {
        Ok(told) => told,
        Err(e) => {
            error!(room = %room.id, code, error = %e, "alert could not be raised");
            false
        }
    }
}

pub(crate) fn clear(io: Io<'_>, room: &Room, code: &str, zone_id: Option<u32>) {
    if let Err(e) = io
        .store
        .clear_alert(io.clock.now(), code, Some(&room.id), zone_id)
    {
        error!(room = %room.id, code, error = %e, "alert could not be taken down");
    }
}

pub(crate) async fn tell(
    io: Io<'_>,
    room: &Room,
    code: &str,
    severity: AlertSeverity,
    zone_id: Option<u32>,
    title: String,
    message: String,
) -> Result<bool> {
    let now = io.clock.now();
    let (rec, _) = io.store.raise_alert_at(
        now,
        code,
        severity,
        Some(room.id.clone()),
        zone_id,
        title.clone(),
        message.clone(),
    )?;
    let due = rec.active && rec.pushed_at.is_none_or(|t| now - t >= REMIND || t > now);
    if !due {
        return Ok(true);
    }
    if rec.pushed_at.is_none() {
        warn!(room = %room.id, code, zone = ?zone_id, "{title}: {message}");
    }
    let title = format!("[{code}] {}: {title}", room.name);
    let mut sent = false;
    let targets: Vec<Option<&str>> = if room.notify_targets.is_empty() {
        vec![None]
    } else {
        room.notify_targets
            .iter()
            .map(|t| Some(t.as_str()))
            .collect()
    };
    for target in targets {
        let push = io.backend.notify(target, &title, &message);
        sent |= matches!(tokio::time::timeout(NOTIFY_LIMIT, push).await, Ok(Ok(())));
    }
    if rec.pushed_at.is_none() && !io.backend.is_shadow() {
        send_webhook(io.store, &title, &message);
    }
    if sent {
        // Not sent: it is tried again on the next pass that raises it.
        io.store.alert_pushed(&rec.id, now)?;
    }
    Ok(sent)
}

/// Raise an alert from outside a pass.
#[allow(clippy::too_many_arguments)]
pub async fn dispatch_alert(
    store: &Store,
    backend: &dyn HardwareBackend,
    room: &Room,
    code: &str,
    severity: AlertSeverity,
    zone_id: Option<u32>,
    title: impl Into<String>,
    message: impl Into<String>,
) -> Result<()> {
    let clock: &dyn Clock = &SystemClock;
    let io = Io {
        store,
        backend,
        clock,
    };
    tell(
        io,
        room,
        code,
        severity,
        zone_id,
        title.into(),
        message.into(),
    )
    .await
    .map(|_| ())
}

/// Sent on its own task: a slow receiver never holds up a pass.
fn send_webhook(store: &Store, title: &str, message: &str) {
    let url = match store.get_settings() {
        Ok(s) if !s.webhook_url.trim().is_empty() => s.webhook_url,
        _ => return,
    };
    let payload = serde_json::json!({
        "title": title,
        "message": message,
        "text": format!("**{title}**\n{message}")
    });
    tokio::spawn(async move {
        let sent = reqwest::Client::new()
            .post(&url)
            .timeout(std::time::Duration::from_secs(10))
            .json(&payload)
            .send()
            .await;
        if let Err(e) = sent {
            // The address can hold a secret, so it is not logged.
            warn!(error = %e.without_url(), "webhook alert was not sent");
        }
    });
}

/// What the watches remember between passes. A restart starts them again.
pub(crate) struct Watches {
    started_at: DateTime<Utc>,
    tracks: HashMap<u32, Vec<(DateTime<Utc>, f64)>>,
    last_water: HashMap<u32, DateTime<Utc>>,
    deadhead_since: Option<DateTime<Utc>>,
    idle: Idle,
    /// CS-211: when a zone's shots were first held.
    held_since: HashMap<u32, DateTime<Utc>>,
    /// Since when somebody else uses the plumbing.
    others_since: Option<DateTime<Utc>>,
}

/// CS-209: hours without a shot.
#[derive(Default)]
struct Idle {
    /// The last pass that had nothing to count.
    off: Option<DateTime<Utc>>,
    /// When this count began, and how many of its hours were told.
    began: Option<DateTime<Utc>>,
    from: Option<DateTime<Utc>>,
    told: i64,
}

/// What a pass came to for one zone that asked for water: what held it, and whether a person did.
pub(crate) struct Asked {
    pub zone_id: u32,
    pub held: Option<String>,
    pub by_person: bool,
}

impl Watches {
    pub fn new(now: DateTime<Utc>) -> Self {
        Self {
            started_at: now,
            tracks: HashMap::new(),
            last_water: HashMap::new(),
            deadhead_since: None,
            idle: Idle::default(),
            held_since: HashMap::new(),
            others_since: None,
        }
    }

    pub fn uptime_min(&self, now: DateTime<Utc>) -> f64 {
        minutes(self.started_at, now)
    }

    /// Follow a clock that was set back.
    pub fn shift(&mut self, by: Duration) {
        self.started_at += by;
        for (t, _) in self.tracks.values_mut().flatten() {
            *t += by;
        }
        for t in self.last_water.values_mut() {
            *t += by;
        }
        let idle = &mut self.idle;
        for t in [
            &mut self.deadhead_since,
            &mut self.others_since,
            &mut idle.off,
            &mut idle.began,
            &mut idle.from,
        ]
        .into_iter()
        .flatten()
        .chain(self.held_since.values_mut())
        {
            *t += by;
        }
    }

    /// The room is off: nothing is counted.
    pub fn room_off(&mut self, now: DateTime<Utc>) {
        self.idle = Idle {
            off: Some(now),
            ..Idle::default()
        };
        self.held_since.clear();
        self.others_since = None;
    }

    /// Somebody else uses this room's plumbing, so its shots wait. A shot of the other controller is no
    /// trouble; what is on for longer than one is told. It only tells.
    pub async fn others(&mut self, io: Io<'_>, room: &Room, around: &Around) {
        let now = io.clock.now();
        let Some(why) = around.others.as_ref().or(around.in_use.as_ref()) else {
            self.others_since = None;
            return clear(io, room, plumbing::CODE, None);
        };
        let since = *self.others_since.get_or_insert(now);
        if now - since < Duration::minutes(plumbing::TELL_AFTER_MIN) {
            return;
        }
        let words = format!(
            "{why}, for {:.0} min now. This room gets no shots, doses or fills meanwhile, and this controller does \
             not switch it off. Find out what uses it: the other controller, an automation, a person or a switch \
             that hangs. STOP ALL switches everything of the room off, whoever switched it on.",
            minutes(since, now)
        );
        alert(
            io,
            room,
            plumbing::CODE,
            None,
            "Something else uses the plumbing",
            words,
        )
        .await;
    }

    /// CS-209: the lights are on, a zone is in P1 or P2, and no zone had a shot for the room's hours.
    /// Told once each time those hours pass again. It only tells.
    pub async fn idle(
        &mut self,
        io: Io<'_>,
        room: &Room,
        zones: &[Zone],
        photo: &PhotoperiodState,
    ) {
        let now = io.clock.now();
        let wetting = |z: &&Zone| matches!(z.live.phase, Phase::P1 | Phase::P2);
        if !(photo.lights_on && zones.iter().any(|z| wetting(&z))) {
            self.idle = Idle {
                off: Some(now),
                ..Idle::default()
            };
            return clear(io, room, "CS-209", None);
        }
        let idle = &mut self.idle;
        let off = idle.off;
        // After a restart the saved phases say when it began, so a restart does not begin it again.
        let began = *idle.began.get_or_insert_with(|| {
            let lit = photo
                .hours_since_lights_on
                .map(|h| now - Duration::seconds((h * 3600.0) as i64));
            let moved = zones.iter().filter(wetting);
            let moved = moved.filter_map(|z| z.live.phase_started_at).min();
            [lit, off, moved]
                .into_iter()
                .flatten()
                .max()
                .map_or(now, |t| t.min(now))
        });
        let shots = zones
            .iter()
            .filter(|z| !z.live.last_shot_is_anchor)
            .filter_map(|z| z.live.last_shot_at);
        let from = shots.fold(began, DateTime::max);
        if idle.from != Some(from) {
            (idle.from, idle.told) = (Some(from), 0);
            clear(io, room, "CS-209", None);
        }
        let hours = room.options.idle_hours;
        let hours = if (1.0..=12.0).contains(&hours) {
            hours
        } else {
            3.0
        };
        let gone = minutes(from, now) / 60.0;
        let due = (gone / hours) as i64;
        if due <= idle.told {
            return;
        }
        let every = if hours == 1.0 {
            "hour".to_string()
        } else {
            format!("{hours} h")
        };
        let words = format!(
            "No zone in this room got a shot for {gone:.1} h while its lights were on and a zone was in P1 or P2. \
             {} This alert comes again each {every} while the condition stays. It clears at the next shot.",
            idle_why(room, zones)
        );
        if alert(io, room, "CS-209", None, "No shots for some hours", words).await {
            idle.told = due;
        }
    }

    /// CS-211, for a room that asks for it: a zone asked for water and was held, with no shot since,
    /// for that many hours. A hold a person set does not count. It only tells.
    pub async fn held(&mut self, io: Io<'_>, room: &Room, zones: &[Zone], asked: &[Asked]) {
        let now = io.clock.now();
        let hours = room.options.held_alert_hours;
        let on = hours.is_finite() && hours > 0.0;
        for a in asked {
            if on && a.held.is_some() && !a.by_person {
                self.held_since.entry(a.zone_id).or_insert(now);
            } else {
                self.held_since.remove(&a.zone_id);
            }
        }
        self.held_since
            .retain(|id, _| on && zones.iter().any(|z| z.id == *id));
        for z in zones {
            let Some(since) = self.held_since.get(&z.id) else {
                clear(io, room, "CS-211", Some(z.id));
                continue;
            };
            let held_h = minutes(*since, now) / 60.0;
            if held_h < hours {
                continue;
            }
            let hold = z.live.blocked_by.as_deref();
            let words = format!(
                "{} asked for water and got no shot for {held_h:.1} h: a hold stops its shots. The hold now: {}. Your \
                 limit for this alert is {hours} h. Remove the hold, or water the zone by hand. This alert comes again \
                 every 30 minutes while the hold lasts. It clears at the next shot of the zone.",
                z.name,
                hold.unwrap_or("none at this moment")
            );
            alert(
                io,
                room,
                "CS-211",
                Some(z.id),
                "Shots held for too long",
                words,
            )
            .await;
        }
    }

    /// CS-310: moisture that rises with no water is water coming up from a table that does not
    /// drain. Sets `backed_up`, which holds the daily minimum and the EC flushes.
    pub async fn backup(&mut self, io: Io<'_>, room: &Room, zone: &mut Zone, vwc: f64) {
        let now = io.clock.now();
        let valve = sensing::read(io.backend, &zone.valve_entity).await;
        if valve.as_ref().and_then(|s| s.is_on()) == Some(true) {
            self.last_water.insert(zone.id, now);
        }
        let live = &mut zone.live;
        // An anchor counts too: what came before it is not known.
        let wet = [self.last_water.get(&zone.id).copied(), live.last_shot_at]
            .into_iter()
            .flatten()
            .max();
        let mut from = (now - BACKUP_WINDOW).max(self.started_at + BACKUP_GRACE);
        if let Some(wet) = wet {
            from = from.max(wet + BACKUP_GRACE);
        }
        let track = self.tracks.entry(zone.id).or_default();
        track.push((now, vwc));
        track.retain(|(t, _)| *t >= from);
        let mut recent: Vec<f64> = track
            .iter()
            .filter(|(t, _)| *t > now - Duration::minutes(5))
            .map(|(_, v)| *v)
            .collect();
        recent.sort_by(f64::total_cmp);
        let low = track.iter().map(|(_, v)| *v).fold(f64::INFINITY, f64::min);
        let high = recent.get(recent.len() / 2).copied().unwrap_or(vwc);
        let long = track
            .first()
            .is_some_and(|(t, _)| now - *t >= Duration::minutes(20));
        let free = room.options.free_drain;
        if !free && track.len() >= 3 && long && high - low >= BACKUP_RISE_PTS {
            live.backed_up = true;
            live.backed_up_at = Some(now);
            alert(
                io,
                room,
                "CS-310",
                Some(zone.id),
                "Moisture rises with no water: the table does not drain",
                format!(
                    "{} went from {low:.1} % to {high:.1} % with no water. The table, its drain or the sump is \
                     blocked and the slabs stand in runoff. The daily minimum is held until it stops rising.",
                    zone.name
                ),
            )
            .await;
        } else if live.backed_up
            && (free || live.backed_up_at.is_none_or(|t| now - t >= BACKUP_CLEAR))
        {
            live.backed_up = false;
            live.backed_up_at = None;
            clear(io, room, "CS-310", Some(zone.id));
        }
    }

    /// CS-317: the pump draws power with every zone valve shut and nothing using it.
    pub async fn deadhead(&mut self, io: Io<'_>, room: &Room, zones: &[Zone], busy: bool) {
        let hw = &room.hardware;
        if !mapped(&hw.pump_power_sensor_entity) || !mapped(&hw.pump_entity) {
            return;
        }
        let now = io.clock.now();
        let watts = watts(io, &hw.pump_power_sensor_entity).await;
        let mut free = !busy;
        for e in &hw.external_hold_entities {
            let state = sensing::read(io.backend, &Some(e.clone())).await;
            free &= state.and_then(|s| s.is_on()) == Some(false);
        }
        let mut shut = true;
        for z in zones {
            if mapped(&z.valve_entity) {
                let state = sensing::read(io.backend, &z.valve_entity).await;
                shut &= state.and_then(|s| s.is_on()) == Some(false);
            }
        }
        let limit = room.options.pump_deadhead_w;
        let Some(w) = watts.filter(|w| free && *w > limit && shut) else {
            self.deadhead_since = None;
            if free && watts.is_some() {
                clear(io, room, "CS-317", None);
            }
            return;
        };
        if now - *self.deadhead_since.get_or_insert(now) < DEADHEAD {
            return;
        }
        alert(
            io,
            room,
            "CS-317",
            None,
            "The pump runs with every valve shut",
            format!(
                "The pump draws {w:.0} W, more than {limit:.0} W, and every zone valve reads off. No shot, hold or \
                 batch uses it. It is not switched off from here: stop it, or open the valve it should feed."
            ),
        )
        .await;
    }
}

fn idle_why(room: &Room, zones: &[Zone]) -> String {
    if !room.watering_enabled {
        return "The kill switch of this room is off.".into();
    }
    let holds: Vec<String> = zones
        .iter()
        .filter(|z| matches!(z.live.phase, Phase::P1 | Phase::P2))
        .filter_map(|z| Some(format!("{}: {}", z.name, z.live.blocked_by.as_ref()?)))
        .collect();
    if holds.is_empty() {
        "No zone asked for water: no zone in P1 or P2 became dry enough to reach its re-water point. If the plants \
         drink, check the probes and the re-water point of each zone."
            .into()
    } else {
        format!("A hold stops the shots. {}.", holds.join("; "))
    }
}

pub(crate) async fn watts(io: Io<'_>, entity: &Option<String>) -> Option<f64> {
    let st = sensing::read(io.backend, entity).await?;
    to_canonical(
        Quantity::Power,
        st.as_f64()?,
        st.unit_of_measurement.as_deref(),
    )
    .value
}

/// CS-315: did the zone's last rescue lift its moisture? `early`: another one is about to go.
pub(crate) async fn judge_rescue(io: Io<'_>, room: &Room, zone: &mut Zone, vwc: f64, early: bool) {
    let live = &mut zone.live;
    let Some(check) = live.rescue_check.clone() else {
        return;
    };
    if !early && minutes(check.at, io.clock.now()) < RESCUE_SETTLE_MIN {
        return;
    }
    live.rescue_check = None;
    if vwc - check.before >= RESCUE_RISE_PTS {
        live.rescue_misses = 0;
        clear(io, room, "CS-315", Some(zone.id));
        return;
    }
    live.rescue_misses += 1;
    if live.rescue_misses >= RESCUE_MISSES {
        let n = live.rescue_misses;
        alert(
            io,
            room,
            "CS-315",
            Some(zone.id),
            "Rescue shots do not raise the moisture",
            format!(
                "The last {n} rescue shots of {} did not raise its moisture. Check its drippers, line, valve and \
                 probe now. The rescue shots go on.",
                zone.name
            ),
        )
        .await;
    }
}

/// CS-501: a zone that got much less water today than the others.
pub(crate) async fn outliers(io: Io<'_>, room: &Room, zones: &[Zone]) {
    let volumes: Vec<(u32, f64)> = zones
        .iter()
        .filter(|z| z.enabled && z.live.vwc.is_some())
        .map(|z| (z.id, z.live.daily_vol_l))
        .collect();
    for w in cross_zone_outliers(&volumes) {
        alert(
            io,
            room,
            "CS-501",
            Some(w.zone_id),
            "Much less water than the other zones",
            format!("{} Check its probe, valve and drippers.", w.reason),
        )
        .await;
    }
}

/// The alert rules people wrote, each at most once in its cooldown.
pub(crate) async fn rules(io: Io<'_>, room: &Room, zones: &[Zone]) -> Result<()> {
    let now = io.clock.now();
    for mut rule in io.store.list_alert_rules()? {
        let elsewhere = rule.room_id.as_deref().is_some_and(|id| id != room.id);
        let cooling = rule.last_fired_at.is_some_and(|t| {
            t <= now && now - t < Duration::minutes(rule.cooldown_min.clamp(1, 1_000_000) as i64)
        });
        if !rule.enabled || elsewhere || cooling {
            continue;
        }
        let Some((zone_id, message)) = check_rule(&rule, room, zones) else {
            continue;
        };
        rule.last_fired_at = Some(now);
        io.store.upsert_alert_rule(&rule)?;
        io.store.raise_alert_at(
            now,
            "RULE",
            rule.severity,
            Some(room.id.clone()),
            zone_id,
            rule.name.clone(),
            message.clone(),
        )?;
        let push = io
            .backend
            .notify(rule.notify_target.as_deref(), &rule.name, &message);
        let _ = tokio::time::timeout(NOTIFY_LIMIT, push).await;
        if !io.backend.is_shadow() {
            send_webhook(io.store, &rule.name, &message);
        }
    }
    Ok(())
}

fn check_rule(rule: &AlertRule, room: &Room, zones: &[Zone]) -> Option<(Option<u32>, String)> {
    match rule.metric.as_str() {
        "tank_low" => {
            let pct = room.env.tank_level_pct?;
            if pct <= rule.threshold {
                Some((
                    None,
                    format!(
                        "{} tank level is {:.1}% (<= {:.1}% threshold)",
                        room.name, pct, rule.threshold
                    ),
                ))
            } else {
                None
            }
        }
        "ph_high" => {
            let ph = room.env.feed_ph?;
            if ph >= rule.threshold {
                Some((
                    None,
                    format!("{} feed pH {:.2} >= {:.2}", room.name, ph, rule.threshold),
                ))
            } else {
                None
            }
        }
        "ph_low" => {
            let ph = room.env.feed_ph?;
            if ph <= rule.threshold {
                Some((
                    None,
                    format!("{} feed pH {:.2} <= {:.2}", room.name, ph, rule.threshold),
                ))
            } else {
                None
            }
        }
        "vwc_low" => {
            for z in zones {
                if let Some(v) = z.live.own_reading().0
                    && v <= rule.threshold
                {
                    return Some((
                        Some(z.id),
                        format!(
                            "{} ({}) VWC {:.1}% <= {:.1}%",
                            z.name, room.name, v, rule.threshold
                        ),
                    ));
                }
            }
            None
        }
        "ec_high" => {
            for z in zones {
                if let Some(e) = z.live.own_reading().1
                    && e >= rule.threshold
                {
                    return Some((
                        Some(z.id),
                        format!(
                            "{} ({}) pore EC {:.2} mS/cm >= {:.2}",
                            z.name, room.name, e, rule.threshold
                        ),
                    ));
                }
            }
            None
        }
        _ => None,
    }
}
