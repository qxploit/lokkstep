//! Chat domain events: their names, how they are written to the outbox, and
//! the ephemeral events (typing, presence, read state) that skip it.
//!
//! Durable events go to `domain_events` in the same transaction as the
//! change ([`record`]) and are published after commit, exactly like the
//! workspace events of phase 1. Payloads are camelCase JSON with ids only
//! (never message bodies), and always carry `channelId` when they concern a
//! conversation, which is how subscriptions route them.
//!
//! Ephemeral events ([`ephemeral`]) are built in memory and published
//! through the same broker (so they cross instances through Redis) but are
//! never stored: typing indicators and presence are high volume and
//! worthless a few seconds later; read-state changes only matter to the
//! reader's other devices.

use chrono::Utc;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::events::DomainEvent;

/// Prefix of every chat event kind.
pub const PREFIX: &str = "chat.";

pub const CHANNEL_CREATED: &str = "chat.channel.created";
pub const CHANNEL_UPDATED: &str = "chat.channel.updated";
pub const CHANNEL_ARCHIVED: &str = "chat.channel.archived";
pub const CHANNEL_UNARCHIVED: &str = "chat.channel.unarchived";
pub const CHANNEL_DELETED: &str = "chat.channel.deleted";
pub const MEMBER_JOINED: &str = "chat.channel.member_joined";
pub const MEMBER_LEFT: &str = "chat.channel.member_left";
pub const MEMBER_ROLE_CHANGED: &str = "chat.channel.member_role_changed";
pub const MESSAGE_CREATED: &str = "chat.message.created";
pub const MESSAGE_EDITED: &str = "chat.message.edited";
pub const MESSAGE_DELETED: &str = "chat.message.deleted";
pub const MESSAGE_PINNED: &str = "chat.message.pinned";
pub const MESSAGE_UNPINNED: &str = "chat.message.unpinned";
pub const THREAD_REPLIED: &str = "chat.thread.replied";
pub const REACTION_CHANGED: &str = "chat.reaction.changed";
pub const ATTACHMENT_UPLOADED: &str = "chat.attachment.uploaded";
pub const ATTACHMENT_DELETED: &str = "chat.attachment.deleted";
pub const BOT_CREATED: &str = "chat.bot.created";
pub const BOT_UPDATED: &str = "chat.bot.updated";
pub const BOT_DELETED: &str = "chat.bot.deleted";
pub const BOT_TOKEN_CREATED: &str = "chat.bot.token_created";
pub const BOT_TOKEN_REVOKED: &str = "chat.bot.token_revoked";
pub const USER_STATUS_CHANGED: &str = "chat.user_status.changed";

/// Ephemeral: someone is typing (`channelId`, `userId`, `threadRootId`, `expiresAt`).
pub const TYPING: &str = "chat.typing";
/// Ephemeral: someone's presence may have changed (`userId`).
pub const PRESENCE_CHANGED: &str = "chat.presence.changed";
/// Ephemeral: a member's read state or preferences changed (`userId`, `channelIds`).
pub const READ_STATE_CHANGED: &str = "chat.read_state.changed";

/// True for events that are never stored in the outbox.
pub fn is_ephemeral(kind: &str) -> bool {
    matches!(kind, TYPING | PRESENCE_CHANGED | READ_STATE_CHANGED)
}

/// Inserts a chat event in the caller's transaction and returns it, ready to
/// publish once the transaction has committed.
pub async fn record(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    kind: &'static str,
    payload: Value,
) -> Result<DomainEvent, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO domain_events (id, workspace_id, kind, payload)
         VALUES ($1, $2, $3, $4)
         RETURNING id, workspace_id, kind, payload, created_at",
    )
    .bind(Uuid::now_v7())
    .bind(workspace_id)
    .bind(kind)
    .bind(payload)
    .fetch_one(connection)
    .await
}

/// An event that is published but never stored (see module docs).
pub fn ephemeral(workspace_id: Uuid, kind: &'static str, payload: Value) -> DomainEvent {
    DomainEvent {
        id: Uuid::now_v7(),
        workspace_id: Some(workspace_id),
        kind: kind.to_string(),
        payload,
        created_at: Utc::now(),
    }
}

/// `channelId` of an event payload, when it concerns one conversation.
pub fn channel_id_of(event: &DomainEvent) -> Option<Uuid> {
    event.payload["channelId"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
}

/// True when the event's payload lists `user_id` under `key` (a string or
/// an array of strings).
pub fn payload_names_user(event: &DomainEvent, key: &str, user_id: &str) -> bool {
    match &event.payload[key] {
        Value::String(value) => value == user_id,
        Value::Array(values) => values.iter().any(|v| v.as_str() == Some(user_id)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ephemeral_events_are_recognised_and_routed() {
        let channel = Uuid::now_v7();
        let event = ephemeral(
            Uuid::now_v7(),
            TYPING,
            json!({ "channelId": channel, "userId": "ana", "userIds": ["ben", "carol"] }),
        );
        assert!(is_ephemeral(&event.kind));
        assert!(!is_ephemeral(MESSAGE_CREATED));
        assert_eq!(channel_id_of(&event), Some(channel));
        assert!(payload_names_user(&event, "userId", "ana"));
        assert!(payload_names_user(&event, "userIds", "carol"));
        assert!(!payload_names_user(&event, "userIds", "ana"));
        assert!(MESSAGE_CREATED.starts_with(PREFIX));
    }
}
