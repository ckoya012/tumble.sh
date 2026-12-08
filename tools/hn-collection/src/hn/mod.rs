//! HN `incremental`, `backfill` and `report` over one provisioned PostgreSQL target.
//!
//! Both ingestion commands fetch, build and stage threads in the same run and have no document,
//! per-run or runtime limit. They share one target lease, so they never run at the same time.
//! Both work in windows: `--batch-size` item IDs are resolved, fetched and built before the next
//! window is discovered, so queued work stays bounded by the batch size and not by the backlog.
//! Vectors come from OpenAI batches: between windows and before exiting, the run collects
//! finished batches, publishes every thread whose vectors are complete and submits new batches.
//! A thread is therefore searchable once its batch finishes and a later run collects it.
mod hn_construct;
mod hn_discovery;
mod hn_frontier;
mod hn_model;
mod hn_source;
mod hn_tasks;

use crate::{
    Error,
    ingestion_session::{BatchLimits, EmbeddingMode, IngestionContext, PreparedIngestion},
};
use chrono::{DateTime, Utc};
use hn_model::Item;
pub use hn_model::{Embeddings, HnThreadError, Mode, TargetArgs};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, path::PathBuf, time::Duration};
use tumble_catalog::{HnAdapterOptions, IngestionAdapter};
use tumble_ingestion_adapters::PublicationLayout;
use tumble_operator_io::{operator_environment, operator_lookup, operator_path};

const FORMAT: &str = "hn_threads_v1";
/// Concurrent Firebase requests and candidate resolutions.
const HN_CONCURRENCY: u32 = 32;
/// Fetch jobs claimed per step; `HN_CONCURRENCY` of them run at a time.
const FETCH_CLAIM: u32 = 256;
/// Unfinished jobs that may wait for a later retry while the next window starts, and while a
/// run still counts as caught up. More than this means a wide failure, so the run waits.
const STRAGGLER_JOBS: i64 = 64;
/// How often a run checks OpenAI batches, publishes ready threads and submits new batches.
const PUMP_INTERVAL: Duration = Duration::from_secs(60);
/// Backfill discovers more item IDs only while fewer threads than this wait for vectors, so
/// PostgreSQL holds a bounded amount of staged text while batches run.
const MAX_STAGED_THREADS: i64 = 10_000;
/// Linked article response size cap; larger articles are skipped, the thread is kept.
const MAX_ARTICLE_BYTES: u64 = 4 * 1024 * 1024;

/// Target identity (entrypoint, flat legacy row layout); recovery must open the target with it.
pub fn profile() -> (&'static str, PublicationLayout) {
    tumble_ingestion_session::adapter_profile(&IngestionAdapter::HnFirebase(HnAdapterOptions {
        min_score: 0,
    }))
}

/// Configuration and credentials resolved once, from the environment or `<root>/.env`.
struct Resolved {
    prepared: PreparedIngestion,
    settings: HashMap<String, String>,
    embedding_key_env: String,
    publication_key_env: String,
    batch_limits: BatchLimits,
    /// Synchronous mode with its pace, used when a run asks for `--embeddings sync`.
    sync_mode: EmbeddingMode,
}

fn resolve(root: &Path, args: &TargetArgs) -> Result<Resolved, Error> {
    let base = operator_environment(root, &["KB_CONFIG_PATH"])?;
    let config: PathBuf = args
        .kb_config
        .clone()
        .or_else(|| base.get("KB_CONFIG_PATH").map(PathBuf::from))
        .ok_or("--kb-config or KB_CONFIG_PATH required")?;
    let (entrypoint, layout) = profile();
    let lookup = operator_lookup(root);
    let prepared = PreparedIngestion::from_file_with_env(
        &operator_path(root, &config),
        &args.kb,
        &args.target_id,
        entrypoint,
        layout,
        &lookup,
    )?;
    let batch_limits = BatchLimits::from_env(&lookup)?;
    let sync_mode = EmbeddingMode::sync_from_env(&lookup)?;
    let embedding_key_env = prepared.services.openai.api_key_env.clone();
    let publication_key_env = prepared.services.turbopuffer.api_key_env.clone();
    let settings = operator_environment(
        root,
        &["DATABASE_URL", &embedding_key_env, &publication_key_env],
    )?;
    Ok(Resolved {
        prepared,
        settings,
        embedding_key_env,
        publication_key_env,
        batch_limits,
        sync_mode,
    })
}

impl Resolved {
    fn credential(&self, name: &str) -> Result<&str, Error> {
        self.settings
            .get(name)
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("{name} required in the environment or .env").into())
    }
    async fn connect(self) -> Result<IngestionContext, Error> {
        let database_url = self.credential("DATABASE_URL")?.to_owned();
        IngestionContext::connect_prepared(self.prepared, &database_url).await
    }
}

fn min_score(context: &IngestionContext) -> Result<u64, Error> {
    match &context.kb.ingestion {
        IngestionAdapter::HnFirebase(settings) => Ok(settings.min_score),
        _ => Err("Selected knowledge base does not use the hn_firebase adapter".into()),
    }
}

/// The provisioning marker must name this exact target and namespace.
async fn require_handoff(context: &IngestionContext) -> Result<(), Error> {
    let handoff = context
        .store
        .read_cached_record(
            &context.target,
            tumble_ingestion_state::CacheKind::Adapter,
            tumble_ingestion_session::HN_HANDOFF_KEY,
        )
        .await?
        .ok_or(
            "HN target is not provisioned: run `tumble-ops provision-target` for this target first",
        )?;
    if handoff["state_reconciled"] != true
        || handoff["target_id"].as_str() != Some(context.target.key().target_id())
        || handoff["namespace"].as_str() != Some(context.kb.namespace.as_str())
    {
        return Err("HN provisioning marker does not match this target and namespace".into());
    }
    Ok(())
}

/// Read-only progress report; opens no lease and no provider client.
pub async fn report(root: &Path, args: TargetArgs) -> Result<(), Error> {
    let resolved = resolve(root, &args)?;
    let context = resolved.connect().await?;
    let result = async {
        min_score(&context)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&hn_report(&context).await?)?
        );
        Ok(())
    }
    .await;
    context.pool.close().await;
    result
}

/// `incremental` or `backfill`, `batch_size` item IDs at a time. `stop_at` applies to backfill
/// only.
pub async fn run(
    root: &Path,
    args: TargetArgs,
    mode: Mode,
    batch_size: u32,
    stop_at: Option<DateTime<Utc>>,
    dry_run: bool,
    embeddings: Embeddings,
) -> Result<(), Error> {
    let resolved = resolve(root, &args)?;
    let batch_limits = resolved.batch_limits;
    let embedding_mode = match embeddings {
        Embeddings::Batch => EmbeddingMode::Batch,
        Embeddings::Sync => resolved.sync_mode,
    };
    let embedding_key = resolved.credential(&resolved.embedding_key_env)?.to_owned();
    let publication_key = resolved
        .credential(&resolved.publication_key_env)?
        .to_owned();
    let context = resolved.connect().await?;
    let min_score = match min_score(&context) {
        Ok(score) => score,
        Err(error) => {
            context.pool.close().await;
            return Err(error);
        }
    };
    if let Err(error) = require_handoff(&context).await {
        context.pool.close().await;
        return Err(error);
    }
    let deadline = match stop_at {
        None => None,
        Some(stop_at) => match (stop_at - Utc::now()).to_std() {
            Ok(remaining) if !remaining.is_zero() => Some(tokio::time::Instant::now() + remaining),
            _ => {
                eprintln!("HN backfill: --stop-at {stop_at} has passed; nothing to do");
                context.pool.close().await;
                return Ok(());
            }
        },
    };
    if dry_run {
        let result = dry_run_plan(&context, mode, batch_size, stop_at).await;
        context.pool.close().await;
        return result;
    }

    let session = context
        .start_with_credentials(&embedding_key, &publication_key)
        .await?
        .with_batch_limits(batch_limits)
        .with_embedding_mode(embedding_mode);
    eprintln!("HN {mode:?}: embeddings {embedding_mode:?}");

    let stop_requested = stop_signal();
    let result = async {
        let source = hn_source::HnSource::new(HN_CONCURRENCY)?;
        let crawler = crate::article::Crawler::new(Duration::from_millis(500));
        let limit = session.context.kb.policy.admission_limit() as u64;
        let maximum = source.maximum().await?;

        hn_discovery::schedule_refreshes(&session, &source, mode).await?;

        let stop_reason = || {
            if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                Some("--stop-at reached")
            } else if stop_requested.load(std::sync::atomic::Ordering::Relaxed) {
                Some("stop signal received")
            } else {
                None
            }
        };
        // Collect, publish and submit embedding batches at most every PUMP_INTERVAL.
        let mut pumped_at: Option<tokio::time::Instant> = None;
        let pump = |pumped_at: &mut Option<tokio::time::Instant>, force: bool| {
            let due = force || pumped_at.is_none_or(|at| at.elapsed() >= PUMP_INTERVAL);
            if due {
                *pumped_at = Some(tokio::time::Instant::now());
            }
            let session = &session;
            async move {
                if !due {
                    return Ok::<bool, Error>(false);
                }
                let progress = session.pump_embeddings().await?;
                if progress.changed() {
                    eprintln!(
                        "HN embeddings: {} batches collected ({} vectors, {} refused), {} embedded now, {} threads published, {} batches submitted ({} inputs), {} open",
                        progress.collected_batches,
                        progress.stored_vectors - progress.embedded_now,
                        progress.refused_inputs,
                        progress.embedded_now,
                        progress.published_documents,
                        progress.submitted_batches,
                        progress.submitted_inputs,
                        progress.open_batches
                    );
                }
                Ok(progress.changed())
            }
        };
        let mut discovery_done = false;
        let mut batches = 0u64;
        'run: loop {
            if let Some(reason) = stop_reason() {
                eprintln!("HN {mode:?}: {reason}; progress saved for the next run");
                break;
            }
            let started = tokio::time::Instant::now();
            // 1. The next window of `batch_size` item IDs becomes durable candidates, but only
            //    once the previous window is built, except for a few jobs waiting to retry.
            //    Backfill also waits while too many built threads wait for vectors.
            let (queued_fetches, queued_threads) = session
                .context
                .store
                .unfinished_job_counts(&session.context.target)
                .await?;
            let settled = queued_fetches + queued_threads <= STRAGGLER_JOBS;
            let waiting_for_vectors = mode == Mode::Backfill
                && session
                    .context
                    .store
                    .embedding_backlog(&session.context.target)
                    .await?
                    .staged_documents
                    >= MAX_STAGED_THREADS;
            let mut window = None;
            if settled && !waiting_for_vectors && !discovery_done {
                window =
                    hn_discovery::discover_ids(&session, mode, limit, batch_size, maximum).await?;
                discovery_done = window.is_none();
            }

            // 2. Drain the window: resolve its candidates, fetch every comment tree, then build
            //    and stage one thread at a time. A later stage runs only when the earlier ones
            //    have nothing due, so a thread is built after its whole frontier is fetched.
            //    Candidates deferred to later (score rechecks) do not hold the window back.
            let mut threads = 0u64;
            let mut progressed_any = false;
            loop {
                if let Some(reason) = stop_reason() {
                    eprintln!("HN {mode:?}: {reason}; progress saved for the next run");
                    break 'run;
                }
                session
                    .context
                    .store
                    .renew_worker_lease(&session.lease, 3600)
                    .await?;
                let progressed = hn_discovery::resolve_candidates(
                    &session,
                    &source,
                    mode,
                    limit,
                    min_score,
                    HN_CONCURRENCY,
                    maximum,
                )
                .await?
                    || hn_frontier::fetch_source_jobs(&session, &source, FETCH_CLAIM).await?
                    || {
                        let built = hn_construct::construct_next(
                            &session,
                            &crawler,
                            MAX_ARTICLE_BYTES,
                            min_score,
                        )
                        .await?;
                        threads += u64::from(built);
                        built
                    };
                if !progressed {
                    break;
                }
                progressed_any = true;
                // Long windows still submit and collect batches while they run.
                pump(&mut pumped_at, false).await?;
            }
            if let Some(window) = &window {
                batches += 1;
                eprintln!(
                    "HN {mode:?} window {batches}: items {}..={}, {threads} thread builds, {:.1}s",
                    window.start(),
                    window.end(),
                    started.elapsed().as_secs_f64()
                );
            }

            // 3. Submit the window's missing vectors and publish what is ready.
            let caught_up = !progressed_any && settled && discovery_done;
            let pumped = pump(&mut pumped_at, window.is_some() || caught_up).await?;
            if caught_up {
                // Open batches stay at OpenAI; the next run collects and publishes them.
                break;
            }
            if !progressed_any && !pumped {
                // Only retries or batches scheduled for later remain; wait instead of polling hot.
                tokio::time::sleep(Duration::from_secs(if waiting_for_vectors { 15 } else { 1 }))
                    .await;
            }
        }

        println!(
            "{}",
            serde_json::to_string_pretty(&hn_report(&session.context).await?)?
        );
        Ok::<(), Error>(())
    }
    .await;

    if result
        .as_ref()
        .err()
        .is_some_and(|error| error.downcast_ref::<hn_source::HnTransient>().is_some())
    {
        let _ = session
            .context
            .store
            .release_worker_lease(session.lease)
            .await;
        session.context.pool.close().await;
        return result;
    }

    session.finish(result).await
}

/// SIGTERM (`docker stop`) or Ctrl-C asks the loop to stop after its current step, so the
/// lease is released instead of being held until it expires.
fn stop_signal() -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let set = flag.clone();
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let Ok(mut terminate) = signal(SignalKind::terminate()) else {
                return;
            };
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
        eprintln!("HN: stopping after the current step");
        set.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    flag
}

/// Print what a run would do from the stored cursors and HN's current maximum item ID.
/// Writes nothing, takes no lease and calls no embedding or vector service.
async fn dry_run_plan(
    context: &IngestionContext,
    mode: Mode,
    batch_size: u32,
    stop_at: Option<DateTime<Utc>>,
) -> Result<(), Error> {
    let source = hn_source::HnSource::new(HN_CONCURRENCY)?;
    let maximum = source.maximum().await?;
    let progress = context.store.read_progress(context.target.key()).await?;
    let cursor = |name: &str| progress.resume_cursor.get(name).and_then(Value::as_u64);
    let (backfill_next, incremental_next) = (
        cursor("backfill_next").unwrap_or(maximum),
        cursor("incremental_next").unwrap_or(maximum + 1),
    );
    let plan = match mode {
        Mode::Incremental => json!({
            "command": "incremental",
            "scan_item_ids": if incremental_next <= maximum { json!([incremental_next, maximum]) } else { Value::Null },
            "updates_feed_items": source.updates().await?.len(),
        }),
        Mode::Backfill => json!({
            "command": "backfill",
            "scan_item_ids_descending": if backfill_next > 0 { json!([backfill_next, 1]) } else { Value::Null },
            "stop_at": stop_at,
        }),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "dry_run": true,
            "first_run": progress.resume_cursor.get("backfill_next").is_none(),
            "hn_maximum_item": maximum,
            "batch_size": batch_size,
            "plan": plan,
            "report": hn_report(context).await?,
        }))?
    );
    Ok(())
}

async fn hn_report(context: &IngestionContext) -> Result<Value, Error> {
    let mut report = context.store.pipeline_report(&context.target).await?;
    let score = min_score(context)?;
    report["target"] = json!({
        "namespace": context.kb.namespace,
        "region": context.region,
        "model": context.kb.embedding.model,
        "embedding_provider": context.kb.embedding.provider,
        "provider_precision": context.kb.embedding.precision,
        "dimensions": context.kb.embedding.dimensions,
        "format": FORMAT,
        "min_score": score,
        "max_documents": context.kb.policy.max_documents,
    });
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_threshold_and_comment_visibility_are_independent() {
        let mut story = Item {
            id: 1,
            kind: "story".into(),
            score: Some(1),
            ..Item::default()
        };
        assert!(!story.qualifies(2));
        story.score = Some(2);
        assert!(story.qualifies(2));

        let comment = Item {
            id: 2,
            kind: "comment".into(),
            text: Some("<p>Useful reply</p>".into()),
            ..Item::default()
        };
        assert_eq!(comment.visible_text(), "Useful reply");
        assert!(!comment.qualifies(2));

        let deleted = Item {
            deleted: true,
            ..comment
        };
        assert!(deleted.visible_text().is_empty());
    }
}
