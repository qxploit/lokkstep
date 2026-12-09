//! System roles: defined in code, synced to `roles` (with `workspace_id IS
//! NULL`, `is_system = true`) and never editable.
//!
//! Two families:
//! - the three **workspace roles** `owner`, `admin`, `member`, stored per
//!   member in `workspace_members.role` (phase 1, unchanged). They are never
//!   granted through role assignments: ownership lives only there;
//! - **resource roles** (`team_lead`, `project_member`, `channel_admin`...)
//!   that can be assigned at their scope and are also produced implicitly by
//!   module membership rows (a team member gets `team_member` on the team).

use super::{
    catalog::{access::*, chat::*, tasks::*, workspace::*},
    model::ScopeType,
};
use crate::permissions::{Permission, WorkspaceRole};

/// One system role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemRoleDef {
    /// Stable key, unique among system roles (custom roles cannot reuse it).
    pub key: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// The only scope type where the role applies.
    pub scope_type: ScopeType,
    /// For resource roles: the resource type (`task`, `channel`).
    pub resource_type: Option<&'static str>,
    pub permissions: &'static [Permission],
    /// Set for the three workspace roles.
    pub workspace_role: Option<WorkspaceRole>,
}

impl SystemRoleDef {
    /// Workspace roles come from `workspace_members.role` only.
    pub fn is_workspace_role(&self) -> bool {
        self.workspace_role.is_some()
    }
}

// --------------------------------------------------------- workspace roles

const MEMBER_PERMISSIONS: &[Permission] = &[
    WORKSPACE_VIEW,
    WORKSPACE_LEAVE,
    MEMBERS_VIEW,
    ROLES_VIEW,
    GROUPS_VIEW,
    ORG_VIEW,
    PROJECT_CREATE,
    PROJECT_VIEW,
    TASK_VIEW,
    TASK_CREATE,
    TASK_UPDATE,
    TASK_ASSIGN,
    TASK_COMMENT,
    CHANNEL_CREATE_PUBLIC,
    CHANNEL_CREATE_PRIVATE,
    CHANNEL_VIEW,
    CHANNEL_JOIN,
    CHANNEL_POST,
    CHANNEL_INVITE,
    DM_CREATE,
    ATTACHMENT_UPLOAD,
];

/// Admin = member plus these (spelled out below; see the test).
#[cfg(test)]
const ADMIN_EXTRA: &[Permission] = &[
    WORKSPACE_RENAME,
    MEMBERS_MANAGE,
    ROLES_MANAGE,
    ROLES_ASSIGN,
    GROUPS_MANAGE,
    GROUP_MANAGE_MEMBERS,
    ORG_MANAGE,
    AUDIT_VIEW,
    ACCESS_EXPLAIN,
    PROJECT_UPDATE,
    PROJECT_ARCHIVE,
    PROJECT_MANAGE_MEMBERS,
    PROJECT_MANAGE_WORKFLOW,
    PROJECT_DELETE,
    PROJECT_MANAGE_ANY,
    LABEL_MANAGE,
    VIEW_SHARE,
    COMMENT_MODERATE,
    TASK_DELETE,
    CHANNEL_MENTION_ALL,
    CHANNEL_MANAGE,
    CHANNEL_MANAGE_ANY,
    MESSAGE_PIN,
    MESSAGE_MODERATE,
    BOT_MANAGE,
];

/// Owner = admin plus these.
#[cfg(test)]
const OWNER_EXTRA: &[Permission] = &[WORKSPACE_DELETE, MEMBERS_MANAGE_OWNERS];

/// Rust cannot concatenate const slices, so the full admin and owner lists
/// are spelled out; a unit test checks they equal member + extras.
const ADMIN_PERMISSIONS: &[Permission] = &[
    WORKSPACE_VIEW,
    WORKSPACE_LEAVE,
    MEMBERS_VIEW,
    ROLES_VIEW,
    GROUPS_VIEW,
    ORG_VIEW,
    PROJECT_CREATE,
    PROJECT_VIEW,
    TASK_VIEW,
    TASK_CREATE,
    TASK_UPDATE,
    TASK_ASSIGN,
    TASK_COMMENT,
    CHANNEL_CREATE_PUBLIC,
    CHANNEL_CREATE_PRIVATE,
    CHANNEL_VIEW,
    CHANNEL_JOIN,
    CHANNEL_POST,
    CHANNEL_INVITE,
    DM_CREATE,
    ATTACHMENT_UPLOAD,
    WORKSPACE_RENAME,
    MEMBERS_MANAGE,
    ROLES_MANAGE,
    ROLES_ASSIGN,
    GROUPS_MANAGE,
    GROUP_MANAGE_MEMBERS,
    ORG_MANAGE,
    AUDIT_VIEW,
    ACCESS_EXPLAIN,
    PROJECT_UPDATE,
    PROJECT_ARCHIVE,
    PROJECT_MANAGE_MEMBERS,
    PROJECT_MANAGE_WORKFLOW,
    PROJECT_DELETE,
    PROJECT_MANAGE_ANY,
    LABEL_MANAGE,
    VIEW_SHARE,
    COMMENT_MODERATE,
    TASK_DELETE,
    CHANNEL_MENTION_ALL,
    CHANNEL_MANAGE,
    CHANNEL_MANAGE_ANY,
    MESSAGE_PIN,
    MESSAGE_MODERATE,
    BOT_MANAGE,
];

const OWNER_PERMISSIONS: &[Permission] = &[
    WORKSPACE_VIEW,
    WORKSPACE_LEAVE,
    MEMBERS_VIEW,
    ROLES_VIEW,
    GROUPS_VIEW,
    ORG_VIEW,
    PROJECT_CREATE,
    PROJECT_VIEW,
    TASK_VIEW,
    TASK_CREATE,
    TASK_UPDATE,
    TASK_ASSIGN,
    TASK_COMMENT,
    CHANNEL_CREATE_PUBLIC,
    CHANNEL_CREATE_PRIVATE,
    CHANNEL_VIEW,
    CHANNEL_JOIN,
    CHANNEL_POST,
    CHANNEL_INVITE,
    DM_CREATE,
    ATTACHMENT_UPLOAD,
    WORKSPACE_RENAME,
    MEMBERS_MANAGE,
    ROLES_MANAGE,
    ROLES_ASSIGN,
    GROUPS_MANAGE,
    GROUP_MANAGE_MEMBERS,
    ORG_MANAGE,
    AUDIT_VIEW,
    ACCESS_EXPLAIN,
    PROJECT_UPDATE,
    PROJECT_ARCHIVE,
    PROJECT_MANAGE_MEMBERS,
    PROJECT_MANAGE_WORKFLOW,
    PROJECT_DELETE,
    PROJECT_MANAGE_ANY,
    LABEL_MANAGE,
    VIEW_SHARE,
    COMMENT_MODERATE,
    TASK_DELETE,
    CHANNEL_MENTION_ALL,
    CHANNEL_MANAGE,
    CHANNEL_MANAGE_ANY,
    MESSAGE_PIN,
    MESSAGE_MODERATE,
    BOT_MANAGE,
    WORKSPACE_DELETE,
    MEMBERS_MANAGE_OWNERS,
];

// --------------------------------------------------------- resource roles

const TEAM_LEAD_PERMISSIONS: &[Permission] = &[
    GROUP_MANAGE_MEMBERS,
    PROJECT_CREATE,
    PROJECT_UPDATE,
    PROJECT_ARCHIVE,
    PROJECT_MANAGE_MEMBERS,
    PROJECT_MANAGE_WORKFLOW,
    LABEL_MANAGE,
    VIEW_SHARE,
    CHANNEL_CREATE_PUBLIC,
    CHANNEL_CREATE_PRIVATE,
    CHANNEL_MANAGE,
    ROLES_ASSIGN,
    ACCESS_EXPLAIN,
];

const TEAM_MEMBER_PERMISSIONS: &[Permission] = &[
    PROJECT_VIEW,
    PROJECT_CREATE,
    TASK_VIEW,
    TASK_CREATE,
    TASK_UPDATE,
    TASK_ASSIGN,
    TASK_COMMENT,
    CHANNEL_VIEW,
    CHANNEL_JOIN,
    CHANNEL_POST,
];

const PROJECT_LEAD_PERMISSIONS: &[Permission] = &[
    PROJECT_VIEW,
    PROJECT_UPDATE,
    PROJECT_ARCHIVE,
    PROJECT_MANAGE_MEMBERS,
    PROJECT_MANAGE_WORKFLOW,
    TASK_VIEW,
    TASK_CREATE,
    TASK_UPDATE,
    TASK_ASSIGN,
    TASK_DELETE,
    TASK_COMMENT,
    COMMENT_MODERATE,
    LABEL_MANAGE,
    VIEW_SHARE,
    ROLES_ASSIGN,
    ACCESS_EXPLAIN,
];

const PROJECT_MEMBER_PERMISSIONS: &[Permission] = &[
    PROJECT_VIEW,
    TASK_VIEW,
    TASK_CREATE,
    TASK_UPDATE,
    TASK_ASSIGN,
    TASK_COMMENT,
];

const PROJECT_VIEWER_PERMISSIONS: &[Permission] = &[PROJECT_VIEW, TASK_VIEW, TASK_COMMENT];

const TASK_COLLABORATOR_PERMISSIONS: &[Permission] =
    &[TASK_VIEW, TASK_UPDATE, TASK_ASSIGN, TASK_COMMENT];

const CHANNEL_ADMIN_PERMISSIONS: &[Permission] = &[
    CHANNEL_VIEW,
    CHANNEL_POST,
    CHANNEL_MENTION_ALL,
    CHANNEL_INVITE,
    CHANNEL_MANAGE,
    MESSAGE_PIN,
    MESSAGE_MODERATE,
    ROLES_ASSIGN,
];

const CHANNEL_MEMBER_PERMISSIONS: &[Permission] =
    &[CHANNEL_VIEW, CHANNEL_POST, CHANNEL_INVITE, MESSAGE_PIN];

const CHANNEL_READER_PERMISSIONS: &[Permission] = &[CHANNEL_VIEW];

// ------------------------------------------------------------- definitions

pub const OWNER: SystemRoleDef = SystemRoleDef {
    key: "owner",
    name: "Owner",
    description: "Full control of the workspace, including other owners.",
    scope_type: ScopeType::Workspace,
    resource_type: None,
    permissions: OWNER_PERMISSIONS,
    workspace_role: Some(WorkspaceRole::Owner),
};

pub const ADMIN: SystemRoleDef = SystemRoleDef {
    key: "admin",
    name: "Admin",
    description: "Manages the workspace, its members (except owners) and access.",
    scope_type: ScopeType::Workspace,
    resource_type: None,
    permissions: ADMIN_PERMISSIONS,
    workspace_role: Some(WorkspaceRole::Admin),
};

pub const MEMBER: SystemRoleDef = SystemRoleDef {
    key: "member",
    name: "Member",
    description: "Uses the workspace: public projects and channels, tasks, messages.",
    scope_type: ScopeType::Workspace,
    resource_type: None,
    permissions: MEMBER_PERMISSIONS,
    workspace_role: Some(WorkspaceRole::Member),
};

pub const TEAM_LEAD: SystemRoleDef = SystemRoleDef {
    key: "team_lead",
    name: "Team lead",
    description: "Leads a team: members, projects and channels of the team.",
    scope_type: ScopeType::Team,
    resource_type: None,
    permissions: TEAM_LEAD_PERMISSIONS,
    workspace_role: None,
};

pub const TEAM_MEMBER: SystemRoleDef = SystemRoleDef {
    key: "team_member",
    name: "Team member",
    description: "Works in a team's projects and channels.",
    scope_type: ScopeType::Team,
    resource_type: None,
    permissions: TEAM_MEMBER_PERMISSIONS,
    workspace_role: None,
};

pub const PROJECT_LEAD: SystemRoleDef = SystemRoleDef {
    key: "project_lead",
    name: "Project lead",
    description: "Runs a project: settings, members, workflow and tasks.",
    scope_type: ScopeType::Project,
    resource_type: None,
    permissions: PROJECT_LEAD_PERMISSIONS,
    workspace_role: None,
};

pub const PROJECT_MEMBER: SystemRoleDef = SystemRoleDef {
    key: "project_member",
    name: "Project member",
    description: "Works on a project's tasks.",
    scope_type: ScopeType::Project,
    resource_type: None,
    permissions: PROJECT_MEMBER_PERMISSIONS,
    workspace_role: None,
};

pub const PROJECT_VIEWER: SystemRoleDef = SystemRoleDef {
    key: "project_viewer",
    name: "Project viewer",
    description: "Reads a project and comments on its tasks.",
    scope_type: ScopeType::Project,
    resource_type: None,
    permissions: PROJECT_VIEWER_PERMISSIONS,
    workspace_role: None,
};

pub const TASK_COLLABORATOR: SystemRoleDef = SystemRoleDef {
    key: "task_collaborator",
    name: "Task collaborator",
    description: "Works on one task without access to the rest of its project.",
    scope_type: ScopeType::Resource,
    resource_type: Some("task"),
    permissions: TASK_COLLABORATOR_PERMISSIONS,
    workspace_role: None,
};

pub const CHANNEL_ADMIN: SystemRoleDef = SystemRoleDef {
    key: "channel_admin",
    name: "Channel admin",
    description: "Manages one channel and moderates it.",
    scope_type: ScopeType::Resource,
    resource_type: Some("channel"),
    permissions: CHANNEL_ADMIN_PERMISSIONS,
    workspace_role: None,
};

pub const CHANNEL_MEMBER: SystemRoleDef = SystemRoleDef {
    key: "channel_member",
    name: "Channel member",
    description: "Reads and posts in one channel.",
    scope_type: ScopeType::Resource,
    resource_type: Some("channel"),
    permissions: CHANNEL_MEMBER_PERMISSIONS,
    workspace_role: None,
};

pub const CHANNEL_READER: SystemRoleDef = SystemRoleDef {
    key: "channel_reader",
    name: "Channel reader",
    description: "Reads one channel.",
    scope_type: ScopeType::Resource,
    resource_type: Some("channel"),
    permissions: CHANNEL_READER_PERMISSIONS,
    workspace_role: None,
};

/// Every system role, workspace roles first.
pub fn all() -> &'static [SystemRoleDef] {
    &[
        OWNER,
        ADMIN,
        MEMBER,
        TEAM_LEAD,
        TEAM_MEMBER,
        PROJECT_LEAD,
        PROJECT_MEMBER,
        PROJECT_VIEWER,
        TASK_COLLABORATOR,
        CHANNEL_ADMIN,
        CHANNEL_MEMBER,
        CHANNEL_READER,
    ]
}

/// The system role with this key.
pub fn find(key: &str) -> Option<&'static SystemRoleDef> {
    all().iter().find(|role| role.key == key)
}

/// The definition behind a workspace role.
pub fn for_workspace_role(role: WorkspaceRole) -> &'static SystemRoleDef {
    match role {
        WorkspaceRole::Owner => &all()[0],
        WorkspaceRole::Admin => &all()[1],
        WorkspaceRole::Member => &all()[2],
    }
}

/// Permissions of a workspace role at workspace scope.
pub fn workspace_role_permissions(role: WorkspaceRole) -> &'static [Permission] {
    for_workspace_role(role).permissions
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::rbac::catalog;

    fn names(permissions: &[Permission]) -> BTreeSet<&'static str> {
        permissions.iter().map(|p| p.name()).collect()
    }

    #[test]
    fn workspace_roles_nest() {
        let member = names(MEMBER_PERMISSIONS);
        let admin: BTreeSet<_> = member.union(&names(ADMIN_EXTRA)).copied().collect();
        let owner: BTreeSet<_> = admin.union(&names(OWNER_EXTRA)).copied().collect();
        assert_eq!(names(ADMIN_PERMISSIONS), admin);
        assert_eq!(names(OWNER_PERMISSIONS), owner);
        assert_eq!(
            admin.len(),
            ADMIN_PERMISSIONS.len(),
            "no duplicates in admin"
        );
        assert_eq!(
            owner.len(),
            OWNER_PERMISSIONS.len(),
            "no duplicates in owner"
        );
    }

    #[test]
    fn owners_hold_the_whole_catalog() {
        let catalog: BTreeSet<_> = catalog::all().iter().map(|d| d.permission.name()).collect();
        assert_eq!(names(OWNER_PERMISSIONS), catalog);
    }

    #[test]
    fn keys_are_unique_and_valid() {
        let keys: BTreeSet<_> = all().iter().map(|r| r.key).collect();
        assert_eq!(keys.len(), all().len());
        for role in all() {
            assert!(
                crate::rbac::roles::is_valid_role_key(role.key),
                "{}",
                role.key
            );
            assert_eq!(
                role.resource_type.is_some(),
                role.scope_type == ScopeType::Resource,
                "{}",
                role.key
            );
        }
        for role in [
            WorkspaceRole::Owner,
            WorkspaceRole::Admin,
            WorkspaceRole::Member,
        ] {
            assert_eq!(for_workspace_role(role).workspace_role, Some(role));
        }
    }
}
