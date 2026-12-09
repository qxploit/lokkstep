//! Effective-permission resolution, as pure functions over loaded grants.
//!
//! The rule (spec 01, sections 4 and 7.4): the permissions of a user at a
//! scope are the union of every grant whose principal includes the user and
//! whose scope is the scope itself or one of its ancestors, with one
//! exception for privacy: when the chain contains a private scope, grants
//! made *above* the nearest private scope only count for permissions
//! flagged `crosses_private` (admin abilities that never reveal content).
//! The built-in workspace role counts as a grant at workspace scope. A user
//! who is not a member of the workspace has no permissions at all.
//!
//! Loading the grants (SQL) is in [`crate::rbac::grants`]; caching them is
//! in [`crate::rbac::cache`]. Keeping this part pure makes the rule easy to
//! test exhaustively.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::{
    PermissionSet, catalog,
    model::{PrincipalRef, ScopeKey},
    scopes::ChainEntry,
    system_roles,
};
use crate::permissions::{Permission, WorkspaceRole};

/// Where a grant comes from. Published in GraphQL as `AccessSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, async_graphql::Enum)]
#[graphql(name = "AccessSource")]
pub enum GrantSource {
    /// The member's built-in workspace role (`workspace_members.role`).
    WorkspaceRole,
    /// A `role_assignments` row (to the user, a group, a position or a
    /// department).
    RoleAssignment,
    /// A module membership row acting as a system role (team membership...).
    Membership,
}

/// One grant that applies to a user: a role, at a scope, through a
/// principal.
#[derive(Debug, Clone, PartialEq)]
pub struct Grant {
    pub source: GrantSource,
    /// Where the role is granted.
    pub scope: ScopeKey,
    pub resource_type: Option<String>,
    pub role_key: String,
    /// `None` for workspace roles and memberships (system roles are looked
    /// up by key when needed).
    pub role_id: Option<Uuid>,
    /// Permissions of the role (deprecated ones already left out).
    pub permissions: PermissionSet,
    /// Who the role is granted to: the user, a group, a position or a
    /// department.
    pub principal: PrincipalRef,
    /// How the user is reached from the principal, nearest first: for a
    /// grant to the department "Finance" held through the position "Clerk"
    /// in "Finance / Payables", `[position Clerk, department Payables]`.
    pub via: Vec<PrincipalRef>,
    pub assignment_id: Option<Uuid>,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Everything granted to one user in one workspace (workspace role
/// excluded: it is read fresh on every check).
#[derive(Debug, Clone, Default)]
pub struct UserGrants {
    pub grants: Vec<Grant>,
    /// The earliest moment the set changes by itself (an assignment expires,
    /// a holding starts or ends). Caches must not outlive it.
    pub valid_until: Option<DateTime<Utc>>,
}

impl UserGrants {
    /// Union of the grants' permissions per scope: the cacheable form.
    pub fn by_scope(&self) -> HashMap<ScopeKey, PermissionSet> {
        let mut by_scope: HashMap<ScopeKey, PermissionSet> = HashMap::new();
        for grant in &self.grants {
            *by_scope.entry(grant.scope).or_default() |= grant.permissions;
        }
        by_scope
    }
}

/// The grant a workspace role stands for.
pub fn workspace_role_grant(workspace_id: Uuid, user_id: &str, role: WorkspaceRole) -> Grant {
    let def = system_roles::for_workspace_role(role);
    Grant {
        source: GrantSource::WorkspaceRole,
        scope: ScopeKey::workspace(workspace_id),
        resource_type: None,
        role_key: def.key.to_string(),
        role_id: None,
        permissions: PermissionSet::from_permissions(def.permissions),
        principal: PrincipalRef::User(user_id.to_string()),
        via: Vec::new(),
        assignment_id: None,
        expires_at: None,
    }
}

/// Index of the nearest private scope in the chain (the scope itself
/// included), if any.
pub fn nearest_private(chain: &[ChainEntry]) -> Option<usize> {
    chain.iter().position(|entry| entry.is_private)
}

/// Effective permissions at `chain[0]`.
///
/// `workspace_role` is the member's built-in role, `None` when the user is
/// not a member (then nothing applies, whatever the grants say).
pub fn effective_in_chain(
    chain: &[ChainEntry],
    by_scope: &HashMap<ScopeKey, PermissionSet>,
    workspace_role: Option<WorkspaceRole>,
) -> PermissionSet {
    let Some(workspace_role) = workspace_role else {
        return PermissionSet::EMPTY;
    };
    let private_at = nearest_private(chain);
    let crossing = PermissionSet::crosses_private_mask();
    let mut result = PermissionSet::EMPTY;
    for (position, entry) in chain.iter().enumerate() {
        let mut granted = by_scope.get(&entry.key).copied().unwrap_or_default();
        if entry.key.scope_type == super::model::ScopeType::Workspace {
            granted |= PermissionSet::from_permissions(system_roles::workspace_role_permissions(
                workspace_role,
            ));
        }
        if private_at.is_some_and(|private| position > private) {
            granted = granted & crossing;
        }
        result |= granted;
    }
    result
}

/// One grant that contributes `permission` at a scope.
#[derive(Debug, Clone, PartialEq)]
pub struct AccessPath {
    pub grant: Grant,
    /// The grant exists but the privacy rule discards it here.
    pub blocked_by_privacy: bool,
}

/// Every grant in `grants` that holds `permission` at a scope of `chain`,
/// marked when privacy discards it. Grants elsewhere are ignored.
pub fn paths_for(
    chain: &[ChainEntry],
    grants: &[Grant],
    permission: Permission,
) -> Vec<AccessPath> {
    let private_at = nearest_private(chain);
    let crosses = catalog::find(permission.name()).is_some_and(|def| def.crosses_private);
    grants
        .iter()
        .filter(|grant| grant.permissions.contains(permission))
        .filter_map(|grant| {
            let position = chain.iter().position(|entry| entry.key == grant.scope)?;
            let blocked_by_privacy =
                !crosses && private_at.is_some_and(|private| position > private);
            Some(AccessPath {
                grant: grant.clone(),
                blocked_by_privacy,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rbac::{
        catalog::{access, chat, tasks, workspace},
        model::ScopeType,
    };

    fn entry(scope_type: ScopeType, id: Uuid, is_private: bool) -> ChainEntry {
        ChainEntry {
            key: ScopeKey::new(scope_type, id),
            resource_type: None,
            is_private,
        }
    }

    fn grant(scope: ScopeKey, permissions: &[Permission]) -> Grant {
        Grant {
            source: GrantSource::RoleAssignment,
            scope,
            resource_type: None,
            role_key: "custom".into(),
            role_id: Some(Uuid::now_v7()),
            permissions: PermissionSet::from_permissions(permissions),
            principal: PrincipalRef::User("u".into()),
            via: Vec::new(),
            assignment_id: Some(Uuid::now_v7()),
            expires_at: None,
        }
    }

    struct Fixture {
        workspace: Uuid,
        team: Uuid,
        project: Uuid,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                workspace: Uuid::now_v7(),
                team: Uuid::now_v7(),
                project: Uuid::now_v7(),
            }
        }

        /// project -> team -> workspace, the project private or not.
        fn chain(&self, project_private: bool) -> Vec<ChainEntry> {
            vec![
                entry(ScopeType::Project, self.project, project_private),
                entry(ScopeType::Team, self.team, false),
                entry(ScopeType::Workspace, self.workspace, false),
            ]
        }
    }

    fn by_scope(grants: &[Grant]) -> HashMap<ScopeKey, PermissionSet> {
        UserGrants {
            grants: grants.to_vec(),
            valid_until: None,
        }
        .by_scope()
    }

    #[test]
    fn grants_on_ancestors_apply_to_the_scope() {
        let f = Fixture::new();
        let grants = [
            grant(
                ScopeKey::new(ScopeType::Team, f.team),
                &[tasks::PROJECT_UPDATE],
            ),
            grant(
                ScopeKey::new(ScopeType::Project, f.project),
                &[tasks::TASK_DELETE],
            ),
        ];
        let set = effective_in_chain(
            &f.chain(false),
            &by_scope(&grants),
            Some(WorkspaceRole::Member),
        );
        assert!(set.contains(tasks::PROJECT_UPDATE), "from the team");
        assert!(set.contains(tasks::TASK_DELETE), "on the project itself");
        assert!(
            set.contains(tasks::TASK_VIEW),
            "from the member role at workspace"
        );
        assert!(!set.contains(tasks::PROJECT_DELETE));
    }

    #[test]
    fn grants_below_the_scope_do_not_apply_to_it() {
        let f = Fixture::new();
        let grants = [grant(
            ScopeKey::new(ScopeType::Project, f.project),
            &[tasks::PROJECT_DELETE],
        )];
        // Asking at team level: the project grant is not in the chain.
        let team_chain = &f.chain(false)[1..];
        let set = effective_in_chain(team_chain, &by_scope(&grants), Some(WorkspaceRole::Member));
        assert!(!set.contains(tasks::PROJECT_DELETE));
    }

    #[test]
    fn privacy_hides_grants_above_a_private_scope_except_crossing_ones() {
        let f = Fixture::new();
        let set = effective_in_chain(&f.chain(true), &HashMap::new(), Some(WorkspaceRole::Owner));
        assert!(
            !set.contains(tasks::TASK_VIEW),
            "owners do not read private projects"
        );
        assert!(!set.contains(tasks::PROJECT_VIEW));
        assert!(set.contains(tasks::PROJECT_MANAGE_ANY), "crosses private");
        assert!(set.contains(access::ACCESS_EXPLAIN), "crosses private");
        assert!(set.contains(access::AUDIT_VIEW), "crosses private");

        // A grant on the private project itself applies normally.
        let grants = [grant(
            ScopeKey::new(ScopeType::Project, f.project),
            &[tasks::TASK_VIEW],
        )];
        let set = effective_in_chain(
            &f.chain(true),
            &by_scope(&grants),
            Some(WorkspaceRole::Member),
        );
        assert!(set.contains(tasks::TASK_VIEW));
        // A team grant does not cross the private project.
        let grants = [grant(
            ScopeKey::new(ScopeType::Team, f.team),
            &[tasks::TASK_UPDATE],
        )];
        let set = effective_in_chain(
            &f.chain(true),
            &by_scope(&grants),
            Some(WorkspaceRole::Member),
        );
        assert!(!set.contains(tasks::TASK_UPDATE));
    }

    #[test]
    fn privacy_applies_from_the_nearest_private_ancestor() {
        // task (public) -> private project -> team -> workspace.
        let f = Fixture::new();
        let task = Uuid::now_v7();
        let mut chain = vec![ChainEntry {
            key: ScopeKey::new(ScopeType::Resource, task),
            resource_type: Some("task"),
            is_private: false,
        }];
        chain.extend(f.chain(true));
        let grants = [
            grant(
                ScopeKey::new(ScopeType::Project, f.project),
                &[tasks::TASK_VIEW],
            ),
            grant(
                ScopeKey::new(ScopeType::Team, f.team),
                &[tasks::TASK_UPDATE],
            ),
        ];
        let set = effective_in_chain(&chain, &by_scope(&grants), Some(WorkspaceRole::Member));
        assert!(
            set.contains(tasks::TASK_VIEW),
            "granted at the private project"
        );
        assert!(!set.contains(tasks::TASK_UPDATE), "granted above it");
    }

    #[test]
    fn workspace_roles_apply_at_workspace_scope() {
        let workspace = Uuid::now_v7();
        let chain = [entry(ScopeType::Workspace, workspace, false)];
        let admin = effective_in_chain(&chain, &HashMap::new(), Some(WorkspaceRole::Admin));
        assert!(admin.contains(access::ROLES_MANAGE));
        assert!(!admin.contains(workspace::MEMBERS_MANAGE_OWNERS));
        let member = effective_in_chain(&chain, &HashMap::new(), Some(WorkspaceRole::Member));
        assert!(member.contains(chat::CHANNEL_POST));
        assert!(!member.contains(access::ROLES_MANAGE));
    }

    #[test]
    fn non_members_have_nothing_whatever_the_grants() {
        let f = Fixture::new();
        let grants = [grant(
            ScopeKey::workspace(f.workspace),
            &[workspace::WORKSPACE_VIEW],
        )];
        let set = effective_in_chain(&f.chain(false), &by_scope(&grants), None);
        assert!(set.is_empty());
    }

    #[test]
    fn paths_list_every_contributing_grant_and_mark_privacy() {
        let f = Fixture::new();
        let grants = [
            grant(ScopeKey::new(ScopeType::Team, f.team), &[tasks::TASK_VIEW]),
            grant(
                ScopeKey::new(ScopeType::Project, f.project),
                &[tasks::TASK_VIEW],
            ),
            grant(ScopeKey::workspace(f.workspace), &[tasks::TASK_VIEW]),
            grant(
                ScopeKey::new(ScopeType::Team, Uuid::now_v7()),
                &[tasks::TASK_VIEW],
            ),
            grant(
                ScopeKey::new(ScopeType::Team, f.team),
                &[tasks::TASK_DELETE],
            ),
        ];
        let paths = paths_for(&f.chain(false), &grants, tasks::TASK_VIEW);
        assert_eq!(
            paths.len(),
            3,
            "the other team and the other permission are left out"
        );
        assert!(paths.iter().all(|p| !p.blocked_by_privacy));

        let paths = paths_for(&f.chain(true), &grants, tasks::TASK_VIEW);
        let blocked: Vec<_> = paths
            .iter()
            .map(|p| (p.grant.scope.scope_type, p.blocked_by_privacy))
            .collect();
        assert!(blocked.contains(&(ScopeType::Project, false)));
        assert!(blocked.contains(&(ScopeType::Team, true)));
        assert!(blocked.contains(&(ScopeType::Workspace, true)));

        // Crossing permissions are never blocked.
        let explain = [grant(
            ScopeKey::workspace(f.workspace),
            &[access::ACCESS_EXPLAIN],
        )];
        let paths = paths_for(&f.chain(true), &explain, access::ACCESS_EXPLAIN);
        assert_eq!(paths.len(), 1);
        assert!(!paths[0].blocked_by_privacy);
    }

    #[test]
    fn deprecated_permissions_grant_nothing() {
        let f = Fixture::new();
        let mut legacy = grant(ScopeKey::workspace(f.workspace), &[]);
        legacy.permissions = PermissionSet::from_names(["legacy:removed", "task:delete"]);
        let set = effective_in_chain(
            &f.chain(false),
            &by_scope(&[legacy]),
            Some(WorkspaceRole::Member),
        );
        assert!(set.contains(tasks::TASK_DELETE));
        assert_eq!(
            set.iter().filter(|p| p.name() == "legacy:removed").count(),
            0
        );
    }
}
