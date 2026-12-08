//! Users, as known to Lokkstep.
//!
//! FusionAuth owns identities (passwords, MFA, sessions). Lokkstep keeps a
//! `users` row per FusionAuth user, keyed by the token's `sub`, so other
//! tables can reference users with foreign keys. The row is upserted on every
//! authenticated request by [`record_sign_in`].

use serde_json::json;
use sqlx::PgPool;

use crate::{
    AppError,
    auth::Viewer,
    events::{EventBroker, EventKind, record},
    workspaces,
};

/// `last_seen_at` is written at most once per this many seconds per user,
/// so a busy user costs one cheap no-op statement per request, not a write.
pub const LAST_SEEN_THROTTLE_SECONDS: i64 = 300;

/// Upserts the user. On their very first sign-in, also creates their
/// personal workspace ("<email local part>'s workspace") with them as owner,
/// in the same transaction, then publishes the `workspace.created` event.
pub async fn record_sign_in(
    pool: &PgPool,
    events: &EventBroker,
    viewer: &Viewer,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;

    // FusionAuth is the source of truth for email and name until Lokkstep
    // has its own profile editing, so both are refreshed from the token.
    // The WHERE on the update half makes repeat calls within the throttle
    // window touch nothing (no row returned). `xmax = 0` is true only for a
    // freshly inserted row, which is how a first sign-in is detected. Two
    // simultaneous first requests are safe: the second one waits on the
    // first's row lock, then sees a conflicting row and inserts nothing.
    let inserted: Option<bool> = sqlx::query_scalar(
        "INSERT INTO users (id, email, display_name)
         VALUES ($1, $2, $3)
         ON CONFLICT (id) DO UPDATE
            SET email = EXCLUDED.email,
                display_name = EXCLUDED.display_name,
                last_seen_at = now()
          WHERE users.last_seen_at < now() - make_interval(secs => $4)
             OR users.email IS DISTINCT FROM EXCLUDED.email
             OR users.display_name IS DISTINCT FROM EXCLUDED.display_name
         RETURNING (xmax = 0)",
    )
    .bind(&viewer.user_id)
    .bind(&viewer.email)
    .bind(&viewer.display_name)
    .bind(LAST_SEEN_THROTTLE_SECONDS as f64)
    .fetch_optional(&mut *tx)
    .await?;

    if inserted != Some(true) {
        tx.commit().await?;
        return Ok(());
    }

    let name = personal_workspace_name(viewer.email.as_deref(), &viewer.display_name);
    let workspace = workspaces::insert_workspace(&mut tx, &name, &viewer.user_id).await?;
    let event = record(
        &mut tx,
        Some(workspace.id),
        EventKind::WorkspaceCreated,
        json!({
            "workspaceId": workspace.id,
            "name": workspace.name,
            "slug": workspace.slug,
            "createdBy": viewer.user_id,
            "personal": true,
        }),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(user_id = %viewer.user_id, workspace_id = %workspace.id, "first sign-in: personal workspace created");
    events.publish(vec![event]).await;
    Ok(())
}

/// "<email local part>'s workspace", falling back to the display name.
pub fn personal_workspace_name(email: Option<&str>, display_name: &str) -> String {
    let owner = email
        .and_then(|e| e.split('@').next())
        .filter(|local| !local.is_empty())
        .unwrap_or(display_name);
    let name = format!("{owner}'s workspace");
    // Keep within the workspace name limit even for very long addresses.
    workspaces::truncate_chars(&name, workspaces::MAX_NAME_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_workspace_is_named_after_the_email_local_part() {
        assert_eq!(
            personal_workspace_name(Some("ada@lokkstep.local"), "Ada L."),
            "ada's workspace"
        );
        assert_eq!(personal_workspace_name(None, "Ada"), "Ada's workspace");
        let long = format!("{}@x.io", "a".repeat(200));
        assert!(
            personal_workspace_name(Some(&long), "x").chars().count() <= workspaces::MAX_NAME_CHARS
        );
    }
}
