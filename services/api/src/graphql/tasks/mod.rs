//! GraphQL surface of the tasks and projects module (spec 02, section 7):
//! [`TasksQuery`], [`TasksMutation`] and [`TasksSubscription`], merged into
//! the root types in `graphql/mod.rs`.
//!
//! Resolvers are thin: parse ids, call [`TasksService`] (or the notification
//! [`Inbox`]), wrap rows in the object types of [`types`], and convert
//! errors with `.extend()` so every error carries `extensions.code`. Each
//! resolver names the permission it needs; the service enforces it.

pub mod inputs;
pub mod types;

use crate::tasks::permissions::TASK_VIEW;
use std::{future::Future, sync::Arc, time::Duration};

use async_graphql::{
    Context, ErrorExtensions, ID, Object, OutputType, ResultExt, Subscription,
    connection::{Connection, ConnectionNameType, Edge, EdgeNameType, EmptyFields},
};
use chrono::Utc;
use futures_util::Stream;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use self::{
    inputs::*,
    types::{
        Date, Label, Mention, Notification, NotificationEvent, NotificationPreference, Project,
        ProjectEvent, ProjectEventType, SavedView, Task, TaskCalendarDay, TaskComment, TaskEvent,
        TaskEventType, TaskGroup, TaskSourceDraft,
    },
};
use super::{app_state, current_viewer, types::User};
use crate::{
    AppError, AppState,
    auth::{TokenError, Viewer, display_name_for, unix_now, verifier::CLOCK_LEEWAY_SECONDS},
    events::DomainEvent,
    notifications::{self, Inbox},
    permissions::{Decision, Permission},
    tasks::{
        Page, TasksService,
        events::{self as task_events, project_id_of, task_id_of, uuid_field},
        model::{ProjectMemberRole, TaskRelationDirection, TaskRelationKind, UserRow},
        parse_id,
        task_read::{TaskGroupBy, TaskQuery},
    },
};

// ------------------------------------------------------------------- helpers

/// Task use cases bound to this request's state.
pub(crate) fn service<'a>(ctx: &Context<'a>) -> Result<TasksService<'a>, AppError> {
    service_for(app_state(ctx))
}

fn service_for(state: &AppState) -> Result<TasksService<'_>, AppError> {
    let db = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::Unavailable("The database is not configured.".into()))?;
    Ok(TasksService {
        db,
        events: &state.events,
        authorizer: state.authorizer.as_ref(),
    })
}

/// Inbox use cases bound to this request's state.
fn inbox<'a>(ctx: &Context<'a>) -> Result<Inbox<'a>, AppError> {
    let state = app_state(ctx);
    let service = service_for(state)?;
    Ok(Inbox {
        db: service.db,
        events: service.events,
        authorizer: service.authorizer,
    })
}

/// A user row as the shared `User` type.
pub(crate) fn user_from(row: UserRow) -> User {
    let display_name = display_name_for(row.display_name.as_deref(), row.email.as_deref(), &row.id);
    User {
        id: ID(row.id),
        email: row.email,
        display_name,
    }
}

/// A service page as a Relay connection.
pub(crate) fn to_connection<T, N, Name, EdgeName>(
    page: Page<T>,
    mut map: impl FnMut(T) -> N,
) -> Connection<String, N, EmptyFields, EmptyFields, Name, EdgeName>
where
    N: OutputType,
    Name: ConnectionNameType,
    EdgeName: EdgeNameType,
{
    let mut connection = Connection::new(page.has_previous_page, page.has_next_page);
    connection.edges.extend(
        page.items
            .into_iter()
            .map(|(cursor, item)| Edge::new(cursor, map(item))),
    );
    connection
}

/// Public key of a group: `key`, or `key/subKey` with a sub-grouping.
fn group_keys(keys: &[(TaskGroupBy, String)]) -> String {
    keys.iter()
        .map(|(_, key)| key.as_str())
        .collect::<Vec<_>>()
        .join("/")
}

// --------------------------------------------------------------------- query

/// Queries of the tasks and projects module.
#[derive(Default)]
pub struct TasksQuery;

#[Object]
impl TasksQuery {
    /// Projects of a workspace the viewer can see, in manual order.
    /// Permission: workspace member (private projects need membership).
    // Each argument is a GraphQL argument of the field; async-graphql maps
    // them one to one, so the list cannot be grouped into a struct.
    #[allow(clippy::too_many_arguments)]
    async fn projects(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        team_id: Option<ID>,
        #[graphql(default = false)] include_archived: bool,
        search: Option<String>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, Project>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let page = service(ctx)?
                .list_projects(
                    &viewer,
                    parse_id(&workspace_id, "Workspace")?,
                    optional_id(&team_id, "Team")?,
                    include_archived,
                    search.as_deref(),
                    first,
                    after.as_deref(),
                )
                .await?;
            Ok::<_, AppError>(to_connection(page, Project))
        }
        .await
        .extend()
    }

    /// A project. Permission: `project:view`; null when it does not exist
    /// or the viewer cannot see it.
    async fn project(&self, ctx: &Context<'_>, id: ID) -> async_graphql::Result<Option<Project>> {
        async {
            let viewer = current_viewer(ctx).await?;
            match service(ctx)?
                .project(&viewer, parse_id(&id, "Project")?)
                .await
            {
                Ok(project) => Ok(Some(Project(project))),
                Err(AppError::NotFound(_)) => Ok(None),
                Err(error) => Err(error),
            }
        }
        .await
        .extend()
    }

    /// A project by key. Permission: `project:view`.
    async fn project_by_key(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        key: String,
    ) -> async_graphql::Result<Option<Project>> {
        async {
            let viewer = current_viewer(ctx).await?;
            match service(ctx)?
                .project_by_key(&viewer, parse_id(&workspace_id, "Workspace")?, &key)
                .await
            {
                Ok(project) => Ok(Some(Project(project))),
                Err(AppError::NotFound(_)) => Ok(None),
                Err(error) => Err(error),
            }
        }
        .await
        .extend()
    }

    /// A task. Permission: `task:view`; null when hidden or missing.
    async fn task(&self, ctx: &Context<'_>, id: ID) -> async_graphql::Result<Option<Task>> {
        async {
            let viewer = current_viewer(ctx).await?;
            match service(ctx)?.task(&viewer, parse_id(&id, "Task")?).await {
                Ok(task) => Ok(Some(Task(task))),
                Err(AppError::NotFound(_)) => Ok(None),
                Err(error) => Err(error),
            }
        }
        .await
        .extend()
    }

    /// A task by identifier; accepts current and old identifiers (aliases).
    /// Permission: `task:view`.
    async fn task_by_identifier(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        identifier: String,
    ) -> async_graphql::Result<Option<Task>> {
        async {
            let viewer = current_viewer(ctx).await?;
            match service(ctx)?
                .task_by_identifier(&viewer, parse_id(&workspace_id, "Workspace")?, &identifier)
                .await
            {
                Ok(task) => Ok(Some(Task(task))),
                Err(AppError::NotFound(_)) => Ok(None),
                Err(error) => Err(error),
            }
        }
        .await
        .extend()
    }

    /// Filtered, ordered tasks with keyset pagination, limited to what the
    /// viewer can see. Errors: INVALID_FILTER, INVALID_CURSOR.
    async fn tasks(
        &self,
        ctx: &Context<'_>,
        input: TaskQueryInput,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, Task>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            let query = service.prepare_query(&viewer, &input.into_query()?).await?;
            let page = service.list_tasks(&query, first, after.as_deref()).await?;
            Ok::<_, AppError>(to_connection(page, Task))
        }
        .await
        .extend()
    }

    /// Groups of a list or board with counts; each group pages its tasks.
    async fn task_groups(
        &self,
        ctx: &Context<'_>,
        input: TaskQueryInput,
        group_by: TaskGroupBy,
        sub_group_by: Option<TaskGroupBy>,
    ) -> async_graphql::Result<Vec<TaskGroup>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            let query = service.prepare_query(&viewer, &input.into_query()?).await?;
            let groups = service.task_groups(&query, group_by, sub_group_by).await?;
            Ok::<_, AppError>(
                groups
                    .into_iter()
                    .map(|group| TaskGroup {
                        key: group_keys(&group.keys),
                        label: group.label,
                        count: group.count,
                        query: query.clone(),
                        keys: group.keys,
                    })
                    .collect(),
            )
        }
        .await
        .extend()
    }

    /// Tasks by due date between two dates (at most 62 days), at most
    /// `perDayLimit` per day.
    async fn task_calendar(
        &self,
        ctx: &Context<'_>,
        input: TaskQueryInput,
        from: Date,
        to: Date,
        #[graphql(default = 20)] per_day_limit: i32,
        #[graphql(default = false)] use_start_date: bool,
    ) -> async_graphql::Result<Vec<TaskCalendarDay>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            let query = service.prepare_query(&viewer, &input.into_query()?).await?;
            let days = service
                .task_calendar(
                    &query,
                    from.0,
                    to.0,
                    i64::from(per_day_limit),
                    use_start_date,
                )
                .await?;
            Ok::<_, AppError>(days.into_iter().map(TaskCalendarDay).collect())
        }
        .await
        .extend()
    }

    /// Quick search for pickers and the command palette: exact identifier
    /// first, then titles by similarity.
    async fn search_tasks(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        query: String,
        project_id: Option<ID>,
        #[graphql(default = 20)] first: i32,
    ) -> async_graphql::Result<Vec<Task>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let tasks = service(ctx)?
                .search_tasks(
                    &viewer,
                    parse_id(&workspace_id, "Workspace")?,
                    &query,
                    optional_id(&project_id, "Project")?,
                    first,
                )
                .await?;
            Ok::<_, AppError>(tasks.into_iter().map(Task).collect())
        }
        .await
        .extend()
    }

    /// Workspace labels, plus one project's labels when `projectId` is set.
    async fn labels(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        project_id: Option<ID>,
    ) -> async_graphql::Result<Vec<Label>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let labels = service(ctx)?
                .labels(
                    &viewer,
                    parse_id(&workspace_id, "Workspace")?,
                    optional_id(&project_id, "Project")?,
                )
                .await?;
            Ok::<_, AppError>(labels.into_iter().map(Label).collect())
        }
        .await
        .extend()
    }

    /// The viewer's personal views plus every shared view they can see.
    async fn saved_views(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        project_id: Option<ID>,
    ) -> async_graphql::Result<Vec<SavedView>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let views = service(ctx)?
                .saved_views(
                    &viewer,
                    parse_id(&workspace_id, "Workspace")?,
                    optional_id(&project_id, "Project")?,
                )
                .await?;
            Ok::<_, AppError>(views.into_iter().map(SavedView::from).collect())
        }
        .await
        .extend()
    }

    /// A saved view the viewer can see (null otherwise).
    async fn saved_view(
        &self,
        ctx: &Context<'_>,
        id: ID,
    ) -> async_graphql::Result<Option<SavedView>> {
        async {
            let viewer = current_viewer(ctx).await?;
            match service(ctx)?
                .saved_view(&viewer, parse_id(&id, "View")?)
                .await
            {
                Ok(view) => Ok(Some(SavedView::from(view))),
                Err(AppError::NotFound(_)) => Ok(None),
                Err(error) => Err(error),
            }
        }
        .await
        .extend()
    }

    /// Tasks assigned to the viewer across projects, grouped (by status
    /// category by default), earliest due date first.
    async fn my_tasks(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        #[graphql(default_with = "TaskGroupBy::StatusCategory")] group_by: TaskGroupBy,
        time_zone: Option<String>,
    ) -> async_graphql::Result<Vec<TaskGroup>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            let query = service
                .prepare_query(
                    &viewer,
                    &TaskQuery {
                        workspace_id: parse_id(&workspace_id, "Workspace")?,
                        filter: Some(serde_json::json!({
                            "v": 1, "op": "and",
                            "conditions": [{ "field": "assignee", "cmp": "in", "value": ["@me"] }]
                        })),
                        order: crate::tasks::task_read::TaskOrder::DueDate,
                        include_subtasks: true,
                        time_zone,
                        ..TaskQuery::default()
                    },
                )
                .await?;
            let groups = service.task_groups(&query, group_by, None).await?;
            Ok::<_, AppError>(
                groups
                    .into_iter()
                    .map(|group| TaskGroup {
                        key: group_keys(&group.keys),
                        label: group.label,
                        count: group.count,
                        query: query.clone(),
                        keys: group.keys,
                    })
                    .collect(),
            )
        }
        .await
        .extend()
    }

    /// The viewer's inbox in a workspace, newest activity first. Own only.
    // Each argument is a GraphQL argument of the field; async-graphql maps
    // them one to one, so the list cannot be grouped into a struct.
    #[allow(clippy::too_many_arguments)]
    async fn notifications(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        #[graphql(default = true)] include_read: bool,
        #[graphql(default = false)] include_archived: bool,
        kinds: Option<Vec<String>>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, Notification>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let page = inbox(ctx)?
                .list(
                    &viewer,
                    parse_id(&workspace_id, "Workspace")?,
                    include_read,
                    include_archived,
                    kinds,
                    first,
                    after.as_deref(),
                )
                .await?;
            Ok::<_, AppError>(to_connection(page, Notification))
        }
        .await
        .extend()
    }

    /// Unread, visible notifications of the viewer.
    async fn unread_notification_count(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<i32> {
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(
                inbox(ctx)?
                    .unread_count(&viewer, parse_id(&workspace_id, "Workspace")?)
                    .await? as i32,
            )
        }
        .await
        .extend()
    }

    /// Every notification kind with the viewer's settings.
    async fn notification_preferences(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<Vec<NotificationPreference>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let rows = inbox(ctx)?
                .preferences(&viewer, parse_id(&workspace_id, "Workspace")?)
                .await?;
            Ok::<_, AppError>(
                rows.into_iter()
                    .map(|(kind, in_app, email)| NotificationPreference {
                        kind,
                        in_app,
                        email,
                    })
                    .collect(),
            )
        }
        .await
        .extend()
    }

    /// Texts mentioning a target (`targetKind`: user, group, task, project,
    /// doc, channel, message), newest first. Hidden sources keep their row
    /// without container or excerpt.
    async fn mentions_of(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        target_kind: String,
        target_id: ID,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, Mention>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let page = service(ctx)?
                .mentions_of(
                    &viewer,
                    parse_id(&workspace_id, "Workspace")?,
                    &target_kind,
                    target_id.trim(),
                    first,
                    after.as_deref(),
                )
                .await?;
            Ok::<_, AppError>(to_connection(page, Mention))
        }
        .await
        .extend()
    }

    /// Draft task built from a source (chat message...) to prefill the
    /// composer. Errors: UNKNOWN_SOURCE_KIND, SOURCE_NOT_FOUND.
    async fn prepare_task_from_source(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        source: TaskSourceInput,
    ) -> async_graphql::Result<TaskSourceDraft> {
        async {
            let viewer = current_viewer(ctx).await?;
            let draft = service(ctx)?
                .prepare_task_from_source(
                    &viewer,
                    parse_id(&workspace_id, "Workspace")?,
                    &source.kind,
                    &source.id,
                )
                .await?;
            Ok::<_, AppError>(TaskSourceDraft(draft))
        }
        .await
        .extend()
    }
}

// ------------------------------------------------------------------ mutation

/// Mutations of the tasks and projects module.
#[derive(Default)]
pub struct TasksMutation;

/// Runs a mutation body with the viewer and the service, converting errors.
macro_rules! with_service {
    ($ctx:expr, |$viewer:ident, $service:ident| $body:expr) => {
        async {
            let $viewer = current_viewer($ctx).await?;
            let $service = service($ctx)?;
            $body
        }
        .await
        .extend()
    };
}

#[Object]
impl TasksMutation {
    /// Creates a project; the creator becomes its lead. Permission:
    /// `project:create`. Errors: INVALID_PROJECT_KEY, PROJECT_KEY_TAKEN,
    /// TEAM_NOT_FOUND, NOT_A_WORKSPACE_MEMBER.
    async fn create_project(
        &self,
        ctx: &Context<'_>,
        input: CreateProjectInput,
    ) -> async_graphql::Result<Project> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Project(
            service.create_project(&viewer, input.into_new()?).await?
        )))
    }

    /// Edits a project. Permission: `project:update`. Errors:
    /// VERSION_CONFLICT, PROJECT_KEY_TAKEN, INVALID_PROJECT_KEY.
    async fn update_project(
        &self,
        ctx: &Context<'_>,
        input: UpdateProjectInput,
    ) -> async_graphql::Result<Project> {
        with_service!(ctx, |viewer, service| {
            let (project_id, patch) = input.into_patch()?;
            Ok::<_, AppError>(Project(
                service.update_project(&viewer, project_id, patch).await?,
            ))
        })
    }

    /// Archives a project. Permission: `project:archive`.
    async fn archive_project(
        &self,
        ctx: &Context<'_>,
        project_id: ID,
    ) -> async_graphql::Result<Project> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Project(
            service
                .set_project_archived(&viewer, parse_id(&project_id, "Project")?, true)
                .await?
        )))
    }

    /// Unarchives a project. Permission: `project:archive`.
    async fn unarchive_project(
        &self,
        ctx: &Context<'_>,
        project_id: ID,
    ) -> async_graphql::Result<Project> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Project(
            service
                .set_project_archived(&viewer, parse_id(&project_id, "Project")?, false)
                .await?
        )))
    }

    /// Deletes a project and its tasks (restorable). Permission:
    /// `project:delete`.
    async fn delete_project(&self, ctx: &Context<'_>, project_id: ID) -> async_graphql::Result<ID> {
        with_service!(ctx, |viewer, service| {
            service
                .delete_project(&viewer, parse_id(&project_id, "Project")?)
                .await?;
            Ok::<_, AppError>(project_id.clone())
        })
    }

    /// Restores a deleted project and its tasks. Permission:
    /// `project:delete`. Errors: PROJECT_KEY_TAKEN.
    async fn restore_project(
        &self,
        ctx: &Context<'_>,
        project_id: ID,
    ) -> async_graphql::Result<Project> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Project(
            service
                .restore_project(&viewer, parse_id(&project_id, "Project")?)
                .await?
        )))
    }

    /// Adds members (or changes their role) and removes others.
    /// Permission: `project:manage_members`.
    async fn set_project_members(
        &self,
        ctx: &Context<'_>,
        project_id: ID,
        add: Option<Vec<ProjectMemberInput>>,
        remove_user_ids: Option<Vec<ID>>,
    ) -> async_graphql::Result<Project> {
        with_service!(ctx, |viewer, service| {
            let add: Vec<(String, ProjectMemberRole)> = add
                .unwrap_or_default()
                .into_iter()
                .map(|m| (m.user_id.0, m.role))
                .collect();
            Ok::<_, AppError>(Project(
                service
                    .set_project_members(
                        &viewer,
                        parse_id(&project_id, "Project")?,
                        add,
                        user_ids(remove_user_ids),
                    )
                    .await?,
            ))
        })
    }

    /// Replaces a project's statuses and transitions. Permission:
    /// `project:manage_workflow`. Errors: WORKFLOW_INCOMPLETE,
    /// STATUS_IN_USE, STATUS_NOT_IN_PROJECT.
    async fn set_workflow(
        &self,
        ctx: &Context<'_>,
        input: SetWorkflowInput,
    ) -> async_graphql::Result<Project> {
        with_service!(ctx, |viewer, service| {
            let (project_id, change) = input.into_change()?;
            Ok::<_, AppError>(Project(
                service.set_workflow(&viewer, project_id, change).await?,
            ))
        })
    }

    /// Moves a project in the sidebar right after `afterProjectId` (first
    /// when omitted). Permission: `project:update`.
    async fn reorder_projects(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        project_id: ID,
        after_project_id: Option<ID>,
    ) -> async_graphql::Result<Project> {
        with_service!(ctx, |viewer, service| {
            let _ = parse_id(&workspace_id, "Workspace")?;
            Ok::<_, AppError>(Project(
                service
                    .reorder_project(
                        &viewer,
                        parse_id(&project_id, "Project")?,
                        optional_id(&after_project_id, "Project")?,
                    )
                    .await?,
            ))
        })
    }

    /// Creates a task. Permission: `task:create` (plus `task:assign` with
    /// assignees, `task:update` on the parent). Errors: ARCHIVED,
    /// STATUS_NOT_IN_PROJECT, ASSIGNEE_NO_ACCESS, TOO_MANY_ASSIGNEES,
    /// LABEL_NOT_APPLICABLE, PARENT_CYCLE, SUBTASK_DEPTH_EXCEEDED.
    async fn create_task(
        &self,
        ctx: &Context<'_>,
        input: CreateTaskInput,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Task(
            service.create_task(&viewer, input.into_new()?).await?
        )))
    }

    /// Edits task fields. Permission: `task:update` (`project:manage_workflow`
    /// with `force`). Errors: VERSION_CONFLICT, TRANSITION_NOT_ALLOWED,
    /// STATUS_NOT_IN_PROJECT, PARENT_CYCLE, SUBTASK_DEPTH_EXCEEDED.
    async fn update_task(
        &self,
        ctx: &Context<'_>,
        input: UpdateTaskInput,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| {
            let (task_id, change) = input.into_change()?;
            Ok::<_, AppError>(Task(service.update_task(&viewer, task_id, change).await?))
        })
    }

    /// Multi-select edits; max 250 tasks; all or nothing. Errors:
    /// TOO_MANY_ITEMS, FORBIDDEN naming the first task that cannot change.
    async fn update_tasks(
        &self,
        ctx: &Context<'_>,
        task_ids: Vec<ID>,
        patch: TaskPatchInput,
    ) -> async_graphql::Result<Vec<Task>> {
        with_service!(ctx, |viewer, service| {
            let ids = ids(&task_ids, "Task")?;
            let (change, move_to) = patch.into_change()?;
            let tasks = service.update_tasks(&viewer, &ids, change, move_to).await?;
            Ok::<_, AppError>(tasks.into_iter().map(Task).collect())
        })
    }

    /// Manual order and board drops. Permission: `task:update`.
    async fn move_task(
        &self,
        ctx: &Context<'_>,
        input: MoveTaskInput,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| {
            let (task_id, movement) = input.into_move()?;
            Ok::<_, AppError>(Task(service.move_task(&viewer, task_id, movement).await?))
        })
    }

    /// Moves a task (and its sub-tasks by default) to another project; old
    /// identifiers keep working. Permissions: `task:update` on the task,
    /// `task:create` in the target.
    async fn move_task_to_project(
        &self,
        ctx: &Context<'_>,
        task_id: ID,
        project_id: ID,
        status_id: Option<ID>,
        #[graphql(default = true)] include_subtasks: bool,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Task(
            service
                .move_task_to_project(
                    &viewer,
                    parse_id(&task_id, "Task")?,
                    parse_id(&project_id, "Project")?,
                    optional_id(&status_id, "Status")?,
                    include_subtasks,
                )
                .await?
        )))
    }

    /// Replaces the assignees. Permission: `task:assign`. Errors:
    /// ASSIGNEE_NO_ACCESS, TOO_MANY_ASSIGNEES.
    async fn set_task_assignees(
        &self,
        ctx: &Context<'_>,
        task_id: ID,
        user_ids: Vec<ID>,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Task(
            service
                .set_task_assignees(
                    &viewer,
                    parse_id(&task_id, "Task")?,
                    user_ids.iter().map(|id| id.0.clone()).collect(),
                )
                .await?
        )))
    }

    /// Replaces the labels. Permission: `task:update`. Errors:
    /// LABEL_NOT_APPLICABLE.
    async fn set_task_labels(
        &self,
        ctx: &Context<'_>,
        task_id: ID,
        label_ids: Vec<ID>,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Task(
            service
                .set_task_labels(
                    &viewer,
                    parse_id(&task_id, "Task")?,
                    ids(&label_ids, "Label")?
                )
                .await?
        )))
    }

    /// Links two tasks. Permission: `task:update` on the task, `task:view`
    /// on the other. Errors: BLOCKING_CYCLE, RELATION_EXISTS.
    // Each argument is a GraphQL argument of the field; async-graphql maps
    // them one to one, so the list cannot be grouped into a struct.
    #[allow(clippy::too_many_arguments)]
    async fn add_task_relation(
        &self,
        ctx: &Context<'_>,
        task_id: ID,
        kind: TaskRelationKind,
        other_task_id: ID,
        #[graphql(default_with = "TaskRelationDirection::Outgoing")]
        direction: TaskRelationDirection,
        #[graphql(default = false)] cancel_duplicate: bool,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Task(
            service
                .add_relation(
                    &viewer,
                    parse_id(&task_id, "Task")?,
                    kind,
                    parse_id(&other_task_id, "Task")?,
                    direction,
                    cancel_duplicate,
                )
                .await?
        )))
    }

    /// Removes a relation. Permission: `task:update` on either task.
    async fn remove_task_relation(
        &self,
        ctx: &Context<'_>,
        relation_id: ID,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Task(
            service
                .remove_relation(&viewer, parse_id(&relation_id, "Relation")?)
                .await?
        )))
    }

    /// Deletes tasks (restorable). Permission: `task:delete`, or the
    /// creator within 10 minutes. Max 250, all or nothing.
    async fn delete_tasks(
        &self,
        ctx: &Context<'_>,
        task_ids: Vec<ID>,
    ) -> async_graphql::Result<Vec<ID>> {
        with_service!(ctx, |viewer, service| {
            service
                .delete_tasks(&viewer, &ids(&task_ids, "Task")?)
                .await?;
            Ok::<_, AppError>(task_ids.clone())
        })
    }

    /// Restores deleted tasks. Same permission as deleting.
    async fn restore_tasks(
        &self,
        ctx: &Context<'_>,
        task_ids: Vec<ID>,
    ) -> async_graphql::Result<Vec<Task>> {
        with_service!(ctx, |viewer, service| {
            let tasks = service
                .restore_tasks(&viewer, &ids(&task_ids, "Task")?)
                .await?;
            Ok::<_, AppError>(tasks.into_iter().map(Task).collect())
        })
    }

    /// Follows or mutes a task. Permission: `task:view`.
    async fn subscribe_to_task(
        &self,
        ctx: &Context<'_>,
        task_id: ID,
        subscribed: bool,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Task(
            service
                .subscribe_to_task(&viewer, parse_id(&task_id, "Task")?, subscribed)
                .await?
        )))
    }

    /// Comments on a task. Permission: `task:comment`. Errors:
    /// INVALID_COMMENT, INVALID_PARENT_COMMENT.
    async fn create_comment(
        &self,
        ctx: &Context<'_>,
        input: CreateCommentInput,
    ) -> async_graphql::Result<TaskComment> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(TaskComment(
            service
                .create_comment(
                    &viewer,
                    parse_id(&input.task_id, "Task")?,
                    &input.body,
                    optional_id(&input.parent_comment_id, "Comment")?,
                )
                .await?
        )))
    }

    /// Edits the viewer's own comment. Permission: `task:comment`, author
    /// only. Errors: VERSION_CONFLICT.
    async fn update_comment(
        &self,
        ctx: &Context<'_>,
        comment_id: ID,
        body: String,
        expected_version: Option<i32>,
    ) -> async_graphql::Result<TaskComment> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(TaskComment(
            service
                .update_comment(
                    &viewer,
                    parse_id(&comment_id, "Comment")?,
                    &body,
                    expected_version
                )
                .await?
        )))
    }

    /// Deletes a comment: own with `task:comment`, others' with
    /// `comment:moderate`.
    async fn delete_comment(&self, ctx: &Context<'_>, comment_id: ID) -> async_graphql::Result<ID> {
        with_service!(ctx, |viewer, service| {
            service
                .delete_comment(&viewer, parse_id(&comment_id, "Comment")?)
                .await?;
            Ok::<_, AppError>(comment_id.clone())
        })
    }

    /// Resolves or reopens a thread. Permission: `task:comment`.
    async fn resolve_comment_thread(
        &self,
        ctx: &Context<'_>,
        comment_id: ID,
        resolved: bool,
    ) -> async_graphql::Result<TaskComment> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(TaskComment(
            service
                .resolve_comment_thread(&viewer, parse_id(&comment_id, "Comment")?, resolved)
                .await?
        )))
    }

    /// Adds or removes the viewer's reaction. Permission: `task:comment`.
    async fn toggle_comment_reaction(
        &self,
        ctx: &Context<'_>,
        comment_id: ID,
        emoji: String,
    ) -> async_graphql::Result<TaskComment> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(TaskComment(
            service
                .toggle_reaction(&viewer, parse_id(&comment_id, "Comment")?, &emoji)
                .await?
        )))
    }

    /// Creates a label. Permission: `label:manage` (workspace or project).
    /// Errors: LABEL_NAME_TAKEN, INVALID_COLOR.
    async fn create_label(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        project_id: Option<ID>,
        name: String,
        color: String,
        description: Option<String>,
    ) -> async_graphql::Result<Label> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Label(
            service
                .create_label(
                    &viewer,
                    parse_id(&workspace_id, "Workspace")?,
                    optional_id(&project_id, "Project")?,
                    &name,
                    &color,
                    description.clone(),
                )
                .await?
        )))
    }

    /// Edits a label. Permission: `label:manage`.
    async fn update_label(
        &self,
        ctx: &Context<'_>,
        label_id: ID,
        name: Option<String>,
        color: Option<String>,
        description: Option<String>,
    ) -> async_graphql::Result<Label> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Label(
            service
                .update_label(
                    &viewer,
                    parse_id(&label_id, "Label")?,
                    name.as_deref(),
                    color.as_deref(),
                    description.clone(),
                )
                .await?
        )))
    }

    /// Deletes a label and takes it off every task. Permission: `label:manage`.
    async fn delete_label(&self, ctx: &Context<'_>, label_id: ID) -> async_graphql::Result<ID> {
        with_service!(ctx, |viewer, service| {
            service
                .delete_label(&viewer, parse_id(&label_id, "Label")?)
                .await?;
            Ok::<_, AppError>(label_id.clone())
        })
    }

    /// Merges `sourceLabelId` into `targetLabelId` on every task, then
    /// deletes the source. Permission: `label:manage` on both.
    async fn merge_labels(
        &self,
        ctx: &Context<'_>,
        source_label_id: ID,
        target_label_id: ID,
    ) -> async_graphql::Result<Label> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(Label(
            service
                .merge_labels(
                    &viewer,
                    parse_id(&source_label_id, "Label")?,
                    parse_id(&target_label_id, "Label")?,
                )
                .await?
        )))
    }

    /// Saves a view. Permission: `task:view` (personal) or `view:share`
    /// (project, workspace). Errors: INVALID_FILTER, INVALID_DISPLAY.
    async fn create_saved_view(
        &self,
        ctx: &Context<'_>,
        input: SavedViewInput,
    ) -> async_graphql::Result<SavedView> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(SavedView::from(
            service
                .create_saved_view(&viewer, input.into_input()?)
                .await?
        )))
    }

    /// Replaces a saved view. Personal: owner only; shared: `view:share`.
    async fn update_saved_view(
        &self,
        ctx: &Context<'_>,
        view_id: ID,
        input: SavedViewInput,
        expected_version: Option<i32>,
    ) -> async_graphql::Result<SavedView> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(SavedView::from(
            service
                .update_saved_view(
                    &viewer,
                    parse_id(&view_id, "View")?,
                    input.into_input()?,
                    expected_version,
                )
                .await?
        )))
    }

    /// Deletes a saved view (same rule as editing).
    async fn delete_saved_view(&self, ctx: &Context<'_>, view_id: ID) -> async_graphql::Result<ID> {
        with_service!(ctx, |viewer, service| {
            service
                .delete_saved_view(&viewer, parse_id(&view_id, "View")?)
                .await?;
            Ok::<_, AppError>(view_id.clone())
        })
    }

    /// Pins a visible view to the viewer's sidebar, or unpins it.
    async fn pin_saved_view(
        &self,
        ctx: &Context<'_>,
        view_id: ID,
        pinned: bool,
        after_view_id: Option<ID>,
    ) -> async_graphql::Result<SavedView> {
        with_service!(ctx, |viewer, service| Ok::<_, AppError>(SavedView::from(
            service
                .pin_saved_view(
                    &viewer,
                    parse_id(&view_id, "View")?,
                    pinned,
                    optional_id(&after_view_id, "View")?,
                )
                .await?
        )))
    }

    /// Creates a task from a source (chat message, email...) with a
    /// backlink. Permission: `task:create` plus the source's own read
    /// check. Errors: UNKNOWN_SOURCE_KIND, SOURCE_NOT_FOUND.
    async fn create_task_from_source(
        &self,
        ctx: &Context<'_>,
        input: CreateTaskFromSourceInput,
    ) -> async_graphql::Result<Task> {
        with_service!(ctx, |viewer, service| {
            let workspace_id = parse_id(&input.workspace_id, "Workspace")?;
            let options = input
                .options
                .map(|json| json.0)
                .unwrap_or(serde_json::Value::Null);
            Ok::<_, AppError>(Task(
                service
                    .create_task_from_source(
                        &viewer,
                        workspace_id,
                        &input.source.kind,
                        &input.source.id,
                        input.task.into_new()?,
                        options,
                    )
                    .await?,
            ))
        })
    }

    /// Marks notifications read (`ids`, or `all`). Own only.
    async fn mark_notifications_read(
        &self,
        ctx: &Context<'_>,
        ids: Option<Vec<ID>>,
        all: Option<bool>,
        workspace_id: ID,
    ) -> async_graphql::Result<i32> {
        async {
            let viewer = current_viewer(ctx).await?;
            let ids = ids
                .map(|list| inputs::ids(&list, "Notification"))
                .transpose()?;
            Ok::<_, AppError>(
                inbox(ctx)?
                    .mark_read(
                        &viewer,
                        parse_id(&workspace_id, "Workspace")?,
                        ids,
                        all.unwrap_or(false),
                    )
                    .await? as i32,
            )
        }
        .await
        .extend()
    }

    /// Marks one notification unread. Own only.
    async fn mark_notification_unread(
        &self,
        ctx: &Context<'_>,
        id: ID,
    ) -> async_graphql::Result<Notification> {
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(Notification(
                inbox(ctx)?
                    .mark_unread(&viewer, parse_id(&id, "Notification")?)
                    .await?,
            ))
        }
        .await
        .extend()
    }

    /// Archives notifications (`ids`, or every read one with `allRead`).
    async fn archive_notifications(
        &self,
        ctx: &Context<'_>,
        ids: Option<Vec<ID>>,
        all_read: Option<bool>,
        workspace_id: ID,
    ) -> async_graphql::Result<i32> {
        async {
            let viewer = current_viewer(ctx).await?;
            let ids = ids
                .map(|list| inputs::ids(&list, "Notification"))
                .transpose()?;
            Ok::<_, AppError>(
                inbox(ctx)?
                    .archive(
                        &viewer,
                        parse_id(&workspace_id, "Workspace")?,
                        ids,
                        all_read.unwrap_or(false),
                    )
                    .await? as i32,
            )
        }
        .await
        .extend()
    }

    /// Hides a notification until a moment in the future.
    async fn snooze_notification(
        &self,
        ctx: &Context<'_>,
        id: ID,
        until: chrono::DateTime<Utc>,
    ) -> async_graphql::Result<Notification> {
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(Notification(
                inbox(ctx)?
                    .snooze(&viewer, parse_id(&id, "Notification")?, until)
                    .await?,
            ))
        }
        .await
        .extend()
    }

    /// Sets one notification preference.
    async fn set_notification_preference(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        kind: String,
        in_app: bool,
        email: bool,
    ) -> async_graphql::Result<NotificationPreference> {
        async {
            let viewer = current_viewer(ctx).await?;
            let (kind, in_app, email) = inbox(ctx)?
                .set_preference(
                    &viewer,
                    parse_id(&workspace_id, "Workspace")?,
                    &kind,
                    in_app,
                    email,
                )
                .await?;
            Ok::<_, AppError>(NotificationPreference {
                kind,
                in_app,
                email,
            })
        }
        .await
        .extend()
    }
}

// -------------------------------------------------------------- subscription

/// What a subscription does with one event.
enum Step<T> {
    Skip,
    Emit(T),
    /// Send this, then end the stream (access revoked).
    EmitAndEnd(T),
}

/// Shared loop of every subscription: listens to the broker, ends with
/// UNAUTHENTICATED when the token expires, and asks `handle` what to do
/// with each event of the workspace.
fn event_stream<T, F, Fut>(
    state: AppState,
    viewer: Viewer,
    workspace_id: Uuid,
    handle: F,
) -> impl Stream<Item = async_graphql::Result<T>> + use<T, F, Fut>
where
    T: Send + 'static,
    F: Fn(AppState, Viewer, Arc<DomainEvent>) -> Fut + Send + 'static,
    Fut: Future<Output = Result<Step<T>, AppError>> + Send,
{
    let mut receiver = state.events.subscribe();
    let seconds_left = viewer
        .token_expires_at
        .saturating_sub(unix_now())
        .saturating_add(CLOCK_LEEWAY_SECONDS);
    async_stream::stream! {
        let token_expiry = tokio::time::sleep(Duration::from_secs(seconds_left));
        tokio::pin!(token_expiry);
        loop {
            tokio::select! {
                () = &mut token_expiry => {
                    yield Err(AppError::Unauthenticated(TokenError::Expired.to_string()).extend());
                    break;
                }
                received = receiver.recv() => match received {
                    Ok(event) => {
                        if event.workspace_id != Some(workspace_id) {
                            continue;
                        }
                        match handle(state.clone(), viewer.clone(), event).await {
                            Ok(Step::Skip) => {}
                            Ok(Step::Emit(item)) => yield Ok(item),
                            Ok(Step::EmitAndEnd(item)) => {
                                yield Ok(item);
                                break;
                            }
                            Err(error) => tracing::warn!(%error, "subscription event skipped"),
                        }
                    }
                    Err(RecvError::Lagged(missed)) => {
                        tracing::warn!(missed, "a subscriber was too slow and missed events");
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        }
    }
}

/// Maps a task domain event to its GraphQL type.
fn task_event_type(kind: &str) -> Option<TaskEventType> {
    Some(match kind {
        task_events::TASK_CREATED => TaskEventType::Created,
        task_events::TASK_UPDATED
        | task_events::TASK_ASSIGNEES_CHANGED
        | task_events::TASK_LABELS_CHANGED
        | task_events::TASK_MENTIONED
        | task_events::TASK_SUBSCRIPTION_CHANGED => TaskEventType::Updated,
        task_events::TASK_DELETED => TaskEventType::Deleted,
        task_events::TASK_RESTORED => TaskEventType::Restored,
        task_events::TASK_MOVED => TaskEventType::Moved,
        task_events::TASK_COMMENT_CREATED => TaskEventType::CommentAdded,
        task_events::TASK_COMMENT_UPDATED | task_events::TASK_COMMENT_RESOLVED => {
            TaskEventType::CommentUpdated
        }
        task_events::TASK_COMMENT_DELETED => TaskEventType::CommentDeleted,
        task_events::TASK_COMMENT_REACTION_CHANGED => TaskEventType::ReactionChanged,
        task_events::TASK_RELATION_ADDED | task_events::TASK_RELATION_REMOVED => {
            TaskEventType::RelationChanged
        }
        _ => return None,
    })
}

/// Changed field names of a task event, for cache patching.
fn changed_fields(event: &DomainEvent) -> Vec<String> {
    match event.kind.as_str() {
        task_events::TASK_ASSIGNEES_CHANGED => vec!["assignees".into()],
        task_events::TASK_LABELS_CHANGED => vec!["labels".into()],
        task_events::TASK_SUBSCRIPTION_CHANGED => vec!["subscribers".into()],
        task_events::TASK_MENTIONED => vec!["mentions".into()],
        task_events::TASK_RELATION_ADDED | task_events::TASK_RELATION_REMOVED => {
            vec!["relations".into()]
        }
        _ => event.payload["fields"]
            .as_array()
            .map(|fields| {
                fields
                    .iter()
                    .filter_map(|f| f.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Builds the TaskEvent the viewer may see for one domain event, or
/// `None` when they cannot see the task.
async fn task_event_for(
    state: &AppState,
    viewer: &Viewer,
    event: &DomainEvent,
) -> Result<Option<TaskEvent>, AppError> {
    let (Some(event_type), Some(task_id), Some(project_id)) = (
        task_event_type(&event.kind),
        task_id_of(event),
        project_id_of(event),
    ) else {
        return Ok(None);
    };
    let service = service_for(state)?;
    let mut connection = service.db.acquire().await?;
    let Ok(project) = TasksService::load_project(&mut connection, project_id, false).await else {
        return Ok(None);
    };
    if service.decide(viewer, &project, TASK_VIEW).await? != Decision::Allow {
        return Ok(None);
    }
    let task = if event_type == TaskEventType::Deleted {
        None
    } else {
        TasksService::load_task(&mut connection, task_id, false, false)
            .await
            .ok()
    };
    let comment = match uuid_field(&event.payload, "commentId") {
        Some(comment_id) if event_type != TaskEventType::CommentDeleted => {
            service.comment(viewer, comment_id).await.ok()
        }
        _ => None,
    };
    Ok(Some(TaskEvent {
        event_type,
        task_id,
        project_id,
        task,
        comment,
        fields: changed_fields(event),
        actor_id: event.payload["actorId"].as_str().map(str::to_string),
        occurred_at: event.created_at,
    }))
}

/// The ACCESS_REVOKED event that ends a task stream.
fn access_revoked(task_id: Uuid, project_id: Uuid) -> TaskEvent {
    TaskEvent {
        event_type: TaskEventType::AccessRevoked,
        task_id,
        project_id,
        task: None,
        comment: None,
        fields: Vec::new(),
        actor_id: None,
        occurred_at: Utc::now(),
    }
}

/// Does the viewer still see the project (`permission` in it)?
async fn still_allowed(
    state: &AppState,
    viewer: &Viewer,
    project_id: Uuid,
    permission: Permission,
) -> Result<bool, AppError> {
    let service = service_for(state)?;
    let mut connection = service.db.acquire().await?;
    let Ok(project) = TasksService::load_project(&mut connection, project_id, false).await else {
        return Ok(false);
    };
    Ok(service.decide(viewer, &project, permission).await? == Decision::Allow)
}

/// Real-time subscriptions of the tasks module (spec 02, section 7.2).
/// Every event is re-checked against the subscriber's current access.
#[derive(Default)]
pub struct TasksSubscription;

#[Subscription]
impl TasksSubscription {
    /// Task changes in one project (lists, boards), including tasks moved
    /// in or out and relations to tasks of other projects. Permission:
    /// `task:view` in the project; ends with ACCESS_REVOKED when lost.
    async fn project_task_events(
        &self,
        ctx: &Context<'_>,
        project_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<TaskEvent>> + use<>> {
        let state = app_state(ctx).clone();
        let (viewer, project) = async {
            let viewer = current_viewer(ctx).await?;
            let project_id = parse_id(&project_id, "Project")?;
            let service = service_for(&state)?;
            let mut connection = service.db.acquire().await?;
            let project = service
                .project_with(&mut connection, &viewer, project_id, TASK_VIEW, false)
                .await?;
            Ok::<_, AppError>((viewer, project))
        }
        .await
        .extend()?;
        let watched = project.id;
        Ok(event_stream(
            state,
            viewer,
            project.workspace_id,
            move |state, viewer, event| async move {
                if !task_events::is_task_event(&event.kind) {
                    return Ok(Step::Skip);
                }
                let touches = [
                    project_id_of(&event),
                    uuid_field(&event.payload, "fromProjectId"),
                    uuid_field(&event.payload, "otherProjectId"),
                ]
                .contains(&Some(watched));
                if !touches {
                    return Ok(Step::Skip);
                }
                if !still_allowed(&state, &viewer, watched, TASK_VIEW).await? {
                    let task_id = task_id_of(&event).unwrap_or_else(Uuid::nil);
                    return Ok(Step::EmitAndEnd(access_revoked(task_id, watched)));
                }
                Ok(match task_event_for(&state, &viewer, &event).await? {
                    Some(item) => Step::Emit(item),
                    None => Step::Skip,
                })
            },
        ))
    }

    /// Task changes across every project the viewer can see (My tasks,
    /// workspace views). Permission: workspace member; filtered per event.
    async fn workspace_task_events(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<TaskEvent>> + use<>> {
        let state = app_state(ctx).clone();
        let (viewer, workspace_id) = async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            service_for(&state)?
                .require_in_workspace(&viewer, workspace_id, Permission::WorkspaceView)
                .await?;
            Ok::<_, AppError>((viewer, workspace_id))
        }
        .await
        .extend()?;
        Ok(event_stream(
            state,
            viewer,
            workspace_id,
            |state, viewer, event| async move {
                if !task_events::is_task_event(&event.kind) {
                    return Ok(Step::Skip);
                }
                Ok(match task_event_for(&state, &viewer, &event).await? {
                    Some(item) => Step::Emit(item),
                    None => Step::Skip,
                })
            },
        ))
    }

    /// Changes of one task (detail page). Permission: `task:view`; ends
    /// with ACCESS_REVOKED when lost.
    async fn task_events(
        &self,
        ctx: &Context<'_>,
        task_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<TaskEvent>> + use<>> {
        let state = app_state(ctx).clone();
        let (viewer, task) = async {
            let viewer = current_viewer(ctx).await?;
            let task = service_for(&state)?
                .task(&viewer, parse_id(&task_id, "Task")?)
                .await?;
            Ok::<_, AppError>((viewer, task))
        }
        .await
        .extend()?;
        let watched = task.id;
        Ok(event_stream(
            state,
            viewer,
            task.workspace_id,
            move |state, viewer, event| async move {
                if !task_events::is_task_event(&event.kind) {
                    return Ok(Step::Skip);
                }
                let touches = task_id_of(&event) == Some(watched)
                    || uuid_field(&event.payload, "otherTaskId") == Some(watched);
                if !touches {
                    return Ok(Step::Skip);
                }
                let service = service_for(&state)?;
                let current = service.task(&viewer, watched).await;
                if let Err(AppError::NotFound(_)) = current {
                    if event.kind == task_events::TASK_DELETED
                        && let Some(item) = task_event_for(&state, &viewer, &event).await?
                    {
                        return Ok(Step::Emit(item));
                    }
                    let project_id = project_id_of(&event).unwrap_or_else(Uuid::nil);
                    return Ok(Step::EmitAndEnd(access_revoked(watched, project_id)));
                }
                Ok(match task_event_for(&state, &viewer, &event).await? {
                    Some(item) => Step::Emit(item),
                    None => Step::Skip,
                })
            },
        ))
    }

    /// Project changes of a workspace the viewer can see (sidebar, project
    /// list). Permission: workspace member; filtered per event.
    async fn project_events(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<ProjectEvent>> + use<>>
    {
        let state = app_state(ctx).clone();
        let (viewer, workspace_id) = async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            service_for(&state)?
                .require_in_workspace(&viewer, workspace_id, Permission::WorkspaceView)
                .await?;
            Ok::<_, AppError>((viewer, workspace_id))
        }
        .await
        .extend()?;
        Ok(event_stream(
            state,
            viewer,
            workspace_id,
            |state, viewer, event| async move {
                let event_type = match event.kind.as_str() {
                    task_events::PROJECT_CREATED => ProjectEventType::Created,
                    task_events::PROJECT_UPDATED | task_events::PROJECT_RESTORED => {
                        ProjectEventType::Updated
                    }
                    task_events::PROJECT_ARCHIVED | task_events::PROJECT_UNARCHIVED => {
                        ProjectEventType::Archived
                    }
                    task_events::PROJECT_DELETED => ProjectEventType::Deleted,
                    task_events::PROJECT_WORKFLOW_CHANGED => ProjectEventType::WorkflowChanged,
                    task_events::PROJECT_MEMBERS_CHANGED => ProjectEventType::MembersChanged,
                    task_events::PROJECT_LABELS_CHANGED => ProjectEventType::LabelsChanged,
                    _ => return Ok(Step::Skip),
                };
                let Some(project_id) = project_id_of(&event) else {
                    return Ok(Step::Skip);
                };
                let service = service_for(&state)?;
                if event_type == ProjectEventType::Deleted {
                    // The row is gone from normal reads: tell only those who
                    // could see it (members, or everyone for workspace projects).
                    let visible: bool = sqlx::query_scalar(
                    "SELECT p.visibility = 'workspace' OR EXISTS (
                         SELECT 1 FROM project_members m WHERE m.project_id = p.id AND m.user_id = $2)
                       FROM projects p WHERE p.id = $1",
                )
                .bind(project_id)
                .bind(&viewer.user_id)
                .fetch_optional(service.db)
                .await?
                .unwrap_or(false);
                    return Ok(if visible {
                        Step::Emit(ProjectEvent {
                            event_type,
                            project_id,
                            project: None,
                            actor_id: event.payload["actorId"].as_str().map(str::to_string),
                            occurred_at: event.created_at,
                        })
                    } else {
                        Step::Skip
                    });
                }
                let project = service.project(&viewer, project_id).await.ok();
                let lost_access = project.is_none()
                    && event_type == ProjectEventType::MembersChanged
                    && event.payload["removedUserIds"]
                        .as_array()
                        .is_some_and(|ids| {
                            ids.iter()
                                .any(|id| id.as_str() == Some(viewer.user_id.as_str()))
                        });
                Ok(match project {
                    Some(project) => Step::Emit(ProjectEvent {
                        event_type,
                        project_id,
                        project: Some(project),
                        actor_id: event.payload["actorId"].as_str().map(str::to_string),
                        occurred_at: event.created_at,
                    }),
                    None if lost_access => Step::Emit(ProjectEvent {
                        event_type: ProjectEventType::AccessRevoked,
                        project_id,
                        project: None,
                        actor_id: None,
                        occurred_at: event.created_at,
                    }),
                    None => Step::Skip,
                })
            },
        ))
    }

    /// Changes of the viewer's own inbox, with the new unread count.
    async fn notification_events(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<NotificationEvent>> + use<>>
    {
        let state = app_state(ctx).clone();
        let (viewer, workspace_id) = async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_id(&workspace_id, "Workspace")?;
            service_for(&state)?
                .require_in_workspace(&viewer, workspace_id, Permission::WorkspaceView)
                .await?;
            Ok::<_, AppError>((viewer, workspace_id))
        }
        .await
        .extend()?;
        Ok(event_stream(
            state,
            viewer,
            workspace_id,
            move |state, viewer, event| async move {
                if event.kind != notifications::NOTIFICATION_CHANGED
                    || event.payload["recipientId"].as_str() != Some(viewer.user_id.as_str())
                {
                    return Ok(Step::Skip);
                }
                let service = service_for(&state)?;
                let inbox = Inbox {
                    db: service.db,
                    events: service.events,
                    authorizer: service.authorizer,
                };
                let notification = match uuid_field(&event.payload, "notificationId") {
                    Some(id) => inbox.get(&viewer, id).await.ok(),
                    None => None,
                };
                let unread_count =
                    notifications::unread_count(service.db, &viewer.user_id, workspace_id).await?;
                Ok(Step::Emit(NotificationEvent {
                    notification,
                    unread_count,
                    occurred_at: event.created_at,
                }))
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_task_event_has_a_graphql_type() {
        for kind in [
            task_events::TASK_CREATED,
            task_events::TASK_UPDATED,
            task_events::TASK_ASSIGNEES_CHANGED,
            task_events::TASK_LABELS_CHANGED,
            task_events::TASK_RELATION_ADDED,
            task_events::TASK_RELATION_REMOVED,
            task_events::TASK_MOVED,
            task_events::TASK_DELETED,
            task_events::TASK_RESTORED,
            task_events::TASK_MENTIONED,
            task_events::TASK_SUBSCRIPTION_CHANGED,
            task_events::TASK_COMMENT_CREATED,
            task_events::TASK_COMMENT_UPDATED,
            task_events::TASK_COMMENT_DELETED,
            task_events::TASK_COMMENT_RESOLVED,
            task_events::TASK_COMMENT_REACTION_CHANGED,
        ] {
            assert!(task_event_type(kind).is_some(), "{kind}");
        }
        assert!(task_event_type("workspace.renamed").is_none());
    }

    #[test]
    fn group_keys_join_levels() {
        let keys = vec![
            (TaskGroupBy::Status, "a".to_string()),
            (TaskGroupBy::Assignee, "b".to_string()),
        ];
        assert_eq!(group_keys(&keys), "a/b");
    }
}
