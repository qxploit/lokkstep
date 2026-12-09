//! Chat: channels, direct messages, threads, reactions, read state,
//! presence, attachments, search and bots (docs/specs/03-chat.md).
//!
//! Layout:
//! - [`model`]: rows and enums; [`rules`] and [`mentions`]: pure rules;
//! - [`permissions`]: the `channel:*`, `message:*`, `dm:create`,
//!   `attachment:upload` and `bot:manage` permissions; [`scopes`]: channels
//!   as access scopes, channel membership as roles; [`access`]: who may
//!   read, post or manage one conversation;
//! - use cases, all on [`ChatService`]: [`channels`] (conversations and
//!   members), [`messages`] (send, edit, delete, threads, reactions, pins,
//!   history), [`read_state`] (unread and mention counters, threads view),
//!   [`attachments`], [`bots`], [`search`], [`presence`] and typing;
//! - [`events`]: domain event names and the outbox writer;
//! - [`hooks`]: notifications, message to task and agent runtime traits.
//!
//! Every mutation follows the phase 1 recipe: validate, check access,
//! write the change and its domain event in one transaction, commit, then
//! publish the events for real-time subscribers.

pub mod access;
pub mod attachments;
pub mod bots;
pub mod channels;
pub mod config;
pub mod events;
pub mod hooks;
pub mod limits;
pub mod mentions;
pub mod messages;
pub mod model;
pub mod permissions;
pub mod presence;
pub mod read_state;
pub mod rules;
pub mod scopes;
pub mod search;
pub mod typing;

use std::sync::Arc;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use redis::aio::ConnectionManager;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    AppError, AppState,
    events::{DomainEvent, EventBroker},
    permissions::Authorizer,
    storage::{ObjectStore, local::LocalFsObjectStore},
};
use config::{ChatConfig, StorageBackend};
use hooks::{AgentRuntime, ChatNotifier, LoggingAgentRuntime};
use limits::RateLimiter;
use model::{USER_COLUMNS, UserSummary};
use presence::PresenceRegistry;

/// Long-lived chat machinery shared by every request: storage backend,
/// rate limiter, presence registry, hooks. Cheap to clone.
#[derive(Clone)]
pub struct ChatRuntime {
    /// Where attachments live; `None` = uploads are refused.
    pub storage: Option<Arc<dyn ObjectStore>>,
    /// Set when the local backend is used, for its signed HTTP routes.
    pub local_storage: Option<Arc<LocalFsObjectStore>>,
    /// Largest upload, in bytes.
    pub attachment_max_bytes: u64,
    /// AES-256 key for bot signing secrets (`BOT_SECRET_KEY`).
    pub bot_secret_key: Option<Arc<[u8; 32]>>,
    pub limiter: Arc<RateLimiter>,
    pub presence: Arc<PresenceRegistry>,
    pub notifier: Arc<dyn ChatNotifier>,
    pub agent_runtime: Arc<dyn AgentRuntime>,
}

impl Default for ChatRuntime {
    /// No storage, no bot key, in-process limiter and presence,
    /// notifications to the shared inbox, an agent runtime that only logs.
    /// What tests and a bare development server use.
    fn default() -> Self {
        Self {
            storage: None,
            local_storage: None,
            attachment_max_bytes: config::DEFAULT_ATTACHMENT_MAX_BYTES,
            bot_secret_key: None,
            limiter: Arc::new(RateLimiter::default()),
            presence: Arc::new(PresenceRegistry::default()),
            notifier: Arc::new(crate::notifications::chat::InboxNotifier),
            agent_runtime: Arc::new(LoggingAgentRuntime),
        }
    }
}

impl ChatRuntime {
    /// Runtime for the given settings.
    pub fn from_config(config: &ChatConfig) -> Self {
        let mut runtime = Self {
            attachment_max_bytes: config.attachment_max_bytes,
            bot_secret_key: config.bot_secret_key.map(Arc::new),
            ..Self::default()
        };
        if let StorageBackend::Local { dir } = &config.storage {
            let key = match &config.storage_signing_key {
                Some(key) => key.as_bytes().to_vec(),
                None => {
                    tracing::warn!(
                        "STORAGE_SIGNING_KEY not set: using a random key (storage URLs die with this process)"
                    );
                    random_secret_bytes()
                }
            };
            runtime = runtime.with_local_storage(LocalFsObjectStore::new(
                dir,
                &key,
                &config.public_api_url,
            ));
        }
        runtime
    }

    /// Uses `store` for attachments and serves its signed routes.
    pub fn with_local_storage(mut self, store: LocalFsObjectStore) -> Self {
        let store = Arc::new(store);
        self.storage = Some(store.clone());
        self.local_storage = Some(store);
        self
    }
}

/// 32 random bytes (two v4 UUIDs, generated from the OS random source).
pub(crate) fn random_secret_bytes() -> Vec<u8> {
    let mut bytes = Uuid::new_v4().as_bytes().to_vec();
    bytes.extend_from_slice(Uuid::new_v4().as_bytes());
    bytes
}

/// Chat use cases bound to one request's state.
pub struct ChatService<'a> {
    pub db: &'a PgPool,
    pub events: &'a EventBroker,
    pub authorizer: &'a dyn Authorizer,
    pub redis: Option<&'a ConnectionManager>,
    pub runtime: &'a ChatRuntime,
}

impl<'a> ChatService<'a> {
    /// The service over the app state, or UNAVAILABLE without a database.
    pub fn from_state(state: &'a AppState) -> Result<Self, AppError> {
        let db = state
            .db
            .as_ref()
            .ok_or_else(|| AppError::Unavailable("The database is not configured.".into()))?;
        Ok(Self {
            db,
            events: &state.events,
            authorizer: state.authorizer.as_ref(),
            redis: state.redis.as_ref(),
            runtime: &state.chat,
        })
    }

    /// Publishes committed (or ephemeral) events.
    pub(crate) async fn publish(&self, events: Vec<DomainEvent>) {
        if !events.is_empty() {
            self.events.publish(events).await;
        }
    }

    /// Users by id, in no particular order; unknown ids are skipped.
    pub async fn users(&self, ids: &[String]) -> Result<Vec<UserSummary>, AppError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        Ok(sqlx::query_as(&format!(
            "SELECT {USER_COLUMNS} FROM users u WHERE u.id = ANY($1)"
        ))
        .bind(ids)
        .fetch_all(self.db)
        .await?)
    }

    /// One user, if it exists.
    pub async fn user(&self, id: &str) -> Result<Option<UserSummary>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {USER_COLUMNS} FROM users u WHERE u.id = $1"
        ))
        .bind(id)
        .fetch_optional(self.db)
        .await?)
    }
}

// ------------------------------------------------------------------ helpers

/// Parses a GraphQL id as a UUID. A malformed id cannot name an existing
/// record, so it is reported exactly like a missing one.
pub fn parse_id(raw: &str, what: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw.trim()).map_err(|_| AppError::NotFound(format!("{what} not found.")))
}

/// Opaque keyset cursor: base64url of a JSON array of the sort key values
/// (docs/specs/README.md, "Pagination").
pub fn encode_cursor(values: &serde_json::Value) -> String {
    URL_SAFE_NO_PAD.encode(values.to_string())
}

/// Reads a cursor made by [`encode_cursor`], or fails with INVALID_CURSOR.
pub fn decode_cursor(cursor: &str) -> Result<serde_json::Value, AppError> {
    URL_SAFE_NO_PAD
        .decode(cursor.trim())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter(serde_json::Value::is_array)
        .ok_or_else(|| AppError::Validation {
            code: "INVALID_CURSOR",
            message: "This cursor is invalid: start again from the first page.".into(),
        })
}

/// Page size from `first` / `last`: 50 by default, at most 100.
pub fn page_size(requested: Option<i32>) -> i64 {
    i64::from(requested.unwrap_or(50).clamp(1, 100))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cursors_round_trip_and_reject_garbage() {
        let cursor = encode_cursor(&json!([42, "abc"]));
        assert_eq!(decode_cursor(&cursor).unwrap(), json!([42, "abc"]));
        for bad in ["", "!!", &URL_SAFE_NO_PAD.encode("{\"a\":1}")] {
            assert_eq!(decode_cursor(bad).unwrap_err().code(), "INVALID_CURSOR");
        }
    }

    #[test]
    fn page_sizes_are_bounded() {
        assert_eq!(page_size(None), 50);
        assert_eq!(page_size(Some(500)), 100);
        assert_eq!(page_size(Some(0)), 1);
    }
}
