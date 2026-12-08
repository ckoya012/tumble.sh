use crate::support::*;
use chrono::DateTime;
use serde_json::json;
use tumble_ingestion_state::*;
#[tokio::test]
async fn registration_pins_namespaces_models_and_caps() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let store = db.store();
    let target = store
        .register_target(target_definition("archive", "one", 1))
        .await
        .unwrap();
    assert!(
        store
            .register_target(target_definition("archive", "one", 1))
            .await
            .is_ok()
    );
    assert!(matches!(
        store
            .register_target(target_definition("archive", "one", 2))
            .await,
        Err(IngestionStateError::TargetMismatch)
    ));
    let mut changed_model = target_definition("archive", "one", 1);
    changed_model.embedding =
        EmbeddingSpace::new("other-model", "test-provider", "bf16", 2).unwrap();
    assert!(matches!(
        store.register_target(changed_model).await,
        Err(IngestionStateError::TargetMismatch)
    ));
    let mut changed_policy = target_definition("archive", "one", 1);
    changed_policy.source_identity = json!({"adapter":"different"});
    assert!(matches!(
        store.register_target(changed_policy).await,
        Err(IngestionStateError::TargetMismatch)
    ));
    let mut changed = target_definition("another_archive", "two", 1);
    changed.namespace = "one".into();
    assert!(matches!(
        store.register_target(changed).await,
        Err(IngestionStateError::TargetMismatch)
    ));
    assert_eq!(store.admitted_documents(&target).await.unwrap(), 0);
    assert!(
        store
            .open_registered_target(target_definition("archive", "one", 1))
            .await
            .is_ok()
    );
    assert!(matches!(
        store
            .open_registered_target(target_definition("archive", "missing", 1))
            .await,
        Err(IngestionStateError::TargetMismatch)
    ));

    // A target registered before budgets were removed keeps its saved budget and still opens.
    sqlx::query("INSERT INTO kb_ingestion_budgets(budget_id,ledger_identity,limit_nanos) VALUES('old','old-ledger',1)")
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE kb_ingestion_targets SET budget_id='old',identity=identity||jsonb_build_object('budget_id','old')")
        .execute(&db.pool)
        .await
        .unwrap();
    let definition = target_definition("archive", "one", 1);
    store
        .open_registered_target(definition.clone())
        .await
        .unwrap();
    store.register_target(definition).await.unwrap();

    db.cleanup().await;
}

#[tokio::test]
async fn worker_generation_recovery_fences_old_claims_and_never_advances_a_rejected_cursor() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 2).await;
    store
        .commit_discovery_batch(&lease, cursor(None, 10), &[observation("a", 1)])
        .await
        .unwrap();
    let claims = store.claim_jobs(&lease, JobKind::Fetch, 10).await.unwrap();
    assert_eq!(claims.len(), 1);
    assert!(matches!(
        store.acquire_worker_lease(&target, 60).await,
        Err(IngestionStateError::LeaseBusy)
    ));
    db.expire_lease(target.key()).await;
    assert!(matches!(
        store.renew_worker_lease(&lease, 60).await,
        Err(IngestionStateError::LeaseLost)
    ));
    let fresh = store.acquire_worker_lease(&target, 60).await.unwrap();
    assert!(matches!(
        store
            .complete_jobs(&lease, &[success(&claims[0])], &[])
            .await,
        Err(IngestionStateError::LeaseLost)
    ));
    let recovered = store.claim_jobs(&fresh, JobKind::Fetch, 10).await.unwrap();
    assert_eq!(recovered[0].job_id, claims[0].job_id);
    assert_eq!(recovered[0].attempts, 2);
    assert!(matches!(
        store
            .complete_jobs(&fresh, &[success(&claims[0])], &[])
            .await,
        Err(IngestionStateError::StaleJob)
    ));
    store
        .complete_jobs(&fresh, &[success(&recovered[0])], &[])
        .await
        .unwrap();
    assert!(
        store
            .claim_jobs(&fresh, JobKind::Fetch, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        store
            .commit_discovery_batch(
                &fresh,
                cursor(Some(10), 20),
                &[observation("b", 2), observation("c", 3)]
            )
            .await,
        Err(IngestionStateError::TargetLimit)
    ));
    let progress = store.read_progress(target.key()).await.unwrap();
    assert_eq!(progress.resume_cursor["forward"], 10);
    assert!(!progress.coverage_verified);
    assert_eq!(store.admitted_documents(&target).await.unwrap(), 1);
    assert!(
        store
            .claim_jobs(&fresh, JobKind::Fetch, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        store
            .commit_discovery_batch(&fresh, cursor(Some(9), 20), &[])
            .await,
        Err(IngestionStateError::CursorConflict)
    ));
    store
        .commit_discovery_batch(&fresh, cursor(Some(10), 20), &[observation("b", 2)])
        .await
        .unwrap();
    assert_eq!(
        store
            .read_progress(target.key())
            .await
            .unwrap()
            .source_to
            .unwrap()
            .timestamp(),
        2
    );
    store
        .pause_target(&fresh, "provider_mismatch")
        .await
        .unwrap();
    assert!(matches!(
        store.acquire_worker_lease(&target, 60).await,
        Err(IngestionStateError::TargetPaused)
    ));
    assert!(matches!(
        store.renew_worker_lease(&fresh, 60).await,
        Err(IngestionStateError::LeaseLost)
    ));
    assert_eq!(
        store
            .read_progress(target.key())
            .await
            .unwrap()
            .resume_cursor["forward"],
        20
    );
    db.cleanup().await;
}

#[tokio::test]
async fn simultaneous_discovery_batches_cannot_cross_admission_ceiling() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 1).await;
    let left = [observation("left", 1)];
    let right = [observation("right", 2)];
    let (left, right) = tokio::join!(
        store.commit_discovery_batch(
            &lease,
            CursorAdvance {
                name: "left".into(),
                expected: None,
                next: json!(1)
            },
            &left
        ),
        store.commit_discovery_batch(
            &lease,
            CursorAdvance {
                name: "right".into(),
                expected: None,
                next: json!(2)
            },
            &right
        )
    );
    assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
    assert!(
        matches!(left, Err(IngestionStateError::TargetLimit))
            || matches!(right, Err(IngestionStateError::TargetLimit))
    );
    assert_eq!(store.admitted_documents(&target).await.unwrap(), 1);
    assert_eq!(
        store
            .read_progress(target.key())
            .await
            .unwrap()
            .resume_cursor
            .as_object()
            .unwrap()
            .len(),
        1
    );
    db.cleanup().await;
}

#[tokio::test]
async fn job_completion_and_followups_rollback_together_on_invalid_or_conflicting_work() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, _, lease) = setup(&db, 2).await;
    store
        .commit_discovery_batch(
            &lease,
            cursor(None, 1),
            &[observation("a", 1), observation("b", 2)],
        )
        .await
        .unwrap();
    let claims = store
        .claim_document_jobs(&lease, JobKind::Fetch, "a", 10)
        .await
        .unwrap();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].document_key, "a");
    let unrelated = store.claim_jobs(&lease, JobKind::Fetch, 10).await.unwrap();
    assert_eq!(unrelated.len(), 1);
    assert_eq!(unrelated[0].document_key, "b");
    let missing = NewJob {
        document_key: "missing".into(),
        kind: JobKind::Construct,
        work_key: "build".into(),
        payload: json!({}),
    };
    assert!(matches!(
        store
            .complete_jobs(&lease, &[success(&claims[0])], &[missing])
            .await,
        Err(IngestionStateError::NotReady)
    ));
    let build = || NewJob {
        document_key: "a".into(),
        kind: JobKind::Construct,
        work_key: "build".into(),
        payload: json!({"version":1}),
    };
    store
        .complete_jobs(&lease, &[success(&claims[0])], &[build()])
        .await
        .unwrap();
    let bad = NewJob {
        payload: json!({"version":2}),
        ..build()
    };
    assert!(matches!(
        store.enqueue_jobs(&lease, &[bad]).await,
        Err(IngestionStateError::Conflict)
    ));
    let next = store
        .claim_jobs(&lease, JobKind::Construct, 10)
        .await
        .unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].payload["version"], 1);
    store
        .complete_jobs(
            &lease,
            &[JobCompletion {
                claim: &next[0],
                outcome: JobOutcome::Retry {
                    after_seconds: 60,
                    error_code: "temporary".into(),
                },
            }],
            &[],
        )
        .await
        .unwrap();
    assert!(
        store
            .claim_jobs(&lease, JobKind::Construct, 10)
            .await
            .unwrap()
            .is_empty()
    );
    db.make_jobs_due().await;
    let retried = store
        .claim_jobs(&lease, JobKind::Construct, 10)
        .await
        .unwrap();
    assert_eq!(retried[0].attempts, 2);
    assert!(matches!(
        store.complete_jobs(&lease, &[success(&next[0])], &[]).await,
        Err(IngestionStateError::StaleJob)
    ));
    store
        .complete_jobs(
            &lease,
            &[JobCompletion {
                claim: &retried[0],
                outcome: JobOutcome::Blocked {
                    error_code: "content_rejected".into(),
                },
            }],
            &[],
        )
        .await
        .unwrap();
    assert!(
        store
            .claim_jobs(&lease, JobKind::Construct, 10)
            .await
            .unwrap()
            .is_empty()
    );
    db.cleanup().await;
}

#[tokio::test]
async fn paired_cursor_bootstrap_survives_backfill_and_refuses_partial_initialization() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 2).await;
    let seeds = |n| {
        vec![
            ("backfill_next".into(), json!(n)),
            ("incremental_next".into(), json!(n + 1)),
        ]
    };
    store
        .initialize_checkpoints(&lease, &seeds(100))
        .await
        .unwrap();
    store
        .commit_discovery_batch(
            &lease,
            CursorAdvance {
                name: "backfill_next".into(),
                expected: Some(json!(100)),
                next: json!(90),
            },
            &[observation("a", 1)],
        )
        .await
        .unwrap();
    store
        .initialize_checkpoints(&lease, &seeds(500))
        .await
        .unwrap();
    let progress = store.read_progress(target.key()).await.unwrap();
    assert_eq!(progress.resume_cursor["backfill_next"], 90);
    assert_eq!(progress.resume_cursor["incremental_next"], 101);
    let partial = store
        .register_target(target_definition("other_archive", "two", 2))
        .await
        .unwrap();
    let partial = store.acquire_worker_lease(&partial, 60).await.unwrap();
    store
        .commit_discovery_batch(
            &partial,
            CursorAdvance {
                name: "backfill_next".into(),
                expected: None,
                next: json!(90),
            },
            &[],
        )
        .await
        .unwrap();
    assert!(matches!(
        store.initialize_checkpoints(&partial, &seeds(100)).await,
        Err(IngestionStateError::CursorConflict)
    ));
    assert_eq!(
        store
            .read_progress(partial.target().key())
            .await
            .unwrap()
            .resume_cursor,
        json!({"backfill_next":90})
    );
    db.cleanup().await;
}

#[tokio::test]
async fn checkpoint_cache_is_rolled_back_when_claim_has_already_completed() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 2).await;
    store
        .commit_discovery_batch(&lease, cursor(None, 1), &[observation("a", 1)])
        .await
        .unwrap();
    let claims = store.claim_jobs(&lease, JobKind::Fetch, 10).await.unwrap();
    let record = |key: &str| CachedRecord {
        kind: CacheKind::Source,
        key: key.into(),
        payload: json!({"id":"a"}),
        fetched_at: DateTime::from_timestamp(100, 0).unwrap(),
        expires_at: None,
    };
    store
        .checkpoint_source_batch(
            &lease,
            &[record("root")],
            &[success(&claims[0])],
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
    assert!(
        store
            .checkpoint_source_batch(
                &lease,
                &[record("must_rollback")],
                &[success(&claims[0])],
                &[]
            )
            .await
            .is_err()
    );
    let records = store
        .read_cached_records(
            &target,
            CacheKind::Source,
            &["root".into(), "must_rollback".into()],
        )
        .await
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].0, "root");
    db.cleanup().await;
}

#[tokio::test]
async fn skipped_document_leaves_no_queued_work_and_requeue_restores_it() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, i64::MAX).await;
    store
        .commit_discovery_batch(
            &lease,
            cursor(None, 10),
            &[observation("bad", 1), observation("good", 2)],
        )
        .await
        .unwrap();
    let claims = store.claim_jobs(&lease, JobKind::Fetch, 10).await.unwrap();
    let bad = claims.iter().find(|c| c.document_key == "bad").unwrap();
    let good = claims.iter().find(|c| c.document_key == "good").unwrap();
    // The bad document's running claim and a further queued job are both blocked.
    store
        .complete_jobs(
            &lease,
            &[success(good)],
            &[NewJob {
                document_key: "bad".into(),
                kind: JobKind::Construct,
                work_key: "construct-bad".into(),
                payload: json!({"id":"bad"}),
            }],
        )
        .await
        .unwrap();
    store
        .block_document_work(&lease, &bad.document_key, "thread_too_large")
        .await
        .unwrap();
    assert!(store.document_blocked(&target, "bad").await.unwrap());
    assert!(!store.document_blocked(&target, "good").await.unwrap());
    assert!(!store.document_blocked(&target, "missing").await.unwrap());
    assert_eq!(store.unfinished_job_counts(&target).await.unwrap(), (0, 0));
    let report = store.pipeline_report(&target).await.unwrap();
    assert_eq!(report["blocked_jobs"]["thread_too_large"], 2);
    assert_eq!(report["max_documents"], serde_json::Value::Null);
    assert_eq!(report["paused"], false);
    // Blocked documents accept no new jobs.
    assert!(matches!(
        store
            .enqueue_jobs(
                &lease,
                &[NewJob {
                    document_key: "bad".into(),
                    kind: JobKind::Fetch,
                    work_key: "refresh-bad".into(),
                    payload: json!({"id":"bad"}),
                }],
            )
            .await,
        Err(IngestionStateError::NotReady)
    ));

    // Requeue needs no active worker and the current epoch.
    let epoch = store.recovery_status(&target).await.unwrap()["epoch"]
        .as_i64()
        .unwrap();
    assert!(matches!(
        store
            .requeue_blocked_documents(&target, epoch, None, "ticket-1")
            .await,
        Err(IngestionStateError::Conflict)
    ));
    store.release_worker_lease(lease).await.unwrap();
    assert_eq!(
        store
            .requeue_blocked_documents(&target, epoch, Some("other_code"), "ticket-1")
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .requeue_blocked_documents(&target, epoch, Some("thread_too_large"), "ticket-1")
            .await
            .unwrap(),
        1
    );
    assert!(!store.document_blocked(&target, "bad").await.unwrap());
    assert_eq!(store.unfinished_job_counts(&target).await.unwrap(), (1, 1));
    let lease = store.acquire_worker_lease(&target, 60).await.unwrap();
    let retried = store.claim_jobs(&lease, JobKind::Fetch, 10).await.unwrap();
    assert_eq!(retried.len(), 1);
    assert_eq!(retried[0].document_key, "bad");
    store.release_worker_lease(lease).await.unwrap();

    db.cleanup().await;
}

#[tokio::test]
async fn finished_generation_is_pruned_and_old_documents_skip_scheduled_refresh() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, i64::MAX).await;
    let now = chrono::Utc::now().timestamp();
    store
        .commit_discovery_batch(
            &lease,
            cursor(None, 10),
            &[
                observation("1", now - 3600),
                observation("2", now - 90 * 86400),
            ],
        )
        .await
        .unwrap();
    // Candidate payloads come back with their keys.
    store
        .save_candidates(
            &lease,
            &[DiscoveryCandidate {
                key: "7".into(),
                payload: json!({"item_id":7,"origin":"backfill"}),
                retry_at: chrono::Utc::now(),
            }],
        )
        .await
        .unwrap();
    assert_eq!(
        store.due_candidate_payloads(&target, 10).await.unwrap(),
        [("7".to_string(), json!({"item_id":7,"origin":"backfill"}))]
    );
    // Only the recent document is due for a scheduled refresh.
    assert_eq!(
        store
            .due_document_refreshes(&target, "root:", 60, 30 * 86400, 10)
            .await
            .unwrap(),
        ["1"]
    );

    let fresh = |key: &str| CachedRecord {
        kind: CacheKind::Source,
        key: key.into(),
        payload: json!({"ok":true}),
        fetched_at: chrono::Utc::now(),
        expires_at: None,
    };
    store
        .save_cached_records(
            &lease,
            &[
                fresh("node:1:old:5"),
                fresh("node:1:new:5"),
                fresh("owner:5"),
            ],
        )
        .await
        .unwrap();
    store
        .enqueue_jobs(
            &lease,
            &[
                NewJob {
                    document_key: "1".into(),
                    kind: JobKind::Fetch,
                    work_key: "hn:old:comment:5".into(),
                    payload: json!({"id":5}),
                },
                NewJob {
                    document_key: "1".into(),
                    kind: JobKind::Fetch,
                    work_key: "hn:new:comment:5".into(),
                    payload: json!({"id":5}),
                },
            ],
        )
        .await
        .unwrap();
    let claims = store.claim_jobs(&lease, JobKind::Fetch, 10).await.unwrap();
    let completions: Vec<_> = claims.iter().map(success).collect();
    store
        .complete_jobs(&lease, &completions, &[])
        .await
        .unwrap();
    store
        .prune_source_generation(
            &lease,
            "1",
            &["node:1:old:5".into()],
            &["hn:old:comment:5".into()],
        )
        .await
        .unwrap();
    let cached = store
        .read_cached_records(
            &target,
            CacheKind::Source,
            &[
                "node:1:old:5".into(),
                "node:1:new:5".into(),
                "owner:5".into(),
            ],
        )
        .await
        .unwrap();
    let keys: Vec<_> = cached.iter().map(|(key, _)| key.as_str()).collect();
    assert!(!keys.contains(&"node:1:old:5"));
    assert!(keys.contains(&"node:1:new:5") && keys.contains(&"owner:5"));
    let remaining: Vec<String> = sqlx::query_scalar(
        "SELECT work_key FROM kb_ingestion_jobs WHERE document_key='1' ORDER BY work_key",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert!(!remaining.iter().any(|key| key == "hn:old:comment:5"));
    assert!(remaining.iter().any(|key| key == "hn:new:comment:5"));
    store.release_worker_lease(lease).await.unwrap();

    db.cleanup().await;
}
