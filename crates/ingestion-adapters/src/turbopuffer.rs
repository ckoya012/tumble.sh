//! Single-dispatch v2 publication of complete normalized document revisions.
use crate::openai::bounded_json;
use bytes::Bytes;
use reqwest::{Client, header::HeaderValue, redirect::Policy};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::time::Duration;
use thiserror::Error;
use tumble_ingestion_state::{PgIngestionStore, PublicationChunk, PublicationIntent, WorkerLease};

#[derive(Clone)]
pub struct PublicationConfig {
    pub region: String,
    pub namespace: String,
    pub max_request_bytes: usize,
}
/// Existing flat row contracts are selected by adapters, never by KB-name branches.
#[derive(Clone)]
pub enum PublicationLayout {
    Normalized,
    Flat {
        schema: String,
        identity_field: String,
        row_id_field: String,
    },
}
impl PublicationLayout {
    pub fn schema(&self) -> &str {
        match self {
            Self::Normalized => "normalized_documents_v1",
            Self::Flat { schema, .. } => schema,
        }
    }
}
#[derive(Debug, Error)]
pub enum PublicationError {
    #[error("Publication transport/response invalid; intent retained for review")]
    Transport,
    #[error("Publication storage: {0}")]
    Storage(#[from] tumble_ingestion_state::IngestionStateError),
    #[error("Publication configuration or size invalid")]
    InvalidRequest,
    #[error("Publication acknowledgement incomplete; no automatic replay")]
    MissingAcknowledgement,
    /// The vector store refused the write with HTTP 429 or 5xx; the intent can be sent again.
    #[error("Turbopuffer refused the write with HTTP {0}; the next run sends it again")]
    Rejected(u16),
}
pub struct TurbopufferClient {
    client: Client,
    config: PublicationConfig,
    store: PgIngestionStore,
    layout: PublicationLayout,
}
impl TurbopufferClient {
    /// Builds a fixed-host client only. Does not query or adopt the namespace.
    pub fn new(
        api_key: &str,
        config: PublicationConfig,
        store: PgIngestionStore,
    ) -> Result<Self, PublicationError> {
        if api_key.trim().is_empty()
            || !valid_name(&config.region, NAME_CHARS)
            || !valid_name(&config.namespace, NAME_CHARS)
            || !(1..=64 * 1024 * 1024).contains(&config.max_request_bytes)
        {
            return Err(PublicationError::InvalidRequest);
        }
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", api_key.trim()))
            .map_err(|_| PublicationError::InvalidRequest)?;
        auth.set_sensitive(true);
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .default_headers(
                [(reqwest::header::AUTHORIZATION, auth)]
                    .into_iter()
                    .collect(),
            )
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| PublicationError::Transport)?;
        Ok(Self {
            client,
            config,
            store,
            layout: PublicationLayout::Normalized,
        })
    }
    /// Select a pre-approved source row layout; actual schema is checked again in PostgreSQL.
    pub fn with_layout(mut self, layout: PublicationLayout) -> Result<Self, PublicationError> {
        if let PublicationLayout::Flat {
            schema,
            identity_field,
            row_id_field,
        } = &layout
            && (!valid_name(schema, FIELD_CHARS)
                || !valid_name(identity_field, FIELD_CHARS)
                || !valid_name(row_id_field, FIELD_CHARS)
                || ["id", "vector", "text"].contains(&identity_field.as_str()))
        {
            return Err(PublicationError::InvalidRequest);
        }
        self.layout = layout;
        Ok(self)
    }
    /// Send one authorized write. HTTP 429, 5xx and transport failures are retried in place with
    /// exponential backoff: the write replaces the whole document, and this lease is the only
    /// writer, so sending it again cannot leave a different result. When retries run out, a
    /// 429/5xx reopens the fence for the next run and an ambiguous failure stays for review.
    pub async fn publish(
        &self,
        lease: &WorkerLease,
        intent: &PublicationIntent,
    ) -> Result<(), PublicationError> {
        let payload = publication_payload(
            intent,
            lease.target().key().kb_id(),
            lease.target().key().target_id(),
            &self.layout,
        )?;
        let encoded = serde_json::to_vec(&payload).map_err(|_| PublicationError::InvalidRequest)?;
        if encoded.len() > self.config.max_request_bytes {
            return Err(PublicationError::InvalidRequest);
        }
        self.store
            .authorize_layout_dispatch(
                lease,
                intent,
                &self.config.region,
                &self.config.namespace,
                self.layout.schema(),
            )
            .await?;
        let result = async {
            let url = format!(
                "https://{}.turbopuffer.com/v2/namespaces/{}",
                self.config.region, self.config.namespace
            );
            let body =
                write_with_retries(&self.client, &url, Bytes::from(encoded), RETRY_MIN_DELAY)
                    .await?;
            validate_write_ack(&body, intent.chunks().len())?;
            self.store.acknowledge_publication(lease, intent).await?;
            Ok(())
        }
        .await;
        match &result {
            Ok(()) => {}
            Err(PublicationError::Rejected(_)) => {
                if let Err(error) = self.store.release_rejected_publication(lease, intent).await {
                    let _ = self.store.mark_publication_uncertain(lease, intent).await;
                    return Err(error.into());
                }
            }
            Err(_) => {
                let _ = self.store.mark_publication_uncertain(lease, intent).await;
            }
        }
        result
    }
}
/// One upserted row, serialized straight from the intent. The text and vector are borrowed, so
/// a write never builds a JSON value per vector component or copies the thread's texts.
#[derive(Serialize)]
struct WireRow<'a> {
    #[serde(flatten)]
    fields: Map<String, Value>,
    text: &'a str,
    vector: &'a [f32],
}
#[derive(Serialize)]
struct WriteRequest<'a> {
    distance_metric: &'static str,
    upsert_rows: Vec<WireRow<'a>>,
    schema: Value,
    delete_by_filter: Value,
}
/// Retries per write for HTTP 429, 5xx and transport failures.
const RETRIES: usize = 5;
const RETRY_MIN_DELAY: Duration = Duration::from_secs(1);

/// POST one write until it is answered, refused, or out of retries; returns the answer body.
async fn write_with_retries(
    client: &Client,
    url: &str,
    body: Bytes,
    min_delay: Duration,
) -> Result<Value, PublicationError> {
    let mut delays = crate::backoff(min_delay, RETRIES);
    loop {
        let (error, retry_after) = match client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.clone())
            .send()
            .await
        {
            Err(_) => (PublicationError::Transport, None),
            Ok(response) => {
                let status = response.status();
                if status.as_u16() == 429 || status.is_server_error() {
                    (
                        PublicationError::Rejected(status.as_u16()),
                        crate::retry_after(&response),
                    )
                } else if !status.is_success() {
                    // A definite refusal (bad request, credentials): sending again cannot help.
                    return Err(PublicationError::Transport);
                } else {
                    match bounded_json(response, 1024 * 1024).await {
                        Ok(body) => return Ok(body),
                        Err(_) => (PublicationError::Transport, None),
                    }
                }
            }
        };
        let Some(delay) = delays.next() else {
            return Err(error);
        };
        let delay = retry_after.unwrap_or(delay).min(Duration::from_secs(60));
        eprintln!(
            "Turbopuffer write: {error}; retry in {:.1}s",
            delay.as_secs_f64()
        );
        tokio::time::sleep(delay).await;
    }
}
fn publication_payload<'a>(
    intent: &'a PublicationIntent,
    source: &str,
    target: &str,
    layout: &PublicationLayout,
) -> Result<WriteRequest<'a>, PublicationError> {
    let (rows, filter) = match layout {
        PublicationLayout::Normalized => {
            let rows = intent
                .chunks()
                .iter()
                .map(|chunk| {
                    let Value::Object(fields) = json!({"id":chunk.id,"document_key":intent.document_key(),"revision":intent.revision(),"source_id":source,"target_id":target,"metadata_json":chunk.attributes.to_string()}) else {
                        unreachable!("an object literal is an object")
                    };
                    WireRow {
                        fields,
                        text: &chunk.text,
                        vector: &chunk.vector,
                    }
                })
                .collect();
            (
                rows,
                json!([
                    "And",
                    [
                        ["source_id", "Eq", source],
                        ["target_id", "Eq", target],
                        ["document_key", "Eq", intent.document_key()],
                        ["revision", "NotEq", intent.revision()]
                    ]
                ]),
            )
        }
        PublicationLayout::Flat {
            identity_field,
            row_id_field,
            ..
        } => {
            let id = intent
                .document_key()
                .parse::<u64>()
                .map_err(|_| PublicationError::InvalidRequest)?;
            let rows = intent
                .chunks()
                .iter()
                .map(|chunk| flat_publication_row(chunk, id, identity_field, row_id_field))
                .collect::<Result<Vec<_>, _>>()?;
            // Turbopuffer applies the deletion and upserts in one atomic replacement.
            (rows, json!([identity_field, "Eq", id]))
        }
    };
    Ok(WriteRequest {
        distance_metric: "cosine_distance",
        upsert_rows: rows,
        schema: json!({"text":{"type":"string","full_text_search":true}}),
        delete_by_filter: filter,
    })
}
/// Encode one legacy-compatible flat row without replacing its stable source-owned ID.
fn flat_publication_row<'a>(
    chunk: &'a PublicationChunk,
    id: u64,
    identity_field: &str,
    row_id_field: &str,
) -> Result<WireRow<'a>, PublicationError> {
    let mut fields = chunk
        .attributes
        .as_object()
        .cloned()
        .ok_or(PublicationError::InvalidRequest)?;
    if fields.get(identity_field).and_then(Value::as_u64) != Some(id)
        || ["id", "text", "vector"]
            .iter()
            .any(|key| fields.contains_key(*key))
        || fields.values().any(|v| v.is_object() || v.is_array())
    {
        return Err(PublicationError::InvalidRequest);
    }
    let row_id = fields
        .remove(row_id_field)
        .filter(|v| {
            v.as_str()
                .is_some_and(|s| !s.is_empty() && s != "pipeline-config")
        })
        .ok_or(PublicationError::InvalidRequest)?;
    fields.insert("id".into(), row_id);
    Ok(WireRow {
        fields,
        text: &chunk.text,
        vector: &chunk.vector,
    })
}
const NAME_CHARS: &[u8] = b"_-";
const FIELD_CHARS: &[u8] = b"_";
fn valid_name(value: &str, extra: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}
fn validate_write_ack(body: &Value, count: usize) -> Result<(), PublicationError> {
    if body["rows_remaining"].as_bool() == Some(true)
        || body.get("rows_remaining").is_some_and(|v| !v.is_boolean())
        || body["rows_affected"]
            .as_u64()
            .is_none_or(|n| n < count as u64)
        || body
            .get("rows_upserted")
            .is_some_and(|v| v.as_u64() != Some(count as u64))
    {
        return Err(PublicationError::MissingAcknowledgement);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[test]
    fn flat_wire_rows_preserve_source_ids_and_reject_cross_document_or_reserved_attributes() {
        let mut chunk = PublicationChunk {
            id: "generic-revision-id".into(),
            text: "body".into(),
            vector: vec![1.0, 0.0],
            attributes: json!({"thread_id":42,"source_row_id":"existing-stable-id","kind":"comment"}),
        };
        let row = serde_json::to_value(
            flat_publication_row(&chunk, 42, "thread_id", "source_row_id").unwrap(),
        )
        .unwrap();
        assert_eq!(row["id"], "existing-stable-id");
        assert_eq!(row["text"], "body");
        assert_eq!(row["kind"], "comment");
        assert_eq!(row["vector"], json!([1.0, 0.0]));
        assert!(row.get("source_row_id").is_none());
        assert!(flat_publication_row(&chunk, 99, "thread_id", "source_row_id").is_err());
        chunk.attributes["id"] = json!("forged");
        assert!(flat_publication_row(&chunk, 42, "thread_id", "source_row_id").is_err());
        chunk.attributes.as_object_mut().unwrap().remove("id");
        chunk.attributes["source_row_id"] = json!("pipeline-config");
        assert!(flat_publication_row(&chunk, 42, "thread_id", "source_row_id").is_err());
    }
    /// A server that answers `status` for the first `failures` writes, then acknowledges.
    async fn flaky(status: u16, failures: usize) -> (String, Arc<AtomicUsize>) {
        use axum::{Json, Router, http::StatusCode, routing::post};
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let router = Router::new().route(
            "/",
            post(move || {
                let seen = seen.clone();
                async move {
                    if seen.fetch_add(1, Ordering::SeqCst) < failures {
                        return (StatusCode::from_u16(status).unwrap(), Json(json!({})));
                    }
                    (StatusCode::OK, Json(json!({"rows_affected":1})))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (url, calls)
    }

    #[tokio::test]
    async fn writes_retry_429_and_5xx_with_a_limit_and_never_retry_a_refusal() {
        let client = Client::new();
        let body = Bytes::from_static(b"{}");
        let fast = Duration::from_millis(1);

        let (url, calls) = flaky(503, 2).await;
        let answer = write_with_retries(&client, &url, body.clone(), fast)
            .await
            .unwrap();
        assert_eq!(answer["rows_affected"], 1);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        let (url, calls) = flaky(429, usize::MAX).await;
        let error = write_with_retries(&client, &url, body.clone(), fast)
            .await
            .unwrap_err();
        assert!(matches!(error, PublicationError::Rejected(429)));
        assert_eq!(calls.load(Ordering::SeqCst), RETRIES + 1);

        let (url, calls) = flaky(400, usize::MAX).await;
        let error = write_with_retries(&client, &url, body, fast)
            .await
            .unwrap_err();
        assert!(matches!(error, PublicationError::Transport));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn identifier_validation_accepts_expected_patterns() {
        assert!(valid_name("gcp-us-central1", NAME_CHARS));
        assert!(valid_name("hn-pilot-qwen256-v1", NAME_CHARS));
        assert!(valid_name("test_namespace", NAME_CHARS));
        assert!(!valid_name("", NAME_CHARS));
        assert!(!valid_name("has space", NAME_CHARS));
        assert!(!valid_name(&"x".repeat(129), NAME_CHARS));

        assert!(valid_name("thread_id", FIELD_CHARS));
        assert!(valid_name("source_row_id", FIELD_CHARS));
        assert!(!valid_name("has-hyphen", FIELD_CHARS));
        assert!(!valid_name("", FIELD_CHARS));
    }
    #[test]
    fn incomplete_or_small_write_ack_cannot_publish_a_whole_document() {
        for body in [
            json!({}),
            json!({"rows_affected":1}),
            json!({"rows_affected":2,"rows_remaining":true}),
            json!({"rows_affected":2,"rows_upserted":1}),
        ] {
            assert!(validate_write_ack(&body, 2).is_err());
        }
        assert!(
            validate_write_ack(
                &json!({"rows_affected":4,"rows_upserted":2,"rows_remaining":false}),
                2
            )
            .is_ok()
        );
    }
}
