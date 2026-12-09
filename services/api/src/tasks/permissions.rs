//! Permissions of the tasks and projects module (spec 02, names from spec
//! 01 section 5.2): declared once, here, next to the code that checks them.
//!
//! The constants are what the module's code passes to the
//! [`crate::permissions::Authorizer`]; [`PERMISSIONS`] describes them for the
//! access catalog ([`crate::rbac::catalog`]), which syncs them to Postgres and
//! lets the system roles (owner, project lead, team member...) reference
//! them.

use crate::{
    permissions::Permission,
    rbac::{
        catalog::{
            PermissionDef,
            scopes::{W, WT, WTP, WTPR},
        },
        model::ScopeType,
    },
};

const MODULE: &str = "tasks";

/// `label:manage` is also allowed at team scope (not only workspace and
/// project) because the `team_lead` system role holds it on its team.
const LABEL_SCOPES: &[ScopeType] = &[ScopeType::Workspace, ScopeType::Team, ScopeType::Project];

pub const PROJECT_CREATE: Permission = Permission::new("project:create");
pub const PROJECT_VIEW: Permission = Permission::new("project:view");
pub const PROJECT_UPDATE: Permission = Permission::new("project:update");
pub const PROJECT_ARCHIVE: Permission = Permission::new("project:archive");
pub const PROJECT_DELETE: Permission = Permission::new("project:delete");
pub const PROJECT_MANAGE_MEMBERS: Permission = Permission::new("project:manage_members");
pub const PROJECT_MANAGE_WORKFLOW: Permission = Permission::new("project:manage_workflow");
pub const PROJECT_MANAGE_ANY: Permission = Permission::new("project:manage_any");
pub const TASK_VIEW: Permission = Permission::new("task:view");
pub const TASK_CREATE: Permission = Permission::new("task:create");
pub const TASK_UPDATE: Permission = Permission::new("task:update");
pub const TASK_ASSIGN: Permission = Permission::new("task:assign");
pub const TASK_DELETE: Permission = Permission::new("task:delete");
pub const TASK_COMMENT: Permission = Permission::new("task:comment");
pub const COMMENT_MODERATE: Permission = Permission::new("comment:moderate");
pub const LABEL_MANAGE: Permission = Permission::new("label:manage");
pub const VIEW_SHARE: Permission = Permission::new("view:share");

const TASK: &[&str] = &["task"];

pub const PERMISSIONS: &[PermissionDef] = &[
    PermissionDef::new(PROJECT_CREATE, MODULE, WT, "Create projects."),
    PermissionDef::new(
        PROJECT_VIEW,
        MODULE,
        WTP,
        "See a project and its settings.",
    ),
    PermissionDef::new(
        PROJECT_UPDATE,
        MODULE,
        WTP,
        "Rename and describe a project, set its lead, dates and state.",
    ),
    PermissionDef::new(
        PROJECT_ARCHIVE,
        MODULE,
        WTP,
        "Archive and unarchive projects.",
    ),
    PermissionDef::new(
        PROJECT_DELETE,
        MODULE,
        WTP,
        "Delete a project and its tasks.",
    )
    .sensitive(),
    PermissionDef::new(
        PROJECT_MANAGE_MEMBERS,
        MODULE,
        WTP,
        "Add and remove project members and change their project role.",
    ),
    PermissionDef::new(
        PROJECT_MANAGE_WORKFLOW,
        MODULE,
        WTP,
        "Edit project statuses and transitions.",
    ),
    PermissionDef::new(
        PROJECT_MANAGE_ANY,
        MODULE,
        W,
        "List, archive and manage members of private projects without being a member (content stays hidden).",
    )
    .crossing_private(),
    PermissionDef::new(
        TASK_VIEW,
        MODULE,
        WTPR,
        "Read tasks, comments and activity.",
    )
    .on_resources(TASK),
    PermissionDef::new(TASK_CREATE, MODULE, WTP, "Create tasks and sub-tasks."),
    PermissionDef::new(
        TASK_UPDATE,
        MODULE,
        WTPR,
        "Edit task fields, move tasks between projects, edit relations.",
    )
    .on_resources(TASK),
    PermissionDef::new(TASK_ASSIGN, MODULE, WTPR, "Change task assignees.").on_resources(TASK),
    PermissionDef::new(TASK_DELETE, MODULE, WTP, "Delete tasks."),
    PermissionDef::new(
        TASK_COMMENT,
        MODULE,
        WTPR,
        "Write comments on tasks and react.",
    )
    .on_resources(TASK),
    PermissionDef::new(
        COMMENT_MODERATE,
        MODULE,
        WTP,
        "See comment edit history and delete other people's comments.",
    ),
    PermissionDef::new(
        LABEL_MANAGE,
        MODULE,
        LABEL_SCOPES,
        "Create, rename, recolor and delete labels.",
    ),
    PermissionDef::new(
        VIEW_SHARE,
        MODULE,
        WTP,
        "Publish saved views to the workspace or a project.",
    ),
];
