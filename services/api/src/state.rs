//! Shared application state and the dependency checks used by `/ready` and
//! the GraphQL `health` query.

use redis::aio::ConnectionManager;
use serde::Serialize;
use sqlx::PgPool;

/// Handles shared by every request. Cheap to clone: both clients are
/// reference-counted internally.
#[derive(Clone, Default)]
pub struct AppState {
    /// Postgres pool, `None` when `DATABASE_URL` is not set.
    pub db: Option<PgPool>,
    /// Redis connection, `None` when `REDIS_URL` is not set.
    pub redis: Option<ConnectionManager>,
}

/// Result of probing one dependency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", content = "error", rename_all = "snake_case")]
pub enum DependencyStatus {
    /// The dependency answered.
    Ok,
    /// No URL was configured for it.
    NotConfigured,
    /// It is configured but the probe failed; carries the error message.
    Down(String),
}

impl DependencyStatus {
    /// Short text form: "ok", "not configured" or the error message.
    pub fn describe(&self) -> String {
        match self {
            Self::Ok => "ok".to_string(),
            Self::NotConfigured => "not configured".to_string(),
            Self::Down(error) => error.clone(),
        }
    }
}

impl AppState {
    /// Runs `SELECT 1` against Postgres.
    pub async fn check_database(&self) -> DependencyStatus {
        match &self.db {
            None => DependencyStatus::NotConfigured,
            Some(pool) => match sqlx::query("SELECT 1").execute(pool).await {
                Ok(_) => DependencyStatus::Ok,
                Err(err) => DependencyStatus::Down(err.to_string()),
            },
        }
    }

    /// Sends `PING` to Redis.
    pub async fn check_redis(&self) -> DependencyStatus {
        match &self.redis {
            None => DependencyStatus::NotConfigured,
            Some(manager) => {
                // ConnectionManager needs `&mut self`; clones share one connection.
                let mut connection = manager.clone();
                match redis::cmd("PING")
                    .query_async::<String>(&mut connection)
                    .await
                {
                    Ok(_) => DependencyStatus::Ok,
                    Err(err) => DependencyStatus::Down(err.to_string()),
                }
            }
        }
    }
}
