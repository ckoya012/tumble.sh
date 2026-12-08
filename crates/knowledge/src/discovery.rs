//! Homepage article feed: the most-scored Hacker News threads from the active local snapshot.
use crate::KnowledgeClient;
use serde::Serialize;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tumble_retrieval::local_snapshot::HnArticleThread;

const FEED_SIZE: i64 = 3;
/// Successful feeds are reused briefly so each homepage load does not scan the snapshot.
const FEED_TTL: Duration = Duration::from_secs(600);
static FEED_CACHE: Mutex<Option<(Instant, Report)>> = Mutex::new(None);

#[derive(Clone, Debug, Serialize)]
pub struct Suggestion {
    pub id: String,
    pub provider: String,
    pub source_name: String,
    pub hn_id: Option<u64>,
    pub title: String,
    pub article_url: String,
    pub discussion_url: Option<String>,
    pub shared_at: String,
    pub published_at: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub status: &'static str,
    pub items: Vec<Suggestion>,
}

impl KnowledgeClient {
    /// Top Hacker News articles shared in the 24 hours ending at the newest article.
    /// Returns "disabled" when no source is configured and "unavailable" on any read failure.
    pub async fn suggestions(&self) -> Report {
        if !self.is_configured() {
            return Report {
                status: "disabled",
                items: vec![],
            };
        }
        if let Some((at, report)) = FEED_CACHE.lock().ok().and_then(|cache| cache.clone())
            && at.elapsed() < FEED_TTL
        {
            return report;
        }
        let unavailable = Report {
            status: "unavailable",
            items: vec![],
        };
        let Some(client) = self.clients.get("hacker_news") else {
            return unavailable;
        };
        match client.inner.recent_hn_articles(FEED_SIZE).await {
            Ok(threads) => {
                let report = Report {
                    status: "ready",
                    items: threads.into_iter().filter_map(suggestion).collect(),
                };
                if let Ok(mut cache) = FEED_CACHE.lock() {
                    *cache = Some((Instant::now(), report.clone()));
                }
                report
            }
            Err(error) => {
                tracing::warn!(%error, "Article discovery unavailable");
                unavailable
            }
        }
    }
}

/// Drops rows whose title or link would not render safely; never invents a publisher date.
fn suggestion(thread: HnArticleThread) -> Option<Suggestion> {
    let shared_at = chrono::DateTime::from_timestamp(thread.shared_at_unix, 0)?.to_rfc3339();
    let title_ok = !thread.title.trim().is_empty()
        && thread.title.chars().count() <= 300
        && !thread.title.chars().any(char::is_control);
    if !title_ok || !safe_article_url(&thread.article_url) {
        return None;
    }
    Some(Suggestion {
        id: format!("hacker_news:{}", thread.thread_id),
        provider: "hacker_news".into(),
        source_name: "Hacker News".into(),
        hn_id: Some(thread.thread_id),
        title: thread.title,
        article_url: thread.article_url,
        discussion_url: Some(format!(
            "https://news.ycombinator.com/item?id={}",
            thread.thread_id
        )),
        shared_at,
        published_at: None,
    })
}

fn safe_article_url(value: &str) -> bool {
    value.len() <= 2048
        && reqwest::Url::parse(value).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(title: &str, url: &str) -> HnArticleThread {
        HnArticleThread {
            thread_id: 42,
            title: title.into(),
            article_url: url.into(),
            shared_at_unix: 1_794_882_476,
            points: 7,
        }
    }

    #[test]
    fn maps_shared_hn_threads_without_inventing_publisher_dates() {
        let item = suggestion(thread("A safe article", "https://example.org/a")).unwrap();
        assert_eq!(item.id, "hacker_news:42");
        assert_eq!(item.hn_id, Some(42));
        assert_eq!(
            item.discussion_url.as_deref(),
            Some("https://news.ycombinator.com/item?id=42")
        );
        assert!(item.published_at.is_none());
    }

    #[test]
    fn drops_unsafe_links_and_control_character_titles() {
        assert!(suggestion(thread("Scripted", "javascript:alert(1)")).is_none());
        assert!(suggestion(thread("Credentials", "https://user:pw@example.org/a")).is_none());
        assert!(suggestion(thread("Bad\u{0007}title", "https://example.org/a")).is_none());
    }
}
