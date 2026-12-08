//! Explicit operator recovery entry point; no provider clients are constructed.
use crate::{Error, ingestion_session::IngestionContext};
use clap::{Args, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, ValueEnum)]
enum RecoveryProfile {
    Hn,
    Supplied,
}
#[derive(Args, Debug)]
pub struct RecoveryOptions {
    #[arg(long)]
    config: PathBuf,
    #[arg(long)]
    kb: String,
    #[arg(long)]
    target_id: String,
    #[arg(long, value_enum, default_value = "hn")]
    profile: RecoveryProfile,
    #[arg(long)]
    env_file: Option<PathBuf>,
    #[command(subcommand)]
    action: RecoveryAction,
}
#[derive(Args, Debug)]
struct ReviewConfirmation {
    #[arg(long)]
    expected_epoch: i64,
    /// Opaque ticket/receipt identifier. Never include credentials or provider response bodies.
    #[arg(long)]
    evidence_ref: String,
    #[arg(long)]
    execute: bool,
    #[arg(long)]
    acknowledge_review: bool,
}
#[derive(Subcommand, Debug)]
enum RecoveryAction {
    Status,
    Pause {
        #[command(flatten)]
        review: ReviewConfirmation,
    },
    Resume {
        #[command(flatten)]
        review: ReviewConfirmation,
    },
    ConfirmPublication {
        #[command(flatten)]
        review: ReviewConfirmation,
        #[arg(long)]
        publication_id: uuid::Uuid,
        #[arg(long)]
        confirm_remote_revision: bool,
    },
    ApproveEmbedding {
        #[command(flatten)]
        review: ReviewConfirmation,
        #[arg(long)]
        embedding_key: String,
        #[arg(long)]
        confirm_moderation_review: bool,
    },
    /// Retry threads skipped for their source data (see `blocked_jobs` in the report).
    /// Needs no active worker; the target does not have to be paused.
    RequeueBlocked {
        #[command(flatten)]
        review: ReviewConfirmation,
        /// Only threads blocked with this code, e.g. thread_too_large.
        #[arg(long)]
        code: Option<String>,
    },
}
pub async fn run(options: RecoveryOptions) -> Result<(), Error> {
    let review = match &options.action {
        RecoveryAction::Status => None,
        RecoveryAction::Pause { review }
        | RecoveryAction::Resume { review }
        | RecoveryAction::ConfirmPublication { review, .. }
        | RecoveryAction::ApproveEmbedding { review, .. }
        | RecoveryAction::RequeueBlocked { review, .. } => Some(review),
    };
    if review.is_some_and(|review| !review.execute || !review.acknowledge_review) {
        return Err(
            "Recovery mutation requires --execute and --acknowledge-review; no connection opened"
                .into(),
        );
    }
    match &options.action {
        RecoveryAction::ConfirmPublication {
            confirm_remote_revision: false,
            ..
        } => return Err(
            "Confirm the exact complete remote revision first; no automatic verification or resend"
                .into(),
        ),
        RecoveryAction::ApproveEmbedding {
            confirm_moderation_review: false,
            ..
        } => {
            return Err(
                "Explicit moderation review is required; source text will not be rewritten".into(),
            );
        }
        _ => {}
    }
    if let Some(path) = &options.env_file {
        dotenvy::from_path(path)
            .map_err(|_| "Recovery environment file invalid; values redacted")?;
    }
    let (entrypoint, layout) = match options.profile {
        RecoveryProfile::Hn => crate::hn::profile(),
        RecoveryProfile::Supplied => crate::postgres_ingest::profile(),
    };
    let context = IngestionContext::open(
        &options.config,
        &options.kb,
        &options.target_id,
        entrypoint,
        layout,
    )
    .await?;
    let result = async {
        match options.action {
            RecoveryAction::Status => println!(
                "{}",
                serde_json::to_string_pretty(
                    &context.store.recovery_status(&context.target).await?
                )?
            ),
            RecoveryAction::Pause { review } => {
                context
                    .store
                    .pause_inactive_target(
                        &context.target,
                        review.expected_epoch,
                        &review.evidence_ref,
                    )
                    .await?
            }
            RecoveryAction::Resume { review } => {
                context
                    .store
                    .resume_reviewed_target(
                        &context.target,
                        review.expected_epoch,
                        &review.evidence_ref,
                    )
                    .await?
            }
            RecoveryAction::ConfirmPublication {
                review,
                publication_id,
                ..
            } => {
                context
                    .store
                    .reconcile_publication(
                        &context.target,
                        review.expected_epoch,
                        publication_id,
                        &review.evidence_ref,
                    )
                    .await?
            }
            RecoveryAction::ApproveEmbedding {
                review,
                embedding_key,
                ..
            } => {
                context
                    .store
                    .approve_embedding_input(
                        &context.target,
                        review.expected_epoch,
                        &embedding_key,
                        &review.evidence_ref,
                    )
                    .await?
            }
            RecoveryAction::RequeueBlocked { review, code } => {
                let count = context
                    .store
                    .requeue_blocked_documents(
                        &context.target,
                        review.expected_epoch,
                        code.as_deref(),
                        &review.evidence_ref,
                    )
                    .await?;
                println!("Requeued {count} blocked documents");
            }
        }
        Ok::<(), Error>(())
    }
    .await;
    context.pool.close().await;
    result
}
