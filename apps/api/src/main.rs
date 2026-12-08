//! Starts the API server or prints a usage report.
//! Server shutdown cancels background work and waits within one shared deadline.

use std::{env, error::Error, future::IntoFuture, time::Duration};

use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;
use tumble_api::{AppState, Limits, app_with_static_dir, db, roadmap::validate_roadmap_catalog};
use tumble_provider::LlmClient;

const DATABASE_POOL_CONNECTIONS: u32 = 10;
const DATABASE_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(10);
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(30);
const DEFAULT_SHUTDOWN_TIMEOUT_SECONDS: u64 = 15;

/// Selects startup behavior without connecting to the database or reading server settings.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Serve,
    UsageReport { hours: i64 },
}

/// Rejects unsupported arguments before database connections or migrations can occur.
fn parse_command(args: &[String]) -> Result<Command, &'static str> {
    match args {
        [] => Ok(Command::Serve),
        [flag] if flag == "--usage-report" => Ok(Command::UsageReport { hours: 24 }),
        [flag, option, hours] if flag == "--usage-report" && option == "--hours" => {
            let hours = hours
                .parse::<i64>()
                .ok()
                .filter(|hours| (1..=87600).contains(hours))
                .ok_or("Usage hours must be 1..87600")?;
            Ok(Command::UsageReport { hours })
        }
        _ => Err("Usage: tumble-api [--usage-report [--hours N]]"),
    }
}

/// Builds the asynchronous application runtime and runs the selected command.
fn main() -> Result<(), Box<dyn Error>> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run())
}

/// Opens the shared connection pool and applies migrations for either valid command.
async fn connect_database() -> Result<PgPool, Box<dyn Error>> {
    let database_url = env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is required")?;
    let pool = PgPoolOptions::new()
        .max_connections(DATABASE_POOL_CONNECTIONS)
        .acquire_timeout(DATABASE_ACQUIRE_TIMEOUT)
        .connect(&database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

/// Runs the chosen command; usage reports do not depend on server generation/tree limits.
async fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let command = parse_command(&args)?;
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "tumble=info,tower_http=info".into()),
        )
        .compact()
        .init();

    if let Command::UsageReport { hours } = command {
        let pool = connect_database().await?;
        let since = chrono::Utc::now() - chrono::Duration::hours(hours);
        println!(
            "{}",
            serde_json::to_string_pretty(
                &tumble_provider::usage::report(&pool, None, None, since).await?
            )?
        );
        return Ok(());
    }

    // Validate private runtime configuration before opening a database or applying migrations.
    let catalog = tumble_catalog::runtime_catalog()?.clone();
    validate_roadmap_catalog()?;
    let limits = Limits::from_env()?;
    let pool = connect_database().await?;
    // Recover expired leases before serving requests. Zero retention keeps old chats;
    // a positive value also permits maintenance to delete inactive chats.
    let retention_days = tumble_api::setting("RETENTION_DAYS", 0_u32);
    db::maintenance(&pool, retention_days)
        .await
        .map_err(|error| format!("recovery failed: {error:?}"))?;

    let address = env::var("API_ADDR").unwrap_or_else(|_| "127.0.0.1:3001".into());
    let static_dir = env::var("STATIC_DIR").unwrap_or_else(|_| "apps/web/dist".into());
    let state = AppState::new(pool.clone(), LlmClient::from_env(), limits, catalog);
    let listener = TcpListener::bind(&address).await?;
    info!(address = %listener.local_addr()?, static_dir, "application listening");

    // Start background work only after binding succeeds, and keep its handle for shutdown.
    // Pool and state clones share connections and cancellation, not separate servers.
    let lifecycle = state.clone();
    let mut maintenance = tokio::spawn(maintain_database(pool, retention_days, state.clone()));
    let draining = state.clone();
    let server = axum::serve(
        listener,
        app_with_static_dir(state, static_dir)
            // Creation limits use the connected peer, not a client-supplied address header.
            .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move { draining.wait_for_shutdown().await })
    .into_future();
    tokio::pin!(server);
    let finished = tokio::select! {
        result = &mut server => Some(result),
        _ = shutdown() => None,
    };

    // Cleanup runs even if serving failed. HTTP draining and maintenance share one budget.
    lifecycle.begin_shutdown();
    let seconds = tumble_api::setting("SHUTDOWN_TIMEOUT_SECONDS", DEFAULT_SHUTDOWN_TIMEOUT_SECONDS);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    info!(
        seconds,
        "shutdown: cancelling background work and draining HTTP connections"
    );
    let result = match finished {
        Some(result) => result,
        None => match tokio::time::timeout_at(deadline, &mut server).await {
            Ok(result) => result,
            Err(_) => {
                tracing::warn!(
                    seconds,
                    "shutdown drain deadline reached; remaining leases will expire"
                );
                Ok(())
            }
        },
    };
    match tokio::time::timeout_at(deadline, &mut maintenance).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::error!(%error, "maintenance task failed"),
        Err(_) => {
            tracing::warn!(seconds, "shutdown deadline reached; cancelling maintenance");
            maintenance.abort();
            let _ = maintenance.await;
        }
    }
    result?;
    Ok(())
}

/// Waits 30 seconds after startup, then repeats maintenance until shutdown is requested.
async fn maintain_database(pool: PgPool, retention_days: u32, state: AppState) {
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + MAINTENANCE_INTERVAL,
        MAINTENANCE_INTERVAL,
    );
    // Slow passes should not cause a burst of catch-up database work.
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = state.wait_for_shutdown() => break,
            _ = timer.tick() => {}
        }
        // Let a running pass finish; the caller aborts it if the shutdown deadline expires.
        if let Err(error) = db::maintenance(&pool, retention_days).await {
            tracing::error!(?error, "maintenance failed");
        }
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("SIGTERM handler");
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
#[path = "tests/main.rs"]
mod tests;
