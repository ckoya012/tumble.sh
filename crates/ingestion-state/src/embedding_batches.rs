//! Asynchronous embedding: staged documents wait for vectors from provider batches, then publish.
//!
//! A staged document's chunks name their embedding keys. Keys with no cached vector, no open
//! request and no block are "unrequested"; a caller submits them as one provider batch and
//! records it here. When the batch finishes, its vectors are stored and its rows deleted, so any
//! key it did not return is unrequested again. A staged document is publishable once every chunk
//! of its desired revision has a vector and its source work is complete.
//!
//! Index lookups, not joins: the queries here end their correlated subqueries with `OFFSET 0`.
//! Without it PostgreSQL turns `NOT EXISTS` and `LATERAL` into joins and picks the join plan from
//! table statistics. A fresh or recently filled target has none, so the planner assumes one row
//! per table and may scan every chunk of the target against every vector for each document (over
//! 40 minutes for 99 threads). `OFFSET 0` keeps each subquery a per-row lookup, so the outer
//! values become primary-key index conditions and the cost follows the rows actually examined.
use crate::content_cache::EmbeddingWork;
use crate::ingestion_types::{bounded_text, code_name};
use crate::{
    IngestionStateError, IngestionStateResult, PgIngestionStore, TargetHandle, WorkerLease,
};
use serde_json::{Value, json};

/// Counts that bound how much work waits for vectors.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct EmbeddingBacklog {
    /// Documents whose desired revision is staged and not yet published.
    pub staged_documents: i64,
    pub open_batches: i64,
    /// Inputs submitted in open batches.
    pub requested_inputs: i64,
}

fn embedding_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn batch_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl PgIngestionStore {
    /// Refresh planner statistics for the ingestion tables. Bulk staging fills them faster than
    /// autovacuum's analyze reacts, and other queries (publication, job claims) still choose
    /// join plans from these statistics. `ANALYZE` samples a bounded number of rows, so its cost
    /// does not grow with the table. Needs table ownership, which the migrating role has.
    pub async fn refresh_planner_statistics(&self) -> IngestionStateResult<()> {
        sqlx::query(
            "ANALYZE kb_ingestion_documents, kb_ingestion_chunks, kb_ingestion_embeddings, \
             kb_ingestion_jobs, kb_ingestion_candidates, kb_ingestion_cache, \
             kb_ingestion_embedding_requests, kb_ingestion_publications",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Inputs of staged documents that have no vector, no open request and no block, one per
    /// embedding key, oldest documents first.
    pub async fn unrequested_embeddings(
        &self,
        target: &TargetHandle,
        limit: u32,
    ) -> IngestionStateResult<Vec<EmbeddingWork>> {
        if !(1..=50_000).contains(&limit) {
            return Err(IngestionStateError::InvalidInput);
        }
        // Per-row index lookups whatever the statistics say (see the module note on `OFFSET 0`).
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT c.embedding_key, min(c.text_content) \
             FROM kb_ingestion_documents d \
             CROSS JOIN LATERAL (SELECT c.embedding_key, c.text_content FROM kb_ingestion_chunks c \
                 WHERE c.kb_id = d.kb_id AND c.target_id = d.target_id \
                   AND c.document_key = d.document_key AND c.revision = d.desired_revision \
                   AND NOT EXISTS (SELECT 1 FROM kb_ingestion_embeddings e \
                       WHERE e.kb_id = c.kb_id AND e.target_id = c.target_id AND e.embedding_key = c.embedding_key OFFSET 0) \
                   AND NOT EXISTS (SELECT 1 FROM kb_ingestion_embedding_requests r \
                       WHERE r.kb_id = c.kb_id AND r.target_id = c.target_id AND r.embedding_key = c.embedding_key OFFSET 0) \
                   AND NOT EXISTS (SELECT 1 FROM kb_ingestion_embedding_blocks b \
                       WHERE b.kb_id = c.kb_id AND b.target_id = c.target_id AND b.embedding_key = c.embedding_key OFFSET 0) \
                 OFFSET 0) c \
             WHERE d.kb_id = $1 AND d.target_id = $2 AND d.state = 'staged' AND NOT d.blocked \
             GROUP BY c.embedding_key \
             ORDER BY min(d.observed_at), c.embedding_key \
             LIMIT $3",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(embedding_key, text)| EmbeddingWork {
                embedding_key,
                text,
            })
            .collect())
    }

    /// Record a submitted provider batch and the keys it embeds, so they are not sent again.
    pub async fn record_embedding_batch(
        &self,
        lease: &WorkerLease,
        provider_batch_id: &str,
        keys: &[String],
    ) -> IngestionStateResult<()> {
        if !batch_id(provider_batch_id)
            || keys.is_empty()
            || keys.len() > 50_000
            || keys.iter().any(|key| !embedding_key(key))
        {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query("INSERT INTO kb_ingestion_embedding_batches(kb_id,target_id,batch_id,input_count) VALUES($1,$2,$3,$4)")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(provider_batch_id).bind(keys.len() as i32).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO kb_ingestion_embedding_requests(kb_id,target_id,embedding_key,batch_id) SELECT $1,$2,key,$3 FROM unnest($4::text[]) AS key ON CONFLICT DO NOTHING")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(provider_batch_id).bind(keys).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }

    /// Provider batch IDs still being processed, oldest first.
    pub async fn open_embedding_batches(
        &self,
        target: &TargetHandle,
    ) -> IngestionStateResult<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT batch_id FROM kb_ingestion_embedding_batches \
             WHERE kb_id = $1 AND target_id = $2 ORDER BY submitted_at, batch_id",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Store vectors returned by an open batch. Only keys that this batch requested are stored;
    /// others are ignored. Vectors must match the target's dimensions and be finite and nonzero.
    pub async fn save_batch_embeddings(
        &self,
        lease: &WorkerLease,
        provider_batch_id: &str,
        vectors: &[(String, Vec<f32>)],
    ) -> IngestionStateResult<()> {
        if !batch_id(provider_batch_id) || vectors.len() > 1000 {
            return Err(IngestionStateError::InvalidInput);
        }
        if vectors.is_empty() {
            return Ok(());
        }
        let dimensions = lease.target.embedding.dimensions;
        let mut records = Vec::with_capacity(vectors.len());
        for (key, vector) in vectors {
            if !embedding_key(key)
                || vector.len() != dimensions as usize
                || vector.iter().any(|v| !v.is_finite())
                || vector.iter().all(|v| *v == 0.0)
            {
                return Err(IngestionStateError::InvalidInput);
            }
            let bytes: Vec<u8> = vector.iter().flat_map(|v| v.to_le_bytes()).collect();
            records.push(json!({"key":key,"vector_hex":hex::encode(bytes)}));
        }
        let records = Value::Array(records);
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query("INSERT INTO kb_ingestion_embeddings(kb_id,target_id,embedding_key,dimensions,vector) SELECT $1,$2,r.key,$4,decode(r.vector_hex,'hex') FROM jsonb_to_recordset($3) AS r(key text,vector_hex text) JOIN kb_ingestion_embedding_requests q ON q.kb_id=$1 AND q.target_id=$2 AND q.embedding_key=r.key AND q.batch_id=$5 ON CONFLICT DO NOTHING")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&records).bind(dimensions as i32).bind(provider_batch_id).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }

    /// Record inputs the provider refused for good. Their documents stay staged until an operator
    /// approves them (`approve_embedding_input`) or the text changes.
    pub async fn block_embedding_inputs(
        &self,
        lease: &WorkerLease,
        keys: &[String],
        reason: &str,
    ) -> IngestionStateResult<()> {
        if keys.len() > 1000 || keys.iter().any(|key| !embedding_key(key)) || !code_name(reason, 80)
        {
            return Err(IngestionStateError::InvalidInput);
        }
        if keys.is_empty() {
            return Ok(());
        }
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query("INSERT INTO kb_ingestion_embedding_blocks(kb_id,target_id,embedding_key,reason) SELECT $1,$2,key,$4 FROM unnest($3::text[]) AS key ON CONFLICT DO NOTHING")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(keys).bind(reason).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }

    /// Close a batch whose results are stored. Its unreturned keys become unrequested again.
    pub async fn finish_embedding_batch(
        &self,
        lease: &WorkerLease,
        provider_batch_id: &str,
    ) -> IngestionStateResult<()> {
        if !batch_id(provider_batch_id) {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query("DELETE FROM kb_ingestion_embedding_batches WHERE kb_id=$1 AND target_id=$2 AND batch_id=$3")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(provider_batch_id).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }

    /// Staged documents whose desired revision has every vector and no unfinished source work,
    /// oldest first.
    pub async fn publishable_documents(
        &self,
        target: &TargetHandle,
        limit: u32,
    ) -> IngestionStateResult<Vec<String>> {
        if !(1..=1000).contains(&limit) {
            return Err(IngestionStateError::InvalidInput);
        }
        // Per-row index lookups (see the module note on `OFFSET 0`).
        Ok(sqlx::query_scalar(
            "SELECT d.document_key FROM kb_ingestion_documents d \
             WHERE d.kb_id = $1 AND d.target_id = $2 AND d.state = 'staged' AND NOT d.blocked \
               AND d.desired_revision IS NOT NULL \
               AND NOT EXISTS (SELECT 1 FROM kb_ingestion_chunks c \
                   WHERE c.kb_id = d.kb_id AND c.target_id = d.target_id AND c.document_key = d.document_key \
                     AND c.revision = d.desired_revision \
                     AND NOT EXISTS (SELECT 1 FROM kb_ingestion_embeddings e \
                         WHERE e.kb_id = c.kb_id AND e.target_id = c.target_id AND e.embedding_key = c.embedding_key OFFSET 0) \
                   OFFSET 0) \
               AND NOT EXISTS (SELECT 1 FROM kb_ingestion_jobs j \
                   WHERE j.kb_id = d.kb_id AND j.target_id = d.target_id AND j.document_key = d.document_key \
                     AND j.kind = 'fetch' AND j.state <> 'succeeded' OFFSET 0) \
             ORDER BY d.observed_at, d.document_key \
             LIMIT $3",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?)
    }

    /// For a staged, unblocked document: how many chunks of its desired revision still have no
    /// vector. None when the document does not exist or is not waiting to be published.
    pub async fn missing_document_embeddings(
        &self,
        target: &TargetHandle,
        document_key: &str,
    ) -> IngestionStateResult<Option<i64>> {
        if !bounded_text(document_key, 512) {
            return Err(IngestionStateError::InvalidInput);
        }
        Ok(sqlx::query_scalar(
            // Per-row index lookups (see the module note on `OFFSET 0`).
            "SELECT (SELECT count(*) FROM kb_ingestion_chunks c \
                     WHERE c.kb_id = d.kb_id AND c.target_id = d.target_id \
                       AND c.document_key = d.document_key AND c.revision = d.desired_revision \
                       AND NOT EXISTS (SELECT 1 FROM kb_ingestion_embeddings e \
                           WHERE e.kb_id = c.kb_id AND e.target_id = c.target_id AND e.embedding_key = c.embedding_key OFFSET 0)) \
             FROM kb_ingestion_documents d \
             WHERE d.kb_id = $1 AND d.target_id = $2 AND d.document_key = $3 \
               AND d.state = 'staged' AND NOT d.blocked AND d.desired_revision IS NOT NULL",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(document_key)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Work waiting for vectors; served by the staged-document and request indexes.
    pub async fn embedding_backlog(
        &self,
        target: &TargetHandle,
    ) -> IngestionStateResult<EmbeddingBacklog> {
        let (staged_documents, open_batches, requested_inputs): (i64, i64, i64) = sqlx::query_as(
            "SELECT \
                 (SELECT count(*) FROM kb_ingestion_documents WHERE kb_id = $1 AND target_id = $2 AND state = 'staged'), \
                 (SELECT count(*) FROM kb_ingestion_embedding_batches WHERE kb_id = $1 AND target_id = $2), \
                 (SELECT count(*) FROM kb_ingestion_embedding_requests WHERE kb_id = $1 AND target_id = $2)",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(EmbeddingBacklog {
            staged_documents,
            open_batches,
            requested_inputs,
        })
    }
}
