//! Chat permissions: the `channels:*`, `messages:*`, `dms:*`,
//! `attachments:*` and `bots:*` capabilities, and which built-in workspace
//! role holds them.
//!
//! They travel through the same [`crate::permissions::Authorizer`] as the
//! workspace permissions, wrapped in [`crate::permissions::Permission::Chat`],
//! so a later RBAC engine (custom roles, scoped assignments) can grant them
//! without touching chat code. Until then [`system_role_grants`] is the
//! mapping, checked at workspace scope.
//!
//! Rules that depend on the conversation itself (only members read a
//! private channel, channel admins manage their channel, announcement
//! channels) are not role grants: they live in [`super::access`].

use crate::permissions::WorkspaceRole;

/// A chat capability, named `resource:action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChatPermission {
    /// Create public channels.
    ChannelsCreatePublic,
    /// Create private channels.
    ChannelsCreatePrivate,
    /// Browse and read public channels without joining them.
    ChannelsView,
    /// Join public channels.
    ChannelsJoin,
    /// Post messages and react in conversations the viewer is a member of.
    ChannelsPost,
    /// Use `<!channel>` and `<!here>` in channels (always allowed in DMs).
    ChannelsMentionAll,
    /// Add people to channels the viewer is a member of.
    ChannelsInvite,
    /// Rename, change topic and policy, archive, remove members of any
    /// channel in the workspace (channel admins have this in their channel).
    ChannelsManage,
    /// List private channels by name and member count (never their
    /// content), archive them and manage their members.
    ChannelsManageAny,
    /// Pin and unpin messages.
    MessagesPin,
    /// Delete anyone's message and read edit histories.
    MessagesModerate,
    /// Open direct messages and group DMs.
    DmsCreate,
    /// Upload files.
    AttachmentsUpload,
    /// Create, change and delete bots and their tokens.
    BotsManage,
}

impl ChatPermission {
    /// Every chat permission, for catalogs and tests.
    pub const ALL: [ChatPermission; 14] = [
        Self::ChannelsCreatePublic,
        Self::ChannelsCreatePrivate,
        Self::ChannelsView,
        Self::ChannelsJoin,
        Self::ChannelsPost,
        Self::ChannelsMentionAll,
        Self::ChannelsInvite,
        Self::ChannelsManage,
        Self::ChannelsManageAny,
        Self::MessagesPin,
        Self::MessagesModerate,
        Self::DmsCreate,
        Self::AttachmentsUpload,
        Self::BotsManage,
    ];

    /// Stable `resource:action` name.
    pub fn name(self) -> &'static str {
        match self {
            Self::ChannelsCreatePublic => "channels:create_public",
            Self::ChannelsCreatePrivate => "channels:create_private",
            Self::ChannelsView => "channels:view",
            Self::ChannelsJoin => "channels:join",
            Self::ChannelsPost => "channels:post",
            Self::ChannelsMentionAll => "channels:mention_all",
            Self::ChannelsInvite => "channels:invite",
            Self::ChannelsManage => "channels:manage",
            Self::ChannelsManageAny => "channels:manage_any",
            Self::MessagesPin => "messages:pin",
            Self::MessagesModerate => "messages:moderate",
            Self::DmsCreate => "dms:create",
            Self::AttachmentsUpload => "attachments:upload",
            Self::BotsManage => "bots:manage",
        }
    }
}

/// What every member may do in chat.
const MEMBER_GRANTS: &[ChatPermission] = &[
    ChatPermission::ChannelsCreatePublic,
    ChatPermission::ChannelsCreatePrivate,
    ChatPermission::ChannelsView,
    ChatPermission::ChannelsJoin,
    ChatPermission::ChannelsPost,
    ChatPermission::ChannelsMentionAll,
    ChatPermission::ChannelsInvite,
    ChatPermission::MessagesPin,
    ChatPermission::DmsCreate,
    ChatPermission::AttachmentsUpload,
];

/// Admins and owners additionally moderate and manage every channel.
const ADMIN_EXTRA_GRANTS: &[ChatPermission] = &[
    ChatPermission::ChannelsManage,
    ChatPermission::ChannelsManageAny,
    ChatPermission::MessagesModerate,
    ChatPermission::BotsManage,
];

/// True when the built-in workspace role holds the chat permission. The only
/// place that maps roles to chat permissions.
pub fn system_role_grants(role: WorkspaceRole, permission: ChatPermission) -> bool {
    match role {
        WorkspaceRole::Owner | WorkspaceRole::Admin => {
            MEMBER_GRANTS.contains(&permission) || ADMIN_EXTRA_GRANTS.contains(&permission)
        }
        WorkspaceRole::Member => MEMBER_GRANTS.contains(&permission),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::{Decision, Permission, decide_for_role};

    #[test]
    fn names_are_resource_action_and_unique() {
        let names: std::collections::HashSet<_> =
            ChatPermission::ALL.iter().map(|p| p.name()).collect();
        assert_eq!(names.len(), ChatPermission::ALL.len());
        assert!(names.iter().all(|n| n.split(':').count() == 2));
        assert!(names.iter().all(|n| {
            ["channels:", "messages:", "dms:", "attachments:", "bots:"]
                .iter()
                .any(|prefix| n.starts_with(prefix))
        }));
    }

    #[test]
    fn owners_and_admins_hold_every_chat_permission() {
        for role in [WorkspaceRole::Owner, WorkspaceRole::Admin] {
            for permission in ChatPermission::ALL {
                assert_eq!(
                    decide_for_role(Some(role), Permission::Chat(permission)),
                    Decision::Allow,
                    "{role:?} {}",
                    permission.name()
                );
            }
        }
    }

    #[test]
    fn members_talk_but_do_not_moderate() {
        for allowed in [
            ChatPermission::ChannelsPost,
            ChatPermission::ChannelsCreatePrivate,
            ChatPermission::DmsCreate,
            ChatPermission::AttachmentsUpload,
            ChatPermission::MessagesPin,
        ] {
            assert!(system_role_grants(WorkspaceRole::Member, allowed));
        }
        for denied in [
            ChatPermission::ChannelsManage,
            ChatPermission::ChannelsManageAny,
            ChatPermission::MessagesModerate,
            ChatPermission::BotsManage,
        ] {
            let permission = Permission::Chat(denied);
            assert_eq!(
                decide_for_role(Some(WorkspaceRole::Member), permission),
                Decision::DenyMissingPermission(permission)
            );
        }
    }

    #[test]
    fn outsiders_get_nothing() {
        for permission in ChatPermission::ALL {
            assert_eq!(
                decide_for_role(None, Permission::Chat(permission)),
                Decision::DenyNotMember
            );
        }
    }
}
