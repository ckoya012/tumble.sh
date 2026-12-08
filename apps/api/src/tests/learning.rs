//! Checks quiz output validation, hidden answer keys, grading and owner-only access.
//! Database cases also check reuse of saved quizzes and cleanup when a chat is deleted.

use super::*;
use crate::access::token_hash;
use crate::*;
use serde_json::Value;
use uuid::Uuid;
fn fixture() -> Value {
    json!({"questions":(0..3).map(|i| json!({"question":format!("Question {i}"),"choices":["a","b","c","d"],"correct":i,"explanation":"A specific explanation"})).collect::<Vec<Value>>()})
}
#[test]
fn stream_requires_complete_questions_and_matching_bounded_explanations() {
    let mut value = fixture();
    for q in value["questions"].as_array_mut().unwrap() {
        q.as_object_mut().unwrap().remove("explanation");
    }
    let line = value.to_string();
    assert!(quiz_questions(&line).is_none());
    let prefix = format!("{line}\n");
    let preview = quiz_questions(&prefix).unwrap();
    let public =
        serde_json::to_string(&public_quiz(Uuid::new_v4(), Uuid::new_v4(), preview)).unwrap();
    assert!(!public.contains("correct"));
    assert!(!public.contains("explanation"));
    let full = format!(
        "{prefix}{}",
        json!({"explanations":["One sentence.","Another sentence.","Final sentence."]})
    );
    assert!(streamed_quiz(&full).is_some());
    assert!(streamed_quiz(&format!("{prefix}{{\"explanations\":[]}}")).is_none());
    assert!(
        streamed_quiz(&format!(
            "{prefix}{}",
            json!({"explanations":["x".repeat(241),"ok","ok"]})
        ))
        .is_none()
    );
}

#[test]
fn quiz_validation_redaction_and_grading() {
    let content = parse_quiz(fixture()).unwrap();
    let public =
        serde_json::to_value(public_quiz(Uuid::new_v4(), Uuid::new_v4(), content.clone())).unwrap();
    assert!(public["questions"][0].get("correct").is_none());
    assert!(public["questions"][0].get("explanation").is_none());
    assert_eq!(grade(content.clone(), &[0, 1, 2]).ok().unwrap().score, 3);
    assert!(grade(content.clone(), &[0, 1]).is_err());
    assert!(grade(content, &[0, 1, 4]).is_err());
    let mut bad = fixture();
    bad["questions"][0]["choices"] = json!(["a", "A", "c", "d"]);
    assert!(parse_quiz(bad).is_none());
    assert!(parse_quiz(json!({"questions":[]})).is_none());
    for (length, accepted) in [(240, true), (241, false)] {
        let mut value = fixture();
        value["questions"][0]["explanation"] = json!("界".repeat(length));
        assert_eq!(parse_quiz(value).is_some(), accepted);
    }
    assert!(quiz_questions("```json\n{}\n```").is_none());
}
#[test]
fn adaptive_quizzes_allow_three_to_five_and_grade_actual_length() {
    for count in 0..=10 {
        let content = json!({"questions":(0..count).map(|i|json!({"question":format!("Distinct question {i}"),"choices":["a","b","c","d"],"correct":0,"explanation":"Specific feedback"})).collect::<Vec<_>>()});
        if (3..=5).contains(&count) {
            let result = grade(parse_quiz(content).unwrap(), &vec![0; count])
                .ok()
                .unwrap();
            assert_eq!((result.score, result.total), (count, count));
        } else {
            assert!(parse_quiz(content).is_none());
        }
    }
}

#[tokio::test]
async fn saved_quiz_reuse_grading_and_deletion_are_scoped() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    let (id, node) = crate::test_support::create_exploration(&pool, "Topic", &token_hash("owner"))
        .await
        .unwrap();
    let turn = crate::test_support::create_turn(&pool, id, node, "Explain", 30)
        .await
        .unwrap();
    db::complete_turn(&pool, turn, "Saved answer")
        .await
        .unwrap();
    let quiz = Uuid::new_v4();
    sqlx::query(
            "INSERT INTO learning_quizzes(id,exploration_id,turn_id,content,requested_count,generation_policy) VALUES($1,$2,$3,$4,5,'adaptive_v1')",
        )
        .bind(quiz)
        .bind(id)
        .bind(turn)
        .bind(sqlx::types::Json(parse_quiz(fixture()).unwrap()))
        .execute(&pool)
        .await
        .unwrap();
    let app = app(AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/quizzes"))
                .header("authorization", "Bearer owner")
                .header("content-type", "application/json")
                .body(Body::from(json!({"turn_id":turn}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let server_timing = response.headers()["server-timing"].to_str().unwrap();
    assert!(server_timing.contains("quiz_total;dur="));
    assert!(server_timing.contains("quiz_cache_lookup;dur="));
    assert!(server_timing.contains("quiz_db_pool_wait;dur="));
    assert!(server_timing.contains("quiz_db_execute;dur="));
    assert!(!server_timing.contains("quiz_provider_headers"));
    assert_eq!(response.headers()["x-quiz-cache"], "hit");

    let body: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["id"], quiz.to_string());
    assert!(body["questions"][0].get("correct").is_none());
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/api/explorations/{id}/quizzes/{quiz}/attempts"))
                .header("authorization", "Bearer owner")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"choices":[0,1,2]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["score"], 3);
    assert_eq!(body["feedback"][0]["explanation"], "A specific explanation");
    let large_quiz = Uuid::new_v4();
    let ten = json!({"questions":(0..10).map(|i|json!({"question":format!("Question {i}"),"choices":["a","b","c","d"],"correct":0,"explanation":"Feedback"})).collect::<Vec<_>>()});
    sqlx::query("INSERT INTO learning_quizzes(id,exploration_id,turn_id,content,requested_count) VALUES($1,$2,$3,$4,10)")
            .bind(large_quiz).bind(id).bind(turn).bind(ten).execute(&pool).await.unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::post(format!(
                "/api/explorations/{id}/quizzes/{large_quiz}/attempts"
            ))
            .header("authorization", "Bearer owner")
            .header("content-type", "application/json")
            .body(Body::from(json!({"choices":vec![0;10]}).to_string()))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["score"], 10);
    assert_eq!(body["total"], 10);
    for max in [3, 5, 10] {
        let response = app
            .clone()
            .oneshot(
                Request::post(format!("/api/explorations/{id}/quizzes"))
                    .header("authorization", "Bearer owner")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"turn_id":turn,"max_questions":max}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    let response = app
        .oneshot(
            Request::post(format!("/api/explorations/{id}/quizzes"))
                .header("authorization", "Bearer wrong-owner")
                .header("content-type", "application/json")
                .body(Body::from(json!({"turn_id":turn}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    sqlx::query("DELETE FROM explorations WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM quiz_attempts WHERE quiz_id=$1")
            .bind(quiz)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn quiz_routes_require_owner_even_with_a_share_token() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    let (id, _) = crate::test_support::create_exploration(&pool, "Topic", &token_hash("owner"))
        .await
        .unwrap();
    let app = app(AppState::new(
        pool,
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    for path in [
        format!("/api/explorations/{id}/quizzes"),
        format!("/api/explorations/{id}/quizzes/{}/attempts", Uuid::new_v4()),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::post(path)
                    .header("content-type", "application/json")
                    .header("x-share-token", "not-an-owner")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

#[test]
fn text_limits_count_unicode_characters_and_preserve_the_boundary() {
    assert!(valid_text(
        &"界".repeat(MAX_QUIZ_QUESTION_CHARS),
        MAX_QUIZ_QUESTION_CHARS
    ));
    assert!(!valid_text(
        &"界".repeat(MAX_QUIZ_QUESTION_CHARS + 1),
        MAX_QUIZ_QUESTION_CHARS
    ));
    assert!(!valid_text(" \n ", MAX_QUIZ_QUESTION_CHARS));
    assert!(!valid_text("contains\0null", MAX_QUIZ_QUESTION_CHARS));
}

/// Separate router states simulate two API processes sharing PostgreSQL, not a local mutex.
#[tokio::test]
async fn concurrent_learning_requests_share_one_provider_call_and_release_failed_work() {
    use axum::{body::Body, http::Request, response::IntoResponse, routing::post};
    use http_body_util::BodyExt;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;
    use tokio::sync::Semaphore;
    use tower::ServiceExt;

    let Some(url) = test_support::database_url() else {
        return;
    };
    for kind in ["quizzes", "summaries"] {
        for fail_first in [false, true] {
            let pool = test_support::pool(&url).await;
            let (id, node) = test_support::create_exploration(&pool, "Topic", &token_hash("owner"))
                .await
                .unwrap();
            let turn = test_support::create_turn(&pool, id, node, "Explain", 30)
                .await
                .unwrap();
            let answer = if kind == "quizzes" {
                "界".repeat(MAX_QUIZ_ANSWER_CHARS)
            } else {
                "A saved answer about a useful concept.".into()
            };
            db::complete_turn(&pool, turn, &answer).await.unwrap();
            let calls = Arc::new(AtomicUsize::new(0));
            let entered = Arc::new(Semaphore::new(0));
            let release = Arc::new(Semaphore::new(0));
            let provider = Router::new().route("/chat/completions", post({
                let calls = calls.clone();
                let entered = entered.clone();
                let release = release.clone();
                move || {
                    let calls = calls.clone();
                    let entered = entered.clone();
                    let release = release.clone();
                    async move {
                        let call = calls.fetch_add(1, Ordering::SeqCst);
                        if call == 0 {
                            entered.add_permits(1);
                            release.acquire().await.unwrap().forget();
                            if fail_first { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
                        }
                        if kind == "quizzes" {
                            let mut questions = fixture();
                            for question in questions["questions"].as_array_mut().unwrap() {
                                question.as_object_mut().unwrap().remove("explanation");
                            }
                            let text = format!("{}\n{}", questions, json!({"explanations":["One.","Two.","Three."]}));
                            let frame = json!({"choices":[{"delta":{"content":text},"finish_reason":"stop"}]});
                            return Response::builder().header("content-type", "text/event-stream")
                                .body(Body::from(format!("data: {frame}\n\ndata: [DONE]\n\n"))).unwrap();
                        }
                        let text = json!({"concepts":[{"text":"A useful concept.","sources":[1]}],"connections":[],"next_steps":[]}).to_string();
                        Json(json!({"choices":[{"finish_reason":"stop","message":{"content":text}}]})).into_response()
                    }
                }
            }));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server =
                tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
            let make_app = || {
                app(AppState::new(
                    pool.clone(),
                    LlmClient::new(Some("test".into()), format!("http://{addr}"), "test".into()),
                    Limits::default(),
                    crate::test_support::display_catalog(),
                ))
            };
            let first_app = make_app();
            let second_app = make_app();
            let request = || {
                Request::post(format!("/api/explorations/{id}/{kind}"))
                    .header("authorization", "Bearer owner")
                    .header("content-type", "application/json")
                    .body(Body::from(if kind == "quizzes" {
                        json!({"turn_id":turn}).to_string()
                    } else {
                        "{}".into()
                    }))
                    .unwrap()
            };
            let first = tokio::spawn(first_app.oneshot(request()));
            tokio::time::timeout(Duration::from_secs(5), entered.acquire())
                .await
                .unwrap()
                .unwrap()
                .forget();
            let duplicate = tokio::time::timeout(
                Duration::from_secs(5),
                second_app.clone().oneshot(request()),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(duplicate.status(), StatusCode::CONFLICT);
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            release.add_permits(1);
            let first = tokio::time::timeout(Duration::from_secs(5), first)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(
                first.status(),
                if fail_first {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::OK
                }
            );
            let original = first.into_body().collect().await.unwrap().to_bytes();
            // A failed provider call must release its reservation so a later request can recover.
            let mut retry = second_app.clone().oneshot(request()).await.unwrap();
            for _ in 0..2 {
                if retry.status() != StatusCode::CONFLICT {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                retry = second_app.clone().oneshot(request()).await.unwrap();
            }
            assert_eq!(retry.status(), StatusCode::OK);
            let retry = retry.into_body().collect().await.unwrap().to_bytes();
            if !fail_first {
                assert_eq!(retry, original);
            }
            assert_eq!(calls.load(Ordering::SeqCst), if fail_first { 2 } else { 1 });
            db::delete_exploration(&pool, id, &token_hash("owner"))
                .await
                .unwrap();
            server.abort();
        }
    }
}

#[tokio::test]
async fn oversized_quiz_sources_are_rejected_without_starting_provider_work() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    let (id, node) = test_support::create_exploration(&pool, "Topic", &token_hash("owner"))
        .await
        .unwrap();
    let service = app(AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    for character in ["a", "界"] {
        let turn = test_support::create_turn(&pool, id, node, "Explain", 30)
            .await
            .unwrap();
        db::complete_turn(&pool, turn, &character.repeat(MAX_QUIZ_ANSWER_CHARS + 1))
            .await
            .unwrap();
        let response = service
            .clone()
            .oneshot(
                Request::post(format!("/api/explorations/{id}/quizzes"))
                    .header("authorization", "Bearer owner")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"turn_id":turn}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(
            body["error"],
            "This answer is too long for a quiz. Try a narrower follow-up."
        );
    }
    let calls: i64 = sqlx::query_scalar("SELECT count(*) FROM model_usage WHERE exploration_id=$1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(calls, 0);
    db::delete_exploration(&pool, id, &token_hash("owner"))
        .await
        .unwrap();
}
