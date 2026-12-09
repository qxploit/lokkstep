//! Typing indicators: ephemeral, never stored.
//!
//! `setTyping` publishes `{channelId, userId, threadRootId, expiresAt}` as a
//! [`events::TYPING`] event through the broker (Redis pub/sub across
//! instances, in-process without Redis). Clients show "Ana is typing..."
//! until `expiresAt` unless refreshed, and drop it when that person's next
//! message arrives. One event per 3 s per person and channel.

use chrono::{Duration, Utc};
use serde_json::json;
use uuid::Uuid;

use super::{ChatService, events, limits::TYPING_WINDOW};
use crate::{AppError, auth::Viewer};

/// How long an indicator stays visible without a refresh.
pub const TYPING_VISIBLE_SECONDS: i64 = 6;

impl ChatService<'_> {
    /// Announces that the viewer is typing in a conversation (or a thread
    /// of it). Members only; rate limited (RATE_LIMITED).
    pub async fn set_typing(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        thread_root_id: Option<Uuid>,
    ) -> Result<bool, AppError> {
        let context = self.readable_channel(viewer, channel_id).await?;
        if !context.is_member() {
            return Err(AppError::Validation {
                code: "NOT_A_MEMBER",
                message: "Join this channel first.".into(),
            });
        }
        self.runtime
            .limiter
            .hit(
                self.redis,
                &format!("typing:{channel_id}:{}", viewer.user_id),
                1,
                TYPING_WINDOW,
            )
            .await?;
        let expires_at = Utc::now() + Duration::seconds(TYPING_VISIBLE_SECONDS);
        self.publish(vec![events::ephemeral(
            context.channel.workspace_id,
            events::TYPING,
            json!({
                "channelId": channel_id,
                "userId": viewer.user_id,
                "threadRootId": thread_root_id,
                "expiresAt": expires_at,
            }),
        )])
        .await;
        Ok(true)
    }
}
