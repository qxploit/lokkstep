//! GraphQL input types of the access API and their conversion to the
//! service inputs.

use async_graphql::{ID, InputObject};
use chrono::{DateTime, Utc};

use crate::{
    AppError,
    permissions::Scope,
    rbac::{
        AccessService, GroupKind, PrincipalRef, PrincipalType, ScopeType, errors, service::parse_id,
    },
};

/// A scope named by type and id (`resourceType` for resources: `channel`,
/// `task`...).
#[derive(InputObject, Clone)]
pub struct ScopeInput {
    #[graphql(name = "type")]
    pub scope_type: ScopeType,
    pub id: ID,
    pub resource_type: Option<String>,
}

impl ScopeInput {
    /// The scope inside `workspace_id` (NOT_FOUND when malformed or of an
    /// unknown type).
    pub fn to_scope(
        &self,
        service: &AccessService<'_>,
        workspace_id: uuid::Uuid,
    ) -> Result<Scope, AppError> {
        service.parse_scope(
            workspace_id,
            self.scope_type,
            &self.id,
            self.resource_type.as_deref(),
        )
    }
}

/// A principal named by type and id.
#[derive(InputObject, Clone)]
pub struct PrincipalInput {
    #[graphql(name = "type")]
    pub principal_type: PrincipalType,
    pub id: ID,
}

impl PrincipalInput {
    pub fn to_principal(&self) -> Result<PrincipalRef, AppError> {
        let uuid = || {
            uuid::Uuid::parse_str(self.id.trim())
                .map_err(|_| errors::invalid_principal("The principal id is not valid."))
        };
        Ok(match self.principal_type {
            PrincipalType::User => PrincipalRef::User(self.id.to_string()),
            PrincipalType::Group => PrincipalRef::Group(uuid()?),
            PrincipalType::Position => PrincipalRef::Position(uuid()?),
            PrincipalType::Department => PrincipalRef::Department(uuid()?),
        })
    }
}

#[derive(InputObject)]
pub struct CreateRoleInput {
    pub workspace_id: ID,
    pub key: String,
    pub name: String,
    pub description: Option<String>,
    pub permissions: Vec<String>,
    pub assignable_scope_types: Option<Vec<ScopeType>>,
    pub resource_type: Option<String>,
    /// Copy permissions from another role first, then apply `permissions` on top.
    pub copy_from_role_id: Option<ID>,
}

#[derive(InputObject)]
pub struct UpdateRoleInput {
    pub role_id: ID,
    pub expected_version: Option<i32>,
    pub name: Option<String>,
    pub description: Option<String>,
    /// Full replacement of the permission list.
    pub permissions: Option<Vec<String>>,
    pub assignable_scope_types: Option<Vec<ScopeType>>,
}

#[derive(InputObject)]
pub struct GrantRoleInput {
    pub workspace_id: ID,
    pub role_id: ID,
    /// At most 100.
    pub principals: Vec<PrincipalInput>,
    pub scope: ScopeInput,
    pub expires_at: Option<DateTime<Utc>>,
    pub note: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "AuditFilter")]
pub struct AuditFilterInput {
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub actions: Option<Vec<String>>,
    pub target_user_id: Option<ID>,
    pub actor_user_id: Option<ID>,
    pub role_id: Option<ID>,
    pub scope: Option<ScopeInput>,
}

#[derive(InputObject)]
pub struct CreateGroupInput {
    pub workspace_id: ID,
    pub kind: GroupKind,
    pub name: String,
    pub handle: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub member_ids: Option<Vec<ID>>,
}

#[derive(InputObject)]
pub struct UpdateGroupInput {
    pub group_id: ID,
    pub expected_version: Option<i32>,
    pub name: Option<String>,
    pub handle: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
}

#[derive(InputObject)]
pub struct CreateDepartmentInput {
    pub workspace_id: ID,
    pub name: String,
    pub parent_id: Option<ID>,
    pub code: Option<String>,
    pub description: Option<String>,
}

#[derive(InputObject)]
pub struct UpdateDepartmentInput {
    pub department_id: ID,
    pub expected_version: Option<i32>,
    pub name: Option<String>,
    pub parent_id: Option<ID>,
    pub clear_parent: Option<bool>,
    pub code: Option<String>,
    pub description: Option<String>,
    pub head_position_id: Option<ID>,
}

#[derive(InputObject)]
pub struct CreatePositionInput {
    pub workspace_id: ID,
    pub department_id: ID,
    pub title: String,
    pub code: Option<String>,
    pub description: Option<String>,
    pub reports_to_position_id: Option<ID>,
    pub max_holders: Option<i32>,
}

#[derive(InputObject)]
pub struct UpdatePositionInput {
    pub position_id: ID,
    pub expected_version: Option<i32>,
    pub title: Option<String>,
    pub department_id: Option<ID>,
    pub reports_to_position_id: Option<ID>,
    pub clear_reports_to: Option<bool>,
    pub code: Option<String>,
    pub description: Option<String>,
    pub max_holders: Option<i32>,
    pub clear_max_holders: Option<bool>,
}

#[derive(InputObject)]
pub struct AssignPositionInput {
    pub position_id: ID,
    pub user_id: ID,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub is_primary: Option<bool>,
    pub replace_current_holder: Option<bool>,
}

#[derive(InputObject)]
pub struct RolePreviewInput {
    pub role_id: ID,
    pub permissions: Vec<String>,
}

/// Parses an optional id (NOT_FOUND with `what` when malformed).
pub fn optional_id(raw: Option<&ID>, what: &str) -> Result<Option<uuid::Uuid>, AppError> {
    raw.map(|id| parse_id(id, what)).transpose()
}
