//! Finite GitHub publication through shared PostgreSQL/OpenAI Batch/Turbopuffer sessions.
use crate::{OpsResult, publication_records::read_github_publication_batch};
use serde_json::json;
use std::{collections::HashMap, fs, path::Path, time::Duration};
use tumble_ingestion_session::{BatchLimits, EmbeddingMode, IngestionContext, PreparedIngestion};

/// How a run embeds README chunks that have no vector yet.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Embeddings {
    /// OpenAI Batch API: half price; vectors arrive later. The default, and the mode for backfills.
    Batch,
    /// Synchronous embeddings endpoint: READMEs are published in the same run, paced to
    /// OPENAI_SYNC_TOKENS_PER_MINUTE (default 500,000). For the daily Trending run.
    Sync,
}
impl Embeddings {
    pub(crate) fn mode(self, env: tumble_catalog::EnvLookup) -> OpsResult<EmbeddingMode> {
        Ok(match self {
            Self::Batch => EmbeddingMode::Batch,
            Self::Sync => EmbeddingMode::sync_from_env(env)?,
        })
    }
}
/// Settings read from the environment or `.env` for the session's batch and synchronous limits.
pub(crate) const EMBEDDING_KEYS: [&str; 3] = [
    "OPENAI_BATCH_MAX_INPUTS",
    "OPENAI_BATCH_MAX_IN_FLIGHT",
    "OPENAI_SYNC_TOKENS_PER_MINUTE",
];

/// How long a run waits for its OpenAI batches before leaving them to the next run.
const EMBEDDING_WAIT: Duration = Duration::from_secs(30 * 60);
use tumble_ingestion_state::{CacheKind, CachedRecord, CursorAdvance, SourceObservation};
use tumble_operator_io::private_directory;

/// Pending files are archived once every record is staged; unknown sends never replay. Staged
/// READMEs publish when their vectors arrive from an OpenAI batch, in this run or a later one.
pub(crate) async fn publish_github_pending(
    directory: &Path,
    prepared: PreparedIngestion,
    config: &HashMap<String, String>,
    embeddings: Embeddings,
) -> OpsResult<()> {
    // Earlier runs may have staged READMEs that wait for an OpenAI batch, so the session opens
    // even when no pending file is left.
    let folder = directory.join("pending");
    let mut batches = if folder.exists() {
        fs::read_dir(folder)?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    batches.retain(|p| p.extension().is_some_and(|ext| ext == "jsonl"));
    batches.sort();
    let required = |name: &str| {
        config
            .get(name)
            .filter(|v| !v.is_empty())
            .map(String::as_str)
            .ok_or("github_publication_credential_missing")
    };
    let database_url = required("DATABASE_URL")?;
    let embedding_key = required(&prepared.services.openai.api_key_env)?;
    let publication_key = required(&prepared.services.turbopuffer.api_key_env)?;
    let context = IngestionContext::connect_prepared(prepared, database_url).await?;
    let session = context
        .start_with_credentials(embedding_key, publication_key)
        .await?
        .with_batch_limits(BatchLimits::from_env(&|name| config.get(name).cloned())?)
        .with_embedding_mode(embeddings.mode(&|name| config.get(name).cloned())?);
    eprintln!("GitHub READMEs: embeddings {:?}", session.embedding_mode());
    let result = tokio::time::timeout(Duration::from_secs(2*3600),async {
        for path in batches {
            // Read every record before processing this file, never silently publish only a prefix.
            let documents = read_github_publication_batch(&path)?;
            for document in documents {
                let store = session.store();
                let target = session.target();
                store.renew_worker_lease(&session.lease,3600).await?;
                // An earlier revision may still wait for its batch: publish it if its vectors are
                // ready; otherwise the revision staged below supersedes it.
                session.publish_if_embedded(&document.key).await?;
                // Cache the exact validated source independently of immutable chunk metadata.
                store.save_cached_records(&session.lease,&[CachedRecord {
                    kind:CacheKind::Source,key:document.key.clone(),payload:document.record,
                    fetched_at:document.fetched_at,expires_at:None,
                }]).await?;
                let progress = store.read_progress(target.key()).await?;
                session.complete_supplied_source(SourceObservation {
                    document_key:document.key.clone(),
                    payload:json!({"document_key":document.key,"revision":document.revision,"source_complete":true}),
                    source_timestamp:Some(document.first_seen),
                },CursorAdvance {
                    name:"github_readmes".into(),expected:progress.resume_cursor.get("github_readmes").cloned(),
                    next:json!({"document_key":document.key,"revision":document.revision}),
                }).await?;
                // Admission creates the first document row; only then can its nullable revision be read.
                let current = store.desired_revision(target,&document.key).await?;
                // Published now when every vector is cached, otherwise once its batch is collected.
                session.stage(&document.key,&document.revision,current.as_deref(),&document.chunks).await?;
            }
            private_directory(&directory.join("published"))?;
            let name = path.file_name().ok_or("invalid_github_batch_path")?;
            fs::rename(&path,directory.join("published").join(name))?;
        }
        // Wait a while for the batches; tomorrow's run collects whatever is still open.
        let progress = session.pump_embeddings_until_idle(EMBEDDING_WAIT, Duration::from_secs(30)).await?;
        println!("GitHub READMEs: {} embedded now, {} published, {} OpenAI batches still open", progress.embedded_now, progress.published_documents, progress.open_batches);
        Ok(())
    }).await.unwrap_or_else(|_| {
        // Slow providers are not a data problem: release the lease instead of pausing.
        Err(Box::new(tumble_ingestion_session::DependencyUnavailable(
            "readme_publication_deadline_pending_batch_retained",
        )) as _)
    });
    session.finish(result).await
}
