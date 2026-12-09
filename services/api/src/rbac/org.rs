//! The HR organisation: departments (a tree), positions (job posts inside a
//! department with a reporting line) and position holders over time.
//!
//! Holding a position grants every role assigned to the position, to its
//! department and to that department's ancestors, from `starts_at` until
//! `ends_at`. Resolution filters holdings by time ([`super::grants`]), so
//! access is right at every second; this module also writes the matching
//! audit trail: `position.holder_started` / `holder_ended` plus one
//! `derived.granted` / `derived.revoked` entry per role the holding brings,
//! immediately for moments in the past and through the sweeper
//! ([`super::sweeper`]) for future ones.
//!
//! Every write takes `pg_advisory_xact_lock(hashtext('org:' || workspace))`
//! on top of the workspace row lock, so organisation changes of a workspace
//! (and the sweeper applying holdings) never interleave.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    assignments::revoke_live_assignment,
    audit::{AuditEntry, actions},
    catalog::access::ORG_MANAGE,
    errors,
    events::{Affects, ChangeSet, FAN_OUT_CAP, kinds, users_behind},
    model::{
        DEPARTMENT_COLUMNS, DepartmentRecord, HOLDER_COLUMNS, HolderRecord, POSITION_COLUMNS,
        PositionRecord, PrincipalRef, ScopeKey, ScopeType,
    },
    repo,
    service::{AccessService, check_version, clean_description, clean_name},
};
use crate::{AppError, auth::Viewer, permissions::Scope};

const MAX_DEPARTMENT_NAME_CHARS: usize = 120;
const MAX_DEPARTMENT_DESCRIPTION_CHARS: usize = 1_000;
const MAX_POSITION_TITLE_CHARS: usize = 120;
const MAX_POSITION_DESCRIPTION_CHARS: usize = 2_000;
const MAX_END_REASON_CHARS: usize = 200;

/// `^[A-Z0-9][A-Z0-9_-]{0,19}$`, the CHECK on department and position codes.
pub fn is_valid_code(code: &str) -> bool {
    let mut chars = code.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && code.len() <= 20
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Normalises an optional code (upper case, trimmed; empty = none).
fn clean_code(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(code) = raw
        .map(|c| c.trim().to_uppercase())
        .filter(|c| !c.is_empty())
    else {
        return Ok(None);
    };
    if !is_valid_code(&code) {
        return Err(errors::invalid_input(
            "INVALID_CODE",
            "A code has 1 to 20 characters: letters, digits, '-' and '_', starting with a letter or digit.",
        ));
    }
    Ok(Some(code))
}

/// Would making `new_parent_ancestry[0]` the parent of `moved` create a
/// cycle? `new_parent_ancestry` is the new parent followed by its ancestors.
pub fn creates_cycle(moved: Uuid, new_parent_ancestry: &[Uuid]) -> bool {
    new_parent_ancestry.contains(&moved)
}

/// A role assignment a position brings to its holders: to the position
/// itself or to its department chain.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, sqlx::FromRow)]
pub struct DerivedGrant {
    pub assignment_id: Uuid,
    pub role_id: Uuid,
    pub role_key: String,
    pub scope_type: ScopeType,
    pub scope_id: Uuid,
    pub resource_type: Option<String>,
    /// Set when the assignment is to a department (`None`: to the position).
    pub via_department_id: Option<Uuid>,
}

/// What changes for the holders of a position when its derived grants go
/// from `before` to `after`: (gained, lost).
pub fn diff_derived(
    before: &[DerivedGrant],
    after: &[DerivedGrant],
) -> (Vec<DerivedGrant>, Vec<DerivedGrant>) {
    let before_set: BTreeSet<&DerivedGrant> = before.iter().collect();
    let after_set: BTreeSet<&DerivedGrant> = after.iter().collect();
    let gained = after_set
        .difference(&before_set)
        .map(|g| (*g).clone())
        .collect();
    let lost = before_set
        .difference(&after_set)
        .map(|g| (*g).clone())
        .collect();
    (gained, lost)
}

/// Live, unexpired assignments that holding `position_id` brings.
pub async fn derived_grants(
    connection: &mut PgConnection,
    position_id: Uuid,
) -> Result<Vec<DerivedGrant>, AppError> {
    Ok(sqlx::query_as(
        "WITH RECURSIVE chain AS (
             SELECT p.department_id AS id, ARRAY[p.department_id] AS path
               FROM positions p WHERE p.id = $1
             UNION ALL
             SELECT d.parent_id, chain.path || d.parent_id
               FROM chain JOIN departments d ON d.id = chain.id
              WHERE d.parent_id IS NOT NULL AND NOT d.parent_id = ANY(chain.path)
         )
         SELECT ra.id AS assignment_id, ra.role_id, r.key AS role_key, ra.scope_type,
                ra.scope_id, ra.resource_type, ra.principal_department_id AS via_department_id
           FROM role_assignments ra
           JOIN roles r ON r.id = ra.role_id AND r.deleted_at IS NULL
          WHERE ra.revoked_at IS NULL
            AND (ra.expires_at IS NULL OR ra.expires_at > now())
            AND (ra.principal_position_id = $1
                 OR ra.principal_department_id IN (SELECT id FROM chain))
          ORDER BY ra.id",
    )
    .bind(position_id)
    .fetch_all(connection)
    .await?)
}

/// Writes one `derived.granted` / `derived.revoked` entry per grant.
async fn audit_derived(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    user_id: &str,
    position_id: Uuid,
    grants: &[DerivedGrant],
    granted: bool,
    actor: Option<&str>,
) -> Result<(), AppError> {
    let action = if granted {
        actions::DERIVED_GRANTED
    } else {
        actions::DERIVED_REVOKED
    };
    for grant in grants {
        let principal = match grant.via_department_id {
            Some(department_id) => PrincipalRef::Department(department_id),
            None => PrincipalRef::Position(position_id),
        };
        let mut entry = AuditEntry::new(action, actor)
            .target(user_id)
            .role(grant.role_id, &grant.role_key)
            .assignment(grant.assignment_id)
            .principal(&principal)
            .scope(
                ScopeKey::new(grant.scope_type, grant.scope_id),
                grant.resource_type.as_deref(),
            )
            .via_position(position_id);
        if let Some(department_id) = grant.via_department_id {
            entry = entry.via_department(department_id);
        }
        entry.write(&mut *connection, workspace_id).await?;
    }
    Ok(())
}

/// Takes the organisation lock of a workspace for the transaction.
pub async fn lock_org(connection: &mut PgConnection, workspace_id: Uuid) -> Result<(), AppError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('org:' || $1::text))")
        .bind(workspace_id)
        .execute(connection)
        .await?;
    Ok(())
}

/// Turns the start of a holding into audit entries and an event, once
/// (`start_applied_at` guards against doing it twice, for example by two
/// sweepers). Returns false when it was already applied.
pub async fn apply_holding_start(
    connection: &mut PgConnection,
    changes: &mut ChangeSet,
    holder: &HolderRecord,
    actor: Option<&str>,
) -> Result<bool, AppError> {
    let applied: Option<Uuid> = sqlx::query_scalar(
        "UPDATE position_holders SET start_applied_at = now()
          WHERE id = $1 AND start_applied_at IS NULL RETURNING id",
    )
    .bind(holder.id)
    .fetch_optional(&mut *connection)
    .await?;
    if applied.is_none() {
        return Ok(false);
    }
    let derived = derived_grants(&mut *connection, holder.position_id).await?;
    AuditEntry::new(actions::POSITION_HOLDER_STARTED, actor)
        .target(&holder.user_id)
        .principal(&PrincipalRef::Position(holder.position_id))
        .via_position(holder.position_id)
        .details(json!({ "holderId": holder.id, "startsAt": holder.starts_at, "endsAt": holder.ends_at, "roles": derived.len() }))
        .write(&mut *connection, holder.workspace_id)
        .await?;
    audit_derived(
        connection,
        holder.workspace_id,
        &holder.user_id,
        holder.position_id,
        &derived,
        true,
        actor,
    )
    .await?;
    changes
        .record(
            &mut *connection,
            kinds::POSITION_HOLDER_STARTED,
            json!({ "holderId": holder.id, "positionId": holder.position_id, "userId": holder.user_id }),
            Affects::users(vec![holder.user_id.clone()]),
        )
        .await?;
    changes.touch_users([holder.user_id.as_str()]);
    Ok(true)
}

/// Turns the end of a holding into audit entries and an event, once.
pub async fn apply_holding_end(
    connection: &mut PgConnection,
    changes: &mut ChangeSet,
    holder: &HolderRecord,
    actor: Option<&str>,
) -> Result<bool, AppError> {
    let applied: Option<Uuid> = sqlx::query_scalar(
        "UPDATE position_holders SET end_applied_at = now()
          WHERE id = $1 AND end_applied_at IS NULL AND ends_at IS NOT NULL RETURNING id",
    )
    .bind(holder.id)
    .fetch_optional(&mut *connection)
    .await?;
    if applied.is_none() {
        return Ok(false);
    }
    let derived = derived_grants(&mut *connection, holder.position_id).await?;
    AuditEntry::new(actions::POSITION_HOLDER_ENDED, actor)
        .target(&holder.user_id)
        .principal(&PrincipalRef::Position(holder.position_id))
        .via_position(holder.position_id)
        .details(json!({
            "holderId": holder.id,
            "startsAt": holder.starts_at,
            "endsAt": holder.ends_at,
            "reason": holder.end_reason,
            "roles": derived.len(),
        }))
        .write(&mut *connection, holder.workspace_id)
        .await?;
    audit_derived(
        connection,
        holder.workspace_id,
        &holder.user_id,
        holder.position_id,
        &derived,
        false,
        actor,
    )
    .await?;
    changes
        .record(
            &mut *connection,
            kinds::POSITION_HOLDER_ENDED,
            json!({ "holderId": holder.id, "positionId": holder.position_id, "userId": holder.user_id, "reason": holder.end_reason }),
            Affects::users(vec![holder.user_id.clone()]),
        )
        .await?;
    changes.touch_users([holder.user_id.as_str()]);
    Ok(true)
}

/// Current holdings (started, not ended) of the given positions.
async fn current_holders(
    connection: &mut PgConnection,
    position_ids: &[Uuid],
) -> Result<Vec<HolderRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {HOLDER_COLUMNS} FROM position_holders h
          WHERE h.position_id = ANY($1)
            AND h.starts_at <= now() AND (h.ends_at IS NULL OR h.ends_at > now())
          ORDER BY h.position_id, h.user_id"
    ))
    .bind(position_ids)
    .fetch_all(connection)
    .await?)
}

/// Audits what a move changes for current holders: for each affected
/// position, its derived grants before and after, then one entry per holder
/// and gained or lost grant. Above [`FAN_OUT_CAP`] entries, only a count is
/// returned (the caller puts it in the move's own audit entry).
async fn audit_move(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    before: &BTreeMap<Uuid, Vec<DerivedGrant>>,
    actor: &str,
) -> Result<serde_json::Value, AppError> {
    let positions: Vec<Uuid> = before.keys().copied().collect();
    let holders = current_holders(connection, &positions).await?;
    let mut planned = Vec::new();
    for (position_id, before_grants) in before {
        let after = derived_grants(&mut *connection, *position_id).await?;
        let (gained, lost) = diff_derived(before_grants, &after);
        if gained.is_empty() && lost.is_empty() {
            continue;
        }
        for holder in holders.iter().filter(|h| h.position_id == *position_id) {
            planned.push((
                holder.user_id.clone(),
                *position_id,
                gained.clone(),
                lost.clone(),
            ));
        }
    }
    let entries: usize = planned.iter().map(|(_, _, g, l)| g.len() + l.len()).sum();
    if entries > FAN_OUT_CAP {
        return Ok(json!({ "derivedEntries": entries, "detailed": false }));
    }
    for (user_id, position_id, gained, lost) in &planned {
        audit_derived(
            connection,
            workspace_id,
            user_id,
            *position_id,
            gained,
            true,
            Some(actor),
        )
        .await?;
        audit_derived(
            connection,
            workspace_id,
            user_id,
            *position_id,
            lost,
            false,
            Some(actor),
        )
        .await?;
    }
    Ok(json!({ "derivedEntries": entries, "detailed": true }))
}

/// Holdings of other people on `position_id` that overlap `[starts_at,
/// ends_at)` (`None` = open ended).
async fn overlapping_holdings(
    connection: &mut PgConnection,
    position_id: Uuid,
    user_id: &str,
    starts_at: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
) -> Result<Vec<HolderRecord>, AppError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {HOLDER_COLUMNS} FROM position_holders h
          WHERE h.position_id = $1 AND h.user_id <> $2
            AND tstzrange(h.starts_at, h.ends_at, '[)') && tstzrange($3, $4, '[)')
          ORDER BY h.starts_at"
    ))
    .bind(position_id)
    .bind(user_id)
    .bind(starts_at)
    .bind(ends_at)
    .fetch_all(connection)
    .await?)
}

/// Ids of a department and all its live sub-departments.
async fn department_subtree(
    connection: &mut PgConnection,
    department_id: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE subtree AS (
             SELECT id, ARRAY[id] AS path FROM departments WHERE id = $1
             UNION ALL
             SELECT d.id, subtree.path || d.id
               FROM departments d JOIN subtree ON d.parent_id = subtree.id
              WHERE d.deleted_at IS NULL AND NOT d.id = ANY(subtree.path)
         )
         SELECT id FROM subtree",
    )
    .bind(department_id)
    .fetch_all(connection)
    .await?)
}

/// A department followed by its ancestors.
async fn department_ancestry(
    connection: &mut PgConnection,
    department_id: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE up AS (
             SELECT id, parent_id, ARRAY[id] AS path, 0 AS depth FROM departments WHERE id = $1
             UNION ALL
             SELECT d.id, d.parent_id, up.path || d.id, up.depth + 1
               FROM departments d JOIN up ON d.id = up.parent_id
              WHERE NOT d.id = ANY(up.path)
         )
         SELECT id FROM up ORDER BY depth",
    )
    .bind(department_id)
    .fetch_all(connection)
    .await?)
}

/// A position followed by the chain of positions it reports to.
async fn reporting_chain(
    connection: &mut PgConnection,
    position_id: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE up AS (
             SELECT id, reports_to_position_id, ARRAY[id] AS path, 0 AS depth
               FROM positions WHERE id = $1
             UNION ALL
             SELECT p.id, p.reports_to_position_id, up.path || p.id, up.depth + 1
               FROM positions p JOIN up ON p.id = up.reports_to_position_id
              WHERE NOT p.id = ANY(up.path)
         )
         SELECT id FROM up ORDER BY depth",
    )
    .bind(position_id)
    .fetch_all(connection)
    .await?)
}

/// Input of `createDepartment`.
#[derive(Debug, Clone, Default)]
pub struct CreateDepartment {
    pub workspace_id: Uuid,
    pub name: String,
    pub parent_id: Option<Uuid>,
    pub code: Option<String>,
    pub description: Option<String>,
}

/// Input of `updateDepartment`; `None` fields are left unchanged.
#[derive(Debug, Clone, Default)]
pub struct UpdateDepartment {
    pub department_id: Uuid,
    pub expected_version: Option<i32>,
    pub name: Option<String>,
    pub parent_id: Option<Uuid>,
    /// Make it a top-level department.
    pub clear_parent: bool,
    pub code: Option<String>,
    pub description: Option<String>,
    pub head_position_id: Option<Uuid>,
}

/// Input of `createPosition`.
#[derive(Debug, Clone, Default)]
pub struct CreatePosition {
    pub workspace_id: Uuid,
    pub department_id: Uuid,
    pub title: String,
    pub code: Option<String>,
    pub description: Option<String>,
    pub reports_to_position_id: Option<Uuid>,
    pub max_holders: Option<i32>,
}

/// Input of `updatePosition`; `None` fields are left unchanged.
#[derive(Debug, Clone, Default)]
pub struct UpdatePosition {
    pub position_id: Uuid,
    pub expected_version: Option<i32>,
    pub title: Option<String>,
    pub department_id: Option<Uuid>,
    pub reports_to_position_id: Option<Uuid>,
    pub clear_reports_to: bool,
    pub code: Option<String>,
    pub description: Option<String>,
    pub max_holders: Option<i32>,
    pub clear_max_holders: bool,
}

/// Input of `assignPosition`.
#[derive(Debug, Clone, Default)]
pub struct AssignPosition {
    pub position_id: Uuid,
    pub user_id: String,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub is_primary: Option<bool>,
    pub replace_current_holder: bool,
}

fn check_max_holders(max_holders: Option<i32>) -> Result<(), AppError> {
    if max_holders.is_some_and(|max| max < 1) {
        return Err(errors::invalid_input(
            "INVALID_MAX_HOLDERS",
            "maxHolders must be at least 1 (leave it empty for no limit).",
        ));
    }
    Ok(())
}

fn map_unique(error: sqlx::Error) -> AppError {
    if errors::is_unique_violation(&error, "departments_sibling_name") {
        errors::already_exists(
            "A department with this name already exists at this place in the tree.",
        )
    } else if errors::is_unique_violation(&error, "departments_code")
        || errors::is_unique_violation(&error, "positions_code")
    {
        errors::already_exists("This code is already used in the workspace.")
    } else {
        error.into()
    }
}

impl<'a> AccessService<'a> {
    /// Opens a transaction with the workspace and organisation locks and
    /// checks `org:manage`.
    async fn begin_org(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<sqlx::Transaction<'a, sqlx::Postgres>, AppError> {
        let mut tx = self.begin(workspace_id).await?;
        lock_org(&mut tx, workspace_id).await?;
        self.require(viewer, ORG_MANAGE, Scope::Workspace(workspace_id))
            .await?;
        Ok(tx)
    }

    async fn live_department(
        &self,
        connection: &mut PgConnection,
        workspace_id: Uuid,
        id: Uuid,
        what: &str,
    ) -> Result<DepartmentRecord, AppError> {
        repo::find_department(&mut *connection, id)
            .await?
            .filter(|d| d.workspace_id == workspace_id && d.deleted_at.is_none())
            .ok_or_else(|| AppError::NotFound(format!("{what} not found.")))
    }

    async fn live_position(
        &self,
        connection: &mut PgConnection,
        workspace_id: Uuid,
        id: Uuid,
        what: &str,
    ) -> Result<PositionRecord, AppError> {
        repo::find_position(&mut *connection, id)
            .await?
            .filter(|p| p.workspace_id == workspace_id && p.deleted_at.is_none())
            .ok_or_else(|| AppError::NotFound(format!("{what} not found.")))
    }

    // ------------------------------------------------------------ departments

    /// Creates a department. Needs `org:manage`.
    pub async fn create_department(
        &self,
        viewer: &Viewer,
        input: CreateDepartment,
    ) -> Result<DepartmentRecord, AppError> {
        self.ready().await?;
        let name = clean_name(
            &input.name,
            MAX_DEPARTMENT_NAME_CHARS,
            "INVALID_DEPARTMENT_NAME",
            "department name",
        )?;
        let code = clean_code(input.code.as_deref())?;
        let description = clean_description(
            input.description.as_deref(),
            MAX_DEPARTMENT_DESCRIPTION_CHARS,
        )?;
        let workspace_id = input.workspace_id;
        let mut tx = self.begin_org(viewer, workspace_id).await?;
        if let Some(parent_id) = input.parent_id {
            self.live_department(&mut tx, workspace_id, parent_id, "Parent department")
                .await?;
        }
        let department = sqlx::query_as::<_, DepartmentRecord>(&format!(
            "INSERT INTO departments AS d (workspace_id, parent_id, name, code, description)
             VALUES ($1, $2, $3, $4, $5)
             RETURNING {DEPARTMENT_COLUMNS}"
        ))
        .bind(workspace_id)
        .bind(input.parent_id)
        .bind(&name)
        .bind(&code)
        .bind(&description)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_unique)?;
        AuditEntry::new(actions::DEPARTMENT_CREATED, Some(&viewer.user_id))
            .principal(&PrincipalRef::Department(department.id))
            .details(json!({ "name": name, "parentId": input.parent_id, "code": code }))
            .write(&mut tx, workspace_id)
            .await?;
        let mut changes = ChangeSet::new(workspace_id);
        changes
            .record(
                &mut tx,
                kinds::DEPARTMENT_CREATED,
                json!({ "departmentId": department.id, "parentId": department.parent_id, "actorUserId": viewer.user_id }),
                Affects::Nobody,
            )
            .await?;
        self.commit(tx, changes).await?;
        Ok(department)
    }

    /// Edits a department; moving it re-derives its holders' grants.
    /// Needs `org:manage`.
    pub async fn update_department(
        &self,
        viewer: &Viewer,
        input: UpdateDepartment,
    ) -> Result<DepartmentRecord, AppError> {
        self.ready().await?;
        let name = input
            .name
            .as_deref()
            .map(|raw| {
                clean_name(
                    raw,
                    MAX_DEPARTMENT_NAME_CHARS,
                    "INVALID_DEPARTMENT_NAME",
                    "department name",
                )
            })
            .transpose()?;
        let code = input
            .code
            .as_deref()
            .map(|raw| clean_code(Some(raw)))
            .transpose()?;
        let description = input
            .description
            .as_deref()
            .map(|raw| clean_description(Some(raw), MAX_DEPARTMENT_DESCRIPTION_CHARS))
            .transpose()?;
        let current = repo::find_department(self.db, input.department_id)
            .await?
            .filter(|d| d.deleted_at.is_none())
            .ok_or_else(|| AppError::NotFound("Department not found.".into()))?;
        let workspace_id = current.workspace_id;
        let mut tx = self.begin_org(viewer, workspace_id).await?;
        let current = self
            .live_department(&mut tx, workspace_id, current.id, "Department")
            .await?;
        check_version(input.expected_version, current.version)?;

        let new_parent = if input.clear_parent {
            None
        } else {
            input.parent_id.or(current.parent_id)
        };
        let moved = new_parent != current.parent_id;
        if moved && let Some(parent_id) = new_parent {
            self.live_department(&mut tx, workspace_id, parent_id, "Parent department")
                .await?;
            let ancestry = department_ancestry(&mut tx, parent_id).await?;
            if creates_cycle(current.id, &ancestry) {
                return Err(errors::department_cycle());
            }
        }
        if let Some(head_id) = input.head_position_id {
            self.live_position(&mut tx, workspace_id, head_id, "Head position")
                .await?;
        }

        // Derived grants of every position below, before the move.
        let mut before = BTreeMap::new();
        if moved {
            let subtree = department_subtree(&mut tx, current.id).await?;
            let positions: Vec<Uuid> = sqlx::query_scalar(
                "SELECT id FROM positions WHERE department_id = ANY($1) AND deleted_at IS NULL",
            )
            .bind(&subtree)
            .fetch_all(&mut *tx)
            .await?;
            for position_id in positions {
                before.insert(position_id, derived_grants(&mut tx, position_id).await?);
            }
        }

        let updated = sqlx::query_as::<_, DepartmentRecord>(&format!(
            "UPDATE departments AS d
                SET name = $2, parent_id = $3, code = $4, description = $5, head_position_id = $6,
                    version = version + 1, updated_at = now()
              WHERE d.id = $1
              RETURNING {DEPARTMENT_COLUMNS}"
        ))
        .bind(current.id)
        .bind(name.unwrap_or_else(|| current.name.clone()))
        .bind(new_parent)
        .bind(code.unwrap_or_else(|| current.code.clone()))
        .bind(description.unwrap_or_else(|| current.description.clone()))
        .bind(input.head_position_id.or(current.head_position_id))
        .fetch_one(&mut *tx)
        .await
        .map_err(map_unique)?;

        let mut changes = ChangeSet::new(workspace_id);
        let affects = if moved {
            let derived = audit_move(&mut tx, workspace_id, &before, &viewer.user_id).await?;
            AuditEntry::new(actions::DEPARTMENT_MOVED, Some(&viewer.user_id))
                .principal(&PrincipalRef::Department(current.id))
                .details(json!({ "from": current.parent_id, "to": new_parent, "derived": derived }))
                .write(&mut tx, workspace_id)
                .await?;
            changes.touch_workspace();
            users_behind(&mut tx, workspace_id, &PrincipalRef::Department(current.id)).await?
        } else {
            Affects::Nobody
        };
        changes
            .record(
                &mut tx,
                kinds::DEPARTMENT_UPDATED,
                json!({
                    "departmentId": current.id,
                    "parentId": new_parent,
                    "previousParentId": current.parent_id,
                    "actorUserId": viewer.user_id,
                }),
                affects,
            )
            .await?;
        self.commit(tx, changes).await?;
        Ok(updated)
    }

    /// Soft-deletes an empty department. Needs `org:manage`.
    pub async fn delete_department(
        &self,
        viewer: &Viewer,
        department_id: Uuid,
    ) -> Result<Uuid, AppError> {
        self.ready().await?;
        let current = repo::find_department(self.db, department_id)
            .await?
            .filter(|d| d.deleted_at.is_none())
            .ok_or_else(|| AppError::NotFound("Department not found.".into()))?;
        let workspace_id = current.workspace_id;
        let mut tx = self.begin_org(viewer, workspace_id).await?;
        let current = self
            .live_department(&mut tx, workspace_id, current.id, "Department")
            .await?;
        let not_empty: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM departments WHERE parent_id = $1 AND deleted_at IS NULL)
                 OR EXISTS (SELECT 1 FROM positions WHERE department_id = $1 AND deleted_at IS NULL)",
        )
        .bind(current.id)
        .fetch_one(&mut *tx)
        .await?;
        if not_empty {
            return Err(errors::department_not_empty());
        }
        let mut changes = ChangeSet::new(workspace_id);
        let principal = PrincipalRef::Department(current.id);
        for assignment in
            repo::live_assignments_of_principal(&mut *tx, workspace_id, &principal).await?
        {
            revoke_live_assignment(
                &mut tx,
                &mut changes,
                &assignment,
                Some(&viewer.user_id),
                "principal_deleted",
                None,
            )
            .await?;
        }
        sqlx::query(
            "UPDATE departments SET deleted_at = now(), updated_at = now(), version = version + 1
              WHERE id = $1",
        )
        .bind(current.id)
        .execute(&mut *tx)
        .await?;
        AuditEntry::new(actions::DEPARTMENT_DELETED, Some(&viewer.user_id))
            .principal(&principal)
            .details(json!({ "name": current.name, "parentId": current.parent_id }))
            .write(&mut tx, workspace_id)
            .await?;
        changes
            .record(
                &mut tx,
                kinds::DEPARTMENT_DELETED,
                json!({ "departmentId": current.id, "parentId": current.parent_id, "actorUserId": viewer.user_id }),
                Affects::Nobody,
            )
            .await?;
        self.commit(tx, changes).await?;
        Ok(current.id)
    }

    // -------------------------------------------------------------- positions

    /// Creates a position. Needs `org:manage`.
    pub async fn create_position(
        &self,
        viewer: &Viewer,
        input: CreatePosition,
    ) -> Result<PositionRecord, AppError> {
        self.ready().await?;
        let title = clean_name(
            &input.title,
            MAX_POSITION_TITLE_CHARS,
            "INVALID_POSITION_TITLE",
            "position title",
        )?;
        let code = clean_code(input.code.as_deref())?;
        let description =
            clean_description(input.description.as_deref(), MAX_POSITION_DESCRIPTION_CHARS)?;
        check_max_holders(input.max_holders)?;
        let workspace_id = input.workspace_id;
        let mut tx = self.begin_org(viewer, workspace_id).await?;
        self.live_department(&mut tx, workspace_id, input.department_id, "Department")
            .await?;
        if let Some(manager_id) = input.reports_to_position_id {
            self.live_position(&mut tx, workspace_id, manager_id, "Reports-to position")
                .await?;
        }
        let position = sqlx::query_as::<_, PositionRecord>(&format!(
            "INSERT INTO positions AS p
                 (workspace_id, department_id, title, code, description, reports_to_position_id, max_holders)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             RETURNING {POSITION_COLUMNS}"
        ))
        .bind(workspace_id)
        .bind(input.department_id)
        .bind(&title)
        .bind(&code)
        .bind(&description)
        .bind(input.reports_to_position_id)
        .bind(input.max_holders)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_unique)?;
        AuditEntry::new(actions::POSITION_CREATED, Some(&viewer.user_id))
            .principal(&PrincipalRef::Position(position.id))
            .details(json!({
                "title": title,
                "departmentId": position.department_id,
                "reportsTo": position.reports_to_position_id,
                "maxHolders": position.max_holders,
            }))
            .write(&mut tx, workspace_id)
            .await?;
        let mut changes = ChangeSet::new(workspace_id);
        changes
            .record(
                &mut tx,
                kinds::POSITION_CREATED,
                json!({
                    "positionId": position.id,
                    "departmentId": position.department_id,
                    "reportsTo": position.reports_to_position_id,
                    "actorUserId": viewer.user_id,
                }),
                Affects::Nobody,
            )
            .await?;
        self.commit(tx, changes).await?;
        Ok(position)
    }

    /// Edits a position; changing its department re-derives its holders'
    /// grants. Needs `org:manage`.
    pub async fn update_position(
        &self,
        viewer: &Viewer,
        input: UpdatePosition,
    ) -> Result<PositionRecord, AppError> {
        self.ready().await?;
        let title = input
            .title
            .as_deref()
            .map(|raw| {
                clean_name(
                    raw,
                    MAX_POSITION_TITLE_CHARS,
                    "INVALID_POSITION_TITLE",
                    "position title",
                )
            })
            .transpose()?;
        let code = input
            .code
            .as_deref()
            .map(|raw| clean_code(Some(raw)))
            .transpose()?;
        let description = input
            .description
            .as_deref()
            .map(|raw| clean_description(Some(raw), MAX_POSITION_DESCRIPTION_CHARS))
            .transpose()?;
        check_max_holders(input.max_holders)?;
        let current = repo::find_position(self.db, input.position_id)
            .await?
            .filter(|p| p.deleted_at.is_none())
            .ok_or_else(|| AppError::NotFound("Position not found.".into()))?;
        let workspace_id = current.workspace_id;
        let mut tx = self.begin_org(viewer, workspace_id).await?;
        let current = self
            .live_position(&mut tx, workspace_id, current.id, "Position")
            .await?;
        check_version(input.expected_version, current.version)?;

        let new_department = input.department_id.unwrap_or(current.department_id);
        let moved = new_department != current.department_id;
        if moved {
            self.live_department(&mut tx, workspace_id, new_department, "Department")
                .await?;
        }
        let new_manager = if input.clear_reports_to {
            None
        } else {
            input
                .reports_to_position_id
                .or(current.reports_to_position_id)
        };
        if new_manager != current.reports_to_position_id
            && let Some(manager_id) = new_manager
        {
            self.live_position(&mut tx, workspace_id, manager_id, "Reports-to position")
                .await?;
            let chain = reporting_chain(&mut tx, manager_id).await?;
            if creates_cycle(current.id, &chain) {
                return Err(errors::reporting_cycle());
            }
        }
        let max_holders = if input.clear_max_holders {
            None
        } else {
            input.max_holders.or(current.max_holders)
        };

        let mut before = BTreeMap::new();
        if moved {
            before.insert(current.id, derived_grants(&mut tx, current.id).await?);
        }
        let updated = sqlx::query_as::<_, PositionRecord>(&format!(
            "UPDATE positions AS p
                SET title = $2, department_id = $3, reports_to_position_id = $4, code = $5,
                    description = $6, max_holders = $7, version = version + 1, updated_at = now()
              WHERE p.id = $1
              RETURNING {POSITION_COLUMNS}"
        ))
        .bind(current.id)
        .bind(title.unwrap_or_else(|| current.title.clone()))
        .bind(new_department)
        .bind(new_manager)
        .bind(code.unwrap_or_else(|| current.code.clone()))
        .bind(description.unwrap_or_else(|| current.description.clone()))
        .bind(max_holders)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_unique)?;

        let mut changes = ChangeSet::new(workspace_id);
        let affects = if moved {
            let derived = audit_move(&mut tx, workspace_id, &before, &viewer.user_id).await?;
            AuditEntry::new(actions::POSITION_MOVED, Some(&viewer.user_id))
                .principal(&PrincipalRef::Position(current.id))
                .details(json!({ "from": current.department_id, "to": new_department, "derived": derived }))
                .write(&mut tx, workspace_id)
                .await?;
            changes.touch_workspace();
            users_behind(&mut tx, workspace_id, &PrincipalRef::Position(current.id)).await?
        } else {
            Affects::Nobody
        };
        changes
            .record(
                &mut tx,
                kinds::POSITION_UPDATED,
                json!({
                    "positionId": current.id,
                    "departmentId": new_department,
                    "reportsTo": new_manager,
                    "actorUserId": viewer.user_id,
                }),
                affects,
            )
            .await?;
        self.commit(tx, changes).await?;
        Ok(updated)
    }

    /// Soft-deletes a position. Needs `org:manage`. With current or future
    /// holders, fails with POSITION_HAS_HOLDERS unless `end_holdings`: then
    /// current holdings end now and future ones are cancelled.
    pub async fn delete_position(
        &self,
        viewer: &Viewer,
        position_id: Uuid,
        end_holdings: bool,
    ) -> Result<Uuid, AppError> {
        self.ready().await?;
        let current = repo::find_position(self.db, position_id)
            .await?
            .filter(|p| p.deleted_at.is_none())
            .ok_or_else(|| AppError::NotFound("Position not found.".into()))?;
        let workspace_id = current.workspace_id;
        let mut tx = self.begin_org(viewer, workspace_id).await?;
        let current = self
            .live_position(&mut tx, workspace_id, current.id, "Position")
            .await?;
        let open: Vec<HolderRecord> = sqlx::query_as(&format!(
            "SELECT {HOLDER_COLUMNS} FROM position_holders h
              WHERE h.position_id = $1 AND (h.ends_at IS NULL OR h.ends_at > now())
              ORDER BY h.starts_at"
        ))
        .bind(current.id)
        .fetch_all(&mut *tx)
        .await?;
        if !open.is_empty() && !end_holdings {
            return Err(errors::position_has_holders());
        }
        let mut changes = ChangeSet::new(workspace_id);
        for holder in &open {
            self.end_or_cancel(
                &mut tx,
                &mut changes,
                holder,
                None,
                "position_deleted",
                &viewer.user_id,
            )
            .await?;
        }
        let principal = PrincipalRef::Position(current.id);
        for assignment in
            repo::live_assignments_of_principal(&mut *tx, workspace_id, &principal).await?
        {
            revoke_live_assignment(
                &mut tx,
                &mut changes,
                &assignment,
                Some(&viewer.user_id),
                "principal_deleted",
                None,
            )
            .await?;
        }
        // Nothing may keep pointing at a deleted position.
        sqlx::query("UPDATE departments SET head_position_id = NULL, updated_at = now() WHERE head_position_id = $1")
            .bind(current.id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE positions SET reports_to_position_id = NULL, updated_at = now(), version = version + 1
              WHERE reports_to_position_id = $1",
        )
        .bind(current.id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE positions SET deleted_at = now(), updated_at = now(), version = version + 1 WHERE id = $1")
            .bind(current.id)
            .execute(&mut *tx)
            .await?;
        AuditEntry::new(actions::POSITION_DELETED, Some(&viewer.user_id))
            .principal(&principal)
            .details(json!({ "title": current.title, "departmentId": current.department_id, "endedHoldings": open.len() }))
            .write(&mut tx, workspace_id)
            .await?;
        changes
            .record(
                &mut tx,
                kinds::POSITION_DELETED,
                json!({ "positionId": current.id, "departmentId": current.department_id, "actorUserId": viewer.user_id }),
                Affects::Nobody,
            )
            .await?;
        changes.touch_workspace();
        self.commit(tx, changes).await?;
        Ok(current.id)
    }

    /// Ends a holding at `ends_at` (now when `None`), or cancels it when it
    /// has not started yet and would end before its start. Applies the end
    /// right away when it is not in the future.
    async fn end_or_cancel(
        &self,
        connection: &mut PgConnection,
        changes: &mut ChangeSet,
        holder: &HolderRecord,
        ends_at: Option<DateTime<Utc>>,
        reason: &str,
        actor: &str,
    ) -> Result<Option<HolderRecord>, AppError> {
        let now = Utc::now();
        let end = ends_at.unwrap_or(now);
        if holder.starts_at >= end {
            // Never started (and never will): remove it, keep the trace.
            sqlx::query("DELETE FROM position_holders WHERE id = $1")
                .bind(holder.id)
                .execute(&mut *connection)
                .await?;
            AuditEntry::new(actions::POSITION_HOLDER_ENDED, Some(actor))
                .target(&holder.user_id)
                .principal(&PrincipalRef::Position(holder.position_id))
                .via_position(holder.position_id)
                .details(json!({ "holderId": holder.id, "cancelled": true, "startsAt": holder.starts_at, "reason": reason }))
                .write(&mut *connection, holder.workspace_id)
                .await?;
            changes.touch_users([holder.user_id.as_str()]);
            return Ok(None);
        }
        let ended: HolderRecord = sqlx::query_as(&format!(
            "UPDATE position_holders AS h
                SET ends_at = $2, ended_by = $3, end_reason = $4, end_applied_at = NULL
              WHERE h.id = $1
              RETURNING {HOLDER_COLUMNS}"
        ))
        .bind(holder.id)
        .bind(end)
        .bind(actor)
        .bind(reason)
        .fetch_one(&mut *connection)
        .await?;
        if end <= now {
            apply_holding_end(connection, changes, &ended, Some(actor)).await?;
        } else {
            changes
                .record(
                    &mut *connection,
                    kinds::POSITION_HOLDER_END_SCHEDULED,
                    json!({ "holderId": ended.id, "positionId": ended.position_id, "userId": ended.user_id, "endsAt": end }),
                    Affects::Nobody,
                )
                .await?;
            // Their cached grants must learn the new end moment.
            changes.touch_users([ended.user_id.as_str()]);
        }
        Ok(Some(ended))
    }

    /// Makes someone hold a position from `starts_at` (now by default) until
    /// `ends_at` (open by default). Needs `org:manage`. A full position
    /// refuses with POSITION_FULL unless `replace_current_holder`, which
    /// ends the holdings running at the new start.
    pub async fn assign_position(
        &self,
        viewer: &Viewer,
        input: AssignPosition,
    ) -> Result<HolderRecord, AppError> {
        self.ready().await?;
        let now = Utc::now();
        let starts_at = input.starts_at.unwrap_or(now);
        if input.ends_at.is_some_and(|end| end <= starts_at) {
            return Err(errors::invalid_input(
                "INVALID_DATES",
                "A holding must end after it starts.",
            ));
        }
        if input.user_id.starts_with("bot_") {
            return Err(errors::invalid_principal(
                "Bots and agents cannot hold positions.",
            ));
        }
        let position = repo::find_position(self.db, input.position_id)
            .await?
            .filter(|p| p.deleted_at.is_none())
            .ok_or_else(|| AppError::NotFound("Position not found.".into()))?;
        let workspace_id = position.workspace_id;
        let mut tx = self.begin_org(viewer, workspace_id).await?;
        let position = self
            .live_position(&mut tx, workspace_id, position.id, "Position")
            .await?;
        if !repo::is_member(&mut *tx, workspace_id, &input.user_id).await? {
            return Err(errors::invalid_principal(
                "This person is not a member of the workspace.",
            ));
        }

        let mut changes = ChangeSet::new(workspace_id);
        if let Some(max_holders) = position.max_holders {
            let mut others = overlapping_holdings(
                &mut tx,
                position.id,
                &input.user_id,
                starts_at,
                input.ends_at,
            )
            .await?;
            if others.len() >= max_holders as usize && input.replace_current_holder {
                // End the holdings running at the new start.
                for holder in others.iter().filter(|h| h.starts_at < starts_at) {
                    self.end_or_cancel(
                        &mut tx,
                        &mut changes,
                        holder,
                        Some(starts_at),
                        "replaced",
                        &viewer.user_id,
                    )
                    .await?;
                }
                others = overlapping_holdings(
                    &mut tx,
                    position.id,
                    &input.user_id,
                    starts_at,
                    input.ends_at,
                )
                .await?;
            }
            if others.len() >= max_holders as usize {
                return Err(errors::position_full(max_holders));
            }
        }

        let inserted = sqlx::query_as::<_, HolderRecord>(&format!(
            "INSERT INTO position_holders AS h
                 (workspace_id, position_id, user_id, is_primary, starts_at, ends_at, assigned_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             RETURNING {HOLDER_COLUMNS}"
        ))
        .bind(workspace_id)
        .bind(position.id)
        .bind(&input.user_id)
        .bind(input.is_primary.unwrap_or(true))
        .bind(starts_at)
        .bind(input.ends_at)
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await;
        let holder = match inserted {
            Ok(holder) => holder,
            Err(error) if errors::is_holding_overlap(&error) => {
                return Err(errors::holding_overlap());
            }
            Err(error) => return Err(error.into()),
        };
        if holder.starts_at <= now {
            apply_holding_start(&mut tx, &mut changes, &holder, Some(&viewer.user_id)).await?;
            if holder.ends_at.is_some_and(|end| end <= now) {
                apply_holding_end(&mut tx, &mut changes, &holder, Some(&viewer.user_id)).await?;
            }
        } else {
            changes
                .record(
                    &mut tx,
                    kinds::POSITION_HOLDER_SCHEDULED,
                    json!({
                        "holderId": holder.id,
                        "positionId": holder.position_id,
                        "userId": holder.user_id,
                        "startsAt": holder.starts_at,
                        "actorUserId": viewer.user_id,
                    }),
                    Affects::Nobody,
                )
                .await?;
            // Their cached grants must learn the new start moment.
            changes.touch_users([holder.user_id.as_str()]);
        }
        self.commit(tx, changes).await?;
        Ok(holder)
    }

    /// Ends a holding at `ends_at` (now by default). Needs `org:manage`.
    pub async fn end_position_holding(
        &self,
        viewer: &Viewer,
        holder_id: Uuid,
        ends_at: Option<DateTime<Utc>>,
        reason: Option<&str>,
    ) -> Result<HolderRecord, AppError> {
        self.ready().await?;
        let reason = reason
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .unwrap_or("manual");
        if reason.chars().count() > MAX_END_REASON_CHARS {
            return Err(errors::invalid_input(
                "INVALID_REASON",
                format!("A reason can have at most {MAX_END_REASON_CHARS} characters."),
            ));
        }
        let not_found = || AppError::NotFound("Position holding not found.".into());
        let holder = repo::find_holder(self.db, holder_id)
            .await?
            .ok_or_else(not_found)?;
        let mut tx = self.begin_org(viewer, holder.workspace_id).await?;
        let holder = repo::find_holder(&mut *tx, holder_id)
            .await?
            .ok_or_else(not_found)?;
        let now = Utc::now();
        if holder.ends_at.is_some_and(|end| end <= now) {
            return Err(errors::invalid_input(
                "HOLDING_ALREADY_ENDED",
                "This holding has already ended.",
            ));
        }
        let end = ends_at.unwrap_or(now);
        if end <= holder.starts_at {
            return Err(errors::invalid_input(
                "INVALID_DATES",
                "A holding must end after it starts (delete the position holding's future start by ending it after its start).",
            ));
        }
        let mut changes = ChangeSet::new(holder.workspace_id);
        let ended = self
            .end_or_cancel(
                &mut tx,
                &mut changes,
                &holder,
                Some(end),
                reason,
                &viewer.user_id,
            )
            .await?
            .ok_or_else(not_found)?;
        self.commit(tx, changes).await?;
        Ok(ended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(assignment: u128, via: Option<u128>) -> DerivedGrant {
        DerivedGrant {
            assignment_id: Uuid::from_u128(assignment),
            role_id: Uuid::from_u128(100),
            role_key: "project_lead".into(),
            scope_type: ScopeType::Workspace,
            scope_id: Uuid::from_u128(200),
            resource_type: None,
            via_department_id: via.map(Uuid::from_u128),
        }
    }

    #[test]
    fn cycles_are_detected_in_the_new_parent_chain() {
        let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        // Moving `a` under `c`, where c -> b -> a: a cycle.
        assert!(creates_cycle(a, &[c, b, a]));
        // Moving `a` under itself.
        assert!(creates_cycle(a, &[a]));
        // Moving `c` under `b`, where b -> a: fine.
        assert!(!creates_cycle(c, &[b, a]));
    }

    #[test]
    fn moves_gain_and_lose_derived_grants() {
        let before = [grant(1, None), grant(2, Some(10))];
        let after = [grant(1, None), grant(3, Some(11))];
        let (gained, lost) = diff_derived(&before, &after);
        assert_eq!(gained, vec![grant(3, Some(11))]);
        assert_eq!(lost, vec![grant(2, Some(10))]);
        let (gained, lost) = diff_derived(&before, &before);
        assert!(gained.is_empty() && lost.is_empty());
    }

    #[test]
    fn codes_follow_the_database_check() {
        for good in ["FIN", "OPS-2", "A", "X_1"] {
            assert!(is_valid_code(good), "{good}");
        }
        for bad in ["fin", "-OPS", "", &"A".repeat(21)] {
            assert!(!is_valid_code(bad), "{bad}");
        }
        assert_eq!(clean_code(Some(" fin ")).unwrap().as_deref(), Some("FIN"));
        assert_eq!(clean_code(Some("  ")).unwrap(), None);
    }
}
