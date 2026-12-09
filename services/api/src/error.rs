//! One error type for request handling: [`AppError`].
//!
//! Handlers and resolvers return `Result<T, AppError>`; the conversions below
//! turn it into the right HTTP response or GraphQL error. The rule is the same
//! on both sides: client mistakes (bad input, missing record) are shown as-is,
//! while server-side failures (database, Redis, bugs) are logged in full and
//! answered with a generic message, so internals never leak to callers.

use async_graphql::ErrorExtensions;
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    /// The requested record does not exist (HTTP 404).
    #[error("{0}")]
    NotFound(String),

    /// The request is invalid; the message tells the caller what to fix (HTTP 400).
    #[error("{0}")]
    BadRequest(String),

    /// Input broke a business rule. `code` is a stable, specific code such as
    /// `INVALID_WORKSPACE_NAME` or `LAST_OWNER` that clients can branch on;
    /// `message` explains it in plain words (HTTP 400).
    #[error("{message}")]
    Validation { code: &'static str, message: String },

    /// No valid access token: missing, expired, badly signed, or the server
    /// cannot check tokens at all. The message says which (HTTP 401).
    #[error("{0}")]
    Unauthenticated(String),

    /// The caller is signed in but not allowed to do this (HTTP 403).
    #[error("{0}")]
    Forbidden(String),

    /// The request clashes with the current state: a stale `expectedVersion`
    /// (`VERSION_CONFLICT`), a duplicate (`ALREADY_EXISTS`,
    /// `ASSIGNMENT_EXISTS`...). `code` is specific and stable (HTTP 409).
    #[error("{message}")]
    Conflict { code: &'static str, message: String },

    /// The caller sends too much too fast; retry after the given delay
    /// (HTTP 429, code `RATE_LIMITED`).
    #[error("Too many requests: retry in {retry_after_seconds} s.")]
    RateLimited { retry_after_seconds: u64 },

    /// A dependency the request needs is not configured or not reachable (HTTP 503).
    #[error("{0}")]
    Unavailable(String),

    /// Postgres failed (HTTP 500, details only in logs).
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    /// Redis failed (HTTP 500, details only in logs).
    #[error("redis error: {0}")]
    Redis(#[from] redis::RedisError),

    /// Anything else that should never happen (HTTP 500, details only in logs).
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl AppError {
    /// HTTP status that matches the error.
    pub fn status(&self) -> StatusCode {
        match self {
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::BadRequest(_) | Self::Validation { .. } => StatusCode::BAD_REQUEST,
            Self::Unauthenticated(_) => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::Conflict { .. } => StatusCode::CONFLICT,
            Self::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Database(_) | Self::Redis(_) | Self::Internal(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }

    /// Stable machine-readable code, shared by the HTTP body and the GraphQL
    /// `extensions.code`, so the web app can branch on it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "NOT_FOUND",
            Self::BadRequest(_) => "BAD_REQUEST",
            Self::Validation { code, .. } => code,
            Self::Unauthenticated(_) => "UNAUTHENTICATED",
            Self::Forbidden(_) => "FORBIDDEN",
            Self::Conflict { code, .. } => code,
            Self::RateLimited { .. } => "RATE_LIMITED",
            Self::Unavailable(_) => "UNAVAILABLE",
            Self::Database(_) | Self::Redis(_) | Self::Internal(_) => "INTERNAL",
        }
    }

    /// Message safe to show to the caller. Server-side failures are replaced
    /// by a generic sentence; the real cause is logged by [`Self::log`].
    pub fn public_message(&self) -> String {
        match self {
            Self::NotFound(msg)
            | Self::BadRequest(msg)
            | Self::Validation { message: msg, .. }
            | Self::Unauthenticated(msg)
            | Self::Forbidden(msg)
            | Self::Unavailable(msg)
            | Self::Conflict { message: msg, .. } => msg.clone(),
            Self::RateLimited { .. } => self.to_string(),
            Self::Database(_) | Self::Redis(_) | Self::Internal(_) => {
                "internal server error".to_string()
            }
        }
    }

    /// Logs server-side failures with their full cause. Client errors are not
    /// logged as errors: they are normal traffic.
    fn log(&self) {
        if self.status().is_server_error() && !matches!(self, Self::Unavailable(_)) {
            tracing::error!(error = %self, code = self.code(), "request failed");
        }
    }
}

/// HTTP side: `{"error": {"code": "...", "message": "..."}}` with the status.
impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        self.log();
        let body = json!({ "error": { "code": self.code(), "message": self.public_message() } });
        (self.status(), Json(body)).into_response()
    }
}

/// GraphQL side. async-graphql already converts any `Display` type into an
/// error, which would expose internal messages, so resolvers convert with
/// `.map_err(|err| err.extend())` (or `ResultExt::extend`) to go through this.
impl ErrorExtensions for AppError {
    fn extend(&self) -> async_graphql::Error {
        self.log();
        async_graphql::Error::new(self.public_message())
            .extend_with(|_, ext| ext.set("code", self.code()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    async fn body_json(response: Response) -> serde_json::Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn not_found_maps_to_404_with_message() {
        let response = AppError::NotFound("project 42 not found".into()).into_response();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body = body_json(response).await;
        assert_eq!(body["error"]["code"], "NOT_FOUND");
        assert_eq!(body["error"]["message"], "project 42 not found");
    }

    #[tokio::test]
    async fn internal_errors_hide_their_cause() {
        let response = AppError::Internal(anyhow::anyhow!("secret stack detail")).into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = body_json(response).await;
        assert_eq!(body["error"]["code"], "INTERNAL");
        assert_eq!(body["error"]["message"], "internal server error");
    }

    #[tokio::test]
    async fn auth_errors_map_to_401_and_403() {
        let response = AppError::Unauthenticated("sign in".into()).into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            body_json(response).await["error"]["code"],
            "UNAUTHENTICATED"
        );
        let response = AppError::Forbidden("no".into()).into_response();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_json(response).await["error"]["code"], "FORBIDDEN");
    }

    #[test]
    fn validation_errors_keep_their_specific_code() {
        let error = AppError::Validation {
            code: "LAST_OWNER",
            message: "a workspace needs an owner".into(),
        };
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        let extended = error.extend();
        assert_eq!(extended.message, "a workspace needs an owner");
        assert_eq!(
            extended.extensions.expect("extensions are set").get("code"),
            Some(&async_graphql::Value::from("LAST_OWNER"))
        );
    }

    #[test]
    fn conflicts_and_rate_limits_have_their_own_status() {
        let conflict = AppError::Conflict {
            code: "VERSION_CONFLICT",
            message: "someone else changed it".into(),
        };
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        assert_eq!(conflict.code(), "VERSION_CONFLICT");
        assert_eq!(conflict.public_message(), "someone else changed it");
        let limited = AppError::RateLimited {
            retry_after_seconds: 3,
        };
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(limited.code(), "RATE_LIMITED");
        assert!(limited.public_message().contains('3'));
    }

    #[test]
    fn graphql_error_carries_code_extension() {
        let error = AppError::BadRequest("name is required".into()).extend();
        assert_eq!(error.message, "name is required");
        let extensions = error.extensions.expect("extensions are set");
        assert_eq!(
            extensions.get("code"),
            Some(&async_graphql::Value::from("BAD_REQUEST"))
        );
    }
}
