//! Persistent, generation-fenced worker leases and immutable target ownership.
use crate::{
    IngestionStateError, IngestionStateResult, PgIngestionStore, StateTransaction,
    TargetDefinition, TargetHandle, TargetKey,
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

/// Nonserializable worker capability; stale processes cannot manufacture the next generation.
pub struct WorkerLease {
    pub(crate) target: TargetHandle,
    pub(crate) owner: Uuid,
    pub(crate) epoch: i64,
}
impl WorkerLease {
    /// The immutable registration pinned to this private worker capability.
    pub fn target(&self) -> &TargetHandle {
        &self.target
    }
}
/// Observed bounds/native cursor, not a promise of continuous historical coverage.
#[derive(sqlx::FromRow)]
pub struct ProgressSnapshot {
    pub source_from: Option<DateTime<Utc>>,
    pub source_to: Option<DateTime<Utc>>,
    pub timestamp_basis: String,
    pub resume_cursor: Value,
    pub coverage_verified: bool,
    pub last_success_at: Option<DateTime<Utc>>,
    pub observed_at: DateTime<Utc>,
}
impl PgIngestionStore {
    /// Open only an already approved target; never create/adopt a namespace.
    /// Targets registered before budgets were removed still carry a `budget_id`, which is ignored.
    pub async fn open_registered_target(
        &self,
        definition: TargetDefinition,
    ) -> IngestionStateResult<TargetHandle> {
        let expected = definition.identity()?;
        let actual: Option<Value> = sqlx::query_scalar(
            "SELECT identity - 'budget_id' FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2 AND region=$3 AND namespace=$4 AND max_documents=$5",
        )
        .bind(&definition.key.kb_id)
        .bind(&definition.key.target_id)
        .bind(&definition.region).bind(&definition.namespace).bind(definition.max_documents)
        .fetch_optional(&self.pool)
        .await?;
        if actual.as_ref() != Some(&expected) {
            return Err(IngestionStateError::TargetMismatch);
        }
        Ok(TargetHandle {
            key: definition.key,
            embedding: definition.embedding,
        })
    }
    /// Registration never changes an existing model, admission cap or namespace owner.
    pub async fn register_target(
        &self,
        definition: TargetDefinition,
    ) -> IngestionStateResult<TargetHandle> {
        let identity = definition.identity()?;
        let mut tx = self.begin_state_transaction().await?;
        sqlx::query("INSERT INTO kb_ingestion_targets(kb_id,target_id,identity,region,namespace,max_documents) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
            .bind(&definition.key.kb_id).bind(&definition.key.target_id).bind(&identity).bind(&definition.region).bind(&definition.namespace).bind(definition.max_documents).execute(&mut *tx).await?;
        let saved: Option<Value> = sqlx::query_scalar(
            "SELECT identity - 'budget_id' FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2 FOR UPDATE",
        )
        .bind(&definition.key.kb_id)
        .bind(&definition.key.target_id)
        .fetch_optional(&mut *tx)
        .await?;
        if saved.as_ref() != Some(&identity) {
            return Err(IngestionStateError::TargetMismatch);
        }
        sqlx::query("INSERT INTO kb_ingestion_progress(kb_id,target_id,timestamp_basis) VALUES($1,$2,$3) ON CONFLICT DO NOTHING").bind(&definition.key.kb_id).bind(&definition.key.target_id).bind(definition.timestamp_basis.as_str()).execute(&mut *tx).await?;
        let basis: String = sqlx::query_scalar(
            "SELECT timestamp_basis FROM kb_ingestion_progress WHERE kb_id=$1 AND target_id=$2",
        )
        .bind(&definition.key.kb_id)
        .bind(&definition.key.target_id)
        .fetch_one(&mut *tx)
        .await?;
        if basis != definition.timestamp_basis.as_str() {
            return Err(IngestionStateError::TargetMismatch);
        }
        tx.commit().await?;
        Ok(TargetHandle {
            key: definition.key,
            embedding: definition.embedding,
        })
    }
    /// Claim one target across hosts; a new owner increments the fence and recovers old jobs.
    pub async fn acquire_worker_lease(
        &self,
        target: &TargetHandle,
        seconds: u32,
    ) -> IngestionStateResult<WorkerLease> {
        lease_seconds(seconds)?;
        let mut tx = self.begin_state_transaction().await?;
        sqlx::query(
            "SELECT kb_id FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2 FOR UPDATE",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .fetch_one(&mut *tx)
        .await?;
        let paused: bool = sqlx::query_scalar(
            "SELECT paused FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .fetch_one(&mut *tx)
        .await?;
        if paused {
            return Err(IngestionStateError::TargetPaused);
        }
        let owner = Uuid::new_v4();
        let epoch:Option<i64>=sqlx::query_scalar("UPDATE kb_ingestion_targets SET lease_owner=$3,lease_epoch=lease_epoch+1,lease_until=clock_timestamp()+make_interval(secs=>$4) WHERE kb_id=$1 AND target_id=$2 AND (lease_owner IS NULL OR lease_until<=clock_timestamp()) RETURNING lease_epoch")
            .bind(&target.key.kb_id).bind(&target.key.target_id).bind(owner).bind(f64::from(seconds)).fetch_optional(&mut *tx).await?;
        let epoch = epoch.ok_or(IngestionStateError::LeaseBusy)?;
        tx.commit().await?;
        Ok(WorkerLease {
            target: target.clone(),
            owner,
            epoch,
        })
    }
    /// Renewal requires the still-live generation; expired workers must acquire a new fence.
    pub async fn renew_worker_lease(
        &self,
        lease: &WorkerLease,
        seconds: u32,
    ) -> IngestionStateResult<()> {
        lease_seconds(seconds)?;
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query("UPDATE kb_ingestion_targets SET lease_until=clock_timestamp()+make_interval(secs=>$3) WHERE kb_id=$1 AND target_id=$2").bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(f64::from(seconds)).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }
    /// Release supervision only; claimed jobs remain durable.
    pub async fn release_worker_lease(&self, lease: WorkerLease) -> IngestionStateResult<()> {
        let mut tx = self.begin_target_write(&lease).await?;
        let changed=sqlx::query("UPDATE kb_ingestion_targets SET lease_owner=NULL,lease_until=NULL WHERE kb_id=$1 AND target_id=$2 AND lease_owner=$3 AND lease_epoch=$4 AND lease_until>clock_timestamp()")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(lease.owner).bind(lease.epoch).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(IngestionStateError::LeaseLost);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Persist an operator-review stop and revoke the current worker; no automatic resume API.
    /// New ownership is refused until an operator resumes the target.
    pub async fn pause_target(
        &self,
        lease: &WorkerLease,
        error_code: &str,
    ) -> IngestionStateResult<()> {
        if !crate::ingestion_types::code_name(error_code, 80) {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        let changed=sqlx::query("UPDATE kb_ingestion_targets SET paused=true,pause_code=$5,lease_owner=NULL,lease_until=NULL WHERE kb_id=$1 AND target_id=$2 AND lease_owner=$3 AND lease_epoch=$4 AND lease_until>clock_timestamp()")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(lease.owner).bind(lease.epoch).bind(error_code).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(IngestionStateError::LeaseLost);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Read observed bounds and exact native cursors without claiming a worker lease.
    pub async fn read_progress(&self, key: &TargetKey) -> IngestionStateResult<ProgressSnapshot> {
        Ok(sqlx::query_as("SELECT source_from,source_to,timestamp_basis,resume_cursor,coverage_verified,last_success_at,observed_at FROM kb_ingestion_progress WHERE kb_id=$1 AND target_id=$2").bind(&key.kb_id).bind(&key.target_id).fetch_one(&self.pool).await?)
    }
    pub(crate) async fn begin_target_write(
        &self,
        lease: &WorkerLease,
    ) -> IngestionStateResult<StateTransaction> {
        let mut tx = self.begin_state_transaction().await?;
        // Recheck the database clock after acquiring the row, not before lock waits.
        sqlx::query(
            "SELECT kb_id FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2 FOR UPDATE",
        )
        .bind(&lease.target.key.kb_id)
        .bind(&lease.target.key.target_id)
        .fetch_one(&mut *tx)
        .await?;
        check_worker_fence(&mut tx, lease).await?;
        Ok(tx)
    }
    pub(crate) async fn commit_target_write(
        &self,
        mut tx: StateTransaction,
        lease: &WorkerLease,
    ) -> IngestionStateResult<()> {
        check_worker_fence(&mut tx, lease).await?;
        tx.commit().await?;
        Ok(())
    }
}
async fn check_worker_fence(
    tx: &mut StateTransaction,
    lease: &WorkerLease,
) -> IngestionStateResult<()> {
    let valid:bool=sqlx::query_scalar("SELECT coalesce(lease_owner=$3 AND lease_epoch=$4 AND lease_until>clock_timestamp() AND NOT paused,false) FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2")
        .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(lease.owner).bind(lease.epoch).fetch_one(&mut **tx).await?;
    if !valid {
        return Err(IngestionStateError::LeaseLost);
    }
    Ok(())
}
fn lease_seconds(seconds: u32) -> IngestionStateResult<()> {
    if !(1..=3600).contains(&seconds) {
        Err(IngestionStateError::InvalidInput)
    } else {
        Ok(())
    }
}
