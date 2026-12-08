//! Searches saved chat content that the caller is allowed to read.
//! Owner tokens allow private access; read-only share tokens may restrict access to one path.
//! Search returns text pieces, not HTML highlights.

use crate::{
    AppState,
    access::{bearer_token, read_access, token_hash},
    db::DbError,
    error::{AppError, map_db_error, parse_id},
    operations,
};
use axum::{
    Json,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{sync::OnceLock, time::Duration};
use tokio::sync::Semaphore;
use uuid::Uuid;

const MIN_SEARCH_QUERY_CHARS: usize = 2;
const MAX_SEARCH_QUERY_CHARS: usize = 120;
const MAX_SEARCH_RESULTS: usize = 20;
const MAX_SEARCH_EXCERPT_CHARS: usize = 360;
const SEARCH_REQUESTS_PER_MINUTE: i64 = 60;
const MAX_CONCURRENT_SEARCHES: usize = 2;
const SEARCH_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const SEARCH_STATEMENT_TIMEOUT: Duration = Duration::from_secs(3);
const SNIPPET_LEADING_CHARS: i32 = 100;
const MAX_DATABASE_SNIPPET_CHARS: i32 = 1_200;
const HEADLINE_OPTIONS: &str = "MaxWords=45, MinWords=15, MaxFragments=1";
const TOPIC_ROW_TYPE: i32 = 0;
const EXCHANGE_ROW_TYPE: i32 = 1;

// These query expressions must continue to match the full-text indexes in migrations.
const SAVED_CONTENT_SEARCH_SQL: &str = r#"
WITH RECURSIVE
-- Resolve current owner/share credentials again inside this statement.
access AS (
    SELECT e.id, e.title,
           CASE WHEN e.write_token_hash = $2 THEN NULL::uuid ELSE s.node_id END AS tip
    FROM explorations e
    LEFT JOIN exploration_shares s ON s.exploration_id = e.id AND s.token_hash = $3
    WHERE e.id = $1 AND (e.write_token_hash = $2 OR s.token_hash IS NOT NULL)
    LIMIT 1
),
-- A path grant allows only the selected panel and its ancestors.
lineage AS (
    SELECT n.id, n.parent_id
    FROM nodes n JOIN access a ON n.id = a.tip AND n.exploration_id = a.id
    UNION
    SELECT n.id, n.parent_id
    FROM nodes n JOIN lineage l ON n.id = l.parent_id
    JOIN access a ON n.exploration_id = a.id
),
allowed AS (
    SELECT n.id, n.title, n.created_at, a.title AS exploration_title
    FROM nodes n JOIN access a ON n.exploration_id = a.id
    WHERE a.tip IS NULL OR n.id IN (SELECT id FROM lineage)
),
-- Tokenize user text, escape each term and require every term as a prefix match.
q AS (
    SELECT to_tsquery('simple'::regconfig, coalesce(string_agg(
        '''' || replace(replace(term,E'\\',E'\\\\'),'''','''''') || ''':*', ' & '
    ), '')) AS words
    FROM unnest(tsvector_to_array(to_tsvector('simple'::regconfig, $4))) terms(term)
),
-- Search current non-running answers and titles of panels with saved answers.
candidates AS (
    SELECT n.exploration_title, n.title AS node_title, n.id AS node_id,
           NULL::uuid AS turn_id, n.created_at, n.id, 0::int AS row_type, n.title AS content
    FROM allowed n CROSS JOIN q
    WHERE to_tsvector('simple'::regconfig, n.title) @@ q.words
      AND EXISTS (
          SELECT 1 FROM turns t
          WHERE t.node_id = n.id AND t.superseded_at IS NULL AND t.status != 'running'
      )
    UNION ALL
    SELECT n.exploration_title, n.title, n.id, t.id, t.created_at, t.id,
           1::int, t.prompt || ' ' || t.response
    FROM turns t JOIN allowed n ON n.id = t.node_id CROSS JOIN q
    WHERE t.superseded_at IS NULL AND t.status != 'running'
      AND to_tsvector('simple'::regconfig, t.prompt || ' ' || t.response) @@ q.words
),
-- Stable keyset pagination: request one extra result to detect another page.
page AS (
    SELECT * FROM candidates
    WHERE $5::timestamptz IS NULL
       OR (created_at, id, row_type) < ($5::timestamptz, $6::uuid, $7::int)
    ORDER BY created_at DESC, id DESC, row_type DESC
    LIMIT $8
)
-- Highlight only this small page; markers become text segments in Rust, never HTML.
SELECT exploration_title, node_title, node_id, turn_id, created_at, id, row_type,
       substring(headline FROM greatest(1, strpos(headline, chr(1)) - $9) FOR $10) AS snippet
FROM (
    SELECT page.*, ts_headline(
        'simple'::regconfig,
        replace(replace(content, chr(1), ''), chr(2), ''),
        (SELECT words FROM q),
        'StartSel=' || chr(1) || ', StopSel=' || chr(2) || ', ' || $11
    ) AS headline
    FROM page
) headlines
ORDER BY created_at DESC, id DESC, row_type DESC
"#;

/// Remembers the last result and binds the next page to the same query and chat.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SearchCursor {
    query_hash: String,
    exploration_id: Uuid,
    created_at: DateTime<Utc>,
    id: Uuid,
    row_type: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    query: String,
    cursor: Option<SearchCursor>,
    #[serde(default = "default_limit")]
    limit: usize,
}
fn default_limit() -> usize {
    MAX_SEARCH_RESULTS
}
/// Plain excerpt text and whether it should be visually highlighted.
#[derive(Serialize)]
pub struct SearchExcerptSegment {
    pub text: String,
    pub matched: bool,
}
/// One permitted panel title or answer match with a safe text excerpt.
#[derive(Serialize)]
pub struct SearchHit {
    pub exploration_id: Uuid,
    pub exploration_title: String,
    pub node_id: Uuid,
    pub node_title: String,
    pub turn_id: Option<Uuid>,
    pub kind: String,
    pub excerpt: Vec<SearchExcerptSegment>,
}
#[derive(Serialize)]
pub struct SearchPage {
    pub items: Vec<SearchHit>,
    pub next_cursor: Option<SearchCursor>,
}
/// A database match with the ordering keys needed to build the next-page cursor.
#[derive(sqlx::FromRow)]
struct SearchRow {
    exploration_title: String,
    node_title: String,
    node_id: Uuid,
    turn_id: Option<Uuid>,
    created_at: DateTime<Utc>,
    id: Uuid,
    row_type: i32,
    snippet: String,
}

/// Turns database highlight markers into plain text pieces with separate match flags.
fn excerpt(value: &str) -> Vec<SearchExcerptSegment> {
    let mut segments = vec![];
    let mut text = String::new();
    let mut matched = false;
    let mut count = 0;
    for c in value.chars() {
        if c == '\u{1}' || c == '\u{2}' {
            if !text.is_empty() {
                segments.push(SearchExcerptSegment {
                    text: std::mem::take(&mut text),
                    matched,
                });
            }
            matched = c == '\u{1}';
        } else {
            if count == MAX_SEARCH_EXCERPT_CHARS {
                text.push('…');
                break;
            }
            text.push(c);
            count += 1;
        }
    }
    if !text.is_empty() {
        segments.push(SearchExcerptSegment { text, matched });
    }
    segments
}

/// Checks access and cursor scope, searches permitted saved content and returns one bounded page.
pub async fn search(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    request: Result<Json<SearchRequest>, JsonRejection>,
) -> Result<Json<SearchPage>, AppError> {
    // This deadline includes authorization and rate checks, not just the final SQL query.
    // Axum has already extracted the request body before entering this handler.
    tokio::time::timeout(
        SEARCH_REQUEST_TIMEOUT,
        search_saved_content(state, id, headers, request),
    )
    .await
    .map_err(|_| search_timeout())?
}

/// Prepares and executes a saved-content search inside the handler's overall deadline.
async fn search_saved_content(
    state: AppState,
    id: String,
    headers: HeaderMap,
    request: Result<Json<SearchRequest>, JsonRejection>,
) -> Result<Json<SearchPage>, AppError> {
    let id = parse_id(&id)?;
    let Json(request) = request.map_err(|_| AppError::validation("Invalid search request"))?;
    let query = request
        .query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if !(MIN_SEARCH_QUERY_CHARS..=MAX_SEARCH_QUERY_CHARS).contains(&query.chars().count())
        || !(1..=MAX_SEARCH_RESULTS).contains(&request.limit)
        || query.chars().any(char::is_control)
    {
        return Err(AppError::validation(
            "Use 2–120 characters and a page size of 1–20",
        ));
    }
    let query_hash = blake3::hash(format!("prefix-v1:{}", query.to_lowercase()).as_bytes())
        .to_hex()
        .to_string();
    if request.cursor.as_ref().is_some_and(|cursor| {
        cursor.query_hash != query_hash
            || cursor.exploration_id != id
            || !matches!(cursor.row_type, TOPIC_ROW_TYPE | EXCHANGE_ROW_TYPE)
    }) {
        return Err(AppError::validation(
            "Start a new search when changing the query or exploration",
        ));
    }
    let (owner, _) = read_access(&state, id, &headers).await?;
    let owner_hash = if owner {
        bearer_token(&headers).map(token_hash)
    } else {
        None
    };
    let share_hash = if owner {
        None
    } else {
        headers
            .get("x-share-token")
            .and_then(|v| v.to_str().ok())
            .map(token_hash)
    };
    let identity = owner_hash
        .as_ref()
        .or(share_hash.as_ref())
        .expect("authorized search");
    operations::rate(
        &state.pool,
        &format!("search:{id}:{}", blake3::hash(identity).to_hex()),
        SEARCH_REQUESTS_PER_MINUTE,
    )
    .await?;
    static SLOTS: OnceLock<Semaphore> = OnceLock::new();
    let _slot = SLOTS
        .get_or_init(|| Semaphore::new(MAX_CONCURRENT_SEARCHES))
        .try_acquire()
        .map_err(|_| {
            AppError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "Search is busy; retry shortly",
            )
        })?;
    let mut transaction = state.pool.begin().await.map_err(map_search_db_error)?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(format!("{}ms", SEARCH_STATEMENT_TIMEOUT.as_millis()))
        .execute(&mut *transaction)
        .await
        .map_err(map_search_db_error)?;
    let mut rows = sqlx::query_as::<_, SearchRow>(SAVED_CONTENT_SEARCH_SQL)
        .bind(id)
        .bind(owner_hash)
        .bind(share_hash)
        .bind(&query)
        .bind(request.cursor.as_ref().map(|cursor| cursor.created_at))
        .bind(request.cursor.as_ref().map(|cursor| cursor.id))
        .bind(request.cursor.as_ref().map(|cursor| cursor.row_type))
        .bind(request.limit as i64 + 1)
        .bind(SNIPPET_LEADING_CHARS)
        .bind(MAX_DATABASE_SNIPPET_CHARS)
        .bind(HEADLINE_OPTIONS)
        .fetch_all(&mut *transaction)
        .await
        .map_err(map_search_db_error)?;
    transaction.commit().await.map_err(map_search_db_error)?;
    // Fetching one extra row tells us whether another page exists without a separate count query.
    let more = rows.len() > request.limit;
    rows.truncate(request.limit);
    let next_cursor = if more {
        rows.last().map(|row| SearchCursor {
            query_hash,
            exploration_id: id,
            created_at: row.created_at,
            id: row.id,
            row_type: row.row_type,
        })
    } else {
        None
    };
    Ok(Json(SearchPage {
        items: rows
            .into_iter()
            .map(|row| SearchHit {
                exploration_id: id,
                exploration_title: row.exploration_title,
                node_id: row.node_id,
                node_title: row.node_title,
                turn_id: row.turn_id,
                kind: if row.row_type == TOPIC_ROW_TYPE {
                    "topic"
                } else {
                    "exchange"
                }
                .into(),
                excerpt: excerpt(&row.snippet),
            })
            .collect(),
        next_cursor,
    }))
}

/// Uses one public response for the overall deadline and PostgreSQL query cancellation.
fn search_timeout() -> AppError {
    AppError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "Search timed out; try a more specific query",
    )
}

/// PostgreSQL uses SQLSTATE 57014 for cancelled queries, including statement timeouts.
fn map_search_db_error(error: sqlx::Error) -> AppError {
    if error
        .as_database_error()
        .and_then(|error| error.code())
        .as_deref()
        == Some("57014")
    {
        search_timeout()
    } else {
        map_db_error(DbError::from(error))
    }
}

#[cfg(test)]
#[path = "tests/search.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/search_access_tests.rs"]
mod access_tests;
