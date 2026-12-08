//! Manages read-only share links and replacement owner tokens.
//! Owner authorization is required; plaintext tokens are hashed before database writes.

use crate::access::{authorize_write, new_token, token_hash};
use crate::error::{AppError, json_body, map_db_error, parse_id};
use crate::{AppState, db};
use axum::{
    Json,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};

const OWNER_TOKEN_HEX_CHARS: usize = 64;
const SHARE_IDENTIFIER_BYTES: usize = 32;
const SHARE_IDENTIFIER_HEX_CHARS: usize = SHARE_IDENTIFIER_BYTES * 2;

/// Chooses all saved paths or the root-to-selected-panel path for a share.
#[derive(Deserialize)]
#[serde(tag = "scope", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum CreateShareRequest {
    All {},
    Path { node_id: String },
}

/// The plaintext read-only token returned when its grant is created.
#[derive(Serialize)]
pub(crate) struct ShareResponse {
    share_token: String,
}

/// A replacement token supplied by the currently authorized owner.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RotateToken {
    new_token: String,
}

/// Lets the current owner replace the private write token without storing plaintext tokens.
pub(crate) async fn rotate_owner_token(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    request: Result<Json<RotateToken>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let id = parse_id(&id)?;
    let body = json_body(request)?;
    // Reject malformed token text before database authorization work.
    if body.new_token.len() != OWNER_TOKEN_HEX_CHARS
        || !body.new_token.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(AppError::validation(
            "Owner token must contain 64 hexadecimal characters",
        ));
    }
    let owner = authorize_write(&state, id, &headers).await?;
    let replacement_hash = token_hash(&body.new_token);
    if owner.token_hash() == replacement_hash.as_slice() {
        return Err(AppError::validation(
            "Replacement owner token must differ from the current token",
        ));
    }
    db::rotate_token(
        &state.pool,
        owner.exploration_id(),
        owner.token_hash(),
        &replacement_hash,
    )
    .await
    .map_err(map_db_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Creates a read-only grant for the whole chat or a selected path.
pub(crate) async fn create_share(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    request: Result<Json<CreateShareRequest>, JsonRejection>,
) -> Result<Json<ShareResponse>, AppError> {
    let request = json_body(request)?;
    let id = parse_id(&id)?;
    // A path UUID can be checked locally; database membership still requires authorization.
    let node_id = match request {
        CreateShareRequest::All {} => None,
        CreateShareRequest::Path { node_id } => Some(parse_id(&node_id)?),
    };
    let owner = authorize_write(&state, id, &headers).await?;
    let share_token = new_token();
    db::create_share(
        &state.pool,
        owner.exploration_id(),
        owner.token_hash(),
        node_id,
        &token_hash(&share_token),
    )
    .await
    .map_err(map_db_error)?;
    Ok(Json(ShareResponse { share_token }))
}

/// Lets only the owner see identifiers for active share grants.
pub(crate) async fn list_shares(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<db::ShareListing>>, AppError> {
    let id = parse_id(&id)?;
    authorize_write(&state, id, &headers).await?;
    db::list_shares(&state.pool, id)
        .await
        .map(Json)
        .map_err(map_db_error)
}

/// Validates the hashed link identifier before removing its grant.
pub(crate) async fn revoke_share(
    State(state): State<AppState>,
    Path((id, share_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<StatusCode, AppError> {
    let id = parse_id(&id)?;
    // Length and ASCII checks make decoding safe without consulting private chat data.
    if share_id.len() != SHARE_IDENTIFIER_HEX_CHARS
        || !share_id.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(AppError::validation("Invalid share identifier"));
    }
    let mut hash = [0_u8; SHARE_IDENTIFIER_BYTES];
    for (index, byte) in hash.iter_mut().enumerate() {
        let start = index * 2;
        *byte = u8::from_str_radix(&share_id[start..start + 2], 16).expect("validated hex");
    }
    let owner = authorize_write(&state, id, &headers).await?;
    db::revoke_share(
        &state.pool,
        owner.exploration_id(),
        owner.token_hash(),
        &hash,
    )
    .await
    .map_err(map_db_error)?;
    Ok(StatusCode::NO_CONTENT)
}
