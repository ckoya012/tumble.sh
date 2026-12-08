//! Real HTTP contracts for the remote index owner; no model services or live credentials.
use super::*;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use std::sync::atomic::{AtomicUsize, Ordering};

fn source(id: &str) -> PlatformKnowledgeBase {
    let platform = tumble_catalog::KnowledgePlatformConfig::parse_config(include_bytes!(
        "../../../../config/knowledge-platform.example.json"
    ))
    .unwrap();
    let mut source = platform.knowledge_bases[0].clone();
    source.id = id.into();
    source.namespace = "fixture".into();
    source.embedding.dimensions = 2;
    source
}
fn metadata(normalized: bool) -> Value {
    let mut schema = serde_json::Map::new();
    schema.insert(
        "vector".into(),
        json!({"type":"[2]f32","ann":{"distance_metric":"cosine_distance"}}),
    );
    let fields = if normalized {
        vec![
            "source_id",
            "document_key",
            "revision",
            "metadata_json",
            "text",
        ]
    } else {
        vec![
            "schema_version",
            "thread_id",
            "kind",
            "embedding_model",
            "embedding_provider",
            "provider_precision",
            "text",
        ]
    };
    for field in fields {
        schema.insert(field.into(), json!({"type":"string"}));
    }
    json!({"schema":schema})
}
fn article(id: &str, distance: f64) -> Value {
    json!({"id":id,"$dist":distance,"text":"A real article passage","kind":"article","schema_version":"hn_threads_v1","embedding_model":"text-embedding-3-small","embedding_provider":"openai","provider_precision":"fp32","thread_id":42,"title":"Fixture article","url":"https://example.org/article","article_status":"fetched"})
}
async fn server(routes: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    (origin, task)
}
fn client(origin: String, source: PlatformKnowledgeBase) -> TurbopufferSearchClient {
    let mut client =
        TurbopufferSearchClient::for_source(&source, "gcp-us-central1", "fixture-read-key")
            .unwrap();
    // The owner-boundary fixture changes only the private transport origin; production has no URL override.
    client.origin = origin;
    client
}
#[tokio::test]
async fn hn_query_is_read_only_scoped_and_reuses_checked_metadata_across_clones() {
    let metadata_calls = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let routes=Router::new().route("/v1/namespaces/fixture/metadata",get({let count=metadata_calls.clone();move |headers:HeaderMap| {let count=count.clone();async move {
        assert_eq!(headers["authorization"],"Bearer fixture-read-key");count.fetch_add(1,Ordering::SeqCst);Json(metadata(false))
    }}})).route("/v2/namespaces/fixture/query",post({let bodies=bodies.clone();move |headers:HeaderMap,Json(body):Json<Value>| {let bodies=bodies.clone();async move {
        assert_eq!(headers["authorization"],"Bearer fixture-read-key");bodies.lock().await.push(body);
        let mut wrong=article("wrong-model",0.1);wrong["embedding_model"]=json!("another-model");
        Json(json!({"rows":[{"id":"pipeline-config","$dist":0.0},wrong,article("first",0.2),article("neighbor",0.25)]}))
    }}}));
    let (origin, task) = server(routes).await;
    let client = client(origin, source("custom_hn"));
    client.status().await.unwrap();
    for client in [client.clone(), client] {
        let points = client
            .search_vector(
                &[1.0, 0.5],
                Options {
                    limit: 1,
                    ..Options::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0]["payload"]["source"], "custom_hn");
        assert_eq!(points[0]["payload"]["hn_id"], 42);
        assert_eq!(points[0]["score"], 0.8);
    }
    assert_eq!(metadata_calls.load(Ordering::SeqCst), 1);
    let bodies = bodies.lock().await;
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0]["rank_by"], json!(["vector", "ANN", [1.0, 0.5]]));
    assert_eq!(bodies[0]["exclude_attributes"], json!(["vector"]));
    assert_eq!(bodies[0]["consistency"], json!({"level":"strong"}));
    assert_eq!(
        bodies[0]["filters"],
        json!([
            "And",
            [
                ["schema_version", "Eq", "hn_threads_v1"],
                ["embedding_model", "Eq", "text-embedding-3-small"],
                ["embedding_provider", "Eq", "openai"],
                ["provider_precision", "Eq", "fp32"],
                ["kind", "In", ["article", "submission", "comment"]]
            ]
        ])
    );
    task.abort();
}
#[tokio::test]
async fn normalized_query_uses_configured_source_and_preserves_readme_citation_dates() {
    let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let routes=Router::new().route("/v1/namespaces/fixture/metadata",get(||async {Json(metadata(true))}))
        .route("/v2/namespaces/fixture/query",post({let bodies=bodies.clone();move |Json(body):Json<Value>|{let bodies=bodies.clone();async move {
            bodies.lock().await.push(body);
            let row=json!({"id":"chunk","$dist":0.1,"source_id":"custom_archive","document_key":"owner/repo","revision":"r1","text":"README passage","metadata_json":json!({"source":"custom_archive","title":"Owner/Repo","url":"https://github.com/owner/repo","collected_at":"2026-01-01T00:00:00Z","source_metadata":{"repository":"owner/repo"}}).to_string()});
            let mut foreign=row.clone();foreign["id"]=json!("foreign");foreign["source_id"]=json!("another_archive");
            Json(json!({"rows":[foreign,row]}))
        }}}));
    let (origin, task) = server(routes).await;
    let points = client(origin, source("custom_archive"))
        .search_vector(&[1.0, 0.5], Options::default())
        .await
        .unwrap();
    assert_eq!(points.len(), 1);
    assert_eq!(
        points[0]["payload"]["source_metadata"]["repository"],
        "owner/repo"
    );
    assert_eq!(
        points[0]["payload"]["source_created_at_unix"],
        1767225600i64
    );
    assert!(points[0]["payload"]["article_published_at"].is_null());
    assert_eq!(
        bodies.lock().await[0]["filters"],
        json!(["source_id", "Eq", "custom_archive"])
    );
    task.abort();
}
#[tokio::test]
async fn wrong_geometry_and_invalid_input_never_send_a_vector_query() {
    let calls = Arc::new(AtomicUsize::new(0));
    let routes = Router::new()
        .route(
            "/v1/namespaces/fixture/metadata",
            get(|| async {
                let mut m = metadata(false);
                m["schema"]["vector"]["type"] = json!("[3]f32");
                Json(m)
            }),
        )
        .route(
            "/v2/namespaces/fixture/query",
            post({
                let calls = calls.clone();
                move || {
                    let calls = calls.clone();
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Json(json!({"rows":[]}))
                    }
                }
            }),
        );
    let (origin, task) = server(routes).await;
    let client = client(origin, source("custom_hn"));
    assert!(
        client
            .search_vector(&[1.0, 0.5], Options::default())
            .await
            .unwrap_err()
            .contains("geometry")
    );
    assert!(
        client
            .search_vector(&[f32::NAN, 0.5], Options::default())
            .await
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    task.abort();
}
#[tokio::test]
async fn malformed_search_responses_cannot_become_evidence() {
    let response = Arc::new(Mutex::new(json!({})));
    let routes = Router::new()
        .route(
            "/v1/namespaces/fixture/metadata",
            get(|| async { Json(metadata(false)) }),
        )
        .route(
            "/v2/namespaces/fixture/query",
            post({
                let response = response.clone();
                move || {
                    let response = response.clone();
                    async move { Json(response.lock().await.clone()) }
                }
            }),
        );
    let (origin, task) = server(routes).await;
    let client = client(origin, source("custom_hn"));
    for body in [
        json!({}),
        json!({"rows":[article("same",0.1),article("same",0.2)]}),
        json!({"rows":[article("invalid-distance",3.0)]}),
        json!({"rows":[{"id":"missing-distance"}]}),
    ] {
        *response.lock().await = body;
        assert!(
            client
                .search_vector(&[1.0, 0.5], Options::default())
                .await
                .is_err()
        );
    }
    *response.lock().await = json!({"rows":[],"untrusted":"x".repeat(MAX_RESPONSE_BYTES)});
    let error = client
        .search_vector(&[1.0, 0.5], Options::default())
        .await
        .unwrap_err();
    assert!(error.contains("too large"));
    task.abort();
}
#[tokio::test]
async fn redirects_and_authentication_failures_do_not_leak_credentials_or_response_bodies() {
    let leaked = Arc::new(AtomicUsize::new(0));
    let (other, other_task) = server(Router::new().fallback({
        let leaked = leaked.clone();
        move || {
            let leaked = leaked.clone();
            async move {
                leaked.fetch_add(1, Ordering::SeqCst);
                StatusCode::OK
            }
        }
    }))
    .await;
    let location = other.clone();
    let routes = Router::new().route(
        "/v1/namespaces/fixture/metadata",
        get(move || {
            let location = location.clone();
            async move {
                (
                    StatusCode::TEMPORARY_REDIRECT,
                    [("location", location)],
                    "private-provider-body",
                )
            }
        }),
    );
    let (origin, task) = server(routes).await;
    let error = client(origin, source("custom_hn"))
        .status()
        .await
        .unwrap_err();
    assert!(error.contains("307"));
    assert!(!error.contains("fixture-read-key"));
    assert!(!error.contains("private-provider-body"));
    assert_eq!(leaked.load(Ordering::SeqCst), 0);
    task.abort();
    other_task.abort();
    let (origin, task) = server(Router::new().route(
        "/v1/namespaces/fixture/metadata",
        get(|| async { (StatusCode::UNAUTHORIZED, "private-provider-body") }),
    ))
    .await;
    let error = client(origin, source("custom_hn"))
        .status()
        .await
        .unwrap_err();
    assert_eq!(error, "Turbopuffer search HTTP 401");
    task.abort();
}
