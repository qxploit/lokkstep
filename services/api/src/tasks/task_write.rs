//! Task mutations: create, field updates (single and batch), manual order,
//! moves between projects, delete and restore, assignees, labels,
//! relations and subscriptions.
//!
//! All field changes go through one function, [`TasksService::apply_change`],
//! so `updateTask`, `updateTasks`, `moveTask`, `setTaskAssignees` and
//! `setTaskLabels` share the same validation, activity rows and events.

use std::collections::{HashMap, HashSet};

use chrono::{NaiveDate, Utc};
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    TasksService,
    events::{self as task_events, record},
    history::{
        Activity, MentionSource, auto_subscribe, convert_identifiers, refresh_parent_counters,
        replace_mentions,
    },
    identifiers::format_identifier,
    model::{
        ProjectRow, RelationRow, STATUS_COLUMNS, StatusCategory, StatusRow, TaskRelationDirection,
        TaskRelationKind, TaskRow,
    },
    ordering,
    projects::json_or_null,
    rule,
    rules::{self, MAX_ASSIGNEES, MAX_BATCH},
    version_conflict,
};
use crate::{
    AppError,
    auth::Viewer,
    events::DomainEvent,
    permissions::{Decision, Permission},
};

/// How long the creator of a task may delete it with only `task:create`.
pub const CREATOR_DELETE_WINDOW_MINUTES: i64 = 10;
/// Largest estimate (NUMERIC(6, 2)).
const MAX_ESTIMATE: f64 = 9999.99;

/// Fields of a new task (`createTask`).
#[derive(Debug, Clone, Default)]
pub struct NewTask {
    pub project_id: Uuid,
    pub title: String,
    pub description: Option<String>,
    /// The project's default status when `None`.
    pub status_id: Option<Uuid>,
    pub priority: i16,
    pub assignee_ids: Vec<String>,
    pub label_ids: Vec<Uuid>,
    pub start_date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    pub estimate: Option<f64>,
    pub parent_task_id: Option<Uuid>,
    /// Place right after this task in manual order (end of list when `None`).
    pub after_task_id: Option<Uuid>,
    /// Client-generated id: a retried call returns the task created first.
    pub client_mutation_id: Option<String>,
}

/// A change to one task. `None` leaves a field alone; `Some(None)` clears
/// an optional field.
#[derive(Debug, Clone, Default)]
pub struct TaskChange {
    pub expected_version: Option<i32>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub status_id: Option<Uuid>,
    /// Bypass the project's transitions (`project:manage_workflow`).
    pub force: bool,
    pub priority: Option<i16>,
    pub start_date: Option<Option<NaiveDate>>,
    pub due_date: Option<Option<NaiveDate>>,
    pub estimate: Option<Option<f64>>,
    pub parent_task_id: Option<Option<Uuid>>,
    pub add_assignees: Vec<String>,
    pub remove_assignees: Vec<String>,
    pub add_labels: Vec<Uuid>,
    pub remove_labels: Vec<Uuid>,
}

impl TaskChange {
    /// Does it touch plain task fields (anything but assignees)?
    fn touches_fields(&self) -> bool {
        self.title.is_some()
            || self.description.is_some()
            || self.status_id.is_some()
            || self.priority.is_some()
            || self.start_date.is_some()
            || self.due_date.is_some()
            || self.estimate.is_some()
            || self.parent_task_id.is_some()
            || !self.add_labels.is_empty()
            || !self.remove_labels.is_empty()
    }
}

/// Manual order and board moves (`moveTask`).
#[derive(Debug, Clone, Default)]
pub struct TaskMove {
    pub after_task_id: Option<Uuid>,
    pub before_task_id: Option<Uuid>,
    pub status_id: Option<Uuid>,
    /// Board column by assignee: the task gets exactly this assignee.
    pub assignee_id: Option<String>,
    pub priority: Option<i16>,
}

// ---------------------------------------------------------------- validation

/// Trims and checks a task title (1 to 500 characters, one line).
pub fn validate_title(raw: &str) -> Result<String, AppError> {
    let title = raw.trim();
    if title.is_empty() || title.chars().count() > 500 || title.contains(['\n', '\r']) {
        return Err(rule(
            "INVALID_TITLE",
            "A task title has 1 to 500 characters, on one line.",
        ));
    }
    Ok(title.to_string())
}

fn validate_description(text: &str) -> Result<(), AppError> {
    if text.len() > 200_000 {
        return Err(rule(
            "TEXT_TOO_LONG",
            "A task description can be at most 200 KB.",
        ));
    }
    Ok(())
}

fn validate_estimate(estimate: Option<f64>) -> Result<(), AppError> {
    if let Some(estimate) = estimate
        && !(0.0..=MAX_ESTIMATE).contains(&estimate)
    {
        return Err(rule(
            "INVALID_ESTIMATE",
            "An estimate is a number from 0 to 9999.99.",
        ));
    }
    Ok(())
}

fn validate_task_dates(start: Option<NaiveDate>, due: Option<NaiveDate>) -> Result<(), AppError> {
    if let (Some(start), Some(due)) = (start, due)
        && start > due
    {
        return Err(rule(
            "INVALID_DATES",
            "The start date must be on or before the due date.",
        ));
    }
    Ok(())
}

fn check_priority(priority: i16) -> Result<i16, AppError> {
    if (0..=4).contains(&priority) {
        Ok(priority)
    } else {
        Err(rule("INVALID_PRIORITY", "Priorities go from 0 to 4."))
    }
}

/// `completed_at` / `canceled_at` after moving into `category`.
fn lifecycle_stamps(
    category: StatusCategory,
    task: Option<&TaskRow>,
) -> (Option<chrono::DateTime<Utc>>, Option<chrono::DateTime<Utc>>) {
    let now = Utc::now();
    let keep = |current: Option<chrono::DateTime<Utc>>| Some(current.unwrap_or(now));
    match category {
        StatusCategory::Completed => (keep(task.and_then(|t| t.completed_at)), None),
        StatusCategory::Canceled => (None, keep(task.and_then(|t| t.canceled_at))),
        _ => (None, None),
    }
}

// ------------------------------------------------------------ SQL helpers

/// A live status of the project (`STATUS_NOT_IN_PROJECT` otherwise).
async fn status_in_project(
    connection: &mut PgConnection,
    project_id: Uuid,
    status_id: Uuid,
) -> Result<StatusRow, AppError> {
    sqlx::query_as(&format!(
        "SELECT {STATUS_COLUMNS} FROM workflow_statuses
          WHERE id = $1 AND project_id = $2 AND deleted_at IS NULL"
    ))
    .bind(status_id)
    .bind(project_id)
    .fetch_optional(connection)
    .await?
    .ok_or_else(|| {
        rule(
            "STATUS_NOT_IN_PROJECT",
            "This status does not belong to the task's project.",
        )
    })
}

/// The project's default status.
async fn default_status(
    connection: &mut PgConnection,
    project_id: Uuid,
) -> Result<StatusRow, AppError> {
    sqlx::query_as(&format!(
        "SELECT {STATUS_COLUMNS} FROM workflow_statuses
          WHERE project_id = $1 AND deleted_at IS NULL
          ORDER BY is_default DESC, position LIMIT 1"
    ))
    .bind(project_id)
    .fetch_optional(connection)
    .await?
    .ok_or_else(|| rule("WORKFLOW_INCOMPLETE", "This project has no statuses."))
}

/// Reserves the next task number of a project. The row lock taken by the
/// UPDATE serialises concurrent creations, so numbers never repeat or skip.
async fn allocate_number(connection: &mut PgConnection, project_id: Uuid) -> Result<i64, AppError> {
    Ok(sqlx::query_scalar(
        "UPDATE projects SET next_task_number = next_task_number + 1
          WHERE id = $1 RETURNING next_task_number - 1",
    )
    .bind(project_id)
    .fetch_one(connection)
    .await?)
}

/// Sort key at the end of a project's manual order.
async fn end_of_project_key(
    connection: &mut PgConnection,
    project_id: Uuid,
) -> Result<String, AppError> {
    let last: Option<String> = sqlx::query_scalar(
        "SELECT max(sort_order) FROM tasks WHERE project_id = $1 AND deleted_at IS NULL",
    )
    .bind(project_id)
    .fetch_one(connection)
    .await?;
    Ok(ordering::key_between(last.as_deref(), None))
}

/// Sort key right after `after` (or right before `before`) in its project.
async fn key_next_to(
    connection: &mut PgConnection,
    project_id: Uuid,
    moving_task: Option<Uuid>,
    after: Option<Uuid>,
    before: Option<Uuid>,
) -> Result<String, AppError> {
    match (after, before) {
        (Some(after), _) => {
            let low = neighbour_key(connection, project_id, after).await?;
            let high: Option<String> = sqlx::query_scalar(
                "SELECT min(sort_order) FROM tasks
                  WHERE project_id = $1 AND deleted_at IS NULL AND sort_order > $2
                    AND id IS DISTINCT FROM $3",
            )
            .bind(project_id)
            .bind(&low)
            .bind(moving_task)
            .fetch_one(&mut *connection)
            .await?;
            Ok(ordering::key_between(Some(&low), high.as_deref()))
        }
        (None, Some(before)) => {
            let high = neighbour_key(connection, project_id, before).await?;
            let low: Option<String> = sqlx::query_scalar(
                "SELECT max(sort_order) FROM tasks
                  WHERE project_id = $1 AND deleted_at IS NULL AND sort_order < $2
                    AND id IS DISTINCT FROM $3",
            )
            .bind(project_id)
            .bind(&high)
            .bind(moving_task)
            .fetch_one(&mut *connection)
            .await?;
            Ok(ordering::key_between(low.as_deref(), Some(&high)))
        }
        (None, None) => end_of_project_key(connection, project_id).await,
    }
}

/// Sort key of a live task of the project, used as a manual order neighbour.
async fn neighbour_key(
    connection: &mut PgConnection,
    project_id: Uuid,
    task_id: Uuid,
) -> Result<String, AppError> {
    let key: Option<String> = sqlx::query_scalar(
        "SELECT sort_order FROM tasks WHERE id = $1 AND project_id = $2 AND deleted_at IS NULL",
    )
    .bind(task_id)
    .bind(project_id)
    .fetch_optional(connection)
    .await?;
    key.ok_or_else(|| {
        AppError::BadRequest("The neighbour task must be a live task of the same project.".into())
    })
}

/// Rewrites the manual order of a project's tasks with short keys.
async fn rebalance_tasks(connection: &mut PgConnection, project_id: Uuid) -> Result<(), AppError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tasks WHERE project_id = $1 AND deleted_at IS NULL ORDER BY sort_order, id",
    )
    .bind(project_id)
    .fetch_all(&mut *connection)
    .await?;
    let keys = ordering::evenly_spaced_keys(ids.len());
    sqlx::query(
        "UPDATE tasks t SET sort_order = k.key
           FROM unnest($1::uuid[], $2::text[]) AS k(id, key) WHERE t.id = k.id",
    )
    .bind(&ids)
    .bind(&keys)
    .execute(connection)
    .await?;
    Ok(())
}

/// Ancestors of a task as `child -> parent` pairs (bounded walk).
async fn ancestors(
    connection: &mut PgConnection,
    task_id: Uuid,
) -> Result<HashMap<Uuid, Uuid>, AppError> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "WITH RECURSIVE up(id, parent, depth) AS (
             SELECT id, parent_task_id, 0 FROM tasks WHERE id = $1
             UNION ALL
             SELECT t.id, t.parent_task_id, up.depth + 1
               FROM tasks t JOIN up ON t.id = up.parent
              WHERE up.depth < 12)
         SELECT id, parent FROM up WHERE parent IS NOT NULL",
    )
    .bind(task_id)
    .fetch_all(connection)
    .await?;
    Ok(rows.into_iter().collect())
}

/// How many levels of live sub-tasks hang below a task (0 = none).
async fn subtree_height(connection: &mut PgConnection, task_id: Uuid) -> Result<usize, AppError> {
    let height: Option<i32> = sqlx::query_scalar(
        "WITH RECURSIVE down(id, depth) AS (
             SELECT id, 0 FROM tasks WHERE id = $1
             UNION ALL
             SELECT c.id, d.depth + 1 FROM tasks c JOIN down d ON c.parent_task_id = d.id
              WHERE c.deleted_at IS NULL AND d.depth < 12)
         SELECT max(depth) FROM down",
    )
    .bind(task_id)
    .fetch_one(connection)
    .await?;
    Ok(height.unwrap_or(0) as usize)
}

/// Tasks that `closed_task` was blocking and that no other open task blocks
/// any more (they just became unblocked).
async fn newly_unblocked(
    connection: &mut PgConnection,
    closed_task: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT r.target_task_id FROM task_relations r
           JOIN tasks blocked ON blocked.id = r.target_task_id AND blocked.deleted_at IS NULL
          WHERE r.kind = 'blocks' AND r.source_task_id = $1
            AND NOT EXISTS (
                SELECT 1 FROM task_relations other
                  JOIN tasks blocker ON blocker.id = other.source_task_id
                 WHERE other.kind = 'blocks' AND other.target_task_id = r.target_task_id
                   AND blocker.id <> $1 AND blocker.deleted_at IS NULL
                   AND blocker.status_category NOT IN ('completed', 'canceled'))",
    )
    .bind(closed_task)
    .fetch_all(connection)
    .await?)
}

/// `blocks` edges reachable from `start` (source blocks target), for the
/// cycle check.
async fn blocking_edges_from(
    connection: &mut PgConnection,
    start: Uuid,
) -> Result<Vec<(Uuid, Uuid)>, AppError> {
    Ok(sqlx::query_as(
        "WITH RECURSIVE reach(source, target) AS (
             SELECT source_task_id, target_task_id FROM task_relations
              WHERE kind = 'blocks' AND source_task_id = $1
             UNION
             SELECT r.source_task_id, r.target_task_id
               FROM task_relations r JOIN reach ON r.source_task_id = reach.target
              WHERE r.kind = 'blocks')
         SELECT source, target FROM reach",
    )
    .bind(start)
    .fetch_all(connection)
    .await?)
}

fn task_payload(task: &TaskRow, viewer: &Viewer) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("taskId".into(), json!(task.id));
    payload.insert("projectId".into(), json!(task.project_id));
    payload.insert("identifier".into(), json!(task.identifier()));
    payload.insert("actorId".into(), json!(viewer.user_id));
    payload
}

// ----------------------------------------------------------------- use cases

impl TasksService<'_> {
    /// Checks that a user may be assigned in a project (`ASSIGNEE_NO_ACCESS`).
    async fn ensure_assignable(
        &self,
        connection: &mut PgConnection,
        project: &ProjectRow,
        user_ids: &[String],
    ) -> Result<(), AppError> {
        for user_id in user_ids {
            if !self
                .user_can_view_tasks(connection, user_id, project)
                .await?
            {
                return Err(rule(
                    "ASSIGNEE_NO_ACCESS",
                    format!(
                        "The user {user_id} cannot see this project, so they cannot be assigned."
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Checks that labels exist and apply to the project (`LABEL_NOT_APPLICABLE`).
    async fn ensure_labels_apply(
        connection: &mut PgConnection,
        project: &ProjectRow,
        label_ids: &[Uuid],
    ) -> Result<(), AppError> {
        if label_ids.is_empty() {
            return Ok(());
        }
        let applicable: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM labels
              WHERE id = ANY($1) AND workspace_id = $2 AND deleted_at IS NULL
                AND (project_id IS NULL OR project_id = $3)",
        )
        .bind(label_ids)
        .bind(project.workspace_id)
        .bind(project.id)
        .fetch_all(connection)
        .await?;
        if label_ids.iter().any(|id| !applicable.contains(id)) {
            return Err(rule(
                "LABEL_NOT_APPLICABLE",
                "A label does not exist or belongs to another project.",
            ));
        }
        Ok(())
    }

    /// Validates a new parent for `task` and requires `task:update` on it.
    async fn check_new_parent(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        workspace_id: Uuid,
        task_id: Option<Uuid>,
        parent_id: Uuid,
    ) -> Result<(), AppError> {
        let parent = Self::load_task(connection, parent_id, false, false).await?;
        if parent.workspace_id != workspace_id {
            return Err(AppError::NotFound("Task not found.".into()));
        }
        let parent_project = Self::load_project(connection, parent.project_id, false).await?;
        self.require_in_project(
            connection,
            viewer,
            &parent_project,
            Permission::TaskUpdate,
            "Task",
        )
        .await?;
        let parents = ancestors(connection, parent_id).await?;
        let height = match task_id {
            Some(task_id) => subtree_height(connection, task_id).await?,
            None => 0,
        };
        // A new task has a fresh id that cannot be an ancestor.
        rules::check_parent(
            &parents,
            task_id.unwrap_or_else(Uuid::now_v7),
            parent_id,
            height,
        )
    }

    /// Creates a task. Permission: `task:create` in the project, plus
    /// `task:update` on the parent for a sub-task and `task:assign` when
    /// assignees are given.
    pub async fn create_task(&self, viewer: &Viewer, input: NewTask) -> Result<TaskRow, AppError> {
        let mut tx = self.db.begin().await?;
        let (task, events) = self.create_task_in(&mut tx, viewer, input, None).await?;
        tx.commit().await?;
        self.after_commit(events).await;
        Ok(task)
    }

    /// Body of [`Self::create_task`] inside the caller's transaction, so the
    /// task-from-source hook can add its own rows. `source` lands in the
    /// `task.created` payload.
    pub async fn create_task_in(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        input: NewTask,
        source: Option<Value>,
    ) -> Result<(TaskRow, Vec<DomainEvent>), AppError> {
        let title = validate_title(&input.title)?;
        let description = input.description.clone().unwrap_or_default();
        validate_description(&description)?;
        check_priority(input.priority)?;
        validate_task_dates(input.start_date, input.due_date)?;
        validate_estimate(input.estimate)?;
        let mut assignee_ids = input.assignee_ids.clone();
        assignee_ids.dedup();
        if assignee_ids.len() > MAX_ASSIGNEES {
            return Err(rule(
                "TOO_MANY_ASSIGNEES",
                format!("A task can have at most {MAX_ASSIGNEES} assignees."),
            ));
        }
        if let Some(client_id) = &input.client_mutation_id
            && client_id.chars().count() > 100
        {
            return Err(AppError::BadRequest(
                "clientMutationId is at most 100 characters.".into(),
            ));
        }

        let project = self
            .project_with(
                connection,
                viewer,
                input.project_id,
                Permission::TaskCreate,
                // No row lock yet: the number allocation below takes it, so
                // the project row stays locked only for the inserts.
                false,
            )
            .await?;
        if project.archived_at.is_some() {
            return Err(rule(
                "ARCHIVED",
                "This project is archived: unarchive it to add tasks.",
            ));
        }
        // A retried call (same client id) returns the task created first.
        if let Some(client_id) = &input.client_mutation_id {
            let existing: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM tasks WHERE creator_id = $1 AND client_mutation_id = $2",
            )
            .bind(&viewer.user_id)
            .bind(client_id)
            .fetch_optional(&mut *connection)
            .await?;
            if let Some(existing) = existing {
                let task = Self::load_task(connection, existing, true, false).await?;
                return Ok((task, Vec::new()));
            }
        }
        if !assignee_ids.is_empty() {
            self.require_in_project(
                connection,
                viewer,
                &project,
                Permission::TaskAssign,
                "Project",
            )
            .await?;
            self.ensure_assignable(connection, &project, &assignee_ids)
                .await?;
        }
        Self::ensure_labels_apply(connection, &project, &input.label_ids).await?;
        let status = match input.status_id {
            Some(id) => status_in_project(connection, project.id, id).await?,
            None => default_status(connection, project.id).await?,
        };
        if let Some(parent_id) = input.parent_task_id {
            self.check_new_parent(connection, viewer, project.workspace_id, None, parent_id)
                .await?;
        }
        let sort_order = match input.after_task_id {
            Some(after) => key_next_to(connection, project.id, None, Some(after), None).await?,
            None => end_of_project_key(connection, project.id).await?,
        };
        let description =
            convert_identifiers(connection, project.workspace_id, &description).await?;
        let number = allocate_number(connection, project.id).await?;
        let (completed_at, canceled_at) = lifecycle_stamps(status.category, None);
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks (workspace_id, project_id, number, title, description, status_id,
                                status_category, priority, parent_task_id, start_date, due_date,
                                estimate, sort_order, creator_id, client_mutation_id,
                                completed_at, canceled_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12::float8::numeric, $13, $14,
                     $15, $16, $17)
             RETURNING id",
        )
        .bind(project.workspace_id)
        .bind(project.id)
        .bind(number)
        .bind(&title)
        .bind(&description)
        .bind(status.id)
        .bind(status.category)
        .bind(input.priority)
        .bind(input.parent_task_id)
        .bind(input.start_date)
        .bind(input.due_date)
        .bind(input.estimate)
        .bind(&sort_order)
        .bind(&viewer.user_id)
        .bind(&input.client_mutation_id)
        .bind(completed_at)
        .bind(canceled_at)
        .fetch_one(&mut *connection)
        .await?;

        let activity = Activity::new(project.workspace_id, Some(&viewer.user_id));
        let created_kind = if source.is_some() {
            "created_from_source"
        } else {
            "created"
        };
        activity
            .log(
                connection,
                task_id,
                created_kind,
                None,
                None,
                source.clone(),
            )
            .await?;
        for user_id in &assignee_ids {
            sqlx::query(
                "INSERT INTO task_assignees (workspace_id, task_id, user_id, assigned_by)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(project.workspace_id)
            .bind(task_id)
            .bind(user_id)
            .bind(&viewer.user_id)
            .execute(&mut *connection)
            .await?;
        }
        for label_id in &input.label_ids {
            sqlx::query(
                "INSERT INTO task_labels (workspace_id, task_id, label_id) VALUES ($1, $2, $3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(project.workspace_id)
            .bind(task_id)
            .bind(label_id)
            .execute(&mut *connection)
            .await?;
        }
        if let Some(parent) = input.parent_task_id {
            refresh_parent_counters(connection, Some(parent)).await?;
            activity
                .log(
                    connection,
                    parent,
                    "subtask_added",
                    None,
                    None,
                    Some(json!(task_id)),
                )
                .await?;
        }
        auto_subscribe(
            connection,
            project.workspace_id,
            task_id,
            std::slice::from_ref(&viewer.user_id),
            "creator",
        )
        .await?;
        auto_subscribe(
            connection,
            project.workspace_id,
            task_id,
            &assignee_ids,
            "assignee",
        )
        .await?;
        let mentioned = replace_mentions(
            connection,
            &MentionSource {
                workspace_id: project.workspace_id,
                source_kind: "task_description",
                source_id: task_id,
                container_kind: "task",
                container_id: task_id,
                author_id: &viewer.user_id,
            },
            &description,
        )
        .await?;
        auto_subscribe(
            connection,
            project.workspace_id,
            task_id,
            &mentioned,
            "mentioned",
        )
        .await?;

        let task = Self::load_task(connection, task_id, false, false).await?;
        let mut payload = task_payload(&task, viewer);
        payload.insert("assigneeIds".into(), json!(assignee_ids));
        payload.insert("parentTaskId".into(), json!(task.parent_task_id));
        if let Some(source) = source {
            payload.insert("source".into(), source);
        }
        let mut events = vec![
            record(
                connection,
                project.workspace_id,
                task_events::TASK_CREATED,
                Value::Object(payload),
            )
            .await?,
        ];
        if !mentioned.is_empty() {
            let mut payload = task_payload(&task, viewer);
            payload.insert("userIds".into(), json!(mentioned));
            payload.insert("in".into(), json!("description"));
            events.push(
                record(
                    connection,
                    project.workspace_id,
                    task_events::TASK_MENTIONED,
                    Value::Object(payload),
                )
                .await?,
            );
        }
        if ordering::needs_rebalance(&sort_order) {
            rebalance_tasks(connection, project.id).await?;
        }
        Ok((task, events))
    }

    /// Applies a change to one locked task inside a transaction and returns
    /// the events to publish. Permissions: `task:update` for fields and
    /// labels, `task:assign` for assignees, `project:manage_workflow` for a
    /// forced transition.
    pub async fn apply_change(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        task: &TaskRow,
        project: &ProjectRow,
        change: &TaskChange,
        activity: &Activity,
    ) -> Result<Vec<DomainEvent>, AppError> {
        if change.touches_fields() {
            self.require_in_project(connection, viewer, project, Permission::TaskUpdate, "Task")
                .await?;
        }
        let assignees_change =
            !change.add_assignees.is_empty() || !change.remove_assignees.is_empty();
        if assignees_change {
            self.require_in_project(connection, viewer, project, Permission::TaskAssign, "Task")
                .await?;
        }
        if let Some(expected) = change.expected_version
            && expected != task.version
        {
            return Err(version_conflict("task"));
        }
        if change.description.is_some() && change.expected_version.is_none() {
            return Err(AppError::BadRequest(
                "Send expectedVersion with a description edit, so concurrent edits are detected."
                    .into(),
            ));
        }

        let mut fields: Vec<&'static str> = Vec::new();
        let mut changes: Map<String, Value> = Map::new();
        // Records one changed field for the event payload and activity.
        fn note(
            changes: &mut Map<String, Value>,
            fields: &mut Vec<&'static str>,
            field: &'static str,
            old: Value,
            new: Value,
        ) {
            changes.insert(field.into(), json!({ "from": old, "to": new }));
            fields.push(field);
        }

        let mut title = task.title.clone();
        if let Some(raw) = &change.title {
            let new = validate_title(raw)?;
            if new != task.title {
                note(
                    &mut changes,
                    &mut fields,
                    "title",
                    json!(task.title),
                    json!(new),
                );
                title = new;
            }
        }
        let mut description: Option<String> = None;
        if let Some(raw) = &change.description {
            validate_description(raw)?;
            let converted = convert_identifiers(connection, task.workspace_id, raw).await?;
            let current: String = sqlx::query_scalar("SELECT description FROM tasks WHERE id = $1")
                .bind(task.id)
                .fetch_one(&mut *connection)
                .await?;
            if converted != current {
                fields.push("description");
                description = Some(converted);
            }
        }
        let mut status_id = task.status_id;
        let mut category = task.status_category;
        if let Some(new_status) = change.status_id
            && new_status != task.status_id
        {
            let status = status_in_project(connection, task.project_id, new_status).await?;
            let transitions: Vec<(Uuid, Uuid)> = self
                .transitions(connection, task.project_id)
                .await?
                .into_iter()
                .map(|t| (t.from_status_id, t.to_status_id))
                .collect();
            if !rules::transition_allowed(&transitions, task.status_id, new_status) {
                if !change.force {
                    let from: String =
                        sqlx::query_scalar("SELECT name FROM workflow_statuses WHERE id = $1")
                            .bind(task.status_id)
                            .fetch_one(&mut *connection)
                            .await?;
                    return Err(rules::transition_not_allowed(&from, &status.name));
                }
                self.require_in_project(
                    connection,
                    viewer,
                    project,
                    Permission::ProjectManageWorkflow,
                    "Task",
                )
                .await?;
                activity
                    .log(
                        connection,
                        task.id,
                        "transition_forced",
                        Some("status"),
                        Some(json!(task.status_id)),
                        Some(json!(new_status)),
                    )
                    .await?;
            }
            note(
                &mut changes,
                &mut fields,
                "status",
                json!(task.status_id),
                json!(new_status),
            );
            if status.category != task.status_category {
                changes.insert(
                    "statusCategory".into(),
                    json!({ "from": task.status_category, "to": status.category }),
                );
            }
            status_id = status.id;
            category = status.category;
        }
        let mut priority = task.priority;
        if let Some(new) = change.priority {
            let new = check_priority(new)?;
            if new != task.priority {
                note(
                    &mut changes,
                    &mut fields,
                    "priority",
                    json!(task.priority),
                    json!(new),
                );
                priority = new;
            }
        }
        let mut start_date = task.start_date;
        if let Some(new) = change.start_date
            && new != task.start_date
        {
            note(
                &mut changes,
                &mut fields,
                "start_date",
                json_or_null(task.start_date),
                json_or_null(new),
            );
            start_date = new;
        }
        let mut due_date = task.due_date;
        if let Some(new) = change.due_date
            && new != task.due_date
        {
            note(
                &mut changes,
                &mut fields,
                "due_date",
                json_or_null(task.due_date),
                json_or_null(new),
            );
            due_date = new;
        }
        validate_task_dates(start_date, due_date)?;
        let mut estimate = task.estimate;
        if let Some(new) = change.estimate
            && new != task.estimate
        {
            validate_estimate(new)?;
            note(
                &mut changes,
                &mut fields,
                "estimate",
                json_or_null(task.estimate),
                json_or_null(new),
            );
            estimate = new;
        }
        let mut parent = task.parent_task_id;
        if let Some(new) = change.parent_task_id
            && new != task.parent_task_id
        {
            if let Some(new_parent) = new {
                self.check_new_parent(
                    connection,
                    viewer,
                    task.workspace_id,
                    Some(task.id),
                    new_parent,
                )
                .await?;
            }
            note(
                &mut changes,
                &mut fields,
                "parent",
                json_or_null(task.parent_task_id),
                json_or_null(new),
            );
            parent = new;
        }

        let mut events = Vec::new();
        if !fields.is_empty() {
            let (completed_at, canceled_at) = lifecycle_stamps(category, Some(task));
            sqlx::query(
                "UPDATE tasks SET title = $2, description = COALESCE($3, description),
                        status_id = $4, status_category = $5, priority = $6, start_date = $7,
                        due_date = $8, estimate = $9::float8::numeric, parent_task_id = $10,
                        completed_at = $11, canceled_at = $12, updated_at = now(),
                        version = version + 1
                  WHERE id = $1",
            )
            .bind(task.id)
            .bind(&title)
            .bind(&description)
            .bind(status_id)
            .bind(category)
            .bind(priority)
            .bind(start_date)
            .bind(due_date)
            .bind(estimate)
            .bind(parent)
            .bind(completed_at)
            .bind(canceled_at)
            .execute(&mut *connection)
            .await?;
            for (field, values) in &changes {
                if field == "statusCategory" {
                    continue;
                }
                let kind = if field == "parent" {
                    "parent_changed"
                } else {
                    "field_changed"
                };
                activity
                    .log(
                        connection,
                        task.id,
                        kind,
                        Some(field),
                        Some(values["from"].clone()),
                        Some(values["to"].clone()),
                    )
                    .await?;
            }
            if fields.contains(&"description") {
                activity
                    .log(
                        connection,
                        task.id,
                        "field_changed",
                        Some("description"),
                        None,
                        None,
                    )
                    .await?;
            }
            if parent != task.parent_task_id {
                refresh_parent_counters(connection, task.parent_task_id).await?;
                refresh_parent_counters(connection, parent).await?;
                if let Some(old) = task.parent_task_id {
                    activity
                        .log(
                            connection,
                            old,
                            "subtask_removed",
                            None,
                            None,
                            Some(json!(task.id)),
                        )
                        .await?;
                }
                if let Some(new) = parent {
                    activity
                        .log(
                            connection,
                            new,
                            "subtask_added",
                            None,
                            None,
                            Some(json!(task.id)),
                        )
                        .await?;
                }
            } else if category != task.status_category {
                refresh_parent_counters(connection, parent).await?;
            }
            let mut payload = task_payload(task, viewer);
            payload.insert("fields".into(), json!(fields));
            payload.insert("changes".into(), Value::Object(changes.clone()));
            if category.is_closed() && !task.status_category.is_closed() {
                payload.insert(
                    "unblockedTaskIds".into(),
                    json!(newly_unblocked(connection, task.id).await?),
                );
            }
            events.push(
                record(
                    connection,
                    task.workspace_id,
                    task_events::TASK_UPDATED,
                    Value::Object(payload),
                )
                .await?,
            );
            if let Some(description) = &description {
                let mentioned = replace_mentions(
                    connection,
                    &MentionSource {
                        workspace_id: task.workspace_id,
                        source_kind: "task_description",
                        source_id: task.id,
                        container_kind: "task",
                        container_id: task.id,
                        author_id: &viewer.user_id,
                    },
                    description,
                )
                .await?;
                if !mentioned.is_empty() {
                    auto_subscribe(
                        connection,
                        task.workspace_id,
                        task.id,
                        &mentioned,
                        "mentioned",
                    )
                    .await?;
                    let mut payload = task_payload(task, viewer);
                    payload.insert("userIds".into(), json!(mentioned));
                    payload.insert("in".into(), json!("description"));
                    events.push(
                        record(
                            connection,
                            task.workspace_id,
                            task_events::TASK_MENTIONED,
                            Value::Object(payload),
                        )
                        .await?,
                    );
                }
            }
        }

        if assignees_change {
            events.extend(
                self.change_assignees(connection, viewer, task, project, change, activity)
                    .await?,
            );
        }
        if !change.add_labels.is_empty() || !change.remove_labels.is_empty() {
            events.extend(
                self.change_labels(connection, viewer, task, project, change, activity)
                    .await?,
            );
        }
        Ok(events)
    }

    /// Assignee part of [`Self::apply_change`].
    async fn change_assignees(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        task: &TaskRow,
        project: &ProjectRow,
        change: &TaskChange,
        activity: &Activity,
    ) -> Result<Vec<DomainEvent>, AppError> {
        let current: Vec<String> =
            sqlx::query_scalar("SELECT user_id FROM task_assignees WHERE task_id = $1")
                .bind(task.id)
                .fetch_all(&mut *connection)
                .await?;
        let removed: Vec<String> = change
            .remove_assignees
            .iter()
            .filter(|id| current.contains(id))
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let added: Vec<String> = change
            .add_assignees
            .iter()
            .filter(|id| !current.contains(id) && !change.remove_assignees.contains(id))
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if current.len() - removed.len() + added.len() > MAX_ASSIGNEES {
            return Err(rule(
                "TOO_MANY_ASSIGNEES",
                format!("A task can have at most {MAX_ASSIGNEES} assignees."),
            ));
        }
        self.ensure_assignable(connection, project, &added).await?;
        if added.is_empty() && removed.is_empty() {
            return Ok(Vec::new());
        }
        sqlx::query("DELETE FROM task_assignees WHERE task_id = $1 AND user_id = ANY($2)")
            .bind(task.id)
            .bind(&removed)
            .execute(&mut *connection)
            .await?;
        for user_id in &added {
            sqlx::query(
                "INSERT INTO task_assignees (workspace_id, task_id, user_id, assigned_by)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(task.workspace_id)
            .bind(task.id)
            .bind(user_id)
            .bind(&viewer.user_id)
            .execute(&mut *connection)
            .await?;
            activity
                .log(
                    connection,
                    task.id,
                    "assignee_added",
                    Some("assignees"),
                    None,
                    Some(json!(user_id)),
                )
                .await?;
        }
        for user_id in &removed {
            activity
                .log(
                    connection,
                    task.id,
                    "assignee_removed",
                    Some("assignees"),
                    Some(json!(user_id)),
                    None,
                )
                .await?;
        }
        auto_subscribe(connection, task.workspace_id, task.id, &added, "assignee").await?;
        sqlx::query("UPDATE tasks SET updated_at = now(), version = version + 1 WHERE id = $1")
            .bind(task.id)
            .execute(&mut *connection)
            .await?;
        let mut payload = task_payload(task, viewer);
        payload.insert("addedUserIds".into(), json!(added));
        payload.insert("removedUserIds".into(), json!(removed));
        Ok(vec![
            record(
                connection,
                task.workspace_id,
                task_events::TASK_ASSIGNEES_CHANGED,
                Value::Object(payload),
            )
            .await?,
        ])
    }

    /// Label part of [`Self::apply_change`].
    async fn change_labels(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        task: &TaskRow,
        project: &ProjectRow,
        change: &TaskChange,
        activity: &Activity,
    ) -> Result<Vec<DomainEvent>, AppError> {
        Self::ensure_labels_apply(connection, project, &change.add_labels).await?;
        let removed: Vec<Uuid> = sqlx::query_scalar(
            "DELETE FROM task_labels WHERE task_id = $1 AND label_id = ANY($2) RETURNING label_id",
        )
        .bind(task.id)
        .bind(&change.remove_labels)
        .fetch_all(&mut *connection)
        .await?;
        let mut added = Vec::new();
        for label_id in &change.add_labels {
            let inserted = sqlx::query(
                "INSERT INTO task_labels (workspace_id, task_id, label_id) VALUES ($1, $2, $3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(task.workspace_id)
            .bind(task.id)
            .bind(label_id)
            .execute(&mut *connection)
            .await?;
            if inserted.rows_affected() == 1 {
                added.push(*label_id);
            }
        }
        if added.is_empty() && removed.is_empty() {
            return Ok(Vec::new());
        }
        for label_id in &added {
            activity
                .log(
                    connection,
                    task.id,
                    "label_added",
                    Some("labels"),
                    None,
                    Some(json!(label_id)),
                )
                .await?;
        }
        for label_id in &removed {
            activity
                .log(
                    connection,
                    task.id,
                    "label_removed",
                    Some("labels"),
                    Some(json!(label_id)),
                    None,
                )
                .await?;
        }
        sqlx::query("UPDATE tasks SET updated_at = now(), version = version + 1 WHERE id = $1")
            .bind(task.id)
            .execute(&mut *connection)
            .await?;
        let mut payload = task_payload(task, viewer);
        payload.insert("addedLabelIds".into(), json!(added));
        payload.insert("removedLabelIds".into(), json!(removed));
        Ok(vec![
            record(
                connection,
                task.workspace_id,
                task_events::TASK_LABELS_CHANGED,
                Value::Object(payload),
            )
            .await?,
        ])
    }

    /// Edits one task (`updateTask`, `setTaskAssignees`, `setTaskLabels`).
    pub async fn update_task(
        &self,
        viewer: &Viewer,
        task_id: Uuid,
        change: TaskChange,
    ) -> Result<TaskRow, AppError> {
        let mut tx = self.db.begin().await?;
        let (task, project) = self
            .task_with(&mut tx, viewer, task_id, Permission::TaskView, true)
            .await?;
        let activity = Activity::new(task.workspace_id, Some(&viewer.user_id));
        let events = self
            .apply_change(&mut tx, viewer, &task, &project, &change, &activity)
            .await?;
        let task = Self::load_task(&mut tx, task_id, false, false).await?;
        tx.commit().await?;
        self.after_commit(events).await;
        Ok(task)
    }

    /// Replaces the assignees of a task. Permission: `task:assign`.
    pub async fn set_task_assignees(
        &self,
        viewer: &Viewer,
        task_id: Uuid,
        user_ids: Vec<String>,
    ) -> Result<TaskRow, AppError> {
        let current: Vec<String> =
            sqlx::query_scalar("SELECT user_id FROM task_assignees WHERE task_id = $1")
                .bind(task_id)
                .fetch_all(self.db)
                .await?;
        let change = TaskChange {
            remove_assignees: current
                .into_iter()
                .filter(|id| !user_ids.contains(id))
                .collect(),
            add_assignees: user_ids,
            ..TaskChange::default()
        };
        self.update_task(viewer, task_id, change).await
    }

    /// Replaces the labels of a task. Permission: `task:update`.
    pub async fn set_task_labels(
        &self,
        viewer: &Viewer,
        task_id: Uuid,
        label_ids: Vec<Uuid>,
    ) -> Result<TaskRow, AppError> {
        let current: Vec<Uuid> =
            sqlx::query_scalar("SELECT label_id FROM task_labels WHERE task_id = $1")
                .bind(task_id)
                .fetch_all(self.db)
                .await?;
        let change = TaskChange {
            remove_labels: current
                .into_iter()
                .filter(|id| !label_ids.contains(id))
                .collect(),
            add_labels: label_ids,
            ..TaskChange::default()
        };
        self.update_task(viewer, task_id, change).await
    }

    /// Applies one patch to up to 250 tasks, all or nothing (edge case 11:
    /// one task the viewer may not change fails the whole batch with
    /// FORBIDDEN naming it). `move_to` moves every task to that project.
    pub async fn update_tasks(
        &self,
        viewer: &Viewer,
        task_ids: &[Uuid],
        change: TaskChange,
        move_to: Option<Uuid>,
    ) -> Result<Vec<TaskRow>, AppError> {
        if task_ids.len() > MAX_BATCH {
            return Err(rule(
                "TOO_MANY_ITEMS",
                format!("Change at most {MAX_BATCH} tasks at once."),
            ));
        }
        let mut tx = self.db.begin().await?;
        let mut events = Vec::new();
        for task_id in task_ids {
            let (task, project) = self
                .task_with(&mut tx, viewer, *task_id, Permission::TaskView, true)
                .await?;
            let activity = Activity::new(task.workspace_id, Some(&viewer.user_id));
            let name_task = |error: AppError| match error {
                AppError::Forbidden(_) => AppError::Forbidden(format!(
                    "You cannot change {}: nothing was changed.",
                    task.identifier()
                )),
                other => other,
            };
            events.extend(
                self.apply_change(&mut tx, viewer, &task, &project, &change, &activity)
                    .await
                    .map_err(name_task)?,
            );
            if let Some(target) = move_to {
                events.extend(
                    self.move_to_project_in(
                        &mut tx, viewer, *task_id, target, None, true, &activity,
                    )
                    .await
                    .map_err(name_task)?,
                );
            }
        }
        let mut tasks = Vec::with_capacity(task_ids.len());
        for task_id in task_ids {
            tasks.push(Self::load_task(&mut tx, *task_id, false, false).await?);
        }
        tx.commit().await?;
        self.after_commit(events).await;
        Ok(tasks)
    }

    /// Manual order and board drops (`moveTask`). Reordering needs
    /// `task:update`; status, priority and assignee changes follow
    /// [`Self::apply_change`].
    pub async fn move_task(
        &self,
        viewer: &Viewer,
        task_id: Uuid,
        movement: TaskMove,
    ) -> Result<TaskRow, AppError> {
        let mut tx = self.db.begin().await?;
        let (task, project) = self
            .task_with(&mut tx, viewer, task_id, Permission::TaskUpdate, true)
            .await?;
        let activity = Activity::new(task.workspace_id, Some(&viewer.user_id));
        let mut events = Vec::new();
        if movement.after_task_id.is_some() || movement.before_task_id.is_some() {
            let key = key_next_to(
                &mut tx,
                task.project_id,
                Some(task.id),
                movement.after_task_id,
                movement.before_task_id,
            )
            .await?;
            sqlx::query(
                "UPDATE tasks SET sort_order = $2, updated_at = now(), version = version + 1 WHERE id = $1",
            )
            .bind(task.id)
            .bind(&key)
            .execute(&mut *tx)
            .await?;
            if ordering::needs_rebalance(&key) {
                rebalance_tasks(&mut tx, task.project_id).await?;
            }
            let mut payload = task_payload(&task, viewer);
            payload.insert("fields".into(), json!(["sort_order"]));
            payload.insert("changes".into(), json!({}));
            events.push(
                record(
                    &mut tx,
                    task.workspace_id,
                    task_events::TASK_UPDATED,
                    Value::Object(payload),
                )
                .await?,
            );
        }
        let mut change = TaskChange {
            status_id: movement.status_id,
            priority: movement.priority,
            ..TaskChange::default()
        };
        if let Some(assignee) = movement.assignee_id {
            let current: Vec<String> =
                sqlx::query_scalar("SELECT user_id FROM task_assignees WHERE task_id = $1")
                    .bind(task.id)
                    .fetch_all(&mut *tx)
                    .await?;
            change.remove_assignees = current.into_iter().filter(|id| *id != assignee).collect();
            change.add_assignees = vec![assignee];
        }
        let task_now = Self::load_task(&mut tx, task_id, false, true).await?;
        events.extend(
            self.apply_change(&mut tx, viewer, &task_now, &project, &change, &activity)
                .await?,
        );
        let task = Self::load_task(&mut tx, task_id, false, false).await?;
        tx.commit().await?;
        self.after_commit(events).await;
        Ok(task)
    }

    /// Moves a task (and, with `include_subtasks`, its sub-tasks) to another
    /// project. Permissions: `task:update` on the task, `task:create` in the
    /// target. Each moved task gets a new number; its old identifier stays
    /// as an alias.
    pub async fn move_task_to_project(
        &self,
        viewer: &Viewer,
        task_id: Uuid,
        target_project_id: Uuid,
        status_id: Option<Uuid>,
        include_subtasks: bool,
    ) -> Result<TaskRow, AppError> {
        let mut tx = self.db.begin().await?;
        let activity = Activity::new(Uuid::nil(), Some(&viewer.user_id));
        let events = self
            .move_to_project_in(
                &mut tx,
                viewer,
                task_id,
                target_project_id,
                status_id,
                include_subtasks,
                &activity,
            )
            .await?;
        let task = Self::load_task(&mut tx, task_id, false, false).await?;
        tx.commit().await?;
        self.after_commit(events).await;
        Ok(task)
    }

    /// Body of [`Self::move_task_to_project`] inside a transaction.
    #[allow(clippy::too_many_arguments)]
    async fn move_to_project_in(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        task_id: Uuid,
        target_project_id: Uuid,
        status_id: Option<Uuid>,
        include_subtasks: bool,
        batch: &Activity,
    ) -> Result<Vec<DomainEvent>, AppError> {
        let (task, source_project) = self
            .task_with(connection, viewer, task_id, Permission::TaskUpdate, true)
            .await?;
        if task.project_id == target_project_id {
            return Ok(Vec::new());
        }
        let target = self
            .project_with(
                connection,
                viewer,
                target_project_id,
                Permission::TaskCreate,
                true,
            )
            .await?;
        if target.workspace_id != task.workspace_id {
            return Err(rule(
                "WORKSPACE_MISMATCH",
                "Tasks can only move to a project of the same workspace.",
            ));
        }
        if target.archived_at.is_some() {
            return Err(rule("ARCHIVED", "The target project is archived."));
        }
        let explicit_status = match status_id {
            Some(id) => Some(status_in_project(connection, target.id, id).await?),
            None => None,
        };
        let target_statuses: Vec<(Uuid, StatusCategory, i32, bool)> = self
            .statuses(connection, target.id)
            .await?
            .into_iter()
            .map(|s| (s.id, s.category, s.position, s.is_default))
            .collect();
        let mut moving = vec![task.id];
        if include_subtasks {
            let descendants: Vec<Uuid> = sqlx::query_scalar(
                "WITH RECURSIVE down(id, depth) AS (
                     SELECT id, 0 FROM tasks WHERE parent_task_id = $1 AND deleted_at IS NULL
                     UNION ALL
                     SELECT c.id, d.depth + 1 FROM tasks c JOIN down d ON c.parent_task_id = d.id
                      WHERE c.deleted_at IS NULL AND d.depth < 12)
                 SELECT id FROM down",
            )
            .bind(task.id)
            .fetch_all(&mut *connection)
            .await?;
            moving.extend(descendants);
        }
        let activity = Activity {
            batch_id: batch.batch_id,
            workspace_id: task.workspace_id,
            actor_id: batch.actor_id.clone(),
        };
        let mut events = Vec::new();
        for moving_id in moving {
            let current = Self::load_task(connection, moving_id, false, true).await?;
            let status = match (&explicit_status, moving_id == task.id) {
                (Some(status), true) => status.id,
                _ => rules::map_status_by_category(current.status_category, &target_statuses)
                    .ok_or_else(|| {
                        rule("WORKFLOW_INCOMPLETE", "The target project has no statuses.")
                    })?,
            };
            let category = target_statuses
                .iter()
                .find(|(id, ..)| *id == status)
                .map(|(_, category, ..)| *category)
                .unwrap_or(current.status_category);
            let number = allocate_number(connection, target.id).await?;
            let sort_order = end_of_project_key(connection, target.id).await?;
            sqlx::query(
                "INSERT INTO task_identifier_aliases (workspace_id, project_key, number, task_id)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (workspace_id, project_key, number) DO UPDATE SET task_id = EXCLUDED.task_id",
            )
            .bind(current.workspace_id)
            .bind(&current.project_key)
            .bind(current.number)
            .bind(current.id)
            .execute(&mut *connection)
            .await?;
            // Project-only labels of the old project do not apply any more.
            let dropped_labels: Vec<Uuid> = sqlx::query_scalar(
                "DELETE FROM task_labels tl USING labels l
                  WHERE tl.task_id = $1 AND l.id = tl.label_id AND l.project_id IS NOT NULL
                 RETURNING tl.label_id",
            )
            .bind(current.id)
            .fetch_all(&mut *connection)
            .await?;
            let (completed_at, canceled_at) = lifecycle_stamps(category, Some(&current));
            sqlx::query(
                "UPDATE tasks SET project_id = $2, number = $3, status_id = $4, status_category = $5,
                        sort_order = $6, completed_at = $7, canceled_at = $8, updated_at = now(),
                        version = version + 1
                  WHERE id = $1",
            )
            .bind(current.id)
            .bind(target.id)
            .bind(number)
            .bind(status)
            .bind(category)
            .bind(&sort_order)
            .bind(completed_at)
            .bind(canceled_at)
            .execute(&mut *connection)
            .await?;
            let previous_identifier = current.identifier();
            let new_identifier = format_identifier(&target.key, number);
            activity
                .log(
                    connection,
                    current.id,
                    "moved_project",
                    Some("project"),
                    Some(json!({ "projectId": source_project.id, "identifier": previous_identifier })),
                    Some(json!({ "projectId": target.id, "identifier": new_identifier })),
                )
                .await?;
            if status != current.status_id {
                activity
                    .field_changed(
                        connection,
                        current.id,
                        "status",
                        json!(current.status_id),
                        json!(status),
                    )
                    .await?;
            }
            for label in dropped_labels {
                activity
                    .log(
                        connection,
                        current.id,
                        "label_removed",
                        Some("labels"),
                        Some(json!(label)),
                        None,
                    )
                    .await?;
            }
            refresh_parent_counters(connection, current.parent_task_id).await?;
            let mut payload = task_payload(&current, viewer);
            payload.insert("projectId".into(), json!(target.id));
            payload.insert("fromProjectId".into(), json!(current.project_id));
            payload.insert("previousIdentifier".into(), json!(previous_identifier));
            payload.insert("identifier".into(), json!(new_identifier));
            events.push(
                record(
                    connection,
                    current.workspace_id,
                    task_events::TASK_MOVED,
                    Value::Object(payload),
                )
                .await?,
            );
        }
        Ok(events)
    }

    /// May the viewer delete this task? `task:delete` in the project, or
    /// the creator within 10 minutes of creation with `task:create`.
    async fn require_delete(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        task: &TaskRow,
        project: &ProjectRow,
    ) -> Result<(), AppError> {
        let decision = self
            .decide(connection, viewer, project, Permission::TaskDelete)
            .await?;
        if decision == Decision::Allow {
            return Ok(());
        }
        let own_recent_task = task.creator_id.as_deref() == Some(viewer.user_id.as_str())
            && Utc::now() - task.created_at
                <= chrono::Duration::minutes(CREATOR_DELETE_WINDOW_MINUTES);
        if own_recent_task
            && self
                .decide(connection, viewer, project, Permission::TaskCreate)
                .await?
                == Decision::Allow
        {
            return Ok(());
        }
        Err(AppError::Forbidden(format!(
            "You cannot delete {}: it needs the `task:delete` permission.",
            task.identifier()
        )))
    }

    /// Soft-deletes up to 250 tasks, all or nothing. Sub-tasks that are not
    /// in the list become top-level tasks (edge case 7).
    pub async fn delete_tasks(
        &self,
        viewer: &Viewer,
        task_ids: &[Uuid],
    ) -> Result<Vec<Uuid>, AppError> {
        if task_ids.len() > MAX_BATCH {
            return Err(rule(
                "TOO_MANY_ITEMS",
                format!("Delete at most {MAX_BATCH} tasks at once."),
            ));
        }
        let mut tx = self.db.begin().await?;
        let mut events = Vec::new();
        for task_id in task_ids {
            let (task, project) = self
                .task_with(&mut tx, viewer, *task_id, Permission::TaskView, true)
                .await?;
            self.require_delete(&mut tx, viewer, &task, &project)
                .await?;
            let activity = Activity::new(task.workspace_id, Some(&viewer.user_id));
            sqlx::query(
                "UPDATE tasks SET deleted_at = now(), deleted_by = $2, updated_at = now(),
                        version = version + 1
                  WHERE id = $1",
            )
            .bind(task.id)
            .bind(&viewer.user_id)
            .execute(&mut *tx)
            .await?;
            let orphans: Vec<Uuid> = sqlx::query_scalar(
                "UPDATE tasks SET parent_task_id = NULL, updated_at = now(), version = version + 1
                  WHERE parent_task_id = $1 AND deleted_at IS NULL AND NOT (id = ANY($2))
                 RETURNING id",
            )
            .bind(task.id)
            .bind(task_ids)
            .fetch_all(&mut *tx)
            .await?;
            for orphan in orphans {
                activity
                    .log(
                        &mut tx,
                        orphan,
                        "parent_changed",
                        Some("parent"),
                        Some(json!(task.id)),
                        Some(Value::Null),
                    )
                    .await?;
            }
            activity
                .log(&mut tx, task.id, "deleted", None, None, None)
                .await?;
            refresh_parent_counters(&mut tx, Some(task.id)).await?;
            refresh_parent_counters(&mut tx, task.parent_task_id).await?;
            events.push(
                record(
                    &mut tx,
                    task.workspace_id,
                    task_events::TASK_DELETED,
                    Value::Object(task_payload(&task, viewer)),
                )
                .await?,
            );
        }
        tx.commit().await?;
        self.after_commit(events).await;
        Ok(task_ids.to_vec())
    }

    /// Restores deleted tasks (same permission as deleting). A task whose
    /// parent is still deleted comes back as a top-level task.
    pub async fn restore_tasks(
        &self,
        viewer: &Viewer,
        task_ids: &[Uuid],
    ) -> Result<Vec<TaskRow>, AppError> {
        if task_ids.len() > MAX_BATCH {
            return Err(rule(
                "TOO_MANY_ITEMS",
                format!("Restore at most {MAX_BATCH} tasks at once."),
            ));
        }
        let mut tx = self.db.begin().await?;
        let mut events = Vec::new();
        for task_id in task_ids {
            let task = Self::load_task(&mut tx, *task_id, true, true).await?;
            let project = Self::load_project(&mut tx, task.project_id, false).await?;
            self.require_in_project(&mut tx, viewer, &project, Permission::TaskView, "Task")
                .await?;
            if task.deleted_at.is_none() {
                continue;
            }
            self.require_delete(&mut tx, viewer, &task, &project)
                .await?;
            sqlx::query(
                "UPDATE tasks t SET deleted_at = NULL, deleted_by = NULL, updated_at = now(),
                        version = version + 1,
                        parent_task_id = CASE WHEN EXISTS (
                            SELECT 1 FROM tasks parent
                             WHERE parent.id = t.parent_task_id AND parent.deleted_at IS NULL)
                          THEN t.parent_task_id END
                  WHERE id = $1",
            )
            .bind(task.id)
            .execute(&mut *tx)
            .await?;
            let activity = Activity::new(task.workspace_id, Some(&viewer.user_id));
            activity
                .log(&mut tx, task.id, "restored", None, None, None)
                .await?;
            let restored = Self::load_task(&mut tx, task.id, false, false).await?;
            refresh_parent_counters(&mut tx, restored.parent_task_id).await?;
            refresh_parent_counters(&mut tx, Some(task.id)).await?;
            events.push(
                record(
                    &mut tx,
                    task.workspace_id,
                    task_events::TASK_RESTORED,
                    Value::Object(task_payload(&restored, viewer)),
                )
                .await?,
            );
        }
        let mut tasks = Vec::new();
        for task_id in task_ids {
            tasks.push(Self::load_task(&mut tx, *task_id, false, false).await?);
        }
        tx.commit().await?;
        self.after_commit(events).await;
        Ok(tasks)
    }

    /// Links two tasks. `direction` says which side `task_id` is on:
    /// OUTGOING = task blocks/duplicates the other. Permissions:
    /// `task:update` on the task, `task:view` on the other one.
    /// Errors: `BLOCKING_CYCLE`, `RELATION_EXISTS`.
    pub async fn add_relation(
        &self,
        viewer: &Viewer,
        task_id: Uuid,
        kind: TaskRelationKind,
        other_task_id: Uuid,
        direction: TaskRelationDirection,
        cancel_duplicate: bool,
    ) -> Result<TaskRow, AppError> {
        if task_id == other_task_id {
            return Err(rule(
                "INVALID_RELATION",
                "A task cannot be related to itself.",
            ));
        }
        let mut tx = self.db.begin().await?;
        let (task, project) = self
            .task_with(&mut tx, viewer, task_id, Permission::TaskUpdate, true)
            .await?;
        let (other, _) = self
            .task_with(&mut tx, viewer, other_task_id, Permission::TaskView, false)
            .await?;
        if other.workspace_id != task.workspace_id {
            return Err(AppError::NotFound("Task not found.".into()));
        }
        let (source, target) = match (kind, direction) {
            (TaskRelationKind::Relates, _) => (task.id.min(other.id), task.id.max(other.id)),
            (_, TaskRelationDirection::Outgoing) => (task.id, other.id),
            (_, TaskRelationDirection::Incoming) => (other.id, task.id),
        };
        if kind == TaskRelationKind::Blocks {
            // Serialise concurrent relation changes of the workspace so two
            // calls cannot each add half of a cycle.
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 7))")
                .bind(task.workspace_id)
                .execute(&mut *tx)
                .await?;
            let edges = blocking_edges_from(&mut tx, target).await?;
            if rules::would_create_blocking_cycle(&edges, source, target) {
                return Err(rules::blocking_cycle());
            }
        }
        let relation_id: Uuid = sqlx::query_scalar(
            "INSERT INTO task_relations (workspace_id, kind, source_task_id, target_task_id, created_by)
             VALUES ($1, $2, $3, $4, $5) RETURNING id",
        )
        .bind(task.workspace_id)
        .bind(kind)
        .bind(source)
        .bind(target)
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| {
            super::on_unique_violation(error, "RELATION_EXISTS", "These tasks are already linked this way.")
        })?;
        let activity = Activity::new(task.workspace_id, Some(&viewer.user_id));
        let detail = json!({ "relationId": relation_id, "kind": kind, "sourceTaskId": source, "targetTaskId": target });
        activity
            .log(
                &mut tx,
                task.id,
                "relation_added",
                Some("relations"),
                None,
                Some(detail.clone()),
            )
            .await?;
        activity
            .log(
                &mut tx,
                other.id,
                "relation_added",
                Some("relations"),
                None,
                Some(detail),
            )
            .await?;
        let mut payload = task_payload(&task, viewer);
        payload.insert("relationId".into(), json!(relation_id));
        payload.insert("kind".into(), json!(kind));
        payload.insert("sourceTaskId".into(), json!(source));
        payload.insert("targetTaskId".into(), json!(target));
        payload.insert("otherTaskId".into(), json!(other.id));
        payload.insert("otherProjectId".into(), json!(other.project_id));
        let mut events = vec![
            record(
                &mut tx,
                task.workspace_id,
                task_events::TASK_RELATION_ADDED,
                Value::Object(payload),
            )
            .await?,
        ];
        // "Duplicates" offers to cancel the duplicate (the source).
        if kind == TaskRelationKind::Duplicates && cancel_duplicate {
            let duplicate = Self::load_task(&mut tx, source, false, true).await?;
            let duplicate_project =
                Self::load_project(&mut tx, duplicate.project_id, false).await?;
            let canceled: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM workflow_statuses
                  WHERE project_id = $1 AND category = 'canceled' AND deleted_at IS NULL
                  ORDER BY position LIMIT 1",
            )
            .bind(duplicate.project_id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(canceled) = canceled {
                let change = TaskChange {
                    status_id: Some(canceled),
                    force: false,
                    ..TaskChange::default()
                };
                events.extend(
                    self.apply_change(
                        &mut tx,
                        viewer,
                        &duplicate,
                        &duplicate_project,
                        &change,
                        &activity,
                    )
                    .await?,
                );
            }
        }
        let _ = project;
        let task = Self::load_task(&mut tx, task_id, false, false).await?;
        tx.commit().await?;
        self.after_commit(events).await;
        Ok(task)
    }

    /// Removes a relation. Permission: `task:update` on either task.
    /// Returns the source task.
    pub async fn remove_relation(
        &self,
        viewer: &Viewer,
        relation_id: Uuid,
    ) -> Result<TaskRow, AppError> {
        let mut tx = self.db.begin().await?;
        let relation: RelationRow = sqlx::query_as(
            "SELECT id, kind, source_task_id, target_task_id, created_at
               FROM task_relations WHERE id = $1 FOR UPDATE",
        )
        .bind(relation_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Relation not found.".into()))?;
        let source = self
            .task_with(
                &mut tx,
                viewer,
                relation.source_task_id,
                Permission::TaskUpdate,
                false,
            )
            .await;
        let (task, _) = match source {
            Ok(found) => found,
            Err(_) => {
                self.task_with(
                    &mut tx,
                    viewer,
                    relation.target_task_id,
                    Permission::TaskUpdate,
                    false,
                )
                .await?
            }
        };
        sqlx::query("DELETE FROM task_relations WHERE id = $1")
            .bind(relation_id)
            .execute(&mut *tx)
            .await?;
        let activity = Activity::new(task.workspace_id, Some(&viewer.user_id));
        let detail = json!({ "relationId": relation.id, "kind": relation.kind, "sourceTaskId": relation.source_task_id, "targetTaskId": relation.target_task_id });
        for side in [relation.source_task_id, relation.target_task_id] {
            activity
                .log(
                    &mut tx,
                    side,
                    "relation_removed",
                    Some("relations"),
                    Some(detail.clone()),
                    None,
                )
                .await?;
        }
        let other_id = if task.id == relation.source_task_id {
            relation.target_task_id
        } else {
            relation.source_task_id
        };
        let other_project: Option<Uuid> =
            sqlx::query_scalar("SELECT project_id FROM tasks WHERE id = $1")
                .bind(other_id)
                .fetch_optional(&mut *tx)
                .await?;
        let mut payload = task_payload(&task, viewer);
        payload.insert("relationId".into(), json!(relation.id));
        payload.insert("kind".into(), json!(relation.kind));
        payload.insert("otherTaskId".into(), json!(other_id));
        payload.insert("otherProjectId".into(), json!(other_project));
        let event = record(
            &mut tx,
            task.workspace_id,
            task_events::TASK_RELATION_REMOVED,
            Value::Object(payload),
        )
        .await?;
        let task = Self::load_task(&mut tx, task.id, false, false).await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(task)
    }

    /// Follows (`subscribed = true`) or mutes a task for the viewer. A mute
    /// wins over later auto-subscriptions until the user subscribes again.
    pub async fn subscribe_to_task(
        &self,
        viewer: &Viewer,
        task_id: Uuid,
        subscribed: bool,
    ) -> Result<TaskRow, AppError> {
        let mut tx = self.db.begin().await?;
        let (task, _) = self
            .task_with(&mut tx, viewer, task_id, Permission::TaskView, false)
            .await?;
        sqlx::query(
            "INSERT INTO task_subscriptions (workspace_id, task_id, user_id, reason, muted)
             VALUES ($1, $2, $3, 'manual', $4)
             ON CONFLICT (task_id, user_id) DO UPDATE SET muted = EXCLUDED.muted, reason = 'manual'",
        )
        .bind(task.workspace_id)
        .bind(task.id)
        .bind(&viewer.user_id)
        .bind(!subscribed)
        .execute(&mut *tx)
        .await?;
        let mut payload = task_payload(&task, viewer);
        payload.insert("userId".into(), json!(viewer.user_id));
        payload.insert("subscribed".into(), json!(subscribed));
        let event = record(
            &mut tx,
            task.workspace_id,
            task_events::TASK_SUBSCRIPTION_CHANGED,
            Value::Object(payload),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_single_line_and_bounded() {
        assert_eq!(validate_title("  Fix login ").unwrap(), "Fix login");
        for bad in ["", "  ", "a\nb", &"x".repeat(501)] {
            assert_eq!(validate_title(bad).unwrap_err().code(), "INVALID_TITLE");
        }
    }

    #[test]
    fn estimates_dates_and_priorities_are_checked() {
        assert!(validate_estimate(Some(3.5)).is_ok());
        assert!(validate_estimate(None).is_ok());
        assert_eq!(
            validate_estimate(Some(-1.0)).unwrap_err().code(),
            "INVALID_ESTIMATE"
        );
        assert_eq!(
            validate_estimate(Some(10_000.0)).unwrap_err().code(),
            "INVALID_ESTIMATE"
        );
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d);
        assert_eq!(
            validate_task_dates(day(5), day(4)).unwrap_err().code(),
            "INVALID_DATES"
        );
        assert_eq!(check_priority(5).unwrap_err().code(), "INVALID_PRIORITY");
        assert_eq!(check_priority(0).unwrap(), 0);
    }

    #[test]
    fn closing_a_task_stamps_it_once() {
        let (completed, canceled) = lifecycle_stamps(StatusCategory::Completed, None);
        assert!(completed.is_some() && canceled.is_none());
        let (completed, canceled) = lifecycle_stamps(StatusCategory::Started, None);
        assert!(completed.is_none() && canceled.is_none());
    }

    #[test]
    fn only_field_changes_need_task_update() {
        let assign_only = TaskChange {
            add_assignees: vec!["u".into()],
            ..TaskChange::default()
        };
        assert!(!assign_only.touches_fields());
        let label = TaskChange {
            add_labels: vec![Uuid::now_v7()],
            ..TaskChange::default()
        };
        assert!(label.touches_fields());
    }
}
