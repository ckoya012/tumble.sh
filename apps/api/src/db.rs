//! Stores chats, branches, answers and access records in PostgreSQL.
//! A node is one conversation panel; a turn is one question and its answer.
//! Related changes use transactions so they either all save or none save.
//! Callers usually check access before entering this module.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgConnection, PgPool, Postgres, Transaction};
use std::collections::HashMap;
use tumble_knowledge::{KnowledgeBase, Source};
use uuid::Uuid;

/// Shared database lock so starting answers, deleting chats, and cleanup wait for each other.
pub(crate) const GENERATION_COORDINATION_LOCK_ID: i64 = 445567;

macro_rules! select_turns {
    () => {
        "SELECT id,node_id,prompt,response,status,error,created_at,completed_at,retrieval_status,sources,revises_turn_id,context_stale,request_key,concept_annotations,concept_annotation_status,knowledge_base FROM turns "
    };
}

/// Database failures and application rules that prevent a save.
#[derive(Debug)]
pub enum DbError {
    Sqlx(sqlx::Error),
    NotFound,
    Limit(&'static str),
    RunningTurn,
    LostLease,
    IdempotencyConflict,
    ContextChanged,
    Capacity,
    Storage,
    ActiveGeneration,
}

impl From<sqlx::Error> for DbError {
    fn from(error: sqlx::Error) -> Self {
        Self::Sqlx(error)
    }
}

/// The saved chat container and its default knowledge sources.
#[derive(Clone, Debug, FromRow, Serialize)]
pub struct Exploration {
    pub id: Uuid,
    pub title: String,
    pub root_node_id: Uuid,
    pub knowledge_base: KnowledgeBase,
    pub created_at: DateTime<Utc>,
}

/// One panel in the chat tree; parent and origin identify where its branch began.
#[derive(Clone, Debug, FromRow, Serialize)]
pub struct Node {
    pub knowledge_base: Option<KnowledgeBase>,
    pub id: Uuid,
    pub exploration_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub origin_turn_id: Option<Uuid>,
    pub title: String,
    pub depth: i32,
    pub created_at: DateTime<Utc>,
}

/// One saved answer attempt, including its source snapshot and any replaced-answer link.
#[derive(Clone, Debug, FromRow, Serialize)]
pub struct Turn {
    pub knowledge_base: KnowledgeBase,
    pub concept_annotations: sqlx::types::Json<Vec<String>>,
    pub concept_annotation_status: String,
    pub id: Uuid,
    pub node_id: Uuid,
    pub prompt: String,
    pub response: String,
    pub status: String,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub revises_turn_id: Option<Uuid>,
    pub context_stale: bool,
    pub request_key: Option<Uuid>,
    pub retrieval_status: String,
    pub sources: sqlx::types::Json<Vec<Source>>,
}

/// Panel metadata plus answers, or counts only when answer bodies were not requested.
#[derive(Debug, Serialize)]
pub struct HydratedNode {
    pub origin_prompt: Option<String>,
    pub origin_turn_number: Option<i64>,
    #[serde(flatten)]
    pub node: Node,
    pub turns: Vec<Turn>,
    pub turns_loaded: bool,
    pub turn_count: i64,
}

/// The chat data returned to the browser after access has been checked.
#[derive(Debug, Serialize)]
pub struct Hydration {
    pub exploration: Exploration,
    pub nodes: Vec<HydratedNode>,
    pub can_write: bool,
}

/// The exact conversation inputs compared again before a prepared answer starts.
#[derive(Debug, PartialEq, Eq)]
pub struct GenerationContext {
    pub knowledge_base: KnowledgeBase,
    pub root_topic: String,
    pub ancestor_titles: Vec<String>,
    pub turns: Vec<ContextTurn>,
    pub parent_response: Option<String>,
}

/// A previous completed question and answer used as AI context.
#[derive(Debug, FromRow, PartialEq, Eq)]
pub struct ContextTurn {
    pub prompt: String,
    pub response: String,
}

/// Returns the exploration and empty root panel just created, without fetching them again.
/// Does not include the owner token.
pub(crate) async fn create_exploration(
    pool: &PgPool,
    topic: &str,
    write_token_hash: &[u8],
    knowledge_base: KnowledgeBase,
    roadmap: Option<&crate::roadmap::RoadmapSnapshot>,
) -> Result<Hydration, DbError> {
    let exploration_id = Uuid::new_v4();
    let root_node_id = Uuid::new_v4();
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(445566)")
        .execute(&mut *tx)
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM explorations")
        .fetch_one(&mut *tx)
        .await?;
    if count >= crate::setting("MAX_STORED_EXPLORATIONS", 10_000) {
        return Err(DbError::Storage);
    }

    let exploration = sqlx::query_as::<_, Exploration>(
        "INSERT INTO explorations (id, title, root_node_id, write_token_hash, knowledge_base) VALUES ($1, $2, $3, $4, $5) RETURNING id,title,root_node_id,knowledge_base,created_at",
    )
    .bind(exploration_id)
    .bind(topic)
    .bind(root_node_id)
    .bind(write_token_hash)
    .bind(knowledge_base)
    .fetch_one(&mut *tx)
    .await?;
    let node = sqlx::query_as::<_, Node>(
        "INSERT INTO nodes (id, exploration_id, parent_id, title, depth) VALUES ($1, $2, NULL, $3, 0) RETURNING knowledge_base,id,exploration_id,parent_id,origin_turn_id,title,depth,created_at",
    )
    .bind(root_node_id)
    .bind(exploration_id)
    .bind(topic)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(roadmap) = roadmap {
        sqlx::query("INSERT INTO exploration_roadmaps (exploration_id,roadmap_id,curriculum_version,topic_id,snapshot) VALUES ($1,$2,$3,$4,$5)")
            .bind(exploration_id)
            .bind(&roadmap.roadmap_id)
            .bind(roadmap.roadmap_version as i32)
            .bind(&roadmap.topic_id)
            .bind(sqlx::types::Json(roadmap))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    Ok(Hydration {
        exploration,
        can_write: true,
        nodes: vec![HydratedNode {
            node,
            origin_prompt: None,
            origin_turn_number: None,
            turns: Vec::new(),
            turns_loaded: true,
            turn_count: 0,
        }],
    })
}

/// Deletes an owner's chat only when no answer still holds a live generation lease.
pub async fn delete_exploration(pool: &PgPool, id: Uuid, write_hash: &[u8]) -> Result<(), DbError> {
    let mut tx = pool.begin().await?;
    // Take locks in the same order as starting an answer, so starting and deleting cannot overlap.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(GENERATION_COORDINATION_LOCK_ID)
        .execute(&mut *tx)
        .await?;
    let owner: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM explorations WHERE id=$1 AND write_token_hash=$2)",
    )
    .bind(id)
    .bind(write_hash)
    .fetch_one(&mut *tx)
    .await?;
    if !owner {
        return Err(DbError::NotFound);
    }
    let live: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM turns t JOIN nodes n ON n.id=t.node_id WHERE n.exploration_id=$1 AND t.status='running' AND t.lease_expires_at>now())")
        .bind(id).fetch_one(&mut *tx).await?;
    if live {
        return Err(DbError::ActiveGeneration);
    }
    let result = sqlx::query("DELETE FROM explorations WHERE id = $1 AND write_token_hash = $2")
        .bind(id)
        .bind(write_hash)
        .execute(&mut *tx)
        .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    tx.commit().await?;
    Ok(())
}

pub async fn can_write(pool: &PgPool, id: Uuid, token_hash: &[u8]) -> Result<bool, DbError> {
    let mut connection = tumble_telemetry::quiz_stage("quiz_db_pool_wait", pool.acquire()).await?;
    let _execute = tumble_telemetry::QuizStage::new("quiz_db_execute");
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM explorations WHERE id = $1 AND write_token_hash = $2)",
    )
    .bind(id)
    .bind(token_hash)
    .fetch_one(&mut *connection)
    .await
    .map_err(Into::into)
}

#[derive(Debug, FromRow)]
struct ShareRow {
    node_id: Option<Uuid>,
}

/// Read access to either the entire tree or the path ending at one panel.
#[derive(Debug, PartialEq)]
pub enum ShareGrant {
    All,
    Path(Uuid),
}

/// Looks up whether a share token permits the full chat or one root-to-panel path.
pub async fn share_grant(
    pool: &PgPool,
    id: Uuid,
    token_hash: &[u8],
) -> Result<Option<ShareGrant>, DbError> {
    let row = sqlx::query_as::<_, ShareRow>(
        "SELECT node_id FROM exploration_shares WHERE exploration_id = $1 AND token_hash = $2",
    )
    .bind(id)
    .bind(token_hash)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| match row.node_id {
        Some(node_id) => ShareGrant::Path(node_id),
        None => ShareGrant::All,
    }))
}

/// Saves a hashed share token after checking the link limit and optional path endpoint.
pub async fn create_share(
    pool: &PgPool,
    id: Uuid,
    write_hash: &[u8],
    node_id: Option<Uuid>,
    token_hash: &[u8],
) -> Result<(), DbError> {
    let mut tx = pool.begin().await?;
    lock_owned_exploration(&mut tx, id, write_hash).await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM exploration_shares WHERE exploration_id=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if count >= crate::setting("MAX_SHARES_PER_EXPLORATION", 100) {
        return Err(DbError::Limit(
            "Maximum active sharing links reached; revoke an existing link",
        ));
    }
    let changed = if let Some(node_id) = node_id {
        sqlx::query(
            "INSERT INTO exploration_shares (token_hash, exploration_id, node_id)
             SELECT $1, $2, id FROM nodes WHERE id = $3 AND exploration_id = $2",
        )
        .bind(token_hash)
        .bind(id)
        .bind(node_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    } else {
        sqlx::query(
            "INSERT INTO exploration_shares (token_hash, exploration_id, node_id) VALUES ($1, $2, NULL)",
        )
        .bind(token_hash)
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    };
    if changed == 0 {
        return Err(DbError::NotFound);
    }
    tx.commit().await?;
    Ok(())
}

/// A share link identifier the owner can revoke, not the secret token itself.
#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct ShareListing {
    pub id: String,
    pub node_id: Option<Uuid>,
    pub title: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Returns revocable link identifiers without exposing the original share tokens.
pub async fn list_shares(pool: &PgPool, id: Uuid) -> Result<Vec<ShareListing>, DbError> {
    Ok(sqlx::query_as::<_, ShareListing>(
        "SELECT encode(s.token_hash, 'hex') AS id, s.node_id, n.title, s.created_at
         FROM exploration_shares s LEFT JOIN nodes n ON n.id = s.node_id
         WHERE s.exploration_id = $1 ORDER BY s.created_at DESC, id",
    )
    .bind(id)
    .fetch_all(pool)
    .await?)
}

/// Removes one share grant; later reads using that token will fail.
pub async fn revoke_share(
    pool: &PgPool,
    id: Uuid,
    write_hash: &[u8],
    hash: &[u8],
) -> Result<(), DbError> {
    let mut tx = pool.begin().await?;
    lock_owned_exploration(&mut tx, id, write_hash).await?;
    let result =
        sqlx::query("DELETE FROM exploration_shares WHERE exploration_id = $1 AND token_hash = $2")
            .bind(id)
            .bind(hash)
            .execute(&mut *tx)
            .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    tx.commit().await?;
    Ok(())
}

/// Loads the allowed chat tree, optionally leaving answer bodies for later panel requests.
pub async fn hydrate(
    pool: &PgPool,
    id: Uuid,
    can_write: bool,
    path_tip: Option<Uuid>,
    metadata_only: bool,
) -> Result<Hydration, DbError> {
    let exploration = sqlx::query_as::<_, Exploration>(
        "SELECT id, title, root_node_id, knowledge_base, created_at FROM explorations WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or(DbError::NotFound)?;

    let nodes = if let Some(tip) = path_tip {
        sqlx::query_as::<_, Node>(
            "WITH RECURSIVE lineage AS (
                SELECT id, exploration_id, parent_id, origin_turn_id, title, depth, created_at, knowledge_base
                FROM nodes WHERE id = $1 AND exploration_id = $2
                UNION ALL
                SELECT parent.id, parent.exploration_id, parent.parent_id, parent.origin_turn_id, parent.title, parent.depth, parent.created_at, parent.knowledge_base
                FROM nodes parent JOIN lineage child ON parent.id = child.parent_id
                WHERE parent.exploration_id = $2
            )
            SELECT id, exploration_id, parent_id, origin_turn_id, title, depth, created_at, knowledge_base FROM lineage ORDER BY depth",
        )
        .bind(tip)
        .bind(id)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, Node>(
            "SELECT id, exploration_id, parent_id, origin_turn_id, title, depth, created_at, knowledge_base FROM nodes WHERE exploration_id = $1 ORDER BY created_at, id",
        )
        .bind(id)
        .fetch_all(pool)
        .await?
    };
    let node_ids: Vec<_> = nodes.iter().map(|node| node.id).collect();
    let index: HashMap<Uuid, usize> = node_ids
        .iter()
        .enumerate()
        .map(|(position, id)| (*id, position))
        .collect();
    let mut hydrated: Vec<_> = nodes
        .into_iter()
        .map(|node| HydratedNode {
            origin_prompt: None,
            origin_turn_number: None,
            turn_count: 0,
            node,
            turns: Vec::new(),
            turns_loaded: !metadata_only,
        })
        .collect();
    // Loaded answers already give each panel's count, so only a metadata read runs the count query.
    if metadata_only {
        let counts: Vec<(Uuid, i64)> = sqlx::query_as("SELECT node_id, count(*) FROM turns WHERE node_id = ANY($1) AND superseded_at IS NULL GROUP BY node_id")
            .bind(&node_ids).fetch_all(pool).await?;
        for (node_id, count) in counts {
            hydrated[index[&node_id]].turn_count = count;
        }
    } else {
        let turns = sqlx::query_as::<_, Turn>(concat!(
            select_turns!(),
            "WHERE node_id = ANY($1) AND superseded_at IS NULL ORDER BY created_at, id"
        ))
        .bind(&node_ids)
        .fetch_all(pool)
        .await?;
        for turn in turns {
            let node = &mut hydrated[index[&turn.node_id]];
            node.turn_count += 1;
            node.turns.push(turn);
        }
    }
    // Include a short version of the original question only if the caller can read its parent panel.
    // Revisions keep the original creation time, so count each timestamp as one exchange.
    let origins: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT n.id,left(t.prompt,180),
            (SELECT count(DISTINCT earlier.created_at) FROM turns earlier WHERE earlier.node_id=n.parent_id AND earlier.created_at<=t.created_at)
         FROM nodes n JOIN turns t ON t.id=n.origin_turn_id AND t.node_id=n.parent_id
         WHERE n.id=ANY($1) AND n.parent_id=ANY($1)",
    ).bind(&node_ids).fetch_all(pool).await?;
    for (node_id, prompt, number) in origins {
        let node = &mut hydrated[index[&node_id]];
        node.origin_prompt = Some(prompt);
        node.origin_turn_number = Some(number);
    }

    Ok(Hydration {
        exploration,
        nodes: hydrated,
        can_write,
    })
}

/// Reuses a matching branch or creates one with a frozen copy of its parent explanation.
pub async fn create_child(
    pool: &PgPool,
    exploration_id: Uuid,
    parent_id: Uuid,
    concept: &str,
    origin_turn_id: Option<Uuid>,
    max_depth: u32,
    max_nodes: u32,
) -> Result<(Node, bool), DbError> {
    let mut tx = pool.begin().await?;
    lock_exploration(&mut tx, exploration_id).await?;

    let parent_depth: Option<i32> =
        sqlx::query_scalar("SELECT depth FROM nodes WHERE id = $1 AND exploration_id = $2")
            .bind(parent_id)
            .bind(exploration_id)
            .fetch_optional(&mut *tx)
            .await?;
    let parent_depth = parent_depth.ok_or(DbError::NotFound)?;

    let existing = sqlx::query_as::<_, Node>(
        "SELECT id, exploration_id, parent_id, origin_turn_id, title, depth, created_at, knowledge_base FROM nodes
         WHERE exploration_id = $1 AND parent_id = $2 AND lower(btrim(title)) = lower(btrim($3))
         ORDER BY created_at, id LIMIT 1",
    )
    .bind(exploration_id)
    .bind(parent_id)
    .bind(concept)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(node) = existing {
        tx.commit().await?;
        return Ok((node, false));
    }

    if let Some(turn_id) = origin_turn_id {
        let valid: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM turns WHERE id = $1 AND node_id = $2)")
                .bind(turn_id)
                .bind(parent_id)
                .fetch_one(&mut *tx)
                .await?;
        if !valid {
            return Err(DbError::NotFound);
        }
    }

    if parent_depth >= max_depth as i32 {
        return Err(DbError::Limit("Maximum exploration depth reached"));
    }

    let node_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM nodes WHERE exploration_id = $1")
            .bind(exploration_id)
            .fetch_one(&mut *tx)
            .await?;
    if node_count >= i64::from(max_nodes) {
        return Err(DbError::Limit("Maximum nodes per exploration reached"));
    }

    let node = sqlx::query_as::<_, Node>(
        "INSERT INTO nodes (id, exploration_id, parent_id, title, depth, origin_turn_id, knowledge_base) VALUES ($1, $2, $3, $4, $5, $6, (SELECT knowledge_base FROM nodes WHERE id=$3)) RETURNING id, exploration_id, parent_id, origin_turn_id, title, depth, created_at, knowledge_base",
    )
    .bind(Uuid::new_v4())
    .bind(exploration_id)
    .bind(parent_id)
    .bind(concept)
    .bind(parent_depth + 1)
    .bind(origin_turn_id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE nodes SET origin_response = (SELECT response FROM turns WHERE node_id = $2 AND ($3::uuid IS NULL OR id = $3) AND ($3::uuid IS NOT NULL OR (status = 'completed' AND superseded_at IS NULL)) ORDER BY created_at DESC, id DESC LIMIT 1) WHERE id = $1")
        .bind(node.id).bind(parent_id).bind(origin_turn_id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok((node, true))
}

/// Loads the path and recent usable answers needed to prepare the next AI request.
pub async fn generation_context(
    pool: &PgPool,
    exploration_id: Uuid,
    node_id: Uuid,
    history_limit: u32,
    exclude_turn: Option<Uuid>,
) -> Result<GenerationContext, DbError> {
    let pool_timer = tumble_telemetry::Stage::new("context_pool_wait");
    let mut connection = pool.acquire().await?;
    drop(pool_timer);
    generation_context_on(
        &mut connection,
        exploration_id,
        node_id,
        history_limit,
        exclude_turn,
    )
    .await
}

/// Reads answer context on an existing connection, including inside a locked transaction.
async fn generation_context_on(
    connection: &mut PgConnection,
    exploration_id: Uuid,
    node_id: Uuid,
    history_limit: u32,
    exclude_turn: Option<Uuid>,
) -> Result<GenerationContext, DbError> {
    let (root_topic, parent_response, knowledge_base, ancestor_titles): (
        String,
        Option<String>,
        KnowledgeBase,
        Vec<String>,
    ) = sqlx::query_as(
        "WITH RECURSIVE lineage AS (
            SELECT id,parent_id,title,depth FROM nodes WHERE id=$1 AND exploration_id=$2
            UNION ALL
            SELECT p.id,p.parent_id,p.title,p.depth FROM nodes p JOIN lineage c ON p.id=c.parent_id
        ) SELECT e.title,n.origin_response,coalesce(n.knowledge_base,e.knowledge_base),
            (SELECT array_agg(title ORDER BY depth) FROM lineage)
          FROM nodes n JOIN explorations e ON e.id=n.exploration_id WHERE n.id=$1 AND e.id=$2",
    )
    .bind(node_id)
    .bind(exploration_id)
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(DbError::NotFound)?;

    let turns = sqlx::query_as::<_, ContextTurn>(
        "SELECT prompt, response FROM (
            SELECT prompt, response, created_at, id FROM turns
            WHERE node_id = $1 AND status = 'completed' AND superseded_at IS NULL AND NOT context_stale AND ($3::uuid IS NULL OR created_at < (SELECT created_at FROM turns WHERE id = $3))
            ORDER BY created_at DESC, id DESC LIMIT $2
        ) recent ORDER BY created_at, id",
    )
    .bind(node_id)
    .bind(i64::from(history_limit))
    .bind(exclude_turn)
    .fetch_all(&mut *connection)
    .await?;

    Ok(GenerationContext {
        knowledge_base,
        root_topic,
        ancestor_titles,
        turns,
        parent_response,
    })
}

/// Inputs and limits needed to start a new answer or revise an existing one.
pub struct BeginTurn<'a> {
    pub exploration_id: Uuid,
    pub node_id: Uuid,
    pub prompt: &'a str,
    pub revision: Option<Uuid>,
    pub request_key: Option<Uuid>,
    pub max_turns: u32,
    pub max_generations: usize,
}

impl BeginTurn<'_> {
    /// A request key may be replayed only for the same revision target and prompt.
    fn fingerprint(&self) -> String {
        format!(
            "{}:{}",
            self.revision.map(|id| id.to_string()).unwrap_or_default(),
            self.prompt
        )
    }
}

/// Returns the attempt already saved under this request key, so a retry never pays twice.
pub async fn replayed_turn<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    request: &BeginTurn<'_>,
) -> Result<Option<Uuid>, DbError> {
    let Some(key) = request.request_key else {
        return Ok(None);
    };
    let previous: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT t.id,t.request_fingerprint FROM turns t JOIN nodes n ON n.id=t.node_id WHERE t.node_id=$1 AND t.request_key=$2 AND n.exploration_id=$3",
    )
    .bind(request.node_id)
    .bind(key)
    .bind(request.exploration_id)
    .fetch_optional(executor)
    .await?;
    match previous {
        Some((id, saved)) if saved == request.fingerprint() => Ok(Some(id)),
        Some(_) => Err(DbError::IdempotencyConflict),
        None => Ok(None),
    }
}

/// Counts that decide whether one more answer fits the configured capacity.
#[derive(FromRow)]
struct GenerationLoad {
    running: bool,
    active: i64,
    stored: i64,
    panel: i64,
}

impl GenerationLoad {
    fn check(&self, request: &BeginTurn<'_>) -> Result<(), DbError> {
        if self.active >= request.max_generations as i64 {
            return Err(DbError::Capacity);
        }
        if self.stored >= crate::setting("MAX_STORED_TURNS", 100_000) {
            return Err(DbError::Storage);
        }
        if request.revision.is_none() && self.panel >= i64::from(request.max_turns) {
            return Err(DbError::Limit("Maximum turns per panel reached"));
        }
        Ok(())
    }
}

/// Checks limits before searching for supporting information.
/// Checks again when starting the answer, since other requests may change the counts.
/// This check does not reserve an answer slot.
pub async fn generation_preflight(pool: &PgPool, request: &BeginTurn<'_>) -> Result<(), DbError> {
    #[derive(FromRow)]
    struct Preflight {
        found: bool,
        #[sqlx(flatten)]
        load: GenerationLoad,
    }
    let Preflight { found, load } = sqlx::query_as(
        "SELECT
          EXISTS(SELECT 1 FROM nodes WHERE id=$1 AND exploration_id=$2)
            AND ($3::uuid IS NULL OR EXISTS(SELECT 1 FROM turns WHERE id=$3 AND node_id=$1 AND superseded_at IS NULL AND status!='running')) AS found,
          EXISTS(SELECT 1 FROM turns WHERE node_id=$1 AND status='running' AND lease_expires_at>now()) AS running,
          (SELECT count(*) FROM turns WHERE status='running' AND lease_expires_at>now()) AS active,
          (SELECT count(*) FROM turns) AS stored,
          (SELECT count(*) FROM turns WHERE node_id=$1 AND superseded_at IS NULL) AS panel",
    )
    .bind(request.node_id)
    .bind(request.exploration_id)
    .bind(request.revision)
    .fetch_one(pool)
    .await?;
    if !found {
        return Err(DbError::NotFound);
    }
    if load.running {
        return Err(DbError::RunningTurn);
    }
    load.check(request)
}

/// Starts an answer after checking limits and making sure its prepared inputs still match.
/// Keeps these checks and database changes together so other requests cannot interfere.
/// If this request already started, returns its existing turn without rechecking the inputs.
pub async fn begin_prepared_turn(
    pool: &PgPool,
    request: &BeginTurn<'_>,
    expected_context: &GenerationContext,
) -> Result<(Uuid, bool), DbError> {
    let BeginTurn {
        exploration_id,
        node_id,
        prompt,
        revision,
        request_key,
        ..
    } = *request;
    let pool_timer = tumble_telemetry::Stage::new("admission_pool_wait");
    let mut tx = pool.begin().await?;
    drop(pool_timer);
    let lock_timer = tumble_telemetry::Stage::new("admission_global_lock_wait");
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(GENERATION_COORDINATION_LOCK_ID)
        .execute(&mut *tx)
        .await?;
    drop(lock_timer);
    let _locked_timer = tumble_telemetry::Stage::new("admission_global_lock_held");
    // Lock the exploration before its panels, matching other updates to avoid deadlocks.
    lock_exploration(&mut tx, exploration_id).await?;
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM nodes WHERE id = $1 AND exploration_id = $2 FOR UPDATE")
            .bind(node_id)
            .bind(exploration_id)
            .fetch_optional(&mut *tx)
            .await?;
    if found.is_none() {
        return Err(DbError::NotFound);
    }
    if let Some(id) = replayed_turn(&mut *tx, request).await? {
        return Ok((id, false));
    }
    sqlx::query(FAIL_EXPIRED_TURNS).execute(&mut *tx).await?;
    // One round trip while the global lock is held; expired leases were failed just above.
    let load: GenerationLoad = sqlx::query_as(
        "SELECT
          EXISTS(SELECT 1 FROM turns WHERE node_id=$1 AND status='running') AS running,
          (SELECT count(*) FROM turns WHERE status='running') AS active,
          (SELECT count(*) FROM turns) AS stored,
          (SELECT count(*) FROM turns WHERE node_id=$1 AND superseded_at IS NULL) AS panel",
    )
    .bind(node_id)
    .fetch_one(&mut *tx)
    .await?;
    if load.running {
        return Err(DbError::RunningTurn);
    }
    // No answer is running in this panel. The exploration lock also blocks new answers
    // while we check the saved inputs.
    let current_context = generation_context_on(
        &mut tx,
        exploration_id,
        node_id,
        crate::HISTORY_TURNS,
        revision,
    )
    .await?;
    if &current_context != expected_context {
        return Err(DbError::ContextChanged);
    }
    load.check(request)?;
    if let Some(old) = revision {
        let created: Option<DateTime<Utc>> = sqlx::query_scalar("UPDATE turns SET superseded_at = now() WHERE id = $1 AND node_id = $2 AND status != 'running' AND superseded_at IS NULL RETURNING created_at")
            .bind(old).bind(node_id).fetch_optional(&mut *tx).await?;
        let created = created.ok_or(DbError::NotFound)?;
        sqlx::query("UPDATE turns SET context_stale = true WHERE node_id = $1 AND created_at > $2 AND superseded_at IS NULL")
            .bind(node_id).bind(created).execute(&mut *tx).await?;
    }
    let knowledge_base = &expected_context.knowledge_base;
    let id = Uuid::new_v4();
    // Keep a revised exchange in its original place in the conversation.
    sqlx::query("INSERT INTO turns (id, node_id, prompt, status, request_key, request_fingerprint, revises_turn_id, created_at, knowledge_base) VALUES ($1,$2,$3,'running',$4,$5,$6,coalesce((SELECT created_at FROM turns WHERE id = $6), now()),$7)")
        .bind(id).bind(node_id).bind(prompt).bind(request_key).bind(request.fingerprint()).bind(revision).bind(knowledge_base).execute(&mut *tx).await?;
    sqlx::query("UPDATE explorations SET last_activity_at = now() WHERE id = $1")
        .bind(exploration_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((id, true))
}

/// Loads one answer version from its panel, including an older revised version.
pub async fn turn(pool: &PgPool, node_id: Uuid, id: Uuid) -> Result<Turn, DbError> {
    sqlx::query_as(concat!(select_turns!(), "WHERE node_id=$1 AND id=$2"))
        .bind(node_id)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(DbError::NotFound)
}

pub async fn node_turns(pool: &PgPool, node_id: Uuid) -> Result<Vec<Turn>, DbError> {
    Ok(sqlx::query_as(concat!(
        select_turns!(),
        "WHERE node_id=$1 AND superseded_at IS NULL ORDER BY created_at,id"
    ))
    .bind(node_id)
    .fetch_all(pool)
    .await?)
}

pub async fn history(pool: &PgPool, node_id: Uuid) -> Result<Vec<Turn>, DbError> {
    Ok(sqlx::query_as(concat!(
        select_turns!(),
        "WHERE node_id=$1 AND superseded_at IS NOT NULL ORDER BY superseded_at DESC LIMIT 30"
    ))
    .bind(node_id)
    .fetch_all(pool)
    .await?)
}

/// Extends a running answer's right to save; an expired lease cannot be revived here.
pub async fn renew_lease(pool: &PgPool, id: Uuid) -> Result<(), DbError> {
    let result = sqlx::query("UPDATE turns SET lease_expires_at = now() + interval '90 seconds' WHERE id = $1 AND status = 'running' AND lease_expires_at > now()")
        .bind(id).execute(pool).await?;
    if result.rows_affected() != 1 {
        return Err(DbError::LostLease);
    }
    Ok(())
}

/// Replaces the owner token hash only if the old hash still matches.
pub async fn rotate_token(pool: &PgPool, id: Uuid, old: &[u8], new: &[u8]) -> Result<(), DbError> {
    let result = sqlx::query(
        "UPDATE explorations SET write_token_hash=$3 WHERE id=$1 AND write_token_hash=$2",
    )
    .bind(id)
    .bind(old)
    .bind(new)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

/// Counts this request in a shared one-minute bucket and reports whether it fits the limit.
pub async fn consume_rate(pool: &PgPool, key: &str, limit: i64) -> Result<bool, DbError> {
    let mut connection = tumble_telemetry::quiz_stage("quiz_db_pool_wait", pool.acquire()).await?;
    let _execute = tumble_telemetry::QuizStage::new("quiz_db_execute");
    let count: i64 = sqlx::query_scalar("INSERT INTO request_buckets (key,window_start,count) VALUES ($1,date_trunc('minute',now()),1) ON CONFLICT(key,window_start) DO UPDATE SET count=request_buckets.count+1 RETURNING count")
        .bind(key).fetch_one(&mut *connection).await?;
    Ok(count <= limit)
}

/// Expires abandoned work and old counters; deletes inactive chats only when retention is enabled.
pub async fn maintenance(pool: &PgPool, retention_days: u32) -> Result<(), DbError> {
    sqlx::query(FAIL_EXPIRED_TURNS).execute(pool).await?;
    sqlx::query("UPDATE model_usage SET status='unknown',finished_at=now() WHERE status='pending' AND expires_at<now()")
        .execute(pool).await?;
    sqlx::query("UPDATE turns SET concept_annotation_status='failed' WHERE concept_annotation_status='pending' AND concept_annotation_requested_at < now()-make_interval(secs => $1)")
        .bind(crate::concepts::CONCEPT_ANNOTATION_SAVE_DEADLINE_SECONDS)
        .execute(pool).await?;
    sqlx::query("DELETE FROM request_buckets WHERE window_start < now() - interval '2 minutes'")
        .execute(pool)
        .await?;
    if retention_days > 0 {
        let mut tx = pool.begin().await?;
        // Take the shared lock before locking explorations, just like starting answers and deleting chats.
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(GENERATION_COORDINATION_LOCK_ID)
            .execute(&mut *tx)
            .await?;
        let days = retention_days.min(36500) as i32;
        let candidates: Vec<Uuid> = sqlx::query_scalar("SELECT e.id FROM explorations e WHERE last_activity_at < now()-make_interval(days=>$1) AND NOT EXISTS(SELECT 1 FROM nodes n JOIN turns t ON t.node_id=n.id WHERE n.exploration_id=e.id AND t.status='running') ORDER BY last_activity_at,e.id LIMIT 100 FOR UPDATE OF e SKIP LOCKED")
            .bind(days).fetch_all(&mut *tx).await?;
        // Now that the explorations are locked, check again that they are old and have no running answers.
        sqlx::query("DELETE FROM explorations e WHERE id=ANY($1) AND last_activity_at < now()-make_interval(days=>$2) AND NOT EXISTS(SELECT 1 FROM nodes n JOIN turns t ON t.node_id=n.id WHERE n.exploration_id=e.id AND t.status='running')")
            .bind(&candidates).bind(days).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    Ok(())
}

/// Chat-wide defaults and panel overrides returned after a source change.
#[derive(Serialize)]
pub struct KnowledgeSettings {
    pub exploration_id: Uuid,
    pub knowledge_base: KnowledgeBase,
    pub nodes: Vec<NodeKnowledgeSetting>,
}
/// A panel source override; None means use the chat default.
#[derive(Serialize, FromRow)]
pub struct NodeKnowledgeSetting {
    pub id: Uuid,
    pub knowledge_base: Option<KnowledgeBase>,
}

/// Changes one panel override or resets all panels to a new chat-wide choice.
pub async fn update_knowledge_base(
    pool: &PgPool,
    id: Uuid,
    write_hash: &[u8],
    knowledge_base: KnowledgeBase,
    node: Option<Uuid>,
) -> Result<KnowledgeSettings, DbError> {
    let mut tx = pool.begin().await?;
    lock_exploration(&mut tx, id).await?;
    let owner: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM explorations WHERE id=$1 AND write_token_hash=$2)",
    )
    .bind(id)
    .bind(write_hash)
    .fetch_one(&mut *tx)
    .await?;
    if !owner {
        return Err(DbError::NotFound);
    }
    if let Some(node) = node {
        let changed =
            sqlx::query("UPDATE nodes SET knowledge_base=$3 WHERE id=$1 AND exploration_id=$2")
                .bind(node)
                .bind(id)
                .bind(knowledge_base)
                .execute(&mut *tx)
                .await?;
        if changed.rows_affected() != 1 {
            return Err(DbError::NotFound);
        }
    } else {
        sqlx::query("UPDATE explorations SET knowledge_base=$2 WHERE id=$1")
            .bind(id)
            .bind(knowledge_base)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE nodes SET knowledge_base=NULL WHERE exploration_id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE explorations SET last_activity_at=now() WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let default = sqlx::query_scalar("SELECT knowledge_base FROM explorations WHERE id=$1")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let nodes = sqlx::query_as(
        "SELECT id,knowledge_base FROM nodes WHERE exploration_id=$1 ORDER BY created_at,id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(KnowledgeSettings {
        exploration_id: id,
        knowledge_base: default,
        nodes,
    })
}

/// Pins the sources used for this answer while its generation lease is still valid.
pub async fn save_retrieval(
    pool: &PgPool,
    turn_id: Uuid,
    status: &str,
    sources: &[Source],
) -> Result<(), DbError> {
    let result = sqlx::query(
        "UPDATE turns SET retrieval_status = $2, sources = $3 WHERE id = $1 AND status = 'running' AND lease_expires_at > now()",
    )
    .bind(turn_id)
    .bind(status)
    .bind(sqlx::types::Json(sources))
    .execute(pool)
    .await?;
    if result.rows_affected() != 1 {
        return Err(DbError::LostLease);
    }
    Ok(())
}

const FAIL_EXPIRED_TURNS: &str = "UPDATE turns SET status = 'failed', error = 'Generation lease expired', completed_at = now() WHERE status = 'running' AND lease_expires_at <= now()";

/// Saves streamed text only while this attempt still owns a live lease.
pub async fn save_partial_turn(
    pool: &PgPool,
    turn_id: Uuid,
    response: &str,
) -> Result<(), DbError> {
    let result = sqlx::query("UPDATE turns SET response = $2 WHERE id = $1 AND status = 'running' AND lease_expires_at > now()")
        .bind(turn_id)
        .bind(response)
        .execute(pool)
        .await?;
    if result.rows_affected() != 1 {
        return Err(DbError::LostLease);
    }
    Ok(())
}

/// Marks a live attempt complete and saves its final answer together.
pub async fn complete_turn(pool: &PgPool, turn_id: Uuid, response: &str) -> Result<(), DbError> {
    let result = sqlx::query(
        "UPDATE turns SET response = $2, status = 'completed', error = NULL, completed_at = now() WHERE id = $1 AND status = 'running' AND lease_expires_at > now()",
    )
    .bind(turn_id)
    .bind(response)
    .execute(pool)
    .await?;
    if result.rows_affected() != 1 {
        return Err(DbError::LostLease);
    }
    Ok(())
}

/// Marks a live attempt failed while preserving any text already generated.
pub async fn fail_turn(
    pool: &PgPool,
    turn_id: Uuid,
    response: &str,
    message: &str,
) -> Result<(), DbError> {
    let result = sqlx::query(
        "UPDATE turns SET response = $2, status = 'failed', error = $3, completed_at = now() WHERE id = $1 AND status = 'running' AND lease_expires_at > now()",
    )
    .bind(turn_id)
    .bind(response)
    .bind(message)
    .execute(pool)
    .await?;
    if result.rows_affected() != 1 {
        return Err(DbError::LostLease);
    }
    Ok(())
}

/// Locks a chat only while the owner hash still matches; rotation must wait for this transaction.
pub(crate) async fn lock_owned_exploration(
    tx: &mut Transaction<'_, Postgres>,
    exploration_id: Uuid,
    write_hash: &[u8],
) -> Result<(), DbError> {
    let found = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM explorations WHERE id=$1 AND write_token_hash=$2 FOR UPDATE",
    )
    .bind(exploration_id)
    .bind(write_hash)
    .fetch_optional(&mut **tx)
    .await?;
    if found.is_none() {
        return Err(DbError::NotFound);
    }
    Ok(())
}

/// Locks one chat row until the transaction ends so related updates cannot overlap.
async fn lock_exploration(
    tx: &mut Transaction<'_, Postgres>,
    exploration_id: Uuid,
) -> Result<(), DbError> {
    let found =
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM explorations WHERE id = $1 FOR UPDATE")
            .bind(exploration_id)
            .fetch_optional(&mut **tx)
            .await?;
    if found.is_none() {
        return Err(DbError::NotFound);
    }
    Ok(())
}
