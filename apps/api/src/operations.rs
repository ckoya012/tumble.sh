//! Applies shared request limits and browser security headers.
//! Request counters live in PostgreSQL so multiple API processes share the same limits.

use crate::{
    db,
    error::{AppError, map_db_error},
};
use axum::http::{HeaderValue, StatusCode, header as http_header};
use axum::response::Response;
use axum::{extract::Request, middleware::Next};
use sqlx::PgPool;

/// Rejects the request when its shared database-backed rate bucket exceeds the limit.
pub async fn rate(pool: &PgPool, key: &str, limit: i64) -> Result<(), AppError> {
    // The caller chooses the bucket key (for example, a chat or peer address).
    // PostgreSQL increments it atomically, including rejected attempts, in a fixed minute window.
    // Database failures stay errors: we do not silently allow requests when limits cannot be checked.
    if !db::consume_rate(pool, key, limit)
        .await
        .map_err(map_db_error)?
    {
        return Err(AppError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Request limit reached; retry in a minute",
        ));
    }
    Ok(())
}

/// Adds browser safety policies and prevents API responses from being cached.
pub async fn security_headers(request: Request, next: Next) -> Response {
    let api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    // Prevent content-type guessing, referrer leaks and embedding this app in another site's frame.
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    // The app does not need these browser permissions, even when embedded content asks for them.
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    // Words math, highlighted code and Pele diagrams use inline styles. Scripts stay same-origin;
    // 'wasm-unsafe-eval' lets Words/Highlights compile WebAssembly and still blocks JavaScript eval.
    headers.insert("content-security-policy", HeaderValue::from_static("default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"));
    if api {
        // API responses can contain private chats and access tokens. This deliberately overrides
        // a handler's cache setting; static frontend assets keep their own caching behavior.
        headers.insert(
            http_header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        );
    }
    response
}
