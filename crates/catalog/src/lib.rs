//! Shared, credential-free knowledge-base definitions.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
mod platform_config;
mod runtime_catalog;
pub use platform_config::*;
pub use runtime_catalog::{CatalogSource, KnowledgeCatalog, runtime_catalog};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default = "default_enabled")]
    pub enabled_by_default: bool,
}

pub fn parse(json: &str) -> Result<Vec<Definition>, String> {
    let definitions: Vec<Definition> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if definitions.is_empty() || definitions.len() > 32 {
        return Err("Catalog must contain between 1 and 32 sources".into());
    }
    let mut ids = HashSet::new();
    for d in &definitions {
        if d.id == "general"
            || !valid_id(&d.id)
            || !ids.insert(&d.id)
            || d.name.trim().is_empty()
            || d.description.trim().is_empty()
        {
            return Err(format!("Invalid or duplicate catalog source: {}", d.id));
        }
    }
    Ok(definitions)
}

pub fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub fn definitions() -> &'static [Definition] {
    runtime_catalog()
        .expect("Knowledge catalog must be validated at startup")
        .definitions()
}

pub fn find(id: &str) -> Option<&'static Definition> {
    definitions().iter().find(|d| d.id == id)
}

fn default_enabled() -> bool {
    true
}

#[cfg(test)]
#[path = "tests/lib.rs"]
mod tests;
