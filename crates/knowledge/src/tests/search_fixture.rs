//! In-memory search results at the production composition boundary; no provider protocol emulation.
use super::*;
use futures_util::future::BoxFuture;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tumble_retrieval::Options;

#[derive(Default)]
pub(super) struct SearchFixture {
    pub points: Vec<Value>,
    pub queries: Arc<Mutex<Vec<String>>>,
    pub delay: Duration,
}
impl KnowledgeSearch for SearchFixture {
    fn retrieve<'a>(
        &'a self,
        query: &'a str,
        _options: Options,
    ) -> BoxFuture<'a, Result<Vec<Value>, RetrievalError>> {
        Box::pin(async move {
            self.queries.lock().unwrap().push(query.to_owned());
            tokio::time::sleep(self.delay).await;
            Ok(self.points.clone())
        })
    }
    fn status(&self) -> BoxFuture<'_, Result<(), RetrievalError>> {
        Box::pin(async { Ok(()) })
    }
}
