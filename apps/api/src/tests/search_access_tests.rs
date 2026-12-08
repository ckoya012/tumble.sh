//! Checks saved-content search through the HTTP API and PostgreSQL.
//! Results must respect owner access, path shares, revoked links and query-specific page cursors.

use super::*;
use crate::access::token_hash;
use crate::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

async fn exchange(pool: &PgPool, node: Uuid, content: &str, status: &str, old: bool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO turns(id,node_id,prompt,response,status,superseded_at) VALUES($1,$2,'needle question',$3,$4,CASE WHEN $5 THEN now() ELSE NULL END)")
            .bind(id).bind(node).bind(content).bind(status).bind(old).execute(pool).await.unwrap();
    id
}
async fn call(
    service: &Router,
    id: Uuid,
    owner: Option<&str>,
    share: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::post(format!("/api/explorations/{id}/search"))
        .header("content-type", "application/json");
    if let Some(owner) = owner {
        request = request.header("authorization", format!("Bearer {owner}"));
    }
    if let Some(share) = share {
        request = request.header("x-share-token", share);
    }
    let response = service
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    let value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    (status, value)
}
#[tokio::test]
async fn search_enforces_owners_path_shares_revocation_and_cursor_scope() {
    let Some(url) = crate::test_support::database_url() else {
        return;
    };
    let pool = crate::test_support::pool(&url).await;
    let (id, root) =
        crate::test_support::create_exploration(&pool, "Root topic", &token_hash("search-owner"))
            .await
            .unwrap();
    let root_turn = exchange(
        &pool,
        root,
        "needle root evidence electron <script>literal text</script>",
        "completed",
        false,
    )
    .await;
    let allowed = db::create_child(&pool, id, root, "Allowed branch", Some(root_turn), 20, 100)
        .await
        .unwrap()
        .0
        .id;
    let sibling = db::create_child(&pool, id, root, "Private sibling", Some(root_turn), 20, 100)
        .await
        .unwrap()
        .0
        .id;
    exchange(
        &pool,
        allowed,
        "needle allowed evidence",
        "completed",
        false,
    )
    .await;
    exchange(
        &pool,
        sibling,
        "needle electricity SIBLING_SENTINEL",
        "completed",
        false,
    )
    .await;
    exchange(&pool, root, "needle SUPERSEDED_SENTINEL", "completed", true).await;
    exchange(&pool, root, "needle RUNNING_SENTINEL", "running", false).await;
    let (other, other_root) = crate::test_support::create_exploration(
        &pool,
        "Other private topic",
        &token_hash("other-owner"),
    )
    .await
    .unwrap();
    exchange(
        &pool,
        other_root,
        "needle OTHER_SENTINEL",
        "completed",
        false,
    )
    .await;
    db::create_share(
        &pool,
        id,
        &token_hash("search-owner"),
        Some(allowed),
        &token_hash("path-search"),
    )
    .await
    .unwrap();
    db::create_share(
        &pool,
        id,
        &token_hash("search-owner"),
        None,
        &token_hash("all-search"),
    )
    .await
    .unwrap();
    let service = app(AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost".into(), "unused".into()),
        Limits::default(),
        crate::test_support::display_catalog(),
    ));
    let query = json!({"query":"needle","limit":20});
    assert_eq!(
        call(&service, id, None, None, query.clone()).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&service, id, Some("wrong"), None, query.clone())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&service, other, Some("search-owner"), None, query.clone())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    for prefix in ["el", "elec", "electron"] {
        let (status, results) = call(
            &service,
            id,
            None,
            Some("path-search"),
            json!({"query":prefix}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results["items"].as_array().unwrap().len(), 1);
        assert_eq!(results["items"][0]["turn_id"], root_turn.to_string());
        assert!(
            results["items"][0]["excerpt"]
                .as_array()
                .unwrap()
                .iter()
                .any(|part| part["matched"] == true
                    && part["text"].as_str().unwrap().contains("electron"))
        );
        assert!(!results.to_string().contains("SIBLING_SENTINEL"));
    }
    let (_, combined) = call(
        &service,
        id,
        None,
        Some("path-search"),
        json!({"query":"root elec"}),
    )
    .await;
    assert_eq!(combined["items"].as_array().unwrap().len(), 1);
    let (_, middle) = call(
        &service,
        id,
        None,
        Some("path-search"),
        json!({"query":"lectr"}),
    )
    .await;
    assert!(middle["items"].as_array().unwrap().is_empty());
    let (status, owner) = call(&service, id, Some("search-owner"), None, query.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(owner["items"].as_array().unwrap().len(), 3);
    let encoded = owner.to_string();
    for hidden in ["SUPERSEDED_SENTINEL", "RUNNING_SENTINEL", "OTHER_SENTINEL"] {
        assert!(!encoded.contains(hidden));
    }
    assert!(
        owner["items"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|item| item["excerpt"].as_array().unwrap())
            .any(|part| part["matched"] == true)
    );
    let (_, path) = call(
        &service,
        id,
        None,
        Some("path-search"),
        json!({"query":"needle","limit":1}),
    )
    .await;
    assert_eq!(path["items"].as_array().unwrap().len(), 1);
    assert!(!path["next_cursor"].is_null());
    let (_, second) = call(
        &service,
        id,
        None,
        Some("path-search"),
        json!({"query":"needle","limit":1,"cursor":path["next_cursor"]}),
    )
    .await;
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_ne!(path["items"][0]["turn_id"], second["items"][0]["turn_id"]);
    assert!(!format!("{path}{second}").contains("SIBLING_SENTINEL"));
    assert_eq!(
        call(
            &service,
            id,
            None,
            Some("path-search"),
            json!({"query":"different","cursor":path["next_cursor"]})
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (_, all) = call(&service, id, None, Some("all-search"), query.clone()).await;
    assert_eq!(all["items"].as_array().unwrap().len(), 3);
    db::revoke_share(
        &pool,
        id,
        &token_hash("search-owner"),
        &token_hash("path-search"),
    )
    .await
    .unwrap();
    assert_eq!(
        call(
            &service,
            id,
            None,
            Some("path-search"),
            json!({"query":"needle","cursor":path["next_cursor"]})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &service,
            id,
            Some("search-owner"),
            None,
            json!({"query":"x"})
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (_, topic) = call(
        &service,
        id,
        Some("search-owner"),
        None,
        json!({"query":"Root topic"}),
    )
    .await;
    assert!(
        topic["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "topic")
    );
    pool.close().await;
}

#[tokio::test]
async fn search_pool_and_statement_timeouts_return_the_same_retry_response() {
    use std::time::Duration;

    let Some(url) = crate::test_support::database_url() else {
        return;
    };
    for block_pool in [true, false] {
        let pool = crate::test_support::pool(&url).await;
        let (id, _) =
            crate::test_support::create_exploration(&pool, "Timeout", &token_hash("owner"))
                .await
                .unwrap();
        let service = app(AppState::new(
            pool.clone(),
            LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
            Limits::default(),
            crate::test_support::display_catalog(),
        ));
        let mut held = Vec::new();
        let mut lock = None;
        if block_pool {
            // This blocks initial authorization, before the final search transaction begins.
            for _ in 0..pool.options().get_max_connections() {
                held.push(pool.acquire().await.unwrap());
            }
        } else {
            // Authorization reads explorations, so it can finish; the search waits on nodes.
            let mut transaction = pool.begin().await.unwrap();
            sqlx::query("LOCK TABLE nodes IN ACCESS EXCLUSIVE MODE")
                .execute(&mut *transaction)
                .await
                .unwrap();
            lock = Some(transaction);
        }
        let (status, body) = tokio::time::timeout(
            SEARCH_REQUEST_TIMEOUT + Duration::from_secs(2),
            call(&service, id, Some("owner"), None, json!({"query":"needle"})),
        )
        .await
        .expect("the complete search handler must have a bounded deadline");
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            body,
            json!({"error":"Search timed out; try a more specific query"})
        );
        drop(held);
        if let Some(transaction) = lock {
            transaction.rollback().await.unwrap();
        }
        db::delete_exploration(&pool, id, &token_hash("owner"))
            .await
            .unwrap();
    }
}
