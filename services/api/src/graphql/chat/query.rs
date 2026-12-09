//! Chat queries.

use async_graphql::{
    Context, ID, InputObject, Object,
    connection::{Connection, Edge},
};
use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;

use super::{
    run, service,
    types::{
        BotNode, ChannelNode, ChatSidebar, MessageNode, MessageSearchHit, Presence, ThreadSummary,
        user_from,
    },
};
use crate::{
    AppError,
    chat::{
        decode_cursor, encode_cursor,
        messages::{HistoryPage, HistoryQuery},
        page_size, parse_id,
        search::{SearchFilters, SearchInput},
    },
    graphql::{current_viewer, types::User},
};

/// Chat part of the root `Query`.
#[derive(Default)]
pub struct ChatQuery;

/// Which part of a conversation's history to read.
#[derive(InputObject)]
pub struct MessageHistoryInput {
    pub channel_id: ID,
    /// Return messages around this seq (jump to a message / first unread).
    pub around_seq: Option<i64>,
    /// Gap fill after reconnect: messages with seq > afterSeq, ascending.
    pub after_seq: Option<i64>,
}

/// A message search.
#[derive(InputObject)]
pub struct MessageSearchInput {
    pub workspace_id: ID,
    /// Words, "phrases", -exclusions, OR (web search syntax).
    pub query: String,
    pub channel_ids: Option<Vec<ID>>,
    pub author_ids: Option<Vec<ID>>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub has_attachments: Option<bool>,
    /// true: thread replies only; false: root messages only.
    pub in_threads: Option<bool>,
}

fn invalid_cursor() -> AppError {
    AppError::Validation {
        code: "INVALID_CURSOR",
        message: "This cursor is invalid: start again from the first page.".into(),
    }
}

/// Cursor of a message in a history: `[seq]`.
pub(crate) fn seq_cursor(seq: i64) -> String {
    encode_cursor(&json!([seq]))
}

fn decode_seq(cursor: Option<&str>) -> Result<Option<i64>, AppError> {
    cursor
        .map(|cursor| {
            decode_cursor(cursor)?[0]
                .as_i64()
                .ok_or_else(invalid_cursor)
        })
        .transpose()
}

fn decode_text(cursor: Option<&str>) -> Result<Option<String>, AppError> {
    cursor
        .map(|cursor| {
            decode_cursor(cursor)?[0]
                .as_str()
                .map(str::to_string)
                .ok_or_else(invalid_cursor)
        })
        .transpose()
}

/// `[timestamp, uuid]` cursors (threads view, search).
fn decode_time_and_id(cursor: Option<&str>) -> Result<Option<(DateTime<Utc>, Uuid)>, AppError> {
    cursor
        .map(|cursor| {
            let values = decode_cursor(cursor)?;
            let at = values[0]
                .as_str()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .ok_or_else(invalid_cursor)?;
            let id = values[1]
                .as_str()
                .and_then(|i| Uuid::parse_str(i).ok())
                .ok_or_else(invalid_cursor)?;
            Ok((at.with_timezone(&Utc), id))
        })
        .transpose()
}

fn time_and_id_cursor(at: DateTime<Utc>, id: Uuid) -> String {
    encode_cursor(&json!([at.to_rfc3339(), id]))
}

/// A history page as a connection with `[seq]` cursors.
pub(crate) fn history_connection(page: HistoryPage) -> Connection<String, MessageNode> {
    let mut connection = Connection::new(page.has_previous, page.has_next);
    connection.edges = page
        .messages
        .into_iter()
        .map(|message| Edge::new(seq_cursor(message.seq), MessageNode(message)))
        .collect();
    connection
}

/// Turns relay arguments into a history query.
fn history_query(
    around_seq: Option<i64>,
    after_seq: Option<i64>,
    first: Option<i32>,
    after: Option<String>,
    last: Option<i32>,
    before: Option<String>,
) -> Result<HistoryQuery, AppError> {
    Ok(HistoryQuery {
        around_seq,
        after_seq,
        first,
        after: decode_seq(after.as_deref())?,
        last,
        before: decode_seq(before.as_deref())?,
    })
}

/// `None` for NOT_FOUND (nullable lookups), the error otherwise.
fn optional<T>(result: Result<T, AppError>) -> Result<Option<T>, AppError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(AppError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

#[Object]
impl ChatQuery {
    /// The viewer's chat sidebar in a workspace (members).
    async fn chat_sidebar(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<ChatSidebar> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            let sidebar = service(ctx)?.sidebar(&viewer, workspace_id).await?;
            let node = |c: crate::chat::access::ChannelContext| {
                ChannelNode::with_membership(c.channel, c.membership)
            };
            Ok(ChatSidebar {
                starred: sidebar.starred.into_iter().map(node).collect(),
                channels: sidebar.channels.into_iter().map(node).collect(),
                direct_messages: sidebar.direct_messages.into_iter().map(node).collect(),
                unread_threads: sidebar.unread_threads,
            })
        })
        .await
    }

    /// Channel browser: public channels, private ones the viewer is in, and
    /// with `channels:manage_any` every private channel (name and member
    /// count only). Ordered by name. `channels:view`.
    async fn channels(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        search: Option<String>,
        #[graphql(default = false)] include_archived: bool,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, ChannelNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            let after_name = decode_text(after.as_deref())?;
            let (rows, has_next) = service(ctx)?
                .browse_channels(
                    &viewer,
                    workspace_id,
                    search.as_deref(),
                    include_archived,
                    after_name.as_deref(),
                    page_size(first),
                )
                .await?;
            let mut connection = Connection::new(after_name.is_some(), has_next);
            connection.edges = rows
                .into_iter()
                .map(|row| {
                    let cursor = encode_cursor(&json!([row.name]));
                    Edge::new(cursor, ChannelNode::new(row))
                })
                .collect();
            Ok(connection)
        })
        .await
    }

    /// A conversation the viewer may read (`channels:view`; members only for
    /// private kinds). Null when it does not exist or is hidden.
    async fn channel(
        &self,
        ctx: &Context<'_>,
        id: ID,
    ) -> async_graphql::Result<Option<ChannelNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&id, "Channel")?;
            let context = optional(service(ctx)?.readable_channel(&viewer, id).await)?;
            Ok(context.map(|c| ChannelNode::with_membership(c.channel, c.membership)))
        })
        .await
    }

    /// A channel by name (with or without '#').
    async fn channel_by_name(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        name: String,
    ) -> async_graphql::Result<Option<ChannelNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            let context = service(ctx)?
                .channel_by_name(&viewer, workspace_id, &name)
                .await?;
            Ok(context.map(|c| ChannelNode::with_membership(c.channel, c.membership)))
        })
        .await
    }

    /// Timeline (roots + also-sent replies), ascending. Default: newest
    /// page; `before`/`last` to go back; `aroundSeq` to jump; `afterSeq` or
    /// `first`/`after` to read forward.
    async fn messages(
        &self,
        ctx: &Context<'_>,
        input: MessageHistoryInput,
        first: Option<i32>,
        after: Option<String>,
        last: Option<i32>,
        before: Option<String>,
    ) -> async_graphql::Result<Connection<String, MessageNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let channel_id = parse_id(&input.channel_id, "Channel")?;
            let query = history_query(
                input.around_seq,
                input.after_seq,
                first,
                after,
                last,
                before,
            )?;
            let page = service(ctx)?.timeline(&viewer, channel_id, query).await?;
            Ok(history_connection(page))
        })
        .await
    }

    /// One message the viewer may read (deleted ones come back as tombstones).
    async fn message(
        &self,
        ctx: &Context<'_>,
        id: ID,
    ) -> async_graphql::Result<Option<MessageNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&id, "Message")?;
            Ok(optional(service(ctx)?.readable_message(&viewer, id).await)?
                .map(|(message, _)| MessageNode(message)))
        })
        .await
    }

    /// Replies of a thread, ascending (same paging as `messages`).
    async fn thread_replies(
        &self,
        ctx: &Context<'_>,
        root_id: ID,
        first: Option<i32>,
        after: Option<String>,
        last: Option<i32>,
        before: Option<String>,
    ) -> async_graphql::Result<Connection<String, MessageNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let root_id = parse_id(&root_id, "Message")?;
            let query = history_query(None, None, first, after, last, before)?;
            let page = service(ctx)?
                .thread_replies(&viewer, root_id, query)
                .await?;
            Ok(history_connection(page))
        })
        .await
    }

    /// Threads view: followed threads, most recent reply first.
    async fn threads(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        #[graphql(default = false)] unread_only: bool,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, ThreadSummary>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            let after = decode_time_and_id(after.as_deref())?;
            let (entries, has_next) = service(ctx)?
                .threads(&viewer, workspace_id, unread_only, after, page_size(first))
                .await?;
            let mut connection = Connection::new(after.is_some(), has_next);
            connection.edges = entries
                .into_iter()
                .map(|entry| {
                    let cursor = time_and_id_cursor(
                        entry.follow.last_reply_at.unwrap_or(entry.root.created_at),
                        entry.root.id,
                    );
                    Edge::new(cursor, ThreadSummary(entry))
                })
                .collect();
            Ok(connection)
        })
        .await
    }

    /// Searches messages the viewer can read, newest first. Errors:
    /// SEARCH_QUERY_INVALID.
    async fn search_messages(
        &self,
        ctx: &Context<'_>,
        input: MessageSearchInput,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, MessageSearchHit>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&input.workspace_id, "Workspace")?;
            let channel_ids = input
                .channel_ids
                .unwrap_or_default()
                .iter()
                .map(|id| parse_id(id, "Channel"))
                .collect::<Result<Vec<_>, _>>()?;
            let after = decode_time_and_id(after.as_deref())?;
            let page = service(ctx)?
                .search_messages(
                    &viewer,
                    SearchInput {
                        workspace_id,
                        query: input.query,
                        channel_ids,
                        filters: SearchFilters {
                            author_ids: input
                                .author_ids
                                .unwrap_or_default()
                                .into_iter()
                                .map(|id| id.0)
                                .collect(),
                            from: input.from,
                            to: input.to,
                            has_attachments: input.has_attachments,
                            in_threads: input.in_threads,
                        },
                    },
                    after,
                    page_size(first),
                )
                .await?;
            let mut connection = Connection::new(after.is_some(), page.has_next);
            connection.edges = page
                .hits
                .into_iter()
                .map(|hit| {
                    let cursor = time_and_id_cursor(hit.message.created_at, hit.message.id);
                    Edge::new(
                        cursor,
                        MessageSearchHit {
                            message: MessageNode(hit.message),
                            highlight: hit.highlight,
                        },
                    )
                })
                .collect();
            Ok(connection)
        })
        .await
    }

    /// Presence of workspace members (at most 500 ids).
    async fn presence(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        user_ids: Vec<ID>,
    ) -> async_graphql::Result<Vec<Presence>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            let ids: Vec<String> = user_ids.into_iter().map(|id| id.0).collect();
            Ok(service(ctx)?
                .presence(&viewer, workspace_id, &ids)
                .await?
                .into_iter()
                .map(Presence::from)
                .collect())
        })
        .await
    }

    /// Everyone who reacted to a message with one emoji, by user id.
    async fn reaction_users(
        &self,
        ctx: &Context<'_>,
        message_id: ID,
        emoji: String,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, User>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let message_id = parse_id(&message_id, "Message")?;
            let after_user = decode_text(after.as_deref())?;
            let (users, has_next) = service(ctx)?
                .reaction_users(
                    &viewer,
                    message_id,
                    &emoji,
                    after_user.as_deref(),
                    page_size(first),
                )
                .await?;
            let mut connection = Connection::new(after_user.is_some(), has_next);
            connection.edges = users
                .into_iter()
                .map(|user| Edge::new(encode_cursor(&json!([user.id])), user_from(user)))
                .collect();
            Ok(connection)
        })
        .await
    }

    /// Bots and AI agents of a workspace (`bots:manage`).
    async fn bots(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<Vec<BotNode>> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            Ok(service(ctx)?
                .bots(&viewer, workspace_id)
                .await?
                .into_iter()
                .map(BotNode)
                .collect())
        })
        .await
    }
}
