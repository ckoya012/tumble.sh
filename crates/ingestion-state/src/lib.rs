//! PostgreSQL ingestion state only: no connections, migrations or provider calls are started here.
#![forbid(unsafe_code)]
mod content_cache;
mod discovery_queue;
mod embedding_batches;
mod ingestion_queries;
mod ingestion_types;
pub use ingestion_queries::{DiscoveryCandidate, StagedRevision};
mod operator_recovery;
mod publication_state;
mod source_checkpoints;
mod target_leases;

pub use content_cache::{CacheKind, CachedRecord, EmbeddingInput, EmbeddingWork};
pub use discovery_queue::{
    CursorAdvance, JobClaim, JobCompletion, JobKind, JobOutcome, NewJob, SourceObservation,
};
pub use embedding_batches::EmbeddingBacklog;
pub use ingestion_types::{
    EmbeddingSpace, IngestionStateError, TargetDefinition, TargetHandle, TargetKey, TimestampBasis,
};
pub use publication_state::{PublicationChunk, PublicationIntent, StagedChunk};
use sqlx::{PgPool, Postgres, Transaction};
pub use target_leases::{ProgressSnapshot, WorkerLease};

/// One storage owner shared by ingestion/operator callers; the caller owns the pool's lifecycle.
#[derive(Clone)]
pub struct PgIngestionStore {
    pool: PgPool,
}
impl PgIngestionStore {
    /// Does not connect, migrate or read environment implicitly.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    pub(crate) async fn begin_state_transaction(&self) -> IngestionStateResult<StateTransaction> {
        // One simple-protocol round trip; the timeouts bind before the first lock or statement.
        Ok(self
            .pool
            .begin_with("BEGIN; SET LOCAL lock_timeout='5s'; SET LOCAL statement_timeout='15s'")
            .await?)
    }
}
/// Redacted persistence/domain failures shared by every ingestion-state operation.
pub type IngestionStateResult<T> = Result<T, IngestionStateError>;
type StateTransaction = Transaction<'static, Postgres>;
