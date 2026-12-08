//! Plain HTTP routes (everything that is not GraphQL) and the full router.

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde_json::{Value, json};
use tower_http::{cors::CorsLayer, trace::TraceLayer};

use crate::{
    graphql,
    state::{AppState, DependencyStatus},
};

/// Builds the complete application: health probes, GraphQL, CORS and request
/// tracing. Tests call it too, so they exercise the same router as production.
pub fn app(state: AppState) -> Router {
    let schema = graphql::build_schema(state.clone());
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .merge(graphql::router(schema))
        .with_state(state)
        // CORS is wide open for local development; it gets restricted to the
        // real web/desktop origins before anything is deployed.
        .layer(CorsLayer::permissive())
        // One span per request; exported to OpenTelemetry when it is enabled.
        .layer(TraceLayer::new_for_http())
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
