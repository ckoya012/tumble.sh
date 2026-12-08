use super::*;
#[test]
fn free_vision_payload_is_explicit_image_input_with_zero_price_and_no_fallback() {
    let client = LlmClient::new(
        Some("test".into()),
        "https://openrouter.ai/api/v1".into(),
        "google/gemma-4-26b-a4b-it:free".into(),
    );
    let body = client.sketch_request_body("Never grade handwriting", "data:image/png;base64,AAAA");
    assert_eq!(body["provider"]["max_price"]["prompt"], 0);
    assert_eq!(body["provider"]["max_price"]["completion"], 0);
    assert_eq!(body["provider"]["allow_fallbacks"], false);
    assert_eq!(
        body["messages"][1]["content"][1]["image_url"]["url"],
        "data:image/png;base64,AAAA"
    );
    assert_eq!(body["max_tokens"], 1800);
    assert_eq!(body["stream"], false);
    let unsafe_client = LlmClient::new(
        Some("test".into()),
        "http://example.org/v1".into(),
        "vision".into(),
    );
    assert!(!unsafe_client.is_configured());
}
#[tokio::test]
async fn vision_rejects_truncated_provider_output_without_retrying() {
    use axum::{Json, Router, routing::post};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let server=Router::new().route("/chat/completions",post(move || { let observed=observed.clone(); async move {
            observed.fetch_add(1,Ordering::SeqCst);
            Json(serde_json::json!({"choices":[{"message":{"content":"partial"},"finish_reason":"length"}]}))
        }}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, server).await.unwrap();
    });
    let client = LlmClient::new(
        Some("test".into()),
        format!("http://{address}"),
        "vision".into(),
    );
    assert!(
        client
            .recognize_sketch("Interpret, do not grade", "data:image/png;base64,AAAA")
            .await
            .is_none()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    handle.abort();
}
