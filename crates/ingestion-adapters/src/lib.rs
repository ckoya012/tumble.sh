//! Generic provider adapters for ingestion: OpenAI embeddings (Batch API and synchronous), Turbopuffer publication.
//! No source-specific logic (HN, GitHub, etc.) belongs here.
#![forbid(unsafe_code)]

mod openai;
mod turbopuffer;

use backon::{BackoffBuilder, ExponentialBuilder};
use std::time::Duration;

/// In-place retries for one provider request: exponential backoff from `min` (doubling up to
/// 32 s, with jitter), at most `retries` times. A server's Retry-After replaces the delay,
/// capped at 60 s. When retries run out the caller reports the failure, so the run stops
/// without pausing and the next run sends the same durable work again.
pub fn backoff(min: Duration, retries: usize) -> impl Iterator<Item = Duration> {
    ExponentialBuilder::default()
        .with_min_delay(min)
        .with_max_delay(Duration::from_secs(32))
        .with_max_times(retries)
        .with_jitter()
        .build()
}

/// Numeric Retry-After header, in seconds.
pub(crate) fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs)
}

pub use openai::{
    BatchInput, BatchOutcome, BatchResult, BatchResults, BatchState, EmbeddingConfig,
    EmbeddingError, MAX_BATCH_INPUTS, OpenAiBatches, OpenAiEmbeddings,
};
pub use turbopuffer::{PublicationConfig, PublicationError, PublicationLayout, TurbopufferClient};
