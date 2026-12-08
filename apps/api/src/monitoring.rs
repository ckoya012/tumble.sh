//! Builds an operator-only report about dependencies and recent application activity.
//! Dependency checks read metadata; they do not generate answers or embeddings.
//! Cached results avoid repeating the same checks on every monitoring request.

use crate::{AppState, access::bearer_token, error::AppError};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex as AsyncMutex;

#[derive(Clone)]
struct AnswerTarget {
    base: String,
    key: String,
    model: String,
}
#[derive(Clone)]
pub(crate) struct Monitor {
    token: Option<blake3::Hash>,
    http: reqwest::Client,
    answer: Option<AnswerTarget>,
    knowledge: tumble_knowledge::KnowledgeClient,
    cache: Arc<AsyncMutex<Option<(Instant, Value)>>>,
}
/// A small public status record; never a raw provider response.
#[derive(Clone, Serialize)]
struct Probe {
    state: &'static str,
    code: &'static str,
    elapsed_ms: f64,
    http_status: Option<u16>,
}
impl Probe {
    fn new(state: &'static str, code: &'static str) -> Self {
        Self {
            state,
            code,
            elapsed_ms: 0.0,
            http_status: None,
        }
    }
}
struct Wire {
    status: u16,
    body: Option<Value>,
    oversized: bool,
}
impl Monitor {
    pub fn new(llm: &tumble_provider::LlmClient, kb: &tumble_knowledge::KnowledgeClient) -> Self {
        let token = std::env::var("MONITORING_TOKEN")
            .ok()
            .filter(|t| t.len() >= 32 && t.len() <= 512)
            .map(|t| blake3::hash(t.as_bytes()));
        Self {
            token,
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(1))
                .timeout(Duration::from_secs(3))
                .build()
                .expect("valid probe client"),
            answer: llm
                .monitoring_target()
                .map(|(base, key, model)| AnswerTarget { base, key, model }),
            knowledge: kb.clone(),
            cache: Arc::new(AsyncMutex::new(None)),
        }
    }
    pub fn enabled(&self) -> bool {
        self.token.is_some()
    }
    /// Compares token hashes rather than retaining a plaintext monitoring token.
    pub fn authorized(&self, token: &str) -> bool {
        self.token
            .is_some_and(|expected| expected == blake3::hash(token.as_bytes()))
    }
    /// Reads a metadata response with time and size limits, without returning its raw body to the browser.
    async fn wire(&self, request: reqwest::RequestBuilder) -> Result<Wire, ()> {
        tokio::time::timeout(Duration::from_secs(3), async {
            let mut response = request.send().await.map_err(|_| ())?;
            let status = response.status().as_u16();
            // Bodies are never reflected into status or logs.
            if !response.status().is_success() {
                return Ok(Wire {
                    status,
                    body: None,
                    oversized: false,
                });
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
                if bytes.len() + chunk.len() > 1_048_576 {
                    return Ok(Wire {
                        status,
                        body: None,
                        oversized: true,
                    });
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(Wire {
                status,
                body: serde_json::from_slice(&bytes).ok(),
                oversized: false,
            })
        })
        .await
        .unwrap_or(Err(()))
    }
    /// Lists provider models with the answer key; never generates.
    async fn probe_answer(&self) -> Probe {
        let Some(target) = &self.answer else {
            return Probe::new("error", "provider_unconfigured");
        };
        let started = Instant::now();
        let request = self
            .http
            .get(format!("{}/models", target.base.trim_end_matches('/')))
            .bearer_auth(&target.key);
        let mut probe = match self.wire(request).await {
            Err(_) => Probe::new("error", "unreachable_or_timeout"),
            Ok(wire) => {
                let mut result = match wire.status {
                    200..=299 if wire.oversized => Probe::new("unknown", "metadata_too_large"),
                    200..=299 => {
                        match wire.body.as_ref().and_then(|body| body["data"].as_array()) {
                            Some(models)
                                if models
                                    .iter()
                                    .any(|m| m["id"].as_str() == Some(target.model.as_str())) =>
                            {
                                Probe::new("ok", "metadata_and_model_available")
                            }
                            Some(_) => {
                                Probe::new("unknown", "model_not_listed_generation_not_tested")
                            }
                            None => Probe::new("unknown", "metadata_unrecognized"),
                        }
                    }
                    401 | 403 => Probe::new("error", "authentication_rejected"),
                    404 | 405 => Probe::new("unknown", "metadata_endpoint_unsupported"),
                    429 => Probe::new("warning", "rate_limited"),
                    300..=399 => Probe::new("warning", "redirect_refused"),
                    _ => Probe::new("error", "service_rejected_probe"),
                };
                result.http_status = Some(wire.status);
                result
            }
        };
        probe.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        probe
    }
    async fn dependencies(&self, pool: &PgPool) -> Value {
        let mut cache = self.cache.lock().await;
        if let Some((at, value)) = &*cache
            && at.elapsed() < Duration::from_secs(60)
        {
            return value.clone();
        }
        let database = async {
            let now = Instant::now();
            let mut probe = match tokio::time::timeout(
                Duration::from_secs(2),
                sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(pool),
            )
            .await
            {
                Ok(Ok(1)) => Probe::new("ok", "query_available"),
                _ => Probe::new("error", "database_unavailable"),
            };
            probe.elapsed_ms = now.elapsed().as_secs_f64() * 1000.0;
            probe
        };
        let usage = async {
            match tokio::time::timeout(
                Duration::from_secs(2),
                tumble_provider::usage::report(
                    pool,
                    None,
                    None,
                    chrono::Utc::now() - chrono::Duration::hours(24),
                ),
            )
            .await
            {
                Ok(Ok(report)) => {
                    json!({"state":"ok","coverage":report.coverage,"totals":report.totals,"accounting_incomplete":report.accounting_incomplete,"costs_incomplete":report.costs_incomplete})
                }
                _ => json!({"state":"unavailable"}),
            }
        };
        let (database, answer, usage) = tokio::join!(database, self.probe_answer(), usage);
        let configured_search = match tokio::time::timeout(
            Duration::from_secs(2),
            self.knowledge.configured_search_status(),
        )
        .await
        {
            Ok(Some(true)) => Probe::new("ok", "configured_search_metadata_available"),
            Ok(Some(false)) | Err(_) => Probe::new("error", "configured_search_unavailable"),
            Ok(None) => Probe::new("disabled", "knowledge_search_unconfigured"),
        };
        let value = json!({"probes":{"database":database,"answer_provider":answer,"knowledge_search":configured_search},"usage_last_24h":usage});
        *cache = Some((Instant::now(), value.clone()));
        value
    }
    pub async fn report(&self, pool: &PgPool) -> Value {
        let cached=tokio::time::timeout(Duration::from_secs(7),self.dependencies(pool)).await.unwrap_or_else(|_|json!({"probes":{"monitor":{"state":"error","code":"probe_deadline_exceeded"}},"usage_last_24h":{"state":"unavailable"}}));
        let dependencies = cached["probes"].clone();
        let usage_summary = cached["usage_last_24h"].clone();
        let metrics = tumble_telemetry::snapshot();
        let mut alerts = Vec::new();
        if usage_summary["state"] == "unavailable" {
            alerts.push(json!({"component":"accounting","code":"accounting_summary_unavailable","severity":"warning"}));
        }
        for (name, probe) in dependencies.as_object().into_iter().flatten() {
            if matches!(probe["state"].as_str(), Some("error" | "warning")) {
                alerts
                    .push(json!({"component":name,"code":probe["code"],"severity":probe["state"]}));
            }
        }
        for component in tumble_telemetry::Component::ALL {
            let component = json!(component);
            let rows: Vec<&Value> = metrics["outcomes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["component"] == component)
                .collect();
            let successes: u64 = rows
                .iter()
                .filter(|r| r["outcome"] == "success")
                .filter_map(|r| r["recent_samples"].as_u64())
                .sum();
            let errors: u64 = rows
                .iter()
                .filter(|r| {
                    matches!(
                        r["outcome"].as_str(),
                        Some("error" | "timeout" | "rate_limited")
                    )
                })
                .filter_map(|r| r["recent_samples"].as_u64())
                .sum();
            if successes + errors >= 5 && errors >= 3 && errors * 5 >= successes + errors {
                alerts.push(json!({"component":component,"code":"recent_failures_elevated","severity":"warning"}));
            }
        }
        for stage in metrics["stages"].as_array().into_iter().flatten() {
            let threshold = match stage["stage"].as_str() {
                Some("answer_headers_to_first_delta") => 8000.0,
                Some("answer_provider_headers_attempt") => 5000.0,
                Some("retrieval_total") => 3000.0,
                _ => continue,
            };
            if stage["samples"].as_u64().unwrap_or(0) >= 5
                && stage["p95_ms"].as_f64().unwrap_or(0.0) > threshold
            {
                alerts.push(json!({"component":stage["stage"],"code":"recent_p95_slow","severity":"warning"}));
            }
        }
        let partial = dependencies
            .as_object()
            .is_some_and(|ps| ps.values().any(|p| p["state"] == "unknown"));
        json!({"status":if !alerts.is_empty(){"degraded"}else if partial{"partial"}else{"ok"},"observed_at":chrono::Utc::now(),"probes":"cached up to 60s; metadata/auth only, no generation or embedding calls","dependencies":dependencies,"signals":metrics,"usage_last_24h":usage_summary,"alerts":alerts})
    }
}

pub(crate) async fn get_monitoring(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if !state.monitoring.enabled() {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "Monitoring is disabled",
        ));
    }
    if !bearer_token(&headers).is_some_and(|token| state.monitoring.authorized(token)) {
        return Err(AppError::new(
            StatusCode::UNAUTHORIZED,
            "Monitoring authorization required",
        ));
    }
    let report = state.monitoring.report(&state.pool).await;
    let status = if report["status"] == "degraded" {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    };
    Ok((status, Json(report)).into_response())
}

#[cfg(test)]
#[path = "tests/monitoring.rs"]
mod tests;
