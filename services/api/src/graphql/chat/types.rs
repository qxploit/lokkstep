//! GraphQL object types of chat. Each wraps rows the service already
//! checked access for; field resolvers only load related data.

use async_graphql::{
    ComplexObject, Context, Enum, ID, Json, Object, SimpleObject, connection::Connection,
};
use chrono::{DateTime, Utc};

use super::{run, service};
use crate::{
    AppError,
    auth::display_name_for,
    chat::{
        access::channel_scope,
        model::{
            AttachmentRow, AttachmentStatus, BotKind, BotRow, BotTokenRow, BotTrigger, ChannelKind,
            ChannelRole, ChannelRow, ManualStatus, MemberRow, MessageKind, MessageRow, NotifyLevel,
            PostingPolicy, PresenceStatus, ThreadFollowRow, UserSummary,
        },
        permissions::PERMISSIONS,
        presence::PresenceView,
        read_state::ThreadEntry,
    },
    graphql::{current_viewer, tasks::types::ReactionGroup, types::User},
    permissions::Scope,
    rbac::ScopeType,
    tasks::model::ReactionGroupRow,
};

/// GraphQL user from a chat user row.
pub fn user_from(summary: UserSummary) -> User {
    let display_name = display_name_for(
        summary.display_name.as_deref(),
        summary.email.as_deref(),
        &summary.id,
    );
    User {
        id: ID(summary.id),
        email: summary.email,
        display_name,
    }
}

/// Loads one user by id for a resolver.
async fn load_user(ctx: &Context<'_>, id: Option<&str>) -> async_graphql::Result<Option<User>> {
    let Some(id) = id else { return Ok(None) };
    run(async { Ok(service(ctx)?.user(id).await?.map(user_from)) }).await
}

// ---------------------------------------------------------------- channels

/// A conversation: public or private channel, DM or group DM.
pub struct ChannelNode {
    pub row: ChannelRow,
    /// The viewer's membership when the caller already loaded it.
    pub membership: Option<Option<MemberRow>>,
}

impl ChannelNode {
    pub fn new(row: ChannelRow) -> Self {
        Self {
            row,
            membership: None,
        }
    }

    pub fn with_membership(row: ChannelRow, membership: Option<MemberRow>) -> Self {
        Self {
            row,
            membership: Some(membership),
        }
    }
}

#[Object(name = "Channel")]
impl ChannelNode {
    async fn id(&self) -> ID {
        ID(self.row.id.to_string())
    }

    async fn kind(&self) -> ChannelKind {
        self.row.kind
    }

    /// Channel name without '#'; for DMs the other participants' names,
    /// computed for the viewer.
    async fn name(&self, ctx: &Context<'_>) -> async_graphql::Result<String> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            service(ctx)?.conversation_name(&viewer, &self.row).await
        })
        .await
    }

    async fn topic(&self) -> &str {
        &self.row.topic
    }

    async fn description(&self) -> &str {
        &self.row.description
    }

    /// Team (group) owning the channel. Resolved to a `Group` once the RBAC
    /// module adds groups.
    async fn team_id(&self) -> Option<ID> {
        self.row.team_id.map(|id| ID(id.to_string()))
    }

    async fn posting_policy(&self) -> PostingPolicy {
        self.row.posting_policy
    }

    async fn allow_thread_replies(&self) -> bool {
        self.row.allow_thread_replies
    }

    async fn is_default(&self) -> bool {
        self.row.is_default
    }

    async fn is_archived(&self) -> bool {
        self.row.is_archived()
    }

    async fn member_count(&self) -> i32 {
        self.row.member_count
    }

    /// For DMs and group DMs: the participants other than the viewer (the
    /// viewer alone for notes to self). Empty for channels.
    async fn participants(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<User>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let ids = self.row.dm_participants();
            let mut others: Vec<String> = ids
                .iter()
                .filter(|id| **id != viewer.user_id)
                .cloned()
                .collect();
            if others.is_empty() {
                others = ids;
            }
            let mut users = service(ctx)?.users(&others).await?;
            users.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(users.into_iter().map(user_from).collect())
        })
        .await
    }

    /// Members with their channel role, by user id. Readers only.
    async fn members(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
        search: Option<String>,
    ) -> async_graphql::Result<Connection<String, ChannelMemberNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            service.readable_channel(&viewer, self.row.id).await?;
            let after_user = match &after {
                Some(cursor) => Some(cursor_string(cursor)?),
                None => None,
            };
            let limit = crate::chat::page_size(first);
            let (rows, has_next) = service
                .channel_members(self.row.id, search.as_deref(), after_user.as_deref(), limit)
                .await?;
            let mut connection = Connection::new(after_user.is_some(), has_next);
            for (member, user) in rows {
                let cursor = crate::chat::encode_cursor(&serde_json::json!([member.user_id]));
                connection.edges.push(async_graphql::connection::Edge::new(
                    cursor,
                    ChannelMemberNode {
                        is_bot: user.is_bot,
                        user: user_from(user),
                        role: member.role,
                        joined_at: member.joined_at,
                    },
                ));
            }
            Ok(connection)
        })
        .await
    }

    /// Null when the viewer is not a member (preview of a public channel).
    async fn membership(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<MembershipNode>> {
        if let Some(membership) = &self.membership {
            return Ok(membership.clone().map(|row| MembershipNode { row }));
        }
        run(async {
            let viewer = current_viewer(ctx).await?;
            Ok(service(ctx)?
                .membership(self.row.id, &viewer.user_id)
                .await?
                .map(|row| MembershipNode { row }))
        })
        .await
    }

    async fn last_message_at(&self) -> Option<DateTime<Utc>> {
        self.row.last_message_at
    }

    /// Sequence number of the newest message.
    async fn last_seq(&self) -> i64 {
        self.row.last_seq
    }

    /// Pinned messages, most recently pinned first. Readers only.
    async fn pinned_messages(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<MessageNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            service.readable_channel(&viewer, self.row.id).await?;
            Ok(service
                .pinned_messages(self.row.id)
                .await?
                .into_iter()
                .map(MessageNode)
                .collect())
        })
        .await
    }

    /// Chat permissions the viewer holds on this conversation
    /// (`channel:post`...), including what their channel role adds, plus
    /// the workspace-level chat permissions (`dm:create`...). One engine
    /// call for the whole set.
    async fn viewer_permissions(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<String>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            let on_channel = service
                .authorizer
                .effective(&viewer, channel_scope(&self.row))
                .await?;
            let in_workspace = service
                .authorizer
                .effective(&viewer, Scope::Workspace(self.row.workspace_id))
                .await?;
            Ok(PERMISSIONS
                .iter()
                .filter(|def| {
                    // Permissions grantable on a channel count on this
                    // channel; the others (create, DMs, uploads, bots,
                    // manage_any) at workspace scope.
                    let held = if def.scope_types.contains(&ScopeType::Resource) {
                        &on_channel
                    } else {
                        &in_workspace
                    };
                    held.contains(def.permission)
                })
                .map(|def| def.permission.name().to_string())
                .collect())
        })
        .await
    }

    async fn created_at(&self) -> DateTime<Utc> {
        self.row.created_at
    }

    /// Incremented by every settings change (optimistic concurrency).
    async fn version(&self) -> i32 {
        self.row.version
    }
}

/// Reads a user-id cursor made by the members connection.
fn cursor_string(cursor: &str) -> Result<String, AppError> {
    crate::chat::decode_cursor(cursor)?[0]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| AppError::Validation {
            code: "INVALID_CURSOR",
            message: "This cursor is invalid: start again from the first page.".into(),
        })
}

/// The viewer's membership in a conversation.
pub struct MembershipNode {
    pub row: MemberRow,
}

#[Object(name = "ChannelMembership")]
impl MembershipNode {
    async fn role(&self) -> ChannelRole {
        self.row.role
    }

    async fn joined_at(&self) -> DateTime<Utc> {
        self.row.joined_at
    }

    async fn last_read_seq(&self) -> i64 {
        self.row.last_read_seq
    }

    /// True when a timeline message from someone else is unread.
    async fn has_unread(&self, ctx: &Context<'_>) -> async_graphql::Result<bool> {
        Ok(self.unread_count(ctx).await? > 0)
    }

    /// Unread messages not written by the viewer, capped at 100 (100 means 99+).
    async fn unread_count(&self, ctx: &Context<'_>) -> async_graphql::Result<i64> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            service(ctx)?
                .unread_count(&viewer, self.row.channel_id, self.row.last_read_seq)
                .await
        })
        .await
    }

    async fn mention_count(&self) -> i32 {
        self.row.mention_count
    }

    async fn notify_level(&self) -> NotifyLevel {
        self.row.notify_level
    }

    async fn muted_until(&self) -> Option<DateTime<Utc>> {
        self.row.muted_until
    }

    async fn is_starred(&self) -> bool {
        self.row.starred_at.is_some()
    }

    async fn is_hidden(&self) -> bool {
        self.row.hidden_at.is_some()
    }
}

/// Someone in a conversation.
#[derive(SimpleObject)]
#[graphql(name = "ChannelMember")]
pub struct ChannelMemberNode {
    pub user: User,
    pub role: ChannelRole,
    pub joined_at: DateTime<Utc>,
    /// Bots and AI agents show a "Bot" badge.
    pub is_bot: bool,
}

/// The viewer's chat sidebar.
#[derive(SimpleObject)]
pub struct ChatSidebar {
    pub starred: Vec<ChannelNode>,
    /// Public and private channels the viewer is in.
    pub channels: Vec<ChannelNode>,
    /// DMs and group DMs not hidden, most recent first.
    pub direct_messages: Vec<ChannelNode>,
    /// Followed threads with unread replies.
    pub unread_threads: i64,
}

// ---------------------------------------------------------------- messages

/// A message (root, thread reply, system or bot message).
pub struct MessageNode(pub MessageRow);

#[Object(name = "Message")]
impl MessageNode {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }

    async fn channel(&self, ctx: &Context<'_>) -> async_graphql::Result<ChannelNode> {
        run(async {
            service(ctx)?
                .find_channel(self.0.channel_id)
                .await?
                .map(ChannelNode::new)
                .ok_or_else(crate::chat::access::channel_not_found)
        })
        .await
    }

    /// Position in the conversation (gapless per channel).
    async fn seq(&self) -> i64 {
        self.0.seq
    }

    async fn kind(&self) -> MessageKind {
        self.0.kind
    }

    async fn author(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        load_user(ctx, self.0.author_id.as_deref()).await
    }

    /// Markdown with tokens; empty when deleted.
    async fn body(&self) -> &str {
        if self.0.is_deleted() {
            ""
        } else {
            &self.0.body
        }
    }

    /// System message data and bot blocks; `{}` when deleted.
    async fn metadata(&self) -> Json<serde_json::Value> {
        if self.0.is_deleted() {
            Json(serde_json::json!({}))
        } else {
            Json(self.0.metadata.clone())
        }
    }

    async fn is_deleted(&self) -> bool {
        self.0.is_deleted()
    }

    async fn edited_at(&self) -> Option<DateTime<Utc>> {
        self.0.edited_at
    }

    /// Previous versions, oldest first: for the author and moderators;
    /// empty for everyone else.
    async fn revisions(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<MessageRevision>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let revisions = service(ctx)?.revisions(&viewer, &self.0).await?;
            let mut result = Vec::with_capacity(revisions.len());
            for revision in revisions {
                result.push(MessageRevision {
                    body: revision.body,
                    edited_by_id: revision.edited_by,
                    edited_at: revision.edited_at,
                });
            }
            Ok(result)
        })
        .await
    }

    async fn thread_root(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<MessageNode>> {
        let Some(root_id) = self.0.thread_root_id else {
            return Ok(None);
        };
        run(async { Ok(service(ctx)?.message_by_id(root_id).await?.map(MessageNode)) }).await
    }

    async fn also_sent_to_channel(&self) -> bool {
        self.0.also_sent_to_channel
    }

    async fn reply_count(&self) -> i32 {
        self.0.reply_count
    }

    async fn last_reply_at(&self) -> Option<DateTime<Utc>> {
        self.0.last_reply_at
    }

    /// Up to 5 most recent repliers, for the thread summary under a root.
    async fn reply_participants(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<User>> {
        if self.0.reply_count == 0 {
            return Ok(Vec::new());
        }
        run(async {
            Ok(service(ctx)?
                .reply_participants(self.0.id)
                .await?
                .into_iter()
                .map(user_from)
                .collect())
        })
        .await
    }

    /// The viewer's follow and read state; roots only.
    async fn thread(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<ThreadState>> {
        if self.0.thread_root_id.is_some() {
            return Ok(None);
        }
        run(async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            let follow = service.thread_follow(&viewer, self.0.id).await?;
            let last_read = follow.as_ref().map(|f| f.last_read_seq).unwrap_or(0);
            let unread = if self.0.reply_count > 0 {
                service
                    .unread_replies(&viewer, self.0.id, last_read)
                    .await?
            } else {
                0
            };
            Ok(Some(ThreadState {
                following: follow.as_ref().is_some_and(|f| f.following),
                last_read_seq: last_read,
                unread_replies: unread,
            }))
        })
        .await
    }

    /// Reactions grouped by emoji; empty when deleted.
    async fn reactions(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<ReactionGroup>> {
        if self.0.is_deleted() {
            return Ok(Vec::new());
        }
        run(async {
            let viewer = current_viewer(ctx).await?;
            Ok(service(ctx)?
                .reaction_groups(&viewer, self.0.id)
                .await?
                .into_iter()
                // One `ReactionGroup` type for every module (spec 03 reuses
                // the spec 02 type), so clients render reactions once.
                .map(|group| {
                    ReactionGroup(ReactionGroupRow {
                        emoji: group.emoji,
                        count: group.count,
                        viewer_reacted: group.reacted_by_viewer,
                        user_ids: group.user_ids,
                    })
                })
                .collect())
        })
        .await
    }

    /// Attached files; empty when deleted.
    async fn attachments(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<AttachmentNode>> {
        if self.0.is_deleted() || !self.0.has_attachments {
            return Ok(Vec::new());
        }
        run(async {
            Ok(service(ctx)?
                .message_attachments(self.0.id)
                .await?
                .into_iter()
                .map(|row| AttachmentNode {
                    row,
                    readable: true,
                })
                .collect())
        })
        .await
    }

    async fn pinned_at(&self) -> Option<DateTime<Utc>> {
        self.0.pinned_at
    }

    async fn pinned_by(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        load_user(ctx, self.0.pinned_by.as_deref()).await
    }

    /// The id the sending client chose (to reconcile optimistic messages).
    async fn client_message_id(&self) -> Option<ID> {
        self.0.client_message_id.map(|id| ID(id.to_string()))
    }

    async fn created_at(&self) -> DateTime<Utc> {
        self.0.created_at
    }

    /// Path of the message in the app (permalink).
    async fn url(&self) -> String {
        format!(
            "/w/{}/chat/{}/m/{}",
            self.0.workspace_id, self.0.channel_id, self.0.id
        )
    }
}

/// A previous version of an edited message.
#[derive(SimpleObject)]
#[graphql(complex)]
pub struct MessageRevision {
    pub body: String,
    #[graphql(skip)]
    pub edited_by_id: Option<String>,
    pub edited_at: DateTime<Utc>,
}

#[ComplexObject]
impl MessageRevision {
    async fn edited_by(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        load_user(ctx, self.edited_by_id.as_deref()).await
    }
}

/// The viewer's state on one thread.
#[derive(SimpleObject)]
pub struct ThreadState {
    pub following: bool,
    pub last_read_seq: i64,
    /// Replies by others after `lastReadSeq`.
    pub unread_replies: i64,
}

impl ThreadState {
    pub fn from_follow(follow: &ThreadFollowRow, unread_replies: i64) -> Self {
        Self {
            following: follow.following,
            last_read_seq: follow.last_read_seq,
            unread_replies,
        }
    }
}

/// A followed thread in the Threads view.
pub struct ThreadSummary(pub ThreadEntry);

#[Object]
impl ThreadSummary {
    async fn root(&self) -> MessageNode {
        MessageNode(self.0.root.clone())
    }

    async fn channel(&self) -> ChannelNode {
        ChannelNode::new(self.0.channel.clone())
    }

    async fn unread_replies(&self, ctx: &Context<'_>) -> async_graphql::Result<i64> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            service(ctx)?
                .unread_replies(&viewer, self.0.root.id, self.0.follow.last_read_seq)
                .await
        })
        .await
    }

    async fn last_reply_at(&self) -> Option<DateTime<Utc>> {
        self.0.follow.last_reply_at
    }

    /// The latest replies, oldest first.
    async fn replies(
        &self,
        ctx: &Context<'_>,
        #[graphql(default = 3)] last: i32,
    ) -> async_graphql::Result<Vec<MessageNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let page = service(ctx)?
                .thread_replies(
                    &viewer,
                    self.0.root.id,
                    crate::chat::messages::HistoryQuery {
                        last: Some(last),
                        ..Default::default()
                    },
                )
                .await?;
            Ok(page.messages.into_iter().map(MessageNode).collect())
        })
        .await
    }
}

/// A search result.
#[derive(SimpleObject)]
pub struct MessageSearchHit {
    pub message: MessageNode,
    /// Body excerpt with <mark> around matches, HTML-escaped otherwise.
    pub highlight: String,
}

// ------------------------------------------------------------- attachments

/// An uploaded file.
pub struct AttachmentNode {
    pub row: AttachmentRow,
    /// True when the viewer may download it (checked by whoever built the node).
    pub readable: bool,
}

#[Object(name = "Attachment")]
impl AttachmentNode {
    async fn id(&self) -> ID {
        ID(self.row.id.to_string())
    }

    async fn filename(&self) -> &str {
        &self.row.filename
    }

    async fn content_type(&self) -> &str {
        &self.row.content_type
    }

    /// Measured size once ready.
    async fn size_bytes(&self) -> Option<i64> {
        self.row.size_bytes
    }

    async fn width(&self) -> Option<i32> {
        self.row.width
    }

    async fn height(&self) -> Option<i32> {
        self.row.height
    }

    async fn status(&self) -> AttachmentStatus {
        self.row.status
    }

    /// Presigned download URL valid 5 minutes; null unless READY and readable.
    async fn url(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<String>> {
        if !self.readable {
            return Ok(None);
        }
        run(async { service(ctx)?.download_url(&self.row, false).await }).await
    }

    /// Inline preview URL for images (same rules).
    async fn preview_url(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<String>> {
        if !self.readable || !self.row.content_type.starts_with("image/") {
            return Ok(None);
        }
        run(async { service(ctx)?.download_url(&self.row, true).await }).await
    }

    async fn uploader(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        load_user(ctx, self.row.uploader_id.as_deref()).await
    }

    async fn created_at(&self) -> DateTime<Utc> {
        self.row.created_at
    }
}

/// An HTTP header the client must send.
#[derive(SimpleObject)]
pub struct HttpHeader {
    pub name: String,
    pub value: String,
}

/// Where and how to upload a file.
#[derive(SimpleObject)]
pub struct UploadTicket {
    pub attachment: AttachmentNode,
    /// HTTP method for the upload (PUT).
    pub method: String,
    pub upload_url: String,
    /// Headers the client must send exactly.
    pub headers: Vec<HttpHeader>,
    pub expires_at: DateTime<Utc>,
}

// ---------------------------------------------------------------- presence

/// Someone's presence.
#[derive(SimpleObject)]
pub struct Presence {
    pub user: User,
    pub status: PresenceStatus,
    pub manual_status: ManualStatus,
    pub dnd_until: Option<DateTime<Utc>>,
    pub status_emoji: Option<String>,
    pub status_text: Option<String>,
    pub last_active_at: Option<DateTime<Utc>>,
}

impl From<PresenceView> for Presence {
    fn from(view: PresenceView) -> Self {
        Self {
            user: user_from(view.user),
            status: view.status,
            manual_status: view.manual_status,
            dnd_until: view.dnd_until,
            status_emoji: view.status_emoji,
            status_text: view.status_text,
            last_active_at: view.last_active_at,
        }
    }
}

// -------------------------------------------------------------------- bots

/// A bot or AI agent of the workspace.
pub struct BotNode(pub BotRow);

#[Object(name = "Bot")]
impl BotNode {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }

    /// The bot's user (its id starts with `bot_`).
    async fn user(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        load_user(ctx, Some(&self.0.user_id)).await
    }

    async fn kind(&self) -> BotKind {
        self.0.kind
    }

    async fn name(&self) -> &str {
        &self.0.name
    }

    async fn description(&self) -> &str {
        &self.0.description
    }

    async fn endpoint_url(&self) -> Option<&str> {
        self.0.endpoint_url.as_deref()
    }

    async fn trigger(&self) -> BotTrigger {
        self.0.trigger
    }

    async fn agent_config(&self) -> Json<serde_json::Value> {
        Json(self.0.agent_config.clone())
    }

    async fn disabled(&self) -> bool {
        self.0.disabled_at.is_some()
    }

    async fn tokens(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<BotToken>> {
        run(async {
            Ok(service(ctx)?
                .bot_tokens(self.0.id)
                .await?
                .into_iter()
                .map(BotToken::from)
                .collect())
        })
        .await
    }

    async fn created_at(&self) -> DateTime<Utc> {
        self.0.created_at
    }
}

/// A bot API token (never the token itself).
#[derive(SimpleObject)]
pub struct BotToken {
    pub id: ID,
    /// First characters, to recognise the token.
    pub prefix: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl From<BotTokenRow> for BotToken {
    fn from(row: BotTokenRow) -> Self {
        Self {
            id: ID(row.id.to_string()),
            prefix: row.token_prefix,
            created_at: row.created_at,
            last_used_at: row.last_used_at,
            revoked_at: row.revoked_at,
        }
    }
}

/// A new bot; the webhook signing secret is returned once.
#[derive(SimpleObject)]
pub struct BotWithSecret {
    pub bot: BotNode,
    pub signing_secret: Option<String>,
}

/// A new token; the secret is returned once.
#[derive(SimpleObject)]
pub struct BotTokenWithSecret {
    pub token: BotToken,
    pub secret: String,
}

// ------------------------------------------------------------ live events

/// What happened in an open conversation.
#[derive(Enum, Copy, Clone, Eq, PartialEq, Debug)]
pub enum ChannelEventType {
    MessageCreated,
    MessageUpdated,
    MessageDeleted,
    ReactionChanged,
    ThreadUpdated,
    MessagePinned,
    MemberJoined,
    MemberLeft,
    ChannelUpdated,
    ChannelArchived,
    /// The viewer lost access; the stream ends after this event.
    AccessRevoked,
}

/// Event of the `channelEvents` subscription.
#[derive(SimpleObject)]
pub struct ChannelEvent {
    #[graphql(name = "type")]
    pub event_type: ChannelEventType,
    pub channel_id: ID,
    /// Channel seq after the change (for gap detection); 0 for events that
    /// do not allocate one.
    pub seq: i64,
    pub message: Option<MessageNode>,
    /// For THREAD_UPDATED: the root with new replyCount / lastReplyAt.
    pub thread_root: Option<MessageNode>,
    pub user_ids: Vec<ID>,
    pub actor: Option<User>,
    pub occurred_at: DateTime<Utc>,
}

/// What changed for the viewer across their conversations.
#[derive(Enum, Copy, Clone, Eq, PartialEq, Debug)]
pub enum InboxEventType {
    UnreadChanged,
    ChannelAdded,
    ChannelRemoved,
    ChannelUpdated,
    ThreadUnreadChanged,
}

/// Event of the `chatInboxEvents` subscription.
#[derive(SimpleObject)]
pub struct ChatInboxEvent {
    #[graphql(name = "type")]
    pub event_type: InboxEventType,
    pub channel_id: ID,
    pub channel: Option<ChannelNode>,
    pub last_seq: i64,
    pub last_message_at: Option<DateTime<Utc>>,
    pub membership: Option<MembershipNode>,
    pub thread_root_id: Option<ID>,
    pub unread_threads: Option<i64>,
    pub occurred_at: DateTime<Utc>,
}

/// Someone is typing.
#[derive(SimpleObject)]
pub struct TypingEvent {
    pub channel_id: ID,
    pub thread_root_id: Option<ID>,
    pub user: User,
    /// Hide after this moment unless refreshed.
    pub expires_at: DateTime<Utc>,
}

/// Someone's presence changed.
#[derive(SimpleObject)]
pub struct PresenceEvent {
    pub presence: Presence,
}
