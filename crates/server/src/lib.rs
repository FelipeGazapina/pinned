pub mod box_exit;
pub mod box_gate;
pub mod boxes;
pub mod bunny;
pub mod db;
pub mod dev;
pub mod global_settings;
pub mod heap;
pub mod http;
pub mod hub;
pub mod mcp;
pub mod oauth;
pub mod observability;
pub mod orchestrator_events;
pub mod relay;
pub mod reports;
pub mod remote;
pub mod scheduler;
pub mod self_update;
mod store_writes;
pub mod sync_limits;
pub mod traffic;
pub mod surface;
pub mod teams;
pub mod telemetry;
pub mod watchdog;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

pub struct Config {
    pub db: String,
    pub listen: String,
    pub ui: PathBuf,
    /// Where `pinned-server-<target>` binaries for the install script live.
    pub downloads: PathBuf,
    /// The URL machines and browsers reach the hub at; `http://<listen address>` without one.
    pub public_url: Option<String>,
    /// The key the integrations' secrets are sealed with in Postgres, created on first start.
    pub key_file: PathBuf,
    /// Who may create an account.
    pub signup: pinned_core::account::Signup,
    /// Upstash's Box API; tests pass a fake.
    pub box_api: Arc<dyn boxes::BoxApi>,
    pub box_policy: boxes::Policy,
    /// Every team's call timings and default bot limits.
    pub team_policy: pinned_core::teams::TeamPolicy,
    /// `hub --dev`'s time scale, or `Dev::OFF`. Timers the dev mode shortens go through `Dev::scale`.
    pub dev: dev::Dev,
    /// Convex, which the hub reads for sessions with the keys it keeps; tests replay fixtures.
    pub convex_http: Arc<dyn pinned_core::convex::client::Http>,
    /// A second Postgres for what users share to improve the app; without it the hub keeps none.
    pub learning_db: Option<String>,
    /// Which proxy's client address the hub believes, and how many accounts it takes.
    pub access: http::Access,
    /// Where the hub files the issues users report from the app; without it reporting is not available.
    pub reports: Option<reports::Config>,
    /// The PostHog project that hears how pinned itself is used; without it the hub sends nothing and
    /// asks no app to measure.
    pub telemetry: Option<telemetry::Config>,
    /// What synced projects may take on the hub (`sync_limits::from_env`).
    pub sync_limits: sync_limits::SyncLimits,
    /// How long a socket may stay silent before the hub drops it: `http::SILENT`, which tests shorten.
    pub silent: std::time::Duration,
}

/// How long the hub gives sockets to close once it is told to stop, before it drops them.
pub const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(3);
/// How long a stopping hub waits for every account's waiting store and keys to be written, after
/// its sockets closed (`hub::Hub::flush_writes`).
pub const FLUSH_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

pub struct Running {
    pub hub: Arc<hub::Hub>,
    pub addr: SocketAddr,
    pub server: tokio::task::JoinHandle<()>,
}

/// Connects to Postgres, starts every account's connectors and serves until the task ends.
pub async fn start(config: Config) -> Result<Running, String> {
    // Before the hub listens, so no sign in pays for it.
    http::warm_up().await;
    let db = db::Db::connect(&config.db, db::Sealer::load(&config.key_file)?).await?.limit_sync(config.sync_limits);
    let learning = match &config.learning_db {
        Some(url) => Some(db::Learning::connect(url).await?),
        None => None,
    };
    let listener = http::Hearing(tokio::net::TcpListener::bind(&config.listen).await.map_err(|e| format!("could not listen on {}: {e}", config.listen))?);
    let addr = listener.0.local_addr().map_err(|e| e.to_string())?;
    let public_url = config.public_url.unwrap_or_else(|| format!("http://{addr}"));
    let polling = config.reports.clone();
    let hub = hub::Hub::new(db, public_url, config.signup, config.box_api, config.box_policy, config.team_policy, config.convex_http, config.reports, config.telemetry, config.dev).await?;
    // Only where reporting is available: no token, or a table that could not be readied, nothing to ask GitHub.
    if let Some(reports) = polling.filter(|_| hub.reports.available()) {
        reports::poller::spawn(&hub, reports);
    }
    surface::finish_interrupted(&hub).await?;
    // Again once a decision the hub before this one ran can no longer be running.
    let later = hub.clone();
    tokio::spawn(async move {
        tokio::time::sleep(surface::DECIDING_AT_MOST).await;
        if let Err(e) = surface::finish_interrupted(&later).await {
            eprintln!("pinned-server: could not finish the confirmations a stopped hub left: {e}");
        }
    });
    hub::copies::hold_after_absence(&hub).await?;
    let beating = hub.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            every.tick().await;
            if let Err(e) = beating.db.beat().await {
                eprintln!("pinned-server: could not record the hub's beat: {e}");
            }
        }
    });
    hub.watch_all().await?;
    teams::spawn_tick(&hub);
    scheduler::spawn(&hub);
    orchestrator_events::spawn(&hub);
    // Counts of what the hub holds, so memory that grows can be told apart by cause.
    let census = Arc::downgrade(&hub);
    tokio::spawn(async move {
        // PINNED_CENSUS_SECS shortens it for a local run.
        let every_secs = std::env::var("PINNED_CENSUS_SECS").ok().and_then(|s| s.parse().ok()).filter(|&secs| secs > 0).unwrap_or(hub::CENSUS_EVERY.as_secs());
        let mut every = tokio::time::interval(std::time::Duration::from_secs(every_secs));
        every.tick().await;
        loop {
            every.tick().await;
            let Some(hub) = census.upgrade() else { break };
            eprintln!("{}", hub.census());
            for line in hub.census_accounts() {
                eprintln!("{line}");
            }
            for line in hub.db.sync_census().await {
                eprintln!("{line}");
            }
        }
    });
    let app = http::router(hub.clone(), config.ui, config.downloads, learning, config.access, config.silent).into_make_service_with_connect_info::<http::Peer>();
    // `going_away` closes every socket with a close frame, which lets the graceful stop finish. A
    // socket that doesn't answer is dropped after the grace period.
    let (mut stopping, mut forced) = (hub.watch_going_away(), hub.watch_going_away());
    let serving = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = stopping.wait_for(|away| *away).await;
    });
    let server = tokio::spawn(async move {
        tokio::select! {
            served = serving => if let Err(e) = served {
                eprintln!("pinned-server: the hub stopped: {e}");
            },
            _ = async {
                let _ = forced.wait_for(|away| *away).await;
                tokio::time::sleep(SHUTDOWN_GRACE).await;
            } => eprintln!("pinned-server: dropped the connections that did not close within {}s", SHUTDOWN_GRACE.as_secs()),
        }
    });
    eprintln!("pinned-server: hub listening on {addr} as {}", hub.public_url);
    Ok(Running { hub, addr, server })
}
