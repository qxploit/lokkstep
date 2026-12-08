//! Verification of FusionAuth access tokens (RS256 JWTs).
//!
//! A token is accepted only when all of these hold:
//! - the header says `alg: RS256` and names a `kid` found in FusionAuth's JWKS;
//! - the signature matches that key;
//! - `iss` equals the configured issuer and `aud` contains our client id;
//! - `exp` is in the future and `nbf` (when present) in the past, with
//!   [`CLOCK_LEEWAY_SECONDS`] of tolerance;
//! - `sub` (the FusionAuth user id) is present and not empty.
//!
//! The NestJS gateway checks the same rules; the core checks them again so a
//! request that bypasses the gateway is still refused (defense in depth).

use std::sync::Arc;

use jsonwebtoken::{Algorithm, Validation, decode, decode_header, errors::ErrorKind};
use serde::Deserialize;

use super::jwks::{JwksCache, KeyLookupError};

/// Tolerated clock difference between FusionAuth and this server, in seconds.
pub const CLOCK_LEEWAY_SECONDS: u64 = 5;

/// The claims Lokkstep reads from a FusionAuth access token.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct AccessClaims {
    /// FusionAuth user id; becomes `users.id`.
    pub sub: String,
    /// Expiry, seconds since the Unix epoch.
    pub exp: u64,
    /// The user's email, when FusionAuth includes it (it does by default).
    #[serde(default)]
    pub email: Option<String>,
    /// Application roles of the user in the Lokkstep FusionAuth application
    /// (for example `admin`, `user`). These are platform-wide roles, not
    /// workspace roles.
    #[serde(default)]
    pub roles: Vec<String>,
    /// Full name, present when a JWT populate lambda adds it.
    #[serde(default)]
    pub name: Option<String>,
    /// Username, present when the user has one.
    #[serde(default)]
    pub preferred_username: Option<String>,
}

/// Why a token was refused. The messages are safe to show to callers: they
/// never contain token content.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("The access token has expired. Refresh the session and retry.")]
    Expired,
    /// Any other problem with the token itself. The reason is for logs only.
    #[error("The access token is invalid.")]
    Invalid(&'static str),
    /// FusionAuth's keys could not be loaded: a server problem.
    #[error("Authentication is temporarily unavailable: signing keys cannot be loaded.")]
    KeysUnavailable(String),
}

/// Checks access tokens against FusionAuth's keys and the expected claims.
pub struct TokenVerifier {
    keys: Arc<JwksCache>,
    validation: Validation,
}

impl TokenVerifier {
    /// `issuer` and `audience` are compared as exact strings.
    pub fn new(keys: Arc<JwksCache>, issuer: &str, audience: &str) -> Self {
        // Only RS256: pinning the algorithm blocks `alg: none` and the
        // "HMAC signed with the public key" confusion attack.
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[issuer]);
        validation.set_audience(&[audience]);
        validation.set_required_spec_claims(&["exp", "sub", "iss", "aud"]);
        validation.validate_exp = true;
        validation.validate_nbf = true;
        validation.leeway = CLOCK_LEEWAY_SECONDS;
        Self { keys, validation }
    }

    /// The key cache, exposed for diagnostics and tests.
    pub fn keys(&self) -> &JwksCache {
        &self.keys
    }

    /// Verifies `token` and returns its claims.
    pub async fn verify(&self, token: &str) -> Result<AccessClaims, TokenError> {
        let header = decode_header(token).map_err(|_| TokenError::Invalid("malformed token"))?;
        if header.alg != Algorithm::RS256 {
            return Err(TokenError::Invalid("algorithm is not RS256"));
        }
        let kid = header
            .kid
            .ok_or(TokenError::Invalid("token header has no kid"))?;
        let key = self.keys.key(&kid).await.map_err(|error| match error {
            KeyLookupError::UnknownKey => TokenError::Invalid("unknown signing key"),
            KeyLookupError::Unavailable(reason) => TokenError::KeysUnavailable(reason),
        })?;

        let claims = decode::<AccessClaims>(token, &key, &self.validation)
            .map_err(|error| match error.kind() {
                ErrorKind::ExpiredSignature => TokenError::Expired,
                ErrorKind::ImmatureSignature => TokenError::Invalid("token not valid yet (nbf)"),
                ErrorKind::InvalidIssuer => TokenError::Invalid("wrong issuer"),
                ErrorKind::InvalidAudience => TokenError::Invalid("wrong audience"),
                ErrorKind::InvalidSignature => TokenError::Invalid("bad signature"),
                ErrorKind::MissingRequiredClaim(_) => TokenError::Invalid("missing claim"),
                _ => TokenError::Invalid("token rejected"),
            })?
            .claims;

        if claims.sub.trim().is_empty() {
            return Err(TokenError::Invalid("empty sub"));
        }
        Ok(claims)
    }
}
