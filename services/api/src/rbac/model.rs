//! Shared vocabulary of the access module: scope and principal kinds, keys
//! and the rows read from the access tables.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Kind of scope a role can be granted at. Stored as the Postgres enum
/// `authz_scope_type`; published in GraphQL as `ScopeType`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    sqlx::Type,
    async_graphql::Enum,
    Serialize,
    Deserialize,
)]
#[sqlx(type_name = "authz_scope_type", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum ScopeType {
    /// The whole workspace.
    Workspace,
    /// A team (a `groups` row of kind `team`) and what it owns.
    Team,
    /// A project and its tasks.
    Project,
    /// One resource: a channel, a task, a saved view...
    Resource,
}

impl ScopeType {
    /// Lowercase name, as stored in Postgres and written in audit details.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Team => "team",
            Self::Project => "project",
            Self::Resource => "resource",
        }
    }
}

/// Who a role assignment is given to. Stored as `authz_principal_type`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, Serialize, Deserialize,
)]
#[sqlx(type_name = "authz_principal_type", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum PrincipalType {
    /// One workspace member.
    User,
    /// Every member of a group or team.
    Group,
    /// Whoever currently holds a job position.
    Position,
    /// Whoever holds a position in a department or any of its sub-departments.
    Department,
}

impl PrincipalType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Group => "group",
            Self::Position => "position",
            Self::Department => "department",
        }
    }
}

/// Teams are scopes and own projects and channels; groups are only sets of
/// people (principals and mention targets). Stored as `group_kind`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, Serialize, Deserialize,
)]
#[sqlx(type_name = "group_kind", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum GroupKind {
    Team,
    Group,
}

/// Identifies one scope. Ids are UUID v7, unique across every table, so the
/// resource type is not part of the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScopeKey {
    pub scope_type: ScopeType,
    pub id: Uuid,
}

impl ScopeKey {
    pub fn new(scope_type: ScopeType, id: Uuid) -> Self {
        Self { scope_type, id }
    }

    /// The key of a workspace scope.
    pub fn workspace(id: Uuid) -> Self {
        Self::new(ScopeType::Workspace, id)
    }
}

/// One principal, with its id in the right type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PrincipalRef {
    User(String),
    Group(Uuid),
    Position(Uuid),
    Department(Uuid),
}

impl PrincipalRef {
    pub fn principal_type(&self) -> PrincipalType {
        match self {
            Self::User(_) => PrincipalType::User,
            Self::Group(_) => PrincipalType::Group,
            Self::Position(_) => PrincipalType::Position,
            Self::Department(_) => PrincipalType::Department,
        }
    }

    /// The id as text (user ids are text, the others UUIDs), as stored in
    /// `authz_audit_log.principal_id`.
    pub fn id_text(&self) -> String {
        match self {
            Self::User(id) => id.clone(),
            Self::Group(id) | Self::Position(id) | Self::Department(id) => id.to_string(),
        }
    }

    /// Builds a reference from the four principal columns of
    /// `role_assignments` (exactly one is set, enforced by a CHECK).
    pub fn from_columns(
        user_id: Option<String>,
        group_id: Option<Uuid>,
        position_id: Option<Uuid>,
        department_id: Option<Uuid>,
    ) -> Option<Self> {
        user_id
            .map(Self::User)
            .or(group_id.map(Self::Group))
            .or(position_id.map(Self::Position))
            .or(department_id.map(Self::Department))
    }

    /// Splits into the four principal columns, for inserts and filters.
    pub fn columns(&self) -> (Option<&str>, Option<Uuid>, Option<Uuid>, Option<Uuid>) {
        match self {
            Self::User(id) => (Some(id.as_str()), None, None, None),
            Self::Group(id) => (None, Some(*id), None, None),
            Self::Position(id) => (None, None, Some(*id), None),
            Self::Department(id) => (None, None, None, Some(*id)),
        }
    }
}

/// A row of `roles` with its permission names.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct RoleRecord {
    pub id: Uuid,
    /// `None` for system roles.
    pub workspace_id: Option<Uuid>,
    pub key: String,
    pub name: String,
    pub description: String,
    pub is_system: bool,
    pub assignable_scope_types: Vec<ScopeType>,
    pub resource_type: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i32,
    /// Sorted permission names (an aggregate, not a column).
    pub permissions: Vec<String>,
}

/// Columns selected for a [`RoleRecord`]; the alias `r` is `roles`.
pub const ROLE_COLUMNS: &str = "r.id, r.workspace_id, r.key, r.name, r.description, r.is_system,
    r.assignable_scope_types, r.resource_type, r.created_at, r.updated_at, r.deleted_at, r.version,
    ARRAY(SELECT rp.permission_name FROM role_permissions rp
           WHERE rp.role_id = r.id ORDER BY rp.permission_name) AS permissions";

/// A row of `role_assignments`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct AssignmentRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub role_id: Uuid,
    pub principal_type: PrincipalType,
    pub principal_user_id: Option<String>,
    pub principal_group_id: Option<Uuid>,
    pub principal_position_id: Option<Uuid>,
    pub principal_department_id: Option<Uuid>,
    pub scope_type: ScopeType,
    pub scope_id: Uuid,
    pub resource_type: Option<String>,
    pub granted_by: Option<String>,
    pub granted_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub revoke_reason: Option<String>,
    pub note: Option<String>,
}

impl AssignmentRecord {
    pub fn principal(&self) -> PrincipalRef {
        PrincipalRef::from_columns(
            self.principal_user_id.clone(),
            self.principal_group_id,
            self.principal_position_id,
            self.principal_department_id,
        )
        .expect("role_assignments has exactly one principal column set (CHECK)")
    }

    pub fn scope_key(&self) -> ScopeKey {
        ScopeKey::new(self.scope_type, self.scope_id)
    }
}

/// Columns selected for an [`AssignmentRecord`]; the alias `ra` is
/// `role_assignments`.
pub const ASSIGNMENT_COLUMNS: &str = "ra.id, ra.workspace_id, ra.role_id, ra.principal_type,
    ra.principal_user_id, ra.principal_group_id, ra.principal_position_id,
    ra.principal_department_id, ra.scope_type, ra.scope_id, ra.resource_type, ra.granted_by,
    ra.granted_at, ra.expires_at, ra.revoked_at, ra.revoke_reason, ra.note";

/// A row of `groups`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct GroupRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub kind: GroupKind,
    pub name: String,
    pub handle: String,
    pub description: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i32,
}

pub const GROUP_COLUMNS: &str = "g.id, g.workspace_id, g.kind, g.name, g.handle, g.description,
    g.icon, g.color, g.created_at, g.deleted_at, g.version";

/// A row of `group_members`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct GroupMemberRecord {
    pub group_id: Uuid,
    pub user_id: String,
    pub is_lead: bool,
    pub added_at: DateTime<Utc>,
}

/// A row of `departments`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct DepartmentRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub name: String,
    pub code: Option<String>,
    pub description: String,
    pub head_position_id: Option<Uuid>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i32,
}

pub const DEPARTMENT_COLUMNS: &str = "d.id, d.workspace_id, d.parent_id, d.name, d.code,
    d.description, d.head_position_id, d.deleted_at, d.version";

/// A row of `positions`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct PositionRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub department_id: Uuid,
    pub title: String,
    pub code: Option<String>,
    pub description: String,
    pub reports_to_position_id: Option<Uuid>,
    pub max_holders: Option<i32>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i32,
}

pub const POSITION_COLUMNS: &str = "p.id, p.workspace_id, p.department_id, p.title, p.code,
    p.description, p.reports_to_position_id, p.max_holders, p.deleted_at, p.version";

/// A row of `position_holders`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct HolderRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub position_id: Uuid,
    pub user_id: String,
    pub is_primary: bool,
    pub starts_at: DateTime<Utc>,
    pub ends_at: Option<DateTime<Utc>>,
    pub end_reason: Option<String>,
}

pub const HOLDER_COLUMNS: &str = "h.id, h.workspace_id, h.position_id, h.user_id, h.is_primary,
    h.starts_at, h.ends_at, h.end_reason";
