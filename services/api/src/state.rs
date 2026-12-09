//! Shared application state and the dependency checks used by `/ready` and
//! the GraphQL `health` query.

use std::sync::Arc;

use redis::aio::ConnectionManager;
use serde::Serialize;
use sqlx::PgPool;

use crate::{
    auth::TokenVerifier,
    chat::ChatRuntime,
    events::EventBroker,
    permissions::Authorizer,
    rbac::{RbacAuthorizer, scopes::ScopeRegistry},
};

/// Handles shared by every request. Cheap to clone: every field is
/// reference-counted internally.
#[derive(Clone)]
pub struct AppState {
    /// Postgres pool, `None` when `DATABASE_URL` is not set.
    pub db: Option<PgPool>,
    /// Redis connection, `None` when `REDIS_URL` is not set.
    pub redis: Option<ConnectionManager>,
    /// Access token verifier, `None` when `FUSIONAUTH_CLIENT_ID` is not set
    /// (every signed-in operation then answers UNAUTHENTICATED).
    pub auth: Option<Arc<TokenVerifier>>,
    /// Every authorization decision goes through this.
    pub authorizer: Arc<dyn Authorizer>,
    /// Publishes domain events to real-time subscribers.
    pub events: EventBroker,
    /// Browser origins allowed to call with cookies (`CORS_ORIGINS`). Also
    /// checked on WebSocket upgrades, which CORS does not cover.
    pub allowed_origins: Arc<Vec<String>>,
    /// Chat machinery: attachment storage, rate limits, presence, hooks.
    pub chat: ChatRuntime,
}

impl AppState {
    /// State with the given database and everything else at its default:
    /// no Redis, no token verifier, local-only events, no allowed origins.
    /// Authorization runs on the RBAC engine, whose cache listens to the
    /// event broker (when a Tokio runtime is running).
    pub fn with_database(db: Option<PgPool>) -> Self {
        let events = EventBroker::default();
        Self {
            authorizer: rbac_authorizer(db.clone(), &events),
            db,
            redis: None,
            auth: None,
            events,
            allowed_origins: Arc::new(Vec::new()),
            chat: ChatRuntime::default(),
        }
    }
}

/// Every scope type the server knows: the built-in workspaces and teams,
/// plus what each module registers (projects, tasks, channels), with the
/// module memberships that act as roles and the team content checks.
pub fn scope_registry() -> ScopeRegistry {
    let mut registry = ScopeRegistry::default();
    crate::tasks::scopes::register(&mut registry);
    crate::chat::scopes::register(&mut registry);
    registry
}

/// The RBAC engine with every module's scopes ([`scope_registry`]). The
/// server and the tests both build it here so they run the same policy.
pub fn rbac_engine(db: Option<PgPool>) -> Arc<RbacAuthorizer> {
    Arc::new(RbacAuthorizer::with_registry(db, scope_registry()))
}

/// The RBAC engine wired to the event bus, so `authz.*` events from any
/// instance drop its cached grants.
pub fn rbac_authorizer(db: Option<PgPool>, events: &EventBroker) -> Arc<dyn Authorizer> {
    let engine = rbac_engine(db);
    engine.spawn_cache_listener(events);
    engine
}

impl Default for AppState {
    /// No dependencies at all; what the HTTP tests use.
    fn default() -> Self {
        Self::with_database(None)
    }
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
