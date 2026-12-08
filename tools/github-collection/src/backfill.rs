//! GitHub search-based backfill for repositories above a star threshold.
//!
//! GitHub's search API returns at most 1,000 results per query. The backfill searches
//! `stars:>=N created:START..END` over creation-date windows and splits a window in half
//! whenever it matches more than 1,000 repositories, so quiet years stay one query and busy
//! weeks are split until each window fits. Covering all repositories with 600+ stars takes
//! about a thousand searches instead of one per star range per day.
//!
//! Rate limits are read from response headers and respected automatically.
//! Search API: 30 requests/minute authenticated, 10 unauthenticated.

use crate::{
    OpsResult,
    download::GithubDownloader,
    publication_records::{GithubPublicationDocument, normalize_github_publication},
    records::{github_readme_record, github_repository_name},
};
use chrono::{Datelike, NaiveDate};
use reqwest::{Client, header::HeaderMap};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use tumble_catalog::{IngestionAdapter, SourceTimestamp};
use tumble_ingestion_adapters::PublicationLayout;
use tumble_ingestion_session::{BatchLimits, IngestionContext, PreparedIngestion};
use tumble_ingestion_state::{CacheKind, CachedRecord, CursorAdvance, SourceObservation};
use tumble_operator_io::{
    atomic_private_json, operator_http_client, operator_now, private_directory, read_operator_json,
};

const SEARCH_URL: &str = "https://api.github.com/search/repositories";
const PER_PAGE: u32 = 100;
const MAX_PAGES: u32 = 10;
/// The most results GitHub returns for one search, however many match.
const SEARCH_RESULT_CAP: u64 = (PER_PAGE * MAX_PAGES) as u64;
const MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(2200);
const CHECKPOINT_VERSION: u32 = 2;
const DATE_FORMAT: &str = "%Y-%m-%d";

/// An inclusive range of repository creation dates (`YYYY-MM-DD`) still to be searched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateWindow {
    pub start: String,
    pub end: String,
}

impl DateWindow {
    fn dates(&self) -> Option<(NaiveDate, NaiveDate)> {
        Some((
            NaiveDate::parse_from_str(&self.start, DATE_FORMAT).ok()?,
            NaiveDate::parse_from_str(&self.end, DATE_FORMAT).ok()?,
        ))
    }

    /// Two halves covering the same days, or None for a single day.
    fn split(&self) -> Option<(DateWindow, DateWindow)> {
        let (start, end) = self.dates()?;
        let days = (end - start).num_days();
        if days < 1 {
            return None;
        }
        let left_end = start + chrono::Duration::days(days / 2);
        let format = |date: NaiveDate| date.format(DATE_FORMAT).to_string();
        Some((
            DateWindow {
                start: format(start),
                end: format(left_end),
            },
            DateWindow {
                start: format(left_end + chrono::Duration::days(1)),
                end: format(end),
            },
        ))
    }
}

/// What to do after one search page, given how many repositories match its window.
#[derive(Debug, PartialEq, Eq)]
enum WindowStep {
    /// Too many matches: the window was replaced by its two halves.
    Split,
    /// Read the next page of the same window.
    NextPage,
    /// The window is done; continue with the next one.
    Done,
    /// A single day with more than 1,000 matches: only the first 1,000 can be read.
    DoneTruncated,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackfillCheckpoint {
    pub version: u32,
    pub from_date: DateBound,
    pub to_date: DateBound,
    pub min_stars: u32,
    /// Creation-date windows still to search; the first one is being searched.
    #[serde(default)]
    pub windows: Vec<DateWindow>,
    /// Next page of the first window.
    #[serde(default = "first_page")]
    pub page: u32,
    #[serde(default)]
    pub discovered_repos: u64,
    #[serde(default)]
    pub published_repos: u64,
    #[serde(default)]
    pub windows_complete: u64,
    #[serde(default)]
    pub seen: HashSet<String>,
    /// Discovered repositories not yet staged or permanently skipped. Processed first on
    /// the next run, so a failed fetch or an interrupted run never loses a repository.
    #[serde(default)]
    pub pending: Vec<String>,
}

fn first_page() -> u32 {
    1
}

impl BackfillCheckpoint {
    fn new(min_stars: u32, from_date: DateBound, to_date: DateBound) -> Self {
        Self {
            version: CHECKPOINT_VERSION,
            from_date,
            to_date,
            min_stars,
            windows: vec![DateWindow {
                start: from_date.to_start_string(),
                end: to_date.to_end_string(),
            }],
            page: 1,
            discovered_repos: 0,
            published_repos: 0,
            windows_complete: 0,
            seen: HashSet::new(),
            pending: Vec::new(),
        }
    }

    /// The search for the current window, or None when every window has been searched.
    fn query(&self) -> Option<String> {
        let window = self.windows.first()?;
        Some(format!(
            "stars:>={} created:{}..{} is:public",
            self.min_stars, window.start, window.end
        ))
    }

    /// Advance after a page of the current window that reported `total` matches and returned
    /// `returned` items. A window with more than 1,000 matches is split, even after its first
    /// page; repositories already found are skipped through `seen` when the halves are read.
    fn advance(&mut self, total: u64, returned: usize) -> WindowStep {
        if total > SEARCH_RESULT_CAP
            && let Some((left, right)) = self.windows.first().and_then(DateWindow::split)
        {
            self.windows.splice(0..1, [left, right]);
            self.page = 1;
            return WindowStep::Split;
        }
        let readable = total.min(SEARCH_RESULT_CAP);
        if returned == PER_PAGE as usize
            && self.page < MAX_PAGES
            && u64::from(self.page * PER_PAGE) < readable
        {
            self.page += 1;
            return WindowStep::NextPage;
        }
        self.windows.remove(0);
        self.page = 1;
        self.windows_complete += 1;
        if total > SEARCH_RESULT_CAP {
            WindowStep::DoneTruncated
        } else {
            WindowStep::Done
        }
    }

    fn progress_summary(&self) -> String {
        let current = self
            .windows
            .first()
            .map(|w| format!("{}..{} page:{}", w.start, w.end, self.page))
            .unwrap_or_else(|| "complete".into());
        format!(
            "stars:>={} window:{} | windows left:{} done:{} | discovered:{} published:{}",
            self.min_stars,
            current,
            self.windows.len(),
            self.windows_complete,
            self.discovered_repos,
            self.published_repos
        )
    }
}

#[derive(Debug)]
struct RateLimit {
    remaining: u32,
    reset_at: u64,
    retry_after: Option<u64>,
}

impl RateLimit {
    fn from_headers(headers: &HeaderMap) -> Self {
        Self {
            remaining: Self::parse_header(headers, "x-ratelimit-remaining").unwrap_or(1),
            reset_at: Self::parse_header(headers, "x-ratelimit-reset").unwrap_or(0),
            retry_after: Self::parse_header(headers, "retry-after"),
        }
    }

    fn parse_header<T: std::str::FromStr>(headers: &HeaderMap, name: &str) -> Option<T> {
        headers.get(name)?.to_str().ok()?.parse().ok()
    }

    fn wait_duration(&self) -> Option<Duration> {
        if let Some(retry) = self.retry_after {
            return Some(Duration::from_secs(retry + 1));
        }
        if self.remaining > 0 || self.reset_at == 0 {
            return None;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        (self.reset_at > now).then(|| Duration::from_secs(self.reset_at - now + 2))
    }
}

enum SearchError {
    RateLimited(Duration),
    Failed(String),
}

impl From<SearchError> for Box<dyn std::error::Error + Send + Sync> {
    fn from(e: SearchError) -> Self {
        match e {
            SearchError::RateLimited(d) => format!("rate_limited:{}", d.as_secs()).into(),
            SearchError::Failed(s) => s.into(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    total_count: u64,
    incomplete_results: bool,
    items: Vec<SearchItem>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct SearchItem {
    full_name: String,
    stargazers_count: u64,
}

struct SearchResult {
    repositories: Vec<String>,
    total_in_segment: u64,
    rate_limit: RateLimit,
}

async fn search_page(
    client: &Client,
    token: &str,
    query: &str,
    page: u32,
) -> Result<SearchResult, SearchError> {
    let url = format!(
        "{}?q={}&sort=stars&order=desc&per_page={}&page={}",
        SEARCH_URL,
        urlencoding::encode(query),
        PER_PAGE,
        page
    );

    let response = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "github-collection/1.0")
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| SearchError::Failed(format!("request_failed: {e}")))?;

    let status = response.status();
    let rate_limit = RateLimit::from_headers(response.headers());

    if status == 403 || status == 429 {
        let wait = rate_limit
            .wait_duration()
            .unwrap_or(Duration::from_secs(60));
        return Err(SearchError::RateLimited(wait));
    }
    if status == 422 {
        return Err(SearchError::Failed("validation_failed".into()));
    }
    if !status.is_success() {
        return Err(SearchError::Failed(format!("http_{}", status.as_u16())));
    }

    let data: SearchResponse = response
        .json()
        .await
        .map_err(|e| SearchError::Failed(format!("invalid_json: {e}")))?;

    if data.incomplete_results {
        eprintln!("  Warning: incomplete results");
    }

    let repositories = data
        .items
        .iter()
        .filter_map(|item| github_repository_name(&item.full_name).ok())
        .collect();

    Ok(SearchResult {
        repositories,
        total_in_segment: data.total_count,
        rate_limit,
    })
}

pub struct BackfillOptions {
    /// Resolves the embedding model variable and the batch limits from the environment or `.env`.
    pub root: std::path::PathBuf,
    pub directory: std::path::PathBuf,
    pub token: String,
    pub max_repos: u32,
    pub from_date: Option<String>,
    pub to_date: Option<String>,
    pub min_stars: u32,
    pub kb_config: std::path::PathBuf,
    pub kb_id: String,
    pub target_id: String,
    /// None for a dry run, which only searches GitHub.
    pub publication: Option<PublicationCredentials>,
    pub embeddings: crate::publish::Embeddings,
}

pub struct PublicationCredentials {
    pub database_url: String,
    pub openai_key: String,
    pub turbopuffer_key: String,
}

/// Parsed date range boundary (year, month, day)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateBound {
    pub year: u32,
    pub month: Option<u8>,
    pub day: Option<u8>,
}

impl DateBound {
    fn parse(s: &str) -> OpsResult<Self> {
        let parts: Vec<&str> = s.split('-').collect();
        match parts.as_slice() {
            [year] => Ok(Self {
                year: year.parse().map_err(|_| "invalid year")?,
                month: None,
                day: None,
            }),
            [year, month] => Ok(Self {
                year: year.parse().map_err(|_| "invalid year")?,
                month: Some(month.parse().map_err(|_| "invalid month")?),
                day: None,
            }),
            [year, month, day] => Ok(Self {
                year: year.parse().map_err(|_| "invalid year")?,
                month: Some(month.parse().map_err(|_| "invalid month")?),
                day: Some(day.parse().map_err(|_| "invalid day")?),
            }),
            _ => Err("date must be YYYY, YYYY-MM, or YYYY-MM-DD".into()),
        }
    }

    fn to_start_string(self) -> String {
        format!(
            "{:04}-{:02}-{:02}",
            self.year,
            self.month.unwrap_or(1),
            self.day.unwrap_or(1)
        )
    }

    fn to_end_string(self) -> String {
        let month = self.month.unwrap_or(12);
        let day = self.day.unwrap_or_else(|| days_in_month(self.year, month));
        format!("{:04}-{:02}-{:02}", self.year, month, day)
    }
}

fn days_in_month(year: u32, month: u8) -> u8 {
    use chrono::NaiveDate;
    NaiveDate::from_ymd_opt(year as i32, month as u32 + 1, 1)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(year as i32 + 1, 1, 1).unwrap())
        .pred_opt()
        .map(|d| d.day() as u8)
        .unwrap_or(28)
}

/// Continue a saved checkpoint with the same settings. A checkpoint with other settings, or
/// from the old day-by-day search (version 1), restarts the search but keeps the seen and
/// pending repositories, so nothing is processed twice and nothing pending is lost.
fn resume_checkpoint(
    saved: Option<BackfillCheckpoint>,
    min_stars: u32,
    from_date: DateBound,
    to_date: DateBound,
) -> BackfillCheckpoint {
    let fresh = BackfillCheckpoint::new(min_stars, from_date, to_date);
    match saved {
        Some(saved)
            if saved.version == CHECKPOINT_VERSION
                && saved.from_date == from_date
                && saved.to_date == to_date
                && saved.min_stars == min_stars =>
        {
            saved
        }
        Some(saved) => {
            eprintln!(
                "  Settings or checkpoint format changed: restarting the search (keeping {} seen and {} pending repos)",
                saved.seen.len(),
                saved.pending.len()
            );
            BackfillCheckpoint {
                seen: saved.seen,
                pending: saved.pending,
                discovered_repos: saved.discovered_repos,
                published_repos: saved.published_repos,
                ..fresh
            }
        }
        None => fresh,
    }
}

/// Fetch a README and return the normalized publication record.
async fn fetch_and_normalize(
    downloader: &GithubDownloader,
    repo: &str,
    now: u64,
    snapshot_at: &str,
) -> OpsResult<Option<GithubPublicationDocument>> {
    let name = github_repository_name(repo)?;

    // One API call per repository. Privacy comes from the search (`is:public`) and from
    // GITHUB_TOKEN, which must be limited to public repositories: a private README then answers
    // 404 and is dropped. No separate repository-details call is made.
    let (status, _etag, readme_data) = downloader
        .download(&format!("https://api.github.com/repos/{name}/readme"), "")
        .await?;

    if status == 304 || status == 404 {
        return Ok(None);
    }

    let payload: Value = serde_json::from_slice(&readme_data).map_err(|_| "invalid_readme_json")?;

    let record = github_readme_record(
        &name,
        &payload,
        now, // first_seen = now for backfill
        snapshot_at,
        None, // not observed on the Trending page
        now,
    )?;

    Ok(Some(normalize_github_publication(record)?))
}

/// Pause between README fetches. One API call per repository at this pace is about 4,500
/// calls an hour, under GitHub's 5,000 for an authenticated token.
const FETCH_INTERVAL: Duration = Duration::from_millis(800);
/// Repositories processed between checkpoint saves during the fetch loop.
const CHECKPOINT_EVERY: u32 = 25;
/// Retryable fetch failures in a row after which a run stops, keeping everything pending.
const MAX_FAILURES_IN_A_ROW: u32 = 25;

/// README fetch failures that will not change on retry; the repository is dropped. Besides a
/// missing or private README, this covers every check on the README content itself: the content
/// is the same on the next attempt, so retrying only fills the front of the next run with the
/// same failures and can trip the stop after `MAX_FAILURES_IN_A_ROW`.
fn permanent_fetch_failure(code: &str) -> bool {
    matches!(
        code,
        "readme_not_found"
            | "repository_is_not_public"
            | "readme_empty_or_too_large"
            | "readme_size_mismatch_or_empty"
            | "unsupported_readme_response"
            | "readme_is_not_base64_utf8"
    )
}
/// README fetch failures that affect every repository; stop and retry on the next run.
fn stop_fetching(code: &str) -> bool {
    matches!(
        code,
        "github_rate_limited_try_later" | "github_http_401" | "github_http_403"
    )
}

pub async fn run_backfill(options: BackfillOptions) -> OpsResult<()> {
    let dry_run = options.publication.is_none();
    private_directory(&options.directory)?;

    let current_year = chrono::Utc::now().year() as u32;
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();

    let from_date = match &options.from_date {
        Some(s) => DateBound::parse(s)?,
        None => DateBound {
            year: 2008,
            month: Some(1),
            day: Some(1),
        },
    };
    let to_date = match &options.to_date {
        Some(s) => DateBound::parse(s)?,
        None => DateBound {
            year: current_year,
            month: Some(12),
            day: Some(31),
        },
    };

    if from_date.year < 2008 {
        return Err("from_date must be 2008 or later".into());
    }
    if from_date.to_start_string() > to_date.to_end_string() {
        return Err("from_date must be before to_date".into());
    }
    if from_date.to_start_string() > today {
        return Err("from_date cannot be in the future".into());
    }

    let checkpoint_path = options.directory.join("checkpoint.json");
    let mut checkpoint = resume_checkpoint(
        read_operator_json::<BackfillCheckpoint>(&checkpoint_path)?,
        options.min_stars,
        from_date,
        to_date,
    );

    let client = operator_http_client(Duration::from_secs(30))?;

    eprintln!("GitHub Backfill Starting");
    eprintln!("  Stars: {}+", options.min_stars);
    eprintln!(
        "  Date range: {} to {}",
        from_date.to_start_string(),
        to_date.to_end_string()
    );
    eprintln!("  Checkpoint: {}", checkpoint.progress_summary());
    eprintln!("  Max repos: {}", options.max_repos);
    eprintln!("  Pending from earlier runs: {}", checkpoint.pending.len());
    eprintln!("  Dry run: {}", dry_run);
    eprintln!();

    // Phase 1: Discovery - find repository names via search API until enough are pending.
    // A dry run works on this in-memory copy only and never saves it.
    let mut discovered_now = 0usize;
    let mut last_request = Instant::now();

    while checkpoint.pending.len() < options.max_repos as usize {
        let Some(query) = checkpoint.query() else {
            eprintln!("  Backfill discovery complete - every date window searched");
            break;
        };
        let elapsed = last_request.elapsed();
        if elapsed < MIN_REQUEST_INTERVAL {
            tokio::time::sleep(MIN_REQUEST_INTERVAL - elapsed).await;
        }

        eprintln!(
            "  Searching: {} (page {}) - {} pending",
            query,
            checkpoint.page,
            checkpoint.pending.len()
        );

        last_request = Instant::now();
        let result = match search_page(&client, &options.token, &query, checkpoint.page).await {
            Ok(r) => r,
            Err(SearchError::RateLimited(wait)) => {
                eprintln!("  Rate limited, waiting {} seconds...", wait.as_secs());
                tokio::time::sleep(wait).await;
                continue;
            }
            Err(e) => return Err(e.into()),
        };

        if let Some(wait) = result.rate_limit.wait_duration() {
            eprintln!(
                "  Rate limit low ({}), waiting {} seconds...",
                result.rate_limit.remaining,
                wait.as_secs()
            );
            tokio::time::sleep(wait).await;
        }

        // Every page's repositories are kept, including the page that leads to a split.
        let returned = result.repositories.len();
        let mut new_in_page = 0;
        for repo in result.repositories {
            let key = repo.to_ascii_lowercase();
            if checkpoint.seen.insert(key) {
                checkpoint.pending.push(repo);
                new_in_page += 1;
            }
        }

        checkpoint.discovered_repos += new_in_page as u64;
        discovered_now += new_in_page;
        eprintln!(
            "    Found {} new repos ({} match this window, {} API calls remaining)",
            new_in_page, result.total_in_segment, result.rate_limit.remaining
        );

        match checkpoint.advance(result.total_in_segment, returned) {
            WindowStep::Split => eprintln!(
                "  More than {SEARCH_RESULT_CAP} matches: splitting into {}..{} and {}..{}",
                checkpoint.windows[0].start,
                checkpoint.windows[0].end,
                checkpoint.windows[1].start,
                checkpoint.windows[1].end
            ),
            WindowStep::NextPage => {}
            WindowStep::Done => {}
            WindowStep::DoneTruncated => eprintln!(
                "  Warning: a single day has {} matches; only the first {SEARCH_RESULT_CAP} are reachable",
                result.total_in_segment
            ),
        }

        if !dry_run {
            atomic_private_json(&checkpoint_path, &checkpoint)?;
        }
    }

    let batch: Vec<String> = checkpoint
        .pending
        .iter()
        .take(options.max_repos as usize)
        .cloned()
        .collect();

    eprintln!();
    eprintln!("Discovery phase complete:");
    eprintln!("  Newly discovered: {}", discovered_now);
    eprintln!("  Repos to process: {}", batch.len());
    eprintln!(
        "  Total discovered (all time): {}",
        checkpoint.discovered_repos
    );
    eprintln!();

    let Some(credentials) = options.publication else {
        for repo in &batch {
            println!("{repo}");
        }
        eprintln!("Dry run - no checkpoint written; skipping fetch/embed/publish");
        return Ok(());
    };

    if batch.is_empty() {
        eprintln!("No new repositories to publish");
        return Ok(());
    }

    // Phase 2: Fetch READMEs, embed, and publish to Turbopuffer
    eprintln!("Publishing {} repositories to Turbopuffer...", batch.len());

    let lookup = tumble_operator_io::operator_lookup(&options.root);
    let prepared = PreparedIngestion::from_file_with_env(
        &options.kb_config,
        &options.kb_id,
        &options.target_id,
        "supplied_chunks_v1",
        PublicationLayout::Normalized,
        &lookup,
    )?;
    if !matches!(prepared.kb.ingestion, IngestionAdapter::GithubTrending(_))
        || !matches!(
            prepared.kb.discovery.timestamp,
            SourceTimestamp::CollectedAt
        )
    {
        return Err("github_backfill_requires_github_trending_adapter_and_collected_at".into());
    }

    let context = IngestionContext::connect_prepared(prepared, &credentials.database_url).await?;
    let session = context
        .start_with_credentials(&credentials.openai_key, &credentials.turbopuffer_key)
        .await?
        .with_batch_limits(BatchLimits::from_env(&lookup)?)
        .with_embedding_mode(options.embeddings.mode(&lookup)?);
    eprintln!("  Embeddings: {:?}", session.embedding_mode());

    let downloader = GithubDownloader::new(&options.token, Duration::from_secs(30))?;
    let now = operator_now()?;
    let snapshot_at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut published = 0u32;

    let result: OpsResult<()> = async {
        let mut failures_in_a_row = 0u32;
        let mut unsaved = 0u32;
        for (i, repo) in batch.iter().enumerate() {
            // One README call per repository: about 4,500 calls an hour, under GitHub's 5,000.
            tokio::time::sleep(FETCH_INTERVAL).await;
            // Save progress every few repositories instead of after each one: the checkpoint
            // holds every repository seen, so it grows to megabytes. A crash re-fetches at most
            // this many, and they are recognized as unchanged.
            if unsaved >= CHECKPOINT_EVERY {
                atomic_private_json(&checkpoint_path, &checkpoint)?;
                unsaved = 0;
            }

            eprintln!("  [{}/{}] Processing: {}", i + 1, batch.len(), repo);

            let fetched = fetch_and_normalize(&downloader, repo, now, &snapshot_at).await;
            if let Err(error) = &fetched
                && !permanent_fetch_failure(&error.to_string())
            {
                failures_in_a_row += 1;
            } else {
                failures_in_a_row = 0;
            }
            let document = match fetched {
                Ok(Some(doc)) => doc,
                Ok(None) => {
                    eprintln!("    (no README or not modified)");
                    checkpoint.pending.retain(|pending| pending != repo);
                    unsaved += 1;
                    continue;
                }
                Err(e) => {
                    let code = e.to_string();
                    eprintln!("    Error fetching: {code}");
                    if permanent_fetch_failure(&code) {
                        checkpoint.pending.retain(|pending| pending != repo);
                        unsaved += 1;
                    } else if stop_fetching(&code) {
                        eprintln!(
                            "    Stopping; {} repositories stay pending",
                            checkpoint.pending.len()
                        );
                        break;
                    } else if failures_in_a_row >= MAX_FAILURES_IN_A_ROW {
                        // The same retryable error for many repositories in a row points at a
                        // shared cause (a bug, an outage), not at each repository. Stop instead
                        // of spending the API quota; everything stays pending for the next run.
                        eprintln!(
                            "    Stopping after {failures_in_a_row} failed fetches in a row; {} repositories stay pending",
                            checkpoint.pending.len()
                        );
                        break;
                    }
                    continue;
                }
            };

            // Renew lease periodically
            session
                .store()
                .renew_worker_lease(&session.lease, 3600)
                .await?;

            // Check for prior revision conflicts
            let target = session.target();
            // An earlier revision may still wait for its batch: publish it if its vectors are
            // ready; otherwise the revision staged below supersedes it.
            session.publish_if_embedded(&document.key).await?;

            // Cache the source record
            session
                .store()
                .save_cached_records(
                    &session.lease,
                    &[CachedRecord {
                        kind: CacheKind::Source,
                        key: document.key.clone(),
                        payload: document.record.clone(),
                        fetched_at: document.fetched_at,
                        expires_at: None,
                    }],
                )
                .await?;

            // Commit discovery
            let progress = session.store().read_progress(target.key()).await?;
            session
                .complete_supplied_source(
                    SourceObservation {
                        document_key: document.key.clone(),
                        payload: json!({
                            "document_key": document.key,
                            "revision": document.revision,
                            "source_complete": true
                        }),
                        source_timestamp: Some(document.first_seen),
                    },
                    CursorAdvance {
                        name: "github_backfill".into(),
                        expected: progress.resume_cursor.get("github_backfill").cloned(),
                        next: json!({
                            "document_key": document.key,
                            "revision": document.revision
                        }),
                    },
                )
                .await?;

            // Stage: published now when every vector is cached, otherwise once its batch is in.
            let current = session
                .store()
                .desired_revision(target, &document.key)
                .await?;
            session
                .stage(
                    &document.key,
                    &document.revision,
                    current.as_deref(),
                    &document.chunks,
                )
                .await?;

            published += 1;
            checkpoint.published_repos += 1;
            checkpoint.pending.retain(|pending| pending != repo);
            unsaved += 1;
        }
        // Everything fetched so far is durable before the long wait for batches.
        atomic_private_json(&checkpoint_path, &checkpoint)?;
        // Wait a while for the batches; a later run publishes whatever is still open.
        let progress = session
            .pump_embeddings_until_idle(Duration::from_secs(30 * 60), Duration::from_secs(30))
            .await?;
        eprintln!(
            "  Embeddings: {} embedded now, {} READMEs published, {} OpenAI batches still open",
            progress.embedded_now, progress.published_documents, progress.open_batches
        );
        Ok(())
    }
    .await;

    // Save final checkpoint
    atomic_private_json(&checkpoint_path, &checkpoint)?;

    // Finish session (commits or rolls back)
    session.finish(result).await?;

    eprintln!();
    eprintln!("Backfill batch complete:");
    eprintln!("  Staged: {}", published);
    eprintln!("  Total staged: {}", checkpoint.published_repos);
    eprintln!("  Checkpoint: {}", checkpoint.progress_summary());

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bound(text: &str) -> DateBound {
        DateBound::parse(text).unwrap()
    }
    fn window(start: &str, end: &str) -> DateWindow {
        DateWindow {
            start: start.into(),
            end: end.into(),
        }
    }

    #[test]
    fn one_window_covers_the_whole_date_range_with_one_query() {
        let cp = BackfillCheckpoint::new(600, bound("2008"), bound("2024-06"));
        assert_eq!(cp.windows, [window("2008-01-01", "2024-06-30")]);
        assert_eq!(
            cp.query().unwrap(),
            "stars:>=600 created:2008-01-01..2024-06-30 is:public"
        );
    }

    #[test]
    fn windows_split_into_halves_that_cover_every_day_once() {
        assert_eq!(
            window("2024-01-01", "2024-01-10").split(),
            Some((
                window("2024-01-01", "2024-01-05"),
                window("2024-01-06", "2024-01-10")
            ))
        );
        // Odd lengths and month and leap-day boundaries.
        assert_eq!(
            window("2024-02-27", "2024-03-01").split(),
            Some((
                window("2024-02-27", "2024-02-28"),
                window("2024-02-29", "2024-03-01")
            ))
        );
        assert_eq!(
            window("2024-01-01", "2024-01-02").split(),
            Some((
                window("2024-01-01", "2024-01-01"),
                window("2024-01-02", "2024-01-02")
            ))
        );
        assert_eq!(window("2024-01-01", "2024-01-01").split(), None);
    }

    #[test]
    fn a_window_over_1000_matches_is_split_and_searched_half_by_half() {
        let mut cp = BackfillCheckpoint::new(600, bound("2024-01-01"), bound("2024-01-08"));
        assert_eq!(cp.advance(2500, 100), WindowStep::Split);
        assert_eq!(
            cp.windows,
            [
                window("2024-01-01", "2024-01-04"),
                window("2024-01-05", "2024-01-08")
            ]
        );
        assert_eq!(cp.page, 1);
        // The first half fits: it is paged to its end, then the second half starts.
        assert_eq!(cp.advance(250, 100), WindowStep::NextPage);
        assert_eq!(cp.page, 2);
        assert_eq!(cp.advance(250, 100), WindowStep::NextPage);
        assert_eq!(cp.advance(250, 50), WindowStep::Done);
        assert_eq!(cp.windows, [window("2024-01-05", "2024-01-08")]);
        assert_eq!(cp.page, 1);
        // An empty window finishes after one query, and the search ends.
        assert_eq!(cp.advance(0, 0), WindowStep::Done);
        assert!(cp.windows.is_empty());
        assert_eq!(cp.query(), None);
        assert_eq!(cp.windows_complete, 2);
    }

    #[test]
    fn paging_stops_at_the_last_full_page_and_at_githubs_result_cap() {
        let mut cp = BackfillCheckpoint::new(600, bound("2024-01-01"), bound("2024-01-01"));
        // Exactly 200 matches: the second full page is the last one.
        assert_eq!(cp.advance(200, 100), WindowStep::NextPage);
        assert_eq!(cp.advance(200, 100), WindowStep::Done);

        // A single day over the cap cannot be split: read 10 pages, then report truncation.
        let mut cp = BackfillCheckpoint::new(600, bound("2024-01-01"), bound("2024-01-01"));
        for page in 1..MAX_PAGES {
            assert_eq!(cp.advance(1500, 100), WindowStep::NextPage, "page {page}");
        }
        assert_eq!(cp.advance(1500, 100), WindowStep::DoneTruncated);
        assert!(cp.windows.is_empty());
    }

    #[test]
    fn a_window_that_grows_past_the_cap_mid_paging_is_still_split() {
        let mut cp = BackfillCheckpoint::new(600, bound("2024-01-01"), bound("2024-01-04"));
        assert_eq!(cp.advance(900, 100), WindowStep::NextPage);
        assert_eq!(cp.advance(1001, 100), WindowStep::Split);
        assert_eq!(cp.windows.len(), 2);
        assert_eq!(cp.page, 1);
    }

    #[test]
    fn old_or_changed_checkpoints_restart_the_search_but_keep_seen_and_pending() {
        let mut saved = BackfillCheckpoint::new(600, bound("2008"), bound("2024"));
        saved.seen.insert("owner/done".into());
        saved.pending.push("owner/waiting".into());
        saved.windows = vec![window("2020-01-01", "2024-12-31")];
        saved.page = 4;

        // Same settings: continue exactly where it stopped.
        let resumed = resume_checkpoint(Some(saved.clone()), 600, bound("2008"), bound("2024"));
        assert_eq!(resumed.windows, saved.windows);
        assert_eq!(resumed.page, 4);

        // Other settings: a fresh search, same seen and pending repositories.
        let changed = resume_checkpoint(Some(saved.clone()), 1000, bound("2008"), bound("2024"));
        assert_eq!(changed.windows, [window("2008-01-01", "2024-12-31")]);
        assert_eq!(changed.page, 1);
        assert!(changed.seen.contains("owner/done"));
        assert_eq!(changed.pending, ["owner/waiting"]);

        // A checkpoint written by the old day-by-day search (version 1) still loads.
        let old: BackfillCheckpoint = serde_json::from_value(json!({
            "version": 1, "star_min": 600, "star_max": 699, "current_date": "2008-03-11", "page": 1,
            "from_date": {"year": 2008, "month": null, "day": null},
            "to_date": {"year": 2024, "month": null, "day": null},
            "min_stars": 600, "discovered_repos": 3, "published_repos": 2, "segments_complete": 70,
            "seen": ["owner/a"], "pending": ["owner/b"]
        }))
        .unwrap();
        let upgraded = resume_checkpoint(Some(old), 600, bound("2008"), bound("2024"));
        assert_eq!(upgraded.version, CHECKPOINT_VERSION);
        assert_eq!(upgraded.windows, [window("2008-01-01", "2024-12-31")]);
        assert!(upgraded.seen.contains("owner/a"));
        assert_eq!(upgraded.pending, ["owner/b"]);
        assert_eq!(upgraded.published_repos, 2);
    }

    #[test]
    fn date_bound_parsing() {
        let d = DateBound::parse("2024").unwrap();
        assert_eq!(d.year, 2024);
        assert_eq!(d.month, None);
        assert_eq!(d.to_start_string(), "2024-01-01");
        assert_eq!(d.to_end_string(), "2024-12-31");

        let d = DateBound::parse("2024-06").unwrap();
        assert_eq!(d.year, 2024);
        assert_eq!(d.month, Some(6));
        assert_eq!(d.to_start_string(), "2024-06-01");
        assert_eq!(d.to_end_string(), "2024-06-30");

        let d = DateBound::parse("2024-06-15").unwrap();
        assert_eq!(d.to_start_string(), "2024-06-15");
        assert_eq!(d.to_end_string(), "2024-06-15");
    }

    #[test]
    fn rate_limit_parses_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", "5".parse().unwrap());
        headers.insert("x-ratelimit-reset", "1700000000".parse().unwrap());

        let rl = RateLimit::from_headers(&headers);
        assert_eq!(rl.remaining, 5);
        assert_eq!(rl.reset_at, 1700000000);
    }

    #[test]
    fn readmes_that_cannot_change_on_retry_are_dropped_and_outages_are_not() {
        for permanent in [
            "readme_not_found",
            "repository_is_not_public",
            "readme_empty_or_too_large",
            "readme_size_mismatch_or_empty",
            "unsupported_readme_response",
            "readme_is_not_base64_utf8",
        ] {
            assert!(permanent_fetch_failure(permanent), "{permanent}");
        }
        for retryable in [
            "github_http_failed",
            "github_network_or_redirect_error",
            "invalid_readme_json",
            "readme_content_hash_mismatch",
        ] {
            assert!(!permanent_fetch_failure(retryable), "{retryable}");
        }
        assert!(stop_fetching("github_rate_limited_try_later"));
        // One README call per repository stays under GitHub's 5,000 calls an hour.
        assert!(Duration::from_secs(3600).as_millis() / FETCH_INTERVAL.as_millis() < 5000);
    }
}
