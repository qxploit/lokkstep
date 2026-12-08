//! Shared helpers for integration tests: a locally generated RSA signing
//! key, an in-memory JWKS, token signing, and request helpers.
//!
//! Each test binary compiles this module separately and uses a subset of it.
#![allow(dead_code)]

use std::sync::{Arc, OnceLock};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use lokkstep_api::{
    AppState,
    auth::{
        TokenVerifier,
        jwks::{JwksCache, JwksSettings},
    },
};
use rsa::{
    RsaPrivateKey,
    pkcs1::{EncodeRsaPrivateKey, LineEnding},
    traits::PublicKeyParts,
};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Issuer and audience the test verifier expects.
pub const ISSUER: &str = "http://auth.test.local";
pub const AUDIENCE: &str = "test-client-id";

/// An RSA key pair: the private half signs tokens, the public half is
/// published as a JWK.
pub struct SigningKey {
    pub kid: String,
    encoding: EncodingKey,
    pub jwk: Value,
}

impl SigningKey {
    /// Generates a fresh 2048-bit key (never stored anywhere).
    pub fn generate(kid: &str) -> Self {
        let private =
            RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).expect("RSA key generation");
        let pem = private.to_pkcs1_pem(LineEnding::LF).expect("PEM encoding");
        let jwk = json!({
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": kid,
            "n": URL_SAFE_NO_PAD.encode(private.n().to_bytes_be()),
            "e": URL_SAFE_NO_PAD.encode(private.e().to_bytes_be()),
        });
        Self {
            kid: kid.to_string(),
            encoding: EncodingKey::from_rsa_pem(pem.as_bytes()).expect("encoding key"),
            jwk,
        }
    }

    /// Signs `claims` as an RS256 JWT naming this key in `kid`.
    pub fn sign(&self, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(self.kid.clone());
        encode(&header, claims, &self.encoding).expect("signing")
    }
}

/// The main test key, generated once per test binary.
pub fn primary_key() -> &'static SigningKey {
    static KEY: OnceLock<SigningKey> = OnceLock::new();
    KEY.get_or_init(|| SigningKey::generate("test-key-1"))
}

/// A second key that is NOT in the default JWKS (an attacker's key, or a
/// rotated key not yet published).
pub fn other_key() -> &'static SigningKey {
    static KEY: OnceLock<SigningKey> = OnceLock::new();
    KEY.get_or_init(|| SigningKey::generate("test-key-2"))
}

/// JWKS document containing the given keys.
pub fn jwks(keys: &[&SigningKey]) -> Value {
    json!({ "keys": keys.iter().map(|k| k.jwk.clone()).collect::<Vec<_>>() })
}

/// Seconds since the Unix epoch.
pub fn now() -> u64 {
    lokkstep_api::auth::unix_now()
}

/// Valid claims for `sub`, expiring in 10 minutes.
pub fn claims(sub: &str, email: &str) -> Value {
    json!({
        "sub": sub,
        "email": email,
        "roles": ["user"],
        "iss": ISSUER,
        "aud": AUDIENCE,
        "iat": now(),
        "exp": now() + 600,
    })
}

/// Valid token for `sub` signed with the primary key.
pub fn token_for(sub: &str, email: &str) -> String {
    primary_key().sign(&claims(sub, email))
}

/// Verifier over an in-memory JWKS holding the primary key.
pub fn verifier() -> Arc<TokenVerifier> {
    verifier_with(jwks(&[primary_key()]), JwksSettings::default())
}

pub fn verifier_with(document: Value, settings: JwksSettings) -> Arc<TokenVerifier> {
    Arc::new(TokenVerifier::new(
        Arc::new(JwksCache::in_memory(document, settings)),
        ISSUER,
        AUDIENCE,
    ))
}

/// App state with the test verifier, the given database, and the web app
/// origin allowed.
pub fn state_with_auth(db: Option<sqlx::PgPool>) -> AppState {
    let mut state = AppState::with_database(db);
    state.auth = Some(verifier());
    state.allowed_origins = Arc::new(vec!["http://localhost:5173".to_string()]);
    state
}

/// Sends a GraphQL request through the router with a Bearer token (if any)
/// and returns the JSON body.
pub async fn graphql(app: &Router, token: Option<&str>, query: &str, variables: Value) -> Value {
    let mut request = Request::post("/graphql").header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = request
        .body(Body::from(
            json!({ "query": query, "variables": variables }).to_string(),
        ))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

/// `extensions.code` of the first GraphQL error, if any.
pub fn error_code(body: &Value) -> Option<&str> {
    body["errors"][0]["extensions"]["code"].as_str()
}
