//! Public GitHub README validation and stable supplied-document records.
use crate::OpsResult;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use regex::Regex;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::{Digest as Sha1Digest, Sha1};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::LazyLock};

pub const TRENDING_URL: &str = "https://github.com/trending?since=daily";
#[derive(Clone, Serialize, Deserialize)]
pub struct TrendingRepository {
    pub repository: String,
    pub rank: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub snapshot_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_seen: Option<u64>,
}
static REPOSITORY_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^/?([A-Za-z0-9][A-Za-z0-9-]{0,38})/([A-Za-z0-9_.-]{1,100})/?$").unwrap()
});
/// Accept exactly owner/repository, never a URL, traversal or query string.
pub fn github_repository_name(value: &str) -> OpsResult<String> {
    let captures = REPOSITORY_NAME
        .captures(value)
        .ok_or("invalid_repository_name")?;
    if matches!(&captures[2], "." | "..") {
        return Err("invalid_repository_name".into());
    }
    Ok(format!("{}/{}", &captures[1], &captures[2]))
}
/// Fail closed when any Trending row lacks its expected repository heading.
pub fn parse_github_trending(html: &str) -> OpsResult<Vec<TrendingRepository>> {
    let document = Html::parse_document(html);
    let rows = Selector::parse("article.Box-row").unwrap();
    let heading = Selector::parse("h2 a[href]").unwrap();
    let mut repositories = Vec::new();
    let mut seen = HashSet::new();
    let mut count = 0;
    for row in document.select(&rows) {
        count += 1;
        if count > 100 {
            return Err("github_trending_layout_changed_or_empty".into());
        }
        let names: Vec<_> = row
            .select(&heading)
            .filter_map(|node| github_repository_name(node.value().attr("href")?).ok())
            .collect();
        if names.is_empty() {
            return Err("github_trending_layout_changed_or_empty".into());
        }
        for repository in names {
            if seen.insert(repository.to_ascii_lowercase()) {
                repositories.push(TrendingRepository {
                    repository,
                    rank: count,
                    snapshot_at: String::new(),
                    first_seen: None,
                });
            }
        }
    }
    if repositories.is_empty() {
        return Err("github_trending_layout_changed_or_empty".into());
    }
    Ok(repositories)
}
/// SHA-256 keys preserve the Python cache filenames and supplied-document IDs.
pub fn github_cache_key(repository: &str) -> String {
    hex::encode(Sha256::digest(repository.to_ascii_lowercase().as_bytes()))
}
/// Validate Git's blob envelope, not merely a hash of the README text.
pub fn matches_github_blob(data: &[u8], revision: &str) -> bool {
    let mut blob = format!("blob {}\0", data.len()).into_bytes();
    blob.extend_from_slice(data);
    let actual = match revision.len() {
        40 => hex::encode(Sha1::digest(&blob)),
        64 => hex::encode(Sha256::digest(&blob)),
        _ => return false,
    };
    actual.eq_ignore_ascii_case(revision)
}
/// UTC source observations use collection time; no publication date is invented.
pub fn github_iso(timestamp: u64) -> OpsResult<String> {
    let seconds = i64::try_from(timestamp).map_err(|_| "invalid_github_timestamp")?;
    Ok(DateTime::<Utc>::from_timestamp(seconds, 0)
        .ok_or("invalid_github_timestamp")?
        .to_rfc3339())
}
/// Verify size, UTF-8, Git hash and GitHub provenance before queuing supplied text.
pub fn github_readme_record(
    repository: &str,
    payload: &Value,
    first_seen: u64,
    snapshot_at: &str,
    // Position on the Trending page (1-100), or None for a README found another way, such as
    // the star backfill. Stored only in the source observation, never in chunk attributes.
    rank: Option<u32>,
    fetched_at: u64,
) -> OpsResult<Value> {
    let repository = github_repository_name(repository)?;
    if payload["encoding"] != "base64" || payload["type"] != "file" {
        return Err("unsupported_readme_response".into());
    }
    let sha = payload["sha"].as_str().ok_or("invalid_readme_revision")?;
    let size = payload["size"]
        .as_u64()
        .filter(|n| (1..=1_048_576).contains(n))
        .ok_or("readme_empty_or_too_large")?;
    let encoded = payload["content"]
        .as_str()
        .ok_or("readme_is_not_base64_utf8")?;
    let compact: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = STANDARD
        .decode(compact)
        .map_err(|_| "readme_is_not_base64_utf8")?;
    if bytes.len() as u64 != size {
        return Err("readme_size_mismatch_or_empty".into());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "readme_is_not_base64_utf8")?;
    if text.trim().is_empty() {
        return Err("readme_size_mismatch_or_empty".into());
    }
    if !matches_github_blob(&bytes, sha) {
        return Err("readme_content_hash_mismatch".into());
    }
    let path = payload["path"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.split('/').any(|p| p == ".."))
        .ok_or("invalid_readme_path")?;
    let readme_url = payload["html_url"].as_str().ok_or("invalid_readme_url")?;
    let url = reqwest::Url::parse(readme_url).map_err(|_| "invalid_readme_url")?;
    if readme_url.len() > 2048
        || url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url
            .path()
            .to_ascii_lowercase()
            .starts_with(&format!("/{repository}/blob/").to_ascii_lowercase())
    {
        return Err("invalid_readme_url".into());
    }
    let metadata = json!({"repository":repository,"readme_path":path,"readme_url":readme_url,"readme_sha":sha,"content_kind":"github_readme"});
    if serde_json::to_vec(&metadata)?.len() > 2048 {
        return Err("readme_metadata_too_large".into());
    }
    let key = hex::encode(Sha256::digest(
        format!("github_trending:{}", repository.to_ascii_lowercase()).as_bytes(),
    ));
    let id = u64::from_str_radix(&key[..15], 16)?;
    Ok(
        json!({"objectID":id.to_string(),"source":"github_trending","title":repository,"url":format!("https://github.com/{}",repository.to_ascii_lowercase()),"created_at":github_iso(first_seen)?,"created_at_i":first_seen,"published_at":null,"story_text":null,"points":null,"categories":[],"source_metadata":metadata,"source_observation":{"snapshot_at":snapshot_at,"trending_rank":rank,"readme_checked_at":github_iso(fetched_at)?},"document":{"text":text,"revision":sha,"fetched_at":fetched_at}}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trending_ignores_unrelated_links_and_rejects_partial_layout_changes() {
        let html = r#"<a href="/unrelated/link">outside</a><article class="Box-row"><h2><a href="/Example/Project">repo</a></h2></article>"#;
        let items = parse_github_trending(&format!("{html}{html}")).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].repository, "Example/Project");
        assert_eq!(items[0].rank, 1);
        assert!(
            parse_github_trending(&format!(
                "{html}<article class='Box-row'><h3>Changed</h3></article>"
            ))
            .is_err()
        );
        for value in [
            "//evil.example/repo",
            "owner/../other",
            "owner/repo?token=x",
            "owner/.",
        ] {
            assert!(github_repository_name(value).is_err());
        }
    }
    #[test]
    fn readme_contract_preserves_text_and_rejects_tampering() {
        // Git's independently known blob ID for "hello\n".
        let mut payload = json!({"type":"file","encoding":"base64","sha":"ce013625030ba8dba906f756967f9e9ca394464a","path":"README.md","html_url":"https://github.com/Example/Project/blob/main/README.md","size":6,"content":"aGVsbG8K"});
        let record = github_readme_record(
            "Example/Project",
            &payload,
            1,
            "2026-01-01T00:00:00Z",
            Some(1),
            2,
        )
        .unwrap();
        assert_eq!(record["document"]["text"], "hello\n");
        assert!(record["published_at"].is_null());
        assert!(record["points"].is_null());
        payload["sha"] = json!("b".repeat(40));
        assert!(
            github_readme_record("Example/Project", &payload, 1, "snapshot", Some(1), 2).is_err()
        );
    }
}
