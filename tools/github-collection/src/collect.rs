//! Durable daily GitHub discovery, conditional README cache and publication replay.
use crate::{OpsResult, download::GithubDownloader, publish::publish_github_pending, records::*};
use clap::Args;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};
use tumble_catalog::{IngestionAdapter, SourceTimestamp};
use tumble_ingestion_adapters::PublicationLayout;
use tumble_ingestion_session::PreparedIngestion;
use tumble_operator_io::*;

static CACHE_FILE_PATTERN: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"^[a-f0-9]{64}\.json$").unwrap());

const KEYS: &[&str] = &["GITHUB_TOKEN", "GITHUB_TRENDING_DIR"];
#[derive(Args)]
pub struct GithubArgs {
    #[arg(long, conflicts_with = "publish_only")]
    discover_only: bool,
    #[arg(long)]
    publish_only: bool,
    #[arg(long, default_value = "github_trending")]
    kb: String,
    /// Existing, approved PostgreSQL generation; never implicitly creates a target.
    #[arg(long)]
    target_id: String,
    /// Required for publication; discovery-only never calls embedding/vector services.
    #[arg(long)]
    execute: bool,
    #[arg(long,default_value_t=25,value_parser=clap::value_parser!(u32).range(1..=100))]
    max_repos: u32,
    #[arg(long)]
    directory: Option<PathBuf>,
    /// How missing vectors are embedded: `batch` (OpenAI Batch API, the default) or `sync`
    /// (synchronous endpoint, published in the same run).
    #[arg(long, value_enum, default_value_t = crate::publish::Embeddings::Batch)]
    embeddings: crate::publish::Embeddings,
}
impl GithubArgs {
    #[cfg(test)]
    pub(crate) fn embeddings(&self) -> crate::publish::Embeddings {
        self.embeddings
    }
    fn publishes(&self) -> OpsResult<bool> {
        if !self.discover_only && !self.execute {
            return Err("github_publication_requires_execute_no_work_started".into());
        }
        Ok(!self.discover_only)
    }
}
fn export_github_pending(directory: &Path, stamp: &str) -> OpsResult<Option<PathBuf>> {
    let index = directory.join("cache-pending.json");
    let names = read_operator_json::<Vec<String>>(&index)?.unwrap_or_default();
    let mut pending = Vec::new();
    let mut bytes = Vec::new();
    for name in names {
        if !CACHE_FILE_PATTERN.is_match(&name) {
            return Err("invalid_pending_cache_index".into());
        }
        let path = directory.join("readmes").join(name);
        let saved = read_operator_json::<Value>(&path)?.unwrap_or(json!({}));
        if saved["pending"] == true {
            serde_json::to_writer(&mut bytes, &saved["record"])?;
            bytes.push(b'\n');
            pending.push((path, saved));
        }
    }
    if pending.is_empty() {
        atomic_private_json(&index, &Vec::<String>::new())?;
        return Ok(None);
    }
    let path = directory.join("pending").join(format!("{stamp}.jsonl"));
    atomic_private_bytes(&path, &bytes)?;
    for (cache, mut saved) in pending {
        saved["pending"] = json!(false);
        atomic_private_json(&cache, &saved)?;
    }
    atomic_private_json(&index, &Vec::<String>::new())?;
    Ok(Some(path))
}
/// Collect only the configured GitHub acquisition protocol; publication never falls back to legacy services.
pub async fn run_github_collection(
    root: &Path,
    kb_config: Option<&Path>,
    args: GithubArgs,
) -> OpsResult<()> {
    let publishes = args.publishes()?;
    let path = kb_config.ok_or("github_requires_kb_config_no_legacy_fallback")?;
    let prepared = PreparedIngestion::from_file_with_env(
        path,
        &args.kb,
        &args.target_id,
        "supplied_chunks_v1",
        PublicationLayout::Normalized,
        &operator_lookup(root),
    )?;
    let maximum = match &prepared.kb.ingestion {
        IngestionAdapter::GithubTrending(settings) => settings.max_repositories,
        _ => return Err("github_requires_github_trending_adapter".into()),
    };
    if !matches!(
        prepared.kb.discovery.timestamp,
        SourceTimestamp::CollectedAt
    ) {
        return Err("github_readmes_require_collected_at_timestamp_basis".into());
    }
    let mut allowed = KEYS.to_vec();
    allowed.extend([
        "DATABASE_URL",
        &prepared.services.openai.api_key_env,
        &prepared.services.turbopuffer.api_key_env,
    ]);
    allowed.extend(crate::publish::EMBEDDING_KEYS);
    let config = operator_environment(root, &allowed)?;
    let directory = operator_path(
        root,
        &args.directory.clone().unwrap_or_else(|| {
            config
                .get("GITHUB_TRENDING_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("tmp/github-postgres"))
        }),
    );
    let identity = json!({"backend":"postgres_openai_batch_turbopuffer","kb":prepared.kb.id,"target_id":args.target_id,
        "region":prepared.services.turbopuffer.region,"namespace":prepared.kb.namespace,
        "schema":"normalized_documents_v1","normalizer":"github_readme_chunks_v1",
        "model":prepared.kb.embedding.model,"provider":prepared.kb.embedding.provider,"precision":prepared.kb.embedding.precision,"dimensions":prepared.kb.embedding.dimensions,
        "max_documents":prepared.kb.policy.max_documents,
        "acquisition":serde_json::to_value(&prepared.kb.ingestion)?,"timestamp_basis":"collected_at"});
    let _lock = acquire_workflow_lock(&directory)?;
    if read_operator_json::<Value>(&directory.join("identity.json"))?.is_some_and(|mut saved| {
        // Identities saved before budgets were removed still name one.
        if let Some(saved) = saved.as_object_mut() {
            saved.remove("budget_id");
        }
        saved != identity
    }) {
        return Err("github_ingestion_target_changed_use_a_separate_directory".into());
    }
    atomic_private_json(&directory.join("identity.json"), &identity)?;
    let stamp = || chrono::Utc::now().format("%Y%m%dT%H%M%S%fZ").to_string();
    export_github_pending(&directory, &format!("{}-recovered", stamp()))?;
    if args.publish_only {
        return publish_github_pending(&directory, prepared, &config, args.embeddings).await;
    }
    let downloader = GithubDownloader {
        client: operator_http_client(Duration::from_secs(20))?,
        token: config.get("GITHUB_TOKEN").cloned().unwrap_or_default(),
    };
    let (_, _, html) = downloader.download(TRENDING_URL, "").await?;
    let mut repositories = parse_github_trending(
        std::str::from_utf8(&html).map_err(|_| "invalid_github_trending_utf8")?,
    )?;
    repositories.truncate(args.max_repos.min(maximum) as usize);
    let now = operator_now()?;
    let captured = github_iso(now)?;
    let stamp = stamp();
    atomic_private_json(
        &directory.join("snapshots").join(format!("{stamp}.json")),
        &json!({"snapshot_at":captured,"repositories":repositories}),
    )?;
    let old = read_operator_json::<Vec<TrendingRepository>>(&directory.join("fetch-pending.json"))?
        .unwrap_or_default();
    for item in &mut repositories {
        item.snapshot_at = captured.clone();
        item.first_seen = Some(
            old.iter()
                .find(|prior| prior.repository.eq_ignore_ascii_case(&item.repository))
                .and_then(|prior| prior.first_seen)
                .unwrap_or(now),
        );
    }
    let names: HashSet<_> = repositories
        .iter()
        .map(|r| r.repository.to_ascii_lowercase())
        .collect();
    let mut pending = repositories.clone();
    pending.extend(
        old.into_iter()
            .filter(|row| !names.contains(&row.repository.to_ascii_lowercase())),
    );
    if pending.len() > 1000 {
        return Err("github_fetch_backlog_requires_attention".into());
    }
    let queue = directory.join("fetch-pending.json");
    atomic_private_json(&queue, &pending)?;
    let mut failed = false;
    for item in pending.clone().into_iter().take(100) {
        match downloader.collect_readme(&directory, &item).await {
            Ok(()) => {}
            Err(error) => {
                let code = error.to_string();
                // Repository names are validated before interpolation; never emit payloads.
                eprintln!("GitHub README collection: {code}");
                if !matches!(
                    code.as_str(),
                    "readme_not_found" | "repository_is_not_public"
                ) {
                    failed = true;
                    if matches!(
                        code.as_str(),
                        "github_rate_limited_try_later" | "github_http_401" | "github_http_403"
                    ) {
                        break;
                    }
                    continue;
                }
            }
        }
        pending.retain(|row| !row.repository.eq_ignore_ascii_case(&item.repository));
        atomic_private_json(&queue, &pending)?;
    }
    let batch = export_github_pending(&directory, &stamp)?;
    println!(
        "Observed {} trending repositories; batch queued: {}",
        repositories.len(),
        batch.is_some()
    );
    if publishes {
        publish_github_pending(&directory, prepared, &config, args.embeddings).await?;
    }
    if failed {
        return Err("github_fetch_backlog_retained".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn cache_export_is_recoverable_and_rejects_index_traversal() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path();
        let name = format!("{}.json", "a".repeat(64));
        let path = directory.join("readmes").join(&name);
        atomic_private_json(&directory.join("cache-pending.json"), &vec![&name]).unwrap();
        atomic_private_json(
            &path,
            &json!({"pending":true,"record":{"objectID":"1","document":{"text":"hello"}}}),
        )
        .unwrap();
        let batch = export_github_pending(directory, "first").unwrap().unwrap();
        let record: Value = serde_json::from_slice(&fs::read(&batch).unwrap()).unwrap();
        assert_eq!(record["objectID"], "1");
        assert_eq!(
            read_operator_json::<Value>(&path).unwrap().unwrap()["pending"],
            false
        );
        assert!(
            export_github_pending(directory, "second")
                .unwrap()
                .is_none()
        );
        atomic_private_json(&directory.join("cache-pending.json"), &vec!["../secret"]).unwrap();
        assert!(export_github_pending(directory, "third").is_err());
        assert!(batch.exists());
    }
}
