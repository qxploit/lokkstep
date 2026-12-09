//! Labels: workspace-wide (no project) or limited to one project.
//!
//! Managing labels needs `label:manage` in the label's scope (workspace or
//! project); applying them to a task needs `task:update` on the task and is
//! handled by the task use cases. A project label can only be used on tasks
//! of its project (`LABEL_NOT_APPLICABLE`).

use serde_json::json;
use uuid::Uuid;

use super::{
    TasksService,
    events::{self as task_events, record},
    model::{LABEL_COLUMNS, LabelRow},
    on_unique_violation, rule, rules,
};
use crate::{AppError, auth::Viewer, permissions::Permission};

/// Trims and checks a label name (1 to 50 characters).
pub fn validate_label_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 50 || name.chars().any(char::is_control) {
        return Err(rule(
            "INVALID_LABEL_NAME",
            "A label name has 1 to 50 characters.",
        ));
    }
    Ok(name.to_string())
}

fn validate_label_description(raw: Option<String>) -> Result<String, AppError> {
    let description = raw.unwrap_or_default();
    if description.chars().count() > 300 {
        return Err(rule(
            "INVALID_LABEL_DESCRIPTION",
            "A label description is at most 300 characters.",
        ));
    }
    Ok(description)
}

const LABEL_NAME_TAKEN: &str = "Another label of this scope already has this name.";

impl TasksService<'_> {
    /// Requires `label:manage` where the label lives.
    async fn require_label_scope(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        project_id: Option<Uuid>,
    ) -> Result<(), AppError> {
        match project_id {
            Some(project_id) => {
                let mut connection = self.db.acquire().await?;
                let project = self
                    .project_with(
                        &mut connection,
                        viewer,
                        project_id,
                        Permission::LabelManage,
                        false,
                    )
                    .await?;
                if project.workspace_id != workspace_id {
                    return Err(rule(
                        "WORKSPACE_MISMATCH",
                        "The project belongs to another workspace.",
                    ));
                }
                Ok(())
            }
            None => {
                self.require_in_workspace(viewer, workspace_id, Permission::LabelManage)
                    .await
            }
        }
    }

    /// Loads a live label.
    pub async fn load_label(&self, label_id: Uuid) -> Result<LabelRow, AppError> {
        sqlx::query_as(&format!(
            "SELECT {LABEL_COLUMNS} FROM labels WHERE id = $1 AND deleted_at IS NULL"
        ))
        .bind(label_id)
        .fetch_optional(self.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Label not found.".into()))
    }

    /// Records a label change for real-time clients.
    async fn label_event(
        &self,
        connection: &mut sqlx::PgConnection,
        label: &LabelRow,
        change: &str,
        viewer: &Viewer,
    ) -> Result<crate::events::DomainEvent, AppError> {
        let kind = if label.project_id.is_some() {
            task_events::PROJECT_LABELS_CHANGED
        } else {
            task_events::LABEL_CHANGED
        };
        Ok(record(
            connection,
            label.workspace_id,
            kind,
            json!({
                "labelId": label.id,
                "projectId": label.project_id,
                "change": change,
                "actorId": viewer.user_id,
            }),
        )
        .await?)
    }

    /// Creates a label. Permission: `label:manage` (workspace, or project
    /// for a project label). Errors: `LABEL_NAME_TAKEN`.
    pub async fn create_label(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        project_id: Option<Uuid>,
        name: &str,
        color: &str,
        description: Option<String>,
    ) -> Result<LabelRow, AppError> {
        let name = validate_label_name(name)?;
        let color = rules::validate_color(color)?;
        let description = validate_label_description(description)?;
        self.require_label_scope(viewer, workspace_id, project_id)
            .await?;
        let mut tx = self.db.begin().await?;
        let label: LabelRow = sqlx::query_as(&format!(
            "INSERT INTO labels (workspace_id, project_id, name, color, description, created_by)
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING {LABEL_COLUMNS}"
        ))
        .bind(workspace_id)
        .bind(project_id)
        .bind(&name)
        .bind(&color)
        .bind(&description)
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| on_unique_violation(error, "LABEL_NAME_TAKEN", LABEL_NAME_TAKEN))?;
        let event = self.label_event(&mut tx, &label, "created", viewer).await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(label)
    }

    /// Renames, recolors or redescribes a label. Permission: `label:manage`.
    pub async fn update_label(
        &self,
        viewer: &Viewer,
        label_id: Uuid,
        name: Option<&str>,
        color: Option<&str>,
        description: Option<String>,
    ) -> Result<LabelRow, AppError> {
        let current = self.load_label(label_id).await?;
        self.require_label_scope(viewer, current.workspace_id, current.project_id)
            .await?;
        let name = name.map(validate_label_name).transpose()?;
        let color = color.map(rules::validate_color).transpose()?;
        let description = description
            .map(|d| validate_label_description(Some(d)))
            .transpose()?;
        let mut tx = self.db.begin().await?;
        let label: LabelRow = sqlx::query_as(&format!(
            "UPDATE labels SET name = COALESCE($2, name), color = COALESCE($3, color),
                    description = COALESCE($4, description), updated_at = now()
              WHERE id = $1 RETURNING {LABEL_COLUMNS}"
        ))
        .bind(label_id)
        .bind(name)
        .bind(color)
        .bind(description)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| on_unique_violation(error, "LABEL_NAME_TAKEN", LABEL_NAME_TAKEN))?;
        let event = self.label_event(&mut tx, &label, "updated", viewer).await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(label)
    }

    /// Soft-deletes a label and takes it off every task.
    /// Permission: `label:manage`.
    pub async fn delete_label(&self, viewer: &Viewer, label_id: Uuid) -> Result<(), AppError> {
        let label = self.load_label(label_id).await?;
        self.require_label_scope(viewer, label.workspace_id, label.project_id)
            .await?;
        let mut tx = self.db.begin().await?;
        sqlx::query("DELETE FROM task_labels WHERE label_id = $1")
            .bind(label_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE labels SET deleted_at = now(), updated_at = now() WHERE id = $1")
            .bind(label_id)
            .execute(&mut *tx)
            .await?;
        let event = self.label_event(&mut tx, &label, "deleted", viewer).await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(())
    }

    /// Puts `target` on every task that has `source`, then deletes
    /// `source`. Both must be in the same workspace, and a workspace label
    /// cannot be merged into a project label (it would no longer apply to
    /// tasks of other projects). Permission: `label:manage` on both.
    pub async fn merge_labels(
        &self,
        viewer: &Viewer,
        source_id: Uuid,
        target_id: Uuid,
    ) -> Result<LabelRow, AppError> {
        if source_id == target_id {
            return Err(rule(
                "INVALID_MERGE",
                "Choose two different labels to merge.",
            ));
        }
        let source = self.load_label(source_id).await?;
        let target = self.load_label(target_id).await?;
        if source.workspace_id != target.workspace_id {
            return Err(AppError::NotFound("Label not found.".into()));
        }
        if target.project_id.is_some() && target.project_id != source.project_id {
            return Err(rule(
                "LABEL_NOT_APPLICABLE",
                "Merge into a workspace label or a label of the same project.",
            ));
        }
        self.require_label_scope(viewer, source.workspace_id, source.project_id)
            .await?;
        self.require_label_scope(viewer, target.workspace_id, target.project_id)
            .await?;
        let mut tx = self.db.begin().await?;
        sqlx::query(
            "INSERT INTO task_labels (workspace_id, task_id, label_id)
             SELECT workspace_id, task_id, $2 FROM task_labels WHERE label_id = $1
             ON CONFLICT DO NOTHING",
        )
        .bind(source_id)
        .bind(target_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM task_labels WHERE label_id = $1")
            .bind(source_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE labels SET deleted_at = now(), updated_at = now() WHERE id = $1")
            .bind(source_id)
            .execute(&mut *tx)
            .await?;
        let event = self.label_event(&mut tx, &target, "merged", viewer).await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(target)
    }

    /// Labels usable in a workspace: workspace labels, plus the project's
    /// own labels when `project_id` is given. Needs `task:view` in the
    /// project, or workspace membership without a project.
    pub async fn labels(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        project_id: Option<Uuid>,
    ) -> Result<Vec<LabelRow>, AppError> {
        match project_id {
            Some(project_id) => {
                let project = {
                    let mut connection = self.db.acquire().await?;
                    self.project_with(
                        &mut connection,
                        viewer,
                        project_id,
                        Permission::ProjectView,
                        false,
                    )
                    .await?
                };
                if project.workspace_id != workspace_id {
                    return Err(AppError::NotFound("Project not found.".into()));
                }
            }
            None => {
                self.require_in_workspace(viewer, workspace_id, Permission::WorkspaceView)
                    .await?
            }
        }
        self.labels_for(workspace_id, project_id).await
    }

    /// Workspace labels plus one project's labels, by name (no access check:
    /// callers have checked the project).
    pub async fn labels_for(
        &self,
        workspace_id: Uuid,
        project_id: Option<Uuid>,
    ) -> Result<Vec<LabelRow>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {LABEL_COLUMNS} FROM labels
              WHERE workspace_id = $1 AND deleted_at IS NULL
                AND (project_id IS NULL OR project_id = $2)
              ORDER BY lower(name), id"
        ))
        .bind(workspace_id)
        .bind(project_id)
        .fetch_all(self.db)
        .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_names_are_checked() {
        assert_eq!(validate_label_name(" bug ").unwrap(), "bug");
        for bad in ["", &"x".repeat(51), "a\tb"] {
            assert_eq!(
                validate_label_name(bad).unwrap_err().code(),
                "INVALID_LABEL_NAME"
            );
        }
        assert!(validate_label_description(Some("x".repeat(301))).is_err());
    }
}
