//! GraphQL input objects of the tasks and projects module, and their
//! conversion to the service's input structs. Malformed ids read as
//! NOT_FOUND (they cannot name anything that exists).

use async_graphql::{ID, InputObject, Json};
use serde_json::Value;
use uuid::Uuid;

use super::types::Date;
use crate::{
    AppError,
    tasks::{
        model::{
            Priority, ProjectMemberRole, ProjectState, ProjectVisibility, StatusCategory,
            ViewLayout, ViewVisibility,
        },
        parse_id,
        projects::{NewProject, ProjectPatch, WorkflowChange},
        rules::StatusDraft,
        task_read::{TaskOrder, TaskQuery},
        task_write::{NewTask, TaskChange, TaskMove},
        views,
    },
};

/// Parses an optional id.
pub fn optional_id(raw: &Option<ID>, what: &str) -> Result<Option<Uuid>, AppError> {
    raw.as_ref().map(|id| parse_id(id, what)).transpose()
}

/// Parses a list of ids.
pub fn ids(raw: &[ID], what: &str) -> Result<Vec<Uuid>, AppError> {
    raw.iter().map(|id| parse_id(id, what)).collect()
}

/// User ids are kept as text (FusionAuth ids).
pub fn user_ids(raw: Option<Vec<ID>>) -> Vec<String> {
    raw.unwrap_or_default().into_iter().map(|id| id.0).collect()
}

/// `value` when set, `Some(None)` when `clear` is true, `None` otherwise.
fn set_or_clear<T>(value: Option<T>, clear: Option<bool>) -> Option<Option<T>> {
    match (value, clear) {
        (Some(value), _) => Some(Some(value)),
        (None, Some(true)) => Some(None),
        _ => None,
    }
}

/// What to list (`tasks`, `taskGroups`, `taskCalendar`).
#[derive(InputObject)]
pub struct TaskQueryInput {
    pub workspace_id: ID,
    /// A saved view, an ad-hoc filter, or both (ANDed).
    pub view_id: Option<ID>,
    /// Filter AST v1.
    pub filter: Option<Json<Value>>,
    /// Restrict to one project (also used by the project page).
    pub project_id: Option<ID>,
    #[graphql(default)]
    pub order_by: TaskOrder,
    #[graphql(default = true)]
    pub include_subtasks: bool,
    #[graphql(default = false)]
    pub include_archived_projects: bool,
    /// IANA time zone for relative dates ("today", "end_of_week"); UTC
    /// when omitted.
    pub time_zone: Option<String>,
}

impl TaskQueryInput {
    pub fn into_query(self) -> Result<TaskQuery, AppError> {
        Ok(TaskQuery {
            workspace_id: parse_id(&self.workspace_id, "Workspace")?,
            view_id: optional_id(&self.view_id, "View")?,
            filter: self.filter.map(|json| json.0),
            project_id: optional_id(&self.project_id, "Project")?,
            order: self.order_by,
            include_subtasks: self.include_subtasks,
            include_archived_projects: self.include_archived_projects,
            time_zone: self.time_zone,
        })
    }
}

#[derive(InputObject)]
pub struct CreateProjectInput {
    pub workspace_id: ID,
    pub key: String,
    pub name: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    #[graphql(default_with = "ProjectVisibility::Workspace")]
    pub visibility: ProjectVisibility,
    pub team_id: Option<ID>,
    pub lead_user_id: Option<ID>,
    pub member_ids: Option<Vec<ID>>,
    pub start_date: Option<Date>,
    pub target_date: Option<Date>,
    /// Copy statuses from this project instead of the workspace template.
    pub copy_workflow_from_project_id: Option<ID>,
}

impl CreateProjectInput {
    pub fn into_new(self) -> Result<NewProject, AppError> {
        Ok(NewProject {
            workspace_id: parse_id(&self.workspace_id, "Workspace")?,
            key: self.key,
            name: self.name,
            description: self.description,
            icon: self.icon,
            color: self.color,
            visibility: Some(self.visibility),
            team_id: self
                .team_id
                .map(|id| Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::nil())),
            lead_user_id: self.lead_user_id.map(|id| id.0),
            member_ids: user_ids(self.member_ids),
            start_date: self.start_date.map(|d| d.0),
            target_date: self.target_date.map(|d| d.0),
            copy_workflow_from: optional_id(&self.copy_workflow_from_project_id, "Project")?,
        })
    }
}

#[derive(InputObject)]
pub struct UpdateProjectInput {
    pub project_id: ID,
    pub expected_version: Option<i32>,
    /// Renaming the key keeps every old task identifier as an alias.
    pub key: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub visibility: Option<ProjectVisibility>,
    pub state: Option<ProjectState>,
    pub team_id: Option<ID>,
    pub clear_team: Option<bool>,
    pub lead_user_id: Option<ID>,
    pub clear_lead: Option<bool>,
    pub start_date: Option<Date>,
    pub clear_start_date: Option<bool>,
    pub target_date: Option<Date>,
    pub clear_target_date: Option<bool>,
}

impl UpdateProjectInput {
    pub fn into_patch(self) -> Result<(Uuid, ProjectPatch), AppError> {
        Ok((
            parse_id(&self.project_id, "Project")?,
            ProjectPatch {
                expected_version: self.expected_version,
                key: self.key,
                name: self.name,
                description: self.description,
                icon: self.icon.map(Some),
                color: self.color.map(Some),
                visibility: self.visibility,
                state: self.state,
                team_id: set_or_clear(
                    self.team_id
                        .map(|id| Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::nil())),
                    self.clear_team,
                ),
                lead_user_id: set_or_clear(self.lead_user_id.map(|id| id.0), self.clear_lead),
                start_date: set_or_clear(self.start_date.map(|d| d.0), self.clear_start_date),
                target_date: set_or_clear(self.target_date.map(|d| d.0), self.clear_target_date),
            },
        ))
    }
}

#[derive(InputObject)]
pub struct StatusInput {
    /// An existing status to keep; omit for a new one.
    pub id: Option<ID>,
    pub name: String,
    pub category: StatusCategory,
    pub color: String,
    pub description: Option<String>,
    pub is_default: Option<bool>,
}

#[derive(InputObject)]
pub struct StatusReplacementInput {
    pub deleted_status_id: ID,
    pub replacement_status_id: ID,
}

#[derive(InputObject)]
pub struct TransitionInput {
    pub from_status_id: ID,
    pub to_status_id: ID,
}

#[derive(InputObject)]
pub struct SetWorkflowInput {
    pub project_id: ID,
    /// Full ordered list. Missing existing statuses are deleted; their
    /// tasks move to `replacements`.
    pub statuses: Vec<StatusInput>,
    pub replacements: Option<Vec<StatusReplacementInput>>,
    /// Empty list = every change allowed. Only existing statuses can be
    /// named here.
    pub transitions: Option<Vec<TransitionInput>>,
}

impl SetWorkflowInput {
    pub fn into_change(self) -> Result<(Uuid, WorkflowChange), AppError> {
        let status = |id: &ID| parse_id(id, "Status");
        Ok((
            parse_id(&self.project_id, "Project")?,
            WorkflowChange {
                statuses: self
                    .statuses
                    .into_iter()
                    .map(|s| {
                        Ok(StatusDraft {
                            id: optional_id(&s.id, "Status")?,
                            name: s.name,
                            category: s.category,
                            color: s.color,
                            description: s.description.unwrap_or_default(),
                            is_default: s.is_default.unwrap_or(false),
                        })
                    })
                    .collect::<Result<_, AppError>>()?,
                replacements: self
                    .replacements
                    .unwrap_or_default()
                    .iter()
                    .map(|r| {
                        Ok((
                            status(&r.deleted_status_id)?,
                            status(&r.replacement_status_id)?,
                        ))
                    })
                    .collect::<Result<_, AppError>>()?,
                transitions: self
                    .transitions
                    .unwrap_or_default()
                    .iter()
                    .map(|t| Ok((status(&t.from_status_id)?, status(&t.to_status_id)?)))
                    .collect::<Result<_, AppError>>()?,
            },
        ))
    }
}

#[derive(InputObject)]
pub struct ProjectMemberInput {
    pub user_id: ID,
    pub role: ProjectMemberRole,
}

#[derive(InputObject)]
pub struct CreateTaskInput {
    pub project_id: ID,
    pub title: String,
    pub description: Option<String>,
    /// The project's default status when omitted.
    pub status_id: Option<ID>,
    #[graphql(default_with = "Priority::None")]
    pub priority: Priority,
    pub assignee_ids: Option<Vec<ID>>,
    pub label_ids: Option<Vec<ID>>,
    pub start_date: Option<Date>,
    pub due_date: Option<Date>,
    pub estimate: Option<f64>,
    pub parent_task_id: Option<ID>,
    /// Place after this task in manual order; end of list when omitted.
    pub after_task_id: Option<ID>,
    /// Client-generated id for optimistic UI and retries: a second call
    /// with the same id returns the task created by the first.
    pub client_mutation_id: Option<ID>,
}

impl CreateTaskInput {
    pub fn into_new(self) -> Result<NewTask, AppError> {
        Ok(NewTask {
            project_id: parse_id(&self.project_id, "Project")?,
            title: self.title,
            description: self.description,
            status_id: optional_id(&self.status_id, "Status")?,
            priority: self.priority.as_number(),
            assignee_ids: user_ids(self.assignee_ids),
            label_ids: ids(&self.label_ids.unwrap_or_default(), "Label")?,
            start_date: self.start_date.map(|d| d.0),
            due_date: self.due_date.map(|d| d.0),
            estimate: self.estimate,
            parent_task_id: optional_id(&self.parent_task_id, "Task")?,
            after_task_id: optional_id(&self.after_task_id, "Task")?,
            client_mutation_id: self.client_mutation_id.map(|id| id.0),
        })
    }
}

#[derive(InputObject)]
pub struct UpdateTaskInput {
    pub task_id: ID,
    /// Required when `description` is set.
    pub expected_version: Option<i32>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub status_id: Option<ID>,
    /// Bypass the project's transitions (`project:manage_workflow`).
    pub force: Option<bool>,
    pub priority: Option<Priority>,
    pub start_date: Option<Date>,
    pub clear_start_date: Option<bool>,
    pub due_date: Option<Date>,
    pub clear_due_date: Option<bool>,
    pub estimate: Option<f64>,
    pub clear_estimate: Option<bool>,
    pub parent_task_id: Option<ID>,
    pub clear_parent: Option<bool>,
}

impl UpdateTaskInput {
    pub fn into_change(self) -> Result<(Uuid, TaskChange), AppError> {
        Ok((
            parse_id(&self.task_id, "Task")?,
            TaskChange {
                expected_version: self.expected_version,
                title: self.title,
                description: self.description,
                status_id: optional_id(&self.status_id, "Status")?,
                force: self.force.unwrap_or(false),
                priority: self.priority.map(Priority::as_number),
                start_date: set_or_clear(self.start_date.map(|d| d.0), self.clear_start_date),
                due_date: set_or_clear(self.due_date.map(|d| d.0), self.clear_due_date),
                estimate: set_or_clear(self.estimate, self.clear_estimate),
                parent_task_id: set_or_clear(
                    optional_id(&self.parent_task_id, "Task")?,
                    self.clear_parent,
                ),
                ..TaskChange::default()
            },
        ))
    }
}

/// Multi-select edits (`updateTasks`).
#[derive(InputObject)]
pub struct TaskPatchInput {
    pub status_id: Option<ID>,
    pub priority: Option<Priority>,
    pub due_date: Option<Date>,
    pub clear_due_date: Option<bool>,
    pub add_assignee_ids: Option<Vec<ID>>,
    pub remove_assignee_ids: Option<Vec<ID>>,
    pub add_label_ids: Option<Vec<ID>>,
    pub remove_label_ids: Option<Vec<ID>>,
    /// Move every task to this project.
    pub project_id: Option<ID>,
}

impl TaskPatchInput {
    pub fn into_change(self) -> Result<(TaskChange, Option<Uuid>), AppError> {
        Ok((
            TaskChange {
                status_id: optional_id(&self.status_id, "Status")?,
                priority: self.priority.map(Priority::as_number),
                due_date: set_or_clear(self.due_date.map(|d| d.0), self.clear_due_date),
                add_assignees: user_ids(self.add_assignee_ids),
                remove_assignees: user_ids(self.remove_assignee_ids),
                add_labels: ids(&self.add_label_ids.unwrap_or_default(), "Label")?,
                remove_labels: ids(&self.remove_label_ids.unwrap_or_default(), "Label")?,
                ..TaskChange::default()
            },
            optional_id(&self.project_id, "Project")?,
        ))
    }
}

#[derive(InputObject)]
pub struct MoveTaskInput {
    pub task_id: ID,
    /// Manual order neighbours (either one).
    pub after_task_id: Option<ID>,
    pub before_task_id: Option<ID>,
    /// Board: drop into another group.
    pub status_id: Option<ID>,
    pub assignee_id: Option<ID>,
    pub priority: Option<Priority>,
}

impl MoveTaskInput {
    pub fn into_move(self) -> Result<(Uuid, TaskMove), AppError> {
        Ok((
            parse_id(&self.task_id, "Task")?,
            TaskMove {
                after_task_id: optional_id(&self.after_task_id, "Task")?,
                before_task_id: optional_id(&self.before_task_id, "Task")?,
                status_id: optional_id(&self.status_id, "Status")?,
                assignee_id: self.assignee_id.map(|id| id.0),
                priority: self.priority.map(Priority::as_number),
            },
        ))
    }
}

#[derive(InputObject)]
pub struct CreateCommentInput {
    pub task_id: ID,
    pub body: String,
    pub parent_comment_id: Option<ID>,
    /// Accepted for symmetry with createTask; not used for deduplication yet.
    pub client_mutation_id: Option<ID>,
}

#[derive(InputObject)]
pub struct SavedViewInput {
    pub workspace_id: ID,
    pub name: String,
    pub icon: Option<String>,
    pub layout: ViewLayout,
    /// Filter AST v1.
    pub filter: Json<Value>,
    /// Display options v1.
    pub display: Json<Value>,
    #[graphql(default_with = "ViewVisibility::Personal")]
    pub visibility: ViewVisibility,
    pub project_id: Option<ID>,
}

impl SavedViewInput {
    pub fn into_input(self) -> Result<views::SavedViewInput, AppError> {
        Ok(views::SavedViewInput {
            workspace_id: parse_id(&self.workspace_id, "Workspace")?,
            name: self.name,
            icon: self.icon,
            layout: self.layout,
            filter: self.filter.0,
            display: self.display.0,
            visibility: self.visibility,
            project_id: optional_id(&self.project_id, "Project")?,
        })
    }
}

#[derive(InputObject)]
pub struct TaskSourceInput {
    /// `chat_message`, `email_message`...
    pub kind: String,
    pub id: String,
}

#[derive(InputObject)]
pub struct CreateTaskFromSourceInput {
    pub workspace_id: ID,
    pub source: TaskSourceInput,
    /// Overrides of the draft built by the source provider (an empty title
    /// takes the suggested one).
    pub task: CreateTaskInput,
    /// Provider-specific options passed to its after-create step (chat:
    /// `{ "postReplyInThread": true }`).
    pub options: Option<Json<Value>>,
}
