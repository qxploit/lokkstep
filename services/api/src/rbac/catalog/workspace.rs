//! Permissions of the workspace module (phase 1 names, kept exactly).

use super::{PermissionDef, scopes::W};
use crate::permissions::Permission;

const MODULE: &str = "workspace";

pub const WORKSPACE_VIEW: Permission = Permission::WorkspaceView;
pub const WORKSPACE_RENAME: Permission = Permission::WorkspaceRename;
pub const WORKSPACE_LEAVE: Permission = Permission::WorkspaceLeave;
pub const WORKSPACE_DELETE: Permission = Permission::new("workspace:delete");
pub const MEMBERS_VIEW: Permission = Permission::MembersView;
pub const MEMBERS_MANAGE: Permission = Permission::MembersManage;
pub const MEMBERS_MANAGE_OWNERS: Permission = Permission::MembersManageOwners;

pub const PERMISSIONS: &[PermissionDef] = &[
    PermissionDef::new(
        WORKSPACE_VIEW,
        MODULE,
        W,
        "See the workspace and receive its events.",
    ),
    PermissionDef::new(WORKSPACE_RENAME, MODULE, W, "Change the workspace name."),
    PermissionDef::new(WORKSPACE_LEAVE, MODULE, W, "Leave the workspace yourself."),
    PermissionDef::new(WORKSPACE_DELETE, MODULE, W, "Delete the workspace.").sensitive(),
    PermissionDef::new(
        MEMBERS_VIEW,
        MODULE,
        W,
        "List members and their workspace roles.",
    ),
    PermissionDef::new(
        MEMBERS_MANAGE,
        MODULE,
        W,
        "Invite, change the workspace role of, and remove members who are not owners.",
    ),
    PermissionDef::new(
        MEMBERS_MANAGE_OWNERS,
        MODULE,
        W,
        "Grant or remove the owner role, and remove owners.",
    )
    .sensitive(),
];
