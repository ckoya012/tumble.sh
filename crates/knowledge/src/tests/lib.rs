use super::search_fixture::SearchFixture;
use super::*;
use serde_json::json;
#[tokio::test]
async fn rewrite_failure_uses_context_and_required_preparation_timeout_stays_an_error() {
    use axum::{Router, http::StatusCode, routing::post};
    use std::sync::Arc;
    let route = Router::new().route(
        "/chat/completions",
        post(|| async { StatusCode::BAD_REQUEST }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, route).await.unwrap() });
    let queries = Arc::new(std::sync::Mutex::new(Vec::new()));
    let client = |fixture: SearchFixture| {
        KnowledgeClient::from_sources([(
            "hacker_news".into(),
            Arc::new(fixture) as Arc<dyn KnowledgeSearch>,
        )])
        .unwrap()
    };
    let llm = LlmClient::new(Some("test".into()), url, "test".into());
    let conversation = || {
        Some("Question: Why is that expensive?\nFrozen parent explanation: Frozen parent explanation".to_owned())
    };
    assert!(
        client(SearchFixture {
            queries: queries.clone(),
            ..Default::default()
        })
        .retrieve_selected(
            &KnowledgeBase::HackerNews,
            &llm,
            "Why is that expensive?",
            conversation()
        )
        .await
        .unwrap()
        .is_empty()
    );
    let query = queries.lock().unwrap()[0].clone();
    assert!(query.starts_with("Question: Why is that expensive?"));
    assert!(query.contains("Frozen parent explanation"));
    tokio::time::pause();
    let slow = client(SearchFixture {
        delay: std::time::Duration::from_secs(60),
        ..Default::default()
    });
    let error = slow
        .retrieve_selected(&KnowledgeBase::HackerNews, &llm, "Why?", None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, RetrievalFailure::TimedOut);
    server.abort();
}

fn selection_point(document: usize, chunk: usize, score: Option<f64>) -> Value {
    let mut point = json!({"id":format!("{document}-{chunk}"),
            "payload":{"document_id":format!("doc-{document}"),
                "article_url":format!("https://example.org/{document}"),
                "chunk_text":"Supporting passage.","source_metadata":{"kept":true}}});
    if let Some(score) = score {
        point["score"] = json!(score);
    }
    point
}

#[test]
fn strong_semantic_matches_pass_unchanged() {
    let point = selection_point(1, 0, Some(0.63));
    assert_eq!(
        select_candidates(vec![point.clone()]),
        vec![point],
        "scores and provenance must be unchanged"
    );
}

#[test]
fn weak_non_finite_or_keyword_only_hits_are_rejected() {
    let mut keyword = selection_point(1, 0, None);
    keyword["keyword_score"] = json!(100);
    let strong = selection_point(5, 0, Some(0.7));
    let selected = select_candidates(vec![
        selection_point(2, 0, Some(0.43)),
        keyword,
        selection_point(3, 0, Some(f64::NAN)),
        selection_point(4, 0, Some(f64::INFINITY)),
        strong.clone(),
    ]);
    assert_eq!(selected, vec![strong]);
}

#[test]
fn no_match_remains_empty_when_all_evidence_is_weak() {
    let mut keyword = selection_point(1, 0, None);
    keyword["keyword_score"] = json!(1000);
    assert!(select_candidates(vec![keyword, selection_point(2, 0, Some(0.43)),]).is_empty());
}

#[test]
fn relevance_cutoff_keeps_measured_matches_and_drops_measured_noise() {
    // Scores measured on the production text-embedding-3-small indexes.
    let bughunter = selection_point(1, 0, Some(0.577)); // exact repository, best chunk
    let weakest_relevant = selection_point(2, 0, Some(0.503));
    let selected = select_candidates(vec![
        bughunter.clone(),
        weakest_relevant.clone(),
        selection_point(3, 0, Some(0.427)), // highest score for an unrelated question
        selection_point(4, 0, Some(0.38)),
    ]);
    assert_eq!(selected, vec![bughunter, weakest_relevant]);
}

#[test]
fn semantic_selection_keeps_retrieval_order() {
    let later = selection_point(2, 0, Some(0.63));
    let earlier = selection_point(1, 0, Some(0.9));
    assert_eq!(
        select_candidates(vec![later.clone(), earlier.clone()]),
        vec![later, earlier]
    );
}

#[test]
fn semantic_rescue_is_bounded_by_document_and_chunk_without_reordering() {
    let points: Vec<_> = (0..5)
        .flat_map(|doc| (0..5).map(move |chunk| selection_point(doc, chunk, Some(0.7))))
        .collect();
    let selected = select_candidates(points);
    assert_eq!(selected.len(), 9);
    let ids: Vec<_> = selected.iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        vec![
            "0-0", "0-1", "0-2", "1-0", "1-1", "1-2", "2-0", "2-1", "2-2"
        ]
    );
}

#[test]
fn semantic_selection_rejects_unsafe_urls() {
    let strong = selection_point(1, 0, Some(0.6));
    let mut unsafe_point = selection_point(2, 0, Some(0.9));
    unsafe_point["payload"]["article_url"] = json!("javascript:alert(1)");
    assert_eq!(
        select_candidates(vec![strong.clone(), unsafe_point]),
        vec![strong]
    );
}

#[tokio::test]
async fn follow_up_pipeline_rewrites_and_keeps_only_strong_semantic_hits() {
    use axum::{Json, Router, routing::post};
    let routes = Router::new().route(
        "/chat/completions",
        post(
            |headers: axum::http::HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers["authorization"], "Bearer test-key");
                assert_eq!(body["stream"], false);
                assert_eq!(body["reasoning"]["effort"], "low");
                let input = body["messages"][1]["content"].as_str().unwrap();
                assert!(
                    input.starts_with("Question:"),
                    "answer provider is used only for rewriting"
                );
                assert!(input.contains("Frozen parent explanation: LSM trees merge sorted runs"));
                assert!(input.contains("Previous answer: Compaction rewrites data"));
                let output = "Why is LSM compaction expensive?";
                Json(json!({"choices":[{"finish_reason":"stop","message":{"content":output}}]}))
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let queries = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let client = KnowledgeClient::from_sources([(
        "hacker_news".into(),
        std::sync::Arc::new(SearchFixture {
            points: vec![
                json!({"id":1,"score":0.8,"payload":{"document_id":"doc","hn_id":1,"title":"LSM trees","article_url":"https://example.org/lsm","chunk_text":"Compaction merges sorted runs"}}),
                json!({"id":2,"payload":{"document_id":"other","hn_id":2,"title":"Write amplification","article_url":"https://example.org/write","chunk_text":"Compaction repeatedly writes the same data"}}),
            ],
            queries: queries.clone(),
            ..Default::default()
        }) as std::sync::Arc<dyn KnowledgeSearch>,
    )])
    .unwrap();
    let llm = LlmClient::new(Some("test-key".into()), url, "test-model".into());
    let conversation = Some("Question: Why is that expensive?\nPrevious question: How does compaction work?\nPrevious answer: Compaction rewrites data\nFrozen parent explanation: LSM trees merge sorted runs".to_owned());
    let result = client
        .retrieve_selected(
            &KnowledgeBase::HackerNews,
            &llm,
            "Why is that expensive?",
            conversation,
        )
        .await
        .unwrap();
    assert_eq!(
        queries.lock().unwrap().as_slice(),
        ["Why is LSM compaction expensive?"]
    );
    assert_eq!(result.len(), 1);
    assert_eq!(
        result[0].metadata["hn_id"], 1,
        "unscored keyword-only hits are not evidence"
    );
    server.abort();
}

#[test]
fn packs_keyword_hits_complementary_passages_and_diverse_sources() {
    let point = |id: usize, text: &str| {
        json!({"hybrid_score":0.02,"payload":{
            "hn_id":id,"title":format!("Article {id}"),"linked_article_fetched":true,
            "article_url":format!("https://example.org/{id}"),"chunk_text":text
        }})
    };
    let mut points = vec![
        point(1, "First passage"),
        point(1, "Second passage"),
        point(1, "Third passage"),
        point(1, "Fourth passage"),
        point(1, "First passage"),
    ];
    for id in 2..=7 {
        points.push(point(id, &"猫の学習です。".repeat(400)));
    }
    let result = sources(&points, "passage");
    assert_eq!(result.len(), 5);
    assert_eq!(
        result[0].excerpt,
        "First passage\n\n---\n\nSecond passage\n\n---\n\nThird passage"
    );
    assert_eq!(result[0].score, 0.0);
    assert!(result.iter().all(|s| !s.excerpt.is_empty()));
    assert!(
        result
            .iter()
            .map(|s| s.excerpt.len()
                + s.title.len()
                + s.article_url.len()
                + s.discussion_url().len()
                + 64)
            .sum::<usize>()
            <= EVIDENCE_TOKEN_BUDGET
    );
    assert!(serde_json::to_vec(&result).unwrap().len() <= EVIDENCE_TOKEN_BUDGET);
    assert_eq!(result[4].number, 5);
}

#[test]
fn validates_and_bounds_untrusted_sources() {
    let good = json!({"score":0.8,"payload":{"hn_id":42,"title":"A title","linked_article_fetched":true,"article_url":"https://example.org/a","chunk_text":"猫の学習です。".repeat(400)}});
    let bad = json!({"score":0.9,"payload":{"hn_id":43,"title":"bad","linked_article_fetched":true,"article_url":"javascript:alert(1)","chunk_text":"text"}});
    let sources = sources(&[good.clone(), good, bad], "猫");
    assert_eq!(sources.len(), 1);
    assert!(sources[0].excerpt.len() <= 1800);
    assert!(sources[0].excerpt.ends_with('。'));
    assert_eq!(
        sources[0].discussion_url(),
        "https://news.ycombinator.com/item?id=42"
    );
}
