//! Messages: send (with per-channel sequence numbers, idempotent retries,
//! mentions, threads and attachments), edit with history, soft delete,
//! reactions, pins, thread following, history pages and the system messages
//! for joins and leaves.
//!
//! # Sequence numbers
//! Every message of a conversation (root, reply or system) gets the next
//! `seq` of its channel, allocated by `UPDATE channels SET last_seq =
//! last_seq + 1 ... RETURNING last_seq` inside the send transaction. The
//! channel row is locked first (`FOR UPDATE`), so concurrent sends in one
//! channel run one after another for the short insert transaction: seqs are
//! unique and gapless, and a rolled-back send gives its number back.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    ChatService,
    access::ChannelContext,
    bots,
    channels::lock_channel,
    events,
    hooks::{ChatNotification, ChatNotificationKind},
    limits::{BOT_MESSAGES_PER_WINDOW, MESSAGE_WINDOW, MESSAGES_PER_WINDOW},
    mentions::{MentionContext, MentionReason, expand_mentions, parse_mentions},
    model::{
        ATTACHMENT_COLUMNS, AttachmentRow, AttachmentStatus, ChannelKind, ChannelRow,
        MESSAGE_COLUMNS, MessageKind, MessageRow, NotifyLevel, RevisionRow, ThreadFollowRow,
        USER_COLUMNS, UserSummary,
    },
    permissions::{CHANNEL_MENTION_ALL, CHANNEL_POST, MESSAGE_MODERATE, MESSAGE_PIN},
    rules::{MAX_DISTINCT_REACTIONS, normalize_emoji, validate_body},
};
use crate::{AppError, auth::Viewer, events::DomainEvent, richtext::excerpt};

/// Bot-to-bot replies stop after this many bot messages in one thread, so
/// two bots answering each other cannot loop forever.
pub const MAX_BOT_HOPS: i64 = 3;
/// Join or leave system messages within this window are merged into one
/// ("Ana and 3 others joined").
const MEMBERSHIP_BATCH_MINUTES: i64 = 5;
/// Longest message preview stored with a notification, in characters.
const NOTIFICATION_EXCERPT_CHARS: usize = 140;

fn validation(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Validation {
        code,
        message: message.into(),
    }
}

fn message_not_found() -> AppError {
    AppError::NotFound("Message not found.".into())
}

/// True when the viewer is a bot (bot user ids start with `bot_`).
pub fn is_bot_user(user_id: &str) -> bool {
    user_id.starts_with("bot_")
}

/// Input of [`ChatService::send_message`].
#[derive(Debug, Clone)]
pub struct SendMessage {
    pub channel_id: Uuid,
    pub body: String,
    pub thread_root_id: Option<Uuid>,
    pub also_send_to_channel: bool,
    pub attachment_ids: Vec<Uuid>,
    /// Client-generated id for optimistic UI and idempotent retries.
    pub client_message_id: Uuid,
    /// Bots only: `{"blocks": [...]}` rendered by the app.
    pub metadata: Option<Value>,
}

/// Which page of a history to read. Without `around_seq` / `after_seq` /
/// `first` / `after`, the newest page is returned.
#[derive(Debug, Clone, Default)]
pub struct HistoryQuery {
    /// Messages around this seq (jump to a message or to the first unread).
    pub around_seq: Option<i64>,
    /// Messages after this seq, ascending (gap fill after a reconnect).
    pub after_seq: Option<i64>,
    pub first: Option<i32>,
    pub after: Option<i64>,
    pub last: Option<i32>,
    pub before: Option<i64>,
}

/// One page of messages, always in ascending `seq` order.
#[derive(Debug, Clone, Default)]
pub struct HistoryPage {
    pub messages: Vec<MessageRow>,
    pub has_previous: bool,
    pub has_next: bool,
}

/// One emoji on a message.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ReactionGroupRow {
    pub emoji: String,
    pub count: i64,
    pub reacted_by_viewer: bool,
    /// First reactors, oldest first (at most 20).
    pub user_ids: Vec<String>,
}

/// Join or leave, for system messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipChange {
    Joined,
    Left,
}

impl MembershipChange {
    fn event_name(self) -> &'static str {
        match self {
            Self::Joined => "member_joined",
            Self::Left => "member_left",
        }
    }
}

/// Filters notification candidates by each recipient's preferences: a
/// `none` notify level or an active mute drops everything; do not disturb
/// keeps the notification but marks it silent (stored, not pushed).
pub fn filter_notifications(
    candidates: Vec<(String, ChatNotificationKind)>,
    preferences: &HashMap<String, (NotifyLevel, Option<DateTime<Utc>>)>,
    in_do_not_disturb: &HashSet<String>,
    now: DateTime<Utc>,
) -> Vec<(String, ChatNotificationKind, bool)> {
    candidates
        .into_iter()
        .filter(|(user_id, _)| match preferences.get(user_id) {
            None => false, // not a member any more
            Some((NotifyLevel::Nothing, _)) => false,
            Some((_, Some(muted_until))) if *muted_until > now => false,
            Some(_) => true,
        })
        .map(|(user_id, kind)| {
            let silent = in_do_not_disturb.contains(&user_id);
            (user_id, kind, silent)
        })
        .collect()
}

/// Validates bot metadata: only `blocks`, an array of at most 50
/// `{type: "section" | "context" | "divider", text}` objects.
fn bot_metadata(metadata: Option<Value>) -> Result<Value, AppError> {
    let Some(metadata) = metadata else {
        return Ok(json!({}));
    };
    let invalid = || {
        AppError::BadRequest(
            "Bot metadata is {\"blocks\": [{\"type\": \"section\" | \"context\" | \"divider\", \"text\": \"...\"}]}, at most 50 blocks.".into(),
        )
    };
    let blocks = metadata
        .get("blocks")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    if blocks.len() > 50 {
        return Err(invalid());
    }
    let mut clean = Vec::with_capacity(blocks.len());
    for block in blocks {
        let kind = block
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?;
        if !matches!(kind, "section" | "context" | "divider") {
            return Err(invalid());
        }
        let text = block.get("text").and_then(Value::as_str).unwrap_or("");
        if text.len() > 3000 {
            return Err(invalid());
        }
        clean.push(json!({ "type": kind, "text": text }));
    }
    Ok(json!({ "blocks": clean }))
}

// ------------------------------------------------------------------ storage

/// Next `seq` of a channel; the caller holds the channel row lock.
pub(crate) async fn allocate_seq(
    connection: &mut PgConnection,
    channel_id: Uuid,
) -> Result<i64, AppError> {
    Ok(sqlx::query_scalar(
        "UPDATE channels SET last_seq = last_seq + 1, last_message_at = now()
          WHERE id = $1 RETURNING last_seq",
    )
    .bind(channel_id)
    .fetch_one(connection)
    .await?)
}

/// A message by id, deleted or not.
async fn load_message(
    connection: &mut PgConnection,
    message_id: Uuid,
    lock: bool,
) -> Result<Option<MessageRow>, AppError> {
    let suffix = if lock { " FOR UPDATE" } else { "" };
    Ok(sqlx::query_as(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages m WHERE m.id = $1{suffix}"
    ))
    .bind(message_id)
    .fetch_optional(connection)
    .await?)
}

/// Posts (or extends) the "joined" / "left" system message of a channel.
/// Not in DMs. The caller holds the channel row lock.
pub(crate) async fn post_membership_message(
    connection: &mut PgConnection,
    channel: &ChannelRow,
    change: MembershipChange,
    user_ids: &[String],
    actor: &str,
) -> Result<Vec<DomainEvent>, AppError> {
    if channel.kind.is_direct() || user_ids.is_empty() {
        return Ok(Vec::new());
    }
    let channel = lock_channel(connection, channel.id).await?;
    let latest: Option<MessageRow> = sqlx::query_as(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages m WHERE m.channel_id = $1 AND m.seq = $2"
    ))
    .bind(channel.id)
    .bind(channel.last_seq)
    .fetch_optional(&mut *connection)
    .await?;
    let batch_cutoff = Utc::now() - Duration::minutes(MEMBERSHIP_BATCH_MINUTES);
    if let Some(latest) = latest
        && latest.kind == MessageKind::System
        && latest.deleted_at.is_none()
        && latest.metadata["event"] == change.event_name()
        && latest.created_at > batch_cutoff
    {
        let mut ids: Vec<String> = latest.metadata["userIds"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        for id in user_ids {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        sqlx::query(
            "UPDATE messages SET metadata = jsonb_set(metadata, '{userIds}', $2) WHERE id = $1",
        )
        .bind(latest.id)
        .bind(json!(ids))
        .execute(&mut *connection)
        .await?;
        let event = events::record(
            connection,
            channel.workspace_id,
            events::MESSAGE_EDITED,
            json!({
                "channelId": channel.id,
                "messageId": latest.id,
                "seq": latest.seq,
                "system": true,
            }),
        )
        .await?;
        return Ok(vec![event]);
    }
    let seq = allocate_seq(connection, channel.id).await?;
    let message: MessageRow = sqlx::query_as(&format!(
        "INSERT INTO messages AS m (workspace_id, channel_id, seq, author_id, kind, metadata)
         VALUES ($1, $2, $3, $4, 'system', $5)
         RETURNING {MESSAGE_COLUMNS}"
    ))
    .bind(channel.workspace_id)
    .bind(channel.id)
    .bind(seq)
    .bind(actor)
    .bind(json!({ "event": change.event_name(), "userIds": user_ids }))
    .fetch_one(&mut *connection)
    .await?;
    let event = events::record(
        connection,
        channel.workspace_id,
        events::MESSAGE_CREATED,
        json!({
            "channelId": channel.id,
            "channelKind": channel.kind,
            "messageId": message.id,
            "seq": seq,
            "threadRootId": Value::Null,
            "alsoSentToChannel": false,
            "authorId": actor,
            "kind": MessageKind::System,
            "mentionedUserIds": [],
        }),
    )
    .await?;
    Ok(vec![event])
}

/// Replaces the expanded mention rows of a message; returns the users added
/// and removed compared with the previous rows.
async fn store_mentions(
    connection: &mut PgConnection,
    message: &MessageRow,
    expanded: &[(String, MentionReason)],
) -> Result<(Vec<String>, Vec<String>), AppError> {
    let previous: Vec<String> =
        sqlx::query_scalar("DELETE FROM message_mentions WHERE message_id = $1 RETURNING user_id")
            .bind(message.id)
            .fetch_all(&mut *connection)
            .await?;
    let users: Vec<String> = expanded.iter().map(|(user, _)| user.clone()).collect();
    let reasons: Vec<&str> = expanded.iter().map(|(_, reason)| reason.as_str()).collect();
    sqlx::query(
        "INSERT INTO message_mentions (workspace_id, message_id, user_id, reason)
         SELECT $1, $2, u, r FROM unnest($3::text[], $4::text[]) AS t(u, r)",
    )
    .bind(message.workspace_id)
    .bind(message.id)
    .bind(&users)
    .bind(&reasons)
    .execute(&mut *connection)
    .await?;
    let previous_set: HashSet<&String> = previous.iter().collect();
    let current_set: HashSet<&String> = users.iter().collect();
    let added = users
        .iter()
        .filter(|u| !previous_set.contains(u))
        .cloned()
        .collect();
    let removed = previous
        .iter()
        .filter(|u| !current_set.contains(u))
        .cloned()
        .collect();
    Ok((added, removed))
}

/// Moves the mention counters of `user_ids` by `delta` for a timeline
/// message they have not read yet.
async fn shift_mention_counters(
    connection: &mut PgConnection,
    message: &MessageRow,
    user_ids: &[String],
    delta: i32,
) -> Result<(), AppError> {
    if user_ids.is_empty() || !message.is_in_timeline() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE channel_members
            SET mention_count = greatest(mention_count + $4, 0)
          WHERE channel_id = $1 AND user_id = ANY($2) AND last_read_seq < $3",
    )
    .bind(message.channel_id)
    .bind(user_ids)
    .bind(message.seq)
    .bind(delta)
    .execute(connection)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------- use cases

impl ChatService<'_> {
    /// A message whose conversation the viewer may read, with that
    /// conversation. NOT_FOUND otherwise (deleted messages are returned:
    /// callers decide what a tombstone shows).
    pub async fn readable_message(
        &self,
        viewer: &Viewer,
        message_id: Uuid,
    ) -> Result<(MessageRow, ChannelContext), AppError> {
        let mut connection = self.db.acquire().await?;
        let message = load_message(&mut connection, message_id, false)
            .await?
            .ok_or_else(message_not_found)?;
        drop(connection);
        let context = self
            .readable_channel(viewer, message.channel_id)
            .await
            .map_err(|error| match error {
                AppError::NotFound(_) => message_not_found(),
                other => other,
            })?;
        Ok((message, context))
    }

    /// Online members among `members`, or `None` when presence is unknown.
    async fn online_members(
        &self,
        workspace_id: Uuid,
        members: &[String],
    ) -> Option<HashSet<String>> {
        let now = Utc::now();
        match self
            .runtime
            .presence
            .live_states(self.redis, workspace_id, members, now.timestamp_millis())
            .await
        {
            Ok(states) => Some(
                states
                    .into_iter()
                    .filter(|(_, live)| {
                        live.has_session
                            && live.last_active_ms.is_some_and(|active| {
                                active
                                    >= now.timestamp_millis()
                                        - super::presence::ACTIVE_WINDOW.as_millis() as i64
                            })
                    })
                    .map(|(user, _)| user)
                    .collect(),
            ),
            Err(error) => {
                tracing::warn!(%error, "presence unknown: <!here> counts like <!channel>");
                None
            }
        }
    }

    /// Sends a message or a thread reply. Retrying with the same
    /// `client_message_id` returns the first message (no duplicate, no
    /// second notification).
    pub async fn send_message(
        &self,
        viewer: &Viewer,
        input: SendMessage,
    ) -> Result<MessageRow, AppError> {
        validate_body(&input.body, input.attachment_ids.len())?;
        let is_reply = input.thread_root_id.is_some();
        if input.also_send_to_channel && !is_reply {
            return Err(AppError::BadRequest(
                "alsoSendToChannel only applies to thread replies.".into(),
            ));
        }
        let author_is_bot = is_bot_user(&viewer.user_id);
        let metadata = if author_is_bot {
            bot_metadata(input.metadata.clone())?
        } else {
            json!({})
        };
        let context = self
            .postable_channel(viewer, input.channel_id, is_reply)
            .await?;
        let workspace_id = context.channel.workspace_id;
        let limit = if author_is_bot {
            BOT_MESSAGES_PER_WINDOW
        } else {
            MESSAGES_PER_WINDOW
        };
        self.runtime
            .limiter
            .hit(
                self.redis,
                &format!("send:{}:{}", input.channel_id, viewer.user_id),
                limit,
                MESSAGE_WINDOW,
            )
            .await?;
        let parsed = parse_mentions(&input.body);
        if parsed.is_broadcast()
            && !context.channel.kind.is_direct()
            && !self
                .allows_in_channel(viewer, &context.channel, CHANNEL_MENTION_ALL)
                .await?
        {
            return Err(validation(
                "MENTION_ALL_FORBIDDEN",
                "You cannot notify the whole channel here: remove <!channel> / <!here>.",
            ));
        }
        let members = self.member_ids(input.channel_id).await?;
        let online = if parsed.here {
            self.online_members(workspace_id, &members).await
        } else {
            Some(HashSet::new())
        };

        let mut tx = self.db.begin().await?;
        let channel = lock_channel(&mut tx, input.channel_id).await?;
        let existing: Option<MessageRow> = sqlx::query_as(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m
              WHERE m.channel_id = $1 AND m.author_id = $2 AND m.client_message_id = $3"
        ))
        .bind(channel.id)
        .bind(&viewer.user_id)
        .bind(input.client_message_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(existing) = existing {
            tx.commit().await?;
            return Ok(existing);
        }

        let root = match input.thread_root_id {
            None => None,
            Some(root_id) => {
                let root = load_message(&mut tx, root_id, true).await?;
                let valid = root.as_ref().is_some_and(|root| {
                    root.channel_id == channel.id
                        && root.thread_root_id.is_none()
                        && (root.deleted_at.is_none() || root.reply_count > 0)
                });
                if !valid {
                    return Err(validation(
                        "INVALID_THREAD_ROOT",
                        "Replies go under a root message of the same channel that still exists.",
                    ));
                }
                root
            }
        };

        // Attachments: ready, uploaded by the author, in this workspace, not used yet.
        let attachments: Vec<AttachmentRow> = if input.attachment_ids.is_empty() {
            Vec::new()
        } else {
            sqlx::query_as(&format!(
                "SELECT {ATTACHMENT_COLUMNS} FROM attachments a WHERE a.id = ANY($1) FOR UPDATE"
            ))
            .bind(&input.attachment_ids)
            .fetch_all(&mut *tx)
            .await?
        };
        for id in &input.attachment_ids {
            let Some(attachment) = attachments.iter().find(|a| a.id == *id) else {
                return Err(validation(
                    "ATTACHMENT_NOT_OWNED",
                    "Attach only files you uploaded.",
                ));
            };
            if attachment.workspace_id != workspace_id
                || attachment.uploader_id.as_deref() != Some(viewer.user_id.as_str())
            {
                return Err(validation(
                    "ATTACHMENT_NOT_OWNED",
                    "Attach only files you uploaded.",
                ));
            }
            if attachment.status != AttachmentStatus::Ready {
                return Err(validation(
                    "ATTACHMENT_NOT_READY",
                    "Wait until every file has finished uploading.",
                ));
            }
        }
        let in_use: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM message_attachments WHERE attachment_id = ANY($1)",
        )
        .bind(&input.attachment_ids)
        .fetch_one(&mut *tx)
        .await?;
        if in_use > 0 {
            return Err(validation(
                "ATTACHMENT_IN_USE",
                "A file can be attached to one message only.",
            ));
        }

        // Bot loop guard: count bot messages in the thread.
        let mut metadata = metadata;
        let mut bot_hops = 0;
        if author_is_bot {
            bot_hops = 1;
            if let Some(root) = &root {
                let earlier: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM messages WHERE thread_root_id = $1 AND kind = 'bot'",
                )
                .bind(root.id)
                .fetch_one(&mut *tx)
                .await?;
                bot_hops += earlier + i64::from(root.kind == MessageKind::Bot);
            }
            metadata["botHops"] = json!(bot_hops);
        }

        let seq = allocate_seq(&mut tx, channel.id).await?;
        let message: MessageRow = sqlx::query_as(&format!(
            "INSERT INTO messages AS m (workspace_id, channel_id, seq, thread_root_id, author_id, kind,
                                        body, metadata, client_message_id, also_sent_to_channel, has_attachments)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
             RETURNING {MESSAGE_COLUMNS}"
        ))
        .bind(workspace_id)
        .bind(channel.id)
        .bind(seq)
        .bind(input.thread_root_id)
        .bind(&viewer.user_id)
        .bind(if author_is_bot { MessageKind::Bot } else { MessageKind::User })
        .bind(&input.body)
        .bind(&metadata)
        .bind(input.client_message_id)
        .bind(input.also_send_to_channel)
        .bind(!input.attachment_ids.is_empty())
        .fetch_one(&mut *tx)
        .await?;
        for (position, attachment_id) in input.attachment_ids.iter().enumerate() {
            sqlx::query(
                "INSERT INTO message_attachments (workspace_id, message_id, attachment_id, position)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(workspace_id)
            .bind(message.id)
            .bind(attachment_id)
            .bind(position as i16)
            .execute(&mut *tx)
            .await?;
        }

        // Mentions and counters.
        let expanded = expand_mentions(
            &parsed,
            &MentionContext {
                author_id: &viewer.user_id,
                channel_kind: channel.kind,
                members: &members,
                online: online.as_ref(),
                group_members: &HashMap::new(),
            },
        );
        let mentioned: Vec<String> = expanded.iter().map(|(user, _)| user.clone()).collect();
        store_mentions(&mut tx, &message, &expanded).await?;
        shift_mention_counters(&mut tx, &message, &mentioned, 1).await?;
        if message.is_in_timeline() {
            // The author has read up to their own message, which is the
            // newest one: nothing before it is unread any more.
            sqlx::query(
                "UPDATE channel_members
                    SET last_read_seq = greatest(last_read_seq, $3), last_read_at = now(),
                        mention_count = 0
                  WHERE channel_id = $1 AND user_id = $2",
            )
            .bind(channel.id)
            .bind(&viewer.user_id)
            .bind(seq)
            .execute(&mut *tx)
            .await?;
        }
        if channel.kind.is_direct() {
            // A new message reopens hidden DMs for everyone.
            sqlx::query("UPDATE channel_members SET hidden_at = NULL WHERE channel_id = $1 AND hidden_at IS NOT NULL")
                .bind(channel.id)
                .execute(&mut *tx)
                .await?;
        }

        let mut published = Vec::new();
        let created = events::record(
            &mut tx,
            workspace_id,
            events::MESSAGE_CREATED,
            json!({
                "channelId": channel.id,
                "channelKind": channel.kind,
                "messageId": message.id,
                "seq": seq,
                "threadRootId": message.thread_root_id,
                "alsoSentToChannel": message.also_sent_to_channel,
                "authorId": viewer.user_id,
                "kind": message.kind,
                "mentionedUserIds": mentioned,
            }),
        )
        .await?;
        let created_id = created.id;
        published.push(created);

        let mut followers: Vec<String> = Vec::new();
        if let Some(root) = &root {
            let root_after: MessageRow = sqlx::query_as(&format!(
                "UPDATE messages m SET reply_count = reply_count + 1, last_reply_at = now(), last_reply_seq = $2
                  WHERE m.id = $1 RETURNING {MESSAGE_COLUMNS}"
            ))
            .bind(root.id)
            .bind(seq)
            .fetch_one(&mut *tx)
            .await?;
            if let Some(root_author) = &root.author_id {
                sqlx::query(
                    "INSERT INTO thread_followers (workspace_id, root_message_id, user_id, reason)
                     SELECT $1, $2, $3, 'author' WHERE EXISTS (SELECT 1 FROM users WHERE id = $3)
                     ON CONFLICT (root_message_id, user_id) DO NOTHING",
                )
                .bind(workspace_id)
                .bind(root.id)
                .bind(root_author)
                .execute(&mut *tx)
                .await?;
            }
            sqlx::query(
                "INSERT INTO thread_followers (workspace_id, root_message_id, user_id, reason, last_read_seq)
                 VALUES ($1, $2, $3, 'replied', $4)
                 ON CONFLICT (root_message_id, user_id) DO UPDATE
                    SET following = true,
                        last_read_seq = greatest(thread_followers.last_read_seq, EXCLUDED.last_read_seq)",
            )
            .bind(workspace_id)
            .bind(root.id)
            .bind(&viewer.user_id)
            .bind(seq)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO thread_followers (workspace_id, root_message_id, user_id, reason)
                 SELECT $1, $2, u, 'mentioned' FROM unnest($3::text[]) AS u
                 ON CONFLICT (root_message_id, user_id) DO UPDATE SET following = true",
            )
            .bind(workspace_id)
            .bind(root.id)
            .bind(&mentioned)
            .execute(&mut *tx)
            .await?;
            followers = sqlx::query_scalar(
                "UPDATE thread_followers SET last_reply_seq = $2, last_reply_at = now()
                  WHERE root_message_id = $1 RETURNING user_id",
            )
            .bind(root.id)
            .bind(seq)
            .fetch_all(&mut *tx)
            .await?;
            published.push(
                events::record(
                    &mut tx,
                    workspace_id,
                    events::THREAD_REPLIED,
                    json!({
                        "channelId": channel.id,
                        "rootId": root.id,
                        "messageId": message.id,
                        "seq": seq,
                        "replyCount": root_after.reply_count,
                        "authorId": viewer.user_id,
                    }),
                )
                .await?,
            );
        }

        bots::enqueue_message_deliveries(
            &mut tx,
            &channel,
            &message,
            &parsed.users,
            bot_hops,
            events::MESSAGE_CREATED,
            created_id,
        )
        .await?;
        tx.commit().await?;
        self.publish(published).await;

        // Notifications, after commit and never failing the send.
        let mut candidates: Vec<(String, ChatNotificationKind)> = Vec::new();
        for (user_id, reason) in &expanded {
            let kind = if *reason == MentionReason::Dm {
                ChatNotificationKind::DirectMessage
            } else {
                ChatNotificationKind::Mentioned
            };
            candidates.push((user_id.clone(), kind));
        }
        let notified: HashSet<String> = candidates.iter().map(|(u, _)| u.clone()).collect();
        for follower in followers {
            if follower != viewer.user_id && !notified.contains(&follower) {
                candidates.push((follower, ChatNotificationKind::ThreadReply));
            }
        }
        if let Err(error) = self.notify(&channel, &message, candidates).await {
            tracing::warn!(%error, message_id = %message.id, "chat notifications failed");
        }
        Ok(message)
    }

    /// Applies preferences and hands notifications to the notifier (the
    /// shared inbox by default).
    async fn notify(
        &self,
        channel: &ChannelRow,
        message: &MessageRow,
        candidates: Vec<(String, ChatNotificationKind)>,
    ) -> Result<(), AppError> {
        if candidates.is_empty() {
            return Ok(());
        }
        let user_ids: Vec<String> = candidates.iter().map(|(u, _)| u.clone()).collect();
        let rows: Vec<(String, NotifyLevel, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT user_id, notify_level, muted_until FROM channel_members
              WHERE channel_id = $1 AND user_id = ANY($2)",
        )
        .bind(channel.id)
        .bind(&user_ids)
        .fetch_all(self.db)
        .await?;
        let preferences: HashMap<String, (NotifyLevel, Option<DateTime<Utc>>)> = rows
            .into_iter()
            .map(|(user, level, muted)| (user, (level, muted)))
            .collect();
        let dnd: Vec<String> = sqlx::query_scalar(
            "SELECT user_id FROM user_statuses
              WHERE workspace_id = $1 AND user_id = ANY($2) AND manual_status = 'dnd'
                AND (dnd_until IS NULL OR dnd_until > now())",
        )
        .bind(channel.workspace_id)
        .bind(&user_ids)
        .fetch_all(self.db)
        .await?;
        let dnd: HashSet<String> = dnd.into_iter().collect();
        let notifications = filter_notifications(candidates, &preferences, &dnd, Utc::now())
            .into_iter()
            .map(|(recipient_id, kind, silent)| ChatNotification {
                kind,
                workspace_id: channel.workspace_id,
                recipient_id,
                actor_id: message.author_id.clone(),
                channel_id: channel.id,
                message_id: message.id,
                group_key: match kind {
                    ChatNotificationKind::DirectMessage => Some(format!("channel:{}", channel.id)),
                    ChatNotificationKind::ThreadReply => {
                        message.thread_root_id.map(|root| format!("thread:{root}"))
                    }
                    ChatNotificationKind::Mentioned => None,
                },
                silent,
                excerpt: excerpt(&message.body, NOTIFICATION_EXCERPT_CHARS),
                channel_name: channel.name.clone(),
            })
            .collect();
        self.runtime
            .notifier
            .notify(self.db, self.events, notifications)
            .await
    }

    /// Edits the viewer's own message. The previous body goes to the
    /// revisions; only newly mentioned people are notified.
    pub async fn edit_message(
        &self,
        viewer: &Viewer,
        message_id: Uuid,
        body: &str,
    ) -> Result<MessageRow, AppError> {
        let (message, context) = self.readable_message(viewer, message_id).await?;
        if message.author_id.as_deref() != Some(viewer.user_id.as_str())
            || message.kind == MessageKind::System
        {
            return Err(validation(
                "NOT_AUTHOR",
                "You can only edit your own messages.",
            ));
        }
        if message.is_deleted() {
            return Err(validation("MESSAGE_DELETED", "This message was deleted."));
        }
        if context.channel.is_archived() {
            return Err(validation("ARCHIVED", "This channel is archived."));
        }
        let attachment_count = usize::from(message.has_attachments);
        validate_body(body, attachment_count)?;
        if body == message.body {
            return Ok(message);
        }
        let parsed = parse_mentions(body);
        let was_broadcast = parse_mentions(&message.body).is_broadcast();
        if parsed.is_broadcast()
            && !was_broadcast
            && !context.channel.kind.is_direct()
            && !self
                .allows_in_channel(viewer, &context.channel, CHANNEL_MENTION_ALL)
                .await?
        {
            return Err(validation(
                "MENTION_ALL_FORBIDDEN",
                "You cannot notify the whole channel here: remove <!channel> / <!here>.",
            ));
        }
        let members = self.member_ids(message.channel_id).await?;
        let online = if parsed.here {
            self.online_members(context.channel.workspace_id, &members)
                .await
        } else {
            Some(HashSet::new())
        };
        let expanded = expand_mentions(
            &parsed,
            &MentionContext {
                author_id: &viewer.user_id,
                channel_kind: context.channel.kind,
                members: &members,
                online: online.as_ref(),
                group_members: &HashMap::new(),
            },
        );

        let mut tx = self.db.begin().await?;
        let current = load_message(&mut tx, message_id, true)
            .await?
            .ok_or_else(message_not_found)?;
        if current.is_deleted() {
            return Err(validation("MESSAGE_DELETED", "This message was deleted."));
        }
        sqlx::query(
            "INSERT INTO message_revisions (message_id, body, edited_by) VALUES ($1, $2, $3)",
        )
        .bind(message_id)
        .bind(&current.body)
        .bind(&viewer.user_id)
        .execute(&mut *tx)
        .await?;
        let updated: MessageRow = sqlx::query_as(&format!(
            "UPDATE messages m SET body = $2, edited_at = now() WHERE m.id = $1 RETURNING {MESSAGE_COLUMNS}"
        ))
        .bind(message_id)
        .bind(body)
        .fetch_one(&mut *tx)
        .await?;
        let (added, removed) = store_mentions(&mut tx, &updated, &expanded).await?;
        shift_mention_counters(&mut tx, &updated, &added, 1).await?;
        shift_mention_counters(&mut tx, &updated, &removed, -1).await?;
        let event = events::record(
            &mut tx,
            updated.workspace_id,
            events::MESSAGE_EDITED,
            json!({
                "channelId": updated.channel_id,
                "messageId": updated.id,
                "seq": updated.seq,
                "addedMentionIds": added,
                "editedBy": viewer.user_id,
            }),
        )
        .await?;
        let direct_added: Vec<String> = parsed
            .users
            .iter()
            .filter(|user| added.contains(user))
            .cloned()
            .collect();
        bots::enqueue_message_deliveries(
            &mut tx,
            &context.channel,
            &updated,
            &direct_added,
            0,
            events::MESSAGE_EDITED,
            event.id,
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        let candidates = expanded
            .iter()
            .filter(|(user, _)| added.contains(user))
            .map(|(user, _)| (user.clone(), ChatNotificationKind::Mentioned))
            .collect();
        if let Err(error) = self.notify(&context.channel, &updated, candidates).await {
            tracing::warn!(%error, "chat notifications failed");
        }
        Ok(updated)
    }

    /// Soft-deletes a message (its author, or `message:moderate`). The body
    /// is hidden from then on, reactions and attachments too; a root with
    /// replies stays as a tombstone.
    pub async fn delete_message(
        &self,
        viewer: &Viewer,
        message_id: Uuid,
    ) -> Result<Uuid, AppError> {
        let (message, context) = self.readable_message(viewer, message_id).await?;
        let is_author = message.author_id.as_deref() == Some(viewer.user_id.as_str());
        if !is_author {
            self.require_in_channel(viewer, &context.channel, MESSAGE_MODERATE)
                .await?;
        }
        if message.is_deleted() {
            return Ok(message_id);
        }
        let mut tx = self.db.begin().await?;
        let current = load_message(&mut tx, message_id, true)
            .await?
            .ok_or_else(message_not_found)?;
        if current.is_deleted() {
            tx.commit().await?;
            return Ok(message_id);
        }
        sqlx::query("UPDATE messages SET deleted_at = now(), deleted_by = $2 WHERE id = $1")
            .bind(message_id)
            .bind(&viewer.user_id)
            .execute(&mut *tx)
            .await?;
        let mentioned: Vec<String> =
            sqlx::query_scalar("SELECT user_id FROM message_mentions WHERE message_id = $1")
                .bind(message_id)
                .fetch_all(&mut *tx)
                .await?;
        shift_mention_counters(&mut tx, &current, &mentioned, -1).await?;
        sqlx::query(
            "UPDATE attachments SET status = 'deleted', deleted_at = now()
              WHERE id IN (SELECT attachment_id FROM message_attachments WHERE message_id = $1)",
        )
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
        if let Some(root_id) = current.thread_root_id {
            sqlx::query(
                "UPDATE messages SET reply_count = greatest(reply_count - 1, 0) WHERE id = $1",
            )
            .bind(root_id)
            .execute(&mut *tx)
            .await?;
        }
        let event = events::record(
            &mut tx,
            current.workspace_id,
            events::MESSAGE_DELETED,
            json!({
                "channelId": current.channel_id,
                "messageId": message_id,
                "seq": current.seq,
                "threadRootId": current.thread_root_id,
                "deletedBy": viewer.user_id,
            }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(message_id)
    }

    /// Adds the viewer's reaction, or removes it when already there.
    pub async fn toggle_reaction(
        &self,
        viewer: &Viewer,
        message_id: Uuid,
        emoji: &str,
    ) -> Result<MessageRow, AppError> {
        let emoji = normalize_emoji(emoji)?;
        let (message, context) = self.readable_message(viewer, message_id).await?;
        if !context.is_member() {
            return Err(validation("NOT_A_MEMBER", "Join this channel to react."));
        }
        if context.channel.is_archived() {
            return Err(validation("ARCHIVED", "This channel is archived."));
        }
        self.require_in_channel(viewer, &context.channel, CHANNEL_POST)
            .await?;
        if message.is_deleted() {
            return Err(validation("MESSAGE_DELETED", "This message was deleted."));
        }
        let mut tx = self.db.begin().await?;
        let current = load_message(&mut tx, message_id, true)
            .await?
            .ok_or_else(message_not_found)?;
        let removed = sqlx::query(
            "DELETE FROM message_reactions WHERE message_id = $1 AND user_id = $2 AND emoji = $3",
        )
        .bind(message_id)
        .bind(&viewer.user_id)
        .bind(&emoji)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        if !removed {
            let (distinct, has_emoji): (i64, bool) = sqlx::query_as(
                "SELECT count(DISTINCT emoji), coalesce(bool_or(emoji = $2), false)
                   FROM message_reactions WHERE message_id = $1",
            )
            .bind(message_id)
            .bind(&emoji)
            .fetch_one(&mut *tx)
            .await?;
            if !has_emoji && distinct >= MAX_DISTINCT_REACTIONS {
                return Err(validation(
                    "TOO_MANY_REACTIONS",
                    "This message already has 50 different reactions.",
                ));
            }
            sqlx::query(
                "INSERT INTO message_reactions (message_id, user_id, emoji) VALUES ($1, $2, $3)",
            )
            .bind(message_id)
            .bind(&viewer.user_id)
            .bind(&emoji)
            .execute(&mut *tx)
            .await?;
        }
        let event = events::record(
            &mut tx,
            current.workspace_id,
            events::REACTION_CHANGED,
            json!({
                "channelId": current.channel_id,
                "messageId": message_id,
                "emoji": emoji,
                "userId": viewer.user_id,
                "added": !removed,
            }),
        )
        .await?;
        bots::enqueue_message_deliveries(
            &mut tx,
            &context.channel,
            &current,
            &[],
            0,
            events::REACTION_CHANGED,
            event.id,
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(current)
    }

    /// Pins or unpins a message (`message:pin`, members only).
    pub async fn pin_message(
        &self,
        viewer: &Viewer,
        message_id: Uuid,
        pinned: bool,
    ) -> Result<MessageRow, AppError> {
        let (message, context) = self.readable_message(viewer, message_id).await?;
        if !context.is_member() {
            return Err(validation(
                "NOT_A_MEMBER",
                "Join this channel to pin messages.",
            ));
        }
        self.require_in_channel(viewer, &context.channel, MESSAGE_PIN)
            .await?;
        if message.is_deleted() {
            return Err(validation("MESSAGE_DELETED", "This message was deleted."));
        }
        if message.pinned_at.is_some() == pinned {
            return Ok(message);
        }
        let mut tx = self.db.begin().await?;
        let updated: MessageRow = sqlx::query_as(&format!(
            "UPDATE messages m
                SET pinned_at = CASE WHEN $2 THEN now() END,
                    pinned_by = CASE WHEN $2 THEN $3 END
              WHERE m.id = $1 RETURNING {MESSAGE_COLUMNS}"
        ))
        .bind(message_id)
        .bind(pinned)
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await?;
        let event = events::record(
            &mut tx,
            updated.workspace_id,
            if pinned {
                events::MESSAGE_PINNED
            } else {
                events::MESSAGE_UNPINNED
            },
            json!({
                "channelId": updated.channel_id,
                "messageId": message_id,
                "seq": updated.seq,
                "by": viewer.user_id,
            }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(updated)
    }

    /// Follows or unfollows a thread.
    pub async fn follow_thread(
        &self,
        viewer: &Viewer,
        root_id: Uuid,
        following: bool,
    ) -> Result<ThreadFollowRow, AppError> {
        let (root, _) = self.readable_message(viewer, root_id).await?;
        if root.thread_root_id.is_some() {
            return Err(validation(
                "INVALID_THREAD_ROOT",
                "Follow the thread's root message.",
            ));
        }
        Ok(sqlx::query_as(
            "INSERT INTO thread_followers (workspace_id, root_message_id, user_id, reason, following,
                                           last_read_seq, last_reply_seq, last_reply_at)
             VALUES ($1, $2, $3, 'manual', $4, coalesce($5, 0), coalesce($5, 0), $6)
             ON CONFLICT (root_message_id, user_id) DO UPDATE SET following = EXCLUDED.following
             RETURNING root_message_id, following, last_read_seq, last_reply_seq, last_reply_at",
        )
        .bind(root.workspace_id)
        .bind(root_id)
        .bind(&viewer.user_id)
        .bind(following)
        .bind(root.last_reply_seq)
        .bind(root.last_reply_at)
        .fetch_one(self.db)
        .await?)
    }

    /// The viewer's follow state on a thread root, if any.
    pub async fn thread_follow(
        &self,
        viewer: &Viewer,
        root_id: Uuid,
    ) -> Result<Option<ThreadFollowRow>, AppError> {
        Ok(sqlx::query_as(
            "SELECT root_message_id, following, last_read_seq, last_reply_seq, last_reply_at
               FROM thread_followers WHERE root_message_id = $1 AND user_id = $2",
        )
        .bind(root_id)
        .bind(&viewer.user_id)
        .fetch_optional(self.db)
        .await?)
    }

    /// Replies after `after_seq` not written by the viewer.
    pub async fn unread_replies(
        &self,
        viewer: &Viewer,
        root_id: Uuid,
        after_seq: i64,
    ) -> Result<i64, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM messages
              WHERE thread_root_id = $1 AND seq > $2 AND deleted_at IS NULL
                AND author_id IS DISTINCT FROM $3",
        )
        .bind(root_id)
        .bind(after_seq)
        .bind(&viewer.user_id)
        .fetch_one(self.db)
        .await?)
    }

    /// The channel timeline (roots and replies also sent to the channel;
    /// deleted roots only while they have replies).
    pub async fn timeline(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        query: HistoryQuery,
    ) -> Result<HistoryPage, AppError> {
        self.readable_channel(viewer, channel_id).await?;
        self.history(
            "m.channel_id = $1 AND (m.thread_root_id IS NULL OR m.also_sent_to_channel)
             AND (m.deleted_at IS NULL OR m.reply_count > 0)",
            channel_id,
            query,
        )
        .await
    }

    /// Replies of a thread, oldest first.
    pub async fn thread_replies(
        &self,
        viewer: &Viewer,
        root_id: Uuid,
        query: HistoryQuery,
    ) -> Result<HistoryPage, AppError> {
        let (root, _) = self.readable_message(viewer, root_id).await?;
        if root.thread_root_id.is_some() {
            return Err(validation(
                "INVALID_THREAD_ROOT",
                "This message is a reply, not a thread root.",
            ));
        }
        self.history(
            "m.thread_root_id = $1 AND m.deleted_at IS NULL",
            root_id,
            query,
        )
        .await
    }

    /// Keyset pagination over `seq` for a filter whose only parameter is $1.
    async fn history(
        &self,
        filter: &str,
        id: Uuid,
        query: HistoryQuery,
    ) -> Result<HistoryPage, AppError> {
        let desc_sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m WHERE {filter} AND m.seq < $2
              ORDER BY m.seq DESC LIMIT $3"
        );
        let asc_sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m WHERE {filter} AND m.seq > $2
              ORDER BY m.seq ASC LIMIT $3"
        );
        let exists_sql =
            format!("SELECT EXISTS (SELECT 1 FROM messages m WHERE {filter} AND m.seq <= $2)");
        let fetch_desc = |below: i64, limit: i64| self.fetch_messages(&desc_sql, id, below, limit);
        let fetch_asc = |above: i64, limit: i64| self.fetch_messages(&asc_sql, id, above, limit);
        let exists_below = |seq: i64| {
            sqlx::query_scalar::<_, bool>(&exists_sql)
                .bind(id)
                .bind(seq)
                .fetch_one(self.db)
        };

        if let Some(around) = query.around_seq {
            let half = super::page_size(query.last.or(query.first)) / 2 + 1;
            let mut older = fetch_desc(around + 1, half + 1).await?;
            let has_previous = older.len() as i64 > half;
            older.truncate(half as usize);
            older.reverse();
            let mut newer = fetch_asc(around, half + 1).await?;
            let has_next = newer.len() as i64 > half;
            newer.truncate(half as usize);
            older.extend(newer);
            return Ok(HistoryPage {
                messages: older,
                has_previous,
                has_next,
            });
        }
        let forward = query.after_seq.or(query.after);
        if forward.is_some()
            || (query.first.is_some() && query.last.is_none() && query.before.is_none())
        {
            let start = forward.unwrap_or(0);
            let limit = super::page_size(query.first);
            let mut rows = fetch_asc(start, limit + 1).await?;
            let has_next = rows.len() as i64 > limit;
            rows.truncate(limit as usize);
            let has_previous = start > 0 && exists_below(start).await?;
            return Ok(HistoryPage {
                messages: rows,
                has_previous,
                has_next,
            });
        }
        let below = query.before.unwrap_or(i64::MAX);
        let limit = super::page_size(query.last);
        let mut rows = fetch_desc(below, limit + 1).await?;
        let has_previous = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        rows.reverse();
        Ok(HistoryPage {
            messages: rows,
            has_previous,
            has_next: query.before.is_some(),
        })
    }

    /// Runs a history query with parameters ($1 id, $2 seq bound, $3 limit).
    async fn fetch_messages(
        &self,
        sql: &str,
        id: Uuid,
        bound: i64,
        limit: i64,
    ) -> Result<Vec<MessageRow>, AppError> {
        Ok(sqlx::query_as(sql)
            .bind(id)
            .bind(bound)
            .bind(limit)
            .fetch_all(self.db)
            .await?)
    }

    /// Previous bodies of a message, oldest first: for its author and
    /// holders of `message:moderate`; empty for everyone else.
    pub async fn revisions(
        &self,
        viewer: &Viewer,
        message: &MessageRow,
    ) -> Result<Vec<RevisionRow>, AppError> {
        if message.edited_at.is_none() {
            return Ok(Vec::new());
        }
        let is_author = message.author_id.as_deref() == Some(viewer.user_id.as_str());
        if !is_author {
            // Moderation is granted per channel (channel admins, workspace
            // admins on channels that are not private).
            let Some(channel) = self.find_channel(message.channel_id).await? else {
                return Ok(Vec::new());
            };
            if !self
                .allows_in_channel(viewer, &channel, MESSAGE_MODERATE)
                .await?
            {
                return Ok(Vec::new());
            }
        }
        Ok(sqlx::query_as(
            "SELECT body, edited_by, edited_at FROM message_revisions
              WHERE message_id = $1 ORDER BY edited_at, id",
        )
        .bind(message.id)
        .fetch_all(self.db)
        .await?)
    }

    /// Reactions of a message grouped by emoji, in order of first use.
    pub async fn reaction_groups(
        &self,
        viewer: &Viewer,
        message_id: Uuid,
    ) -> Result<Vec<ReactionGroupRow>, AppError> {
        Ok(sqlx::query_as(
            "SELECT emoji, count(*) AS count, bool_or(user_id = $2) AS reacted_by_viewer,
                    (array_agg(user_id ORDER BY created_at))[1:20] AS user_ids
               FROM message_reactions WHERE message_id = $1
              GROUP BY emoji ORDER BY min(created_at)",
        )
        .bind(message_id)
        .bind(&viewer.user_id)
        .fetch_all(self.db)
        .await?)
    }

    /// People who reacted with one emoji, by user id after `after_user_id`.
    pub async fn reaction_users(
        &self,
        viewer: &Viewer,
        message_id: Uuid,
        emoji: &str,
        after_user_id: Option<&str>,
        limit: i64,
    ) -> Result<(Vec<UserSummary>, bool), AppError> {
        let (message, _) = self.readable_message(viewer, message_id).await?;
        if message.is_deleted() {
            return Ok((Vec::new(), false));
        }
        let emoji = normalize_emoji(emoji)?;
        let mut users: Vec<UserSummary> = sqlx::query_as(&format!(
            "SELECT {USER_COLUMNS} FROM message_reactions r JOIN users u ON u.id = r.user_id
              WHERE r.message_id = $1 AND r.emoji = $2 AND ($3::text IS NULL OR r.user_id > $3)
              ORDER BY r.user_id LIMIT $4"
        ))
        .bind(message_id)
        .bind(&emoji)
        .bind(after_user_id)
        .bind(limit + 1)
        .fetch_all(self.db)
        .await?;
        let has_next = users.len() as i64 > limit;
        users.truncate(limit as usize);
        Ok((users, has_next))
    }

    /// Up to five most recent distinct repliers of a thread.
    pub async fn reply_participants(&self, root_id: Uuid) -> Result<Vec<UserSummary>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {USER_COLUMNS} FROM users u JOIN (
                 SELECT author_id, max(seq) AS last_seq FROM messages
                  WHERE thread_root_id = $1 AND deleted_at IS NULL AND author_id IS NOT NULL
                  GROUP BY author_id ORDER BY max(seq) DESC LIMIT 5
             ) recent ON recent.author_id = u.id
             ORDER BY recent.last_seq DESC"
        ))
        .bind(root_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Pinned messages of a conversation, most recently pinned first.
    pub async fn pinned_messages(&self, channel_id: Uuid) -> Result<Vec<MessageRow>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m
              WHERE m.channel_id = $1 AND m.pinned_at IS NOT NULL AND m.deleted_at IS NULL
              ORDER BY m.pinned_at DESC LIMIT 100"
        ))
        .bind(channel_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Attachments of a message, in their position order.
    pub async fn message_attachments(
        &self,
        message_id: Uuid,
    ) -> Result<Vec<AttachmentRow>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {ATTACHMENT_COLUMNS} FROM message_attachments ma
               JOIN attachments a ON a.id = ma.attachment_id
              WHERE ma.message_id = $1 ORDER BY ma.position"
        ))
        .bind(message_id)
        .fetch_all(self.db)
        .await?)
    }

    /// A message by id without access check (subscriptions re-check the
    /// channel themselves).
    pub async fn message_by_id(&self, message_id: Uuid) -> Result<Option<MessageRow>, AppError> {
        let mut connection = self.db.acquire().await?;
        load_message(&mut connection, message_id, false).await
    }

    /// Display name of a conversation for the viewer: the channel name, or
    /// the other participants' names for DMs ("Ana, Ben").
    pub async fn conversation_name(
        &self,
        viewer: &Viewer,
        channel: &ChannelRow,
    ) -> Result<String, AppError> {
        if let Some(name) = &channel.name {
            return Ok(name.clone());
        }
        let others: Vec<String> = channel
            .dm_participants()
            .into_iter()
            .filter(|id| *id != viewer.user_id)
            .collect();
        if others.is_empty() {
            return Ok(viewer.display_name.clone());
        }
        let users = self.users(&others).await?;
        let mut names: Vec<String> = users
            .iter()
            .map(|u| {
                crate::auth::display_name_for(u.display_name.as_deref(), u.email.as_deref(), &u.id)
            })
            .collect();
        names.sort();
        Ok(names.join(", "))
    }
}

/// Kinds where every message from others counts as a mention.
pub fn every_message_is_a_mention(kind: ChannelKind) -> bool {
    kind.is_direct()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_respect_level_mute_and_dnd() {
        let now = Utc::now();
        let preferences = HashMap::from([
            ("all".to_string(), (NotifyLevel::All, None)),
            ("none".to_string(), (NotifyLevel::Nothing, None)),
            (
                "muted".to_string(),
                (NotifyLevel::All, Some(now + Duration::hours(1))),
            ),
            (
                "mute_over".to_string(),
                (NotifyLevel::Mentions, Some(now - Duration::hours(1))),
            ),
            ("dnd".to_string(), (NotifyLevel::All, None)),
        ]);
        let dnd: HashSet<String> = ["dnd".to_string()].into();
        let candidates = ["all", "none", "muted", "mute_over", "dnd", "left_channel"]
            .iter()
            .map(|u| (u.to_string(), ChatNotificationKind::Mentioned))
            .collect();
        let kept = filter_notifications(candidates, &preferences, &dnd, now);
        assert_eq!(
            kept,
            vec![
                ("all".to_string(), ChatNotificationKind::Mentioned, false),
                (
                    "mute_over".to_string(),
                    ChatNotificationKind::Mentioned,
                    false
                ),
                ("dnd".to_string(), ChatNotificationKind::Mentioned, true),
            ]
        );
    }

    #[test]
    fn bot_metadata_keeps_valid_blocks_only() {
        let metadata = bot_metadata(Some(json!({
            "blocks": [{ "type": "section", "text": "Deployed", "extra": 1 }, { "type": "divider" }],
            "other": true
        })))
        .unwrap();
        assert_eq!(
            metadata,
            json!({ "blocks": [{ "type": "section", "text": "Deployed" }, { "type": "divider", "text": "" }] })
        );
        assert!(bot_metadata(Some(json!({ "blocks": [{ "type": "button" }] }))).is_err());
        assert_eq!(bot_metadata(None).unwrap(), json!({}));
        assert!(is_bot_user("bot_123") && !is_bot_user("user-1"));
        assert!(every_message_is_a_mention(ChannelKind::Dm));
    }
}
