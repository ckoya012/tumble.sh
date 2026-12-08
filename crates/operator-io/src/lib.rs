//! Private checkpoints, Unix-compatible lifetime locks and bounded HTTP boundaries.
//!
//! Shared utilities for CLI tools that manage local state files.
#![forbid(unsafe_code)]

use reqwest::{Client, Response};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

pub type OpsResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Read only allowlisted configuration without exporting secrets to the process environment.
pub fn operator_environment(root: &Path, allowed: &[&str]) -> OpsResult<HashMap<String, String>> {
    let mut config = HashMap::new();
    let path = root.join(".env");
    if path.exists() {
        for entry in dotenvy::from_path_iter(path).map_err(|_| "invalid_private_configuration")? {
            let (name, value) = entry.map_err(|_| "invalid_private_configuration")?;
            if allowed.contains(&name.as_str()) {
                config.insert(name, value);
            }
        }
    }
    for name in allowed {
        if let Ok(value) = std::env::var(name) {
            config.insert((*name).into(), value);
        }
    }
    Ok(config)
}

/// Look up one variable from the environment or `<root>/.env` (the environment wins), without
/// exporting anything. For settings such as the embedding model that config files name by variable.
pub fn operator_lookup(root: &Path) -> impl Fn(&str) -> Option<String> + '_ {
    move |name| operator_environment(root, &[name]).ok()?.remove(name)
}

/// Resolve operator paths against the explicit root, not the build machine.
pub fn operator_path(root: &Path, value: &Path) -> PathBuf {
    let joined = if value.is_absolute() {
        value.to_owned()
    } else {
        root.join(value)
    };
    let mut resolved = PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                resolved.pop();
            }
            component => {
                resolved.push(component);
                if let Ok(canonical) = resolved.canonicalize() {
                    resolved = canonical;
                }
            }
        }
    }
    resolved
}

/// Create a private directory; existing permissions are tightened, never widened.
pub fn private_directory(path: &Path) -> OpsResult<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Open private append output; no inherited umask is relied on for file permissions.
pub fn private_append(path: &Path) -> OpsResult<File> {
    private_directory(path.parent().ok_or("operator_path_missing_parent")?)?;
    let mut options = OpenOptions::new();
    options.create(true).append(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Publish a synced mode-0600 checkpoint atomically; failed writes clean up temporary files.
pub fn atomic_private_bytes(path: &Path, bytes: &[u8]) -> OpsResult<()> {
    let parent = path.parent().ok_or("operator_path_missing_parent")?;
    private_directory(parent)?;
    let mut output = tempfile::NamedTempFile::new_in(parent)?;
    output.write_all(bytes)?;
    output.as_file().sync_all()?;
    output
        .persist(path)
        .map_err(|_| "operator_checkpoint_replace_failed")?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

/// Atomically replace a private JSON checkpoint, compatible with existing Python files.
pub fn atomic_private_json(path: &Path, value: &impl Serialize) -> OpsResult<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    atomic_private_bytes(path, &bytes)
}

/// Missing checkpoints are distinct from unreadable or malformed checkpoints.
pub fn read_operator_json<T: DeserializeOwned>(path: &Path) -> OpsResult<Option<T>> {
    match fs::read(path) {
        Ok(raw) => Ok(Some(
            serde_json::from_slice(&raw).map_err(|_| "operator_state_invalid_json")?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("operator_state_unreadable".into()),
    }
}

/// Keep this file alive for the entire workflow; uses the same flock boundary as Python.
pub fn acquire_workflow_lock(directory: &Path) -> OpsResult<File> {
    let lock = private_append(&directory.join("workflow.lock"))?;
    lock.try_lock_exclusive()
        .map_err(|_| "workflow_already_running")?;
    Ok(lock)
}

/// Disable proxy inheritance and redirects before sending credentials.
pub fn operator_http_client(timeout: Duration) -> OpsResult<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .user_agent("Tumble-KnowledgeBot/1.0 (README retrieval for AI answers)")
        .build()
        .map_err(|_| "operator_http_configuration_failed")?)
}

/// Bound decoded HTTP bodies even when Content-Length is absent or false.
pub async fn bounded_response(mut response: Response, limit: usize) -> OpsResult<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "operator_http_body_failed")?
    {
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err("operator_http_response_too_large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Unix time in seconds, with errors instead of wrapping before the epoch.
pub fn operator_now() -> OpsResult<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}

use fs2::FileExt;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoints_remain_private_and_locks_exclude_duplicate_jobs() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("workflow");
        let lock = acquire_workflow_lock(&directory).unwrap();
        assert!(acquire_workflow_lock(&directory).is_err());
        let path = directory.join("status.json");
        atomic_private_json(&path, &serde_json::json!({"starts": 1})).unwrap();
        atomic_private_json(&path, &serde_json::json!({"starts": 2})).unwrap();
        assert_eq!(
            read_operator_json::<serde_json::Value>(&path)
                .unwrap()
                .unwrap()["starts"],
            2
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        drop(lock);
        assert!(acquire_workflow_lock(&directory).is_ok());
    }
}
