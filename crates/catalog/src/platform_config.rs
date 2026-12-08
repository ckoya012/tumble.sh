//! Private runtime knowledge-platform configuration; public projections never serialize this file.
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fmt, path::Path};

/// Bounded, redacted failures: configuration values and parser excerpts never reach logs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformConfigError {
    Unreadable,
    TooLarge,
    InvalidJson,
    UnsupportedVersion,
    InvalidServices,
    InvalidSource,
    DuplicateSource,
    InvalidEmbedding,
    MissingEmbeddingModel,
    InvalidPolicy,
    InvalidAdapter,
}
impl fmt::Display for PlatformConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unreadable => "Knowledge platform configuration: file unreadable",
            Self::TooLarge => "Knowledge platform configuration: file exceeds 1MiB",
            Self::InvalidJson => "Knowledge platform configuration: invalid JSON or unknown fields",
            Self::UnsupportedVersion => "Knowledge platform configuration: unsupported version",
            Self::InvalidServices => "Knowledge platform configuration: invalid service settings",
            Self::InvalidSource => "Knowledge platform configuration: invalid source settings",
            Self::DuplicateSource => {
                "Knowledge platform configuration: duplicate source or namespace"
            }
            Self::InvalidEmbedding => {
                "Knowledge platform configuration: invalid embedding settings"
            }
            Self::MissingEmbeddingModel => {
                "Knowledge platform configuration: the embedding model variable named by model_env is unset or invalid"
            }
            Self::InvalidPolicy => "Knowledge platform configuration: invalid ingestion policy",
            Self::InvalidAdapter => {
                "Knowledge platform configuration: invalid ingestion adapter settings"
            }
        })
    }
}
impl std::error::Error for PlatformConfigError {}

/// Validated configuration is read at startup, not hot-reloaded during a job.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnowledgePlatformConfig {
    pub version: u32,
    pub services: PlatformServices,
    pub knowledge_bases: Vec<PlatformKnowledgeBase>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformServices {
    pub turbopuffer: TurbopufferSettings,
    pub openai: OpenAiSettings,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurbopufferSettings {
    pub region: String,
    pub api_key_env: String,
}
/// OpenAI embeddings: the Batch API for ingestion, the synchronous endpoint for questions.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenAiSettings {
    pub api_key_env: String,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformKnowledgeBase {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub namespace: String,
    pub embedding: EmbeddingSettings,
    pub ingestion: IngestionAdapter,
    pub discovery: DiscoverySettings,
    /// Optional; an omitted policy admits documents without a lifetime limit.
    #[serde(default)]
    pub policy: IngestionPolicy,
}
/// OpenAI embedding model and size. Give the model either literally (`model`) or as the name of
/// an environment variable that holds it (`model_env`); it is resolved when the file is loaded.
/// `provider` and `precision` are fixed for OpenAI and are part of the target identity, the row
/// attributes and the search filters.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddingSettings {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    model_env: Option<String>,
    pub dimensions: u32,
    #[serde(skip, default = "openai_provider")]
    pub provider: String,
    #[serde(skip, default = "openai_precision")]
    pub precision: String,
}
/// Embedding provider recorded in target identities and row attributes.
pub const EMBEDDING_PROVIDER: &str = "openai";
/// OpenAI returns float32 vectors.
pub const EMBEDDING_PRECISION: &str = "fp32";
fn openai_provider() -> String {
    EMBEDDING_PROVIDER.into()
}
fn openai_precision() -> String {
    EMBEDDING_PRECISION.into()
}
impl EmbeddingSettings {
    /// An OpenAI model given literally, for callers that build settings in code.
    pub fn new(model: impl Into<String>, dimensions: u32) -> Self {
        Self {
            model: model.into(),
            model_env: None,
            dimensions,
            provider: openai_provider(),
            precision: openai_precision(),
        }
    }
    /// The environment variable that names the model, when the model is not given literally.
    pub fn model_env(&self) -> Option<&str> {
        self.model_env.as_deref()
    }
}
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestionPolicy {
    /// Lifetime admission limit. Omit it to admit documents without a limit.
    #[serde(default)]
    pub max_documents: Option<u64>,
    /// Accepted and ignored so configs written before budgets were removed still load.
    #[serde(default, rename = "budget_id")]
    _removed_budget_id: serde::de::IgnoredAny,
}
impl IngestionPolicy {
    /// The stored admission limit; an omitted limit resolves to the largest PostgreSQL bigint.
    pub fn admission_limit(&self) -> i64 {
        self.max_documents
            .map_or(i64::MAX, |limit| i64::try_from(limit).unwrap_or(i64::MAX))
    }
}
/// Adapter dispatch is by acquisition protocol, never by knowledge-base ID.
#[derive(Clone, Deserialize, Serialize)]
#[serde(
    tag = "adapter",
    content = "options",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum IngestionAdapter {
    HnFirebase(HnAdapterOptions),
    GithubTrending(GithubAdapterOptions),
    Jsonl(JsonlAdapterOptions),
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HnAdapterOptions {
    pub min_score: u64,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GithubAdapterOptions {
    pub max_repositories: u32,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JsonlAdapterOptions {
    pub path: String,
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceTimestamp {
    SourceCreatedAt,
    PublishedAt,
    CollectedAt,
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryRanking {
    SourceScore,
    SourceCreatedAt,
    PublishedAt,
    CollectedAt,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoverySettings {
    pub timestamp: SourceTimestamp,
    pub rank: DiscoveryRanking,
}

fn bounded_label(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
fn env_reference(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_uppercase() || i > 0 && b.is_ascii_digit())
}
fn target_name(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
/// Reads one environment variable; `model_env` is resolved through it.
pub type EnvLookup<'a> = &'a dyn Fn(&str) -> Option<String>;
/// The process environment, for servers that load `.env` into it at startup.
pub fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}
impl KnowledgePlatformConfig {
    /// Read at most 1MiB; reject malformed private data without echoing its contents.
    /// `model_env` is resolved from the process environment.
    pub fn from_file(path: &Path) -> Result<Self, PlatformConfigError> {
        Self::from_file_with_env(path, &process_env)
    }
    /// Like `from_file`, resolving `model_env` through `env` (for example the operator `.env`).
    pub fn from_file_with_env(path: &Path, env: EnvLookup) -> Result<Self, PlatformConfigError> {
        use std::io::Read;
        let file = std::fs::File::open(path).map_err(|_| PlatformConfigError::Unreadable)?;
        let mut bytes = Vec::new();
        file.take(1_048_577)
            .read_to_end(&mut bytes)
            .map_err(|_| PlatformConfigError::Unreadable)?;
        Self::parse_config_with_env(&bytes, env)
    }
    /// Validate all sources, resolving `model_env` from the process environment.
    pub fn parse_config(bytes: &[u8]) -> Result<Self, PlatformConfigError> {
        Self::parse_config_with_env(bytes, &process_env)
    }
    /// Validate all sources, including disabled ones, before accepting any of the file.
    pub fn parse_config_with_env(
        bytes: &[u8],
        env: EnvLookup,
    ) -> Result<Self, PlatformConfigError> {
        use PlatformConfigError::*;
        if bytes.len() > 1_048_576 {
            return Err(TooLarge);
        }
        let mut config: Self = serde_json::from_slice(bytes).map_err(|_| InvalidJson)?;
        for kb in &mut config.knowledge_bases {
            match (&kb.embedding.model_env, kb.embedding.model.is_empty()) {
                (Some(name), true) => {
                    if !env_reference(name) {
                        return Err(InvalidEmbedding);
                    }
                    kb.embedding.model = env(name)
                        .map(|model| model.trim().to_owned())
                        .filter(|model| bounded_label(model, 256))
                        .ok_or(MissingEmbeddingModel)?;
                }
                (None, false) => {}
                // Exactly one of `model` and `model_env`.
                _ => return Err(InvalidEmbedding),
            }
        }
        if config.version != 1 {
            return Err(UnsupportedVersion);
        }
        if !target_name(&config.services.turbopuffer.region, 64)
            || !env_reference(&config.services.turbopuffer.api_key_env)
            || !env_reference(&config.services.openai.api_key_env)
        {
            return Err(InvalidServices);
        }
        if config.knowledge_bases.len() > 32 {
            return Err(InvalidSource);
        }
        let mut ids = HashSet::new();
        let mut namespaces = HashSet::new();
        for kb in &config.knowledge_bases {
            if kb.id == "general"
                || !super::valid_id(&kb.id)
                || !bounded_label(&kb.name, 120)
                || !bounded_label(&kb.description, 1000)
                || !target_name(&kb.namespace, 128)
            {
                return Err(InvalidSource);
            }
            if !ids.insert(&kb.id) || !namespaces.insert(&kb.namespace) {
                return Err(DuplicateSource);
            }
            if !bounded_label(&kb.embedding.model, 256)
                || !(1..=3072).contains(&kb.embedding.dimensions)
            {
                return Err(InvalidEmbedding);
            }
            if kb
                .policy
                .max_documents
                .is_some_and(|limit| limit == 0 || limit > i64::MAX as u64)
            {
                return Err(InvalidPolicy);
            }
            match &kb.ingestion {
                IngestionAdapter::GithubTrending(options)
                    if !(1..=100).contains(&options.max_repositories) =>
                {
                    return Err(InvalidAdapter);
                }
                IngestionAdapter::HnFirebase(options) if options.min_score > i64::MAX as u64 => {
                    return Err(InvalidAdapter);
                }
                IngestionAdapter::Jsonl(options) if !bounded_label(&options.path, 4096) => {
                    return Err(InvalidAdapter);
                }
                _ => {}
            }
        }
        Ok(config)
    }
}

#[cfg(test)]
#[path = "tests/platform_config.rs"]
mod tests;
