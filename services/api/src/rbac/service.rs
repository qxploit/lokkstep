//! [`AccessService`]: the use cases of the access module (roles,
//! assignments, groups, organisation, explanations, audit). The use cases
//! themselves live in the sibling files (`roles.rs`, `assignments.rs`,
//! `groups.rs`, `org.rs`, `queries.rs`); this file holds what they share.
//!
//! Every write follows the same steps:
//! 1. validate the input;
//! 2. open a transaction that locks the workspace row ([`AccessService::begin`]),
//!    so access changes of one workspace run one after another (no lost
//!    update between two admins, no race in the escalation rule);
//! 3. check permissions through the authorizer (it reads committed data);
//! 4. write the change, its audit entries and its domain events in the same
//!    transaction, collecting cache invalidations in a [`ChangeSet`];
//! 5. move the cache epochs and commit ([`AccessService::commit`]), then
//!    drop local cache entries and publish the events.

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{
    PermissionSet, RbacAuthorizer, catalog, errors,
    events::ChangeSet,
    model::{ScopeKey, ScopeType},
};
use crate::{
    AppError, AppState,
    auth::Viewer,
    events::EventBroker,
    permissions::{Authorizer, Permission, Scope, WorkspaceRole, require},
};

/// Everything the access use cases need, borrowed from the app state.
pub struct AccessService<'a> {
    pub db: &'a PgPool,
    pub events: &'a EventBroker,
    pub authorizer: &'a dyn Authorizer,
    pub engine: &'a RbacAuthorizer,
}

impl<'a> AccessService<'a> {
    /// Binds the service to the state. UNAVAILABLE without a database or
    /// without the RBAC engine.
    pub fn from_state(state: &'a AppState) -> Result<Self, AppError> {
        let engine = state.authorizer.rbac().ok_or_else(|| {
            AppError::Unavailable("Access control is not enabled on this server.".into())
        })?;
        let db = state
            .db
            .as_ref()
            .ok_or_else(|| AppError::Unavailable("The database is not configured.".into()))?;
        Ok(Self {
            db,
            events: &state.events,
            authorizer: state.authorizer.as_ref(),
            engine,
        })
    }

    /// Makes sure the catalog and system roles are in Postgres (once per
    /// process; free afterwards).
    pub async fn ready(&self) -> Result<(), AppError> {
        self.engine.ensure_catalog_synced().await
    }

    /// Checks one permission and turns a denial into NOT_FOUND / FORBIDDEN.
    pub async fn require(
        &self,
        viewer: &Viewer,
        permission: Permission,
        scope: Scope,
    ) -> Result<(), AppError> {
        require(self.authorizer, viewer, permission, scope).await
    }

    /// Opens a transaction and locks the workspace row for its duration.
    /// NOT_FOUND when the workspace does not exist.
    pub async fn begin(&self, workspace_id: Uuid) -> Result<Transaction<'a, Postgres>, AppError> {
        let mut tx = self.db.begin().await?;
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM workspaces WHERE id = $1 FOR UPDATE")
                .bind(workspace_id)
                .fetch_optional(&mut *tx)
                .await?;
        if found.is_none() {
            return Err(AppError::NotFound("Workspace not found.".into()));
        }
        Ok(tx)
    }

    /// Moves the epochs, commits, then invalidates and publishes.
    pub async fn commit(
        &self,
        mut tx: Transaction<'a, Postgres>,
        changes: ChangeSet,
    ) -> Result<(), AppError> {
        changes.bump_epochs(&mut tx).await?;
        tx.commit().await?;
        changes.publish(Some(self.engine), self.events).await;
        Ok(())
    }

    /// The viewer's workspace role, `None` for non-members.
    pub async fn workspace_role(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<Option<WorkspaceRole>, AppError> {
        Ok(self
            .engine
            .member_stamp(workspace_id, &viewer.user_id)
            .await?
            .map(|member| member.role))
    }

    /// No escalation: the viewer must hold every permission of `wanted` at
    /// `scope`. ESCALATION_DENIED lists the ones missing.
    pub async fn ensure_holds(
        &self,
        viewer: &Viewer,
        scope: Scope,
        wanted: PermissionSet,
    ) -> Result<(), AppError> {
        let held = self
            .engine
            .effective_for(&viewer.user_id, scope)
            .await?
            .permissions;
        let missing = wanted & !held;
        if missing.is_empty() {
            Ok(())
        } else {
            Err(errors::escalation_denied(&missing.names()))
        }
    }

    /// Builds and validates a scope inside `workspace_id`: it must exist and
    /// belong to the workspace (INVALID_SCOPE otherwise).
    pub async fn valid_scope(
        &self,
        workspace_id: Uuid,
        scope_type: ScopeType,
        id: Uuid,
        resource_type: Option<&str>,
    ) -> Result<Scope, AppError> {
        if scope_type == ScopeType::Workspace && id != workspace_id {
            return Err(errors::invalid_scope());
        }
        let scope = self
            .engine
            .registry()
            .scope_from_parts(workspace_id, scope_type, id, resource_type)
            .ok_or_else(errors::invalid_scope)?;
        match self.engine.registry().resolve(self.db, scope).await? {
            Some(_) => Ok(scope),
            None => Err(errors::invalid_scope()),
        }
    }

    /// A [`Scope`] from a stored key (assignments, audit entries).
    pub fn scope_of(
        &self,
        workspace_id: Uuid,
        key: ScopeKey,
        resource_type: Option<&str>,
    ) -> Option<Scope> {
        self.engine
            .registry()
            .scope_from_parts(workspace_id, key.scope_type, key.id, resource_type)
    }
}

/// Parses an id received from a client. A malformed id cannot name an
/// existing record, so it reads as NOT_FOUND with `what` ("Role").
pub fn parse_id(raw: &str, what: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw.trim()).map_err(|_| AppError::NotFound(format!("{what} not found.")))
}

/// Resolves permission names to the catalog, refusing unknown and
/// deprecated ones (UNKNOWN_PERMISSION). Duplicates are folded.
pub fn catalog_permissions(names: &[String]) -> Result<PermissionSet, AppError> {
    let mut set = PermissionSet::EMPTY;
    for name in names {
        let def = catalog::find(name.trim()).ok_or_else(|| errors::unknown_permission(name))?;
        set.insert(def.permission);
    }
    Ok(set)
}

/// Trims a display name and checks its length and characters.
pub fn clean_name(
    raw: &str,
    max_chars: usize,
    code: &'static str,
    what: &str,
) -> Result<String, AppError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(errors::invalid_input(
            code,
            format!("The {what} cannot be empty."),
        ));
    }
    if name.chars().count() > max_chars {
        return Err(errors::invalid_input(
            code,
            format!("The {what} can have at most {max_chars} characters."),
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(errors::invalid_input(
            code,
            format!("The {what} cannot contain control characters."),
        ));
    }
    Ok(name.to_string())
}

/// Trims an optional description and checks its length.
pub fn clean_description(raw: Option<&str>, max_chars: usize) -> Result<String, AppError> {
    let text = raw.unwrap_or_default().trim();
    if text.chars().count() > max_chars {
        return Err(errors::invalid_input(
            "INVALID_DESCRIPTION",
            format!("The description can have at most {max_chars} characters."),
        ));
    }
    Ok(text.to_string())
}

/// Checks an `expectedVersion` against the stored version.
pub fn check_version(expected: Option<i32>, current: i32) -> Result<(), AppError> {
    match expected {
        Some(expected) if expected != current => Err(errors::version_conflict()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(
            clean_name("  Sales ", 80, "INVALID_NAME", "name").unwrap(),
            "Sales"
        );
        for bad in ["", "  ", "a\tb"] {
            assert_eq!(
                clean_name(bad, 80, "INVALID_NAME", "name")
                    .unwrap_err()
                    .code(),
                "INVALID_NAME"
            );
        }
        assert!(clean_name(&"é".repeat(80), 80, "INVALID_NAME", "name").is_ok());
        assert!(clean_name(&"é".repeat(81), 80, "INVALID_NAME", "name").is_err());
    }

    #[test]
    fn permissions_must_be_cataloged() {
        let set = catalog_permissions(&["task:view".into(), "task:view".into()]).unwrap();
        assert_eq!(set.len(), 1);
        assert_eq!(
            catalog_permissions(&["task:fly".into()])
                .unwrap_err()
                .code(),
            "UNKNOWN_PERMISSION"
        );
    }

    #[test]
    fn stale_versions_conflict() {
        assert!(check_version(None, 3).is_ok());
        assert!(check_version(Some(3), 3).is_ok());
        assert_eq!(
            check_version(Some(2), 3).unwrap_err().code(),
            "VERSION_CONFLICT"
        );
    }

    #[test]
    fn malformed_ids_read_as_not_found() {
        let error = parse_id("nope", "Role").unwrap_err();
        assert_eq!(error.code(), "NOT_FOUND");
        assert_eq!(error.public_message(), "Role not found.");
    }
}
