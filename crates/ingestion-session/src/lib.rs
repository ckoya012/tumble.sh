//! Shared PostgreSQL/provider session for knowledge-base ingestion.
//!
//! This module provides KB-agnostic session management for embedding and publishing
//! documents to vector databases. Individual KB collection tools (HN, GitHub, etc.)
//! use this shared infrastructure.
//!
//! `stage` stores a document revision and publishes it at once only when every vector is already
//! cached. `pump_embeddings` collects finished OpenAI batches, publishes every document whose
//! vectors are now complete, and embeds the rest according to the session's `EmbeddingMode`:
//! submitted as batches (the default), or embedded now through the synchronous endpoint and
//! published in the same call (for incremental runs that must be fresh).
#![forbid(unsafe_code)]

mod chunking;
pub use chunking::{CHUNK_OVERLAP_TOKENS, CHUNK_TOKENS, markdown_chunks};

use futures_util::StreamExt;
use serde_json::json;
use std::{
    collections::HashSet,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use tumble_catalog::{
    EnvLookup, IngestionAdapter, KnowledgePlatformConfig, PlatformKnowledgeBase, SourceTimestamp,
    process_env,
};
use tumble_ingestion_adapters::{
    BatchInput, BatchOutcome, BatchState, EmbeddingConfig, EmbeddingError, MAX_BATCH_INPUTS,
    OpenAiBatches, OpenAiEmbeddings, PublicationConfig, PublicationError, PublicationLayout,
    TurbopufferClient,
};
use tumble_ingestion_state::*;

/// Redacted boundary errors; configuration values never reach logs.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// PostgreSQL adapter cache key of the marker that `tumble-ops provision-target` writes for an
/// HN target. `hn-collection` refuses to run against a target without a matching marker.
pub const HN_HANDOFF_KEY: &str = "hn_postgres_handoff";

/// Target identity profile (entrypoint and publication layout) for an acquisition adapter.
/// Provisioning and every writer must use the same profile, or the target will not open.
pub fn adapter_profile(adapter: &IngestionAdapter) -> (&'static str, PublicationLayout) {
    match adapter {
        IngestionAdapter::HnFirebase(_) => (
            "hn_firebase_v1",
            PublicationLayout::Flat {
                schema: "hn_threads_v1".into(),
                identity_field: "thread_id".into(),
                row_id_field: "source_row_id".into(),
            },
        ),
        IngestionAdapter::GithubTrending(_) | IngestionAdapter::Jsonl(_) => {
            ("supplied_chunks_v1", PublicationLayout::Normalized)
        }
    }
}

/// A service the run depends on is unavailable. The run stops without pausing the target,
/// so the next scheduled run retries the same durable work.
#[derive(Debug)]
pub struct DependencyUnavailable(pub &'static str);
impl std::fmt::Display for DependencyUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}; durable work retained for the next run", self.0)
    }
}
impl std::error::Error for DependencyUnavailable {}

/// True when the failure is an outage or credential/credit problem outside this target's data:
/// PostgreSQL unavailable, OpenAI transport/HTTP 401/402/403/408/429/5xx, or a Turbopuffer
/// write refusal (429/5xx). These never pause the target. Everything else is treated as an
/// integrity problem that needs operator review.
pub fn is_dependency_failure(error: &Error) -> bool {
    if error.downcast_ref::<DependencyUnavailable>().is_some() {
        return true;
    }
    if let Some(error) = error.downcast_ref::<IngestionStateError>() {
        return *error == IngestionStateError::Storage;
    }
    if let Some(error) = error.downcast_ref::<EmbeddingError>() {
        return match error {
            EmbeddingError::Transport => true,
            EmbeddingError::Http(status) => {
                matches!(status, 401 | 402 | 403 | 408 | 429) || (500..600).contains(status)
            }
            EmbeddingError::InvalidResponse => false,
        };
    }
    if let Some(error) = error.downcast_ref::<PublicationError>() {
        return matches!(
            error,
            PublicationError::Rejected(_) | PublicationError::Storage(IngestionStateError::Storage)
        );
    }
    false
}

pub struct PreparedIngestion {
    pub definition: TargetDefinition,
    pub kb: PlatformKnowledgeBase,
    pub services: tumble_catalog::PlatformServices,
    layout: PublicationLayout,
}
impl PreparedIngestion {
    /// Load the target identity; the embedding model is resolved from the process environment.
    pub fn from_file(
        config: &Path,
        kb_id: &str,
        target_id: &str,
        entrypoint: &str,
        layout: PublicationLayout,
    ) -> Result<Self, Error> {
        Self::from_file_with_env(config, kb_id, target_id, entrypoint, layout, &process_env)
    }
    /// Like `from_file`, resolving the embedding model's `model_env` through `env`.
    pub fn from_file_with_env(
        config: &Path,
        kb_id: &str,
        target_id: &str,
        entrypoint: &str,
        layout: PublicationLayout,
        env: EnvLookup,
    ) -> Result<Self, Error> {
        let platform = KnowledgePlatformConfig::from_file_with_env(config, env)?;
        let kb = platform
            .knowledge_bases
            .iter()
            .find(|kb| kb.id == kb_id && kb.enabled)
            .cloned()
            .ok_or("Configured KB missing/disabled")?;
        let mut source_identity =
            json!({"entrypoint":entrypoint,"acquisition":serde_json::to_value(&kb.ingestion)?});
        if let PublicationLayout::Flat {
            schema,
            identity_field,
            row_id_field,
        } = &layout
        {
            source_identity["publication"] = json!({"schema":schema,"identity_field":identity_field,"row_id_field":row_id_field});
        }
        let timestamp_basis = match kb.discovery.timestamp {
            SourceTimestamp::SourceCreatedAt => TimestampBasis::SourceCreatedAt,
            SourceTimestamp::PublishedAt => TimestampBasis::PublishedAt,
            SourceTimestamp::CollectedAt => TimestampBasis::CollectedAt,
        };
        let definition = TargetDefinition {
            key: TargetKey::new(&kb.id, target_id)?,
            region: platform.services.turbopuffer.region.clone(),
            namespace: kb.namespace.clone(),
            schema_version: layout.schema().into(),
            embedding: EmbeddingSpace::new(
                &kb.embedding.model,
                &kb.embedding.provider,
                &kb.embedding.precision,
                kb.embedding.dimensions,
            )?,
            max_documents: kb.policy.admission_limit(),
            timestamp_basis,
            source_identity,
        };
        Ok(Self {
            definition,
            kb,
            services: platform.services,
            layout,
        })
    }
}
pub struct IngestionContext {
    pub pool: sqlx::PgPool,
    pub store: PgIngestionStore,
    pub target: TargetHandle,
    pub kb: PlatformKnowledgeBase,
    pub region: String,
    embedding_key_env: String,
    publication_key_env: String,
    layout: PublicationLayout,
}
impl IngestionContext {
    /// Open only reconciled/approved target state; never create targets or migrations.
    pub async fn open(
        config: &Path,
        kb_id: &str,
        target_id: &str,
        entrypoint: &str,
        layout: PublicationLayout,
    ) -> Result<Self, Error> {
        let prepared = PreparedIngestion::from_file(config, kb_id, target_id, entrypoint, layout)?;
        let database_url = std::env::var("DATABASE_URL")
            .map_err(|_| "DATABASE_URL required; SQLite fallback has been removed")?;
        Self::connect_prepared(prepared, &database_url).await
    }
    /// Connect to an approved target using caller-owned configuration; never creates state.
    pub async fn connect_prepared(
        prepared: PreparedIngestion,
        database_url: &str,
    ) -> Result<Self, Error> {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(10))
            .connect(database_url)
            .await
            .map_err(|_| "PostgreSQL connection failed; URL redacted")?;
        let store = PgIngestionStore::new(pool.clone());
        let target=store.open_registered_target(prepared.definition).await.map_err(|_|"PostgreSQL target missing/mismatched: reconcile existing admitted IDs, caches, ownership and cursors before ingestion; no empty replacement state was created")?;
        Ok(Self {
            pool,
            store,
            target,
            kb: prepared.kb,
            region: prepared.services.turbopuffer.region,
            embedding_key_env: prepared.services.openai.api_key_env,
            publication_key_env: prepared.services.turbopuffer.api_key_env,
            layout: prepared.layout,
        })
    }
    pub async fn start(self) -> Result<IngestionSession, Error> {
        let embedding_key =
            std::env::var(&self.embedding_key_env).map_err(|_| "OpenAI credential missing")?;
        let publication_key = std::env::var(&self.publication_key_env)
            .map_err(|_| "Turbopuffer credential missing")?;
        self.start_with_credentials(&embedding_key, &publication_key)
            .await
    }
    /// Start a fenced provider session without reading or mutating the process environment.
    pub async fn start_with_credentials(
        self,
        embedding_key: &str,
        publication_key: &str,
    ) -> Result<IngestionSession, Error> {
        let embedding = EmbeddingConfig {
            model: self.kb.embedding.model.clone(),
            dimensions: self.kb.embedding.dimensions,
        };
        let batches = OpenAiBatches::new(embedding_key, embedding.clone())?;
        let embeddings = OpenAiEmbeddings::new(embedding_key, embedding)?;
        let publisher = TurbopufferClient::new(
            publication_key,
            PublicationConfig {
                region: self.region.clone(),
                namespace: self.kb.namespace.clone(),
                max_request_bytes: 64 * 1024 * 1024,
            },
            self.store.clone(),
        )?
        .with_layout(self.layout.clone())?;
        let lease = self.store.acquire_worker_lease(&self.target, 3600).await?;
        Ok(IngestionSession {
            context: self,
            lease,
            batches,
            embeddings,
            mode: EmbeddingMode::Batch,
            limits: BatchLimits::default(),
            submit_after: Mutex::new(None),
            analyzed_at: Mutex::new(None),
            sync_budget: Mutex::new(SyncBudget::default()),
            publisher,
        })
    }
}

/// How much embedding work one target keeps at OpenAI at a time.
#[derive(Clone, Copy, Debug)]
pub struct BatchLimits {
    /// Inputs per batch, 1 to 50,000. Smaller batches upload, finish and download sooner.
    pub max_inputs: u32,
    /// Open batches per target. The OpenAI project's enqueued-token limit also applies.
    pub max_in_flight: u32,
}
impl Default for BatchLimits {
    fn default() -> Self {
        Self {
            max_inputs: 20_000,
            max_in_flight: 4,
        }
    }
}
impl BatchLimits {
    /// Read `OPENAI_BATCH_MAX_INPUTS` and `OPENAI_BATCH_MAX_IN_FLIGHT` through `env`, keeping
    /// the defaults for unset values. Out-of-range values are an error.
    pub fn from_env(env: EnvLookup) -> Result<Self, Error> {
        let mut limits = Self::default();
        let read = |name: &str, max: u32| -> Result<Option<u32>, Error> {
            env(name)
                .filter(|value| !value.trim().is_empty())
                .map(|value| {
                    value
                        .trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|n| (1..=max).contains(n))
                        .ok_or_else(|| {
                            format!("{name} must be a whole number from 1 to {max}").into()
                        })
                })
                .transpose()
        };
        if let Some(value) = read("OPENAI_BATCH_MAX_INPUTS", MAX_BATCH_INPUTS as u32)? {
            limits.max_inputs = value;
        }
        if let Some(value) = read("OPENAI_BATCH_MAX_IN_FLIGHT", 100)? {
            limits.max_in_flight = value;
        }
        Ok(limits)
    }
}

/// How a session embeds the chunks that have no vector yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddingMode {
    /// Submit OpenAI batches (half price, separate quota); a later call collects and publishes
    /// them. The default, and the mode for backfills.
    Batch,
    /// Embed through the synchronous endpoint now, within `pump_embeddings`, and publish in the
    /// same call, at most `tokens_per_minute` on average. For incremental runs that must be fresh.
    Sync { tokens_per_minute: u32 },
}
impl EmbeddingMode {
    /// Default pace for synchronous embedding: half of the project's 1,000,000 tokens per minute
    /// for `text-embedding-3-small`, so questions from the app (same key) keep the other half.
    pub const DEFAULT_SYNC_TOKENS_PER_MINUTE: u32 = 500_000;

    /// Synchronous mode paced by `OPENAI_SYNC_TOKENS_PER_MINUTE` read through `env` (default
    /// 500,000; 1,000 to 10,000,000).
    pub fn sync_from_env(env: EnvLookup) -> Result<Self, Error> {
        let tokens_per_minute = match env("OPENAI_SYNC_TOKENS_PER_MINUTE")
            .filter(|value| !value.trim().is_empty())
        {
            None => Self::DEFAULT_SYNC_TOKENS_PER_MINUTE,
            Some(value) => value
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (1_000..=10_000_000).contains(n))
                .ok_or(
                    "OPENAI_SYNC_TOKENS_PER_MINUTE must be a whole number from 1000 to 10000000",
                )?,
        };
        Ok(Self::Sync { tokens_per_minute })
    }
}

/// Inputs read per round of synchronous embedding; each round ends by publishing what it
/// completed, so documents appear while a large backlog is still being embedded.
const SYNC_ROUND_INPUTS: u32 = 1_024;
/// Inputs per synchronous request; also the most vectors `save_embeddings` stores at once.
const SYNC_REQUEST_INPUTS: usize = 128;

/// Tokens sent synchronously since the session's first synchronous request.
#[derive(Default)]
struct SyncBudget {
    started: Option<Instant>,
    tokens: u64,
}
impl SyncBudget {
    /// How long to wait before sending `tokens` more so the average since the first request
    /// stays at or under `tokens_per_minute`. Records the tokens as sent.
    fn reserve(&mut self, tokens: u64, tokens_per_minute: u32, now: Instant) -> Duration {
        let started = *self.started.get_or_insert(now);
        let due = Duration::from_secs_f64(self.tokens as f64 * 60.0 / f64::from(tokens_per_minute));
        self.tokens += tokens;
        due.saturating_sub(now.saturating_duration_since(started))
    }
}
/// Rough token count for pacing (about 4 bytes per token in English text, plus per-input
/// overhead). OpenAI's own rate limit, retried with backoff, covers any underestimate.
fn estimated_tokens(texts: &[String]) -> u64 {
    texts
        .iter()
        .map(|text| text.len().div_ceil(4) as u64 + 8)
        .sum()
}

/// What one `pump_embeddings` call did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddingProgress {
    /// Batches whose results were stored, or that failed and returned their inputs.
    pub collected_batches: u32,
    pub stored_vectors: u64,
    pub refused_inputs: u64,
    pub published_documents: u64,
    pub submitted_batches: u32,
    pub submitted_inputs: u64,
    /// Vectors embedded through the synchronous endpoint in this call (`EmbeddingMode::Sync`).
    pub embedded_now: u64,
    /// Batches still at OpenAI after this call.
    pub open_batches: u32,
}
impl EmbeddingProgress {
    /// Add `other`'s counts; `open_batches` becomes `other`'s, the later observation.
    pub fn add(&mut self, other: Self) {
        self.collected_batches += other.collected_batches;
        self.stored_vectors += other.stored_vectors;
        self.refused_inputs += other.refused_inputs;
        self.published_documents += other.published_documents;
        self.submitted_batches += other.submitted_batches;
        self.submitted_inputs += other.submitted_inputs;
        self.embedded_now += other.embedded_now;
        self.open_batches = other.open_batches;
    }
    pub fn changed(&self) -> bool {
        self.collected_batches > 0
            || self.published_documents > 0
            || self.submitted_batches > 0
            || self.embedded_now > 0
    }
}
/// After a batch is rejected as a whole (usually the project's batch queue limit), wait this
/// long before submitting again.
const SUBMIT_BACKOFF: Duration = Duration::from_secs(600);
/// Documents published at the same time. Each one keeps its own fenced write and
/// acknowledgement; this only overlaps their network round trips. Kept below the PostgreSQL pool
/// size (8) so other session queries still get a connection.
const PUBLISH_CONCURRENCY: usize = 6;
/// How often a session refreshes PostgreSQL planner statistics while staging and publishing.
const ANALYZE_INTERVAL: Duration = Duration::from_secs(300);

pub struct IngestionSession {
    pub context: IngestionContext,
    pub lease: WorkerLease,
    batches: OpenAiBatches,
    embeddings: OpenAiEmbeddings,
    mode: EmbeddingMode,
    limits: BatchLimits,
    /// No new batch is submitted before this time.
    submit_after: Mutex<Option<Instant>>,
    /// When planner statistics were last refreshed by this session.
    analyzed_at: Mutex<Option<Instant>>,
    /// Pacing state for `EmbeddingMode::Sync`.
    sync_budget: Mutex<SyncBudget>,
    publisher: TurbopufferClient,
}
impl IngestionSession {
    pub fn store(&self) -> &PgIngestionStore {
        &self.context.store
    }
    pub fn target(&self) -> &TargetHandle {
        &self.context.target
    }
    pub fn with_batch_limits(mut self, limits: BatchLimits) -> Self {
        self.limits = limits;
        self
    }
    pub fn with_embedding_mode(mut self, mode: EmbeddingMode) -> Self {
        self.mode = mode;
        self
    }
    pub fn embedding_mode(&self) -> EmbeddingMode {
        self.mode
    }
    /// Certify a bounded producer-supplied observation; never completes unrelated source work.
    pub async fn complete_supplied_source(
        &self,
        observation: SourceObservation,
        cursor: CursorAdvance,
    ) -> Result<(), Error> {
        self.store().renew_worker_lease(&self.lease, 3600).await?;
        let key = observation.document_key.clone();
        let payload = observation.payload.clone();
        self.store()
            .commit_discovery_batch(&self.lease, cursor, &[observation])
            .await?;
        let claims = self
            .store()
            .claim_document_jobs(&self.lease, JobKind::Fetch, &key, 1000)
            .await?;
        if claims.iter().any(|claim| claim.payload != payload) {
            return Err("Prior source work needs reconciliation before this revision".into());
        }
        let completions: Vec<_> = claims
            .iter()
            .map(|claim| JobCompletion {
                claim,
                outcome: JobOutcome::Succeeded(json!({"supplied_complete":true})),
            })
            .collect();
        self.store()
            .complete_jobs(&self.lease, &completions, &[])
            .await?;
        Ok(())
    }
    /// Stage a revision. It is published now when every vector is already cached (for example a
    /// refresh with no new text); otherwise `pump_embeddings` publishes it once its batch is
    /// collected. Returns whether it was published.
    pub async fn stage(
        &self,
        key: &str,
        revision: &str,
        expected: Option<&str>,
        chunks: &[StagedChunk],
    ) -> Result<bool, Error> {
        self.store()
            .stage_document(&self.lease, key, revision, expected, chunks)
            .await?;
        self.publish_if_embedded(key).await
    }
    /// Large followups persist before completion; ordinary source batches use one transaction.
    pub async fn checkpoint_source(
        &self,
        records: &[CachedRecord],
        completions: &[JobCompletion<'_>],
        followups: &[NewJob],
    ) -> Result<(), Error> {
        let bytes: usize = records
            .iter()
            .map(|record| record.payload.to_string().len() + record.key.len() * 2 + 256)
            .sum();
        if followups.len() <= 1000 && records.len() <= 1000 && bytes <= 8 * 1024 * 1024 {
            self.store()
                .checkpoint_source_batch(&self.lease, records, completions, followups)
                .await?;
        } else {
            // All fetch claims remain running until every cache/child batch is durable.
            for batch in followups.chunks(1000) {
                self.store().enqueue_jobs(&self.lease, batch).await?;
            }
            let mut start = 0;
            while start < records.len() {
                let mut end = start;
                let mut size = 0;
                while end < records.len() && end - start < 1000 {
                    let next =
                        records[end].payload.to_string().len() + records[end].key.len() * 2 + 256;
                    if end > start && size + next > 8 * 1024 * 1024 {
                        break;
                    }
                    size += next;
                    end += 1;
                }
                self.store()
                    .save_cached_records(&self.lease, &records[start..end])
                    .await?;
                start = end;
            }
            self.store()
                .complete_jobs(&self.lease, completions, &[])
                .await?;
        }
        Ok(())
    }
    /// Publish the document's staged revision if every vector is cached. Returns whether a write
    /// was sent; false for documents that are new, already published, blocked or still waiting.
    pub async fn publish_if_embedded(&self, key: &str) -> Result<bool, Error> {
        if self
            .store()
            .missing_document_embeddings(self.target(), key)
            .await?
            != Some(0)
        {
            return Ok(false);
        }
        self.store().renew_worker_lease(&self.lease, 3600).await?;
        let Some(intent) = self.store().prepare_publication(&self.lease, key).await? else {
            return Ok(false);
        };
        self.publisher.publish(&self.lease, &intent).await?;
        Ok(true)
    }

    /// One embedding step: store the results of finished batches, publish every staged document
    /// whose vectors are complete, then handle the inputs still missing according to the
    /// session's `EmbeddingMode`: submit batches up to the batch limits (returns without waiting
    /// for OpenAI), or embed them now and publish what that completes.
    pub async fn pump_embeddings(&self) -> Result<EmbeddingProgress, Error> {
        self.refresh_statistics_if_due().await;
        let mut progress = EmbeddingProgress::default();
        let mut open = 0u32;
        for batch_id in self.store().open_embedding_batches(self.target()).await? {
            self.store().renew_worker_lease(&self.lease, 3600).await?;
            match self.batches.state(&batch_id).await? {
                BatchState::Pending => open += 1,
                BatchState::Failed { code } => {
                    eprintln!(
                        "OpenAI batch {batch_id} failed ({code}); its inputs will be submitted again"
                    );
                    *self.submit_after.lock().expect("unpoisoned") =
                        Some(Instant::now() + SUBMIT_BACKOFF);
                    self.store()
                        .finish_embedding_batch(&self.lease, &batch_id)
                        .await?;
                    progress.collected_batches += 1;
                }
                BatchState::Finished {
                    output_file_id,
                    error_file_id,
                } => {
                    for file_id in [output_file_id, error_file_id].into_iter().flatten() {
                        self.collect_results(&batch_id, &file_id, &mut progress)
                            .await?;
                    }
                    self.store()
                        .finish_embedding_batch(&self.lease, &batch_id)
                        .await?;
                    progress.collected_batches += 1;
                }
            }
        }

        self.publish_ready(&mut progress).await?;

        if let EmbeddingMode::Sync { tokens_per_minute } = self.mode {
            self.embed_now(tokens_per_minute, &mut progress).await?;
            progress.open_batches = open;
            return Ok(progress);
        }

        let paused = self
            .submit_after
            .lock()
            .expect("unpoisoned")
            .is_some_and(|after| Instant::now() < after);
        while !paused && open < self.limits.max_in_flight {
            let work = self
                .store()
                .unrequested_embeddings(self.target(), self.limits.max_inputs)
                .await?;
            if work.is_empty() {
                break;
            }
            let inputs: Vec<_> = work
                .iter()
                .map(|work| BatchInput {
                    custom_id: &work.embedding_key,
                    text: &work.text,
                })
                .collect();
            let batch_id = self.batches.submit(&inputs).await?;
            let keys: Vec<_> = work.into_iter().map(|work| work.embedding_key).collect();
            self.store()
                .record_embedding_batch(&self.lease, &batch_id, &keys)
                .await?;
            eprintln!(
                "OpenAI batch {batch_id} submitted with {} inputs",
                keys.len()
            );
            open += 1;
            progress.submitted_batches += 1;
            progress.submitted_inputs += keys.len() as u64;
        }
        progress.open_batches = open;
        Ok(progress)
    }

    /// Publish every staged document whose vectors are complete, oldest first, 6 at a time.
    async fn publish_ready(&self, progress: &mut EmbeddingProgress) -> Result<(), Error> {
        // Publish oldest first. A document that does not leave the staged state (another
        // revision's write still unresolved) is tried once per call.
        let mut tried = HashSet::new();
        loop {
            let ready = self
                .store()
                .publishable_documents(self.target(), 100)
                .await?;
            let fresh: Vec<_> = ready
                .into_iter()
                .filter(|key| tried.insert(key.clone()))
                .collect();
            if fresh.is_empty() {
                break;
            }
            // Several writes in flight at once: Turbopuffer commits a namespace's writes in
            // batches, so one write at a time is limited to about one document per second.
            // Every started write runs to completion, even after another fails, because a write
            // cut off mid-request would leave its publication unresolved for operator review.
            let results: Vec<_> = futures_util::stream::iter(fresh)
                .map(|key| async move { self.publish_if_embedded(&key).await })
                .buffer_unordered(PUBLISH_CONCURRENCY)
                .collect()
                .await;
            let mut first_error = None;
            for result in results {
                match result {
                    Ok(true) => progress.published_documents += 1,
                    Ok(false) => {}
                    Err(error) => {
                        first_error.get_or_insert(error);
                    }
                }
            }
            if let Some(error) = first_error {
                return Err(error);
            }
        }

        Ok(())
    }

    /// Embed every unrequested input through the synchronous endpoint, paced to
    /// `tokens_per_minute` on average, and publish what each round completes. Only unrequested
    /// keys are embedded (no vector, no open batch, no block), so a key never gets vectors from
    /// both paths. A request refused with HTTP 400 is retried input by input and an input
    /// refused again is blocked, as for batch results; other failures end the call.
    async fn embed_now(
        &self,
        tokens_per_minute: u32,
        progress: &mut EmbeddingProgress,
    ) -> Result<(), Error> {
        loop {
            let work = self
                .store()
                .unrequested_embeddings(self.target(), SYNC_ROUND_INPUTS)
                .await?;
            if work.is_empty() {
                return Ok(());
            }
            let before = (progress.embedded_now, progress.refused_inputs);
            for group in work.chunks(SYNC_REQUEST_INPUTS) {
                self.store().renew_worker_lease(&self.lease, 3600).await?;
                let texts: Vec<String> = group.iter().map(|work| work.text.clone()).collect();
                match self.embed_paced(&texts, tokens_per_minute).await {
                    Ok(vectors) => self.save_vectors(texts, vectors, progress).await?,
                    Err(EmbeddingError::Http(400)) => {
                        let mut refused = Vec::new();
                        for (work, text) in group.iter().zip(texts) {
                            match self
                                .embed_paced(std::slice::from_ref(&text), tokens_per_minute)
                                .await
                            {
                                Ok(vectors) => {
                                    self.save_vectors(vec![text], vectors, progress).await?
                                }
                                Err(EmbeddingError::Http(400)) => {
                                    refused.push(work.embedding_key.clone())
                                }
                                Err(error) => return Err(error.into()),
                            }
                        }
                        if !refused.is_empty() {
                            self.store()
                                .block_embedding_inputs(
                                    &self.lease,
                                    &refused,
                                    "openai_refused_input",
                                )
                                .await?;
                            progress.refused_inputs += refused.len() as u64;
                        }
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            // Every input of a round is either stored or blocked, so the next round reads new
            // work. If none was, the same inputs would be read forever: stop instead.
            if (progress.embedded_now, progress.refused_inputs) == before {
                return Err(
                    "Synchronous embedding stored no vectors for unrequested inputs".into(),
                );
            }
            self.publish_ready(progress).await?;
        }
    }

    /// One synchronous request, sent no sooner than the pace allows.
    async fn embed_paced(
        &self,
        texts: &[String],
        tokens_per_minute: u32,
    ) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        let wait = self.sync_budget.lock().expect("unpoisoned").reserve(
            estimated_tokens(texts),
            tokens_per_minute,
            Instant::now(),
        );
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        self.embeddings.embed(texts).await
    }

    async fn save_vectors(
        &self,
        texts: Vec<String>,
        vectors: Vec<Vec<f32>>,
        progress: &mut EmbeddingProgress,
    ) -> Result<(), Error> {
        let inputs: Vec<_> = texts
            .into_iter()
            .zip(vectors)
            .map(|(text, vector)| EmbeddingInput { text, vector })
            .collect();
        self.store().save_embeddings(&self.lease, &inputs).await?;
        progress.embedded_now += inputs.len() as u64;
        progress.stored_vectors += inputs.len() as u64;
        Ok(())
    }

    /// Refresh planner statistics at most every `ANALYZE_INTERVAL`. Best effort: a failure (for
    /// example a role that does not own the tables) is logged once per interval and ignored,
    /// because the embedding queries do not depend on statistics.
    async fn refresh_statistics_if_due(&self) {
        {
            let mut analyzed = self.analyzed_at.lock().expect("unpoisoned");
            if analyzed.is_some_and(|at| at.elapsed() < ANALYZE_INTERVAL) {
                return;
            }
            *analyzed = Some(Instant::now());
        }
        if let Err(error) = self.store().refresh_planner_statistics().await {
            eprintln!("PostgreSQL statistics refresh skipped: {error}");
        }
    }

    /// Pump until no batch is open or `max_wait` has passed, checking every `poll`. For
    /// finite commands that should publish what they staged before exiting when possible.
    pub async fn pump_embeddings_until_idle(
        &self,
        max_wait: Duration,
        poll: Duration,
    ) -> Result<EmbeddingProgress, Error> {
        let started = Instant::now();
        let mut total = EmbeddingProgress::default();
        loop {
            let progress = self.pump_embeddings().await?;
            total.add(progress);
            if progress.open_batches == 0 || started.elapsed() >= max_wait {
                return Ok(total);
            }
            tokio::time::sleep(poll.min(max_wait.saturating_sub(started.elapsed()))).await;
        }
    }

    /// Store one result file of a finished batch.
    async fn collect_results(
        &self,
        batch_id: &str,
        file_id: &str,
        progress: &mut EmbeddingProgress,
    ) -> Result<(), Error> {
        let mut results = self.batches.results(file_id).await?;
        let mut vectors = Vec::new();
        let mut refused = Vec::new();
        loop {
            let next = results.next().await?;
            let done = next.is_none();
            if let Some(result) = next {
                match result.outcome {
                    BatchOutcome::Vector(vector) => vectors.push((result.custom_id, vector)),
                    BatchOutcome::Refused(_) => refused.push(result.custom_id),
                    // Not stored: the key becomes unrequested when the batch closes.
                    BatchOutcome::Retry => {}
                }
            }
            if vectors.len() >= 500 || done && !vectors.is_empty() {
                self.store().renew_worker_lease(&self.lease, 3600).await?;
                self.store()
                    .save_batch_embeddings(&self.lease, batch_id, &vectors)
                    .await?;
                progress.stored_vectors += vectors.len() as u64;
                vectors.clear();
            }
            if refused.len() >= 500 || done && !refused.is_empty() {
                self.store()
                    .block_embedding_inputs(&self.lease, &refused, "openai_refused_input")
                    .await?;
                progress.refused_inputs += refused.len() as u64;
                refused.clear();
            }
            if done {
                return Ok(());
            }
        }
    }
    /// Release the lease after success or a dependency outage; pause for review otherwise.
    pub async fn finish(self, result: Result<(), Error>) -> Result<(), Error> {
        match &result {
            Err(error) if !is_dependency_failure(error) => {
                let _ = self
                    .context
                    .store
                    .pause_target(&self.lease, "ingestion_review_required")
                    .await;
            }
            Err(_) => {
                // Best effort: if PostgreSQL itself is down, the lease expires on its own.
                let _ = self.context.store.release_worker_lease(self.lease).await;
            }
            Ok(()) => self.context.store.release_worker_lease(self.lease).await?,
        }
        self.context.pool.close().await;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(error: impl std::error::Error + Send + Sync + 'static) -> Error {
        Box::new(error)
    }

    #[test]
    fn outages_release_the_lease_and_data_problems_pause() {
        for error in [
            boxed(DependencyUnavailable("slow")),
            boxed(IngestionStateError::Storage),
            boxed(EmbeddingError::Transport),
            boxed(EmbeddingError::Http(402)),
            boxed(EmbeddingError::Http(429)),
            boxed(EmbeddingError::Http(503)),
            boxed(PublicationError::Rejected(500)),
            boxed(PublicationError::Storage(IngestionStateError::Storage)),
        ] {
            assert!(is_dependency_failure(&error), "{error}");
        }
        for error in [
            boxed(IngestionStateError::TargetMismatch),
            boxed(IngestionStateError::LeaseLost),
            boxed(IngestionStateError::Conflict),
            boxed(EmbeddingError::InvalidResponse),
            boxed(EmbeddingError::Http(400)),
            boxed(PublicationError::Transport),
            boxed(PublicationError::MissingAcknowledgement),
        ] {
            assert!(!is_dependency_failure(&error), "{error}");
        }
        assert!(!is_dependency_failure(&"plain message".into()));
    }

    #[test]
    fn batch_limits_come_from_the_environment_within_bounds() {
        let limits = BatchLimits::from_env(&|_| None).unwrap();
        assert_eq!((limits.max_inputs, limits.max_in_flight), (20_000, 4));
        let env = |name: &str| match name {
            "OPENAI_BATCH_MAX_INPUTS" => Some(" 5000 ".into()),
            "OPENAI_BATCH_MAX_IN_FLIGHT" => Some("2".into()),
            _ => None,
        };
        let limits = BatchLimits::from_env(&env).unwrap();
        assert_eq!((limits.max_inputs, limits.max_in_flight), (5000, 2));
        for (name, value) in [
            ("OPENAI_BATCH_MAX_INPUTS", "50001"),
            ("OPENAI_BATCH_MAX_INPUTS", "0"),
            ("OPENAI_BATCH_MAX_IN_FLIGHT", "many"),
        ] {
            let env = |asked: &str| (asked == name).then(|| value.to_owned());
            assert!(BatchLimits::from_env(&env).is_err(), "{name}={value}");
        }
    }

    #[test]
    fn adapter_profiles_pin_the_target_layout() {
        use tumble_catalog::{GithubAdapterOptions, HnAdapterOptions};
        let (entrypoint, layout) =
            adapter_profile(&IngestionAdapter::HnFirebase(HnAdapterOptions {
                min_score: 1,
            }));
        assert_eq!(
            (entrypoint, layout.schema()),
            ("hn_firebase_v1", "hn_threads_v1")
        );
        let (entrypoint, layout) =
            adapter_profile(&IngestionAdapter::GithubTrending(GithubAdapterOptions {
                max_repositories: 1,
            }));
        assert_eq!(
            (entrypoint, layout.schema()),
            ("supplied_chunks_v1", "normalized_documents_v1")
        );
    }

    #[test]
    fn synchronous_pace_keeps_the_average_under_the_token_budget() {
        let start = Instant::now();
        let mut budget = SyncBudget::default();
        // 60,000 tokens a minute is 1,000 a second. The first request is never delayed.
        assert_eq!(budget.reserve(2_000, 60_000, start), Duration::ZERO);
        // 2,000 tokens already sent: the next one is due 2 seconds after the first.
        assert_eq!(
            budget.reserve(500, 60_000, start + Duration::from_millis(500)),
            Duration::from_millis(1_500)
        );
        // Once enough time has passed, no wait.
        assert_eq!(
            budget.reserve(100, 60_000, start + Duration::from_secs(10)),
            Duration::ZERO
        );
        assert_eq!(budget.tokens, 2_600);
    }

    #[test]
    fn token_estimate_counts_text_and_per_input_overhead() {
        assert_eq!(
            estimated_tokens(&["abcd".into(), "abcde".into()]),
            (1 + 8) + (2 + 8)
        );
        assert_eq!(estimated_tokens(&[]), 0);
    }

    #[test]
    fn synchronous_mode_reads_its_pace_from_the_environment() {
        let unset = |_: &str| None;
        assert_eq!(
            EmbeddingMode::sync_from_env(&unset).unwrap(),
            EmbeddingMode::Sync {
                tokens_per_minute: EmbeddingMode::DEFAULT_SYNC_TOKENS_PER_MINUTE
            }
        );
        let set = |_: &str| Some(" 250000 ".to_string());
        assert_eq!(
            EmbeddingMode::sync_from_env(&set).unwrap(),
            EmbeddingMode::Sync {
                tokens_per_minute: 250_000
            }
        );
        for bad in ["999", "10000001", "fast"] {
            let env = |_: &str| Some(bad.to_string());
            assert!(EmbeddingMode::sync_from_env(&env).is_err(), "{bad}");
        }
    }
}
