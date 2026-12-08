//! Validated IDs, embedding identities and redacted persistence errors.
use crate::IngestionStateResult;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fmt;

/// Fail-closed domain failures; raw SQL errors can contain private source/configuration values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IngestionStateError {
    InvalidInput,
    Storage,
    TargetMismatch,
    TargetLimit,
    TargetPaused,
    LeaseBusy,
    LeaseLost,
    CursorConflict,
    StaleJob,
    Conflict,
    NotReady,
    Blocked,
}
impl fmt::Display for IngestionStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidInput => "Ingestion state: invalid bounded input",
            Self::Storage => "Ingestion state: database unavailable or stored data invalid",
            Self::TargetMismatch => {
                "Ingestion state: target identity or namespace ownership mismatch"
            }
            Self::TargetLimit => {
                "Ingestion state: document admission ceiling reached; cursor retained"
            }
            Self::TargetPaused => "Ingestion state: target paused for operator review",
            Self::LeaseBusy => "Ingestion state: another worker owns the target",
            Self::LeaseLost => "Ingestion state: worker lease expired or replaced",
            Self::CursorConflict => "Ingestion state: discovery checkpoint changed",
            Self::StaleJob => "Ingestion state: job claim expired or already completed",
            Self::Conflict => "Ingestion state: immutable content or unresolved operation conflict",
            Self::NotReady => "Ingestion state: publication inputs incomplete",
            Self::Blocked => "Ingestion state: document is blocked",
        })
    }
}
impl std::error::Error for IngestionStateError {}
impl From<sqlx::Error> for IngestionStateError {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

/// Namespaced source/target generation; never substitute a different namespace or model in place.
#[derive(Clone, PartialEq, Eq)]
pub struct TargetKey {
    pub(crate) kb_id: String,
    pub(crate) target_id: String,
}
impl TargetKey {
    pub fn new(
        kb_id: impl Into<String>,
        target_id: impl Into<String>,
    ) -> IngestionStateResult<Self> {
        let (kb_id, target_id) = (kb_id.into(), target_id.into());
        if kb_id == "general" || !code_name(&kb_id, 64) || !bounded_text(&target_id, 256) {
            return Err(IngestionStateError::InvalidInput);
        }
        Ok(Self { kb_id, target_id })
    }
    pub fn kb_id(&self) -> &str {
        &self.kb_id
    }
    pub fn target_id(&self) -> &str {
        &self.target_id
    }
}
/// Complete cache compatibility identity; no source-specific model defaults.
#[derive(Clone, PartialEq, Eq)]
pub struct EmbeddingSpace {
    model: String,
    provider: String,
    precision: String,
    pub(crate) dimensions: u32,
}
impl EmbeddingSpace {
    pub fn new(
        model: impl Into<String>,
        provider: impl Into<String>,
        precision: impl Into<String>,
        dimensions: u32,
    ) -> IngestionStateResult<Self> {
        let (model, provider, precision) = (model.into(), provider.into(), precision.into());
        if !bounded_text(&model, 256)
            || !bounded_text(&provider, 128)
            || !matches!(precision.as_str(), "bf16" | "fp16" | "fp32")
            || !(1..=65536).contains(&dimensions)
        {
            return Err(IngestionStateError::InvalidInput);
        }
        Ok(Self {
            model,
            provider,
            precision,
            dimensions,
        })
    }
    pub(crate) fn identity(&self) -> Value {
        json!({"model":self.model,"provider":self.provider,"precision":self.precision,"dimensions":self.dimensions})
    }
    /// Stable input identity includes exact text and full model/provider/precision/geometry.
    pub fn cache_key(&self, text: &str) -> String {
        content_digest(&json!([self.identity(), text]))
    }
}
/// Source date semantics are independent of source names and adapter protocols.
#[derive(Clone, Copy)]
pub enum TimestampBasis {
    SourceCreatedAt,
    PublishedAt,
    CollectedAt,
}
impl TimestampBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SourceCreatedAt => "source_created_at",
            Self::PublishedAt => "published_at",
            Self::CollectedAt => "collected_at",
        }
    }
}
/// Explicit immutable registration; callers translate their validated runtime config into this value.
#[derive(Clone)]
pub struct TargetDefinition {
    pub key: TargetKey,
    pub region: String,
    pub namespace: String,
    pub schema_version: String,
    pub embedding: EmbeddingSpace,
    pub max_documents: i64,
    pub timestamp_basis: TimestampBasis,
    /// Private acquisition/filter identity; changing it requires another target generation.
    pub source_identity: Value,
}
impl TargetDefinition {
    pub(crate) fn identity(&self) -> IngestionStateResult<Value> {
        for value in [&self.region, &self.namespace, &self.schema_version] {
            if !bounded_text(value, 128)
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Err(IngestionStateError::InvalidInput);
            }
        }
        if self.max_documents <= 0 {
            return Err(IngestionStateError::InvalidInput);
        }
        check_json_object(&self.source_identity, 65536)?;
        Ok(
            json!({"region":self.region,"namespace":self.namespace,"schema":self.schema_version,"embedding":self.embedding.identity(),"max_documents":self.max_documents,"timestamp_basis":self.timestamp_basis.as_str(),"source":self.source_identity}),
        )
    }
}
/// Issued only after registration matches durable namespace/model identity.
#[derive(Clone)]
pub struct TargetHandle {
    pub(crate) key: TargetKey,
    pub(crate) embedding: EmbeddingSpace,
}
impl TargetHandle {
    pub fn key(&self) -> &TargetKey {
        &self.key
    }
    pub fn embedding_space(&self) -> &EmbeddingSpace {
        &self.embedding
    }
}
pub(crate) fn bounded_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
pub(crate) fn code_name(value: &str, max: usize) -> bool {
    bounded_text(value, max)
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
pub(crate) fn check_json_object(value: &Value, max: usize) -> IngestionStateResult<usize> {
    fn postgres_strings(value: &Value) -> bool {
        match value {
            Value::String(text) => !text.contains('\0'),
            Value::Array(values) => values.iter().all(postgres_strings),
            Value::Object(values) => values
                .iter()
                .all(|(key, value)| !key.contains('\0') && postgres_strings(value)),
            _ => true,
        }
    }
    if !value.is_object() || !postgres_strings(value) {
        return Err(IngestionStateError::InvalidInput);
    }
    let size = serde_json::to_vec(value)
        .map_err(|_| IngestionStateError::InvalidInput)?
        .len();
    if size > max {
        return Err(IngestionStateError::InvalidInput);
    }
    Ok(size)
}
pub(crate) fn content_digest(value: &Value) -> String {
    // Canonical object ordering must survive JSONB round trips and serde feature changes.
    fn canonical(value: &Value) -> Value {
        match value {
            Value::Object(object) => {
                let mut entries: Vec<_> = object.iter().collect();
                entries.sort_by_key(|(key, _)| *key);
                Value::Object(
                    entries
                        .into_iter()
                        .map(|(key, value)| (key.clone(), canonical(value)))
                        .collect(),
                )
            }
            Value::Array(values) => Value::Array(values.iter().map(canonical).collect()),
            value => value.clone(),
        }
    }
    hex::encode(Sha256::digest(canonical(value).to_string().as_bytes()))
}
pub(crate) fn bounded_batch(size: usize) -> IngestionStateResult<()> {
    if size > 1000 {
        Err(IngestionStateError::InvalidInput)
    } else {
        Ok(())
    }
}
