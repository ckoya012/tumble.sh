//! HN root/comment fetching with bounded bulk PostgreSQL checkpoints.
use super::{
    HnThreadError, Item,
    hn_source::{HnSource, HnTransient},
    hn_tasks::{HnConstructTask, HnFetchTask, node_key, root_key},
};
use crate::{Error, ingestion_session::IngestionSession};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use tumble_ingestion_state::*;
/// Durable fetch attempts per item. Each attempt already retries in place (`HnSource`); between
/// attempts the job waits 60 s, doubling up to 1 hour, so the last one runs about 2 hours after
/// the first. Then the thread is blocked with `source_unavailable` and the run continues;
/// `ingestion-admin requeue-blocked --code source_unavailable` retries it.
const MAX_FETCH_ATTEMPTS: i64 = 8;

/// Seconds before durable attempt `attempts + 1`: at least the source's own cooldown.
fn fetch_retry_delay(attempts: i64, retry_after: u32) -> u32 {
    let backoff = 60u32 << (attempts.clamp(1, 7) - 1);
    backoff.min(3600).max(retry_after)
}

pub fn followup_comments(task: &HnFetchTask, item: Option<&Item>) -> Result<Vec<NewJob>, Error> {
    if let (HnFetchTask::Comment { parent_id, .. }, Some(item)) = (task, item)
        && (item.parent != Some(*parent_id)
            || !item.deleted && !item.dead && item.kind != "comment")
    {
        return Err(HnThreadError::skip(
            HnThreadError::INVALID_SOURCE_GRAPH,
            "HN comment parent/type mismatch",
        ));
    }
    let mut children = Vec::new();
    if let Some(item) = item {
        if item.kids.len() > 100000 {
            return Err(HnThreadError::skip(
                HnThreadError::THREAD_TOO_LARGE,
                "HN child frontier exceeds safety bound",
            ));
        }
        let mut seen = BTreeSet::new();
        for id in &item.kids {
            if *id == 0 || !seen.insert(*id) {
                return Err(HnThreadError::skip(
                    HnThreadError::INVALID_SOURCE_GRAPH,
                    "HN invalid/duplicate child edge",
                ));
            }
            children.push(
                HnFetchTask::Comment {
                    thread_id: task.root(),
                    generation: task.generation().into(),
                    item_id: *id,
                    parent_id: item.id,
                }
                .job()?,
            );
        }
    }
    if children.len() > 100000 {
        return Err(HnThreadError::skip(
            HnThreadError::THREAD_TOO_LARGE,
            "HN child frontier exceeds safety bound",
        ));
    }
    Ok(children)
}
/// A running root/comment job is the completeness barrier while all child jobs are persisted.
pub async fn fetch_source_jobs(
    session: &IngestionSession,
    source: &HnSource,
    limit: u32,
) -> Result<bool, Error> {
    let claims = session
        .context
        .store
        .claim_jobs(&session.lease, JobKind::Fetch, limit)
        .await?;
    if claims.is_empty() {
        return Ok(false);
    }
    let mut tasks = tokio::task::JoinSet::new();
    for claim in claims {
        let task = HnFetchTask::deserialize(&claim.payload)
            .map_err(|_| "Invalid persisted HN fetch job")?;
        if task.root().to_string() != claim.document_key {
            return Err("HN job/document identity mismatch".into());
        }
        let source = source.clone();
        tasks.spawn(async move {
            let item = source.item(task.item()).await;
            (claim, task, item)
        });
    }
    let mut records = Vec::new();
    let mut outcomes = Vec::new();
    let mut followups = Vec::new();
    let mut bytes = 0;
    let mut blocked = BTreeMap::new();
    while let Some(result) = tasks.join_next().await {
        let (claim, task, item) = result?;
        let item = match item {
            Ok(item) => item,
            Err(error) => {
                if let Some(transient) = error.downcast_ref::<HnTransient>() {
                    if claim.attempts >= MAX_FETCH_ATTEMPTS {
                        eprintln!(
                            "HN thread {}: item {} unavailable after {} attempts; thread skipped",
                            task.root(),
                            task.item(),
                            claim.attempts
                        );
                        let code = HnThreadError::SOURCE_UNAVAILABLE;
                        blocked.insert(claim.document_key.clone(), code);
                        outcomes.push((
                            claim,
                            JobOutcome::Blocked {
                                error_code: code.into(),
                            },
                        ));
                        continue;
                    }
                    let after_seconds = fetch_retry_delay(claim.attempts, transient.retry_after);
                    outcomes.push((
                        claim,
                        JobOutcome::Retry {
                            after_seconds,
                            error_code: "hn_transient".into(),
                        },
                    ));
                    continue;
                }
                return Err(error);
            }
        };
        match followup_comments(&task, item.as_ref()) {
            Ok(children) => followups.extend(children),
            Err(error) => {
                let Some(skipped) = error.downcast_ref::<HnThreadError>() else {
                    return Err(error);
                };
                eprintln!("HN thread {}: skipped, {skipped}", task.root());
                blocked.insert(claim.document_key.clone(), skipped.code);
                outcomes.push((
                    claim,
                    JobOutcome::Blocked {
                        error_code: skipped.code.into(),
                    },
                ));
                continue;
            }
        }
        let now = Utc::now();
        let raw = json!({"raw":item,"generation":task.generation()});
        let size = raw.to_string().len() + 1024;
        bytes += size;
        records.push(CachedRecord {
            kind: CacheKind::Source,
            key: format!("hn_owner:{}", task.item()),
            payload: json!({"thread_id":task.root()}),
            fetched_at: now,
            expires_at: None,
        });
        if matches!(task, HnFetchTask::Root { .. }) {
            bytes += size;
            records.push(CachedRecord {
                kind: CacheKind::Source,
                key: root_key(task.root()),
                payload: raw.clone(),
                fetched_at: now,
                expires_at: None,
            });
            let construct = HnConstructTask {
                thread_id: task.root(),
                generation: task.generation().into(),
            };
            followups.push(NewJob {
                document_key: task.root().to_string(),
                kind: JobKind::Construct,
                work_key: format!("hn_construct:{}", task.generation()),
                payload: serde_json::to_value(construct)?,
            });
        }
        records.push(CachedRecord {
            kind: CacheKind::Source,
            key: node_key(task.root(), task.generation(), task.item()),
            payload: raw,
            fetched_at: now,
            expires_at: None,
        });
        outcomes.push((
            claim,
            JobOutcome::Succeeded(json!({"available":item.is_some()})),
        ));
        if bytes >= 4 * 1024 * 1024 || followups.len() >= 1000 {
            checkpoint_results(session, &mut records, &mut outcomes, &mut followups).await?;
            bytes = 0;
        }
    }
    checkpoint_results(session, &mut records, &mut outcomes, &mut followups).await?;
    // Block the rest of each skipped thread's work only after every result is durable.
    for (document_key, code) in blocked {
        session
            .context
            .store
            .block_document_work(&session.lease, &document_key, code)
            .await?;
    }
    Ok(true)
}

async fn checkpoint_results(
    session: &IngestionSession,
    records: &mut Vec<CachedRecord>,
    outcomes: &mut Vec<(JobClaim, JobOutcome)>,
    followups: &mut Vec<NewJob>,
) -> Result<(), Error> {
    if outcomes.is_empty() {
        return Ok(());
    }
    let mut latest: BTreeMap<_, CachedRecord> = BTreeMap::new();
    for record in records.drain(..) {
        let key = (record.kind, record.key.clone());
        if latest
            .get(&key)
            .is_none_or(|old| old.fetched_at <= record.fetched_at)
        {
            latest.insert(key, record);
        }
    }
    let records: Vec<_> = latest.into_values().collect();
    let completions: Vec<_> = outcomes
        .iter()
        .map(|(claim, outcome)| JobCompletion {
            claim,
            outcome: outcome.clone(),
        })
        .collect();
    session
        .checkpoint_source(&records, &completions, followups)
        .await?;
    outcomes.clear();
    followups.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durable_fetch_retries_double_to_an_hour_and_respect_the_source_cooldown() {
        let delays: Vec<_> = (1..MAX_FETCH_ATTEMPTS)
            .map(|attempts| fetch_retry_delay(attempts, 60))
            .collect();
        assert_eq!(delays, [60, 120, 240, 480, 960, 1920, 3600]);
        assert_eq!(fetch_retry_delay(1, 7200), 7200);
    }
    #[test]
    fn deleted_comments_still_queue_descendants_and_wrong_parents_never_acknowledge() {
        let task = HnFetchTask::Comment {
            thread_id: 1,
            generation: "generation".into(),
            item_id: 2,
            parent_id: 1,
        };
        let deleted = Item {
            id: 2,
            parent: Some(1),
            deleted: true,
            kids: vec![3],
            ..Item::default()
        };
        let jobs = followup_comments(&task, Some(&deleted)).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].document_key, "1");
        assert_eq!(jobs[0].payload["item_id"], 3);
        assert_eq!(jobs[0].payload["parent_id"], 2);
        assert_eq!(
            HnFetchTask::deserialize(&jobs[0].payload).unwrap().item(),
            3
        );
        let wrong = Item {
            parent: Some(99),
            ..deleted
        };
        assert!(followup_comments(&task, Some(&wrong)).is_err());
    }
}
