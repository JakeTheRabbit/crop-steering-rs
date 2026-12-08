mod api;
mod assets;

use anyhow::Result;
use clap::Parser;
use crop_steering_controller::Controller;
use crop_steering_ha::client::HomeAssistantClient;
use crop_steering_ha::simulator::{DemoSimulator, seed_demo_data};
use crop_steering_ha::{HardwareBackend, ShadowBackend};
use crop_steering_store::Store;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tower_http::cors::{Any, CorsLayer};
use tracing::info;

#[derive(Parser, Debug)]
#[command(
    name = "crop-steering",
    about = "Crop Steering — Standalone Rust Irrigation Controller & shadcn/ui Dashboard"
)]
struct Args {
    /// Listen host
    #[arg(long, env = "CROP_STEERING_HOST", default_value = "127.0.0.1")]
    host: String,

    /// Listen port
    #[arg(short, long, env = "CROP_STEERING_PORT", default_value_t = 8080)]
    port: u16,

    /// Path to SQLite database
    #[arg(long, env = "CROP_STEERING_DB", default_value = "data/crop-steering.db")]
    db: PathBuf,

    /// Home Assistant base URL (e.g. http://homeassistant.local:8123). Omit to run in built-in demo simulator mode.
    #[arg(long, env = "HA_URL")]
    ha_url: Option<String>,

    /// Home Assistant Long-Lived Access Token
    #[arg(long, env = "HA_TOKEN")]
    ha_token: Option<String>,

    /// Force built-in physics demo simulator mode
    #[arg(long, env = "CROP_STEERING_DEMO", default_value_t = false)]
    demo: bool,

    /// Read hardware state but do not write it. Every actuation is logged and dropped.
    #[arg(long, env = "CROP_STEERING_SHADOW", default_value_t = false)]
    shadow: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "crop_steering=info,tower_http=info".into()),
        )
        .init();

    let args = Args::parse();
    let store = Store::open(&args.db)?;

    let saved_token = store.get_ha_token()?;
    let saved_settings = store.get_settings()?;

    let ha_url = args.ha_url.or_else(|| {
        if !saved_settings.demo_mode && !saved_settings.ha_url.is_empty() {
            Some(saved_settings.ha_url.clone())
        } else {
            None
        }
    });
    let ha_token = args.ha_token.or(saved_token);

    let backend: Arc<dyn HardwareBackend> = if !args.demo
        && let (Some(url), Some(token)) = (ha_url, ha_token)
    {
        info!(url = %url, "Starting in LIVE Home Assistant mode");
        Arc::new(HomeAssistantClient::new(url, token)?)
    } else {
        info!("Starting in built-in DEMO simulator mode (pass --ha-url & --ha-token for live Home Assistant)");
        seed_demo_data(&store)?;
        Arc::new(DemoSimulator::new())
    };

    let backend: Arc<dyn HardwareBackend> = if args.shadow {
        info!(
            "SHADOW MODE is on — hardware reads pass through; actuations are logged and not written"
        );
        Arc::new(ShadowBackend::new(backend))
    } else {
        backend
    };

    let controller = Controller::new(store, backend);
    controller.clone().spawn();

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = api::router(api::AppState { controller })
        .fallback(assets::static_handler)
        .layer(cors);

    let addr: SocketAddr = format!("{}:{}", args.host, args.port).parse()?;
    info!("Crop Steering dashboard ready at http://{}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
