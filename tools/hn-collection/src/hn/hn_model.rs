//! Source-specific HN data/CLI contract; PostgreSQL owns all durable state.
use crate::Error;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Which cursor a run advances. Both share one target and run one at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// New item IDs above the starting point, plus the `updates` feed; exits when caught up.
    Incremental,
    /// Item IDs from the starting point down to item 1; resumable, optionally stopped at a time.
    Backfill,
}

/// How a run embeds chunks that have no vector yet.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Embeddings {
    /// OpenAI Batch API: half price; a later run collects the vectors and publishes. The default.
    Batch,
    /// Synchronous embeddings endpoint: threads are published in the same run, paced to
    /// OPENAI_SYNC_TOKENS_PER_MINUTE (default 500,000). For hourly incremental runs.
    Sync,
}

/// Target selection shared by `incremental`, `backfill` and `report`.
#[derive(clap::Args, Debug)]
pub struct TargetArgs {
    /// Private runtime KB configuration; falls back to KB_CONFIG_PATH.
    #[arg(long)]
    pub kb_config: Option<PathBuf>,
    #[arg(long, default_value = "hacker_news")]
    pub kb: String,
    /// Provisioned target (see `tumble-ops provision-target`).
    #[arg(long)]
    pub target_id: String,
}

/// Source data in one thread that can never be ingested as it stands. The run blocks only that
/// thread's work with `code` and continues; `ingestion-admin requeue-blocked` retries it.
#[derive(Debug)]
pub struct HnThreadError {
    pub code: &'static str,
    pub message: &'static str,
}
impl HnThreadError {
    pub const NO_VISIBLE_CONTENT: &'static str = "no_visible_content";
    pub const NOT_ELIGIBLE: &'static str = "not_eligible";
    pub const THREAD_TOO_LARGE: &'static str = "thread_too_large";
    pub const INVALID_SOURCE_GRAPH: &'static str = "invalid_source_graph";
    /// An item of the thread still failed after every durable fetch attempt.
    pub const SOURCE_UNAVAILABLE: &'static str = "source_unavailable";

    /// A boxed error that skips the current thread with `code`.
    pub fn skip(code: &'static str, message: &'static str) -> Error {
        Box::new(Self { code, message })
    }
}
impl std::fmt::Display for HnThreadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}
impl std::error::Error for HnThreadError {}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Item {
    pub id: u64,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub dead: bool,
    pub parent: Option<u64>,
    #[serde(default)]
    pub kids: Vec<u64>,
    pub title: Option<String>,
    pub text: Option<String>,
    pub url: Option<String>,
    pub score: Option<u64>,
    pub by: Option<String>,
    pub time: Option<u64>,
    /// A story's total comment count.
    pub descendants: Option<u64>,
}

impl Item {
    pub(super) fn qualifies(&self, min_score: u64) -> bool {
        self.kind == "story" && !self.deleted && !self.dead && self.score.unwrap_or(0) >= min_score
    }

    pub(super) fn visible_text(&self) -> String {
        if self.deleted || self.dead {
            String::new()
        } else {
            crate::article::hn_text(self.text.as_deref().unwrap_or_default())
        }
    }
}
