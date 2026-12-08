//! Turns request problems and database failures into consistent JSON errors.
//! Messages sent to the browser are kept separate from internal database error details.

use crate::db::DbError;
use axum::{
    Json,
    extract::rejection::JsonRejection,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use uuid::Uuid;

#[derive(Serialize)]
struct ApiError {
    error: String,
}

/// An HTTP status and safe message that handlers can return as a JSON error.
pub(crate) struct AppError {
    status: StatusCode,
    message: String,
}

impl AppError {
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    /// Uses HTTP 422 for request values the API cannot accept.
    pub(crate) fn validation(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, message)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiError {
                error: self.message,
            }),
        )
            .into_response()
    }
}

/// Trims a required input and checks its character limit without copying it.
pub(crate) fn validated<'a>(
    value: &'a str,
    name: &str,
    max_chars: usize,
) -> Result<&'a str, AppError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(AppError::validation(format!("{name} cannot be empty")));
    }
    if value.chars().nth(max_chars).is_some() {
        return Err(AppError::validation(format!(
            "{name} must be at most {max_chars} characters"
        )));
    }
    Ok(value)
}

/// Replaces detailed JSON parsing failures with the shared public error format.
pub(crate) fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, AppError> {
    body.map(|Json(value)| value)
        .map_err(|_| AppError::validation("Invalid JSON request body"))
}

pub(crate) fn parse_id(value: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(value).map_err(|_| AppError::validation("Invalid identifier"))
}

/// Maps database outcomes to public HTTP errors and keeps internal SQL details in server logs.
pub(crate) fn map_db_error(error: DbError) -> AppError {
    match error {
        DbError::NotFound => AppError::new(StatusCode::NOT_FOUND, "Resource was not found"),
        DbError::Limit(message) => AppError::validation(message),
        DbError::ActiveGeneration => AppError::new(
            StatusCode::CONFLICT,
            "Stop or wait for generation to finish before deleting this chat",
        ),
        DbError::Storage => AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Storage capacity reached; contact the operator or delete an old exploration",
        ),
        DbError::Capacity => AppError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Generation capacity is full; retry shortly",
        ),
        DbError::LostLease => AppError::new(
            StatusCode::CONFLICT,
            "Generation ownership expired; reload the saved answer",
        ),
        DbError::ContextChanged => AppError::new(
            StatusCode::CONFLICT,
            "Conversation context or knowledge base changed while preparing this answer; retry with the latest context",
        ),
        DbError::IdempotencyConflict => AppError::new(
            StatusCode::CONFLICT,
            "This request key was already used for another action",
        ),
        DbError::RunningTurn => AppError::new(
            StatusCode::CONFLICT,
            "This panel already has a running generation",
        ),
        DbError::Sqlx(error) => {
            tracing::error!(?error, "database operation failed");
            AppError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database operation failed",
            )
        }
    }
}
