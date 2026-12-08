//! OpenAI embeddings: the Batch API for ingestion, the synchronous endpoint for questions.
//!
//! Ingestion uploads one JSONL file of embedding requests (one input per request, `custom_id` =
//! the caller's key), creates a batch, and later streams the output file line by line, so a
//! batch never has to fit in memory. Questions cannot wait for a batch and use `/embeddings`.
//! Spending limits are set on the OpenAI project or key, never here.
use reqwest::{Client, Response, header::HeaderValue, multipart, redirect::Policy};
use serde_json::{Value, json};
use std::time::Duration;
use thiserror::Error;

const OPENAI_URL: &str = "https://api.openai.com/v1";
/// Transient failures (transport, HTTP 408, 429 and 5xx) are retried this many times per call.
const RETRIES: usize = 5;
/// OpenAI accepts at most 50,000 inputs in one embeddings batch.
pub const MAX_BATCH_INPUTS: usize = 50_000;
/// One output line holds one vector; anything larger is not an embedding response.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Error responses are short JSON objects; read at most this much of one for the log.
const ERROR_BODY_BYTES: usize = 64 * 1024;
/// Longest OpenAI error message written to the log.
const ERROR_REASON_CHARS: usize = 500;

#[derive(Clone)]
pub struct EmbeddingConfig {
    pub model: String,
    pub dimensions: u32,
}
#[derive(Debug, Error)]
pub enum EmbeddingError {
    #[error("Embedding transport or bounded response failed")]
    Transport,
    #[error("Embedding configuration/input/response invalid; review required")]
    InvalidResponse,
    #[error("OpenAI returned HTTP {status}{hint}", status = .0, hint = match .0 {
        401 | 403 => ": check the OpenAI API key and its project permissions",
        429 => ": rate, quota or batch queue limit; check the project's usage limits",
        _ => "",
    })]
    Http(u64),
}
impl EmbeddingError {
    /// True for failures that the same request can recover from when it is sent again.
    fn transient(&self) -> bool {
        match self {
            Self::Transport => true,
            Self::Http(status) => matches!(status, 408 | 429) || (500..600).contains(status),
            Self::InvalidResponse => false,
        }
    }
}

/// Authenticated client with a fixed HTTPS base, no redirects and no inherited proxies.
#[derive(Clone)]
struct OpenAiHttp {
    client: Client,
    base: String,
    /// First retry delay; later retries double it.
    retry_min_delay: Duration,
}
impl OpenAiHttp {
    fn new(api_key: &str, timeout: Duration) -> Result<Self, EmbeddingError> {
        if api_key.trim().is_empty() {
            return Err(EmbeddingError::InvalidResponse);
        }
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", api_key.trim()))
            .map_err(|_| EmbeddingError::InvalidResponse)?;
        auth.set_sensitive(true);
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .default_headers(
                [(reqwest::header::AUTHORIZATION, auth)]
                    .into_iter()
                    .collect(),
            )
            .connect_timeout(Duration::from_secs(10))
            .timeout(timeout)
            .build()
            .map_err(|_| EmbeddingError::Transport)?;
        Ok(Self {
            client,
            base: OPENAI_URL.into(),
            retry_min_delay: Duration::from_secs(1),
        })
    }
    /// Send `request` until it succeeds, fails for good, or runs out of retries.
    async fn send(
        &self,
        what: &str,
        request: impl Fn(&Client, &str) -> reqwest::RequestBuilder,
        retry_transport: bool,
    ) -> Result<Response, EmbeddingError> {
        let mut delays = crate::backoff(self.retry_min_delay, RETRIES);
        loop {
            let (error, retry_after) = match request(&self.client, &self.base).send().await {
                Err(_) => (EmbeddingError::Transport, None),
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) => {
                    let status = response.status().as_u16();
                    let retry_after = crate::retry_after(&response);
                    // The status alone does not say why: log OpenAI's reason with it.
                    let body = bounded_response_bytes(response, ERROR_BODY_BYTES)
                        .await
                        .unwrap_or_default();
                    eprintln!(
                        "OpenAI {what}: HTTP {status}: {}",
                        openai_error_reason(&body)
                    );
                    (EmbeddingError::Http(status.into()), retry_after)
                }
            };
            if !error.transient() || matches!(error, EmbeddingError::Transport) && !retry_transport
            {
                return Err(error);
            }
            let Some(delay) = delays.next() else {
                return Err(error);
            };
            let delay = retry_after.unwrap_or(delay).min(Duration::from_secs(60));
            eprintln!(
                "OpenAI {what}: {error}; retry in {:.1}s",
                delay.as_secs_f64()
            );
            tokio::time::sleep(delay).await;
        }
    }
    async fn json(
        &self,
        what: &str,
        request: impl Fn(&Client, &str) -> reqwest::RequestBuilder,
    ) -> Result<Value, EmbeddingError> {
        let response = self.send(what, request, true).await?;
        bounded_json(response, 64 * 1024 * 1024).await
    }
}

/// Synchronous embeddings, for questions at search time.
pub struct OpenAiEmbeddings {
    http: OpenAiHttp,
    config: EmbeddingConfig,
}
impl OpenAiEmbeddings {
    /// No I/O at construction.
    pub fn new(api_key: &str, config: EmbeddingConfig) -> Result<Self, EmbeddingError> {
        Ok(Self {
            http: OpenAiHttp::new(api_key, Duration::from_secs(60))?,
            config,
        })
    }
    /// One vector per input, in input order. Transient failures are retried with backoff.
    pub async fn embed(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        if inputs.len() > 2048 || inputs.iter().any(|s| !valid_input(s)) {
            return Err(EmbeddingError::InvalidResponse);
        }
        let body = json!({
            "model": self.config.model,
            "input": inputs,
            "dimensions": self.config.dimensions,
            "encoding_format": "float",
        });
        let response = self
            .http
            .json("embeddings", |client, base| {
                client.post(format!("{base}/embeddings")).json(&body)
            })
            .await?;
        validate_embedding_response(&response, &self.config, inputs.len())
    }
}

/// One text to embed in a batch, identified by the caller's key.
pub struct BatchInput<'a> {
    pub custom_id: &'a str,
    pub text: &'a str,
}
/// Where a submitted batch stands.
#[derive(Debug, PartialEq, Eq)]
pub enum BatchState {
    /// Validating, running or finalizing.
    Pending,
    /// Completed, expired or cancelled: results are in these files. Inputs missing from both
    /// were not processed and should be submitted again.
    Finished {
        output_file_id: Option<String>,
        error_file_id: Option<String>,
    },
    /// The batch was rejected as a whole (for example the queue limit); nothing was embedded.
    Failed { code: String },
}
/// The result for one input of a finished batch.
#[derive(Debug, PartialEq)]
pub enum BatchOutcome {
    Vector(Vec<f32>),
    /// OpenAI refused this input (HTTP 4xx other than 429); sending it again cannot help.
    Refused(u16),
    /// A transient failure; submit the input again.
    Retry,
}
#[derive(Debug, PartialEq)]
pub struct BatchResult {
    pub custom_id: String,
    pub outcome: BatchOutcome,
}

/// The OpenAI Batch API for `/v1/embeddings`.
pub struct OpenAiBatches {
    http: OpenAiHttp,
    config: EmbeddingConfig,
}
impl OpenAiBatches {
    /// No I/O at construction. Uploads and downloads can be large, so the timeout is long.
    pub fn new(api_key: &str, config: EmbeddingConfig) -> Result<Self, EmbeddingError> {
        Ok(Self {
            http: OpenAiHttp::new(api_key, Duration::from_secs(600))?,
            config,
        })
    }
    pub fn config(&self) -> &EmbeddingConfig {
        &self.config
    }
    /// Upload one JSONL file with one request per input and create a 24-hour batch.
    /// Returns the OpenAI batch ID. Creation is not retried after a transport failure, because
    /// the batch may exist; the caller submits the inputs again later.
    pub async fn submit(&self, inputs: &[BatchInput<'_>]) -> Result<String, EmbeddingError> {
        if inputs.is_empty()
            || inputs.len() > MAX_BATCH_INPUTS
            || inputs
                .iter()
                .any(|input| !valid_input(input.text) || input.custom_id.is_empty())
        {
            return Err(EmbeddingError::InvalidResponse);
        }
        let file = batch_file(inputs, &self.config)?;
        let uploaded = self
            .http
            .json("batch file upload", |client, base| {
                let part = multipart::Part::bytes(file.clone())
                    .file_name("embeddings.jsonl")
                    .mime_str("application/jsonl")
                    .expect("static MIME type");
                client.post(format!("{base}/files")).multipart(
                    multipart::Form::new()
                        .text("purpose", "batch")
                        .part("file", part),
                )
            })
            .await?;
        let file_id = uploaded["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(EmbeddingError::InvalidResponse)?
            .to_owned();
        let body = json!({
            "input_file_id": file_id,
            "endpoint": "/v1/embeddings",
            "completion_window": "24h",
        });
        let response = self
            .http
            .send(
                "batch creation",
                |client, base| client.post(format!("{base}/batches")).json(&body),
                false,
            )
            .await?;
        let created = bounded_json(response, 1024 * 1024).await?;
        created["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .ok_or(EmbeddingError::InvalidResponse)
    }
    /// Read a batch's status.
    pub async fn state(&self, batch_id: &str) -> Result<BatchState, EmbeddingError> {
        if !valid_id(batch_id) {
            return Err(EmbeddingError::InvalidResponse);
        }
        let body = self
            .http
            .json("batch status", |client, base| {
                client.get(format!("{base}/batches/{batch_id}"))
            })
            .await?;
        batch_state(&body)
    }
    /// Stream one result file (`output_file_id` or `error_file_id`) line by line.
    pub async fn results(&self, file_id: &str) -> Result<BatchResults, EmbeddingError> {
        if !valid_id(file_id) {
            return Err(EmbeddingError::InvalidResponse);
        }
        let response = self
            .http
            .send(
                "batch results",
                |client, base| client.get(format!("{base}/files/{file_id}/content")),
                true,
            )
            .await?;
        Ok(BatchResults {
            response,
            buffer: Vec::new(),
            done: false,
            config: self.config.clone(),
        })
    }
}

/// Lines of one result file, read as they arrive.
pub struct BatchResults {
    response: Response,
    buffer: Vec<u8>,
    done: bool,
    config: EmbeddingConfig,
}
impl BatchResults {
    /// The next result, or None at the end of the file.
    pub async fn next(&mut self) -> Result<Option<BatchResult>, EmbeddingError> {
        loop {
            if let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                return parse_result_line(&line, &self.config).map(Some);
            }
            if self.done {
                if self.buffer.iter().all(u8::is_ascii_whitespace) {
                    return Ok(None);
                }
                let line = std::mem::take(&mut self.buffer);
                return parse_result_line(&line, &self.config).map(Some);
            }
            match self
                .response
                .chunk()
                .await
                .map_err(|_| EmbeddingError::Transport)?
            {
                Some(chunk) => {
                    if self.buffer.len() + chunk.len() > MAX_LINE_BYTES {
                        return Err(EmbeddingError::InvalidResponse);
                    }
                    self.buffer.extend_from_slice(&chunk);
                }
                None => self.done = true,
            }
        }
    }
}

fn valid_input(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 1024 * 1024 && !text.contains('\0')
}
/// OpenAI object IDs are short ASCII tokens such as `batch_abc123`; they are put in URL paths.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn batch_file(
    inputs: &[BatchInput<'_>],
    config: &EmbeddingConfig,
) -> Result<Vec<u8>, EmbeddingError> {
    let mut file = Vec::new();
    for input in inputs {
        serde_json::to_writer(
            &mut file,
            &json!({
                "custom_id": input.custom_id,
                "method": "POST",
                "url": "/v1/embeddings",
                "body": {
                    "model": config.model,
                    "input": input.text,
                    "dimensions": config.dimensions,
                    "encoding_format": "float",
                },
            }),
        )
        .map_err(|_| EmbeddingError::InvalidResponse)?;
        file.push(b'\n');
    }
    // OpenAI accepts batch input files of up to 200 MB.
    if file.len() > 200 * 1024 * 1024 {
        return Err(EmbeddingError::InvalidResponse);
    }
    Ok(file)
}

fn batch_state(body: &Value) -> Result<BatchState, EmbeddingError> {
    let file = |name: &str| {
        body[name]
            .as_str()
            .filter(|id| valid_id(id))
            .map(str::to_owned)
    };
    match body["status"].as_str() {
        Some("validating" | "in_progress" | "finalizing" | "cancelling") => Ok(BatchState::Pending),
        Some("completed" | "expired" | "cancelled") => Ok(BatchState::Finished {
            output_file_id: file("output_file_id"),
            error_file_id: file("error_file_id"),
        }),
        Some("failed") => Ok(BatchState::Failed {
            code: body["errors"]["data"][0]["code"]
                .as_str()
                .filter(|code| {
                    code.len() <= 80 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .unwrap_or("batch_failed")
                .to_owned(),
        }),
        _ => Err(EmbeddingError::InvalidResponse),
    }
}

fn parse_result_line(line: &[u8], config: &EmbeddingConfig) -> Result<BatchResult, EmbeddingError> {
    let row: Value = serde_json::from_slice(line).map_err(|_| EmbeddingError::InvalidResponse)?;
    let custom_id = row["custom_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(EmbeddingError::InvalidResponse)?
        .to_owned();
    let status = row["response"]["status_code"].as_u64();
    let outcome = match status {
        Some(200) if row["error"].is_null() => {
            let mut vectors = validate_embedding_response(&row["response"]["body"], config, 1)?;
            BatchOutcome::Vector(vectors.remove(0))
        }
        Some(status @ 400..=499) if status != 408 && status != 429 => {
            BatchOutcome::Refused(status as u16)
        }
        _ => BatchOutcome::Retry,
    };
    Ok(BatchResult { custom_id, outcome })
}

/// One log line from an OpenAI error body: `type/code: message` from its `error` object, the
/// start of the body when it is not that JSON, or `no error body`. Control characters are
/// replaced and the result is bounded, so a response cannot forge or flood log lines.
fn openai_error_reason(body: &[u8]) -> String {
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    let reason = match parsed.as_ref().map(|body| &body["error"]) {
        Some(error) if error.is_object() => {
            let field = |name: &str| error[name].as_str().filter(|value| !value.is_empty());
            let kind: Vec<&str> = [field("type"), field("code")]
                .into_iter()
                .flatten()
                .collect();
            let message = field("message").unwrap_or("no message");
            if kind.is_empty() {
                message.to_owned()
            } else {
                format!("{}: {message}", kind.join("/"))
            }
        }
        _ if body.iter().all(u8::is_ascii_whitespace) => "no error body".to_owned(),
        _ => String::from_utf8_lossy(body).into_owned(),
    };
    reason
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(ERROR_REASON_CHARS)
        .collect()
}

pub(crate) async fn bounded_json(
    response: reqwest::Response,
    limit: usize,
) -> Result<Value, EmbeddingError> {
    serde_json::from_slice(&bounded_response_bytes(response, limit).await?)
        .map_err(|_| EmbeddingError::InvalidResponse)
}
async fn bounded_response_bytes(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, EmbeddingError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| EmbeddingError::Transport)?
    {
        if bytes.len() + chunk.len() > limit {
            return Err(EmbeddingError::InvalidResponse);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
fn validate_embedding_response(
    body: &Value,
    config: &EmbeddingConfig,
    count: usize,
) -> Result<Vec<Vec<f32>>, EmbeddingError> {
    if body["model"]
        .as_str()
        .is_none_or(|model| !model.eq_ignore_ascii_case(&config.model))
    {
        return Err(EmbeddingError::InvalidResponse);
    }
    let data = body["data"]
        .as_array()
        .filter(|rows| rows.len() == count)
        .ok_or(EmbeddingError::InvalidResponse)?;
    let mut output = vec![None; count];
    for row in data {
        let index = row["index"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| *i < count)
            .ok_or(EmbeddingError::InvalidResponse)?;
        if output[index].is_some() {
            return Err(EmbeddingError::InvalidResponse);
        }
        let values = row["embedding"]
            .as_array()
            .filter(|v| v.len() == config.dimensions as usize)
            .ok_or(EmbeddingError::InvalidResponse)?;
        let vector = values
            .iter()
            .map(|v| {
                v.as_f64()
                    .map(|v| v as f32)
                    .filter(|v| v.is_finite())
                    .ok_or(EmbeddingError::InvalidResponse)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if vector.iter().all(|v| *v == 0.0) {
            return Err(EmbeddingError::InvalidResponse);
        }
        output[index] = Some(vector);
    }
    output
        .into_iter()
        .map(|v| v.ok_or(EmbeddingError::InvalidResponse))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::Path,
        http::StatusCode,
        routing::{get, post},
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    fn config() -> EmbeddingConfig {
        EmbeddingConfig {
            model: "text-embedding-3-small".into(),
            dimensions: 2,
        }
    }
    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        base
    }
    fn fast(mut http: OpenAiHttp, base: String) -> OpenAiHttp {
        http.base = base;
        http.retry_min_delay = Duration::from_millis(1);
        http
    }

    #[tokio::test]
    async fn questions_are_embedded_with_the_configured_model_and_dimensions() {
        let router = Router::new().route(
            "/embeddings",
            post(|Json(request): Json<Value>| async move {
                assert_eq!(request["model"], "text-embedding-3-small");
                assert_eq!(request["dimensions"], 2);
                assert_eq!(request["encoding_format"], "float");
                Json(json!({"model":"text-embedding-3-small","data":[{"index":0,"embedding":[1.0,0.5]}]}))
            }),
        );
        let mut client = OpenAiEmbeddings::new("key", config()).unwrap();
        client.http = fast(client.http, serve(router).await);
        assert_eq!(
            client.embed(&["question".to_owned()]).await.unwrap(),
            vec![vec![1.0, 0.5]]
        );
        assert!(OpenAiEmbeddings::new(" ", config()).is_err());
    }

    #[test]
    fn error_reasons_name_openai_type_code_and_message_on_one_bounded_line() {
        assert_eq!(
            openai_error_reason(
                br#"{"error":{"message":"Enqueued token limit reached","type":"invalid_request_error","code":"token_limit_exceeded"}}"#
            ),
            "invalid_request_error/token_limit_exceeded: Enqueued token limit reached"
        );
        assert_eq!(
            openai_error_reason(br#"{"error":{"message":"bad\ninput","code":null}}"#),
            "bad input"
        );
        assert_eq!(
            openai_error_reason(b"<html>Bad Gateway</html>"),
            "<html>Bad Gateway</html>"
        );
        assert_eq!(openai_error_reason(b""), "no error body");
        let long = format!(r#"{{"error":{{"message":"{}"}}}}"#, "x".repeat(2000));
        assert_eq!(
            openai_error_reason(long.as_bytes()).len(),
            ERROR_REASON_CHARS
        );
    }

    #[tokio::test]
    async fn transient_failures_are_retried_with_a_limit_and_other_failures_are_not() {
        async fn flaky(status: u16, failures: usize) -> (OpenAiEmbeddings, Arc<AtomicUsize>) {
            let calls = Arc::new(AtomicUsize::new(0));
            let seen = calls.clone();
            let router = Router::new().route(
                "/embeddings",
                post(move || {
                    let seen = seen.clone();
                    async move {
                        if seen.fetch_add(1, Ordering::SeqCst) < failures {
                            return (StatusCode::from_u16(status).unwrap(), Json(json!({})));
                        }
                        (
                            StatusCode::OK,
                            Json(json!({"model":"text-embedding-3-small","data":[{"index":0,"embedding":[1.0,0.5]}]})),
                        )
                    }
                }),
            );
            let mut client = OpenAiEmbeddings::new("key", config()).unwrap();
            client.http = fast(client.http, serve(router).await);
            (client, calls)
        }
        let input = ["question".to_owned()];
        let (client, calls) = flaky(503, 2).await;
        assert_eq!(client.embed(&input).await.unwrap(), vec![vec![1.0, 0.5]]);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        let (client, calls) = flaky(429, usize::MAX).await;
        let error = client.embed(&input).await.unwrap_err();
        assert!(error.to_string().starts_with("OpenAI returned HTTP 429"));
        assert_eq!(calls.load(Ordering::SeqCst), RETRIES + 1);

        let (client, calls) = flaky(400, usize::MAX).await;
        assert!(client.embed(&input).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_batch_is_uploaded_created_polled_and_streamed_back() {
        let uploads = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = uploads.clone();
        let router = Router::new()
            .route(
                "/files",
                post(move |body: axum::body::Bytes| {
                    let seen = seen.clone();
                    async move {
                        seen.lock().unwrap().push(String::from_utf8_lossy(&body).into_owned());
                        Json(json!({"id":"file-in"}))
                    }
                }),
            )
            .route(
                "/batches",
                post(|Json(request): Json<Value>| async move {
                    assert_eq!(request["input_file_id"], "file-in");
                    assert_eq!(request["endpoint"], "/v1/embeddings");
                    assert_eq!(request["completion_window"], "24h");
                    Json(json!({"id":"batch_1"}))
                }),
            )
            .route(
                "/batches/{id}",
                get(|Path(id): Path<String>| async move {
                    assert_eq!(id, "batch_1");
                    Json(json!({"status":"completed","output_file_id":"file-out","error_file_id":"file-err"}))
                }),
            )
            .route(
                "/files/{id}/content",
                get(|Path(id): Path<String>| async move {
                    match id.as_str() {
                        "file-out" => concat!(
                            r#"{"custom_id":"a","response":{"status_code":200,"body":{"model":"text-embedding-3-small","data":[{"index":0,"embedding":[1.0,0.5]}]}},"error":null}"#,
                            "\n",
                            r#"{"custom_id":"b","response":{"status_code":400,"body":{}},"error":null}"#,
                        ),
                        _ => r#"{"custom_id":"c","response":{"status_code":500,"body":{}},"error":null}"#,
                    }
                }),
            );
        let mut batches = OpenAiBatches::new("key", config()).unwrap();
        batches.http = fast(batches.http, serve(router).await);
        let id = batches
            .submit(&[
                BatchInput {
                    custom_id: "a",
                    text: "first",
                },
                BatchInput {
                    custom_id: "b",
                    text: "second",
                },
            ])
            .await
            .unwrap();
        assert_eq!(id, "batch_1");
        let upload = uploads.lock().unwrap().join("");
        assert!(upload.contains(r#""custom_id":"a""#) && upload.contains(r#""input":"second""#));
        assert!(
            upload.contains(r#""dimensions":2"#) && upload.contains(r#""url":"/v1/embeddings""#)
        );

        assert_eq!(
            batches.state("batch_1").await.unwrap(),
            BatchState::Finished {
                output_file_id: Some("file-out".into()),
                error_file_id: Some("file-err".into()),
            }
        );
        let mut output = batches.results("file-out").await.unwrap();
        assert_eq!(
            output.next().await.unwrap(),
            Some(BatchResult {
                custom_id: "a".into(),
                outcome: BatchOutcome::Vector(vec![1.0, 0.5])
            })
        );
        assert_eq!(
            output.next().await.unwrap(),
            Some(BatchResult {
                custom_id: "b".into(),
                outcome: BatchOutcome::Refused(400)
            })
        );
        assert_eq!(output.next().await.unwrap(), None);
        let mut errors = batches.results("file-err").await.unwrap();
        assert_eq!(
            errors.next().await.unwrap().unwrap().outcome,
            BatchOutcome::Retry
        );
        assert!(batches.state("../secrets").await.is_err());
    }

    #[test]
    fn batch_states_map_every_openai_status() {
        for status in ["validating", "in_progress", "finalizing", "cancelling"] {
            assert_eq!(
                batch_state(&json!({"status":status})).unwrap(),
                BatchState::Pending
            );
        }
        assert_eq!(
            batch_state(&json!({"status":"expired","output_file_id":"file-1"})).unwrap(),
            BatchState::Finished {
                output_file_id: Some("file-1".into()),
                error_file_id: None
            }
        );
        assert_eq!(
            batch_state(
                &json!({"status":"failed","errors":{"data":[{"code":"token_limit_exceeded"}]}})
            )
            .unwrap(),
            BatchState::Failed {
                code: "token_limit_exceeded".into()
            }
        );
        assert!(batch_state(&json!({"status":"unknown"})).is_err());
    }

    #[test]
    fn result_vectors_must_match_the_model_and_dimensions() {
        let config = config();
        let line = |model: &str, vector: Value| {
            json!({"custom_id":"k","response":{"status_code":200,"body":{"model":model,"data":[{"index":0,"embedding":vector}]}},"error":null})
                .to_string()
        };
        assert!(
            parse_result_line(
                line("text-embedding-3-small", json!([1, 0])).as_bytes(),
                &config
            )
            .is_ok()
        );
        assert!(
            parse_result_line(
                line("text-embedding-3-large", json!([1, 0])).as_bytes(),
                &config
            )
            .is_err()
        );
        assert!(
            parse_result_line(
                line("text-embedding-3-small", json!([1, 0, 0])).as_bytes(),
                &config
            )
            .is_err()
        );
        assert!(
            parse_result_line(
                line("text-embedding-3-small", json!([0, 0])).as_bytes(),
                &config
            )
            .is_err()
        );
        // 429 and 408 inside a batch are transient, other 4xx are final.
        let status = |code: u16| {
            json!({"custom_id":"k","response":{"status_code":code,"body":{}},"error":null})
                .to_string()
        };
        assert_eq!(
            parse_result_line(status(429).as_bytes(), &config)
                .unwrap()
                .outcome,
            BatchOutcome::Retry
        );
        assert_eq!(
            parse_result_line(status(413).as_bytes(), &config)
                .unwrap()
                .outcome,
            BatchOutcome::Refused(413)
        );
    }
}
