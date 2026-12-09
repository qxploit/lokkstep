//! Read state: how far each member has read each conversation and thread,
//! the unread and mention counters, and the Threads view.
//!
//! - `channel_members.last_read_seq` only moves forward through
//!   [`ChatService::mark_channel_read`]; [`ChatService::mark_channel_unread`]
//!   is the one way back.
//! - `mention_count` is a counter maintained on send, edit and delete; after
//!   any move of the read position it is recomputed from `message_mentions`
//!   for the still-unread range (or reset to 0 when everything is read).
//! - Unread counts are computed on demand, capped at 100 ("99+").
//! - Every change is published to the reader's other devices as the
//!   ephemeral `chat.read_state.changed` event (not stored: high volume).

use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;

use super::{
    ChatService,
    access::ChannelContext,
    events,
    model::{
        CHANNEL_COLUMNS, ChannelRow, MEMBER_COLUMNS, MESSAGE_COLUMNS, MemberRow, MessageRow,
        ThreadFollowRow,
    },
    permissions::ChatPermission,
    rules::{UNREAD_COUNT_CAP, read_seq_after_mark_read, read_seq_after_mark_unread},
};
use crate::{AppError, auth::Viewer};

/// One entry of the Threads view.
#[derive(Debug, Clone)]
pub struct ThreadEntry {
    pub follow: ThreadFollowRow,
    pub root: MessageRow,
    pub channel: ChannelRow,
}

fn not_a_member() -> AppError {
    AppError::Validation {
        code: "NOT_A_MEMBER",
        message: "Join this channel first.".into(),
    }
}

/// Sets `last_read_seq` to the value of `new_seq_sql` (an expression over
/// `cm.last_read_seq` and $3) and recomputes the mention counter for the
/// unread range. $1 channel, $2 user, $3 requested seq.
fn update_read_sql(new_seq_sql: &str) -> String {
    format!(
        "UPDATE channel_members cm
            SET last_read_seq = {new_seq_sql},
                last_read_at = now(),
                mention_count = CASE WHEN {new_seq_sql} >= c.last_seq THEN 0 ELSE (
                    SELECT count(*) FROM message_mentions mm
                      JOIN messages m ON m.id = mm.message_id
                     WHERE m.channel_id = cm.channel_id AND mm.user_id = cm.user_id
                       AND m.seq > {new_seq_sql} AND m.deleted_at IS NULL
                       AND (m.thread_root_id IS NULL OR m.also_sent_to_channel)) END
           FROM channels c
          WHERE c.id = cm.channel_id AND cm.channel_id = $1 AND cm.user_id = $2
         RETURNING {MEMBER_COLUMNS}"
    )
}

impl ChatService<'_> {
    /// Tells the reader's other devices that read state or preferences of
    /// these conversations changed.
    pub async fn publish_read_state(
        &self,
        workspace_id: Uuid,
        user_id: &str,
        channel_ids: &[Uuid],
    ) {
        self.publish(vec![events::ephemeral(
            workspace_id,
            events::READ_STATE_CHANGED,
            json!({ "userId": user_id, "channelIds": channel_ids }),
        )])
        .await;
    }

    /// A conversation the viewer reads and is a member of.
    async fn member_context(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
    ) -> Result<ChannelContext, AppError> {
        let context = self.readable_channel(viewer, channel_id).await?;
        if !context.is_member() {
            return Err(not_a_member());
        }
        Ok(context)
    }

    /// Marks everything up to `seq` as read. Monotonic: a `seq` at or below
    /// the current position changes nothing.
    pub async fn mark_channel_read(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        seq: i64,
    ) -> Result<MemberRow, AppError> {
        let context = self.member_context(viewer, channel_id).await?;
        let current = context.membership.as_ref().expect("member").last_read_seq;
        let target = read_seq_after_mark_read(current, seq, context.channel.last_seq);
        let member: MemberRow = sqlx::query_as(&update_read_sql("greatest(cm.last_read_seq, $3)"))
            .bind(channel_id)
            .bind(&viewer.user_id)
            .bind(target)
            .fetch_one(self.db)
            .await?;
        self.publish_read_state(context.channel.workspace_id, &viewer.user_id, &[channel_id])
            .await;
        Ok(member)
    }

    /// Marks the conversation unread from `seq` on (the only way back).
    pub async fn mark_channel_unread(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        seq: i64,
    ) -> Result<MemberRow, AppError> {
        let context = self.member_context(viewer, channel_id).await?;
        let target = read_seq_after_mark_unread(seq, context.channel.last_seq);
        let member: MemberRow = sqlx::query_as(&update_read_sql("$3::bigint"))
            .bind(channel_id)
            .bind(&viewer.user_id)
            .bind(target)
            .fetch_one(self.db)
            .await?;
        self.publish_read_state(context.channel.workspace_id, &viewer.user_id, &[channel_id])
            .await;
        Ok(member)
    }

    /// Marks every conversation of the viewer in the workspace as read;
    /// returns how many changed.
    pub async fn mark_all_channels_read(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<i64, AppError> {
        self.require(viewer, workspace_id, ChatPermission::ChannelsView)
            .await?;
        let changed: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE channel_members cm
                SET last_read_seq = c.last_seq, last_read_at = now(), mention_count = 0
               FROM channels c
              WHERE c.id = cm.channel_id AND cm.workspace_id = $1 AND cm.user_id = $2
                AND (cm.last_read_seq < c.last_seq OR cm.mention_count > 0)
             RETURNING cm.channel_id",
        )
        .bind(workspace_id)
        .bind(&viewer.user_id)
        .fetch_all(self.db)
        .await?;
        if !changed.is_empty() {
            self.publish_read_state(workspace_id, &viewer.user_id, &changed)
                .await;
        }
        Ok(changed.len() as i64)
    }

    /// Marks a thread read up to `seq` (monotonic). Works for threads the
    /// viewer does not follow too (the state is kept, not followed).
    pub async fn mark_thread_read(
        &self,
        viewer: &Viewer,
        root_id: Uuid,
        seq: i64,
    ) -> Result<ThreadFollowRow, AppError> {
        let (root, context) = self.readable_message(viewer, root_id).await?;
        if root.thread_root_id.is_some() {
            return Err(AppError::Validation {
                code: "INVALID_THREAD_ROOT",
                message: "This message is a reply, not a thread root.".into(),
            });
        }
        let target = seq.clamp(0, context.channel.last_seq);
        let follow: ThreadFollowRow = sqlx::query_as(
            "INSERT INTO thread_followers (workspace_id, root_message_id, user_id, reason, following,
                                           last_read_seq, last_reply_seq, last_reply_at)
             VALUES ($1, $2, $3, 'manual', false, $4, coalesce($5, 0), $6)
             ON CONFLICT (root_message_id, user_id) DO UPDATE
                SET last_read_seq = greatest(thread_followers.last_read_seq, EXCLUDED.last_read_seq)
             RETURNING root_message_id, following, last_read_seq, last_reply_seq, last_reply_at",
        )
        .bind(root.workspace_id)
        .bind(root_id)
        .bind(&viewer.user_id)
        .bind(target)
        .bind(root.last_reply_seq)
        .bind(root.last_reply_at)
        .fetch_one(self.db)
        .await?;
        self.publish_read_state(root.workspace_id, &viewer.user_id, &[root.channel_id])
            .await;
        Ok(follow)
    }

    /// Unread timeline messages from others after `last_read_seq`, capped
    /// at 100 (100 means "99+").
    pub async fn unread_count(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        last_read_seq: i64,
    ) -> Result<i64, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM (
                SELECT 1 FROM messages
                 WHERE channel_id = $1 AND seq > $2
                   AND (thread_root_id IS NULL OR also_sent_to_channel)
                   AND author_id IS DISTINCT FROM $3 AND deleted_at IS NULL
                 LIMIT $4) unread",
        )
        .bind(channel_id)
        .bind(last_read_seq)
        .bind(&viewer.user_id)
        .bind(UNREAD_COUNT_CAP)
        .fetch_one(self.db)
        .await?)
    }

    /// Followed threads with replies the viewer has not read, in
    /// conversations they can still read.
    pub async fn unread_thread_count(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<i64, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM thread_followers tf
               JOIN messages m ON m.id = tf.root_message_id
               JOIN channels c ON c.id = m.channel_id AND c.deleted_at IS NULL
              WHERE tf.workspace_id = $1 AND tf.user_id = $2 AND tf.following
                AND tf.last_reply_seq > tf.last_read_seq
                AND (c.kind = 'public' OR EXISTS (
                     SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = $2))",
        )
        .bind(workspace_id)
        .bind(&viewer.user_id)
        .fetch_one(self.db)
        .await?)
    }

    /// The Threads view: followed threads, most recent reply first.
    /// `after` is the `(last_reply_at, root id)` of the previous page's last
    /// entry.
    pub async fn threads(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        unread_only: bool,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<(Vec<ThreadEntry>, bool), AppError> {
        self.require(viewer, workspace_id, ChatPermission::ChannelsView)
            .await?;
        let follows: Vec<ThreadFollowRow> = sqlx::query_as(
            "SELECT tf.root_message_id, tf.following, tf.last_read_seq, tf.last_reply_seq, tf.last_reply_at
               FROM thread_followers tf
               JOIN messages m ON m.id = tf.root_message_id
               JOIN channels c ON c.id = m.channel_id AND c.deleted_at IS NULL
              WHERE tf.workspace_id = $1 AND tf.user_id = $2 AND tf.following
                AND tf.last_reply_at IS NOT NULL
                AND (NOT $3 OR tf.last_reply_seq > tf.last_read_seq)
                AND (c.kind = 'public' OR EXISTS (
                     SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = $2))
                AND ($4::timestamptz IS NULL OR (tf.last_reply_at, tf.root_message_id) < ($4, $5))
              ORDER BY tf.last_reply_at DESC, tf.root_message_id DESC
              LIMIT $6",
        )
        .bind(workspace_id)
        .bind(&viewer.user_id)
        .bind(unread_only)
        .bind(after.map(|(at, _)| at))
        .bind(after.map(|(_, id)| id))
        .bind(limit + 1)
        .fetch_all(self.db)
        .await?;
        let has_next = follows.len() as i64 > limit;
        let follows: Vec<ThreadFollowRow> = follows.into_iter().take(limit as usize).collect();
        let root_ids: Vec<Uuid> = follows.iter().map(|f| f.root_message_id).collect();
        let roots: Vec<MessageRow> = sqlx::query_as(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m WHERE m.id = ANY($1)"
        ))
        .bind(&root_ids)
        .fetch_all(self.db)
        .await?;
        let channel_ids: Vec<Uuid> = roots.iter().map(|r| r.channel_id).collect();
        let channels: Vec<ChannelRow> = sqlx::query_as(&format!(
            "SELECT {CHANNEL_COLUMNS} FROM channels c WHERE c.id = ANY($1)"
        ))
        .bind(&channel_ids)
        .fetch_all(self.db)
        .await?;
        let entries = follows
            .into_iter()
            .filter_map(|follow| {
                let root = roots
                    .iter()
                    .find(|r| r.id == follow.root_message_id)?
                    .clone();
                let channel = channels.iter().find(|c| c.id == root.channel_id)?.clone();
                Some(ThreadEntry {
                    follow,
                    root,
                    channel,
                })
            })
            .collect();
        Ok((entries, has_next))
    }
}
