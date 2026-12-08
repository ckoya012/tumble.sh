//! Turbopuffer-only export into atomic local PostgreSQL/pgvector snapshot generations.
use crate::{
    OpsResult,
    operator_io::{operator_environment, operator_http_client},
};
use reqwest::Client;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{path::Path, time::Duration};
use tumble_catalog::{KnowledgePlatformConfig, PlatformKnowledgeBase};
use uuid::Uuid;

const PAGE_SIZE: usize = 256;
const MAX_RESPONSE: usize = 64 * 1024 * 1024;

struct SnapshotSource<'a> {
    kb: &'a PlatformKnowledgeBase,
    base: String,
    metadata: Value,
    table: String,
    rows: u64,
}

/// Export source namespaces read-only; switch all local generations together or roll back everything.
pub(crate) async fn update_local_database(
    root: &Path,
    config: Option<&Path>,
    confirmed: bool,
) -> OpsResult<()> {
    if !confirmed {
        return Err("db_update_requires_confirm_local_db_no_work_started".into());
    }
    let path = config.ok_or("db_update_requires_kb_config")?;
    let platform = KnowledgePlatformConfig::from_file_with_env(
        path,
        &crate::operator_io::operator_lookup(root),
    )?;
    let sources: Vec<_> = platform
        .knowledge_bases
        .iter()
        .filter(|kb| kb.enabled)
        .collect();
    if sources.is_empty() {
        return Err("db_update_has_no_enabled_sources".into());
    }
    if sources.iter().any(|kb| kb.embedding.dimensions > 2000) {
        return Err("db_update_pgvector_hnsw_supports_at_most_2000_dimensions".into());
    }
    let environment =
        operator_environment(root, &["LOCAL_KB_DATABASE_URL", "TURBOPUFFER_READ_API_KEY"])?;
    let database_url = environment
        .get("LOCAL_KB_DATABASE_URL")
        .ok_or("local_kb_database_url_required")?;
    validate_local_database_url(database_url)?;
    let key = environment
        .get("TURBOPUFFER_READ_API_KEY")
        .filter(|s| !s.trim().is_empty())
        .ok_or("turbopuffer_read_api_key_required")?;
    let http = operator_http_client(Duration::from_secs(60))?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(10))
        .connect(database_url)
        .await
        .map_err(|_| "local_kb_database_connection_failed")?;
    let result = export_snapshot(
        &pool,
        &http,
        key,
        &platform.services.turbopuffer.region,
        &sources,
    )
    .await;
    pool.close().await;
    result
}

fn validate_local_database_url(value: &str) -> OpsResult<()> {
    let url = reqwest::Url::parse(value).map_err(|_| "invalid_local_kb_database_url")?;
    if !matches!(url.scheme(), "postgres" | "postgresql")
        || !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        || url.path().trim_matches('/').is_empty()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "db_update_requires_explicit_loopback_postgres_database_without_query_options".into(),
        );
    }
    Ok(())
}

async fn json_response(response: reqwest::Response) -> OpsResult<Value> {
    if !response.status().is_success() {
        return Err("turbopuffer_snapshot_http_failure_previous_snapshot_retained".into());
    }
    let bytes = crate::operator_io::bounded_response(response, MAX_RESPONSE).await?;
    serde_json::from_slice(&bytes).map_err(|_| "turbopuffer_snapshot_invalid_json".into())
}
async fn namespace_metadata(http: &Client, key: &str, base: &str) -> OpsResult<Value> {
    let response = http
        .get(format!("{base}/metadata"))
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| "turbopuffer_snapshot_metadata_unavailable")?;
    let metadata = json_response(response).await?;
    metadata_identity(&metadata)?;
    Ok(metadata)
}

fn metadata_identity(value: &Value) -> OpsResult<Value> {
    for name in ["created_at", "updated_at", "last_write_at"] {
        value[name]
            .as_str()
            .filter(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok())
            .ok_or("snapshot_requires_namespace_write_timestamps")?;
    }
    if !value["schema"].is_object() {
        return Err("snapshot_namespace_schema_missing".into());
    }
    Ok(
        json!({"created_at":value["created_at"],"updated_at":value["updated_at"],"last_write_at":value["last_write_at"],"schema":value["schema"]}),
    )
}
fn unchanged_namespace(before: &Value, after: &Value) -> OpsResult<()> {
    if metadata_identity(before)? != metadata_identity(after)? {
        return Err("turbopuffer_changed_during_export_previous_local_snapshot_retained".into());
    }
    Ok(())
}

fn export_query(last_id: Option<&Value>) -> Value {
    let mut query = json!({"rank_by":["id","asc"],"top_k":PAGE_SIZE,"include_attributes":true,"vector_encoding":"float","consistency":{"level":"strong"}});
    if let Some(id) = last_id {
        query["filters"] = json!(["id", "Gt", id]);
    }
    query
}

fn row_id(value: &Value) -> OpsResult<String> {
    match value {
        Value::String(id)
            if !id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control) =>
        {
            Ok(id.clone())
        }
        Value::Number(id) if id.as_u64().is_some() => Ok(id.to_string()),
        _ => Err("snapshot_row_identity_invalid".into()),
    }
}
fn ordered_id(previous: &Value, next: &Value) -> OpsResult<()> {
    let increasing = match (previous, next) {
        (Value::String(a), Value::String(b)) => a < b,
        (Value::Number(a), Value::Number(b)) => {
            a.as_u64().zip(b.as_u64()).is_some_and(|(a, b)| a < b)
        }
        _ => false,
    };
    if !increasing {
        return Err("snapshot_page_ids_not_strictly_increasing".into());
    }
    Ok(())
}
fn stored_row(row: Value, dimensions: u32) -> OpsResult<Value> {
    let id = row_id(&row["id"])?;
    let Value::Object(mut attributes) = row else {
        return Err("snapshot_row_must_be_an_object".into());
    };
    let vector = match attributes.remove("vector") {
        None | Some(Value::Null) => None,
        Some(Value::Array(values)) => {
            if values.len() != dimensions as usize {
                return Err("snapshot_vector_dimensions_mismatch".into());
            }
            let vector: Vec<f32> = values
                .iter()
                .map(|v| {
                    v.as_f64()
                        .map(|n| n as f32)
                        .filter(|n| n.is_finite())
                        .ok_or("snapshot_vector_values_invalid")
                })
                .collect::<Result<_, _>>()?;
            if vector.iter().all(|v| *v == 0.0) {
                return Err("snapshot_zero_vector_invalid".into());
            }
            Some(serde_json::to_string(&vector)?)
        }
        _ => return Err("snapshot_vector_encoding_unsupported".into()),
    };
    attributes.remove("$dist");
    // Built by move: `json!` would deep-copy every attribute of every exported row.
    Ok(Value::Object(serde_json::Map::from_iter([
        ("key".to_owned(), Value::String(id)),
        ("attributes".to_owned(), Value::Object(attributes)),
        ("vector".to_owned(), vector.into()),
    ])))
}

async fn export_snapshot(
    pool: &PgPool,
    http: &Client,
    key: &str,
    region: &str,
    sources: &[&PlatformKnowledgeBase],
) -> OpsResult<()> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| "local_snapshot_transaction_failed")?;
    let locked: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(hashtextextended('tumble-local-kb-update',0))",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| "local_snapshot_lock_failed")?;
    if !locked {
        return Err("local_snapshot_update_already_running".into());
    }
    // No application migrations, chat tables or ingestion state are touched.
    sqlx::raw_sql("CREATE EXTENSION IF NOT EXISTS vector WITH SCHEMA public; CREATE SCHEMA IF NOT EXISTS local_kb; CREATE TABLE IF NOT EXISTS local_kb.snapshots(generation uuid NOT NULL,kb_id text NOT NULL,namespace text NOT NULL,region text NOT NULL,embedding_identity jsonb NOT NULL,source_metadata jsonb NOT NULL,table_name text NOT NULL,row_count bigint NOT NULL,captured_at timestamptz NOT NULL DEFAULT clock_timestamp(),PRIMARY KEY(generation,kb_id)); CREATE TABLE IF NOT EXISTS local_kb.active(kb_id text PRIMARY KEY,generation uuid NOT NULL,FOREIGN KEY(generation,kb_id) REFERENCES local_kb.snapshots(generation,kb_id));")
        .execute(&mut *tx).await.map_err(|_|"local_snapshot_schema_failed_pgvector_must_be_available")?;
    let generation = Uuid::new_v4();
    let mut completed = Vec::new();
    for kb in sources {
        // The v1 metadata endpoint and v2 query endpoint share the fixed regional HTTPS origin.
        let base = format!(
            "https://{region}.turbopuffer.com/v1/namespaces/{}",
            kb.namespace
        );
        let metadata = namespace_metadata(http, key, &base).await?;
        let table = tumble_retrieval::local_snapshot::local_snapshot_table_name(&kb.id, generation);
        sqlx::query(&format!("CREATE TABLE local_kb.{table}(row_key text PRIMARY KEY,attributes jsonb NOT NULL,embedding public.vector({}) )",kb.embedding.dimensions))
            .execute(&mut *tx).await.map_err(|_|"local_snapshot_staging_table_failed")?;
        let query_url = format!(
            "https://{region}.turbopuffer.com/v2/namespaces/{}/query",
            kb.namespace
        );
        let mut source = SnapshotSource {
            kb,
            base,
            metadata,
            table,
            rows: 0,
        };
        let mut last_id = None;
        loop {
            let response = http
                .post(&query_url)
                .bearer_auth(key)
                .json(&export_query(last_id.as_ref()))
                .send()
                .await
                .map_err(|_| "turbopuffer_snapshot_page_unavailable")?;
            let mut body = json_response(response).await?;
            let rows = match body.get_mut("rows").map(Value::take) {
                Some(Value::Array(rows)) if rows.len() <= PAGE_SIZE => rows,
                _ => return Err("turbopuffer_snapshot_rows_invalid".into()),
            };
            let page_rows = rows.len();
            if page_rows == 0 {
                break;
            }
            let mut batch = Vec::with_capacity(page_rows);
            for row in rows {
                if let Some(previous) = last_id.as_ref() {
                    ordered_id(previous, &row["id"])?;
                }
                last_id = Some(row["id"].clone());
                batch.push(stored_row(row, kb.embedding.dimensions)?);
            }
            sqlx::query(&format!("INSERT INTO local_kb.{}(row_key,attributes,embedding) SELECT key,attributes,vector::public.vector FROM jsonb_to_recordset($1) AS r(key text,attributes jsonb,vector text)",source.table))
                .bind(Value::Array(batch)).execute(&mut *tx).await.map_err(|_|"local_snapshot_page_insert_failed")?;
            source.rows += page_rows as u64;
            eprintln!("Snapshot {}: {} rows copied", kb.id, source.rows);
            if page_rows < PAGE_SIZE {
                break;
            }
        }
        unchanged_namespace(
            &source.metadata,
            &namespace_metadata(http, key, &source.base).await?,
        )?;
        let indexed: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM local_kb.{} WHERE embedding IS NOT NULL",
            source.table
        ))
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| "local_snapshot_vector_count_failed")?;
        if source.rows > 0 && indexed == 0 {
            return Err("snapshot_has_no_vectors_request_all_attributes_including_vector".into());
        }
        sqlx::query(&format!(
            "CREATE INDEX {}_ann ON local_kb.{} USING hnsw(embedding public.vector_cosine_ops)",
            source.table, source.table
        ))
        .execute(&mut *tx)
        .await
        .map_err(|_| "local_snapshot_vector_index_failed")?;
        sqlx::query(&format!("ANALYZE local_kb.{}", source.table))
            .execute(&mut *tx)
            .await
            .map_err(|_| "local_snapshot_analyze_failed")?;
        completed.push(source);
    }
    // Local index building can be slow: recheck every upstream namespace immediately before promotion.
    for source in &completed {
        unchanged_namespace(
            &source.metadata,
            &namespace_metadata(http, key, &source.base).await?,
        )?;
        let embedding = json!({"model":source.kb.embedding.model,"provider":source.kb.embedding.provider,"precision":source.kb.embedding.precision,"dimensions":source.kb.embedding.dimensions});
        sqlx::query("INSERT INTO local_kb.snapshots(generation,kb_id,namespace,region,embedding_identity,source_metadata,table_name,row_count) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(generation).bind(&source.kb.id).bind(&source.kb.namespace).bind(region).bind(embedding).bind(&source.metadata).bind(&source.table).bind(source.rows as i64)
            .execute(&mut *tx).await.map_err(|_|"local_snapshot_manifest_failed")?;
        sqlx::query("INSERT INTO local_kb.active(kb_id,generation) VALUES($1,$2) ON CONFLICT(kb_id) DO UPDATE SET generation=excluded.generation")
            .bind(&source.kb.id).bind(generation).execute(&mut *tx).await.map_err(|_|"local_snapshot_activation_failed")?;
    }
    tx.commit()
        .await
        .map_err(|_| "local_snapshot_commit_failed")?;
    for source in completed {
        println!(
            "Activated local snapshot {}: {} rows (generation {generation})",
            source.kb.id, source.rows
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_rows_preserve_source_attributes_and_vectors_but_not_computed_distance() {
        let row = json!({"id":"source-row","vector":[1.0,0.5],"text":"原文\nREADME","metadata_json":"{\"kind\":\"article\"}","$dist":0.2});
        let stored = stored_row(row, 2).unwrap();
        assert_eq!(
            stored["attributes"],
            json!({"id":"source-row","text":"原文\nREADME","metadata_json":"{\"kind\":\"article\"}"})
        );
        assert_eq!(stored["key"], "source-row");
        assert_eq!(stored["vector"], "[1.0,0.5]");
        assert!(stored_row(json!({"id":"wrong-dim","vector":[1.0]}), 2).is_err());
        assert!(stored_row(json!({"id":"zero","vector":[0.0,0.0]}), 2).is_err());
        assert!(stored_row(json!({"id":"overflow","vector":[1e100,0.5]}), 2).is_err());
        assert!(stored_row(json!({"id":{},"vector":[1.0,0.5]}), 2).is_err());
        // Non-vector namespace records are part of the export, not silently discarded.
        assert!(stored_row(json!({"id":7,"marker":true}), 2).unwrap()["vector"].is_null());
    }
    #[test]
    fn export_paging_preserves_id_type_and_refuses_repeated_or_reversed_pages() {
        let first = export_query(None);
        assert_eq!(first["include_attributes"], true);
        assert!(first.get("filters").is_none());
        assert_eq!(
            export_query(Some(&json!(7)))["filters"],
            json!(["id", "Gt", 7])
        );
        assert_eq!(
            export_query(Some(&json!("abc")))["filters"],
            json!(["id", "Gt", "abc"])
        );
        assert!(ordered_id(&json!(7), &json!(8)).is_ok());
        assert!(ordered_id(&json!("abc"), &json!("abd")).is_ok());
        for (a, b) in [
            (json!(7), json!(7)),
            (json!(8), json!(7)),
            (json!(7), json!("8")),
        ] {
            assert!(ordered_id(&a, &b).is_err());
        }
    }
    #[test]
    fn namespace_write_or_schema_changes_refuse_snapshot_promotion() {
        let metadata = json!({"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-02T00:00:00Z","last_write_at":"2026-01-02T00:00:00Z","schema":{"text":{"type":"string"}},"approx_row_count":10});
        let mut estimate = metadata.clone();
        estimate["approx_row_count"] = json!(11);
        assert!(unchanged_namespace(&metadata, &estimate).is_ok());
        for (field, value) in [
            ("last_write_at", json!("2026-01-03T00:00:00Z")),
            ("updated_at", json!("2026-01-03T00:00:00Z")),
            ("schema", json!({})),
            ("created_at", Value::Null),
        ] {
            let mut changed = metadata.clone();
            changed[field] = value;
            assert!(unchanged_namespace(&metadata, &changed).is_err());
        }
    }
}
