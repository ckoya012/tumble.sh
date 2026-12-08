use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn http_fixture(
    responses: Vec<(StatusCode, &'static str)>,
) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let responses = Arc::new(responses);
    let app = axum::Router::new().route(
        "/",
        axum::routing::get(move || {
            let index = count.fetch_add(1, Ordering::SeqCst);
            let (status, body) = responses
                .get(index)
                .copied()
                .unwrap_or((StatusCode::INTERNAL_SERVER_ERROR, "Unexpected retry"));
            async move {
                (
                    status,
                    [("content-type", "application/json"), ("retry-after", "0")],
                    body,
                )
            }
        }),
    );
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (url, calls, server)
}

#[tokio::test]
async fn publisher_requests_preserve_final_http_responses_after_bounded_retries() {
    for (statuses, expected_calls, expected_status) in [
        (vec![503, 200], 2, 200),
        (vec![429, 200], 2, 200),
        (vec![503, 503, 503], 3, 503),
        (vec![404], 1, 404),
        (vec![403], 1, 403),
    ] {
        let responses = statuses
            .into_iter()
            .map(|status| (StatusCode::from_u16(status).unwrap(), "{}"))
            .collect();
        let (url, calls, server) = http_fixture(responses).await;
        let response = tokio::time::timeout(
            Duration::from_secs(5),
            send(reqwest::Client::new().get(url), 2),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.status().as_u16(), expected_status);
        assert_eq!(calls.load(Ordering::SeqCst), expected_calls);
        server.abort();
    }
}
