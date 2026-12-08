//! Connects API routes to the database, AI clients and shared application settings.
//! Start here to find the handler for an HTTP endpoint.
//! Feature-specific work lives in modules such as generation, learning and sketch.

mod access;
mod concepts;
pub mod db;
mod error;
mod exploration_routes;
mod generation;
mod learning;
mod markers;
mod monitoring;
mod operations;
mod prompt;
pub mod roadmap;
mod search;
mod sharing_routes;
mod sketch;

use std::{env, path::Path as FilePath, sync::Arc};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{StatusCode, header as http_header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Serialize;
use sqlx::PgPool;
use tokio::sync::Semaphore;
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

use error::AppError;
use tumble_knowledge::KnowledgeClient;
use tumble_provider::LlmClient;

const DEFAULT_API_BODY_BYTES: usize = 64 * 1024;
const SMALL_JSON_BODY_BYTES: usize = 4096;
const SKETCH_DOCUMENT_BODY_BYTES: usize = 2 * 1024 * 1024;
const SKETCH_IMAGE_BODY_BYTES: usize = 1200 * 1024;

const PROMPT_MAX_CHARS: usize = 8_000;
const HISTORY_TURNS: u32 = 8;

/// Caps on tree depth, panel count, questions per panel and simultaneous answers.
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_depth: u32,
    pub max_nodes: u32,
    pub max_turns: u32,
    pub max_generations: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_depth: 20,
            max_nodes: 100,
            max_turns: 30,
            max_generations: 4,
        }
    }
}

impl Limits {
    /// Loads limits from the environment, rejecting values that cannot be represented safely.
    pub fn from_env() -> Result<Self, std::io::Error> {
        let defaults = Self::default();
        let load = |name, default, maximum| match env::var(name) {
            Ok(value) => parse_limit_setting(name, &value, maximum),
            Err(env::VarError::NotPresent) => Ok(default),
            Err(env::VarError::NotUnicode(_)) => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{name} must be a positive integer no greater than {maximum}"),
            )),
        };
        Ok(Self {
            max_depth: load(
                "MAX_EXPLORATION_DEPTH",
                u64::from(defaults.max_depth),
                i32::MAX as u64,
            )? as u32,
            max_nodes: load(
                "MAX_EXPLORATION_NODES",
                u64::from(defaults.max_nodes),
                u64::from(u32::MAX),
            )? as u32,
            max_turns: load(
                "MAX_TURNS_PER_PANEL",
                u64::from(defaults.max_turns),
                u64::from(u32::MAX),
            )? as u32,
            max_generations: load(
                "MAX_CONCURRENT_GENERATIONS",
                defaults.max_generations as u64,
                (Semaphore::MAX_PERMITS as u64).min(i64::MAX as u64),
            )? as usize,
        })
    }
}

/// Validates explicit startup limits before narrowing them to database or semaphore types.
fn parse_limit_setting(name: &str, value: &str, maximum: u64) -> Result<u64, std::io::Error> {
    value
        .parse::<u64>()
        .ok()
        .filter(|value| (1..=maximum).contains(value))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{name} must be a positive integer no greater than {maximum}"),
            )
        })
}

/// A positive number from the environment, or `default` when unset or invalid.
pub fn setting<T>(name: &str, default: T) -> T
where
    T: std::str::FromStr + PartialOrd + From<u8> + Copy,
{
    env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > T::from(0))
        .unwrap_or(default)
}

/// Shared database connections, provider clients and controls cloned into request handlers.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub llm: LlmClient,
    sketch_vision: Option<LlmClient>,
    pub limits: Limits,
    pub knowledge: KnowledgeClient,
    pub catalog: Arc<tumble_catalog::KnowledgeCatalog>,
    monitoring: monitoring::Monitor,
    generation_slots: Arc<Semaphore>,
    concept_slots: Arc<Semaphore>,
    shutdown: tokio_util::sync::CancellationToken,
}

impl AppState {
    /// Stop new generation and cancel workers, preserving their persisted partials.
    pub fn begin_shutdown(&self) {
        self.shutdown.cancel();
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutdown.is_cancelled()
    }

    /// Wait for shutdown, including shutdown requested before this waiter was created.
    pub async fn wait_for_shutdown(&self) {
        self.shutdown.cancelled().await;
    }

    /// Builds shared clients and local concurrency limits used by request handlers.
    pub fn new(
        pool: PgPool,
        llm: LlmClient,
        limits: Limits,
        catalog: tumble_catalog::KnowledgeCatalog,
    ) -> Self {
        let generation_slots = Arc::new(Semaphore::new(limits.max_generations));
        let catalog = Arc::new(catalog);
        let knowledge = KnowledgeClient::from_catalog(&catalog);
        let monitoring = monitoring::Monitor::new(&llm, &knowledge);
        Self {
            pool,
            sketch_vision: LlmClient::sketch_vision_from_env(),
            llm,
            limits,
            generation_slots,
            concept_slots: Arc::new(Semaphore::new(2)),
            shutdown: tokio_util::sync::CancellationToken::new(),
            knowledge,
            catalog,
            monitoring,
        }
    }
}

fn api(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/monitoring", get(monitoring::get_monitoring))
        .route("/knowledge-bases", get(knowledge_bases))
        .route("/article-suggestions", get(article_suggestions))
        .route(
            "/explorations/{id}/usage",
            get(exploration_routes::get_usage),
        )
        .route(
            "/explorations/{id}/sketchboard",
            get(sketch::get_board)
                .put(sketch::save_board)
                .layer(DefaultBodyLimit::max(SKETCH_DOCUMENT_BODY_BYTES)),
        )
        .route(
            "/explorations/{id}/sketchboard/recognize",
            post(sketch::recognize).layer(DefaultBodyLimit::max(SKETCH_IMAGE_BODY_BYTES)),
        )
        .route(
            "/explorations/{id}/sketchboard/assess",
            post(sketch::assess).layer(DefaultBodyLimit::max(SMALL_JSON_BODY_BYTES)),
        )
        .route(
            "/explorations/{id}/summaries",
            get(learning::get_summary)
                .post(learning::create_summary)
                .layer(DefaultBodyLimit::max(SMALL_JSON_BODY_BYTES)),
        )
        .route(
            "/explorations/{id}/quizzes",
            post(learning::create_quiz).layer(DefaultBodyLimit::max(SMALL_JSON_BODY_BYTES)),
        )
        .route(
            "/explorations/{id}/quizzes/{quiz}/attempts",
            post(learning::grade_quiz).layer(DefaultBodyLimit::max(SMALL_JSON_BODY_BYTES)),
        )
        .route(
            "/explorations/{id}/search",
            post(search::search).layer(DefaultBodyLimit::max(SMALL_JSON_BODY_BYTES)),
        )
        .route(
            "/explorations/{id}/knowledge-base",
            axum::routing::patch(exploration_routes::change_knowledge_base),
        )
        .route(
            "/explorations",
            post(exploration_routes::create_exploration),
        )
        .route(
            "/explorations/{id}",
            get(exploration_routes::get_exploration).delete(exploration_routes::delete_exploration),
        )
        .route(
            "/explorations/{id}/owner-token",
            post(sharing_routes::rotate_owner_token),
        )
        .route(
            "/explorations/{id}/nodes/{node_id}/turns/{turn_id}",
            get(exploration_routes::get_turn),
        )
        .route(
            "/explorations/{id}/nodes/{node_id}/history",
            get(exploration_routes::get_history),
        )
        .route(
            "/explorations/{id}/share",
            post(sharing_routes::create_share),
        )
        .route(
            "/explorations/{id}/shares",
            get(sharing_routes::list_shares),
        )
        .route(
            "/explorations/{id}/shares/{share_id}",
            delete(sharing_routes::revoke_share),
        )
        .route(
            "/explorations/{id}/nodes",
            post(exploration_routes::create_node),
        )
        .route(
            "/explorations/{id}/nodes/{node_id}/turns",
            post(generation::create_turn).get(exploration_routes::get_node_turns),
        )
        .route(
            "/explorations/{id}/nodes/{node_id}/turns/{turn_id}/revise",
            post(generation::revise_turn),
        )
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(DEFAULT_API_BODY_BYTES))
        .with_state(state)
}

/// Builds an API-only router, useful when a separate development server serves the frontend.
pub fn app(state: AppState) -> Router {
    with_layers(Router::new().nest("/api", api(state)).fallback(not_found))
}

/// The API plus the built frontend; unknown non-API paths serve `index.html`.
pub fn app_with_static_dir(state: AppState, path: impl AsRef<FilePath>) -> Router {
    let path = path.as_ref();
    with_layers(
        Router::new().nest("/api", api(state)).fallback_service(
            ServeDir::new(path).fallback(ServeFile::new(path.join("index.html"))),
        ),
    )
}

fn with_layers(router: Router) -> Router {
    router
        .layer(axum::middleware::from_fn(operations::security_headers))
        .layer(TraceLayer::new_for_http())
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

/// Reports that the HTTP process is alive without contacting the database.
async fn health() -> Json<Health> {
    Json(Health { status: "ok" })
}

#[derive(Serialize)]
struct KnowledgeBaseOption {
    id: String,
    name: String,
    description: String,
    available: bool,
    unavailable_reason: Option<String>,
}
/// Returns knowledge-base article suggestions without allowing browser caching.
async fn article_suggestions(State(state): State<AppState>) -> impl IntoResponse {
    (
        [(http_header::CACHE_CONTROL, "no-store")],
        Json(state.knowledge.suggestions().await),
    )
}

/// Lists configured sources; availability here is configuration, not a live health check.
async fn knowledge_bases(State(state): State<AppState>) -> Json<Vec<KnowledgeBaseOption>> {
    Json(
        state
            .catalog
            .public_sources()
            .iter()
            .map(|definition| {
                let available =
                    definition.enabled && state.knowledge.is_source_configured(&definition.id);
                KnowledgeBaseOption {
                    id: definition.id.clone(),
                    name: definition.name.clone(),
                    description: definition.description.clone(),
                    available,
                    unavailable_reason: if available {
                        None
                    } else {
                        Some(
                            if state.catalog.platform_config().is_some() && definition.enabled {
                                "Configured search backend is unavailable or not enabled.".into()
                            } else {
                                "Not enabled on this server.".into()
                            },
                        )
                    },
                }
            })
            .collect(),
    )
}
/// Checks database connectivity and refuses readiness once shutdown begins.
async fn ready(State(state): State<AppState>) -> Result<Json<Health>, AppError> {
    if state.is_shutting_down() {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "API is shutting down",
        ));
    }
    // Bound both pool acquisition and the query, not just time spent waiting for a connection.
    match tokio::time::timeout(
        std::time::Duration::from_secs(2),
        sqlx::query("SELECT 1").execute(&state.pool),
    )
    .await
    {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => {
            tracing::warn!(%error, "Readiness database check failed");
            return Err(AppError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "Database is not ready",
            ));
        }
        Err(_) => {
            return Err(AppError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "Database readiness check timed out",
            ));
        }
    }
    Ok(Json(Health { status: "ok" }))
}

async fn not_found() -> Response {
    AppError::new(StatusCode::NOT_FOUND, "Route was not found").into_response()
}

#[cfg(test)]
#[path = "tests/lib.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/safety_tests.rs"]
mod safety_tests;

#[cfg(test)]
#[path = "tests/test_support.rs"]
mod test_support;

#[cfg(test)]
#[path = "tests/usage_tests.rs"]
mod usage_tests;

#[cfg(test)]
#[path = "tests/kb_configuration.rs"]
mod kb_configuration_tests;
