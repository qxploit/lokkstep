//! [`RbacAuthorizer`]: the [`Authorizer`] backed by roles, assignments,
//! groups and the organisation.
//!
//! A check (`may user U use permission P on scope S?`):
//! 1. one primary-key lookup reads U's workspace role and the two cache
//!    epochs (not a member: "no visibility");
//! 2. the scope's chain is resolved through the [`ScopeRegistry`] (missing
//!    or foreign scope: "no visibility");
//! 3. U's grants come from the in-process cache when its stamp matches the
//!    epochs, otherwise from Postgres ([`super::grants`]);
//! 4. [`effective_in_chain`] applies the union and privacy rules;
//! 5. when P is missing, the scope's view permission decides between
//!    FORBIDDEN (U can see the scope) and NOT_FOUND (U cannot, so U must not
//!    learn it exists).

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use chrono::{DateTime, Utc};
use futures_util::future::BoxFuture;
use sqlx::PgPool;
use tokio::sync::{OnceCell, broadcast::error::RecvError};
use uuid::Uuid;

use super::{
    PermissionSet,
    cache::{GrantsCache, MAX_AGE, ScopeGrants, Stamp},
    grants::load_user_grants,
    model::{ScopeKey, ScopeType},
    resolve::effective_in_chain,
    scopes::{ResolvedScope, ScopeRegistry},
};
use crate::{
    AppError,
    auth::Viewer,
    events::{DomainEvent, EventBroker},
    permissions::{Authorizer, Decision, Permission, Scope, WorkspaceRole},
};

/// What a list query may show (see [`Authorizer::visible`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Visibility {
    /// Every non-private container of the type, plus these (private ones
    /// granted directly).
    AllPublicPlus(Vec<Uuid>),
    /// Only these ids: containers granted directly (private or not), and
    /// teams where the permission is granted, whose **non-private**
    /// containers are visible. Ids are UUID v7 and never collide, so a
    /// module can filter with `id = ANY($1) OR team_id = ANY($1)`.
    Only(Vec<Uuid>),
    /// Nothing (not a member of the workspace).
    None,
}

/// Container type a list query asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeTypeOrResource {
    Team,
    Project,
    Resource(&'static str),
}

impl ScopeTypeOrResource {
    pub fn scope_type(self) -> ScopeType {
        match self {
            Self::Team => ScopeType::Team,
            Self::Project => ScopeType::Project,
            Self::Resource(_) => ScopeType::Resource,
        }
    }
}

/// A user's position at a scope, as resolved by the engine.
#[derive(Debug, Clone)]
pub struct Effective {
    /// Workspace role, `None` when the user is not a member.
    pub role: Option<WorkspaceRole>,
    /// The scope's chain, `None` when it does not exist (for this user).
    pub resolved: Option<ResolvedScope>,
    pub permissions: PermissionSet,
}

/// The workspace role and cache stamp of one member.
#[derive(Debug, Clone, Copy)]
pub struct MemberStamp {
    pub role: WorkspaceRole,
    pub stamp: Stamp,
    /// The database's clock at the moment of the lookup.
    pub db_now: DateTime<Utc>,
}

/// The RBAC authorization engine. Create one per process and share it.
pub struct RbacAuthorizer {
    db: Option<PgPool>,
    registry: ScopeRegistry,
    cache: GrantsCache,
    catalog_synced: OnceCell<()>,
}

impl RbacAuthorizer {
    /// Engine with the built-in scopes (workspaces and teams).
    pub fn new(db: Option<PgPool>) -> Self {
        Self::with_registry(db, ScopeRegistry::default())
    }

    /// Engine with modules' resolvers and membership providers registered.
    pub fn with_registry(db: Option<PgPool>, registry: ScopeRegistry) -> Self {
        Self {
            db,
            registry,
            cache: GrantsCache::default(),
            catalog_synced: OnceCell::new(),
        }
    }

    pub fn registry(&self) -> &ScopeRegistry {
        &self.registry
    }

    /// The pool, or UNAVAILABLE when the server runs without a database.
    pub fn db(&self) -> Result<&PgPool, AppError> {
        self.db
            .as_ref()
            .ok_or_else(|| AppError::Unavailable("The database is not configured.".into()))
    }

    /// Writes the permission catalog and the system roles to Postgres once
    /// per process (startup calls it; the access services call it again in
    /// case startup skipped it, which is then free).
    pub async fn ensure_catalog_synced(&self) -> Result<(), AppError> {
        let db = self.db()?;
        self.catalog_synced
            .get_or_try_init(|| async { super::sync::sync_catalog(db).await })
            .await?;
        Ok(())
    }

    /// Listens to the event bus and drops cache entries touched by access
    /// events. Does nothing outside a Tokio runtime. The task stops when the
    /// broker or this engine is gone.
    pub fn spawn_cache_listener(self: &Arc<Self>, events: &EventBroker) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let engine: Weak<Self> = Arc::downgrade(self);
        let mut receiver = events.subscribe();
        runtime.spawn(async move {
            loop {
                let received = receiver.recv().await;
                let Some(engine) = engine.upgrade() else {
                    break;
                };
                match received {
                    Ok(event) => engine.apply_event(&event),
                    // Missed events: nothing is known about what changed.
                    Err(RecvError::Lagged(_)) => engine.cache.clear(),
                    Err(RecvError::Closed) => break,
                }
            }
        });
    }

    /// Drops the cache entries an event may have made stale.
    pub fn apply_event(&self, event: &DomainEvent) {
        let Some(workspace_id) = event.workspace_id else {
            return;
        };
        if event.kind.starts_with("authz.") {
            if event.payload["workspaceWide"].as_bool() == Some(true) {
                self.cache.forget_workspace(workspace_id);
            }
            for user in event.payload["affectedUserIds"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if let Some(user_id) = user.as_str() {
                    self.cache.forget_user(workspace_id, user_id);
                }
            }
        } else if event.kind.starts_with("member.")
            && let Some(user_id) = event.payload["userId"].as_str()
        {
            self.cache.forget_user(workspace_id, user_id);
        }
    }

    /// Drops cache entries right after a local commit (other instances get
    /// the same through the event bus).
    pub fn forget(&self, workspace_id: Uuid, user_ids: &[String], workspace_wide: bool) {
        if workspace_wide {
            self.cache.forget_workspace(workspace_id);
        }
        for user_id in user_ids {
            self.cache.forget_user(workspace_id, user_id);
        }
    }

    /// Number of cached users (for tests and metrics).
    pub fn cached_entries(&self) -> usize {
        self.cache.len()
    }

    /// Workspace role and cache stamp of a member; `None` for non-members.
    pub async fn member_stamp(
        &self,
        workspace_id: Uuid,
        user_id: &str,
    ) -> Result<Option<MemberStamp>, AppError> {
        let row: Option<(WorkspaceRole, i64, i64, DateTime<Utc>)> = sqlx::query_as(
            "SELECT m.role, w.authz_epoch, m.authz_epoch, now()
               FROM workspace_members m
               JOIN workspaces w ON w.id = m.workspace_id
              WHERE m.workspace_id = $1 AND m.user_id = $2",
        )
        .bind(workspace_id)
        .bind(user_id)
        .fetch_optional(self.db()?)
        .await?;
        Ok(row.map(
            |(role, workspace_epoch, member_epoch, db_now)| MemberStamp {
                role,
                stamp: Stamp {
                    workspace_epoch,
                    member_epoch,
                },
                db_now,
            },
        ))
    }

    /// Permissions granted per scope to a member, cached.
    pub async fn scope_grants(
        &self,
        workspace_id: Uuid,
        user_id: &str,
        member: MemberStamp,
    ) -> Result<ScopeGrants, AppError> {
        if let Some(grants) = self.cache.get(workspace_id, user_id, member.stamp) {
            return Ok(grants);
        }
        let loaded = load_user_grants(self.db()?, &self.registry, workspace_id, user_id).await?;
        let grants: ScopeGrants = Arc::new(loaded.by_scope());
        let ttl = match loaded.valid_until {
            Some(until) => (until - member.db_now).to_std().unwrap_or(Duration::ZERO),
            None => MAX_AGE,
        };
        self.cache
            .put(workspace_id, user_id, member.stamp, ttl, grants.clone());
        Ok(grants)
    }

    /// Effective permissions of `user_id` at `scope`.
    pub async fn effective_for(&self, user_id: &str, scope: Scope) -> Result<Effective, AppError> {
        let workspace_id = scope.workspace_id();
        let Some(member) = self.member_stamp(workspace_id, user_id).await? else {
            return Ok(Effective {
                role: None,
                resolved: None,
                permissions: PermissionSet::EMPTY,
            });
        };
        let Some(resolved) = self.registry.resolve(self.db()?, scope).await? else {
            return Ok(Effective {
                role: Some(member.role),
                resolved: None,
                permissions: PermissionSet::EMPTY,
            });
        };
        let grants = self.scope_grants(workspace_id, user_id, member).await?;
        let permissions = effective_in_chain(&resolved.chain, &grants, Some(member.role));
        Ok(Effective {
            role: Some(member.role),
            resolved: Some(resolved),
            permissions,
        })
    }

    /// The decision for `user_id` (see the module docs for the steps).
    pub async fn decide(
        &self,
        user_id: &str,
        permission: Permission,
        scope: Scope,
    ) -> Result<Decision, AppError> {
        let effective = self.effective_for(user_id, scope).await?;
        Ok(if effective.permissions.contains(permission) {
            Decision::Allow
        } else if effective.resolved.is_some()
            && effective
                .permissions
                .contains(self.registry.view_permission(scope))
        {
            Decision::DenyMissingPermission(permission)
        } else {
            Decision::DenyNotMember
        })
    }

    async fn visible_for(
        &self,
        user_id: &str,
        workspace_id: Uuid,
        permission: Permission,
        target: ScopeTypeOrResource,
    ) -> Result<Visibility, AppError> {
        let Some(member) = self.member_stamp(workspace_id, user_id).await? else {
            return Ok(Visibility::None);
        };
        let grants = self.scope_grants(workspace_id, user_id, member).await?;
        let workspace_chain = ResolvedScope::workspace(workspace_id).chain;
        let at_workspace = effective_in_chain(&workspace_chain, &grants, Some(member.role));
        let direct: Vec<Uuid> = grants
            .iter()
            .filter(|(key, set)| key.scope_type == target.scope_type() && set.contains(permission))
            .map(|(key, _)| key.id)
            .collect();
        if at_workspace.contains(permission) {
            return Ok(Visibility::AllPublicPlus(direct));
        }
        let mut ids = direct;
        if target != ScopeTypeOrResource::Team {
            ids.extend(
                grants
                    .iter()
                    .filter(|(key, set)| {
                        key.scope_type == ScopeType::Team && set.contains(permission)
                    })
                    .map(|(key, _)| key.id),
            );
        }
        ids.sort();
        ids.dedup();
        Ok(Visibility::Only(ids))
    }

    /// The cached grants' scope keys for a member (used by explanations to
    /// list where else a role is held).
    pub async fn granted_scopes(
        &self,
        workspace_id: Uuid,
        user_id: &str,
    ) -> Result<Vec<ScopeKey>, AppError> {
        let Some(member) = self.member_stamp(workspace_id, user_id).await? else {
            return Ok(Vec::new());
        };
        Ok(self
            .scope_grants(workspace_id, user_id, member)
            .await?
            .keys()
            .copied()
            .collect())
    }
}

impl Authorizer for RbacAuthorizer {
    fn check<'a>(
        &'a self,
        viewer: &'a Viewer,
        permission: Permission,
        scope: Scope,
    ) -> BoxFuture<'a, Result<Decision, AppError>> {
        Box::pin(self.decide(&viewer.user_id, permission, scope))
    }

    fn effective<'a>(
        &'a self,
        viewer: &'a Viewer,
        scope: Scope,
    ) -> BoxFuture<'a, Result<PermissionSet, AppError>> {
        Box::pin(async move {
            Ok(self
                .effective_for(&viewer.user_id, scope)
                .await?
                .permissions)
        })
    }

    fn visible<'a>(
        &'a self,
        viewer: &'a Viewer,
        workspace_id: Uuid,
        permission: Permission,
        scope_type: ScopeTypeOrResource,
    ) -> BoxFuture<'a, Result<Visibility, AppError>> {
        Box::pin(self.visible_for(&viewer.user_id, workspace_id, permission, scope_type))
    }

    fn explain<'a>(
        &'a self,
        subject_user_id: &'a str,
        permission: Permission,
        scope: Scope,
    ) -> BoxFuture<'a, Result<super::AccessExplanation, AppError>> {
        Box::pin(super::explain::explain(
            self,
            subject_user_id,
            permission,
            scope,
        ))
    }

    fn rbac(&self) -> Option<&RbacAuthorizer> {
        Some(self)
    }
}
