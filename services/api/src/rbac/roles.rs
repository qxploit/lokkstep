//! Custom roles: create, edit, delete, and preview the effect of an edit.
//!
//! Rules (spec 01, sections 5.4 and 7.7):
//! - a key is `^[a-z][a-z0-9_]{1,47}$`, unique among the workspace's live
//!   roles and distinct from every system role key (ROLE_KEY_TAKEN);
//! - `assignableScopeTypes` defaults to the intersection of what the role's
//!   permissions allow and may be narrowed, never widened
//!   (PERMISSION_SCOPE_MISMATCH);
//! - no escalation: the editor must hold, at workspace scope, every
//!   permission they add (owners are exempt) (ESCALATION_DENIED);
//! - system roles are read-only (SYSTEM_ROLE_IMMUTABLE);
//! - deleting a role in use needs `revokeAssignments: true` (ROLE_IN_USE);
//! - at most [`MAX_CUSTOM_ROLES`] per workspace (TOO_MANY_ITEMS).

use std::collections::BTreeSet;

use serde_json::json;
use uuid::Uuid;

use super::{
    PermissionSet,
    assignments::revoke_live_assignment,
    audit::{AuditEntry, actions},
    catalog::access::ROLES_MANAGE,
    errors,
    events::{Affects, ChangeSet, kinds, users_behind},
    model::{RoleRecord, ScopeType},
    repo,
    service::{AccessService, catalog_permissions, check_version, clean_description, clean_name},
    system_roles,
};
use crate::{
    AppError,
    auth::Viewer,
    permissions::{Scope, WorkspaceRole},
};

/// Custom roles allowed per workspace.
pub const MAX_CUSTOM_ROLES: i64 = 200;
const MAX_ROLE_NAME_CHARS: usize = 80;
const MAX_ROLE_DESCRIPTION_CHARS: usize = 500;

/// `^[a-z][a-z0-9_]{1,47}$`, the CHECK on `roles.key`.
pub fn is_valid_role_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && (2..=48).contains(&key.len())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Scope types where every permission of `permissions` may be granted.
pub fn allowed_scope_types(permissions: &PermissionSet) -> Vec<ScopeType> {
    let mut allowed = vec![
        ScopeType::Workspace,
        ScopeType::Team,
        ScopeType::Project,
        ScopeType::Resource,
    ];
    for permission in permissions.iter() {
        if let Some(def) = super::catalog::find(permission.name()) {
            allowed.retain(|scope_type| def.scope_types.contains(scope_type));
        }
    }
    allowed
}

/// Decides a role's assignable scope types and resource type.
///
/// `requested`: what the client asked (`None` = default); `ceiling`: the
/// most the role may have (for an edit, its current types, since they can
/// be narrowed but never widened).
pub fn plan_assignable(
    permissions: &PermissionSet,
    requested: Option<&[ScopeType]>,
    ceiling: Option<&[ScopeType]>,
    resource_type: Option<&str>,
) -> Result<(Vec<ScopeType>, Option<String>), AppError> {
    let mut allowed = allowed_scope_types(permissions);
    if let Some(ceiling) = ceiling {
        allowed.retain(|t| ceiling.contains(t));
    }
    let mut chosen: Vec<ScopeType> = match requested {
        Some(requested) => {
            let mut chosen: Vec<ScopeType> = requested.to_vec();
            chosen.sort();
            chosen.dedup();
            if let Some(refused) = chosen.iter().find(|t| !allowed.contains(t)) {
                return Err(errors::permission_scope_mismatch(format!(
                    "The role cannot be assignable at {} scope: one of its permissions does not allow it (allowed: {}).",
                    refused.as_str(),
                    names_of(&allowed)
                )));
            }
            chosen
        }
        None => allowed.clone(),
    };
    // Resource scope needs a resource type every permission accepts.
    if chosen.contains(&ScopeType::Resource) {
        let accepted = resource_type.is_some_and(|resource_type| {
            permissions.iter().all(|p| {
                super::catalog::find(p.name())
                    .is_some_and(|def| def.allows(ScopeType::Resource, Some(resource_type)))
            })
        });
        if !accepted {
            if requested.is_some_and(|r| r.contains(&ScopeType::Resource)) {
                return Err(errors::permission_scope_mismatch(
                    "A role assignable at resource scope needs a resourceType that all its permissions accept.",
                ));
            }
            chosen.retain(|t| *t != ScopeType::Resource);
        }
    }
    if chosen.is_empty() {
        return Err(errors::permission_scope_mismatch(
            "No scope type allows all of these permissions together.",
        ));
    }
    let resource_type = chosen
        .contains(&ScopeType::Resource)
        .then(|| resource_type.map(str::to_string))
        .flatten();
    Ok((chosen, resource_type))
}

fn names_of(types: &[ScopeType]) -> String {
    let names: Vec<&str> = types.iter().map(|t| t.as_str()).collect();
    if names.is_empty() {
        "none".into()
    } else {
        names.join(", ")
    }
}

/// Input of `createRole`.
#[derive(Debug, Clone, Default)]
pub struct CreateRole {
    pub workspace_id: Uuid,
    pub key: String,
    pub name: String,
    pub description: Option<String>,
    pub permissions: Vec<String>,
    pub assignable_scope_types: Option<Vec<ScopeType>>,
    pub resource_type: Option<String>,
    pub copy_from_role_id: Option<Uuid>,
}

/// Input of `updateRole`; `None` fields are left unchanged.
#[derive(Debug, Clone, Default)]
pub struct UpdateRole {
    pub role_id: Uuid,
    pub expected_version: Option<i32>,
    pub name: Option<String>,
    pub description: Option<String>,
    /// Full replacement of the permission list.
    pub permissions: Option<Vec<String>>,
    pub assignable_scope_types: Option<Vec<ScopeType>>,
}

/// Result of `rolePreviewChange`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleChangePreview {
    pub added: Vec<&'static str>,
    pub removed: Vec<&'static str>,
    pub affected_assignments: i64,
    pub affected_users: i64,
    pub sample_user_ids: Vec<String>,
}

impl AccessService<'_> {
    /// No escalation when editing roles: the editor must hold every added
    /// permission at workspace scope, unless they are an owner.
    async fn ensure_may_add(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        added: PermissionSet,
    ) -> Result<(), AppError> {
        if added.is_empty()
            || self.workspace_role(viewer, workspace_id).await? == Some(WorkspaceRole::Owner)
        {
            return Ok(());
        }
        self.ensure_holds(viewer, Scope::Workspace(workspace_id), added)
            .await
    }

    /// Creates a custom role. Needs `roles:manage`.
    pub async fn create_role(
        &self,
        viewer: &Viewer,
        input: CreateRole,
    ) -> Result<RoleRecord, AppError> {
        self.ready().await?;
        let workspace_id = input.workspace_id;
        let key = input.key.trim().to_string();
        if !is_valid_role_key(&key) {
            return Err(errors::invalid_input(
                "INVALID_ROLE_KEY",
                "A role key has 2 to 48 characters: lowercase letters, digits and underscores, starting with a letter.",
            ));
        }
        let name = clean_name(
            &input.name,
            MAX_ROLE_NAME_CHARS,
            "INVALID_ROLE_NAME",
            "role name",
        )?;
        let description =
            clean_description(input.description.as_deref(), MAX_ROLE_DESCRIPTION_CHARS)?;
        let mut permissions = catalog_permissions(&input.permissions)?;

        let mut tx = self.begin(workspace_id).await?;
        self.require(viewer, ROLES_MANAGE, Scope::Workspace(workspace_id))
            .await?;
        if system_roles::find(&key).is_some() {
            return Err(errors::role_key_taken(&key));
        }
        if let Some(source_id) = input.copy_from_role_id {
            let source = repo::find_live_role_for(&mut *tx, workspace_id, source_id)
                .await?
                .ok_or_else(|| AppError::NotFound("Role to copy from not found.".into()))?;
            permissions |= PermissionSet::from_names(&source.permissions);
        }
        let (assignable, resource_type) = plan_assignable(
            &permissions,
            input.assignable_scope_types.as_deref(),
            None,
            input.resource_type.as_deref(),
        )?;
        self.ensure_may_add(viewer, workspace_id, permissions)
            .await?;
        let custom_roles: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM roles WHERE workspace_id = $1 AND deleted_at IS NULL",
        )
        .bind(workspace_id)
        .fetch_one(&mut *tx)
        .await?;
        if custom_roles >= MAX_CUSTOM_ROLES {
            return Err(errors::too_many_items(format!(
                "A workspace can have at most {MAX_CUSTOM_ROLES} custom roles."
            )));
        }

        let inserted = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO roles (workspace_id, key, name, description, is_system,
                                assignable_scope_types, resource_type, created_by)
             VALUES ($1, $2, $3, $4, false, $5, $6, $7)
             RETURNING id",
        )
        .bind(workspace_id)
        .bind(&key)
        .bind(&name)
        .bind(&description)
        .bind(&assignable)
        .bind(&resource_type)
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await;
        let role_id = match inserted {
            Ok(id) => id,
            Err(error) if errors::is_unique_violation(&error, "roles_key_unique") => {
                return Err(errors::role_key_taken(&key));
            }
            Err(error) => return Err(error.into()),
        };
        set_role_permissions(&mut tx, role_id, &permissions).await?;

        let names = permissions.names();
        let mut changes = ChangeSet::new(workspace_id);
        AuditEntry::new(actions::ROLE_CREATED, Some(&viewer.user_id))
            .role(role_id, &key)
            .details(json!({
                "name": name,
                "permissions": names,
                "assignableScopeTypes": assignable,
                "resourceType": resource_type,
                "copiedFrom": input.copy_from_role_id,
            }))
            .write(&mut tx, workspace_id)
            .await?;
        changes
            .record(
                &mut tx,
                kinds::ROLE_CREATED,
                json!({ "roleId": role_id, "key": key, "permissionsAdded": names, "actorUserId": viewer.user_id }),
                Affects::Nobody,
            )
            .await?;
        let role = repo::find_role(&mut *tx, role_id)
            .await?
            .expect("role just inserted");
        self.commit(tx, changes).await?;
        Ok(role)
    }

    /// Loads a live custom role for a write, refusing system roles.
    async fn custom_role_for_write(&self, role_id: Uuid) -> Result<RoleRecord, AppError> {
        let role = repo::find_role(self.db, role_id)
            .await?
            .filter(|role| role.deleted_at.is_none())
            .ok_or_else(|| AppError::NotFound("Role not found.".into()))?;
        if role.is_system {
            return Err(errors::system_role_immutable());
        }
        Ok(role)
    }

    /// Edits a custom role. Needs `roles:manage`.
    pub async fn update_role(
        &self,
        viewer: &Viewer,
        input: UpdateRole,
    ) -> Result<RoleRecord, AppError> {
        self.ready().await?;
        let role = self.custom_role_for_write(input.role_id).await?;
        let workspace_id = role
            .workspace_id
            .expect("custom roles belong to a workspace");
        let name = input
            .name
            .as_deref()
            .map(|raw| clean_name(raw, MAX_ROLE_NAME_CHARS, "INVALID_ROLE_NAME", "role name"))
            .transpose()?;
        let description = input
            .description
            .as_deref()
            .map(|raw| clean_description(Some(raw), MAX_ROLE_DESCRIPTION_CHARS))
            .transpose()?;
        let new_permissions = input
            .permissions
            .as_deref()
            .map(catalog_permissions)
            .transpose()?;

        let mut tx = self.begin(workspace_id).await?;
        self.require(viewer, ROLES_MANAGE, Scope::Workspace(workspace_id))
            .await?;
        // Re-read under the workspace lock: the row cannot change any more.
        let role = repo::find_role(&mut *tx, role.id)
            .await?
            .filter(|role| role.deleted_at.is_none())
            .ok_or_else(|| AppError::NotFound("Role not found.".into()))?;
        check_version(input.expected_version, role.version)?;

        let current = PermissionSet::from_names(&role.permissions);
        let permissions = new_permissions.unwrap_or(current);
        let added = permissions & !current;
        // Compare names, not sets: deprecated names still stored count as
        // removed when the list is replaced.
        let stored_names: BTreeSet<&str> = role.permissions.iter().map(String::as_str).collect();
        let new_names: BTreeSet<&str> = permissions.names().into_iter().collect();
        let permissions_changed = input.permissions.is_some() && stored_names != new_names;
        let removed_names: Vec<&str> = if permissions_changed {
            stored_names.difference(&new_names).copied().collect()
        } else {
            Vec::new()
        };
        self.ensure_may_add(viewer, workspace_id, added).await?;

        let (assignable, resource_type) = plan_assignable(
            &permissions,
            input
                .assignable_scope_types
                .as_deref()
                .or(Some(role.assignable_scope_types.as_slice())),
            Some(&role.assignable_scope_types),
            role.resource_type.as_deref(),
        )?;
        let live = repo::live_assignments_of_role(&mut *tx, role.id).await?;
        if let Some(stranded) = live.iter().find(|a| !assignable.contains(&a.scope_type)) {
            return Err(errors::role_scope_mismatch(format!(
                "The role is still assigned at {} scope: revoke those assignments first.",
                stranded.scope_type.as_str()
            )));
        }

        let new_name = name.unwrap_or_else(|| role.name.clone());
        let new_description = description.unwrap_or_else(|| role.description.clone());
        let details_changed = new_name != role.name
            || new_description != role.description
            || assignable != role.assignable_scope_types;
        if !details_changed && !permissions_changed {
            tx.commit().await?;
            return Ok(role);
        }

        sqlx::query(
            "UPDATE roles SET name = $2, description = $3, assignable_scope_types = $4,
                    resource_type = $5, version = version + 1, updated_at = now()
              WHERE id = $1",
        )
        .bind(role.id)
        .bind(&new_name)
        .bind(&new_description)
        .bind(&assignable)
        .bind(&resource_type)
        .execute(&mut *tx)
        .await?;

        let mut changes = ChangeSet::new(workspace_id);
        if details_changed {
            AuditEntry::new(actions::ROLE_UPDATED, Some(&viewer.user_id))
                .role(role.id, &role.key)
                .details(json!({
                    "name": { "from": role.name, "to": new_name },
                    "description": { "from": role.description, "to": new_description },
                    "assignableScopeTypes": { "from": role.assignable_scope_types, "to": assignable },
                }))
                .write(&mut tx, workspace_id)
                .await?;
        }
        let added_names = added.names();
        if permissions_changed {
            set_role_permissions(&mut tx, role.id, &permissions).await?;
            AuditEntry::new(actions::ROLE_PERMISSIONS_CHANGED, Some(&viewer.user_id))
                .role(role.id, &role.key)
                .details(json!({ "added": added_names, "removed": removed_names }))
                .write(&mut tx, workspace_id)
                .await?;
        }
        // Editing permissions of a role in use changes many people's access.
        let affects = if permissions_changed && !live.is_empty() {
            changes.touch_workspace();
            Affects::Workspace
        } else {
            Affects::Nobody
        };
        changes
            .record(
                &mut tx,
                kinds::ROLE_UPDATED,
                json!({
                    "roleId": role.id,
                    "key": role.key,
                    "permissionsAdded": added_names,
                    "permissionsRemoved": removed_names,
                    "actorUserId": viewer.user_id,
                }),
                affects,
            )
            .await?;
        let updated = repo::find_role(&mut *tx, role.id)
            .await?
            .expect("role exists");
        self.commit(tx, changes).await?;
        Ok(updated)
    }

    /// Soft-deletes a custom role. Needs `roles:manage`. With live
    /// assignments, fails with ROLE_IN_USE unless `revoke_assignments`
    /// (then each is revoked and audited first).
    pub async fn delete_role(
        &self,
        viewer: &Viewer,
        role_id: Uuid,
        revoke_assignments: bool,
    ) -> Result<Uuid, AppError> {
        self.ready().await?;
        let role = self.custom_role_for_write(role_id).await?;
        let workspace_id = role
            .workspace_id
            .expect("custom roles belong to a workspace");
        let mut tx = self.begin(workspace_id).await?;
        self.require(viewer, ROLES_MANAGE, Scope::Workspace(workspace_id))
            .await?;
        let live = repo::live_assignments_of_role(&mut *tx, role.id).await?;
        if !live.is_empty() && !revoke_assignments {
            return Err(errors::role_in_use(live.len() as i64));
        }
        let mut changes = ChangeSet::new(workspace_id);
        for assignment in &live {
            revoke_live_assignment(
                &mut tx,
                &mut changes,
                assignment,
                Some(&viewer.user_id),
                "role_deleted",
                None,
            )
            .await?;
        }
        let deleted = sqlx::query(
            "UPDATE roles SET deleted_at = now(), updated_at = now(), version = version + 1
              WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(role.id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if deleted == 0 {
            return Err(AppError::NotFound("Role not found.".into()));
        }
        AuditEntry::new(actions::ROLE_DELETED, Some(&viewer.user_id))
            .role(role.id, &role.key)
            .details(json!({ "name": role.name, "permissions": role.permissions, "revokedAssignments": live.len() }))
            .write(&mut tx, workspace_id)
            .await?;
        changes
            .record(
                &mut tx,
                kinds::ROLE_DELETED,
                json!({ "roleId": role.id, "key": role.key, "actorUserId": viewer.user_id }),
                Affects::Nobody,
            )
            .await?;
        self.commit(tx, changes).await?;
        Ok(role.id)
    }

    /// What replacing a role's permissions with `permissions` would change.
    /// Needs `roles:manage`.
    pub async fn preview_role_change(
        &self,
        viewer: &Viewer,
        role_id: Uuid,
        permissions: &[String],
    ) -> Result<RoleChangePreview, AppError> {
        self.ready().await?;
        let role = self.custom_role_for_write(role_id).await?;
        let workspace_id = role
            .workspace_id
            .expect("custom roles belong to a workspace");
        self.require(viewer, ROLES_MANAGE, Scope::Workspace(workspace_id))
            .await?;
        let wanted = catalog_permissions(permissions)?;
        let current = PermissionSet::from_names(&role.permissions);
        let live = repo::live_assignments_of_role(self.db, role.id).await?;

        let mut users = BTreeSet::new();
        let mut everyone = false;
        let mut connection = self.db.acquire().await?;
        for assignment in &live {
            match users_behind(&mut connection, workspace_id, &assignment.principal()).await? {
                Affects::Users(list) => users.extend(list),
                Affects::Workspace => everyone = true,
                Affects::Nobody => {}
            }
        }
        let affected_users = if everyone {
            sqlx::query_scalar("SELECT count(*) FROM workspace_members WHERE workspace_id = $1")
                .bind(workspace_id)
                .fetch_one(&mut *connection)
                .await?
        } else {
            users.len() as i64
        };
        Ok(RoleChangePreview {
            added: (wanted & !current).names(),
            removed: (current & !wanted).names(),
            affected_assignments: live.len() as i64,
            affected_users,
            sample_user_ids: users.into_iter().take(5).collect(),
        })
    }
}

/// Replaces a role's permission rows.
async fn set_role_permissions(
    connection: &mut sqlx::PgConnection,
    role_id: Uuid,
    permissions: &PermissionSet,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM role_permissions WHERE role_id = $1")
        .bind(role_id)
        .execute(&mut *connection)
        .await?;
    sqlx::query(
        "INSERT INTO role_permissions (role_id, permission_name)
         SELECT $1, unnest($2::text[])",
    )
    .bind(role_id)
    .bind(permissions.names())
    .execute(&mut *connection)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rbac::catalog::{access, chat, tasks};

    #[test]
    fn role_keys_follow_the_pattern() {
        for good in ["finance_reviewer", "ab", "r2d2"] {
            assert!(is_valid_role_key(good), "{good}");
        }
        for bad in [
            "a",
            "Finance",
            "1abc",
            "has-dash",
            "has space",
            &"a".repeat(49),
        ] {
            assert!(!is_valid_role_key(bad), "{bad}");
        }
    }

    #[test]
    fn assignable_scopes_default_to_the_intersection() {
        let set = PermissionSet::from_permissions(&[tasks::TASK_VIEW, tasks::PROJECT_VIEW]);
        let (types, resource) = plan_assignable(&set, None, None, None).unwrap();
        assert_eq!(
            types,
            vec![ScopeType::Workspace, ScopeType::Team, ScopeType::Project]
        );
        assert_eq!(resource, None);
    }

    #[test]
    fn assignable_scopes_can_be_narrowed_not_widened() {
        let set = PermissionSet::from_permissions(&[tasks::TASK_VIEW, tasks::PROJECT_VIEW]);
        let (types, _) = plan_assignable(&set, Some(&[ScopeType::Project]), None, None).unwrap();
        assert_eq!(types, vec![ScopeType::Project]);
        let error =
            plan_assignable(&set, Some(&[ScopeType::Resource]), None, Some("task")).unwrap_err();
        assert_eq!(error.code(), "PERMISSION_SCOPE_MISMATCH");
        // An edit cannot go beyond the current types either.
        let error = plan_assignable(
            &set,
            Some(&[ScopeType::Workspace]),
            Some(&[ScopeType::Project]),
            None,
        )
        .unwrap_err();
        assert_eq!(error.code(), "PERMISSION_SCOPE_MISMATCH");
    }

    #[test]
    fn resource_scope_needs_a_resource_type_all_permissions_accept() {
        let task_only = PermissionSet::from_permissions(&[tasks::TASK_VIEW, tasks::TASK_COMMENT]);
        let (types, resource) = plan_assignable(&task_only, None, None, Some("task")).unwrap();
        assert!(types.contains(&ScopeType::Resource));
        assert_eq!(resource.as_deref(), Some("task"));
        // Without a resource type, resource scope is silently left out of the default...
        let (types, _) = plan_assignable(&task_only, None, None, None).unwrap();
        assert!(!types.contains(&ScopeType::Resource));
        // ...and refused when asked for explicitly.
        let error = plan_assignable(
            &task_only,
            Some(&[ScopeType::Resource]),
            None,
            Some("channel"),
        )
        .unwrap_err();
        assert_eq!(error.code(), "PERMISSION_SCOPE_MISMATCH");
    }

    #[test]
    fn incompatible_permissions_have_no_scope() {
        // workspace-only and resource-only at once.
        let set = PermissionSet::from_permissions(&[access::AUDIT_VIEW]);
        let (types, _) = plan_assignable(&set, None, None, None).unwrap();
        assert_eq!(types, vec![ScopeType::Workspace]);
        let set = PermissionSet::from_permissions(&[access::AUDIT_VIEW, chat::CHANNEL_VIEW]);
        assert_eq!(
            plan_assignable(&set, Some(&[ScopeType::Resource]), None, Some("channel"))
                .unwrap_err()
                .code(),
            "PERMISSION_SCOPE_MISMATCH"
        );
    }
}
