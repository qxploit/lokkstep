//! Role assignments: grant a role to principals at a scope, revoke it,
//! change its expiry.
//!
//! Rules (spec 01, section 7.7):
//! - the granter needs `roles:assign` at the scope and must hold every
//!   permission of the role there (no escalation, ESCALATION_DENIED);
//! - the role must be assignable at the scope's type and resource type
//!   (ROLE_SCOPE_MISMATCH); the built-in workspace roles are never granted
//!   this way (ownership lives only in `workspace_members.role`);
//! - the scope must exist in the workspace (INVALID_SCOPE), every principal
//!   too (INVALID_PRINCIPAL);
//! - one live assignment per role, principal and scope (ASSIGNMENT_EXISTS);
//! - an expiry is in the future (EXPIRY_IN_PAST); at most 100 principals per
//!   call (TOO_MANY_ITEMS).

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    PermissionSet,
    audit::{AuditEntry, actions},
    catalog::{access::ROLES_ASSIGN, workspace::WORKSPACE_VIEW},
    errors,
    events::{ChangeSet, kinds, users_behind},
    model::{ASSIGNMENT_COLUMNS, AssignmentRecord, PrincipalRef, ScopeKey, ScopeType},
    repo,
    service::AccessService,
    system_roles,
};
use crate::{AppError, auth::Viewer, permissions::Scope};

/// Principals per `grantRole` call.
pub const MAX_PRINCIPALS_PER_GRANT: usize = 100;
const MAX_NOTE_CHARS: usize = 500;

/// Input of `grantRole`.
#[derive(Debug, Clone)]
pub struct GrantRole {
    pub workspace_id: Uuid,
    pub role_id: Uuid,
    pub principals: Vec<PrincipalRef>,
    pub scope_type: ScopeType,
    pub scope_id: Uuid,
    pub resource_type: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub note: Option<String>,
}

/// Event payload describing an assignment.
pub fn assignment_payload(assignment: &AssignmentRecord) -> Value {
    let principal = assignment.principal();
    json!({
        "assignmentId": assignment.id,
        "roleId": assignment.role_id,
        "principal": { "type": principal.principal_type(), "id": principal.id_text() },
        "scope": {
            "type": assignment.scope_type,
            "id": assignment.scope_id,
            "resourceType": assignment.resource_type,
        },
        "expiresAt": assignment.expires_at,
    })
}

/// Checks that a principal exists, is live and belongs to the workspace.
pub async fn validate_principal(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    principal: &PrincipalRef,
) -> Result<(), AppError> {
    let exists: bool = match principal {
        PrincipalRef::User(user_id) => {
            repo::is_member(&mut *connection, workspace_id, user_id).await?
        }
        PrincipalRef::Group(id) => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM groups
                                 WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL)",
            )
            .bind(id)
            .bind(workspace_id)
            .fetch_one(&mut *connection)
            .await?
        }
        PrincipalRef::Position(id) => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM positions
                                 WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL)",
            )
            .bind(id)
            .bind(workspace_id)
            .fetch_one(&mut *connection)
            .await?
        }
        PrincipalRef::Department(id) => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM departments
                                 WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL)",
            )
            .bind(id)
            .bind(workspace_id)
            .fetch_one(&mut *connection)
            .await?
        }
    };
    if exists {
        Ok(())
    } else {
        Err(errors::invalid_principal(format!(
            "The {} does not exist in this workspace (or is deleted, or is not a member).",
            principal.principal_type().as_str()
        )))
    }
}

/// Marks who must recompute their access after a change to `principal`'s
/// grants: one member's epoch for a user, the workspace epoch otherwise.
fn touch_for(changes: &mut ChangeSet, principal: &PrincipalRef) {
    match principal {
        PrincipalRef::User(user_id) => changes.touch_users([user_id.as_str()]),
        _ => changes.touch_workspace(),
    }
}

/// Revokes one live assignment inside the caller's transaction: sets
/// `revoked_at`, writes the audit entry and the event. `reason` is one of
/// `manual`, `expired`, `principal_deleted`, `scope_deleted`,
/// `role_deleted`, `member_removed`. Returns false when it was no longer
/// live.
pub async fn revoke_live_assignment(
    connection: &mut PgConnection,
    changes: &mut ChangeSet,
    assignment: &AssignmentRecord,
    actor_user_id: Option<&str>,
    reason: &str,
    note: Option<&str>,
) -> Result<bool, AppError> {
    let expired = reason == "expired";
    // An expired assignment ends at its expiry, not at the sweep.
    let revoked = sqlx::query(
        "UPDATE role_assignments
            SET revoked_at = CASE WHEN $4 THEN expires_at ELSE now() END,
                revoked_by = $2, revoke_reason = $3
          WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(assignment.id)
    .bind(actor_user_id)
    .bind(reason)
    .bind(expired)
    .execute(&mut *connection)
    .await?
    .rows_affected();
    if revoked == 0 {
        return Ok(false);
    }
    let role_key: Option<String> = sqlx::query_scalar("SELECT key FROM roles WHERE id = $1")
        .bind(assignment.role_id)
        .fetch_optional(&mut *connection)
        .await?;
    let principal = assignment.principal();
    let (action, kind) = if expired {
        (actions::ASSIGNMENT_EXPIRED, kinds::ASSIGNMENT_EXPIRED)
    } else {
        (actions::ASSIGNMENT_REVOKED, kinds::ASSIGNMENT_REVOKED)
    };
    let mut entry = AuditEntry::new(action, actor_user_id)
        .assignment(assignment.id)
        .principal(&principal)
        .scope(assignment.scope_key(), assignment.resource_type.as_deref())
        .details(json!({ "reason": reason, "note": note, "expiresAt": assignment.expires_at }));
    entry.role_id = Some(assignment.role_id);
    entry.role_key = role_key;
    entry
        .write(&mut *connection, assignment.workspace_id)
        .await?;

    let affects = users_behind(&mut *connection, assignment.workspace_id, &principal).await?;
    let mut payload = assignment_payload(assignment);
    payload["reason"] = json!(reason);
    payload["actorUserId"] = json!(actor_user_id);
    changes
        .record(&mut *connection, kind, payload, affects)
        .await?;
    touch_for(changes, &principal);
    Ok(true)
}

impl AccessService<'_> {
    /// The scope that authorizes changes to an existing assignment: its own
    /// scope, or the workspace when that scope is gone.
    async fn authority_scope(&self, assignment: &AssignmentRecord) -> Result<Scope, AppError> {
        let workspace = Scope::Workspace(assignment.workspace_id);
        let Some(scope) = self.scope_of(
            assignment.workspace_id,
            assignment.scope_key(),
            assignment.resource_type.as_deref(),
        ) else {
            return Ok(workspace);
        };
        Ok(
            match self.engine.registry().resolve(self.db, scope).await? {
                Some(_) => scope,
                None => workspace,
            },
        )
    }

    /// Grants a role to up to 100 principals at one scope, atomically.
    /// Needs `roles:assign` at the scope.
    pub async fn grant_role(
        &self,
        viewer: &Viewer,
        input: GrantRole,
    ) -> Result<Vec<AssignmentRecord>, AppError> {
        self.ready().await?;
        let workspace_id = input.workspace_id;
        if input.principals.is_empty() {
            return Err(AppError::BadRequest(
                "Name at least one principal to grant the role to.".into(),
            ));
        }
        if input.principals.len() > MAX_PRINCIPALS_PER_GRANT {
            return Err(errors::too_many_items(format!(
                "A role can be granted to at most {MAX_PRINCIPALS_PER_GRANT} principals at once."
            )));
        }
        let note = clean_note(input.note.as_deref())?;
        if input.expires_at.is_some_and(|at| at <= Utc::now()) {
            return Err(errors::expiry_in_past());
        }

        let mut tx = self.begin(workspace_id).await?;
        self.require(viewer, WORKSPACE_VIEW, Scope::Workspace(workspace_id))
            .await?;
        let scope = self
            .valid_scope(
                workspace_id,
                input.scope_type,
                input.scope_id,
                input.resource_type.as_deref(),
            )
            .await?;
        self.require(viewer, ROLES_ASSIGN, scope).await?;
        let role = repo::find_live_role_for(&mut *tx, workspace_id, input.role_id)
            .await?
            .ok_or_else(|| AppError::NotFound("Role not found.".into()))?;
        if system_roles::find(&role.key).is_some_and(|def| def.is_workspace_role())
            && role.is_system
        {
            return Err(errors::role_scope_mismatch(
                "Workspace roles (owner, admin, member) are changed with updateMemberRole, not granted.",
            ));
        }
        if !role.assignable_scope_types.contains(&scope.scope_type()) {
            return Err(errors::role_scope_mismatch(format!(
                "The role `{}` cannot be granted at {} scope.",
                role.key,
                scope.scope_type().as_str()
            )));
        }
        if scope.scope_type() == ScopeType::Resource
            && role.resource_type.as_deref() != scope.resource_type()
        {
            return Err(errors::role_scope_mismatch(format!(
                "The role `{}` cannot be granted on a {}.",
                role.key,
                scope.resource_type().unwrap_or("resource")
            )));
        }
        self.ensure_holds(viewer, scope, PermissionSet::from_names(&role.permissions))
            .await?;

        let scope_key = ScopeKey::new(scope.scope_type(), scope.id());
        let mut changes = ChangeSet::new(workspace_id);
        let mut created = Vec::with_capacity(input.principals.len());
        for principal in &input.principals {
            validate_principal(&mut tx, workspace_id, principal).await?;
            let (user_id, group_id, position_id, department_id) = principal.columns();
            let inserted = sqlx::query_as::<_, AssignmentRecord>(&format!(
                "INSERT INTO role_assignments AS ra
                     (workspace_id, role_id, principal_type, principal_user_id, principal_group_id,
                      principal_position_id, principal_department_id, scope_type, scope_id,
                      resource_type, granted_by, expires_at, note)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                 RETURNING {ASSIGNMENT_COLUMNS}"
            ))
            .bind(workspace_id)
            .bind(role.id)
            .bind(principal.principal_type())
            .bind(user_id)
            .bind(group_id)
            .bind(position_id)
            .bind(department_id)
            .bind(scope_key.scope_type)
            .bind(scope_key.id)
            .bind(scope.resource_type())
            .bind(&viewer.user_id)
            .bind(input.expires_at)
            .bind(&note)
            .fetch_one(&mut *tx)
            .await;
            let assignment = match inserted {
                Ok(assignment) => assignment,
                Err(error)
                    if errors::is_unique_violation(&error, "role_assignments_live_unique") =>
                {
                    return Err(errors::assignment_exists());
                }
                Err(error) => return Err(error.into()),
            };
            AuditEntry::new(actions::ASSIGNMENT_GRANTED, Some(&viewer.user_id))
                .role(role.id, &role.key)
                .assignment(assignment.id)
                .principal(principal)
                .scope(scope_key, scope.resource_type())
                .details(json!({ "expiresAt": input.expires_at, "note": note }))
                .write(&mut tx, workspace_id)
                .await?;
            let affects = users_behind(&mut tx, workspace_id, principal).await?;
            let mut payload = assignment_payload(&assignment);
            payload["actorUserId"] = json!(viewer.user_id);
            changes
                .record(&mut tx, kinds::ASSIGNMENT_GRANTED, payload, affects)
                .await?;
            touch_for(&mut changes, principal);
            created.push(assignment);
        }
        self.commit(tx, changes).await?;
        Ok(created)
    }

    /// Loads a live assignment for a write and locks its workspace.
    async fn live_assignment_for_write(
        &self,
        assignment_id: Uuid,
    ) -> Result<(sqlx::Transaction<'_, sqlx::Postgres>, AssignmentRecord), AppError> {
        let not_found = || AppError::NotFound("Role assignment not found.".into());
        let workspace_id = repo::assignment_workspace(self.db, assignment_id)
            .await?
            .ok_or_else(not_found)?;
        let mut tx = self.begin(workspace_id).await?;
        let assignment = repo::find_assignment(&mut *tx, workspace_id, assignment_id)
            .await?
            .filter(|a| a.revoked_at.is_none())
            .ok_or_else(not_found)?;
        Ok((tx, assignment))
    }

    /// Revokes an assignment. Needs `roles:assign` at its scope.
    pub async fn revoke_assignment(
        &self,
        viewer: &Viewer,
        assignment_id: Uuid,
        note: Option<&str>,
    ) -> Result<Uuid, AppError> {
        self.ready().await?;
        let note = clean_note(note)?;
        let (mut tx, assignment) = self.live_assignment_for_write(assignment_id).await?;
        self.require(
            viewer,
            WORKSPACE_VIEW,
            Scope::Workspace(assignment.workspace_id),
        )
        .await?;
        let scope = self.authority_scope(&assignment).await?;
        self.require(viewer, ROLES_ASSIGN, scope).await?;
        let mut changes = ChangeSet::new(assignment.workspace_id);
        revoke_live_assignment(
            &mut tx,
            &mut changes,
            &assignment,
            Some(&viewer.user_id),
            "manual",
            note.as_deref(),
        )
        .await?;
        self.commit(tx, changes).await?;
        Ok(assignment.id)
    }

    /// Changes (or removes, with `None`) an assignment's expiry. Needs
    /// `roles:assign` at its scope and, like a grant, every permission of
    /// the role there (extending access is granting it).
    pub async fn update_assignment_expiry(
        &self,
        viewer: &Viewer,
        assignment_id: Uuid,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<AssignmentRecord, AppError> {
        self.ready().await?;
        if expires_at.is_some_and(|at| at <= Utc::now()) {
            return Err(errors::expiry_in_past());
        }
        let (mut tx, assignment) = self.live_assignment_for_write(assignment_id).await?;
        let workspace_id = assignment.workspace_id;
        self.require(viewer, WORKSPACE_VIEW, Scope::Workspace(workspace_id))
            .await?;
        let scope = self.authority_scope(&assignment).await?;
        self.require(viewer, ROLES_ASSIGN, scope).await?;
        let role = repo::find_role(&mut *tx, assignment.role_id)
            .await?
            .ok_or_else(|| AppError::NotFound("Role not found.".into()))?;
        self.ensure_holds(viewer, scope, PermissionSet::from_names(&role.permissions))
            .await?;

        let updated: AssignmentRecord = sqlx::query_as(&format!(
            "UPDATE role_assignments AS ra SET expires_at = $2 WHERE ra.id = $1
             RETURNING {ASSIGNMENT_COLUMNS}"
        ))
        .bind(assignment.id)
        .bind(expires_at)
        .fetch_one(&mut *tx)
        .await?;
        let principal = assignment.principal();
        AuditEntry::new(actions::ASSIGNMENT_GRANTED, Some(&viewer.user_id))
            .role(role.id, &role.key)
            .assignment(assignment.id)
            .principal(&principal)
            .scope(assignment.scope_key(), assignment.resource_type.as_deref())
            .details(json!({
                "change": "expiry",
                "expiresAt": { "from": assignment.expires_at, "to": expires_at },
            }))
            .write(&mut tx, workspace_id)
            .await?;
        let mut changes = ChangeSet::new(workspace_id);
        let affects = users_behind(&mut tx, workspace_id, &principal).await?;
        let mut payload = assignment_payload(&updated);
        payload["previousExpiresAt"] = json!(assignment.expires_at);
        payload["actorUserId"] = json!(viewer.user_id);
        changes
            .record(&mut tx, kinds::ASSIGNMENT_UPDATED, payload, affects)
            .await?;
        touch_for(&mut changes, &principal);
        self.commit(tx, changes).await?;
        Ok(updated)
    }
}

fn clean_note(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(note) = raw.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    if note.chars().count() > MAX_NOTE_CHARS {
        return Err(errors::invalid_input(
            "INVALID_NOTE",
            format!("A note can have at most {MAX_NOTE_CHARS} characters."),
        ));
    }
    Ok(Some(note.to_string()))
}
