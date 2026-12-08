//! Publisher GET retry policy; paid embedding and vector delivery belong to shared adapters.
use crate::Error;
use backon::{BackoffBuilder, ExponentialBuilder};
use reqwest::{RequestBuilder, Response, StatusCode};
use std::time::Duration;

fn transient(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::REQUEST_TIMEOUT
        || status.is_server_error()
}

fn retry_policy(retries: u32) -> ExponentialBuilder {
    ExponentialBuilder::default()
        .with_min_delay(Duration::from_secs(1))
        .with_max_delay(Duration::from_secs(32))
        .with_max_times(retries as usize)
        .with_jitter()
}

/// Retry transport/status failures but return the final HTTP response for caller inspection.
pub async fn send(request: RequestBuilder, retries: u32) -> Result<Response, Error> {
    let delays = retry_policy(retries)
        .build()
        .map(Some)
        .chain(std::iter::once(None));
    for delay in delays {
        let result = request
            .try_clone()
            .ok_or("request cannot be retried")?
            .send()
            .await;
        let delay = match (result, delay) {
            (Ok(response), Some(delay)) if transient(response.status()) => {
                retry_after(&response).unwrap_or(delay)
            }
            (Ok(response), _) => return Ok(response),
            (Err(error), Some(delay)) if error.is_connect() || error.is_timeout() => delay,
            (Err(error), _) => return Err(error.into()),
        }
        .min(Duration::from_secs(60));
        eprintln!(
            "Transient HTTP failure; retry in {:.3}s",
            delay.as_secs_f64()
        );
        tokio::time::sleep(delay).await;
    }
    unreachable!("the final attempt returns its HTTP response or transport error")
}

/// Numeric Retry-After only, capped at the ingestion service's 60-second limit.
pub(crate) fn retry_after(response: &Response) -> Option<Duration> {
    response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .map(|seconds| Duration::from_secs(seconds.min(60)))
}

#[cfg(test)]
#[path = "tests/http.rs"]
mod tests;
