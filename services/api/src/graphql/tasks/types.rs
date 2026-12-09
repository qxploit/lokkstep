//! GraphQL object types of the tasks and projects module. Each wraps a row
//! from `crate::tasks::model` and resolves nested fields through the
//! service, so permission rules stay in one place.

use crate::tasks::permissions::COMMENT_MODERATE;
use async_graphql::{
    ComplexObject, Context, ID, Json, Object, ResultExt, Scalar, ScalarType, SimpleObject, Union,
    Value,
    connection::{Connection, ConnectionNameType, EdgeNameType},
};
use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use super::{service, to_connection, user_from};
use crate::{
    AppError,
    chat::ChatService,
    graphql::{
        app_state,
        chat::types::{ChannelNode, MessageNode},
        current_viewer,
        types::User,
    },
    notifications::NotificationRow,
    tasks::{
        TasksService,
        comments::TimelineItem,
        model::{
            ActivityRow, CommentRevisionRow, CommentRow, LabelRow, Priority, ProjectMemberRole,
            ProjectRow, ProjectState, ProjectVisibility, ReactionGroupRow, SavedViewRow,
            StatusCategory, StatusRow, TaskRelationDirection, TaskRelationKind, TaskRow,
            TaskSourceRow, ViewLayout, ViewVisibility,
        },
        sources::TaskSourceDraft as DraftRow,
        task_read::{CalendarDay, MentionView, PreparedTaskQuery, TaskGroupBy, TaskRelationView},
    },
};

/// A calendar date without time, written `YYYY-MM-DD` (task start and due
/// dates, project dates). Interpreted in the viewer's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date(pub NaiveDate);

#[Scalar(name = "Date")]
impl ScalarType for Date {
    fn parse(value: Value) -> async_graphql::InputValueResult<Self> {
        match &value {
            Value::String(text) => NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .map(Date)
                .map_err(|_| {
                    async_graphql::InputValueError::custom("Dates are written YYYY-MM-DD.")
                }),
            _ => Err(async_graphql::InputValueError::expected_type(value)),
        }
    }

    fn to_value(&self) -> Value {
        Value::String(self.0.format("%Y-%m-%d").to_string())
    }
}

/// Optional date to GraphQL.
pub fn date(value: Option<NaiveDate>) -> Option<Date> {
    value.map(Date)
}

/// Loads users by id and converts them (unknown ids skipped).
async fn users(ctx: &Context<'_>, ids: &[String]) -> Result<Vec<User>, AppError> {
    Ok(service(ctx)?
        .users(ids)
        .await?
        .into_iter()
        .map(user_from)
        .collect())
}

/// One user by id, `None` when unknown.
async fn user(ctx: &Context<'_>, id: Option<&str>) -> Result<Option<User>, AppError> {
    match id {
        Some(id) => Ok(users(ctx, &[id.to_string()]).await?.into_iter().next()),
        None => Ok(None),
    }
}

// ------------------------------------------------------------------ projects

/// A container of tasks with its own workflow.
pub struct Project(pub ProjectRow);

/// Task counts per status category, for progress bars.
#[derive(SimpleObject)]
pub struct ProjectProgress {
    pub total: i32,
    pub backlog: i32,
    pub unstarted: i32,
    pub started: i32,
    pub completed: i32,
    pub canceled: i32,
}

/// A member of a project.
#[derive(SimpleObject)]
pub struct ProjectMember {
    pub user: User,
    pub role: ProjectMemberRole,
    pub added_at: DateTime<Utc>,
}

#[Object]
impl Project {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }
    /// Short key used in task identifiers (`ENG`).
    async fn key(&self) -> &str {
        &self.0.key
    }
    async fn name(&self) -> &str {
        &self.0.name
    }
    /// Markdown with mention tokens.
    async fn description(&self) -> &str {
        &self.0.description
    }
    async fn icon(&self) -> Option<&str> {
        self.0.icon.as_deref()
    }
    async fn color(&self) -> Option<&str> {
        self.0.color.as_deref()
    }
    async fn visibility(&self) -> ProjectVisibility {
        self.0.visibility
    }
    async fn state(&self) -> ProjectState {
        self.0.state
    }
    /// Team (group) owning the project; groups come with the RBAC module.
    async fn team_id(&self) -> Option<ID> {
        self.0.team_id.map(|id| ID(id.to_string()))
    }
    async fn lead(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.0.lead_user_id.as_deref()).await.extend()
    }
    async fn start_date(&self) -> Option<Date> {
        date(self.0.start_date)
    }
    async fn target_date(&self) -> Option<Date> {
        date(self.0.target_date)
    }
    /// Statuses in workflow order.
    async fn statuses(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<WorkflowStatus>> {
        async {
            Ok::<_, AppError>(
                service(ctx)?
                    .project_statuses(self.0.id)
                    .await?
                    .into_iter()
                    .map(WorkflowStatus)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    /// Allowed status changes; empty means every change is allowed.
    async fn transitions(
        &self,
        ctx: &Context<'_>,
    ) -> async_graphql::Result<Vec<WorkflowTransition>> {
        async {
            let service = service(ctx)?;
            let statuses = service.project_statuses(self.0.id).await?;
            let find = |id: Uuid| statuses.iter().find(|s| s.id == id).cloned();
            Ok::<_, AppError>(
                service
                    .project_transitions(self.0.id)
                    .await?
                    .into_iter()
                    .filter_map(|t| {
                        Some(WorkflowTransition {
                            from: WorkflowStatus(find(t.from_status_id)?),
                            to: WorkflowStatus(find(t.to_status_id)?),
                        })
                    })
                    .collect(),
            )
        }
        .await
        .extend()
    }
    /// Workspace labels plus this project's labels.
    async fn labels(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<Label>> {
        async {
            Ok::<_, AppError>(
                service(ctx)?
                    .labels_for(self.0.workspace_id, Some(self.0.id))
                    .await?
                    .into_iter()
                    .map(Label)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    async fn members(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, ProjectMember>> {
        async {
            let service = service(ctx)?;
            let page = service
                .project_members(self.0.id, first, after.as_deref())
                .await?;
            let ids: Vec<String> = page.items.iter().map(|(_, m)| m.user_id.clone()).collect();
            let people = service.users(&ids).await?;
            Ok::<_, AppError>(to_connection(page, |member| ProjectMember {
                user: people
                    .iter()
                    .find(|u| u.id == member.user_id)
                    .cloned()
                    .map(user_from)
                    .unwrap_or_else(|| User {
                        id: ID(member.user_id.clone()),
                        email: None,
                        display_name: member.user_id.clone(),
                    }),
                role: member.role,
                added_at: member.added_at,
            }))
        }
        .await
        .extend()
    }
    /// Counts by status category, for progress bars.
    async fn progress(&self, ctx: &Context<'_>) -> async_graphql::Result<ProjectProgress> {
        async {
            let p = service(ctx)?.project_progress(self.0.id).await?;
            let n = |v: i64| v as i32;
            Ok::<_, AppError>(ProjectProgress {
                total: n(p.total()),
                backlog: n(p.backlog),
                unstarted: n(p.unstarted),
                started: n(p.started),
                completed: n(p.completed),
                canceled: n(p.canceled),
            })
        }
        .await
        .extend()
    }
    /// Permission names the viewer holds here, for UI gating.
    async fn viewer_permissions(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<String>> {
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(
                service(ctx)?
                    .project_permissions(&viewer, &self.0)
                    .await?
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    async fn is_archived(&self) -> bool {
        self.0.archived_at.is_some()
    }
    async fn created_at(&self) -> DateTime<Utc> {
        self.0.created_at
    }
    async fn updated_at(&self) -> DateTime<Utc> {
        self.0.updated_at
    }
    async fn version(&self) -> i32 {
        self.0.version
    }
}

/// A status of a project's workflow.
#[derive(Clone)]
pub struct WorkflowStatus(pub StatusRow);

#[Object]
impl WorkflowStatus {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }
    async fn name(&self) -> &str {
        &self.0.name
    }
    async fn category(&self) -> StatusCategory {
        self.0.category
    }
    async fn color(&self) -> &str {
        &self.0.color
    }
    async fn description(&self) -> &str {
        &self.0.description
    }
    async fn position(&self) -> i32 {
        self.0.position
    }
    async fn is_default(&self) -> bool {
        self.0.is_default
    }
    /// Live tasks in this status.
    async fn task_count(&self, ctx: &Context<'_>) -> async_graphql::Result<i32> {
        async { Ok::<_, AppError>(service(ctx)?.status_task_count(self.0.id).await? as i32) }
            .await
            .extend()
    }
}

/// An allowed status change.
#[derive(SimpleObject)]
pub struct WorkflowTransition {
    pub from: WorkflowStatus,
    pub to: WorkflowStatus,
}

/// A label, workspace-wide or limited to one project.
pub struct Label(pub LabelRow);

#[Object]
impl Label {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }
    async fn name(&self) -> &str {
        &self.0.name
    }
    async fn color(&self) -> &str {
        &self.0.color
    }
    async fn description(&self) -> &str {
        &self.0.description
    }
    /// The project of a project label (null for workspace labels or when
    /// the viewer cannot see the project).
    async fn project(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<Project>> {
        let Some(project_id) = self.0.project_id else {
            return Ok(None);
        };
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(
                service(ctx)?
                    .project(&viewer, project_id)
                    .await
                    .ok()
                    .map(Project),
            )
        }
        .await
        .extend()
    }
}

// --------------------------------------------------------------------- tasks

/// A task.
pub struct Task(pub TaskRow);

#[Object]
impl Task {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }
    /// `ENG-123`.
    async fn identifier(&self) -> String {
        self.0.identifier()
    }
    async fn number(&self) -> i64 {
        self.0.number
    }
    async fn project(&self, ctx: &Context<'_>) -> async_graphql::Result<Project> {
        async {
            let mut connection = service(ctx)?.db.acquire().await?;
            Ok::<_, AppError>(Project(
                TasksService::load_project(&mut connection, self.0.project_id, false).await?,
            ))
        }
        .await
        .extend()
    }
    async fn title(&self) -> &str {
        &self.0.title
    }
    /// Markdown with mention tokens (loaded on demand: lists never need it).
    async fn description(&self, ctx: &Context<'_>) -> async_graphql::Result<String> {
        async { service(ctx)?.task_description(self.0.id).await }
            .await
            .extend()
    }
    async fn status(&self, ctx: &Context<'_>) -> async_graphql::Result<WorkflowStatus> {
        async {
            Ok::<_, AppError>(WorkflowStatus(
                service(ctx)?.status(self.0.status_id).await?,
            ))
        }
        .await
        .extend()
    }
    async fn priority(&self) -> Priority {
        Priority::from_number(self.0.priority)
    }
    async fn assignees(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<User>> {
        async {
            Ok::<_, AppError>(
                service(ctx)?
                    .task_assignees(self.0.id)
                    .await?
                    .into_iter()
                    .map(user_from)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    async fn labels(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<Label>> {
        async {
            Ok::<_, AppError>(
                service(ctx)?
                    .task_labels(self.0.id)
                    .await?
                    .into_iter()
                    .map(Label)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    async fn start_date(&self) -> Option<Date> {
        date(self.0.start_date)
    }
    async fn due_date(&self) -> Option<Date> {
        date(self.0.due_date)
    }
    async fn estimate(&self) -> Option<f64> {
        self.0.estimate
    }
    /// The parent task, when there is one the viewer can see.
    async fn parent(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<Task>> {
        let Some(parent_id) = self.0.parent_task_id else {
            return Ok(None);
        };
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(
                service(ctx)?
                    .visible_task(&viewer, parent_id)
                    .await
                    .map(Task),
            )
        }
        .await
        .extend()
    }
    async fn subtasks(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, Task>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let page = service(ctx)?
                .subtasks(&viewer, &self.0, first, after.as_deref())
                .await?;
            Ok::<_, AppError>(to_connection(page, Task))
        }
        .await
        .extend()
    }
    async fn subtask_count(&self) -> i32 {
        self.0.subtask_count
    }
    async fn subtask_completed_count(&self) -> i32 {
        self.0.subtask_completed_count
    }
    /// Relations whose other task the viewer can see.
    async fn relations(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<TaskRelation>> {
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(
                service(ctx)?
                    .task_relations(&viewer, self.0.id)
                    .await?
                    .into_iter()
                    .map(TaskRelation)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    /// Blocked by at least one task that is not completed or canceled.
    async fn is_blocked(&self, ctx: &Context<'_>) -> async_graphql::Result<bool> {
        async { service(ctx)?.task_is_blocked(self.0.id).await }
            .await
            .extend()
    }
    /// Top-level comments, oldest first (replies hang under each comment).
    async fn comments(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, TaskComment>> {
        async {
            let page = service(ctx)?
                .task_comments(self.0.id, first, after.as_deref())
                .await?;
            Ok::<_, AppError>(to_connection(page, TaskComment))
        }
        .await
        .extend()
    }
    async fn comment_count(&self) -> i32 {
        self.0.comment_count
    }
    /// Field-level history, oldest first.
    async fn activity(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, TaskActivity>> {
        async {
            let page = service(ctx)?
                .task_activity(self.0.id, first, after.as_deref())
                .await?;
            Ok::<_, AppError>(to_connection(page, TaskActivity))
        }
        .await
        .extend()
    }
    /// Comments and activity merged chronologically (detail page timeline).
    async fn timeline(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
        last: Option<i32>,
        before: Option<String>,
    ) -> async_graphql::Result<
        Connection<
            String,
            TaskTimelineItem,
            async_graphql::connection::EmptyFields,
            async_graphql::connection::EmptyFields,
            TimelineConnectionName,
            TimelineEdgeName,
        >,
    > {
        async {
            let page = service(ctx)?
                .task_timeline(self.0.id, first, after.as_deref(), last, before.as_deref())
                .await?;
            Ok::<_, AppError>(to_connection(page, |item| match item {
                TimelineItem::Comment(row) => TaskTimelineItem::TaskComment(TaskComment(row)),
                TimelineItem::Activity(row) => TaskTimelineItem::TaskActivity(TaskActivity(row)),
            }))
        }
        .await
        .extend()
    }
    async fn subscribers(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<User>> {
        async {
            Ok::<_, AppError>(
                service(ctx)?
                    .task_subscribers(self.0.id)
                    .await?
                    .into_iter()
                    .map(user_from)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    async fn viewer_is_subscribed(&self, ctx: &Context<'_>) -> async_graphql::Result<bool> {
        async {
            let viewer = current_viewer(ctx).await?;
            service(ctx)?
                .is_subscribed(self.0.id, &viewer.user_id)
                .await
        }
        .await
        .extend()
    }
    /// Where the task came from (chat message, email...).
    async fn sources(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<TaskSource>> {
        async {
            Ok::<_, AppError>(
                service(ctx)?
                    .task_sources(self.0.id)
                    .await?
                    .into_iter()
                    .map(TaskSource)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    /// Tasks, comments and messages that mention this task (backlinks).
    async fn mentioned_in(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, Mention>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let page = service(ctx)?
                .mentions_of(
                    &viewer,
                    self.0.workspace_id,
                    "task",
                    &self.0.id.to_string(),
                    first,
                    after.as_deref(),
                )
                .await?;
            Ok::<_, AppError>(to_connection(page, Mention))
        }
        .await
        .extend()
    }
    async fn creator(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.0.creator_id.as_deref()).await.extend()
    }
    async fn completed_at(&self) -> Option<DateTime<Utc>> {
        self.0.completed_at
    }
    async fn canceled_at(&self) -> Option<DateTime<Utc>> {
        self.0.canceled_at
    }
    async fn created_at(&self) -> DateTime<Utc> {
        self.0.created_at
    }
    async fn updated_at(&self) -> DateTime<Utc> {
        self.0.updated_at
    }
    /// App path of the task page, built from the identifier
    /// (`/w/{workspaceId}/tasks/ENG-123`); old identifiers redirect.
    async fn url(&self) -> String {
        format!("/w/{}/tasks/{}", self.0.workspace_id, self.0.identifier())
    }
    async fn viewer_permissions(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<String>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            let mut connection = service.db.acquire().await?;
            let project =
                TasksService::load_project(&mut connection, self.0.project_id, false).await?;
            Ok::<_, AppError>(
                service
                    .project_permissions(&viewer, &project)
                    .await?
                    .into_iter()
                    .filter(|p| p.starts_with("task:") || *p == COMMENT_MODERATE.name())
                    .map(str::to_string)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    async fn version(&self) -> i32 {
        self.0.version
    }
}

/// A link between two tasks, seen from one of them.
pub struct TaskRelation(pub TaskRelationView);

#[Object]
impl TaskRelation {
    async fn id(&self) -> ID {
        ID(self.0.relation.id.to_string())
    }
    async fn kind(&self) -> TaskRelationKind {
        self.0.relation.kind
    }
    /// OUTGOING: this task blocks/duplicates the other. INCOMING: the other
    /// blocks/duplicates this one.
    async fn direction(&self) -> TaskRelationDirection {
        self.0.direction
    }
    /// The other task.
    async fn task(&self) -> Task {
        Task(self.0.other.clone())
    }
    async fn created_at(&self) -> DateTime<Utc> {
        self.0.relation.created_at
    }
}

// ------------------------------------------------------------------ comments

/// A comment on a task.
pub struct TaskComment(pub CommentRow);

/// A previous body of an edited comment.
#[derive(SimpleObject)]
pub struct TaskCommentRevision {
    pub body: String,
    pub edited_by: Option<User>,
    pub edited_at: DateTime<Utc>,
}

/// Reactions with one emoji.
pub struct ReactionGroup(pub ReactionGroupRow);

#[Object]
impl ReactionGroup {
    async fn emoji(&self) -> &str {
        &self.0.emoji
    }
    async fn count(&self) -> i32 {
        self.0.count as i32
    }
    async fn viewer_reacted(&self) -> bool {
        self.0.viewer_reacted
    }
    /// First users who reacted (at most 10).
    async fn users(
        &self,
        ctx: &Context<'_>,
        #[graphql(default = 10)] first: i32,
    ) -> async_graphql::Result<Vec<User>> {
        let ids: Vec<String> = self
            .0
            .user_ids
            .iter()
            .take(first.clamp(0, 10) as usize)
            .cloned()
            .collect();
        users(ctx, &ids).await.extend()
    }
}

#[Object]
impl TaskComment {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }
    async fn task(&self, ctx: &Context<'_>) -> async_graphql::Result<Task> {
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(Task(service(ctx)?.task(&viewer, self.0.task_id).await?))
        }
        .await
        .extend()
    }
    async fn parent(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<TaskComment>> {
        let Some(parent) = self.0.parent_comment_id else {
            return Ok(None);
        };
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(Some(TaskComment(
                service(ctx)?.comment(&viewer, parent).await?,
            )))
        }
        .await
        .extend()
    }
    async fn replies(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<TaskComment>> {
        async {
            Ok::<_, AppError>(
                service(ctx)?
                    .comment_replies(self.0.id)
                    .await?
                    .into_iter()
                    .map(TaskComment)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    async fn author(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.0.author_id.as_deref()).await.extend()
    }
    /// Markdown body; empty once deleted.
    async fn body(&self) -> &str {
        if self.0.deleted_at.is_some() {
            ""
        } else {
            &self.0.body
        }
    }
    async fn is_deleted(&self) -> bool {
        self.0.deleted_at.is_some()
    }
    async fn edited_at(&self) -> Option<DateTime<Utc>> {
        self.0.edited_at
    }
    /// Previous bodies: for the author and `comment:moderate` holders,
    /// empty for everyone else.
    async fn revisions(
        &self,
        ctx: &Context<'_>,
    ) -> async_graphql::Result<Vec<TaskCommentRevision>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let rows: Vec<CommentRevisionRow> =
                service(ctx)?.comment_revisions(&viewer, &self.0).await?;
            let mut revisions = Vec::new();
            for row in rows {
                revisions.push(TaskCommentRevision {
                    edited_by: user(ctx, row.edited_by.as_deref()).await?,
                    body: row.body,
                    edited_at: row.edited_at,
                });
            }
            Ok::<_, AppError>(revisions)
        }
        .await
        .extend()
    }
    async fn reactions(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<ReactionGroup>> {
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(
                service(ctx)?
                    .comment_reactions(self.0.id, &viewer.user_id)
                    .await?
                    .into_iter()
                    .map(ReactionGroup)
                    .collect(),
            )
        }
        .await
        .extend()
    }
    async fn resolved_at(&self) -> Option<DateTime<Utc>> {
        self.0.resolved_at
    }
    async fn resolved_by(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.0.resolved_by.as_deref()).await.extend()
    }
    async fn created_at(&self) -> DateTime<Utc> {
        self.0.created_at
    }
    async fn version(&self) -> i32 {
        self.0.version
    }
}

/// One row of a task's history.
pub struct TaskActivity(pub ActivityRow);

#[Object]
impl TaskActivity {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }
    /// Rows written by one mutation share a batch id.
    async fn batch_id(&self) -> ID {
        ID(self.0.batch_id.to_string())
    }
    /// Null when done by the system.
    async fn actor(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.0.actor_id.as_deref()).await.extend()
    }
    /// `created`, `field_changed`, `assignee_added`, `moved_project`...
    async fn kind(&self) -> &str {
        &self.0.kind
    }
    async fn field(&self) -> Option<&str> {
        self.0.field.as_deref()
    }
    async fn old_value(&self) -> Option<Json<serde_json::Value>> {
        self.0.old_value.clone().map(Json)
    }
    async fn new_value(&self) -> Option<Json<serde_json::Value>> {
        self.0.new_value.clone().map(Json)
    }
    async fn created_at(&self) -> DateTime<Utc> {
        self.0.created_at
    }
}

/// An entry of a task timeline.
#[derive(Union)]
pub enum TaskTimelineItem {
    TaskComment(TaskComment),
    TaskActivity(TaskActivity),
}

/// Names the timeline connection `TaskTimelineConnection`.
pub struct TimelineConnectionName;
impl ConnectionNameType for TimelineConnectionName {
    fn type_name<T: async_graphql::OutputType>() -> String {
        "TaskTimelineConnection".into()
    }
}
/// Names the timeline edges `TaskTimelineEdge`.
pub struct TimelineEdgeName;
impl EdgeNameType for TimelineEdgeName {
    fn type_name<T: async_graphql::OutputType>() -> String {
        "TaskTimelineEdge".into()
    }
}

/// Where a task came from.
pub struct TaskSource(pub TaskSourceRow);

#[Object]
impl TaskSource {
    /// `chat_message`, `email_message`...
    async fn kind(&self) -> &str {
        &self.0.source_kind
    }
    async fn source_id(&self) -> &str {
        &self.0.source_id
    }
    /// What the source looked like when the task was created.
    async fn snapshot(&self) -> Json<serde_json::Value> {
        Json(self.0.snapshot.clone())
    }
    async fn created_by(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.0.created_by.as_deref()).await.extend()
    }
    async fn created_at(&self) -> DateTime<Utc> {
        self.0.created_at
    }
}

/// A draft task built from a source, to prefill the composer.
pub struct TaskSourceDraft(pub DraftRow);

#[Object]
impl TaskSourceDraft {
    async fn suggested_title(&self) -> &str {
        &self.0.suggested_title
    }
    async fn description_markdown(&self) -> &str {
        &self.0.description_markdown
    }
    async fn suggested_assignees(&self, ctx: &Context<'_>) -> async_graphql::Result<Vec<User>> {
        users(ctx, &self.0.suggested_assignee_ids).await.extend()
    }
    async fn suggested_due_date(&self) -> Option<Date> {
        date(self.0.suggested_due_date)
    }
}

/// The text holding a mention.
#[derive(Union)]
pub enum MentionContainer {
    Task(Task),
    Project(Project),
}

/// A place where something is mentioned (backlink).
pub struct Mention(pub MentionView);

#[Object]
impl Mention {
    async fn id(&self) -> ID {
        ID(self.0.mention.id.to_string())
    }
    /// `task_description`, `task_comment`, `project_description`, `chat_message`.
    async fn source_kind(&self) -> &str {
        &self.0.mention.source_kind
    }
    async fn source_id(&self) -> ID {
        ID(self.0.mention.source_id.to_string())
    }
    /// The task or project holding the text; null when the viewer cannot see it.
    async fn container(&self) -> Option<MentionContainer> {
        if let Some(task) = &self.0.container_task {
            return Some(MentionContainer::Task(Task(task.clone())));
        }
        self.0
            .container_project
            .clone()
            .map(|project| MentionContainer::Project(Project(project)))
    }
    /// Null when the viewer cannot see the source.
    async fn excerpt(&self) -> Option<&str> {
        self.0.excerpt.as_deref()
    }
    async fn author(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        if self.0.excerpt.is_none() {
            return Ok(None);
        }
        user(ctx, Some(&self.0.mention.author_id)).await.extend()
    }
    async fn created_at(&self) -> DateTime<Utc> {
        self.0.mention.created_at
    }
}

// --------------------------------------------------------- views and groups

/// A saved filter with display options and a layout.
#[derive(SimpleObject)]
#[graphql(complex)]
pub struct SavedView {
    pub id: ID,
    pub name: String,
    pub icon: Option<String>,
    pub layout: ViewLayout,
    /// Filter AST v1.
    pub filter: Json<serde_json::Value>,
    /// Display options v1.
    pub display: Json<serde_json::Value>,
    pub visibility: ViewVisibility,
    pub is_pinned: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub version: i32,
    #[graphql(skip)]
    pub project_id: Option<Uuid>,
    #[graphql(skip)]
    pub owner_id: Option<String>,
}

impl From<SavedViewRow> for SavedView {
    fn from(row: SavedViewRow) -> Self {
        Self {
            id: ID(row.id.to_string()),
            name: row.name,
            icon: row.icon,
            layout: row.layout,
            filter: Json(row.filter),
            display: Json(row.display),
            visibility: row.visibility,
            is_pinned: row.is_pinned,
            created_at: row.created_at,
            updated_at: row.updated_at,
            version: row.version,
            project_id: row.project_id,
            owner_id: row.owner_id,
        }
    }
}

#[ComplexObject]
impl SavedView {
    async fn project(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<Project>> {
        let Some(project_id) = self.project_id else {
            return Ok(None);
        };
        async {
            let viewer = current_viewer(ctx).await?;
            Ok::<_, AppError>(
                service(ctx)?
                    .project(&viewer, project_id)
                    .await
                    .ok()
                    .map(Project),
            )
        }
        .await
        .extend()
    }
    async fn owner(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.owner_id.as_deref()).await.extend()
    }
}

/// A group of a list or board.
pub struct TaskGroup {
    pub key: String,
    pub label: String,
    pub count: i64,
    pub query: PreparedTaskQuery,
    pub keys: Vec<(TaskGroupBy, String)>,
}

#[Object]
impl TaskGroup {
    /// Status id, assignee id, priority number, label id, project id, or
    /// `none`; `key/subKey` with a sub-grouping.
    async fn key(&self) -> &str {
        &self.key
    }
    async fn label(&self) -> &str {
        &self.label
    }
    async fn count(&self) -> i32 {
        self.count as i32
    }
    async fn tasks(
        &self,
        ctx: &Context<'_>,
        first: Option<i32>,
        after: Option<String>,
    ) -> async_graphql::Result<Connection<String, Task>> {
        async {
            let query = self.query.in_group(self.keys.clone());
            let page = service(ctx)?
                .list_tasks(&query, first, after.as_deref())
                .await?;
            Ok::<_, AppError>(to_connection(page, Task))
        }
        .await
        .extend()
    }
}

/// Tasks of one calendar day.
pub struct TaskCalendarDay(pub CalendarDay);

#[Object]
impl TaskCalendarDay {
    async fn date(&self) -> Date {
        Date(self.0.date)
    }
    async fn tasks(&self) -> Vec<Task> {
        self.0.tasks.iter().cloned().map(Task).collect()
    }
    /// Tasks of the day beyond `perDayLimit` ("+4 more").
    async fn overflow(&self) -> i32 {
        self.0.overflow as i32
    }
}

// ------------------------------------------------------------- notifications

/// What a notification is about: a task or project (tasks module), a
/// message or a conversation (chat).
#[derive(Union)]
pub enum NotificationSubject {
    Task(Task),
    Project(Project),
    Message(MessageNode),
    Channel(ChannelNode),
}

/// An inbox entry.
pub struct Notification(pub NotificationRow);

#[Object]
impl Notification {
    async fn id(&self) -> ID {
        ID(self.0.id.to_string())
    }
    /// `task.assigned`, `task.mentioned`, `task.commented`...
    async fn kind(&self) -> &str {
        &self.0.kind
    }
    /// Null when deleted or no longer visible to the viewer.
    async fn subject(
        &self,
        ctx: &Context<'_>,
    ) -> async_graphql::Result<Option<NotificationSubject>> {
        async {
            let viewer = current_viewer(ctx).await?;
            let service = service(ctx)?;
            Ok::<_, AppError>(match self.0.subject_kind.as_str() {
                "task" => service
                    .visible_task(&viewer, self.0.subject_id)
                    .await
                    .map(|t| NotificationSubject::Task(Task(t))),
                "project" => service
                    .project(&viewer, self.0.subject_id)
                    .await
                    .ok()
                    .map(|p| NotificationSubject::Project(Project(p))),
                // Chat subjects: only while the viewer can still read them.
                "message" => ChatService::from_state(app_state(ctx))?
                    .readable_message(&viewer, self.0.subject_id)
                    .await
                    .ok()
                    .map(|(message, _)| NotificationSubject::Message(MessageNode(message))),
                "channel" => ChatService::from_state(app_state(ctx))?
                    .readable_channel(&viewer, self.0.subject_id)
                    .await
                    .ok()
                    .map(|context| {
                        NotificationSubject::Channel(ChannelNode::with_membership(
                            context.channel,
                            context.membership,
                        ))
                    }),
                _ => None,
            })
        }
        .await
        .extend()
    }
    async fn actor(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.0.actor_id.as_deref()).await.extend()
    }
    /// Events grouped into this row ("3 new comments").
    async fn event_count(&self) -> i32 {
        self.0.event_count
    }
    /// Small preview (identifier, title); check `subject` for access.
    async fn payload(&self) -> Json<serde_json::Value> {
        Json(self.0.payload.clone())
    }
    async fn created_at(&self) -> DateTime<Utc> {
        self.0.created_at
    }
    async fn updated_at(&self) -> DateTime<Utc> {
        self.0.updated_at
    }
    async fn read_at(&self) -> Option<DateTime<Utc>> {
        self.0.read_at
    }
    async fn archived_at(&self) -> Option<DateTime<Utc>> {
        self.0.archived_at
    }
    async fn snoozed_until(&self) -> Option<DateTime<Utc>> {
        self.0.snoozed_until
    }
}

/// One notification preference.
#[derive(SimpleObject)]
pub struct NotificationPreference {
    pub kind: String,
    pub in_app: bool,
    pub email: bool,
}

// -------------------------------------------------------------------- events

/// What happened to a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, async_graphql::Enum)]
pub enum TaskEventType {
    Created,
    Updated,
    Deleted,
    Restored,
    Moved,
    CommentAdded,
    CommentUpdated,
    CommentDeleted,
    ReactionChanged,
    RelationChanged,
    /// The viewer lost access; the stream ends after this event.
    AccessRevoked,
}

/// A real-time task change.
pub struct TaskEvent {
    pub event_type: TaskEventType,
    pub task_id: Uuid,
    pub project_id: Uuid,
    pub task: Option<TaskRow>,
    pub comment: Option<CommentRow>,
    pub fields: Vec<String>,
    pub actor_id: Option<String>,
    pub occurred_at: DateTime<Utc>,
}

#[Object]
impl TaskEvent {
    #[graphql(name = "type")]
    async fn event_type(&self) -> TaskEventType {
        self.event_type
    }
    async fn task_id(&self) -> ID {
        ID(self.task_id.to_string())
    }
    async fn project_id(&self) -> ID {
        ID(self.project_id.to_string())
    }
    /// Current state after the change; null for DELETED and ACCESS_REVOKED.
    async fn task(&self) -> Option<Task> {
        self.task.clone().map(Task)
    }
    async fn comment(&self) -> Option<TaskComment> {
        self.comment.clone().map(TaskComment)
    }
    /// Changed field names for UPDATED, so clients can patch caches.
    async fn fields(&self) -> &[String] {
        &self.fields
    }
    async fn actor(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.actor_id.as_deref()).await.extend()
    }
    async fn occurred_at(&self) -> DateTime<Utc> {
        self.occurred_at
    }
}

/// What happened to a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, async_graphql::Enum)]
pub enum ProjectEventType {
    Created,
    Updated,
    Archived,
    Deleted,
    WorkflowChanged,
    MembersChanged,
    LabelsChanged,
    /// The viewer lost access to the project.
    AccessRevoked,
}

/// A real-time project change.
pub struct ProjectEvent {
    pub event_type: ProjectEventType,
    pub project_id: Uuid,
    pub project: Option<ProjectRow>,
    pub actor_id: Option<String>,
    pub occurred_at: DateTime<Utc>,
}

#[Object]
impl ProjectEvent {
    #[graphql(name = "type")]
    async fn event_type(&self) -> ProjectEventType {
        self.event_type
    }
    async fn project_id(&self) -> ID {
        ID(self.project_id.to_string())
    }
    async fn project(&self) -> Option<Project> {
        self.project.clone().map(Project)
    }
    async fn actor(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<User>> {
        user(ctx, self.actor_id.as_deref()).await.extend()
    }
    async fn occurred_at(&self) -> DateTime<Utc> {
        self.occurred_at
    }
}

/// A change in the viewer's inbox.
pub struct NotificationEvent {
    pub notification: Option<NotificationRow>,
    pub unread_count: i64,
    pub occurred_at: DateTime<Utc>,
}

#[Object]
impl NotificationEvent {
    /// Always `notification.changed` for now.
    #[graphql(name = "type")]
    async fn event_type(&self) -> &str {
        crate::notifications::NOTIFICATION_CHANGED
    }
    async fn notification(&self) -> Option<Notification> {
        self.notification.clone().map(Notification)
    }
    async fn unread_count(&self) -> i32 {
        self.unread_count as i32
    }
    async fn occurred_at(&self) -> DateTime<Utc> {
        self.occurred_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_parse_and_print_as_iso() {
        let parsed = Date::parse(Value::String("2026-12-09".into())).unwrap();
        assert_eq!(parsed.0, NaiveDate::from_ymd_opt(2026, 12, 9).unwrap());
        assert_eq!(parsed.to_value(), Value::String("2026-12-09".into()));
        assert!(Date::parse(Value::String("09/12/2026".into())).is_err());
        assert!(Date::parse(Value::Number(1.into())).is_err());
    }
}
