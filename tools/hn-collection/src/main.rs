mod article;
mod hn;
mod http;
mod ingestion_admin;
use tumble_ingestion_session as ingestion_session;
mod postgres_ingest;

use chrono::{DateTime, Utc};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Parser, Debug)]
#[command(about = "Collect Hacker News threads into a knowledge base, and maintain its targets")]
struct Cli {
    /// Repository/configuration root; relative paths and `.env` resolve beneath it.
    #[arg(long, default_value = ".", global = true)]
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Ingest new stories and updated threads since the last run, then exit when caught up.
    /// Builds threads and embeds their missing vectors: as OpenAI batches that a later run
    /// publishes (`--embeddings batch`, the default), or synchronously with publication in this
    /// run (`--embeddings sync`). Finished batches from earlier runs are always collected and
    /// published. Credentials: DATABASE_URL,
    /// the OpenAI and Turbopuffer keys named in the KB configuration and the embedding model
    /// variable, from the environment or `<root>/.env`.
    Incremental {
        #[command(flatten)]
        target: hn::TargetArgs,
        /// Item IDs per window. Each window is resolved, fetched and built before the next one
        /// starts, so queued work depends on this number and not on the backlog.
        #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=100_000))]
        batch_size: u32,
        /// Print the planned work from the stored cursors; no writes, lease or provider calls.
        #[arg(long)]
        dry_run: bool,
        /// How missing vectors are embedded: `batch` (OpenAI Batch API, the default) or `sync`
        /// (synchronous endpoint, published in the same run).
        #[arg(long, value_enum, default_value_t = hn::Embeddings::Batch)]
        embeddings: hn::Embeddings,
    },
    /// Ingest history from the starting item ID down to item 1. Resumable; exits immediately
    /// once history is complete. Embeds and publishes through OpenAI batches like incremental,
    /// and pauses discovery while 10,000 built threads wait for vectors.
    Backfill {
        #[command(flatten)]
        target: hn::TargetArgs,
        /// Item IDs per window. Each window is resolved, fetched and built before the next one
        /// starts, so queued work depends on this number and not on the backlog.
        #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=100_000))]
        batch_size: u32,
        /// Stop gracefully at this RFC 3339 time, e.g. 2026-01-01T10:55:00Z. The next run
        /// continues from the saved cursor. Without it, backfill runs until history is complete.
        #[arg(long, value_parser = parse_stop_at)]
        stop_at: Option<DateTime<Utc>>,
        /// Print the planned work from the stored cursors; no writes, lease or provider calls.
        #[arg(long)]
        dry_run: bool,
        /// How missing vectors are embedded: `batch` (OpenAI Batch API, the default) or `sync`
        /// (synchronous endpoint, published in the same run).
        #[arg(long, value_enum, default_value_t = hn::Embeddings::Batch)]
        embeddings: hn::Embeddings,
    },
    /// Read-only progress report: cursors, thread and job counts, pause state.
    Report {
        #[command(flatten)]
        target: hn::TargetArgs,
    },
    /// Audited paused-target recovery; status is read-only, mutations require explicit confirmation.
    IngestionAdmin {
        #[command(flatten)]
        options: ingestion_admin::RecoveryOptions,
    },
    /// Finite supplied-chunk ingestion using an approved PostgreSQL target and shared providers.
    #[command(name = "ingest", visible_alias = "postgres-ingest")]
    PostgresIngest {
        #[command(flatten)]
        options: postgres_ingest::PostgresIngestOptions,
    },
}

fn parse_stop_at(value: &str) -> Result<DateTime<Utc>, String> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|_| format!("invalid time {value:?}; use RFC 3339, e.g. 2026-01-01T10:55:00Z"))
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let cli = Cli::parse();
    match cli.command {
        Command::Incremental {
            target,
            batch_size,
            dry_run,
            embeddings,
        } => {
            hn::run(
                &cli.root.canonicalize()?,
                target,
                hn::Mode::Incremental,
                batch_size,
                None,
                dry_run,
                embeddings,
            )
            .await
        }
        Command::Backfill {
            target,
            batch_size,
            stop_at,
            dry_run,
            embeddings,
        } => {
            hn::run(
                &cli.root.canonicalize()?,
                target,
                hn::Mode::Backfill,
                batch_size,
                stop_at,
                dry_run,
                embeddings,
            )
            .await
        }
        Command::Report { target } => hn::report(&cli.root.canonicalize()?, target).await,
        Command::IngestionAdmin { options } => ingestion_admin::run(options).await,
        Command::PostgresIngest { options } => postgres_ingest::run(options).await,
    }
}

#[cfg(test)]
#[path = "tests/main.rs"]
mod tests;
