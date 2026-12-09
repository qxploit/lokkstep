//! The append-only access audit log (`authz_audit_log`).
//!
//! Every access change writes one or more entries in the same transaction
//! as the change, including indirect ones: when someone starts holding a
//! position, one `derived.granted` entry per role that position brings.
//! Rows can never be updated, and deleted only with their workspace (a
//! trigger enforces both).

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::model::{PrincipalRef, PrincipalType, ScopeKey, ScopeType};
use crate::AppError;

/// Audit actions (the CHECK on `authz_audit_log.action` lists the same).
pub mod actions {
    pub const ROLE_CREATED: &str = "role.created";
    pub const ROLE_UPDATED: &str = "role.updated";
    pub const ROLE_PERMISSIONS_CHANGED: &str = "role.permissions_changed";
    pub const ROLE_DELETED: &str = "role.deleted";
    pub const ASSIGNMENT_GRANTED: &str = "assignment.granted";
    pub const ASSIGNMENT_REVOKED: &str = "assignment.revoked";
    pub const ASSIGNMENT_EXPIRED: &str = "assignment.expired";
    pub const WORKSPACE_ROLE_CHANGED: &str = "workspace_role.changed";
    pub const MEMBER_REMOVED: &str = "member.removed";
    pub const GROUP_CREATED: &str = "group.created";
    pub const GROUP_DELETED: &str = "group.deleted";
    pub const GROUP_MEMBER_ADDED: &str = "group.member_added";
    pub const GROUP_MEMBER_REMOVED: &str = "group.member_removed";
    pub const GROUP_LEAD_CHANGED: &str = "group.lead_changed";
    pub const DEPARTMENT_CREATED: &str = "department.created";
    pub const DEPARTMENT_MOVED: &str = "department.moved";
    pub const DEPARTMENT_DELETED: &str = "department.deleted";
    pub const POSITION_CREATED: &str = "position.created";
    pub const POSITION_MOVED: &str = "position.moved";
    pub const POSITION_DELETED: &str = "position.deleted";
    pub const POSITION_HOLDER_STARTED: &str = "position.holder_started";
    pub const POSITION_HOLDER_ENDED: &str = "position.holder_ended";
    pub const DERIVED_GRANTED: &str = "derived.granted";
    pub const DERIVED_REVOKED: &str = "derived.revoked";
    pub const MEMBERSHIP_GRANTED: &str = "membership.granted";
    pub const MEMBERSHIP_REVOKED: &str = "membership.revoked";
}

/// One entry to write. Build with [`AuditEntry::new`] and the setters.
#[derive(Debug, Clone, Default)]
pub struct AuditEntry {
    pub action: &'static str,
    /// `None` = the system (expiry sweeper, scheduled position change).
    pub actor_user_id: Option<String>,
    pub target_user_id: Option<String>,
    pub role_id: Option<Uuid>,
    pub role_key: Option<String>,
    pub assignment_id: Option<Uuid>,
    pub principal: Option<PrincipalRef>,
    pub scope: Option<(ScopeKey, Option<String>)>,
    pub via_position_id: Option<Uuid>,
    pub via_department_id: Option<Uuid>,
    pub via_group_id: Option<Uuid>,
    pub details: Option<Value>,
}

impl AuditEntry {
    pub fn new(action: &'static str, actor_user_id: Option<&str>) -> Self {
        Self {
            action,
            actor_user_id: actor_user_id.map(str::to_string),
            ..Self::default()
        }
    }

    pub fn target(mut self, user_id: &str) -> Self {
        self.target_user_id = Some(user_id.to_string());
        self
    }

    pub fn role(mut self, role_id: Uuid, role_key: &str) -> Self {
        self.role_id = Some(role_id);
        self.role_key = Some(role_key.to_string());
        self
    }

    pub fn role_key(mut self, role_key: &str) -> Self {
        self.role_key = Some(role_key.to_string());
        self
    }

    pub fn assignment(mut self, assignment_id: Uuid) -> Self {
        self.assignment_id = Some(assignment_id);
        self
    }

    /// Sets the principal; a user principal is also the target.
    pub fn principal(mut self, principal: &PrincipalRef) -> Self {
        if let PrincipalRef::User(user_id) = principal {
            self.target_user_id.get_or_insert_with(|| user_id.clone());
        }
        self.principal = Some(principal.clone());
        self
    }

    pub fn scope(mut self, key: ScopeKey, resource_type: Option<&str>) -> Self {
        self.scope = Some((key, resource_type.map(str::to_string)));
        self
    }

    pub fn via_position(mut self, id: Uuid) -> Self {
        self.via_position_id = Some(id);
        self
    }

    pub fn via_department(mut self, id: Uuid) -> Self {
        self.via_department_id = Some(id);
        self
    }

    pub fn via_group(mut self, id: Uuid) -> Self {
        self.via_group_id = Some(id);
        self
    }

    pub fn details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    /// Inserts the entry in the caller's transaction.
    pub async fn write(
        self,
        connection: &mut PgConnection,
        workspace_id: Uuid,
    ) -> Result<(), AppError> {
        let (scope_type, scope_id, resource_type) = match self.scope {
            Some((key, resource_type)) => (Some(key.scope_type), Some(key.id), resource_type),
            None => (None, None, None),
        };
        sqlx::query(
            "INSERT INTO authz_audit_log
                 (workspace_id, actor_user_id, action, target_user_id, role_id, role_key,
                  assignment_id, principal_type, principal_id, scope_type, scope_id,
                  resource_type, via_position_id, via_department_id, via_group_id, details)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
        )
        .bind(workspace_id)
        .bind(&self.actor_user_id)
        .bind(self.action)
        .bind(&self.target_user_id)
        .bind(self.role_id)
        .bind(&self.role_key)
        .bind(self.assignment_id)
        .bind(self.principal.as_ref().map(PrincipalRef::principal_type))
        .bind(self.principal.as_ref().map(PrincipalRef::id_text))
        .bind(scope_type)
        .bind(scope_id)
        .bind(resource_type)
        .bind(self.via_position_id)
        .bind(self.via_department_id)
        .bind(self.via_group_id)
        .bind(self.details.unwrap_or_else(|| json!({})))
        .execute(connection)
        .await?;
        Ok(())
    }
}

/// A row of `authz_audit_log`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct AuditRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub occurred_at: DateTime<Utc>,
    pub actor_user_id: Option<String>,
    pub action: String,
    pub target_user_id: Option<String>,
    pub role_id: Option<Uuid>,
    pub role_key: Option<String>,
    pub assignment_id: Option<Uuid>,
    pub principal_type: Option<PrincipalType>,
    pub principal_id: Option<String>,
    pub scope_type: Option<ScopeType>,
    pub scope_id: Option<Uuid>,
    pub resource_type: Option<String>,
    pub via_position_id: Option<Uuid>,
    pub via_department_id: Option<Uuid>,
    pub via_group_id: Option<Uuid>,
    pub details: Value,
}

impl AuditRecord {
    /// The principal, when the entry names one.
    pub fn principal(&self) -> Option<PrincipalRef> {
        let id = self.principal_id.as_deref()?;
        let uuid = || Uuid::parse_str(id).ok();
        Some(match self.principal_type? {
            PrincipalType::User => PrincipalRef::User(id.to_string()),
            PrincipalType::Group => PrincipalRef::Group(uuid()?),
            PrincipalType::Position => PrincipalRef::Position(uuid()?),
            PrincipalType::Department => PrincipalRef::Department(uuid()?),
        })
    }
}

/// Filters of the audit query; every field is optional.
#[derive(Debug, Clone, Default)]
pub struct AuditFilter {
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub actions: Vec<String>,
    pub target_user_id: Option<String>,
    pub actor_user_id: Option<String>,
    pub role_id: Option<Uuid>,
    pub scope: Option<ScopeKey>,
}

/// Entries newest first, after the `(occurred_at, id)` cursor, at most
/// `limit`.
pub async fn list(
    db: &PgPool,
    workspace_id: Uuid,
    filter: &AuditFilter,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<Vec<AuditRecord>, AppError> {
    Ok(sqlx::query_as(
        "SELECT id, workspace_id, occurred_at, actor_user_id, action, target_user_id, role_id,
                role_key, assignment_id, principal_type, principal_id, scope_type, scope_id,
                resource_type, via_position_id, via_department_id, via_group_id, details
           FROM authz_audit_log
          WHERE workspace_id = $1
            AND ($2::timestamptz IS NULL OR occurred_at >= $2)
            AND ($3::timestamptz IS NULL OR occurred_at < $3)
            AND (cardinality($4::text[]) = 0 OR action = ANY($4))
            AND ($5::text IS NULL OR target_user_id = $5)
            AND ($6::text IS NULL OR actor_user_id = $6)
            AND ($7::uuid IS NULL OR role_id = $7)
            AND ($8::authz_scope_type IS NULL OR (scope_type = $8 AND scope_id = $9))
            AND ($10::timestamptz IS NULL OR (occurred_at, id) < ($10, $11))
          ORDER BY occurred_at DESC, id DESC
          LIMIT $12",
    )
    .bind(workspace_id)
    .bind(filter.from)
    .bind(filter.to)
    .bind(&filter.actions)
    .bind(&filter.target_user_id)
    .bind(&filter.actor_user_id)
    .bind(filter.role_id)
    .bind(filter.scope.map(|s| s.scope_type))
    .bind(filter.scope.map(|s| s.id))
    .bind(after.map(|(at, _)| at))
    .bind(after.map(|(_, id)| id))
    .bind(limit)
    .fetch_all(db)
    .await?)
}
