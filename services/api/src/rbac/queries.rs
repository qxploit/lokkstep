//! Read use cases of the access module: who may read what, and the list
//! queries behind the GraphQL API. Lists are keyset-paginated: callers pass
//! the sort key of the last row seen and a limit, and ask for one row more
//! than they show to know whether a next page exists.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::{
    audit::{self, AuditFilter, AuditRecord},
    catalog::{
        access::{ACCESS_EXPLAIN, AUDIT_VIEW, GROUPS_VIEW, ORG_VIEW, ROLES_ASSIGN, ROLES_VIEW},
        workspace::WORKSPACE_VIEW,
    },
    explain::{AccessExplanation, explain},
    grants::load_user_grants,
    model::{
        ASSIGNMENT_COLUMNS, AssignmentRecord, DEPARTMENT_COLUMNS, DepartmentRecord, GROUP_COLUMNS,
        GroupKind, GroupMemberRecord, GroupRecord, HOLDER_COLUMNS, HolderRecord, POSITION_COLUMNS,
        PositionRecord, PrincipalRef, RoleRecord, ScopeType,
    },
    repo,
    resolve::{AccessPath, effective_in_chain, paths_for, workspace_role_grant},
    service::{AccessService, parse_id},
};
use crate::{
    AppError,
    auth::Viewer,
    permissions::{Decision, Permission, Scope},
};

/// A permission as listed by `permissionCatalog` (from the synced table, so
/// deprecated permissions still stored in roles are listed too).
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct PermissionInfoRecord {
    pub name: String,
    pub module: String,
    pub description: String,
    pub scope_types: Vec<ScopeType>,
    pub resource_types: Vec<String>,
    pub crosses_private: bool,
    pub sensitive: bool,
    pub deprecated: bool,
}

/// Filters of `roleAssignments`.
#[derive(Debug, Clone, Default)]
pub struct AssignmentFilter {
    pub scope: Option<Scope>,
    pub principal: Option<PrincipalRef>,
    pub role_id: Option<Uuid>,
    /// Also list revoked and expired assignments (history).
    pub include_expired: bool,
}

/// One permission the subject holds, with every grant that gives it.
#[derive(Debug, Clone)]
pub struct EffectivePermission {
    pub permission: Permission,
    pub paths: Vec<AccessPath>,
}

impl AccessService<'_> {
    /// A scope named by a client inside `workspace_id`. Unknown types,
    /// malformed ids and missing scopes read as NOT_FOUND.
    pub fn parse_scope(
        &self,
        workspace_id: Uuid,
        scope_type: ScopeType,
        raw_id: &str,
        resource_type: Option<&str>,
    ) -> Result<Scope, AppError> {
        let id = parse_id(raw_id, "Scope")?;
        if scope_type == ScopeType::Workspace && id != workspace_id {
            return Err(AppError::NotFound("Scope not found.".into()));
        }
        self.engine
            .registry()
            .scope_from_parts(workspace_id, scope_type, id, resource_type)
            .ok_or_else(|| AppError::NotFound("Scope not found.".into()))
    }

    /// A scope named without its workspace (`myPermissions`): the workspace
    /// is found through the scope's resolver.
    pub async fn locate_scope(
        &self,
        scope_type: ScopeType,
        raw_id: &str,
        resource_type: Option<&str>,
    ) -> Result<Scope, AppError> {
        let id = parse_id(raw_id, "Scope")?;
        if scope_type == ScopeType::Workspace {
            return Ok(Scope::Workspace(id));
        }
        let not_found = || AppError::NotFound("Scope not found.".into());
        let resolver = self
            .engine
            .registry()
            .resolver(scope_type, resource_type)
            .ok_or_else(not_found)?;
        let resolved = resolver.resolve(self.db, id).await?.ok_or_else(not_found)?;
        self.parse_scope(resolved.workspace_id, scope_type, raw_id, resource_type)
    }

    /// The catalog with flags. Any signed-in user may read it.
    pub async fn permission_catalog(&self) -> Result<Vec<PermissionInfoRecord>, AppError> {
        self.ready().await?;
        Ok(sqlx::query_as(
            "SELECT name, module, description, scope_types, resource_types, crosses_private,
                    sensitive, deprecated_at IS NOT NULL AS deprecated
               FROM permissions ORDER BY module, name",
        )
        .fetch_all(self.db)
        .await?)
    }

    /// Roles usable in a workspace. Needs `roles:view`.
    pub async fn roles(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        include_system: bool,
    ) -> Result<Vec<RoleRecord>, AppError> {
        self.ready().await?;
        self.require(viewer, ROLES_VIEW, Scope::Workspace(workspace_id))
            .await?;
        repo::list_roles(self.db, workspace_id, include_system).await
    }

    /// One role: system roles for any signed-in user, custom roles with
    /// `roles:view` in their workspace. `None` when not found or not visible.
    pub async fn role(
        &self,
        viewer: &Viewer,
        role_id: Uuid,
    ) -> Result<Option<RoleRecord>, AppError> {
        self.ready().await?;
        let Some(role) = repo::find_role(self.db, role_id)
            .await?
            .filter(|r| r.deleted_at.is_none())
        else {
            return Ok(None);
        };
        match role.workspace_id {
            None => Ok(Some(role)),
            Some(workspace_id) => match self
                .authorizer
                .check(viewer, ROLES_VIEW, Scope::Workspace(workspace_id))
                .await?
            {
                Decision::Allow => Ok(Some(role)),
                _ => Ok(None),
            },
        }
    }

    /// Assignments of a workspace, filtered, oldest first after `after`.
    /// Needs `roles:view`, or `roles:assign` at the filtered scope.
    pub async fn role_assignments(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        filter: &AssignmentFilter,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<AssignmentRecord>, AppError> {
        self.ready().await?;
        let workspace = Scope::Workspace(workspace_id);
        if self.authorizer.check(viewer, ROLES_VIEW, workspace).await? != Decision::Allow {
            match filter.scope {
                Some(scope) => self.require(viewer, ROLES_ASSIGN, scope).await?,
                None => self.require(viewer, ROLES_VIEW, workspace).await?,
            }
        }
        let (user_id, group_id, position_id, department_id) = match &filter.principal {
            Some(principal) => {
                let (u, g, p, d) = principal.columns();
                (u.map(str::to_string), g, p, d)
            }
            None => (None, None, None, None),
        };
        Ok(sqlx::query_as(&format!(
            "SELECT {ASSIGNMENT_COLUMNS} FROM role_assignments ra
              WHERE ra.workspace_id = $1
                AND ($2::authz_scope_type IS NULL OR (ra.scope_type = $2 AND ra.scope_id = $3))
                AND ($4::authz_principal_type IS NULL OR (ra.principal_type = $4 AND (
                         ra.principal_user_id = $5 OR ra.principal_group_id = $6
                      OR ra.principal_position_id = $7 OR ra.principal_department_id = $8)))
                AND ($9::uuid IS NULL OR ra.role_id = $9)
                AND ($10 OR (ra.revoked_at IS NULL AND (ra.expires_at IS NULL OR ra.expires_at > now())))
                AND ($11::uuid IS NULL OR ra.id > $11)
              ORDER BY ra.id
              LIMIT $12"
        ))
        .bind(workspace_id)
        .bind(filter.scope.map(Scope::scope_type))
        .bind(filter.scope.map(Scope::id))
        .bind(filter.principal.as_ref().map(PrincipalRef::principal_type))
        .bind(user_id)
        .bind(group_id)
        .bind(position_id)
        .bind(department_id)
        .bind(filter.role_id)
        .bind(filter.include_expired)
        .bind(after)
        .bind(limit)
        .fetch_all(self.db)
        .await?)
    }

    /// Number of live assignments of a role in a workspace.
    pub async fn assignment_count(
        &self,
        role_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<i64, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM role_assignments
              WHERE role_id = $1 AND workspace_id = $2
                AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now())",
        )
        .bind(role_id)
        .bind(workspace_id)
        .fetch_one(self.db)
        .await?)
    }

    /// Live assignments to one principal (position side panel...).
    pub async fn assignments_of_principal(
        &self,
        workspace_id: Uuid,
        principal: &PrincipalRef,
    ) -> Result<Vec<AssignmentRecord>, AppError> {
        repo::live_assignments_of_principal(self.db, workspace_id, principal).await
    }

    /// Groups and teams by name. Needs `groups:view`.
    pub async fn groups(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        kind: Option<GroupKind>,
        search: Option<&str>,
        after: Option<(String, Uuid)>,
        limit: i64,
    ) -> Result<Vec<GroupRecord>, AppError> {
        self.ready().await?;
        self.require(viewer, GROUPS_VIEW, Scope::Workspace(workspace_id))
            .await?;
        let pattern = search.map(str::trim).filter(|s| !s.is_empty()).map(|s| {
            format!(
                "%{}%",
                s.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            )
        });
        Ok(sqlx::query_as(&format!(
            "SELECT {GROUP_COLUMNS} FROM groups g
              WHERE g.workspace_id = $1 AND g.deleted_at IS NULL
                AND ($2::group_kind IS NULL OR g.kind = $2)
                AND ($3::text IS NULL OR g.name ILIKE $3 OR g.handle ILIKE $3)
                AND ($4::text IS NULL OR (lower(g.name), g.id) > ($4, $5))
              ORDER BY lower(g.name), g.id
              LIMIT $6"
        ))
        .bind(workspace_id)
        .bind(kind)
        .bind(pattern)
        .bind(after.as_ref().map(|(name, _)| name.clone()))
        .bind(after.map(|(_, id)| id))
        .bind(limit)
        .fetch_all(self.db)
        .await?)
    }

    /// One live group. `None` when missing or not visible (`groups:view`).
    pub async fn group(
        &self,
        viewer: &Viewer,
        group_id: Uuid,
    ) -> Result<Option<GroupRecord>, AppError> {
        let Some(group) = repo::find_group(self.db, group_id)
            .await?
            .filter(|g| g.deleted_at.is_none())
        else {
            return Ok(None);
        };
        Ok(self
            .visible_in(viewer, GROUPS_VIEW, group.workspace_id)
            .await?
            .then_some(group))
    }

    /// Members of a group by user id.
    pub async fn group_members(
        &self,
        group_id: Uuid,
        after: Option<String>,
        limit: i64,
    ) -> Result<Vec<GroupMemberRecord>, AppError> {
        Ok(sqlx::query_as(
            "SELECT group_id, user_id, is_lead, added_at FROM group_members
              WHERE group_id = $1 AND ($2::text IS NULL OR user_id > $2)
              ORDER BY user_id LIMIT $3",
        )
        .bind(group_id)
        .bind(after)
        .bind(limit)
        .fetch_all(self.db)
        .await?)
    }

    pub async fn group_member_count(&self, group_id: Uuid) -> Result<i64, AppError> {
        Ok(
            sqlx::query_scalar("SELECT count(*) FROM group_members WHERE group_id = $1")
                .bind(group_id)
                .fetch_one(self.db)
                .await?,
        )
    }

    async fn visible_in(
        &self,
        viewer: &Viewer,
        permission: Permission,
        workspace_id: Uuid,
    ) -> Result<bool, AppError> {
        Ok(self
            .authorizer
            .check(viewer, permission, Scope::Workspace(workspace_id))
            .await?
            == Decision::Allow)
    }

    /// Every live department (flat; clients build the tree). Needs `org:view`.
    pub async fn departments(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<Vec<DepartmentRecord>, AppError> {
        self.require(viewer, ORG_VIEW, Scope::Workspace(workspace_id))
            .await?;
        Ok(sqlx::query_as(&format!(
            "SELECT {DEPARTMENT_COLUMNS} FROM departments d
              WHERE d.workspace_id = $1 AND d.deleted_at IS NULL
              ORDER BY d.sort_order, lower(d.name), d.id"
        ))
        .bind(workspace_id)
        .fetch_all(self.db)
        .await?)
    }

    /// One live department, if visible (`org:view`).
    pub async fn department(
        &self,
        viewer: &Viewer,
        id: Uuid,
    ) -> Result<Option<DepartmentRecord>, AppError> {
        let Some(department) = repo::find_department(self.db, id)
            .await?
            .filter(|d| d.deleted_at.is_none())
        else {
            return Ok(None);
        };
        Ok(self
            .visible_in(viewer, ORG_VIEW, department.workspace_id)
            .await?
            .then_some(department))
    }

    /// One live position, if visible (`org:view`).
    pub async fn position(
        &self,
        viewer: &Viewer,
        id: Uuid,
    ) -> Result<Option<PositionRecord>, AppError> {
        let Some(position) = repo::find_position(self.db, id)
            .await?
            .filter(|p| p.deleted_at.is_none())
        else {
            return Ok(None);
        };
        Ok(self
            .visible_in(viewer, ORG_VIEW, position.workspace_id)
            .await?
            .then_some(position))
    }

    /// Positions by title. Needs `org:view`.
    pub async fn positions(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        department_id: Option<Uuid>,
        vacant_only: bool,
        after: Option<(String, Uuid)>,
        limit: i64,
    ) -> Result<Vec<PositionRecord>, AppError> {
        self.require(viewer, ORG_VIEW, Scope::Workspace(workspace_id))
            .await?;
        Ok(sqlx::query_as(&format!(
            "SELECT {POSITION_COLUMNS} FROM positions p
              WHERE p.workspace_id = $1 AND p.deleted_at IS NULL
                AND ($2::uuid IS NULL OR p.department_id = $2)
                AND (NOT $3 OR NOT EXISTS (
                        SELECT 1 FROM position_holders h WHERE h.position_id = p.id
                           AND h.starts_at <= now() AND (h.ends_at IS NULL OR h.ends_at > now())))
                AND ($4::text IS NULL OR (lower(p.title), p.id) > ($4, $5))
              ORDER BY lower(p.title), p.id
              LIMIT $6"
        ))
        .bind(workspace_id)
        .bind(department_id)
        .bind(vacant_only)
        .bind(after.as_ref().map(|(title, _)| title.clone()))
        .bind(after.map(|(_, id)| id))
        .bind(limit)
        .fetch_all(self.db)
        .await?)
    }

    /// Live sub-departments of a department.
    pub async fn child_departments(
        &self,
        department_id: Uuid,
    ) -> Result<Vec<DepartmentRecord>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {DEPARTMENT_COLUMNS} FROM departments d
              WHERE d.parent_id = $1 AND d.deleted_at IS NULL
              ORDER BY d.sort_order, lower(d.name), d.id"
        ))
        .bind(department_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Live positions of a department.
    pub async fn department_positions(
        &self,
        department_id: Uuid,
    ) -> Result<Vec<PositionRecord>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {POSITION_COLUMNS} FROM positions p
              WHERE p.department_id = $1 AND p.deleted_at IS NULL
              ORDER BY lower(p.title), p.id"
        ))
        .bind(department_id)
        .fetch_all(self.db)
        .await?)
    }

    /// People holding a position now in a department or its sub-departments.
    pub async fn headcount(&self, department_id: Uuid) -> Result<i64, AppError> {
        Ok(sqlx::query_scalar(
            "WITH RECURSIVE subtree AS (
                 SELECT id, ARRAY[id] AS path FROM departments WHERE id = $1
                 UNION ALL
                 SELECT d.id, subtree.path || d.id
                   FROM departments d JOIN subtree ON d.parent_id = subtree.id
                  WHERE d.deleted_at IS NULL AND NOT d.id = ANY(subtree.path)
             )
             SELECT count(DISTINCT h.user_id)
               FROM position_holders h
               JOIN positions p ON p.id = h.position_id AND p.deleted_at IS NULL
              WHERE p.department_id IN (SELECT id FROM subtree)
                AND h.starts_at <= now() AND (h.ends_at IS NULL OR h.ends_at > now())",
        )
        .bind(department_id)
        .fetch_one(self.db)
        .await?)
    }

    /// Positions reporting directly to a position.
    pub async fn direct_reports(&self, position_id: Uuid) -> Result<Vec<PositionRecord>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {POSITION_COLUMNS} FROM positions p
              WHERE p.reports_to_position_id = $1 AND p.deleted_at IS NULL
              ORDER BY lower(p.title), p.id"
        ))
        .bind(position_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Current holders of a position.
    pub async fn current_holders(&self, position_id: Uuid) -> Result<Vec<HolderRecord>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {HOLDER_COLUMNS} FROM position_holders h
              WHERE h.position_id = $1
                AND h.starts_at <= now() AND (h.ends_at IS NULL OR h.ends_at > now())
              ORDER BY h.starts_at, h.id"
        ))
        .bind(position_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Past, current and future holdings of a position, newest start first.
    pub async fn holdings(
        &self,
        position_id: Uuid,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<HolderRecord>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {HOLDER_COLUMNS} FROM position_holders h
              WHERE h.position_id = $1
                AND ($2::timestamptz IS NULL OR (h.starts_at, h.id) < ($2, $3))
              ORDER BY h.starts_at DESC, h.id DESC
              LIMIT $4"
        ))
        .bind(position_id)
        .bind(after.map(|(at, _)| at))
        .bind(after.map(|(_, id)| id))
        .bind(limit)
        .fetch_all(self.db)
        .await?)
    }

    /// Checks that the viewer may look at `subject`'s access at `scope`:
    /// anyone for themselves (if they can see the scope), `access:explain`
    /// at the scope for others. Returns the subject's id.
    async fn may_explain(
        &self,
        viewer: &Viewer,
        subject: Option<&str>,
        scope: Scope,
    ) -> Result<String, AppError> {
        let subject = subject.unwrap_or(&viewer.user_id).to_string();
        if subject == viewer.user_id {
            self.require(
                viewer,
                WORKSPACE_VIEW,
                Scope::Workspace(scope.workspace_id()),
            )
            .await?;
            let view = self.engine.registry().view_permission(scope);
            if self.authorizer.check(viewer, view, scope).await? == Decision::DenyNotMember {
                return Err(AppError::NotFound(scope.not_found_message()));
            }
        } else {
            self.require(viewer, ACCESS_EXPLAIN, scope).await?;
        }
        Ok(subject)
    }

    /// Why `user_id` (the viewer by default) has or lacks `permission` at
    /// `scope`. Self, or `access:explain` at the scope.
    pub async fn explain_access(
        &self,
        viewer: &Viewer,
        user_id: Option<&str>,
        permission_name: &str,
        scope: Scope,
    ) -> Result<AccessExplanation, AppError> {
        self.ready().await?;
        let permission = super::catalog::find(permission_name.trim())
            .ok_or_else(|| super::errors::unknown_permission(permission_name))?
            .permission;
        let subject = self.may_explain(viewer, user_id, scope).await?;
        explain(self.engine, &subject, permission, scope).await
    }

    /// Every permission `user_id` (the viewer by default) holds at `scope`,
    /// with the grants giving each. Self, or `access:explain` at the scope.
    pub async fn effective_permissions(
        &self,
        viewer: &Viewer,
        user_id: Option<&str>,
        scope: Scope,
    ) -> Result<Vec<EffectivePermission>, AppError> {
        self.ready().await?;
        let subject = self.may_explain(viewer, user_id, scope).await?;
        let workspace_id = scope.workspace_id();
        let Some(member) = self.engine.member_stamp(workspace_id, &subject).await? else {
            return Ok(Vec::new());
        };
        let Some(resolved) = self.engine.registry().resolve(self.db, scope).await? else {
            return Ok(Vec::new());
        };
        let loaded =
            load_user_grants(self.db, self.engine.registry(), workspace_id, &subject).await?;
        let effective = effective_in_chain(&resolved.chain, &loaded.by_scope(), Some(member.role));
        let mut grants = vec![workspace_role_grant(workspace_id, &subject, member.role)];
        grants.extend(loaded.grants);
        Ok(effective
            .iter()
            .map(|permission| EffectivePermission {
                permission,
                paths: paths_for(&resolved.chain, &grants, permission)
                    .into_iter()
                    .filter(|path| !path.blocked_by_privacy)
                    .collect(),
            })
            .collect())
    }

    /// The viewer's own permission names at `scope`, for UI gating.
    /// NOT_FOUND when they cannot see the scope.
    pub async fn my_permissions(
        &self,
        viewer: &Viewer,
        scope: Scope,
    ) -> Result<Vec<&'static str>, AppError> {
        let effective = self.engine.effective_for(&viewer.user_id, scope).await?;
        let view = self.engine.registry().view_permission(scope);
        if effective.resolved.is_none() || !effective.permissions.contains(view) {
            return Err(AppError::NotFound(scope.not_found_message()));
        }
        Ok(effective.permissions.names())
    }

    /// Audit entries, newest first. Needs `audit:view`.
    pub async fn audit_log(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        filter: &AuditFilter,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<AuditRecord>, AppError> {
        self.require(viewer, AUDIT_VIEW, Scope::Workspace(workspace_id))
            .await?;
        audit::list(self.db, workspace_id, filter, after, limit).await
    }
}
