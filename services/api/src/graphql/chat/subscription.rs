//! Chat subscriptions: `channelEvents`, `chatInboxEvents`, `typing` and
//! `presence`.
//!
//! All four listen to the app's event broker (domain events after commit,
//! plus the ephemeral typing / presence / read-state events) and keep only
//! what concerns them. Access is checked when the subscription starts and
//! again whenever an event may have changed it (someone left, the channel
//! became private, the viewer left the workspace): a viewer who lost access
//! receives one `ACCESS_REVOKED` event and the stream ends. Every stream
//! also ends when the access token expires, like `workspaceEvents`.
//!
//! An open `chatInboxEvents` subscription is the viewer's presence session:
//! it beats every 25 s while open and is removed when the stream is dropped.

use std::{collections::HashSet, sync::Arc, time::Duration};

use async_graphql::{Context, ErrorExtensions, ID, Subscription};
use chrono::Utc;
use futures_util::Stream;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use super::{
    run,
    types::{
        ChannelEvent, ChannelEventType, ChannelNode, ChatInboxEvent, InboxEventType,
        MembershipNode, MessageNode, Presence, PresenceEvent, TypingEvent, user_from,
    },
};
use crate::{
    AppError, AppState,
    auth::{TokenError, Viewer, unix_now, verifier::CLOCK_LEEWAY_SECONDS},
    chat::{
        ChatService, events as chat_events, parse_id,
        permissions::ChatPermission,
        presence::{HEARTBEAT_INTERVAL, MAX_PRESENCE_USERS},
    },
    events::{DomainEvent, EventKind},
    graphql::{app_state, current_viewer},
};

/// Chat part of the root `Subscription`.
#[derive(Default)]
pub struct ChatSubscription;

/// Seconds until the viewer's token expires (streams end then).
fn seconds_left(viewer: &Viewer) -> u64 {
    viewer
        .token_expires_at
        .saturating_sub(unix_now())
        .saturating_add(CLOCK_LEEWAY_SECONDS)
}

fn expired_error() -> async_graphql::Error {
    AppError::Unauthenticated(TokenError::Expired.to_string()).extend()
}

/// True when the event says the viewer left the workspace.
fn removed_from_workspace(event: &DomainEvent, workspace_id: Uuid, viewer: &Viewer) -> bool {
    event.workspace_id == Some(workspace_id)
        && event.kind == EventKind::MemberRemoved.as_str()
        && event.payload["userId"].as_str() == Some(viewer.user_id.as_str())
}

fn ids_of(event: &DomainEvent, key: &str) -> Vec<ID> {
    match &event.payload[key] {
        serde_json::Value::String(id) => vec![ID(id.clone())],
        serde_json::Value::Array(values) => values
            .iter()
            .filter_map(|v| v.as_str().map(|s| ID(s.to_string())))
            .collect(),
        _ => Vec::new(),
    }
}

/// Who caused an event, from the usual payload keys.
fn actor_of(event: &DomainEvent) -> Option<String> {
    [
        "authorId",
        "editedBy",
        "deletedBy",
        "addedBy",
        "removedBy",
        "updatedBy",
        "by",
        "changedBy",
        "createdBy",
        "userId",
    ]
    .iter()
    .find_map(|key| event.payload[*key].as_str().map(str::to_string))
}

fn uuid_in(event: &DomainEvent, key: &str) -> Option<Uuid> {
    event.payload[key]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
}

/// The `ACCESS_REVOKED` event for a channel.
fn access_revoked(channel_id: Uuid) -> ChannelEvent {
    ChannelEvent {
        event_type: ChannelEventType::AccessRevoked,
        channel_id: ID(channel_id.to_string()),
        seq: 0,
        message: None,
        thread_root: None,
        user_ids: Vec::new(),
        actor: None,
        occurred_at: Utc::now(),
    }
}

/// Turns one broker event into a `channelEvents` event for this viewer.
/// Returns the event (if any) and whether the stream must end.
async fn channel_event_for(
    service: &ChatService<'_>,
    viewer: &Viewer,
    channel_id: Uuid,
    event: &DomainEvent,
) -> Result<(Option<ChannelEvent>, bool), AppError> {
    let event_type = match event.kind.as_str() {
        chat_events::MESSAGE_CREATED => ChannelEventType::MessageCreated,
        chat_events::MESSAGE_EDITED => ChannelEventType::MessageUpdated,
        chat_events::MESSAGE_DELETED => ChannelEventType::MessageDeleted,
        chat_events::REACTION_CHANGED => ChannelEventType::ReactionChanged,
        chat_events::THREAD_REPLIED => ChannelEventType::ThreadUpdated,
        chat_events::MESSAGE_PINNED | chat_events::MESSAGE_UNPINNED => {
            ChannelEventType::MessagePinned
        }
        chat_events::MEMBER_JOINED => ChannelEventType::MemberJoined,
        chat_events::MEMBER_LEFT => ChannelEventType::MemberLeft,
        chat_events::CHANNEL_UPDATED
        | chat_events::CHANNEL_UNARCHIVED
        | chat_events::MEMBER_ROLE_CHANGED => ChannelEventType::ChannelUpdated,
        chat_events::CHANNEL_ARCHIVED => ChannelEventType::ChannelArchived,
        chat_events::CHANNEL_DELETED => return Ok((Some(access_revoked(channel_id)), true)),
        _ => return Ok((None, false)),
    };
    // Events that can take access away are re-checked first.
    if matches!(
        event_type,
        ChannelEventType::MemberLeft | ChannelEventType::ChannelUpdated
    ) {
        match service.readable_channel(viewer, channel_id).await {
            Ok(_) => {}
            Err(AppError::NotFound(_) | AppError::Forbidden(_)) => {
                return Ok((Some(access_revoked(channel_id)), true));
            }
            Err(error) => return Err(error),
        }
    }
    let message = match uuid_in(event, "messageId") {
        Some(id) => service.message_by_id(id).await?.map(MessageNode),
        None => None,
    };
    let thread_root = match uuid_in(event, "rootId") {
        Some(id) => service.message_by_id(id).await?.map(MessageNode),
        None => None,
    };
    let actor = match actor_of(event) {
        Some(id) => service.user(&id).await?.map(user_from),
        None => None,
    };
    let mut user_ids = ids_of(event, "userIds");
    if user_ids.is_empty() {
        user_ids = ids_of(event, "userId");
    }
    Ok((
        Some(ChannelEvent {
            event_type,
            channel_id: ID(channel_id.to_string()),
            seq: event.payload["seq"].as_i64().unwrap_or(0),
            message,
            thread_root,
            user_ids,
            actor,
            occurred_at: event.created_at,
        }),
        false,
    ))
}

/// An inbox event about one conversation, with the viewer's fresh state.
async fn inbox_event(
    service: &ChatService<'_>,
    viewer: &Viewer,
    event_type: InboxEventType,
    channel_id: Uuid,
    occurred_at: chrono::DateTime<Utc>,
) -> Result<Option<ChatInboxEvent>, AppError> {
    let membership = service.membership(channel_id, &viewer.user_id).await?;
    let channel = service.find_channel(channel_id).await?;
    let removed = event_type == InboxEventType::ChannelRemoved;
    if !removed && membership.is_none() {
        return Ok(None);
    }
    Ok(Some(ChatInboxEvent {
        event_type,
        channel_id: ID(channel_id.to_string()),
        last_seq: channel.as_ref().map(|c| c.last_seq).unwrap_or(0),
        last_message_at: channel.as_ref().and_then(|c| c.last_message_at),
        channel: if removed {
            None
        } else {
            channel.map(|c| ChannelNode::with_membership(c, membership.clone()))
        },
        membership: membership.map(|row| MembershipNode { row }),
        thread_root_id: None,
        unread_threads: None,
        occurred_at,
    }))
}

/// Inbox events for one broker event (several for multi-channel changes).
async fn inbox_events_for(
    service: &ChatService<'_>,
    viewer: &Viewer,
    workspace_id: Uuid,
    event: &DomainEvent,
) -> Result<Vec<ChatInboxEvent>, AppError> {
    let me = viewer.user_id.as_str();
    let channel_id = chat_events::channel_id_of(event);
    let mut result = Vec::new();
    let mut push = |item: Option<ChatInboxEvent>| result.extend(item);
    match event.kind.as_str() {
        chat_events::MESSAGE_CREATED | chat_events::MESSAGE_DELETED => {
            if let Some(id) = channel_id {
                push(
                    inbox_event(
                        service,
                        viewer,
                        InboxEventType::UnreadChanged,
                        id,
                        event.created_at,
                    )
                    .await?,
                );
            }
        }
        chat_events::READ_STATE_CHANGED if chat_events::payload_names_user(event, "userId", me) => {
            for id in event.payload["channelIds"].as_array().into_iter().flatten() {
                if let Some(id) = id.as_str().and_then(|id| Uuid::parse_str(id).ok()) {
                    push(
                        inbox_event(
                            service,
                            viewer,
                            InboxEventType::UnreadChanged,
                            id,
                            event.created_at,
                        )
                        .await?,
                    );
                }
            }
        }
        chat_events::CHANNEL_CREATED if chat_events::payload_names_user(event, "memberIds", me) => {
            if let Some(id) = channel_id {
                push(
                    inbox_event(
                        service,
                        viewer,
                        InboxEventType::ChannelAdded,
                        id,
                        event.created_at,
                    )
                    .await?,
                );
            }
        }
        chat_events::MEMBER_JOINED if chat_events::payload_names_user(event, "userIds", me) => {
            if let Some(id) = channel_id {
                push(
                    inbox_event(
                        service,
                        viewer,
                        InboxEventType::ChannelAdded,
                        id,
                        event.created_at,
                    )
                    .await?,
                );
            }
        }
        chat_events::MEMBER_LEFT if chat_events::payload_names_user(event, "userIds", me) => {
            if let Some(id) = channel_id {
                push(
                    inbox_event(
                        service,
                        viewer,
                        InboxEventType::ChannelRemoved,
                        id,
                        event.created_at,
                    )
                    .await?,
                );
            }
        }
        chat_events::CHANNEL_DELETED => {
            if let Some(id) = channel_id
                && service.membership(id, me).await?.is_some()
            {
                push(
                    inbox_event(
                        service,
                        viewer,
                        InboxEventType::ChannelRemoved,
                        id,
                        event.created_at,
                    )
                    .await?,
                );
            }
        }
        chat_events::CHANNEL_UPDATED
        | chat_events::CHANNEL_ARCHIVED
        | chat_events::CHANNEL_UNARCHIVED
        | chat_events::MEMBER_ROLE_CHANGED => {
            if let Some(id) = channel_id {
                push(
                    inbox_event(
                        service,
                        viewer,
                        InboxEventType::ChannelUpdated,
                        id,
                        event.created_at,
                    )
                    .await?,
                );
            }
        }
        chat_events::THREAD_REPLIED => {
            let author = event.payload["authorId"].as_str();
            if let (Some(id), Some(root_id)) = (channel_id, uuid_in(event, "rootId"))
                && author != Some(me)
                && service
                    .thread_follow(viewer, root_id)
                    .await?
                    .is_some_and(|follow| follow.following)
            {
                let unread_threads = service.unread_thread_count(viewer, workspace_id).await?;
                push(Some(ChatInboxEvent {
                    event_type: InboxEventType::ThreadUnreadChanged,
                    channel_id: ID(id.to_string()),
                    channel: None,
                    last_seq: event.payload["seq"].as_i64().unwrap_or(0),
                    last_message_at: Some(event.created_at),
                    membership: None,
                    thread_root_id: Some(ID(root_id.to_string())),
                    unread_threads: Some(unread_threads),
                    occurred_at: event.created_at,
                }));
            }
        }
        _ => {}
    }
    Ok(result)
}

/// Removes the presence session when the inbox stream is dropped.
struct PresenceSession {
    state: AppState,
    workspace_id: Uuid,
    user_id: String,
    session_id: String,
}

impl PresenceSession {
    async fn beat(&self, starting: bool) {
        let result = self
            .state
            .chat
            .presence
            .heartbeat(
                self.state.redis.as_ref(),
                self.workspace_id,
                &self.user_id,
                &self.session_id,
                starting,
                Utc::now().timestamp_millis(),
            )
            .await;
        if let Err(error) = result {
            tracing::warn!(%error, "presence heartbeat failed");
        }
    }
}

impl Drop for PresenceSession {
    fn drop(&mut self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let state = self.state.clone();
        let (workspace_id, user_id, session_id) = (
            self.workspace_id,
            self.user_id.clone(),
            self.session_id.clone(),
        );
        runtime.spawn(async move {
            let registry = Arc::clone(&state.chat.presence);
            if let Err(error) = registry
                .end_session(state.redis.as_ref(), workspace_id, &user_id, &session_id)
                .await
            {
                tracing::warn!(%error, "could not end a presence session");
            }
            if let Ok(service) = ChatService::from_state(&state) {
                service.publish_presence(workspace_id, &user_id).await;
            }
        });
    }
}

#[Subscription]
impl ChatSubscription {
    /// Everything visible in an open conversation (timeline, threads,
    /// reactions, members). `channels:view`; members only for private kinds.
    async fn channel_events(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<ChannelEvent>> + use<>>
    {
        let state = app_state(ctx).clone();
        let (viewer, channel_id, workspace_id) = run(async {
            let viewer = current_viewer(ctx).await?;
            let channel_id = parse_id(&channel_id, "Channel")?;
            let context = ChatService::from_state(&state)?
                .readable_channel(&viewer, channel_id)
                .await?;
            Ok((viewer, channel_id, context.channel.workspace_id))
        })
        .await?;
        let mut receiver = state.events.subscribe();
        let seconds = seconds_left(&viewer);
        Ok(async_stream::stream! {
            let token_expiry = tokio::time::sleep(Duration::from_secs(seconds));
            tokio::pin!(token_expiry);
            loop {
                tokio::select! {
                    () = &mut token_expiry => {
                        yield Err(expired_error());
                        break;
                    }
                    received = receiver.recv() => match received {
                        Ok(event) => {
                            if removed_from_workspace(&event, workspace_id, &viewer) {
                                yield Ok(access_revoked(channel_id));
                                break;
                            }
                            if chat_events::is_ephemeral(&event.kind)
                                || chat_events::channel_id_of(&event) != Some(channel_id)
                            {
                                continue;
                            }
                            let service = match ChatService::from_state(&state) {
                                Ok(service) => service,
                                Err(error) => { yield Err(error.extend()); break; }
                            };
                            match channel_event_for(&service, &viewer, channel_id, &event).await {
                                Ok((Some(item), end)) => {
                                    yield Ok(item);
                                    if end { break; }
                                }
                                Ok((None, _)) => {}
                                Err(error) => yield Err(error.extend()),
                            }
                        }
                        Err(RecvError::Lagged(missed)) => {
                            tracing::warn!(missed, "a chat subscriber was too slow and missed events");
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        })
    }

    /// Per-user counters and sidebar changes across the viewer's
    /// conversations of a workspace. While open, the viewer counts as
    /// connected for presence.
    async fn chat_inbox_events(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<ChatInboxEvent>> + use<>>
    {
        let state = app_state(ctx).clone();
        let (viewer, workspace_id) = run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            ChatService::from_state(&state)?
                .require(&viewer, workspace_id, ChatPermission::ChannelsView)
                .await?;
            Ok((viewer, workspace_id))
        })
        .await?;
        let mut receiver = state.events.subscribe();
        let seconds = seconds_left(&viewer);
        let session = PresenceSession {
            state: state.clone(),
            workspace_id,
            user_id: viewer.user_id.clone(),
            session_id: Uuid::new_v4().to_string(),
        };
        session.beat(true).await;
        if let Ok(service) = ChatService::from_state(&state) {
            service
                .publish_presence(workspace_id, &viewer.user_id)
                .await;
        }
        Ok(async_stream::stream! {
            let session = session; // dropped (and ended) with the stream
            let token_expiry = tokio::time::sleep(Duration::from_secs(seconds));
            tokio::pin!(token_expiry);
            let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
            heartbeat.tick().await; // the first tick is immediate
            loop {
                tokio::select! {
                    () = &mut token_expiry => {
                        yield Err(expired_error());
                        break;
                    }
                    _ = heartbeat.tick() => session.beat(false).await,
                    received = receiver.recv() => match received {
                        Ok(event) => {
                            if removed_from_workspace(&event, workspace_id, &viewer) {
                                break;
                            }
                            if event.workspace_id != Some(workspace_id)
                                || !event.kind.starts_with(chat_events::PREFIX)
                            {
                                continue;
                            }
                            let service = match ChatService::from_state(&state) {
                                Ok(service) => service,
                                Err(error) => { yield Err(error.extend()); break; }
                            };
                            match inbox_events_for(&service, &viewer, workspace_id, &event).await {
                                Ok(items) => for item in items { yield Ok(item); },
                                Err(error) => yield Err(error.extend()),
                            }
                        }
                        Err(RecvError::Lagged(missed)) => {
                            tracing::warn!(missed, "a chat inbox subscriber was too slow and missed events");
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        })
    }

    /// Who is typing in a conversation (never the viewer). `channels:view`.
    async fn typing(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<TypingEvent>> + use<>> {
        let state = app_state(ctx).clone();
        let (viewer, channel_id) = run(async {
            let viewer = current_viewer(ctx).await?;
            let channel_id = parse_id(&channel_id, "Channel")?;
            ChatService::from_state(&state)?
                .readable_channel(&viewer, channel_id)
                .await?;
            Ok((viewer, channel_id))
        })
        .await?;
        let mut receiver = state.events.subscribe();
        let seconds = seconds_left(&viewer);
        Ok(async_stream::stream! {
            let token_expiry = tokio::time::sleep(Duration::from_secs(seconds));
            tokio::pin!(token_expiry);
            loop {
                tokio::select! {
                    () = &mut token_expiry => {
                        yield Err(expired_error());
                        break;
                    }
                    received = receiver.recv() => match received {
                        Ok(event) => {
                            if event.kind != chat_events::TYPING
                                || chat_events::channel_id_of(&event) != Some(channel_id)
                            {
                                continue;
                            }
                            let Some(user_id) = event.payload["userId"].as_str() else { continue };
                            if user_id == viewer.user_id {
                                continue;
                            }
                            let Ok(service) = ChatService::from_state(&state) else { break };
                            let Ok(Some(user)) = service.user(user_id).await else { continue };
                            let expires_at = event.payload["expiresAt"]
                                .as_str()
                                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                                .map(|t| t.with_timezone(&Utc))
                                .unwrap_or_else(Utc::now);
                            yield Ok(TypingEvent {
                                channel_id: ID(channel_id.to_string()),
                                thread_root_id: event.payload["threadRootId"].as_str().map(|id| ID(id.to_string())),
                                user: user_from(user),
                                expires_at,
                            });
                        }
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        })
    }

    /// Presence changes for the listed users (max 500); re-subscribe when
    /// the list changes. Workspace members.
    async fn presence(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        user_ids: Vec<ID>,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<PresenceEvent>> + use<>>
    {
        let state = app_state(ctx).clone();
        let (viewer, workspace_id) = run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            if user_ids.len() > MAX_PRESENCE_USERS {
                return Err(AppError::Validation {
                    code: "TOO_MANY_ITEMS",
                    message: "Watch at most 500 people at a time.".into(),
                });
            }
            ChatService::from_state(&state)?
                .require(&viewer, workspace_id, ChatPermission::ChannelsView)
                .await?;
            Ok((viewer, workspace_id))
        })
        .await?;
        let watched: HashSet<String> = user_ids.into_iter().map(|id| id.0).collect();
        let mut receiver = state.events.subscribe();
        let seconds = seconds_left(&viewer);
        Ok(async_stream::stream! {
            let token_expiry = tokio::time::sleep(Duration::from_secs(seconds));
            tokio::pin!(token_expiry);
            loop {
                tokio::select! {
                    () = &mut token_expiry => {
                        yield Err(expired_error());
                        break;
                    }
                    received = receiver.recv() => match received {
                        Ok(event) => {
                            if removed_from_workspace(&event, workspace_id, &viewer) {
                                break;
                            }
                            if event.kind != chat_events::PRESENCE_CHANGED
                                || event.workspace_id != Some(workspace_id)
                            {
                                continue;
                            }
                            let Some(user_id) = event.payload["userId"].as_str() else { continue };
                            if !watched.contains(user_id) {
                                continue;
                            }
                            let Ok(service) = ChatService::from_state(&state) else { break };
                            match service.presence(&viewer, workspace_id, &[user_id.to_string()]).await {
                                Ok(views) => {
                                    for view in views {
                                        yield Ok(PresenceEvent { presence: Presence::from(view) });
                                    }
                                }
                                Err(error) => yield Err(error.extend()),
                            }
                        }
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        })
    }
}
