//! What this process controls: a real Home Assistant or the built-in demo, never one in place of
//! the other.
use anyhow::{Result, bail};
use crop_steering_ha::client::HomeAssistantClient;
use crop_steering_ha::simulator::{DemoSimulator, seed_demo_data};
use crop_steering_ha::{HardwareBackend, NotConnected, ShadowBackend};
use crop_steering_store::Store;
use std::sync::Arc;
use tracing::{info, warn};

const KIND: &str = "database_kind";
/// A harvest only the demo writes, under an id no real one gets: how a demo database from before
/// databases were marked is known.
const DEMO_RUN: (&str, &str) = ("flower-1", "run-2026-08");

/// Marks a new database as live or demo, and refuses the other kind for good. Demo rooms next to
/// real equipment, or a demo reset of a real database, must not be possible.
pub fn claim_database(store: &Store, demo: bool) -> Result<()> {
    let kind = match store.get_secret(KIND)? {
        Some(kind) => Some(kind),
        None if store
            .list_runs(Some(DEMO_RUN.0))?
            .iter()
            .any(|r| r.id == DEMO_RUN.1) =>
        {
            Some("demo".into())
        }
        None if !store.room_ids()?.is_empty() => Some("live".into()),
        None => None,
    };
    let mine = if demo { "demo" } else { "live" };
    match kind.as_deref() {
        Some(k) if k != mine => {
            if demo {
                bail!("this database holds real rooms: start the demo on another file with --db");
            }
            bail!(
                "this database holds the demo's rooms: start on another file with --db, or pass --demo"
            );
        }
        _ => store.set_secret(KIND, mine)?,
    }
    Ok(())
}

/// Where Home Assistant is, from the command line or environment.
#[derive(Default)]
pub struct HaSource {
    pub url: Option<String>,
    pub token: Option<String>,
    /// Given to an add-on by the Supervisor.
    pub supervisor_token: Option<String>,
}

fn filled(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The live client, or the reason there is none. Never the demo.
fn live_client(
    store: &Store,
    source: HaSource,
) -> Result<std::result::Result<HomeAssistantClient, String>> {
    let (url, token) = (filled(source.url), filled(source.token));
    if url.is_none()
        && token.is_none()
        && let Some(token) = filled(source.supervisor_token)
    {
        info!("Home Assistant through the Supervisor");
        return Ok(Ok(HomeAssistantClient::supervisor(token)?));
    }
    let saved = store.get_ha_token()?;
    let url = match url {
        Some(url) => Some(url),
        // The settings' address is a placeholder until a token was saved with it.
        None if saved.is_some() || token.is_some() => filled(Some(store.get_settings()?.ha_url)),
        None => None,
    };
    let why = match (url, token.or(saved)) {
        (Some(url), Some(token)) => match HomeAssistantClient::new(url.clone(), token) {
            Ok(client) => {
                info!(%url, "Home Assistant");
                return Ok(Ok(client));
            }
            Err(e) => e.to_string(),
        },
        (None, _) => "no address is set (--ha-url or HA_URL)".into(),
        (_, None) => "no access token is set (HA_TOKEN)".into(),
    };
    Ok(Err(why))
}

pub struct Started {
    pub backend: Arc<dyn HardwareBackend>,
    /// For what only Home Assistant itself has: the import and the comparison.
    pub client: Option<Arc<HomeAssistantClient>>,
}

/// `shadow` holds for the whole process, whatever a room is set to.
pub fn backend(store: &Store, demo: bool, shadow: bool, source: HaSource) -> Result<Started> {
    claim_database(store, demo)?;
    let mut client = None;
    let inner: Arc<dyn HardwareBackend> = if demo {
        info!("Built-in demo: no real equipment");
        seed_demo_data(store)?;
        Arc::new(DemoSimulator::new())
    } else {
        store.update_settings(|s| s.demo_mode = false)?;
        match live_client(store, source)? {
            Ok(c) => {
                let c = Arc::new(c);
                client = Some(c.clone());
                c
            }
            Err(why) => {
                warn!(%why, "Not connected to Home Assistant: nothing will be read or watered");
                Arc::new(NotConnected::new(why))
            }
        }
    };
    let backend = if shadow {
        info!("Shadow: every command is logged and dropped");
        Arc::new(ShadowBackend::new(inner)) as Arc<dyn HardwareBackend>
    } else {
        inner
    };
    Ok(Started { backend, client })
}
