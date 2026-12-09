//! Who may read, post in and manage a conversation.
//!
//! Two layers, as in spec 03 section 6:
//! 1. **Role grants**, asked through the app's
//!    [`crate::permissions::Authorizer`] on the channel itself
//!    (`Scope::Resource { "channel" }`, see [`channel_scope`]) for
//!    everything about one conversation, or at workspace scope for the rest
//!    (create, DMs, uploads, bots, `channel:manage_any`). Chat registers its
//!    channels with the access engine ([`super::scopes`]), so the engine
//!    applies membership (`channel_admin` / `channel_member` roles) and the
//!    privacy rule: private channels, DMs and group DMs only take grants
//!    made on them, so even workspace owners do not read them. An outsider
//!    gets NOT_FOUND, never FORBIDDEN.
//! 2. **Conversation rules** decided here: posting needs membership,
//!    archived channels are read-only, announcement channels restrict root
//!    messages, DMs are never managed, `channel:manage_any` archives and
//!    manages members of private channels without reading them.
//!
//! The rule functions are pure ([`can_manage`], [`check_post`]) and unit
//! tested; the service methods load the facts and call them.

use uuid::Uuid;

use super::{
    ChatService,
    model::{
        CHANNEL_COLUMNS, ChannelKind, ChannelRole, ChannelRow, MEMBER_COLUMNS, MemberRow,
        PostingPolicy,
    },
    permissions::{CHANNEL_MANAGE, CHANNEL_MANAGE_ANY, CHANNEL_POST, CHANNEL_VIEW},
    scopes::CHANNEL_RESOURCE,
};
use crate::{
    AppError,
    auth::Viewer,
    permissions::{Decision, Permission, Scope},
};

/// A conversation with the viewer's membership in it.
#[derive(Debug, Clone)]
pub struct ChannelContext {
    pub channel: ChannelRow,
    pub membership: Option<MemberRow>,
}

impl ChannelContext {
    pub fn is_member(&self) -> bool {
        self.membership.is_some()
    }

    pub fn role(&self) -> Option<ChannelRole> {
        self.membership.as_ref().map(|m| m.role)
    }
}

/// What a management operation touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManageAction {
    /// Name, topic, description, posting policy, kind, member roles.
    Settings,
    /// Archive, unarchive, delete, remove members.
    MembersAndArchive,
}

/// May someone manage this channel? `manage` is whether the viewer holds
/// `channel:manage` on the channel itself (channel admins do; workspace
/// admins do on public channels; the privacy rule keeps them out of private
/// ones). Holders of `channel:manage_any` (workspace) may archive private
/// channels and manage their members without being in them, but not rename
/// them or read them. DMs are never managed (callers answer DM_IMMUTABLE
/// first).
pub fn can_manage(action: ManageAction, kind: ChannelKind, manage: bool, manage_any: bool) -> bool {
    if kind.is_direct() {
        return false;
    }
    match action {
        ManageAction::Settings => manage,
        ManageAction::MembersAndArchive => manage || manage_any,
    }
}

fn validation(code: &'static str, message: &str) -> AppError {
    AppError::Validation {
        code,
        message: message.to_string(),
    }
}

/// May the viewer post here? `is_reply` is true for thread replies;
/// `can_post` is the `channel:post` grant on the channel; `manages_channel`
/// is the `channel:manage` grant on the channel (channel admins hold it).
pub fn check_post(
    channel: &ChannelRow,
    is_member: bool,
    is_reply: bool,
    can_post: bool,
    manages_channel: bool,
) -> Result<(), AppError> {
    if !is_member {
        return Err(validation(
            "NOT_A_MEMBER",
            "Join this channel to post in it.",
        ));
    }
    if channel.is_archived() {
        return Err(validation(
            "ARCHIVED",
            "This channel is archived: unarchive it to post.",
        ));
    }
    if !can_post {
        return Err(AppError::Forbidden(format!(
            "You do not have the `{}` permission in this channel.",
            CHANNEL_POST.name()
        )));
    }
    if is_reply && !channel.allow_thread_replies {
        return Err(validation(
            "THREADS_DISABLED",
            "Thread replies are turned off in this channel.",
        ));
    }
    if !is_reply && channel.posting_policy == PostingPolicy::Admins && !manages_channel {
        return Err(validation(
            "POSTING_RESTRICTED",
            "Only channel admins post in this channel; you can reply in threads and react.",
        ));
    }
    Ok(())
}

/// NOT_FOUND for a conversation the viewer may not know about.
pub fn channel_not_found() -> AppError {
    AppError::NotFound("Channel not found.".into())
}

/// The access scope of one conversation: a `channel` resource.
pub fn channel_scope(channel: &ChannelRow) -> Scope {
    Scope::Resource {
        workspace_id: channel.workspace_id,
        resource_type: CHANNEL_RESOURCE,
        resource_id: channel.id,
    }
}

impl ChatService<'_> {
    /// The authorizer's decision for a chat permission at workspace scope
    /// (create, DMs, uploads, bots, `channel:manage_any`, lists).
    pub async fn decision(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        permission: Permission,
    ) -> Result<Decision, AppError> {
        self.authorizer
            .check(viewer, permission, Scope::Workspace(workspace_id))
            .await
    }

    /// True when the viewer holds the permission in the workspace.
    pub async fn allows(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        permission: Permission,
    ) -> Result<bool, AppError> {
        Ok(self.decision(viewer, workspace_id, permission).await? == Decision::Allow)
    }

    /// Requires a chat permission in a workspace. Outsiders get NOT_FOUND
    /// ("Workspace not found."), members without it FORBIDDEN.
    pub async fn require(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        permission: Permission,
    ) -> Result<(), AppError> {
        crate::permissions::require(
            self.authorizer,
            viewer,
            permission,
            Scope::Workspace(workspace_id),
        )
        .await
    }

    /// The authorizer's decision for a permission on one conversation:
    /// grants on the channel (membership roles, role assignments), plus
    /// grants on its team and workspace unless the conversation is private.
    pub async fn channel_decision(
        &self,
        viewer: &Viewer,
        channel: &ChannelRow,
        permission: Permission,
    ) -> Result<Decision, AppError> {
        self.authorizer
            .check(viewer, permission, channel_scope(channel))
            .await
    }

    /// True when the viewer holds the permission on the conversation.
    pub async fn allows_in_channel(
        &self,
        viewer: &Viewer,
        channel: &ChannelRow,
        permission: Permission,
    ) -> Result<bool, AppError> {
        Ok(self.channel_decision(viewer, channel, permission).await? == Decision::Allow)
    }

    /// Requires a permission on the conversation: NOT_FOUND ("Channel not
    /// found.") when the viewer cannot see it, FORBIDDEN otherwise.
    pub async fn require_in_channel(
        &self,
        viewer: &Viewer,
        channel: &ChannelRow,
        permission: Permission,
    ) -> Result<(), AppError> {
        match self.channel_decision(viewer, channel, permission).await? {
            Decision::Allow => Ok(()),
            Decision::DenyNotMember => Err(channel_not_found()),
            Decision::DenyMissingPermission(permission) => Err(AppError::Forbidden(format!(
                "You do not have the `{permission}` permission in this channel."
            ))),
        }
    }

    /// A live (not deleted) conversation, without any access check.
    pub async fn find_channel(&self, channel_id: Uuid) -> Result<Option<ChannelRow>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {CHANNEL_COLUMNS} FROM channels c WHERE c.id = $1 AND c.deleted_at IS NULL"
        ))
        .bind(channel_id)
        .fetch_optional(self.db)
        .await?)
    }

    /// The user's membership in a conversation, if any.
    pub async fn membership(
        &self,
        channel_id: Uuid,
        user_id: &str,
    ) -> Result<Option<MemberRow>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {MEMBER_COLUMNS} FROM channel_members cm
              WHERE cm.channel_id = $1 AND cm.user_id = $2"
        ))
        .bind(channel_id)
        .bind(user_id)
        .fetch_optional(self.db)
        .await?)
    }

    /// Channel and membership, loaded together.
    async fn context(&self, viewer: &Viewer, channel_id: Uuid) -> Result<ChannelContext, AppError> {
        let channel = self
            .find_channel(channel_id)
            .await?
            .ok_or_else(channel_not_found)?;
        let membership = self.membership(channel_id, &viewer.user_id).await?;
        Ok(ChannelContext {
            channel,
            membership,
        })
    }

    /// Checks read access on a loaded context: `channel:view` on the
    /// channel. The engine answers "no visibility" (NOT_FOUND) for private
    /// kinds the viewer has no grant on, FORBIDDEN for a public channel
    /// without the grant.
    pub async fn ensure_readable(
        &self,
        viewer: &Viewer,
        context: &ChannelContext,
    ) -> Result<(), AppError> {
        self.require_in_channel(viewer, &context.channel, CHANNEL_VIEW)
            .await
    }

    /// A conversation the viewer may read (see [`Self::ensure_readable`]).
    pub async fn readable_channel(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
    ) -> Result<ChannelContext, AppError> {
        let context = self.context(viewer, channel_id).await?;
        self.ensure_readable(viewer, &context).await?;
        Ok(context)
    }

    /// True when the viewer may read the conversation (no error details).
    pub async fn can_read(
        &self,
        viewer: &Viewer,
        context: &ChannelContext,
    ) -> Result<bool, AppError> {
        match self.ensure_readable(viewer, context).await {
            Ok(()) => Ok(true),
            Err(AppError::NotFound(_) | AppError::Forbidden(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// True for holders of `channel:manage` on the conversation (channel
    /// admins, and workspace admins on channels that are not private).
    pub async fn manages_channel(
        &self,
        viewer: &Viewer,
        context: &ChannelContext,
    ) -> Result<bool, AppError> {
        self.allows_in_channel(viewer, &context.channel, CHANNEL_MANAGE)
            .await
    }

    /// A conversation the viewer may post in (root message or reply).
    pub async fn postable_channel(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        is_reply: bool,
    ) -> Result<ChannelContext, AppError> {
        let context = self.readable_channel(viewer, channel_id).await?;
        let can_post = self
            .allows_in_channel(viewer, &context.channel, CHANNEL_POST)
            .await?;
        let manages = if is_reply || context.channel.posting_policy == PostingPolicy::Everyone {
            false
        } else {
            self.manages_channel(viewer, &context).await?
        };
        check_post(
            &context.channel,
            context.is_member(),
            is_reply,
            can_post,
            manages,
        )?;
        Ok(context)
    }

    /// A conversation the viewer may manage for `action`. DMs answer
    /// DM_IMMUTABLE; conversations the viewer can neither read nor manage
    /// answer NOT_FOUND; readable ones they cannot manage FORBIDDEN.
    pub async fn manageable_channel(
        &self,
        viewer: &Viewer,
        channel_id: Uuid,
        action: ManageAction,
    ) -> Result<ChannelContext, AppError> {
        let context = self.context(viewer, channel_id).await?;
        let workspace_id = context.channel.workspace_id;
        let manage_any = match self
            .decision(viewer, workspace_id, CHANNEL_MANAGE_ANY)
            .await?
        {
            Decision::DenyNotMember => return Err(channel_not_found()),
            decision => decision == Decision::Allow,
        };
        if context.channel.kind.is_direct() {
            if !context.is_member() {
                return Err(channel_not_found());
            }
            return Err(validation(
                "DM_IMMUTABLE",
                "Direct messages cannot be renamed, archived or have their members changed.",
            ));
        }
        let manage = self.manages_channel(viewer, &context).await?;
        if can_manage(action, context.channel.kind, manage, manage_any) {
            return Ok(context);
        }
        if !self.can_read(viewer, &context).await? {
            return Err(channel_not_found());
        }
        Err(AppError::Forbidden(
            "Only channel admins and workspace admins can change this channel.".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChannelKind::*;
    use ManageAction::*;
    use chrono::Utc;

    fn channel(policy: PostingPolicy, threads: bool, archived: bool) -> ChannelRow {
        ChannelRow {
            id: Uuid::now_v7(),
            workspace_id: Uuid::now_v7(),
            kind: Public,
            name: Some("ops".into()),
            topic: String::new(),
            description: String::new(),
            team_id: None,
            dm_key: None,
            posting_policy: policy,
            allow_thread_replies: threads,
            is_default: false,
            last_seq: 0,
            last_message_at: None,
            member_count: 1,
            converted_from_id: None,
            created_by: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            archived_at: archived.then(Utc::now),
            deleted_at: None,
            version: 1,
        }
    }

    #[test]
    fn holders_of_channel_manage_change_everything() {
        // `manage` comes from the engine: channel admins, or workspace
        // admins on a channel that is not private.
        for kind in [Public, Private] {
            for action in [Settings, MembersAndArchive] {
                assert!(can_manage(action, kind, true, false));
                assert!(!can_manage(action, kind, false, false));
            }
        }
    }

    #[test]
    fn manage_any_archives_and_manages_members_but_never_renames() {
        assert!(can_manage(MembersAndArchive, Private, false, true));
        assert!(!can_manage(Settings, Private, false, true));
    }

    #[test]
    fn direct_messages_are_never_managed() {
        for kind in [Dm, GroupDm] {
            for action in [Settings, MembersAndArchive] {
                assert!(!can_manage(action, kind, true, true));
            }
        }
    }

    #[test]
    fn posting_rules() {
        let open = channel(PostingPolicy::Everyone, true, false);
        assert!(check_post(&open, true, false, true, false).is_ok());
        assert_eq!(
            check_post(&open, false, false, true, false)
                .unwrap_err()
                .code(),
            "NOT_A_MEMBER"
        );
        assert_eq!(
            check_post(&open, true, false, false, false)
                .unwrap_err()
                .code(),
            "FORBIDDEN"
        );
        let archived = channel(PostingPolicy::Everyone, true, true);
        assert_eq!(
            check_post(&archived, true, false, true, true)
                .unwrap_err()
                .code(),
            "ARCHIVED"
        );
        let announcements = channel(PostingPolicy::Admins, true, false);
        assert_eq!(
            check_post(&announcements, true, false, true, false)
                .unwrap_err()
                .code(),
            "POSTING_RESTRICTED"
        );
        assert!(
            check_post(&announcements, true, true, true, false).is_ok(),
            "replies are fine"
        );
        assert!(
            check_post(&announcements, true, false, true, true).is_ok(),
            "admins post"
        );
        let no_threads = channel(PostingPolicy::Everyone, false, false);
        assert_eq!(
            check_post(&no_threads, true, true, true, false)
                .unwrap_err()
                .code(),
            "THREADS_DISABLED"
        );
    }
}
