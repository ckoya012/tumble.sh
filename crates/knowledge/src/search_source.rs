//! Read-only source search boundary; composition never chooses a fallback backend.
use futures_util::future::BoxFuture;
use serde_json::Value;
use std::fmt;
use tumble_retrieval::{Options, local_snapshot::HnArticleThread};

/// Why selected-source retrieval failed. Browsers see only `user_message`; logs keep the detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetrievalFailure {
    NotConfigured,
    IndexUnavailable,
    TimedOut,
    Provider,
    InvalidQuery,
}

impl RetrievalFailure {
    pub fn user_message(self) -> &'static str {
        match self {
            Self::NotConfigured => {
                "This server does not offer a knowledge base selected for this branch. Remove it from this branch, or choose General knowledge."
            }
            Self::IndexUnavailable => {
                "The knowledge base search index is offline. Try again later, or remove the knowledge base from this branch."
            }
            Self::TimedOut => {
                "Knowledge base search took longer than 15 seconds. Retry, or remove the knowledge base from this branch."
            }
            Self::Provider => {
                "The embedding provider for knowledge base search failed. Retry shortly, or remove the knowledge base from this branch."
            }
            Self::InvalidQuery => {
                "This question cannot be searched. Use 1 to 2000 characters without control characters."
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct RetrievalError {
    pub kind: RetrievalFailure,
    pub detail: String,
}

impl RetrievalError {
    pub fn new(kind: RetrievalFailure, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for RetrievalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.detail)
    }
}

/// Search one configured source; implementations own embedding accounting and index readiness.
pub trait KnowledgeSearch: Send + Sync {
    /// Retrieve bounded citation passages; failures must not become successful empty evidence.
    fn retrieve<'a>(
        &'a self,
        query: &'a str,
        options: Options,
    ) -> BoxFuture<'a, Result<Vec<Value>, RetrievalError>>;

    /// Passive index readiness only; never generate or embed a query.
    fn status(&self) -> BoxFuture<'_, Result<(), RetrievalError>>;

    /// Homepage article feed; sources without discovery fail rather than fabricate items.
    fn recent_hn_articles(
        &self,
        _limit: i64,
    ) -> BoxFuture<'_, Result<Vec<HnArticleThread>, String>> {
        Box::pin(async { Err("Article discovery is unavailable for this source".into()) })
    }
}
