//! Rows and enums of the tasks and projects module.
//!
//! Enums map both to their Postgres enum (`sqlx::Type`) and to GraphQL
//! (`async_graphql::Enum`, SCREAMING_CASE values), so resolvers can return
//! them as they are. Row structs mirror the SQL tables; GraphQL objects in
//! `crate::graphql::tasks` wrap them.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::identifiers::format_identifier;

/// Who can see a project.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, Serialize, Deserialize,
)]
#[sqlx(type_name = "project_visibility", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum ProjectVisibility {
    /// Every workspace member.
    Workspace,
    /// Project members only.
    Private,
}

/// Lifecycle state of a project, shown on project cards.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, Serialize, Deserialize,
)]
#[sqlx(type_name = "project_state", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum ProjectState {
    Planned,
    Active,
    Paused,
    Completed,
    Canceled,
}

/// Category of a workflow status. Drives `completed_at` / `canceled_at`,
/// progress, "open" filters and blocked indicators.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    sqlx::Type,
    async_graphql::Enum,
    Serialize,
    Deserialize,
)]
#[sqlx(type_name = "status_category", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum StatusCategory {
    Backlog,
    Unstarted,
    Started,
    Completed,
    Canceled,
}

impl StatusCategory {
    /// Every category, in workflow order.
    pub const ALL: [StatusCategory; 5] = [
        Self::Backlog,
        Self::Unstarted,
        Self::Started,
        Self::Completed,
        Self::Canceled,
    ];

    /// Completed and canceled tasks are "closed": they no longer block
    /// anything and leave "open" filters.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Completed | Self::Canceled)
    }

    /// Lowercase name, as stored in Postgres and used in filters.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Unstarted => "unstarted",
            Self::Started => "started",
            Self::Completed => "completed",
            Self::Canceled => "canceled",
        }
    }

    /// Parses the lowercase name.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == name)
    }
}

/// Role of a user inside one project. Gives the implicit `project_lead`,
/// `project_member` or `project_viewer` permissions (see `access`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, Serialize, Deserialize,
)]
#[sqlx(type_name = "project_member_role", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum ProjectMemberRole {
    Lead,
    Member,
    Viewer,
}

/// Kind of link between two tasks.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, Serialize, Deserialize,
)]
#[sqlx(type_name = "task_relation_kind", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum TaskRelationKind {
    /// Directed: the source blocks the target. Cycles are refused.
    Blocks,
    /// Directed: the source duplicates the target.
    Duplicates,
    /// Symmetric, stored once with `source_task_id < target_task_id`.
    Relates,
}

/// Which side of a relation a task is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, async_graphql::Enum)]
pub enum TaskRelationDirection {
    /// This task blocks / duplicates / relates to the other one.
    Outgoing,
    /// The other task blocks / duplicates / relates to this one.
    Incoming,
}

/// Task priority. Stored as a number: `0 none`, `1 urgent` ... `4 low`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, async_graphql::Enum, Serialize, Deserialize)]
pub enum Priority {
    None,
    Urgent,
    High,
    Medium,
    Low,
}

impl Priority {
    /// Value of `tasks.priority`.
    pub fn as_number(self) -> i16 {
        match self {
            Self::None => 0,
            Self::Urgent => 1,
            Self::High => 2,
            Self::Medium => 3,
            Self::Low => 4,
        }
    }

    /// Reads `tasks.priority` (out-of-range values read as `None`).
    pub fn from_number(value: i16) -> Self {
        match value {
            1 => Self::Urgent,
            2 => Self::High,
            3 => Self::Medium,
            4 => Self::Low,
            _ => Self::None,
        }
    }
}

/// Layout of a saved view.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, Serialize, Deserialize,
)]
#[sqlx(type_name = "view_layout", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum ViewLayout {
    List,
    Board,
    Calendar,
}

/// Who sees a saved view.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, async_graphql::Enum, Serialize, Deserialize,
)]
#[sqlx(type_name = "view_visibility", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum ViewVisibility {
    /// Its owner only.
    Personal,
    /// Everyone who can see its project.
    Project,
    /// Every workspace member.
    Workspace,
}

/// Columns of `projects` that every read selects.
pub const PROJECT_COLUMNS: &str = "p.id, p.workspace_id, p.team_id, p.key, p.name, p.description, \
     p.icon, p.color, p.visibility, p.state, p.lead_user_id, p.start_date, p.target_date, \
     p.sort_order, p.created_by, p.created_at, p.updated_at, p.archived_at, p.deleted_at, p.version";

/// A row of `projects`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ProjectRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub team_id: Option<Uuid>,
    pub key: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub visibility: ProjectVisibility,
    pub state: ProjectState,
    pub lead_user_id: Option<String>,
    pub start_date: Option<NaiveDate>,
    pub target_date: Option<NaiveDate>,
    pub sort_order: String,
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i32,
}

/// A member of a project with their role.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ProjectMemberRow {
    pub user_id: String,
    pub role: ProjectMemberRole,
    pub added_at: DateTime<Utc>,
}

/// A row of `workflow_statuses`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct StatusRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub project_id: Option<Uuid>,
    pub name: String,
    pub category: StatusCategory,
    pub color: String,
    pub description: String,
    pub position: i32,
    pub is_default: bool,
}

/// Columns of `workflow_statuses` that every read selects.
pub const STATUS_COLUMNS: &str =
    "id, workspace_id, project_id, name, category, color, description, position, is_default";

/// An allowed `(from, to)` status change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::FromRow)]
pub struct TransitionRow {
    pub from_status_id: Uuid,
    pub to_status_id: Uuid,
}

/// A row of `labels`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct LabelRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub project_id: Option<Uuid>,
    pub name: String,
    pub color: String,
    pub description: String,
}

/// Columns of `labels` that every read selects.
pub const LABEL_COLUMNS: &str = "id, workspace_id, project_id, name, color, description";

/// Columns of `tasks` (joined with its project as `p`) that every read
/// selects. The description is left out on purpose: it can be 200 KB and
/// lists never show it (edge case 14); it has its own query.
pub const TASK_COLUMNS: &str = "t.id, t.workspace_id, t.project_id, p.key AS project_key, t.number, \
     t.title, t.status_id, t.status_category, t.priority, t.parent_task_id, t.start_date, \
     t.due_date, t.estimate::float8 AS estimate, t.sort_order, t.creator_id, t.completed_at, \
     t.canceled_at, t.subtask_count, t.subtask_completed_count, t.comment_count, t.created_at, \
     t.updated_at, t.deleted_at, t.version";

/// A row of `tasks` plus its project key.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct TaskRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub project_id: Uuid,
    pub project_key: String,
    pub number: i64,
    pub title: String,
    pub status_id: Uuid,
    pub status_category: StatusCategory,
    pub priority: i16,
    pub parent_task_id: Option<Uuid>,
    pub start_date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    pub estimate: Option<f64>,
    pub sort_order: String,
    pub creator_id: Option<String>,
    pub completed_at: Option<DateTime<Utc>>,
    pub canceled_at: Option<DateTime<Utc>>,
    pub subtask_count: i32,
    pub subtask_completed_count: i32,
    pub comment_count: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i32,
}

impl TaskRow {
    /// `ENG-123`.
    pub fn identifier(&self) -> String {
        format_identifier(&self.project_key, self.number)
    }
}

/// A row of `task_relations`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct RelationRow {
    pub id: Uuid,
    pub kind: TaskRelationKind,
    pub source_task_id: Uuid,
    pub target_task_id: Uuid,
    pub created_at: DateTime<Utc>,
}

/// A row of `task_activity`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ActivityRow {
    pub id: Uuid,
    pub task_id: Uuid,
    pub batch_id: Uuid,
    pub actor_id: Option<String>,
    pub kind: String,
    pub field: Option<String>,
    pub old_value: Option<serde_json::Value>,
    pub new_value: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

/// A row of `task_comments`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct CommentRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub task_id: Uuid,
    pub parent_comment_id: Option<Uuid>,
    pub author_id: Option<String>,
    pub body: String,
    pub edited_at: Option<DateTime<Utc>>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolved_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i32,
}

/// Columns of `task_comments` that every read selects.
pub const COMMENT_COLUMNS: &str = "id, workspace_id, task_id, parent_comment_id, author_id, body, \
     edited_at, resolved_at, resolved_by, created_at, deleted_at, version";

/// A previous body of an edited comment.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct CommentRevisionRow {
    pub body: String,
    pub edited_by: Option<String>,
    pub edited_at: DateTime<Utc>,
}

/// Reactions of one emoji on a comment.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ReactionGroupRow {
    pub emoji: String,
    pub count: i64,
    pub viewer_reacted: bool,
    /// First reacting users, oldest first.
    pub user_ids: Vec<String>,
}

/// A row of `saved_views`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct SavedViewRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub owner_id: Option<String>,
    pub project_id: Option<Uuid>,
    pub name: String,
    pub icon: Option<String>,
    pub layout: ViewLayout,
    pub filter: serde_json::Value,
    pub display: serde_json::Value,
    pub visibility: ViewVisibility,
    pub sort_order: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub version: i32,
    /// Whether the viewer pinned it (computed per viewer).
    pub is_pinned: bool,
}

/// A row of `task_sources`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct TaskSourceRow {
    pub source_kind: String,
    pub source_id: String,
    pub snapshot: serde_json::Value,
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// A row of `entity_mentions`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct MentionRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub source_kind: String,
    pub source_id: Uuid,
    pub container_kind: String,
    pub container_id: Uuid,
    pub author_id: String,
    pub created_at: DateTime<Utc>,
}

/// A user as shown next to tasks (assignees, authors...).
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct UserRow {
    pub id: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priorities_round_trip_through_numbers() {
        for priority in [
            Priority::None,
            Priority::Urgent,
            Priority::High,
            Priority::Medium,
            Priority::Low,
        ] {
            assert_eq!(Priority::from_number(priority.as_number()), priority);
        }
        assert_eq!(Priority::from_number(9), Priority::None);
    }

    #[test]
    fn status_categories_parse_and_close() {
        for category in StatusCategory::ALL {
            assert_eq!(StatusCategory::parse(category.as_str()), Some(category));
        }
        assert!(StatusCategory::Completed.is_closed());
        assert!(StatusCategory::Canceled.is_closed());
        assert!(!StatusCategory::Started.is_closed());
        assert_eq!(StatusCategory::parse("done"), None);
    }
}
