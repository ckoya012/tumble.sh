//! GitHub README collection for knowledge-base ingestion.
#![forbid(unsafe_code)]

mod backfill;
mod collect;
mod download;
mod publication_records;
mod publish;
mod records;

use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tumble_operator_io::{operator_environment, operator_path};

type OpsResult<T> = tumble_operator_io::OpsResult<T>;

#[derive(Parser)]
#[command(about = "Collect public GitHub READMEs for knowledge-base ingestion")]
struct Cli {
    /// Repository/configuration root; relative state paths resolve beneath it.
    #[arg(long, default_value = ".", global = true)]
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Collect trending repositories and publish to knowledge base
    Trending {
        /// Private runtime KB configuration.
        #[arg(long)]
        kb_config: Option<PathBuf>,
        #[command(flatten)]
        args: collect::GithubArgs,
    },
    /// Backfill repositories above a star threshold via the search API, into an existing target.
    /// Fetches READMEs, embeds them through OpenAI batches, and publishes to Turbopuffer.
    /// Credentials come from the environment or `<root>/.env`: GITHUB_TOKEN, plus DATABASE_URL,
    /// OPENAI_API_KEY and TURBOPUFFER_API_KEY unless --dry-run. Vectors come from OpenAI batches;
    /// the run waits up to 30 minutes for them and a later run publishes what is still open.
    Backfill {
        /// Knowledge base configuration file; falls back to KB_CONFIG_PATH.
        #[arg(long)]
        kb_config: Option<PathBuf>,

        /// Knowledge base ID in the config
        #[arg(long, default_value = "github_trending")]
        kb: String,

        /// Provisioned target to publish into. Use the trending target (for example
        /// github-te3small-256-v1) so backfilled READMEs are searched with trending ones.
        #[arg(long)]
        target_id: String,

        /// Directory for checkpoints
        #[arg(long, default_value = "tmp/github-backfill")]
        directory: PathBuf,

        /// Maximum repos to process (discover + fetch + embed + publish)
        #[arg(long, default_value_t = 100)]
        max_repos: u32,

        /// Start from this date (repo creation). Accepts: 2024, 2024-06, or 2024-06-15
        #[arg(long)]
        from_date: Option<String>,

        /// Stop after this date (repo creation). Accepts: 2024, 2024-06, or 2024-06-15
        #[arg(long)]
        to_date: Option<String>,

        /// Minimum stars threshold
        #[arg(long, default_value_t = 600)]
        min_stars: u32,

        /// Search only and print what would be processed; writes no checkpoint and does not
        /// fetch, embed or publish.
        #[arg(long)]
        dry_run: bool,

        /// How missing vectors are embedded: `batch` (OpenAI Batch API, the default and the
        /// intended mode for backfills) or `sync` (synchronous endpoint).
        #[arg(long, value_enum, default_value_t = publish::Embeddings::Batch)]
        embeddings: publish::Embeddings,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let result = run(cli).await;
    if let Err(error) = result {
        eprintln!("GitHub collection failed: {error}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> OpsResult<()> {
    let root = cli.root.canonicalize()?;

    match cli.command {
        Command::Trending { kb_config, args } => {
            let settings = operator_environment(&root, &["KB_CONFIG_PATH"])?;
            let configured_path =
                kb_config.or_else(|| settings.get("KB_CONFIG_PATH").map(PathBuf::from));
            let configured_path = configured_path.map(|path| operator_path(&root, &path));
            collect::run_github_collection(&root, configured_path.as_deref(), args).await
        }
        Command::Backfill {
            kb_config,
            kb,
            target_id,
            directory,
            max_repos,
            from_date,
            to_date,
            min_stars,
            dry_run,
            embeddings,
        } => {
            let env = operator_environment(
                &root,
                &[
                    "GITHUB_TOKEN",
                    "DATABASE_URL",
                    "OPENAI_API_KEY",
                    "TURBOPUFFER_API_KEY",
                    "KB_CONFIG_PATH",
                ],
            )?;

            let require = |name: &str| -> OpsResult<String> {
                env.get(name)
                    .filter(|v| !v.is_empty())
                    .cloned()
                    .ok_or_else(|| format!("{name} required in .env").into())
            };

            let directory = operator_path(&root, &directory);
            let kb_config_path = kb_config
                .or_else(|| env.get("KB_CONFIG_PATH").map(PathBuf::from))
                .ok_or("--kb-config or KB_CONFIG_PATH required")?;
            let kb_config = operator_path(&root, &kb_config_path);

            // A dry run only searches GitHub, so it needs no database or provider credentials.
            let publication = if dry_run {
                None
            } else {
                Some(backfill::PublicationCredentials {
                    database_url: require("DATABASE_URL")?,
                    openai_key: require("OPENAI_API_KEY")?,
                    turbopuffer_key: require("TURBOPUFFER_API_KEY")?,
                })
            };

            backfill::run_backfill(backfill::BackfillOptions {
                root: root.clone(),
                directory,
                token: require("GITHUB_TOKEN")?,
                max_repos,
                from_date,
                to_date,
                min_stars,
                kb_config,
                kb_id: kb,
                target_id,
                publication,
                embeddings,
            })
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn embeddings_default_to_batch_and_sync_is_opt_in() {
        let trending = |extra: &[&str]| {
            let args = [
                &["github-collection", "trending", "--target-id", "t"],
                extra,
            ]
            .concat();
            match Cli::try_parse_from(args).map(|cli| cli.command) {
                Ok(Command::Trending { args, .. }) => Ok(args.embeddings()),
                Ok(_) => panic!("trending expected"),
                Err(error) => Err(error),
            }
        };
        assert_eq!(trending(&[]).unwrap(), publish::Embeddings::Batch);
        assert_eq!(
            trending(&["--embeddings", "sync"]).unwrap(),
            publish::Embeddings::Sync
        );
        assert!(trending(&["--embeddings", "later"]).is_err());
        let backfill = Cli::try_parse_from(["github-collection", "backfill", "--target-id", "t"])
            .unwrap()
            .command;
        assert!(matches!(
            backfill,
            Command::Backfill {
                embeddings: publish::Embeddings::Batch,
                ..
            }
        ));
    }
}
