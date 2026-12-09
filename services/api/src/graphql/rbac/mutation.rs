//! Mutations of the access API. Each names the permission it needs and the
//! business error codes it can answer (see `crate::rbac::errors`).

use async_graphql::{Context, ID, Object, ResultExt};
use chrono::{DateTime, Utc};

use super::{
    access_service,
    inputs::{
        AssignPositionInput, CreateDepartmentInput, CreateGroupInput, CreatePositionInput,
        CreateRoleInput, GrantRoleInput, UpdateDepartmentInput, UpdateGroupInput,
        UpdatePositionInput, UpdateRoleInput, optional_id,
    },
    types::{
        AssignmentNode, DepartmentNode, GroupMemberNode, GroupNode, HolderNode, PositionNode,
        RoleNode,
    },
};
use crate::{
    AppError,
    graphql::current_viewer,
    rbac::{
        assignments::GrantRole,
        groups::{CreateGroup, UpdateGroup},
        org::{AssignPosition, CreateDepartment, CreatePosition, UpdateDepartment, UpdatePosition},
        roles::{CreateRole, UpdateRole},
        service::parse_id,
    },
    workspaces::parse_workspace_id,
};

fn ids(raw: &[ID]) -> Vec<String> {
    raw.iter().map(|id| id.trim().to_string()).collect()
}

/// Access mutations, merged into the root `Mutation`.
#[derive(Default)]
pub struct RbacMutation;

#[Object]
impl RbacMutation {
    /// Creates a custom role. Needs `roles:manage` and every added
    /// permission (owners exempt). Errors: INVALID_ROLE_KEY, ROLE_KEY_TAKEN,
    /// UNKNOWN_PERMISSION, PERMISSION_SCOPE_MISMATCH, ESCALATION_DENIED,
    /// TOO_MANY_ITEMS.
    async fn create_role(
        &self,
        ctx: &Context<'_>,
        input: CreateRoleInput,
    ) -> async_graphql::Result<RoleNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&input.workspace_id)?;
            let role = access_service(ctx)?
                .create_role(
                    &viewer,
                    CreateRole {
                        workspace_id,
                        key: input.key,
                        name: input.name,
                        description: input.description,
                        permissions: input.permissions,
                        assignable_scope_types: input.assignable_scope_types,
                        resource_type: input.resource_type,
                        copy_from_role_id: optional_id(input.copy_from_role_id.as_ref(), "Role")?,
                    },
                )
                .await?;
            Ok::<_, AppError>(RoleNode::new(role, Some(workspace_id)))
        }
        .await
        .extend()
    }

    /// Edits a custom role. Needs `roles:manage`. Errors:
    /// SYSTEM_ROLE_IMMUTABLE, VERSION_CONFLICT, UNKNOWN_PERMISSION,
    /// PERMISSION_SCOPE_MISMATCH, ROLE_SCOPE_MISMATCH, ESCALATION_DENIED.
    async fn update_role(
        &self,
        ctx: &Context<'_>,
        input: UpdateRoleInput,
    ) -> async_graphql::Result<RoleNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let role = access_service(ctx)?
                .update_role(
                    &viewer,
                    UpdateRole {
                        role_id: parse_id(&input.role_id, "Role")?,
                        expected_version: input.expected_version,
                        name: input.name,
                        description: input.description,
                        permissions: input.permissions,
                        assignable_scope_types: input.assignable_scope_types,
                    },
                )
                .await?;
            Ok::<_, AppError>(RoleNode::new(role, None))
        }
        .await
        .extend()
    }

    /// Deletes a custom role. Needs `roles:manage`. Errors:
    /// SYSTEM_ROLE_IMMUTABLE, ROLE_IN_USE (unless `revokeAssignments`).
    async fn delete_role(
        &self,
        ctx: &Context<'_>,
        role_id: ID,
        #[graphql(default = false)] revoke_assignments: bool,
    ) -> async_graphql::Result<ID> {
        async {
            let viewer = current_viewer(ctx).await?;
            let role_id = parse_id(&role_id, "Role")?;
            let deleted = access_service(ctx)?
                .delete_role(&viewer, role_id, revoke_assignments)
                .await?;
            Ok::<_, AppError>(ID(deleted.to_string()))
        }
        .await
        .extend()
    }

    /// Grants a role to up to 100 principals at a scope. Needs
    /// `roles:assign` at the scope and every permission of the role there.
    /// Errors: INVALID_SCOPE, INVALID_PRINCIPAL, ROLE_SCOPE_MISMATCH,
    /// ESCALATION_DENIED, ASSIGNMENT_EXISTS, EXPIRY_IN_PAST, TOO_MANY_ITEMS.
    async fn grant_role(
        &self,
        ctx: &Context<'_>,
        input: GrantRoleInput,
    ) -> async_graphql::Result<Vec<AssignmentNode>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&input.workspace_id)?;
            let scope_id = uuid::Uuid::parse_str(input.scope.id.trim())
                .map_err(|_| crate::rbac::errors::invalid_scope())?;
            let principals = input
                .principals
                .iter()
                .map(|p| p.to_principal())
                .collect::<Result<Vec<_>, _>>()?;
            let assignments = access_service(ctx)?
                .grant_role(
                    &viewer,
                    GrantRole {
                        workspace_id,
                        role_id: parse_id(&input.role_id, "Role")?,
                        principals,
                        scope_type: input.scope.scope_type,
                        scope_id,
                        resource_type: input.scope.resource_type,
                        expires_at: input.expires_at,
                        note: input.note,
                    },
                )
                .await?;
            Ok::<_, AppError>(assignments.into_iter().map(AssignmentNode).collect())
        }
        .await
        .extend()
    }

    /// Revokes a role assignment. Needs `roles:assign` at its scope.
    async fn revoke_role_assignment(
        &self,
        ctx: &Context<'_>,
        assignment_id: ID,
        note: Option<String>,
    ) -> async_graphql::Result<ID> {
        async {
            let viewer = current_viewer(ctx).await?;
            let assignment_id = parse_id(&assignment_id, "Role assignment")?;
            let revoked = access_service(ctx)?
                .revoke_assignment(&viewer, assignment_id, note.as_deref())
                .await?;
            Ok::<_, AppError>(ID(revoked.to_string()))
        }
        .await
        .extend()
    }

    /// Changes (or removes, with null) an assignment's expiry. Needs
    /// `roles:assign` at its scope. Errors: EXPIRY_IN_PAST, ESCALATION_DENIED.
    async fn update_role_assignment_expiry(
        &self,
        ctx: &Context<'_>,
        assignment_id: ID,
        expires_at: Option<DateTime<Utc>>,
    ) -> async_graphql::Result<AssignmentNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let assignment_id = parse_id(&assignment_id, "Role assignment")?;
            let assignment = access_service(ctx)?
                .update_assignment_expiry(&viewer, assignment_id, expires_at)
                .await?;
            Ok::<_, AppError>(AssignmentNode(assignment))
        }
        .await
        .extend()
    }

    /// Creates a group or a team. Needs `groups:manage`. Errors:
    /// GROUP_HANDLE_TAKEN, INVALID_GROUP_HANDLE, INVALID_PRINCIPAL.
    async fn create_group(
        &self,
        ctx: &Context<'_>,
        input: CreateGroupInput,
    ) -> async_graphql::Result<GroupNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let group = access_service(ctx)?
                .create_group(
                    &viewer,
                    CreateGroup {
                        workspace_id: parse_workspace_id(&input.workspace_id)?,
                        kind: input.kind,
                        name: input.name,
                        handle: input.handle,
                        description: input.description,
                        icon: input.icon,
                        color: input.color,
                        member_ids: ids(&input.member_ids.unwrap_or_default()),
                    },
                )
                .await?;
            Ok::<_, AppError>(GroupNode(group))
        }
        .await
        .extend()
    }

    /// Edits a group or team. Needs `groups:manage`. Errors:
    /// GROUP_HANDLE_TAKEN, VERSION_CONFLICT.
    async fn update_group(
        &self,
        ctx: &Context<'_>,
        input: UpdateGroupInput,
    ) -> async_graphql::Result<GroupNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let group = access_service(ctx)?
                .update_group(
                    &viewer,
                    UpdateGroup {
                        group_id: parse_id(&input.group_id, "Group")?,
                        expected_version: input.expected_version,
                        name: input.name,
                        handle: input.handle,
                        description: input.description,
                        icon: input.icon,
                        color: input.color,
                    },
                )
                .await?;
            Ok::<_, AppError>(GroupNode(group))
        }
        .await
        .extend()
    }

    /// Deletes a group or team. Needs `groups:manage`. Errors:
    /// TEAM_HAS_CONTENT.
    async fn delete_group(&self, ctx: &Context<'_>, group_id: ID) -> async_graphql::Result<ID> {
        async {
            let viewer = current_viewer(ctx).await?;
            let group_id = parse_id(&group_id, "Group")?;
            let deleted = access_service(ctx)?.delete_group(&viewer, group_id).await?;
            Ok::<_, AppError>(ID(deleted.to_string()))
        }
        .await
        .extend()
    }

    /// Adds members. Needs `group:manage_members` at workspace scope or, for
    /// a team, on the team (team leads). Errors: INVALID_PRINCIPAL,
    /// TOO_MANY_ITEMS.
    async fn add_group_members(
        &self,
        ctx: &Context<'_>,
        group_id: ID,
        user_ids: Vec<ID>,
    ) -> async_graphql::Result<GroupNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let group_id = parse_id(&group_id, "Group")?;
            let group = access_service(ctx)?
                .add_group_members(&viewer, group_id, &ids(&user_ids))
                .await?;
            Ok::<_, AppError>(GroupNode(group))
        }
        .await
        .extend()
    }

    /// Removes members. Removing yourself is always allowed; others need
    /// `group:manage_members`.
    async fn remove_group_members(
        &self,
        ctx: &Context<'_>,
        group_id: ID,
        user_ids: Vec<ID>,
    ) -> async_graphql::Result<GroupNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let group_id = parse_id(&group_id, "Group")?;
            let group = access_service(ctx)?
                .remove_group_members(&viewer, group_id, &ids(&user_ids))
                .await?;
            Ok::<_, AppError>(GroupNode(group))
        }
        .await
        .extend()
    }

    /// Makes a member lead or not. Needs `groups:manage`, or leading the
    /// group. Errors: INVALID_PRINCIPAL (not a member of the group).
    async fn set_group_lead(
        &self,
        ctx: &Context<'_>,
        group_id: ID,
        user_id: ID,
        is_lead: bool,
    ) -> async_graphql::Result<GroupMemberNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let group_id = parse_id(&group_id, "Group")?;
            let member = access_service(ctx)?
                .set_group_lead(&viewer, group_id, user_id.trim(), is_lead)
                .await?;
            Ok::<_, AppError>(GroupMemberNode(member))
        }
        .await
        .extend()
    }

    /// Creates a department. Needs `org:manage`. Errors: ALREADY_EXISTS
    /// (name among siblings, or code), INVALID_CODE.
    async fn create_department(
        &self,
        ctx: &Context<'_>,
        input: CreateDepartmentInput,
    ) -> async_graphql::Result<DepartmentNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let department = access_service(ctx)?
                .create_department(
                    &viewer,
                    CreateDepartment {
                        workspace_id: parse_workspace_id(&input.workspace_id)?,
                        name: input.name,
                        parent_id: optional_id(input.parent_id.as_ref(), "Parent department")?,
                        code: input.code,
                        description: input.description,
                    },
                )
                .await?;
            Ok::<_, AppError>(DepartmentNode(department))
        }
        .await
        .extend()
    }

    /// Edits or moves a department. Needs `org:manage`. Errors:
    /// DEPARTMENT_CYCLE, VERSION_CONFLICT, ALREADY_EXISTS.
    async fn update_department(
        &self,
        ctx: &Context<'_>,
        input: UpdateDepartmentInput,
    ) -> async_graphql::Result<DepartmentNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let department = access_service(ctx)?
                .update_department(
                    &viewer,
                    UpdateDepartment {
                        department_id: parse_id(&input.department_id, "Department")?,
                        expected_version: input.expected_version,
                        name: input.name,
                        parent_id: optional_id(input.parent_id.as_ref(), "Parent department")?,
                        clear_parent: input.clear_parent.unwrap_or(false),
                        code: input.code,
                        description: input.description,
                        head_position_id: optional_id(
                            input.head_position_id.as_ref(),
                            "Head position",
                        )?,
                    },
                )
                .await?;
            Ok::<_, AppError>(DepartmentNode(department))
        }
        .await
        .extend()
    }

    /// Deletes an empty department. Needs `org:manage`. Errors:
    /// DEPARTMENT_NOT_EMPTY.
    async fn delete_department(
        &self,
        ctx: &Context<'_>,
        department_id: ID,
    ) -> async_graphql::Result<ID> {
        async {
            let viewer = current_viewer(ctx).await?;
            let department_id = parse_id(&department_id, "Department")?;
            let deleted = access_service(ctx)?
                .delete_department(&viewer, department_id)
                .await?;
            Ok::<_, AppError>(ID(deleted.to_string()))
        }
        .await
        .extend()
    }

    /// Creates a position. Needs `org:manage`. Errors: ALREADY_EXISTS
    /// (code), INVALID_MAX_HOLDERS.
    async fn create_position(
        &self,
        ctx: &Context<'_>,
        input: CreatePositionInput,
    ) -> async_graphql::Result<PositionNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let position = access_service(ctx)?
                .create_position(
                    &viewer,
                    CreatePosition {
                        workspace_id: parse_workspace_id(&input.workspace_id)?,
                        department_id: parse_id(&input.department_id, "Department")?,
                        title: input.title,
                        code: input.code,
                        description: input.description,
                        reports_to_position_id: optional_id(
                            input.reports_to_position_id.as_ref(),
                            "Reports-to position",
                        )?,
                        max_holders: input.max_holders,
                    },
                )
                .await?;
            Ok::<_, AppError>(PositionNode(position))
        }
        .await
        .extend()
    }

    /// Edits or moves a position. Needs `org:manage`. Errors:
    /// REPORTING_CYCLE, VERSION_CONFLICT.
    async fn update_position(
        &self,
        ctx: &Context<'_>,
        input: UpdatePositionInput,
    ) -> async_graphql::Result<PositionNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let position = access_service(ctx)?
                .update_position(
                    &viewer,
                    UpdatePosition {
                        position_id: parse_id(&input.position_id, "Position")?,
                        expected_version: input.expected_version,
                        title: input.title,
                        department_id: optional_id(input.department_id.as_ref(), "Department")?,
                        reports_to_position_id: optional_id(
                            input.reports_to_position_id.as_ref(),
                            "Reports-to position",
                        )?,
                        clear_reports_to: input.clear_reports_to.unwrap_or(false),
                        code: input.code,
                        description: input.description,
                        max_holders: input.max_holders,
                        clear_max_holders: input.clear_max_holders.unwrap_or(false),
                    },
                )
                .await?;
            Ok::<_, AppError>(PositionNode(position))
        }
        .await
        .extend()
    }

    /// Deletes a position. Needs `org:manage`. Errors: POSITION_HAS_HOLDERS
    /// (unless `endHoldings`).
    async fn delete_position(
        &self,
        ctx: &Context<'_>,
        position_id: ID,
        #[graphql(default = false)] end_holdings: bool,
    ) -> async_graphql::Result<ID> {
        async {
            let viewer = current_viewer(ctx).await?;
            let position_id = parse_id(&position_id, "Position")?;
            let deleted = access_service(ctx)?
                .delete_position(&viewer, position_id, end_holdings)
                .await?;
            Ok::<_, AppError>(ID(deleted.to_string()))
        }
        .await
        .extend()
    }

    /// Makes someone hold a position (from now, or a future date). Needs
    /// `org:manage`. Errors: POSITION_FULL, HOLDING_OVERLAP,
    /// INVALID_PRINCIPAL, INVALID_DATES.
    async fn assign_position(
        &self,
        ctx: &Context<'_>,
        input: AssignPositionInput,
    ) -> async_graphql::Result<HolderNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let holder = access_service(ctx)?
                .assign_position(
                    &viewer,
                    AssignPosition {
                        position_id: parse_id(&input.position_id, "Position")?,
                        user_id: input.user_id.trim().to_string(),
                        starts_at: input.starts_at,
                        ends_at: input.ends_at,
                        is_primary: input.is_primary,
                        replace_current_holder: input.replace_current_holder.unwrap_or(false),
                    },
                )
                .await?;
            Ok::<_, AppError>(HolderNode(holder))
        }
        .await
        .extend()
    }

    /// Ends a holding (now by default). Needs `org:manage`. Errors:
    /// HOLDING_ALREADY_ENDED, INVALID_DATES.
    async fn end_position_holding(
        &self,
        ctx: &Context<'_>,
        holder_id: ID,
        ends_at: Option<DateTime<Utc>>,
        reason: Option<String>,
    ) -> async_graphql::Result<HolderNode> {
        async {
            let viewer = current_viewer(ctx).await?;
            let holder_id = parse_id(&holder_id, "Position holding")?;
            let holder = access_service(ctx)?
                .end_position_holding(&viewer, holder_id, ends_at, reason.as_deref())
                .await?;
            Ok::<_, AppError>(HolderNode(holder))
        }
        .await
        .extend()
    }
}
