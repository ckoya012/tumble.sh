//! Credential-free official HN acquisition; no provider/database dependencies.
use super::Item;
use crate::Error;
use reqwest::{Client, redirect::Policy};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[derive(Debug)]
pub struct HnTransient {
    pub retry_after: u32,
}
impl std::fmt::Display for HnTransient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HN source temporarily unavailable; durable work retained")
    }
}
impl std::error::Error for HnTransient {}
/// Retries per Firebase request for transport errors, truncated or invalid bodies, HTTP 429
/// and 5xx. When they run out the item is deferred durably (`HnTransient`), not the batch.
const RETRIES: usize = 4;
/// A Retry-After longer than this is not waited out in place; the item is deferred instead.
const MAX_IN_PLACE_WAIT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct HnSource {
    client: Client,
    slots: Arc<Semaphore>,
    base: String,
    retry_min_delay: Duration,
}
/// Why one Firebase attempt failed, and whether sending it again can help.
enum Attempt {
    Retry(Option<Duration>),
    Defer(u32),
    Fail(Error),
}
impl HnSource {
    pub fn new(concurrency: u32) -> Result<Self, Error> {
        Ok(Self {
            client: Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .timeout(Duration::from_secs(60))
                .build()?,
            slots: Arc::new(Semaphore::new(concurrency as usize)),
            base: "https://hacker-news.firebaseio.com/v0".into(),
            retry_min_delay: Duration::from_secs(1),
        })
    }
    /// One request, retried in place with exponential backoff. The concurrency slot is held
    /// while waiting, so a throttled source also lowers the number of requests in flight.
    async fn get(&self, path: &str) -> Result<Value, Error> {
        let _slot = self.slots.acquire().await?;
        let mut delays = tumble_ingestion_adapters::backoff(self.retry_min_delay, RETRIES);
        loop {
            let retry_after = match self.attempt(path).await {
                Ok(value) => return Ok(value),
                Err(Attempt::Fail(error)) => return Err(error),
                Err(Attempt::Defer(seconds)) => {
                    return Err(HnTransient {
                        retry_after: seconds,
                    }
                    .into());
                }
                Err(Attempt::Retry(retry_after)) => retry_after,
            };
            let Some(delay) = delays.next() else {
                return Err(HnTransient { retry_after: 60 }.into());
            };
            tokio::time::sleep(retry_after.unwrap_or(delay)).await;
        }
    }
    async fn attempt(&self, path: &str) -> Result<Value, Attempt> {
        let mut response = self
            .client
            .get(format!("{}/{path}.json", self.base))
            .send()
            .await
            .map_err(|_| Attempt::Retry(None))?;
        let status = response.status();
        if status.as_u16() == 429 || status.is_server_error() {
            let wait = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u32>().ok());
            return Err(match wait {
                Some(seconds) if seconds > 604800 => Attempt::Fail(
                    "HN cooldown exceeds durable retry bound; operator review required".into(),
                ),
                Some(seconds) if u64::from(seconds) > MAX_IN_PLACE_WAIT.as_secs() => {
                    Attempt::Defer(seconds)
                }
                wait => Attempt::Retry(wait.map(|seconds| Duration::from_secs(seconds.into()))),
            });
        }
        if !status.is_success() {
            return Err(Attempt::Fail(
                "Unexpected HN source HTTP status; no cursor advanced".into(),
            ));
        }
        let mut bytes = Vec::new();
        while let Some(part) = response.chunk().await.map_err(|_| Attempt::Retry(None))? {
            if bytes.len() + part.len() > 4 * 1024 * 1024 {
                return Err(Attempt::Fail("HN response exceeds safety bound".into()));
            }
            bytes.extend_from_slice(&part);
        }
        // A cut-off body parses as invalid JSON; it is retried like a transport failure.
        serde_json::from_slice(&bytes).map_err(|_| Attempt::Retry(None))
    }
    pub async fn item(&self, id: u64) -> Result<Option<Item>, Error> {
        let value = self.get(&format!("item/{id}")).await?;
        if value.is_null() {
            return Ok(None);
        }
        let item: Item =
            serde_json::from_value(value).map_err(|_| "Invalid HN item; body redacted")?;
        if item.id != id {
            return Err("HN response item identity mismatch".into());
        }
        Ok(Some(item))
    }
    pub async fn maximum(&self) -> Result<u64, Error> {
        self.get("maxitem")
            .await?
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or_else(|| "Invalid HN maximum item ID".into())
    }
    pub async fn updates(&self) -> Result<Vec<u64>, Error> {
        self.get("updates").await?["items"]
            .as_array()
            .ok_or("HN updates missing item array")?
            .iter()
            .map(|v| {
                v.as_u64()
                    .filter(|id| *id > 0)
                    .ok_or_else(|| "Invalid HN update ID".into())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, http::StatusCode, routing::get};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A Firebase stand-in that answers `status` for the first `failures` requests.
    async fn flaky(status: u16, failures: usize) -> (HnSource, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let router = Router::new().route(
            "/item/7.json",
            get(move || {
                let seen = seen.clone();
                async move {
                    if seen.fetch_add(1, Ordering::SeqCst) < failures {
                        return (
                            StatusCode::from_u16(status).unwrap(),
                            Json(serde_json::json!({})),
                        );
                    }
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({"id":7,"type":"story"})),
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut source = HnSource::new(4).unwrap();
        source.base = format!("http://{}", listener.local_addr().unwrap());
        source.retry_min_delay = Duration::from_millis(1);
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (source, calls)
    }

    #[tokio::test]
    async fn throttled_items_are_retried_then_deferred_and_refusals_are_not_retried() {
        let (source, calls) = flaky(503, 2).await;
        assert_eq!(source.item(7).await.unwrap().unwrap().id, 7);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        let (source, calls) = flaky(429, usize::MAX).await;
        let error = source.item(7).await.unwrap_err();
        assert_eq!(error.downcast_ref::<HnTransient>().unwrap().retry_after, 60);
        assert_eq!(calls.load(Ordering::SeqCst), RETRIES + 1);

        let (source, calls) = flaky(403, usize::MAX).await;
        assert!(
            source
                .item(7)
                .await
                .unwrap_err()
                .downcast_ref::<HnTransient>()
                .is_none()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
