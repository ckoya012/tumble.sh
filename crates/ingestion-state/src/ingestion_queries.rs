//! Bounded acquisition/recovery queries; source protocols remain outside the store.
use crate::ingestion_types::{bounded_text, check_json_object};
use crate::{
    CacheKind, IngestionStateError, IngestionStateResult, PgIngestionStore, StagedChunk,
    TargetHandle, WorkerLease,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

pub struct DiscoveryCandidate {
    pub key: String,
    pub payload: Value,
    pub retry_at: DateTime<Utc>,
}

pub struct StagedRevision {
    pub revision: String,
    pub chunks: Vec<StagedChunk>,
}

impl PgIngestionStore {
    /// Persist unadmitted observations BEFORE advancing discovery; never consumes/refunds slots.
    pub async fn save_candidates(
        &self,
        lease: &WorkerLease,
        candidates: &[DiscoveryCandidate],
    ) -> IngestionStateResult<()> {
        if candidates.len() > 1000 {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut rows = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut bytes = 0;
        for candidate in candidates {
            if !bounded_text(&candidate.key, 512) || !seen.insert(&candidate.key) {
                return Err(IngestionStateError::InvalidInput);
            }
            bytes += check_json_object(&candidate.payload, 1024 * 1024)? + 1024;
            if bytes > 8 * 1024 * 1024 {
                return Err(IngestionStateError::InvalidInput);
            }
            rows.push(json!({
                "key": candidate.key,
                "payload": candidate.payload,
                "retry_at": candidate.retry_at
            }));
        }
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query(
            "INSERT INTO kb_ingestion_candidates (kb_id, target_id, candidate_key, payload, retry_at) \
             SELECT $1, $2, key, payload, retry_at \
             FROM jsonb_to_recordset($3) AS r(key text, payload jsonb, retry_at timestamptz) \
             ON CONFLICT (kb_id, target_id, candidate_key) \
             DO UPDATE SET payload = excluded.payload, retry_at = excluded.retry_at",
        )
        .bind(&lease.target.key.kb_id)
        .bind(&lease.target.key.target_id)
        .bind(Value::Array(rows))
        .execute(&mut *tx)
        .await?;
        self.commit_target_write(tx, lease).await
    }

    /// Single target owner schedules these candidates; this projection is not a work claim.
    pub async fn due_candidates(
        &self,
        target: &TargetHandle,
        limit: u32,
    ) -> IngestionStateResult<Vec<String>> {
        if !(1..=1000).contains(&limit) {
            return Err(IngestionStateError::InvalidInput);
        }
        Ok(sqlx::query_scalar(
            "SELECT candidate_key FROM kb_ingestion_candidates \
             WHERE kb_id = $1 AND target_id = $2 AND retry_at <= clock_timestamp() \
             ORDER BY retry_at, candidate_key LIMIT $3",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?)
    }

    /// Due candidates with their payloads, in the same order as `due_candidates`.
    pub async fn due_candidate_payloads(
        &self,
        target: &TargetHandle,
        limit: u32,
    ) -> IngestionStateResult<Vec<(String, Value)>> {
        if !(1..=1000).contains(&limit) {
            return Err(IngestionStateError::InvalidInput);
        }
        Ok(sqlx::query_as(
            "SELECT candidate_key, payload FROM kb_ingestion_candidates \
             WHERE kb_id = $1 AND target_id = $2 AND retry_at <= clock_timestamp() \
             ORDER BY retry_at, candidate_key LIMIT $3",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?)
    }

    /// Drop a finished source generation's per-item cache rows and succeeded child fetch jobs.
    /// Callers name the exact keys that are no longer needed (for HN, one generation's comment
    /// nodes and comment fetch jobs after its construction completed). Root jobs are kept so
    /// the same work key stays deduplicated. Exact keys use the primary and unique indexes; a
    /// prefix match would scan every source row of the target for each document.
    pub async fn prune_source_generation(
        &self,
        lease: &WorkerLease,
        document_key: &str,
        cache_keys: &[String],
        work_keys: &[String],
    ) -> IngestionStateResult<()> {
        if !bounded_text(document_key, 512)
            || cache_keys.iter().any(|key| !bounded_text(key, 2048))
            || work_keys.iter().any(|key| !bounded_text(key, 512))
        {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        for keys in cache_keys.chunks(1000) {
            sqlx::query("DELETE FROM kb_ingestion_cache WHERE kb_id=$1 AND target_id=$2 AND kind='source' AND cache_key = ANY($3)")
                .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(keys).execute(&mut *tx).await?;
        }
        for keys in work_keys.chunks(1000) {
            sqlx::query("DELETE FROM kb_ingestion_jobs WHERE kb_id=$1 AND target_id=$2 AND kind='fetch' AND work_key = ANY($4) AND document_key=$3 AND state='succeeded'")
                .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(keys).execute(&mut *tx).await?;
        }
        self.commit_target_write(tx, lease).await
    }

    /// Only acknowledge after source admission or another durable retry decision.
    pub async fn finish_candidates(
        &self,
        lease: &WorkerLease,
        keys: &[String],
    ) -> IngestionStateResult<()> {
        if keys.len() > 1000 {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query(
            "DELETE FROM kb_ingestion_candidates \
             WHERE kb_id = $1 AND target_id = $2 AND candidate_key = ANY($3)",
        )
        .bind(&lease.target.key.kb_id)
        .bind(&lease.target.key.target_id)
        .bind(keys)
        .execute(&mut *tx)
        .await?;
        self.commit_target_write(tx, lease).await
    }

    /// Bulk private cache projection for traversing a completed source graph.
    pub async fn read_cached_records(
        &self,
        target: &TargetHandle,
        kind: CacheKind,
        keys: &[String],
    ) -> IngestionStateResult<Vec<(String, Value)>> {
        if keys.len() > 1000 || keys.iter().any(|key| !bounded_text(key, 2048)) {
            return Err(IngestionStateError::InvalidInput);
        }
        // Both reads use one snapshot: a concurrent refresh cannot grow rows after sizing.
        let mut tx = self.begin_state_transaction().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let bytes: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(octet_length(payload::text)), 0)::bigint \
             FROM kb_ingestion_cache \
             WHERE kb_id = $1 AND target_id = $2 AND kind = $3 AND cache_key = ANY($4) \
               AND (expires_at IS NULL OR expires_at > clock_timestamp())",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(kind.as_str())
        .bind(keys)
        .fetch_one(&mut *tx)
        .await?;
        if bytes > 8 * 1024 * 1024 {
            return Err(IngestionStateError::InvalidInput);
        }
        let rows = sqlx::query_as(
            "SELECT cache_key, payload FROM kb_ingestion_cache \
             WHERE kb_id = $1 AND target_id = $2 AND kind = $3 AND cache_key = ANY($4) \
               AND (expires_at IS NULL OR expires_at > clock_timestamp())",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(kind.as_str())
        .bind(keys)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(rows)
    }

    pub async fn document_exists(
        &self,
        target: &TargetHandle,
        key: &str,
    ) -> IngestionStateResult<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM kb_ingestion_documents \
             WHERE kb_id = $1 AND target_id = $2 AND document_key = $3)",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(key)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Readiness is checked again by stage_document inside the fenced write transaction.
    /// True when the document exists and is blocked; blocked documents accept no new jobs.
    pub async fn document_blocked(
        &self,
        target: &TargetHandle,
        key: &str,
    ) -> IngestionStateResult<bool> {
        Ok(sqlx::query_scalar(
            "SELECT coalesce((SELECT blocked FROM kb_ingestion_documents \
             WHERE kb_id = $1 AND target_id = $2 AND document_key = $3), false)",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(key)
        .fetch_one(&self.pool)
        .await?)
    }
    pub async fn source_ready(
        &self,
        target: &TargetHandle,
        key: &str,
    ) -> IngestionStateResult<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS( \
                 SELECT 1 FROM kb_ingestion_documents \
                 WHERE kb_id = $1 AND target_id = $2 AND document_key = $3 AND NOT blocked \
             ) AND NOT EXISTS( \
                 SELECT 1 FROM kb_ingestion_jobs \
                 WHERE kb_id = $1 AND target_id = $2 AND document_key = $3 \
                   AND kind = 'fetch' AND state <> 'succeeded' \
             )",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(key)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn desired_revision(
        &self,
        target: &TargetHandle,
        key: &str,
    ) -> IngestionStateResult<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT desired_revision FROM kb_ingestion_documents \
             WHERE kb_id = $1 AND target_id = $2 AND document_key = $3",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(key)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Resume immutable staged inputs before rebuilding; never change them after a crash.
    pub async fn staged_revision(
        &self,
        target: &TargetHandle,
        key: &str,
    ) -> IngestionStateResult<Option<StagedRevision>> {
        let revision: Option<String> = sqlx::query_scalar(
            "SELECT desired_revision FROM kb_ingestion_documents \
             WHERE kb_id = $1 AND target_id = $2 AND document_key = $3 \
               AND state = 'staged' AND NOT blocked",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(key)
        .fetch_optional(&self.pool)
        .await?
        .flatten();

        let Some(revision) = revision else {
            return Ok(None);
        };

        let bytes: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(octet_length(text_content) + octet_length(attributes::text)), 0)::bigint \
             FROM kb_ingestion_chunks \
             WHERE kb_id = $1 AND target_id = $2 AND document_key = $3 AND revision = $4",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(key)
        .bind(&revision)
        .fetch_one(&self.pool)
        .await?;

        if bytes > 16 * 1024 * 1024 {
            return Err(IngestionStateError::InvalidInput);
        }

        let rows: Vec<(String, String, Value)> = sqlx::query_as(
            "SELECT chunk_key, text_content, attributes FROM kb_ingestion_chunks \
             WHERE kb_id = $1 AND target_id = $2 AND document_key = $3 AND revision = $4 \
             ORDER BY chunk_key LIMIT 10001",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(key)
        .bind(&revision)
        .fetch_all(&self.pool)
        .await?;

        if rows.is_empty() || rows.len() > 10000 {
            return Err(IngestionStateError::NotReady);
        }

        Ok(Some(StagedRevision {
            revision,
            chunks: rows
                .into_iter()
                .map(|(chunk_key, text, attributes)| StagedChunk {
                    chunk_key,
                    text,
                    attributes,
                })
                .collect(),
        }))
    }

    /// Scheduled refresh complements lossy upstream update hints. No source-name branches.
    /// Only documents whose source timestamp is within `recent_seconds` are refreshed; older
    /// ones change rarely and are still refreshed through upstream update hints.
    pub async fn due_document_refreshes(
        &self,
        target: &TargetHandle,
        cache_prefix: &str,
        age_seconds: u32,
        recent_seconds: u32,
        limit: u32,
    ) -> IngestionStateResult<Vec<String>> {
        if age_seconds == 0 || recent_seconds == 0 || !(1..=1000).contains(&limit) {
            return Err(IngestionStateError::InvalidInput);
        }
        Ok(sqlx::query_scalar(
            "SELECT d.document_key \
             FROM kb_ingestion_documents d \
             LEFT JOIN kb_ingestion_cache c \
               ON c.kb_id = d.kb_id AND c.target_id = d.target_id \
                  AND c.kind = 'source' AND c.cache_key = $3 || d.document_key \
             WHERE d.kb_id = $1 AND d.target_id = $2 AND NOT d.blocked \
               AND d.source_timestamp > clock_timestamp() - make_interval(secs => $6) \
               AND (c.cache_key IS NULL OR c.fetched_at < clock_timestamp() - make_interval(secs => $4)) \
             ORDER BY c.fetched_at NULLS FIRST, d.document_key \
             LIMIT $5",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(cache_prefix)
        .bind(f64::from(age_seconds))
        .bind(i64::from(limit))
        .bind(f64::from(recent_seconds))
        .fetch_all(&self.pool)
        .await?)
    }

    /// Operator report is PostgreSQL-only and never loads provider credentials or source bodies.
    pub async fn pipeline_report(&self, target: &TargetHandle) -> IngestionStateResult<Value> {
        let mut value: Value = sqlx::query_scalar(
            "SELECT jsonb_build_object( \
                 'backend', 'postgres', \
                 'lease_active', coalesce(lease_owner IS NOT NULL AND lease_until > clock_timestamp(), false), \
                 'target', identity, \
                 'max_documents', CASE WHEN max_documents = 9223372036854775807 THEN NULL ELSE max_documents END, \
                 'admitted_documents', admitted_documents, \
                 'paused', paused, \
                 'pause_code', pause_code, \
                 'blocked_jobs', (SELECT coalesce(jsonb_object_agg(error_code, total), '{}'::jsonb) FROM ( \
                     SELECT coalesce(error_code, 'unknown') AS error_code, count(*) AS total FROM kb_ingestion_jobs \
                     WHERE kb_id = $1 AND target_id = $2 AND state = 'blocked' GROUP BY 1) blocked_codes), \
                 'threads', jsonb_build_object( \
                     'pending', (SELECT count(*) FROM kb_ingestion_documents WHERE kb_id = $1 AND target_id = $2 AND state = 'observed'), \
                     'ready', (SELECT count(*) FROM kb_ingestion_documents WHERE kb_id = $1 AND target_id = $2 AND state = 'staged'), \
                     'published', (SELECT count(*) FROM kb_ingestion_documents WHERE kb_id = $1 AND target_id = $2 AND state = 'published'), \
                     'searchable', (SELECT count(*) FROM kb_ingestion_documents WHERE kb_id = $1 AND target_id = $2 AND published_revision IS NOT NULL), \
                     'blocked', (SELECT count(*) FROM kb_ingestion_documents WHERE kb_id = $1 AND target_id = $2 AND blocked) \
                 ), \
                 'chunks', (SELECT count(*) FROM kb_ingestion_chunks WHERE kb_id = $1 AND target_id = $2), \
                 'embedding_batches', jsonb_build_object( \
                     'open', (SELECT count(*) FROM kb_ingestion_embedding_batches WHERE kb_id = $1 AND target_id = $2), \
                     'requested_inputs', (SELECT count(*) FROM kb_ingestion_embedding_requests WHERE kb_id = $1 AND target_id = $2), \
                     'refused_inputs', (SELECT count(*) FROM kb_ingestion_embedding_blocks WHERE kb_id = $1 AND target_id = $2) \
                 ), \
                 'cached_embeddings', (SELECT count(*) FROM kb_ingestion_embeddings WHERE kb_id = $1 AND target_id = $2), \
                 'pending_comments', (SELECT count(*) FROM kb_ingestion_jobs WHERE kb_id = $1 AND target_id = $2 AND kind = 'fetch' AND state <> 'succeeded'), \
                 'queued_jobs', (SELECT count(*) FROM kb_ingestion_jobs WHERE kb_id = $1 AND target_id = $2 AND state IN ('queued', 'running')) \
             ) \
             FROM kb_ingestion_targets WHERE kb_id = $1 AND target_id = $2",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .fetch_one(&self.pool)
        .await?;

        let progress = self.read_progress(&target.key).await?;
        value["backfill_next"] = progress
            .resume_cursor
            .get("backfill_next")
            .cloned()
            .unwrap_or(Value::Null);
        value["incremental_next"] = progress
            .resume_cursor
            .get("incremental_next")
            .cloned()
            .unwrap_or(Value::Null);

        Ok(value)
    }
}
