//! Leaving no water running when the process is told to stop.
use anyhow::Result;
use crop_steering_controller::Controller;
use crop_steering_store::Store;
use crop_steering_store::models::ControlMode;
use std::collections::BTreeSet;
use std::time::Duration;
use tracing::{error, info, warn};

/// Rooms whose watering was switched off only because the process stopped.
const PAUSED: &str = "paused_by_shutdown";

/// Holds back new shots, closes what this controller has on, and waits for running shots to be
/// counted. The caller limits the time.
pub async fn close_down(controller: &Controller) -> Result<()> {
    if controller.backend.is_demo() {
        return Ok(());
    }
    let store = &controller.store;
    let live: Vec<String> = store
        .list_rooms()?
        .into_iter()
        .filter(|r| r.control_mode == ControlMode::Live && r.watering_enabled)
        .map(|r| r.id)
        .collect();
    // Written first: a kill in the middle must not leave a room dry after the next start.
    store.set_secret(PAUSED, &serde_json::to_string(&live)?)?;
    for id in &live {
        store.update_room(id, |r| r.watering_enabled = false)?;
    }
    let busy: BTreeSet<String> = store
        .list_opened()?
        .into_iter()
        .map(|d| d.room_id)
        .chain(store.list_active_shots()?.into_iter().map(|s| s.room_id))
        .collect();
    for id in &busy {
        warn!(room = %id, "closing the room's water before exit");
        if let Err(e) = controller.stop_all(id).await {
            error!(room = %id, error = %format!("{e:#}"), "the room could not be stopped");
        }
    }
    while !store.list_active_shots()?.is_empty() {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

/// Gives the rooms `close_down` paused their watering back, except where a fault was found since.
pub fn resume(store: &Store) -> Result<()> {
    let Some(paused) = store.get_secret(PAUSED)? else {
        return Ok(());
    };
    for id in serde_json::from_str::<Vec<String>>(&paused)? {
        if store.get_room(&id)?.is_none() {
            continue;
        }
        let room = store.update_room(&id, |r| {
            r.watering_enabled = r.hardware_fault_latch.is_none();
        })?;
        info!(room = %id, watering = room.watering_enabled, "back after a normal stop");
    }
    store.set_secret(PAUSED, "[]")
}
