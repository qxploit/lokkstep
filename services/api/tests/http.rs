//! HTTP-level tests of the router, run in memory with tower's `oneshot`:
//! no socket, no database, no Redis needed.

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use lokkstep_api::{AppState, routes};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Router with no database and no Redis configured.
fn app_without_dependencies() -> Router {
    routes::app(AppState::default())
}

/// Sends one request and returns the status plus the parsed JSON body.
async fn send(request: Request<Body>) -> (StatusCode, Value) {
    let response = app_without_dependencies().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn health_is_ok_without_any_dependency() {
    let (status, body) = send(Request::get("/health").body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "status": "ok", "service": "lokkstep-api" }));
}

#[tokio::test]
async fn ready_fails_when_database_is_not_configured() {
    let (status, body) = send(Request::get("/ready").body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["ready"], false);
    assert_eq!(body["database"]["status"], "not_configured");
    assert_eq!(body["redis"]["status"], "not_configured");
}

#[tokio::test]
async fn graphql_health_query_answers() {
    let request = Request::post("/graphql")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "query": "{ health { status database redis } }" }).to_string(),
        ))
        .unwrap();
    let (status, body) = send(request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "data": { "health": { "status": "ok", "database": "not configured", "redis": "not configured" } } })
    );
}

#[test]
fn committed_schema_file_matches_the_code() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema.graphql");
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        committed == lokkstep_api::graphql::schema_sdl(),
        "{} is outdated: run `cargo run -p lokkstep-api --bin export-schema`",
        path.display()
    );
}
