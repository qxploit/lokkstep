//! Saved views (a named filter + display options + layout) and their
//! personal sidebar pins.
//!
//! Visibility: a personal view is seen and edited by its owner only; a
//! project view by everyone who can see the project, a workspace view by
//! every member. Publishing or editing a shared view needs `view:share` in
//! its scope. Anyone who can see a view can pin it.

use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    TasksService,
    events::{self as task_events, record},
    filter::{parse_filter, validate_display},
    model::{SavedViewRow, ViewLayout, ViewVisibility},
    ordering, rule, version_conflict,
};
use crate::{
    AppError,
    auth::Viewer,
    permissions::{Decision, Permission},
};

/// Fields of a saved view (`SavedViewInput`).
#[derive(Debug, Clone)]
pub struct SavedViewInput {
    pub workspace_id: Uuid,
    pub name: String,
    pub icon: Option<String>,
    pub layout: ViewLayout,
    pub filter: Value,
    pub display: Value,
    pub visibility: ViewVisibility,
    pub project_id: Option<Uuid>,
}

/// Columns of a view seen by `$viewer` (the `is_pinned` flag needs it).
fn view_select(viewer_param: &str) -> String {
    format!(
        "SELECT v.id, v.workspace_id, v.owner_id, v.project_id, v.name, v.icon, v.layout, v.filter,
                v.display, v.visibility, v.sort_order, v.created_at, v.updated_at, v.version,
                EXISTS (SELECT 1 FROM saved_view_pins pin
                         WHERE pin.view_id = v.id AND pin.user_id = {viewer_param}) AS is_pinned
           FROM saved_views v"
    )
}

fn validate_view_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(rule(
            "INVALID_VIEW_NAME",
            "A view name has 1 to 80 characters.",
        ));
    }
    Ok(name.to_string())
}

impl TasksService<'_> {
    /// Checks the input and the permission to publish it in its scope.
    async fn check_view_input(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        input: &SavedViewInput,
    ) -> Result<String, AppError> {
        let name = validate_view_name(&input.name)?;
        parse_filter(&input.filter)?;
        validate_display(&input.display)?;
        if input.icon.as_ref().is_some_and(|i| i.chars().count() > 32) {
            return Err(rule("INVALID_ICON", "An icon is at most 32 characters."));
        }
        if let Some(project_id) = input.project_id {
            let project = self
                .project_with(
                    connection,
                    viewer,
                    project_id,
                    Permission::ProjectView,
                    false,
                )
                .await?;
            if project.workspace_id != input.workspace_id {
                return Err(AppError::NotFound("Project not found.".into()));
            }
        }
        match input.visibility {
            ViewVisibility::Personal => {
                self.require_in_workspace(viewer, input.workspace_id, Permission::TaskView)
                    .await?
            }
            ViewVisibility::Workspace => {
                self.require_in_workspace(viewer, input.workspace_id, Permission::ViewShare)
                    .await?
            }
            ViewVisibility::Project => {
                let project_id = input.project_id.ok_or_else(|| {
                    rule("INVALID_VIEW_SCOPE", "A project view needs a projectId.")
                })?;
                self.project_with(connection, viewer, project_id, Permission::ViewShare, false)
                    .await?;
            }
        }
        Ok(name)
    }

    /// May the viewer see this view?
    async fn can_see_view(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        view: &SavedViewRow,
    ) -> Result<bool, AppError> {
        Ok(match view.visibility {
            ViewVisibility::Personal => view.owner_id.as_deref() == Some(viewer.user_id.as_str()),
            ViewVisibility::Workspace => {
                super::access::workspace_grant(
                    self.authorizer,
                    viewer,
                    view.workspace_id,
                    Permission::WorkspaceView,
                )
                .await?
                    == Some(true)
            }
            ViewVisibility::Project => match view.project_id {
                Some(project_id) => match Self::load_project(connection, project_id, false).await {
                    Ok(project) => {
                        self.decide(connection, viewer, &project, Permission::ProjectView)
                            .await?
                            == Decision::Allow
                    }
                    Err(_) => false,
                },
                None => false,
            },
        })
    }

    /// May the viewer edit or delete this view? Personal: the owner;
    /// shared: `view:share` in its scope.
    async fn require_view_edit(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        view: &SavedViewRow,
    ) -> Result<(), AppError> {
        match view.visibility {
            ViewVisibility::Personal => {
                if view.owner_id.as_deref() != Some(viewer.user_id.as_str()) {
                    return Err(AppError::NotFound("View not found.".into()));
                }
                Ok(())
            }
            ViewVisibility::Workspace => {
                self.require_in_workspace(viewer, view.workspace_id, Permission::ViewShare)
                    .await
            }
            ViewVisibility::Project => {
                let project_id = view
                    .project_id
                    .ok_or_else(|| AppError::NotFound("View not found.".into()))?;
                self.project_with(connection, viewer, project_id, Permission::ViewShare, false)
                    .await
                    .map(|_| ())
            }
        }
    }

    async fn load_view(
        connection: &mut PgConnection,
        viewer: &Viewer,
        view_id: Uuid,
    ) -> Result<SavedViewRow, AppError> {
        sqlx::query_as(&format!(
            "{} WHERE v.id = $1 AND v.deleted_at IS NULL",
            view_select("$2")
        ))
        .bind(view_id)
        .bind(&viewer.user_id)
        .fetch_optional(connection)
        .await?
        .ok_or_else(|| AppError::NotFound("View not found.".into()))
    }

    async fn view_event(
        connection: &mut PgConnection,
        view: &SavedViewRow,
        change: &str,
        viewer: &Viewer,
    ) -> Result<crate::events::DomainEvent, AppError> {
        Ok(record(
            connection,
            view.workspace_id,
            task_events::SAVED_VIEW_CHANGED,
            json!({
                "viewId": view.id,
                "visibility": view.visibility,
                "projectId": view.project_id,
                "ownerId": view.owner_id,
                "change": change,
                "actorId": viewer.user_id,
            }),
        )
        .await?)
    }

    /// Creates a saved view. Permissions: `task:view` (personal) or
    /// `view:share` (project, workspace). Errors: `INVALID_FILTER`,
    /// `INVALID_DISPLAY`.
    pub async fn create_saved_view(
        &self,
        viewer: &Viewer,
        input: SavedViewInput,
    ) -> Result<SavedViewRow, AppError> {
        let mut tx = self.db.begin().await?;
        let name = self.check_view_input(&mut tx, viewer, &input).await?;
        let last: Option<String> = sqlx::query_scalar(
            "SELECT max(sort_order) FROM saved_views WHERE workspace_id = $1 AND deleted_at IS NULL",
        )
        .bind(input.workspace_id)
        .fetch_one(&mut *tx)
        .await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO saved_views (workspace_id, owner_id, project_id, name, icon, layout,
                                      filter, display, visibility, sort_order)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id",
        )
        .bind(input.workspace_id)
        .bind(&viewer.user_id)
        .bind(input.project_id)
        .bind(&name)
        .bind(&input.icon)
        .bind(input.layout)
        .bind(&input.filter)
        .bind(&input.display)
        .bind(input.visibility)
        .bind(ordering::key_between(last.as_deref(), None))
        .fetch_one(&mut *tx)
        .await?;
        let view = Self::load_view(&mut tx, viewer, id).await?;
        let event = Self::view_event(&mut tx, &view, "created", viewer).await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(view)
    }

    /// Replaces a saved view's fields. The workspace cannot change.
    pub async fn update_saved_view(
        &self,
        viewer: &Viewer,
        view_id: Uuid,
        input: SavedViewInput,
        expected_version: Option<i32>,
    ) -> Result<SavedViewRow, AppError> {
        let mut tx = self.db.begin().await?;
        let current = Self::load_view(&mut tx, viewer, view_id).await?;
        self.require_view_edit(&mut tx, viewer, &current).await?;
        if input.workspace_id != current.workspace_id {
            return Err(rule(
                "WORKSPACE_MISMATCH",
                "A view cannot move to another workspace.",
            ));
        }
        if let Some(expected) = expected_version
            && expected != current.version
        {
            return Err(version_conflict("view"));
        }
        let name = self.check_view_input(&mut tx, viewer, &input).await?;
        sqlx::query(
            "UPDATE saved_views SET name = $2, icon = $3, layout = $4, filter = $5, display = $6,
                    visibility = $7, project_id = $8, updated_at = now(), version = version + 1
              WHERE id = $1",
        )
        .bind(view_id)
        .bind(&name)
        .bind(&input.icon)
        .bind(input.layout)
        .bind(&input.filter)
        .bind(&input.display)
        .bind(input.visibility)
        .bind(input.project_id)
        .execute(&mut *tx)
        .await?;
        let view = Self::load_view(&mut tx, viewer, view_id).await?;
        let event = Self::view_event(&mut tx, &view, "updated", viewer).await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(view)
    }

    /// Soft-deletes a saved view.
    pub async fn delete_saved_view(&self, viewer: &Viewer, view_id: Uuid) -> Result<(), AppError> {
        let mut tx = self.db.begin().await?;
        let view = Self::load_view(&mut tx, viewer, view_id).await?;
        self.require_view_edit(&mut tx, viewer, &view).await?;
        sqlx::query("UPDATE saved_views SET deleted_at = now(), updated_at = now() WHERE id = $1")
            .bind(view_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM saved_view_pins WHERE view_id = $1")
            .bind(view_id)
            .execute(&mut *tx)
            .await?;
        let event = Self::view_event(&mut tx, &view, "deleted", viewer).await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(())
    }

    /// Pins a visible view to the viewer's sidebar (after `after_view_id`,
    /// or last), or unpins it.
    pub async fn pin_saved_view(
        &self,
        viewer: &Viewer,
        view_id: Uuid,
        pinned: bool,
        after_view_id: Option<Uuid>,
    ) -> Result<SavedViewRow, AppError> {
        let mut tx = self.db.begin().await?;
        let view = Self::load_view(&mut tx, viewer, view_id).await?;
        if !self.can_see_view(&mut tx, viewer, &view).await? {
            return Err(AppError::NotFound("View not found.".into()));
        }
        sqlx::query("DELETE FROM saved_view_pins WHERE user_id = $1 AND view_id = $2")
            .bind(&viewer.user_id)
            .bind(view_id)
            .execute(&mut *tx)
            .await?;
        if pinned {
            let low: Option<String> = match after_view_id {
                Some(after) => sqlx::query_scalar(
                    "SELECT sort_order FROM saved_view_pins WHERE user_id = $1 AND view_id = $2",
                )
                .bind(&viewer.user_id)
                .bind(after)
                .fetch_optional(&mut *tx)
                .await?,
                None => {
                    sqlx::query_scalar(
                        "SELECT max(sort_order) FROM saved_view_pins WHERE user_id = $1",
                    )
                    .bind(&viewer.user_id)
                    .fetch_one(&mut *tx)
                    .await?
                }
            };
            let high: Option<String> = match (&low, after_view_id) {
                (Some(low), Some(_)) => sqlx::query_scalar(
                    "SELECT min(sort_order) FROM saved_view_pins WHERE user_id = $1 AND sort_order > $2",
                )
                .bind(&viewer.user_id)
                .bind(low)
                .fetch_one(&mut *tx)
                .await?,
                _ => None,
            };
            sqlx::query(
                "INSERT INTO saved_view_pins (user_id, view_id, sort_order) VALUES ($1, $2, $3)",
            )
            .bind(&viewer.user_id)
            .bind(view_id)
            .bind(ordering::key_between(low.as_deref(), high.as_deref()))
            .execute(&mut *tx)
            .await?;
        }
        let view = Self::load_view(&mut tx, viewer, view_id).await?;
        tx.commit().await?;
        Ok(view)
    }

    /// A saved view the viewer can see.
    pub async fn saved_view(
        &self,
        viewer: &Viewer,
        view_id: Uuid,
    ) -> Result<SavedViewRow, AppError> {
        let mut connection = self.db.acquire().await?;
        let view = Self::load_view(&mut connection, viewer, view_id).await?;
        if !self.can_see_view(&mut connection, viewer, &view).await? {
            return Err(AppError::NotFound("View not found.".into()));
        }
        Ok(view)
    }

    /// The viewer's personal views plus every shared view they can see,
    /// optionally limited to one project's views.
    pub async fn saved_views(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        project_id: Option<Uuid>,
    ) -> Result<Vec<SavedViewRow>, AppError> {
        self.require_in_workspace(viewer, workspace_id, Permission::WorkspaceView)
            .await?;
        let candidates: Vec<SavedViewRow> = sqlx::query_as(&format!(
            "{} WHERE v.workspace_id = $1 AND v.deleted_at IS NULL
                 AND (v.visibility <> 'personal' OR v.owner_id = $2)
                 AND ($3::uuid IS NULL OR v.project_id = $3)
               ORDER BY v.sort_order, v.id",
            view_select("$2")
        ))
        .bind(workspace_id)
        .bind(&viewer.user_id)
        .bind(project_id)
        .fetch_all(self.db)
        .await?;
        let mut connection = self.db.acquire().await?;
        let mut visible = Vec::new();
        for view in candidates {
            if self.can_see_view(&mut connection, viewer, &view).await? {
                visible.push(view);
            }
        }
        Ok(visible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_names_are_checked() {
        assert_eq!(validate_view_name(" Hot ").unwrap(), "Hot");
        assert!(validate_view_name("").is_err());
        assert!(validate_view_name(&"x".repeat(81)).is_err());
    }
}
