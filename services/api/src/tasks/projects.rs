//! Projects: create, edit, archive, delete and restore, members, workflow
//! (statuses and transitions) and manual order, plus the project reads.

use crate::tasks::permissions::{
    PROJECT_ARCHIVE, PROJECT_CREATE, PROJECT_DELETE, PROJECT_MANAGE_ANY, PROJECT_MANAGE_MEMBERS,
    PROJECT_MANAGE_WORKFLOW, PROJECT_UPDATE, PROJECT_VIEW,
};
use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use uuid::Uuid;

use super::{
    Page, TasksService,
    access::{enforce, permissions_in_project, workspace_grant},
    cursor,
    events::{self as task_events, record},
    history::{Activity, MentionSource, refresh_parent_counters, replace_mentions},
    identifiers::validate_project_key,
    model::{
        PROJECT_COLUMNS, ProjectMemberRole, ProjectMemberRow, ProjectRow, ProjectState,
        ProjectVisibility, STATUS_COLUMNS, StatusCategory, StatusRow, TransitionRow,
    },
    on_unique_violation, ordering, rule,
    rules::{self, StatusDraft},
    scopes::membership_role_key,
    version_conflict,
};
use crate::{
    AppError,
    auth::Viewer,
    permissions::{Decision, Permission, Scope},
    rbac::{
        ScopeKey, ScopeType, ScopeTypeOrResource, Visibility,
        hooks::{ModuleMembershipChange, on_module_membership_changed},
    },
};

/// Fields of a new project (`createProject`).
#[derive(Debug, Clone, Default)]
pub struct NewProject {
    pub workspace_id: Uuid,
    pub key: String,
    pub name: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub visibility: Option<ProjectVisibility>,
    pub team_id: Option<Uuid>,
    pub lead_user_id: Option<String>,
    pub member_ids: Vec<String>,
    pub start_date: Option<NaiveDate>,
    pub target_date: Option<NaiveDate>,
    /// Copy statuses and transitions from this project instead of the
    /// workspace template.
    pub copy_workflow_from: Option<Uuid>,
}

/// Changes to a project (`updateProject`). `Some(None)` clears a field.
#[derive(Debug, Clone, Default)]
pub struct ProjectPatch {
    pub expected_version: Option<i32>,
    pub key: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub icon: Option<Option<String>>,
    pub color: Option<Option<String>>,
    pub visibility: Option<ProjectVisibility>,
    pub state: Option<ProjectState>,
    pub team_id: Option<Option<Uuid>>,
    pub lead_user_id: Option<Option<String>>,
    pub start_date: Option<Option<NaiveDate>>,
    pub target_date: Option<Option<NaiveDate>>,
}

/// A full workflow (`setWorkflow`).
#[derive(Debug, Clone, Default)]
pub struct WorkflowChange {
    /// Ordered statuses; existing ones missing from the list are deleted.
    pub statuses: Vec<StatusDraft>,
    /// `deleted status -> replacement status` for tasks in deleted statuses.
    pub replacements: Vec<(Uuid, Uuid)>,
    /// Allowed `(from, to)` pairs; empty = everything allowed.
    pub transitions: Vec<(Uuid, Uuid)>,
}

/// Task counts per status category of a project.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProjectProgress {
    pub backlog: i64,
    pub unstarted: i64,
    pub started: i64,
    pub completed: i64,
    pub canceled: i64,
}

impl ProjectProgress {
    pub fn total(&self) -> i64 {
        self.backlog + self.unstarted + self.started + self.completed + self.canceled
    }
}

// ---------------------------------------------------------------- validation

/// Trims and checks a project name (1 to 120 characters).
pub fn validate_project_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
        return Err(rule(
            "INVALID_PROJECT_NAME",
            "A project name has 1 to 120 characters, without line breaks.",
        ));
    }
    Ok(name.to_string())
}

fn validate_icon(icon: Option<String>) -> Result<Option<String>, AppError> {
    match icon.map(|i| i.trim().to_string()).filter(|i| !i.is_empty()) {
        Some(icon) if icon.chars().count() > 32 => {
            Err(rule("INVALID_ICON", "An icon is at most 32 characters."))
        }
        other => Ok(other),
    }
}

fn validate_long_text(text: &str, what: &str) -> Result<(), AppError> {
    if text.len() > 200_000 {
        return Err(rule(
            "TEXT_TOO_LONG",
            format!("The {what} can be at most 200 KB."),
        ));
    }
    Ok(())
}

fn validate_dates(start: Option<NaiveDate>, end: Option<NaiveDate>) -> Result<(), AppError> {
    if let (Some(start), Some(end)) = (start, end)
        && start > end
    {
        return Err(rule(
            "INVALID_DATES",
            "The start date must be on or before the end date.",
        ));
    }
    Ok(())
}

fn team_not_found() -> AppError {
    rule(
        "TEAM_NOT_FOUND",
        "This team does not exist in the workspace.",
    )
}

/// Checks that every user is a member of the workspace.
async fn ensure_workspace_members(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    user_ids: &[String],
) -> Result<(), AppError> {
    if user_ids.is_empty() {
        return Ok(());
    }
    let found: Vec<String> = sqlx::query_scalar(
        "SELECT user_id FROM workspace_members WHERE workspace_id = $1 AND user_id = ANY($2)",
    )
    .bind(workspace_id)
    .bind(user_ids)
    .fetch_all(connection)
    .await?;
    if let Some(missing) = user_ids.iter().find(|id| !found.contains(id)) {
        return Err(rule(
            "NOT_A_WORKSPACE_MEMBER",
            format!("The user {missing} is not a member of this workspace."),
        ));
    }
    Ok(())
}

/// Inserts statuses for a project copied from a source (the workspace
/// template when `source_project` is `None`), with the source's
/// transitions. Returns the new status ids.
async fn copy_workflow(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    project_id: Uuid,
    source_project: Option<Uuid>,
) -> Result<(), AppError> {
    let source: Vec<StatusRow> = sqlx::query_as(&format!(
        "SELECT {STATUS_COLUMNS} FROM workflow_statuses
          WHERE workspace_id = $1 AND project_id IS NOT DISTINCT FROM $2 AND deleted_at IS NULL
          ORDER BY position"
    ))
    .bind(workspace_id)
    .bind(source_project)
    .fetch_all(&mut *connection)
    .await?;
    if source.is_empty() {
        return Err(rule(
            "WORKFLOW_INCOMPLETE",
            "There is no workflow to copy statuses from.",
        ));
    }
    let mut new_ids = HashMap::new();
    for status in &source {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO workflow_statuses
                 (workspace_id, project_id, name, category, color, description, position, is_default)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
        )
        .bind(workspace_id)
        .bind(project_id)
        .bind(&status.name)
        .bind(status.category)
        .bind(&status.color)
        .bind(&status.description)
        .bind(status.position)
        .bind(status.is_default)
        .fetch_one(&mut *connection)
        .await?;
        new_ids.insert(status.id, id);
    }
    if let Some(source_project) = source_project {
        let transitions: Vec<TransitionRow> = sqlx::query_as(
            "SELECT from_status_id, to_status_id FROM workflow_transitions WHERE project_id = $1",
        )
        .bind(source_project)
        .fetch_all(&mut *connection)
        .await?;
        for transition in transitions {
            if let (Some(from), Some(to)) = (
                new_ids.get(&transition.from_status_id),
                new_ids.get(&transition.to_status_id),
            ) {
                sqlx::query(
                    "INSERT INTO workflow_transitions (project_id, from_status_id, to_status_id)
                     VALUES ($1, $2, $3)",
                )
                .bind(project_id)
                .bind(from)
                .bind(to)
                .execute(&mut *connection)
                .await?;
            }
        }
    }
    Ok(())
}

/// Adds or updates a project member, and tells the access engine: the row
/// is an implicit role on the project (audited, and the member's cached
/// grants are reloaded on their next check).
async fn upsert_member(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    project_id: Uuid,
    user_id: &str,
    role: ProjectMemberRole,
    added_by: &str,
) -> Result<(), AppError> {
    let before: Option<ProjectMemberRole> = sqlx::query_scalar(
        "SELECT role FROM project_members WHERE project_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(project_id)
    .bind(user_id)
    .fetch_optional(&mut *connection)
    .await?;
    sqlx::query(
        "INSERT INTO project_members (workspace_id, project_id, user_id, role, added_by)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (project_id, user_id) DO UPDATE SET role = EXCLUDED.role",
    )
    .bind(workspace_id)
    .bind(project_id)
    .bind(user_id)
    .bind(role)
    .bind(added_by)
    .execute(&mut *connection)
    .await?;
    let change = ModuleMembershipChange {
        user_id: user_id.to_string(),
        before: before.map(membership_role_key),
        after: Some(membership_role_key(role)),
    };
    on_module_membership_changed(
        connection,
        workspace_id,
        ScopeKey::new(ScopeType::Project, project_id),
        None,
        &[change],
        Some(added_by),
    )
    .await
}

/// Removes project members, with the same access bookkeeping as
/// [`upsert_member`].
async fn remove_members(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    project_id: Uuid,
    user_ids: &[String],
    removed_by: &str,
) -> Result<(), AppError> {
    let removed: Vec<(String, ProjectMemberRole)> = sqlx::query_as(
        "DELETE FROM project_members WHERE project_id = $1 AND user_id = ANY($2)
         RETURNING user_id, role",
    )
    .bind(project_id)
    .bind(user_ids)
    .fetch_all(&mut *connection)
    .await?;
    let changes: Vec<ModuleMembershipChange> = removed
        .into_iter()
        .map(|(user_id, role)| ModuleMembershipChange {
            user_id,
            before: Some(membership_role_key(role)),
            after: None,
        })
        .collect();
    on_module_membership_changed(
        connection,
        workspace_id,
        ScopeKey::new(ScopeType::Project, project_id),
        None,
        &changes,
        Some(removed_by),
    )
    .await
}

/// Sets `status_category`, `completed_at` and `canceled_at` of every live
/// task in `status_id` from the status's current category.
async fn sync_task_categories(
    connection: &mut PgConnection,
    status_id: Uuid,
) -> Result<Vec<Option<Uuid>>, AppError> {
    let parents: Vec<Option<Uuid>> = sqlx::query_scalar(
        "UPDATE tasks t SET
             status_category = s.category,
             completed_at = CASE WHEN s.category = 'completed' THEN COALESCE(t.completed_at, now()) END,
             canceled_at = CASE WHEN s.category = 'canceled' THEN COALESCE(t.canceled_at, now()) END,
             updated_at = now(),
             version = t.version + 1
           FROM workflow_statuses s
          WHERE s.id = $1 AND t.status_id = s.id AND t.status_category <> s.category
         RETURNING t.parent_task_id",
    )
    .bind(status_id)
    .fetch_all(connection)
    .await?;
    Ok(parents)
}

// ----------------------------------------------------------------- use cases

impl TasksService<'_> {
    /// Requires a workspace-scope permission (NOT_FOUND for outsiders).
    pub async fn require_in_workspace(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        permission: Permission,
    ) -> Result<(), AppError> {
        crate::permissions::require(
            self.authorizer,
            viewer,
            permission,
            crate::permissions::Scope::Workspace(workspace_id),
        )
        .await
    }

    /// Requires a permission on a team of the workspace. A team that does
    /// not exist (or was deleted) answers `TEAM_NOT_FOUND`.
    pub async fn require_on_team(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        team_id: Uuid,
        permission: Permission,
    ) -> Result<(), AppError> {
        // Outsiders of the workspace learn nothing about its teams.
        self.require_in_workspace(viewer, workspace_id, Permission::WorkspaceView)
            .await?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM groups
                             WHERE id = $1 AND workspace_id = $2 AND kind = 'team'
                               AND deleted_at IS NULL)",
        )
        .bind(team_id)
        .bind(workspace_id)
        .fetch_one(self.db)
        .await?;
        if !exists {
            return Err(team_not_found());
        }
        crate::permissions::require(
            self.authorizer,
            viewer,
            permission,
            crate::permissions::Scope::Team {
                workspace_id,
                team_id,
            },
        )
        .await
    }

    /// Creates a project. Permission: `project:create` (workspace, or the
    /// team when `team_id` is set). The
    /// creator becomes a `lead` member; statuses come from the workspace
    /// template or another project's workflow.
    pub async fn create_project(
        &self,
        viewer: &Viewer,
        input: NewProject,
    ) -> Result<ProjectRow, AppError> {
        let key = validate_project_key(&input.key)?;
        let name = validate_project_name(&input.name)?;
        let description = input.description.unwrap_or_default();
        validate_long_text(&description, "description")?;
        let icon = validate_icon(input.icon)?;
        let color = input
            .color
            .as_deref()
            .map(rules::validate_color)
            .transpose()?;
        validate_dates(input.start_date, input.target_date)?;
        match input.team_id {
            // A team project needs `project:create` on the team (a grant on
            // the workspace covers every team).
            Some(team_id) => {
                self.require_on_team(viewer, input.workspace_id, team_id, PROJECT_CREATE)
                    .await?
            }
            None => {
                self.require_in_workspace(viewer, input.workspace_id, PROJECT_CREATE)
                    .await?
            }
        }

        let mut tx = self.db.begin().await?;
        let mut people: Vec<String> = input.member_ids.clone();
        people.extend(input.lead_user_id.clone());
        ensure_workspace_members(&mut tx, input.workspace_id, &people).await?;
        if let Some(source) = input.copy_workflow_from {
            self.project_with(&mut tx, viewer, source, PROJECT_VIEW, false)
                .await?;
        }
        let last_key: Option<String> = sqlx::query_scalar(
            "SELECT max(sort_order) FROM projects WHERE workspace_id = $1 AND deleted_at IS NULL",
        )
        .bind(input.workspace_id)
        .fetch_one(&mut *tx)
        .await?;
        let sort_order = ordering::key_between(last_key.as_deref(), None);
        let project: ProjectRow = sqlx::query_as(&format!(
            "INSERT INTO projects AS p (workspace_id, key, name, description, icon, color, visibility,
                                   lead_user_id, start_date, target_date, sort_order, created_by,
                                   team_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
             RETURNING {PROJECT_COLUMNS}"
        ))
        .bind(input.workspace_id)
        .bind(&key)
        .bind(&name)
        .bind(&description)
        .bind(&icon)
        .bind(&color)
        .bind(input.visibility.unwrap_or(ProjectVisibility::Workspace))
        .bind(&input.lead_user_id)
        .bind(input.start_date)
        .bind(input.target_date)
        .bind(&sort_order)
        .bind(&viewer.user_id)
        .bind(input.team_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| {
            on_unique_violation(
                error,
                "PROJECT_KEY_TAKEN",
                "Another project of this workspace already uses this key.",
            )
        })?;

        copy_workflow(
            &mut tx,
            project.workspace_id,
            project.id,
            input.copy_workflow_from,
        )
        .await?;
        for member in &input.member_ids {
            upsert_member(
                &mut tx,
                project.workspace_id,
                project.id,
                member,
                ProjectMemberRole::Member,
                &viewer.user_id,
            )
            .await?;
        }
        let mut leads = vec![viewer.user_id.clone()];
        leads.extend(input.lead_user_id.clone());
        for lead in &leads {
            upsert_member(
                &mut tx,
                project.workspace_id,
                project.id,
                lead,
                ProjectMemberRole::Lead,
                &viewer.user_id,
            )
            .await?;
        }
        replace_mentions(
            &mut tx,
            &MentionSource {
                workspace_id: project.workspace_id,
                source_kind: "project_description",
                source_id: project.id,
                container_kind: "project",
                container_id: project.id,
                author_id: &viewer.user_id,
            },
            &description,
        )
        .await?;
        let event = record(
            &mut tx,
            project.workspace_id,
            task_events::PROJECT_CREATED,
            json!({
                "projectId": project.id,
                "key": project.key,
                "visibility": project.visibility,
                "actorId": viewer.user_id,
            }),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(project)
    }

    /// Edits project fields. Permission: `project:update`. Renaming the key
    /// keeps every old task identifier as an alias.
    pub async fn update_project(
        &self,
        viewer: &Viewer,
        project_id: Uuid,
        patch: ProjectPatch,
    ) -> Result<ProjectRow, AppError> {
        let mut tx = self.db.begin().await?;
        let current = self
            .project_with(&mut tx, viewer, project_id, PROJECT_UPDATE, true)
            .await?;
        if let Some(expected) = patch.expected_version
            && expected != current.version
        {
            return Err(version_conflict("project"));
        }
        // Moving the project to another team needs `project:create` there
        // (spec 02, section 6).
        if let Some(Some(team_id)) = patch.team_id
            && current.team_id != Some(team_id)
        {
            self.require_on_team(viewer, current.workspace_id, team_id, PROJECT_CREATE)
                .await?;
        }
        let mut changed: Vec<&str> = Vec::new();
        let mut next = current.clone();
        if let Some(key) = &patch.key {
            let key = validate_project_key(key)?;
            if key != current.key {
                next.key = key;
                changed.push("key");
            }
        }
        if let Some(name) = &patch.name {
            let name = validate_project_name(name)?;
            if name != current.name {
                next.name = name;
                changed.push("name");
            }
        }
        if let Some(description) = &patch.description {
            validate_long_text(description, "description")?;
            if *description != current.description {
                next.description = description.clone();
                changed.push("description");
            }
        }
        if let Some(icon) = &patch.icon {
            let icon = validate_icon(icon.clone())?;
            if icon != current.icon {
                next.icon = icon;
                changed.push("icon");
            }
        }
        if let Some(color) = &patch.color {
            let color = color.as_deref().map(rules::validate_color).transpose()?;
            if color != current.color {
                next.color = color;
                changed.push("color");
            }
        }
        if let Some(visibility) = patch.visibility
            && visibility != current.visibility
        {
            next.visibility = visibility;
            changed.push("visibility");
        }
        if let Some(state) = patch.state
            && state != current.state
        {
            next.state = state;
            changed.push("state");
        }
        if let Some(team_id) = patch.team_id
            && team_id != current.team_id
        {
            next.team_id = team_id;
            changed.push("teamId");
        }
        if let Some(lead) = &patch.lead_user_id
            && *lead != current.lead_user_id
        {
            if let Some(lead) = lead {
                ensure_workspace_members(&mut tx, current.workspace_id, std::slice::from_ref(lead))
                    .await?;
                upsert_member(
                    &mut tx,
                    current.workspace_id,
                    current.id,
                    lead,
                    ProjectMemberRole::Lead,
                    &viewer.user_id,
                )
                .await?;
            }
            next.lead_user_id = lead.clone();
            changed.push("leadUserId");
        }
        if let Some(start) = patch.start_date
            && start != current.start_date
        {
            next.start_date = start;
            changed.push("startDate");
        }
        if let Some(target) = patch.target_date
            && target != current.target_date
        {
            next.target_date = target;
            changed.push("targetDate");
        }
        validate_dates(next.start_date, next.target_date)?;
        if changed.is_empty() {
            tx.commit().await?;
            return Ok(current);
        }

        if next.key != current.key {
            // Old identifiers keep resolving (edge case 3): one statement
            // whatever the project size.
            sqlx::query(
                "INSERT INTO task_identifier_aliases (workspace_id, project_key, number, task_id)
                 SELECT workspace_id, $2, number, id FROM tasks WHERE project_id = $1
                 ON CONFLICT (workspace_id, project_key, number) DO UPDATE SET task_id = EXCLUDED.task_id",
            )
            .bind(current.id)
            .bind(&current.key)
            .execute(&mut *tx)
            .await?;
        }
        let updated: ProjectRow = sqlx::query_as(&format!(
            "UPDATE projects AS p SET key = $2, name = $3, description = $4, icon = $5, color = $6,
                    visibility = $7, state = $8, team_id = $9, lead_user_id = $10,
                    start_date = $11, target_date = $12, updated_at = now(), version = version + 1
              WHERE id = $1
             RETURNING {PROJECT_COLUMNS}"
        ))
        .bind(current.id)
        .bind(&next.key)
        .bind(&next.name)
        .bind(&next.description)
        .bind(&next.icon)
        .bind(&next.color)
        .bind(next.visibility)
        .bind(next.state)
        .bind(next.team_id)
        .bind(&next.lead_user_id)
        .bind(next.start_date)
        .bind(next.target_date)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| {
            on_unique_violation(
                error,
                "PROJECT_KEY_TAKEN",
                "Another project of this workspace already uses this key.",
            )
        })?;
        if changed.contains(&"description") {
            replace_mentions(
                &mut tx,
                &MentionSource {
                    workspace_id: updated.workspace_id,
                    source_kind: "project_description",
                    source_id: updated.id,
                    container_kind: "project",
                    container_id: updated.id,
                    author_id: &viewer.user_id,
                },
                &updated.description,
            )
            .await?;
        }
        let event = record(
            &mut tx,
            updated.workspace_id,
            task_events::PROJECT_UPDATED,
            json!({
                "projectId": updated.id,
                "fields": changed,
                "previousKey": (next.key != current.key).then_some(&current.key),
                "visibility": updated.visibility,
                "actorId": viewer.user_id,
            }),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(updated)
    }

    /// Archives (`archived = true`) or unarchives a project. Permission:
    /// `project:archive`. Archived projects stay readable; no new tasks.
    pub async fn set_project_archived(
        &self,
        viewer: &Viewer,
        project_id: Uuid,
        archived: bool,
    ) -> Result<ProjectRow, AppError> {
        let mut tx = self.db.begin().await?;
        let current = self
            .project_with(&mut tx, viewer, project_id, PROJECT_ARCHIVE, true)
            .await?;
        if current.archived_at.is_some() == archived {
            tx.commit().await?;
            return Ok(current);
        }
        let updated: ProjectRow = sqlx::query_as(&format!(
            "UPDATE projects AS p SET archived_at = CASE WHEN $2 THEN now() END,
                    updated_at = now(), version = version + 1
              WHERE id = $1 RETURNING {PROJECT_COLUMNS}"
        ))
        .bind(project_id)
        .bind(archived)
        .fetch_one(&mut *tx)
        .await?;
        let kind = if archived {
            task_events::PROJECT_ARCHIVED
        } else {
            task_events::PROJECT_UNARCHIVED
        };
        let event = record(
            &mut tx,
            updated.workspace_id,
            kind,
            json!({ "projectId": updated.id, "actorId": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(updated)
    }

    /// Soft-deletes a project and its live tasks (same timestamp, so a
    /// restore brings back exactly those). Permission: `project:delete`.
    pub async fn delete_project(&self, viewer: &Viewer, project_id: Uuid) -> Result<(), AppError> {
        let mut tx = self.db.begin().await?;
        let project = self
            .project_with(&mut tx, viewer, project_id, PROJECT_DELETE, true)
            .await?;
        sqlx::query(
            "WITH stamp AS (SELECT now() AS at)
             UPDATE tasks SET deleted_at = (SELECT at FROM stamp), deleted_by = $2
              WHERE project_id = $1 AND deleted_at IS NULL",
        )
        .bind(project_id)
        .bind(&viewer.user_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE projects SET deleted_at = now(), deleted_by = $2, updated_at = now(),
                    version = version + 1
              WHERE id = $1",
        )
        .bind(project_id)
        .bind(&viewer.user_id)
        .execute(&mut *tx)
        .await?;
        let event = record(
            &mut tx,
            project.workspace_id,
            task_events::PROJECT_DELETED,
            json!({ "projectId": project.id, "actorId": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(())
    }

    /// May the viewer restore this deleted project? A deleted project is no
    /// longer a scope of the access engine, so the check runs where the
    /// project lived: `project:delete` on its team (or the workspace) for a
    /// workspace-visible project, `project:manage_any` for a private one
    /// (the privacy rule: grants above a private project do not reach it,
    /// `manage_any` does). Viewers who could not see the private project get
    /// NOT_FOUND.
    async fn require_restore(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        deleted: &ProjectRow,
    ) -> Result<(), AppError> {
        let workspace_id = deleted.workspace_id;
        let parent = match deleted.team_id {
            Some(team_id) => Scope::Team {
                workspace_id,
                team_id,
            },
            None => Scope::Workspace(workspace_id),
        };
        let (permission, scope) = match deleted.visibility {
            ProjectVisibility::Workspace => (PROJECT_DELETE, parent),
            ProjectVisibility::Private => (PROJECT_MANAGE_ANY, Scope::Workspace(workspace_id)),
        };
        let decision = self.authorizer.check(viewer, permission, scope).await?;
        if decision == Decision::Allow {
            return Ok(());
        }
        let is_member = Self::member_role(connection, deleted.id, &viewer.user_id)
            .await?
            .is_some();
        let hidden = decision == Decision::DenyNotMember
            || (deleted.visibility == ProjectVisibility::Private && !is_member);
        enforce(
            if hidden {
                Decision::DenyNotMember
            } else {
                Decision::DenyMissingPermission(PROJECT_DELETE)
            },
            "Project",
        )
    }

    /// Restores a deleted project and the tasks deleted with it.
    /// Permission: `project:delete`. Fails with `PROJECT_KEY_TAKEN` when a
    /// live project took the key meanwhile.
    pub async fn restore_project(
        &self,
        viewer: &Viewer,
        project_id: Uuid,
    ) -> Result<ProjectRow, AppError> {
        let mut tx = self.db.begin().await?;
        let deleted: ProjectRow = sqlx::query_as(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects p
              WHERE p.id = $1 AND p.deleted_at IS NOT NULL FOR UPDATE"
        ))
        .bind(project_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Project not found.".into()))?;
        self.require_restore(&mut tx, viewer, &deleted).await?;
        sqlx::query(
            "UPDATE tasks SET deleted_at = NULL, deleted_by = NULL
              WHERE project_id = $1 AND deleted_at = $2",
        )
        .bind(project_id)
        .bind(deleted.deleted_at)
        .execute(&mut *tx)
        .await?;
        let restored: ProjectRow = sqlx::query_as(&format!(
            "UPDATE projects AS p SET deleted_at = NULL, deleted_by = NULL, updated_at = now(),
                    version = version + 1
              WHERE id = $1 RETURNING {PROJECT_COLUMNS}"
        ))
        .bind(project_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| {
            on_unique_violation(
                error,
                "PROJECT_KEY_TAKEN",
                "Another project now uses this key; rename it before restoring this one.",
            )
        })?;
        let event = record(
            &mut tx,
            restored.workspace_id,
            task_events::PROJECT_RESTORED,
            json!({ "projectId": restored.id, "actorId": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(restored)
    }

    /// Adds members (or changes their role) and removes others.
    /// Permission: `project:manage_members`. Added users must be workspace
    /// members.
    pub async fn set_project_members(
        &self,
        viewer: &Viewer,
        project_id: Uuid,
        add: Vec<(String, ProjectMemberRole)>,
        remove: Vec<String>,
    ) -> Result<ProjectRow, AppError> {
        let mut tx = self.db.begin().await?;
        let project = self
            .project_with(&mut tx, viewer, project_id, PROJECT_MANAGE_MEMBERS, true)
            .await?;
        let added_ids: Vec<String> = add.iter().map(|(id, _)| id.clone()).collect();
        ensure_workspace_members(&mut tx, project.workspace_id, &added_ids).await?;
        let previous: HashSet<String> =
            sqlx::query_scalar("SELECT user_id FROM project_members WHERE project_id = $1")
                .bind(project_id)
                .fetch_all(&mut *tx)
                .await?
                .into_iter()
                .collect();
        for (user_id, role) in &add {
            upsert_member(
                &mut tx,
                project.workspace_id,
                project.id,
                user_id,
                *role,
                &viewer.user_id,
            )
            .await?;
        }
        if !remove.is_empty() {
            remove_members(
                &mut tx,
                project.workspace_id,
                project.id,
                &remove,
                &viewer.user_id,
            )
            .await?;
        }
        let newly_added: Vec<&String> = added_ids
            .iter()
            .filter(|id| !previous.contains(*id) && !remove.contains(id))
            .collect();
        let event = record(
            &mut tx,
            project.workspace_id,
            task_events::PROJECT_MEMBERS_CHANGED,
            json!({
                "projectId": project.id,
                "added": add.iter().map(|(id, role)| json!({ "userId": id, "role": role })).collect::<Vec<_>>(),
                "newMemberIds": newly_added,
                "removedUserIds": remove,
                "actorId": viewer.user_id,
            }),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(project)
    }

    /// Replaces a project's workflow. Permission: `project:manage_workflow`.
    ///
    /// Statuses kept by id are updated in place; new ones are created;
    /// existing ones missing from the list are deleted and their tasks move
    /// to the given replacement (`STATUS_IN_USE` without one). Transitions
    /// are replaced as a whole and may only name statuses that already
    /// exist (a new status gets its id from this call; add its transitions
    /// with a second call).
    pub async fn set_workflow(
        &self,
        viewer: &Viewer,
        project_id: Uuid,
        change: WorkflowChange,
    ) -> Result<ProjectRow, AppError> {
        rules::validate_workflow(&change.statuses)?;
        let mut tx = self.db.begin().await?;
        let project = self
            .project_with(&mut tx, viewer, project_id, PROJECT_MANAGE_WORKFLOW, true)
            .await?;
        let current = self.statuses(&mut tx, project_id).await?;
        let current_ids: HashSet<Uuid> = current.iter().map(|s| s.id).collect();
        let kept_ids: HashSet<Uuid> = change.statuses.iter().filter_map(|s| s.id).collect();
        if let Some(unknown) = kept_ids.iter().find(|id| !current_ids.contains(id)) {
            return Err(rule(
                "STATUS_NOT_IN_PROJECT",
                format!("The status {unknown} does not belong to this project."),
            ));
        }
        let deleted: Vec<Uuid> = current
            .iter()
            .map(|s| s.id)
            .filter(|id| !kept_ids.contains(id))
            .collect();
        let replacements: HashMap<Uuid, Uuid> = change.replacements.iter().copied().collect();
        for (from, to) in &replacements {
            if !deleted.contains(from) || !kept_ids.contains(to) {
                return Err(rule(
                    "STATUS_NOT_IN_PROJECT",
                    "Replacements map a deleted status of this project to a status that is kept.",
                ));
            }
        }
        for (from, to) in &change.transitions {
            if !kept_ids.contains(from) || !kept_ids.contains(to) || from == to {
                return Err(rule(
                    "STATUS_NOT_IN_PROJECT",
                    "Transitions connect two different statuses that are kept in this workflow.",
                ));
            }
        }

        // Move tasks out of deleted statuses first.
        let activity = Activity::new(project.workspace_id, Some(&viewer.user_id));
        let mut touched_parents: HashSet<Uuid> = HashSet::new();
        for status in &deleted {
            let in_use: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
                "SELECT id, parent_task_id FROM tasks WHERE status_id = $1 AND deleted_at IS NULL",
            )
            .bind(status)
            .fetch_all(&mut *tx)
            .await?;
            let has_any_task: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM tasks WHERE status_id = $1)")
                    .bind(status)
                    .fetch_one(&mut *tx)
                    .await?;
            if !has_any_task {
                continue;
            }
            let Some(replacement) = replacements.get(status) else {
                return Err(rule(
                    "STATUS_IN_USE",
                    "Some tasks still use a status you are deleting: choose a replacement status for them.",
                ));
            };
            // Deleted tasks move too: they may be restored later.
            sqlx::query("UPDATE tasks SET status_id = $2 WHERE status_id = $1")
                .bind(status)
                .bind(replacement)
                .execute(&mut *tx)
                .await?;
            for (task_id, parent) in in_use {
                activity
                    .field_changed(
                        &mut tx,
                        task_id,
                        "status",
                        json!(status),
                        json!(replacement),
                    )
                    .await?;
                touched_parents.extend(parent);
            }
        }
        // Soft-delete removed statuses (their names stay for "Deleted
        // status" labels), then free the names and the default flag of the
        // kept ones before writing the final values, so swapping two names
        // or the default never trips a unique index.
        if !deleted.is_empty() {
            sqlx::query(
                "UPDATE workflow_statuses SET deleted_at = now(), updated_at = now(), is_default = false
                  WHERE id = ANY($1)",
            )
            .bind(&deleted)
            .execute(&mut *tx)
            .await?;
        }
        let kept: Vec<Uuid> = kept_ids.iter().copied().collect();
        sqlx::query(
            "UPDATE workflow_statuses SET is_default = false, name = id::text WHERE id = ANY($1)",
        )
        .bind(&kept)
        .execute(&mut *tx)
        .await?;
        for (position, status) in change.statuses.iter().enumerate() {
            let color = rules::validate_color(&status.color)?;
            match status.id {
                Some(id) => {
                    sqlx::query(
                        "UPDATE workflow_statuses SET name = $2, category = $3, color = $4,
                                description = $5, position = $6, is_default = $7, updated_at = now()
                          WHERE id = $1",
                    )
                    .bind(id)
                    .bind(status.name.trim())
                    .bind(status.category)
                    .bind(&color)
                    .bind(&status.description)
                    .bind(position as i32)
                    .bind(status.is_default)
                    .execute(&mut *tx)
                    .await?;
                    for parent in sync_task_categories(&mut tx, id).await? {
                        touched_parents.extend(parent);
                    }
                }
                None => {
                    sqlx::query(
                        "INSERT INTO workflow_statuses
                             (workspace_id, project_id, name, category, color, description, position, is_default)
                         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                    )
                    .bind(project.workspace_id)
                    .bind(project_id)
                    .bind(status.name.trim())
                    .bind(status.category)
                    .bind(&color)
                    .bind(&status.description)
                    .bind(position as i32)
                    .bind(status.is_default)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
        for parent in touched_parents {
            refresh_parent_counters(&mut tx, Some(parent)).await?;
        }
        sqlx::query("DELETE FROM workflow_transitions WHERE project_id = $1")
            .bind(project_id)
            .execute(&mut *tx)
            .await?;
        for (from, to) in &change.transitions {
            sqlx::query(
                "INSERT INTO workflow_transitions (project_id, from_status_id, to_status_id)
                 VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            )
            .bind(project_id)
            .bind(from)
            .bind(to)
            .execute(&mut *tx)
            .await?;
        }
        let event = record(
            &mut tx,
            project.workspace_id,
            task_events::PROJECT_WORKFLOW_CHANGED,
            json!({
                "projectId": project.id,
                "deletedStatusIds": deleted,
                "transitionCount": change.transitions.len(),
                "actorId": viewer.user_id,
            }),
        )
        .await?;
        let project: ProjectRow = sqlx::query_as(&format!(
            "UPDATE projects AS p SET updated_at = now(), version = version + 1
              WHERE id = $1 RETURNING {PROJECT_COLUMNS}"
        ))
        .bind(project_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(project)
    }

    /// Moves a project in the sidebar order, right after `after` (first when
    /// `None`). Permission: `project:update`.
    pub async fn reorder_project(
        &self,
        viewer: &Viewer,
        project_id: Uuid,
        after: Option<Uuid>,
    ) -> Result<ProjectRow, AppError> {
        let mut tx = self.db.begin().await?;
        let project = self
            .project_with(&mut tx, viewer, project_id, PROJECT_UPDATE, true)
            .await?;
        let before_key: Option<String> = match after {
            Some(after) => Some(
                sqlx::query_scalar(
                    "SELECT sort_order FROM projects
                      WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL",
                )
                .bind(after)
                .bind(project.workspace_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("Project not found.".into()))?,
            ),
            None => None,
        };
        let next_key: Option<String> = sqlx::query_scalar(
            "SELECT min(sort_order) FROM projects
              WHERE workspace_id = $1 AND deleted_at IS NULL AND id <> $2
                AND ($3::text IS NULL OR sort_order > $3)",
        )
        .bind(project.workspace_id)
        .bind(project_id)
        .bind(&before_key)
        .fetch_one(&mut *tx)
        .await?;
        let key = ordering::key_between(before_key.as_deref(), next_key.as_deref());
        let updated: ProjectRow = sqlx::query_as(&format!(
            "UPDATE projects AS p SET sort_order = $2, updated_at = now(), version = version + 1
              WHERE id = $1 RETURNING {PROJECT_COLUMNS}"
        ))
        .bind(project_id)
        .bind(&key)
        .fetch_one(&mut *tx)
        .await?;
        if ordering::needs_rebalance(&key) {
            rebalance_projects(&mut tx, project.workspace_id).await?;
        }
        let event = record(
            &mut tx,
            project.workspace_id,
            task_events::PROJECT_UPDATED,
            json!({ "projectId": project.id, "fields": ["sortOrder"], "visibility": project.visibility, "actorId": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(updated)
    }

    // ---------------------------------------------------------------- reads

    /// A project the viewer may see (`project:view`).
    pub async fn project(&self, viewer: &Viewer, project_id: Uuid) -> Result<ProjectRow, AppError> {
        let mut connection = self.db.acquire().await?;
        self.project_with(&mut connection, viewer, project_id, PROJECT_VIEW, false)
            .await
    }

    /// A project by its key (`project:view`).
    pub async fn project_by_key(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        key: &str,
    ) -> Result<ProjectRow, AppError> {
        let key = validate_project_key(key)
            .map_err(|_| AppError::NotFound("Project not found.".into()))?;
        let mut connection = self.db.acquire().await?;
        let id: Uuid = sqlx::query_scalar(
            "SELECT id FROM projects WHERE workspace_id = $1 AND key = $2 AND deleted_at IS NULL",
        )
        .bind(workspace_id)
        .bind(&key)
        .fetch_optional(&mut *connection)
        .await?
        .ok_or_else(|| AppError::NotFound("Project not found.".into()))?;
        self.project_with(&mut connection, viewer, id, PROJECT_VIEW, false)
            .await
    }

    /// Projects of a workspace the viewer can see, in manual order.
    // One parameter per `projects` field argument, passed straight
    // through from the resolver.
    #[allow(clippy::too_many_arguments)]
    pub async fn list_projects(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        team_id: Option<Uuid>,
        include_archived: bool,
        search: Option<&str>,
        first: Option<i32>,
        after: Option<&str>,
    ) -> Result<Page<ProjectRow>, AppError> {
        // Which projects grant `project:view` (spec 01, 7.1): every
        // workspace-visible one plus some, or only those granted directly
        // and the workspace-visible projects of granted teams.
        let visible = self
            .authorizer
            .visible(
                viewer,
                workspace_id,
                PROJECT_VIEW,
                ScopeTypeOrResource::Project,
            )
            .await?;
        let (all_open, granted_ids) = match visible {
            Visibility::None => return Err(AppError::NotFound("Workspace not found.".into())),
            Visibility::AllPublicPlus(ids) => (true, ids),
            Visibility::Only(ids) => (false, ids),
        };
        // `project:manage_any` lists private projects too (content hidden).
        let manage_any = workspace_grant(self.authorizer, viewer, workspace_id, PROJECT_MANAGE_ANY)
            .await?
            == Some(true);
        let limit = cursor::page_size(first)?;
        let after = after.map(|c| cursor::decode("projects", c)).transpose()?;

        let mut query: QueryBuilder<Postgres> = QueryBuilder::new(format!(
            "SELECT {PROJECT_COLUMNS} FROM projects p WHERE p.deleted_at IS NULL AND p.workspace_id = "
        ));
        query.push_bind(workspace_id);
        query.push(" AND ((p.visibility = 'workspace' AND (");
        query.push_bind(all_open);
        query.push(" OR p.team_id = ANY(");
        query.push_bind(granted_ids.clone());
        query.push("))) OR p.id = ANY(");
        query.push_bind(granted_ids);
        query.push(") OR (p.visibility = 'private' AND ");
        query.push_bind(manage_any);
        query.push(") OR EXISTS (SELECT 1 FROM project_members pm WHERE pm.project_id = p.id AND pm.user_id = ");
        query.push_bind(viewer.user_id.clone());
        query.push("))");
        if !include_archived {
            query.push(" AND p.archived_at IS NULL");
        }
        if let Some(team_id) = team_id {
            query.push(" AND p.team_id = ");
            query.push_bind(team_id);
        }
        if let Some(search) = search.map(str::trim).filter(|s| !s.is_empty()) {
            let pattern = format!("%{}%", search.replace('%', "\\%").replace('_', "\\_"));
            query.push(" AND (p.name ILIKE ");
            query.push_bind(pattern.clone());
            query.push(" OR p.key ILIKE ");
            query.push_bind(pattern);
            query.push(")");
        }
        if let Some(after) = &after {
            query.push(" AND (p.sort_order, p.id) > (");
            query.push_bind(after.key.clone().unwrap_or_default());
            query.push(", ");
            query.push_bind(after.id);
            query.push(")");
        }
        query.push(" ORDER BY p.sort_order, p.id LIMIT ");
        query.push_bind((limit + 1) as i64);
        let mut rows: Vec<ProjectRow> = query.build_query_as().fetch_all(self.db).await?;
        let has_next_page = rows.len() > limit;
        rows.truncate(limit);
        Ok(Page {
            items: rows
                .into_iter()
                .map(|p| (cursor::encode("projects", Some(&p.sort_order), p.id), p))
                .collect(),
            has_next_page,
            has_previous_page: after.is_some(),
        })
    }

    /// Live statuses of a project in workflow order.
    pub async fn statuses(
        &self,
        connection: &mut PgConnection,
        project_id: Uuid,
    ) -> Result<Vec<StatusRow>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {STATUS_COLUMNS} FROM workflow_statuses
              WHERE project_id = $1 AND deleted_at IS NULL ORDER BY position, id"
        ))
        .bind(project_id)
        .fetch_all(connection)
        .await?)
    }

    /// Live statuses of a project (own connection).
    pub async fn project_statuses(&self, project_id: Uuid) -> Result<Vec<StatusRow>, AppError> {
        let mut connection = self.db.acquire().await?;
        self.statuses(&mut connection, project_id).await
    }

    /// A status by id, even deleted (tasks always point at a status).
    pub async fn status(&self, status_id: Uuid) -> Result<StatusRow, AppError> {
        sqlx::query_as(&format!(
            "SELECT {STATUS_COLUMNS} FROM workflow_statuses WHERE id = $1"
        ))
        .bind(status_id)
        .fetch_optional(self.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Status not found.".into()))
    }

    /// Number of live tasks in a status.
    pub async fn status_task_count(&self, status_id: Uuid) -> Result<i64, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM tasks WHERE status_id = $1 AND deleted_at IS NULL",
        )
        .bind(status_id)
        .fetch_one(self.db)
        .await?)
    }

    /// Allowed transitions of a project (empty = everything allowed).
    pub async fn transitions(
        &self,
        connection: &mut PgConnection,
        project_id: Uuid,
    ) -> Result<Vec<TransitionRow>, AppError> {
        Ok(sqlx::query_as(
            "SELECT from_status_id, to_status_id FROM workflow_transitions WHERE project_id = $1",
        )
        .bind(project_id)
        .fetch_all(connection)
        .await?)
    }

    /// Transitions of a project (own connection).
    pub async fn project_transitions(
        &self,
        project_id: Uuid,
    ) -> Result<Vec<TransitionRow>, AppError> {
        let mut connection = self.db.acquire().await?;
        self.transitions(&mut connection, project_id).await
    }

    /// Members of a project, by user id.
    pub async fn project_members(
        &self,
        project_id: Uuid,
        first: Option<i32>,
        after: Option<&str>,
    ) -> Result<Page<ProjectMemberRow>, AppError> {
        let limit = cursor::page_size(first)?;
        let after = after
            .map(|c| cursor::decode("project_members", c))
            .transpose()?;
        let mut rows: Vec<ProjectMemberRow> = sqlx::query_as(
            "SELECT user_id, role, added_at FROM project_members
              WHERE project_id = $1 AND ($2::text IS NULL OR user_id > $2)
              ORDER BY user_id LIMIT $3",
        )
        .bind(project_id)
        .bind(after.as_ref().and_then(|c| c.key.clone()))
        .bind((limit + 1) as i64)
        .fetch_all(self.db)
        .await?;
        let has_next_page = rows.len() > limit;
        rows.truncate(limit);
        Ok(Page {
            items: rows
                .into_iter()
                .map(|m| {
                    (
                        cursor::encode("project_members", Some(&m.user_id), Uuid::nil()),
                        m,
                    )
                })
                .collect(),
            has_next_page,
            has_previous_page: after.is_some(),
        })
    }

    /// Task counts per category, for progress bars.
    pub async fn project_progress(&self, project_id: Uuid) -> Result<ProjectProgress, AppError> {
        let rows: Vec<(StatusCategory, i64)> = sqlx::query_as(
            "SELECT status_category, count(*) FROM tasks
              WHERE project_id = $1 AND deleted_at IS NULL GROUP BY status_category",
        )
        .bind(project_id)
        .fetch_all(self.db)
        .await?;
        let mut progress = ProjectProgress::default();
        for (category, count) in rows {
            match category {
                StatusCategory::Backlog => progress.backlog = count,
                StatusCategory::Unstarted => progress.unstarted = count,
                StatusCategory::Started => progress.started = count,
                StatusCategory::Completed => progress.completed = count,
                StatusCategory::Canceled => progress.canceled = count,
            }
        }
        Ok(progress)
    }

    /// Permission names the viewer holds in a project, for UI gating.
    pub async fn project_permissions(
        &self,
        viewer: &Viewer,
        project: &ProjectRow,
    ) -> Result<Vec<&'static str>, AppError> {
        permissions_in_project(self.authorizer, viewer, project).await
    }
}

/// Rewrites the manual order of every project of a workspace with short keys.
async fn rebalance_projects(
    connection: &mut PgConnection,
    workspace_id: Uuid,
) -> Result<(), AppError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM projects WHERE workspace_id = $1 AND deleted_at IS NULL
          ORDER BY sort_order, id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *connection)
    .await?;
    let keys = ordering::evenly_spaced_keys(ids.len());
    sqlx::query(
        "UPDATE projects p SET sort_order = k.key
           FROM unnest($1::uuid[], $2::text[]) AS k(id, key) WHERE p.id = k.id",
    )
    .bind(&ids)
    .bind(&keys)
    .execute(connection)
    .await?;
    Ok(())
}

/// JSON form of an optional value for activity rows.
pub(crate) fn json_or_null<T: serde::Serialize>(value: Option<T>) -> Value {
    value.map_or(Value::Null, |v| json!(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_names_are_trimmed_and_checked() {
        assert_eq!(validate_project_name("  Web  ").unwrap(), "Web");
        for bad in ["", "  ", "a\nb", &"x".repeat(121)] {
            assert_eq!(
                validate_project_name(bad).unwrap_err().code(),
                "INVALID_PROJECT_NAME"
            );
        }
    }

    #[test]
    fn dates_must_be_ordered() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d);
        assert!(validate_dates(day(1), day(2)).is_ok());
        assert!(validate_dates(day(2), None).is_ok());
        assert_eq!(
            validate_dates(day(3), day(2)).unwrap_err().code(),
            "INVALID_DATES"
        );
    }

    #[test]
    fn progress_totals_every_category() {
        let progress = ProjectProgress {
            backlog: 1,
            unstarted: 2,
            started: 3,
            completed: 4,
            canceled: 5,
        };
        assert_eq!(progress.total(), 15);
    }
}
