//! Startup sync of the code catalog to Postgres.
//!
//! - every declared permission is upserted into `permissions`; rows the
//!   code no longer declares are marked `deprecated_at` (never deleted, so
//!   custom roles holding them keep loading; they grant nothing);
//! - every system role is upserted into `roles` (`workspace_id IS NULL`)
//!   with exactly its code permissions in `role_permissions`; a change bumps
//!   the role's `version`.
//!
//! Runs in one transaction under an advisory lock, so several instances
//! starting together do not fight over the same rows.

use sqlx::PgPool;
use uuid::Uuid;

use super::{catalog, system_roles};
use crate::AppError;

/// Applies the catalog and the system roles. Idempotent.
pub async fn sync_catalog(db: &PgPool) -> Result<(), AppError> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('lokkstep:access_catalog_sync'))")
        .execute(&mut *tx)
        .await?;

    let mut declared = Vec::new();
    for def in catalog::all() {
        declared.push(def.permission.name());
        sqlx::query(
            "INSERT INTO permissions
                 (name, module, description, scope_types, resource_types, crosses_private, sensitive)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (name) DO UPDATE
                SET module = EXCLUDED.module,
                    description = EXCLUDED.description,
                    scope_types = EXCLUDED.scope_types,
                    resource_types = EXCLUDED.resource_types,
                    crosses_private = EXCLUDED.crosses_private,
                    sensitive = EXCLUDED.sensitive,
                    deprecated_at = NULL,
                    synced_at = now()",
        )
        .bind(def.permission.name())
        .bind(def.module)
        .bind(def.description)
        .bind(def.scope_types.to_vec())
        .bind(def.resource_types.to_vec())
        .bind(def.crosses_private)
        .bind(def.sensitive)
        .execute(&mut *tx)
        .await?;
    }
    let deprecated = sqlx::query(
        "UPDATE permissions SET deprecated_at = now()
          WHERE deprecated_at IS NULL AND NOT (name = ANY($1))",
    )
    .bind(&declared)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if deprecated > 0 {
        tracing::warn!(
            count = deprecated,
            "permissions no longer declared in code were marked deprecated"
        );
    }

    for role in system_roles::all() {
        let existing: Option<(Uuid, Vec<String>)> = sqlx::query_as(
            "SELECT r.id, ARRAY(SELECT rp.permission_name FROM role_permissions rp
                                 WHERE rp.role_id = r.id ORDER BY rp.permission_name)
               FROM roles r
              WHERE r.workspace_id IS NULL AND r.key = $1 AND r.deleted_at IS NULL",
        )
        .bind(role.key)
        .fetch_optional(&mut *tx)
        .await?;
        let mut wanted: Vec<&str> = role.permissions.iter().map(|p| p.name()).collect();
        wanted.sort_unstable();
        let scope_types = vec![role.scope_type];

        let role_id = match existing {
            None => {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO roles (workspace_id, key, name, description, is_system,
                                        assignable_scope_types, resource_type)
                     VALUES (NULL, $1, $2, $3, true, $4, $5)
                     RETURNING id",
                )
                .bind(role.key)
                .bind(role.name)
                .bind(role.description)
                .bind(&scope_types)
                .bind(role.resource_type)
                .fetch_one(&mut *tx)
                .await?
            }
            Some((id, current)) => {
                let permissions_changed = current != wanted;
                sqlx::query(
                    "UPDATE roles
                        SET name = $2, description = $3, assignable_scope_types = $4,
                            resource_type = $5,
                            version = version + CASE WHEN $6 THEN 1 ELSE 0 END,
                            updated_at = CASE WHEN $6 THEN now() ELSE updated_at END
                      WHERE id = $1",
                )
                .bind(id)
                .bind(role.name)
                .bind(role.description)
                .bind(&scope_types)
                .bind(role.resource_type)
                .bind(permissions_changed)
                .execute(&mut *tx)
                .await?;
                if !permissions_changed {
                    continue;
                }
                sqlx::query("DELETE FROM role_permissions WHERE role_id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                id
            }
        };
        sqlx::query(
            "INSERT INTO role_permissions (role_id, permission_name)
             SELECT $1, unnest($2::text[])",
        )
        .bind(role_id)
        .bind(&wanted)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    tracing::info!(
        permissions = declared.len(),
        system_roles = system_roles::all().len(),
        "access catalog synced"
    );
    Ok(())
}
