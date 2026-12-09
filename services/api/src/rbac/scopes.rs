//! How scopes nest, and which module memberships count as grants.
//!
//! The access engine knows workspaces and teams itself. Every other scope
//! type (projects, channels, tasks, saved views...) belongs to a module,
//! which registers at startup:
//! - a [`ScopeResolver`]: given an id, the chain of scopes from the scope
//!   itself up to its workspace, with privacy flags (a private project, a
//!   private channel);
//! - optionally a [`MembershipProvider`]: membership rows of the module that
//!   act as implicit system roles (a project member gets `project_member` on
//!   the project) without a `role_assignments` row;
//! - optionally a [`TeamContentCheck`]: whether a team still owns projects
//!   or channels, so a team with content cannot be deleted.
//!
//! A scope whose type has no resolver does not exist as far as access is
//! concerned: checks on it answer "not found" and grants on it fail with
//! INVALID_SCOPE.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    catalog::{access, workspace},
    model::{ScopeKey, ScopeType},
    system_roles,
};
use crate::{
    AppError,
    permissions::{Permission, Scope},
};

/// One scope in a chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainEntry {
    pub key: ScopeKey,
    /// Resource type, for resource scopes.
    pub resource_type: Option<&'static str>,
    /// Private scopes (private projects, private channels, DMs) only accept
    /// grants made at or below them, except `crosses_private` permissions.
    pub is_private: bool,
}

/// A scope with its ancestors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedScope {
    pub workspace_id: Uuid,
    /// The scope itself first, then its ancestors nearest first; the
    /// workspace is always last.
    pub chain: Vec<ChainEntry>,
}

impl ResolvedScope {
    /// The chain of a workspace: just the workspace.
    pub fn workspace(id: Uuid) -> Self {
        Self {
            workspace_id: id,
            chain: vec![ChainEntry {
                key: ScopeKey::workspace(id),
                resource_type: None,
                is_private: false,
            }],
        }
    }

    /// The scope itself.
    pub fn target(&self) -> &ChainEntry {
        &self.chain[0]
    }
}

/// Resolves the ancestors and privacy of one scope or resource type.
pub trait ScopeResolver: Send + Sync {
    /// Scope type it resolves (team, project, or resource).
    fn scope_type(&self) -> ScopeType;
    /// For [`ScopeType::Resource`]: the resource type ("channel", "task").
    /// For other scope types: the scope type's name ("team", "project").
    fn resource_type(&self) -> &'static str;
    /// Permission that lets someone see the scope at all. When a check fails
    /// and this one fails too, the answer is "not found" so outsiders cannot
    /// learn that a private scope exists.
    fn view_permission(&self) -> Permission;
    /// Full chain for `id` (see [`ResolvedScope::chain`]), or `None` when
    /// the scope does not exist or is deleted.
    fn resolve<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<ResolvedScope>, AppError>>;
    /// Display name of the scope, deleted ones included (for history).
    fn label<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>>;
}

/// An implicit system role coming from a module membership row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipGrant {
    pub scope: ScopeKey,
    pub resource_type: Option<&'static str>,
    /// Key of a system resource role (`team_member`, `project_lead`...).
    pub role_key: &'static str,
    /// What the membership is, for explanations ("team", "project").
    pub via_group_id: Option<Uuid>,
}

/// Turns a module's membership rows into implicit system roles.
pub trait MembershipProvider: Send + Sync {
    /// Short name for logs and explanations ("team", "project", "channel").
    fn name(&self) -> &'static str;
    /// Every implicit role `user_id` holds in the workspace.
    fn roles_of<'a>(
        &'a self,
        db: &'a PgPool,
        workspace_id: Uuid,
        user_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<MembershipGrant>, AppError>>;
}

/// Tells whether a team still owns content (projects, channels).
pub trait TeamContentCheck: Send + Sync {
    /// Number of live items of this module owned by the team.
    fn items_in_team<'a>(
        &'a self,
        db: &'a PgPool,
        team_id: Uuid,
    ) -> BoxFuture<'a, Result<i64, AppError>>;
}

/// Everything modules registered.
#[derive(Clone)]
pub struct ScopeRegistry {
    resolvers: Vec<Arc<dyn ScopeResolver>>,
    memberships: Vec<Arc<dyn MembershipProvider>>,
    team_content: Vec<Arc<dyn TeamContentCheck>>,
}

impl Default for ScopeRegistry {
    /// The built-in pieces: teams as scopes and team membership as roles.
    fn default() -> Self {
        Self {
            resolvers: vec![Arc::new(TeamResolver)],
            memberships: vec![Arc::new(TeamMembership)],
            team_content: Vec::new(),
        }
    }
}

impl ScopeRegistry {
    pub fn register_resolver(&mut self, resolver: Arc<dyn ScopeResolver>) {
        self.resolvers.push(resolver);
    }

    pub fn register_membership(&mut self, provider: Arc<dyn MembershipProvider>) {
        self.memberships.push(provider);
    }

    pub fn register_team_content(&mut self, check: Arc<dyn TeamContentCheck>) {
        self.team_content.push(check);
    }

    pub fn memberships(&self) -> &[Arc<dyn MembershipProvider>] {
        &self.memberships
    }

    pub fn team_content(&self) -> &[Arc<dyn TeamContentCheck>] {
        &self.team_content
    }

    /// The resolver of a scope type (and resource type for resources).
    pub fn resolver(
        &self,
        scope_type: ScopeType,
        resource_type: Option<&str>,
    ) -> Option<&dyn ScopeResolver> {
        self.resolvers
            .iter()
            .find(|r| {
                r.scope_type() == scope_type
                    && (scope_type != ScopeType::Resource
                        || Some(r.resource_type()) == resource_type)
            })
            .map(Arc::as_ref)
    }

    /// The registered resource type spelled `name`, as a `'static` string
    /// (GraphQL inputs arrive as owned strings).
    pub fn resource_type(&self, name: &str) -> Option<&'static str> {
        self.resolvers
            .iter()
            .filter(|r| r.scope_type() == ScopeType::Resource)
            .map(|r| r.resource_type())
            .find(|t| *t == name)
    }

    /// Builds a [`Scope`] from its parts. `None` when the type is unknown.
    pub fn scope_from_parts(
        &self,
        workspace_id: Uuid,
        scope_type: ScopeType,
        id: Uuid,
        resource_type: Option<&str>,
    ) -> Option<Scope> {
        Some(match scope_type {
            ScopeType::Workspace => Scope::Workspace(id),
            ScopeType::Team => Scope::Team {
                workspace_id,
                team_id: id,
            },
            ScopeType::Project => Scope::Project {
                workspace_id,
                project_id: id,
            },
            ScopeType::Resource => Scope::Resource {
                workspace_id,
                resource_type: self.resource_type(resource_type?)?,
                resource_id: id,
            },
        })
    }

    /// The permission needed to see `scope` at all.
    pub fn view_permission(&self, scope: Scope) -> Permission {
        match scope {
            Scope::Workspace(_) => workspace::WORKSPACE_VIEW,
            _ => self
                .resolver(scope.scope_type(), scope.resource_type())
                .map(|r| r.view_permission())
                .unwrap_or(workspace::WORKSPACE_VIEW),
        }
    }

    /// The chain of `scope`, or `None` when it does not exist, is deleted,
    /// has no resolver, or belongs to another workspace than claimed.
    pub async fn resolve(
        &self,
        db: &PgPool,
        scope: Scope,
    ) -> Result<Option<ResolvedScope>, AppError> {
        if let Scope::Workspace(id) = scope {
            return Ok(Some(ResolvedScope::workspace(id)));
        }
        let Some(resolver) = self.resolver(scope.scope_type(), scope.resource_type()) else {
            return Ok(None);
        };
        Ok(resolver
            .resolve(db, scope.id())
            .await?
            .filter(|resolved| resolved.workspace_id == scope.workspace_id()))
    }

    /// Display name of a scope (deleted ones included); `None` when unknown.
    pub async fn label(
        &self,
        db: &PgPool,
        key: ScopeKey,
        resource_type: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        if key.scope_type == ScopeType::Workspace {
            return Ok(
                sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
                    .bind(key.id)
                    .fetch_optional(db)
                    .await?,
            );
        }
        match self.resolver(key.scope_type, resource_type) {
            Some(resolver) => resolver.label(db, key.id).await,
            None => Ok(None),
        }
    }
}

// ------------------------------------------------------------------- teams

/// Teams are `groups` rows of kind `team`; their parent is the workspace.
struct TeamResolver;

impl ScopeResolver for TeamResolver {
    fn scope_type(&self) -> ScopeType {
        ScopeType::Team
    }

    fn resource_type(&self) -> &'static str {
        "team"
    }

    fn view_permission(&self) -> Permission {
        // Teams are never private: whoever sees the workspace sees its teams.
        access::GROUPS_VIEW
    }

    fn resolve<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<ResolvedScope>, AppError>> {
        Box::pin(async move {
            let workspace_id: Option<Uuid> = sqlx::query_scalar(
                "SELECT workspace_id FROM groups
                  WHERE id = $1 AND kind = 'team' AND deleted_at IS NULL",
            )
            .bind(id)
            .fetch_optional(db)
            .await?;
            Ok(workspace_id.map(|workspace_id| ResolvedScope {
                workspace_id,
                chain: vec![
                    ChainEntry {
                        key: ScopeKey::new(ScopeType::Team, id),
                        resource_type: None,
                        is_private: false,
                    },
                    ChainEntry {
                        key: ScopeKey::workspace(workspace_id),
                        resource_type: None,
                        is_private: false,
                    },
                ],
            }))
        })
    }

    fn label<'a>(
        &'a self,
        db: &'a PgPool,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async move {
            Ok(sqlx::query_scalar("SELECT name FROM groups WHERE id = $1")
                .bind(id)
                .fetch_optional(db)
                .await?)
        })
    }
}

/// Team membership counts as `team_member` on the team, plus `team_lead`
/// for leads.
struct TeamMembership;

impl MembershipProvider for TeamMembership {
    fn name(&self) -> &'static str {
        "team"
    }

    fn roles_of<'a>(
        &'a self,
        db: &'a PgPool,
        workspace_id: Uuid,
        user_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<MembershipGrant>, AppError>> {
        Box::pin(async move {
            let rows: Vec<(Uuid, bool)> = sqlx::query_as(
                "SELECT gm.group_id, gm.is_lead
                   FROM group_members gm
                   JOIN groups g ON g.id = gm.group_id
                  WHERE gm.workspace_id = $1 AND gm.user_id = $2
                    AND g.kind = 'team' AND g.deleted_at IS NULL",
            )
            .bind(workspace_id)
            .bind(user_id)
            .fetch_all(db)
            .await?;
            let mut grants = Vec::new();
            for (team_id, is_lead) in rows {
                let grant = |role_key| MembershipGrant {
                    scope: ScopeKey::new(ScopeType::Team, team_id),
                    resource_type: None,
                    role_key,
                    via_group_id: Some(team_id),
                };
                grants.push(grant(system_roles::TEAM_MEMBER.key));
                if is_lead {
                    grants.push(grant(system_roles::TEAM_LEAD.key));
                }
            }
            Ok(grants)
        })
    }
}
