//! Extension points chat calls into, wired to real implementations by other
//! modules later:
//!
//! - [`ChatNotifier`]: delivers `chat.mentioned`, `chat.dm` and
//!   `chat.thread_reply` notifications. The tasks module owns the shared
//!   notifications inbox; once it is merged, an implementation of this trait
//!   inserts inbox rows. Until then [`LogNotifier`] only logs.
//! - [`MessageTaskSource`]: "message to task" (spec 02 task-from-source
//!   hook). Chat provides the draft ([`draft_task_from_message`]); the
//!   tasks module calls it and creates the task.
//! - [`AgentRuntime`]: receives bot deliveries for `agent` bots. No runtime
//!   exists yet; [`LoggingAgentRuntime`] logs and drops.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::model::{ChannelRow, MessageRow};
use crate::{AppError, auth::Viewer};

/// Kind of chat notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ChatNotificationKind {
    /// Mentioned directly, through a group, `<!channel>` or `<!here>`.
    Mentioned,
    /// New message in a DM or group DM.
    DirectMessage,
    /// New reply in a followed thread.
    ThreadReply,
}

impl ChatNotificationKind {
    /// Notification kind as stored by the inbox (`chat.mentioned`...).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mentioned => "chat.mentioned",
            Self::DirectMessage => "chat.dm",
            Self::ThreadReply => "chat.thread_reply",
        }
    }
}

/// One notification for one recipient.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatNotification {
    pub kind: ChatNotificationKind,
    pub workspace_id: Uuid,
    pub recipient_id: String,
    pub actor_id: Option<String>,
    pub channel_id: Uuid,
    pub message_id: Uuid,
    /// Groups related notifications in the inbox: `channel:{id}` for DMs,
    /// `thread:{root id}` for thread replies, `None` for mentions.
    pub group_key: Option<String>,
    /// True when the recipient is in do-not-disturb: store, do not push.
    pub silent: bool,
}

/// Delivers chat notifications. Called after the message is committed, with
/// recipients already filtered by notify level, mute and membership.
pub trait ChatNotifier: Send + Sync {
    fn notify(&self, notifications: Vec<ChatNotification>) -> BoxFuture<'_, Result<(), AppError>>;
}

/// Default notifier until the notifications inbox exists: logs only.
pub struct LogNotifier;

impl ChatNotifier for LogNotifier {
    fn notify(&self, notifications: Vec<ChatNotification>) -> BoxFuture<'_, Result<(), AppError>> {
        Box::pin(async move {
            for notification in notifications {
                tracing::debug!(
                    kind = notification.kind.as_str(),
                    recipient = %notification.recipient_id,
                    message_id = %notification.message_id,
                    "chat notification (no inbox wired yet)"
                );
            }
            Ok(())
        })
    }
}

/// Shared handle to the notifier.
pub type SharedNotifier = Arc<dyn ChatNotifier>;

/// What the tasks module receives to prefill a task created from a message.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TaskSourceDraft {
    /// First line of the message, at most 120 characters (with an ellipsis).
    pub title: String,
    /// The message as a Markdown quote, then where it comes from.
    pub description: String,
    /// People mentioned in the message (never the author).
    pub suggested_assignee_ids: Vec<String>,
    /// Links to the message's attachments (they stay owned by the message).
    pub attachment_links: Vec<String>,
    /// Frozen facts about the message, kept by the task.
    pub snapshot: Value,
}

/// "Message to task" contract (spec 02 `TaskSourceProvider` with `kind =
/// "chat_message"`). The tasks module drives it; chat implements it.
pub trait MessageTaskSource: Send + Sync {
    /// Draft for a message the viewer can read, else NOT_FOUND
    /// (`SOURCE_NOT_FOUND` in spec 02 terms).
    fn load<'a>(
        &'a self,
        viewer: &'a Viewer,
        message_id: Uuid,
    ) -> BoxFuture<'a, Result<TaskSourceDraft, AppError>>;

    /// Called after the task exists; may post "Created <task:UUID>" as a
    /// system reply in the message's thread.
    fn after_created<'a>(
        &'a self,
        viewer: &'a Viewer,
        message_id: Uuid,
        task_id: Uuid,
        post_reply_in_thread: bool,
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

/// Most characters of a draft title.
const DRAFT_TITLE_CHARS: usize = 120;

/// Builds the task draft of a message (pure; the provider loads the rows
/// and checks access first).
pub fn draft_task_from_message(
    message: &MessageRow,
    channel: &ChannelRow,
    mentioned_user_ids: &[String],
    attachment_links: Vec<String>,
) -> TaskSourceDraft {
    let first_line = message
        .body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Message")
        .to_string();
    let title = if first_line.chars().count() > DRAFT_TITLE_CHARS {
        let cut: String = first_line.chars().take(DRAFT_TITLE_CHARS - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        first_line
    };
    let quote: String = message
        .body
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let author = message.author_id.as_deref().unwrap_or("unknown");
    let description = format!(
        "{quote}\n\nFrom <message:{}> by <@user:{author}> in <#channel:{}>",
        message.id, channel.id
    );
    let suggested_assignee_ids = mentioned_user_ids
        .iter()
        .filter(|id| Some(id.as_str()) != message.author_id.as_deref())
        .cloned()
        .collect();
    let excerpt: String = message.body.chars().take(280).collect();
    TaskSourceDraft {
        title,
        description,
        suggested_assignee_ids,
        attachment_links,
        snapshot: json!({
            "authorId": message.author_id,
            "channelId": channel.id,
            "threadRootId": message.thread_root_id,
            "seq": message.seq,
            "createdAt": message.created_at,
            "excerpt": excerpt,
        }),
    }
}

/// Handles deliveries of `agent` bots (the internal agent runtime).
pub trait AgentRuntime: Send + Sync {
    /// Processes one delivery payload; an error schedules a retry.
    fn handle<'a>(
        &'a self,
        bot_id: Uuid,
        payload: &'a Value,
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

/// Default agent runtime: logs the delivery and drops it.
pub struct LoggingAgentRuntime;

impl AgentRuntime for LoggingAgentRuntime {
    fn handle<'a>(
        &'a self,
        bot_id: Uuid,
        payload: &'a Value,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            tracing::info!(%bot_id, event = %payload["event"], "agent delivery dropped (no agent runtime yet)");
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::model::{ChannelKind, MessageKind, PostingPolicy};
    use chrono::Utc;

    fn message(body: &str) -> MessageRow {
        MessageRow {
            id: Uuid::now_v7(),
            workspace_id: Uuid::now_v7(),
            channel_id: Uuid::now_v7(),
            seq: 7,
            thread_root_id: None,
            author_id: Some("ana".into()),
            kind: MessageKind::User,
            body: body.into(),
            metadata: json!({}),
            client_message_id: None,
            also_sent_to_channel: false,
            reply_count: 0,
            last_reply_at: None,
            last_reply_seq: None,
            has_attachments: false,
            pinned_at: None,
            pinned_by: None,
            edited_at: None,
            created_at: Utc::now(),
            deleted_at: None,
            deleted_by: None,
        }
    }

    fn channel() -> ChannelRow {
        ChannelRow {
            id: Uuid::now_v7(),
            workspace_id: Uuid::now_v7(),
            kind: ChannelKind::Public,
            name: Some("ops".into()),
            topic: String::new(),
            description: String::new(),
            team_id: None,
            dm_key: None,
            posting_policy: PostingPolicy::Everyone,
            allow_thread_replies: true,
            is_default: false,
            last_seq: 7,
            last_message_at: None,
            member_count: 2,
            converted_from_id: None,
            created_by: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            archived_at: None,
            deleted_at: None,
            version: 1,
        }
    }

    #[test]
    fn drafts_quote_the_message_and_suggest_mentioned_people() {
        let message = message("\n  Fix the deploy script  \nit fails on Windows");
        let channel = channel();
        let draft =
            draft_task_from_message(&message, &channel, &["ben".into(), "ana".into()], vec![]);
        assert_eq!(draft.title, "Fix the deploy script");
        assert!(
            draft
                .description
                .starts_with("> \n>   Fix the deploy script")
        );
        assert!(draft.description.ends_with(&format!(
            "From <message:{}> by <@user:ana> in <#channel:{}>",
            message.id, channel.id
        )));
        assert_eq!(draft.suggested_assignee_ids, vec!["ben"]);
        assert_eq!(draft.snapshot["seq"], 7);
    }

    #[test]
    fn long_titles_are_cut_with_an_ellipsis() {
        let draft = draft_task_from_message(&message(&"word ".repeat(60)), &channel(), &[], vec![]);
        assert!(draft.title.chars().count() <= 120);
        assert!(draft.title.ends_with('…'));
    }
}
