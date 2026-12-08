//! Read-only vector search over an explicitly selected Turbopuffer-derived local snapshot.
use crate::{
    Options, published_passages::published_passage, source_key, vector_query::validate_vector_query,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use std::collections::HashSet;
use tumble_catalog::PlatformKnowledgeBase;
use uuid::Uuid;

/// One Hacker News article thread collapsed from its stored chunks; carries no body text.
#[derive(Clone, Debug)]
pub struct HnArticleThread {
    pub thread_id: u64,
    pub title: String,
    pub article_url: String,
    pub shared_at_unix: i64,
    pub points: i64,
}

/// One configured source; construction performs no connection, embedding or source mutation.
#[derive(Clone)]
pub struct LocalSnapshotClient {
    pool: PgPool,
    source: PlatformKnowledgeBase,
    region: String,
}
/// Credential-free local snapshot readiness/provenance, not proof of upstream coverage.
pub struct LocalSnapshotStatus {
    pub generation: Uuid,
    pub row_count: u64,
    pub captured_at: String,
}

/// Stable internal table identity shared by the updater and readers; never interpolate source values.
pub fn local_snapshot_table_name(source_id: &str, generation: Uuid) -> String {
    let digest = hex::encode(Sha256::digest(source_id.as_bytes()));
    format!(
        "snapshot_{}_{}",
        &digest[..12],
        &generation.simple().to_string()[..16]
    )
}

impl LocalSnapshotClient {
    /// The caller owns pool/configuration; no fallback to remote or ingestion-cache data.
    pub fn for_source(
        pool: PgPool,
        source: &PlatformKnowledgeBase,
        region: &str,
    ) -> Result<Self, String> {
        if !source.enabled
            || source.embedding.dimensions == 0
            || source.embedding.dimensions > 2000
            || region.is_empty()
        {
            return Err("Local snapshot source disabled or unsupported".into());
        }
        Ok(Self {
            pool,
            source: source.clone(),
            region: region.into(),
        })
    }
    /// Metadata-only readiness check; query vectors and model calls are not required.
    pub async fn snapshot_status(&self) -> Result<LocalSnapshotStatus, String> {
        let row=sqlx::query("SELECT s.generation,s.table_name,s.namespace,s.region,s.embedding_identity,s.row_count,s.captured_at::text AS captured_at FROM local_kb.active a JOIN local_kb.snapshots s USING(generation,kb_id) WHERE a.kb_id=$1")
            .bind(&self.source.id).fetch_optional(&self.pool).await.map_err(|_|"Local snapshot database unavailable")?
            .ok_or("Local snapshot missing; run --db-update")?;
        let generation: Uuid = row
            .try_get("generation")
            .map_err(|_| "Local snapshot manifest invalid")?;
        let table: String = row
            .try_get("table_name")
            .map_err(|_| "Local snapshot manifest invalid")?;
        let namespace: String = row
            .try_get("namespace")
            .map_err(|_| "Local snapshot manifest invalid")?;
        let region: String = row
            .try_get("region")
            .map_err(|_| "Local snapshot manifest invalid")?;
        let embedding: Value = row
            .try_get("embedding_identity")
            .map_err(|_| "Local snapshot manifest invalid")?;
        self.validate_manifest(generation, &table, &namespace, &region, &embedding)?;
        let count: i64 = row
            .try_get("row_count")
            .map_err(|_| "Local snapshot manifest invalid")?;
        Ok(LocalSnapshotStatus {
            generation,
            row_count: u64::try_from(count).map_err(|_| "Local snapshot count invalid")?,
            captured_at: row
                .try_get("captured_at")
                .map_err(|_| "Local snapshot manifest invalid")?,
        })
    }

    /// Most-scored Hacker News article threads in the 24 hours ending at the newest article.
    /// Reads metadata only (no query vectors, model calls or chunk text) from the pinned active snapshot.
    pub async fn recent_hn_articles(&self, limit: i64) -> Result<Vec<HnArticleThread>, String> {
        if !(1..=20).contains(&limit) {
            return Err("Article limit out of range".into());
        }
        let status = self.snapshot_status().await?;
        let table = local_snapshot_table_name(&self.source.id, status.generation);
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| "Local snapshot query unavailable")?;
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(|_| "Local snapshot read transaction unavailable")?;
        sqlx::query("SET LOCAL statement_timeout='20s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| "Local snapshot query timeout unavailable")?;
        // Chunks are collapsed per thread; numeric fields are checked before casting so one bad row cannot fail the feed.
        let sql = format!(
            "WITH rows AS (
               SELECT attributes->>'thread_id' AS thread_id, attributes->>'title' AS title, attributes->>'url' AS url,
                      CASE WHEN attributes->>'created_at' ~ '^[0-9]{{1,12}}$' THEN (attributes->>'created_at')::bigint END AS created_at,
                      CASE WHEN attributes->>'score' ~ '^[0-9]{{1,9}}$' THEN (attributes->>'score')::bigint ELSE 0 END AS score
               FROM local_kb.{table}
               WHERE attributes->>'schema_version' = 'hn_threads_v1' AND attributes->>'kind' = 'article'
                 AND attributes->>'thread_id' ~ '^[1-9][0-9]{{0,18}}$'
                 AND attributes->>'title' IS NOT NULL AND attributes->>'url' IS NOT NULL
             ), threads AS (
               SELECT thread_id, max(title) AS title, max(url) AS url, max(created_at) AS created_at, max(score) AS score
               FROM rows WHERE created_at IS NOT NULL GROUP BY thread_id
             ), newest AS (SELECT max(created_at) AS at FROM threads)
             SELECT t.thread_id, t.title, t.url, t.created_at, t.score
             FROM threads t CROSS JOIN newest n
             WHERE t.created_at > n.at - 86400
             ORDER BY t.score DESC, t.created_at DESC, t.thread_id DESC
             LIMIT $1"
        );
        let rows = sqlx::query(&sql)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await
            .map_err(|_| "Local snapshot article query failed or timed out")?;
        tx.commit()
            .await
            .map_err(|_| "Local snapshot read completion failed")?;
        rows.iter()
            .map(|row| {
                let thread_id: String = row
                    .try_get("thread_id")
                    .map_err(|_| "Local snapshot article row invalid")?;
                Ok(HnArticleThread {
                    thread_id: thread_id
                        .parse()
                        .map_err(|_| "Local snapshot article row invalid")?,
                    title: row
                        .try_get("title")
                        .map_err(|_| "Local snapshot article row invalid")?,
                    article_url: row
                        .try_get("url")
                        .map_err(|_| "Local snapshot article row invalid")?,
                    shared_at_unix: row
                        .try_get("created_at")
                        .map_err(|_| "Local snapshot article row invalid")?,
                    points: row
                        .try_get("score")
                        .map_err(|_| "Local snapshot article row invalid")?,
                })
            })
            .collect()
    }

    /// Search an already-created query vector locally; this method cannot incur embedding charges.
    /// The active generation is pinned for this call; older tables remain valid across --db-update.
    pub async fn search_vector(
        &self,
        vector: &[f32],
        options: Options,
    ) -> Result<Vec<Value>, String> {
        validate_vector_query(vector, self.source.embedding.dimensions, options)?;
        let encoded = serde_json::to_string(vector).map_err(|_| "Query vector invalid")?;
        let status = self.snapshot_status().await?;
        let table = local_snapshot_table_name(&self.source.id, status.generation);
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| "Local snapshot query unavailable")?;
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(|_| "Local snapshot read transaction unavailable")?;
        sqlx::query("SET LOCAL statement_timeout='5s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| "Local snapshot query timeout unavailable")?;
        sqlx::query("SET LOCAL hnsw.ef_search=200")
            .execute(&mut *tx)
            .await
            .map_err(|_| "Local snapshot vector index unavailable")?;
        // Only documented publication layouts are candidates. Metadata markers are never evidence.
        let sql = format!(
            "SELECT attributes,embedding <=> $1::public.vector AS distance FROM local_kb.{table} WHERE embedding IS NOT NULL AND coalesce(attributes->>'id','')<>'pipeline-config' AND ((attributes->>'schema_version'='hn_threads_v1' AND (attributes->>'kind' IN ('article','comment') OR (attributes->>'kind'='submission' AND attributes ? 'body_offset'))) OR (attributes ? 'metadata_json' AND attributes->>'source_id'=$2)) ORDER BY embedding <=> $1::public.vector LIMIT $3"
        );
        let rows = sqlx::query(&sql)
            .bind(encoded)
            .bind(&self.source.id)
            // Extra rows are needed only when several chunks of one document collapse into one hit.
            .bind(i64::from(options.limit) * if options.all_chunks { 1 } else { 4 })
            .fetch_all(&mut *tx)
            .await
            .map_err(|_| "Local snapshot vector search failed or timed out")?;
        tx.commit()
            .await
            .map_err(|_| "Local snapshot read completion failed")?;
        let mut seen = HashSet::new();
        let mut points = Vec::new();
        for row in rows {
            let attributes: Value = row
                .try_get("attributes")
                .map_err(|_| "Local snapshot attributes invalid")?;
            let distance: f64 = row
                .try_get("distance")
                .map_err(|_| "Local snapshot distance invalid")?;
            let score = 1.0 - distance;
            if options.min_score.is_some_and(|minimum| score < minimum) {
                continue;
            }
            if let Some(point) =
                published_passage(&attributes, &self.source.id, &self.source.embedding, score)
                && (options.all_chunks || seen.insert(source_key(&point["payload"])))
            {
                points.push(point);
                if points.len() == options.limit as usize {
                    break;
                }
            }
        }
        Ok(points)
    }

    fn validate_manifest(
        &self,
        generation: Uuid,
        table: &str,
        namespace: &str,
        region: &str,
        embedding: &Value,
    ) -> Result<(), String> {
        let expected = json!({"model":self.source.embedding.model,"provider":self.source.embedding.provider,"precision":self.source.embedding.precision,"dimensions":self.source.embedding.dimensions});
        if table != local_snapshot_table_name(&self.source.id, generation)
            || namespace != self.source.namespace
            || region != self.region
            || embedding != &expected
        {
            return Err(
                "Local snapshot identity differs from configuration; run --db-update".into(),
            );
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn snapshot_manifest_cannot_redirect_queries_to_another_table_namespace_or_model() {
        let platform = tumble_catalog::KnowledgePlatformConfig::parse_config(include_bytes!(
            "../../../config/knowledge-platform.example.json"
        ))
        .unwrap();
        let source = &platform.knowledge_bases[0];
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused:unused@127.0.0.1/unused")
            .unwrap();
        let client = LocalSnapshotClient::for_source(pool, source, "gcp-us-central1").unwrap();
        let generation = Uuid::parse_str("300becd2-cc71-4d5c-a9a7-d3fee8b4dae4").unwrap();
        let table = local_snapshot_table_name(&source.id, generation);
        let identity = json!({"model":source.embedding.model,"provider":source.embedding.provider,"precision":source.embedding.precision,"dimensions":source.embedding.dimensions});
        assert!(
            client
                .validate_manifest(
                    generation,
                    &table,
                    &source.namespace,
                    "gcp-us-central1",
                    &identity
                )
                .is_ok()
        );
        assert!(
            client
                .validate_manifest(
                    generation,
                    "other_table; SELECT 1",
                    &source.namespace,
                    "gcp-us-central1",
                    &identity
                )
                .is_err()
        );
        assert!(
            client
                .validate_manifest(
                    generation,
                    &table,
                    "another_namespace",
                    "gcp-us-central1",
                    &identity
                )
                .is_err()
        );
        let mut changed = identity.clone();
        changed["model"] = json!("another-model");
        assert!(
            client
                .validate_manifest(
                    generation,
                    &table,
                    &source.namespace,
                    "gcp-us-central1",
                    &changed
                )
                .is_err()
        );
        changed = identity;
        changed["dimensions"] = json!(128);
        assert!(
            client
                .validate_manifest(
                    generation,
                    &table,
                    &source.namespace,
                    "gcp-us-central1",
                    &changed
                )
                .is_err()
        );
    }
}
