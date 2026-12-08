use chrono::DateTime;
use serde_json::json;
use sqlx::{PgPool, postgres::PgPoolOptions};
use tumble_ingestion_state::*;

pub struct TestDatabase {
    pub pool: PgPool,
    admin: PgPool,
    schema: String,
}
impl TestDatabase {
    pub async fn new() -> Option<Self> {
        let url = std::env::var("INGESTION_TEST_DATABASE_URL")
            .or_else(|_| std::env::var("DATABASE_URL"))
            .ok();
        assert!(
            url.is_some() || std::env::var("REQUIRE_DATABASE_TESTS").as_deref() != Ok("1"),
            "Set a disposable INGESTION_TEST_DATABASE_URL or DATABASE_URL; required integrations must not skip"
        );
        let Some(url) = url else {
            eprintln!("SKIP ingestion PostgreSQL integration: disposable database URL required");
            return None;
        };
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .unwrap();
        let schema = format!("test_ingestion_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let name = schema.clone();
        let pool = PgPoolOptions::new()
            .max_connections(12)
            .after_connect(move |connection, _| {
                let sql = format!("SET search_path TO {name}");
                Box::pin(async move {
                    sqlx::query(&sql).execute(connection).await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        sqlx::migrate!("../../apps/api/migrations")
            .run(&pool)
            .await
            .unwrap();
        Some(Self {
            pool,
            admin,
            schema,
        })
    }
    pub fn store(&self) -> PgIngestionStore {
        PgIngestionStore::new(self.pool.clone())
    }
    pub async fn expire_lease(&self, target: &TargetKey) {
        sqlx::query("UPDATE kb_ingestion_targets SET lease_until=clock_timestamp()-interval '1 second' WHERE kb_id=$1 AND target_id=$2").bind(target.kb_id()).bind(target.target_id()).execute(&self.pool).await.unwrap();
    }
    pub async fn make_jobs_due(&self) {
        sqlx::query("UPDATE kb_ingestion_jobs SET run_after=clock_timestamp()-interval '1 second' WHERE state='queued'").execute(&self.pool).await.unwrap();
    }
    pub async fn reopen_pool(&self) -> PgPool {
        let name = self.schema.clone();
        PgPoolOptions::new()
            .max_connections(12)
            .after_connect(move |connection, _| {
                let sql = format!("SET search_path TO {name}");
                Box::pin(async move {
                    sqlx::query(&sql).execute(connection).await?;
                    Ok(())
                })
            })
            .connect_with(self.admin.connect_options().as_ref().clone())
            .await
            .unwrap()
    }
    pub async fn cleanup(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
        self.admin.close().await;
    }
}
pub fn target_definition(id: &str, target: &str, max: i64) -> TargetDefinition {
    TargetDefinition {
        key: TargetKey::new(id, target).unwrap(),
        region: "test-region".into(),
        namespace: target.into(),
        schema_version: "test_v1".into(),
        embedding: EmbeddingSpace::new("test/model", "test-provider", "bf16", 2).unwrap(),
        max_documents: max,
        timestamp_basis: TimestampBasis::SourceCreatedAt,
        source_identity: json!({"adapter":"test"}),
    }
}
pub async fn setup(db: &TestDatabase, max: i64) -> (PgIngestionStore, TargetHandle, WorkerLease) {
    let store = db.store();
    let target = store
        .register_target(target_definition("custom_archive", "one", max))
        .await
        .unwrap();
    let lease = store.acquire_worker_lease(&target, 60).await.unwrap();
    (store, target, lease)
}
pub fn observation(key: &str, time: i64) -> SourceObservation {
    SourceObservation {
        document_key: key.into(),
        payload: json!({"id":key,"time":time}),
        source_timestamp: Some(DateTime::from_timestamp(time, 0).unwrap()),
    }
}
pub fn cursor(expected: Option<i64>, next: i64) -> CursorAdvance {
    CursorAdvance {
        name: "forward".into(),
        expected: expected.map(|n| json!(n)),
        next: json!(next),
    }
}
pub fn success(claim: &JobClaim) -> JobCompletion<'_> {
    JobCompletion {
        claim,
        outcome: JobOutcome::Succeeded(json!({"ok":true})),
    }
}
pub fn chunk(text: &str) -> StagedChunk {
    StagedChunk {
        chunk_key: "chunk".into(),
        text: text.into(),
        attributes: json!({"source":"custom_archive"}),
    }
}
pub fn embedding(text: &str) -> EmbeddingInput {
    EmbeddingInput {
        text: text.into(),
        vector: vec![1.0, 0.5],
    }
}

pub async fn finish_fetches(store: &PgIngestionStore, lease: &WorkerLease) {
    let claims = store.claim_jobs(lease, JobKind::Fetch, 1000).await.unwrap();
    let completions: Vec<_> = claims.iter().map(success).collect();
    store.complete_jobs(lease, &completions, &[]).await.unwrap();
}
