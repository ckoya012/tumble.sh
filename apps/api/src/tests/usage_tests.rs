//! Checks how provider calls, reported tokens and costs are recorded.
//! Local fake providers simulate success, retries, interruptions and missing usage reports.
//! An unknown token count must stay unknown rather than becoming an invented estimate.

use super::*;
use crate::access::token_hash;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::{convert::Infallible, time::Duration};
use tower::ServiceExt;
use tumble_provider::usage;
use uuid::Uuid;

async fn database() -> Option<PgPool> {
    Some(test_support::pool(&test_support::database_url()?).await)
}
async fn settled(pool: &PgPool, calls: i64) -> usage::Report {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let report = usage::report(pool, None, None, chrono::DateTime::UNIX_EPOCH)
                .await
                .unwrap();
            if report.totals.calls == calls && report.totals.pending_calls == 0 {
                return report;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}
fn turn_request(id: Uuid, root: Uuid, key: Uuid) -> Request<Body> {
    Request::post(format!("/api/explorations/{id}/nodes/{root}/turns"))
        .header("authorization", "Bearer owner")
        .header("idempotency-key", key.to_string())
        .header("content-type", "application/json")
        .body(Body::from(r#"{"prompt":"SENSITIVE_USER_SENTINEL"}"#))
        .unwrap()
}

#[tokio::test]
async fn full_accounting_covers_rewrite_answer_concepts_replay_auth_and_deletion() {
    let Some(pool) = database().await else { return };
    let provider=Router::new().route("/chat/completions",post(|Json(body):Json<Value>|async move {
        if body["stream"]==false {
            let rewrite=body["messages"][0]["content"].as_str().unwrap().contains("Rewrite");
            return Json(json!({"model":"accounting-test","usage":{"prompt_tokens":10,"completion_tokens":2,"total_tokens":12},"choices":[{"finish_reason":"stop","message":{"content":if rewrite{"Standalone question"}else{"[\"write amplification\"]"}}}]})).into_response();
        }
        assert_eq!(body["stream_options"]["include_usage"],true);
        let content="Compaction creates write amplification while merging sorted runs. ".repeat(6);
        let delta=json!({"model":"accounting-test","choices":[{"delta":{"content":content},"finish_reason":"stop"}]}).to_string();
        let usage=json!({"model":"accounting-test","choices":[],"usage":{"prompt_tokens":100,"completion_tokens":20,"total_tokens":120,"prompt_tokens_details":{"cached_tokens":40},"completion_tokens_details":{"reasoning_tokens":5}}}).to_string();
        Response::builder().header("content-type","text/event-stream")
            .body(Body::from(format!("data: {delta}\n\ndata: {usage}\n\ndata: [DONE]\n\n"))).unwrap()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
    let mut llm = LlmClient::new(
        Some("local-only-key".into()),
        origin.clone(),
        "accounting-test".into(),
    );
    llm.pricing=usage::Pricing::parse(&json!([{"provider":origin,"model":"accounting-test","input_microusd_per_million":1000000,"output_microusd_per_million":2000000,"cached_input_microusd_per_million":500000}]).to_string()).unwrap();
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Usage fixture", &token_hash("owner"))
            .await
            .unwrap();
    let unadmitted = llm.tracked(pool.clone(), id, root);
    assert_eq!(
        unadmitted
            .prepare("Rewrite", "SENSITIVE_USER_SENTINEL")
            .await
            .as_deref(),
        Some("Standalone question")
    );
    let state = AppState::new(
        pool.clone(),
        llm,
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let service = app(state.clone());
    let key = Uuid::new_v4();
    let response = service
        .clone()
        .oneshot(turn_request(id, root, key))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&body).contains("event: done"));
    let report = settled(&pool, 3).await;
    assert_eq!(report.totals.known_input_tokens, 120);
    assert_eq!(report.totals.known_output_tokens, 24);
    assert_eq!(report.totals.known_cached_input_tokens, 40);
    assert_eq!(report.totals.known_reasoning_tokens, 5);
    assert_eq!(report.totals.known_estimated_cost_microusd, 148);
    assert!(!report.accounting_incomplete && !report.costs_incomplete);
    let turn = db::node_turns(&pool, root).await.unwrap().remove(0);
    let scoped = usage::report(&pool, Some(id), Some(turn.id), chrono::DateTime::UNIX_EPOCH)
        .await
        .unwrap();
    assert_eq!(scoped.totals.calls, 2);
    assert_eq!(scoped.totals.known_input_tokens, 110);
    assert_eq!(
        report
            .by_stage_model
            .iter()
            .map(|r| r.stage.as_str())
            .collect::<Vec<_>>(),
        ["answer", "concepts", "rewrite"]
    );
    let persisted: Vec<String> = sqlx::query_scalar("SELECT to_jsonb(m)::text FROM model_usage m")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(
        persisted
            .iter()
            .all(|s| !s.contains("SENSITIVE_USER_SENTINEL")
                && !s.contains("local-only-key")
                && !s.contains("Compaction creates"))
    );
    // Persisted replay attaches to the saved action, no new provider attempt.
    let replay = service
        .clone()
        .oneshot(turn_request(id, root, key))
        .await
        .unwrap();
    assert!(
        String::from_utf8_lossy(&replay.into_body().collect().await.unwrap().to_bytes())
            .contains("event: snapshot")
    );
    assert_eq!(settled(&pool, 3).await.totals.calls, 3);
    db::create_share(
        &pool,
        id,
        &token_hash("owner"),
        None,
        &token_hash("read-only"),
    )
    .await
    .unwrap();
    for (header, value, status) in [
        ("authorization", "Bearer owner", StatusCode::OK),
        ("authorization", "Bearer other-owner", StatusCode::NOT_FOUND),
        ("authorization", "Bearer read-only", StatusCode::NOT_FOUND),
        ("x-share-token", "read-only", StatusCode::UNAUTHORIZED),
    ] {
        let response = service
            .clone()
            .oneshot(
                Request::get(format!("/api/explorations/{id}/usage"))
                    .header(header, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    let revised = service
        .clone()
        .oneshot(
            Request::post(format!(
                "/api/explorations/{id}/nodes/{root}/turns/{}/revise",
                turn.id
            ))
            .header("authorization", "Bearer owner")
            .header("idempotency-key", Uuid::new_v4().to_string())
            .header("content-type", "application/json")
            .body(Body::from(r#"{"prompt":"SENSITIVE_USER_SENTINEL"}"#))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        String::from_utf8_lossy(&revised.into_body().collect().await.unwrap().to_bytes())
            .contains("event: done")
    );
    assert_eq!(
        settled(&pool, 5).await.totals.known_estimated_cost_microusd,
        282
    );
    assert_eq!(
        usage::report(&pool, Some(id), Some(turn.id), chrono::DateTime::UNIX_EPOCH)
            .await
            .unwrap()
            .totals
            .calls,
        2
    );
    assert_eq!(
        db::turn(&pool, root, turn.id).await.unwrap().response,
        turn.response
    );
    db::delete_exploration(&pool, id, &token_hash("owner"))
        .await
        .unwrap();
    let global = settled(&pool, 5).await;
    assert_eq!(global.totals.known_estimated_cost_microusd, 282);
    let linked:i64=sqlx::query_scalar("SELECT count(*) FROM model_usage WHERE exploration_id IS NOT NULL OR node_id IS NOT NULL OR turn_id IS NOT NULL").fetch_one(&pool).await.unwrap();
    assert_eq!(linked, 0);
    assert_eq!(
        usage::report(&pool, Some(id), None, chrono::DateTime::UNIX_EPOCH)
            .await
            .unwrap()
            .totals
            .calls,
        0
    );
    server.abort();
}

#[tokio::test]
async fn retries_missing_invalid_and_truncated_usage_are_honest_and_separate() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let Some(pool) = database().await else { return };
    for mode in ["retry", "missing", "invalid", "truncated", "zero"] {
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let provider = Router::new().route(
            "/chat/completions",
            post(move || {
                let calls = calls.clone();
                async move {
                    let n = calls.fetch_add(1, Ordering::SeqCst);
                    if mode == "retry" && n == 0 {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    let reason = if mode == "truncated" {
                        "length"
                    } else {
                        "stop"
                    };
                    let content = if mode == "zero" { "" } else { "Small answer" };
                    let delta =
                        json!({"choices":[{"delta":{"content":content},"finish_reason":reason}]})
                            .to_string();
                    let usage = match mode {
                        "invalid" => json!({"prompt_tokens":-1,"completion_tokens":2}),
                        "zero" => json!({"prompt_tokens":0,"completion_tokens":0}),
                        _ => json!({"prompt_tokens":50,"completion_tokens":20}),
                    };
                    let tail = if mode == "missing" {
                        String::new()
                    } else {
                        format!("data: {}\n\n", json!({"choices":[],"usage":usage}))
                    };
                    Response::builder()
                        .header("content-type", "text/event-stream")
                        .body(Body::from(format!(
                            "data: {delta}\n\n{tail}data: [DONE]\n\n"
                        )))
                        .unwrap()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
        let state = AppState::new(
            pool.clone(),
            LlmClient::new(Some("test".into()), origin, "test".into()),
            Limits::default(),
            crate::test_support::display_catalog(),
        );
        let (id, root) =
            crate::test_support::create_exploration(&pool, "Usage cases", &token_hash("owner"))
                .await
                .unwrap();
        let response = app(state.clone())
            .oneshot(turn_request(id, root, Uuid::new_v4()))
            .await
            .unwrap();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert!(
            String::from_utf8_lossy(&bytes).contains(if mode == "truncated" {
                "event: error"
            } else {
                "event: done"
            })
        );
        let expected = if mode == "retry" { 2 } else { 1 };
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let report = usage::report(&pool, Some(id), None, chrono::DateTime::UNIX_EPOCH)
                    .await
                    .unwrap();
                if report.totals.calls == expected && report.totals.pending_calls == 0 {
                    assert!(report.costs_incomplete, "no configured prices");
                    match mode {
                        "retry" => {
                            assert_eq!(report.totals.failed_calls, 1);
                            assert_eq!(report.totals.missing_usage_calls, 1);
                            assert_eq!(report.totals.known_input_tokens, 50);
                        }
                        "missing" => {
                            assert_eq!(report.totals.missing_usage_calls, 1);
                            assert!(report.accounting_incomplete);
                        }
                        "invalid" => assert_eq!(report.totals.invalid_usage_calls, 1),
                        "truncated" => {
                            assert_eq!(report.totals.failed_calls, 1);
                            assert_eq!(report.totals.known_input_tokens, 50);
                        }
                        "zero" => {
                            assert_eq!(report.totals.reported_usage_calls, 1);
                            assert_eq!(report.totals.known_input_tokens, 0);
                            assert!(!report.accounting_incomplete);
                        }
                        _ => unreachable!(),
                    }
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(count.load(Ordering::SeqCst) as i64, expected);
        server.abort();
    }
}

#[tokio::test]
async fn interrupted_and_crashed_calls_remain_incomplete_and_stale_recovery_is_fenced() {
    let Some(pool) = database().await else { return };
    let (id, node) =
        crate::test_support::create_exploration(&pool, "Interruption", &token_hash("owner"))
            .await
            .unwrap();
    let context = usage::Context::new(pool.clone(), id, node, usage::Pricing::default());
    let call = context
        .begin("answer", "https://example.org", "test")
        .await
        .unwrap();
    drop(call);
    let report = settled(&pool, 1).await;
    assert_eq!(report.totals.interrupted_calls, 1);
    assert!(report.accounting_incomplete);
    let late = context
        .begin("rewrite", "https://example.org", "test")
        .await
        .unwrap();
    sqlx::query(
        "UPDATE model_usage SET expires_at=now()-interval '1 second' WHERE status='pending'",
    )
    .execute(&pool)
    .await
    .unwrap();
    db::maintenance(&pool, 0).await.unwrap();
    late.finish(true).await;
    let report = settled(&pool, 2).await;
    assert_eq!(report.totals.unknown_outcome_calls, 1);
    assert_eq!(report.totals.reported_usage_calls, 0);
    assert!(report.accounting_incomplete && report.costs_incomplete);
}

#[tokio::test]
async fn bounded_usage_tail_does_not_wait_for_a_provider_that_never_closes() {
    use futures_util::StreamExt;
    let Some(pool) = database().await else { return };
    let provider=Router::new().route("/chat/completions",post(||async {
        let start=futures_util::stream::once(async {Ok::<_,Infallible>("data: {\"choices\":[{\"delta\":{\"content\":\"Small answer\"},\"finish_reason\":\"stop\"}]}\n\n")});
        let tail=futures_util::stream::unfold((),|_|async {tokio::time::sleep(Duration::from_millis(2)).await;Some((Ok::<_,Infallible>(": keepalive\n\n"),()))});
        Response::builder().header("content-type","text/event-stream").body(Body::from_stream(start.chain(tail))).unwrap()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(Some("test".into()), origin, "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let (id, root) = crate::test_support::create_exploration(&pool, "Tail", &token_hash("owner"))
        .await
        .unwrap();
    let response = app(state.clone())
        .oneshot(turn_request(id, root, Uuid::new_v4()))
        .await
        .unwrap();
    let bytes = tokio::time::timeout(Duration::from_secs(2), response.into_body().collect())
        .await
        .unwrap()
        .unwrap()
        .to_bytes();
    assert!(String::from_utf8_lossy(&bytes).contains("event: done"));
    assert_eq!(settled(&pool, 1).await.totals.missing_usage_calls, 1);
    server.abort();
}

#[tokio::test]
async fn shutdown_cancels_the_actual_scoped_stream_without_inventing_tokens() {
    use futures_util::StreamExt;
    let Some(pool) = database().await else { return };
    let provider=Router::new().route("/chat/completions",post(||async {
        let head=futures_util::stream::once(async {Ok::<_,Infallible>("data: {\"choices\":[{\"delta\":{\"content\":\"Partial [[write amplification]]\"},\"finish_reason\":null}]}\n\n")});
        Response::builder().header("content-type","text/event-stream").body(Body::from_stream(head.chain(futures_util::stream::pending()))).unwrap()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(Some("test".into()), origin, "test".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Interrupted stream", &token_hash("owner"))
            .await
            .unwrap();
    let response = app(state.clone())
        .oneshot(turn_request(id, root, Uuid::new_v4()))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if db::node_turns(&pool, root).await.unwrap()[0]
                .response
                .contains("Partial")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    state.begin_shutdown();
    let _ = response.into_body().collect().await.unwrap();
    let report = settled(&pool, 1).await;
    assert_eq!(report.totals.interrupted_calls, 1);
    assert_eq!(report.totals.missing_usage_calls, 1);
    assert!(report.accounting_incomplete);
    assert!(
        db::node_turns(&pool, root).await.unwrap()[0]
            .response
            .contains("Partial")
    );
    server.abort();
}

#[tokio::test]
async fn invalid_nonstream_outputs_still_record_billed_tokens_and_registration_failure_blocks_calls()
 {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let Some(pool) = database().await else { return };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let provider=Router::new().route("/chat/completions",post(move ||{let count=count.clone();async move {
        count.fetch_add(1,Ordering::SeqCst);
        Json(json!({"usage":{"prompt_tokens":7,"completion_tokens":3},"choices":[{"finish_reason":"stop","message":{"content":"not a JSON concept array"}}]}))
    }}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
    let (id, node) =
        crate::test_support::create_exploration(&pool, "Bad output", &token_hash("owner"))
            .await
            .unwrap();
    let llm =
        LlmClient::new(Some("test".into()), origin, "test".into()).tracked(pool.clone(), id, node);
    assert!(
        llm.concept_terms("Long answer", "Question", &[], 15, &[])
            .await
            .is_none()
    );
    let report = settled(&pool, 1).await;
    assert_eq!(report.totals.failed_calls, 1);
    assert_eq!(report.totals.known_input_tokens, 7);
    assert_eq!(report.totals.known_output_tokens, 3);
    pool.close().await;
    assert!(llm.prepare("Rewrite", "Question").await.is_none());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "no provider call if ledger registration fails"
    );
    server.abort();
}
