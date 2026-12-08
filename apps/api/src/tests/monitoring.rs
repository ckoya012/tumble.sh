//! Checks monitoring against local fake dependency endpoints.
//! Probes must stay bounded, avoid paid AI work and keep credentials and response bodies private.

use super::*;
use axum::{
    Json, Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use http_body_util::BodyExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

#[tokio::test]
async fn probes_are_passive_bounded_cached_and_keep_credentials_separate() {
    let Some(database) = crate::test_support::database_url() else {
        return;
    };
    let pool = crate::test_support::pool(&database).await;
    let requests = Arc::new(AtomicUsize::new(0));
    let unexpected = Arc::new(AtomicUsize::new(0));
    let routes=Router::new()
            .route("/models",get({let requests=requests.clone();move |headers:HeaderMap|{let requests=requests.clone();async move {
                assert_eq!(headers["authorization"],"Bearer answer-key");assert!(!headers.contains_key("api-key"));requests.fetch_add(1,Ordering::SeqCst);
                Json(json!({"data":[{"id":"test-model"}],"ignored":"DO_NOT_EXPOSE_SENTINEL"}))
            }}}))
            .route("/chat/completions",post({let unexpected=unexpected.clone();move ||{let unexpected=unexpected.clone();async move {unexpected.fetch_add(1,Ordering::SeqCst);StatusCode::INTERNAL_SERVER_ERROR}}}))
            .route("/embeddings",post({let unexpected=unexpected.clone();move ||{let unexpected=unexpected.clone();async move {unexpected.fetch_add(1,Ordering::SeqCst);StatusCode::INTERNAL_SERVER_ERROR}}}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let llm = tumble_provider::LlmClient::new(Some("answer-key".into()), base, "test-model".into());
    let mut monitor = Monitor::new(&llm, &tumble_knowledge::KnowledgeClient::disabled());
    monitor.token = Some(blake3::hash(b"operator-key-that-is-not-an-owner-token"));
    let report = monitor.report(&pool).await;
    for name in ["database", "answer_provider"] {
        assert_eq!(report["dependencies"][name]["state"], "ok");
    }
    assert_eq!(
        report["dependencies"]["knowledge_search"]["state"],
        "disabled"
    );
    assert_eq!(
        report["dependencies"]["knowledge_search"]["code"],
        "knowledge_search_unconfigured"
    );
    let encoded = report.to_string();
    for secret in [
        "answer-key",
        "DO_NOT_EXPOSE_SENTINEL",
        "operator-key-that-is-not-an-owner-token",
    ] {
        assert!(!encoded.contains(secret));
    }
    monitor.report(&pool).await;
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "dependency refresh must be cached"
    );
    assert_eq!(
        unexpected.load(Ordering::SeqCst),
        0,
        "monitoring never invokes generation or embeddings"
    );
    let state = crate::AppState::new(
        pool.clone(),
        llm,
        crate::Limits::default(),
        crate::test_support::display_catalog(),
    );
    let mut protected = state.clone();
    protected.monitoring = monitor;
    let service = crate::app(protected.clone());
    for (header, value) in [
        ("authorization", "Bearer owner"),
        ("x-share-token", "share-token"),
    ] {
        assert_eq!(
            service
                .clone()
                .oneshot(
                    Request::get("/api/monitoring")
                        .header(header, value)
                        .body(Body::empty())
                        .unwrap()
                )
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let accepted = service
        .oneshot(
            Request::get("/api/monitoring")
                .header(
                    "authorization",
                    "Bearer operator-key-that-is-not-an-owner-token",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        accepted.status(),
        StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE
    ));
    assert!(
        !String::from_utf8_lossy(&accepted.into_body().collect().await.unwrap().to_bytes())
            .contains("answer-key")
    );
    protected.monitoring.token = None;
    assert_eq!(
        crate::app(protected)
            .oneshot(Request::get("/api/monitoring").body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    server.abort();
}

#[tokio::test]
async fn metadata_failures_do_not_echo_bodies_follow_redirects_or_claim_generation_failure() {
    let mode = Arc::new(AtomicUsize::new(0));
    let redirected = Arc::new(AtomicUsize::new(0));
    let routes = Router::new()
        .route(
            "/models",
            get({
                let mode = mode.clone();
                move || {
                    let mode = mode.clone();
                    async move {
                        match mode.load(Ordering::SeqCst) {
                            0 => (StatusCode::NOT_FOUND, "sensitive provider body").into_response(),
                            1 => (StatusCode::UNAUTHORIZED, "sensitive provider body")
                                .into_response(),
                            2 => (StatusCode::TOO_MANY_REQUESTS, "sensitive provider body")
                                .into_response(),
                            3 => (StatusCode::FOUND, [("location", "/redirect")]).into_response(),
                            4 => Response::new(Body::from("x".repeat(1_048_577))),
                            _ => Response::new(Body::from_stream(futures_util::stream::pending::<
                                Result<&'static str, std::convert::Infallible>,
                            >())),
                        }
                    }
                }
            }),
        )
        .route(
            "/redirect",
            get({
                let count = redirected.clone();
                move || {
                    let count = count.clone();
                    async move {
                        count.fetch_add(1, Ordering::SeqCst);
                        "not reached"
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let llm = tumble_provider::LlmClient::new(Some("answer-key".into()), base, "test".into());
    let monitor = Monitor::new(&llm, &tumble_knowledge::KnowledgeClient::disabled());
    for (number, state, code) in [
        (0, "unknown", "metadata_endpoint_unsupported"),
        (1, "error", "authentication_rejected"),
        (2, "warning", "rate_limited"),
        (3, "warning", "redirect_refused"),
        (4, "unknown", "metadata_too_large"),
        (5, "error", "unreachable_or_timeout"),
    ] {
        mode.store(number, Ordering::SeqCst);
        let probe = tokio::time::timeout(Duration::from_secs(4), monitor.probe_answer())
            .await
            .unwrap();
        assert_eq!(probe.state, state);
        assert_eq!(probe.code, code);
        assert!(!serde_json::to_string(&probe).unwrap().contains("sensitive"));
    }
    assert_eq!(redirected.load(Ordering::SeqCst), 0);
    server.abort();
}
