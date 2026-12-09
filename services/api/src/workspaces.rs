//! Workspaces and their members: storage and the use cases behind the
//! GraphQL API.
//!
//! Every mutation follows the same steps:
//! 1. validate the input;
//! 2. open a transaction and lock the workspace row (`FOR UPDATE`), so all
//!    membership changes of one workspace run one after another. That makes
//!    the "keep at least one owner" rule race-free: two owners demoting each
//!    other at the same moment cannot both succeed;
//! 3. ask the [`Authorizer`] (it reads committed membership, which cannot
//!    change while we hold the lock);
//! 4. write the change and its domain event in the same transaction;
//! 5. commit, then publish the event for real-time subscribers.

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{Acquire, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    AppError,
    auth::Viewer,
    events::{EventBroker, EventKind, record},
    permissions::{
        Authorizer, Permission, Scope, WorkspaceRole, ensure_an_owner_remains,
        permissions_for_removal, permissions_for_role_change, require,
    },
};

/// Longest workspace name, in characters (also enforced by a CHECK).
pub const MAX_NAME_CHARS: usize = 80;
/// Longest slug base before the random suffix.
const MAX_SLUG_BASE_CHARS: usize = 40;
/// Tries before giving up on finding a free slug (collisions are very rare:
/// the suffix has 16.7 million values).
const SLUG_ATTEMPTS: usize = 5;

/// A row of `workspaces`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct WorkspaceRecord {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

/// A workspace seen from one member: the workspace plus their role.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct MembershipRecord {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub role: WorkspaceRole,
}

/// A member of a workspace with their user details.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct MemberRecord {
    pub user_id: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub role: WorkspaceRole,
    pub joined_at: DateTime<Utc>,
}

/// Everything the use cases need, borrowed from the app state.
pub struct WorkspaceService<'a> {
    pub db: &'a PgPool,
    pub events: &'a EventBroker,
    pub authorizer: &'a dyn Authorizer,
}

// ---------------------------------------------------------------- validation

/// Trims and checks a workspace name: 1 to 80 characters, no control
/// characters (newlines, tabs...).
pub fn validate_workspace_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim();
    let invalid = |message: &str| AppError::Validation {
        code: "INVALID_WORKSPACE_NAME",
        message: message.to_string(),
    };
    if name.is_empty() {
        return Err(invalid("The workspace name cannot be empty."));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(invalid(&format!(
            "The workspace name can have at most {MAX_NAME_CHARS} characters."
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(invalid(
            "The workspace name cannot contain control characters.",
        ));
    }
    Ok(name.to_string())
}

/// Parses a GraphQL `ID` as a workspace UUID. A malformed id cannot name an
/// existing workspace, so it is reported exactly like a missing one.
pub fn parse_workspace_id(raw: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw.trim()).map_err(|_| AppError::NotFound("Workspace not found.".into()))
}

/// Cuts `text` to at most `max` characters (never inside a character).
pub fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// URL-safe base of a slug: lowercase ASCII letters and digits separated by
/// single dashes, e.g. "Ada's Team!" -> "ada-s-team". Falls back to
/// "workspace" when nothing usable remains (e.g. a name in another script).
pub fn slug_base(name: &str) -> String {
    let mut slug = String::new();
    for character in name.chars().flat_map(char::to_lowercase) {
        if character.is_ascii_alphanumeric() {
            slug.push(character);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = truncate_chars(&slug, MAX_SLUG_BASE_CHARS);
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "workspace".into()
    } else {
        slug.to_string()
    }
}

/// Slug with a random 6-hex-digit suffix: slugs are unique across Lokkstep
/// and appear in URLs, so two "Marketing" workspaces must still differ.
fn random_slug(name: &str) -> String {
    let random = Uuid::new_v4().simple().to_string();
    format!("{}-{}", slug_base(name), &random[..6])
}

// ------------------------------------------------------------------- storage

/// Inserts a workspace and its creator as owner, inside `tx`. Retries with a
/// new slug suffix on the (rare) unique collision, using savepoints so the
/// failed insert does not abort the caller's transaction.
pub async fn insert_workspace(
    tx: &mut Transaction<'_, Postgres>,
    name: &str,
    owner_id: &str,
) -> Result<WorkspaceRecord, AppError> {
    for _ in 0..SLUG_ATTEMPTS {
        let mut attempt = tx.begin().await?;
        let inserted = sqlx::query_as::<_, WorkspaceRecord>(
            "INSERT INTO workspaces (id, name, slug, created_by)
             VALUES ($1, $2, $3, $4)
             RETURNING id, name, slug, created_by, created_at",
        )
        .bind(Uuid::now_v7())
        .bind(name)
        .bind(random_slug(name))
        .bind(owner_id)
        .fetch_one(&mut *attempt)
        .await;
        match inserted {
            Ok(workspace) => {
                sqlx::query(
                    "INSERT INTO workspace_members (workspace_id, user_id, role)
                     VALUES ($1, $2, 'owner')",
                )
                .bind(workspace.id)
                .bind(owner_id)
                .execute(&mut *attempt)
                .await?;
                attempt.commit().await?;
                return Ok(workspace);
            }
            Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
                attempt.rollback().await?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(AppError::Internal(anyhow::anyhow!(
        "no free workspace slug after {SLUG_ATTEMPTS} attempts"
    )))
}

/// Workspaces the user belongs to, oldest membership first.
pub async fn list_memberships(
    pool: &PgPool,
    user_id: &str,
) -> Result<Vec<MembershipRecord>, AppError> {
    Ok(sqlx::query_as(
        "SELECT w.id, w.name, w.slug, m.role
           FROM workspace_members m
           JOIN workspaces w ON w.id = m.workspace_id
          WHERE m.user_id = $1
          ORDER BY m.joined_at, w.name",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?)
}

/// Members of a workspace with their user details: owners, then admins,
/// then members, each by join date.
pub async fn list_members(
    pool: &PgPool,
    workspace_id: Uuid,
) -> Result<Vec<MemberRecord>, AppError> {
    Ok(sqlx::query_as(
        "SELECT u.id AS user_id, u.email, u.display_name, m.role, m.joined_at
           FROM workspace_members m
           JOIN users u ON u.id = m.user_id
          WHERE m.workspace_id = $1
          ORDER BY m.role, m.joined_at",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?)
}

async fn find_workspace(pool: &PgPool, id: Uuid) -> Result<WorkspaceRecord, AppError> {
    sqlx::query_as("SELECT id, name, slug, created_by, created_at FROM workspaces WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Workspace not found.".into()))
}

/// Locks the workspace row for the rest of the transaction (see module docs).
async fn lock_workspace(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<WorkspaceRecord, AppError> {
    sqlx::query_as(
        "SELECT id, name, slug, created_by, created_at FROM workspaces WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Workspace not found.".into()))
}

/// Role of `user_id` in the workspace, plus the number of owners.
async fn member_role_and_owner_count(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    user_id: &str,
) -> Result<(Option<WorkspaceRole>, i64), AppError> {
    let (role, owners): (Option<WorkspaceRole>, i64) = sqlx::query_as(
        "SELECT (SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2),
                (SELECT count(*) FROM workspace_members WHERE workspace_id = $1 AND role = 'owner')",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok((role, owners))
}

fn member_not_found() -> AppError {
    AppError::NotFound("This user is not a member of the workspace.".into())
}

// ----------------------------------------------------------------- use cases

impl WorkspaceService<'_> {
    /// Checks one permission for the viewer in a workspace.
    pub async fn require(
        &self,
        viewer: &Viewer,
        permission: Permission,
        workspace_id: Uuid,
    ) -> Result<(), AppError> {
        require(
            self.authorizer,
            viewer,
            permission,
            Scope::Workspace(workspace_id),
        )
        .await
    }

    /// A workspace the viewer may see (NOT_FOUND otherwise).
    pub async fn get(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<WorkspaceRecord, AppError> {
        self.require(viewer, Permission::WorkspaceView, workspace_id)
            .await?;
        find_workspace(self.db, workspace_id).await
    }

    /// Members of a workspace, if the viewer may list them.
    pub async fn members(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<Vec<MemberRecord>, AppError> {
        self.require(viewer, Permission::MembersView, workspace_id)
            .await?;
        list_members(self.db, workspace_id).await
    }

    /// Creates a workspace owned by the viewer. Any signed-in user may.
    pub async fn create(
        &self,
        viewer: &Viewer,
        raw_name: &str,
    ) -> Result<WorkspaceRecord, AppError> {
        let name = validate_workspace_name(raw_name)?;
        let mut tx = self.db.begin().await?;
        let workspace = insert_workspace(&mut tx, &name, &viewer.user_id).await?;
        let event = record(
            &mut tx,
            Some(workspace.id),
            EventKind::WorkspaceCreated,
            json!({
                "workspaceId": workspace.id,
                "name": workspace.name,
                "slug": workspace.slug,
                "createdBy": viewer.user_id,
                "personal": false,
            }),
        )
        .await?;
        tx.commit().await?;
        self.events.publish(vec![event]).await;
        Ok(workspace)
    }

    /// Renames a workspace. The slug does not change, so links keep working.
    pub async fn rename(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        raw_name: &str,
    ) -> Result<WorkspaceRecord, AppError> {
        let name = validate_workspace_name(raw_name)?;
        let mut tx = self.db.begin().await?;
        let current = lock_workspace(&mut tx, workspace_id).await?;
        self.require(viewer, Permission::WorkspaceRename, workspace_id)
            .await?;
        if current.name == name {
            tx.commit().await?;
            return Ok(current); // nothing changed: no event
        }
        let renamed: WorkspaceRecord = sqlx::query_as(
            "UPDATE workspaces SET name = $2 WHERE id = $1
             RETURNING id, name, slug, created_by, created_at",
        )
        .bind(workspace_id)
        .bind(&name)
        .fetch_one(&mut *tx)
        .await?;
        let event = record(
            &mut tx,
            Some(workspace_id),
            EventKind::WorkspaceRenamed,
            json!({
                "workspaceId": workspace_id,
                "name": renamed.name,
                "previousName": current.name,
                "renamedBy": viewer.user_id,
            }),
        )
        .await?;
        tx.commit().await?;
        self.events.publish(vec![event]).await;
        Ok(renamed)
    }

    /// Changes a member's role. Owners and admins manage members; only owners
    /// touch the owner role; the last owner cannot be demoted.
    pub async fn update_member_role(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        user_id: &str,
        new_role: WorkspaceRole,
    ) -> Result<MemberRecord, AppError> {
        let mut tx = self.db.begin().await?;
        lock_workspace(&mut tx, workspace_id).await?;
        // View first, so outsiders get NOT_FOUND for the workspace itself.
        self.require(viewer, Permission::WorkspaceView, workspace_id)
            .await?;
        let (current_role, owner_count) =
            member_role_and_owner_count(&mut tx, workspace_id, user_id).await?;
        let current_role = current_role.ok_or_else(member_not_found)?;
        for permission in permissions_for_role_change(current_role, new_role) {
            self.require(viewer, permission, workspace_id).await?;
        }
        ensure_an_owner_remains(current_role, Some(new_role), owner_count)?;

        let events = if current_role == new_role {
            Vec::new()
        } else {
            sqlx::query(
                "UPDATE workspace_members SET role = $3 WHERE workspace_id = $1 AND user_id = $2",
            )
            .bind(workspace_id)
            .bind(user_id)
            .bind(new_role)
            .execute(&mut *tx)
            .await?;
            crate::rbac::hooks::on_workspace_role_changed(
                &mut tx,
                workspace_id,
                user_id,
                current_role,
                new_role,
                &viewer.user_id,
            )
            .await?;
            vec![
                record(
                    &mut tx,
                    Some(workspace_id),
                    EventKind::MemberRoleUpdated,
                    json!({
                        "workspaceId": workspace_id,
                        "userId": user_id,
                        "role": new_role,
                        "previousRole": current_role,
                        "updatedBy": viewer.user_id,
                    }),
                )
                .await?,
            ]
        };
        let member: MemberRecord = sqlx::query_as(
            "SELECT u.id AS user_id, u.email, u.display_name, m.role, m.joined_at
               FROM workspace_members m JOIN users u ON u.id = m.user_id
              WHERE m.workspace_id = $1 AND m.user_id = $2",
        )
        .bind(workspace_id)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        self.events.publish(events).await;
        Ok(member)
    }

    /// Removes a member, or lets the viewer leave. The last owner can do
    /// neither.
    pub async fn remove_member(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        user_id: &str,
    ) -> Result<(), AppError> {
        let mut tx = self.db.begin().await?;
        lock_workspace(&mut tx, workspace_id).await?;
        self.require(viewer, Permission::WorkspaceView, workspace_id)
            .await?;
        let (target_role, owner_count) =
            member_role_and_owner_count(&mut tx, workspace_id, user_id).await?;
        let target_role = target_role.ok_or_else(member_not_found)?;
        let removing_self = user_id == viewer.user_id;
        for permission in permissions_for_removal(removing_self, target_role) {
            self.require(viewer, permission, workspace_id).await?;
        }
        ensure_an_owner_remains(target_role, None, owner_count)?;

        // Revoke, end and audit the member's access before the row goes
        // (its foreign keys would otherwise cascade silently).
        let access_changes =
            crate::rbac::hooks::on_member_removed(&mut tx, workspace_id, user_id, &viewer.user_id)
                .await?;
        sqlx::query("DELETE FROM workspace_members WHERE workspace_id = $1 AND user_id = $2")
            .bind(workspace_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        let event = record(
            &mut tx,
            Some(workspace_id),
            EventKind::MemberRemoved,
            json!({
                "workspaceId": workspace_id,
                "userId": user_id,
                "role": target_role,
                "removedBy": viewer.user_id,
            }),
        )
        .await?;
        tx.commit().await?;
        access_changes
            .publish(self.authorizer.rbac(), self.events)
            .await;
        self.events.publish(vec![event]).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_names_are_trimmed_and_checked() {
        assert_eq!(validate_workspace_name("  Team  ").unwrap(), "Team");
        for bad in ["", "   ", "a\nb", &"x".repeat(MAX_NAME_CHARS + 1)] {
            let error = validate_workspace_name(bad).unwrap_err();
            assert_eq!(error.code(), "INVALID_WORKSPACE_NAME", "{bad:?}");
        }
        // 80 multi-byte characters are fine: the limit counts characters.
        assert!(validate_workspace_name(&"é".repeat(MAX_NAME_CHARS)).is_ok());
    }

    #[test]
    fn slugs_are_url_safe() {
        assert_eq!(slug_base("Ada's Team!"), "ada-s-team");
        assert_eq!(slug_base("  --Hello   World--  "), "hello-world");
        assert_eq!(slug_base("日本"), "workspace");
        assert!(slug_base(&"ab ".repeat(50)).chars().count() <= MAX_SLUG_BASE_CHARS);
        let slug = random_slug("Marketing");
        assert!(slug.starts_with("marketing-") && slug.len() == "marketing-".len() + 6);
    }

    #[test]
    fn malformed_ids_read_as_not_found() {
        assert_eq!(parse_workspace_id("nope").unwrap_err().code(), "NOT_FOUND");
        assert!(parse_workspace_id(&Uuid::now_v7().to_string()).is_ok());
    }
}
