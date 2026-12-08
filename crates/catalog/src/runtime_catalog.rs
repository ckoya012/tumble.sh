//! Runtime operational configuration with a credential-free public catalog projection.
use crate::{Definition, KnowledgePlatformConfig, PlatformConfigError};
use serde::Serialize;
use std::{path::Path, sync::OnceLock};

/// Public names are separate from private namespace, model, adapter and policy settings.
#[derive(Clone, Debug, Serialize)]
pub struct CatalogSource {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
}
/// Own one immutable configuration snapshot for the lifetime of a server or operator.
#[derive(Clone)]
pub struct KnowledgeCatalog {
    definitions: Vec<Definition>,
    platform: Option<KnowledgePlatformConfig>,
}
impl KnowledgeCatalog {
    /// None loads public display metadata only; search still requires operational configuration.
    pub fn load_catalog(path: Option<&Path>) -> Result<Self, PlatformConfigError> {
        Self::load_catalog_with_env(path, &crate::process_env)
    }
    /// Like `load_catalog`, resolving the embedding model's `model_env` through `env`.
    pub fn load_catalog_with_env(
        path: Option<&Path>,
        env: crate::EnvLookup,
    ) -> Result<Self, PlatformConfigError> {
        match path {
            None => Ok(Self {
                definitions: crate::parse(include_str!("../../../config/knowledge-bases.json"))
                    .expect("checked-in display catalog"),
                platform: None,
            }),
            Some(path) => Ok(Self::from_platform(
                KnowledgePlatformConfig::from_file_with_env(path, env)?,
            )),
        }
    }
    fn from_platform(platform: KnowledgePlatformConfig) -> Self {
        let definitions = platform
            .knowledge_bases
            .iter()
            .map(|kb| Definition {
                id: kb.id.clone(),
                name: kb.name.clone(),
                description: kb.description.clone(),
                enabled_by_default: kb.enabled,
            })
            .collect();
        Self {
            definitions,
            platform: Some(platform),
        }
    }
    /// Display definitions support saved-selection and source-picker callers.
    pub fn definitions(&self) -> &[Definition] {
        &self.definitions
    }
    /// Private operational settings never implement Serialize or Debug.
    pub fn platform_config(&self) -> Option<&KnowledgePlatformConfig> {
        self.platform.as_ref()
    }
    /// Return only explicitly approved public metadata; readiness is computed by the API.
    pub fn public_sources(&self) -> Vec<CatalogSource> {
        self.definitions
            .iter()
            .map(|d| CatalogSource {
                id: d.id.clone(),
                name: d.name.clone(),
                description: d.description.clone(),
                enabled: d.enabled_by_default,
            })
            .collect()
    }
}
static RUNTIME_CATALOG: OnceLock<Result<KnowledgeCatalog, PlatformConfigError>> = OnceLock::new();
/// Load KB_CONFIG_PATH once; invalid explicitly selected files fail startup, never fall back.
/// An empty value counts as unset, so Compose can pass `${KB_CONFIG_PATH:-}` before search is configured.
pub fn runtime_catalog() -> Result<&'static KnowledgeCatalog, PlatformConfigError> {
    let result = RUNTIME_CATALOG.get_or_init(|| {
        let path = std::env::var_os("KB_CONFIG_PATH").filter(|path| !path.is_empty());
        KnowledgeCatalog::load_catalog(path.as_deref().map(Path::new))
    });
    result.as_ref().map_err(|error| *error)
}
