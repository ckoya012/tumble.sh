//! Target-scoped source/article JSON and immutable model-identified float32 cache.
use crate::ingestion_types::{bounded_batch, bounded_text, check_json_object};
use crate::{
    IngestionStateError, IngestionStateResult, PgIngestionStore, TargetHandle, WorkerLease,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
/// Logical cache namespaces share storage without leaking values between source/article/adapter keys.
pub enum CacheKind {
    Source,
    Article,
    Adapter,
}
impl CacheKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Article => "article",
            Self::Adapter => "adapter",
        }
    }
}
/// Cached text/observations remain private; fetched_at is provenance, not publication time.
pub struct CachedRecord {
    pub kind: CacheKind,
    pub key: String,
    pub payload: Value,
    pub fetched_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}
/// The storage owner derives the cache key; callers cannot relabel a vector as another model.
pub struct EmbeddingInput {
    pub text: String,
    pub vector: Vec<f32>,
}
/// Bounded missing-input projection; never printed/logged by the storage layer.
pub struct EmbeddingWork {
    pub embedding_key: String,
    pub text: String,
}
impl PgIngestionStore {
    /// Bulk upsert honors fetched-time ordering; stale fetches cannot replace newer cached text.
    pub async fn save_cached_records(
        &self,
        lease: &WorkerLease,
        records: &[CachedRecord],
    ) -> IngestionStateResult<()> {
        let mut tx = self.begin_target_write(lease).await?;
        write_cached_records(&mut tx, &lease.target.key, records).await?;
        self.commit_target_write(tx, lease).await
    }
    /// Expired entries are not served; no destructive cache cleanup runs implicitly.
    pub async fn read_cached_record(
        &self,
        target: &TargetHandle,
        kind: CacheKind,
        key: &str,
    ) -> IngestionStateResult<Option<Value>> {
        if !bounded_text(key, 2048) {
            return Err(IngestionStateError::InvalidInput);
        }
        Ok(sqlx::query_scalar("SELECT payload FROM kb_ingestion_cache WHERE kb_id=$1 AND target_id=$2 AND kind=$3 AND cache_key=$4 AND (expires_at IS NULL OR expires_at>clock_timestamp())")
            .bind(&target.key.kb_id).bind(&target.key.target_id).bind(kind.as_str()).bind(key).fetch_optional(&self.pool).await?)
    }
    /// Reject the entire vector batch on invalid geometry, NaN/Inf, zero vectors or immutable conflicts.
    pub async fn save_embeddings(
        &self,
        lease: &WorkerLease,
        inputs: &[EmbeddingInput],
    ) -> IngestionStateResult<()> {
        if inputs.len() > 128 {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut records = Vec::new();
        let mut seen = HashSet::new();
        let mut bytes = 0;
        for input in inputs {
            if input.text.trim().is_empty()
                || input.text.len() > 1024 * 1024
                || input.text.contains('\0')
                || input.vector.len() != lease.target.embedding.dimensions as usize
                || input.vector.iter().any(|v| !v.is_finite())
                || input.vector.iter().all(|v| *v == 0.0)
            {
                return Err(IngestionStateError::InvalidInput);
            }
            bytes += input.vector.len() * 8 + 128;
            if bytes > 32 * 1024 * 1024 {
                return Err(IngestionStateError::InvalidInput);
            }
            let key = lease.target.embedding.cache_key(&input.text);
            if !seen.insert(key.clone()) {
                return Err(IngestionStateError::InvalidInput);
            }
            let bytes: Vec<u8> = input.vector.iter().flat_map(|v| v.to_le_bytes()).collect();
            records.push(json!({"key":key,"vector_hex":hex::encode(bytes)}));
        }
        let records = Value::Array(records);
        if records.to_string().len() > 32 * 1024 * 1024 {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query("INSERT INTO kb_ingestion_embeddings(kb_id,target_id,embedding_key,dimensions,vector) SELECT $1,$2,key,$4,decode(vector_hex,'hex') FROM jsonb_to_recordset($3) AS r(key text,vector_hex text) ON CONFLICT DO NOTHING")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&records).bind(lease.target.embedding.dimensions as i32).execute(&mut *tx).await?;
        let mismatches:i64=sqlx::query_scalar("SELECT count(*) FROM jsonb_to_recordset($3) AS r(key text,vector_hex text) JOIN kb_ingestion_embeddings e ON e.kb_id=$1 AND e.target_id=$2 AND e.embedding_key=r.key WHERE e.vector<>decode(r.vector_hex,'hex') OR e.dimensions<>$4")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&records).bind(lease.target.embedding.dimensions as i32).fetch_one(&mut *tx).await?;
        if mismatches != 0 {
            return Err(IngestionStateError::Conflict);
        }
        self.commit_target_write(tx, lease).await
    }
    /// Read one full-model-identity cached vector without storing or logging the input text.
    pub async fn read_cached_embedding(
        &self,
        target: &TargetHandle,
        text: &str,
    ) -> IngestionStateResult<Option<Vec<f32>>> {
        if text.trim().is_empty() || text.len() > 1024 * 1024 || text.contains('\0') {
            return Err(IngestionStateError::InvalidInput);
        }
        let row:Option<(Vec<u8>,i32)>=sqlx::query_as("SELECT vector,dimensions FROM kb_ingestion_embeddings WHERE kb_id=$1 AND target_id=$2 AND embedding_key=$3")
            .bind(&target.key.kb_id).bind(&target.key.target_id).bind(target.embedding.cache_key(text)).fetch_optional(&self.pool).await?;
        match row {
            None => Ok(None),
            Some((bytes, dimensions)) if dimensions == target.embedding.dimensions as i32 => {
                Ok(Some(decode_vector(bytes, target.embedding.dimensions)?))
            }
            Some(_) => Err(IngestionStateError::Storage),
        }
    }
    /// Check exact supplied inputs in one read; no execution permission or retry token is issued.
    pub async fn uncached_inputs(
        &self,
        target: &TargetHandle,
        texts: &[String],
    ) -> IngestionStateResult<Vec<EmbeddingWork>> {
        if texts.len() > 128
            || texts.iter().any(|text| {
                text.trim().is_empty() || text.len() > 1024 * 1024 || text.contains('\0')
            })
        {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut inputs = std::collections::BTreeMap::new();
        for text in texts {
            inputs.insert(target.embedding.cache_key(text), text);
        }
        let keys: Vec<_> = inputs.keys().cloned().collect();
        let blocked:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM kb_ingestion_embedding_blocks WHERE kb_id=$1 AND target_id=$2 AND embedding_key=ANY($3))")
            .bind(&target.key.kb_id).bind(&target.key.target_id).bind(&keys).fetch_one(&self.pool).await?;
        if blocked {
            return Err(IngestionStateError::Blocked);
        }
        let existing: Vec<String> = sqlx::query_scalar(
            "SELECT embedding_key FROM kb_ingestion_embeddings \
             WHERE kb_id = $1 AND target_id = $2 AND embedding_key = ANY($3)",
        )
        .bind(&target.key.kb_id)
        .bind(&target.key.target_id)
        .bind(keys)
        .fetch_all(&self.pool)
        .await?;
        for key in existing {
            inputs.remove(&key);
        }
        Ok(inputs
            .into_iter()
            .map(|(embedding_key, text)| EmbeddingWork {
                embedding_key,
                text: text.clone(),
            })
            .collect())
    }
    /// Only staged desired revisions qualify; shared input text is selected once per target.
    pub async fn missing_embeddings(
        &self,
        target: &TargetHandle,
        limit: u32,
    ) -> IngestionStateResult<Vec<EmbeddingWork>> {
        if !(1..=128).contains(&limit) {
            return Err(IngestionStateError::InvalidInput);
        }
        let rows:Vec<(String,String)>=sqlx::query_as("SELECT c.embedding_key,min(c.text_content) FROM kb_ingestion_chunks c JOIN kb_ingestion_documents d USING(kb_id,target_id,document_key) LEFT JOIN kb_ingestion_embeddings e ON e.kb_id=c.kb_id AND e.target_id=c.target_id AND e.embedding_key=c.embedding_key WHERE c.kb_id=$1 AND c.target_id=$2 AND d.state='staged' AND NOT d.blocked AND c.revision=d.desired_revision AND e.embedding_key IS NULL GROUP BY c.embedding_key ORDER BY c.embedding_key LIMIT $3")
            .bind(&target.key.kb_id).bind(&target.key.target_id).bind(i64::from(limit)).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|(embedding_key, text)| EmbeddingWork {
                embedding_key,
                text,
            })
            .collect())
    }
}
pub(crate) fn decode_vector(bytes: Vec<u8>, dimensions: u32) -> IngestionStateResult<Vec<f32>> {
    if bytes.len() != dimensions as usize * 4 {
        return Err(IngestionStateError::Storage);
    }
    let vector: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect();
    if vector.iter().any(|v| !v.is_finite()) || vector.iter().all(|v| *v == 0.0) {
        return Err(IngestionStateError::Storage);
    }
    Ok(vector)
}

pub(crate) async fn write_cached_records(
    tx: &mut crate::StateTransaction,
    target: &crate::TargetKey,
    records: &[CachedRecord],
) -> IngestionStateResult<()> {
    bounded_batch(records.len())?;
    let mut rows = Vec::new();
    let mut keys = HashSet::new();
    let mut bytes = 0;
    for record in records {
        if !bounded_text(&record.key, 2048)
            || record
                .expires_at
                .is_some_and(|expires| expires < record.fetched_at)
            || !keys.insert((record.kind.as_str(), &record.key))
        {
            return Err(IngestionStateError::InvalidInput);
        }
        bytes += check_json_object(&record.payload, 4 * 1024 * 1024)? + record.key.len() * 2 + 256;
        if bytes > 8 * 1024 * 1024 {
            return Err(IngestionStateError::InvalidInput);
        }
        rows.push(json!({"kind":record.kind.as_str(),"key":record.key,"payload":record.payload,"fetched_at":record.fetched_at,"expires_at":record.expires_at}));
    }
    let rows = Value::Array(rows);
    if rows.to_string().len() > 8 * 1024 * 1024 {
        return Err(IngestionStateError::InvalidInput);
    }
    sqlx::query("INSERT INTO kb_ingestion_cache(kb_id,target_id,kind,cache_key,payload,fetched_at,expires_at) SELECT $1,$2,kind,key,payload,fetched_at,expires_at FROM jsonb_to_recordset($3) AS r(kind text,key text,payload jsonb,fetched_at timestamptz,expires_at timestamptz) ON CONFLICT(kb_id,target_id,kind,cache_key) DO UPDATE SET payload=excluded.payload,fetched_at=excluded.fetched_at,expires_at=excluded.expires_at WHERE kb_ingestion_cache.fetched_at<=excluded.fetched_at")
            .bind(&target.kb_id).bind(&target.target_id).bind(rows).execute(&mut **tx).await?;
    Ok(())
}
