//! Access token verification and the authentication plumbing of the router,
//! using a locally generated RSA key and an in-memory (or local HTTP) JWKS.
//! No FusionAuth, database or Redis needed.

mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode, header},
    routing::get,
};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use lokkstep_api::{
    AppState,
    auth::{
        TokenError, TokenVerifier, Viewer,
        jwks::{JwksCache, JwksSettings},
    },
    routes,
};
use serde_json::json;
use support::*;
use tower::ServiceExt;

// ------------------------------------------------------- token verification

#[tokio::test]
async fn accepts_a_valid_token() {
    let claims = verifier()
        .verify(&token_for("user-1", "ada@test.local"))
        .await
        .unwrap();
    assert_eq!(claims.sub, "user-1");
    assert_eq!(claims.email.as_deref(), Some("ada@test.local"));
    assert_eq!(claims.roles, vec!["user"]);
}

#[tokio::test]
async fn rejects_expired_tokens() {
    let mut c = claims("user-1", "a@test.local");
    c["exp"] = json!(now() - 60);
    let error = verifier()
        .verify(&primary_key().sign(&c))
        .await
        .unwrap_err();
    assert_eq!(error, TokenError::Expired);
}

#[tokio::test]
async fn rejects_tokens_not_valid_yet() {
    let mut c = claims("user-1", "a@test.local");
    c["nbf"] = json!(now() + 300);
    let error = verifier()
        .verify(&primary_key().sign(&c))
        .await
        .unwrap_err();
    assert!(matches!(error, TokenError::Invalid(_)), "{error:?}");
}

#[tokio::test]
async fn rejects_wrong_issuer_audience_or_missing_claims() {
    for (field, value) in [
        ("iss", json!("http://evil.example")),
        ("aud", json!("another-application")),
        ("sub", json!("")),
    ] {
        let mut c = claims("user-1", "a@test.local");
        c[field] = value;
        let error = verifier()
            .verify(&primary_key().sign(&c))
            .await
            .unwrap_err();
        assert!(
            matches!(error, TokenError::Invalid(_)),
            "{field}: {error:?}"
        );
    }
    let mut c = claims("user-1", "a@test.local");
    c.as_object_mut().unwrap().remove("exp");
    let error = verifier()
        .verify(&primary_key().sign(&c))
        .await
        .unwrap_err();
    assert!(matches!(error, TokenError::Invalid(_)), "no exp: {error:?}");
}

#[tokio::test]
async fn rejects_tokens_signed_by_an_unknown_key() {
    let token = other_key().sign(&claims("user-1", "a@test.local"));
    let error = verifier().verify(&token).await.unwrap_err();
    assert_eq!(error, TokenError::Invalid("unknown signing key"));
}

#[tokio::test]
async fn rejects_hmac_and_garbage_tokens() {
    // Algorithm confusion: HS256 "signed" with the public modulus as secret.
    let mut header = Header::new(Algorithm::HS256);
    header.kid = Some(primary_key().kid.clone());
    let secret = primary_key().jwk["n"].as_str().unwrap().as_bytes();
    let forged = encode(
        &header,
        &claims("user-1", "a@test.local"),
        &EncodingKey::from_secret(secret).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        verifier().verify(&forged).await,
        Err(TokenError::Invalid(_))
    ));

    for garbage in ["", "abc", "a.b.c", "eyJhbGciOiJub25lIn0.e30."] {
        assert!(
            matches!(
                verifier().verify(garbage).await,
                Err(TokenError::Invalid(_))
            ),
            "{garbage}"
        );
    }
}

#[tokio::test]
async fn unknown_kids_reload_the_key_set_at_most_once_per_interval() {
    let verifier = verifier(); // default: 30 s between unknown-kid reloads
    verifier
        .verify(&token_for("u", "u@test.local"))
        .await
        .unwrap();
    assert_eq!(verifier.keys().reload_count(), 1);

    let foreign = other_key().sign(&claims("u", "u@test.local"));
    for _ in 0..20 {
        assert!(verifier.verify(&foreign).await.is_err());
    }
    // An attacker spraying random kids does not hammer FusionAuth.
    assert_eq!(verifier.keys().reload_count(), 1);
}

#[tokio::test]
async fn picks_up_a_rotated_key_on_unknown_kid() {
    let document = Arc::new(std::sync::Mutex::new(jwks(&[primary_key()])));
    let settings = JwksSettings {
        min_refresh_interval: Duration::ZERO,
        ..JwksSettings::default()
    };
    let cache = JwksCache::new(
        lokkstep_api::auth::jwks::KeySource::InMemory(document.clone()),
        settings,
    );
    let verifier = TokenVerifier::new(Arc::new(cache), ISSUER, AUDIENCE);
    verifier
        .verify(&token_for("u", "u@test.local"))
        .await
        .unwrap();

    // FusionAuth publishes a new key: tokens signed with it start working.
    *document.lock().unwrap() = jwks(&[primary_key(), other_key()]);
    let rotated = other_key().sign(&claims("u", "u@test.local"));
    verifier.verify(&rotated).await.unwrap();
    assert_eq!(verifier.keys().reload_count(), 2);
}

/// Serves a JWKS document on a random local port and counts requests.
async fn serve_jwks(document: serde_json::Value) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let app = Router::new().route(
        "/.well-known/jwks.json",
        get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            let document = document.clone();
            async move { Json(document) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{address}/.well-known/jwks.json"), hits)
}

#[tokio::test]
async fn fetches_and_caches_the_key_set_over_http() {
    let (url, hits) = serve_jwks(jwks(&[primary_key()])).await;
    let verifier = TokenVerifier::new(
        Arc::new(JwksCache::from_url(url).unwrap()),
        ISSUER,
        AUDIENCE,
    );
    for _ in 0..5 {
        verifier
            .verify(&token_for("u", "u@test.local"))
            .await
            .unwrap();
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1, "keys are cached");
}

#[tokio::test]
async fn unreachable_key_set_is_a_server_error_not_a_bad_token() {
    // Port 9 (discard) on localhost: nothing listens there.
    let verifier = TokenVerifier::new(
        Arc::new(JwksCache::from_url("http://127.0.0.1:9/.well-known/jwks.json").unwrap()),
        ISSUER,
        AUDIENCE,
    );
    let error = verifier
        .verify(&token_for("u", "u@test.local"))
        .await
        .unwrap_err();
    assert!(matches!(error, TokenError::KeysUnavailable(_)), "{error:?}");
}

// ------------------------------------------------------------ router level

#[tokio::test]
async fn viewer_is_unauthenticated_when_auth_is_not_configured() {
    let app = routes::app(AppState::default());
    let body = graphql(
        &app,
        Some(&token_for("u", "u@test.local")),
        "{ viewer { id } }",
        json!({}),
    )
    .await;
    assert_eq!(error_code(&body), Some("UNAUTHENTICATED"));
    assert!(
        body["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("FUSIONAUTH_CLIENT_ID")
    );
    // Public queries still work.
    let body = graphql(&app, None, "{ health { status } }", json!({})).await;
    assert_eq!(body["data"]["health"]["status"], "ok");
}

#[tokio::test]
async fn viewer_requires_a_token() {
    let app = routes::app(state_with_auth(None));
    let body = graphql(&app, None, "{ viewer { id } }", json!({})).await;
    assert_eq!(error_code(&body), Some("UNAUTHENTICATED"));
    let body = graphql(&app, Some("not-a-token"), "{ viewer { id } }", json!({})).await;
    assert_eq!(error_code(&body), Some("UNAUTHENTICATED"));
}

#[tokio::test]
async fn viewer_reads_the_bearer_token() {
    let app = routes::app(state_with_auth(None));
    let token = token_for("user-42", "grace@test.local");
    let body = graphql(
        &app,
        Some(&token),
        "{ viewer { id email displayName roles } }",
        json!({}),
    )
    .await;
    assert_eq!(
        body["data"]["viewer"],
        json!({ "id": "user-42", "email": "grace@test.local", "displayName": "grace", "roles": ["user"] })
    );
}

/// POSTs `{ viewer { id } }` with the session cookie and the given content type.
async fn viewer_with_cookie(content_type: &str) -> serde_json::Value {
    let app = routes::app(state_with_auth(None));
    let request = Request::post("/graphql")
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::COOKIE,
            format!("lokkstep_session={}", token_for("user-7", "c@test.local")),
        )
        .body(Body::from(
            json!({ "query": "{ viewer { id } }" }).to_string(),
        ))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(json!(null))
}

#[tokio::test]
async fn session_cookie_works_for_json_requests_only() {
    assert_eq!(
        viewer_with_cookie("application/json").await["data"]["viewer"]["id"],
        "user-7"
    );
    // A cross-site form can send text/plain: the cookie must not count.
    let body = viewer_with_cookie("text/plain").await;
    assert_ne!(body["data"]["viewer"]["id"], "user-7");
}

#[tokio::test]
async fn axum_extractor_requires_a_viewer() {
    async fn whoami(viewer: Viewer) -> String {
        viewer.user_id
    }
    let app = Router::new()
        .route("/whoami", get(whoami))
        .with_state(state_with_auth(None));

    let response = app
        .clone()
        .oneshot(Request::get("/whoami").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let request = Request::get("/whoami")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", token_for("user-9", "d@test.local")),
        )
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(&bytes[..], b"user-9");
}

#[tokio::test]
async fn cors_allows_only_listed_origins_with_credentials() {
    let app = routes::app(state_with_auth(None));
    let preflight = |origin: &str| {
        Request::options("/graphql")
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type")
            .body(Body::empty())
            .unwrap()
    };
    let response = app
        .clone()
        .oneshot(preflight("http://localhost:5173"))
        .await
        .unwrap();
    let headers = response.headers();
    assert_eq!(
        headers[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "http://localhost:5173"
    );
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_CREDENTIALS], "true");

    let response = app
        .oneshot(preflight("https://evil.example"))
        .await
        .unwrap();
    assert!(
        response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );
}

#[tokio::test]
async fn websocket_upgrades_from_foreign_origins_are_refused() {
    let app = routes::app(state_with_auth(None));
    let request = Request::get("/graphql/ws")
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        // The sample handshake key from RFC 6455 ("the sample nonce" in base64),
        // not a secret.
        .header(header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==") // gitleaks:allow
        .header(header::SEC_WEBSOCKET_PROTOCOL, "graphql-transport-ws")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}
