//! Read-only Turbopuffer and local-snapshot retrieval; no legacy service fallback.
pub mod local_snapshot;
mod published_passages;
pub mod turbopuffer_search;
mod vector_query;
use serde_json::Value;

/// Bounded vector search options; similarity is cosine relevance, not factual confidence.
#[derive(Clone, Copy)]
pub struct Options {
    pub limit: u32,
    pub min_score: Option<f64>,
    pub all_chunks: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            limit: 5,
            min_score: Some(0.6),
            all_chunks: false,
        }
    }
}

/// Normalize citation URLs without dropping identity-bearing query parameters.
pub fn normalize_url(value: &str) -> String {
    if let Ok(mut url) = reqwest::Url::parse(value) {
        url.set_fragment(None);
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(if path.is_empty() { "/" } else { &path });
        let pairs: Vec<_> = url
            .query_pairs()
            .filter(|(key, _)| {
                !key.starts_with("utm_") && !matches!(key.as_ref(), "gclid" | "fbclid")
            })
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        url.set_query(None);
        if !pairs.is_empty() {
            url.query_pairs_mut().extend_pairs(pairs);
        }
        return url.as_str().trim_end_matches('/').to_owned();
    }
    value.to_owned()
}

/// Citation identity for source deduplication; preserve the historical HN fallback.
pub fn source_key(payload: &Value) -> String {
    payload["resolved_article_url"]
        .as_str()
        .or(payload["article_url"].as_str())
        .map(normalize_url)
        .unwrap_or_else(|| format!("hn:{}", payload["hn_id"]))
}

#[cfg(test)]
#[path = "tests/lib.rs"]
mod tests;
