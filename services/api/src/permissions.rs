//! Authorization: what may the viewer do?
//!
//! Every decision goes through one interface, [`Authorizer::check`], asked as
//! "may this viewer use this [`Permission`] in this [`Scope`]?". Resolvers
//! never compare roles themselves; they call [`require`]. That keeps the
//! policy swappable: the server runs [`RbacAuthorizer`] (built-in workspace
//! roles, custom roles, role assignments to users, groups, positions and
//! departments, see [`crate::rbac`]); [`SystemRoleAuthorizer`] is the phase 1
//! policy kept as a minimal fallback.
//!
//! Permissions are named `resource:action` (see [`Permission::name`]) and
//! declared per module in [`crate::rbac::catalog`]. The mapping from the
//! built-in workspace roles to permissions is [`system_role_permissions`].
//!
//! Business invariants that are not about *who* may act (a workspace must
//! keep at least one owner) are separate checks: [`ensure_an_owner_remains`].

use futures_util::future::BoxFuture;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    AppError,
    auth::Viewer,
    rbac::{
        AccessExplanation, PermissionSet, RbacAuthorizer, ScopeType, ScopeTypeOrResource,
        Visibility,
    },
};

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

/// A named capability `resource:action` (for example `task:view`). A small
/// copyable handle compared by name: each module declares its own
/// permissions as constants next to its code (see [`crate::rbac::catalog`])
/// without editing a central enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Permission(&'static str);

/// Phase 1 spelled permissions as enum variants (`Permission::WorkspaceView`).
/// These constants keep that spelling working for existing call sites; new
/// code uses the module constants such as
/// [`crate::rbac::catalog::workspace::WORKSPACE_VIEW`].
#[allow(non_upper_case_globals)]
impl Permission {
    /// See the workspace and receive its events.
    pub const WorkspaceView: Permission = Permission::new("workspace:view");
    /// Change the workspace name.
    pub const WorkspaceRename: Permission = Permission::new("workspace:rename");
    /// List the members and their roles.
    pub const MembersView: Permission = Permission::new("members:view");
    /// Change roles of, and remove, members who are not owners.
    pub const MembersManage: Permission = Permission::new("members:manage");
    /// Grant or take away the owner role, remove owners.
    pub const MembersManageOwners: Permission = Permission::new("members:manage_owners");
    /// Leave the workspace yourself.
    pub const WorkspaceLeave: Permission = Permission::new("workspace:leave");
}

impl Permission {
    /// The six permissions of phase 1. The full list of every module lives in
    /// [`crate::rbac::catalog::all`].
    pub const ALL: [Permission; 6] = [
        Permission::WorkspaceView,
        Permission::WorkspaceRename,
        Permission::MembersView,
        Permission::MembersManage,
        Permission::MembersManageOwners,
        Permission::WorkspaceLeave,
    ];

    /// Declares a permission. Only catalog modules should call this; the
    /// catalog test checks that every declared name is well formed and unique.
    pub const fn new(name: &'static str) -> Self {
        Self(name)
    }

    /// Stable `resource:action` name, used in error messages and stored in
    /// role definitions (`role_permissions.permission_name`).
    pub fn name(self) -> &'static str {
        self.0
    }
}

impl std::fmt::Display for Permission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What a permission is checked on. Scopes nest: a resource sits in a
/// project or a team, which sits in a workspace; a grant on an outer scope
/// applies inside it (minus the privacy rule, see [`crate::rbac`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Workspace(Uuid),
    Team {
        workspace_id: Uuid,
        team_id: Uuid,
    },
    Project {
        workspace_id: Uuid,
        project_id: Uuid,
    },
    /// One resource such as a channel, a task or a saved view. The type must
    /// have a [`crate::rbac::scopes::ScopeResolver`] registered.
    Resource {
        workspace_id: Uuid,
        resource_type: &'static str,
        resource_id: Uuid,
    },
}

impl Scope {
    /// Workspace that contains the scope.
    pub fn workspace_id(self) -> Uuid {
        match self {
            Self::Workspace(id) => id,
            Self::Team { workspace_id, .. }
            | Self::Project { workspace_id, .. }
            | Self::Resource { workspace_id, .. } => workspace_id,
        }
    }

    /// Id of the scope itself (the workspace id for a workspace).
    pub fn id(self) -> Uuid {
        match self {
            Self::Workspace(id) => id,
            Self::Team { team_id, .. } => team_id,
            Self::Project { project_id, .. } => project_id,
            Self::Resource { resource_id, .. } => resource_id,
        }
    }

    /// Kind of scope, as stored in `role_assignments.scope_type`.
    pub fn scope_type(self) -> ScopeType {
        match self {
            Self::Workspace(_) => ScopeType::Workspace,
            Self::Team { .. } => ScopeType::Team,
            Self::Project { .. } => ScopeType::Project,
            Self::Resource { .. } => ScopeType::Resource,
        }
    }

    /// Resource type for resource scopes (`channel`, `task`...).
    pub fn resource_type(self) -> Option<&'static str> {
        match self {
            Self::Resource { resource_type, .. } => Some(resource_type),
            _ => None,
        }
    }

    /// Name of the scope's kind for messages: "workspace", "team", "project",
    /// or the resource type.
    pub fn kind_name(self) -> &'static str {
        match self {
            Self::Workspace(_) => "workspace",
            Self::Team { .. } => "team",
            Self::Project { .. } => "project",
            Self::Resource { resource_type, .. } => resource_type,
        }
    }

    /// The NOT_FOUND message for this scope ("Project not found."). Used for
    /// "no visibility" denials so outsiders cannot tell a private scope from
    /// a missing one.
    pub fn not_found_message(self) -> String {
        let kind = self.kind_name().replace('_', " ");
        let mut chars = kind.chars();
        let capitalised: String = match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        };
        format!("{capitalised} not found.")
    }
}

/// The permissions each built-in workspace role grants at workspace scope.
/// The lists live in [`crate::rbac::system_roles`] next to the system
/// resource roles; this function stays the single mapping used everywhere.
pub fn system_role_permissions(role: WorkspaceRole) -> &'static [Permission] {
    crate::rbac::system_roles::workspace_role_permissions(role)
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
///
/// Only [`Authorizer::check`] is required; the other methods have defaults
/// that answer UNAVAILABLE so simple implementations (tests, the phase 1
/// [`SystemRoleAuthorizer`]) stay small. [`RbacAuthorizer`] implements all
/// of them.
pub trait Authorizer: Send + Sync {
    /// May `viewer` use `permission` on `scope`?
    fn check<'a>(
        &'a self,
        viewer: &'a Viewer,
        permission: Permission,
        scope: Scope,
    ) -> BoxFuture<'a, Result<Decision, AppError>>;

    /// Every permission the viewer holds at `scope` (empty when they cannot
    /// see it at all).
    fn effective<'a>(
        &'a self,
        viewer: &'a Viewer,
        scope: Scope,
    ) -> BoxFuture<'a, Result<PermissionSet, AppError>> {
        let _ = (viewer, scope);
        Box::pin(async { Err(unsupported("effective permissions")) })
    }

    /// For list queries: which containers of `scope_type` inside the
    /// workspace grant `permission` to the viewer.
    fn visible<'a>(
        &'a self,
        viewer: &'a Viewer,
        workspace_id: Uuid,
        permission: Permission,
        scope_type: ScopeTypeOrResource,
    ) -> BoxFuture<'a, Result<Visibility, AppError>> {
        let _ = (viewer, workspace_id, permission, scope_type);
        Box::pin(async { Err(unsupported("visibility lists")) })
    }

    /// Every path that grants (or would grant, if privacy allowed it)
    /// `permission` on `scope` to `subject_user_id`. Who may ask is checked
    /// by the caller (see [`crate::rbac::service`]).
    fn explain<'a>(
        &'a self,
        subject_user_id: &'a str,
        permission: Permission,
        scope: Scope,
    ) -> BoxFuture<'a, Result<AccessExplanation, AppError>> {
        let _ = (subject_user_id, permission, scope);
        Box::pin(async { Err(unsupported("access explanations")) })
    }

    /// The RBAC engine behind this authorizer, when there is one. The access
    /// services need it for scope resolution and cache invalidation.
    fn rbac(&self) -> Option<&RbacAuthorizer> {
        None
    }
}

fn unsupported(what: &str) -> AppError {
    AppError::Unavailable(format!("This server's authorizer does not support {what}."))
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
        Decision::DenyNotMember => Err(AppError::NotFound(scope.not_found_message())),
        Decision::DenyMissingPermission(permission) => Err(AppError::Forbidden(format!(
            "You do not have the `{permission}` permission in this {}.",
            scope.kind_name().replace('_', " ")
        ))),
    }
}

/// Phase 1 policy: permissions come only from the viewer's built-in role in
/// the workspace (`workspace_members.role`). Kept as a minimal fallback and
/// for tests; the server uses [`RbacAuthorizer`].
///
/// It knows nothing about projects, channels or their privacy, so it only
/// answers for workspace scopes: any narrower scope is "no visibility"
/// (NOT_FOUND) rather than a guess that could open a private project.
pub struct SystemRoleAuthorizer {
    db: Option<PgPool>,
}

impl SystemRoleAuthorizer {
    pub fn new(db: Option<PgPool>) -> Self {
        Self { db }
    }

    async fn role_of(
        &self,
        viewer: &Viewer,
        scope: Scope,
    ) -> Result<Option<WorkspaceRole>, AppError> {
        let Some(pool) = &self.db else {
            return Err(AppError::Unavailable(
                "The database is not configured.".into(),
            ));
        };
        Ok(sqlx::query_scalar(
            "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2",
        )
        .bind(scope.workspace_id())
        .bind(&viewer.user_id)
        .fetch_optional(pool)
        .await?)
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
            if !matches!(scope, Scope::Workspace(_)) {
                return Ok(Decision::DenyNotMember);
            }
            let role = self.role_of(viewer, scope).await?;
            Ok(decide_for_role(role, permission))
        })
    }

    fn effective<'a>(
        &'a self,
        viewer: &'a Viewer,
        scope: Scope,
    ) -> BoxFuture<'a, Result<PermissionSet, AppError>> {
        Box::pin(async move {
            if !matches!(scope, Scope::Workspace(_)) {
                return Ok(PermissionSet::EMPTY);
            }
            Ok(match self.role_of(viewer, scope).await? {
                Some(role) => PermissionSet::from_permissions(system_role_permissions(role)),
                None => PermissionSet::EMPTY,
            })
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
    fn members_can_view_and_leave_only() {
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
