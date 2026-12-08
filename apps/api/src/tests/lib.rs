//! Checks API routing, request validation, chat creation, sharing and deletion.
//! Some tests need no database; database-backed tests use isolated schemas.
//! HTTP requests go through the router so authorization and response formats are exercised together.

use crate::access::token_hash;
use crate::db::DbError;
use axum::{
    body::Body,
    http::{Request, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use tumble_knowledge::KnowledgeBase;
use uuid::Uuid;

use super::*;

fn test_state(limits: Limits) -> AppState {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://postgres:postgres@127.0.0.1/tumble_test")
        .unwrap();
    AppState::new(
        pool,
        LlmClient::new(None, "https://example.com/v1".into(), "test".into()),
        limits,
        crate::test_support::display_catalog(),
    )
}

async fn body_json(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn shutdown_wakes_existing_and_late_waiters_across_state_clones() {
    let state = test_state(Limits::default());
    let clone = state.clone();
    let pending = state.wait_for_shutdown();
    tokio::pin!(pending);
    assert!(futures_util::poll!(&mut pending).is_pending());
    assert!(!state.is_shutting_down());
    clone.begin_shutdown();
    state.begin_shutdown();
    assert!(state.is_shutting_down());
    assert!(clone.is_shutting_down());
    tokio::time::timeout(std::time::Duration::from_secs(1), pending)
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), clone.wait_for_shutdown())
        .await
        .unwrap();
}

#[tokio::test]
async fn health_and_validation_work_without_a_database() {
    let service = app(test_state(Limits::default()));
    let health = service
        .clone()
        .oneshot(Request::get("/api/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(health.headers()["x-frame-options"], "DENY");
    assert_eq!(health.headers()["x-content-type-options"], "nosniff");
    assert_eq!(health.headers()["cache-control"], "no-store");
    assert!(
        !health.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("'unsafe-eval'")
    );
    assert!(
        health.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("script-src 'self' 'wasm-unsafe-eval';")
    );
    assert_eq!(body_json(health).await, json!({"status":"ok"}));

    let invalid = service
        .clone()
        .oneshot(
            Request::post("/api/explorations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"topic":"  "}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let malformed = service
        .clone()
        .oneshot(
            Request::post("/api/explorations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("not JSON"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(malformed.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        malformed.headers()[header::CONTENT_TYPE],
        "application/json"
    );

    let missing_auth = service
        .oneshot(
            Request::get(format!("/api/explorations/{}", Uuid::new_v4()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_auth.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn invalid_roadmap_selection_is_rejected_before_database_access() {
    for selection in [
        json!({"roadmap_id":"unknown", "version":1, "topic_id":"networking/dns"}),
        json!({"roadmap_id":"devops", "version":999, "topic_id":"networking/dns"}),
        json!({"roadmap_id":"devops", "version":1, "topic_id":"not/a-topic"}),
        json!({"roadmap_id":"devops", "version":1, "topic_id":"networking/dns", "instructions":"client replacement"}),
    ] {
        let response = app(test_state(Limits::default()))
            .oneshot(
                Request::post("/api/explorations")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({"topic":"DNS", "roadmap":selection}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
}

#[tokio::test]
async fn roadmap_creation_pins_validated_context_without_exposing_instructions() {
    let Some(url) = crate::test_support::database_url() else {
        return;
    };
    let pool = crate::test_support::pool(&url).await;
    let service = app(AppState::new(
        pool.clone(),
        LlmClient::new(None, "https://example.com/v1".into(), "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    let response = service.oneshot(Request::post("/api/explorations")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"topic":"DevOps: DNS", "roadmap":{"roadmap_id":"devops","version":1,"topic_id":"networking/dns"}}).to_string())).unwrap()
        ).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = body_json(response).await;
    assert!(response.get("write_token").is_some());
    assert_eq!(response["roadmap_context"], true);
    assert!(!response.to_string().contains("server-curated"));
    let id = response["exploration_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let context = roadmap::load(&pool, id).await.unwrap().unwrap();
    assert_eq!(context.roadmap_id, "devops");
    assert_eq!(context.roadmap_version, 1);
    assert_eq!(context.topic_id, "networking/dns");
}

#[tokio::test]
async fn catalog_lists_hn_and_rejects_disabled_or_unknown_selections_before_database_access() {
    let mut state = test_state(Limits::default());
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
    let catalog = body_json(response).await;
    let source = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "hacker_news")
        .unwrap();
    assert_eq!(source["name"], "Hacker News articles");
    assert_eq!(
        catalog.as_array().unwrap().len(),
        crate::test_support::display_catalog().definitions().len()
    );
    let github = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "github_trending")
        .unwrap();
    assert_eq!(github["available"], false);
    assert_eq!(source["available"], false);
    for selection in [
        json!(["hacker_news"]),
        json!(["archive"]),
        json!(["archive", "hacker_news"]),
        json!(["archive", "archive"]),
        json!(["unknown"]),
    ] {
        let response = service
            .clone()
            .oneshot(
                Request::post("/api/explorations")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({"topic":"World", "knowledge_base":selection}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
}

#[tokio::test]
async fn invalid_knowledge_base_is_rejected_before_database_access() {
    let response = app(test_state(Limits::default()))
        .oneshot(
            Request::post("/api/explorations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"topic":"UI","knowledge_base":"untrusted-custom-source"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn hacker_news_sources_persist_and_inherit_when_database_is_configured() {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    let Some(url) = crate::test_support::database_url() else {
        return;
    };
    let pool = crate::test_support::pool(&url).await;
    let mode = Arc::new(AtomicUsize::new(0));
    let queries = Arc::new(AtomicUsize::new(0));
    let inputs = Arc::new(Mutex::new(Vec::<Value>::new()));
    let mock=Router::new()
            .route("/chat/completions",post({let inputs=inputs.clone();move |Json(body):Json<Value>| {
                let streaming=body["stream"]==true;
                inputs.lock().unwrap().push(body);
                async move {
                    if !streaming {return Json(json!({"choices":[{"finish_reason":"stop","message":{"content":"Improve this interface"}}]})).into_response();}
([("content-type","text/event-stream")],"data: {\"choices\":[{\"delta\":{\"content\":\"Use [[typography]] [1](https://example.org/design).\"},\"finish_reason\":null}]}\n\ndata: [DONE]\n\n").into_response()}
            }}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mock_task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let mut state = AppState::new(
        pool.clone(),
        LlmClient::new(Some("test-key".into()), origin.clone(), "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    state.knowledge = crate::test_support::knowledge_fixture({
        let mode = mode.clone();
        let queries = queries.clone();
        move || {
            let count = queries.fetch_add(1, Ordering::SeqCst) + 1;
            match mode.load(Ordering::SeqCst) {
                2 => Err(tumble_knowledge::RetrievalError::new(
                    tumble_knowledge::RetrievalFailure::IndexUnavailable,
                    "Search index unavailable",
                )),
                1 => Ok(vec![]),
                _ => Ok(vec![json!({"id":1,"score":0.8,"payload":{
                    "document_id":"doc","hn_id":42,"title":"UI article",
                    "linked_article_fetched":true,"article_url":"https://example.org/design",
                    "chunk_text":format!("Design evidence revision {count}")
                }})]),
            }
        }
    });
    let service = app(state);
    let create = |body: Value| {
        Request::post("/api/explorations")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let created = body_json(
        service
            .clone()
            .oneshot(create(
                json!({"topic":"Improve UI","knowledge_base":"hacker_news"}),
            ))
            .await
            .unwrap(),
    )
    .await;
    let id: Uuid = created["exploration_id"].as_str().unwrap().parse().unwrap();
    let root: Uuid = created["root_node_id"].as_str().unwrap().parse().unwrap();
    let token = created["write_token"].as_str().unwrap();
    let ask = |node: Uuid, suffix: &str| {
        Request::post(format!("/api/explorations/{id}/nodes/{node}/turns{suffix}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::from(r#"{"prompt":"Improve this interface"}"#))
            .unwrap()
    };
    let response = service.clone().oneshot(ask(root, "")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let stream = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(stream.contains("\"retrieval_status\":\"matched\""));
    assert!(stream.contains("event: done"));
    let hydrated = db::hydrate(&pool, id, true, None, false).await.unwrap();
    assert_eq!(
        hydrated.exploration.knowledge_base,
        KnowledgeBase::HackerNews
    );
    assert_eq!(
        hydrated.nodes[0].turn_count,
        hydrated.nodes[0].turns.len() as i64
    );
    let turn = &hydrated.nodes[0].turns[0];
    assert_eq!(turn.sources.0.len(), 1);
    let first_excerpt = turn.sources[0].excerpt.clone();
    let turn_id = turn.id;
    assert!(
        inputs.lock().unwrap()[0]["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains("Knowledge-base evidence")
    );
    let child = db::create_child(&pool, id, root, "Typography", Some(turn_id), 20, 100)
        .await
        .unwrap()
        .0;
    let response = service.clone().oneshot(ask(child.id, "")).await.unwrap();
    response.into_body().collect().await.unwrap();
    assert_eq!(queries.load(Ordering::SeqCst), 2);
    let response = service
        .clone()
        .oneshot(ask(root, &format!("/{turn_id}/revise")))
        .await
        .unwrap();
    response.into_body().collect().await.unwrap();
    let hydrated = db::hydrate(&pool, id, true, None, false).await.unwrap();
    assert_ne!(hydrated.nodes[0].turns[0].sources[0].excerpt, first_excerpt);
    db::create_share(
        &pool,
        id,
        &token_hash(token),
        None,
        &token_hash("kb-reader"),
    )
    .await
    .unwrap();
    let shared = service
        .clone()
        .oneshot(
            Request::get(format!("/api/explorations/{id}"))
                .header("x-share-token", "kb-reader")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let shared = body_json(shared).await;
    assert_eq!(shared["can_write"], false);
    assert_eq!(
        shared["nodes"][0]["turns"][0]["sources"][0]["metadata"]["hn_id"],
        42
    );
    mode.store(1, Ordering::SeqCst);
    let calls = inputs.lock().unwrap().len();
    let response = service.clone().oneshot(ask(root, "")).await.unwrap();
    let stream = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(stream.contains("no_matches"));
    assert!(inputs.lock().unwrap().len() > calls);
    assert!(stream.contains("Use "));
    let before = db::hydrate(&pool, id, true, None, false)
        .await
        .unwrap()
        .nodes[0]
        .turns
        .len();
    mode.store(2, Ordering::SeqCst);
    let response = service.clone().oneshot(ask(root, "")).await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body_json(response).await["error"],
        tumble_knowledge::RetrievalFailure::IndexUnavailable.user_message()
    );
    assert_eq!(
        db::hydrate(&pool, id, true, None, false)
            .await
            .unwrap()
            .nodes[0]
            .turns
            .len(),
        before
    );
    let general = body_json(
        service
            .clone()
            .oneshot(create(json!({"topic":"General question"})))
            .await
            .unwrap(),
    )
    .await;
    let gid: Uuid = general["exploration_id"].as_str().unwrap().parse().unwrap();
    let query_count = queries.load(Ordering::SeqCst);
    let response = service
        .clone()
        .oneshot(
            Request::post(format!(
                "/api/explorations/{gid}/nodes/{}/turns",
                general["root_node_id"].as_str().unwrap()
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", general["write_token"].as_str().unwrap()),
            )
            .body(Body::from(r#"{"prompt":"Explain general knowledge"}"#))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.into_body().collect().await.unwrap();
    assert_eq!(queries.load(Ordering::SeqCst), query_count);
    assert!(
        !inputs.lock().unwrap().last().unwrap()["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains("Knowledge-base evidence")
    );
    // A panel override must control real generation, even when the exploration default is HN.
    let changed = service
        .clone()
        .oneshot(
            Request::patch(format!("/api/explorations/{id}/knowledge-base"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::from(
                    json!({"scope":"branch","node_id":root,"knowledge_base":"general"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(changed.status(), StatusCode::OK);
    let queries_before = queries.load(Ordering::SeqCst);
    let response = service.clone().oneshot(ask(root, "")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let stream = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(stream.contains("\"knowledge_base\":\"general\""));
    assert_eq!(queries.load(Ordering::SeqCst), queries_before);
    assert_eq!(
        db::node_turns(&pool, root)
            .await
            .unwrap()
            .last()
            .unwrap()
            .knowledge_base,
        KnowledgeBase::General
    );
    assert_eq!(
        db::turn(&pool, root, turn_id).await.unwrap().knowledge_base,
        KnowledgeBase::HackerNews
    );
    assert_eq!(
        db::turn(&pool, root, turn_id).await.unwrap().sources[0].excerpt,
        first_excerpt
    );
    sqlx::query("DELETE FROM explorations WHERE id = ANY($1)")
        .bind(vec![id, gid])
        .execute(&pool)
        .await
        .unwrap();
    mock_task.abort();
}

#[tokio::test]
async fn production_app_serves_spa_fallback_and_json_api_errors() {
    let directory = std::env::temp_dir().join(format!("tumble-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("index.html"), "<h1>Workspace</h1>").unwrap();
    let service = app_with_static_dir(test_state(Limits::default()), &directory);

    let frontend = service
        .clone()
        .oneshot(
            Request::get(format!("/e/{}/{}", Uuid::new_v4(), Uuid::new_v4()))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(frontend.status(), StatusCode::OK);

    let api_error = service
        .oneshot(Request::get("/api/nope").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(api_error.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        api_error.headers()[header::CONTENT_TYPE],
        "application/json"
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn deleting_exploration_requires_owner_and_cascades_when_configured() {
    let Some(url) = crate::test_support::database_url() else {
        return;
    };
    let pool = crate::test_support::pool(&url).await;
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Delete me", &token_hash("owner"))
            .await
            .unwrap();
    let (other, _) =
        crate::test_support::create_exploration(&pool, "Keep me", &token_hash("other-owner"))
            .await
            .unwrap();
    let turn = crate::test_support::create_turn(&pool, id, root, "Question", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, turn, "Answer").await.unwrap();
    let child = db::create_child(&pool, id, root, "Child", Some(turn), 20, 100)
        .await
        .unwrap();
    let child_turn = crate::test_support::create_turn(&pool, id, child.0.id, "Follow up", 30)
        .await
        .unwrap();
    db::create_share(&pool, id, &token_hash("owner"), None, &token_hash("reader"))
        .await
        .unwrap();
    let service = app(AppState::new(
        pool.clone(),
        LlmClient::new(None, "https://example.com".into(), "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    for (token, expected) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("wrong"), StatusCode::NOT_FOUND),
        (Some("reader"), StatusCode::NOT_FOUND),
    ] {
        let mut request = Request::delete(format!("/api/explorations/{id}"));
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let response = service
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
    let response = service
        .clone()
        .oneshot(
            Request::delete(format!("/api/explorations/{id}"))
                .header("X-Share-Token", "reader")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        db::can_write(&pool, id, &token_hash("owner"))
            .await
            .unwrap()
    );
    let blocked = service
        .clone()
        .oneshot(
            Request::delete(format!("/api/explorations/{id}"))
                .header(header::AUTHORIZATION, "Bearer owner")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::CONFLICT);
    db::complete_turn(&pool, child_turn, "Finished child")
        .await
        .unwrap();
    let response = service
        .clone()
        .oneshot(
            Request::delete(format!("/api/explorations/{id}"))
                .header(header::AUTHORIZATION, "Bearer owner")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .is_empty()
    );
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM nodes WHERE exploration_id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0);
    let turns: i64 = sqlx::query_scalar("SELECT count(*) FROM turns WHERE id = $1 OR node_id = $2")
        .bind(turn)
        .bind(child.0.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(turns, 0);
    let shares: i64 =
        sqlx::query_scalar("SELECT count(*) FROM exploration_shares WHERE exploration_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(shares, 0);
    assert!(
        db::can_write(&pool, other, &token_hash("other-owner"))
            .await
            .unwrap()
    );
    for token in ["owner", "reader"] {
        let response = service
            .clone()
            .oneshot(
                Request::get(format!("/api/explorations/{id}"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header("X-Share-Token", token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    let response = service
        .oneshot(
            Request::delete(format!("/api/explorations/{id}"))
                .header(header::AUTHORIZATION, "Bearer owner")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    db::delete_exploration(&pool, other, &token_hash("other-owner"))
        .await
        .unwrap();
}

#[tokio::test]
async fn postgres_routes_reuse_branches_and_scope_shares_when_configured() {
    let Some(url) = crate::test_support::database_url() else {
        return;
    };
    let pool = crate::test_support::pool(&url).await;
    let limits = Limits {
        max_nodes: 4,
        ..Limits::default()
    };
    let service = app(AppState::new(
        pool.clone(),
        LlmClient::new(None, "https://example.com/v1".into(), "test".into()),
        limits,
        crate::test_support::display_catalog(),
    ));

    let created = service
        .clone()
        .oneshot(
            Request::post("/api/explorations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"topic":"Transformer internals"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let created = body_json(created).await;
    let id = created["exploration_id"].as_str().unwrap();
    let root = created["root_node_id"].as_str().unwrap();
    let token = created["write_token"].as_str().unwrap();
    let exploration_id = Uuid::parse_str(id).unwrap();
    let root_id = Uuid::parse_str(root).unwrap();

    let wrong = service
        .clone()
        .oneshot(
            Request::get(format!("/api/explorations/{id}"))
                .header(header::AUTHORIZATION, "Bearer wrong")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::NOT_FOUND);

    let unavailable = service
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/nodes/{root}/turns"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"prompt":"Explain it"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);

    let first = service
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/nodes"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"parent_id":"{root}","concept":"Attention"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let first = body_json(first).await;
    assert_eq!(first["created"], true);
    assert_eq!(first["title"], "Attention");
    let attention_id = Uuid::parse_str(first["id"].as_str().unwrap()).unwrap();

    sqlx::query("UPDATE nodes SET created_at = now() - interval '2 seconds' WHERE id = $1")
        .bind(attention_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO nodes (id, exploration_id, parent_id, title, depth, created_at)
             VALUES ($1, $2, $3, ' attention ', 1, now() - interval '1 second')",
    )
    .bind(Uuid::new_v4())
    .bind(exploration_id)
    .bind(root_id)
    .execute(&pool)
    .await
    .unwrap();

    let reused = service
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/nodes"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"parent_id":"{root}","concept":"  aTtEnTiOn  "}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reused.status(), StatusCode::OK);
    let reused = body_json(reused).await;
    assert_eq!(reused["created"], false);
    assert_eq!(reused["id"], attention_id.to_string());

    let sibling = service
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/nodes"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"parent_id":"{root}","concept":"RLHF"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sibling.status(), StatusCode::OK);
    let sibling = body_json(sibling).await;
    assert_eq!(sibling["created"], true);
    let rlhf_id = Uuid::parse_str(sibling["id"].as_str().unwrap()).unwrap();

    for (node_id, response) in [(attention_id, "attention answer"), (rlhf_id, "RLHF answer")] {
        sqlx::query(
            "INSERT INTO turns (id, node_id, prompt, response, status, completed_at)
                 VALUES ($1, $2, 'Explain', $3, 'completed', now())",
        )
        .bind(Uuid::new_v4())
        .bind(node_id)
        .bind(response)
        .execute(&pool)
        .await
        .unwrap();
    }

    let limit = service
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/nodes"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"parent_id":"{root}","concept":"Other"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(limit.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // Branches created before any parent answer have no invented future provenance.
    let parent_turn = Uuid::new_v4();
    sqlx::query("INSERT INTO turns (id, node_id, prompt, response, status) VALUES ($1, $2, 'Explain', 'Parent explanation details', 'completed')")
            .bind(parent_turn).bind(root_id).execute(&pool).await.unwrap();
    let context = db::generation_context(&pool, exploration_id, attention_id, HISTORY_TURNS, None)
        .await
        .unwrap();
    assert!(context.parent_response.is_none());
    sqlx::query("UPDATE nodes SET origin_turn_id = $1, origin_response = (SELECT response FROM turns WHERE id=$1) WHERE id = $2")
            .bind(parent_turn)
            .bind(attention_id)
            .execute(&pool)
            .await
            .unwrap();
    let newer_turn = Uuid::new_v4();
    sqlx::query("INSERT INTO turns (id, node_id, prompt, response, status) VALUES ($1, $2, 'Follow up', 'Unrelated newer answer', 'completed')")
            .bind(newer_turn).bind(root_id).execute(&pool).await.unwrap();
    let anchored = db::generation_context(&pool, exploration_id, attention_id, HISTORY_TURNS, None)
        .await
        .unwrap();
    assert_eq!(
        anchored.parent_response.as_deref(),
        Some("Parent explanation details")
    );
    assert!(matches!(
        db::create_child(
            &pool,
            exploration_id,
            root_id,
            "Invalid",
            Some(Uuid::new_v4()),
            20,
            4
        )
        .await,
        Err(DbError::NotFound)
    ));
    assert!(matches!(
        db::save_partial_turn(&pool, parent_turn, "Not running").await,
        Err(DbError::LostLease)
    ));

    // Revisions preserve old answers and reject concurrent edits or foreign node IDs.
    let revised =
        crate::test_support::revise_turn(&pool, exploration_id, root_id, parent_turn, "New prompt")
            .await;
    let revised = revised.unwrap();
    assert_ne!(revised, parent_turn);
    assert!(matches!(
        crate::test_support::revise_turn(&pool, exploration_id, root_id, parent_turn, "Again")
            .await,
        Err(DbError::RunningTurn)
    ));
    db::complete_turn(&pool, revised, "Revised answer")
        .await
        .unwrap();
    let row: (String, String) = sqlx::query_as("SELECT prompt, response FROM turns WHERE id = $1")
        .bind(parent_turn)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row, ("Explain".into(), "Parent explanation details".into()));
    let archived = db::history(&pool, root_id).await.unwrap();
    assert!(archived.iter().any(|turn| turn.id == parent_turn));
    assert_eq!(
        db::generation_context(&pool, exploration_id, attention_id, HISTORY_TURNS, None)
            .await
            .unwrap()
            .parent_response
            .as_deref(),
        Some("Parent explanation details")
    );
    assert!(matches!(
        crate::test_support::revise_turn(
            &pool,
            exploration_id,
            attention_id,
            parent_turn,
            "Wrong node"
        )
        .await,
        Err(DbError::NotFound)
    ));

    let path_share = service
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/share"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"scope":"path","node_id":"{attention_id}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(path_share.status(), StatusCode::OK);
    let path_token = body_json(path_share).await["share_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let shares = service
        .clone()
        .oneshot(
            Request::get(format!("/api/explorations/{id}/shares"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(shares.status(), StatusCode::OK);
    let shares = body_json(shares).await;
    let share_id = shares[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(shares[0]["node_id"], attention_id.to_string());
    assert!(shares[0].get("token_hash").is_none());
    let denied = service
        .clone()
        .oneshot(
            Request::get(format!("/api/explorations/{id}/shares"))
                .header("x-share-token", &path_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

    let path_hydration = service
        .clone()
        .oneshot(
            Request::get(format!("/api/explorations/{id}"))
                .header("x-share-token", &path_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(path_hydration.status(), StatusCode::OK);
    let path_hydration = body_json(path_hydration).await;
    assert_eq!(path_hydration["can_write"], false);
    let path_nodes = path_hydration["nodes"].as_array().unwrap();
    assert_eq!(path_nodes.len(), 2);
    assert_eq!(path_nodes[0]["title"], "Transformer internals");
    assert_eq!(path_nodes[1]["title"], "Attention");
    assert_eq!(path_nodes[1]["turns"].as_array().unwrap().len(), 1);

    let revoked = service
        .clone()
        .oneshot(
            Request::delete(format!("/api/explorations/{id}/shares/{share_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::NO_CONTENT);
    let revoked_view = service
        .clone()
        .oneshot(
            Request::get(format!("/api/explorations/{id}"))
                .header("x-share-token", &path_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked_view.status(), StatusCode::NOT_FOUND);

    let all_share = service
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/share"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"scope":"all"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(all_share.status(), StatusCode::OK);
    let all_token = body_json(all_share).await["share_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let all_hydration = service
        .clone()
        .oneshot(
            Request::get(format!("/api/explorations/{id}"))
                .header("x-share-token", all_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(all_hydration.status(), StatusCode::OK);
    assert_eq!(
        body_json(all_hydration).await["nodes"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    let owner_hydration = service
        .clone()
        .oneshot(
            Request::get(format!("/api/explorations/{id}"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let owner_hydration = body_json(owner_hydration).await;
    assert_eq!(owner_hydration["can_write"], true);
    assert_eq!(owner_hydration["nodes"].as_array().unwrap().len(), 4);

    let other = service
        .clone()
        .oneshot(
            Request::post("/api/explorations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"topic":"Other exploration"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let other = body_json(other).await;
    let other_id = Uuid::parse_str(other["exploration_id"].as_str().unwrap()).unwrap();
    let other_root = other["root_node_id"].as_str().unwrap();
    let invalid_path = service
        .oneshot(
            Request::post(format!("/api/explorations/{id}/share"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"scope":"path","node_id":"{other_root}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid_path.status(), StatusCode::NOT_FOUND);

    sqlx::query("DELETE FROM explorations WHERE id = ANY($1)")
        .bind(&[exploration_id, other_id][..])
        .execute(&pool)
        .await
        .unwrap();
}

#[test]
fn explicit_limits_reject_values_outside_their_representation() {
    for (name, maximum) in [
        ("MAX_EXPLORATION_DEPTH", i32::MAX as u64),
        ("MAX_EXPLORATION_NODES", u64::from(u32::MAX)),
        ("MAX_TURNS_PER_PANEL", u64::from(u32::MAX)),
        (
            "MAX_CONCURRENT_GENERATIONS",
            (Semaphore::MAX_PERMITS as u64).min(i64::MAX as u64),
        ),
    ] {
        assert_eq!(parse_limit_setting(name, "1", maximum).unwrap(), 1);
        assert_eq!(
            parse_limit_setting(name, &maximum.to_string(), maximum).unwrap(),
            maximum
        );
        for invalid in [
            "0".to_owned(),
            "-1".into(),
            "invalid".into(),
            (maximum + 1).to_string(),
        ] {
            let error = parse_limit_setting(name, &invalid, maximum).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
            assert!(error.to_string().contains(name));
        }
    }
}

#[tokio::test]
async fn malformed_owner_rotation_uses_the_shared_json_error() {
    let response = app(test_state(Limits::default()))
        .oneshot(
            Request::post(format!("/api/explorations/{}/owner-token", Uuid::new_v4()))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("not JSON"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    assert_eq!(
        body_json(response).await,
        json!({"error":"Invalid JSON request body"})
    );
}

#[tokio::test]
async fn readiness_has_an_overall_deadline_when_the_database_pool_is_exhausted() {
    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let mut held = Vec::new();
    for _ in 0..pool.options().get_max_connections() {
        held.push(pool.acquire().await.unwrap());
    }
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        app(state).oneshot(Request::get("/api/ready").body(Body::empty()).unwrap()),
    )
    .await
    .expect("readiness must not wait for the pool's longer acquisition timeout")
    .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body_json(response).await,
        json!({"error":"Database readiness check timed out"})
    );
    drop(held);
}

#[tokio::test]
async fn sharing_requests_reject_unknown_fields_before_database_work() {
    let service = app(test_state(Limits::default()));
    let id = Uuid::new_v4();
    for (route, body) in [
        (
            "owner-token",
            json!({"new_token":"a".repeat(64),"unexpected":true}),
        ),
        ("share", json!({"scope":"all","unexpected":true})),
        (
            "share",
            json!({"scope":"path","node_id":Uuid::new_v4(),"unexpected":true}),
        ),
    ] {
        let response = service
            .clone()
            .oneshot(
                Request::post(format!("/api/explorations/{id}/{route}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            body_json(response).await,
            json!({"error":"Invalid JSON request body"})
        );
    }
}

#[tokio::test]
async fn owner_rotation_rejects_the_current_token_and_accepts_a_replacement() {
    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    let token = "a".repeat(64);
    let replacement = "b".repeat(64);
    let (id, _) = test_support::create_exploration(&pool, "Rotation", &token_hash(&token))
        .await
        .unwrap();
    let service = app(AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    for (next, expected, message) in [
        (
            "not hex",
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("Owner token must contain 64 hexadecimal characters"),
        ),
        (
            token.as_str(),
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("Replacement owner token must differ from the current token"),
        ),
        (replacement.as_str(), StatusCode::NO_CONTENT, None),
    ] {
        let response = service
            .clone()
            .oneshot(
                Request::post(format!("/api/explorations/{id}/owner-token"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::from(json!({"new_token":next}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
        if let Some(message) = message {
            assert_eq!(body_json(response).await, json!({"error":message}));
            assert!(db::can_write(&pool, id, &token_hash(&token)).await.unwrap());
        }
    }
    assert!(!db::can_write(&pool, id, &token_hash(&token)).await.unwrap());
    assert!(
        db::can_write(&pool, id, &token_hash(&replacement))
            .await
            .unwrap()
    );
    db::delete_exploration(&pool, id, &token_hash(&replacement))
        .await
        .unwrap();
}

#[tokio::test]
async fn malformed_sharing_values_fail_locally_but_valid_values_still_require_owner_access() {
    let service = app(test_state(Limits::default()));
    let id = Uuid::new_v4();
    for (method, suffix, body, message) in [
        (
            "POST",
            "owner-token".into(),
            json!({"new_token":"short"}),
            "Owner token must contain 64 hexadecimal characters",
        ),
        (
            "POST",
            "owner-token".into(),
            json!({"new_token":"z".repeat(64)}),
            "Owner token must contain 64 hexadecimal characters",
        ),
        (
            "POST",
            "share".into(),
            json!({"scope":"path","node_id":"not-a-uuid"}),
            "Invalid identifier",
        ),
        (
            "DELETE",
            "shares/short".into(),
            json!(null),
            "Invalid share identifier",
        ),
        (
            "DELETE",
            format!("shares/{}", "z".repeat(64)),
            json!(null),
            "Invalid share identifier",
        ),
    ] {
        let response = service
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(format!("/api/explorations/{id}/{suffix}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    // Bad credentials must not trigger database access before a format error.
                    .header(header::AUTHORIZATION, "Bearer invalid")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body_json(response).await, json!({"error":message}));
    }
    for (method, suffix, body) in [
        (
            "POST",
            "owner-token".into(),
            json!({"new_token":"a".repeat(64)}),
        ),
        ("POST", "share".into(), json!({"scope":"all"})),
        ("DELETE", format!("shares/{}", "a".repeat(64)), json!(null)),
    ] {
        let response = service
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(format!("/api/explorations/{id}/{suffix}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            body_json(response).await,
            json!({"error":"A bearer write token is required"})
        );
    }
}
