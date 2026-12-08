//! Handles chat creation, branches, saved answers, source choices and private usage reports.
//! Routes stay registered in lib.rs; request and response types live beside their handlers.

use crate::access::{
    authorize_node_read, authorize_write, bearer_token, new_token, read_access, token_hash,
};
use crate::db::{DbError, Hydration};
use crate::error::{AppError, json_body, map_db_error, parse_id, validated};
use crate::{AppState, db, operations, roadmap, setting};
use axum::{
    Json,
    extract::{ConnectInfo, Path, Query, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use tumble_knowledge::KnowledgeBase;
use tumble_provider::usage;
use uuid::Uuid;

const TOPIC_MAX_CHARS: usize = 500;

const CONCEPT_MAX_CHARS: usize = 200;

/// Inputs for a new chat; roadmap instructions are resolved from trusted IDs.
#[derive(Deserialize)]
pub(crate) struct CreateExplorationRequest {
    topic: String,
    #[serde(default)]
    knowledge_base: KnowledgeBase,
    #[serde(default)]
    roadmap: Option<roadmap::RoadmapSelection>,
}

/// The new chat bootstrap and its plaintext owner token, returned only at creation.
#[derive(Serialize)]
pub(crate) struct CreateExplorationResponse {
    exploration_id: Uuid,
    root_node_id: Uuid,
    write_token: String,
    bootstrap: db::Hydration,
    #[serde(skip_serializing_if = "Option::is_none")]
    roadmap_context: Option<bool>,
}

/// Identifies the parent panel, selected concept and optional originating answer.
#[derive(Deserialize)]
pub(crate) struct CreateNodeRequest {
    parent_id: String,
    concept: String,
    origin_turn_id: Option<String>,
}

/// The reopened or newly created panel and whether it was inserted.
#[derive(Serialize)]
pub(crate) struct CreateNodeResponse {
    #[serde(flatten)]
    node: db::Node,
    created: bool,
}

/// Chooses source settings for one panel or for the entire chat.
#[derive(Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ChangeKnowledgeBaseRequest {
    Branch {
        knowledge_base: KnowledgeBase,
        node_id: Uuid,
    },
    Conversation {
        knowledge_base: KnowledgeBase,
    },
}

/// Validates an owner's source choice before changing a panel or the whole chat.
pub(crate) async fn change_knowledge_base(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    request: Result<Json<ChangeKnowledgeBaseRequest>, JsonRejection>,
) -> Result<Json<db::KnowledgeSettings>, AppError> {
    let id = parse_id(&id)?;
    let (knowledge_base, node) = match json_body(request)? {
        ChangeKnowledgeBaseRequest::Branch {
            knowledge_base,
            node_id,
        } => (knowledge_base, Some(node_id)),
        ChangeKnowledgeBaseRequest::Conversation { knowledge_base } => (knowledge_base, None),
    };
    let owner = authorize_write(&state, id, &headers).await?;
    if !state.knowledge.supports(&knowledge_base) {
        return Err(AppError::validation(
            "One or more selected knowledge bases are not enabled on this server",
        ));
    }
    Ok(Json(
        db::update_knowledge_base(
            &state.pool,
            owner.exploration_id(),
            owner.token_hash(),
            knowledge_base,
            node,
        )
        .await
        .map_err(map_db_error)?,
    ))
}

/// Validates the topic, applies creation limits and returns a new private chat with its owner token.
pub(crate) async fn create_exploration(
    State(state): State<AppState>,
    peer: Result<ConnectInfo<std::net::SocketAddr>, axum::extract::rejection::ExtensionRejection>,
    request: Result<Json<CreateExplorationRequest>, JsonRejection>,
) -> Result<Json<CreateExplorationResponse>, AppError> {
    let request = json_body(request)?;
    let topic = validated(&request.topic, "Topic", TOPIC_MAX_CHARS)?;
    if !state.knowledge.supports(&request.knowledge_base) {
        return Err(AppError::validation(
            "One or more selected knowledge bases are not enabled on this server",
        ));
    }
    let roadmap = request
        .roadmap
        .as_ref()
        .map(|selection| {
            roadmap::resolve(selection)
                .ok_or_else(|| AppError::validation("Unknown roadmap, curriculum version or topic"))
        })
        .transpose()?;
    let peer = peer
        .ok()
        .map(|ConnectInfo(addr)| addr.ip().to_string())
        .unwrap_or_else(|| "local".into());
    let key = format!("create:{}", blake3::hash(peer.as_bytes()).to_hex());
    operations::rate(&state.pool, &key, setting("MAX_CREATIONS_PER_MINUTE", 10)).await?;
    operations::rate(
        &state.pool,
        "create:global",
        setting("MAX_GLOBAL_CREATIONS_PER_MINUTE", 60),
    )
    .await?;
    let write_token = new_token();
    let write_hash = token_hash(&write_token);
    let bootstrap = db::create_exploration(
        &state.pool,
        topic,
        &write_hash,
        request.knowledge_base,
        roadmap.as_ref(),
    )
    .await
    .map_err(map_db_error)?;
    Ok(Json(CreateExplorationResponse {
        exploration_id: bootstrap.exploration.id,
        root_node_id: bootstrap.exploration.root_node_id,
        write_token,
        bootstrap,
        roadmap_context: roadmap.as_ref().map(|_| true),
    }))
}

/// Optionally limits the owner usage report to one saved answer.
#[derive(Deserialize)]
pub(crate) struct UsageQuery {
    turn_id: Option<Uuid>,
}

/// Returns provider usage only to the chat owner, optionally filtered to one answer.
pub(crate) async fn get_usage(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<UsageQuery>,
) -> Result<Json<usage::Report>, AppError> {
    let id = parse_id(&id)?;
    let token = bearer_token(&headers).ok_or_else(|| {
        AppError::new(
            StatusCode::UNAUTHORIZED,
            "An owner bearer token is required",
        )
    })?;
    if !db::can_write(&state.pool, id, &token_hash(token))
        .await
        .map_err(map_db_error)?
    {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "Exploration was not found",
        ));
    }
    operations::rate(
        &state.pool,
        &format!("usage:{id}"),
        setting("MAX_REQUESTS_PER_MINUTE", 30),
    )
    .await?;
    usage::report(
        &state.pool,
        Some(id),
        query.turn_id,
        chrono::DateTime::UNIX_EPOCH,
    )
    .await
    .map(Json)
    .map_err(DbError::from)
    .map_err(map_db_error)
}

pub(crate) async fn delete_exploration(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, AppError> {
    let id = parse_id(&id)?;
    let token = bearer_token(&headers).ok_or_else(|| {
        AppError::new(StatusCode::UNAUTHORIZED, "A bearer write token is required")
    })?;
    db::delete_exploration(&state.pool, id, &token_hash(token))
        .await
        .map_err(map_db_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Chooses whether the initial chat response omits answer bodies.
#[derive(Deserialize, Default)]
pub(crate) struct HydrateQuery {
    #[serde(default)]
    metadata: bool,
}

/// Checks owner or share access before loading the permitted chat tree.
pub(crate) async fn get_exploration(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HydrateQuery>,
) -> Result<Json<Hydration>, AppError> {
    let id = parse_id(&id)?;
    let (can_write, path_tip) = read_access(&state, id, &headers).await?;
    db::hydrate(&state.pool, id, can_write, path_tip, query.metadata)
        .await
        .map(Json)
        .map_err(map_db_error)
}

pub(crate) async fn get_node_turns(
    State(state): State<AppState>,
    Path((id, node)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Vec<db::Turn>>, AppError> {
    let (id, node) = (parse_id(&id)?, parse_id(&node)?);
    authorize_node_read(&state, id, node, &headers).await?;
    db::node_turns(&state.pool, node)
        .await
        .map(Json)
        .map_err(map_db_error)
}

pub(crate) async fn get_turn(
    State(state): State<AppState>,
    Path((id, node, turn)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Json<db::Turn>, AppError> {
    let (id, node, turn) = (parse_id(&id)?, parse_id(&node)?, parse_id(&turn)?);
    authorize_node_read(&state, id, node, &headers).await?;
    db::turn(&state.pool, node, turn)
        .await
        .map(Json)
        .map_err(map_db_error)
}

pub(crate) async fn get_history(
    State(state): State<AppState>,
    Path((id, node)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Vec<db::Turn>>, AppError> {
    let (id, node) = (parse_id(&id)?, parse_id(&node)?);
    authorize_node_read(&state, id, node, &headers).await?;
    db::history(&state.pool, node)
        .await
        .map(Json)
        .map_err(map_db_error)
}

/// Creates or reopens a concept branch after checking owner access and input limits.
pub(crate) async fn create_node(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    request: Result<Json<CreateNodeRequest>, JsonRejection>,
) -> Result<Json<CreateNodeResponse>, AppError> {
    let request = json_body(request)?;
    let id = parse_id(&id)?;
    let parent_id = parse_id(&request.parent_id)?;
    let concept = validated(&request.concept, "Concept", CONCEPT_MAX_CHARS)?;
    authorize_write(&state, id, &headers).await?;
    let (node, created) = db::create_child(
        &state.pool,
        id,
        parent_id,
        concept,
        request
            .origin_turn_id
            .as_deref()
            .map(parse_id)
            .transpose()?,
        state.limits.max_depth,
        state.limits.max_nodes,
    )
    .await
    .map_err(map_db_error)?;
    Ok(Json(CreateNodeResponse { node, created }))
}
