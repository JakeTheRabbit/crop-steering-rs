//! The dead-man helper: an input_text that is full while this controller may have something of a room
//! on, and says for how long. Home Assistant's own automation (`ha-blueprint/`) closes the room when
//! that time passes and the helper is still full (CS-617).
//!
//! With an open CO2 valve beside a shot the helper holds the sooner of the two ends, since the room is
//! closed as a whole; whichever ends first writes it again for the other.
use crate::{Io, climate, monitors};
use anyhow::{Result, bail};
use chrono::{DateTime, Duration as Span, Utc};
use crop_steering_store::Store;
use crop_steering_store::models::Room;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tracing::{error, warn};

const WRITE_LIMIT: Duration = Duration::from_secs(2);
/// What an input_text can hold.
const MOST_CHARS: usize = 255;
/// Its own code: CS-617 is Home Assistant saying it had to close the water.
const CODE: &str = "WATCHDOG";
/// A switch put on by hand goes off on the pass after its time, so it is given a pass more.
pub(crate) const BY_HAND_SLACK_S: f64 = 150.0;
/// The CO2 valve is shut by the pass or the shot after its time, and read back.
const GAS_SLACK_S: f64 = 60.0;
/// The blueprint's longest grace time, and a minute for it to act.
const GRACE_S: i64 = 360;
/// A helper this close to the time it should hold is not written again.
const NEAR_S: i64 = 15;

/// Kept on disk: only what this controller filled is its to empty, in shadow too.
#[derive(Clone, Serialize, Deserialize)]
struct Armed {
    helper: String,
    /// What it can hold from here: the last text it took, and one sent that may not have landed. None in
    /// a row from before this was kept.
    #[serde(default)]
    texts: Vec<String>,
    #[serde(default)]
    until: Option<DateTime<Utc>>,
}

type Turns = HashMap<(usize, String), Arc<tokio::sync::Mutex<()>>>;
static TURNS: LazyLock<Mutex<Turns>> = LazyLock::new(Mutex::default);

/// One at a time looks at a room's helper and writes it: a helper emptied for what has ended must not
/// be one just filled for what begins.
async fn turn(io: Io<'_>, room_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
    let turn = crate::gate::lock(&TURNS)
        .entry((io.store.id(), room_id.into()))
        .or_default()
        .clone();
    turn.lock_owned().await
}

fn key(room_id: &str) -> String {
    format!("watchdog:{room_id}")
}

fn helper(room: &Room) -> Option<&str> {
    let e = room.hardware.watchdog_helper_entity.as_deref()?;
    (!e.trim().is_empty()).then_some(e)
}

fn armed(store: &Store, room_id: &str) -> Result<Option<Armed>> {
    Ok(store
        .get_runtime_state::<Option<Armed>>(&key(room_id))?
        .flatten())
}

/// May this helper be emptied whatever the room's mode is now?
pub(crate) fn is_ours(store: &Store, room_id: &str, entity: &str) -> bool {
    matches!(armed(store, room_id), Ok(Some(a)) if a.helper == entity)
}

async fn write(io: Io<'_>, helper: &str, text: &str) -> Result<()> {
    match tokio::time::timeout(WRITE_LIMIT, io.backend.set_input_text(helper, text)).await {
        Ok(done) => done,
        Err(_) => bail!("Home Assistant did not answer in time"),
    }
}

/// Seconds the switches put on by hand in a room may still be on, the longest of them.
fn by_hand_s(io: Io<'_>, room_id: &str) -> Option<f64> {
    let now = io.clock.now();
    let runs = io.store.list_active_sequences().unwrap_or_default();
    runs.iter()
        .filter(|r| r.room_id == room_id && r.kind == "manual")
        .filter_map(|r| Some((r.deadline_at? - now).num_seconds() as f64 + BY_HAND_SLACK_S))
        .reduce(f64::max)
}

/// Seconds the room's open CO2 valve may still be open. None: it is shut, or its time is over and Home
/// Assistant has had its try at it.
fn gas_s(io: Io<'_>, room_id: &str) -> Option<f64> {
    let until = climate::gas_until(io.store, room_id).ok().flatten()?;
    let left = (until - io.clock.now()).num_seconds() as f64 + GAS_SLACK_S;
    (left > 0.0).then_some(left)
}

/// Have Home Assistant close the room when this controller has not said otherwise in `secs`. A shot or
/// a run has the room to itself, but switches put on by hand can overlap: the longest of them counts.
/// -> whether the helper took it. True without one.
pub(crate) async fn arm(io: Io<'_>, room: &Room, secs: f64, what: Value) -> bool {
    let _turn = turn(io, &room.id).await;
    arm_now(io, room, secs, what).await
}

async fn arm_now(io: Io<'_>, room: &Room, secs: f64, what: Value) -> bool {
    let secs = by_hand_s(io, &room.id).map_or(secs, |s| secs.max(s));
    fill(io, room, secs, what).await
}

async fn fill(io: Io<'_>, room: &Room, secs: f64, what: Value) -> bool {
    let Some(helper) = helper(room).filter(|_| !io.backend.is_demo() && !io.backend.is_shadow())
    else {
        return true;
    };
    let now = io.clock.now();
    let secs = gas_s(io, &room.id).map_or(secs, |s| secs.min(s)).ceil() as i64;
    // `at` makes each write a change, which is what starts the time again.
    let mut text = Map::new();
    text.insert("room".into(), json!(room.id));
    if let Value::Object(what) = what {
        text.extend(what);
    }
    text.insert("duration_s".into(), json!(secs));
    text.insert("at".into(), json!(now.timestamp()));
    let mut text = Value::Object(text).to_string();
    if text.chars().count() > MOST_CHARS {
        text = json!({"duration_s": secs, "at": now.timestamp()}).to_string();
    }
    let keep = |texts: Vec<String>| {
        let row = Armed {
            helper: helper.into(),
            texts,
            until: Some(now + Span::seconds(secs)),
        };
        if let Err(e) = io.store.put_runtime_state(&key(&room.id), &Some(row)) {
            error!(room = %room.id, error = %e, "the watchdog's state could not be saved");
        }
    };
    // Before it is sent: a crash in between must still find it to empty.
    let before = armed(io.store, &room.id).ok().flatten();
    let last = before.filter(|a| a.helper == helper).map(|a| a.texts);
    keep([last.unwrap_or_default(), vec![text.clone()]].concat());
    match write(io, helper, &text).await {
        Ok(()) => {
            keep(vec![text]);
            monitors::clear(io, room, CODE, None);
            true
        }
        Err(e) => {
            warn!(room = %room.id, helper, error = %e, "the watchdog helper was not written");
            false
        }
    }
}

/// `arm`, before the first ON: nothing is open yet, so there is time to say that it failed.
pub(crate) async fn arm_first(io: Io<'_>, room: &Room, secs: f64, what: Value) {
    if !arm(io, room, secs, what).await {
        tell(io, room).await;
    }
}

async fn tell(io: Io<'_>, room: &Room) {
    let words = format!(
        "The helper {} could not be written, so Home Assistant would not close the water if this controller stopped \
         now. Check that it exists and takes 255 characters.",
        helper(room).unwrap_or_default()
    );
    monitors::alert(io, room, CODE, None, "The watchdog is not armed", words).await;
}

/// Before the CO2 valve opens, with its record written: a shot or a run that ends sooner has the helper
/// right already.
pub(crate) async fn arm_gas(io: Io<'_>, room: &Room, valve: &str) {
    let turn = turn(io, &room.id).await;
    let Some(secs) = gas_s(io, &room.id) else {
        return;
    };
    let now = io.clock.now();
    let end = now + Span::seconds(secs as i64);
    let until = armed(io.store, &room.id)
        .ok()
        .flatten()
        .and_then(|a| a.until);
    if until.is_some_and(|t| (now..=end).contains(&t)) {
        return;
    }
    let done = arm_now(io, room, secs, json!({"kind": "co2", "valve": valve})).await;
    drop(turn);
    if !done {
        tell(io, room).await;
    }
}

/// The CO2 valve that held the helper to its own, sooner time has shut: give the shot its time again.
pub(crate) async fn extend(io: Io<'_>, room: &Room, secs: f64, what: Value) {
    let _turn = turn(io, &room.id).await;
    let end = io.clock.now() + Span::seconds(secs as i64 - NEAR_S);
    let until = armed(io.store, &room.id)
        .ok()
        .flatten()
        .and_then(|a| a.until);
    if gas_s(io, &room.id).is_none() && until.is_some_and(|t| t < end) {
        arm_now(io, room, secs, what).await;
    }
}

/// Empty the helper once no shot, no run and no open CO2 valve of the room is on record: a record goes
/// only when all it switched on reads off. With something left, give it the time of that. Called wherever
/// one may have gone, and on every pass, since a write can fail.
pub(crate) async fn settle(io: Io<'_>, room_id: &str) -> Result<()> {
    let _turn = turn(io, room_id).await;
    let Some(armed) = armed(io.store, room_id)? else {
        return Ok(());
    };
    let shots = io.store.list_active_shots()?;
    let mut runs = io.store.list_active_sequences()?;
    runs.retain(|r| r.room_id == room_id);
    let busy = shots.iter().any(|s| s.room_id == room_id)
        || (runs.iter()).any(|r| r.kind != "manual" || !r.left.is_empty());
    if busy {
        return Ok(());
    }
    let (hand, gas) = (by_hand_s(io, room_id), gas_s(io, room_id));
    if let Some(secs) = hand.or(gas) {
        let end = io.clock.now() + Span::seconds(gas.map_or(secs, |g| secs.min(g)) as i64);
        let right = armed
            .until
            .is_none_or(|t| (t - end).num_seconds().abs() <= NEAR_S);
        if !right && let Some(room) = io.store.get_room(room_id)? {
            let kind = if hand.is_some() { "manual" } else { "co2" };
            fill(io, &room, secs, json!({ "kind": kind })).await;
        }
        return Ok(());
    }
    // A CO2 valve that hangs: the helper stays full until Home Assistant has had its try at it.
    let tried =
        |t: DateTime<Utc>| io.clock.now() >= t + Span::seconds(GAS_SLACK_S as i64 + GRACE_S);
    if climate::gas_until(io.store, room_id)?.is_some_and(|t| !tried(t)) {
        return Ok(());
    }
    // Only its own words: another controller may have filled it since.
    if !armed.texts.is_empty() {
        let read = tokio::time::timeout(WRITE_LIMIT, io.backend.read_entity(&armed.helper)).await;
        let holds = match read {
            Ok(Ok(Some(s))) if !matches!(s.state.as_str(), "unknown" | "unavailable") => s.state,
            _ => return Ok(()), // looked at again on the next pass
        };
        if !armed.texts.contains(&holds) {
            if !holds.is_empty() {
                warn!(room = room_id, helper = %armed.helper, "the watchdog helper was filled by something else, so it is left alone");
            }
            return io.store.put_runtime_state(&key(room_id), &None::<Armed>);
        }
    }
    if let Err(e) = write(io, &armed.helper, "").await {
        warn!(room = room_id, helper = %armed.helper, error = %e, "the watchdog helper was not emptied");
        return Ok(());
    }
    io.store.put_runtime_state(&key(room_id), &None::<Armed>)
}
