//! Plain HTTP routes (everything that is not GraphQL) and the full router.

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderValue, Method, StatusCode, header},
    routing::get,
};
use serde_json::{Value, json};
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    trace::TraceLayer,
};

use crate::{
    graphql,
    state::{AppState, DependencyStatus},
    storage,
};

/// Builds the complete application: health probes, GraphQL, CORS and request
/// tracing. Tests call it too, so they exercise the same router as production.
pub fn app(state: AppState) -> Router {
    let schema = graphql::build_schema(state.clone());
    let cors = cors_layer(&state.allowed_origins);
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .merge(graphql::router(schema))
        .merge(storage::router())
        .with_state(state)
        .layer(cors)
        // One span per request; exported to OpenTelemetry when it is enabled.
        .layer(TraceLayer::new_for_http())
}

/// CORS for browsers: only the allowlisted origins (`CORS_ORIGINS`), with
/// credentials so the web app's `lokkstep_session` cookie is sent along.
/// Credentials forbid wildcards, hence the explicit lists. Desktop and mobile
/// apps are not browsers and are not affected by CORS.
fn cors_layer(origins: &[String]) -> CorsLayer {
    let origins: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|origin| HeaderValue::from_str(origin).ok())
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_credentials(true)
        // PUT: direct file uploads to the local storage backend.
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION])
        .max_age(std::time::Duration::from_secs(600))
}

/// Liveness: answers as long as the process is up. Load balancers use it to
/// decide whether to restart the container. Never touches dependencies.
async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "service": "lokkstep-api" }))
}

/// Readiness: 200 only when the instance can serve real requests.
/// Postgres is required; Redis is optional, but once configured it must answer.
async fn ready(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let (database, redis) = tokio::join!(state.check_database(), state.check_redis());
    let redis_usable = !matches!(redis, DependencyStatus::Down(_));
    let is_ready = database == DependencyStatus::Ok && redis_usable;
    let status = if is_ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(json!({ "ready": is_ready, "database": database, "redis": redis })),
    )
}
