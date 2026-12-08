use super::*;
use http::{Response, StatusCode};
#[tokio::test]
async fn timings_are_request_local_and_do_not_leak_to_other_requests() {
    assert!(QuizStage::new("quiz_source").is_none());
    let one = QuizTrace::new();
    let two = QuizTrace::new();
    tokio::join!(
        QUIZ_TRACE.scope(one.clone(), async {
            quiz_authorized();
            quiz_cache(false);
            let _stage = QuizStage::new("quiz_provider_headers");
            tokio::task::yield_now().await;
        }),
        QUIZ_TRACE.scope(two.clone(), async {
            quiz_authorized();
            quiz_cache(true);
            let _stage = QuizStage::new("quiz_cache_lookup");
            tokio::task::yield_now().await;
        }),
    );
    let (first, _) = one.finish(Some(200)).unwrap();
    let (second, _) = two.finish(Some(200)).unwrap();
    assert_ne!(first.trace, second.trace);
    assert!(first.header().contains("quiz_provider_headers"));
    assert!(!first.header().contains("quiz_cache_lookup"));
    assert!(second.header().contains("quiz_cache_lookup"));
    assert!(!second.header().contains("quiz_provider_headers"));
    assert!(QuizStage::new("quiz_source").is_none());
}
#[tokio::test]
async fn authorized_responses_get_safe_headers_and_unauthorized_responses_do_not() {
    let trace = QuizTrace::new();
    QUIZ_TRACE
        .scope(trace.clone(), async {
            quiz_authorized();
            quiz_cache(true);
            drop(QuizStage::new("quiz_db_pool_wait"));
            drop(QuizStage::new("quiz_db_pool_wait"));
        })
        .await;
    let response = QuizRequest { trace }.finish(Response::new(()));
    let timing = response.headers()["server-timing"].to_str().unwrap();
    assert!(timing.contains("quiz_total;dur="));
    assert_eq!(timing.matches("quiz_db_pool_wait;").count(), 1);
    assert_eq!(response.headers()["x-quiz-cache"], "hit");
    assert!(uuid::Uuid::parse_str(response.headers()["x-quiz-trace"].to_str().unwrap()).is_ok());
    let trace = QuizTrace::new();
    let mut response = Response::new(());
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    let response = QuizRequest { trace }.finish(response);
    assert!(response.headers().get("server-timing").is_none());
    assert!(response.headers().get("x-quiz-trace").is_none());
}
#[tokio::test]
async fn cancelled_spans_are_retained_bounded_and_finalized_once() {
    let trace = QuizTrace::new();
    QUIZ_TRACE
        .scope(trace.clone(), async {
            for _ in 0..100 {
                drop(QuizStage::new("quiz_source"));
            }
        })
        .await;
    let (report, _) = trace.finish(None).unwrap();
    assert_eq!(report.spans.len(), 64);
    assert!(report.status.is_none());
    assert!(
        report
            .spans
            .iter()
            .all(|span| span.duration_ms.is_finite() && span.duration_ms >= 0.0)
    );
    assert!(trace.finish(Some(200)).is_none());
}
