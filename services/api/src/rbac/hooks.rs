//! Hooks the workspace (and tasks and chat) modules call inside its own transactions, so access
//! data stays consistent with membership and every change is audited.
//!
//! - [`on_member_removed`]: before the `workspace_members` row is deleted
//!   (its foreign keys would silently cascade), revoke the member's direct
//!   assignments, end their holdings and remove them from groups, with an
//!   audit entry for each;
//! - [`on_workspace_role_changed`]: audits a change of built-in role;
//! - [`on_module_membership_changed`]: called by the tasks and chat modules
//!   when project or channel membership rows change (audit and cache epoch).
//!
//! [`on_member_removed`] returns a [`ChangeSet`] the caller publishes after
//! its commit.

use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    assignments::revoke_live_assignment,
    audit::{AuditEntry, actions},
    events::{Affects, ChangeSet, kinds},
    model::{GroupKind, HOLDER_COLUMNS, HolderRecord, PrincipalRef, ScopeKey, ScopeType},
    org::{apply_holding_end, lock_org},
    repo, system_roles,
};
use crate::{AppError, permissions::WorkspaceRole};

/// Cleans up a member's access before their membership row is deleted.
pub async fn on_member_removed(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    user_id: &str,
    actor_user_id: &str,
) -> Result<ChangeSet, AppError> {
    lock_org(&mut *connection, workspace_id).await?;
    let mut changes = ChangeSet::new(workspace_id);
    let actor = Some(actor_user_id);
    let principal = PrincipalRef::User(user_id.to_string());

    let assignments =
        repo::live_assignments_of_principal(&mut *connection, workspace_id, &principal).await?;
    for assignment in &assignments {
        revoke_live_assignment(
            &mut *connection,
            &mut changes,
            assignment,
            actor,
            "member_removed",
            None,
        )
        .await?;
    }

    // Holdings: running ones end now (audited with their derived roles),
    // future ones are simply dropped with the membership.
    let running: Vec<HolderRecord> = sqlx::query_as(&format!(
        "UPDATE position_holders AS h
            SET ends_at = now(), ended_by = $3, end_reason = 'member_removed', end_applied_at = NULL
          WHERE h.workspace_id = $1 AND h.user_id = $2
            AND h.starts_at < now() AND (h.ends_at IS NULL OR h.ends_at > now())
          RETURNING {HOLDER_COLUMNS}"
    ))
    .bind(workspace_id)
    .bind(user_id)
    .bind(actor_user_id)
    .fetch_all(&mut *connection)
    .await?;
    for holder in &running {
        apply_holding_end(&mut *connection, &mut changes, holder, actor).await?;
    }

    let memberships: Vec<(Uuid, GroupKind, bool)> = sqlx::query_as(
        "SELECT gm.group_id, g.kind, gm.is_lead FROM group_members gm
           JOIN groups g ON g.id = gm.group_id
          WHERE gm.workspace_id = $1 AND gm.user_id = $2",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_all(&mut *connection)
    .await?;
    for (group_id, kind, is_lead) in &memberships {
        AuditEntry::new(actions::GROUP_MEMBER_REMOVED, actor)
            .target(user_id)
            .principal(&PrincipalRef::Group(*group_id))
            .via_group(*group_id)
            .details(json!({ "reason": "member_removed" }))
            .write(&mut *connection, workspace_id)
            .await?;
        if *kind == GroupKind::Team {
            let mut team_roles = vec![system_roles::TEAM_MEMBER.key];
            if *is_lead {
                team_roles.push(system_roles::TEAM_LEAD.key);
            }
            for role_key in team_roles {
                AuditEntry::new(actions::MEMBERSHIP_REVOKED, actor)
                    .target(user_id)
                    .role_key(role_key)
                    .scope(ScopeKey::new(ScopeType::Team, *group_id), None)
                    .via_group(*group_id)
                    .write(&mut *connection, workspace_id)
                    .await?;
            }
        }
        changes
            .record(
                &mut *connection,
                kinds::GROUP_MEMBERS_REMOVED,
                json!({ "groupId": group_id, "kind": kind, "userIds": [user_id], "actorUserId": actor_user_id }),
                Affects::Users(vec![user_id.to_string()]),
            )
            .await?;
    }
    sqlx::query("DELETE FROM group_members WHERE workspace_id = $1 AND user_id = $2")
        .bind(workspace_id)
        .bind(user_id)
        .execute(&mut *connection)
        .await?;

    AuditEntry::new(actions::MEMBER_REMOVED, actor)
        .target(user_id)
        .details(json!({
            "revokedAssignments": assignments.len(),
            "endedHoldings": running.len(),
            "groups": memberships.len(),
        }))
        .write(&mut *connection, workspace_id)
        .await?;
    Ok(changes)
}

/// Audits a change of built-in workspace role (the role itself is read
/// fresh on every check, so no cache needs to move).
pub async fn on_workspace_role_changed(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    user_id: &str,
    from: WorkspaceRole,
    to: WorkspaceRole,
    actor_user_id: &str,
) -> Result<(), AppError> {
    AuditEntry::new(actions::WORKSPACE_ROLE_CHANGED, Some(actor_user_id))
        .target(user_id)
        .role_key(system_roles::for_workspace_role(to).key)
        .principal(&PrincipalRef::User(user_id.to_string()))
        .scope(ScopeKey::workspace(workspace_id), None)
        .details(json!({ "from": from, "to": to }))
        .write(connection, workspace_id)
        .await
}

/// One change of a module membership row that acts as an implicit system
/// role (spec 01, 7.3): a project member (`project_lead`, `project_member`,
/// `project_viewer`) or a channel member (`channel_admin`,
/// `channel_member`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleMembershipChange {
    pub user_id: String,
    /// System role the row gave before the change (`None`: not a member).
    pub before: Option<&'static str>,
    /// System role it gives after the change (`None`: removed).
    pub after: Option<&'static str>,
}

/// Called by the tasks and chat modules inside the transaction that writes
/// `project_members` or `channel_members`: audits every implicit role given
/// or taken (`membership.granted` / `membership.revoked`) and moves the
/// affected members' cache epoch, so the engine reloads their grants on
/// their next check (the epoch commits with the membership change).
///
/// `scope` is the project or channel; `resource_type` is set for resource
/// scopes (`Some("channel")`). Unchanged rows (same role before and after)
/// are skipped.
pub async fn on_module_membership_changed(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    scope: ScopeKey,
    resource_type: Option<&str>,
    changes: &[ModuleMembershipChange],
    actor_user_id: Option<&str>,
) -> Result<(), AppError> {
    let mut touched = Vec::new();
    for change in changes.iter().filter(|c| c.before != c.after) {
        let entries = [
            (actions::MEMBERSHIP_REVOKED, change.before),
            (actions::MEMBERSHIP_GRANTED, change.after),
        ];
        for (action, role_key) in entries {
            let Some(role_key) = role_key else { continue };
            AuditEntry::new(action, actor_user_id)
                .target(&change.user_id)
                .role_key(role_key)
                .principal(&PrincipalRef::User(change.user_id.clone()))
                .scope(scope, resource_type)
                .write(&mut *connection, workspace_id)
                .await?;
        }
        touched.push(change.user_id.as_str());
    }
    if !touched.is_empty() {
        sqlx::query(
            "UPDATE workspace_members SET authz_epoch = authz_epoch + 1
              WHERE workspace_id = $1 AND user_id = ANY($2)",
        )
        .bind(workspace_id)
        .bind(&touched)
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}
