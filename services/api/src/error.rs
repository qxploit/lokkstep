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
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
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
            Self::Unavailable(_) => "UNAVAILABLE",
            Self::Database(_) | Self::Redis(_) | Self::Internal(_) => "INTERNAL",
        }
    }

    /// Message safe to show to the caller. Server-side failures are replaced
    /// by a generic sentence; the real cause is logged by [`Self::log`].
    pub fn public_message(&self) -> String {
        match self {
            Self::NotFound(msg) | Self::BadRequest(msg) | Self::Unavailable(msg) => msg.clone(),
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
