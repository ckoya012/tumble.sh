//! GitHub-only HTTP boundary and conditional public README collection.
use crate::{OpsResult, records::*};
use reqwest::Client;
use serde_json::{Value, json};
use std::{path::Path, sync::LazyLock, time::Duration};
use tumble_operator_io::{
    atomic_private_json, bounded_response, operator_http_client, operator_now, read_operator_json,
};
static API_PATH: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^/repos/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(?:/readme)?$").unwrap()
});
pub struct GithubDownloader {
    pub(crate) client: Client,
    pub(crate) token: String,
}

impl GithubDownloader {
    pub fn new(token: &str, timeout: Duration) -> OpsResult<Self> {
        Ok(Self {
            client: operator_http_client(timeout)?,
            token: token.to_owned(),
        })
    }
}
impl GithubDownloader {
    // Build the fully authorized request only after enforcing the endpoint allowlist.
    fn prepare_github_request(&self, url: &str, etag: &str) -> OpsResult<(reqwest::Request, bool)> {
        let parsed = reqwest::Url::parse(url).map_err(|_| "unexpected_github_endpoint")?;
        let api = parsed.scheme() == "https"
            && parsed.host_str() == Some("api.github.com")
            && parsed.port().is_none()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && API_PATH.is_match(parsed.path());
        if url != TRENDING_URL && !api {
            return Err("unexpected_github_endpoint".into());
        }
        let mut request = self.client.get(url);
        if api {
            request = request
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28");
            if !self.token.is_empty() {
                request = request.bearer_auth(&self.token);
            }
            if !etag.is_empty() && etag.len() <= 512 && !etag.contains(['\r', '\n']) {
                request = request.header("If-None-Match", etag);
            }
        }
        Ok((
            request
                .build()
                .map_err(|_| "invalid_github_request_headers")?,
            api,
        ))
    }
    pub(crate) async fn download(
        &self,
        url: &str,
        etag: &str,
    ) -> OpsResult<(u16, String, Vec<u8>)> {
        let (request, api) = self.prepare_github_request(url, etag)?;
        let response = self
            .client
            .execute(request)
            .await
            .map_err(|_| "github_network_or_redirect_error")?;
        let status = response.status().as_u16();
        if status == 304 && api {
            return Ok((304, etag.into(), Vec::new()));
        }
        if status == 404 && api {
            return Err("readme_not_found".into());
        }
        if status == 429
            || status == 403
                && (response
                    .headers()
                    .get("X-RateLimit-Remaining")
                    .is_some_and(|v| v == "0")
                    || response.headers().contains_key("Retry-After"))
        {
            return Err("github_rate_limited_try_later".into());
        }
        if !(200..300).contains(&status) {
            return Err(match status {
                401 => "github_http_401",
                403 => "github_http_403",
                _ => "github_http_failed",
            }
            .into());
        }
        let etag = response
            .headers()
            .get("ETag")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        Ok((
            status,
            etag,
            bounded_response(response, 4 * 1024 * 1024).await?,
        ))
    }
    pub(crate) async fn collect_readme(
        &self,
        directory: &Path,
        item: &TrendingRepository,
    ) -> OpsResult<()> {
        let name = github_repository_name(&item.repository)?;
        let path = directory
            .join("readmes")
            .join(format!("{}.json", github_cache_key(&name)));
        let cached = read_operator_json::<Value>(&path)?.unwrap_or(json!({}));
        if !self.token.is_empty() {
            let (_, _, data) = self
                .download(&format!("https://api.github.com/repos/{name}"), "")
                .await?;
            let metadata: Value =
                serde_json::from_slice(&data).map_err(|_| "invalid_repository_metadata")?;
            match metadata["private"].as_bool() {
                Some(false) => {}
                Some(true) => return Err("repository_is_not_public".into()),
                None => return Err("invalid_repository_metadata".into()),
            }
        }
        let (status, etag, data) = self
            .download(
                &format!("https://api.github.com/repos/{name}/readme"),
                cached["etag"].as_str().unwrap_or(""),
            )
            .await?;
        let now = operator_now()?;
        let record = if status == 304 {
            let mut record = cached["record"].clone();
            let document = &record["document"];
            let text = document["text"]
                .as_str()
                .ok_or("readme_cache_missing_after_304")?;
            let revision = document["revision"]
                .as_str()
                .ok_or("readme_cache_missing_after_304")?;
            if !matches_github_blob(text.as_bytes(), revision) {
                return Err("cached_readme_hash_mismatch_refetch_required".into());
            }
            record["source_observation"] = json!({"snapshot_at":item.snapshot_at,"trending_rank":item.rank,"readme_checked_at":github_iso(now)?});
            record["document"]["fetched_at"] = json!(now);
            record
        } else {
            let payload: Value =
                serde_json::from_slice(&data).map_err(|_| "invalid_readme_json")?;
            github_readme_record(
                &name,
                &payload,
                cached["first_seen"]
                    .as_u64()
                    .or(item.first_seen)
                    .ok_or("invalid_first_seen")?,
                &item.snapshot_at,
                Some(item.rank),
                now,
            )?
        };
        let index_path = directory.join("cache-pending.json");
        let mut pending = read_operator_json::<Vec<String>>(&index_path)?.unwrap_or_default();
        let filename = path
            .file_name()
            .unwrap()
            .to_str()
            .ok_or("invalid_cache_filename")?
            .to_owned();
        if !pending.contains(&filename) {
            pending.push(filename);
            atomic_private_json(&index_path, &pending)?;
        }
        atomic_private_json(
            &path,
            &json!({"first_seen":record["created_at_i"],"etag":etag,"record":record,"pending":true}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn github_credentials_and_conditional_headers_are_scoped_to_the_fixed_api() {
        let downloader = GithubDownloader {
            client: operator_http_client(std::time::Duration::from_secs(1)).unwrap(),
            token: "fixture-github-token".into(),
        };
        let (trending, _) = downloader
            .prepare_github_request(TRENDING_URL, "etag")
            .unwrap();
        assert!(!trending.headers().contains_key("authorization"));
        assert!(!trending.headers().contains_key("if-none-match"));
        let (api, _) = downloader
            .prepare_github_request(
                "https://api.github.com/repos/owner/repo/readme",
                "\"revision\"",
            )
            .unwrap();
        assert_eq!(
            api.headers()["authorization"],
            "Bearer fixture-github-token"
        );
        assert_eq!(api.headers()["if-none-match"], "\"revision\"");
        for url in [
            "https://evil.example/repos/owner/repo/readme",
            "http://api.github.com/repos/owner/repo/readme",
            "https://api.github.com/repos/owner/repo/readme?token=x",
            "https://user:secret@api.github.com/repos/owner/repo/readme",
        ] {
            assert!(downloader.prepare_github_request(url, "").is_err());
        }
        let (api, _) = downloader
            .prepare_github_request(
                "https://api.github.com/repos/owner/repo/readme",
                "bad\r\nheader",
            )
            .unwrap();
        assert!(!api.headers().contains_key("if-none-match"));
    }
}
