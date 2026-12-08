//! Lokkstep API entry point.
//!
//! Starts one HTTP server that exposes:
//! - `GET  /health`  liveness probe, always 200 while the process runs;
//! - `GET  /ready`   readiness probe, 200 only when Postgres (and Redis, if
//!   configured) answer;
//! - `POST /graphql` the GraphQL API (and `GET /graphql` serves the GraphiQL UI).
//!
//! Settings come from environment variables, see [`lokkstep_api::config`].
//! Startup order: config -> logs/traces -> database + migrations -> Redis -> serve.

use std::net::SocketAddr;

use anyhow::Context;
use lokkstep_api::{AppState, cache, config::Config, db, routes, telemetry};

fn main() -> anyhow::Result<()> {
    // Config errors are printed by anyhow before any logger exists.
    let config = Config::from_env().context("invalid configuration")?;

    // Telemetry is set up before the Tokio runtime on purpose: the OTLP
    // exporter's blocking HTTP client must not be built inside async code.
    // `_telemetry` lives until the end of `main`, then flushes pending spans.
    let _telemetry = telemetry::init(&config)?;
    tracing::info!(?config, "starting lokkstep-api");

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("could not start the Tokio runtime")?
        .block_on(serve(config))
}

/// Connects to the dependencies, applies migrations and runs the HTTP server
/// until Ctrl+C / SIGTERM.
async fn serve(config: Config) -> anyhow::Result<()> {
    let db = match &config.database_url {
        Some(url) => {
            let pool = db::connect_lazy(url)?;
            db::run_migrations(&pool).await?;
            Some(pool)
        }
        None => {
            tracing::warn!("DATABASE_URL not set: starting without a database");
            None
        }
    };

    let redis = match &config.redis_url {
        Some(url) => Some(cache::connect_lazy(url)?),
        None => {
            tracing::warn!("REDIS_URL not set: starting without Redis");
            None
        }
    };

    let app = routes::app(AppState { db, redis });

    let addr = SocketAddr::from(([0, 0, 0, 0], config.port));
    let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| {
        format!(
            "could not listen on port {} (is it already in use?)",
            config.port
        )
    })?;
    tracing::info!("lokkstep-api listening on http://localhost:{}", config.port);

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    tracing::info!("lokkstep-api stopped");
    Ok(())
}

/// Resolves on Ctrl+C, or on SIGTERM on Unix (what Docker and ECS send), so
/// in-flight requests finish before the process exits.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
