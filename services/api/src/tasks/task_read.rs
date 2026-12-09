//! Task reads: filtered lists with keyset pagination, groups (list and
//! board), calendar, quick search, identifiers (with aliases), and the
//! details shown on a task page (assignees, labels, relations, activity,
//! subscribers, sources, backlinks).
//!
//! Visibility is applied in SQL for lists: a task is listed when its project
//! is live and the viewer holds `task:view` where it applies: at workspace
//! scope or on the team, for workspace-visible projects; on the project
//! itself (membership or a role assignment, private projects included); or
//! on the task itself. The access engine answers the same for single tasks
//! ([`super::access`]), so lists and `searchTasks` never leak private
//! tasks.

use crate::tasks::permissions::{PROJECT_VIEW, TASK_VIEW};
use chrono::NaiveDate;
use serde_json::Value;
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};
use uuid::Uuid;

use super::{
    Page, TasksService, cursor,
    filter::{FilterContext, FilterNode, parse_filter},
    identifiers::parse_identifier,
    model::{
        ActivityRow, LABEL_COLUMNS, LabelRow, MentionRow, RelationRow, TASK_COLUMNS,
        TaskRelationDirection, TaskRow, TaskSourceRow, UserRow,
    },
    rule,
    scopes::TASK_RESOURCE,
};
use crate::{
    AppError,
    auth::Viewer,
    permissions::Permission,
    rbac::{ScopeTypeOrResource, Visibility},
};

/// Sort orders of task lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, async_graphql::Enum, Default)]
pub enum TaskOrder {
    /// Manual order (drag and drop).
    #[default]
    Manual,
    /// Urgent first, no priority last.
    Priority,
    /// Earliest due date first, undated last.
    DueDate,
    CreatedDesc,
    UpdatedDesc,
    Title,
    /// Workflow order of the status.
    Status,
}

impl TaskOrder {
    /// `(sort key SQL, SQL type of the key, descending?)`.
    fn sort_key(self) -> (&'static str, &'static str, bool) {
        match self {
            Self::Manual => ("t.sort_order", "text COLLATE \"C\"", false),
            Self::Priority => (
                "(CASE WHEN t.priority = 0 THEN 5 ELSE t.priority END)",
                "integer",
                false,
            ),
            Self::DueDate => ("COALESCE(t.due_date, DATE '9999-12-31')", "date", false),
            Self::CreatedDesc => ("t.created_at", "timestamptz", true),
            Self::UpdatedDesc => ("t.updated_at", "timestamptz", true),
            Self::Title => ("lower(t.title)", "text", false),
            Self::Status => ("ws.position", "integer", false),
        }
    }

    /// Name stored in cursors, so a cursor of another order is refused.
    fn cursor_name(self) -> &'static str {
        match self {
            Self::Manual => "tasks:manual",
            Self::Priority => "tasks:priority",
            Self::DueDate => "tasks:due_date",
            Self::CreatedDesc => "tasks:created_desc",
            Self::UpdatedDesc => "tasks:updated_desc",
            Self::Title => "tasks:title",
            Self::Status => "tasks:status",
        }
    }
}

/// Groupings of lists and boards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, async_graphql::Enum)]
pub enum TaskGroupBy {
    Status,
    StatusCategory,
    Assignee,
    Priority,
    Label,
    Project,
    Parent,
    None,
}

impl TaskGroupBy {
    /// `(extra joins, key SQL, label SQL, group order SQL)` for alias suffix
    /// `n` (so a sub-grouping can join the same tables again).
    fn sql(self, n: usize) -> (String, String, String, String) {
        match self {
            Self::Status => (
                String::new(),
                "t.status_id::text".into(),
                "ws.name".into(),
                "min(ws.position)".into(),
            ),
            Self::StatusCategory => (
                String::new(),
                "t.status_category::text".into(),
                "t.status_category::text".into(),
                "min(t.status_category)".into(),
            ),
            Self::Assignee => (
                format!(
                    " LEFT JOIN task_assignees ga{n} ON ga{n}.task_id = t.id \
                      LEFT JOIN users gu{n} ON gu{n}.id = ga{n}.user_id"
                ),
                format!("COALESCE(ga{n}.user_id, 'none')"),
                format!("COALESCE(gu{n}.display_name, gu{n}.email, ga{n}.user_id, 'No assignee')"),
                format!("min(CASE WHEN ga{n}.user_id IS NULL THEN 1 ELSE 0 END)"),
            ),
            Self::Priority => (
                String::new(),
                "t.priority::text".into(),
                "(CASE t.priority WHEN 1 THEN 'Urgent' WHEN 2 THEN 'High' WHEN 3 THEN 'Medium' \
                  WHEN 4 THEN 'Low' ELSE 'No priority' END)"
                    .into(),
                "min(CASE WHEN t.priority = 0 THEN 5 ELSE t.priority END)".into(),
            ),
            Self::Label => (
                format!(
                    " LEFT JOIN task_labels gl{n} ON gl{n}.task_id = t.id \
                      LEFT JOIN labels glb{n} ON glb{n}.id = gl{n}.label_id"
                ),
                format!("COALESCE(gl{n}.label_id::text, 'none')"),
                format!("COALESCE(glb{n}.name, 'No label')"),
                format!("min(CASE WHEN gl{n}.label_id IS NULL THEN 1 ELSE 0 END)"),
            ),
            Self::Project => (
                String::new(),
                "t.project_id::text".into(),
                "p.name".into(),
                "min(p.sort_order)".into(),
            ),
            Self::Parent => (
                format!(" LEFT JOIN tasks gp{n} ON gp{n}.id = t.parent_task_id"),
                "COALESCE(t.parent_task_id::text, 'none')".into(),
                format!("COALESCE(gp{n}.title, 'No parent')"),
                format!("min(CASE WHEN gp{n}.id IS NULL THEN 1 ELSE 0 END)"),
            ),
            Self::None => (
                String::new(),
                "'all'".into(),
                "'All tasks'".into(),
                "1".into(),
            ),
        }
    }
}

/// What to list (`TaskQueryInput`).
#[derive(Debug, Clone, Default)]
pub struct TaskQuery {
    pub workspace_id: Uuid,
    /// A saved view whose filter applies (ANDed with `filter`).
    pub view_id: Option<Uuid>,
    /// Filter AST v1.
    pub filter: Option<Value>,
    pub project_id: Option<Uuid>,
    pub order: TaskOrder,
    pub include_subtasks: bool,
    pub include_archived_projects: bool,
    /// IANA zone for relative dates (`UTC` when `None`).
    pub time_zone: Option<String>,
}

/// A query checked and ready to run.
#[derive(Debug, Clone)]
pub struct PreparedTaskQuery {
    workspace_id: Uuid,
    viewer_id: String,
    /// The viewer holds `task:view` at workspace scope (every task of a
    /// workspace-visible project).
    workspace_task_view: bool,
    /// Projects and teams where the viewer holds `task:view` (team grants
    /// reach the team's workspace-visible projects only: privacy rule).
    granted_containers: Vec<Uuid>,
    /// Single tasks shared with the viewer (`task_collaborator`).
    granted_tasks: Vec<Uuid>,
    filters: Vec<FilterNode>,
    project_id: Option<Uuid>,
    include_subtasks: bool,
    include_archived_projects: bool,
    context: FilterContext,
    order: TaskOrder,
    /// Group keys to stay inside (`TaskGroup.tasks`).
    groups: Vec<(TaskGroupBy, String)>,
}

impl PreparedTaskQuery {
    /// The same query restricted to one group.
    pub fn in_group(&self, groups: Vec<(TaskGroupBy, String)>) -> Self {
        let mut copy = self.clone();
        copy.groups = groups;
        copy
    }

    /// Appends `FROM ... WHERE ...` (visibility, filters, group keys).
    fn push_from_where(&self, query: &mut QueryBuilder<'_, Postgres>, group_joins: &[TaskGroupBy]) {
        query.push(
            " FROM tasks t JOIN projects p ON p.id = t.project_id \
              JOIN workflow_statuses ws ON ws.id = t.status_id",
        );
        for (index, group) in group_joins.iter().enumerate() {
            query.push(group.sql(index).0);
        }
        query.push(" WHERE t.deleted_at IS NULL AND p.deleted_at IS NULL AND t.workspace_id = ");
        query.push_bind(self.workspace_id);
        query.push(" AND ((p.visibility = 'workspace' AND (");
        query.push_bind(self.workspace_task_view);
        query.push(" OR p.team_id = ANY(");
        query.push_bind(self.granted_containers.clone());
        query.push("))) OR p.id = ANY(");
        query.push_bind(self.granted_containers.clone());
        query.push(") OR t.id = ANY(");
        query.push_bind(self.granted_tasks.clone());
        query.push(") OR EXISTS (SELECT 1 FROM project_members pm WHERE pm.project_id = p.id AND pm.user_id = ");
        query.push_bind(self.viewer_id.clone());
        query.push("))");
        if let Some(project_id) = self.project_id {
            query.push(" AND t.project_id = ");
            query.push_bind(project_id);
        }
        if !self.include_subtasks {
            query.push(" AND t.parent_task_id IS NULL");
        }
        if !self.include_archived_projects {
            query.push(" AND p.archived_at IS NULL");
        }
        for filter in &self.filters {
            query.push(" AND ");
            filter.push_sql(query, &self.context);
        }
        for (index, (group, key)) in self.groups.iter().enumerate() {
            query.push(" AND ");
            query.push(group.sql(index).1);
            query.push(" = ");
            query.push_bind(key.clone());
        }
    }
}

/// A task row with its sort key, as read by paginated lists.
#[derive(Debug, FromRow)]
struct KeyedTask {
    #[sqlx(flatten)]
    task: TaskRow,
    sort_key: String,
}

/// A group of a list or board (`TaskGroup`).
#[derive(Debug, Clone)]
pub struct TaskGroupRow {
    /// `key` of each grouping level (one, or two with a sub-grouping).
    pub keys: Vec<(TaskGroupBy, String)>,
    pub label: String,
    pub count: i64,
}

/// One day of the calendar (`TaskCalendarDay`).
#[derive(Debug, Clone)]
pub struct CalendarDay {
    pub date: NaiveDate,
    pub tasks: Vec<TaskRow>,
    /// Tasks of that day beyond the per-day limit.
    pub overflow: i64,
}

/// A relation seen from one task.
#[derive(Debug, Clone)]
pub struct TaskRelationView {
    pub relation: RelationRow,
    pub direction: TaskRelationDirection,
    pub other: TaskRow,
}

/// A backlink (`Mention`) with what the viewer may see of its source.
#[derive(Debug, Clone)]
pub struct MentionView {
    pub mention: MentionRow,
    /// The task holding the text, when the viewer can see it.
    pub container_task: Option<TaskRow>,
    /// The project holding the text, when it is a project description.
    pub container_project: Option<super::model::ProjectRow>,
    pub excerpt: Option<String>,
}

impl TasksService<'_> {
    /// Checks a task query and resolves `today` in the viewer's zone.
    pub async fn prepare_query(
        &self,
        viewer: &Viewer,
        input: &TaskQuery,
    ) -> Result<PreparedTaskQuery, AppError> {
        // Where the viewer reads tasks (spec 01, 7.1): workspace-wide, in
        // granted projects and teams, and on single shared tasks.
        let (workspace_task_view, granted_containers) = match self
            .authorizer
            .visible(
                viewer,
                input.workspace_id,
                TASK_VIEW,
                ScopeTypeOrResource::Project,
            )
            .await?
        {
            Visibility::None => return Err(AppError::NotFound("Workspace not found.".into())),
            Visibility::AllPublicPlus(ids) => (true, ids),
            Visibility::Only(ids) => (false, ids),
        };
        let granted_tasks = match self
            .authorizer
            .visible(
                viewer,
                input.workspace_id,
                TASK_VIEW,
                ScopeTypeOrResource::Resource(TASK_RESOURCE),
            )
            .await?
        {
            Visibility::None => Vec::new(),
            Visibility::AllPublicPlus(ids) | Visibility::Only(ids) => ids,
        };
        let mut connection = self.db.acquire().await?;
        if let Some(project_id) = input.project_id {
            let project = self
                .project_with(&mut connection, viewer, project_id, TASK_VIEW, false)
                .await?;
            if project.workspace_id != input.workspace_id {
                return Err(AppError::NotFound("Project not found.".into()));
            }
        }
        let mut filters = Vec::new();
        if let Some(view_id) = input.view_id {
            let view = self.saved_view(viewer, view_id).await?;
            if view.workspace_id != input.workspace_id {
                return Err(AppError::NotFound("View not found.".into()));
            }
            filters.extend(parse_filter(&view.filter)?);
        }
        if let Some(filter) = &input.filter {
            filters.extend(parse_filter(filter)?);
        }
        let time_zone = input.time_zone.clone().unwrap_or_else(|| "UTC".to_string());
        let today = today_in(&mut connection, &time_zone).await?;
        Ok(PreparedTaskQuery {
            workspace_id: input.workspace_id,
            viewer_id: viewer.user_id.clone(),
            workspace_task_view,
            granted_containers,
            granted_tasks,
            filters,
            project_id: input.project_id,
            include_subtasks: input.include_subtasks,
            include_archived_projects: input.include_archived_projects,
            context: FilterContext {
                viewer_id: viewer.user_id.clone(),
                today,
                time_zone,
            },
            order: input.order,
            groups: Vec::new(),
        })
    }

    /// One page of a prepared query.
    pub async fn list_tasks(
        &self,
        query: &PreparedTaskQuery,
        first: Option<i32>,
        after: Option<&str>,
    ) -> Result<Page<TaskRow>, AppError> {
        let limit = cursor::page_size(first)?;
        let order = query.order;
        let (key_sql, key_type, descending) = order.sort_key();
        let after = after
            .map(|c| cursor::decode(order.cursor_name(), c))
            .transpose()?;
        let group_joins: Vec<TaskGroupBy> = query.groups.iter().map(|(g, _)| *g).collect();
        let mut sql: QueryBuilder<Postgres> = QueryBuilder::new(format!(
            "SELECT {TASK_COLUMNS}, ({key_sql})::text AS sort_key"
        ));
        query.push_from_where(&mut sql, &group_joins);
        if let Some(after) = &after {
            sql.push(format!(
                " AND (({key_sql}), t.id) {} ((",
                if descending { "<" } else { ">" }
            ));
            sql.push_bind(after.key.clone().unwrap_or_default());
            sql.push(format!(")::{key_type}, "));
            sql.push_bind(after.id);
            sql.push(")");
        }
        let direction = if descending { "DESC" } else { "ASC" };
        sql.push(format!(
            " ORDER BY {key_sql} {direction}, t.id {direction} LIMIT "
        ));
        sql.push_bind((limit + 1) as i64);
        let mut rows: Vec<KeyedTask> = sql.build_query_as().fetch_all(self.db).await?;
        let has_next_page = rows.len() > limit;
        rows.truncate(limit);
        Ok(Page {
            items: rows
                .into_iter()
                .map(|row| {
                    (
                        cursor::encode(order.cursor_name(), Some(&row.sort_key), row.task.id),
                        row.task,
                    )
                })
                .collect(),
            has_next_page,
            has_previous_page: after.is_some(),
        })
    }

    /// Groups (and optional sub-groups) of a prepared query with counts.
    pub async fn task_groups(
        &self,
        query: &PreparedTaskQuery,
        group_by: TaskGroupBy,
        sub_group_by: Option<TaskGroupBy>,
    ) -> Result<Vec<TaskGroupRow>, AppError> {
        let levels: Vec<TaskGroupBy> = std::iter::once(group_by)
            .chain(sub_group_by.filter(|s| *s != TaskGroupBy::None && *s != group_by))
            .collect();
        let parts: Vec<_> = levels.iter().enumerate().map(|(i, g)| g.sql(i)).collect();
        let keys = parts.iter().map(|p| p.1.clone()).collect::<Vec<_>>();
        let labels = parts.iter().map(|p| p.2.clone()).collect::<Vec<_>>();
        let mut sql: QueryBuilder<Postgres> = QueryBuilder::new("SELECT ");
        for (index, key) in keys.iter().enumerate() {
            sql.push(format!("{key} AS key{index}, "));
        }
        sql.push(format!(
            "concat_ws(' / ', {}) AS label, count(DISTINCT t.id) AS count",
            labels.join(", ")
        ));
        query.push_from_where(&mut sql, &levels);
        let group_columns: Vec<String> = keys.iter().chain(labels.iter()).cloned().collect();
        sql.push(format!(" GROUP BY {}", group_columns.join(", ")));
        let order: Vec<String> = parts.iter().map(|p| p.3.clone()).collect();
        sql.push(format!(" ORDER BY {}, label", order.join(", ")));
        let rows = sql.build().fetch_all(self.db).await?;
        use sqlx::Row;
        rows.into_iter()
            .map(|row| {
                let mut group_keys = Vec::new();
                for (index, level) in levels.iter().enumerate() {
                    group_keys.push((*level, row.try_get::<String, _>(index)?));
                }
                Ok(TaskGroupRow {
                    keys: group_keys,
                    label: row.try_get("label")?,
                    count: row.try_get("count")?,
                })
            })
            .collect::<Result<_, sqlx::Error>>()
            .map_err(AppError::from)
    }

    /// Tasks due (or starting) between two dates, by day, at most
    /// `per_day_limit` per day (the rest counted in `overflow`).
    pub async fn task_calendar(
        &self,
        query: &PreparedTaskQuery,
        from: NaiveDate,
        to: NaiveDate,
        per_day_limit: i64,
        use_start_date: bool,
    ) -> Result<Vec<CalendarDay>, AppError> {
        if to < from || (to - from).num_days() > 62 {
            return Err(rule(
                "INVALID_DATES",
                "A calendar range goes forward and spans at most 62 days.",
            ));
        }
        let column = if use_start_date {
            "t.start_date"
        } else {
            "t.due_date"
        };
        let mut sql: QueryBuilder<Postgres> = QueryBuilder::new(format!(
            "SELECT * FROM (SELECT {TASK_COLUMNS}, {column} AS day,
                    row_number() OVER (PARTITION BY {column}
                        ORDER BY CASE WHEN t.priority = 0 THEN 5 ELSE t.priority END, t.sort_order, t.id) AS rank,
                    count(*) OVER (PARTITION BY {column}) AS day_total"
        ));
        query.push_from_where(&mut sql, &[]);
        sql.push(format!(" AND {column} BETWEEN "));
        sql.push_bind(from);
        sql.push(" AND ");
        sql.push_bind(to);
        sql.push(") ranked WHERE rank <= ");
        sql.push_bind(per_day_limit.clamp(1, 100));
        sql.push(" ORDER BY day, rank");

        #[derive(FromRow)]
        struct Ranked {
            #[sqlx(flatten)]
            task: TaskRow,
            day: NaiveDate,
            day_total: i64,
        }
        let rows: Vec<Ranked> = sql.build_query_as().fetch_all(self.db).await?;
        let mut days: Vec<CalendarDay> = Vec::new();
        for row in rows {
            match days.last_mut() {
                Some(day) if day.date == row.day => day.tasks.push(row.task),
                _ => days.push(CalendarDay {
                    date: row.day,
                    overflow: 0,
                    tasks: vec![row.task],
                }),
            }
            if let Some(day) = days.last_mut() {
                day.overflow = row.day_total - day.tasks.len() as i64;
            }
        }
        Ok(days)
    }

    /// Quick search for pickers and the command palette: an exact
    /// identifier (current or old) first, then titles by similarity.
    pub async fn search_tasks(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        text: &str,
        project_id: Option<Uuid>,
        first: i32,
    ) -> Result<Vec<TaskRow>, AppError> {
        let text = text.trim();
        let limit = first.clamp(1, 50) as i64;
        let query = self
            .prepare_query(
                viewer,
                &TaskQuery {
                    workspace_id,
                    project_id,
                    include_subtasks: true,
                    ..TaskQuery::default()
                },
            )
            .await?;
        let mut results = Vec::new();
        if text.is_empty() {
            return Ok(results);
        }
        if parse_identifier(text).is_some()
            && let Ok(task) = self.task_by_identifier(viewer, workspace_id, text).await
            && project_id.is_none_or(|p| p == task.project_id)
        {
            results.push(task);
        }
        let mut sql: QueryBuilder<Postgres> = QueryBuilder::new(format!("SELECT {TASK_COLUMNS}"));
        query.push_from_where(&mut sql, &[]);
        let pattern = format!(
            "%{}%",
            text.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        sql.push(" AND (t.title ILIKE ");
        sql.push_bind(pattern);
        sql.push(" OR t.title % ");
        sql.push_bind(text.to_string());
        sql.push(") ORDER BY similarity(t.title, ");
        sql.push_bind(text.to_string());
        sql.push(") DESC, t.updated_at DESC LIMIT ");
        sql.push_bind(limit);
        let found: Vec<TaskRow> = sql.build_query_as().fetch_all(self.db).await?;
        for task in found {
            if !results.iter().any(|r: &TaskRow| r.id == task.id) {
                results.push(task);
            }
        }
        results.truncate(limit as usize);
        Ok(results)
    }

    /// A task by its identifier, current or old (alias). `task:view`.
    pub async fn task_by_identifier(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        identifier: &str,
    ) -> Result<TaskRow, AppError> {
        let not_found = || AppError::NotFound("Task not found.".into());
        let (key, number) = parse_identifier(identifier).ok_or_else(not_found)?;
        let task_id: Uuid = sqlx::query_scalar(
            "SELECT t.id FROM tasks t JOIN projects p ON p.id = t.project_id
              WHERE p.workspace_id = $1 AND p.key = $2 AND t.number = $3
                AND p.deleted_at IS NULL AND t.deleted_at IS NULL
             UNION ALL
             SELECT task_id FROM task_identifier_aliases
              WHERE workspace_id = $1 AND project_key = $2 AND number = $3
             LIMIT 1",
        )
        .bind(workspace_id)
        .bind(&key)
        .bind(number)
        .fetch_optional(self.db)
        .await?
        .ok_or_else(not_found)?;
        self.task(viewer, task_id).await
    }

    // ---------------------------------------------------------- task details

    /// Markdown description of a task (not part of [`TaskRow`]).
    pub async fn task_description(&self, task_id: Uuid) -> Result<String, AppError> {
        Ok(
            sqlx::query_scalar("SELECT description FROM tasks WHERE id = $1")
                .bind(task_id)
                .fetch_one(self.db)
                .await?,
        )
    }

    /// Users by id, in the given order (unknown ids skipped).
    pub async fn users(&self, user_ids: &[String]) -> Result<Vec<UserRow>, AppError> {
        if user_ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<UserRow> =
            sqlx::query_as("SELECT id, email, display_name FROM users WHERE id = ANY($1)")
                .bind(user_ids)
                .fetch_all(self.db)
                .await?;
        Ok(user_ids
            .iter()
            .filter_map(|id| rows.iter().find(|row| &row.id == id).cloned())
            .collect())
    }

    /// Assignees of a task, in assignment order.
    pub async fn task_assignees(&self, task_id: Uuid) -> Result<Vec<UserRow>, AppError> {
        Ok(sqlx::query_as(
            "SELECT u.id, u.email, u.display_name FROM task_assignees a
               JOIN users u ON u.id = a.user_id
              WHERE a.task_id = $1 ORDER BY a.assigned_at, u.id",
        )
        .bind(task_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Live labels of a task, by name.
    pub async fn task_labels(&self, task_id: Uuid) -> Result<Vec<LabelRow>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {} FROM task_labels tl JOIN labels l ON l.id = tl.label_id
              WHERE tl.task_id = $1 AND l.deleted_at IS NULL ORDER BY lower(l.name)",
            LABEL_COLUMNS
                .split(", ")
                .map(|c| format!("l.{c}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))
        .bind(task_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Relations of a task whose other side the viewer can see.
    pub async fn task_relations(
        &self,
        viewer: &Viewer,
        task_id: Uuid,
    ) -> Result<Vec<TaskRelationView>, AppError> {
        let relations: Vec<RelationRow> = sqlx::query_as(
            "SELECT id, kind, source_task_id, target_task_id, created_at FROM task_relations
              WHERE source_task_id = $1 OR target_task_id = $1 ORDER BY created_at, id",
        )
        .bind(task_id)
        .fetch_all(self.db)
        .await?;
        let mut connection = self.db.acquire().await?;
        let mut views = Vec::new();
        for relation in relations {
            let (other_id, direction) = if relation.source_task_id == task_id {
                (relation.target_task_id, TaskRelationDirection::Outgoing)
            } else {
                (relation.source_task_id, TaskRelationDirection::Incoming)
            };
            if let Ok((other, _)) = self
                .task_with(&mut connection, viewer, other_id, TASK_VIEW, false)
                .await
            {
                views.push(TaskRelationView {
                    relation,
                    direction,
                    other,
                });
            }
        }
        Ok(views)
    }

    /// Is the task blocked by at least one open task?
    pub async fn task_is_blocked(&self, task_id: Uuid) -> Result<bool, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM task_relations r JOIN tasks o ON o.id = r.source_task_id
                             WHERE r.kind = 'blocks' AND r.target_task_id = $1 AND o.deleted_at IS NULL
                               AND o.status_category NOT IN ('completed', 'canceled'))",
        )
        .bind(task_id)
        .fetch_one(self.db)
        .await?)
    }

    /// Sub-tasks of a task the viewer can see, in manual order.
    pub async fn subtasks(
        &self,
        viewer: &Viewer,
        task: &TaskRow,
        first: Option<i32>,
        after: Option<&str>,
    ) -> Result<Page<TaskRow>, AppError> {
        let query = self
            .prepare_query(
                viewer,
                &TaskQuery {
                    workspace_id: task.workspace_id,
                    filter: Some(serde_json::json!({
                        "v": 1, "op": "and",
                        "conditions": [{ "field": "parent", "cmp": "in", "value": [task.id.to_string()] }]
                    })),
                    include_subtasks: true,
                    include_archived_projects: true,
                    ..TaskQuery::default()
                },
            )
            .await?;
        self.list_tasks(&query, first, after).await
    }

    /// The parent of a task, when the viewer can see it.
    pub async fn visible_task(&self, viewer: &Viewer, task_id: Uuid) -> Option<TaskRow> {
        self.task(viewer, task_id).await.ok()
    }

    /// Activity history of a task, oldest first.
    pub async fn task_activity(
        &self,
        task_id: Uuid,
        first: Option<i32>,
        after: Option<&str>,
    ) -> Result<Page<ActivityRow>, AppError> {
        let limit = cursor::page_size(first)?;
        let after = after.map(|c| cursor::decode("activity", c)).transpose()?;
        let mut rows: Vec<ActivityRow> = sqlx::query_as(
            "SELECT id, task_id, batch_id, actor_id, kind, field, old_value, new_value, created_at
               FROM task_activity
              WHERE task_id = $1 AND ($2::uuid IS NULL OR id > $2)
              ORDER BY id LIMIT $3",
        )
        .bind(task_id)
        .bind(after.as_ref().map(|c| c.id))
        .bind((limit + 1) as i64)
        .fetch_all(self.db)
        .await?;
        let has_next_page = rows.len() > limit;
        rows.truncate(limit);
        Ok(Page {
            items: rows
                .into_iter()
                .map(|row| (cursor::encode("activity", None, row.id), row))
                .collect(),
            has_next_page,
            has_previous_page: after.is_some(),
        })
    }

    /// Users following a task (not muted).
    pub async fn task_subscribers(&self, task_id: Uuid) -> Result<Vec<UserRow>, AppError> {
        Ok(sqlx::query_as(
            "SELECT u.id, u.email, u.display_name FROM task_subscriptions s
               JOIN users u ON u.id = s.user_id
              WHERE s.task_id = $1 AND NOT s.muted ORDER BY s.created_at, u.id",
        )
        .bind(task_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Does the viewer follow the task?
    pub async fn is_subscribed(&self, task_id: Uuid, user_id: &str) -> Result<bool, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM task_subscriptions
                             WHERE task_id = $1 AND user_id = $2 AND NOT muted)",
        )
        .bind(task_id)
        .bind(user_id)
        .fetch_one(self.db)
        .await?)
    }

    /// Where a task came from (chat message, email...).
    pub async fn task_sources(&self, task_id: Uuid) -> Result<Vec<TaskSourceRow>, AppError> {
        Ok(sqlx::query_as(
            "SELECT source_kind, source_id, snapshot, created_by, created_at FROM task_sources
              WHERE task_id = $1 ORDER BY created_at",
        )
        .bind(task_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Texts that mention a target (`<task:...>`, `<@user:...>`...), newest
    /// first. Sources the viewer cannot read keep their row but lose their
    /// container and excerpt (edge case 6).
    pub async fn mentions_of(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        target_kind: &str,
        target_id: &str,
        first: Option<i32>,
        after: Option<&str>,
    ) -> Result<Page<MentionView>, AppError> {
        self.require_in_workspace(viewer, workspace_id, Permission::WorkspaceView)
            .await?;
        const KINDS: [&str; 7] = [
            "user", "group", "task", "project", "doc", "channel", "message",
        ];
        if !KINDS.contains(&target_kind) {
            return Err(AppError::BadRequest(format!(
                "targetKind is one of {}.",
                KINDS.join(", ")
            )));
        }
        let limit = cursor::page_size(first)?;
        let after = after.map(|c| cursor::decode("mentions", c)).transpose()?;
        let mut rows: Vec<MentionRow> = sqlx::query_as(
            "SELECT id, workspace_id, source_kind, source_id, container_kind, container_id,
                    author_id, created_at
               FROM entity_mentions
              WHERE workspace_id = $1 AND target_kind = $2::mention_target_kind AND target_id = $3
                AND ($4::uuid IS NULL OR id < $4)
              ORDER BY id DESC LIMIT $5",
        )
        .bind(workspace_id)
        .bind(target_kind)
        .bind(target_id)
        .bind(after.as_ref().map(|c| c.id))
        .bind((limit + 1) as i64)
        .fetch_all(self.db)
        .await?;
        let has_next_page = rows.len() > limit;
        rows.truncate(limit);
        let mut connection = self.db.acquire().await?;
        let mut items = Vec::new();
        for mention in rows {
            let view = self.mention_view(&mut connection, viewer, mention).await?;
            items.push((cursor::encode("mentions", None, view.mention.id), view));
        }
        Ok(Page {
            items,
            has_next_page,
            has_previous_page: after.is_some(),
        })
    }

    /// Resolves what the viewer may see of one mention's source.
    async fn mention_view(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        mention: MentionRow,
    ) -> Result<MentionView, AppError> {
        let mut view = MentionView {
            mention,
            container_task: None,
            container_project: None,
            excerpt: None,
        };
        let container = view.mention.container_id;
        match view.mention.container_kind.as_str() {
            "task" => {
                if let Ok((task, _)) = self
                    .task_with(connection, viewer, container, TASK_VIEW, false)
                    .await
                {
                    let text: Option<String> = match view.mention.source_kind.as_str() {
                        "task_comment" => sqlx::query_scalar(
                            "SELECT body FROM task_comments WHERE id = $1 AND deleted_at IS NULL",
                        )
                        .bind(view.mention.source_id)
                        .fetch_optional(&mut *connection)
                        .await?,
                        _ => Some(self.task_description(task.id).await?),
                    };
                    view.excerpt = text.map(|t| crate::richtext::excerpt(&t, 160));
                    view.container_task = Some(task);
                }
            }
            "project" => {
                if let Ok(project) = self
                    .project_with(connection, viewer, container, PROJECT_VIEW, false)
                    .await
                {
                    view.excerpt = Some(crate::richtext::excerpt(&project.description, 160));
                    view.container_project = Some(project);
                }
            }
            // Chat containers are resolved by the chat module.
            _ => {}
        }
        Ok(view)
    }
}

/// Today's date in a time zone, computed by Postgres (which knows every
/// IANA zone). An unknown zone is a client error.
async fn today_in(connection: &mut PgConnection, time_zone: &str) -> Result<NaiveDate, AppError> {
    if time_zone.len() > 64 {
        return Err(rule("INVALID_TIME_ZONE", "Unknown time zone."));
    }
    let valid: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_timezone_names WHERE name = $1)")
            .bind(time_zone)
            .fetch_one(&mut *connection)
            .await?;
    if !valid {
        return Err(rule(
            "INVALID_TIME_ZONE",
            format!("Unknown time zone \"{time_zone}\": use an IANA name such as Europe/Paris."),
        ));
    }
    Ok(sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)::date")
        .bind(time_zone)
        .fetch_one(connection)
        .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_order_has_a_distinct_cursor_name() {
        let orders = [
            TaskOrder::Manual,
            TaskOrder::Priority,
            TaskOrder::DueDate,
            TaskOrder::CreatedDesc,
            TaskOrder::UpdatedDesc,
            TaskOrder::Title,
            TaskOrder::Status,
        ];
        let names: std::collections::HashSet<_> = orders.iter().map(|o| o.cursor_name()).collect();
        assert_eq!(names.len(), orders.len());
        assert!(TaskOrder::CreatedDesc.sort_key().2, "newest first");
        assert!(!TaskOrder::Priority.sort_key().2);
    }

    #[test]
    fn sub_groupings_use_their_own_aliases() {
        let first = TaskGroupBy::Assignee.sql(0);
        let second = TaskGroupBy::Assignee.sql(1);
        assert!(first.0.contains("ga0") && second.0.contains("ga1"));
        assert_eq!(TaskGroupBy::None.sql(0).1, "'all'");
    }
}
