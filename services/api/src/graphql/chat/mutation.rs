//! Chat mutations. Each names the permission it needs; the service checks
//! it and writes the change with its domain event in one transaction.

use async_graphql::{Context, ID, InputObject, Json, Object};
use chrono::{DateTime, Utc};

use super::{
    run, service,
    types::{
        AttachmentNode, BotNode, BotToken, BotTokenWithSecret, BotWithSecret, ChannelMemberNode,
        ChannelNode, HttpHeader, MembershipNode, MessageNode, Presence, ThreadState, UploadTicket,
        user_from,
    },
};
use crate::{
    AppError,
    chat::{
        bots::{BotChanges, NewBot},
        channels::{ChannelChanges, MemberPreferences, NewChannel},
        messages::SendMessage,
        model::{
            BotKind, BotTrigger, ChannelKind, ChannelRole, ManualStatus, NotifyLevel, PostingPolicy,
        },
        parse_id,
    },
    graphql::current_viewer,
};

/// Chat part of the root `Mutation`.
#[derive(Default)]
pub struct ChatMutation;

/// A new public or private channel.
#[derive(InputObject)]
pub struct CreateChannelInput {
    pub workspace_id: ID,
    /// PUBLIC or PRIVATE.
    pub kind: ChannelKind,
    /// Lowercased, spaces become '-'.
    pub name: String,
    pub topic: Option<String>,
    pub description: Option<String>,
    pub team_id: Option<ID>,
    pub member_ids: Option<Vec<ID>>,
    #[graphql(default_with = "PostingPolicy::Everyone")]
    pub posting_policy: PostingPolicy,
}

/// Channel settings to change; absent fields stay as they are.
#[derive(InputObject)]
pub struct UpdateChannelInput {
    pub channel_id: ID,
    /// When given and stale, the change fails with VERSION_CONFLICT.
    pub expected_version: Option<i32>,
    pub name: Option<String>,
    pub topic: Option<String>,
    pub description: Option<String>,
    pub posting_policy: Option<PostingPolicy>,
    pub allow_thread_replies: Option<bool>,
    /// `channel:manage_any`.
    pub is_default: Option<bool>,
    /// PUBLIC -> PRIVATE only.
    pub kind: Option<ChannelKind>,
}

/// A message or thread reply.
#[derive(InputObject)]
pub struct SendMessageInput {
    pub channel_id: ID,
    pub body: String,
    pub thread_root_id: Option<ID>,
    #[graphql(default = false)]
    pub also_send_to_channel: bool,
    pub attachment_ids: Option<Vec<ID>>,
    /// Required: client-generated UUID for optimistic UI and idempotent retries.
    pub client_message_id: ID,
    /// Bots only: `{"blocks": [{"type": "section", "text": "..."}]}`.
    pub metadata: Option<Json<serde_json::Value>>,
}

/// A file about to be uploaded.
#[derive(InputObject)]
pub struct CreateUploadInput {
    pub workspace_id: ID,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
}

/// A new bot or AI agent.
#[derive(InputObject)]
pub struct CreateBotInput {
    pub workspace_id: ID,
    pub kind: BotKind,
    pub name: String,
    pub description: Option<String>,
    /// HTTPS endpoint, webhook bots only.
    pub endpoint_url: Option<String>,
    #[graphql(default_with = "BotTrigger::Mentions")]
    pub trigger: BotTrigger,
    pub agent_config: Option<Json<serde_json::Value>>,
}

fn user_ids(ids: Vec<ID>) -> Vec<String> {
    ids.into_iter().map(|id| id.0).collect()
}

#[Object]
impl ChatMutation {
    /// Creates a channel; the creator becomes its admin.
    /// `channel:create_public` / `channel:create_private`.
    /// Errors: INVALID_CHANNEL_NAME, CHANNEL_NAME_TAKEN, INVALID_PARTICIPANT.
    async fn create_channel(
        &self,
        ctx: &Context<'_>,
        input: CreateChannelInput,
    ) -> async_graphql::Result<ChannelNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let row = service(ctx)?
                .create_channel(
                    &viewer,
                    NewChannel {
                        workspace_id: parse_id(&input.workspace_id, "Workspace")?,
                        kind: Some(input.kind),
                        name: input.name,
                        topic: input.topic,
                        description: input.description,
                        team_id: input
                            .team_id
                            .as_deref()
                            .map(|id| parse_id(id, "Team"))
                            .transpose()?,
                        member_ids: user_ids(input.member_ids.unwrap_or_default()),
                        posting_policy: Some(input.posting_policy),
                    },
                )
                .await?;
            Ok(ChannelNode::new(row))
        })
        .await
    }

    /// Changes channel settings (channel admins or `channel:manage`).
    /// Errors: VERSION_CONFLICT, CHANNEL_NAME_TAKEN, DEFAULT_CHANNEL, DM_IMMUTABLE.
    async fn update_channel(
        &self,
        ctx: &Context<'_>,
        input: UpdateChannelInput,
    ) -> async_graphql::Result<ChannelNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let channel_id = parse_id(&input.channel_id, "Channel")?;
            let row = service(ctx)?
                .update_channel(
                    &viewer,
                    channel_id,
                    ChannelChanges {
                        expected_version: input.expected_version,
                        name: input.name,
                        topic: input.topic,
                        description: input.description,
                        posting_policy: input.posting_policy,
                        allow_thread_replies: input.allow_thread_replies,
                        is_default: input.is_default,
                        kind: input.kind,
                    },
                )
                .await?;
            Ok(ChannelNode::new(row))
        })
        .await
    }

    /// Archives a channel (channel admins, `channel:manage`, `channel:manage_any`).
    /// Errors: DEFAULT_CHANNEL, DM_IMMUTABLE.
    async fn archive_channel(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
    ) -> async_graphql::Result<ChannelNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            Ok(ChannelNode::new(
                service(ctx)?.set_archived(&viewer, id, true).await?,
            ))
        })
        .await
    }

    /// Unarchives a channel.
    async fn unarchive_channel(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
    ) -> async_graphql::Result<ChannelNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            Ok(ChannelNode::new(
                service(ctx)?.set_archived(&viewer, id, false).await?,
            ))
        })
        .await
    }

    /// Deletes an archived or empty channel. Errors: CHANNEL_NOT_ARCHIVED, DEFAULT_CHANNEL.
    async fn delete_channel(&self, ctx: &Context<'_>, channel_id: ID) -> async_graphql::Result<ID> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            Ok(ID(service(ctx)?
                .delete_channel(&viewer, id)
                .await?
                .to_string()))
        })
        .await
    }

    /// Joins a public channel (`channel:join`, idempotent). Errors: ARCHIVED.
    async fn join_channel(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
    ) -> async_graphql::Result<ChannelNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            Ok(ChannelNode::new(
                service(ctx)?.join_channel(&viewer, id).await?,
            ))
        })
        .await
    }

    /// Leaves a channel. Errors: DM_IMMUTABLE (DMs are hidden, not left).
    async fn leave_channel(&self, ctx: &Context<'_>, channel_id: ID) -> async_graphql::Result<ID> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            Ok(ID(service(ctx)?
                .leave_channel(&viewer, id)
                .await?
                .to_string()))
        })
        .await
    }

    /// Adds people (max 500 per call). `channel:invite`; private channels:
    /// the inviter must be in it. Errors: INVALID_PARTICIPANT, DM_IMMUTABLE,
    /// NOT_A_MEMBER, TOO_MANY_ITEMS.
    async fn add_channel_members(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
        user_ids: Vec<ID>,
    ) -> async_graphql::Result<ChannelNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            let ids = super::mutation::user_ids(user_ids);
            Ok(ChannelNode::new(
                service(ctx)?.add_members(&viewer, id, &ids).await?,
            ))
        })
        .await
    }

    /// Removes someone (channel admins, `channel:manage`, `channel:manage_any`).
    async fn remove_channel_member(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
        user_id: ID,
    ) -> async_graphql::Result<ChannelNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            Ok(ChannelNode::new(
                service(ctx)?.remove_member(&viewer, id, &user_id).await?,
            ))
        })
        .await
    }

    /// Makes a member channel admin or plain member. Errors: NOT_A_MEMBER.
    async fn set_channel_member_role(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
        user_id: ID,
        role: ChannelRole,
    ) -> async_graphql::Result<ChannelMemberNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            let service = service(ctx)?;
            let member = service.set_member_role(&viewer, id, &user_id, role).await?;
            let user = service
                .user(&member.user_id)
                .await?
                .ok_or_else(|| AppError::NotFound("User not found.".into()))?;
            Ok(ChannelMemberNode {
                is_bot: user.is_bot,
                user: user_from(user),
                role: member.role,
                joined_at: member.joined_at,
            })
        })
        .await
    }

    /// Opens (or returns) the DM / group DM with exactly these users plus
    /// the viewer. `dm:create`. Errors: INVALID_PARTICIPANT, GROUP_DM_TOO_LARGE.
    async fn open_direct_message(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        user_ids: Vec<ID>,
    ) -> async_graphql::Result<ChannelNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            let ids = super::mutation::user_ids(user_ids);
            Ok(ChannelNode::new(
                service(ctx)?
                    .open_direct_message(&viewer, workspace_id, &ids)
                    .await?,
            ))
        })
        .await
    }

    /// Creates a private channel with the members of a group DM.
    async fn convert_group_dm_to_channel(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
        name: String,
    ) -> async_graphql::Result<ChannelNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            Ok(ChannelNode::new(
                service(ctx)?.convert_group_dm(&viewer, id, &name).await?,
            ))
        })
        .await
    }

    /// The viewer's notification level, mute, star and hidden flag.
    // Each argument is a GraphQL argument of the field; async-graphql maps
    // them one to one, so the list cannot be grouped into a struct.
    #[allow(clippy::too_many_arguments)]
    async fn set_channel_preferences(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
        notify_level: Option<NotifyLevel>,
        muted_until: Option<DateTime<Utc>>,
        clear_mute: Option<bool>,
        starred: Option<bool>,
        hidden: Option<bool>,
    ) -> async_graphql::Result<MembershipNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            let row = service(ctx)?
                .set_preferences(
                    &viewer,
                    id,
                    MemberPreferences {
                        notify_level,
                        muted_until,
                        clear_mute: clear_mute.unwrap_or(false),
                        starred,
                        hidden,
                    },
                )
                .await?;
            Ok(MembershipNode { row })
        })
        .await
    }

    /// Sends a message or thread reply (`channel:post`, members only).
    /// Errors: NOT_A_MEMBER, ARCHIVED, POSTING_RESTRICTED, THREADS_DISABLED,
    /// INVALID_THREAD_ROOT, MESSAGE_TOO_LONG, EMPTY_MESSAGE,
    /// MENTION_ALL_FORBIDDEN, ATTACHMENT_NOT_READY, ATTACHMENT_IN_USE,
    /// ATTACHMENT_NOT_OWNED, TOO_MANY_ATTACHMENTS, RATE_LIMITED.
    async fn send_message(
        &self,
        ctx: &Context<'_>,
        input: SendMessageInput,
    ) -> async_graphql::Result<MessageNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let client_message_id = uuid::Uuid::parse_str(input.client_message_id.trim())
                .map_err(|_| AppError::BadRequest("clientMessageId must be a UUID.".into()))?;
            let attachment_ids = input
                .attachment_ids
                .unwrap_or_default()
                .iter()
                .map(|id| parse_id(id, "Attachment"))
                .collect::<Result<Vec<_>, _>>()?;
            let message = service(ctx)?
                .send_message(
                    &viewer,
                    SendMessage {
                        channel_id: parse_id(&input.channel_id, "Channel")?,
                        body: input.body,
                        thread_root_id: input
                            .thread_root_id
                            .as_deref()
                            .map(|id| parse_id(id, "Message"))
                            .transpose()?,
                        also_send_to_channel: input.also_send_to_channel,
                        attachment_ids,
                        client_message_id,
                        metadata: input.metadata.map(|json| json.0),
                    },
                )
                .await?;
            Ok(MessageNode(message))
        })
        .await
    }

    /// Edits the viewer's own message. Errors: NOT_AUTHOR, MESSAGE_DELETED.
    async fn edit_message(
        &self,
        ctx: &Context<'_>,
        message_id: ID,
        body: String,
    ) -> async_graphql::Result<MessageNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&message_id, "Message")?;
            Ok(MessageNode(
                service(ctx)?.edit_message(&viewer, id, &body).await?,
            ))
        })
        .await
    }

    /// Deletes a message (author, or `message:moderate`).
    async fn delete_message(&self, ctx: &Context<'_>, message_id: ID) -> async_graphql::Result<ID> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&message_id, "Message")?;
            Ok(ID(service(ctx)?
                .delete_message(&viewer, id)
                .await?
                .to_string()))
        })
        .await
    }

    /// Adds or removes the viewer's reaction (`channel:post`).
    /// Errors: INVALID_EMOJI, TOO_MANY_REACTIONS, MESSAGE_DELETED.
    async fn toggle_reaction(
        &self,
        ctx: &Context<'_>,
        message_id: ID,
        emoji: String,
    ) -> async_graphql::Result<MessageNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&message_id, "Message")?;
            Ok(MessageNode(
                service(ctx)?.toggle_reaction(&viewer, id, &emoji).await?,
            ))
        })
        .await
    }

    /// Pins or unpins a message (`message:pin`).
    async fn pin_message(
        &self,
        ctx: &Context<'_>,
        message_id: ID,
        pinned: bool,
    ) -> async_graphql::Result<MessageNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&message_id, "Message")?;
            Ok(MessageNode(
                service(ctx)?.pin_message(&viewer, id, pinned).await?,
            ))
        })
        .await
    }

    /// Follows or unfollows a thread.
    async fn follow_thread(
        &self,
        ctx: &Context<'_>,
        root_id: ID,
        following: bool,
    ) -> async_graphql::Result<ThreadState> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&root_id, "Message")?;
            let service = service(ctx)?;
            let follow = service.follow_thread(&viewer, id, following).await?;
            let unread = service
                .unread_replies(&viewer, id, follow.last_read_seq)
                .await?;
            Ok(ThreadState::from_follow(&follow, unread))
        })
        .await
    }

    /// Monotonic: ignored if seq <= current lastReadSeq.
    async fn mark_channel_read(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
        seq: i64,
    ) -> async_graphql::Result<MembershipNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            let row = service(ctx)?.mark_channel_read(&viewer, id, seq).await?;
            Ok(MembershipNode { row })
        })
        .await
    }

    /// Sets lastReadSeq to seq - 1 and recomputes mentionCount.
    async fn mark_channel_unread(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
        seq: i64,
    ) -> async_graphql::Result<MembershipNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            let row = service(ctx)?.mark_channel_unread(&viewer, id, seq).await?;
            Ok(MembershipNode { row })
        })
        .await
    }

    /// Marks every conversation of the workspace read; returns how many changed.
    async fn mark_all_channels_read(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<i64> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&workspace_id, "Workspace")?;
            service(ctx)?.mark_all_channels_read(&viewer, id).await
        })
        .await
    }

    /// Marks a thread read up to seq (monotonic).
    async fn mark_thread_read(
        &self,
        ctx: &Context<'_>,
        root_id: ID,
        seq: i64,
    ) -> async_graphql::Result<ThreadState> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&root_id, "Message")?;
            let service = service(ctx)?;
            let follow = service.mark_thread_read(&viewer, id, seq).await?;
            let unread = service
                .unread_replies(&viewer, id, follow.last_read_seq)
                .await?;
            Ok(ThreadState::from_follow(&follow, unread))
        })
        .await
    }

    /// Ephemeral: not stored. Rate limited to 1 per 3 s per channel.
    async fn set_typing(
        &self,
        ctx: &Context<'_>,
        channel_id: ID,
        thread_root_id: Option<ID>,
    ) -> async_graphql::Result<bool> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&channel_id, "Channel")?;
            let root = thread_root_id
                .as_deref()
                .map(|id| parse_id(id, "Message"))
                .transpose()?;
            service(ctx)?.set_typing(&viewer, id, root).await
        })
        .await
    }

    /// Reports whether the viewer is active in the app (focus, input) or
    /// idle; idle people show as AWAY. Sent by the app on focus changes.
    async fn set_activity(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        active: bool,
    ) -> async_graphql::Result<Presence> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&workspace_id, "Workspace")?;
            Ok(Presence::from(
                service(ctx)?.set_activity(&viewer, id, active).await?,
            ))
        })
        .await
    }

    /// Sets the viewer's manual status (AUTO, AWAY, DND until a time).
    async fn set_manual_status(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        status: ManualStatus,
        dnd_until: Option<DateTime<Utc>>,
    ) -> async_graphql::Result<Presence> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&workspace_id, "Workspace")?;
            Ok(Presence::from(
                service(ctx)?
                    .set_manual_status(&viewer, id, status, dnd_until)
                    .await?,
            ))
        })
        .await
    }

    /// Sets or clears the viewer's custom status emoji and text.
    async fn set_custom_status(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        emoji: Option<String>,
        text: Option<String>,
        expires_at: Option<DateTime<Utc>>,
    ) -> async_graphql::Result<Presence> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&workspace_id, "Workspace")?;
            Ok(Presence::from(
                service(ctx)?
                    .set_custom_status(&viewer, id, emoji, text, expires_at)
                    .await?,
            ))
        })
        .await
    }

    /// Starts an upload (`attachment:upload`). Errors: UPLOAD_TOO_LARGE,
    /// CONTENT_TYPE_BLOCKED, STORAGE_NOT_CONFIGURED.
    async fn create_upload(
        &self,
        ctx: &Context<'_>,
        input: CreateUploadInput,
    ) -> async_graphql::Result<UploadTicket> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&input.workspace_id, "Workspace")?;
            let (attachment, ticket) = service(ctx)?
                .create_upload(
                    &viewer,
                    workspace_id,
                    &input.filename,
                    &input.content_type,
                    input.size_bytes,
                )
                .await?;
            Ok(UploadTicket {
                attachment: AttachmentNode {
                    row: attachment,
                    readable: true,
                },
                method: ticket.method,
                upload_url: ticket.url,
                headers: ticket
                    .headers
                    .into_iter()
                    .map(|(name, value)| HttpHeader { name, value })
                    .collect(),
                expires_at: ticket.expires_at,
            })
        })
        .await
    }

    /// Confirms an upload once the bytes are stored. Errors: UPLOAD_MISMATCH.
    async fn complete_upload(
        &self,
        ctx: &Context<'_>,
        attachment_id: ID,
    ) -> async_graphql::Result<AttachmentNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&attachment_id, "Attachment")?;
            let row = service(ctx)?.complete_upload(&viewer, id).await?;
            Ok(AttachmentNode {
                row,
                readable: true,
            })
        })
        .await
    }

    /// Deletes one of the viewer's unattached uploads.
    async fn delete_attachment(
        &self,
        ctx: &Context<'_>,
        attachment_id: ID,
    ) -> async_graphql::Result<ID> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&attachment_id, "Attachment")?;
            Ok(ID(service(ctx)?
                .delete_attachment(&viewer, id)
                .await?
                .to_string()))
        })
        .await
    }

    /// Creates a bot (`bot:manage`); webhook bots get their signing secret once.
    async fn create_bot(
        &self,
        ctx: &Context<'_>,
        input: CreateBotInput,
    ) -> async_graphql::Result<BotWithSecret> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let (bot, signing_secret) = service(ctx)?
                .create_bot(
                    &viewer,
                    NewBot {
                        workspace_id: parse_id(&input.workspace_id, "Workspace")?,
                        kind: input.kind,
                        name: input.name,
                        description: input.description,
                        endpoint_url: input.endpoint_url,
                        trigger: Some(input.trigger),
                        agent_config: input.agent_config.map(|json| json.0),
                    },
                )
                .await?;
            Ok(BotWithSecret {
                bot: BotNode(bot),
                signing_secret,
            })
        })
        .await
    }

    /// Changes a bot (`bot:manage`). `disabled: true` stops its tokens and deliveries.
    // Each argument is a GraphQL argument of the field; async-graphql maps
    // them one to one, so the list cannot be grouped into a struct.
    #[allow(clippy::too_many_arguments)]
    async fn update_bot(
        &self,
        ctx: &Context<'_>,
        bot_id: ID,
        name: Option<String>,
        description: Option<String>,
        endpoint_url: Option<String>,
        trigger: Option<BotTrigger>,
        agent_config: Option<Json<serde_json::Value>>,
        disabled: Option<bool>,
    ) -> async_graphql::Result<BotNode> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&bot_id, "Bot")?;
            Ok(BotNode(
                service(ctx)?
                    .update_bot(
                        &viewer,
                        id,
                        BotChanges {
                            name,
                            description,
                            endpoint_url,
                            trigger,
                            agent_config: agent_config.map(|json| json.0),
                            disabled,
                        },
                    )
                    .await?,
            ))
        })
        .await
    }

    /// Deletes a bot (`bot:manage`).
    async fn delete_bot(&self, ctx: &Context<'_>, bot_id: ID) -> async_graphql::Result<ID> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&bot_id, "Bot")?;
            Ok(ID(service(ctx)?.delete_bot(&viewer, id).await?.to_string()))
        })
        .await
    }

    /// Creates a bot API token, returned once (`bot:manage`).
    async fn create_bot_token(
        &self,
        ctx: &Context<'_>,
        bot_id: ID,
    ) -> async_graphql::Result<BotTokenWithSecret> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&bot_id, "Bot")?;
            let (row, secret) = service(ctx)?.create_bot_token(&viewer, id).await?;
            Ok(BotTokenWithSecret {
                token: BotToken::from(row),
                secret,
            })
        })
        .await
    }

    /// Revokes a bot token (`bot:manage`).
    async fn revoke_bot_token(&self, ctx: &Context<'_>, token_id: ID) -> async_graphql::Result<ID> {
        run(async {
            let viewer = current_viewer(ctx).await?;
            let id = parse_id(&token_id, "Token")?;
            Ok(ID(service(ctx)?
                .revoke_bot_token(&viewer, id)
                .await?
                .to_string()))
        })
        .await
    }
}
