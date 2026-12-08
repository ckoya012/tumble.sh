//! Audited, explicit recovery. No provider calls or dispatch reset.
use crate::ingestion_types::bounded_text;
use crate::{
    IngestionStateError, IngestionStateResult, PgIngestionStore, StateTransaction, TargetHandle,
};
use serde_json::{Value, json};
use uuid::Uuid;
impl PgIngestionStore {
    /// Private operator projection; raw source/provider bodies and credentials are excluded.
    pub async fn recovery_status(&self, target: &TargetHandle) -> IngestionStateResult<Value> {
        let mut status = self.pipeline_report(target).await?;
        let state: (i64, bool) = sqlx::query_as(
            "SELECT lease_epoch,paused FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .fetch_one(&self.pool)
        .await?;
        status["epoch"] = json!(state.0);
        status["paused"] = json!(state.1);
        let publications:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('publication_id',publication_id,'document_key',document_key,'revision',revision,'state',state,'dispatched',dispatched_at IS NOT NULL) FROM kb_ingestion_publications WHERE kb_id=$1 AND target_id=$2 AND state<>'acknowledged' ORDER BY created_at LIMIT 1000")
            .bind(&target.key.kb_id).bind(&target.key.target_id).fetch_all(&self.pool).await?;
        let blocked:Vec<String>=sqlx::query_scalar("SELECT embedding_key FROM kb_ingestion_embedding_blocks WHERE kb_id=$1 AND target_id=$2 ORDER BY embedding_key LIMIT 1000")
            .bind(&target.key.kb_id).bind(&target.key.target_id).fetch_all(&self.pool).await?;
        status["unresolved_publications"] = json!(publications);
        status["embedding_blocks"] = json!(blocked);
        status["detail_limit"] = json!(1000);
        Ok(status)
    }
    /// Fence an expired/crashed owner for review; an active worker can never be stopped here.
    pub async fn pause_inactive_target(
        &self,
        target: &TargetHandle,
        expected_epoch: i64,
        evidence: &str,
    ) -> IngestionStateResult<()> {
        if expected_epoch < 0 || !bounded_text(evidence, 512) {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_state_transaction().await?;
        let state:(i64,bool)=sqlx::query_as("SELECT lease_epoch,coalesce(lease_owner IS NOT NULL AND lease_until>clock_timestamp(),false) FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2 FOR UPDATE")
            .bind(&target.key.kb_id).bind(&target.key.target_id).fetch_one(&mut *tx).await?;
        if state.0 != expected_epoch || state.1 {
            return Err(IngestionStateError::Conflict);
        }
        sqlx::query("UPDATE kb_ingestion_targets SET paused=true,pause_code='operator_review',lease_owner=NULL,lease_until=NULL,lease_epoch=lease_epoch+1 WHERE kb_id=$1 AND target_id=$2")
            .bind(&target.key.kb_id).bind(&target.key.target_id).execute(&mut *tx).await?;
        audit(
            &mut tx,
            target,
            expected_epoch,
            "pause",
            evidence,
            json!({"active_worker_interrupted":false}),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn resume_reviewed_target(
        &self,
        target: &TargetHandle,
        expected_epoch: i64,
        evidence: &str,
    ) -> IngestionStateResult<()> {
        let mut tx = self.begin_review(target, expected_epoch, evidence).await?;
        let unresolved:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM kb_ingestion_publications WHERE kb_id=$1 AND target_id=$2 AND state<>'acknowledged') OR EXISTS(SELECT 1 FROM kb_ingestion_embedding_blocks WHERE kb_id=$1 AND target_id=$2)")
            .bind(&target.key.kb_id).bind(&target.key.target_id).fetch_one(&mut *tx).await?;
        if unresolved {
            return Err(IngestionStateError::NotReady);
        }
        sqlx::query("UPDATE kb_ingestion_targets SET paused=false,pause_code=NULL,lease_epoch=lease_epoch+1 WHERE kb_id=$1 AND target_id=$2")
            .bind(&target.key.kb_id).bind(&target.key.target_id).execute(&mut *tx).await?;
        audit(
            &mut tx,
            target,
            expected_epoch,
            "resume",
            evidence,
            json!({}),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Caller explicitly verified the exact remote revision. This never sends/repeats a write.
    pub async fn reconcile_publication(
        &self,
        target: &TargetHandle,
        expected_epoch: i64,
        publication_id: Uuid,
        evidence: &str,
    ) -> IngestionStateResult<()> {
        let mut tx = self.begin_review(target, expected_epoch, evidence).await?;
        let row:Option<(String,String)>=sqlx::query_as("SELECT document_key,revision FROM kb_ingestion_publications WHERE publication_id=$1 AND kb_id=$2 AND target_id=$3")
            .bind(publication_id).bind(&target.key.kb_id).bind(&target.key.target_id).fetch_optional(&mut *tx).await?;
        let (document, revision) = row.ok_or(IngestionStateError::Conflict)?;
        crate::publication_state::acknowledge_record(
            &mut tx,
            &target.key,
            publication_id,
            &document,
            &revision,
        )
        .await?;
        audit(
            &mut tx,
            target,
            expected_epoch,
            "confirm_publication",
            evidence,
            json!({"publication_id":publication_id,"revision":revision}),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Explicit moderation review only; immutable source text is unchanged.
    pub async fn approve_embedding_input(
        &self,
        target: &TargetHandle,
        expected_epoch: i64,
        key: &str,
        evidence: &str,
    ) -> IngestionStateResult<()> {
        if key.len() != 64 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_review(target, expected_epoch, evidence).await?;
        let removed=sqlx::query("DELETE FROM kb_ingestion_embedding_blocks WHERE kb_id=$1 AND target_id=$2 AND embedding_key=$3")
            .bind(&target.key.kb_id).bind(&target.key.target_id).bind(key).execute(&mut *tx).await?.rows_affected();
        if removed != 1 {
            return Err(IngestionStateError::Conflict);
        }
        audit(
            &mut tx,
            target,
            expected_epoch,
            "approve_embedding",
            evidence,
            json!({"embedding_key":key}),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Retry documents skipped by `block_document_work`: requeue their blocked jobs (only those
    /// with `error_code` when given) and unblock the documents. Needs no active worker and the
    /// current epoch, like `pause_inactive_target`; the target does not have to be paused.
    pub async fn requeue_blocked_documents(
        &self,
        target: &TargetHandle,
        expected_epoch: i64,
        error_code: Option<&str>,
        evidence: &str,
    ) -> IngestionStateResult<u64> {
        if expected_epoch < 0
            || !bounded_text(evidence, 512)
            || error_code.is_some_and(|code| !crate::ingestion_types::code_name(code, 80))
        {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_state_transaction().await?;
        let state:(i64,bool)=sqlx::query_as("SELECT lease_epoch,coalesce(lease_owner IS NOT NULL AND lease_until>clock_timestamp(),false) FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2 FOR UPDATE")
            .bind(&target.key.kb_id).bind(&target.key.target_id).fetch_one(&mut *tx).await?;
        if state.0 != expected_epoch || state.1 {
            return Err(IngestionStateError::Conflict);
        }
        let documents:Vec<String>=sqlx::query_scalar("SELECT DISTINCT document_key FROM kb_ingestion_jobs WHERE kb_id=$1 AND target_id=$2 AND state='blocked' AND ($3::text IS NULL OR error_code=$3)")
            .bind(&target.key.kb_id).bind(&target.key.target_id).bind(error_code).fetch_all(&mut *tx).await?;
        sqlx::query("UPDATE kb_ingestion_jobs SET state='queued',error_code=NULL,run_after=clock_timestamp() WHERE kb_id=$1 AND target_id=$2 AND state='blocked' AND document_key=ANY($3)")
            .bind(&target.key.kb_id).bind(&target.key.target_id).bind(&documents).execute(&mut *tx).await?;
        sqlx::query("UPDATE kb_ingestion_documents SET blocked=false,state=CASE WHEN desired_revision IS NULL THEN 'observed' WHEN published_revision=desired_revision THEN 'published' ELSE 'staged' END WHERE kb_id=$1 AND target_id=$2 AND blocked AND document_key=ANY($3)")
            .bind(&target.key.kb_id).bind(&target.key.target_id).bind(&documents).execute(&mut *tx).await?;
        audit(
            &mut tx,
            target,
            expected_epoch,
            "requeue_blocked",
            evidence,
            json!({"error_code":error_code,"documents":documents.len()}),
        )
        .await?;
        tx.commit().await?;
        Ok(documents.len() as u64)
    }
    async fn begin_review(
        &self,
        target: &TargetHandle,
        epoch: i64,
        evidence: &str,
    ) -> IngestionStateResult<StateTransaction> {
        if epoch < 0 || !bounded_text(evidence, 512) {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_state_transaction().await?;
        let row:(bool,i64,bool)=sqlx::query_as("SELECT paused,lease_epoch,coalesce(lease_owner IS NOT NULL AND lease_until>clock_timestamp(),false) FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2 FOR UPDATE")
            .bind(&target.key.kb_id).bind(&target.key.target_id).fetch_one(&mut *tx).await?;
        if !row.0 || row.1 != epoch || row.2 {
            return Err(IngestionStateError::Conflict);
        }
        Ok(tx)
    }
}
async fn audit(
    tx: &mut StateTransaction,
    target: &TargetHandle,
    epoch: i64,
    action: &str,
    evidence: &str,
    detail: Value,
) -> IngestionStateResult<()> {
    sqlx::query("INSERT INTO kb_ingestion_recovery_audit(event_id,kb_id,target_id,epoch,action,evidence_ref,detail) VALUES($1,$2,$3,$4,$5,$6,$7)")
        .bind(Uuid::new_v4()).bind(&target.key.kb_id).bind(&target.key.target_id).bind(epoch).bind(action).bind(evidence).bind(detail).execute(&mut **tx).await?;
    Ok(())
}
