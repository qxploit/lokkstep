//! Authentication: who is calling?
//!
//! FusionAuth signs in users and issues RS256 access tokens; this module
//! verifies them ([`verifier`]), with FusionAuth's public keys cached by
//! [`jwks`], and turns a valid token into a [`Viewer`]. On every
//! authenticated request the user row is upserted and, on their very first
//! sign-in, a personal workspace is created (see [`crate::accounts`]).
//!
//! Entry points:
//! - plain HTTP handlers take a [`Viewer`] argument (axum extractor);
//! - GraphQL resolvers call [`AuthSession::viewer`], the session being
//!   attached to each request (or WebSocket connection) by the router.
//!
//! Authorization (what the viewer may do) lives in [`crate::permissions`].

pub mod credentials;
pub mod jwks;
pub mod verifier;

use axum::{extract::FromRequestParts, http::request::Parts};
use tokio::sync::OnceCell;

use crate::{AppError, AppState, accounts};
pub use verifier::{AccessClaims, TokenError, TokenVerifier};

/// The signed-in user making the current request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewer {
    /// FusionAuth user id (token `sub`), also the primary key of `users`.
    pub user_id: String,
    pub email: Option<String>,
    /// Name to show: token name, else username, else email local part.
    pub display_name: String,
    /// Platform-wide FusionAuth application roles (`admin`, `user`...).
    pub roles: Vec<String>,
    /// When the access token expires (seconds since the Unix epoch). Long
    /// lived WebSocket subscriptions stop at this moment.
    pub token_expires_at: u64,
}

impl Viewer {
    pub fn from_claims(claims: AccessClaims) -> Self {
        let display_name = display_name_for(
            claims
                .name
                .as_deref()
                .or(claims.preferred_username.as_deref()),
            claims.email.as_deref(),
            &claims.sub,
        );
        Self {
            user_id: claims.sub,
            email: claims.email,
            display_name,
            roles: claims.roles,
            token_expires_at: claims.exp,
        }
    }

    /// True once the access token is past its expiry.
    pub fn token_has_expired(&self) -> bool {
        unix_now() >= self.token_expires_at + verifier::CLOCK_LEEWAY_SECONDS
    }
}

/// Picks a human name: the explicit one, else the email's local part, else the id.
pub fn display_name_for(name: Option<&str>, email: Option<&str>, user_id: &str) -> String {
    name.map(str::trim)
        .filter(|n| !n.is_empty())
        .or_else(|| {
            email
                .and_then(|e| e.split('@').next())
                .filter(|l| !l.is_empty())
        })
        .unwrap_or(user_id)
        .to_string()
}

/// Seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// Verifies `token` and records the user. The single place that decides
/// whether a request is authenticated, shared by HTTP and GraphQL.
pub async fn authenticate(state: &AppState, token: Option<&str>) -> Result<Viewer, AppError> {
    // Bot and AI agent tokens (`Authorization: Bot lkb_...`) are checked
    // against the database, not FusionAuth.
    if let Some(token) = token.filter(|token| crate::chat::bots::is_bot_token(token)) {
        return crate::chat::bots::authenticate_bot_token(state, token).await;
    }
    let Some(verifier) = state.auth.as_deref() else {
        return Err(AppError::Unauthenticated(
            "Authentication is not configured on this server (FUSIONAUTH_CLIENT_ID is not set)."
                .into(),
        ));
    };
    let Some(token) = token else {
        return Err(AppError::Unauthenticated(
            "Sign in required: send the access token in the lokkstep_session cookie or an Authorization: Bearer header."
                .into(),
        ));
    };
    let claims = verifier.verify(token).await.map_err(|error| match error {
        TokenError::KeysUnavailable(ref reason) => {
            tracing::error!(%reason, "cannot load FusionAuth signing keys");
            AppError::Unavailable(error.to_string())
        }
        TokenError::Invalid(reason) => {
            tracing::debug!(reason, "access token refused");
            AppError::Unauthenticated(error.to_string())
        }
        TokenError::Expired => AppError::Unauthenticated(error.to_string()),
    })?;
    let viewer = Viewer::from_claims(claims);
    if let Some(pool) = &state.db {
        accounts::record_sign_in(pool, &state.events, &viewer).await?;
    }
    Ok(viewer)
}

/// Authentication state of one GraphQL request or WebSocket connection.
///
/// Holds the raw credential and verifies it lazily, at most once: queries
/// that do not need a user (like `health`) never pay for verification, and a
/// request touching many protected fields upserts the user only once.
pub struct AuthSession {
    token: Option<String>,
    /// Outcome of the first verification. Errors are stored as their public
    /// code + message (AppError is not Clone; internal causes were logged).
    outcome: OnceCell<Result<Viewer, (&'static str, String)>>,
}

impl AuthSession {
    pub fn new(token: Option<String>) -> Self {
        Self {
            token,
            outcome: OnceCell::new(),
        }
    }

    /// The signed-in viewer, or why there is none.
    pub async fn viewer(&self, state: &AppState) -> Result<Viewer, AppError> {
        let outcome = self
            .outcome
            .get_or_init(|| async {
                authenticate(state, self.token.as_deref())
                    .await
                    .map_err(|error| (error.code(), error.public_message()))
            })
            .await;
        match outcome {
            // A WebSocket connection can outlive its token: re-check expiry
            // on every use of the cached viewer.
            Ok(viewer) if viewer.token_has_expired() => {
                Err(AppError::Unauthenticated(TokenError::Expired.to_string()))
            }
            Ok(viewer) => Ok(viewer.clone()),
            Err((code, message)) => Err(match *code {
                "UNAVAILABLE" => AppError::Unavailable(message.clone()),
                "UNAUTHENTICATED" => AppError::Unauthenticated(message.clone()),
                _ => AppError::Internal(anyhow::anyhow!("authentication failed: {message}")),
            }),
        }
    }
}

/// axum extractor: add `viewer: Viewer` to a handler's arguments to require a
/// signed-in user. Rejections are JSON errors (401/503) built by [`AppError`].
impl FromRequestParts<AppState> for Viewer {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = credentials::from_http_request(&parts.method, &parts.headers);
        authenticate(state, token.as_deref()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_falls_back_to_email_then_id() {
        assert_eq!(display_name_for(Some("Ada"), Some("a@x.io"), "u1"), "Ada");
        assert_eq!(display_name_for(Some("  "), Some("ada@x.io"), "u1"), "ada");
        assert_eq!(display_name_for(None, None, "u1"), "u1");
    }

    #[tokio::test]
    async fn without_auth_config_every_viewer_is_refused_with_a_clear_message() {
        let session = AuthSession::new(Some("anything".into()));
        let error = session.viewer(&AppState::default()).await.unwrap_err();
        assert_eq!(error.code(), "UNAUTHENTICATED");
        assert!(error.public_message().contains("FUSIONAUTH_CLIENT_ID"));
    }
}
