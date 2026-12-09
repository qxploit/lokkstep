//! Row and domain types of the chat module.
//!
//! Each enum maps a Postgres enum of the `20261209020000_chat` migration
//! (sqlx) and is exposed as is in GraphQL (async-graphql turns `GroupDm`
//! into `GROUP_DM`). Rows are read with runtime queries; the `*_COLUMNS`
//! constants list the columns every `SELECT` of that row must return, so the
//! queries and the structs stay in step.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Kind of conversation. Public and private channels have a name; DMs and
/// group DMs are identified by their participants (`dm_key`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, Serialize, Deserialize,
)]
#[sqlx(type_name = "channel_kind", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Public,
    Private,
    /// Two people (or one: notes to self).
    Dm,
    /// Three to sixteen people, membership fixed at creation.
    GroupDm,
}

impl ChannelKind {
    /// Private scopes: only members can read them, whatever their role.
    pub fn is_private(self) -> bool {
        !matches!(self, Self::Public)
    }

    /// DMs and group DMs.
    pub fn is_direct(self) -> bool {
        matches!(self, Self::Dm | Self::GroupDm)
    }

    /// Name used in event payloads and the search contract.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
            Self::Dm => "dm",
            Self::GroupDm => "group_dm",
        }
    }
}

/// Who may post root messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type, async_graphql::Enum, Serialize)]
#[sqlx(type_name = "channel_posting_policy", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum PostingPolicy {
    Everyone,
    /// Announcement channel: channel admins and workspace admins post, others
    /// react and reply in threads.
    Admins,
}

/// Role inside one conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type, async_graphql::Enum, Serialize)]
#[sqlx(type_name = "channel_member_role", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
#[graphql(name = "ChannelMemberRole")]
pub enum ChannelRole {
    Admin,
    Member,
}

/// Which messages of a conversation notify the member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type, async_graphql::Enum, Serialize)]
#[sqlx(type_name = "channel_notify_level", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
#[graphql(name = "ChannelNotifyLevel")]
pub enum NotifyLevel {
    All,
    Mentions,
    /// Never notified (`none` in SQL; renamed in Rust to avoid confusion
    /// with `Option::None`).
    #[graphql(name = "NONE")]
    #[sqlx(rename = "none")]
    #[serde(rename = "none")]
    Nothing,
}

/// Who wrote a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type, async_graphql::Enum, Serialize)]
#[sqlx(type_name = "message_kind", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    User,
    /// Written by Lokkstep itself (joins, leaves, "Created task...").
    System,
    Bot,
}

/// Status a person sets by hand; `Auto` follows their connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type, async_graphql::Enum, Serialize)]
#[sqlx(type_name = "presence_manual_status", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum ManualStatus {
    Auto,
    Away,
    Dnd,
}

/// Presence shown next to a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, async_graphql::Enum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceStatus {
    Online,
    Away,
    Dnd,
    Offline,
}

/// Lifecycle of an uploaded file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type, async_graphql::Enum, Serialize)]
#[sqlx(type_name = "attachment_status", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum AttachmentStatus {
    /// Upload ticket issued, bytes not confirmed yet.
    Pending,
    Ready,
    Rejected,
    Deleted,
}

/// How a bot receives events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type, async_graphql::Enum, Serialize)]
#[sqlx(type_name = "bot_kind", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum BotKind {
    /// Events are POSTed to an HTTPS endpoint, signed with HMAC-SHA256.
    Webhook,
    /// Events are handed to the internal agent runtime.
    Agent,
}

/// Which messages a bot receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type, async_graphql::Enum, Serialize)]
#[sqlx(type_name = "bot_trigger", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum BotTrigger {
    /// Only messages that mention the bot, and DMs to it.
    Mentions,
    /// Every message, edit and reaction in its channels.
    AllMessages,
}

/// A row of `channels`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ChannelRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub kind: ChannelKind,
    pub name: Option<String>,
    pub topic: String,
    pub description: String,
    pub team_id: Option<Uuid>,
    pub dm_key: Option<String>,
    pub posting_policy: PostingPolicy,
    pub allow_thread_replies: bool,
    pub is_default: bool,
    pub last_seq: i64,
    pub last_message_at: Option<DateTime<Utc>>,
    pub member_count: i32,
    pub converted_from_id: Option<Uuid>,
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i32,
}

/// Columns of [`ChannelRow`], for `SELECT {CHANNEL_COLUMNS} FROM channels c`.
pub const CHANNEL_COLUMNS: &str = "c.id, c.workspace_id, c.kind, c.name, c.topic, c.description, \
     c.team_id, c.dm_key, c.posting_policy, c.allow_thread_replies, c.is_default, c.last_seq, \
     c.last_message_at, c.member_count, c.converted_from_id, c.created_by, c.created_at, \
     c.updated_at, c.archived_at, c.deleted_at, c.version";

impl ChannelRow {
    /// Participants of a DM or group DM, from `dm_key` (empty for channels).
    pub fn dm_participants(&self) -> Vec<String> {
        self.dm_key
            .as_deref()
            .map(|key| key.split(',').map(str::to_string).collect())
            .unwrap_or_default()
    }

    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }
}

/// A row of `channel_members`: one person in one conversation.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct MemberRow {
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub user_id: String,
    pub role: ChannelRole,
    pub joined_at: DateTime<Utc>,
    pub last_read_seq: i64,
    pub last_read_at: Option<DateTime<Utc>>,
    pub mention_count: i32,
    pub notify_level: NotifyLevel,
    pub muted_until: Option<DateTime<Utc>>,
    pub starred_at: Option<DateTime<Utc>>,
    pub hidden_at: Option<DateTime<Utc>>,
}

/// Columns of [`MemberRow`], for `SELECT {MEMBER_COLUMNS} FROM channel_members cm`.
pub const MEMBER_COLUMNS: &str = "cm.workspace_id, cm.channel_id, cm.user_id, cm.role, \
     cm.joined_at, cm.last_read_seq, cm.last_read_at, cm.mention_count, cm.notify_level, \
     cm.muted_until, cm.starred_at, cm.hidden_at";

/// A row of `messages`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct MessageRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub seq: i64,
    pub thread_root_id: Option<Uuid>,
    pub author_id: Option<String>,
    pub kind: MessageKind,
    pub body: String,
    pub metadata: Value,
    pub client_message_id: Option<Uuid>,
    pub also_sent_to_channel: bool,
    pub reply_count: i32,
    pub last_reply_at: Option<DateTime<Utc>>,
    pub last_reply_seq: Option<i64>,
    pub has_attachments: bool,
    pub pinned_at: Option<DateTime<Utc>>,
    pub pinned_by: Option<String>,
    pub edited_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub deleted_by: Option<String>,
}

/// Columns of [`MessageRow`], for `SELECT {MESSAGE_COLUMNS} FROM messages m`.
pub const MESSAGE_COLUMNS: &str = "m.id, m.workspace_id, m.channel_id, m.seq, m.thread_root_id, \
     m.author_id, m.kind, m.body, m.metadata, m.client_message_id, m.also_sent_to_channel, \
     m.reply_count, m.last_reply_at, m.last_reply_seq, m.has_attachments, m.pinned_at, \
     m.pinned_by, m.edited_at, m.created_at, m.deleted_at, m.deleted_by";

impl MessageRow {
    /// True when the message shows in the channel timeline (roots, and
    /// replies also sent to the channel). Only those count for channel
    /// unread state and mention counters.
    pub fn is_in_timeline(&self) -> bool {
        self.thread_root_id.is_none() || self.also_sent_to_channel
    }

    pub fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }
}

/// A previous body of an edited message.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct RevisionRow {
    pub body: String,
    pub edited_by: Option<String>,
    pub edited_at: DateTime<Utc>,
}

/// A user as shown in chat (members, authors, reactions).
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct UserSummary {
    pub id: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    /// `true` for bots and AI agents.
    pub is_bot: bool,
}

/// Columns of [`UserSummary`], for `SELECT {USER_COLUMNS} FROM users u`.
pub const USER_COLUMNS: &str = "u.id, u.email, u.display_name, (u.kind = 'bot') AS is_bot";

/// A viewer's follow and read state on one thread.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ThreadFollowRow {
    pub root_message_id: Uuid,
    pub following: bool,
    pub last_read_seq: i64,
    pub last_reply_seq: i64,
    pub last_reply_at: Option<DateTime<Utc>>,
}

/// A row of `attachments`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct AttachmentRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub uploader_id: Option<String>,
    pub storage_key: String,
    pub filename: String,
    pub content_type: String,
    pub declared_size: i64,
    pub size_bytes: Option<i64>,
    pub sha256: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub status: AttachmentStatus,
    pub reject_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub ready_at: Option<DateTime<Utc>>,
}

/// Columns of [`AttachmentRow`], for `SELECT {ATTACHMENT_COLUMNS} FROM attachments a`.
pub const ATTACHMENT_COLUMNS: &str = "a.id, a.workspace_id, a.uploader_id, a.storage_key, \
     a.filename, a.content_type, a.declared_size, a.size_bytes, a.sha256, a.width, a.height, \
     a.status, a.reject_reason, a.created_at, a.ready_at";

/// Persisted part of someone's presence in a workspace.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct UserStatusRow {
    pub user_id: String,
    pub manual_status: ManualStatus,
    pub dnd_until: Option<DateTime<Utc>>,
    pub status_emoji: Option<String>,
    pub status_text: Option<String>,
    pub status_expires_at: Option<DateTime<Utc>>,
}

/// A row of `bots`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct BotRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub user_id: String,
    pub kind: BotKind,
    pub name: String,
    pub description: String,
    pub endpoint_url: Option<String>,
    pub trigger: BotTrigger,
    pub agent_config: Value,
    pub disabled_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// Columns of [`BotRow`], for `SELECT {BOT_COLUMNS} FROM bots b`.
pub const BOT_COLUMNS: &str = "b.id, b.workspace_id, b.user_id, b.kind, b.name, b.description, \
     b.endpoint_url, b.trigger, b.agent_config, b.disabled_at, b.created_at";

/// A row of `bot_tokens` (never the token itself: only its hash is stored).
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct BotTokenRow {
    pub id: Uuid,
    pub bot_id: Uuid,
    pub token_prefix: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}
