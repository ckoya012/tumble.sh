use super::*;
use axum::{body::Body, response::Response};

#[tokio::test]
async fn quiz_stream_exposes_prefix_before_completion_and_never_retries_truncation() {
    use axum::{Json, Router, routing::post};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let provider = Router::new().route("/chat/completions", post(move |Json(body): Json<serde_json::Value>| {
            let count = count.clone();
            async move {
                assert_eq!(body["stream"], true);
                let attempt = count.fetch_add(1, Ordering::SeqCst);
                let reason = if attempt == 0 { "stop" } else { "length" };
                let prefix = serde_json::json!({"choices":[{"delta":{"content":"questions\n"},"finish_reason":null}]}).to_string();
                let ending = serde_json::json!({"choices":[{"delta":{"content":"explanations"},"finish_reason":reason}]}).to_string();
                let frames = futures_util::stream::iter(vec![
                    Ok::<_, std::io::Error>(format!("data: {prefix}\n\n")),
                    Ok(format!("data: {ending}\n\ndata: [DONE]\n\n")),
                ]);
                Response::builder().header("content-type", "text/event-stream").body(Body::from_stream(frames)).unwrap()
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, provider).await.unwrap();
    });
    let client = LlmClient::new(
        Some("test".into()),
        format!("http://{address}"),
        "quiz".into(),
    );
    let mut prefixes = Vec::new();
    assert_eq!(
        client
            .quiz_completion("instructions", "input", |text| prefixes
                .push(text.to_owned()))
            .await
            .as_deref(),
        Some("questions\nexplanations")
    );
    assert_eq!(prefixes.first().map(String::as_str), Some("questions\n"));
    assert!(
        client
            .quiz_completion("instructions", "input", |_| {})
            .await
            .is_none()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    server.abort();
}

#[tokio::test]
async fn provider_header_wait_body_wait_and_json_parse_are_separate() {
    use axum::{Json, Router, routing::post};
    let provider=Router::new().route("/chat/completions",post(|Json(_):Json<serde_json::Value>|async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            let body=futures_util::stream::once(async {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                Ok::<_,std::io::Error>(serde_json::json!({"choices":[{"message":{"content":"private generated output"},"finish_reason":"stop"}]}).to_string())
            });
            Response::builder().header("content-type","application/json").body(Body::from_stream(body)).unwrap()
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, provider).await.unwrap();
    });
    let client = LlmClient::new(
        Some("test".into()),
        format!("http://{address}"),
        "unused".into(),
    );
    let response = tumble_telemetry::trace_quiz(async {
        tumble_telemetry::quiz_authorized();
        let text = client
            .learning_completion("quiz", "instructions", "private input", 3000)
            .await;
        assert_eq!(text.as_deref(), Some("private generated output"));
        Response::new(Body::empty())
    })
    .await;
    let timing = response.headers()["server-timing"].to_str().unwrap();
    for span in [
        "quiz_provider_headers",
        "quiz_provider_body",
        "quiz_provider_json",
    ] {
        assert!(timing.contains(&format!("{span};dur=")), "{span} missing");
    }
    assert!(!timing.contains("private"));
    server.abort();
}
