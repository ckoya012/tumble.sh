#[test]
fn concept_prompts_cover_important_named_and_unfamiliar_topics_without_a_quota() {
    for instructions in [INSTRUCTIONS, CONCEPT_INSTRUCTIONS] {
        assert!(instructions.contains("potentially unfamiliar"));
        assert!(instructions.contains("architecture choices"));
        assert!(instructions.contains("caveats and recommendations"));
        assert!(instructions.contains("pod CIDR"));
        assert!(instructions.contains("private endpoints"));
        assert!(instructions.contains("15"));
    }
    assert!(INSTRUCTIONS.contains("Do not stop after two or three"));
    assert!(INSTRUCTIONS.contains("first eligible prose occurrence"));
    assert!(INSTRUCTIONS.contains("Bold emphasis is not a substitute"));
    // General answers have no knowledge-base rules, so the base prompt keeps this one.
    assert!(INSTRUCTIONS.contains("do not assert unsupported current facts"));
    assert!(CONCEPT_INSTRUCTIONS.contains("need not be fully explained"));
    assert!(CONCEPT_INSTRUCTIONS.contains("not answer length or remaining capacity"));
    assert!(CONCEPT_INSTRUCTIONS.contains("exact, case-sensitive"));
}

#[test]
fn concept_excerpts_include_start_middle_and_end_with_bounded_unicode_input() {
    assert_eq!(
        concept_answer_sections("Short answer"),
        vec!["Short answer"]
    );
    let answer = format!(
        "Start {} Middle {} End",
        "猫".repeat(6000),
        "犬".repeat(6000)
    );
    let sections = concept_answer_sections(&answer);
    assert_eq!(sections.len(), 3);
    assert!(sections[0].starts_with("Start"));
    assert!(sections[1].contains("Middle"));
    assert!(sections[2].ends_with("End"));
    assert!(sections.iter().map(|s| s.chars().count()).sum::<usize>() <= 8000);
}

#[test]
fn hacker_news_supplements_general_knowledge_without_invented_citations() {
    assert!(super::KNOWLEDGE_INSTRUCTIONS.contains("still give a useful general-knowledge answer"));
    assert!(super::KNOWLEDGE_INSTRUCTIONS.contains("never invent citations"));
    assert!(
        super::KNOWLEDGE_INSTRUCTIONS.contains("Clearly distinguish article-supported findings")
    );
    assert!(super::KNOWLEDGE_INSTRUCTIONS.contains("Never call a citation independently verified"));
    assert!(!super::KNOWLEDGE_INSTRUCTIONS.contains("use only claims supported"));
    assert!(super::KNOWLEDGE_INSTRUCTIONS.contains("do not repeat generic retrieval-status"));
    assert!(super::KNOWLEDGE_INSTRUCTIONS.contains("Preserve specific factual uncertainty"));
    assert!(super::KNOWLEDGE_INSTRUCTIONS.contains("Attribute them to commenters"));
    assert!(
        !super::KNOWLEDGE_INSTRUCTIONS
            .contains("explicitly state that no useful Hacker News evidence was retrieved")
    );
}

use super::*;

fn decode_event(event_name: &str, data: &str) -> Result<ProviderEvent, LlmError> {
    decode_frame(event_name, data).map(|frame| frame.event)
}

#[test]
fn decodes_chat_completions_stream_events() {
    assert_eq!(
        decode_event(
            "message",
            r#"{"type":"response.output_text.delta","delta":"hello"}"#
        )
        .unwrap(),
        ProviderEvent::Delta("hello".into())
    );
    assert_eq!(
        decode_event(
            "message",
            r#"{"choices":[{"delta":{"content":" world"},"finish_reason":null}]}"#,
        )
        .unwrap(),
        ProviderEvent::Delta(" world".into())
    );
    assert_eq!(
        decode_event(
            "message",
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        )
        .unwrap(),
        ProviderEvent::Completed
    );
    assert_eq!(
        decode_event("response.completed", r#"{"type":"response.completed"}"#).unwrap(),
        ProviderEvent::Completed
    );
    assert_eq!(
        decode_event("error", r#"{"type":"error","message":"secret"}"#).unwrap(),
        ProviderEvent::Failed
    );
}

#[test]
fn truncation_is_not_success() {
    assert_eq!(
        decode_event(
            "message",
            r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#
        )
        .unwrap(),
        ProviderEvent::Truncated
    );
    assert_eq!(
        decode_event(
            "message",
            r#"{"choices":[{"delta":{},"finish_reason":"content_filter"}]}"#
        )
        .unwrap(),
        ProviderEvent::Failed
    );
}

#[test]
fn roadmap_system_context_is_request_local_and_preserved_by_cloning() {
    let normal = LlmClient::new(None, "https://example.com/v1".into(), "test".into());
    // Citation rules are sent only when a knowledge base is selected.
    assert_eq!(normal.answer_instructions(), INSTRUCTIONS);
    let normal = normal.with_knowledge_search(true);
    let base = format!("{INSTRUCTIONS}\n{KNOWLEDGE_INSTRUCTIONS}");
    assert_eq!(normal.answer_instructions(), base);
    let roadmap = normal
        .clone()
        .with_roadmap_context(Some("Pinned teaching goal".into()));
    assert_eq!(
        roadmap.answer_instructions(),
        format!("{base}\n\nPinned teaching goal")
    );
    assert_eq!(
        roadmap.clone().answer_instructions(),
        roadmap.answer_instructions()
    );
    assert_eq!(normal.answer_instructions(), base);
}

#[tokio::test]
async fn roadmap_context_stays_in_system_role_across_provider_retries() {
    use axum::{Json, Router, routing::post};
    use std::sync::{Arc, Mutex};
    let bodies = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let saved = bodies.clone();
    let router = Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<serde_json::Value>| {
            let saved = saved.clone();
            async move {
                let mut requests = saved.lock().unwrap();
                requests.push(body);
                if requests.len() == 1 {
                    axum::http::StatusCode::SERVICE_UNAVAILABLE
                } else {
                    axum::http::StatusCode::OK
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = LlmClient::new(Some("test".into()), origin, "test".into())
        .with_roadmap_context(Some("Pinned DNS goal".into()));
    assert!(
        client
            .clone()
            .start("Explain DNS. Edited learner question.")
            .await
            .is_ok()
    );
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2);
    for body in bodies.iter() {
        assert_eq!(body["messages"][0]["role"], "system");
        assert!(
            body["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("Pinned DNS goal")
        );
        assert!(
            !body["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("Edited learner question")
        );
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(
            body["messages"][1]["content"],
            "Explain DNS. Edited learner question."
        );
    }
    server.abort();
}

#[test]
fn missing_key_is_allowed_at_startup() {
    let client = LlmClient::new(None, "https://example.com/v1".into(), "model".into());
    assert!(!client.is_configured());
}

#[test]
fn requests_pin_the_configured_provider_and_omit_routing_when_unset() {
    let mut client = LlmClient::new(None, "https://example.com/v1".into(), "model".into());
    let body = serde_json::to_value(client.chat_body("model", "system", "user", 512)).unwrap();
    assert!(body.get("provider").is_none());
    assert_eq!(
        body["reasoning"],
        serde_json::json!({"enabled":true,"effort":"low"})
    );
    client.provider = Some("cerebras/fp16".into());
    let body = serde_json::to_value(client.chat_body("model", "system", "user", 512)).unwrap();
    assert_eq!(
        body["provider"],
        serde_json::json!({"only":["cerebras/fp16"],"allow_fallbacks":false})
    );
}

#[test]
fn reasoning_only_stream_chunks_carry_no_answer_text() {
    let frame = decode_frame(
        "message",
        r#"{"model":"openai/gpt-oss-120b","provider":"Cerebras","choices":[{"delta":{"role":"assistant","content":"","reasoning":"Think","reasoning_details":[{"type":"reasoning.text","text":"Think"}]},"finish_reason":null}]}"#,
    )
    .unwrap();
    assert_eq!(frame.event, ProviderEvent::Delta(String::new()));
    assert!(!frame.finished);
    // No answer text, but the stream is alive; generation uses this to keep waiting.
    assert!(frame.reasoning);
    let last = decode_frame(
        "message",
        r#"{"choices":[{"delta":{"content":""},"finish_reason":"stop"}]}"#,
    )
    .unwrap();
    assert!(last.finished && !last.truncated && !last.reasoning);
}

#[tokio::test]
async fn permanent_rejections_and_retry_after_do_not_consume_extra_requests() {
    use axum::{Router, http::StatusCode, routing::post};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    for status in [StatusCode::BAD_REQUEST, StatusCode::TOO_MANY_REQUESTS] {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let router = Router::new().route(
            "/chat/completions",
            post(move || {
                let count = count.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    (status, [("retry-after", "18446744073709551615")])
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = LlmClient::new(Some("test".into()), format!("http://{addr}"), "test".into());
        assert!(client.start("Synthetic question").await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        server.abort();
    }
}

#[tokio::test]
async fn rewrite_timeout_covers_response_body_without_retrying() {
    use axum::{Router, body::Body, response::Response, routing::post};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let router = Router::new().route(
        "/chat/completions",
        post(move || {
            let count = count.clone();
            async move {
                count.fetch_add(1, Ordering::SeqCst);
                Response::new(Body::from_stream(futures_util::stream::pending::<
                    Result<&'static str, std::convert::Infallible>,
                >()))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = LlmClient::new(Some("test".into()), format!("http://{addr}"), "test".into());
    assert!(
        tokio::time::timeout(
            Duration::from_secs(4),
            client.prepare("Rewrite", "Synthetic question")
        )
        .await
        .unwrap()
        .is_none()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn retries_transient_rejections() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{Router, http::StatusCode, routing::post};

    let calls = Arc::new(AtomicUsize::new(0));
    let handler_calls = calls.clone();
    let app = Router::new().route(
        "/chat/completions",
        post(move |axum::Json(body): axum::Json<serde_json::Value>| {
            let handler_calls = handler_calls.clone();
            async move {
                assert_eq!(
                    body["reasoning"],
                    serde_json::json!({"enabled":true}),
                    "answers must request reasoning on every attempt"
                );
                assert_eq!(
                    body["provider"],
                    serde_json::json!({"only":["cerebras/fp16"],"allow_fallbacks":false})
                );
                assert_eq!(body["stream"], true);
                if handler_calls.fetch_add(1, Ordering::SeqCst) < 1 {
                    StatusCode::BAD_GATEWAY
                } else {
                    StatusCode::OK
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut client = LlmClient::new(
        Some("key".into()),
        format!("http://{address}"),
        "model".into(),
    );
    client.provider = Some("cerebras/fp16".into());
    assert!(client.start("hello").await.is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
