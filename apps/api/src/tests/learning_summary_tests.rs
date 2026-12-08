//! Checks recap source references, size limits and compatibility with older saved content.
//! Database cases check that recaps stay private and become outdated after their source changes.

use super::*;
use crate::access::token_hash;
use crate::*;
use uuid::Uuid;
fn content() -> String {
    json!({"concepts":[{"text":"An explored concept", "sources":[1]}],"connections":[],"open_questions":[],"next_steps":[{"text":"A suggested question", "sources":[1]}]}).to_string()
}
#[test]
fn rejects_unsupported_source_numbers_and_bounds_snapshots() {
    assert!(parse_summary(&content(), 1).is_some());
    assert!(parse_summary(&content(), 0).is_none());
    assert!(parse_summary(&content().replace("[1]", "[0]"), 1).is_none());
    assert!(parse_summary(&content().replace("[1]", "[1,1]"), 1).is_none());
    let rows = (0..30)
        .map(|_| SummaryRow {
            turn_id: Uuid::new_v4(),
            node_id: Uuid::new_v4(),
            title: "Topic".into(),
            prompt: "Question".into(),
            response: "字".repeat(4000),
            answer_chars: 5000,
            prompt_chars: 8,
            total: 40,
        })
        .collect();
    let snapshot = make_snapshot(rows);
    assert!(snapshot.shortened);
    // Every fetched panel is in the recap; long answers share the budget.
    assert_eq!(snapshot.sources.len(), 30);
    assert_eq!(snapshot.total, 40);
    assert!(snapshot.sources.iter().all(|source| source.shortened));
    let value: serde_json::Value = serde_json::from_str(&snapshot.input).unwrap();
    let excerpt_chars: usize = value["excerpts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["answer"].as_str().unwrap().chars().count())
        .sum();
    let other_chars: usize = snapshot
        .sources
        .iter()
        .map(|source| source.title.chars().count() + source.question.chars().count())
        .sum();
    assert!(excerpt_chars + other_chars <= 24000);
}
#[test]
fn summaries_omit_open_questions_but_read_legacy_saved_content() {
    let mut source: serde_json::Value = serde_json::from_str(&content()).unwrap();
    source.as_object_mut().unwrap().remove("open_questions");
    assert!(parse_summary(&source.to_string(), 1).is_some());
    source["open_questions"] = json!([{"text":"Legacy question","sources":[1]}]);
    assert!(parse_summary(&source.to_string(), 1).is_none());
    let legacy: SummaryContent = serde_json::from_value(source).unwrap();
    let saved = SavedSummary {
        id: Uuid::new_v4(),
        snapshot_hash: "same".into(),
        content: sqlx::types::Json(legacy),
        sources: sqlx::types::Json(vec![]),
        total_answers: 1,
        shortened: false,
        created_at: chrono::Utc::now(),
    };
    let public = serde_json::to_value(saved.public("same")).unwrap();
    assert!(public["content"].get("open_questions").is_none());
    assert!(
        !public["content"]["next_steps"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(public["stale"], false);
    assert!(!SUMMARY_INSTRUCTIONS.contains("\"open_questions\":[]"));
}

#[tokio::test]
async fn owner_summary_cache_is_version_specific_and_private() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    let (id, node) = crate::test_support::create_exploration(&pool, "Topic", &token_hash("owner"))
        .await
        .unwrap();
    let turn = crate::test_support::create_turn(&pool, id, node, "Question", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, turn, "An explored concept")
        .await
        .unwrap();
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let snapshot = summary_snapshot(&state, id).await.ok().unwrap();
    assert_eq!(snapshot.sources[0].turn_id, turn);
    sqlx::query("INSERT INTO learning_summaries(id,exploration_id,snapshot_hash,content,sources,total_answers,shortened) VALUES($1,$2,$3,$4,$5,$6,$7)")
            .bind(Uuid::new_v4()).bind(id).bind(snapshot.hash).bind(sqlx::types::Json(parse_summary(&content(),1).unwrap())).bind(sqlx::types::Json(snapshot.sources)).bind(snapshot.total).bind(snapshot.shortened).execute(&pool).await.unwrap();
    let app = app(state);
    for method in ["GET", "POST"] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(format!("/api/explorations/{id}/summaries"))
                    .header("authorization", "Bearer owner")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["stale"], false);
        assert_eq!(body["sources"][0]["turn_id"], turn.to_string());
    }
    let next = crate::test_support::create_turn(&pool, id, node, "Another question", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, next, "Another saved answer")
        .await
        .unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::get(format!("/api/explorations/{id}/summaries"))
                .header("authorization", "Bearer owner")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body: serde_json::Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["stale"], true);
    for method in ["GET", "POST"] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(format!("/api/explorations/{id}/summaries"))
                    .header("x-share-token", "not-owner")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/summaries"))
                .header("authorization", "Bearer owner")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    sqlx::query("DELETE FROM explorations WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM learning_summaries WHERE exploration_id=$1"
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
}
