use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use crop_steering_controller::Controller;
use crop_steering_ha::client::HomeAssistantClient;
use crop_steering_server::api::{AppState, app};
use crop_steering_server::auth::{Auth, MIN_TOKEN};
use crop_steering_server::start::{HaSource, backend};
use crop_steering_server::{compare, import, shutdown};
use crop_steering_store::Store;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::{info, warn};

/// Crop Steering: irrigation controller and dashboard for Home Assistant
#[derive(Parser)]
#[command(name = "crop-steering", version)]
struct Cli {
    /// SQLite database [default: data/crop-steering.db, or data/demo.db with --demo]
    #[arg(long, env = "CROP_STEERING_DB", global = true)]
    db: Option<PathBuf>,

    #[command(flatten)]
    serve: Serve,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Args)]
struct Serve {
    /// Address to listen on. Anything but loopback needs --token
    #[arg(long, env = "CROP_STEERING_HOST", default_value = "127.0.0.1")]
    host: IpAddr,

    #[arg(short, long, env = "CROP_STEERING_PORT", default_value_t = 8080)]
    port: u16,

    /// Access token for the dashboard and API, 16 characters or more
    #[arg(long, env = "CROP_STEERING_TOKEN", hide_env_values = true)]
    token: Option<String>,

    #[command(flatten)]
    ha: Ha,

    /// Run the built-in demo: made-up rooms, no real equipment
    #[arg(long, env = "CROP_STEERING_DEMO", conflicts_with = "ha_url")]
    demo: bool,

    /// Decide and log, but never switch anything, whatever a room is set to
    #[arg(long, env = "CROP_STEERING_SHADOW")]
    shadow: bool,
}

#[derive(Args, Default)]
struct Ha {
    /// Home Assistant's address, like http://192.0.2.10:8123
    #[arg(long = "url", visible_alias = "ha-url", env = "HA_URL", id = "ha_url")]
    url: Option<String>,

    /// Home Assistant long-lived access token. The environment is safer: arguments can be seen
    #[arg(
        long = "ha-token",
        id = "ha_token",
        env = "HA_TOKEN",
        hide_env_values = true
    )]
    token: Option<String>,

    /// File holding the Home Assistant token
    #[arg(long = "ha-token-file", env = "HA_TOKEN_FILE")]
    token_file: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Build a room from the Python system's own entities. Reads Home Assistant, changes nothing there
    ImportPython {
        #[command(flatten)]
        ha: Ha,
        /// The room's id, needed when the Python system has several
        #[arg(long)]
        room: Option<String>,
        /// A copy of the Python add-on's options.json
        #[arg(long)]
        options: Option<PathBuf>,
        /// Save the room. Without it the import is only shown
        #[arg(long)]
        write: bool,
        /// Replace a room imported before
        #[arg(long)]
        replace: bool,
        /// Save a room with something missing. It stays switched off
        #[arg(long)]
        incomplete: bool,
    },
    /// Lay this controller's decisions beside what the Python controller did
    Compare {
        #[command(flatten)]
        ha: Ha,
        #[arg(long)]
        room: String,
        #[arg(long, default_value_t = 24, value_parser = clap::value_parser!(i64).range(1..=744))]
        hours: i64,
        /// How far apart two shots may be and still count as the same
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(i64).range(1..=120))]
        tolerance_min: i64,
    },
    /// Exit 0 when the server on this machine answers
    Healthcheck,
}

impl Ha {
    fn source(self) -> Result<HaSource> {
        let token = match (self.token, self.token_file) {
            (Some(t), _) if !t.trim().is_empty() => Some(t),
            (_, Some(path)) => Some(
                std::fs::read_to_string(&path)
                    .with_context(|| format!("read the token file {}", path.display()))?,
            ),
            _ => None,
        };
        Ok(HaSource {
            url: self.url,
            token,
            supervisor_token: std::env::var("SUPERVISOR_TOKEN").ok(),
        })
    }

    /// For the one-off commands, which have nothing to do without Home Assistant.
    fn client(self, store: Option<&Store>) -> Result<HomeAssistantClient> {
        let source = self.source()?;
        let saved = |f: &dyn Fn(&Store) -> Option<String>| store.and_then(f);
        let token = source
            .token
            .or_else(|| saved(&|s| s.get_ha_token().ok().flatten()));
        match (source.url, token, source.supervisor_token) {
            (None, None, Some(t)) => HomeAssistantClient::supervisor(t),
            (Some(url), Some(token), _) => HomeAssistantClient::new(url, token.trim()),
            (None, Some(token), _) => {
                let url = saved(&|s| Some(s.get_settings().ok()?.ha_url))
                    .context("give Home Assistant's address with --url")?;
                HomeAssistantClient::new(url, token.trim())
            }
            _ => bail!("give the Home Assistant token in HA_TOKEN or with --ha-token-file"),
        }
    }
}

/// Docker and the add-on give a minute before they kill the process.
const CLOSE_LIMIT: Duration = Duration::from_secs(50);

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    let live_db = cli
        .db
        .clone()
        .unwrap_or_else(|| "data/crop-steering.db".into());
    match cli.command {
        None => {
            let db = cli.db.unwrap_or_else(|| {
                if cli.serve.demo {
                    "data/demo.db".into()
                } else {
                    live_db
                }
            });
            serve(cli.serve, db).await
        }
        Some(Command::Healthcheck) => healthcheck(cli.serve.port).await,
        Some(Command::Compare {
            ha,
            room,
            hours,
            tolerance_min,
        }) => {
            if !live_db.exists() {
                bail!("there is no database at {}", live_db.display());
            }
            let store = Store::open(&live_db)?;
            let client = ha.client(Some(&store))?;
            print!(
                "{}",
                compare::run(&store, &client, &room, hours, tolerance_min).await?
            );
            Ok(())
        }
        Some(Command::ImportPython {
            ha,
            room,
            options,
            write,
            replace,
            incomplete,
        }) => {
            let options = options
                .map(|path| -> Result<serde_json::Value> {
                    let text = std::fs::read_to_string(&path)
                        .with_context(|| format!("read {}", path.display()))?;
                    serde_json::from_str(&text)
                        .with_context(|| format!("{} is not JSON", path.display()))
                })
                .transpose()?;
            let saved = live_db
                .exists()
                .then(|| Store::open(&live_db))
                .transpose()?;
            let client = ha.client(saved.as_ref())?;
            let states = client.all_states_raw().await?;
            let config = client.config().await?;
            let zone = config
                .get("time_zone")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let plan = import::plan(&states, zone, room.as_deref(), options.as_ref())?;
            print!("{plan}");
            if write {
                let store = Store::open(&live_db)?;
                crop_steering_server::start::claim_database(&store, false)?;
                import::write(&store, &plan, replace, incomplete)?;
                println!(
                    "\nSaved in {}: {} is in shadow with watering off.",
                    live_db.display(),
                    plan.room.name
                );
            } else {
                println!("\nNothing was saved. Run it again with --write to save this room.");
            }
            Ok(())
        }
    }
}

async fn serve(args: Serve, db: PathBuf) -> Result<()> {
    let store = Store::open(&db).with_context(|| format!("open the database {}", db.display()))?;
    let source = args.ha.source()?;
    let ingress = source
        .supervisor_token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty());
    let auth = Auth::new(
        args.token.clone(),
        args.host.is_loopback(),
        ingress,
        args.demo,
    );
    if args
        .token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty() && t.trim().len() < MIN_TOKEN)
    {
        warn!("CROP_STEERING_TOKEN is shorter than {MIN_TOKEN} characters and is not used");
    }
    if auth.is_locked() {
        // Growing goes on: only the dashboard is shut.
        warn!(
            "Listening on the network with no access token: the API refuses every request. Set CROP_STEERING_TOKEN"
        );
    }

    let started = backend(&store, args.demo, args.shadow, source)?;
    let controller = Controller::new(store, started.backend);
    let addr = SocketAddr::new(args.host, args.port);
    // Before the loop starts: a second copy on this port must not water too.
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("listen on {addr}"))?;
    shutdown::resume(&controller.store)?;
    controller.clone().spawn();

    info!("Crop Steering dashboard at http://{addr}");
    let service = app(
        AppState {
            controller: controller.clone(),
            client: started.client,
        },
        auth,
    )
    .into_make_service_with_connect_info::<SocketAddr>();
    let mut stop = Box::pin(stop_signal());
    tokio::select! {
        r = axum::serve(listener, service) => r?,
        () = &mut stop => {}
    }
    info!("Stopping");
    match tokio::time::timeout(CLOSE_LIMIT, shutdown::close_down(&controller)).await {
        Ok(done) => done?,
        Err(_) => bail!("not everything was proven closed before the time was up"),
    }
    Ok(())
}

async fn stop_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = term => {}
    }
}

async fn healthcheck(port: u16) -> Result<()> {
    let ask = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        s.write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .await?;
        let mut answer = String::new();
        s.read_to_string(&mut answer).await?;
        anyhow::Ok(answer)
    };
    let answer = tokio::time::timeout(Duration::from_secs(10), ask).await??;
    if !answer.starts_with("HTTP/1.1 200") {
        bail!("unhealthy: {}", answer.lines().next().unwrap_or(""));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_is_sound() {
        Cli::command().debug_assert();
    }

    #[test]
    fn nothing_but_the_flag_starts_the_demo_and_shadow_reads_plain_words() {
        let cli = Cli::parse_from(["crop-steering"]);
        assert!(!cli.serve.demo);
        assert!(cli.serve.host.is_loopback());
        assert!(Cli::parse_from(["crop-steering", "--shadow"]).serve.shadow);
        assert!(
            Cli::try_parse_from(["crop-steering", "--demo", "--url", "http://127.0.0.1:1"])
                .is_err()
        );
    }
}
