//! Runtime catalog HTTP projection and additive progress-schema contracts.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

#[tokio::test]
async fn runtime_allowlist_is_publicly_projected_but_never_uses_legacy_backends() {
    let mut value: Value = serde_json::from_str(include_str!(
        "../../../../config/knowledge-platform.example.json"
    ))
    .unwrap();
    value["knowledge_bases"][0]["id"] = json!("research_archive");
    value["knowledge_bases"][0]["name"] = json!("Research archive");
    value["knowledge_bases"][0]["namespace"] = json!("private-research-namespace");
    value["knowledge_bases"][0]["ingestion"] =
        json!({"adapter":"jsonl","options":{"path":"/private/source.jsonl"}});
    value["knowledge_bases"].as_array_mut().unwrap().truncate(1);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("platform.json");
    std::fs::write(&path, value.to_string()).unwrap();
    let catalog = tumble_catalog::KnowledgeCatalog::load_catalog(Some(&path)).unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    let mut state = AppState::new(
        pool,
        LlmClient::new(None, "https://example.invalid/v1".into(), "test".into()),
        Limits::default(),
        catalog,
    );
    // No search backend
    state.knowledge = KnowledgeClient::disabled();
    let service = app(state);
    let response = service
        .clone()
        .oneshot(
            Request::get("/api/knowledge-bases")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let public: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(public.as_array().unwrap().len(), 1);
    assert_eq!(public[0]["id"], "research_archive");
    assert_eq!(public[0]["available"], false);
    assert_eq!(public[0].as_object().unwrap().len(), 5);
    assert!(!String::from_utf8_lossy(&bytes).contains("private-research-namespace"));
    assert!(!String::from_utf8_lossy(&bytes).contains("/private/source.jsonl"));
    let response = service
        .oneshot(
            Request::post("/api/explorations")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"topic":"Research","knowledge_base":["research_archive"]}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn progress_schema_separates_targets_preserves_native_cursors_and_rejects_false_ranges() {
    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    // Only the isolated disposable test schema is changed.
    let initial: i64 = sqlx::query_scalar("SELECT count(*) FROM kb_ingestion_progress")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(initial, 0);
    for target in ["namespace:model:schema_v1", "namespace:model:schema_v2"] {
        sqlx::query("INSERT INTO kb_ingestion_progress(kb_id,target_id,source_from,source_to,timestamp_basis,resume_cursor) VALUES('research_archive',$1,'2026-11-03T17:16:19Z','2026-11-17T02:27:56Z','source_created_at',$2)")
            .bind(target).bind(json!({"incremental_next":"50526810","backfill_next":"50354844"})).execute(&pool).await.unwrap();
    }
    let rows:Vec<(String,bool,Value)>=sqlx::query_as("SELECT target_id,coverage_verified,resume_cursor FROM kb_ingestion_progress ORDER BY target_id").fetch_all(&pool).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(!rows[0].1);
    assert_eq!(rows[0].2["incremental_next"], "50526810");
    for sql in [
        "UPDATE kb_ingestion_progress SET source_from='2027-01-01'",
        "UPDATE kb_ingestion_progress SET source_from=NULL",
        "UPDATE kb_ingestion_progress SET resume_cursor='[]'::jsonb",
        "UPDATE kb_ingestion_progress SET timestamp_basis='guessed'",
        "INSERT INTO kb_ingestion_progress(kb_id,target_id,timestamp_basis,coverage_verified) VALUES('archive','empty','collected_at',true)",
    ] {
        assert!(sqlx::query(sql).execute(&pool).await.is_err(), "{sql}");
    }
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM kb_ingestion_progress WHERE NOT coverage_verified AND source_from <= source_to").fetch_one(&pool).await.unwrap();
    assert_eq!(count, 2);
    pool.close().await;
}
