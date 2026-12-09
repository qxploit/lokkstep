//! What the tasks module tells the access engine (spec 01, 7.2 and 7.3;
//! spec 02, section 6):
//!
//! - projects are scopes: chain `project -> team (if any) -> workspace`,
//!   private when `visibility = 'private'` ([`ProjectResolver`]);
//! - tasks are resources of type `task`: chain `task -> project chain`, so
//!   a grant on one task (the `task_collaborator` role) works
//!   ([`TaskResolver`]);
//! - `project_members` rows act as the implicit `project_lead`,
//!   `project_member` and `project_viewer` roles ([`ProjectMembership`]);
//! - a team that still owns live projects cannot be deleted
//!   ([`ProjectsInTeam`]).
//!
//! [`register`] adds all of them to a [`ScopeRegistry`] at startup.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    model::{ProjectMemberRole, ProjectVisibility},
    permissions::{PROJECT_VIEW, TASK_VIEW},
};
use crate::{
    AppError,
    permissions::Permission,
    rbac::{
        ScopeKey, ScopeType,
        scopes::{
            ChainEntry, MembershipGrant, MembershipProvider, ResolvedScope, ScopeRegistry,
            ScopeResolver, TeamContentCheck,
        },
        system_roles,
    },
};

/// Resource type of tasks in `Scope::Resource` and `role_assignments`.
pub const TASK_RESOURCE: &str = "task";

/// Registers the module's resolvers, membership provider and team content
/// check.
pub fn register(registry: &mut ScopeRegistry) {
    registry.register_resolver(Arc::new(ProjectResolver));
    registry.register_resolver(Arc::new(TaskResolver));
    registry.register_membership(Arc::new(ProjectMembership));
    registry.register_team_content(Arc::new(ProjectsInTeam));
}

/// The implicit system role of a project membership row.
pub fn membership_role_key(role: ProjectMemberRole) -> &'static str {
    match role {
        ProjectMemberRole::Lead => system_roles::PROJECT_LEAD.key,
        ProjectMemberRole::Member => system_roles::PROJECT_MEMBER.key,
        ProjectMemberRole::Viewer => system_roles::PROJECT_VIEWER.key,
    }
}

/// The chain of a live project: the project, its team when it has one, the
/// workspace.
fn project_chain(
    workspace_id: Uuid,
    project_id: Uuid,
    team_id: Option<Uuid>,
    visibility: ProjectVisibility,
) -> Vec<ChainEntry> {
    let mut chain = vec![ChainEntry {
        key: ScopeKey::new(ScopeType::Project, project_id),
        resource_type: None,
        is_private: visibility == ProjectVisibility::Private,
    }];
    if let Some(team_id) = team_id {
        chain.push(ChainEntry {
            key: ScopeKey::new(ScopeType::Team, team_id),
            resource_type: None,
            is_private: false,
        });
    }
    chain.push(ChainEntry {
        key: ScopeKey::workspace(workspace_id),
        resource_type: None,
        is_private: false,
    });
    chain
}

// ---------------------------------------------------------------- projects

/// Projects as `Scope::Project`. Deleted projects do not resolve (checks on
/// them answer "not found"; see `TasksService::restore_project` for the
/// one operation on a deleted project).
struct ProjectResolver;

impl ScopeResolver for ProjectResolver {
    fn scope_type(&self) -> ScopeType {
        ScopeType::Project
    }

    fn resource_type(&self) -> &'static str {
        "project"
    }

    fn view_permission(&self) -> Permission {
        PROJECT_VIEW
    }

    fn resolve<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<ResolvedScope>, AppError>> {
        Box::pin(async move {
            let row: Option<(Uuid, Option<Uuid>, ProjectVisibility)> = sqlx::query_as(
                "SELECT workspace_id, team_id, visibility FROM projects
                  WHERE id = $1 AND deleted_at IS NULL",
            )
            .bind(id)
            .fetch_optional(db)
            .await?;
            Ok(
                row.map(|(workspace_id, team_id, visibility)| ResolvedScope {
                    workspace_id,
                    chain: project_chain(workspace_id, id, team_id, visibility),
                }),
            )
        })
    }

    fn label<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async move {
            Ok(
                sqlx::query_scalar("SELECT name FROM projects WHERE id = $1")
                    .bind(id)
                    .fetch_optional(db)
                    .await?,
            )
        })
    }
}

// ------------------------------------------------------------------- tasks

/// Tasks as `Scope::Resource { resource_type: "task" }`: the task, then its
/// project's chain. A task is never private itself; its project may be.
struct TaskResolver;

impl ScopeResolver for TaskResolver {
    fn scope_type(&self) -> ScopeType {
        ScopeType::Resource
    }

    fn resource_type(&self) -> &'static str {
        TASK_RESOURCE
    }

    fn view_permission(&self) -> Permission {
        TASK_VIEW
    }

    fn resolve<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<ResolvedScope>, AppError>> {
        Box::pin(async move {
            let row: Option<(Uuid, Uuid, Option<Uuid>, ProjectVisibility)> = sqlx::query_as(
                "SELECT p.workspace_id, p.id, p.team_id, p.visibility
                   FROM tasks t JOIN projects p ON p.id = t.project_id
                  WHERE t.id = $1 AND t.deleted_at IS NULL AND p.deleted_at IS NULL",
            )
            .bind(id)
            .fetch_optional(db)
            .await?;
            Ok(row.map(|(workspace_id, project_id, team_id, visibility)| {
                let mut chain = vec![ChainEntry {
                    key: ScopeKey::new(ScopeType::Resource, id),
                    resource_type: Some(TASK_RESOURCE),
                    is_private: false,
                }];
                chain.extend(project_chain(workspace_id, project_id, team_id, visibility));
                ResolvedScope {
                    workspace_id,
                    chain,
                }
            }))
        })
    }

    fn label<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async move {
            Ok(sqlx::query_scalar(
                "SELECT p.key || '-' || t.number || ' ' || t.title
                   FROM tasks t JOIN projects p ON p.id = t.project_id WHERE t.id = $1",
            )
            .bind(id)
            .fetch_optional(db)
            .await?)
        })
    }
}

// ------------------------------------------------------------- memberships

/// `project_members.role` as implicit roles on the project.
struct ProjectMembership;

impl MembershipProvider for ProjectMembership {
    fn name(&self) -> &'static str {
        "project"
    }

    fn roles_of<'a>(
        &'a self,
        db: &'a PgPool,
        workspace_id: Uuid,
        user_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<MembershipGrant>, AppError>> {
        Box::pin(async move {
            let rows: Vec<(Uuid, ProjectMemberRole)> = sqlx::query_as(
                "SELECT pm.project_id, pm.role
                   FROM project_members pm
                   JOIN projects p ON p.id = pm.project_id AND p.deleted_at IS NULL
                  WHERE pm.workspace_id = $1 AND pm.user_id = $2",
            )
            .bind(workspace_id)
            .bind(user_id)
            .fetch_all(db)
            .await?;
            Ok(rows
                .into_iter()
                .map(|(project_id, role)| MembershipGrant {
                    scope: ScopeKey::new(ScopeType::Project, project_id),
                    resource_type: None,
                    role_key: membership_role_key(role),
                    via_group_id: None,
                })
                .collect())
        })
    }
}

/// Live projects owned by a team.
struct ProjectsInTeam;

impl TeamContentCheck for ProjectsInTeam {
    fn items_in_team<'a>(
        &'a self,
        db: &'a PgPool,
        team_id: Uuid,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            Ok(sqlx::query_scalar(
                "SELECT count(*) FROM projects WHERE team_id = $1 AND deleted_at IS NULL",
            )
            .bind(team_id)
            .fetch_one(db)
            .await?)
        })
    }
}
