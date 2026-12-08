//! Configured local/Turbopuffer vector search over one knowledge base.
use crate::{RetrievalError, RetrievalFailure, query_embedding::QueryCache};
use serde_json::json;
use std::{env, sync::Arc, time::Duration};
use tumble_catalog::{KnowledgePlatformConfig, PlatformKnowledgeBase};
use tumble_ingestion_adapters::{EmbeddingConfig, OpenAiEmbeddings};
use tumble_retrieval::{
    Options, local_snapshot::LocalSnapshotClient, turbopuffer_search::TurbopufferSearchClient,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchMode {
    LocalSnapshot,
    Turbopuffer,
}
impl SearchMode {
    pub(crate) fn parse(value: Option<&str>) -> Result<Option<Self>, String> {
        match value {
            None | Some("" | "disabled") => Ok(None),
            Some("local_snapshot") => Ok(Some(Self::LocalSnapshot)),
            Some("turbopuffer") => Ok(Some(Self::Turbopuffer)),
            Some(_) => Err("Unsupported KB_SEARCH_BACKEND; no fallback permitted".into()),
        }
    }
}
enum SearchIndex {
    Local(LocalSnapshotClient),
    Turbopuffer(TurbopufferSearchClient),
}
pub(crate) struct ConfiguredSearchClient {
    index: SearchIndex,
    embedder: OpenAiEmbeddings,
    /// Model identity that scopes cached vectors.
    space: serde_json::Value,
    cache: Arc<QueryCache>,
}
impl ConfiguredSearchClient {
    pub(crate) fn from_environment(
        source: &PlatformKnowledgeBase,
        platform: &KnowledgePlatformConfig,
        mode: SearchMode,
        cache: Arc<QueryCache>,
    ) -> Result<Arc<Self>, String> {
        let required = |name: &str| {
            env::var(name).map_err(|_| format!("Required query search setting missing: {name}"))
        };
        let region = &platform.services.turbopuffer.region;
        let index = match mode {
            SearchMode::LocalSnapshot => {
                let local_url = required("LOCAL_KB_DATABASE_URL")?;
                let parsed = reqwest::Url::parse(&local_url)
                    .map_err(|_| "Local search database URL invalid")?;
                if !matches!(parsed.scheme(), "postgres" | "postgresql")
                    || !matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
                    || parsed.query().is_some()
                    || parsed.fragment().is_some()
                {
                    return Err(
                        "Local snapshot search requires a loopback PostgreSQL database".into(),
                    );
                }
                let pool = sqlx::postgres::PgPoolOptions::new()
                    .max_connections(4)
                    .acquire_timeout(Duration::from_secs(5))
                    .connect_lazy(&local_url)
                    .map_err(|_| "Local search database configuration invalid")?;
                SearchIndex::Local(LocalSnapshotClient::for_source(pool, source, region)?)
            }
            SearchMode::Turbopuffer => {
                SearchIndex::Turbopuffer(TurbopufferSearchClient::for_source(
                    source,
                    region,
                    &required("TURBOPUFFER_READ_API_KEY")?,
                )?)
            }
        };
        // Questions use the synchronous endpoint with the model the index was built with.
        let key = required(&platform.services.openai.api_key_env)?;
        let embedding = &source.embedding;
        let embedder = OpenAiEmbeddings::new(
            &key,
            EmbeddingConfig {
                model: embedding.model.clone(),
                dimensions: embedding.dimensions,
            },
        )
        .map_err(|error| error.to_string())?;
        Ok(Arc::new(Self {
            index,
            embedder,
            space: json!([
                embedding.model,
                embedding.provider,
                embedding.precision,
                embedding.dimensions
            ]),
            cache,
        }))
    }
    pub(crate) async fn status(&self) -> Result<(), RetrievalError> {
        match &self.index {
            SearchIndex::Local(client) => client.snapshot_status().await.map(|_| ()),
            SearchIndex::Turbopuffer(client) => client.status().await,
        }
        .map_err(|detail| RetrievalError::new(RetrievalFailure::IndexUnavailable, detail))
    }
    pub(crate) async fn retrieve(
        &self,
        query: &str,
        options: Options,
    ) -> Result<Vec<serde_json::Value>, RetrievalError> {
        if query.trim().is_empty() || query.chars().count() > 2000 || query.contains('\0') {
            return Err(RetrievalError::new(
                RetrievalFailure::InvalidQuery,
                "Query must contain 1–2000 valid characters",
            ));
        }
        // Fail before paid work when the selected index is unavailable or incompatible.
        self.status().await?;
        let vector = self
            .cache
            .get_or_embed(json!([self.space, query]).to_string(), || async {
                let mut vectors = self.embedder.embed(&[query.to_owned()]).await?;
                Ok(vectors.remove(0))
            })
            .await
            .map_err(|error: tumble_ingestion_adapters::EmbeddingError| {
                RetrievalError::new(RetrievalFailure::Provider, error.to_string())
            })?;
        match &self.index {
            SearchIndex::Local(client) => client.search_vector(&vector, options).await,
            SearchIndex::Turbopuffer(client) => client.search_vector(&vector, options).await,
        }
        .map_err(|detail| RetrievalError::new(RetrievalFailure::IndexUnavailable, detail))
    }
}

impl crate::KnowledgeSearch for ConfiguredSearchClient {
    fn retrieve<'a>(
        &'a self,
        query: &'a str,
        options: Options,
    ) -> futures_util::future::BoxFuture<'a, Result<Vec<serde_json::Value>, RetrievalError>> {
        Box::pin(self.retrieve(query, options))
    }
    fn status(&self) -> futures_util::future::BoxFuture<'_, Result<(), RetrievalError>> {
        Box::pin(self.status())
    }
    fn recent_hn_articles(
        &self,
        limit: i64,
    ) -> futures_util::future::BoxFuture<
        '_,
        Result<Vec<tumble_retrieval::local_snapshot::HnArticleThread>, String>,
    > {
        Box::pin(async move {
            match &self.index {
                SearchIndex::Local(client) => client.recent_hn_articles(limit).await,
                SearchIndex::Turbopuffer(_) => {
                    Err("Article discovery requires the local snapshot backend".into())
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backend_selection_is_explicit_and_unknown_modes_cannot_fall_back() {
        assert_eq!(SearchMode::parse(None).unwrap(), None);
        assert_eq!(SearchMode::parse(Some("disabled")).unwrap(), None);
        // Compose passes an empty value when the operator has not configured search.
        assert_eq!(SearchMode::parse(Some("")).unwrap(), None);
        assert_eq!(
            SearchMode::parse(Some("local_snapshot")).unwrap(),
            Some(SearchMode::LocalSnapshot)
        );
        assert_eq!(
            SearchMode::parse(Some("turbopuffer")).unwrap(),
            Some(SearchMode::Turbopuffer)
        );
        for value in ["qdrant", "ollama", "production", "TURBOPUFFER"] {
            assert!(SearchMode::parse(Some(value)).is_err());
        }
    }
}
