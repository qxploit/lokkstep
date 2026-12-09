//! Who may do what in a project.
//!
//! Workspace-level permissions still come from the [`Authorizer`] (today the
//! owner/admin/member system roles). This module adds the two project rules
//! of spec 01 (sections 5.3 and 7.4) on top, without building the full RBAC
//! engine:
//!
//! 1. **Project membership** (`project_members.role`) grants the implicit
//!    `project_lead`, `project_member` or `project_viewer` permissions in
//!    that project, whatever the workspace role is.
//! 2. **Privacy**: permissions granted at workspace scope apply to
//!    workspace-visible projects only. A private project is reachable through
//!    membership, plus `project:manage_any`, which lets owners and admins
//!    see, archive, delete and manage the members of a private project
//!    without reading its tasks.
//!
//! Someone who cannot see a project at all gets NOT_FOUND, never FORBIDDEN,
//! so private project ids cannot be probed.

use uuid::Uuid;

use super::model::{ProjectMemberRole, ProjectVisibility};
use crate::{
    AppError,
    auth::Viewer,
    permissions::{Authorizer, Decision, Permission, Scope},
};

/// Permissions given by a project role (spec 01, system resource roles).
pub fn project_role_permissions(role: ProjectMemberRole) -> &'static [Permission] {
    use Permission::*;
    match role {
        ProjectMemberRole::Lead => &[
            ProjectView,
            ProjectUpdate,
            ProjectArchive,
            ProjectManageMembers,
            ProjectManageWorkflow,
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
        ProjectMemberRole::Member => &[
            ProjectView,
            TaskView,
            TaskCreate,
            TaskUpdate,
            TaskAssign,
            TaskComment,
        ],
        ProjectMemberRole::Viewer => &[ProjectView, TaskView, TaskComment],
    }
}

/// Permissions that `project:manage_any` unlocks on a private project the
/// viewer is not a member of. Task content stays hidden.
const MANAGE_ANY_COVERS: [Permission; 4] = [
    Permission::ProjectView,
    Permission::ProjectArchive,
    Permission::ProjectDelete,
    Permission::ProjectManageMembers,
];

/// What the access decision needs to know about a project and the viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectAccessFacts {
    pub visibility: ProjectVisibility,
    /// The viewer's role in the project, if they are a member.
    pub member_role: Option<ProjectMemberRole>,
}

/// Pure decision. `workspace_grants` answers "does the viewer's workspace
/// role grant this permission at workspace scope?" (`None` = not a workspace
/// member at all).
pub fn decide_in_project(
    facts: ProjectAccessFacts,
    permission: Permission,
    workspace_grants: impl Fn(Permission) -> Option<bool>,
) -> Decision {
    let Some(grants_permission) = workspace_grants(permission) else {
        return Decision::DenyNotMember;
    };
    let role_grants = |p: Permission| {
        facts
            .member_role
            .is_some_and(|role| project_role_permissions(role).contains(&p))
    };
    let manage_any = || workspace_grants(Permission::ProjectManageAny) == Some(true);

    if role_grants(permission) {
        return Decision::Allow;
    }
    match facts.visibility {
        ProjectVisibility::Workspace => {
            if grants_permission {
                Decision::Allow
            } else {
                Decision::DenyMissingPermission(permission)
            }
        }
        ProjectVisibility::Private => {
            if MANAGE_ANY_COVERS.contains(&permission) && manage_any() {
                return Decision::Allow;
            }
            let can_see = facts.member_role.is_some() || manage_any();
            if can_see {
                Decision::DenyMissingPermission(permission)
            } else {
                Decision::DenyNotMember
            }
        }
    }
}

/// Asks the [`Authorizer`] about one workspace-scope permission:
/// `Some(true)` granted, `Some(false)` member without it, `None` not a member.
pub async fn workspace_grant(
    authorizer: &dyn Authorizer,
    viewer: &Viewer,
    workspace_id: Uuid,
    permission: Permission,
) -> Result<Option<bool>, AppError> {
    Ok(
        match authorizer
            .check(viewer, permission, Scope::Workspace(workspace_id))
            .await?
        {
            Decision::Allow => Some(true),
            Decision::DenyMissingPermission(_) => Some(false),
            Decision::DenyNotMember => None,
        },
    )
}

/// Async version of [`decide_in_project`] backed by the [`Authorizer`].
pub async fn check_in_project(
    authorizer: &dyn Authorizer,
    viewer: &Viewer,
    workspace_id: Uuid,
    facts: ProjectAccessFacts,
    permission: Permission,
) -> Result<Decision, AppError> {
    let direct = workspace_grant(authorizer, viewer, workspace_id, permission).await?;
    // Only private projects consult `project:manage_any`; skip the lookup
    // otherwise (and for outsiders, who are refused anyway).
    let manage_any = if facts.visibility == ProjectVisibility::Private && direct.is_some() {
        workspace_grant(
            authorizer,
            viewer,
            workspace_id,
            Permission::ProjectManageAny,
        )
        .await?
    } else {
        Some(false)
    };
    Ok(decide_in_project(facts, permission, |p| {
        if p == permission {
            direct
        } else if p == Permission::ProjectManageAny {
            manage_any
        } else {
            Some(false)
        }
    }))
}

/// Turns a decision into the error the API returns. `what` names the
/// resource for NOT_FOUND messages ("Project", "Task").
pub fn enforce(decision: Decision, what: &str) -> Result<(), AppError> {
    match decision {
        Decision::Allow => Ok(()),
        Decision::DenyNotMember => Err(AppError::NotFound(format!("{what} not found."))),
        Decision::DenyMissingPermission(permission) => Err(AppError::Forbidden(format!(
            "You do not have the `{permission}` permission in this project."
        ))),
    }
}

/// Every permission the viewer holds in a project, for `viewerPermissions`
/// (UI gating).
pub async fn permissions_in_project(
    authorizer: &dyn Authorizer,
    viewer: &Viewer,
    workspace_id: Uuid,
    facts: ProjectAccessFacts,
) -> Result<Vec<&'static str>, AppError> {
    let mut granted = Vec::new();
    for permission in Permission::ALL {
        let is_project_permission = permission.name().starts_with("project:")
            || permission.name().starts_with("task:")
            || matches!(
                permission,
                Permission::CommentModerate | Permission::LabelManage | Permission::ViewShare
            );
        if is_project_permission
            && check_in_project(authorizer, viewer, workspace_id, facts, permission).await?
                == Decision::Allow
        {
            granted.push(permission.name());
        }
    }
    Ok(granted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::{WorkspaceRole, system_role_permissions};

    fn role_grants(role: Option<WorkspaceRole>) -> impl Fn(Permission) -> Option<bool> {
        move |p| role.map(|role| system_role_permissions(role).contains(&p))
    }

    fn facts(
        visibility: ProjectVisibility,
        member_role: Option<ProjectMemberRole>,
    ) -> ProjectAccessFacts {
        ProjectAccessFacts {
            visibility,
            member_role,
        }
    }

    #[test]
    fn workspace_projects_follow_the_workspace_role() {
        let open = facts(ProjectVisibility::Workspace, None);
        let member = role_grants(Some(WorkspaceRole::Member));
        assert_eq!(
            decide_in_project(open, Permission::TaskCreate, &member),
            Decision::Allow
        );
        assert_eq!(
            decide_in_project(open, Permission::ProjectManageWorkflow, &member),
            Decision::DenyMissingPermission(Permission::ProjectManageWorkflow)
        );
        let admin = role_grants(Some(WorkspaceRole::Admin));
        assert_eq!(
            decide_in_project(open, Permission::ProjectManageWorkflow, &admin),
            Decision::Allow
        );
    }

    #[test]
    fn project_leads_manage_their_project_whatever_their_workspace_role() {
        let led = facts(ProjectVisibility::Workspace, Some(ProjectMemberRole::Lead));
        let member = role_grants(Some(WorkspaceRole::Member));
        for permission in [
            Permission::ProjectManageWorkflow,
            Permission::TaskDelete,
            Permission::CommentModerate,
        ] {
            assert_eq!(decide_in_project(led, permission, &member), Decision::Allow);
        }
        assert_eq!(
            decide_in_project(led, Permission::ProjectDelete, &member),
            Decision::DenyMissingPermission(Permission::ProjectDelete)
        );
    }

    #[test]
    fn private_projects_are_invisible_to_non_members() {
        let private = facts(ProjectVisibility::Private, None);
        for role in [WorkspaceRole::Member] {
            assert_eq!(
                decide_in_project(private, Permission::ProjectView, role_grants(Some(role))),
                Decision::DenyNotMember
            );
        }
        assert_eq!(
            decide_in_project(private, Permission::TaskView, role_grants(None)),
            Decision::DenyNotMember
        );
    }

    #[test]
    fn admins_manage_private_projects_without_reading_tasks() {
        let private = facts(ProjectVisibility::Private, None);
        let admin = role_grants(Some(WorkspaceRole::Admin));
        for permission in MANAGE_ANY_COVERS {
            assert_eq!(
                decide_in_project(private, permission, &admin),
                Decision::Allow
            );
        }
        assert_eq!(
            decide_in_project(private, Permission::TaskView, &admin),
            Decision::DenyMissingPermission(Permission::TaskView)
        );
    }

    #[test]
    fn private_project_viewers_read_and_comment_only() {
        let viewer = facts(ProjectVisibility::Private, Some(ProjectMemberRole::Viewer));
        let owner = role_grants(Some(WorkspaceRole::Owner));
        assert_eq!(
            decide_in_project(viewer, Permission::TaskView, &owner),
            Decision::Allow
        );
        assert_eq!(
            decide_in_project(viewer, Permission::TaskComment, &owner),
            Decision::Allow
        );
        assert_eq!(
            decide_in_project(viewer, Permission::TaskUpdate, &owner),
            Decision::DenyMissingPermission(Permission::TaskUpdate)
        );
    }

    #[test]
    fn removed_workspace_members_lose_project_roles_too() {
        let member = facts(ProjectVisibility::Private, Some(ProjectMemberRole::Lead));
        assert_eq!(
            decide_in_project(member, Permission::TaskView, role_grants(None)),
            Decision::DenyNotMember
        );
    }
}
