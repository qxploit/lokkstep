//! Who may read, post in and manage a conversation.
//!
//! Two layers, as in spec 03 section 6:
//! 1. **Role grants** at workspace scope (`channels:view`, `channels:post`,
//!    `channels:manage`...), asked through the app's
//!    [`crate::permissions::Authorizer`]. An outsider of the workspace gets
//!    NOT_FOUND, never FORBIDDEN.
//! 2. **Conversation rules** decided here from the channel and the viewer's
//!    membership: private channels, DMs and group DMs are readable by their
//!    members only (even workspace owners cannot read them), channel admins
//!    manage their channel, announcement channels restrict root messages.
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
    permissions::ChatPermission,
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

/// May someone manage this channel? Channel admins always may. Holders of
/// `channels:manage` may for public channels and private channels they are
/// in. Holders of `channels:manage_any` may archive private channels and
/// manage their members without being in them, but not rename them or read
/// them. DMs are never managed (callers answer DM_IMMUTABLE first).
pub fn can_manage(
    action: ManageAction,
    kind: ChannelKind,
    role: Option<ChannelRole>,
    workspace_manage: bool,
    workspace_manage_any: bool,
) -> bool {
    if kind.is_direct() {
        return false;
    }
    if role == Some(ChannelRole::Admin) {
        return true;
    }
    let visible_to_manager = kind == ChannelKind::Public || role.is_some();
    match action {
        ManageAction::Settings => workspace_manage && visible_to_manager,
        ManageAction::MembersAndArchive => {
            workspace_manage_any || (workspace_manage && visible_to_manager)
        }
    }
}

fn validation(code: &'static str, message: &str) -> AppError {
    AppError::Validation {
        code,
        message: message.to_string(),
    }
}

/// May the viewer post here? `is_reply` is true for thread replies;
/// `can_post` is the `channels:post` grant; `manages_channel` is true for
/// channel admins and holders of `channels:manage`.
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
            "You do not have the `{}` permission in this workspace.",
            ChatPermission::ChannelsPost.name()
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

impl ChatService<'_> {
    /// The authorizer's decision for a chat permission in a workspace.
    pub async fn decision(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        permission: ChatPermission,
    ) -> Result<Decision, AppError> {
        self.authorizer
            .check(
                viewer,
                Permission::Chat(permission),
                Scope::Workspace(workspace_id),
            )
            .await
    }

    /// True when the viewer holds the permission in the workspace.
    pub async fn allows(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        permission: ChatPermission,
    ) -> Result<bool, AppError> {
        Ok(self.decision(viewer, workspace_id, permission).await? == Decision::Allow)
    }

    /// Requires a chat permission in a workspace. Outsiders get NOT_FOUND
    /// ("Workspace not found."), members without it FORBIDDEN.
    pub async fn require(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        permission: ChatPermission,
    ) -> Result<(), AppError> {
        crate::permissions::require(
            self.authorizer,
            viewer,
            Permission::Chat(permission),
            Scope::Workspace(workspace_id),
        )
        .await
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

    /// Checks read access on a loaded context: `channels:view` in the
    /// workspace, plus membership for private kinds. Everything denied is
    /// NOT_FOUND except a missing grant on a public channel (FORBIDDEN).
    pub async fn ensure_readable(
        &self,
        viewer: &Viewer,
        context: &ChannelContext,
    ) -> Result<(), AppError> {
        if context.channel.kind.is_private() && !context.is_member() {
            return Err(channel_not_found());
        }
        match self
            .decision(
                viewer,
                context.channel.workspace_id,
                ChatPermission::ChannelsView,
            )
            .await?
        {
            Decision::Allow => Ok(()),
            Decision::DenyNotMember => Err(channel_not_found()),
            Decision::DenyMissingPermission(permission) => Err(AppError::Forbidden(format!(
                "You do not have the `{permission}` permission in this workspace."
            ))),
        }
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

    /// True for channel admins and holders of `channels:manage`.
    pub async fn manages_channel(
        &self,
        viewer: &Viewer,
        context: &ChannelContext,
    ) -> Result<bool, AppError> {
        if context.role() == Some(ChannelRole::Admin) {
            return Ok(true);
        }
        self.allows(
            viewer,
            context.channel.workspace_id,
            ChatPermission::ChannelsManage,
        )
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
        let workspace_id = context.channel.workspace_id;
        let can_post = self
            .allows(viewer, workspace_id, ChatPermission::ChannelsPost)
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
        if self
            .decision(viewer, workspace_id, ChatPermission::ChannelsView)
            .await?
            == Decision::DenyNotMember
        {
            return Err(channel_not_found());
        }
        if context.channel.kind.is_direct() {
            if !context.is_member() {
                return Err(channel_not_found());
            }
            return Err(validation(
                "DM_IMMUTABLE",
                "Direct messages cannot be renamed, archived or have their members changed.",
            ));
        }
        let manage = self
            .allows(viewer, workspace_id, ChatPermission::ChannelsManage)
            .await?;
        let manage_any = self
            .allows(viewer, workspace_id, ChatPermission::ChannelsManageAny)
            .await?;
        if can_manage(
            action,
            context.channel.kind,
            context.role(),
            manage,
            manage_any,
        ) {
            return Ok(context);
        }
        if context.channel.kind.is_private() && !context.is_member() {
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
    fn channel_admins_manage_their_channel() {
        for kind in [Public, Private] {
            for action in [Settings, MembersAndArchive] {
                assert!(can_manage(
                    action,
                    kind,
                    Some(ChannelRole::Admin),
                    false,
                    false
                ));
                assert!(!can_manage(
                    action,
                    kind,
                    Some(ChannelRole::Member),
                    false,
                    false
                ));
            }
        }
    }

    #[test]
    fn workspace_admins_cannot_rename_private_channels_they_are_not_in() {
        assert!(can_manage(Settings, Public, None, true, true));
        assert!(!can_manage(Settings, Private, None, true, true));
        assert!(can_manage(
            Settings,
            Private,
            Some(ChannelRole::Member),
            true,
            true
        ));
        // ...but may archive them and manage their members.
        assert!(can_manage(MembersAndArchive, Private, None, false, true));
    }

    #[test]
    fn direct_messages_are_never_managed() {
        for kind in [Dm, GroupDm] {
            assert!(!can_manage(
                Settings,
                kind,
                Some(ChannelRole::Admin),
                true,
                true
            ));
            assert!(!can_manage(
                MembersAndArchive,
                kind,
                Some(ChannelRole::Admin),
                true,
                true
            ));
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
