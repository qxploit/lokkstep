//! Lokkstep API entry point.
//!
//! Starts one HTTP server that exposes:
//! - `GET  /health`  liveness probe, always 200 while the process runs;
//! - `GET  /ready`   readiness probe, 200 only when Postgres answers;
//! - `POST /graphql` the GraphQL API (and `GET /graphql` serves the GraphiQL UI).
//!
//! Configuration comes from environment variables so the same binary runs
//! locally, in CI and on AWS:
//! - `PORT`          port to listen on (default 8080);
//! - `DATABASE_URL`  Postgres connection string (optional for now: without it
//!                   the service still starts and `/ready` reports "no database").

mod graphql;

use std::{net::SocketAddr, time::Duration};

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde_json::{Value, json};
use sqlx::postgres::{PgPool, PgPoolOptions};
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing_subscriber::EnvFilter;

/// Shared state handed to every request handler.
#[derive(Clone)]
pub struct AppState {
    /// Postgres pool, `None` when `DATABASE_URL` is not set.
    pub db: Option<PgPool>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Logs: level comes from RUST_LOG (e.g. `RUST_LOG=debug`), default "info".
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    // Connect lazily: the pool opens connections on first use, so the API can
    // boot even if Postgres is still starting (common with docker compose).
    let db = match std::env::var("DATABASE_URL") {
        Ok(url) => Some(
            PgPoolOptions::new()
                .max_connections(10)
                .acquire_timeout(Duration::from_secs(3))
                .connect_lazy(&url)?,
        ),
        Err(_) => {
            tracing::warn!("DATABASE_URL not set: starting without a database");
            None
        }
    };

    let state = AppState { db };
    let schema = graphql::build_schema(state.clone());

    let app = Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .merge(graphql::router(schema))
        .with_state(state)
        // CORS is wide open for local development; it gets restricted to the
        // real web/desktop origins before anything is deployed.
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http());

    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("lokkstep-api listening on http://localhost:{port}");

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

/// Liveness: answers as long as the process is up. Load balancers use it to
/// decide whether to restart the container.
async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "service": "lokkstep-api" }))
}

/// Readiness: answers 200 only when the database is reachable, so traffic is
/// not routed to an instance that cannot serve real requests yet.
async fn ready(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    match &state.db {
        None => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "ready": false, "database": "not configured" }))),
        Some(pool) => match sqlx::query("SELECT 1").execute(pool).await {
            Ok(_) => (StatusCode::OK, Json(json!({ "ready": true, "database": "ok" }))),
            Err(err) => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "ready": false, "database": err.to_string() })),
            ),
        },
    }
}
