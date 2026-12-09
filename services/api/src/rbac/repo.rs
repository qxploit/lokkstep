//! SQL lookups shared by the access services and the GraphQL read side.
//! Each takes any executor (pool or transaction). "Live" means not
//! soft-deleted / not revoked.

use sqlx::PgExecutor;
use uuid::Uuid;

use super::model::{
    ASSIGNMENT_COLUMNS, AssignmentRecord, DEPARTMENT_COLUMNS, DepartmentRecord, GROUP_COLUMNS,
    GroupRecord, HOLDER_COLUMNS, HolderRecord, POSITION_COLUMNS, PositionRecord, ROLE_COLUMNS,
    RoleRecord,
};
use crate::AppError;

/// A role by id, deleted ones included (assignments and audit entries keep
/// pointing at them).
pub async fn find_role<'e>(
    executor: impl PgExecutor<'e>,
    id: Uuid,
) -> Result<Option<RoleRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ROLE_COLUMNS} FROM roles r WHERE r.id = $1"
    ))
    .bind(id)
    .fetch_optional(executor)
    .await?)
}

/// A live role usable in `workspace_id`: one of its custom roles or a
/// system role.
pub async fn find_live_role_for<'e>(
    executor: impl PgExecutor<'e>,
    workspace_id: Uuid,
    id: Uuid,
) -> Result<Option<RoleRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ROLE_COLUMNS} FROM roles r
          WHERE r.id = $1 AND r.deleted_at IS NULL
            AND (r.workspace_id = $2 OR r.workspace_id IS NULL)"
    ))
    .bind(id)
    .bind(workspace_id)
    .fetch_optional(executor)
    .await?)
}

/// A live system role by key.
pub async fn find_system_role<'e>(
    executor: impl PgExecutor<'e>,
    key: &str,
) -> Result<Option<RoleRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ROLE_COLUMNS} FROM roles r
          WHERE r.workspace_id IS NULL AND r.key = $1 AND r.deleted_at IS NULL"
    ))
    .bind(key)
    .fetch_optional(executor)
    .await?)
}

/// Live roles usable in a workspace: system roles first (optional), then
/// custom roles by name.
pub async fn list_roles<'e>(
    executor: impl PgExecutor<'e>,
    workspace_id: Uuid,
    include_system: bool,
) -> Result<Vec<RoleRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ROLE_COLUMNS} FROM roles r
          WHERE r.deleted_at IS NULL
            AND (r.workspace_id = $1 OR ($2 AND r.workspace_id IS NULL))
          ORDER BY r.is_system DESC, lower(r.name), r.id"
    ))
    .bind(workspace_id)
    .bind(include_system)
    .fetch_all(executor)
    .await?)
}

/// An assignment by id within a workspace (revoked ones included).
pub async fn find_assignment<'e>(
    executor: impl PgExecutor<'e>,
    workspace_id: Uuid,
    id: Uuid,
) -> Result<Option<AssignmentRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ASSIGNMENT_COLUMNS} FROM role_assignments ra
          WHERE ra.id = $1 AND ra.workspace_id = $2"
    ))
    .bind(id)
    .bind(workspace_id)
    .fetch_optional(executor)
    .await?)
}

/// Workspace of an assignment (to authorize a request that names only the
/// assignment id).
pub async fn assignment_workspace<'e>(
    executor: impl PgExecutor<'e>,
    id: Uuid,
) -> Result<Option<Uuid>, AppError> {
    Ok(
        sqlx::query_scalar("SELECT workspace_id FROM role_assignments WHERE id = $1")
            .bind(id)
            .fetch_optional(executor)
            .await?,
    )
}

/// A group or team by id (deleted ones included).
pub async fn find_group<'e>(
    executor: impl PgExecutor<'e>,
    id: Uuid,
) -> Result<Option<GroupRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {GROUP_COLUMNS} FROM groups g WHERE g.id = $1"
    ))
    .bind(id)
    .fetch_optional(executor)
    .await?)
}

/// A department by id (deleted ones included).
pub async fn find_department<'e>(
    executor: impl PgExecutor<'e>,
    id: Uuid,
) -> Result<Option<DepartmentRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {DEPARTMENT_COLUMNS} FROM departments d WHERE d.id = $1"
    ))
    .bind(id)
    .fetch_optional(executor)
    .await?)
}

/// A position by id (deleted ones included).
pub async fn find_position<'e>(
    executor: impl PgExecutor<'e>,
    id: Uuid,
) -> Result<Option<PositionRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {POSITION_COLUMNS} FROM positions p WHERE p.id = $1"
    ))
    .bind(id)
    .fetch_optional(executor)
    .await?)
}

/// A holding by id.
pub async fn find_holder<'e>(
    executor: impl PgExecutor<'e>,
    id: Uuid,
) -> Result<Option<HolderRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {HOLDER_COLUMNS} FROM position_holders h WHERE h.id = $1"
    ))
    .bind(id)
    .fetch_optional(executor)
    .await?)
}

/// Is `user_id` a member of the workspace?
pub async fn is_member<'e>(
    executor: impl PgExecutor<'e>,
    workspace_id: Uuid,
    user_id: &str,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2)",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_one(executor)
    .await?)
}

/// Live assignments of a role, oldest first.
pub async fn live_assignments_of_role<'e>(
    executor: impl PgExecutor<'e>,
    role_id: Uuid,
) -> Result<Vec<AssignmentRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ASSIGNMENT_COLUMNS} FROM role_assignments ra
          WHERE ra.role_id = $1 AND ra.revoked_at IS NULL
          ORDER BY ra.id"
    ))
    .bind(role_id)
    .fetch_all(executor)
    .await?)
}

/// Live assignments whose principal is one of the given columns' value
/// (exactly one of the arguments is set by callers).
pub async fn live_assignments_of_principal<'e>(
    executor: impl PgExecutor<'e>,
    workspace_id: Uuid,
    principal: &super::model::PrincipalRef,
) -> Result<Vec<AssignmentRecord>, AppError> {
    let (user_id, group_id, position_id, department_id) = principal.columns();
    Ok(sqlx::query_as(&format!(
        "SELECT {ASSIGNMENT_COLUMNS} FROM role_assignments ra
          WHERE ra.workspace_id = $1 AND ra.revoked_at IS NULL
            AND ra.principal_type = $2
            AND (ra.principal_user_id = $3 OR ra.principal_group_id = $4
                 OR ra.principal_position_id = $5 OR ra.principal_department_id = $6)
          ORDER BY ra.id"
    ))
    .bind(workspace_id)
    .bind(principal.principal_type())
    .bind(user_id)
    .bind(group_id)
    .bind(position_id)
    .bind(department_id)
    .fetch_all(executor)
    .await?)
}

/// Live assignments made at a scope.
pub async fn live_assignments_at_scope<'e>(
    executor: impl PgExecutor<'e>,
    workspace_id: Uuid,
    scope: super::model::ScopeKey,
) -> Result<Vec<AssignmentRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ASSIGNMENT_COLUMNS} FROM role_assignments ra
          WHERE ra.workspace_id = $1 AND ra.revoked_at IS NULL
            AND ra.scope_type = $2 AND ra.scope_id = $3
          ORDER BY ra.id"
    ))
    .bind(workspace_id)
    .bind(scope.scope_type)
    .bind(scope.id)
    .fetch_all(executor)
    .await?)
}
