//! Production operator commands; no schedule is installed by this executable.
#![forbid(unsafe_code)]
mod db_update;
mod latency_summary;
mod operator_io;
mod production_monitor;
mod provision_target;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

type OpsResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(about = "Production monitoring and offline utilities")]
struct OperatorCli {
    /// Repository/configuration root; relative state paths resolve beneath it.
    #[arg(long, default_value = ".", global = true)]
    root: PathBuf,
    /// Private runtime KB configuration; does not activate the new backends.
    #[arg(long, global = true)]
    kb_config: Option<PathBuf>,
    /// Copy actual Turbopuffer data into a local PostgreSQL/pgvector snapshot.
    #[arg(long)]
    db_update: bool,
    /// Permit replacing local active snapshot pointers; never drops application/ingestion data.
    #[arg(long, requires = "db_update")]
    confirm_local_db: bool,
    #[command(subcommand)]
    command: Option<OperatorCommand>,
}
#[derive(Subcommand)]
enum OperatorCommand {
    /// Validate runtime KB configuration offline and print only public display metadata.
    ValidateConfig,
    /// Offline numeric p50/p95 report from sanitized timing logs.
    LatencySummary(latency_summary::LatencySummaryArgs),
    /// Register an ingestion target (and the HN handoff marker). Dry run unless --execute.
    ProvisionTarget(provision_target::ProvisionTargetArgs),
    /// Poll protected API health and optional watchdog status; optionally send alerts.
    Monitor(production_monitor::MonitorArgs),
}
#[tokio::main]
async fn main() {
    let cli = OperatorCli::parse();
    let result = async {
        if cli.db_update && cli.command.is_some() {
            return Err("db_update_cannot_be_combined_with_another_command".into());
        }
        // Local utilities never load .env, KB configuration, credentials or provider clients.
        let command = match cli.command {
            Some(OperatorCommand::LatencySummary(args)) => {
                return latency_summary::summarize_latency(&cli.root.canonicalize()?, args);
            }
            command => command,
        };
        let root = cli.root.canonicalize()?;
        let settings = operator_io::operator_environment(&root, &["KB_CONFIG_PATH"])?;
        let configured_path = cli
            .kb_config
            .or_else(|| settings.get("KB_CONFIG_PATH").map(PathBuf::from));
        let configured_path = configured_path.map(|path| operator_io::operator_path(&root, &path));
        if cli.db_update {
            return db_update::update_local_database(
                &root,
                configured_path.as_deref(),
                cli.confirm_local_db,
            )
            .await;
        }
        let command = command.ok_or("Provide a command or --db-update")?;
        let catalog = tumble_catalog::KnowledgeCatalog::load_catalog_with_env(
            configured_path.as_deref(),
            &tumble_operator_io::operator_lookup(&root),
        )?;
        match command {
            OperatorCommand::LatencySummary(_) => {
                unreachable!("local utilities dispatched before configuration")
            }
            OperatorCommand::ValidateConfig => {
                if catalog.platform_config().is_none() {
                    return Err(
                        "Provide --kb-config or KB_CONFIG_PATH to validate the new platform file"
                            .into(),
                    );
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&catalog.public_sources())?
                );
                Ok(())
            }
            OperatorCommand::ProvisionTarget(args) => {
                provision_target::provision_target(&root, configured_path.as_deref(), args).await
            }
            OperatorCommand::Monitor(args) => {
                production_monitor::run_production_monitor(&root, args).await
            }
        }
    }
    .await;
    if let Err(error) = result {
        // All HTTP boundaries map failures to static codes; never print request objects/bodies.
        eprintln!("Production operator failed: {error}");
        std::process::exit(1);
    }
}
