//! Creates isolated PostgreSQL schemas and shared setup for database tests.
//! Migrations run inside each new schema rather than against the application's tables.
//! DATABASE_URL must point to a disposable database where the test role can create schemas.

use sqlx::{PgPool, postgres::PgPoolOptions};

/// The checked-in display catalog, so tests never read the operator's `KB_CONFIG_PATH`.
pub fn display_catalog() -> tumble_catalog::KnowledgeCatalog {
    tumble_catalog::KnowledgeCatalog::load_catalog(None).unwrap()
}

/// Skips optional local database tests when unset; required database tests fail instead.
pub fn database_url() -> Option<String> {
    let url = std::env::var("DATABASE_URL").ok();
    assert!(
        url.is_some() || std::env::var("REQUIRE_DATABASE_TESTS").as_deref() != Ok("1"),
        "DATABASE_URL is required: database integration tests must not silently skip"
    );
    if url.is_none() {
        eprintln!("SKIP database integration: set DATABASE_URL (CI requires it)");
    }
    url
}

/// Creates a unique schema and migrates it, keeping each test setup separate from application tables.
pub async fn pool(url: &str) -> PgPool {
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url)
        .await
        .unwrap();
    let schema = format!("test_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |connection, _| {
            let sql = format!("SET search_path TO {schema}");
            Box::pin(async move {
                sqlx::query(&sql).execute(connection).await?;
                Ok(())
            })
        })
        .connect(url)
        .await
        .unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    pool
}

use crate::db::{self, BeginTurn, DbError};
use tumble_knowledge::KnowledgeBase;
use uuid::Uuid;

/// Creates a general-knowledge chat through the production database code.
pub async fn create_exploration(
    pool: &PgPool,
    topic: &str,
    write_token_hash: &[u8],
) -> Result<(Uuid, Uuid), DbError> {
    create_exploration_with_knowledge(pool, topic, write_token_hash, KnowledgeBase::General).await
}

/// Creates a test chat with an explicit source choice and returns its root IDs.
pub async fn create_exploration_with_knowledge(
    pool: &PgPool,
    topic: &str,
    write_token_hash: &[u8],
    knowledge_base: KnowledgeBase,
) -> Result<(Uuid, Uuid), DbError> {
    let created =
        db::create_exploration(pool, topic, write_token_hash, knowledge_base, None).await?;
    Ok((created.exploration.id, created.exploration.root_node_id))
}

/// Admission through the production path, with inputs prepared immediately before.
pub async fn begin_turn(pool: &PgPool, request: BeginTurn<'_>) -> Result<(Uuid, bool), DbError> {
    let context = db::generation_context(
        pool,
        request.exploration_id,
        request.node_id,
        crate::HISTORY_TURNS,
        request.revision,
    )
    .await?;
    db::begin_prepared_turn(pool, &request, &context).await
}

/// Starts a saved answer attempt using the same prepared-input checks as production.
pub async fn create_turn(
    pool: &PgPool,
    exploration_id: Uuid,
    node_id: Uuid,
    prompt: &str,
    max_turns: u32,
) -> Result<Uuid, DbError> {
    let request = BeginTurn {
        exploration_id,
        node_id,
        prompt,
        revision: None,
        request_key: None,
        max_turns,
        max_generations: crate::setting("MAX_CONCURRENT_GENERATIONS", 4) as usize,
    };
    begin_turn(pool, request).await.map(|(id, _)| id)
}

/// Starts a replacement attempt without removing the previous answer version.
pub async fn revise_turn(
    pool: &PgPool,
    exploration_id: Uuid,
    node_id: Uuid,
    turn_id: Uuid,
    prompt: &str,
) -> Result<Uuid, DbError> {
    let request = BeginTurn {
        exploration_id,
        node_id,
        prompt,
        revision: Some(turn_id),
        request_key: None,
        max_turns: 30,
        max_generations: crate::setting("MAX_CONCURRENT_GENERATIONS", 4) as usize,
    };
    begin_turn(pool, request).await.map(|(id, _)| id)
}

/// Source-boundary fixture: API tests own generation/persistence, not vector-service protocols.
pub(crate) struct SearchFixture {
    pub handler: std::sync::Arc<
        dyn Fn() -> Result<Vec<serde_json::Value>, tumble_knowledge::RetrievalError> + Send + Sync,
    >,
}
impl tumble_knowledge::KnowledgeSearch for SearchFixture {
    fn retrieve<'a>(
        &'a self,
        _query: &'a str,
        _options: tumble_retrieval::Options,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<Vec<serde_json::Value>, tumble_knowledge::RetrievalError>,
    > {
        Box::pin(async move { (self.handler)() })
    }
    fn status(
        &self,
    ) -> futures_util::future::BoxFuture<'_, Result<(), tumble_knowledge::RetrievalError>> {
        Box::pin(async { Ok(()) })
    }
}

pub(crate) fn knowledge_fixture(
    handler: impl Fn() -> Result<Vec<serde_json::Value>, tumble_knowledge::RetrievalError>
    + Send
    + Sync
    + 'static,
) -> tumble_knowledge::KnowledgeClient {
    tumble_knowledge::KnowledgeClient::from_sources([(
        "hacker_news".into(),
        std::sync::Arc::new(SearchFixture {
            handler: std::sync::Arc::new(handler),
        }) as std::sync::Arc<dyn tumble_knowledge::KnowledgeSearch>,
    )])
    .unwrap()
}
