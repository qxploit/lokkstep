//! Conversations and their members: create, update, archive, delete, join,
//! leave, invite, remove, roles, direct messages, group DM conversion,
//! personal preferences, the sidebar and the channel browser.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use super::{
    ChatService,
    access::{ChannelContext, ManageAction, channel_not_found},
    bots, events,
    messages::{self, MembershipChange},
    model::{
        CHANNEL_COLUMNS, ChannelKind, ChannelRole, ChannelRow, MEMBER_COLUMNS, MemberRow,
        NotifyLevel, PostingPolicy, USER_COLUMNS, UserSummary,
    },
    permissions::{
        CHANNEL_CREATE_PRIVATE, CHANNEL_CREATE_PUBLIC, CHANNEL_INVITE, CHANNEL_JOIN,
        CHANNEL_MANAGE_ANY, CHANNEL_VIEW, DM_CREATE,
    },
    rules::{
        MAX_GROUP_DM_PARTICIPANTS, MAX_MEMBERS_PER_CALL, dm_key, dm_participants,
        normalize_channel_name, validate_channel_name, validate_channel_text,
    },
    scopes::{CHANNEL_RESOURCE, membership_role_key},
};
use crate::{
    AppError,
    auth::Viewer,
    events::DomainEvent,
    permissions::Decision,
    rbac::{
        ScopeKey, ScopeType,
        hooks::{ModuleMembershipChange, on_module_membership_changed},
    },
};

/// Longest topic and description, in characters.
const MAX_TOPIC_CHARS: usize = 250;
const MAX_DESCRIPTION_CHARS: usize = 1000;

fn validation(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Validation {
        code,
        message: message.into(),
    }
}

/// `CHANNEL_NAME_TAKEN` (HTTP 409): live channel names are unique per
/// workspace.
fn name_taken() -> AppError {
    AppError::Conflict {
        code: "CHANNEL_NAME_TAKEN",
        message: "A channel with this name already exists: pick another name.".into(),
    }
}

/// True when a database error is the unique index on live channel names.
fn is_name_conflict(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(db) if db.is_unique_violation()
        && db.constraint() == Some("channels_name_unique"))
}

/// Input of [`ChatService::create_channel`].
#[derive(Debug, Clone, Default)]
pub struct NewChannel {
    pub workspace_id: Uuid,
    /// `Public` or `Private`.
    pub kind: Option<ChannelKind>,
    pub name: String,
    pub topic: Option<String>,
    pub description: Option<String>,
    pub team_id: Option<Uuid>,
    pub member_ids: Vec<String>,
    pub posting_policy: Option<PostingPolicy>,
}

/// Input of [`ChatService::update_channel`]; `None` leaves a field as is.
#[derive(Debug, Clone, Default)]
pub struct ChannelChanges {
    pub expected_version: Option<i32>,
    pub name: Option<String>,
    pub topic: Option<String>,
    pub description: Option<String>,
    pub posting_policy: Option<PostingPolicy>,
    pub allow_thread_replies: Option<bool>,
    pub is_default: Option<bool>,
    /// Only `Private`, from a public channel.
    pub kind: Option<ChannelKind>,
}

/// Input of [`ChatService::set_preferences`]; `None` leaves a field as is.
#[derive(Debug, Clone, Default)]
pub struct MemberPreferences {
    pub notify_level: Option<NotifyLevel>,
    pub muted_until: Option<DateTime<Utc>>,
    pub clear_mute: bool,
    pub starred: Option<bool>,
    pub hidden: Option<bool>,
}

/// The viewer's conversations, as the chat sidebar shows them.
#[derive(Debug, Clone, Default)]
pub struct Sidebar {
    pub starred: Vec<ChannelContext>,
    /// Public and private channels the viewer is in (not archived), by name.
    pub channels: Vec<ChannelContext>,
    /// DMs and group DMs not hidden, most recent first.
    pub direct_messages: Vec<ChannelContext>,
    /// Followed threads with unread replies.
    pub unread_threads: i64,
}

// ------------------------------------------------------------------ storage

/// Locks a live channel row for the rest of the transaction.
pub(crate) async fn lock_channel(
    connection: &mut PgConnection,
    channel_id: Uuid,
) -> Result<ChannelRow, AppError> {
    sqlx::query_as(&format!(
        "SELECT {CHANNEL_COLUMNS} FROM channels c WHERE c.id = $1 AND c.deleted_at IS NULL FOR UPDATE"
    ))
    .bind(channel_id)
    .fetch_optional(connection)
    .await?
    .ok_or_else(channel_not_found)
}

/// Tells the access engine that channel membership rows changed: they are
/// implicit roles on the channel (audited, and the members' cached grants
/// are reloaded on their next check).
async fn membership_changed(
    connection: &mut PgConnection,
    channel: &ChannelRow,
    changes: &[ModuleMembershipChange],
    actor: &str,
) -> Result<(), AppError> {
    on_module_membership_changed(
        connection,
        channel.workspace_id,
        ScopeKey::new(ScopeType::Resource, channel.id),
        Some(CHANNEL_RESOURCE),
        changes,
        Some(actor),
    )
    .await
}

/// Adds people to a conversation; returns those who were not members yet.
/// They start with everything already in the channel marked as read.
async fn insert_members(
    connection: &mut PgConnection,
    channel: &ChannelRow,
    user_ids: &[String],
    role: ChannelRole,
    added_by: &str,
) -> Result<Vec<String>, AppError> {
    let added: Vec<String> = sqlx::query_scalar(
        "INSERT INTO channel_members (workspace_id, channel_id, user_id, role, added_by, last_read_seq)
         SELECT $1, $2, user_id, $4, $5, $6 FROM unnest($3::text[]) AS user_id
         ON CONFLICT (channel_id, user_id) DO NOTHING
         RETURNING user_id",
    )
    .bind(channel.workspace_id)
    .bind(channel.id)
    .bind(user_ids)
    .bind(role)
    .bind(added_by)
    .bind(channel.last_seq)
    .fetch_all(&mut *connection)
    .await?;
    let changes: Vec<ModuleMembershipChange> = added
        .iter()
        .map(|user_id| ModuleMembershipChange {
            user_id: user_id.clone(),
            before: None,
            after: Some(membership_role_key(role)),
        })
        .collect();
    membership_changed(connection, channel, &changes, added_by).await?;
    Ok(added)
}

/// Fails with INVALID_PARTICIPANT unless every id is a member of the
/// workspace and not a disabled or deleted bot.
async fn ensure_participants(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    user_ids: &[String],
) -> Result<(), AppError> {
    let valid: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM workspace_members wm
          WHERE wm.workspace_id = $1 AND wm.user_id = ANY($2)
            AND NOT EXISTS (
                SELECT 1 FROM bots b
                 WHERE b.user_id = wm.user_id
                   AND (b.disabled_at IS NOT NULL OR b.deleted_at IS NOT NULL))",
    )
    .bind(workspace_id)
    .bind(user_ids)
    .fetch_one(connection)
    .await?;
    if valid != user_ids.len() as i64 {
        return Err(validation(
            "INVALID_PARTICIPANT",
            "Everyone added must be a member of this workspace (and bots must be enabled).",
        ));
    }
    Ok(())
}

/// Live channel by name in a workspace.
async fn find_by_name(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    name: &str,
) -> Result<Option<ChannelRow>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {CHANNEL_COLUMNS} FROM channels c
          WHERE c.workspace_id = $1 AND c.name = $2 AND c.deleted_at IS NULL"
    ))
    .bind(workspace_id)
    .bind(name)
    .fetch_optional(connection)
    .await?)
}

/// Deduplicates ids and enforces the per-call limit.
fn clean_user_ids(user_ids: &[String]) -> Result<Vec<String>, AppError> {
    let mut ids: Vec<String> = user_ids
        .iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    ids.sort();
    ids.dedup();
    if ids.len() > MAX_MEMBERS_PER_CALL {
        return Err(validation(
            "TOO_MANY_ITEMS",
            "Add at most 500 people at a time.",
        ));
    }
    Ok(ids)
}

// ---------------------------------------------------------------- use cases

impl ChatService<'_> {
    /// Creates a public or private channel; the creator becomes its admin.
    /// Needs `channel:create_public` or `channel:create_private`.
    pub async fn create_channel(
        &self,
        viewer: &Viewer,
        input: NewChannel,
    ) -> Result<ChannelRow, AppError> {
        let kind = input.kind.unwrap_or(ChannelKind::Public);
        let permission = match kind {
            ChannelKind::Public => CHANNEL_CREATE_PUBLIC,
            ChannelKind::Private => CHANNEL_CREATE_PRIVATE,
            _ => {
                return Err(AppError::BadRequest(
                    "Use openDirectMessage for direct messages.".into(),
                ));
            }
        };
        let name = normalize_channel_name(&input.name);
        validate_channel_name(&name)?;
        let topic = validate_channel_text(
            "topic",
            input.topic.as_deref().unwrap_or(""),
            MAX_TOPIC_CHARS,
        )?;
        let description = validate_channel_text(
            "description",
            input.description.as_deref().unwrap_or(""),
            MAX_DESCRIPTION_CHARS,
        )?;
        match input.team_id {
            // A team channel needs the create permission on the team (a
            // grant on the workspace covers every team).
            Some(team_id) => {
                self.require(viewer, input.workspace_id, CHANNEL_VIEW)
                    .await?;
                let team_exists: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM groups
                                     WHERE id = $1 AND workspace_id = $2 AND kind = 'team'
                                       AND deleted_at IS NULL)",
                )
                .bind(team_id)
                .bind(input.workspace_id)
                .fetch_one(self.db)
                .await?;
                if !team_exists {
                    return Err(validation(
                        "TEAM_NOT_FOUND",
                        "This team does not exist in the workspace.",
                    ));
                }
                crate::permissions::require(
                    self.authorizer,
                    viewer,
                    permission,
                    crate::permissions::Scope::Team {
                        workspace_id: input.workspace_id,
                        team_id,
                    },
                )
                .await?;
            }
            None => self.require(viewer, input.workspace_id, permission).await?,
        }
        let others: Vec<String> = clean_user_ids(&input.member_ids)?
            .into_iter()
            .filter(|id| *id != viewer.user_id)
            .collect();

        let mut tx = self.db.begin().await?;
        ensure_participants(&mut tx, input.workspace_id, &others).await?;
        if find_by_name(&mut tx, input.workspace_id, &name)
            .await?
            .is_some()
        {
            return Err(name_taken());
        }
        let inserted = sqlx::query_as::<_, ChannelRow>(&format!(
            "INSERT INTO channels AS c (workspace_id, kind, name, topic, description, team_id, posting_policy, created_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             RETURNING {CHANNEL_COLUMNS}"
        ))
        .bind(input.workspace_id)
        .bind(kind)
        .bind(&name)
        .bind(&topic)
        .bind(&description)
        .bind(input.team_id)
        .bind(input.posting_policy.unwrap_or(PostingPolicy::Everyone))
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await;
        let channel = match inserted {
            Ok(channel) => channel,
            Err(error) if is_name_conflict(&error) => return Err(name_taken()),
            Err(error) => return Err(error.into()),
        };
        insert_members(
            &mut tx,
            &channel,
            std::slice::from_ref(&viewer.user_id),
            ChannelRole::Admin,
            &viewer.user_id,
        )
        .await?;
        insert_members(
            &mut tx,
            &channel,
            &others,
            ChannelRole::Member,
            &viewer.user_id,
        )
        .await?;
        let mut member_ids = others.clone();
        member_ids.push(viewer.user_id.clone());
        let event = events::record(
            &mut tx,
            channel.workspace_id,
            events::CHANNEL_CREATED,
            json!({
                "channelId": channel.id,
                "channelKind": channel.kind,
                "name": channel.name,
                "memberIds": member_ids,
                "createdBy": viewer.user_id,
            }),
        )
        .await?;
        bots::enqueue_member_joined(&mut tx, &channel, &others, event.id).await?;
        let published = vec![event];
        let channel = lock_channel(&mut tx, channel.id).await?;
        tx.commit().await?;
        self.publish(published).await;
        Ok(channel)
    }

    /// Changes a channel's settings (channel admins, or `channel:manage`).
    /// Turning a public channel private is allowed; the reverse is not.
    pub async fn update_channel(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        changes: ChannelChanges,
    ) -> Result<ChannelRow, AppError> {
        let context = self
            .manageable_channel(viewer, channel_id, ManageAction::Settings)
            .await?;
        if changes.is_default.is_some() {
            self.require(viewer, context.channel.workspace_id, CHANNEL_MANAGE_ANY)
                .await?;
        }
        let mut tx = self.db.begin().await?;
        let current = lock_channel(&mut tx, channel_id).await?;
        if let Some(expected) = changes.expected_version
            && expected != current.version
        {
            return Err(AppError::Conflict {
                code: "VERSION_CONFLICT",
                message: "Someone changed this channel meanwhile: reload and try again.".into(),
            });
        }
        let mut updated = current.clone();
        let mut changed: Vec<&str> = Vec::new();
        if let Some(raw) = &changes.name {
            let name = normalize_channel_name(raw);
            validate_channel_name(&name)?;
            if current.name.as_deref() != Some(name.as_str()) {
                if find_by_name(&mut tx, current.workspace_id, &name)
                    .await?
                    .is_some()
                {
                    return Err(name_taken());
                }
                updated.name = Some(name);
                changed.push("name");
            }
        }
        if let Some(topic) = &changes.topic {
            updated.topic = validate_channel_text("topic", topic, MAX_TOPIC_CHARS)?;
            changed.push("topic");
        }
        if let Some(description) = &changes.description {
            updated.description =
                validate_channel_text("description", description, MAX_DESCRIPTION_CHARS)?;
            changed.push("description");
        }
        if let Some(policy) = changes.posting_policy {
            updated.posting_policy = policy;
            changed.push("postingPolicy");
        }
        if let Some(allow) = changes.allow_thread_replies {
            updated.allow_thread_replies = allow;
            changed.push("allowThreadReplies");
        }
        if let Some(kind) = changes.kind
            && kind != current.kind
        {
            if !(current.kind == ChannelKind::Public && kind == ChannelKind::Private) {
                return Err(AppError::BadRequest(
                    "A public channel can be made private; other kind changes are not possible."
                        .into(),
                ));
            }
            if current.is_default {
                return Err(validation(
                    "DEFAULT_CHANNEL",
                    "The default channel stays public.",
                ));
            }
            updated.kind = kind;
            changed.push("kind");
        }
        if let Some(is_default) = changes.is_default {
            if is_default && updated.kind != ChannelKind::Public {
                return Err(AppError::BadRequest(
                    "Only public channels can be default.".into(),
                ));
            }
            updated.is_default = is_default;
            changed.push("isDefault");
        }
        if changed.is_empty() {
            tx.commit().await?;
            return Ok(current);
        }
        let saved = sqlx::query_as::<_, ChannelRow>(&format!(
            "UPDATE channels c
                SET name = $2, topic = $3, description = $4, posting_policy = $5,
                    allow_thread_replies = $6, is_default = $7, kind = $8,
                    version = version + 1, updated_at = now()
              WHERE c.id = $1
             RETURNING {CHANNEL_COLUMNS}"
        ))
        .bind(channel_id)
        .bind(&updated.name)
        .bind(&updated.topic)
        .bind(&updated.description)
        .bind(updated.posting_policy)
        .bind(updated.allow_thread_replies)
        .bind(updated.is_default)
        .bind(updated.kind)
        .fetch_one(&mut *tx)
        .await;
        let saved = match saved {
            Ok(saved) => saved,
            Err(error) if is_name_conflict(&error) => return Err(name_taken()),
            Err(error) => return Err(error.into()),
        };
        let event = events::record(
            &mut tx,
            saved.workspace_id,
            events::CHANNEL_UPDATED,
            json!({
                "channelId": saved.id,
                "channelKind": saved.kind,
                "changed": changed,
                "name": saved.name,
                "previousKind": current.kind,
                "updatedBy": viewer.user_id,
            }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(saved)
    }

    /// Archives or unarchives a channel. The default channel cannot be
    /// archived. Archived channels stay readable but nobody can post.
    pub async fn set_archived(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        archived: bool,
    ) -> Result<ChannelRow, AppError> {
        self.manageable_channel(viewer, channel_id, ManageAction::MembersAndArchive)
            .await?;
        let mut tx = self.db.begin().await?;
        let current = lock_channel(&mut tx, channel_id).await?;
        if archived && current.is_default {
            return Err(validation(
                "DEFAULT_CHANNEL",
                "The default channel cannot be archived.",
            ));
        }
        if current.is_archived() == archived {
            tx.commit().await?;
            return Ok(current);
        }
        let saved = sqlx::query_as::<_, ChannelRow>(&format!(
            "UPDATE channels c
                SET archived_at = CASE WHEN $2 THEN now() END,
                    archived_by = CASE WHEN $2 THEN $3 END,
                    version = version + 1, updated_at = now()
              WHERE c.id = $1
             RETURNING {CHANNEL_COLUMNS}"
        ))
        .bind(channel_id)
        .bind(archived)
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await?;
        let event = events::record(
            &mut tx,
            saved.workspace_id,
            if archived {
                events::CHANNEL_ARCHIVED
            } else {
                events::CHANNEL_UNARCHIVED
            },
            json!({ "channelId": saved.id, "channelKind": saved.kind, "by": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(saved)
    }

    /// Soft-deletes a channel that is archived or empty. Its name becomes
    /// free again; messages go with it at the purge.
    pub async fn delete_channel(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
    ) -> Result<Uuid, AppError> {
        self.manageable_channel(viewer, channel_id, ManageAction::MembersAndArchive)
            .await?;
        let mut tx = self.db.begin().await?;
        let current = lock_channel(&mut tx, channel_id).await?;
        if current.is_default {
            return Err(validation(
                "DEFAULT_CHANNEL",
                "The default channel cannot be deleted.",
            ));
        }
        if !current.is_archived() && current.last_seq > 0 {
            return Err(validation(
                "CHANNEL_NOT_ARCHIVED",
                "Archive this channel before deleting it.",
            ));
        }
        sqlx::query(
            "UPDATE channels SET deleted_at = now(), deleted_by = $2, updated_at = now(), version = version + 1
              WHERE id = $1",
        )
        .bind(channel_id)
        .bind(&viewer.user_id)
        .execute(&mut *tx)
        .await?;
        let event = events::record(
            &mut tx,
            current.workspace_id,
            events::CHANNEL_DELETED,
            json!({ "channelId": channel_id, "channelKind": current.kind, "deletedBy": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(channel_id)
    }

    /// Joins a public channel (idempotent). Needs `channel:join`.
    pub async fn join_channel(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
    ) -> Result<ChannelRow, AppError> {
        let context = self.readable_channel(viewer, channel_id).await?;
        if context.is_member() {
            return Ok(context.channel);
        }
        if context.channel.kind != ChannelKind::Public {
            return Err(channel_not_found());
        }
        self.require_in_channel(viewer, &context.channel, CHANNEL_JOIN)
            .await?;
        if context.channel.is_archived() {
            return Err(validation("ARCHIVED", "This channel is archived."));
        }
        let mut tx = self.db.begin().await?;
        let channel = lock_channel(&mut tx, channel_id).await?;
        let added = insert_members(
            &mut tx,
            &channel,
            std::slice::from_ref(&viewer.user_id),
            ChannelRole::Member,
            &viewer.user_id,
        )
        .await?;
        let published = self
            .after_members_added(&mut tx, &channel, &added, &viewer.user_id)
            .await?;
        let channel = lock_channel(&mut tx, channel_id).await?;
        tx.commit().await?;
        self.publish(published).await;
        Ok(channel)
    }

    /// Events, system message and bot deliveries after people joined.
    async fn after_members_added(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        channel: &ChannelRow,
        added: &[String],
        actor: &str,
    ) -> Result<Vec<DomainEvent>, AppError> {
        if added.is_empty() {
            return Ok(Vec::new());
        }
        let joined = events::record(
            tx,
            channel.workspace_id,
            events::MEMBER_JOINED,
            json!({
                "channelId": channel.id,
                "channelKind": channel.kind,
                "userIds": added,
                "addedBy": actor,
            }),
        )
        .await?;
        bots::enqueue_member_joined(tx, channel, added, joined.id).await?;
        let mut published = vec![joined];
        published.extend(
            messages::post_membership_message(tx, channel, MembershipChange::Joined, added, actor)
                .await?,
        );
        Ok(published)
    }

    /// Leaves a channel. DMs cannot be left, only hidden.
    pub async fn leave_channel(&self, viewer: &Viewer, channel_id: Uuid) -> Result<Uuid, AppError> {
        let context = self.readable_channel(viewer, channel_id).await?;
        if context.channel.kind.is_direct() {
            return Err(validation(
                "DM_IMMUTABLE",
                "Direct messages cannot be left: hide them from the sidebar instead.",
            ));
        }
        if !context.is_member() {
            return Ok(channel_id);
        }
        self.remove_members_now(
            &context.channel,
            std::slice::from_ref(&viewer.user_id),
            &viewer.user_id,
        )
        .await?;
        Ok(channel_id)
    }

    /// Deletes memberships, posts the system message and records the event.
    async fn remove_members_now(
        &self,
        channel: &ChannelRow,
        user_ids: &[String],
        actor: &str,
    ) -> Result<(), AppError> {
        let mut tx = self.db.begin().await?;
        let channel = lock_channel(&mut tx, channel.id).await?;
        let removed_rows: Vec<(String, ChannelRole)> = sqlx::query_as(
            "DELETE FROM channel_members WHERE channel_id = $1 AND user_id = ANY($2)
             RETURNING user_id, role",
        )
        .bind(channel.id)
        .bind(user_ids)
        .fetch_all(&mut *tx)
        .await?;
        let changes: Vec<ModuleMembershipChange> = removed_rows
            .iter()
            .map(|(user_id, role)| ModuleMembershipChange {
                user_id: user_id.clone(),
                before: Some(membership_role_key(*role)),
                after: None,
            })
            .collect();
        membership_changed(&mut tx, &channel, &changes, actor).await?;
        let removed: Vec<String> = removed_rows
            .into_iter()
            .map(|(user_id, _)| user_id)
            .collect();
        if removed.is_empty() {
            tx.commit().await?;
            return Ok(());
        }
        let mut published = vec![
            events::record(
                &mut tx,
                channel.workspace_id,
                events::MEMBER_LEFT,
                json!({
                    "channelId": channel.id,
                    "channelKind": channel.kind,
                    "userIds": removed,
                    "removedBy": actor,
                }),
            )
            .await?,
        ];
        published.extend(
            messages::post_membership_message(
                &mut tx,
                &channel,
                MembershipChange::Left,
                &removed,
                actor,
            )
            .await?,
        );
        tx.commit().await?;
        self.publish(published).await;
        Ok(())
    }

    /// Adds people to a channel (at most 500 per call). Needs
    /// `channel:invite`; private channels also need the inviter to be in
    /// them. Bots join channels only this way.
    pub async fn add_members(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        user_ids: &[String],
    ) -> Result<ChannelRow, AppError> {
        let user_ids = clean_user_ids(user_ids)?;
        let context = self.readable_channel(viewer, channel_id).await?;
        if context.channel.kind.is_direct() {
            return Err(validation(
                "DM_IMMUTABLE",
                "Group DM members are fixed: open a new group DM, or convert it into a private channel.",
            ));
        }
        self.require_in_channel(viewer, &context.channel, CHANNEL_INVITE)
            .await?;
        if !context.is_member() && !self.manages_channel(viewer, &context).await? {
            return Err(validation(
                "NOT_A_MEMBER",
                "Join this channel before inviting people.",
            ));
        }
        if context.channel.is_archived() {
            return Err(validation("ARCHIVED", "This channel is archived."));
        }
        let mut tx = self.db.begin().await?;
        let channel = lock_channel(&mut tx, channel_id).await?;
        ensure_participants(&mut tx, channel.workspace_id, &user_ids).await?;
        let added = insert_members(
            &mut tx,
            &channel,
            &user_ids,
            ChannelRole::Member,
            &viewer.user_id,
        )
        .await?;
        let published = self
            .after_members_added(&mut tx, &channel, &added, &viewer.user_id)
            .await?;
        let channel = lock_channel(&mut tx, channel_id).await?;
        tx.commit().await?;
        self.publish(published).await;
        Ok(channel)
    }

    /// Removes someone from a channel (channel admins, `channel:manage`,
    /// or `channel:manage_any`). Not in DMs.
    pub async fn remove_member(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        user_id: &str,
    ) -> Result<ChannelRow, AppError> {
        let context = self
            .manageable_channel(viewer, channel_id, ManageAction::MembersAndArchive)
            .await?;
        if self.membership(channel_id, user_id).await?.is_none() {
            return Err(validation(
                "NOT_A_MEMBER",
                "This person is not in the channel.",
            ));
        }
        self.remove_members_now(&context.channel, &[user_id.to_string()], &viewer.user_id)
            .await?;
        self.find_channel(channel_id)
            .await?
            .ok_or_else(channel_not_found)
    }

    /// Makes a member channel admin or plain member.
    pub async fn set_member_role(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        user_id: &str,
        role: ChannelRole,
    ) -> Result<MemberRow, AppError> {
        let context = self
            .manageable_channel(viewer, channel_id, ManageAction::Settings)
            .await?;
        let mut tx = self.db.begin().await?;
        let updated: Option<(MemberRow, ChannelRole)> = {
            let previous: Option<ChannelRole> = sqlx::query_scalar(
                "SELECT role FROM channel_members WHERE channel_id = $1 AND user_id = $2 FOR UPDATE",
            )
            .bind(channel_id)
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?;
            match previous {
                None => None,
                Some(previous) => {
                    let member: MemberRow = sqlx::query_as(&format!(
                        "UPDATE channel_members cm SET role = $3
                          WHERE cm.channel_id = $1 AND cm.user_id = $2
                         RETURNING {MEMBER_COLUMNS}"
                    ))
                    .bind(channel_id)
                    .bind(user_id)
                    .bind(role)
                    .fetch_one(&mut *tx)
                    .await?;
                    Some((member, previous))
                }
            }
        };
        let Some((member, previous)) = updated else {
            return Err(validation(
                "NOT_A_MEMBER",
                "This person is not in the channel.",
            ));
        };
        let mut published = Vec::new();
        if previous != role {
            membership_changed(
                &mut tx,
                &context.channel,
                &[ModuleMembershipChange {
                    user_id: user_id.to_string(),
                    before: Some(membership_role_key(previous)),
                    after: Some(membership_role_key(role)),
                }],
                &viewer.user_id,
            )
            .await?;
            published.push(
                events::record(
                    &mut tx,
                    context.channel.workspace_id,
                    events::MEMBER_ROLE_CHANGED,
                    json!({
                        "channelId": channel_id,
                        "userId": user_id,
                        "role": role,
                        "previousRole": previous,
                        "changedBy": viewer.user_id,
                    }),
                )
                .await?,
            );
        }
        tx.commit().await?;
        self.publish(published).await;
        Ok(member)
    }

    /// Opens the DM or group DM with exactly these users plus the viewer, or
    /// returns the existing one (and shows it again if it was hidden).
    pub async fn open_direct_message(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        user_ids: &[String],
    ) -> Result<ChannelRow, AppError> {
        self.require(viewer, workspace_id, DM_CREATE).await?;
        let participants = dm_participants(&viewer.user_id, user_ids);
        if participants.len() > MAX_GROUP_DM_PARTICIPANTS {
            return Err(validation(
                "GROUP_DM_TOO_LARGE",
                "A group DM has at most 16 people: create a private channel instead.",
            ));
        }
        let key = dm_key(&participants);
        let kind = if participants.len() <= 2 {
            ChannelKind::Dm
        } else {
            ChannelKind::GroupDm
        };
        let mut tx = self.db.begin().await?;
        ensure_participants(&mut tx, workspace_id, &participants).await?;
        let existing: Option<ChannelRow> = sqlx::query_as(&format!(
            "SELECT {CHANNEL_COLUMNS} FROM channels c
              WHERE c.workspace_id = $1 AND c.dm_key = $2 AND c.deleted_at IS NULL"
        ))
        .bind(workspace_id)
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(channel) = existing {
            sqlx::query("UPDATE channel_members SET hidden_at = NULL WHERE channel_id = $1 AND user_id = $2")
                .bind(channel.id)
                .bind(&viewer.user_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(channel);
        }
        let inserted = sqlx::query_as::<_, ChannelRow>(&format!(
            "INSERT INTO channels AS c (workspace_id, kind, dm_key, created_by)
             VALUES ($1, $2, $3, $4)
             RETURNING {CHANNEL_COLUMNS}"
        ))
        .bind(workspace_id)
        .bind(kind)
        .bind(&key)
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await;
        let channel = match inserted {
            Ok(channel) => channel,
            // Opened by someone else at the same moment: use theirs.
            Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
                drop(tx);
                return sqlx::query_as(&format!(
                    "SELECT {CHANNEL_COLUMNS} FROM channels c
                      WHERE c.workspace_id = $1 AND c.dm_key = $2 AND c.deleted_at IS NULL"
                ))
                .bind(workspace_id)
                .bind(&key)
                .fetch_one(self.db)
                .await
                .map_err(AppError::from);
            }
            Err(error) => return Err(error.into()),
        };
        insert_members(
            &mut tx,
            &channel,
            &participants,
            ChannelRole::Member,
            &viewer.user_id,
        )
        .await?;
        let created = events::record(
            &mut tx,
            workspace_id,
            events::CHANNEL_CREATED,
            json!({
                "channelId": channel.id,
                "channelKind": channel.kind,
                "memberIds": participants,
                "createdBy": viewer.user_id,
            }),
        )
        .await?;
        let others: Vec<String> = participants
            .iter()
            .filter(|id| **id != viewer.user_id)
            .cloned()
            .collect();
        bots::enqueue_member_joined(&mut tx, &channel, &others, created.id).await?;
        let published = vec![created];
        let channel = lock_channel(&mut tx, channel.id).await?;
        tx.commit().await?;
        self.publish(published).await;
        Ok(channel)
    }

    /// Creates a private channel with the members of a group DM; the new
    /// channel links back to it (`converted_from_id`). The group DM stays.
    pub async fn convert_group_dm(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        name: &str,
    ) -> Result<ChannelRow, AppError> {
        let context = self.readable_channel(viewer, channel_id).await?;
        if context.channel.kind != ChannelKind::GroupDm {
            return Err(AppError::BadRequest(
                "Only group DMs can be converted.".into(),
            ));
        }
        let members: Vec<String> = sqlx::query_scalar(
            "SELECT user_id FROM channel_members WHERE channel_id = $1 ORDER BY user_id",
        )
        .bind(channel_id)
        .fetch_all(self.db)
        .await?;
        let created = self
            .create_channel(
                viewer,
                NewChannel {
                    workspace_id: context.channel.workspace_id,
                    kind: Some(ChannelKind::Private),
                    name: name.to_string(),
                    member_ids: members,
                    ..NewChannel::default()
                },
            )
            .await?;
        Ok(sqlx::query_as(&format!(
            "UPDATE channels c SET converted_from_id = $2 WHERE c.id = $1 RETURNING {CHANNEL_COLUMNS}"
        ))
        .bind(created.id)
        .bind(channel_id)
        .fetch_one(self.db)
        .await?)
    }

    /// Personal settings of the viewer in a conversation.
    pub async fn set_preferences(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        preferences: MemberPreferences,
    ) -> Result<MemberRow, AppError> {
        let context = self.readable_channel(viewer, channel_id).await?;
        if !context.is_member() {
            return Err(validation("NOT_A_MEMBER", "Join this channel first."));
        }
        let member: MemberRow = sqlx::query_as(&format!(
            "UPDATE channel_members cm
                SET notify_level = coalesce($3, cm.notify_level),
                    muted_until = CASE WHEN $5 THEN NULL ELSE coalesce($4, cm.muted_until) END,
                    starred_at = CASE WHEN $6 IS NULL THEN cm.starred_at
                                      WHEN $6 THEN coalesce(cm.starred_at, now()) END,
                    hidden_at = CASE WHEN $7 IS NULL THEN cm.hidden_at
                                     WHEN $7 THEN now() END
              WHERE cm.channel_id = $1 AND cm.user_id = $2
             RETURNING {MEMBER_COLUMNS}"
        ))
        .bind(channel_id)
        .bind(&viewer.user_id)
        .bind(preferences.notify_level)
        .bind(preferences.muted_until)
        .bind(preferences.clear_mute)
        .bind(preferences.starred)
        .bind(preferences.hidden)
        .fetch_one(self.db)
        .await?;
        self.publish_read_state(context.channel.workspace_id, &viewer.user_id, &[channel_id])
            .await;
        Ok(member)
    }

    /// The viewer's sidebar in a workspace.
    pub async fn sidebar(&self, viewer: &Viewer, workspace_id: Uuid) -> Result<Sidebar, AppError> {
        self.require(viewer, workspace_id, CHANNEL_VIEW).await?;
        let memberships: Vec<MemberRow> = sqlx::query_as(&format!(
            "SELECT {MEMBER_COLUMNS} FROM channel_members cm
              WHERE cm.workspace_id = $1 AND cm.user_id = $2"
        ))
        .bind(workspace_id)
        .bind(&viewer.user_id)
        .fetch_all(self.db)
        .await?;
        let ids: Vec<Uuid> = memberships.iter().map(|m| m.channel_id).collect();
        let channels: Vec<ChannelRow> = sqlx::query_as(&format!(
            "SELECT {CHANNEL_COLUMNS} FROM channels c WHERE c.id = ANY($1) AND c.deleted_at IS NULL"
        ))
        .bind(&ids)
        .fetch_all(self.db)
        .await?;
        let mut by_id: HashMap<Uuid, ChannelRow> =
            channels.into_iter().map(|c| (c.id, c)).collect();
        let mut sidebar = Sidebar::default();
        for membership in memberships {
            let Some(channel) = by_id.remove(&membership.channel_id) else {
                continue;
            };
            let context = ChannelContext {
                channel,
                membership: Some(membership),
            };
            let member = context.membership.as_ref().expect("set above");
            if member.starred_at.is_some() {
                sidebar.starred.push(context.clone());
            }
            if context.channel.kind.is_direct() {
                let hidden = member.hidden_at.is_some_and(|hidden| {
                    context
                        .channel
                        .last_message_at
                        .is_none_or(|last| last <= hidden)
                });
                if !hidden {
                    sidebar.direct_messages.push(context);
                }
            } else if !context.channel.is_archived() {
                sidebar.channels.push(context);
            }
        }
        let starred_at = |c: &ChannelContext| c.membership.as_ref().and_then(|m| m.starred_at);
        sidebar.starred.sort_by_key(starred_at);
        sidebar
            .channels
            .sort_by(|a, b| a.channel.name.cmp(&b.channel.name));
        sidebar.direct_messages.sort_by(|a, b| {
            b.channel
                .last_message_at
                .unwrap_or(b.channel.created_at)
                .cmp(&a.channel.last_message_at.unwrap_or(a.channel.created_at))
        });
        sidebar.unread_threads = self.unread_thread_count(viewer, workspace_id).await?;
        Ok(sidebar)
    }

    /// Channels of the browser, by name: public channels, private ones the
    /// viewer is in, and (with `channel:manage_any`) every private channel
    /// by name only. `after` is the last name of the previous page.
    pub async fn browse_channels(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        search: Option<&str>,
        include_archived: bool,
        after_name: Option<&str>,
        limit: i64,
    ) -> Result<(Vec<ChannelRow>, bool), AppError> {
        self.require(viewer, workspace_id, CHANNEL_VIEW).await?;
        let sees_all_private = self
            .allows(viewer, workspace_id, CHANNEL_MANAGE_ANY)
            .await?;
        let pattern = search
            .map(|s| {
                normalize_channel_name(s)
                    .replace('%', "")
                    .replace('_', "\\_")
            })
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{s}%"));
        let mut rows: Vec<ChannelRow> = sqlx::query_as(&format!(
            "SELECT {CHANNEL_COLUMNS} FROM channels c
              WHERE c.workspace_id = $1 AND c.deleted_at IS NULL
                AND c.kind IN ('public', 'private')
                AND (c.kind = 'public' OR $2
                     OR EXISTS (SELECT 1 FROM channel_members cm
                                 WHERE cm.channel_id = c.id AND cm.user_id = $3))
                AND ($4 OR c.archived_at IS NULL)
                AND ($5::text IS NULL OR c.name LIKE $5)
                AND ($6::text IS NULL OR c.name > $6)
              ORDER BY c.name
              LIMIT $7"
        ))
        .bind(workspace_id)
        .bind(sees_all_private)
        .bind(&viewer.user_id)
        .bind(include_archived)
        .bind(pattern)
        .bind(after_name)
        .bind(limit + 1)
        .fetch_all(self.db)
        .await?;
        let has_next = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        Ok((rows, has_next))
    }

    /// A channel by name, if the viewer may see it.
    pub async fn channel_by_name(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        name: &str,
    ) -> Result<Option<ChannelContext>, AppError> {
        if self.decision(viewer, workspace_id, CHANNEL_VIEW).await? == Decision::DenyNotMember {
            return Err(channel_not_found());
        }
        let mut connection = self.db.acquire().await?;
        let Some(channel) =
            find_by_name(&mut connection, workspace_id, &normalize_channel_name(name)).await?
        else {
            return Ok(None);
        };
        drop(connection);
        match self.readable_channel(viewer, channel.id).await {
            Ok(context) => Ok(Some(context)),
            Err(AppError::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Members of a conversation with their user details, ordered by user
    /// id; `after` is the last user id of the previous page.
    pub async fn channel_members(
        &self,
        channel_id: Uuid,
        search: Option<&str>,
        after_user_id: Option<&str>,
        limit: i64,
    ) -> Result<(Vec<(MemberRow, UserSummary)>, bool), AppError> {
        #[derive(sqlx::FromRow)]
        struct Row {
            #[sqlx(flatten)]
            member: MemberRow,
            #[sqlx(flatten)]
            user: UserSummary,
        }
        let pattern = search
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{}%", s.replace('%', "").replace('_', "\\_")));
        let mut rows: Vec<Row> = sqlx::query_as(&format!(
            "SELECT {MEMBER_COLUMNS}, {USER_COLUMNS}
               FROM channel_members cm JOIN users u ON u.id = cm.user_id
              WHERE cm.channel_id = $1
                AND ($2::text IS NULL OR u.display_name ILIKE $2 OR u.email ILIKE $2)
                AND ($3::text IS NULL OR cm.user_id > $3)
              ORDER BY cm.user_id
              LIMIT $4"
        ))
        .bind(channel_id)
        .bind(pattern)
        .bind(after_user_id)
        .bind(limit + 1)
        .fetch_all(self.db)
        .await?;
        let has_next = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        Ok((
            rows.into_iter().map(|r| (r.member, r.user)).collect(),
            has_next,
        ))
    }

    /// Ids of every member of a conversation.
    pub async fn member_ids(&self, channel_id: Uuid) -> Result<Vec<String>, AppError> {
        Ok(
            sqlx::query_scalar("SELECT user_id FROM channel_members WHERE channel_id = $1")
                .bind(channel_id)
                .fetch_all(self.db)
                .await?,
        )
    }
}
