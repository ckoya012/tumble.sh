//! Read-only Turbopuffer ANN retrieval; never writes namespaces or generates embeddings.
use crate::{
    Options, published_passages::published_passage, source_key, vector_query::validate_vector_query,
};
use reqwest::{
    Client,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::Instant};
use tumble_catalog::PlatformKnowledgeBase;

const METADATA_TTL: Duration = Duration::from_secs(45);
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
#[derive(Clone, Copy)]
enum PublicationLayout {
    HnThreads,
    NormalizedDocuments,
}
#[derive(Clone)]
/// Immutable source and read credential; cloned clients coalesce metadata readiness checks.
pub struct TurbopufferSearchClient {
    http: Client,
    origin: String,
    source: PlatformKnowledgeBase,
    metadata: Arc<Mutex<Option<(Instant, PublicationLayout)>>>,
}
impl TurbopufferSearchClient {
    /// Fixed regional HTTPS, no redirects/proxies; only read endpoints are exposed.
    pub fn for_source(
        source: &PlatformKnowledgeBase,
        region: &str,
        read_key: &str,
    ) -> Result<Self, String> {
        let safe_name = |name: &str, max: usize| {
            !name.is_empty()
                && name.len() <= max
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        };
        if !source.enabled
            || !safe_name(region, 64)
            || !safe_name(&source.namespace, 128)
            || !tumble_catalog::valid_id(&source.id)
            || source.embedding.dimensions == 0
            || source.embedding.dimensions > 65536
            || read_key.trim().is_empty()
        {
            return Err("Invalid Turbopuffer search configuration".into());
        }
        let mut authorization = HeaderValue::from_str(&format!("Bearer {}", read_key.trim()))
            .map_err(|_| "Invalid Turbopuffer read credential")?;
        authorization.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, authorization);
        let http = Client::builder()
            .default_headers(headers)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| "Turbopuffer search client unavailable")?;
        Ok(Self {
            http,
            origin: format!("https://{region}.turbopuffer.com"),
            source: source.clone(),
            metadata: Arc::new(Mutex::new(None)),
        })
    }
    /// Passive source geometry/layout check; may incur a Turbopuffer metadata read, never an embedding.
    pub async fn status(&self) -> Result<(), String> {
        self.layout().await.map(|_| ())
    }
    async fn layout(&self) -> Result<PublicationLayout, String> {
        let mut cached = self.metadata.lock().await;
        if let Some((at, layout)) = *cached
            && at.elapsed() < METADATA_TTL
        {
            return Ok(layout);
        }
        let response = self
            .http
            .get(format!(
                "{}/v1/namespaces/{}/metadata",
                self.origin, self.source.namespace
            ))
            .send()
            .await
            .map_err(|_| "Turbopuffer metadata unavailable")?;
        let body = read_response(response).await?;
        let layout = validate_metadata(&body, self.source.embedding.dimensions)?;
        *cached = Some((Instant::now(), layout));
        Ok(layout)
    }
    /// Query a precomputed vector against the configured published namespace only.
    pub async fn search_vector(
        &self,
        vector: &[f32],
        options: Options,
    ) -> Result<Vec<Value>, String> {
        validate_vector_query(vector, self.source.embedding.dimensions, options)?;
        let layout = self.layout().await?;
        // Extra rows are needed only when several chunks of one document collapse into one hit.
        let top_k = if options.all_chunks {
            options.limit
        } else {
            options.limit * 4
        };
        let body = json!({"rank_by":["vector","ANN",vector],"top_k":top_k,
            "filters":publication_filter(layout,&self.source),
            "exclude_attributes":["vector"],"consistency":{"level":"strong"}});
        let response = self
            .http
            .post(format!(
                "{}/v2/namespaces/{}/query",
                self.origin, self.source.namespace
            ))
            .json(&body)
            .send()
            .await
            .map_err(|_| "Turbopuffer vector search unavailable")?;
        let body = read_response(response).await?;
        let rows = body["rows"]
            .as_array()
            .filter(|r| r.len() <= top_k as usize)
            .ok_or("Turbopuffer search rows invalid")?;
        let mut seen_ids = HashSet::new();
        let mut seen_documents = HashSet::new();
        let mut points = Vec::new();
        for row in rows {
            let id = &row["id"];
            if !(id.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 512)
                || id.as_u64().is_some())
                || !seen_ids.insert(id.to_string())
            {
                return Err("Turbopuffer search row identity invalid or duplicated".into());
            }
            let distance = row["$dist"]
                .as_f64()
                .filter(|d| d.is_finite() && (-0.000001..=2.000001).contains(d))
                .ok_or("Turbopuffer cosine distance invalid")?;
            let score = (1.0 - distance).clamp(-1.0, 1.0);
            if options.min_score.is_some_and(|minimum| score < minimum) {
                continue;
            }
            if let Some(point) =
                published_passage(row, &self.source.id, &self.source.embedding, score)
                && (options.all_chunks || seen_documents.insert(source_key(&point["payload"])))
            {
                points.push(point);
            }
        }
        points.sort_by(|a, b| {
            b["score"]
                .as_f64()
                .unwrap_or(-1.0)
                .total_cmp(&a["score"].as_f64().unwrap_or(-1.0))
        });
        points.truncate(options.limit as usize);
        Ok(points)
    }
}
fn validate_metadata(body: &Value, dimensions: u32) -> Result<PublicationLayout, String> {
    let schema = body["schema"]
        .as_object()
        .ok_or("Turbopuffer namespace schema unavailable")?;
    let vector = &body["schema"]["vector"];
    let types = [format!("[{dimensions}]f32"), format!("[{dimensions}]f16")];
    if !vector["type"]
        .as_str()
        .is_some_and(|kind| types.iter().any(|t| t == kind))
        || vector["ann"]["distance_metric"] != "cosine_distance"
    {
        return Err("Turbopuffer vector geometry differs from configuration".into());
    }
    if [
        "schema_version",
        "thread_id",
        "kind",
        "embedding_model",
        "embedding_provider",
        "provider_precision",
        "text",
    ]
    .iter()
    .all(|field| schema.contains_key(*field))
    {
        Ok(PublicationLayout::HnThreads)
    } else if [
        "source_id",
        "document_key",
        "revision",
        "metadata_json",
        "text",
    ]
    .iter()
    .all(|field| schema.contains_key(*field))
    {
        Ok(PublicationLayout::NormalizedDocuments)
    } else {
        Err("Turbopuffer publication layout unsupported".into())
    }
}
fn publication_filter(layout: PublicationLayout, source: &PlatformKnowledgeBase) -> Value {
    match layout {
        PublicationLayout::NormalizedDocuments => json!(["source_id", "Eq", source.id]),
        PublicationLayout::HnThreads => json!([
            "And",
            [
                ["schema_version", "Eq", "hn_threads_v1"],
                ["embedding_model", "Eq", source.embedding.model],
                ["embedding_provider", "Eq", source.embedding.provider],
                ["provider_precision", "Eq", source.embedding.precision],
                ["kind", "In", ["article", "submission", "comment"]]
            ]
        ]),
    }
}
async fn read_response(mut response: reqwest::Response) -> Result<Value, String> {
    if !response.status().is_success() {
        return Err(format!(
            "Turbopuffer search HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Turbopuffer response unavailable")?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err("Turbopuffer search response too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Turbopuffer search JSON invalid".into())
}

#[cfg(test)]
#[path = "tests/turbopuffer_search_tests.rs"]
mod tests;
