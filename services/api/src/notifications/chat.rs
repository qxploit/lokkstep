//! Chat notifications in the shared inbox.
//!
//! Chat decides who is notified (mentions, DMs, followed threads, after
//! notify levels, mutes and do-not-disturb) and hands the list to its
//! [`ChatNotifier`]; [`InboxNotifier`] is the default one and writes the
//! rows here, next to the task notifications:
//!
//! | Kind | Subject | Group |
//! | --- | --- | --- |
//! | `chat.mentioned` | the message | one row per message |
//! | `chat.dm` | the conversation | one row per DM, counting new messages |
//! | `chat.thread_reply` | the reply | one row per thread (`thread:{root}`) |
//!
//! Per-kind in-app preferences apply as for tasks. Recipients in
//! do-not-disturb still get the row, but no real-time announcement.

use futures_util::future::BoxFuture;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::{CHAT_DM, CHAT_MENTIONED, CHAT_THREAD_REPLY, announce, wants_in_app};
use crate::{
    AppError,
    chat::hooks::{ChatNotification, ChatNotificationKind, ChatNotifier},
    events::EventBroker,
};

/// Writes chat notifications to the `notifications` inbox.
pub struct InboxNotifier;

/// Inbox kind, subject and group of one chat notification.
fn placement(notification: &ChatNotification) -> (&'static str, &'static str, Uuid, String) {
    let (kind, subject_kind, subject_id) = match notification.kind {
        ChatNotificationKind::Mentioned => (CHAT_MENTIONED, "message", notification.message_id),
        ChatNotificationKind::DirectMessage => (CHAT_DM, "channel", notification.channel_id),
        ChatNotificationKind::ThreadReply => {
            (CHAT_THREAD_REPLY, "message", notification.message_id)
        }
    };
    let group_key = notification
        .group_key
        .clone()
        .unwrap_or_else(|| format!("{subject_kind}:{subject_id}"));
    (kind, subject_kind, subject_id, group_key)
}

impl ChatNotifier for InboxNotifier {
    fn notify<'a>(
        &'a self,
        db: &'a PgPool,
        events: &'a EventBroker,
        notifications: Vec<ChatNotification>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let mut connection = db.acquire().await?;
            for notification in notifications {
                let (kind, subject_kind, subject_id, group_key) = placement(&notification);
                if !wants_in_app(
                    &mut connection,
                    &notification.recipient_id,
                    notification.workspace_id,
                    kind,
                )
                .await?
                {
                    continue;
                }
                let preview = json!({
                    "channelId": notification.channel_id,
                    "messageId": notification.message_id,
                    "channelName": notification.channel_name,
                    "excerpt": notification.excerpt,
                });
                // Same upsert as task notifications: a later message of the
                // same group updates the open row and marks it unread.
                let id: Uuid = sqlx::query_scalar(
                    "INSERT INTO notifications (workspace_id, recipient_id, kind, subject_kind,
                                                subject_id, actor_id, group_key, payload)
                     VALUES ($1, $2, $3, $4, $5, (SELECT id FROM users WHERE id = $6), $7, $8)
                     ON CONFLICT (recipient_id, workspace_id, group_key) WHERE archived_at IS NULL
                     DO UPDATE SET kind = EXCLUDED.kind, subject_kind = EXCLUDED.subject_kind,
                                   subject_id = EXCLUDED.subject_id,
                                   actor_id = EXCLUDED.actor_id, payload = EXCLUDED.payload,
                                   event_count = notifications.event_count + 1,
                                   updated_at = now(), read_at = NULL
                     RETURNING id",
                )
                .bind(notification.workspace_id)
                .bind(&notification.recipient_id)
                .bind(kind)
                .bind(subject_kind)
                .bind(subject_id)
                .bind(&notification.actor_id)
                .bind(&group_key)
                .bind(preview)
                .fetch_one(&mut *connection)
                .await?;
                if !notification.silent {
                    announce(
                        events,
                        notification.workspace_id,
                        &notification.recipient_id,
                        id,
                    )
                    .await;
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(kind: ChatNotificationKind, group_key: Option<&str>) -> ChatNotification {
        ChatNotification {
            kind,
            workspace_id: Uuid::now_v7(),
            recipient_id: "ana".into(),
            actor_id: Some("ben".into()),
            channel_id: Uuid::from_u128(1),
            message_id: Uuid::from_u128(2),
            group_key: group_key.map(str::to_string),
            silent: false,
            excerpt: "hi".into(),
            channel_name: None,
        }
    }

    #[test]
    fn mentions_are_one_row_per_message() {
        let (kind, subject_kind, subject_id, group) =
            placement(&notification(ChatNotificationKind::Mentioned, None));
        assert_eq!((kind, subject_kind), ("chat.mentioned", "message"));
        assert_eq!(subject_id, Uuid::from_u128(2));
        assert_eq!(group, format!("message:{}", Uuid::from_u128(2)));
    }

    #[test]
    fn dms_and_threads_group_by_conversation_and_thread() {
        let channel = Uuid::from_u128(1);
        let (kind, subject_kind, subject_id, group) = placement(&notification(
            ChatNotificationKind::DirectMessage,
            Some(&format!("channel:{channel}")),
        ));
        assert_eq!(
            (kind, subject_kind, subject_id),
            ("chat.dm", "channel", channel)
        );
        assert_eq!(group, format!("channel:{channel}"));
        let (kind, _, _, group) = placement(&notification(
            ChatNotificationKind::ThreadReply,
            Some("thread:root"),
        ));
        assert_eq!((kind, group.as_str()), ("chat.thread_reply", "thread:root"));
    }
}
