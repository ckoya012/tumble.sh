//! Protects explorations and enforces the boundaries of shared links.
//! Owner bearer tokens grant read/write access. Share tokens grant read-only.
//! Access to either the whole exploration or path ending at a shared node.

use crate::{
    AppState, db,
    error::{AppError, map_db_error},
    operations,
};
use axum::http::{HeaderMap, StatusCode};
use db::DbError;
use uuid::Uuid;

/// Validates owner or share credentials
/// Returns `(can_write, path_tip)`. A `None` path tip means unrestricted.
// 404 for invalid credentials to avoid revealing private explorations.
pub(crate) async fn read_access(
    state: &AppState,
    id: Uuid,
    headers: &HeaderMap,
) -> Result<(bool, Option<Uuid>), AppError> {
    let bearer = bearer_token(headers);
    let share = headers
        .get("x-share-token")
        .and_then(|value| value.to_str().ok())
        .filter(|token| !token.is_empty());
    if bearer.is_none() && share.is_none() {
        return Err(AppError::new(
            StatusCode::UNAUTHORIZED,
            "A write or share token is required",
        ));
    }

    // A valid owner token takes precedence over any share-token restrictions
    let can_write = match bearer {
        Some(token) => db::can_write(&state.pool, id, &token_hash(token))
            .await
            .map_err(map_db_error)?,
        None => false,
    };
    let path_tip = if can_write {
        None
    } else if let Some(token) = share {
        match db::share_grant(&state.pool, id, &token_hash(token))
            .await
            .map_err(map_db_error)?
        {
            Some(db::ShareGrant::All) => None,
            Some(db::ShareGrant::Path(node_id)) => Some(node_id),
            None => {
                return Err(AppError::new(
                    StatusCode::NOT_FOUND,
                    "Exploration was not found",
                ));
            }
        }
    } else {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "Exploration was not found",
        ));
    };

    Ok((can_write, path_tip))
}

/// Checks that the requested panel is within the caller's readable scope.
/// Path-scoped shares allow only the shared endpoint and its ancestors,
/// excluding sibling branches and descendants.
pub(crate) async fn authorize_node_read(
    state: &AppState,
    id: Uuid,
    node: Uuid,
    headers: &HeaderMap,
) -> Result<(), AppError> {
    let (_, tip) = read_access(state, id, headers).await?;
    let allowed: bool = if let Some(tip) = tip {
        sqlx::query_scalar(
            "WITH RECURSIVE lineage AS
            (SELECT id,parent_id FROM nodes WHERE id=$1
            AND exploration_id=$2
            UNION ALL SELECT n.id,n.parent_id
            FROM nodes n
            JOIN lineage c
            ON n.id=c.parent_id
            WHERE n.exploration_id=$2)
            SELECT EXISTS(SELECT 1 FROM lineage WHERE id=$3)",
        )
        .bind(tip)
        .bind(id)
        .bind(node)
        .fetch_one(&state.pool)
        .await
        .map_err(DbError::from)
        .map_err(map_db_error)?
    } else {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM nodes WHERE id=$1 AND exploration_id=$2)")
            .bind(node)
            .bind(id)
            .fetch_one(&state.pool)
            .await
            .map_err(DbError::from)
            .map_err(map_db_error)?
    };
    if !allowed {
        return Err(AppError::new(StatusCode::NOT_FOUND, "Panel was not found"));
    }
    Ok(())
}

/// Owner credentials already checked for one chat; a later database write must still recheck them.
pub(crate) struct AuthorizedOwner {
    exploration_id: Uuid,
    token_hash: [u8; 32],
}

impl AuthorizedOwner {
    pub(crate) fn exploration_id(&self) -> Uuid {
        self.exploration_id
    }

    /// Reuses the checked token hash without parsing or hashing the header again.
    pub(crate) fn token_hash(&self) -> &[u8] {
        &self.token_hash
    }
}

/// Requires owner access, consumes write-rate capacity, and refreshes activity.
///
/// Share tokens cannot authorize writes.
pub(crate) async fn authorize_write(
    state: &AppState,
    exploration_id: Uuid,
    headers: &HeaderMap,
) -> Result<AuthorizedOwner, AppError> {
    let token = bearer_token(headers).ok_or_else(|| {
        AppError::new(StatusCode::UNAUTHORIZED, "A bearer write token is required")
    })?;
    let owner_hash = token_hash(token);
    if !db::can_write(&state.pool, exploration_id, &owner_hash)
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
        &format!("write:{exploration_id}"),
        crate::setting("MAX_WRITES_PER_MINUTE", 120),
    )
    .await?;
    let updated = sqlx::query(
        "UPDATE explorations SET last_activity_at=now() WHERE id=$1 AND write_token_hash=$2",
    )
    .bind(exploration_id)
    .bind(&owner_hash[..])
    .execute(&state.pool)
    .await
    .map_err(DbError::from)
    .map_err(map_db_error)?;
    if updated.rows_affected() != 1 {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "Exploration was not found",
        ));
    }
    Ok(AuthorizedOwner {
        exploration_id,
        token_hash: owner_hash,
    })
}

pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|token| !token.is_empty())
}

pub(crate) fn new_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

pub(crate) fn token_hash(token: &str) -> [u8; 32] {
    *blake3::hash(token.as_bytes()).as_bytes()
}
