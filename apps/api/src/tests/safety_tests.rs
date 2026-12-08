//! Checks rules that must hold across retries, edits, concurrent requests and shutdown.
//! Database-backed cases use isolated schemas and local fake answer providers.
//! These cases protect saved history, access boundaries, generation limits and partial answers.

use super::*;
use crate::access::{new_token, token_hash};
use crate::db::DbError;
use axum::http::HeaderValue;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use std::{convert::Infallible, time::Duration};
use tower::ServiceExt;
use tumble_knowledge::KnowledgeBase;
use uuid::Uuid;

async fn database() -> Option<PgPool> {
    Some(test_support::pool(&test_support::database_url()?).await)
}
fn begin<'a>(
    exploration: Uuid,
    node: Uuid,
    prompt: &'a str,
    key: Uuid,
    revision: Option<Uuid>,
) -> db::BeginTurn<'a> {
    db::BeginTurn {
        exploration_id: exploration,
        node_id: node,
        prompt,
        revision,
        request_key: Some(key),
        max_turns: 30,
        max_generations: 1,
    }
}

#[tokio::test]
async fn revisions_freeze_streaming_provenance_and_mark_dependents_stale() {
    let Some(pool) = database().await else { return };
    let (id, root) = crate::test_support::create_exploration(&pool, "Topic", &token_hash("owner"))
        .await
        .unwrap();
    let first = crate::test_support::create_turn(&pool, id, root, "First", 30)
        .await
        .unwrap();
    db::save_partial_turn(&pool, first, "Original partial [[concept]]")
        .await
        .unwrap();
    let (child, _) = db::create_child(&pool, id, root, "concept", Some(first), 20, 100)
        .await
        .unwrap();
    db::complete_turn(&pool, first, "Original full answer")
        .await
        .unwrap();
    let second = crate::test_support::create_turn(&pool, id, root, "Follow up", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, second, "Depends on original")
        .await
        .unwrap();
    let revised = crate::test_support::revise_turn(&pool, id, root, first, "Revised prompt")
        .await
        .unwrap();
    assert_ne!(first, revised);
    db::complete_turn(&pool, revised, "Different answer")
        .await
        .unwrap();
    assert_eq!(
        db::turn(&pool, root, first).await.unwrap().response,
        "Original full answer"
    );
    assert_eq!(
        db::generation_context(&pool, id, child.id, 8, None)
            .await
            .unwrap()
            .parent_response
            .as_deref(),
        Some("Original partial [[concept]]")
    );
    assert!(db::turn(&pool, root, second).await.unwrap().context_stale);
    let context = db::generation_context(&pool, id, root, 8, None)
        .await
        .unwrap();
    assert_eq!(context.turns.len(), 1);
    assert_eq!(context.turns[0].response, "Different answer");
    assert_eq!(db::node_turns(&pool, root).await.unwrap().len(), 2);
    assert_eq!(db::history(&pool, root).await.unwrap().len(), 1);
}

#[tokio::test]
async fn live_leases_survive_startup_and_expired_generators_cannot_write() {
    let Some(pool) = database().await else { return };
    let (id, root) = crate::test_support::create_exploration(&pool, "Lease", &token_hash("owner"))
        .await
        .unwrap();
    let first =
        crate::test_support::begin_turn(&pool, begin(id, root, "First", Uuid::new_v4(), None))
            .await
            .unwrap()
            .0;
    // A second API's startup and periodic recovery must leave this live lease alone.
    db::maintenance(&pool, 0).await.unwrap();
    assert_eq!(
        db::turn(&pool, root, first).await.unwrap().status,
        "running"
    );
    db::renew_lease(&pool, first).await.unwrap();
    sqlx::query("UPDATE turns SET lease_expires_at=now()-interval '1 second' WHERE id=$1")
        .bind(first)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        db::complete_turn(&pool, first, "Late answer").await,
        Err(DbError::LostLease)
    ));
    db::maintenance(&pool, 0).await.unwrap();
    assert_eq!(db::turn(&pool, root, first).await.unwrap().status, "failed");
    assert!(matches!(
        db::renew_lease(&pool, first).await,
        Err(DbError::LostLease)
    ));
    let next = crate::test_support::begin_turn(
        &pool,
        begin(id, root, "Retry", Uuid::new_v4(), Some(first)),
    )
    .await
    .unwrap()
    .0;
    assert!(matches!(
        db::fail_turn(&pool, first, "Late", "stale").await,
        Err(DbError::LostLease)
    ));
    db::complete_turn(&pool, next, "Recovered").await.unwrap();
}

#[tokio::test]
async fn concurrent_requests_are_idempotent_and_capacity_is_database_wide() {
    let Some(pool) = database().await else { return };
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Concurrent", &token_hash("owner"))
            .await
            .unwrap();
    let key = Uuid::new_v4();
    let (a, b) = tokio::join!(
        crate::test_support::begin_turn(&pool, begin(id, root, "Same", key, None)),
        crate::test_support::begin_turn(&pool, begin(id, root, "Same", key, None))
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.0, b.0);
    assert_ne!(a.1, b.1);
    assert!(matches!(
        crate::test_support::begin_turn(&pool, begin(id, root, "Different", key, None)).await,
        Err(DbError::IdempotencyConflict)
    ));
    let (other, other_root) =
        crate::test_support::create_exploration(&pool, "Other", &token_hash("owner"))
            .await
            .unwrap();
    assert!(matches!(
        crate::test_support::begin_turn(
            &pool,
            begin(other, other_root, "New", Uuid::new_v4(), None)
        )
        .await,
        Err(DbError::Capacity)
    ));
    db::fail_turn(&pool, a.0, "", "Provider failed")
        .await
        .unwrap();
    assert_eq!(
        crate::test_support::begin_turn(&pool, begin(id, root, "Same", key, None))
            .await
            .unwrap(),
        (a.0, false)
    );
    crate::test_support::begin_turn(&pool, begin(other, other_root, "New", Uuid::new_v4(), None))
        .await
        .unwrap();
}

#[tokio::test]
async fn source_snapshot_and_provider_failure_replay_keep_the_saved_identity() {
    let Some(pool) = database().await else { return };
    let provider = Router::new().route(
        "/chat/completions",
        post(|| async { StatusCode::UNAUTHORIZED }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
    let service = app(AppState::new(
        pool.clone(),
        LlmClient::new(Some("test".into()), format!("http://{addr}"), "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Failure", &token_hash("owner"))
            .await
            .unwrap();
    let key = Uuid::new_v4();
    let request = || {
        Request::post(format!("/api/explorations/{id}/nodes/{root}/turns"))
            .header("authorization", "Bearer owner")
            .header("content-type", "application/json")
            .header("idempotency-key", key.to_string())
            .body(Body::from(r#"{"prompt":"Explain"}"#))
            .unwrap()
    };
    let response = service.clone().oneshot(request()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let events = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(events.find("event: start").unwrap() < events.find("event: error").unwrap());
    let turns = db::node_turns(&pool, root).await.unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].status, "failed");
    let response = service.oneshot(request()).await.unwrap();
    let replay = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(replay.contains("event: snapshot"));
    assert!(replay.contains(&turns[0].id.to_string()));
    assert_eq!(db::node_turns(&pool, root).await.unwrap().len(), 1);
    server.abort();
}

#[tokio::test]
async fn lazy_reads_enforce_path_scope_and_owner_rotation_rejects_shares() {
    let Some(pool) = database().await else { return };
    let (id, root) = crate::test_support::create_exploration(&pool, "Lazy", &token_hash("owner"))
        .await
        .unwrap();
    let (child, _) = db::create_child(&pool, id, root, "Allowed", None, 20, 100)
        .await
        .unwrap();
    let (sibling, _) = db::create_child(&pool, id, root, "Secret", None, 20, 100)
        .await
        .unwrap();
    let turn = crate::test_support::create_turn(&pool, id, sibling.id, "Private", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, turn, "Secret answer")
        .await
        .unwrap();
    db::create_share(
        &pool,
        id,
        &token_hash("owner"),
        Some(child.id),
        &token_hash("share"),
    )
    .await
    .unwrap();
    let service = app(AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost".into(), "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    for suffix in [
        format!("nodes/{}/turns", sibling.id),
        format!("nodes/{}/history", sibling.id),
        format!("nodes/{}/turns/{turn}", sibling.id),
    ] {
        let response = service
            .clone()
            .oneshot(
                Request::get(format!("/api/explorations/{id}/{suffix}"))
                    .header("x-share-token", "share")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    let metadata = db::hydrate(&pool, id, true, None, true).await.unwrap();
    assert!(
        metadata
            .nodes
            .iter()
            .all(|node| node.turns.is_empty() && !node.turns_loaded)
    );
    assert_eq!(
        metadata
            .nodes
            .iter()
            .find(|node| node.node.id == sibling.id)
            .unwrap()
            .turn_count,
        1
    );
    let new_token = new_token();
    let response = service
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/owner-token"))
                .header("x-share-token", "share")
                .header("content-type", "application/json")
                .body(Body::from(format!(r#"{{"new_token":"{new_token}"}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    db::rotate_token(&pool, id, &token_hash("owner"), &token_hash(&new_token))
        .await
        .unwrap();
    assert!(
        !db::can_write(&pool, id, &token_hash("owner"))
            .await
            .unwrap()
    );
    assert!(
        db::can_write(&pool, id, &token_hash(&new_token))
            .await
            .unwrap()
    );
    assert!(
        db::share_grant(&pool, id, &token_hash("share"))
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn limits_and_opt_in_retention_are_persistent() {
    let Some(pool) = database().await else { return };
    assert!(db::consume_rate(&pool, "test", 1).await.unwrap());
    assert!(!db::consume_rate(&pool, "test", 1).await.unwrap());
    let (id, _) = crate::test_support::create_exploration(&pool, "Old", &token_hash("owner"))
        .await
        .unwrap();
    sqlx::query("UPDATE explorations SET last_activity_at=now()-interval '10 days' WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    db::maintenance(&pool, 0).await.unwrap();
    assert!(
        db::can_write(&pool, id, &token_hash("owner"))
            .await
            .unwrap()
    );
    db::maintenance(&pool, 5).await.unwrap();
    assert!(
        !db::can_write(&pool, id, &token_hash("owner"))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn replay_keys_are_not_cross_exploration_read_capabilities() {
    let Some(pool) = database().await else { return };
    let (owned, _) = crate::test_support::create_exploration(&pool, "Owned", &token_hash("owner"))
        .await
        .unwrap();
    let (private, private_root) =
        crate::test_support::create_exploration(&pool, "Private", &token_hash("other-owner"))
            .await
            .unwrap();
    let key = Uuid::new_v4();
    let turn = crate::test_support::begin_turn(
        &pool,
        begin(private, private_root, "Private prompt", key, None),
    )
    .await
    .unwrap()
    .0;
    db::complete_turn(&pool, turn, "Private response")
        .await
        .unwrap();
    let service = app(AppState::new(
        pool,
        LlmClient::new(
            Some("test".into()),
            "http://localhost".into(),
            "test".into(),
        ),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    // Even knowing the action key and prompt must not authorize a foreign panel's snapshot.
    let response = service
        .oneshot(
            Request::post(format!(
                "/api/explorations/{owned}/nodes/{private_root}/turns"
            ))
            .header("authorization", "Bearer owner")
            .header("idempotency-key", key.to_string())
            .header("content-type", "application/json")
            .body(Body::from(r#"{"prompt":"Private prompt"}"#))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(!body.contains("Private response"));
}

#[tokio::test]
async fn deletion_waits_for_the_live_generation() {
    let Some(pool) = database().await else { return };
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Live answer", &token_hash("owner"))
            .await
            .unwrap();
    let turn = crate::test_support::begin_turn(
        &pool,
        begin(id, root, "Running attempt", Uuid::new_v4(), None),
    )
    .await
    .unwrap()
    .0;
    assert!(matches!(
        db::delete_exploration(&pool, id, &token_hash("owner")).await,
        Err(DbError::ActiveGeneration)
    ));
    db::complete_turn(&pool, turn, "Finished").await.unwrap();
    db::delete_exploration(&pool, id, &token_hash("owner"))
        .await
        .unwrap();
}

#[tokio::test]
async fn concurrent_branch_creation_and_generation_share_a_consistent_lock_order() {
    let Some(pool) = database().await else { return };
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Lock ordering", &token_hash("owner"))
            .await
            .unwrap();
    for index in 0..8 {
        let label = format!("Branch {index}");
        let (generation, branch) = tokio::join!(
            crate::test_support::create_turn(&pool, id, root, "Follow up", 30),
            db::create_child(&pool, id, root, &label, None, 20, 100)
        );
        db::complete_turn(&pool, generation.unwrap(), "Answer")
            .await
            .unwrap();
        assert!(branch.unwrap().1);
    }
}

#[tokio::test]
async fn prepared_admission_rejects_changed_history_without_spending_or_superseding() {
    let Some(pool) = database().await else { return };
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Fresh context", &token_hash("owner"))
            .await
            .unwrap();
    let first = crate::test_support::create_turn(&pool, id, root, "First", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, first, "Old answer").await.unwrap();
    let second = crate::test_support::create_turn(&pool, id, root, "Second", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, second, "Dependent answer")
        .await
        .unwrap();
    // Request A prepares a revision of the second turn while tab B revises the first.
    let stale = db::generation_context(&pool, id, root, HISTORY_TURNS, Some(second))
        .await
        .unwrap();
    let replacement = crate::test_support::revise_turn(&pool, id, root, first, "First revised")
        .await
        .unwrap();
    db::complete_turn(&pool, replacement, "New answer")
        .await
        .unwrap();
    let usage_before: i64 = sqlx::query_scalar("SELECT count(*) FROM turns")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(matches!(
        db::begin_prepared_turn(
            &pool,
            &begin(id, root, "Second revised", Uuid::new_v4(), Some(second)),
            &stale,
        )
        .await,
        Err(DbError::ContextChanged)
    ));
    assert_eq!(db::node_turns(&pool, root).await.unwrap().len(), 2);
    assert_eq!(db::history(&pool, root).await.unwrap().len(), 1);
    let usage_after: i64 = sqlx::query_scalar("SELECT count(*) FROM turns")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(usage_before, usage_after);
    let fresh = db::generation_context(&pool, id, root, HISTORY_TURNS, Some(second))
        .await
        .unwrap();
    assert_eq!(fresh.turns[0].response, "New answer");
    let key = Uuid::new_v4();
    let (attempt, created) = db::begin_prepared_turn(
        &pool,
        &begin(id, root, "Second revised", key, Some(second)),
        &fresh,
    )
    .await
    .unwrap();
    assert!(created);
    db::complete_turn(&pool, attempt, "Fresh result")
        .await
        .unwrap();
    // Replay attaches to the saved action even with obsolete preparation.
    assert_eq!(
        db::begin_prepared_turn(
            &pool,
            &begin(id, root, "Second revised", key, Some(second)),
            &stale,
        )
        .await
        .unwrap(),
        (attempt, false)
    );
}

#[tokio::test]
async fn preflight_rejects_capacity_before_retrieval() {
    let Some(pool) = database().await else { return };
    let (id, root) = crate::test_support::create_exploration_with_knowledge(
        &pool,
        "HN preflight",
        &token_hash("owner"),
        tumble_knowledge::KnowledgeBase::HackerNews,
    )
    .await
    .unwrap();
    let (other, other_root) =
        crate::test_support::create_exploration(&pool, "Busy", &token_hash("owner"))
            .await
            .unwrap();
    let busy = crate::test_support::begin_turn(
        &pool,
        begin(other, other_root, "Busy", Uuid::new_v4(), None),
    )
    .await
    .unwrap()
    .0;
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(
            Some("test".into()),
            "http://127.0.0.1:1".into(),
            "test".into(),
        ),
        Limits {
            max_generations: 1,
            ..Limits::default()
        },
        crate::test_support::display_catalog(),
    );
    let service = app(state);
    let response = service
        .oneshot(
            Request::post(format!("/api/explorations/{id}/nodes/{root}/turns"))
                .header("authorization", "Bearer owner")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"prompt":"Question"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    db::complete_turn(&pool, busy, "Done").await.unwrap();
    assert!(db::node_turns(&pool, root).await.unwrap().is_empty());
}

#[tokio::test]
async fn retention_is_batched_and_respects_admission_lock() {
    let Some(pool) = database().await else { return };
    // Build 101 old explorations; the first pass must leave one for the next pass.
    for _ in 0..101 {
        crate::test_support::create_exploration(&pool, "Old", &token_hash("owner"))
            .await
            .unwrap();
    }
    sqlx::query("UPDATE explorations SET last_activity_at=now()-interval '10 days'")
        .execute(&pool)
        .await
        .unwrap();
    db::maintenance(&pool, 1).await.unwrap();
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM explorations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining, 1);
    let (id, root): (Uuid, Uuid) = sqlx::query_as("SELECT id,root_node_id FROM explorations")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut lock = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(db::GENERATION_COORDINATION_LOCK_ID)
        .execute(&mut *lock)
        .await
        .unwrap();
    let maintenance_pool = pool.clone();
    let maintenance = tokio::spawn(async move { db::maintenance(&maintenance_pool, 1).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !maintenance.is_finished(),
        "retention must wait for the admission lock"
    );
    // Simulate admission while holding its lock; deliberately keep activity old to
    // verify that the running-attempt predicate itself prevents deletion.
    sqlx::query("INSERT INTO turns(id,node_id,prompt,status) VALUES($1,$2,'Busy','running')")
        .bind(Uuid::new_v4())
        .bind(root)
        .execute(&mut *lock)
        .await
        .unwrap();
    lock.commit().await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), maintenance)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(db::hydrate(&pool, id, true, None, false).await.is_ok());
}

#[tokio::test]
async fn shutdown_cancels_provider_startup_and_preserves_saved_partial() {
    let Some(pool) = database().await else { return };
    let provider = Router::new().route(
        "/chat/completions",
        post(|| async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            StatusCode::OK
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(Some("test".into()), format!("http://{addr}"), "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let service = app(state.clone());
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Shutdown", &token_hash("owner"))
            .await
            .unwrap();
    let response = service
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/nodes/{root}/turns"))
                .header("authorization", "Bearer owner")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"prompt":"Question"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let turn = db::node_turns(&pool, root).await.unwrap().remove(0);
    db::save_partial_turn(&pool, turn.id, "Already saved partial")
        .await
        .unwrap();
    state.begin_shutdown();
    let body = tokio::time::timeout(Duration::from_secs(3), response.into_body().collect())
        .await
        .unwrap()
        .unwrap()
        .to_bytes();
    assert!(String::from_utf8_lossy(&body).contains("API shutdown interrupted generation"));
    let saved = db::turn(&pool, root, turn.id).await.unwrap();
    assert_eq!(saved.status, "failed");
    assert_eq!(saved.response, "Already saved partial");
    assert_eq!(
        service
            .clone()
            .oneshot(Request::get("/api/ready").body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        service
            .oneshot(
                Request::post(format!("/api/explorations/{id}/nodes/{root}/turns"))
                    .header("authorization", "Bearer owner")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"prompt":"Another"}"#))
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    server.abort();
}

#[tokio::test]
async fn knowledge_settings_are_panel_scoped_and_global_choices_reset_overrides() {
    let Some(pool) = database().await else { return };
    let hash = token_hash("kb-owner");
    let (id, root) = crate::test_support::create_exploration(&pool, "Policy", &hash)
        .await
        .unwrap();
    let (a, _) = db::create_child(&pool, id, root, "Branch A", None, 20, 100)
        .await
        .unwrap();
    let (b, _) = db::create_child(&pool, id, root, "Branch B", None, 20, 100)
        .await
        .unwrap();
    let (existing, _) = db::create_child(&pool, id, a.id, "Existing child", None, 20, 100)
        .await
        .unwrap();
    let old = crate::test_support::create_turn(&pool, id, a.id, "Old question", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, old, "Original general answer")
        .await
        .unwrap();
    let settings = db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::HackerNews,
        Some(a.id),
    )
    .await
    .unwrap();
    assert_eq!(
        settings.knowledge_base,
        tumble_knowledge::KnowledgeBase::General
    );
    assert_eq!(
        db::generation_context(&pool, id, a.id, HISTORY_TURNS, None)
            .await
            .unwrap()
            .knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
    for node in [root, b.id, existing.id] {
        assert_eq!(
            db::generation_context(&pool, id, node, HISTORY_TURNS, None)
                .await
                .unwrap()
                .knowledge_base,
            tumble_knowledge::KnowledgeBase::General
        );
    }
    let (new_child, _) = db::create_child(&pool, id, a.id, "New child", None, 20, 100)
        .await
        .unwrap();
    assert_eq!(
        new_child.knowledge_base,
        Some(tumble_knowledge::KnowledgeBase::HackerNews)
    );
    let (reused, created) = db::create_child(&pool, id, a.id, "Existing child", None, 20, 100)
        .await
        .unwrap();
    assert!(!created);
    assert_eq!(reused.id, existing.id);
    assert!(reused.knowledge_base.is_none());
    let running = crate::test_support::create_turn(&pool, id, a.id, "HN question", 30)
        .await
        .unwrap();
    db::save_retrieval(
        &pool,
        running,
        "matched",
        &[tumble_knowledge::Source {
            number: 1,
            provider: "hacker_news".into(),
            metadata: tumble_knowledge::Source::hacker_news_metadata(42),
            title: "Saved article".into(),
            article_url: "https://example.org/article".into(),
            excerpt: "Saved evidence".into(),
            score: 0.8,
        }],
    )
    .await
    .unwrap();
    // Settings changes are allowed during admitted work and cannot change its snapshot.
    db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::General,
        None,
    )
    .await
    .unwrap();
    let saved = db::turn(&pool, a.id, running).await.unwrap();
    assert_eq!(
        saved.knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
    assert_eq!(saved.sources[0].excerpt, "Saved evidence");
    db::complete_turn(&pool, running, "Original HN answer")
        .await
        .unwrap();
    let old = db::turn(&pool, a.id, old).await.unwrap();
    assert_eq!(old.response, "Original general answer");
    assert_eq!(old.knowledge_base, tumble_knowledge::KnowledgeBase::General);
    assert!(!old.context_stale);
    db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::HackerNews,
        None,
    )
    .await
    .unwrap();
    db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::General,
        Some(a.id),
    )
    .await
    .unwrap();
    let reset = db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::HackerNews,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        reset.knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
    assert!(reset.nodes.iter().all(|node| node.knowledge_base.is_none()));
    let hydrated = db::hydrate(&pool, id, true, None, false).await.unwrap();
    assert_eq!(
        hydrated.exploration.knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
    assert!(
        hydrated
            .nodes
            .iter()
            .all(|node| node.node.knowledge_base.is_none())
    );
    let unchanged = db::turn(&pool, a.id, running).await.unwrap();
    assert_eq!(unchanged.response, "Original HN answer");
    assert_eq!(unchanged.sources[0].excerpt, "Saved evidence");
}

#[tokio::test]
async fn combined_knowledge_settings_persist_scope_inheritance_and_immutable_snapshots() {
    let Some(pool) = database().await else { return };
    let hash = token_hash("kb-owner");
    let (id, root) = crate::test_support::create_exploration(&pool, "Policy", &hash)
        .await
        .unwrap();
    let (a, _) = db::create_child(&pool, id, root, "Branch A", None, 20, 100)
        .await
        .unwrap();
    let (b, _) = db::create_child(&pool, id, root, "Branch B", None, 20, 100)
        .await
        .unwrap();
    let (existing, _) = db::create_child(&pool, id, a.id, "Existing child", None, 20, 100)
        .await
        .unwrap();
    let old = crate::test_support::create_turn(&pool, id, a.id, "Old question", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, old, "Original general answer")
        .await
        .unwrap();
    let settings = db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::HackerNews,
        Some(a.id),
    )
    .await
    .unwrap();
    assert_eq!(
        settings.knowledge_base,
        tumble_knowledge::KnowledgeBase::General
    );
    assert_eq!(
        db::generation_context(&pool, id, a.id, HISTORY_TURNS, None)
            .await
            .unwrap()
            .knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
    for node in [root, b.id, existing.id] {
        assert_eq!(
            db::generation_context(&pool, id, node, HISTORY_TURNS, None)
                .await
                .unwrap()
                .knowledge_base,
            tumble_knowledge::KnowledgeBase::General
        );
    }
    let (new_child, _) = db::create_child(&pool, id, a.id, "New child", None, 20, 100)
        .await
        .unwrap();
    assert_eq!(
        new_child.knowledge_base,
        Some(tumble_knowledge::KnowledgeBase::HackerNews)
    );
    let (reused, created) = db::create_child(&pool, id, a.id, "Existing child", None, 20, 100)
        .await
        .unwrap();
    assert!(!created);
    assert_eq!(reused.id, existing.id);
    assert!(reused.knowledge_base.is_none());
    let running = crate::test_support::create_turn(&pool, id, a.id, "HN question", 30)
        .await
        .unwrap();
    db::save_retrieval(
        &pool,
        running,
        "matched",
        &[tumble_knowledge::Source {
            number: 1,
            provider: "hacker_news".into(),
            metadata: tumble_knowledge::Source::hacker_news_metadata(42),
            title: "Saved article".into(),
            article_url: "https://example.org/article".into(),
            excerpt: "Saved evidence".into(),
            score: 0.8,
        }],
    )
    .await
    .unwrap();
    // Settings changes are allowed during admitted work and cannot change its snapshot.
    db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::General,
        None,
    )
    .await
    .unwrap();
    let saved = db::turn(&pool, a.id, running).await.unwrap();
    assert_eq!(
        saved.knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
    assert_eq!(saved.sources[0].excerpt, "Saved evidence");
    db::complete_turn(&pool, running, "Original HN answer")
        .await
        .unwrap();
    let old = db::turn(&pool, a.id, old).await.unwrap();
    assert_eq!(old.response, "Original general answer");
    assert_eq!(old.knowledge_base, tumble_knowledge::KnowledgeBase::General);
    assert!(!old.context_stale);
    db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::HackerNews,
        None,
    )
    .await
    .unwrap();
    db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::General,
        Some(a.id),
    )
    .await
    .unwrap();
    let reset = db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::HackerNews,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        reset.knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
    assert!(reset.nodes.iter().all(|node| node.knowledge_base.is_none()));
    let hydrated = db::hydrate(&pool, id, true, None, false).await.unwrap();
    assert_eq!(
        hydrated.exploration.knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
    assert!(
        hydrated
            .nodes
            .iter()
            .all(|node| node.node.knowledge_base.is_none())
    );
    let unchanged = db::turn(&pool, a.id, running).await.unwrap();
    assert_eq!(unchanged.response, "Original HN answer");
    assert_eq!(unchanged.sources[0].excerpt, "Saved evidence");
}

#[tokio::test]
async fn knowledge_changes_fence_preparation_but_not_saved_replay_or_historical_sources() {
    let Some(pool) = database().await else { return };
    let hash = token_hash("kb-owner");
    let (id, root) = crate::test_support::create_exploration(&pool, "Policy freshness", &hash)
        .await
        .unwrap();
    let prior = crate::test_support::create_turn(&pool, id, root, "First", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, prior, "Saved answer")
        .await
        .unwrap();
    let stale = db::generation_context(&pool, id, root, HISTORY_TURNS, Some(prior))
        .await
        .unwrap();
    db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::HackerNews,
        Some(root),
    )
    .await
    .unwrap();
    let usage: i64 = sqlx::query_scalar("SELECT count(*) FROM turns")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(matches!(
        db::begin_prepared_turn(
            &pool,
            &begin(id, root, "Revised", Uuid::new_v4(), Some(prior)),
            &stale,
        )
        .await,
        Err(DbError::ContextChanged)
    ));
    assert_eq!(db::node_turns(&pool, root).await.unwrap()[0].id, prior);
    assert!(db::history(&pool, root).await.unwrap().is_empty());
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM turns")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(usage, after);
    let fresh = db::generation_context(&pool, id, root, HISTORY_TURNS, Some(prior))
        .await
        .unwrap();
    let key = Uuid::new_v4();
    let (attempt, created) =
        db::begin_prepared_turn(&pool, &begin(id, root, "Revised", key, Some(prior)), &fresh)
            .await
            .unwrap();
    assert!(created);
    assert_eq!(
        db::turn(&pool, root, attempt).await.unwrap().knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
    db::update_knowledge_base(
        &pool,
        id,
        &hash,
        tumble_knowledge::KnowledgeBase::General,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        db::begin_prepared_turn(&pool, &begin(id, root, "Revised", key, Some(prior)), &fresh,)
            .await
            .unwrap(),
        (attempt, false)
    );
    db::complete_turn(&pool, attempt, "HN answer")
        .await
        .unwrap();
    let replacement = crate::test_support::revise_turn(&pool, id, root, attempt, "Revised again")
        .await
        .unwrap();
    assert_eq!(
        db::turn(&pool, root, replacement)
            .await
            .unwrap()
            .knowledge_base,
        tumble_knowledge::KnowledgeBase::General
    );
    assert_eq!(
        db::turn(&pool, root, attempt).await.unwrap().knowledge_base,
        tumble_knowledge::KnowledgeBase::HackerNews
    );
}

#[tokio::test]
async fn knowledge_api_validates_scope_availability_and_owner_capabilities() {
    let Some(pool) = database().await else { return };
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Knowledge", &token_hash("owner"))
            .await
            .unwrap();
    let (_, foreign) =
        crate::test_support::create_exploration(&pool, "Other", &token_hash("other"))
            .await
            .unwrap();
    let mut state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://127.0.0.1:1".into(), "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    state.knowledge = crate::test_support::knowledge_fixture(|| Ok(vec![]));
    let service = app(state.clone());
    let request = |token: Option<&str>, body: serde_json::Value| {
        let mut builder = Request::patch(format!("/api/explorations/{id}/knowledge-base"))
            .header("content-type", "application/json");
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        builder.body(Body::from(body.to_string())).unwrap()
    };
    let branch =
        serde_json::json!({"scope":"branch","node_id":root,"knowledge_base":"hacker_news"});
    for (token, status) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("wrong"), StatusCode::NOT_FOUND),
    ] {
        assert_eq!(
            service
                .clone()
                .oneshot(request(token, branch.clone()))
                .await
                .unwrap()
                .status(),
            status
        );
    }
    db::create_share(&pool, id, &token_hash("owner"), None, &token_hash("reader"))
        .await
        .unwrap();
    let mut share_request = request(None, branch.clone());
    share_request
        .headers_mut()
        .insert("x-share-token", HeaderValue::from_static("reader"));
    assert_eq!(
        service
            .clone()
            .oneshot(share_request)
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    for invalid in [
        serde_json::json!({"scope":"branch","knowledge_base":"general"}),
        serde_json::json!({"scope":"conversation","knowledge_base":"unknown"}),
        serde_json::json!({"scope":"conversation","knowledge_base":["github_trending"]}),
        serde_json::json!({"scope":"conversation","knowledge_base":"general","node_id":root}),
    ] {
        assert_eq!(
            service
                .clone()
                .oneshot(request(Some("owner"), invalid))
                .await
                .unwrap()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        service
            .clone()
            .oneshot(request(
                Some("owner"),
                serde_json::json!({"scope":"branch","node_id":foreign,"knowledge_base":"general"})
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert!(matches!(
        db::update_knowledge_base(
            &pool,
            id,
            &token_hash("wrong"),
            tumble_knowledge::KnowledgeBase::General,
            None
        )
        .await,
        Err(DbError::NotFound)
    ));
    let response = service
        .clone()
        .oneshot(request(Some("owner"), branch))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["knowledge_base"], "general");
    assert_eq!(body["nodes"][0]["knowledge_base"], "hacker_news");
    let catalog = service
        .oneshot(
            Request::get("/api/knowledge-bases")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let catalog: serde_json::Value =
        serde_json::from_slice(&catalog.into_body().collect().await.unwrap().to_bytes()).unwrap();
    // The API lists every catalog source, including those not enabled in this fixture.
    // Only HN was configured above; catalog membership does not grant availability.
    let expected: Vec<_> = crate::test_support::display_catalog().definitions()
        .iter()
        .map(|definition| {
            let available = definition.id == "hacker_news";
            serde_json::json!({
                "id": definition.id,
                "name": definition.name,
                "description": definition.description,
                "available": available,
                "unavailable_reason": if available { None } else { Some("Not enabled on this server.") },
            })
        })
        .collect();
    assert_eq!(catalog, serde_json::json!(expected));
    state.knowledge = tumble_knowledge::KnowledgeClient::disabled();
    let disabled = app(state);
    assert_eq!(
        disabled
            .clone()
            .oneshot(request(
                Some("owner"),
                serde_json::json!({"scope":"conversation","knowledge_base":"hacker_news"})
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        disabled
            .oneshot(request(
                Some("owner"),
                serde_json::json!({"scope":"conversation","knowledge_base":"general"})
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn map_origin_metadata_preserves_old_question_and_stays_within_authorized_lineage() {
    let Some(pool) = database().await else { return };
    let (id, root) = crate::test_support::create_exploration(&pool, "Root", &token_hash("owner"))
        .await
        .unwrap();
    let first = crate::test_support::create_turn(&pool, id, root, "First question", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, first, "First answer")
        .await
        .unwrap();
    let question = "猫".repeat(220);
    let second = crate::test_support::create_turn(&pool, id, root, &question, 30)
        .await
        .unwrap();
    db::complete_turn(&pool, second, "Original answer body must stay unloaded")
        .await
        .unwrap();
    let (branch, _) = db::create_child(&pool, id, root, "Allowed branch", Some(second), 20, 100)
        .await
        .unwrap();
    let replacement =
        crate::test_support::revise_turn(&pool, id, root, second, "Changed replacement question")
            .await
            .unwrap();
    db::complete_turn(&pool, replacement, "Replacement answer")
        .await
        .unwrap();
    let (hidden, _) = db::create_child(&pool, id, root, "Hidden sibling", Some(first), 20, 100)
        .await
        .unwrap();
    let metadata = db::hydrate(&pool, id, false, Some(branch.id), true)
        .await
        .unwrap();
    assert_eq!(metadata.nodes.len(), 2);
    assert!(
        metadata
            .nodes
            .iter()
            .all(|node| node.turns.is_empty() && !node.turns_loaded)
    );
    let view = metadata
        .nodes
        .iter()
        .find(|node| node.node.id == branch.id)
        .unwrap();
    assert_eq!(
        view.origin_prompt.as_deref(),
        Some("猫".repeat(180).as_str())
    );
    assert_eq!(view.origin_turn_number, Some(2));
    assert!(metadata.nodes.iter().all(|node| node.node.id != hidden.id));
    assert_eq!(
        db::turn(&pool, root, second).await.unwrap().response,
        "Original answer body must stay unloaded"
    );
}

#[tokio::test]
async fn answer_deadlines_and_empty_streams_share_two_attempts_and_keep_partials() {
    use futures_util::StreamExt;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let Some(pool) = database().await else { return };
    for mode in [
        "headers",
        "first",
        "empty",
        "idle",
        "total",
        "http_then_empty",
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_calls = calls.clone();
        let provider = Router::new().route("/chat/completions", post(move || {
            let calls = handler_calls.clone();
            async move {
                let attempt = calls.fetch_add(1, Ordering::SeqCst);
                if mode == "http_then_empty" && attempt == 0 {
                    return Response::builder().status(StatusCode::SERVICE_UNAVAILABLE).body(Body::empty()).unwrap();
                }
                if mode == "headers" { tokio::time::sleep(Duration::from_secs(5)).await; }
                let body = match mode {
                    "first" => Body::from_stream(futures_util::stream::unfold((), |_| async {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        Some((Ok::<_, Infallible>(": keepalive\n\n"), ()))
                    })),
                    "idle" => Body::from_stream(futures_util::stream::once(async {
                        Ok::<_, Infallible>("data: {\"choices\":[{\"delta\":{\"content\":\"Saved partial answer\"},\"finish_reason\":null}]}\n\n")
                    }).chain(futures_util::stream::pending())),
                    "total" => Body::from_stream(futures_util::stream::unfold((), |_| async {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        Some((Ok::<_, Infallible>("data: {\"choices\":[{\"delta\":{\"content\":\"More text \"},\"finish_reason\":null}]}\n\n"), ()))
                    })),
                    _ => Body::empty(),
                };
                Response::builder().header("content-type", "text/event-stream").body(body).unwrap()
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
        let mut llm = LlmClient::new(Some("test".into()), format!("http://{addr}"), "test".into());
        llm.answer_limits = tumble_provider::AnswerLimits {
            headers: Duration::from_millis(40),
            first_content: Duration::from_millis(40),
            idle: Duration::from_millis(40),
            total: if mode == "total" {
                Duration::from_millis(100)
            } else {
                Duration::from_secs(2)
            },
        };
        let state = AppState::new(
            pool.clone(),
            llm,
            Limits::default(),
            crate::test_support::display_catalog(),
        );
        let service = app(state.clone());
        let (id, root) = crate::test_support::create_exploration(
            &pool,
            "Deadline fixture",
            &token_hash("owner"),
        )
        .await
        .unwrap();
        let response = service
            .oneshot(
                Request::post(format!("/api/explorations/{id}/nodes/{root}/turns"))
                    .header("authorization", "Bearer owner")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"prompt":"Synthetic deadline check"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = tokio::time::timeout(Duration::from_secs(3), response.into_body().collect())
            .await
            .unwrap()
            .unwrap()
            .to_bytes();
        assert!(
            String::from_utf8_lossy(&body).contains("event: error"),
            "{mode}"
        );
        let turn = db::node_turns(&pool, root).await.unwrap().remove(0);
        assert_eq!(turn.status, "failed", "{mode}");
        if matches!(mode, "idle" | "total") {
            assert!(
                !turn.response.is_empty(),
                "{mode} must keep durable partials"
            );
            assert_eq!(
                calls.load(Ordering::SeqCst),
                1,
                "never restart after content"
            );
        } else {
            assert_eq!(
                calls.load(Ordering::SeqCst),
                2,
                "startup/empty stream share two requests"
            );
        }
        server.abort();
    }
}

#[tokio::test]
async fn creation_bootstrap_is_authoritative_empty_and_contains_no_capability_hash() {
    let Some(pool) = database().await else { return };
    let mut state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost".into(), "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    state.knowledge = crate::test_support::knowledge_fixture(|| Ok(vec![]));
    let service = app(state);
    let response = service
        .oneshot(
            Request::post("/api/explorations")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"topic":"Bootstrap fixture","knowledge_base":"hacker_news"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let created: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let hydration = &created["bootstrap"];
    assert_eq!(hydration["exploration"]["id"], created["exploration_id"]);
    assert_eq!(hydration["exploration"]["knowledge_base"], "hacker_news");
    assert_eq!(hydration["nodes"][0]["id"], created["root_node_id"]);
    assert_eq!(hydration["nodes"][0]["turns"], serde_json::json!([]));
    assert_eq!(hydration["nodes"][0]["turns_loaded"], true);
    assert_eq!(hydration["can_write"], true);
    let encoded = hydration.to_string();
    assert!(!encoded.contains("write_token"));
    assert!(!encoded.contains(created["write_token"].as_str().unwrap()));
}

#[tokio::test]
async fn multiple_knowledge_bases_persist_inherit_and_freeze_on_saved_turns() {
    let Some(pool) = database().await else { return };
    let selection: KnowledgeBase =
        serde_json::from_value(serde_json::json!(["archive", "hacker_news"])).unwrap();
    let owner = token_hash("multi-source-owner");
    let (id, root) = test_support::create_exploration_with_knowledge(
        &pool,
        "World news",
        &owner,
        selection.clone(),
    )
    .await
    .unwrap();
    let turn = test_support::create_turn(&pool, id, root, "Explain the context", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, turn, "Saved answer")
        .await
        .unwrap();
    assert_eq!(
        db::turn(&pool, root, turn).await.unwrap().knowledge_base,
        selection
    );
    let archive: KnowledgeBase = serde_json::from_value(serde_json::json!(["archive"])).unwrap();
    db::update_knowledge_base(&pool, id, &owner, archive.clone(), Some(root))
        .await
        .unwrap();
    let (child, _) = db::create_child(&pool, id, root, "Trade", Some(turn), 20, 100)
        .await
        .unwrap();
    assert_eq!(child.knowledge_base, Some(archive));
    assert_eq!(
        db::turn(&pool, root, turn).await.unwrap().knowledge_base,
        selection
    );
    db::update_knowledge_base(&pool, id, &owner, KnowledgeBase::General, None)
        .await
        .unwrap();
    let hydrated = db::hydrate(&pool, id, true, None, false).await.unwrap();
    assert_eq!(hydrated.exploration.knowledge_base, KnowledgeBase::General);
    assert!(
        hydrated
            .nodes
            .iter()
            .all(|node| node.node.knowledge_base.is_none())
    );
    assert_eq!(
        db::turn(&pool, root, turn).await.unwrap().knowledge_base,
        selection
    );
}

#[tokio::test]
async fn share_mutations_recheck_credentials_after_owner_rotation() {
    let Some(pool) = database().await else { return };
    let old_hash = token_hash("owner");
    let new_hash = token_hash("replacement-owner");
    let existing_share = token_hash("existing-share");
    let attempted_share = token_hash("attempted-share");
    let (id, _) = test_support::create_exploration(&pool, "Sharing", &old_hash)
        .await
        .unwrap();
    db::create_share(&pool, id, &old_hash, None, &existing_share)
        .await
        .unwrap();
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", HeaderValue::from_static("Bearer owner"));
    let authorized = crate::access::authorize_write(&state, id, &headers)
        .await
        .ok()
        .expect("current owner must be authorized");
    assert_eq!(authorized.exploration_id(), id);
    assert_eq!(authorized.token_hash(), &old_hash);

    // An earlier successful request check must not permit a later write with revoked credentials.
    db::rotate_token(&pool, id, &old_hash, &new_hash)
        .await
        .unwrap();
    assert!(matches!(
        db::create_share(
            &pool,
            authorized.exploration_id(),
            authorized.token_hash(),
            None,
            &attempted_share
        )
        .await,
        Err(DbError::NotFound)
    ));
    assert!(matches!(
        db::revoke_share(
            &pool,
            authorized.exploration_id(),
            authorized.token_hash(),
            &existing_share
        )
        .await,
        Err(DbError::NotFound)
    ));
    assert_eq!(
        db::share_grant(&pool, id, &attempted_share).await.unwrap(),
        None
    );
    assert_eq!(
        db::share_grant(&pool, id, &existing_share).await.unwrap(),
        Some(db::ShareGrant::All)
    );

    headers.insert(
        "authorization",
        HeaderValue::from_static("Bearer replacement-owner"),
    );
    let current = crate::access::authorize_write(&state, id, &headers)
        .await
        .ok()
        .expect("current owner must be authorized");
    db::create_share(
        &pool,
        current.exploration_id(),
        current.token_hash(),
        None,
        &attempted_share,
    )
    .await
    .unwrap();
    db::revoke_share(
        &pool,
        current.exploration_id(),
        current.token_hash(),
        &existing_share,
    )
    .await
    .unwrap();
    assert_eq!(
        db::share_grant(&pool, id, &existing_share).await.unwrap(),
        None
    );
    assert_eq!(
        db::share_grant(&pool, id, &attempted_share).await.unwrap(),
        Some(db::ShareGrant::All)
    );
    db::delete_exploration(&pool, id, &new_hash).await.unwrap();
}
