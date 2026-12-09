//! "Why does X have (or not have) permission P on scope S?"
//!
//! Re-runs the resolution **without caches** for the subject and keeps every
//! grant that holds P anywhere in S's chain, with the principal it was given
//! to, the way the subject is reached from it (position, departments, team)
//! and whether the privacy rule discards it. Also lists the roles that would
//! grant P at S and the people who could grant them (whom to ask).

use std::collections::BTreeSet;

use uuid::Uuid;

use super::{
    RbacAuthorizer,
    catalog::access::ROLES_ASSIGN,
    events::{Affects, users_behind},
    grants::load_user_grants,
    model::{RoleRecord, ScopeType},
    repo,
    resolve::{AccessPath, effective_in_chain, paths_for, workspace_role_grant},
    scopes::ChainEntry,
    system_roles,
};
use crate::{
    AppError,
    permissions::{Decision, Permission, Scope},
};

/// The four principal columns of a `role_assignments` row (user, group,
/// position, department); exactly one is set.
type PrincipalColumns = (Option<String>, Option<Uuid>, Option<Uuid>, Option<Uuid>);

/// How many people `canGrant` lists at most.
const MAX_GRANTERS: usize = 20;

/// The outcome for the subject. Published in GraphQL as `AccessDecision`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, async_graphql::Enum)]
pub enum AccessDecision {
    Allowed,
    /// The subject sees the scope but lacks the permission (FORBIDDEN).
    MissingPermission,
    /// The subject cannot see the scope at all (NOT_FOUND).
    NoVisibility,
}

/// A full explanation.
#[derive(Debug, Clone)]
pub struct AccessExplanation {
    pub user_id: String,
    pub workspace_id: Uuid,
    pub permission: Permission,
    pub scope: Scope,
    pub decision: AccessDecision,
    /// The scope and its ancestors with privacy flags (empty when the scope
    /// does not exist).
    pub chain: Vec<ChainEntry>,
    /// Every grant holding the permission in the chain, privacy-blocked
    /// ones included and marked.
    pub paths: Vec<AccessPath>,
    /// Roles usable in the workspace that contain the permission and can be
    /// granted at this scope.
    pub candidate_roles: Vec<RoleRecord>,
    /// People who may grant roles at this scope.
    pub can_grant_user_ids: Vec<String>,
}

impl AccessExplanation {
    pub fn allowed(&self) -> bool {
        self.decision == AccessDecision::Allowed
    }
}

/// Builds the explanation (see the module docs). Who may ask is checked by
/// the caller.
pub async fn explain(
    engine: &RbacAuthorizer,
    subject_user_id: &str,
    permission: Permission,
    scope: Scope,
) -> Result<AccessExplanation, AppError> {
    let db = engine.db()?;
    let workspace_id = scope.workspace_id();
    let member = engine.member_stamp(workspace_id, subject_user_id).await?;
    let resolved = engine.registry().resolve(db, scope).await?;
    let mut explanation = AccessExplanation {
        user_id: subject_user_id.to_string(),
        workspace_id,
        permission,
        scope,
        decision: AccessDecision::NoVisibility,
        chain: resolved
            .as_ref()
            .map(|r| r.chain.clone())
            .unwrap_or_default(),
        paths: Vec::new(),
        candidate_roles: Vec::new(),
        can_grant_user_ids: Vec::new(),
    };
    let Some(resolved) = resolved else {
        return Ok(explanation);
    };
    explanation.candidate_roles = candidate_roles(engine, workspace_id, permission, scope).await?;
    explanation.can_grant_user_ids = granters(engine, workspace_id, scope).await?;
    let Some(member) = member else {
        return Ok(explanation);
    };

    let loaded = load_user_grants(db, engine.registry(), workspace_id, subject_user_id).await?;
    let effective = effective_in_chain(&resolved.chain, &loaded.by_scope(), Some(member.role));
    let mut grants = vec![workspace_role_grant(
        workspace_id,
        subject_user_id,
        member.role,
    )];
    grants.extend(loaded.grants);
    explanation.paths = paths_for(&resolved.chain, &grants, permission);
    explanation.decision = if effective.contains(permission) {
        AccessDecision::Allowed
    } else if effective.contains(engine.registry().view_permission(scope)) {
        AccessDecision::MissingPermission
    } else {
        AccessDecision::NoVisibility
    };
    Ok(explanation)
}

/// Roles (system resource roles and custom roles) that hold `permission`
/// and may be granted at `scope`. Workspace roles are left out: they are
/// changed with `updateMemberRole`, not granted.
async fn candidate_roles(
    engine: &RbacAuthorizer,
    workspace_id: Uuid,
    permission: Permission,
    scope: Scope,
) -> Result<Vec<RoleRecord>, AppError> {
    let roles = repo::list_roles(engine.db()?, workspace_id, true).await?;
    Ok(roles
        .into_iter()
        .filter(|role| role.permissions.iter().any(|p| p == permission.name()))
        .filter(|role| role.assignable_scope_types.contains(&scope.scope_type()))
        .filter(|role| {
            scope.scope_type() != ScopeType::Resource
                || role.resource_type.as_deref() == scope.resource_type()
        })
        .filter(|role| {
            !(role.is_system
                && system_roles::find(&role.key).is_some_and(|d| d.is_workspace_role()))
        })
        .collect())
}

/// People who hold `roles:assign` at `scope`: owners and admins, plus
/// everyone reached by a live assignment of a role holding it, plus team
/// leads; each candidate is then checked by the engine.
async fn granters(
    engine: &RbacAuthorizer,
    workspace_id: Uuid,
    scope: Scope,
) -> Result<Vec<String>, AppError> {
    let db = engine.db()?;
    let mut candidates: BTreeSet<String> = sqlx::query_scalar(
        "SELECT user_id FROM workspace_members
          WHERE workspace_id = $1 AND role IN ('owner', 'admin')
          ORDER BY role, joined_at LIMIT 200",
    )
    .bind(workspace_id)
    .fetch_all(db)
    .await?
    .into_iter()
    .collect();
    let leads: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT gm.user_id FROM group_members gm
           JOIN groups g ON g.id = gm.group_id AND g.deleted_at IS NULL
          WHERE gm.workspace_id = $1 AND gm.is_lead AND g.kind = 'team' LIMIT 200",
    )
    .bind(workspace_id)
    .fetch_all(db)
    .await?;
    candidates.extend(leads);
    let principals: Vec<PrincipalColumns> = sqlx::query_as(
        "SELECT ra.principal_user_id, ra.principal_group_id, ra.principal_position_id,
                ra.principal_department_id
           FROM role_assignments ra
           JOIN role_permissions rp ON rp.role_id = ra.role_id AND rp.permission_name = $2
          WHERE ra.workspace_id = $1 AND ra.revoked_at IS NULL
            AND (ra.expires_at IS NULL OR ra.expires_at > now())
          LIMIT 200",
    )
    .bind(workspace_id)
    .bind(ROLES_ASSIGN.name())
    .fetch_all(db)
    .await?;
    let mut connection = db.acquire().await?;
    for (user, group, position, department) in principals {
        let Some(principal) =
            super::model::PrincipalRef::from_columns(user, group, position, department)
        else {
            continue;
        };
        if let Affects::Users(users) =
            users_behind(&mut connection, workspace_id, &principal).await?
        {
            candidates.extend(users.into_iter().take(200));
        }
    }
    drop(connection);

    let mut granters = Vec::new();
    for user_id in candidates {
        if engine.decide(&user_id, ROLES_ASSIGN, scope).await? == Decision::Allow {
            granters.push(user_id);
            if granters.len() == MAX_GRANTERS {
                break;
            }
        }
    }
    Ok(granters)
}
