use crate::support::*;
use chrono::{Duration, Utc};
use serde_json::json;
use tumble_ingestion_state::*;
#[tokio::test]
async fn target_scoped_caches_enforce_expiry_and_immutable_embedding_geometry() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 2).await;
    let now = Utc::now();
    store
        .save_cached_records(
            &lease,
            &[CachedRecord {
                kind: CacheKind::Article,
                key: "article".into(),
                payload: json!({"text":"cached"}),
                fetched_at: now,
                expires_at: Some(now + Duration::hours(1)),
            }],
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .read_cached_record(&target, CacheKind::Article, "article")
            .await
            .unwrap()
            .unwrap()["text"],
        "cached"
    );
    store
        .save_cached_records(
            &lease,
            &[CachedRecord {
                kind: CacheKind::Article,
                key: "article".into(),
                payload: json!({"text":"stale"}),
                fetched_at: now - Duration::hours(2),
                expires_at: Some(now - Duration::hours(1)),
            }],
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .read_cached_record(&target, CacheKind::Article, "article")
            .await
            .unwrap()
            .unwrap()["text"],
        "cached"
    );
    store
        .save_cached_records(
            &lease,
            &[CachedRecord {
                kind: CacheKind::Source,
                key: "expired".into(),
                payload: json!({}),
                fetched_at: now - Duration::hours(2),
                expires_at: Some(now - Duration::hours(1)),
            }],
        )
        .await
        .unwrap();
    assert!(
        store
            .read_cached_record(&target, CacheKind::Source, "expired")
            .await
            .unwrap()
            .is_none()
    );
    store
        .commit_discovery_batch(&lease, cursor(None, 1), &[observation("a", 1)])
        .await
        .unwrap();
    finish_fetches(&store, &lease).await;
    store
        .stage_document(&lease, "a", "rev", None, &[chunk("hello")])
        .await
        .unwrap();
    for vector in [
        vec![0.0, 0.0],
        vec![f32::NAN, 1.0],
        vec![f32::INFINITY, 1.0],
        vec![1.0],
    ] {
        assert!(matches!(
            store
                .save_embeddings(
                    &lease,
                    &[EmbeddingInput {
                        text: "hello".into(),
                        vector
                    }]
                )
                .await,
            Err(IngestionStateError::InvalidInput)
        ));
    }
    assert_eq!(
        store.missing_embeddings(&target, 10).await.unwrap().len(),
        1
    );
    assert!(matches!(
        store
            .save_embeddings(&lease, &[embedding("nul\0text")])
            .await,
        Err(IngestionStateError::InvalidInput)
    ));
    store
        .save_embeddings(&lease, &[embedding("hello")])
        .await
        .unwrap();
    assert_eq!(
        store.read_cached_embedding(&target, "hello").await.unwrap(),
        Some(vec![1.0, 0.5])
    );
    assert!(
        store
            .read_cached_embedding(&target, "new")
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        store.read_cached_embedding(&target, "invalid\0query").await,
        Err(IngestionStateError::InvalidInput)
    ));
    let missing = store
        .uncached_inputs(&target, &["hello".into(), "new".into(), "new".into()])
        .await
        .unwrap();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].text, "new");
    assert!(
        store
            .missing_embeddings(&target, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        store
            .save_embeddings(
                &lease,
                &[EmbeddingInput {
                    text: "hello".into(),
                    vector: vec![0.5, 0.5]
                }]
            )
            .await,
        Err(IngestionStateError::Conflict)
    ));
    let other = store
        .register_target(target_definition("custom", "other", 1))
        .await
        .unwrap();
    let other_lease = store.acquire_worker_lease(&other, 60).await.unwrap();
    store
        .commit_discovery_batch(&other_lease, cursor(None, 1), &[observation("a", 1)])
        .await
        .unwrap();
    finish_fetches(&store, &other_lease).await;
    store
        .stage_document(&other_lease, "a", "rev", None, &[chunk("hello")])
        .await
        .unwrap();
    assert_eq!(store.missing_embeddings(&other, 10).await.unwrap().len(), 1);
    assert!(
        store
            .read_cached_embedding(&other, "hello")
            .await
            .unwrap()
            .is_none()
    );
    db.cleanup().await;
}

#[tokio::test]
async fn publication_intent_reopens_unchanged_and_requires_ack_before_replacing_revision() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 2).await;
    store
        .commit_discovery_batch(&lease, cursor(None, 1), &[observation("a", 1)])
        .await
        .unwrap();
    assert!(matches!(
        store
            .stage_document(&lease, "a", "one", None, &[chunk("hello")])
            .await,
        Err(IngestionStateError::NotReady)
    ));
    finish_fetches(&store, &lease).await;
    store
        .stage_document(&lease, "a", "one", None, &[chunk("hello")])
        .await
        .unwrap();
    assert!(matches!(
        store.prepare_publication(&lease, "a").await,
        Err(IngestionStateError::NotReady)
    ));
    store
        .save_embeddings(&lease, &[embedding("hello")])
        .await
        .unwrap();
    let intent = store
        .prepare_publication(&lease, "a")
        .await
        .unwrap()
        .unwrap();
    assert!(
        store
            .read_progress(target.key())
            .await
            .unwrap()
            .last_success_at
            .is_none()
    );
    store
        .mark_publication_uncertain(&lease, &intent)
        .await
        .unwrap();
    assert!(matches!(
        store
            .stage_document(&lease, "a", "two", Some("one"), &[chunk("new")])
            .await,
        Err(IngestionStateError::Conflict)
    ));
    db.expire_lease(target.key()).await;
    let replacement = store.acquire_worker_lease(&target, 60).await.unwrap();
    let reopened = store
        .prepare_publication(&replacement, "a")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reopened.publication_id(), intent.publication_id());
    assert_eq!(reopened.chunks()[0].id, intent.chunks()[0].id);
    assert_eq!(reopened.chunks()[0].vector, vec![1.0, 0.5]);
    assert!(matches!(
        store.acknowledge_publication(&lease, &intent).await,
        Err(IngestionStateError::LeaseLost)
    ));
    store
        .acknowledge_publication(&replacement, &reopened)
        .await
        .unwrap();
    assert!(
        store
            .prepare_publication(&replacement, "a")
            .await
            .unwrap()
            .is_none()
    );
    let recorded_success = store
        .read_progress(target.key())
        .await
        .unwrap()
        .last_success_at;
    assert!(recorded_success.is_some());
    store
        .acknowledge_publication(&replacement, &reopened)
        .await
        .unwrap();
    assert_eq!(
        store
            .read_progress(target.key())
            .await
            .unwrap()
            .last_success_at,
        recorded_success
    );
    assert!(matches!(
        store
            .stage_document(&replacement, "a", "one", Some("one"), &[chunk("different")])
            .await,
        Err(IngestionStateError::Conflict)
    ));
    store
        .stage_document(&replacement, "a", "two", Some("one"), &[chunk("new")])
        .await
        .unwrap();
    assert!(matches!(
        store
            .stage_document(&replacement, "a", "three", Some("one"), &[chunk("stale")])
            .await,
        Err(IngestionStateError::Conflict)
    ));
    store.block_document(&replacement, "a").await.unwrap();
    assert!(matches!(
        store
            .stage_document(&replacement, "a", "two", Some("two"), &[chunk("new")])
            .await,
        Err(IngestionStateError::Blocked)
    ));
    assert!(matches!(
        store.prepare_publication(&replacement, "a").await,
        Err(IngestionStateError::Blocked)
    ));
    store
        .commit_discovery_batch(&replacement, cursor(Some(1), 2), &[observation("a", 2)])
        .await
        .unwrap();
    assert!(
        store
            .claim_jobs(&replacement, JobKind::Fetch, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.admitted_documents(&target).await.unwrap(), 1);
    db.cleanup().await;
}

#[tokio::test]
async fn acknowledging_a_revision_drops_the_chunks_of_superseded_revisions() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, _target, lease) = setup(&db, 2).await;
    store
        .commit_discovery_batch(&lease, cursor(None, 1), &[observation("a", 1)])
        .await
        .unwrap();
    finish_fetches(&store, &lease).await;
    store
        .save_embeddings(&lease, &[embedding("hello"), embedding("new")])
        .await
        .unwrap();
    let revisions = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT revision FROM kb_ingestion_chunks WHERE document_key='a' ORDER BY 1",
        )
        .fetch_all(&db.pool)
        .await
        .unwrap()
    };
    let (region, namespace, schema): (String, String, String) =
        sqlx::query_as("SELECT region, namespace, identity->>'schema' FROM kb_ingestion_targets")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    // The content returns to an earlier revision: its old, acknowledged publication reopens.
    for (revision, expected, text) in [
        ("one", None, "hello"),
        ("two", Some("one"), "new"),
        ("one", Some("two"), "hello"),
    ] {
        store
            .stage_document(&lease, "a", revision, expected, &[chunk(text)])
            .await
            .unwrap();
        let intent = store
            .prepare_publication(&lease, "a")
            .await
            .unwrap()
            .unwrap();
        store
            .authorize_layout_dispatch(&lease, &intent, &region, &namespace, &schema)
            .await
            .unwrap();
        store
            .acknowledge_publication(&lease, &intent)
            .await
            .unwrap();
        assert_eq!(revisions().await, [revision]);
        assert!(
            store
                .prepare_publication(&lease, "a")
                .await
                .unwrap()
                .is_none()
        );
    }
    db.cleanup().await;
}

#[tokio::test]
async fn publication_dispatch_is_destination_bound_and_never_reissued_after_takeover() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let store = db.store();
    let mut definition = target_definition("custom_archive", "dispatch", 2);
    definition.schema_version = "normalized_documents_v1".into();
    let target = store.register_target(definition).await.unwrap();
    let lease = store.acquire_worker_lease(&target, 60).await.unwrap();
    store
        .commit_discovery_batch(&lease, cursor(None, 1), &[observation("a", 1)])
        .await
        .unwrap();
    finish_fetches(&store, &lease).await;
    store
        .stage_document(&lease, "a", "one", None, &[chunk("hello")])
        .await
        .unwrap();
    store
        .save_embeddings(&lease, &[embedding("hello")])
        .await
        .unwrap();
    let intent = store
        .prepare_publication(&lease, "a")
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        store
            .authorize_publication_dispatch(&lease, &intent, "test-region", "wrong")
            .await,
        Err(IngestionStateError::TargetMismatch)
    ));
    store
        .authorize_publication_dispatch(&lease, &intent, "test-region", "dispatch")
        .await
        .unwrap();
    assert!(matches!(
        store
            .authorize_publication_dispatch(&lease, &intent, "test-region", "dispatch")
            .await,
        Err(IngestionStateError::Conflict)
    ));
    store
        .mark_publication_uncertain(&lease, &intent)
        .await
        .unwrap();
    db.expire_lease(target.key()).await;
    let replacement = store.acquire_worker_lease(&target, 60).await.unwrap();
    let reopened = store
        .prepare_publication(&replacement, "a")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(intent.publication_id(), reopened.publication_id());
    assert!(matches!(
        store
            .authorize_publication_dispatch(&replacement, &reopened, "test-region", "dispatch")
            .await,
        Err(IngestionStateError::Conflict)
    ));
    // Reconciliation/acknowledgement is a separate explicit action, not automatic replay.
    db.cleanup().await;
}

#[tokio::test]
async fn reviewed_publication_confirmation_preserves_dispatch_fence_and_ack_timestamp() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let store = db.store();
    let mut definition = target_definition("custom_archive", "one", 2);
    definition.schema_version = "normalized_documents_v1".into();
    let target = store.register_target(definition).await.unwrap();
    let lease = store.acquire_worker_lease(&target, 60).await.unwrap();
    store
        .commit_discovery_batch(&lease, cursor(None, 1), &[observation("a", 1)])
        .await
        .unwrap();
    finish_fetches(&store, &lease).await;
    store
        .stage_document(&lease, "a", "one", None, &[chunk("hello")])
        .await
        .unwrap();
    store
        .save_embeddings(&lease, &[embedding("hello")])
        .await
        .unwrap();
    let intent = store
        .prepare_publication(&lease, "a")
        .await
        .unwrap()
        .unwrap();
    store
        .authorize_publication_dispatch(&lease, &intent, "test-region", "one")
        .await
        .unwrap();
    store
        .mark_publication_uncertain(&lease, &intent)
        .await
        .unwrap();
    db.expire_lease(target.key()).await;
    let epoch = store.recovery_status(&target).await.unwrap()["epoch"]
        .as_i64()
        .unwrap();
    store
        .pause_inactive_target(&target, epoch, "publication:review")
        .await
        .unwrap();
    assert!(matches!(
        store
            .resume_reviewed_target(&target, epoch + 1, "publication:review")
            .await,
        Err(IngestionStateError::NotReady)
    ));
    store
        .reconcile_publication(
            &target,
            epoch + 1,
            intent.publication_id(),
            "remote:exact-revision-one",
        )
        .await
        .unwrap();
    let success_at = store
        .read_progress(target.key())
        .await
        .unwrap()
        .last_success_at;
    assert!(success_at.is_some());
    store
        .reconcile_publication(
            &target,
            epoch + 1,
            intent.publication_id(),
            "remote:exact-revision-one",
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .read_progress(target.key())
            .await
            .unwrap()
            .last_success_at,
        success_at
    );
    let fence: bool = sqlx::query_scalar(
        "SELECT dispatched_at IS NOT NULL FROM kb_ingestion_publications WHERE publication_id=$1",
    )
    .bind(intent.publication_id())
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(fence);
    store
        .resume_reviewed_target(&target, epoch + 1, "publication:reviewed")
        .await
        .unwrap();
    let fresh = store.acquire_worker_lease(&target, 60).await.unwrap();
    assert!(
        store
            .prepare_publication(&fresh, "a")
            .await
            .unwrap()
            .is_none()
    );
    db.cleanup().await;
}

#[tokio::test]
async fn staged_documents_publish_once_their_batch_returns_every_vector() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, 10).await;
    store
        .commit_discovery_batch(
            &lease,
            cursor(None, 1),
            &[observation("a", 1), observation("b", 2)],
        )
        .await
        .unwrap();
    finish_fetches(&store, &lease).await;
    // A new document is not staged yet, so there is nothing to count or publish.
    assert_eq!(
        store
            .missing_document_embeddings(&target, "a")
            .await
            .unwrap(),
        None
    );
    store
        .stage_document(&lease, "a", "one", None, &[chunk("alpha")])
        .await
        .unwrap();
    store
        .stage_document(&lease, "b", "one", None, &[chunk("beta")])
        .await
        .unwrap();
    assert_eq!(
        store
            .missing_document_embeddings(&target, "a")
            .await
            .unwrap(),
        Some(1)
    );
    assert!(
        store
            .publishable_documents(&target, 10)
            .await
            .unwrap()
            .is_empty()
    );

    let work = store.unrequested_embeddings(&target, 10).await.unwrap();
    assert_eq!(work.len(), 2);
    let keys: Vec<_> = work.iter().map(|w| w.embedding_key.clone()).collect();
    store
        .record_embedding_batch(&lease, "batch_1", &keys)
        .await
        .unwrap();
    // Requested inputs are not submitted again while their batch is open.
    assert!(
        store
            .unrequested_embeddings(&target, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.embedding_backlog(&target).await.unwrap(),
        EmbeddingBacklog {
            staged_documents: 2,
            open_batches: 1,
            requested_inputs: 2
        }
    );
    assert_eq!(
        store.open_embedding_batches(&target).await.unwrap(),
        ["batch_1"]
    );

    // The batch returns one vector, refuses nothing and drops the other input.
    let alpha = work.iter().find(|w| w.text == "alpha").unwrap();
    store
        .save_batch_embeddings(
            &lease,
            "batch_1",
            &[
                (alpha.embedding_key.clone(), vec![1.0, 0.5]),
                // A key this batch never requested is ignored.
                ("f".repeat(64), vec![1.0, 0.5]),
            ],
        )
        .await
        .unwrap();
    assert!(matches!(
        store
            .save_batch_embeddings(
                &lease,
                "batch_1",
                &[(alpha.embedding_key.clone(), vec![0.0, 0.0])]
            )
            .await,
        Err(IngestionStateError::InvalidInput)
    ));
    store
        .finish_embedding_batch(&lease, "batch_1")
        .await
        .unwrap();
    assert!(
        store
            .open_embedding_batches(&target)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.publishable_documents(&target, 10).await.unwrap(),
        ["a"]
    );
    let again = store.unrequested_embeddings(&target, 10).await.unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].text, "beta");

    // A refused input is not requested again until an operator approves it.
    store
        .block_embedding_inputs(
            &lease,
            &[again[0].embedding_key.clone()],
            "openai_refused_input",
        )
        .await
        .unwrap();
    assert!(
        store
            .unrequested_embeddings(&target, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.publishable_documents(&target, 10).await.unwrap(),
        ["a"]
    );
    assert_eq!(
        store
            .missing_document_embeddings(&target, "b")
            .await
            .unwrap(),
        Some(1)
    );
    store.release_worker_lease(lease).await.unwrap();
    db.cleanup().await;
}

/// A fresh target has no planner statistics, as in the first production run. The embedding
/// queries must still look chunks and vectors up by key: a plan that compares every chunk with
/// every vector took over 40 minutes on 99 local threads.
#[tokio::test]
async fn embedding_queries_stay_fast_without_planner_statistics() {
    let Some(db) = TestDatabase::new().await else {
        return;
    };
    let (store, target, lease) = setup(&db, i64::MAX).await;
    let (documents, chunks_per_document) = (60, 150);
    let observations: Vec<_> = (0..documents)
        .map(|n| observation(&format!("doc{n}"), n + 1))
        .collect();
    store
        .commit_discovery_batch(&lease, cursor(None, 1), &observations)
        .await
        .unwrap();
    finish_fetches(&store, &lease).await;
    // Bulk rows straight into the tables: staged documents, their chunks, and vectors for all
    // chunks except one chunk of each odd document.
    sqlx::query(
        "UPDATE kb_ingestion_documents SET state='staged', desired_revision='r1' WHERE target_id='one'",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO kb_ingestion_chunks(kb_id,target_id,document_key,revision,chunk_key,text_content,attributes,embedding_key) \
         SELECT 'custom_archive','one','doc'||d,'r1','c'||c,'text '||d||' '||c,'{}'::jsonb,encode(sha256(('k'||d||':'||c)::bytea),'hex') \
         FROM generate_series(0,$1-1) d, generate_series(0,$2-1) c",
    )
    .bind(documents as i32)
    .bind(chunks_per_document)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO kb_ingestion_embeddings(kb_id,target_id,embedding_key,dimensions,vector) \
         SELECT kb_id,target_id,embedding_key,2,decode('0000803f0000003f','hex') FROM kb_ingestion_chunks \
         WHERE target_id='one' AND NOT (chunk_key='c0' AND right(document_key,1) IN ('1','3','5','7','9'))",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    let started = std::time::Instant::now();
    let limit = std::time::Duration::from_secs(10);
    let ready = tokio::time::timeout(limit, store.publishable_documents(&target, 100))
        .await
        .expect("publishable_documents must not scan every chunk against every vector")
        .unwrap();
    assert_eq!(ready.len(), documents as usize / 2);
    let missing = tokio::time::timeout(limit, store.missing_document_embeddings(&target, "doc1"))
        .await
        .expect("missing_document_embeddings must look vectors up by key")
        .unwrap();
    assert_eq!(missing, Some(1));
    let work = tokio::time::timeout(limit, store.unrequested_embeddings(&target, 1000))
        .await
        .expect("unrequested_embeddings must look vectors up by key")
        .unwrap();
    assert_eq!(work.len(), documents as usize / 2);
    assert!(started.elapsed() < limit, "took {:?}", started.elapsed());
    store.release_worker_lease(lease).await.unwrap();

    db.cleanup().await;
}
