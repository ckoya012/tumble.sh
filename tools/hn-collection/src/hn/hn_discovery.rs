//! HN candidate discovery and source-native cursor advancement.
use super::{
    HnThreadError, Item, Mode,
    hn_source::{HnSource, HnTransient},
    hn_tasks::{HnFetchTask, generation},
};
use crate::{Error, ingestion_session::IngestionSession};
use chrono::{Duration, Utc};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde_json::{Value, json};
use std::{collections::BTreeSet, ops::RangeInclusive};
use tumble_ingestion_state::*;

/// A story's score is treated as final this long after it was posted. Stories below
/// `min_score` are rechecked until then, and dropped after.
const SCORE_SETTLE_SECONDS: u64 = 2 * 86400;
/// How long to wait before rechecking a young story below `min_score`.
const SCORE_RECHECK_SECONDS: u32 = 6 * 3600;
/// Firebase can briefly return null for the newest IDs; IDs this far below the maximum that
/// are still null are treated as missing for good.
const NULL_ITEM_MARGIN: u64 = 100_000;

/// Where a candidate came from. Backfill scans every ID downward, so it reaches each story
/// directly and does not need to resolve comments up to their story.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Backfill,
    /// Incremental IDs and the `updates` feed: comments are resolved to refresh their thread.
    Live,
}
impl Origin {
    fn of(payload: &Value) -> Self {
        if payload["origin"] == "backfill" {
            Self::Backfill
        } else {
            Self::Live
        }
    }
    fn payload(self, id: u64) -> Value {
        match self {
            Self::Backfill => json!({"item_id":id,"origin":"backfill"}),
            Self::Live => json!({"item_id":id}),
        }
    }
}

/// True once an item is old enough that its score and parent chain will not change.
fn settled(time: Option<u64>) -> bool {
    let now = Utc::now().timestamp().max(0) as u64;
    time.is_some_and(|time| now.saturating_sub(time) >= SCORE_SETTLE_SECONDS)
}

/// Queue a fresh fetch of a known thread. Blocked threads accept no new work and are skipped.
async fn refresh_root(session: &IngestionSession, id: u64, reason: &str) -> Result<(), Error> {
    if session
        .context
        .store
        .document_blocked(&session.context.target, &id.to_string())
        .await?
    {
        return Ok(());
    }
    let bucket = Utc::now().timestamp() / 300;
    let task = HnFetchTask::Root {
        thread_id: id,
        generation: generation(&json!([reason, id, bucket])),
    };
    session
        .context
        .store
        .enqueue_jobs(&session.lease, &[task.job()?])
        .await?;
    Ok(())
}

/// The next window of `width` item IDs becomes durable candidates before the cursor moves, so
/// no source gap is discarded. Returns the window, or `None` once this direction is complete.
pub async fn discover_ids(
    session: &IngestionSession,
    mode: Mode,
    target: u64,
    width: u32,
    maximum: u64,
) -> Result<Option<RangeInclusive<u64>>, Error> {
    let store = &session.context.store;
    let count = store.admitted_documents(&session.context.target).await? as u64;
    if count >= target {
        return Ok(None);
    }
    let incremental = mode == Mode::Incremental;
    let name = if incremental {
        "incremental_next"
    } else {
        "backfill_next"
    };
    store
        .initialize_checkpoints(
            &session.lease,
            &[
                ("backfill_next".into(), json!(maximum)),
                (
                    "incremental_next".into(),
                    json!(maximum.checked_add(1).ok_or("HN cursor overflow")?),
                ),
            ],
        )
        .await?;
    let progress = store.read_progress(session.target().key()).await?;
    let expected = progress.resume_cursor.get(name).cloned();
    let cursor = expected
        .as_ref()
        .and_then(Value::as_u64)
        .ok_or("Invalid persisted HN native cursor; review required")?;
    if cursor == 0 || incremental && cursor > maximum {
        return Ok(None);
    }
    let (low, high, next) = if incremental {
        let high = cursor.saturating_add(u64::from(width) - 1).min(maximum);
        (
            cursor,
            high,
            high.checked_add(1).ok_or("HN cursor overflow")?,
        )
    } else {
        let low = cursor.saturating_sub(u64::from(width) - 1).max(1);
        (low, cursor, low - 1)
    };
    let origin = if incremental {
        Origin::Live
    } else {
        Origin::Backfill
    };
    let candidates: Vec<_> = (low..=high)
        .map(|id| DiscoveryCandidate {
            key: id.to_string(),
            payload: origin.payload(id),
            retry_at: Utc::now(),
        })
        .collect();
    for batch in candidates.chunks(1000) {
        store.save_candidates(&session.lease, batch).await?;
    }
    store
        .commit_discovery_batch(
            &session.lease,
            CursorAdvance {
                name: name.into(),
                expected,
                next: json!(next),
            },
            &[],
        )
        .await?;
    Ok(Some(low..=high))
}

/// The `updates` feed only lists the last few minutes of changes, so known threads are also
/// refreshed on a schedule: every 6 hours while under 3 days old (when most comments arrive),
/// then every 7 days until 30 days old. Older threads are refreshed only through `updates`.
const REFRESH_SCHEDULE: [(u32, u32, u32); 2] =
    [(6 * 3600, 3 * 86400, 100), (7 * 86400, 30 * 86400, 32)];

pub async fn schedule_refreshes(
    session: &IngestionSession,
    source: &HnSource,
    mode: Mode,
) -> Result<(), Error> {
    for (every, while_younger_than, limit) in REFRESH_SCHEDULE {
        for key in session
            .context
            .store
            .due_document_refreshes(
                &session.context.target,
                "hn_root:",
                every,
                while_younger_than,
                limit,
            )
            .await?
        {
            refresh_root(session, key.parse()?, "periodic").await?;
        }
    }
    if mode == Mode::Incremental {
        let ids: BTreeSet<_> = source.updates().await?.into_iter().collect();
        let rows: Vec<_> = ids
            .into_iter()
            .map(|id| DiscoveryCandidate {
                key: id.to_string(),
                payload: json!({"item_id":id}),
                retry_at: Utc::now(),
            })
            .collect();
        for batch in rows.chunks(1000) {
            session
                .context
                .store
                .save_candidates(&session.lease, batch)
                .await?;
        }
    }
    Ok(())
}

/// Resolve a new comment through its parent chain, including deleted intermediate nodes.
async fn resolve_root(
    session: &IngestionSession,
    source: &HnSource,
    mut item: Item,
) -> Result<RootResolution, Error> {
    let mut visited = BTreeSet::new();
    for _ in 0..10000 {
        if !visited.insert(item.id) {
            return Err(HnThreadError::skip(
                HnThreadError::INVALID_SOURCE_GRAPH,
                "HN ancestor cycle",
            ));
        }
        if session
            .context
            .store
            .document_exists(&session.context.target, &item.id.to_string())
            .await?
        {
            return Ok(RootResolution::Known(item.id));
        }
        if let Some(owner) = session
            .context
            .store
            .read_cached_record(
                &session.context.target,
                CacheKind::Source,
                &format!("hn_owner:{}", item.id),
            )
            .await?
        {
            let root = owner["thread_id"]
                .as_u64()
                .ok_or("Invalid cached HN owner")?;
            if session
                .context
                .store
                .document_exists(&session.context.target, &root.to_string())
                .await?
            {
                return Ok(RootResolution::Known(root));
            }
        }
        if item.kind == "story" {
            return Ok(RootResolution::Story(Box::new(item)));
        }
        let Some(parent) = item.parent else {
            return Ok(RootResolution::Unresolved);
        };
        let Some(next) = source.item(parent).await? else {
            return Ok(RootResolution::Unresolved);
        };
        item = next;
    }
    Err(HnThreadError::skip(
        HnThreadError::INVALID_SOURCE_GRAPH,
        "HN ancestor bound exceeded",
    ))
}
enum RootResolution {
    Known(u64),
    Story(Box<Item>),
    Unresolved,
}
/// What one due candidate needs, decided from Firebase and read-only PostgreSQL lookups.
enum Decision {
    Finish,
    /// Check again after this many seconds.
    Defer(u32),
    /// The item belongs to this known thread; incremental refreshes it.
    Known(u64),
    /// A qualifying story that is not admitted yet.
    Admit(Box<Item>),
}

async fn decide(
    session: &IngestionSession,
    source: &HnSource,
    id: u64,
    origin: Origin,
    min_score: u64,
    maximum: u64,
) -> Result<Decision, Error> {
    let decision = async {
        let Some(item) = source.item(id).await? else {
            return Ok(if id.saturating_add(NULL_ITEM_MARGIN) < maximum {
                Decision::Finish
            } else {
                Decision::Defer(300)
            });
        };
        // Backfill reaches every story by its own ID; skip comments, polls and jobs.
        if origin == Origin::Backfill && item.kind != "story" {
            return Ok(Decision::Finish);
        }
        let item_time = item.time;
        let resolution = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            resolve_root(session, source, item),
        )
        .await
        .map_err(|_| HnTransient { retry_after: 300 })??;
        Ok::<_, Error>(match resolution {
            RootResolution::Known(root) => Decision::Known(root),
            RootResolution::Story(root) if root.qualifies(min_score) => Decision::Admit(root),
            // Below min_score, deleted or dead: recheck while the score can still change.
            RootResolution::Story(root) if settled(root.time) => Decision::Finish,
            RootResolution::Story(_) => Decision::Defer(SCORE_RECHECK_SECONDS),
            RootResolution::Unresolved if settled(item_time) => Decision::Finish,
            RootResolution::Unresolved => Decision::Defer(300),
        })
    }
    .await;
    match decision {
        Err(error) => {
            if let Some(transient) = error.downcast_ref::<HnTransient>() {
                Ok(Decision::Defer(transient.retry_after))
            } else if let Some(skipped) = error.downcast_ref::<HnThreadError>() {
                eprintln!("HN item {id}: skipped, {skipped}");
                Ok(Decision::Finish)
            } else {
                Err(error)
            }
        }
        decision => decision,
    }
}

/// Admit one story: its document, root fetch job and the `hn_candidate` cursor commit together.
async fn admit_story(session: &IngestionSession, root: &Item, candidate: u64) -> Result<(), Error> {
    let stamp = root
        .time
        .filter(|time| *time > 0)
        .map(|time| {
            i64::try_from(time)
                .ok()
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .ok_or("Invalid HN source timestamp")
        })
        .transpose()?;
    let stamp = match session.context.kb.discovery.timestamp {
        tumble_catalog::SourceTimestamp::SourceCreatedAt => stamp,
        tumble_catalog::SourceTimestamp::CollectedAt => Some(Utc::now()),
        tumble_catalog::SourceTimestamp::PublishedAt => {
            return Err("HN cannot invent publisher publication dates".into());
        }
    };
    let task = HnFetchTask::Root {
        thread_id: root.id,
        generation: generation(&json!(["admitted", root])),
    };
    let progress = session
        .context
        .store
        .read_progress(session.context.target.key())
        .await?;
    session
        .context
        .store
        .commit_discovery_batch(
            &session.lease,
            CursorAdvance {
                name: "hn_candidate".into(),
                expected: progress.resume_cursor.get("hn_candidate").cloned(),
                next: json!(candidate),
            },
            &[SourceObservation {
                document_key: root.id.to_string(),
                payload: serde_json::to_value(task)?,
                source_timestamp: stamp,
            }],
        )
        .await?;
    Ok(())
}

/// Resolve up to 1,000 due candidates. Firebase reads and read-only lookups run `concurrency`
/// at a time; admissions then run one at a time, because each moves the `hn_candidate` cursor,
/// and the remaining outcomes are written in one batch each. True when any candidate was due.
pub async fn resolve_candidates(
    session: &IngestionSession,
    source: &HnSource,
    mode: Mode,
    target: u64,
    min_score: u64,
    concurrency: u32,
    maximum: u64,
) -> Result<bool, Error> {
    let store = &session.context.store;
    let due = store
        .due_candidate_payloads(&session.context.target, 1000)
        .await?;
    if due.is_empty() {
        return Ok(false);
    }
    let decisions: Vec<(u64, Origin, Decision)> = stream::iter(due)
        .map(|(key, payload)| async move {
            let id = key.parse::<u64>()?;
            let origin = Origin::of(&payload);
            let decision = decide(session, source, id, origin, min_score, maximum).await?;
            Ok::<_, Error>((id, origin, decision))
        })
        .buffer_unordered(concurrency as usize)
        .try_collect()
        .await?;

    let incremental = mode == Mode::Incremental;
    let mut finished = Vec::new();
    let mut deferred = Vec::new();
    let mut refresh = BTreeSet::new();
    let mut admitted = BTreeSet::new();
    let defer = |id: u64, origin: Origin, delay: u32| DiscoveryCandidate {
        key: id.to_string(),
        payload: origin.payload(id),
        retry_at: Utc::now() + Duration::seconds(i64::from(delay)),
    };
    for (id, origin, decision) in decisions {
        match decision {
            Decision::Finish => finished.push(id.to_string()),
            Decision::Defer(delay) => deferred.push(defer(id, origin, delay)),
            Decision::Known(root) => {
                if incremental {
                    refresh.insert(root);
                }
                finished.push(id.to_string());
            }
            // Another candidate of this step already admitted the story and queued its fetch.
            Decision::Admit(root) if admitted.contains(&root.id) => finished.push(id.to_string()),
            Decision::Admit(root)
                if store
                    .document_exists(&session.context.target, &root.id.to_string())
                    .await? =>
            {
                if incremental {
                    refresh.insert(root.id);
                }
                finished.push(id.to_string());
            }
            Decision::Admit(root) => {
                if store.admitted_documents(&session.context.target).await? as u64 >= target {
                    deferred.push(defer(id, origin, 86400));
                    continue;
                }
                admit_story(session, &root, id).await?;
                admitted.insert(root.id);
                finished.push(id.to_string());
            }
        }
    }
    for root in refresh {
        refresh_root(session, root, "updated").await?;
    }
    // Deferrals are durable before any candidate is acknowledged; keys are unique per step.
    if !deferred.is_empty() {
        store.save_candidates(&session.lease, &deferred).await?;
    }
    if !finished.is_empty() {
        store.finish_candidates(&session.lease, &finished).await?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backfill_origin_survives_a_deferral_payload() {
        let payload = Origin::Backfill.payload(7);
        assert!(Origin::of(&payload) == Origin::Backfill);
        assert!(Origin::of(&Origin::Live.payload(7)) == Origin::Live);
        // Candidates saved before origins existed, and `updates` items, resolve comments.
        assert!(Origin::of(&json!({"item_id":7})) == Origin::Live);
    }

    #[test]
    fn scores_settle_two_days_after_posting() {
        let now = Utc::now().timestamp() as u64;
        assert!(!settled(None));
        assert!(!settled(Some(now)));
        assert!(!settled(Some(now - SCORE_SETTLE_SECONDS + 60)));
        assert!(settled(Some(now - SCORE_SETTLE_SECONDS)));
        assert!(settled(Some(1)));
    }
}
