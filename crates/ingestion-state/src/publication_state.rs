//! Immutable chunk revisions and replayable publication intents; never acknowledges remote work itself.
use crate::content_cache::decode_vector;
use crate::ingestion_types::{bounded_text, check_json_object, content_digest};
use crate::{IngestionStateError, IngestionStateResult, PgIngestionStore, WorkerLease};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

/// Local chunk key/text/attributes; provider row formatting belongs to the future publisher.
pub struct StagedChunk {
    pub chunk_key: String,
    pub text: String,
    pub attributes: Value,
}
/// Immutable content/vector projection; external protocol serialization is not owned here.
pub struct PublicationChunk {
    pub id: String,
    pub text: String,
    pub attributes: Value,
    pub vector: Vec<f32>,
}
/// Reopening the same unresolved revision returns the same operation ID and immutable rows.
pub struct PublicationIntent {
    publication_id: Uuid,
    document_key: String,
    revision: String,
    chunks: Vec<PublicationChunk>,
    target: crate::TargetKey,
}
impl PublicationIntent {
    /// Durable idempotency identity, not a newly generated retry attempt.
    pub fn publication_id(&self) -> Uuid {
        self.publication_id
    }
    /// Source-neutral admitted document identity within this target.
    pub fn document_key(&self) -> &str {
        &self.document_key
    }
    /// Immutable revision whose rows this intent authorizes publishing.
    pub fn revision(&self) -> &str {
        &self.revision
    }
    /// Ordered validated snapshot; callers cannot mutate the stored intent through this borrow.
    pub fn chunks(&self) -> &[PublicationChunk] {
        &self.chunks
    }
}
#[derive(sqlx::FromRow)]
struct ChunkProjection {
    chunk_key: String,
    text_content: String,
    attributes: Value,
    vector: Option<Vec<u8>>,
    dimensions: Option<i32>,
}
impl PgIngestionStore {
    /// One immutable revision; changing rows under the same revision or an unresolved write is refused.
    pub async fn stage_document(
        &self,
        lease: &WorkerLease,
        document_key: &str,
        revision: &str,
        expected_revision: Option<&str>,
        chunks: &[StagedChunk],
    ) -> IngestionStateResult<()> {
        if !bounded_text(document_key, 512) || !bounded_text(revision, 256) || chunks.is_empty() {
            return Err(IngestionStateError::InvalidInput);
        }
        if chunks.len() > 10000 {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut records = Vec::new();
        let mut keys = HashSet::new();
        let mut bytes = 0;
        for chunk in chunks {
            if !bounded_text(&chunk.chunk_key, 512)
                || chunk.text.trim().is_empty()
                || chunk.text.len() > 1024 * 1024
                || chunk.text.contains('\0')
                || !keys.insert(&chunk.chunk_key)
            {
                return Err(IngestionStateError::InvalidInput);
            }
            bytes += check_json_object(&chunk.attributes, 65536)?
                + serde_json::to_vec(&chunk.text)
                    .map_err(|_| IngestionStateError::InvalidInput)?
                    .len()
                + chunk.chunk_key.len() * 2
                + 128;
            if bytes > 16 * 1024 * 1024 {
                return Err(IngestionStateError::InvalidInput);
            }
            records.push(json!({"key":chunk.chunk_key,"text":chunk.text,"attributes":chunk.attributes,"embedding_key":lease.target.embedding.cache_key(&chunk.text)}));
        }
        let records = Value::Array(records);
        if records.to_string().len() > 16 * 1024 * 1024 {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        let (blocked,current):(bool,Option<String>)=sqlx::query_as("SELECT blocked,desired_revision FROM kb_ingestion_documents WHERE kb_id=$1 AND target_id=$2 AND document_key=$3 FOR UPDATE")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).fetch_one(&mut *tx).await?;
        if blocked {
            return Err(IngestionStateError::Blocked);
        }
        require_source_complete(&mut tx, lease, document_key).await?;
        if current.as_deref() != expected_revision && current.as_deref() != Some(revision) {
            return Err(IngestionStateError::Conflict);
        }
        let unresolved:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM kb_ingestion_publications WHERE kb_id=$1 AND target_id=$2 AND document_key=$3 AND state<>'acknowledged' AND revision<>$4)")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(revision).fetch_one(&mut *tx).await?;
        if unresolved {
            return Err(IngestionStateError::Conflict);
        }
        let existing:i64=sqlx::query_scalar("SELECT count(*) FROM kb_ingestion_chunks WHERE kb_id=$1 AND target_id=$2 AND document_key=$3 AND revision=$4")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(revision).fetch_one(&mut *tx).await?;
        if existing != 0 {
            if current.as_deref() != Some(revision) {
                return Err(IngestionStateError::Conflict);
            }
            let matches:i64=sqlx::query_scalar("SELECT count(*) FROM jsonb_to_recordset($5) AS r(key text,text text,attributes jsonb,embedding_key text) JOIN kb_ingestion_chunks c ON c.kb_id=$1 AND c.target_id=$2 AND c.document_key=$3 AND c.revision=$4 AND c.chunk_key=r.key AND c.text_content=r.text AND c.attributes=r.attributes AND c.embedding_key=r.embedding_key")
                .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(revision).bind(&records).fetch_one(&mut *tx).await?;
            if existing != chunks.len() as i64 || matches != existing {
                return Err(IngestionStateError::Conflict);
            }
        } else {
            sqlx::query("INSERT INTO kb_ingestion_chunks(kb_id,target_id,document_key,revision,chunk_key,text_content,attributes,embedding_key) SELECT $1,$2,$3,$4,key,text,attributes,embedding_key FROM jsonb_to_recordset($5) AS r(key text,text text,attributes jsonb,embedding_key text)")
                .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(revision).bind(&records).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE kb_ingestion_documents SET desired_revision=$4,state=CASE WHEN published_revision=$4 THEN 'published' ELSE 'staged' END WHERE kb_id=$1 AND target_id=$2 AND document_key=$3")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(revision).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }
    /// Persist intent before HTTP; None means already published, not permission to send again.
    pub async fn prepare_publication(
        &self,
        lease: &WorkerLease,
        document_key: &str,
    ) -> IngestionStateResult<Option<PublicationIntent>> {
        if !bounded_text(document_key, 512) {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        let (revision,published,blocked):(Option<String>,Option<String>,bool)=sqlx::query_as("SELECT desired_revision,published_revision,blocked FROM kb_ingestion_documents WHERE kb_id=$1 AND target_id=$2 AND document_key=$3")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).fetch_one(&mut *tx).await?;
        if blocked {
            return Err(IngestionStateError::Blocked);
        }
        require_source_complete(&mut tx, lease, document_key).await?;
        let revision = revision.ok_or(IngestionStateError::NotReady)?;
        if published.as_deref() == Some(&revision) {
            self.commit_target_write(tx, lease).await?;
            return Ok(None);
        }
        // Check the projection size before loading any cached vectors into process memory.
        let bytes:i64=sqlx::query_scalar("SELECT coalesce(sum(octet_length(c.text_content)+octet_length(c.attributes::text)+coalesce(octet_length(e.vector)*8,0)+256),0)::bigint FROM kb_ingestion_chunks c LEFT JOIN kb_ingestion_embeddings e ON e.kb_id=c.kb_id AND e.target_id=c.target_id AND e.embedding_key=c.embedding_key WHERE c.kb_id=$1 AND c.target_id=$2 AND c.document_key=$3 AND c.revision=$4")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(&revision).fetch_one(&mut *tx).await?;
        if bytes > 64 * 1024 * 1024 {
            return Err(IngestionStateError::InvalidInput);
        }
        let rows:Vec<ChunkProjection>=sqlx::query_as("SELECT c.chunk_key,c.text_content,c.attributes,e.vector,e.dimensions FROM kb_ingestion_chunks c LEFT JOIN kb_ingestion_embeddings e ON e.kb_id=c.kb_id AND e.target_id=c.target_id AND e.embedding_key=c.embedding_key WHERE c.kb_id=$1 AND c.target_id=$2 AND c.document_key=$3 AND c.revision=$4 ORDER BY c.chunk_key")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(&revision).fetch_all(&mut *tx).await?;
        if rows.is_empty() {
            return Err(IngestionStateError::NotReady);
        }
        let mut chunks = Vec::with_capacity(rows.len());
        let mut byte_count = 0;
        for ChunkProjection {
            chunk_key: key,
            text_content: text,
            attributes,
            vector,
            dimensions,
        } in rows
        {
            if dimensions != Some(lease.target.embedding.dimensions as i32) {
                return Err(IngestionStateError::NotReady);
            }
            let vector = decode_vector(
                vector.ok_or(IngestionStateError::NotReady)?,
                lease.target.embedding.dimensions,
            )?;
            byte_count += text.len() + attributes.to_string().len() + vector.len() * 32;
            if byte_count > 64 * 1024 * 1024 {
                return Err(IngestionStateError::InvalidInput);
            }
            let id = content_digest(&json!([
                lease.target.key.kb_id,
                lease.target.key.target_id,
                document_key,
                revision,
                key
            ]));
            chunks.push(PublicationChunk {
                id,
                text,
                attributes,
                vector,
            });
        }
        // The revision is not the published one here, so an acknowledged row for it belongs to an
        // earlier publication that a later revision replaced (content went A, B, A). Reopen it as
        // a new pending write; otherwise its dispatch fence would refuse the send and pause.
        let publication_id:Uuid=sqlx::query_scalar("INSERT INTO kb_ingestion_publications(publication_id,kb_id,target_id,document_key,revision) VALUES($1,$2,$3,$4,$5) ON CONFLICT(kb_id,target_id,document_key,revision) DO UPDATE SET state=CASE WHEN kb_ingestion_publications.state='acknowledged' THEN 'pending' ELSE kb_ingestion_publications.state END,acknowledged_at=CASE WHEN kb_ingestion_publications.state='acknowledged' THEN NULL ELSE kb_ingestion_publications.acknowledged_at END,dispatched_at=CASE WHEN kb_ingestion_publications.state='acknowledged' THEN NULL ELSE kb_ingestion_publications.dispatched_at END RETURNING publication_id")
            .bind(Uuid::new_v4()).bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).bind(&revision).fetch_one(&mut *tx).await?;
        self.commit_target_write(tx, lease).await?;
        Ok(Some(PublicationIntent {
            publication_id,
            document_key: document_key.into(),
            revision,
            chunks,
            target: lease.target.key.clone(),
        }))
    }
    /// One automatic remote write per intent, after local identity/lease/schema checks.
    /// A failed/unknown HTTP response leaves this fence set until explicit reconciliation.
    pub async fn authorize_publication_dispatch(
        &self,
        lease: &WorkerLease,
        intent: &PublicationIntent,
        region: &str,
        namespace: &str,
    ) -> IngestionStateResult<()> {
        self.authorize_layout_dispatch(lease, intent, region, namespace, "normalized_documents_v1")
            .await
    }
    /// Layout identity is pinned by the registered target, independent of source names.
    pub async fn authorize_layout_dispatch(
        &self,
        lease: &WorkerLease,
        intent: &PublicationIntent,
        region: &str,
        namespace: &str,
        schema: &str,
    ) -> IngestionStateResult<()> {
        if intent.target != lease.target.key {
            return Err(IngestionStateError::TargetMismatch);
        }
        let mut tx = self.begin_target_write(lease).await?;
        let matches:bool=sqlx::query_scalar("SELECT region=$3 AND namespace=$4 AND identity->>'schema'=$5 FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(region).bind(namespace).bind(schema).fetch_one(&mut *tx).await?;
        if !matches {
            return Err(IngestionStateError::TargetMismatch);
        }
        let ready:bool=sqlx::query_scalar("SELECT NOT blocked AND desired_revision=$4 FROM kb_ingestion_documents WHERE kb_id=$1 AND target_id=$2 AND document_key=$3")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(&intent.document_key).bind(&intent.revision).fetch_one(&mut *tx).await?;
        if !ready {
            return Err(IngestionStateError::Blocked);
        }
        require_source_complete(&mut tx, lease, &intent.document_key).await?;
        let changed=sqlx::query("UPDATE kb_ingestion_publications SET dispatched_at=clock_timestamp() WHERE publication_id=$1 AND state='pending' AND dispatched_at IS NULL")
            .bind(intent.publication_id).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(IngestionStateError::Conflict);
        }
        self.commit_target_write(tx, lease).await
    }
    /// Only call after a verified, complete remote acknowledgement for this exact intent.
    pub async fn acknowledge_publication(
        &self,
        lease: &WorkerLease,
        intent: &PublicationIntent,
    ) -> IngestionStateResult<()> {
        if intent.target != lease.target.key {
            return Err(IngestionStateError::TargetMismatch);
        }
        let mut tx = self.begin_target_write(lease).await?;
        acknowledge_record(
            &mut tx,
            &lease.target.key,
            intent.publication_id,
            &intent.document_key,
            &intent.revision,
        )
        .await?;
        self.commit_target_write(tx, lease).await
    }
    /// Preserve unresolved work after a failed/ambiguous external acknowledgement.
    pub async fn mark_publication_uncertain(
        &self,
        lease: &WorkerLease,
        intent: &PublicationIntent,
    ) -> IngestionStateResult<()> {
        if intent.target != lease.target.key {
            return Err(IngestionStateError::TargetMismatch);
        }
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query("UPDATE kb_ingestion_publications SET state='uncertain' WHERE publication_id=$1 AND kb_id=$2 AND target_id=$3 AND state='pending'")
            .bind(intent.publication_id).bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }
    /// Reopen the dispatch fence after the vector store definitely refused the write (HTTP 429 or
    /// 5xx), so a later run can send the same intent again. Replacement writes are idempotent.
    pub async fn release_rejected_publication(
        &self,
        lease: &WorkerLease,
        intent: &PublicationIntent,
    ) -> IngestionStateResult<()> {
        if intent.target != lease.target.key {
            return Err(IngestionStateError::TargetMismatch);
        }
        let mut tx = self.begin_target_write(lease).await?;
        sqlx::query("UPDATE kb_ingestion_publications SET dispatched_at=NULL WHERE publication_id=$1 AND kb_id=$2 AND target_id=$3 AND state='pending'")
            .bind(intent.publication_id).bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).execute(&mut *tx).await?;
        self.commit_target_write(tx, lease).await
    }
    /// Local replay fence only; remote erasure still requires the future publisher's deletion path.
    pub async fn block_document(
        &self,
        lease: &WorkerLease,
        document_key: &str,
    ) -> IngestionStateResult<()> {
        if !bounded_text(document_key, 512) {
            return Err(IngestionStateError::InvalidInput);
        }
        let mut tx = self.begin_target_write(lease).await?;
        let changed=sqlx::query("UPDATE kb_ingestion_documents SET blocked=true,state='blocked' WHERE kb_id=$1 AND target_id=$2 AND document_key=$3")
            .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(IngestionStateError::NotReady);
        }
        self.commit_target_write(tx, lease).await
    }
}

async fn require_source_complete(
    tx: &mut crate::StateTransaction,
    lease: &WorkerLease,
    document_key: &str,
) -> IngestionStateResult<()> {
    let incomplete:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM kb_ingestion_jobs WHERE kb_id=$1 AND target_id=$2 AND document_key=$3 AND kind='fetch' AND state<>'succeeded')")
        .bind(&lease.target.key.kb_id).bind(&lease.target.key.target_id).bind(document_key).fetch_one(&mut **tx).await?;
    if incomplete {
        return Err(IngestionStateError::NotReady);
    }
    Ok(())
}

pub(crate) async fn acknowledge_record(
    tx: &mut crate::StateTransaction,
    target: &crate::TargetKey,
    publication_id: Uuid,
    document_key: &str,
    revision: &str,
) -> IngestionStateResult<()> {
    let previous:Option<String>=sqlx::query_scalar("SELECT state FROM kb_ingestion_publications WHERE publication_id=$1 AND kb_id=$2 AND target_id=$3 AND document_key=$4 AND revision=$5 FOR UPDATE")
            .bind(publication_id).bind(&target.kb_id).bind(&target.target_id).bind(document_key).bind(revision).fetch_optional(&mut **tx).await?;
    match previous.as_deref() {
        Some("acknowledged") => return Ok(()),
        Some("pending" | "uncertain") => {}
        _ => return Err(IngestionStateError::Conflict),
    }
    let changed=sqlx::query("UPDATE kb_ingestion_documents SET published_revision=$4,state='published',published_at=clock_timestamp() WHERE kb_id=$1 AND target_id=$2 AND document_key=$3 AND desired_revision=$4 AND NOT blocked")
            .bind(&target.kb_id).bind(&target.target_id).bind(document_key).bind(revision).execute(&mut **tx).await?.rows_affected();
    if changed != 1 {
        return Err(IngestionStateError::Conflict);
    }
    // Every other revision of this document is superseded: staging refuses a new revision while
    // another one's publication is unresolved, and the published one is `revision`. Without this,
    // each refresh keeps a full copy of the thread's chunks.
    sqlx::query("DELETE FROM kb_ingestion_chunks WHERE kb_id=$1 AND target_id=$2 AND document_key=$3 AND revision<>$4")
            .bind(&target.kb_id).bind(&target.target_id).bind(document_key).bind(revision).execute(&mut **tx).await?;
    let changed=sqlx::query("UPDATE kb_ingestion_publications SET state='acknowledged',acknowledged_at=coalesce(acknowledged_at,clock_timestamp()) WHERE publication_id=$1 AND kb_id=$2 AND target_id=$3 AND document_key=$4 AND revision=$5")
            .bind(publication_id).bind(&target.kb_id).bind(&target.target_id).bind(document_key).bind(revision).execute(&mut **tx).await?.rows_affected();
    if changed != 1 {
        return Err(IngestionStateError::Conflict);
    }
    sqlx::query("UPDATE kb_ingestion_progress SET last_success_at=clock_timestamp(),observed_at=clock_timestamp() WHERE kb_id=$1 AND target_id=$2")
            .bind(&target.kb_id).bind(&target.target_id).execute(&mut **tx).await?;
    Ok(())
}
