//! Standalone acquisition draft: official HN stories and recursive comment trees.
//! Not wired into any worker, registry, budget, embedding or publication path.
#![forbid(unsafe_code)]

use clap::Parser;
use reqwest::{Client, redirect::Policy};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type ExportResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const FIREBASE_BASE: &str = "https://hacker-news.firebaseio.com/v0";
const MAX_ITEM_BYTES: usize = 4 * 1024 * 1024;

#[derive(Parser)]
#[command(about = "Export raw HN threads/comments locally; never embed or publish")]
struct FirebaseExportArgs {
    /// Inclusive discovery range. Comment IDs are resolved to their root story.
    #[arg(long)]
    from_id: Option<u64>,
    #[arg(long)]
    through_id: Option<u64>,
    /// Alternative: refresh these story IDs (one decimal ID per line).
    #[arg(long)]
    story_ids: Option<PathBuf>,
    /// Must not exist. Failure leaves a .partial directory for diagnosis.
    #[arg(long)]
    output: PathBuf,
    #[arg(long, default_value_t = 2)]
    min_score: u64,
    /// Sequential requests, paced conservatively; not an official HN limit.
    #[arg(long, default_value_t = 500)]
    interval_ms: u64,
    /// Includes retries, parent lookups and comment traversal; exhaustion fails.
    #[arg(long, default_value_t = 100_000)]
    max_requests: u64,
    #[arg(long, default_value_t = 100_000)]
    max_items_per_thread: usize,
}

struct FirebaseAcquisition {
    client: Client,
    interval: Duration,
    requests_left: u64,
}
impl FirebaseAcquisition {
    async fn fetch_item(&mut self, id: u64) -> ExportResult<Value> {
        for attempt in 0..4u32 {
            if self.requests_left == 0 {
                return Err(
                    "Firebase export request bound exhausted; no checkpoint committed".into(),
                );
            }
            self.requests_left -= 1;
            tokio::time::sleep(self.interval).await;
            let response = self
                .client
                .get(format!("{FIREBASE_BASE}/item/{id}.json"))
                .send()
                .await;
            let retry = match response {
                Ok(mut response) => {
                    let status = response.status();
                    if status.is_success() {
                        let mut bytes = Vec::new();
                        while let Some(chunk) = response.chunk().await? {
                            if bytes.len() + chunk.len() > MAX_ITEM_BYTES {
                                return Err("Firebase item exceeds response bound".into());
                            }
                            bytes.extend_from_slice(&chunk);
                        }
                        let item: Value = serde_json::from_slice(&bytes)?;
                        if !item.is_null() && item.get("id").and_then(Value::as_u64) != Some(id) {
                            return Err("Firebase returned mismatched item identity".into());
                        }
                        return Ok(item);
                    }
                    if status.as_u16() != 429 && !status.is_server_error() {
                        return Err(format!("Firebase export HTTP {status}").into());
                    }
                    let seconds = response
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(1 << attempt);
                    if seconds > 300 {
                        return Err("Firebase cooldown exceeds bound; retry export later".into());
                    }
                    seconds
                }
                Err(_) => 1 << attempt,
            };
            if attempt == 3 {
                return Err("Firebase export retries exhausted".into());
            }
            tokio::time::sleep(Duration::from_secs(retry)).await;
        }
        Err("Firebase export request failed".into())
    }

    async fn resolve_story(&mut self, start: u64) -> ExportResult<Option<(u64, Value)>> {
        let mut id = start;
        let mut seen = HashSet::new();
        for _ in 0..1024 {
            if !seen.insert(id) {
                return Err("Firebase parent cycle; export incomplete".into());
            }
            let item = self.fetch_item(id).await?;
            if item.is_null() {
                return Ok(None);
            }
            if item["type"].as_str() == Some("story") {
                return Ok(Some((id, item)));
            }
            match item["parent"].as_u64() {
                Some(parent) if parent > 0 => id = parent,
                _ => return Ok(None),
            }
        }
        Err("Firebase parent depth bound exceeded".into())
    }

    async fn export_thread(
        &mut self,
        story_id: u64,
        root: Value,
        writer: &mut BufWriter<std::fs::File>,
        limit: usize,
    ) -> ExportResult<(u64, u64)> {
        let mut pending = vec![(story_id, None, Some(root))];
        let mut seen = HashSet::new();
        let (mut items, mut unavailable) = (0, 0);
        while let Some((id, parent, supplied)) = pending.pop() {
            if !seen.insert(id) {
                return Err("Firebase duplicate/cyclic child edge; export incomplete".into());
            }
            if seen.len() > limit {
                return Err("Firebase thread item bound exceeded".into());
            }
            let raw = match supplied {
                Some(item) => item,
                None => self.fetch_item(id).await?,
            };
            if raw.is_null() {
                unavailable += 1;
            } else {
                if let Some(expected) = parent
                    && raw["parent"].as_u64() != Some(expected)
                {
                    return Err("Firebase child parent mismatch; export incomplete".into());
                }
                if let Some(kids) = raw.get("kids") {
                    let kids = kids.as_array().ok_or("Malformed Firebase kids array")?;
                    for kid in kids.iter().rev() {
                        let child = kid
                            .as_u64()
                            .filter(|id| *id > 0)
                            .ok_or("Invalid Firebase child ID")?;
                        if pending.len() >= limit {
                            return Err("Firebase frontier bound exceeded".into());
                        }
                        pending.push((child, Some(id), None));
                    }
                }
            }
            // Keep deleted/dead nodes AND their children, HTML, IDs and provenance.
            serde_json::to_writer(
                &mut *writer,
                &json!({
                    "source":"hn_firebase", "story_id":story_id, "item_id":id,
                    "expected_parent":parent, "fetched_at_unix":unix_seconds()?, "raw":raw
                }),
            )?;
            writer.write_all(b"\n")?;
            items += 1;
        }
        Ok((items, unavailable))
    }
}

fn unix_seconds() -> ExportResult<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

#[tokio::main]
async fn main() -> ExportResult<()> {
    let args = FirebaseExportArgs::parse();
    let ids: Box<dyn Iterator<Item = u64>> = match (&args.story_ids, args.from_id, args.through_id)
    {
        (None, Some(from), Some(through))
            if from > 0 && through >= from && through - from < 1_000_000 =>
        {
            Box::new(from..=through)
        }
        (Some(path), None, None) => {
            if fs::metadata(path)?.len() > 16 * 1024 * 1024 {
                return Err("Story-ID file exceeds 16MiB".into());
            }
            let text = fs::read_to_string(path)?;
            if text.len() > 16 * 1024 * 1024 {
                return Err("Story-ID file exceeds 16MiB".into());
            }
            let ids = text
                .lines()
                .map(|line| line.trim().parse::<u64>())
                .collect::<Result<Vec<_>, _>>()?;
            if ids.contains(&0) {
                return Err("Story IDs must be positive".into());
            }
            Box::new(ids.into_iter())
        }
        _ => {
            return Err(
                "Choose --story-ids OR a positive inclusive --from-id/--through-id range".into(),
            );
        }
    };
    if args.max_requests == 0 || args.max_items_per_thread == 0 || args.interval_ms == 0 {
        return Err("Request, item and pacing bounds must be positive".into());
    }
    let partial = args.output.with_extension("partial");
    if args.output.exists() || partial.exists() || partial == args.output {
        return Err("Export destination or partial directory already exists".into());
    }
    // No inherited credentials, proxies or redirect-following on this public client.
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(60))
        .build()?;
    fs::create_dir(&partial)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(partial.join("items.jsonl"))?;
    let mut writer = BufWriter::new(file);
    let mut discovery = BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(partial.join("discovery.jsonl"))?,
    );
    let mut source = FirebaseAcquisition {
        client,
        interval: Duration::from_millis(args.interval_ms),
        requests_left: args.max_requests,
    };
    let (mut threads, mut items, mut unavailable, mut unresolved) = (0u64, 0u64, 0u64, 0u64);
    let mut roots = HashSet::new();
    let mut last_scanned_id = None;
    for id in ids {
        let resolved = if args.story_ids.is_some() {
            let root = source.fetch_item(id).await?;
            if root["type"].as_str() != Some("story") {
                return Err("Explicit story ID unavailable/not a story; export incomplete".into());
            }
            Some((id, root))
        } else {
            source.resolve_story(id).await?
        };
        last_scanned_id = Some(id);
        serde_json::to_writer(
            &mut discovery,
            &json!({
                "scanned_id":id, "resolved_story_id":resolved.as_ref().map(|(id,_)|*id),
                "observed_at_unix":unix_seconds()?
            }),
        )?;
        discovery.write_all(b"\n")?;
        let Some((story_id, root)) = resolved else {
            unresolved += 1;
            continue;
        };
        // Explicit refreshes bypass score filtering so old low-score threads are retained.
        if args.story_ids.is_none() && root["score"].as_u64().unwrap_or(0) < args.min_score {
            continue;
        }
        if !roots.insert(story_id) {
            continue;
        }
        let (count, missing) = source
            .export_thread(story_id, root, &mut writer, args.max_items_per_thread)
            .await?;
        items += count;
        unavailable += missing;
        threads += 1;
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    discovery.flush()?;
    discovery.get_ref().sync_all()?;
    let manifest = json!({
        "source":"hn_firebase", "completed_at_unix":unix_seconds()?,
        "from_id":args.from_id, "through_id":args.through_id, "last_scanned_id":last_scanned_id,
        "threads_exported":threads, "items_exported":items, "unavailable_items":unavailable,
        "unresolved_discovery_items":unresolved, "requests_made":args.max_requests-source.requests_left,
        "coverage_verified":false, "live_ingestion_checkpoint_advanced":false,
        "notes":"Mutable source observations, not an atomic snapshot. No article bodies fetched."
    });
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(partial.join("manifest.json"))?;
    serde_json::to_writer_pretty(&mut file, &manifest)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    fs::rename(partial, args.output)?;
    Ok(())
}
