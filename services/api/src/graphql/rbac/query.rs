//! Queries of the access API. Each names the permission it needs.

use async_graphql::{Context, ID, Object, ResultExt, connection::Connection};
use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;

use super::{
    access_service,
    inputs::{AuditFilterInput, PrincipalInput, RolePreviewInput, ScopeInput, optional_id},
    pagination::{connection, decode_cursor, page_size},
    types::{
        AccessExplanationNode, AssignmentNode, AuditEntryNode, DepartmentNode,
        EffectivePermissionNode, GroupNode, PermissionInfo, PositionNode, RoleChangePreviewNode,
        RoleNode,
    },
};
use crate::{
    AppError,
    graphql::current_viewer,
    rbac::{GroupKind, ScopeKey, audit::AuditFilter, queries::AssignmentFilter, service::parse_id},
    workspaces::parse_workspace_id,
};

/// Access queries, merged into the root `Query`.
#[derive(Default)]
pub struct RbacQuery;

#[Object]
impl RbacQuery {
    /// Every permission of the catalog, deprecated ones included. Signed in.
    async fn permission_catalog(
        &self,
        ctx: &Context<'_>,
    ) -> async_graphql::Result<Vec<PermissionInfo>> {
        async {
            current_viewer(ctx).await?;
            let catalog = access_service(ctx)?.permission_catalog().await?;
            Ok::<_, AppError>(catalog.into_iter().map(PermissionInfo::from).collect())
        }
        .await
        .extend()
    }

    /// Roles usable in a workspace: system roles first, then custom roles.
    /// Needs `roles:view`.
    async fn roles(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        #[graphql(default = true)] include_system: bool,
    ) -> async_graphql::Result<Vec<RoleNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let roles = access_service(ctx)?
                .roles(&viewer, workspace_id, include_system)
                .await?;
            Ok::<_, AppError>(
                roles
                    .into_iter()
                    .map(|role| RoleNode::new(role, Some(workspace_id)))
                    .collect(),
            )
        }
        .await
        .extend()
    }

    /// One role. System roles are visible to everyone signed in; custom
    /// roles need `roles:view` in their workspace. Null when not visible.
    async fn role(&self, ctx: &Context<'_>, id: ID) -> async_graphql::Result<Option<RoleNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let Ok(role_id) = parse_id(&id, "Role") else {
                return Ok(None);
            };
            let role = access_service(ctx)?.role(&viewer, role_id).await?;
            Ok::<_, AppError>(role.map(|role| RoleNode::new(role, None)))
        }
        .await
        .extend()
    }

    /// Role assignments of a workspace, oldest first. Needs `roles:view`
    /// (with a `scope` filter, `roles:assign` there also suffices).
    // Each argument is a GraphQL argument of the field; async-graphql maps
    // them one to one, so the list cannot be grouped into a struct.
    #[allow(clippy::too_many_arguments)]
    async fn role_assignments(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        scope: Option<ScopeInput>,
        principal: Option<PrincipalInput>,
        role_id: Option<ID>,
        #[graphql(default = false)] include_expired: bool,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, AssignmentNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let service = access_service(ctx)?;
            let filter = AssignmentFilter {
                scope: scope
                    .map(|s| s.to_scope(&service, workspace_id))
                    .transpose()?,
                principal: principal.map(|p| p.to_principal()).transpose()?,
                role_id: optional_id(role_id.as_ref(), "Role")?,
                include_expired,
            };
            let limit = page_size(first)?;
            let after_id: Option<Uuid> = decode_cursor("assignments", after.as_deref())?;
            let rows = service
                .role_assignments(&viewer, workspace_id, &filter, after_id, limit + 1)
                .await?;
            Ok::<_, AppError>(connection(
                rows,
                limit,
                after_id.is_some(),
                "assignments",
                |a| json!(a.id),
                AssignmentNode,
            ))
        }
        .await
        .extend()
    }

    /// Groups and teams by name. Needs `groups:view`.
    async fn groups(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        kind: Option<GroupKind>,
        search: Option<String>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, GroupNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let limit = page_size(first)?;
            let after_key: Option<(String, Uuid)> = decode_cursor("groups", after.as_deref())?;
            let has_previous = after_key.is_some();
            let rows = access_service(ctx)?
                .groups(
                    &viewer,
                    workspace_id,
                    kind,
                    search.as_deref(),
                    after_key,
                    limit + 1,
                )
                .await?;
            Ok::<_, AppError>(connection(
                rows,
                limit,
                has_previous,
                "groups",
                |g| json!([g.name.to_lowercase(), g.id]),
                GroupNode,
            ))
        }
        .await
        .extend()
    }

    /// One group or team. Needs `groups:view`; null when not visible.
    async fn group(&self, ctx: &Context<'_>, id: ID) -> async_graphql::Result<Option<GroupNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let Ok(group_id) = parse_id(&id, "Group") else {
                return Ok(None);
            };
            Ok::<_, AppError>(
                access_service(ctx)?
                    .group(&viewer, group_id)
                    .await?
                    .map(GroupNode),
            )
        }
        .await
        .extend()
    }

    /// Every department as a flat list (clients build the tree). Needs
    /// `org:view`.
    async fn departments(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<Vec<DepartmentNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let departments = access_service(ctx)?
                .departments(&viewer, workspace_id)
                .await?;
            Ok::<_, AppError>(departments.into_iter().map(DepartmentNode).collect())
        }
        .await
        .extend()
    }

    /// One department. Needs `org:view`; null when not visible.
    async fn department(
        &self,
        ctx: &Context<'_>,
        id: ID,
    ) -> async_graphql::Result<Option<DepartmentNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let Ok(department_id) = parse_id(&id, "Department") else {
                return Ok(None);
            };
            Ok::<_, AppError>(
                access_service(ctx)?
                    .department(&viewer, department_id)
                    .await?
                    .map(DepartmentNode),
            )
        }
        .await
        .extend()
    }

    /// One position. Needs `org:view`; null when not visible.
    async fn position(
        &self,
        ctx: &Context<'_>,
        id: ID,
    ) -> async_graphql::Result<Option<PositionNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let Ok(position_id) = parse_id(&id, "Position") else {
                return Ok(None);
            };
            Ok::<_, AppError>(
                access_service(ctx)?
                    .position(&viewer, position_id)
                    .await?
                    .map(PositionNode),
            )
        }
        .await
        .extend()
    }

    /// Positions by title, optionally of one department or vacant only.
    /// Needs `org:view`.
    async fn positions(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        department_id: Option<ID>,
        vacant_only: Option<bool>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, PositionNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let department_id = optional_id(department_id.as_ref(), "Department")?;
            let limit = page_size(first)?;
            let after_key: Option<(String, Uuid)> = decode_cursor("positions", after.as_deref())?;
            let has_previous = after_key.is_some();
            let rows = access_service(ctx)?
                .positions(
                    &viewer,
                    workspace_id,
                    department_id,
                    vacant_only.unwrap_or(false),
                    after_key,
                    limit + 1,
                )
                .await?;
            Ok::<_, AppError>(connection(
                rows,
                limit,
                has_previous,
                "positions",
                |p| json!([p.title.to_lowercase(), p.id]),
                PositionNode,
            ))
        }
        .await
        .extend()
    }

    /// Effective permissions of a user (the viewer by default) at a scope,
    /// with sources. Yourself, or `access:explain` at the scope.
    async fn effective_permissions(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        user_id: Option<ID>,
        scope: ScopeInput,
    ) -> async_graphql::Result<Vec<EffectivePermissionNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let service = access_service(ctx)?;
            let scope = scope.to_scope(&service, workspace_id)?;
            let items = service
                .effective_permissions(&viewer, user_id.as_ref().map(|id| id.as_str()), scope)
                .await?;
            Ok::<_, AppError>(
                items
                    .into_iter()
                    .map(|item| EffectivePermissionNode { item, workspace_id })
                    .collect(),
            )
        }
        .await
        .extend()
    }

    /// Why a user (the viewer by default) has or lacks a permission at a
    /// scope: every path, the roles that would grant it, whom to ask.
    /// Yourself, or `access:explain` at the scope.
    async fn explain_access(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        user_id: Option<ID>,
        permission: String,
        scope: ScopeInput,
    ) -> async_graphql::Result<AccessExplanationNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let service = access_service(ctx)?;
            let scope = scope.to_scope(&service, workspace_id)?;
            let explanation = service
                .explain_access(
                    &viewer,
                    user_id.as_ref().map(|id| id.as_str()),
                    &permission,
                    scope,
                )
                .await?;
            Ok::<_, AppError>(AccessExplanationNode(explanation))
        }
        .await
        .extend()
    }

    /// The viewer's own permission names at a scope, for UI gating.
    /// NOT_FOUND when the viewer cannot see the scope.
    async fn my_permissions(
        &self,
        ctx: &Context<'_>,
        scope: ScopeInput,
    ) -> async_graphql::Result<Vec<String>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let service = access_service(ctx)?;
            let scope = service
                .locate_scope(scope.scope_type, &scope.id, scope.resource_type.as_deref())
                .await?;
            let names = service.my_permissions(&viewer, scope).await?;
            Ok::<_, AppError>(names.into_iter().map(str::to_string).collect())
        }
        .await
        .extend()
    }

    /// The access audit log, newest first. Needs `audit:view`.
    async fn audit_log(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        filter: Option<AuditFilterInput>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, AuditEntryNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let service = access_service(ctx)?;
            let filter = match filter {
                None => AuditFilter::default(),
                Some(input) => AuditFilter {
                    from: input.from,
                    to: input.to,
                    actions: input.actions.unwrap_or_default(),
                    target_user_id: input.target_user_id.map(|id| id.to_string()),
                    actor_user_id: input.actor_user_id.map(|id| id.to_string()),
                    role_id: optional_id(input.role_id.as_ref(), "Role")?,
                    scope: input
                        .scope
                        .map(|s| {
                            Ok::<_, AppError>(ScopeKey::new(
                                s.scope_type,
                                parse_id(&s.id, "Scope")?,
                            ))
                        })
                        .transpose()?,
                },
            };
            let limit = page_size(first)?;
            let after_key: Option<(DateTime<Utc>, Uuid)> =
                decode_cursor("audit", after.as_deref())?;
            let rows = service
                .audit_log(&viewer, workspace_id, &filter, after_key, limit + 1)
                .await?;
            Ok::<_, AppError>(connection(
                rows,
                limit,
                after_key.is_some(),
                "audit",
                |e| json!([e.occurred_at, e.id]),
                AuditEntryNode,
            ))
        }
        .await
        .extend()
    }

    /// What replacing a custom role's permissions would change: added and
    /// removed permissions, affected assignments and people. Needs
    /// `roles:manage`.
    async fn role_preview_change(
        &self,
        ctx: &Context<'_>,
        input: RolePreviewInput,
    ) -> async_graphql::Result<RoleChangePreviewNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let role_id = parse_id(&input.role_id, "Role")?;
            let preview = access_service(ctx)?
                .preview_role_change(&viewer, role_id, &input.permissions)
                .await?;
            Ok::<_, AppError>(RoleChangePreviewNode(preview))
        }
        .await
        .extend()
    }
}
