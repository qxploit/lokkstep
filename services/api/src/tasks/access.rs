//! Who may do what in a project.
//!
//! Every check goes through the [`Authorizer`] at the narrowest scope that
//! applies: the task (`Scope::Resource { "task" }`) when one is involved,
//! otherwise the project (`Scope::Project`). The tasks module registers its
//! scopes with the access engine ([`super::scopes`]), so the engine itself
//! applies the two project rules of spec 01 (sections 7.3 and 7.4):
//!
//! 1. **Project membership** (`project_members.role`) grants the implicit
//!    `project_lead`, `project_member` or `project_viewer` role on the
//!    project, whatever the workspace role is.
//! 2. **Privacy**: grants made above a private project (workspace, team)
//!    do not reach it, except permissions flagged `crosses_private`
//!    (`project:manage_any`).
//!
//! This module adds the one rule that is about the project module itself:
//! `project:manage_any` lets owners and admins see, archive, delete and
//! manage the members of a private project they are not in, without
//! reading its tasks ([`MANAGE_ANY_COVERS`]).
//!
//! Someone who cannot see a project at all gets NOT_FOUND, never FORBIDDEN,
//! so private project ids cannot be probed.

use uuid::Uuid;

use super::{
    model::{ProjectRow, ProjectVisibility},
    permissions::{
        PERMISSIONS, PROJECT_ARCHIVE, PROJECT_DELETE, PROJECT_MANAGE_ANY, PROJECT_MANAGE_MEMBERS,
        PROJECT_VIEW,
    },
    scopes::TASK_RESOURCE,
};
use crate::{
    AppError,
    auth::Viewer,
    permissions::{Authorizer, Decision, Permission, Scope},
};

/// Permissions that `project:manage_any` unlocks on a private project the
/// viewer is not a member of. Task content stays hidden.
pub const MANAGE_ANY_COVERS: [Permission; 4] = [
    PROJECT_VIEW,
    PROJECT_ARCHIVE,
    PROJECT_DELETE,
    PROJECT_MANAGE_MEMBERS,
];

/// The scope a check runs on: the task when there is one (so grants on the
/// task itself count), otherwise the project.
pub fn project_scope(project: &ProjectRow, task_id: Option<Uuid>) -> Scope {
    match task_id {
        Some(task_id) => Scope::Resource {
            workspace_id: project.workspace_id,
            resource_type: TASK_RESOURCE,
            resource_id: task_id,
        },
        None => Scope::Project {
            workspace_id: project.workspace_id,
            project_id: project.id,
        },
    }
}

/// Pure part of the decision: combines the engine's answer for `permission`
/// with whether the viewer holds `project:manage_any` on the project.
///
/// - granted by the engine: allowed;
/// - private project, `manage_any` held: the covered permissions are
///   allowed, the others are FORBIDDEN (the viewer knows the project
///   exists, so NOT_FOUND would be a lie);
/// - otherwise the engine's answer stands (NOT_FOUND when the viewer cannot
///   see the project, FORBIDDEN when they can).
pub fn combine(
    visibility: ProjectVisibility,
    permission: Permission,
    engine_decision: Decision,
    manage_any: bool,
) -> Decision {
    if engine_decision == Decision::Allow {
        return Decision::Allow;
    }
    if visibility == ProjectVisibility::Private && manage_any {
        return if MANAGE_ANY_COVERS.contains(&permission) {
            Decision::Allow
        } else {
            Decision::DenyMissingPermission(permission)
        };
    }
    engine_decision
}

/// Decision for one permission in a project (and on one of its tasks when
/// `task_id` is set).
pub async fn check_in_project(
    authorizer: &dyn Authorizer,
    viewer: &Viewer,
    project: &ProjectRow,
    task_id: Option<Uuid>,
    permission: Permission,
) -> Result<Decision, AppError> {
    let scope = project_scope(project, task_id);
    let decision = authorizer.check(viewer, permission, scope).await?;
    // Only private projects consult `project:manage_any`; skip the lookup
    // otherwise (and for outsiders of the workspace, who get nothing).
    let manage_any = decision != Decision::Allow
        && project.visibility == ProjectVisibility::Private
        && authorizer
            .check(viewer, PROJECT_MANAGE_ANY, project_scope(project, None))
            .await?
            == Decision::Allow;
    Ok(combine(
        project.visibility,
        permission,
        decision,
        manage_any,
    ))
}

/// Asks the [`Authorizer`] about one workspace-scope permission (list
/// queries, personal views): `Some(true)` granted, `Some(false)` member
/// without it, `None` not a member.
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

/// Every tasks-module permission the viewer holds in a project, for
/// `viewerPermissions` (UI gating). One engine call for the whole set, plus
/// the `project:manage_any` rule for private projects.
pub async fn permissions_in_project(
    authorizer: &dyn Authorizer,
    viewer: &Viewer,
    project: &ProjectRow,
) -> Result<Vec<&'static str>, AppError> {
    let held = authorizer
        .effective(viewer, project_scope(project, None))
        .await?;
    let manage_any =
        project.visibility == ProjectVisibility::Private && held.contains(PROJECT_MANAGE_ANY);
    Ok(PERMISSIONS
        .iter()
        .map(|def| def.permission)
        .filter(|permission| {
            held.contains(*permission) || (manage_any && MANAGE_ANY_COVERS.contains(permission))
        })
        .map(Permission::name)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::permissions::{TASK_UPDATE, TASK_VIEW};

    #[test]
    fn engine_grants_always_win() {
        for visibility in [ProjectVisibility::Workspace, ProjectVisibility::Private] {
            assert_eq!(
                combine(visibility, TASK_UPDATE, Decision::Allow, false),
                Decision::Allow
            );
        }
    }

    #[test]
    fn manage_any_covers_administration_of_private_projects_only() {
        let hidden = Decision::DenyNotMember;
        for permission in MANAGE_ANY_COVERS {
            assert_eq!(
                combine(ProjectVisibility::Private, permission, hidden, true),
                Decision::Allow
            );
        }
        // Content stays hidden, but the viewer knows the project exists.
        assert_eq!(
            combine(ProjectVisibility::Private, TASK_VIEW, hidden, true),
            Decision::DenyMissingPermission(TASK_VIEW)
        );
    }

    #[test]
    fn private_projects_stay_invisible_without_manage_any() {
        assert_eq!(
            combine(
                ProjectVisibility::Private,
                PROJECT_VIEW,
                Decision::DenyNotMember,
                false
            ),
            Decision::DenyNotMember
        );
    }

    #[test]
    fn manage_any_means_nothing_on_workspace_projects() {
        let missing = Decision::DenyMissingPermission(PROJECT_DELETE);
        assert_eq!(
            combine(ProjectVisibility::Workspace, PROJECT_DELETE, missing, true),
            missing
        );
    }
}
