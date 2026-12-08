//! Atomic source admission/checkpoints and bounded, attempt-fenced generic work queues.
use crate::ingestion_types::{
    bounded_batch, bounded_text, check_json_object, code_name, content_digest,
};
use crate::{
    IngestionStateError, IngestionStateResult, PgIngestionStore, TargetHandle, WorkerLease,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

/// Acquisition adapters supply eligible observations; storage never branches on a source ID.
pub struct SourceObservation {
    pub document_key: String,
    pub payload: Value,
    pub source_timestamp: Option<DateTime<Utc>>,
}
/// Compare-and-set a native checkpoint, including forward/backward IDs or time-window state.
pub struct CursorAdvance {
    pub name: String,
    pub expected: Option<Value>,
    pub next: Value,
}
/// Source-neutral stage names; acquisition-specific rules live in adapters.
#[derive(Clone, Copy)]
pub enum JobKind {
    Fetch,
    Construct,
    Embed,
    Publish,
    Reconcile,
}
impl JobKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Construct => "construct",
            Self::Embed => "embed",
            Self::Publish => "publish",
            Self::Reconcile => "reconcile",
        }
    }
}
/// Work keys are stable idempotency keys within target/kind, not random attempt IDs.
pub struct NewJob {
    pub document_key: String,
    pub kind: JobKind,
    pub work_key: String,
    pub payload: Value,
}
/// Private claim token protects against delayed completion by an earlier worker/attempt.
pub struct JobClaim {
    pub job_id: Uuid,
    pub document_key: String,
    pub payload: Value,
    pub attempts: i64,
    target: crate::TargetKey,
    token: Uuid,
}
/// A blocked job is terminal; retry schedules another fenced attempt.
#[derive(Clone)]
pub enum JobOutcome {
    Succeeded(Value),
    Retry {
        after_seconds: u32,
        error_code: String,
    },
    Blocked {
        error_code: String,
    },
}
/// Complete only the exact attempt capability returned by claim_jobs.
pub struct JobCompletion<'a> {
    pub claim: &'a JobClaim,
    pub outcome: JobOutcome,
}
impl PgIngestionStore {
    /// Admission, fetch jobs, exact native cursor and observed bounds commit together or not at all.
    pub async fn commit_discovery_batch(
        &self,
        lease: &WorkerLease,
        cursor: CursorAdvance,
        observations: &[SourceObservation],
    ) -> IngestionStateResult<()> {
        bounded_batch(observations.len())?;
        if !code_name(&cursor.name, 80)
            || serde_json::to_vec(&cursor.next)
                .map_err(|_| IngestionStateError::InvalidInput)?
                .len()
                > 65536
        {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut keys = HashSet::new();
        let mut records = Vec::with_capacity(observations.len());
        let mut bytes = 0;
        for row in observations {
            if !bounded_text(&row.document_key, 512) || !keys.insert(&row.document_key) {
                return Err(IngestionStateError::InvalidInput);
            }
            bytes +=
                check_json_object(&row.payload, 1024 * 1024)? + row.document_key.len() * 2 + 256;
            if bytes > 8 * 1024 * 1024 {
                return Err(IngestionStateError::InvalidInput);
            }
            records.push(json!({"document_key":row.document_key,"payload":row.payload,"source_timestamp":row.source_timestamp,"work_key":content_digest(&json!([row.document_key,row.payload]))}));
        }
        let records = Value::Array(records);
        if records.to_string().len() > 8 * 1024 * 1024 {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        let current:Option<Value>=sqlx::query_scalar("SELECT cursor_value FROM kb_ingestion_checkpoints WHERE kb_id=$1 AND target_id=$2 AND checkpoint_name=$3")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&cursor.name).fetch_optional(&mut *tx).await?;
        if current != cursor.expected {
            return Err(IngestionStateError::CursorConflict);
        }
        let new_count:i64=sqlx::query_scalar("SELECT count(*) FROM jsonb_to_recordset($3) AS r(document_key text) WHERE NOT EXISTS(SELECT 1 FROM kb_ingestion_documents d WHERE d.kb_id=$1 AND d.target_id=$2 AND d.document_key=r.document_key)")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&records).fetch_one(&mut *tx).await?;
        let admitted=sqlx::query("UPDATE kb_ingestion_targets SET admitted_documents=admitted_documents+$3 WHERE kb_id=$1 AND target_id=$2 AND admitted_documents<=max_documents-$3")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(new_count).execute(&mut *tx).await?.rows_affected();
        if admitted != 1 {
            return Err(IngestionStateError::TargetLimit);
        }
        sqlx::query("INSERT INTO kb_ingestion_documents(kb_id,target_id,document_key,source_payload,source_timestamp) SELECT $1,$2,document_key,payload,source_timestamp FROM jsonb_to_recordset($3) AS r(document_key text,payload jsonb,source_timestamp timestamptz) ON CONFLICT(kb_id,target_id,document_key) DO UPDATE SET source_payload=excluded.source_payload,source_timestamp=excluded.source_timestamp,observed_at=clock_timestamp()")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&records).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO kb_ingestion_jobs(job_id,kb_id,target_id,document_key,kind,work_key,payload) SELECT gen_random_uuid(),$1,$2,r.document_key,'fetch',r.work_key,r.payload FROM jsonb_to_recordset($3) AS r(document_key text,work_key text,payload jsonb) JOIN kb_ingestion_documents d ON d.kb_id=$1 AND d.target_id=$2 AND d.document_key=r.document_key WHERE NOT d.blocked ON CONFLICT(kb_id,target_id,kind,work_key) DO NOTHING")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&records).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO kb_ingestion_checkpoints(kb_id,target_id,checkpoint_name,cursor_value) VALUES($1,$2,$3,$4) ON CONFLICT(kb_id,target_id,checkpoint_name) DO UPDATE SET cursor_value=excluded.cursor_value,updated_at=clock_timestamp()")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&cursor.name).bind(&cursor.next).execute(&mut *tx).await?;
        let minimum = observations.iter().filter_map(|r| r.source_timestamp).min();
        let maximum = observations.iter().filter_map(|r| r.source_timestamp).max();
        sqlx::query("UPDATE kb_ingestion_progress SET source_from=least(source_from,$3),source_to=greatest(source_to,$4),resume_cursor=resume_cursor||jsonb_build_object($5::text,$6::jsonb),coverage_verified=false,observed_at=clock_timestamp() WHERE kb_id=$1 AND target_id=$2")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(minimum).bind(maximum).bind(&cursor.name).bind(&cursor.next).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }
    /// Stable keys are idempotent; conflicting payloads or missing/blocked documents roll back.
    pub async fn enqueue_jobs(
        &self,
        lease: &WorkerLease,
        jobs: &[NewJob],
    ) -> IngestionStateResult<()> {
        let mut tx = self.begin_target_write(lease).await?;
        insert_jobs(&mut tx, &lease.target.key, jobs).await?;
        self.commit_target_write(tx, lease).await
    }
    /// Reclaim previous-generation running jobs.
    pub async fn claim_jobs(
        &self,
        lease: &WorkerLease,
        kind: JobKind,
        limit: u32,
    ) -> IngestionStateResult<Vec<JobClaim>> {
        self.claim_scoped_jobs(lease, kind, limit, None).await
    }
    /// A finite document ingestion call must not claim unrelated source work.
    pub async fn claim_document_jobs(
        &self,
        lease: &WorkerLease,
        kind: JobKind,
        document_key: &str,
        limit: u32,
    ) -> IngestionStateResult<Vec<JobClaim>> {
        if !bounded_text(document_key, 512) {
            return Err(IngestionStateError::InvalidInput);
        }
        self.claim_scoped_jobs(lease, kind, limit, Some(document_key))
            .await
    }
    async fn claim_scoped_jobs(
        &self,
        lease: &WorkerLease,
        kind: JobKind,
        limit: u32,
        document_key: Option<&str>,
    ) -> IngestionStateResult<Vec<JobClaim>> {
        if !(1..=1000).contains(&limit) {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        let rows=sqlx::query_as::<_,(Uuid,String,Value,i64,Uuid)>("WITH candidates AS (SELECT j.job_id FROM kb_ingestion_jobs j JOIN kb_ingestion_documents d USING(kb_id,target_id,document_key) WHERE j.kb_id=$1 AND j.target_id=$2 AND j.kind=$3 AND ($6::text IS NULL OR j.document_key=$6) AND NOT d.blocked AND ((j.state='queued' AND j.run_after<=clock_timestamp()) OR (j.state='running' AND j.claim_epoch<>$4)) ORDER BY j.run_after,j.job_id LIMIT $5 FOR UPDATE OF j SKIP LOCKED) UPDATE kb_ingestion_jobs j SET state='running',claim_epoch=$4,claim_token=gen_random_uuid(),attempts=attempts+1 FROM candidates c WHERE j.job_id=c.job_id RETURNING j.job_id,j.document_key,j.payload,j.attempts,j.claim_token")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(kind.as_str()).bind(lease.epoch).bind(i64::from(limit)).bind(document_key).fetch_all(&mut *tx).await?;
        self.commit_target_write(tx, lease).await?;
        Ok(rows
            .into_iter()
            .map(
                |(job_id, document_key, payload, attempts, token)| JobClaim {
                    job_id,
                    document_key,
                    payload,
                    attempts,
                    target: lease.target.key.clone(),
                    token,
                },
            )
            .collect())
    }
    /// Checkpoint outcomes and enqueue the next stage atomically; any stale claim rolls back all.
    pub async fn complete_jobs(
        &self,
        lease: &WorkerLease,
        completions: &[JobCompletion<'_>],
        followups: &[NewJob],
    ) -> IngestionStateResult<()> {
        let mut tx = self.begin_target_write(lease).await?;
        write_job_completions(&mut tx, lease, completions, followups).await?;
        self.commit_target_write(tx, lease).await
    }
    /// Skip one document whose source data cannot be ingested: block the document and every
    /// unfinished job for it with `error_code`, so the run continues and no queued work is left
    /// behind. Already published rows stay searchable; `requeue_blocked_documents` undoes this.
    pub async fn block_document_work(
        &self,
        lease: &WorkerLease,
        document_key: &str,
        error_code: &str,
    ) -> IngestionStateResult<()> {
        if !bounded_text(document_key, 512) || !code_name(error_code, 80) {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        let changed=sqlx::query("UPDATE kb_ingestion_documents SET blocked=true,state='blocked' WHERE kb_id=$1 AND target_id=$2 AND document_key=$3")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(IngestionStateError::NotReady);
        }
        sqlx::query("UPDATE kb_ingestion_jobs SET state='blocked',error_code=$4,claim_token=NULL,claim_epoch=NULL WHERE kb_id=$1 AND target_id=$2 AND document_key=$3 AND state IN ('queued','running')")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(error_code).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }
    /// Unfinished (queued or running) fetch and construct jobs; served by the due-job index.
    pub async fn unfinished_job_counts(
        &self,
        target: &TargetHandle,
    ) -> IngestionStateResult<(i64, i64)> {
        Ok(sqlx::query_as("SELECT count(*) FILTER (WHERE kind='fetch'),count(*) FILTER (WHERE kind='construct') FROM kb_ingestion_jobs WHERE kb_id=$1 AND target_id=$2 AND kind IN ('fetch','construct') AND state IN ('queued','running')")
            .bind(&target.key.kb_id).bind(&target.key.target_id).fetch_one(&self.pool).await?)
    }
    /// Total admission is monotonic: retries, deletion and blocked documents do not refund slots.
    pub async fn admitted_documents(&self, target: &TargetHandle) -> IngestionStateResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT admitted_documents FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .fetch_one(&self.pool)
        .await?)
    }
}
pub(crate) async fn insert_jobs(
    tx: &mut crate::StateTransaction,
    target: &crate::TargetKey,
    jobs: &[NewJob],
) -> IngestionStateResult<()> {
    bounded_batch(jobs.len())?;
    let mut rows = Vec::new();
    let mut bytes = 0;
    for job in jobs {
        if !bounded_text(&job.document_key, 512) || !bounded_text(&job.work_key, 512) {
            return Err(IngestionStateError::InvalidInput);
        }
        bytes += check_json_object(&job.payload, 1024 * 1024)?
            + job.document_key.len() * 2
            + job.work_key.len() * 2
            + 128;
        if bytes > 8 * 1024 * 1024 {
            return Err(IngestionStateError::InvalidInput);
        }
        rows.push(json!({"document_key":job.document_key,"kind":job.kind.as_str(),"work_key":job.work_key,"payload":job.payload}));
    }
    let rows = Value::Array(rows);
    if rows.to_string().len() > 8 * 1024 * 1024 {
        return Err(IngestionStateError::InvalidInput);
    }
    let admitted:i64=sqlx::query_scalar("SELECT count(*) FROM jsonb_to_recordset($3) AS r(document_key text) JOIN kb_ingestion_documents d ON d.kb_id=$1 AND d.target_id=$2 AND d.document_key=r.document_key WHERE NOT d.blocked")
        .bind(&target.kb_id).bind(&target.target_id).bind(&rows).fetch_one(&mut **tx).await?;
    if admitted != jobs.len() as i64 {
        return Err(IngestionStateError::NotReady);
    }
    sqlx::query("INSERT INTO kb_ingestion_jobs(job_id,kb_id,target_id,document_key,kind,work_key,payload) SELECT gen_random_uuid(),$1,$2,r.document_key,r.kind,r.work_key,r.payload FROM jsonb_to_recordset($3) AS r(document_key text,kind text,work_key text,payload jsonb) JOIN kb_ingestion_documents d ON d.kb_id=$1 AND d.target_id=$2 AND d.document_key=r.document_key WHERE NOT d.blocked ON CONFLICT(kb_id,target_id,kind,work_key) DO NOTHING")
        .bind(&target.kb_id).bind(&target.target_id).bind(&rows).execute(&mut **tx).await?;
    let matches:i64=sqlx::query_scalar("SELECT count(*) FROM jsonb_to_recordset($3) AS r(document_key text,kind text,work_key text,payload jsonb) JOIN kb_ingestion_jobs j ON j.kb_id=$1 AND j.target_id=$2 AND j.kind=r.kind AND j.work_key=r.work_key AND j.document_key=r.document_key AND j.payload=r.payload")
        .bind(&target.kb_id).bind(&target.target_id).bind(&rows).fetch_one(&mut **tx).await?;
    if matches != jobs.len() as i64 {
        return Err(IngestionStateError::Conflict);
    }
    Ok(())
}

pub(crate) async fn write_job_completions(
    tx: &mut crate::StateTransaction,
    lease: &WorkerLease,
    completions: &[JobCompletion<'_>],
    followups: &[NewJob],
) -> IngestionStateResult<()> {
    bounded_batch(completions.len())?;
    let mut ids = HashSet::new();
    let mut records = Vec::new();
    let mut bytes = 0;
    for completion in completions {
        if completion.claim.target != lease.target.key || !ids.insert(completion.claim.job_id) {
            return Err(IngestionStateError::StaleJob);
        }
        let (state, result, after, code) = match &completion.outcome {
            JobOutcome::Succeeded(value) => {
                bytes += check_json_object(value, 1024 * 1024)? + 512;
                if bytes > 8 * 1024 * 1024 {
                    return Err(IngestionStateError::InvalidInput);
                }
                ("succeeded", value.clone(), 0, None)
            }
            JobOutcome::Retry {
                after_seconds,
                error_code,
            } => {
                if !(1..=604800).contains(after_seconds) || !code_name(error_code, 80) {
                    return Err(IngestionStateError::InvalidInput);
                }
                ("queued", Value::Null, *after_seconds, Some(error_code))
            }
            JobOutcome::Blocked { error_code } => {
                if !code_name(error_code, 80) {
                    return Err(IngestionStateError::InvalidInput);
                }
                ("blocked", Value::Null, 0, Some(error_code))
            }
        };
        records.push(json!({"job_id":completion.claim.job_id,"token":completion.claim.token,"state":state,"result":result,"delay_seconds":after,"code":code}));
    }
    let records = Value::Array(records);
    if records.to_string().len() > 8 * 1024 * 1024 {
        return Err(IngestionStateError::InvalidInput);
    }
    let changed=sqlx::query("UPDATE kb_ingestion_jobs j SET state=r.state,result=r.result,error_code=r.code,run_after=clock_timestamp()+make_interval(secs=>r.delay_seconds),claim_token=NULL,claim_epoch=NULL FROM jsonb_to_recordset($3) AS r(job_id uuid,token uuid,state text,result jsonb,code text,delay_seconds double precision) WHERE j.kb_id=$1 AND j.target_id=$2 AND j.job_id=r.job_id AND j.state='running' AND j.claim_token=r.token AND j.claim_epoch=$4")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(records).bind(lease.epoch).execute(&mut **tx).await?.rows_affected();
    if changed != completions.len() as u64 {
        return Err(IngestionStateError::StaleJob);
    }
    insert_jobs(tx, &lease.target.key, followups).await?;
    Ok(())
}
