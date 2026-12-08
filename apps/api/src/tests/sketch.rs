//! Checks drawing limits, AI output validation, owner access and revision conflicts.
//! Saved feedback must identify its source answers and report when later edits make it outdated.

use super::*;
use crate::access::token_hash;
use crate::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use tower::ServiceExt;
fn document() -> Document {
    Document {
        strokes: vec![Stroke {
            tool: Tool::Pen,
            color: COLORS[0].into(),
            points: vec![[0.1, 0.2], [0.3, 0.4]],
        }],
        focus: "Electron transfer".into(),
        interpretation: "Electrons move between carriers.".into(),
    }
}
#[test]
fn bounds_documents_png_and_untrusted_model_output() {
    let mut drawing = document();
    assert!(validate_sketch_document(&drawing));
    drawing.strokes[0].points[0][0] = f64::NAN;
    assert!(!validate_sketch_document(&drawing));
    drawing.strokes[0].points[0][0] = 1.1;
    assert!(!validate_sketch_document(&drawing));
    drawing = document();
    drawing.strokes[0].color = "url(https://example.org)".into();
    assert!(!validate_sketch_document(&drawing));
    drawing = document();
    drawing.strokes = vec![drawing.strokes[0].clone(); 301];
    assert!(!validate_sketch_document(&drawing));
    drawing = document();
    drawing.interpretation = "字".repeat(6000);
    assert!(validate_sketch_document(&drawing));
    drawing.interpretation.push('字');
    assert!(!validate_sketch_document(&drawing));
    assert!(!valid_sketch_png("https://example.org/image.png"));
    assert!(!valid_sketch_png("data:image/svg+xml;base64,AAAA"));
    assert!(!valid_sketch_png("data:image/png;base64,notbase64!"));
    let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    header.extend_from_slice(&1000_u32.to_be_bytes());
    header.extend_from_slice(&700_u32.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    assert!(valid_sketch_png(&format!(
        "data:image/png;base64,{}",
        STANDARD.encode(&header)
    )));
    header[16..20].copy_from_slice(&100000_u32.to_be_bytes());
    assert!(!valid_sketch_png(&format!(
        "data:image/png;base64,{}",
        STANDARD.encode(&header)
    )));
    assert!(
        parse_sketch_recognition(
            r#"{"interpretation":"A to B","uncertainties":["Arrow direction unclear"]}"#
        )
        .is_some()
    );
    assert!(parse_sketch_recognition(r#"{"interpretation":"","uncertainties":[]}"#).is_none());
    let feedback =
        json!({"correct":[{"text":"A relationship","sources":[1]}],"improvements":[]}).to_string();
    assert!(parse_sketch_assessment(&feedback, 1).is_some());
    assert!(parse_sketch_assessment(&feedback, 0).is_none());
    assert!(parse_sketch_assessment(&feedback.replace("[1]", "[1,1]"), 1).is_none());
}
async fn request(
    app: Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    value: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = app
        .oneshot(request.body(Body::from(value.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}
#[test]
fn feedback_schema_has_only_correct_and_improvements() {
    let current = json!({"correct":[],"improvements":[{"text":"Acetyl-CoA combines with oxaloacetate to form citrate.","sources":[1]}]});
    assert!(parse_sketch_assessment(&current.to_string(), 1).is_some());
    let mut old = current.clone();
    old["overview"] = json!("Old overview");
    assert!(parse_sketch_assessment(&old.to_string(), 1).is_none());
    let mut duplicate = current;
    duplicate["correct"] = duplicate["improvements"].clone();
    assert!(parse_sketch_assessment(&duplicate.to_string(), 1).is_none());
    assert!(!ASSESS.contains("follow-up questions"));
    assert!(ASSESS.contains("Do not include an overview"));
}
#[tokio::test]
async fn saves_are_owner_scoped_revision_checked_and_cascade() {
    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    let (id, _) = crate::test_support::create_exploration(&pool, "Topic", &token_hash("owner"))
        .await
        .unwrap();
    let mut state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    state.sketch_vision = None;
    let app = app(state);
    let path = format!("/api/explorations/{id}/sketchboard");
    let (status, empty) = request(app.clone(), "GET", &path, Some("owner"), json!(null)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty["revision"], 0);
    assert_eq!(empty["vision_available"], false);
    let (status, saved) = request(
        app.clone(),
        "PUT",
        &path,
        Some("owner"),
        json!({"revision":0,"document":document()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["revision"], 1);
    let (status, _) = request(
        app.clone(),
        "PUT",
        &path,
        Some("owner"),
        json!({"revision":0,"document":Document::default()}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = request(
        app.clone(),
        "PUT",
        &path,
        Some("wrong-owner"),
        json!({"revision":1,"document":Document::default()}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, retained) = request(app.clone(), "GET", &path, Some("owner"), json!(null)).await;
    assert_eq!(
        retained["document"]["interpretation"],
        "Electrons move between carriers."
    );
    let (status, _) = request(
        app.clone(),
        "POST",
        &format!("{path}/assess"),
        Some("owner"),
        json!({"revision":1,"reviewed":false}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    for (method, suffix) in [
        ("GET", ""),
        ("PUT", ""),
        ("POST", "/recognize"),
        ("POST", "/assess"),
    ] {
        let (status, _) = request(
            app.clone(),
            method,
            &format!("{path}{suffix}"),
            None,
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (_, updated) = request(
        app.clone(),
        "PUT",
        &path,
        Some("owner"),
        json!({"revision":1,"document":Document::default()}),
    )
    .await;
    assert_eq!(updated["revision"], 2);
    sqlx::query("DELETE FROM explorations WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sketchboards WHERE exploration_id=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}
#[tokio::test]
async fn assessment_provenance_reuses_exact_input_and_flags_later_edits() {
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
    db::complete_turn(&pool, turn, "Electrons move between carriers.")
        .await
        .unwrap();
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let snapshot = summary_snapshot(&state, id).await.ok().unwrap();
    let doc = document();
    let doc_hash = sketch_content_hash(&doc);
    let feedback = parse_sketch_assessment(
        r#"{"correct":[{"text":"Electron transfer","sources":[1]}],"improvements":[]}"#,
        1,
    )
    .unwrap();
    sqlx::query("INSERT INTO sketchboards(exploration_id,revision,document,assessment,assessment_document_hash,assessment_snapshot_hash,assessment_sources,assessment_total_answers,assessment_shortened) VALUES($1,1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(id).bind(sqlx::types::Json(doc)).bind(sqlx::types::Json(feedback)).bind(doc_hash).bind(snapshot.hash).bind(sqlx::types::Json(snapshot.sources)).bind(snapshot.total).bind(snapshot.shortened).execute(&pool).await.unwrap();
    let app = app(state);
    let path = format!("/api/explorations/{id}/sketchboard");
    let (status, cached) = request(
        app.clone(),
        "POST",
        &format!("{path}/assess"),
        Some("owner"),
        json!({"revision":1,"reviewed":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cached["assessment_stale"], false);
    assert_eq!(cached["assessment_sources"][0]["turn_id"], turn.to_string());
    let mut changed = document();
    changed.focus = "Changed focus".into();
    let (_, saved) = request(
        app.clone(),
        "PUT",
        &path,
        Some("owner"),
        json!({"revision":1,"document":changed}),
    )
    .await;
    assert_eq!(saved["assessment_stale"], true);
    assert!(saved["assessment"].is_object());
    let (status, _) = request(
        app.clone(),
        "POST",
        &format!("{path}/assess"),
        Some("owner"),
        json!({"revision":1,"reviewed":true}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[test]
fn streamed_sketch_hash_preserves_the_saved_json_encoding() {
    let mut drawing = document();
    drawing.focus = "界🧠".into();
    let saved_encoding = r##"{"strokes":[{"tool":"pen","color":"#202722","points":[[0.1,0.2],[0.3,0.4]]}],"focus":"界🧠","interpretation":"Electrons move between carriers."}"##;
    assert_eq!(
        sketch_content_hash(&drawing),
        blake3::hash(saved_encoding.as_bytes()).to_hex().to_string()
    );
}

#[tokio::test]
async fn sketch_write_admission_rejects_credentials_rotated_after_authorization() {
    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    let old_hash = token_hash("owner");
    let new_hash = token_hash("replacement-owner");
    let (id, _) = test_support::create_exploration(&pool, "Drawing", &old_hash)
        .await
        .unwrap();
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", "Bearer owner".parse().unwrap());
    let owner = authorize_write(&state, id, &headers).await.ok().unwrap();
    db::rotate_token(&pool, id, &old_hash, &new_hash)
        .await
        .unwrap();
    let error = match begin_sketch_write(&state, &owner).await {
        Ok(_) => panic!("revoked credentials must not admit a sketch write"),
        Err(error) => error,
    };
    assert_eq!(
        axum::response::IntoResponse::into_response(error).status(),
        StatusCode::NOT_FOUND
    );
    headers.insert("authorization", "Bearer replacement-owner".parse().unwrap());
    let current = authorize_write(&state, id, &headers).await.ok().unwrap();
    let transaction = begin_sketch_write(&state, &current).await.ok().unwrap();
    transaction.rollback().await.unwrap();
    db::delete_exploration(&pool, id, &new_hash).await.unwrap();
}

#[tokio::test]
async fn ai_actions_reject_a_revision_that_cannot_be_incremented() {
    let Some(url) = test_support::database_url() else {
        return;
    };
    let pool = test_support::pool(&url).await;
    let (id, _) = test_support::create_exploration(&pool, "Drawing", &token_hash("owner"))
        .await
        .unwrap();
    sqlx::query("INSERT INTO sketchboards(exploration_id,revision,document) VALUES($1,$2,$3)")
        .bind(id)
        .bind(i64::MAX)
        .bind(sqlx::types::Json(document()))
        .execute(&pool)
        .await
        .unwrap();
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    );
    let service = app(state);
    let mut image = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    image.extend_from_slice(&SKETCH_PNG_WIDTH.to_be_bytes());
    image.extend_from_slice(&SKETCH_PNG_HEIGHT.to_be_bytes());
    image.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    for (action, body) in [
        (
            "recognize",
            json!({"revision":i64::MAX,"png":format!("data:image/png;base64,{}", STANDARD.encode(&image))}),
        ),
        ("assess", json!({"revision":i64::MAX,"reviewed":true})),
    ] {
        let (status, _) = request(
            service.clone(),
            "POST",
            &format!("/api/explorations/{id}/sketchboard/{action}"),
            Some("owner"),
            body,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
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
