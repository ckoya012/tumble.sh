//! In-memory question vectors. Search is the only caller; spending limits live at the provider.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::OnceCell;

const MAX_CACHED_QUERIES: usize = 1024;

/// Shared by every source, so knowledge bases with one embedding model embed a question once.
#[derive(Default)]
pub(crate) struct QueryCache(Mutex<HashMap<String, Arc<OnceCell<Vec<f32>>>>>);

impl QueryCache {
    /// Concurrent callers share one call; a failed or cancelled call is not cached.
    pub(crate) async fn get_or_embed<E, F>(
        &self,
        key: String,
        embed: impl FnOnce() -> F,
    ) -> Result<Vec<f32>, E>
    where
        F: Future<Output = Result<Vec<f32>, E>>,
    {
        let cell = {
            let mut cache = self.0.lock().expect("query cache lock");
            if cache.len() >= MAX_CACHED_QUERIES && !cache.contains_key(&key) {
                cache.clear();
            }
            cache.entry(key).or_default().clone()
        };
        cell.get_or_try_init(embed).await.cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    #[tokio::test]
    async fn concurrent_sources_share_one_call_and_failures_or_cancellation_can_retry() {
        let cache = QueryCache::default();
        let calls = AtomicUsize::new(0);
        let embed = |result: Result<Vec<f32>, &'static str>| {
            let calls = &calls;
            move || async move {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(20)).await;
                result
            }
        };
        let key = || "question".to_owned();
        assert!(cache.get_or_embed(key(), embed(Err("down"))).await.is_err());
        let cancelled = tokio::time::timeout(
            Duration::from_millis(1),
            cache.get_or_embed(key(), embed(Ok(vec![9.0]))),
        )
        .await;
        assert!(cancelled.is_err());
        let (first, second) = tokio::join!(
            cache.get_or_embed(key(), embed(Ok(vec![1.0]))),
            cache.get_or_embed(key(), embed(Ok(vec![2.0])))
        );
        assert_eq!(first.unwrap(), vec![1.0]);
        assert_eq!(second.unwrap(), vec![1.0]);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(
            cache
                .get_or_embed("other".into(), embed(Ok(vec![3.0])))
                .await
                .is_ok()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }
}
