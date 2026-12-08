//! Atomic source checkpoint boundaries shared by acquisition adapters.
use crate::ingestion_types::{bounded_batch, code_name};
use crate::{
    CachedRecord, IngestionStateError, IngestionStateResult, JobCompletion, NewJob,
    PgIngestionStore, WorkerLease,
};
use serde_json::{Value, json};

impl PgIngestionStore {
    /// Cache source results and finish their claims/followups in one fenced transaction.
    pub async fn checkpoint_source_batch(
        &self,
        lease: &WorkerLease,
        records: &[CachedRecord],
        completions: &[JobCompletion<'_>],
        followups: &[NewJob],
    ) -> IngestionStateResult<()> {
        let mut tx = self.begin_target_write(lease).await?;
        crate::content_cache::write_cached_records(&mut tx, &lease.target.key, records).await?;
        crate::discovery_queue::write_job_completions(&mut tx, lease, completions, followups)
            .await?;
        self.commit_target_write(tx, lease).await
    }
    /// Bootstrap all native cursors together, only before any admission or partial initialization.
    /// Existing complete cursor sets are preserved, never reset to a newer source maximum.
    pub async fn initialize_checkpoints(
        &self,
        lease: &WorkerLease,
        seeds: &[(String, Value)],
    ) -> IngestionStateResult<()> {
        bounded_batch(seeds.len())?;
        if seeds.is_empty() {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut names = std::collections::HashSet::new();
        for (name, value) in seeds {
            if !code_name(name, 80) || !names.insert(name) || value.to_string().len() > 65536 {
                return Err(IngestionStateError::InvalidInput);
            }
        }
        let mut tx = self.begin_target_write(lease).await?;
        let names: Vec<_> = seeds.iter().map(|(name, _)| name.clone()).collect();
        let existing:i64=sqlx::query_scalar("SELECT count(*) FROM kb_ingestion_checkpoints WHERE kb_id=$1 AND target_id=$2 AND checkpoint_name=ANY($3)")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&names).fetch_one(&mut *tx).await?;
        if existing == seeds.len() as i64 {
            return self.commit_target_write(tx, lease).await;
        }
        let admitted: i64 = sqlx::query_scalar(
            "SELECT admitted_documents FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2",
        )
        .bind(&lease.target.key.kb_id)
        .bind(&lease.target.key.target_id)
        .fetch_one(&mut *tx)
        .await?;
        if existing != 0 || admitted != 0 {
            return Err(IngestionStateError::CursorConflict);
        }
        let rows: Vec<_> = seeds
            .iter()
            .map(|(name, value)| json!({"name":name,"value":value}))
            .collect();
        sqlx::query("INSERT INTO kb_ingestion_checkpoints(kb_id,target_id,checkpoint_name,cursor_value) SELECT $1,$2,name,value FROM jsonb_to_recordset($3) AS r(name text,value jsonb)")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(Value::Array(rows)).execute(&mut *tx).await?;
        let cursors: serde_json::Map<_, _> = seeds.iter().cloned().collect();
        sqlx::query("UPDATE kb_ingestion_progress SET resume_cursor=resume_cursor||$3,observed_at=clock_timestamp(),coverage_verified=false WHERE kb_id=$1 AND target_id=$2")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(Value::Object(cursors)).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }
}
