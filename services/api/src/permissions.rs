//! Authorization: what may the viewer do?
//!
//! Every decision goes through one interface, [`Authorizer::check`], asked as
//! "may this viewer use this [`Permission`] in this [`Scope`]?". Resolvers
//! never compare roles themselves; they call [`require`]. That keeps the
//! policy swappable: today [`SystemRoleAuthorizer`] derives permissions from
//! the three built-in workspace roles; a later RBAC engine (custom roles,
//! role assignments to users, groups or job positions) can implement the
//! same trait without touching any resolver.
//!
//! Permissions are named `resource:action` (see [`Permission::name`]), and the
//! mapping from system roles to permissions lives in one function,
//! [`system_role_permissions`].
//!
//! Business invariants that are not about *who* may act (a workspace must
//! keep at least one owner) are separate checks: [`ensure_an_owner_remains`].

use futures_util::future::BoxFuture;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{AppError, auth::Viewer};

/// Built-in ("system") role of a member inside one workspace. Stored as the
/// Postgres enum `workspace_role`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, serde::Serialize,
)]
#[sqlx(type_name = "workspace_role", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceRole {
    /// Full control, including over other owners. Every workspace keeps at least one.
    Owner,
    /// Manages the workspace and its non-owner members.
    Admin,
    /// Uses the workspace.
    Member,
}

/// A named capability, `resource:action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    /// See the workspace and receive its events.
    WorkspaceView,
    /// Change the workspace name.
    WorkspaceRename,
    /// List the members and their roles.
    MembersView,
    /// Change roles of, and remove, members who are not owners.
    MembersManage,
    /// Grant or take away the owner role, remove owners.
    MembersManageOwners,
    /// Leave the workspace yourself.
    WorkspaceLeave,

    // Tasks and projects module (spec 02). How these apply to private
    // projects and project membership is decided in `crate::tasks::access`.
    /// Create projects.
    ProjectCreate,
    /// See a project and its settings.
    ProjectView,
    /// Rename, describe, set lead, dates, state.
    ProjectUpdate,
    /// Archive and unarchive projects.
    ProjectArchive,
    /// Delete a project and its tasks.
    ProjectDelete,
    /// Add and remove project members, change their project role.
    ProjectManageMembers,
    /// Edit statuses and transitions.
    ProjectManageWorkflow,
    /// List, archive and manage members of private projects without being a
    /// member (their tasks stay hidden).
    ProjectManageAny,
    /// Read tasks, comments and activity.
    TaskView,
    /// Create tasks and sub-tasks.
    TaskCreate,
    /// Edit task fields, move tasks between projects, relations.
    TaskUpdate,
    /// Change assignees.
    TaskAssign,
    /// Delete and restore tasks.
    TaskDelete,
    /// Write comments and react.
    TaskComment,
    /// Delete other people's comments, read any comment's edit history.
    CommentModerate,
    /// Create, rename, recolor, merge and delete labels.
    LabelManage,
    /// Publish saved views to the workspace or a project.
    ViewShare,
}

impl Permission {
    /// Every permission, for catalogs and tests.
    pub const ALL: [Permission; 23] = [
        Permission::WorkspaceView,
        Permission::WorkspaceRename,
        Permission::MembersView,
        Permission::MembersManage,
        Permission::MembersManageOwners,
        Permission::WorkspaceLeave,
        Permission::ProjectCreate,
        Permission::ProjectView,
        Permission::ProjectUpdate,
        Permission::ProjectArchive,
        Permission::ProjectDelete,
        Permission::ProjectManageMembers,
        Permission::ProjectManageWorkflow,
        Permission::ProjectManageAny,
        Permission::TaskView,
        Permission::TaskCreate,
        Permission::TaskUpdate,
        Permission::TaskAssign,
        Permission::TaskDelete,
        Permission::TaskComment,
        Permission::CommentModerate,
        Permission::LabelManage,
        Permission::ViewShare,
    ];

    /// Stable `resource:action` name, used in error messages and, later, in
    /// stored role definitions.
    pub fn name(self) -> &'static str {
        match self {
            Self::WorkspaceView => "workspace:view",
            Self::WorkspaceRename => "workspace:rename",
            Self::MembersView => "members:view",
            Self::MembersManage => "members:manage",
            Self::MembersManageOwners => "members:manage_owners",
            Self::WorkspaceLeave => "workspace:leave",
            Self::ProjectCreate => "project:create",
            Self::ProjectView => "project:view",
            Self::ProjectUpdate => "project:update",
            Self::ProjectArchive => "project:archive",
            Self::ProjectDelete => "project:delete",
            Self::ProjectManageMembers => "project:manage_members",
            Self::ProjectManageWorkflow => "project:manage_workflow",
            Self::ProjectManageAny => "project:manage_any",
            Self::TaskView => "task:view",
            Self::TaskCreate => "task:create",
            Self::TaskUpdate => "task:update",
            Self::TaskAssign => "task:assign",
            Self::TaskDelete => "task:delete",
            Self::TaskComment => "task:comment",
            Self::CommentModerate => "comment:moderate",
            Self::LabelManage => "label:manage",
            Self::ViewShare => "view:share",
        }
    }
}

impl std::fmt::Display for Permission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What a permission applies to. More scopes (project, channel...) come with
/// the modules that need them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Workspace(Uuid),
}

/// The permissions each system role grants. The only place that maps roles
/// to permissions. Task and project permissions follow the spec 01 table
/// (section 5.3); granted at workspace scope they cover workspace-visible
/// projects only (see `crate::tasks::access` for private projects).
pub fn system_role_permissions(role: WorkspaceRole) -> &'static [Permission] {
    use Permission::*;
    match role {
        WorkspaceRole::Owner => &[
            WorkspaceView,
            WorkspaceRename,
            MembersView,
            MembersManage,
            MembersManageOwners,
            WorkspaceLeave,
            ProjectCreate,
            ProjectView,
            ProjectUpdate,
            ProjectArchive,
            ProjectDelete,
            ProjectManageMembers,
            ProjectManageWorkflow,
            ProjectManageAny,
            TaskView,
            TaskCreate,
            TaskUpdate,
            TaskAssign,
            TaskDelete,
            TaskComment,
            CommentModerate,
            LabelManage,
            ViewShare,
        ],
        WorkspaceRole::Admin => &[
            WorkspaceView,
            WorkspaceRename,
            MembersView,
            MembersManage,
            WorkspaceLeave,
            ProjectCreate,
            ProjectView,
            ProjectUpdate,
            ProjectArchive,
            ProjectDelete,
            ProjectManageMembers,
            ProjectManageWorkflow,
            ProjectManageAny,
            TaskView,
            TaskCreate,
            TaskUpdate,
            TaskAssign,
            TaskDelete,
            TaskComment,
            CommentModerate,
            LabelManage,
            ViewShare,
        ],
        WorkspaceRole::Member => &[
            WorkspaceView,
            MembersView,
            WorkspaceLeave,
            ProjectCreate,
            ProjectView,
            TaskView,
            TaskCreate,
            TaskUpdate,
            TaskAssign,
            TaskComment,
        ],
    }
}

/// Outcome of an authorization check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// The viewer has no access to the scope at all. Reported as NOT_FOUND
    /// so outsiders cannot probe which workspace ids exist.
    DenyNotMember,
    /// The viewer can see the scope but lacks this permission (FORBIDDEN).
    DenyMissingPermission(Permission),
}

/// Decides from the viewer's system role in the scope (`None` = not a member).
pub fn decide_for_role(role: Option<WorkspaceRole>, permission: Permission) -> Decision {
    match role {
        None => Decision::DenyNotMember,
        Some(role) if system_role_permissions(role).contains(&permission) => Decision::Allow,
        Some(_) => Decision::DenyMissingPermission(permission),
    }
}

/// The single authorization interface. Implementations must be cheap to call
/// many times per request.
pub trait Authorizer: Send + Sync {
    fn check<'a>(
        &'a self,
        viewer: &'a Viewer,
        permission: Permission,
        scope: Scope,
    ) -> BoxFuture<'a, Result<Decision, AppError>>;
}

/// Checks a permission and turns a denial into the matching error.
pub async fn require(
    authorizer: &dyn Authorizer,
    viewer: &Viewer,
    permission: Permission,
    scope: Scope,
) -> Result<(), AppError> {
    match authorizer.check(viewer, permission, scope).await? {
        Decision::Allow => Ok(()),
        Decision::DenyNotMember => Err(match scope {
            Scope::Workspace(_) => AppError::NotFound("Workspace not found.".into()),
        }),
        Decision::DenyMissingPermission(permission) => Err(AppError::Forbidden(format!(
            "You do not have the `{permission}` permission in this workspace."
        ))),
    }
}

/// Today's policy: permissions come from the viewer's built-in role in the
/// workspace (`workspace_members.role`).
pub struct SystemRoleAuthorizer {
    db: Option<PgPool>,
}

impl SystemRoleAuthorizer {
    pub fn new(db: Option<PgPool>) -> Self {
        Self { db }
    }
}

impl Authorizer for SystemRoleAuthorizer {
    fn check<'a>(
        &'a self,
        viewer: &'a Viewer,
        permission: Permission,
        scope: Scope,
    ) -> BoxFuture<'a, Result<Decision, AppError>> {
        Box::pin(async move {
            let Some(pool) = &self.db else {
                return Err(AppError::Unavailable(
                    "The database is not configured.".into(),
                ));
            };
            let Scope::Workspace(workspace_id) = scope;
            let role: Option<WorkspaceRole> = sqlx::query_scalar(
                "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2",
            )
            .bind(workspace_id)
            .bind(&viewer.user_id)
            .fetch_optional(pool)
            .await?;
            Ok(decide_for_role(role, permission))
        })
    }
}

/// Permissions needed to move a member from `current` to `new_role`: managing
/// members, plus managing owners whenever the owner role is given or taken.
pub fn permissions_for_role_change(
    current: WorkspaceRole,
    new_role: WorkspaceRole,
) -> Vec<Permission> {
    let mut needed = vec![Permission::MembersManage];
    if current == WorkspaceRole::Owner || new_role == WorkspaceRole::Owner {
        needed.push(Permission::MembersManageOwners);
    }
    needed
}

/// Permissions needed to remove a member. Leaving yourself only needs
/// `workspace:leave`; removing someone else needs `members:manage`, plus
/// `members:manage_owners` when they are an owner.
pub fn permissions_for_removal(removing_self: bool, target_role: WorkspaceRole) -> Vec<Permission> {
    if removing_self {
        return vec![Permission::WorkspaceLeave];
    }
    let mut needed = vec![Permission::MembersManage];
    if target_role == WorkspaceRole::Owner {
        needed.push(Permission::MembersManageOwners);
    }
    needed
}

/// Invariant: a workspace always keeps at least one owner. `new_role` is the
/// target's role after the change (`None` = removed); `owner_count` counts
/// owners before it.
pub fn ensure_an_owner_remains(
    target_current: WorkspaceRole,
    new_role: Option<WorkspaceRole>,
    owner_count: i64,
) -> Result<(), AppError> {
    let loses_an_owner =
        target_current == WorkspaceRole::Owner && new_role != Some(WorkspaceRole::Owner);
    if loses_an_owner && owner_count <= 1 {
        return Err(AppError::Validation {
            code: "LAST_OWNER",
            message: "A workspace must keep at least one owner: make someone else owner first."
                .into(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use WorkspaceRole::*;

    #[test]
    fn permission_names_are_resource_action_and_unique() {
        let names: std::collections::HashSet<_> =
            Permission::ALL.iter().map(|p| p.name()).collect();
        assert_eq!(names.len(), Permission::ALL.len());
        assert!(names.iter().all(|n| n.split(':').count() == 2));
    }

    #[test]
    fn owners_hold_every_permission() {
        for permission in Permission::ALL {
            assert_eq!(decide_for_role(Some(Owner), permission), Decision::Allow);
        }
    }

    #[test]
    fn admins_manage_members_but_not_owners() {
        assert_eq!(
            decide_for_role(Some(Admin), Permission::MembersManage),
            Decision::Allow
        );
        assert_eq!(
            decide_for_role(Some(Admin), Permission::WorkspaceRename),
            Decision::Allow
        );
        assert_eq!(
            decide_for_role(Some(Admin), Permission::MembersManageOwners),
            Decision::DenyMissingPermission(Permission::MembersManageOwners)
        );
    }

    #[test]
    fn members_use_the_workspace_but_do_not_manage_it() {
        assert_eq!(
            decide_for_role(Some(Member), Permission::WorkspaceView),
            Decision::Allow
        );
        assert_eq!(
            decide_for_role(Some(Member), Permission::MembersView),
            Decision::Allow
        );
        assert_eq!(
            decide_for_role(Some(Member), Permission::WorkspaceLeave),
            Decision::Allow
        );
        for denied in [
            Permission::WorkspaceRename,
            Permission::MembersManage,
            Permission::MembersManageOwners,
            Permission::ProjectDelete,
            Permission::ProjectManageWorkflow,
            Permission::ProjectManageAny,
            Permission::TaskDelete,
            Permission::CommentModerate,
            Permission::LabelManage,
            Permission::ViewShare,
        ] {
            assert_eq!(
                decide_for_role(Some(Member), denied),
                Decision::DenyMissingPermission(denied)
            );
        }
    }

    #[test]
    fn outsiders_are_told_nothing_exists() {
        for permission in Permission::ALL {
            assert_eq!(decide_for_role(None, permission), Decision::DenyNotMember);
        }
    }

    #[test]
    fn touching_the_owner_role_needs_manage_owners() {
        assert_eq!(
            permissions_for_role_change(Member, Admin),
            vec![Permission::MembersManage]
        );
        assert_eq!(
            permissions_for_role_change(Admin, Member),
            vec![Permission::MembersManage]
        );
        for (from, to) in [(Member, Owner), (Owner, Admin), (Owner, Member)] {
            assert!(
                permissions_for_role_change(from, to).contains(&Permission::MembersManageOwners),
                "{from:?} -> {to:?}"
            );
        }
    }

    #[test]
    fn removal_permissions() {
        assert_eq!(
            permissions_for_removal(true, Owner),
            vec![Permission::WorkspaceLeave]
        );
        assert_eq!(
            permissions_for_removal(false, Member),
            vec![Permission::MembersManage]
        );
        assert!(permissions_for_removal(false, Owner).contains(&Permission::MembersManageOwners));
    }

    #[test]
    fn last_owner_cannot_be_demoted_or_removed() {
        let error = ensure_an_owner_remains(Owner, Some(Admin), 1).unwrap_err();
        assert_eq!(error.code(), "LAST_OWNER");
        assert_eq!(
            ensure_an_owner_remains(Owner, None, 1).unwrap_err().code(),
            "LAST_OWNER"
        );
        assert!(ensure_an_owner_remains(Owner, Some(Member), 2).is_ok());
        assert!(ensure_an_owner_remains(Owner, Some(Owner), 1).is_ok());
        assert!(ensure_an_owner_remains(Admin, None, 1).is_ok());
    }
}
