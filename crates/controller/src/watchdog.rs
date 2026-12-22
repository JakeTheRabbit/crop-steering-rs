//! The dead-man helper: an input_text that is full while this controller may have something of a room
//! on, and says for how long. Home Assistant's own automation (`ha-blueprint/`) closes the room when
//! that time passes and the helper is still full (CS-617).
use crate::{Io, monitors};
use anyhow::{Result, bail};
use crop_steering_store::Store;
use crop_steering_store::models::Room;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tracing::{error, warn};

const WRITE_LIMIT: Duration = Duration::from_secs(2);
/// What an input_text can hold.
const MOST_CHARS: usize = 255;
/// Its own code: CS-617 is Home Assistant saying it had to close the water.
const CODE: &str = "WATCHDOG";
/// A switch put on by hand goes off on the pass after its time, so it is given a pass more.
pub(crate) const BY_HAND_SLACK_S: f64 = 150.0;

/// Kept on disk: only what this controller filled is its to empty, in shadow too.
#[derive(Serialize, Deserialize)]
struct Armed {
    helper: String,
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

/// The helper may be full from before this process: it is this controller's to empty.
pub(crate) fn adopt(io: Io<'_>, room: &Room) -> Result<()> {
    match helper(room) {
        Some(e) if !io.backend.is_demo() && !io.backend.is_shadow() => io
            .store
            .put_runtime_state(&key(&room.id), &Some(Armed { helper: e.into() })),
        _ => Ok(()),
    }
}

/// Have Home Assistant close the room when this controller has not said otherwise in `secs`. A shot or
/// a run has the room to itself, but switches put on by hand can overlap: the longest of them counts.
/// -> whether the helper took it. True without one.
pub(crate) async fn arm(io: Io<'_>, room: &Room, secs: f64, what: Value) -> bool {
    let Some(helper) = helper(room).filter(|_| !io.backend.is_demo()) else {
        return true;
    };
    let now = io.clock.now();
    let by_hand = io.store.list_active_sequences().unwrap_or_default();
    let secs = by_hand
        .iter()
        .filter(|r| r.room_id == room.id && r.kind == "manual")
        .filter_map(|r| Some((r.deadline_at? - now).num_seconds() as f64 + BY_HAND_SLACK_S))
        .fold(secs, f64::max)
        .ceil() as i64;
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
    if let Err(e) = adopt(io, room) {
        error!(room = %room.id, error = %e, "the watchdog's state could not be saved");
    }
    match write(io, helper, &text).await {
        Ok(()) => {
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
    if arm(io, room, secs, what).await {
        return;
    }
    let words = format!(
        "The helper {} could not be written, so Home Assistant would not close the water if this controller stopped \
         now. Check that it exists and takes 255 characters.",
        helper(room).unwrap_or_default()
    );
    monitors::alert(io, room, CODE, None, "The watchdog is not armed", words).await;
}

/// Empty the helper once no shot and no run of the room is on record: a record goes only when all it
/// switched on reads off. Called wherever one may have gone, and on every pass, since a write can fail.
pub(crate) async fn settle(io: Io<'_>, room_id: &str) -> Result<()> {
    let Some(armed) = armed(io.store, room_id)? else {
        return Ok(());
    };
    let shots = io.store.list_active_shots()?;
    let runs = io.store.list_active_sequences()?;
    if shots.iter().any(|s| s.room_id == room_id) || runs.iter().any(|r| r.room_id == room_id) {
        return Ok(());
    }
    if let Err(e) = write(io, &armed.helper, "").await {
        warn!(room = room_id, helper = %armed.helper, error = %e, "the watchdog helper was not emptied");
        return Ok(());
    }
    io.store.put_runtime_state(&key(room_id), &None::<Armed>)
}
