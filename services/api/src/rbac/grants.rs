//! Loads every grant of one user in one workspace from Postgres.
//!
//! Principal expansion for user `u` at the database's `now()`:
//! - `u` itself;
//! - every live group and team `u` is a member of;
//! - every live position `u` holds now (`starts_at <= now < ends_at`);
//! - the departments of those positions **and all their ancestors** (a
//!   grant on "Finance" covers people in "Finance / Payables").
//!
//! One SQL statement expands the principals and joins the live, unexpired
//! assignments of all of them with their role's permissions; then each
//! registered [`MembershipProvider`](super::scopes::MembershipProvider)
//! adds its implicit roles. The cost depends on the user's principals, not
//! on the size of the workspace (every join is indexed per principal).

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    PermissionSet,
    model::{PrincipalRef, PrincipalType, ScopeKey, ScopeType},
    resolve::{Grant, GrantSource, UserGrants},
    scopes::ScopeRegistry,
    system_roles,
};
use crate::AppError;

/// One assignment reached through one principal of the user.
#[derive(sqlx::FromRow)]
struct AssignmentGrantRow {
    assignment_id: Uuid,
    role_id: Uuid,
    role_key: String,
    scope_type: ScopeType,
    scope_id: Uuid,
    resource_type: Option<String>,
    expires_at: Option<DateTime<Utc>>,
    principal_type: PrincipalType,
    principal_user_id: Option<String>,
    principal_group_id: Option<Uuid>,
    principal_position_id: Option<Uuid>,
    principal_department_id: Option<Uuid>,
    /// For department principals: the position held that leads to it.
    via_position_id: Option<Uuid>,
    /// For department principals: departments walked from the position's
    /// department up to (and including) the principal.
    via_departments: Vec<Uuid>,
    permissions: Vec<String>,
}

/// Principal expansion plus live assignments. `$1` workspace, `$2` user.
/// The recursion stops on a repeated department (the service refuses
/// cycles, this is a second line of defence).
const ASSIGNMENT_GRANTS_SQL: &str = "
WITH RECURSIVE
held AS (
    SELECT h.position_id, p.department_id
      FROM position_holders h
      JOIN positions p ON p.id = h.position_id AND p.deleted_at IS NULL
     WHERE h.workspace_id = $1 AND h.user_id = $2
       AND h.starts_at <= now() AND (h.ends_at IS NULL OR h.ends_at > now())
),
department_chain AS (
    SELECT held.department_id AS id, held.position_id AS via_position_id,
           ARRAY[held.department_id] AS path
      FROM held
      JOIN departments d ON d.id = held.department_id AND d.deleted_at IS NULL
    UNION ALL
    SELECT d.parent_id, chain.via_position_id, chain.path || d.parent_id
      FROM department_chain chain
      JOIN departments d ON d.id = chain.id
      JOIN departments parent ON parent.id = d.parent_id AND parent.deleted_at IS NULL
     WHERE NOT d.parent_id = ANY(chain.path)
),
principals AS (
    SELECT 'user'::authz_principal_type AS principal_type, $2::text AS user_id,
           NULL::uuid AS group_id, NULL::uuid AS position_id, NULL::uuid AS department_id,
           NULL::uuid AS via_position_id, '{}'::uuid[] AS via_departments
    UNION ALL
    SELECT 'group', NULL, gm.group_id, NULL, NULL, NULL, '{}'
      FROM group_members gm
      JOIN groups g ON g.id = gm.group_id AND g.deleted_at IS NULL
     WHERE gm.workspace_id = $1 AND gm.user_id = $2
    UNION ALL
    SELECT 'position', NULL, NULL, held.position_id, NULL, NULL, '{}' FROM held
    UNION ALL
    SELECT 'department', NULL, NULL, NULL, chain.id, chain.via_position_id, chain.path
      FROM department_chain chain
)
SELECT ra.id AS assignment_id, ra.role_id, r.key AS role_key, ra.scope_type, ra.scope_id,
       ra.resource_type, ra.expires_at, ra.principal_type, ra.principal_user_id,
       ra.principal_group_id, ra.principal_position_id, ra.principal_department_id,
       pr.via_position_id, pr.via_departments,
       ARRAY(SELECT rp.permission_name FROM role_permissions rp WHERE rp.role_id = ra.role_id)
           AS permissions
  FROM principals pr
  JOIN role_assignments ra
    ON ra.workspace_id = $1
   AND ra.revoked_at IS NULL
   AND (ra.expires_at IS NULL OR ra.expires_at > now())
   AND ra.principal_type = pr.principal_type
   AND (ra.principal_user_id = pr.user_id
        OR ra.principal_group_id = pr.group_id
        OR ra.principal_position_id = pr.position_id
        OR ra.principal_department_id = pr.department_id)
  JOIN roles r ON r.id = ra.role_id AND r.deleted_at IS NULL";

/// Every grant of `user_id` in the workspace right now, with the moment the
/// set next changes by itself.
pub async fn load_user_grants(
    db: &PgPool,
    registry: &ScopeRegistry,
    workspace_id: Uuid,
    user_id: &str,
) -> Result<UserGrants, AppError> {
    let rows: Vec<AssignmentGrantRow> = sqlx::query_as(ASSIGNMENT_GRANTS_SQL)
        .bind(workspace_id)
        .bind(user_id)
        .fetch_all(db)
        .await?;

    let mut grants: Vec<Grant> = rows.into_iter().map(grant_from_row).collect();

    for provider in registry.memberships() {
        for membership in provider.roles_of(db, workspace_id, user_id).await? {
            let Some(role) = system_roles::find(membership.role_key) else {
                tracing::warn!(
                    provider = provider.name(),
                    role_key = membership.role_key,
                    "membership provider returned an unknown system role; ignored"
                );
                continue;
            };
            grants.push(Grant {
                source: GrantSource::Membership,
                scope: membership.scope,
                resource_type: membership.resource_type.map(str::to_string),
                role_key: role.key.to_string(),
                role_id: None,
                permissions: PermissionSet::from_permissions(role.permissions),
                principal: PrincipalRef::User(user_id.to_string()),
                via: membership
                    .via_group_id
                    .map(PrincipalRef::Group)
                    .into_iter()
                    .collect(),
                assignment_id: None,
                expires_at: None,
            });
        }
    }

    // Next start or end of one of the user's holdings: from that moment the
    // position-derived grants differ.
    let next_holding_change: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT min(moment) FROM (
             SELECT starts_at AS moment FROM position_holders
              WHERE workspace_id = $1 AND user_id = $2 AND starts_at > now()
             UNION ALL
             SELECT ends_at FROM position_holders
              WHERE workspace_id = $1 AND user_id = $2 AND ends_at > now()
         ) AS moments",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_one(db)
    .await?;

    let next_expiry = grants.iter().filter_map(|g| g.expires_at).min();
    let valid_until = [next_holding_change, next_expiry]
        .into_iter()
        .flatten()
        .min();
    Ok(UserGrants {
        grants,
        valid_until,
    })
}

fn grant_from_row(row: AssignmentGrantRow) -> Grant {
    let principal = PrincipalRef::from_columns(
        row.principal_user_id,
        row.principal_group_id,
        row.principal_position_id,
        row.principal_department_id,
    )
    .expect("role_assignments has exactly one principal column set (CHECK)");
    // A department grant reached through a held position: the position,
    // then the departments walked before reaching the granted one.
    let mut via = Vec::new();
    if row.principal_type == PrincipalType::Department {
        via.extend(row.via_position_id.map(PrincipalRef::Position));
        let walked = row.via_departments.len().saturating_sub(1);
        via.extend(
            row.via_departments[..walked]
                .iter()
                .copied()
                .map(PrincipalRef::Department),
        );
    }
    Grant {
        source: GrantSource::RoleAssignment,
        scope: ScopeKey::new(row.scope_type, row.scope_id),
        resource_type: row.resource_type,
        role_key: row.role_key,
        role_id: Some(row.role_id),
        permissions: PermissionSet::from_names(&row.permissions),
        principal,
        via,
        assignment_id: Some(row.assignment_id),
        expires_at: row.expires_at,
    }
}
