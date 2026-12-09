//! Permissions of the access module itself: roles, assignments, groups and
//! teams, the organisation, the audit log and access explanations.

use super::{
    PermissionDef,
    scopes::{W, WT, WTP, WTPR},
};
use crate::permissions::Permission;

const MODULE: &str = "access";

pub const ROLES_VIEW: Permission = Permission::new("roles:view");
pub const ROLES_MANAGE: Permission = Permission::new("roles:manage");
pub const ROLES_ASSIGN: Permission = Permission::new("roles:assign");
pub const GROUPS_VIEW: Permission = Permission::new("groups:view");
pub const GROUPS_MANAGE: Permission = Permission::new("groups:manage");
pub const GROUP_MANAGE_MEMBERS: Permission = Permission::new("group:manage_members");
pub const ORG_VIEW: Permission = Permission::new("org:view");
pub const ORG_MANAGE: Permission = Permission::new("org:manage");
pub const AUDIT_VIEW: Permission = Permission::new("audit:view");
pub const ACCESS_EXPLAIN: Permission = Permission::new("access:explain");

pub const PERMISSIONS: &[PermissionDef] = &[
    PermissionDef::new(
        ROLES_VIEW,
        MODULE,
        W,
        "See roles, the permissions matrix and role assignments.",
    ),
    PermissionDef::new(
        ROLES_MANAGE,
        MODULE,
        W,
        "Create, edit and delete custom roles.",
    )
    .sensitive(),
    // Any resource type: channel admins grant roles on their channel.
    PermissionDef::new(
        ROLES_ASSIGN,
        MODULE,
        WTPR,
        "Grant and revoke role assignments at this scope.",
    )
    .sensitive(),
    PermissionDef::new(
        GROUPS_VIEW,
        MODULE,
        W,
        "See groups and teams and their members.",
    ),
    PermissionDef::new(
        GROUPS_MANAGE,
        MODULE,
        W,
        "Create, rename and delete groups and teams.",
    ),
    PermissionDef::new(
        GROUP_MANAGE_MEMBERS,
        MODULE,
        WT,
        "Add and remove members of a group or team (team leads get it on their team).",
    ),
    PermissionDef::new(
        ORG_VIEW,
        MODULE,
        W,
        "See departments, positions, reporting lines and holders.",
    ),
    PermissionDef::new(
        ORG_MANAGE,
        MODULE,
        W,
        "Edit departments and positions, assign and end position holdings.",
    )
    .sensitive(),
    PermissionDef::new(
        AUDIT_VIEW,
        MODULE,
        W,
        "Read and export the access audit log.",
    )
    .sensitive()
    .crossing_private(),
    PermissionDef::new(
        ACCESS_EXPLAIN,
        MODULE,
        WTP,
        "Explain the access of other people (explaining your own access needs nothing).",
    )
    .crossing_private(),
];
