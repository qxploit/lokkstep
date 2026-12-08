//! Domain events: the outbox table and the real-time broker.
//!
//! # Outbox
//! Every mutation writes what happened into `domain_events` *inside the same
//! transaction* as the change itself ([`record`]). Either both are committed
//! or neither is, so the log never claims something that did not happen and
//! never misses something that did. Today the table is the audit trail and
//! the source for real-time updates; it is also the base for Kafka later: a
//! relay will read new rows in `id` order (UUID v7, time-ordered) and
//! produce them to topics, giving at-least-once delivery to other services.
//!
//! # Real-time fan-out
//! After the transaction commits, the caller hands the events to
//! [`EventBroker::publish`]. With Redis configured, the broker publishes each
//! event on a Redis pub/sub channel, and every API instance (this one
//! included) receives it through its own pattern subscription and forwards it
//! to its local GraphQL subscribers. That way a change made through instance A
//! reaches a browser connected to instance B. Without Redis (tests, a single
//! dev instance) events go straight to local subscribers.
//!
//! Pub/sub is at-most-once: an instance that is briefly disconnected from
//! Redis misses events published meanwhile. Clients refetch after
//! reconnecting; the outbox table keeps the full history.

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use redis::aio::ConnectionManager;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use tokio::sync::broadcast;
use uuid::Uuid;

/// Prefix of every Redis channel used for events.
pub const CHANNEL_PREFIX: &str = "lokkstep:events:";
/// Pattern this instance subscribes to.
pub const CHANNEL_PATTERN: &str = "lokkstep:events:*";
/// Events buffered per local subscriber before the slowest one starts
/// missing events (it is then told how many it lost).
const LOCAL_BUFFER: usize = 1024;

/// What happened. Stored as text in `domain_events.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    WorkspaceCreated,
    WorkspaceRenamed,
    MemberRoleUpdated,
    MemberRemoved,
}

impl EventKind {
    /// Stable `entity.verb` name, also shown to GraphQL clients.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkspaceCreated => "workspace.created",
            Self::WorkspaceRenamed => "workspace.renamed",
            Self::MemberRoleUpdated => "member.role_updated",
            Self::MemberRemoved => "member.removed",
        }
    }
}

/// One row of `domain_events`, also the message sent through Redis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct DomainEvent {
    pub id: Uuid,
    /// Workspace the event belongs to; `None` for future non-workspace events.
    pub workspace_id: Option<Uuid>,
    pub kind: String,
    /// Event details, camelCase JSON.
    pub payload: Value,
    pub created_at: DateTime<Utc>,
}

/// Inserts an event in the caller's transaction and returns it, ready to be
/// published once the transaction has committed.
pub async fn record(
    connection: &mut PgConnection,
    workspace_id: Option<Uuid>,
    kind: EventKind,
    payload: Value,
) -> Result<DomainEvent, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO domain_events (id, workspace_id, kind, payload)
         VALUES ($1, $2, $3, $4)
         RETURNING id, workspace_id, kind, payload, created_at",
    )
    .bind(Uuid::now_v7())
    .bind(workspace_id)
    .bind(kind.as_str())
    .bind(payload)
    .fetch_one(connection)
    .await
}

/// Redis channel of an event: one per workspace, so a future optimisation
/// can subscribe to single workspaces instead of the whole pattern.
fn channel_for(event: &DomainEvent) -> String {
    match event.workspace_id {
        Some(id) => format!("{CHANNEL_PREFIX}workspace:{id}"),
        None => format!("{CHANNEL_PREFIX}global"),
    }
}

/// Publishes committed events and hands them to local subscribers.
/// Cheap to clone.
#[derive(Clone)]
pub struct EventBroker {
    local: broadcast::Sender<Arc<DomainEvent>>,
    /// Set when Redis is configured: events go through Redis so every
    /// instance sees them.
    redis: Option<ConnectionManager>,
}

impl Default for EventBroker {
    /// Local-only broker (no Redis).
    fn default() -> Self {
        Self {
            local: broadcast::channel(LOCAL_BUFFER).0,
            redis: None,
        }
    }
}

impl EventBroker {
    /// Broker backed by Redis. Spawns the listener task that forwards
    /// events from Redis to this instance's subscribers, reconnecting with
    /// backoff when the connection drops. Must run inside a Tokio runtime.
    pub fn with_redis(client: redis::Client, publisher: ConnectionManager) -> Self {
        let broker = Self {
            local: broadcast::channel(LOCAL_BUFFER).0,
            redis: Some(publisher),
        };
        tokio::spawn(listen_to_redis(client, broker.local.clone()));
        broker
    }

    /// New receiver of every event this instance sees. Subscribe *before*
    /// doing anything that should not miss events.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<DomainEvent>> {
        self.local.subscribe()
    }

    /// Fans out committed events. Never fails the caller: the change is
    /// already committed and stored in the outbox, so a publish failure is
    /// logged and the event is still delivered to local subscribers.
    pub async fn publish(&self, events: Vec<DomainEvent>) {
        for event in events {
            let Some(redis) = &self.redis else {
                // No receivers is normal (nobody subscribed): ignore.
                let _ = self.local.send(Arc::new(event));
                continue;
            };
            let message = match serde_json::to_string(&event) {
                Ok(message) => message,
                Err(error) => {
                    tracing::error!(%error, event_id = %event.id, "could not serialize event");
                    continue;
                }
            };
            let mut connection = redis.clone();
            let published: Result<i64, _> = redis::cmd("PUBLISH")
                .arg(channel_for(&event))
                .arg(message)
                .query_async(&mut connection)
                .await;
            if let Err(error) = published {
                tracing::warn!(%error, event_id = %event.id, "Redis publish failed, delivering locally only");
                let _ = self.local.send(Arc::new(event));
            }
        }
    }
}

/// Keeps a pattern subscription open and forwards every message to `local`.
async fn listen_to_redis(client: redis::Client, local: broadcast::Sender<Arc<DomainEvent>>) {
    let mut backoff = Duration::from_secs(1);
    loop {
        match client.get_async_pubsub().await {
            Ok(mut pubsub) => match pubsub.psubscribe(CHANNEL_PATTERN).await {
                Ok(()) => {
                    tracing::info!(pattern = CHANNEL_PATTERN, "listening for events on Redis");
                    backoff = Duration::from_secs(1);
                    let mut messages = pubsub.into_on_message();
                    while let Some(message) = messages.next().await {
                        match serde_json::from_slice::<DomainEvent>(message.get_payload_bytes()) {
                            Ok(event) => {
                                let _ = local.send(Arc::new(event));
                            }
                            Err(error) => tracing::warn!(
                                %error,
                                channel = message.get_channel_name(),
                                "ignoring malformed event message"
                            ),
                        }
                    }
                    tracing::warn!("Redis event subscription closed, reconnecting");
                }
                Err(error) => tracing::warn!(%error, "could not subscribe to Redis events"),
            },
            Err(error) => tracing::warn!(%error, "could not connect to Redis for events"),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_event(workspace_id: Option<Uuid>) -> DomainEvent {
        DomainEvent {
            id: Uuid::now_v7(),
            workspace_id,
            kind: EventKind::WorkspaceRenamed.as_str().into(),
            payload: serde_json::json!({ "name": "New" }),
            created_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn local_broker_delivers_to_subscribers() {
        let broker = EventBroker::default();
        let mut receiver = broker.subscribe();
        let event = sample_event(Some(Uuid::now_v7()));
        broker.publish(vec![event.clone()]).await;
        assert_eq!(*receiver.recv().await.unwrap(), event);
    }

    #[test]
    fn events_round_trip_as_camel_case_json() {
        let event = sample_event(Some(Uuid::now_v7()));
        let json = serde_json::to_value(&event).unwrap();
        assert!(json.get("workspaceId").is_some());
        assert!(json.get("createdAt").is_some());
        let back: DomainEvent = serde_json::from_value(json).unwrap();
        assert_eq!(back, event);
    }

    #[test]
    fn channels_are_per_workspace() {
        let id = Uuid::now_v7();
        assert_eq!(
            channel_for(&sample_event(Some(id))),
            format!("lokkstep:events:workspace:{id}")
        );
        assert_eq!(channel_for(&sample_event(None)), "lokkstep:events:global");
    }
}
