//! Recovery contracts used by HN; exercise the real store without providers.
use crate::support::*;
use chrono::{Duration, Utc};
use serde_json::json;
use tumble_ingestion_state::*;

#[tokio::test]
async fn unadmitted_candidates_survive_cursor_advance_and_replacement_fences_acknowledgement() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 2).await;
    let candidate = || DiscoveryCandidate {
        key: "missing_item".into(),
        payload: json!({"id":1}),
        retry_at: Utc::now() - Duration::days(1),
    };
    assert!(matches!(
        store
            .save_candidates(&lease, &[candidate(), candidate()])
            .await,
        Err(IngestionStateError::InvalidInput)
    ));
    store
        .save_candidates(
            &lease,
            &[
                candidate(),
                DiscoveryCandidate {
                    key: "future".into(),
                    payload: json!({"id":2}),
                    retry_at: Utc::now() + Duration::days(1),
                },
            ],
        )
        .await
        .unwrap();
    store
        .commit_discovery_batch(&lease, cursor(None, 100), &[])
        .await
        .unwrap();
    assert_eq!(store.admitted_documents(&target).await.unwrap(), 0);
    let pool = db.reopen_pool().await;
    let recovered = PgIngestionStore::new(pool.clone());
    assert_eq!(
        recovered.due_candidates(&target, 10).await.unwrap(),
        vec!["missing_item"]
    );
    assert_eq!(
        recovered
            .read_progress(target.key())
            .await
            .unwrap()
            .resume_cursor["forward"],
        100
    );
    db.expire_lease(target.key()).await;
    let replacement = recovered.acquire_worker_lease(&target, 60).await.unwrap();
    assert!(matches!(
        store
            .finish_candidates(&lease, &["missing_item".into()])
            .await,
        Err(IngestionStateError::LeaseLost)
    ));
    recovered
        .finish_candidates(&replacement, &["missing_item".into()])
        .await
        .unwrap();
    assert!(
        recovered
            .due_candidates(&target, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(recovered.admitted_documents(&target).await.unwrap(), 0);
    pool.close().await;
    db.cleanup().await;
}

#[tokio::test]
async fn frontier_readiness_and_staged_inputs_survive_restart_without_cached_vectors() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 2).await;
    assert!(!store.source_ready(&target, "missing").await.unwrap());
    store
        .commit_discovery_batch(&lease, cursor(None, 1), &[observation("a", 1)])
        .await
        .unwrap();
    let roots = store
        .claim_document_jobs(&lease, JobKind::Fetch, "a", 10)
        .await
        .unwrap();
    store
        .complete_jobs(
            &lease,
            &[success(&roots[0])],
            &[NewJob {
                document_key: "a".into(),
                kind: JobKind::Fetch,
                work_key: "child".into(),
                payload: json!({"id":2}),
            }],
        )
        .await
        .unwrap();
    assert!(!store.source_ready(&target, "a").await.unwrap());
    assert!(matches!(
        store
            .stage_document(&lease, "a", "one", None, &[chunk("hello")])
            .await,
        Err(IngestionStateError::NotReady)
    ));
    let children = store
        .claim_document_jobs(&lease, JobKind::Fetch, "a", 10)
        .await
        .unwrap();
    store
        .complete_jobs(&lease, &[success(&children[0])], &[])
        .await
        .unwrap();
    assert!(store.source_ready(&target, "a").await.unwrap());
    store
        .stage_document(&lease, "a", "one", None, &[chunk("hello")])
        .await
        .unwrap();
    assert!(matches!(
        store.prepare_publication(&lease, "a").await,
        Err(IngestionStateError::NotReady)
    ));
    let pool = db.reopen_pool().await;
    let recovered = PgIngestionStore::new(pool.clone());
    let staged = recovered
        .staged_revision(&target, "a")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(staged.revision, "one");
    assert_eq!(staged.chunks.len(), 1);
    assert_eq!(staged.chunks[0].text, "hello");
    assert_eq!(
        recovered
            .uncached_inputs(&target, &[staged.chunks[0].text.clone()])
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        recovered
            .desired_revision(&target, "a")
            .await
            .unwrap()
            .as_deref(),
        Some("one")
    );
    pool.close().await;
    db.cleanup().await;
}

#[tokio::test]
async fn bulk_cache_projection_rejects_oversized_reads_before_returning_payloads() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 1).await;
    let keys: Vec<_> = (0..3).map(|n| format!("node_{n}")).collect();
    for key in &keys {
        store
            .save_cached_records(
                &lease,
                &[CachedRecord {
                    kind: CacheKind::Source,
                    key: key.clone(),
                    payload: json!({"text":"x".repeat(3*1024*1024)}),
                    fetched_at: Utc::now(),
                    expires_at: None,
                }],
            )
            .await
            .unwrap();
    }
    assert!(matches!(
        store
            .read_cached_records(&target, CacheKind::Source, &keys)
            .await,
        Err(IngestionStateError::InvalidInput)
    ));
    let small = store
        .read_cached_records(&target, CacheKind::Source, &keys[..1])
        .await
        .unwrap();
    assert_eq!(small.len(), 1);
    assert_eq!(small[0].0, keys[0]);
    db.cleanup().await;
}

#[tokio::test]
async fn reviewed_recovery_fences_stale_operators_before_resume() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 2).await;
    let epoch = store.recovery_status(&target).await.unwrap()["epoch"]
        .as_i64()
        .unwrap();
    assert!(matches!(
        store
            .pause_inactive_target(&target, epoch, "incident:1")
            .await,
        Err(IngestionStateError::Conflict)
    ));
    db.expire_lease(target.key()).await;
    store
        .pause_inactive_target(&target, epoch, "incident:1")
        .await
        .unwrap();
    let reviewed_epoch = epoch + 1;
    assert!(matches!(
        store
            .resume_reviewed_target(&target, epoch, "incident:1")
            .await,
        Err(IngestionStateError::Conflict)
    ));
    store
        .resume_reviewed_target(&target, reviewed_epoch, "incident:reviewed")
        .await
        .unwrap();
    let evidence: Vec<String> = sqlx::query_scalar(
        "SELECT evidence_ref FROM kb_ingestion_recovery_audit WHERE action='resume'",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(evidence, vec!["incident:reviewed"]);
    assert!(matches!(
        store
            .commit_discovery_batch(&lease, cursor(None, 1), &[])
            .await,
        Err(IngestionStateError::LeaseLost)
    ));
    db.cleanup().await;
}

#[tokio::test]
async fn store_writes_give_up_on_a_held_target_lock_after_the_lock_timeout() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 2).await;
    let mut holder = db.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM kb_ingestion_targets WHERE kb_id=$1 AND target_id=$2 FOR UPDATE")
        .bind(target.key().kb_id())
        .bind(target.key().target_id())
        .execute(&mut *holder)
        .await
        .unwrap();
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(12),
        store.renew_worker_lease(&lease, 60),
    )
    .await
    .expect("lock_timeout must end the wait before the statement timeout");
    assert_eq!(result.unwrap_err(), IngestionStateError::Storage);
    assert!(started.elapsed() >= std::time::Duration::from_secs(4));
    holder.rollback().await.unwrap();
    store.renew_worker_lease(&lease, 60).await.unwrap();
    db.cleanup().await;
}
