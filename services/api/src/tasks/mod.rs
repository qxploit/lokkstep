//! Tasks and projects (spec `docs/specs/02-tasks-projects.md`).
//!
//! Layout:
//! - pure rules, unit tested without a database: [`identifiers`] (`ENG-123`),
//!   [`ordering`] (fractional manual order), [`rules`] (workflow shape,
//!   transitions, sub-task depth, relation cycles), [`filter`] (Filter AST
//!   v1 and display options v1 compiled to SQL), [`cursor`] (keyset cursors),
//!   [`access`] (project membership and privacy on top of the Authorizer);
//! - [`model`]: rows and enums; [`events`]: domain event names;
//! - use cases, one file per aggregate, each an `impl TasksService` block:
//!   [`projects`] (projects, members, workflow), [`labels`], [`task_write`]
//!   (create, update, batch, move, delete, restore, relations,
//!   subscriptions), [`task_read`] (lists, groups, calendar, search),
//!   [`comments`], [`views`] (saved views and pins), [`sources`] (the
//!   task-from-source hook); [`history`] holds the activity, subscription and
//!   mention helpers they share.
//!
//! Every mutation follows the phase 1 recipe (see `crate::workspaces`):
//! validate, open a transaction, check permissions, write the change, its
//! activity rows and its domain events together, commit, then publish the
//! events and hand them to the notification consumer
//! ([`crate::notifications`]).
//!
//! Resolvers live in `crate::graphql::tasks` and never run SQL themselves.

pub mod access;
pub mod comments;
pub mod cursor;
pub mod events;
pub mod filter;
pub mod history;
pub mod identifiers;
pub mod labels;
pub mod model;
pub mod ordering;
pub mod permissions;
pub mod projects;
pub mod rules;
pub mod scopes;
pub mod sources;
pub mod task_read;
pub mod task_write;
pub mod views;

use crate::tasks::permissions::TASK_VIEW;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use self::{
    access::{check_in_project, enforce},
    model::{PROJECT_COLUMNS, ProjectMemberRole, ProjectRow, TASK_COLUMNS, TaskRow},
};
use crate::{
    AppError,
    auth::Viewer,
    events::{DomainEvent, EventBroker},
    notifications,
    permissions::{Authorizer, Decision, Permission},
};

/// Everything the use cases need, borrowed from the app state.
#[derive(Clone, Copy)]
pub struct TasksService<'a> {
    pub db: &'a PgPool,
    pub events: &'a EventBroker,
    pub authorizer: &'a dyn Authorizer,
}

/// One page of a keyset-paginated list: each item with its cursor.
#[derive(Debug, Clone)]
pub struct Page<T> {
    pub items: Vec<(String, T)>,
    pub has_next_page: bool,
    pub has_previous_page: bool,
}

impl<T> Page<T> {
    /// Maps the items, keeping cursors and page flags.
    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            items: self
                .items
                .into_iter()
                .map(|(c, item)| (c, f(item)))
                .collect(),
            has_next_page: self.has_next_page,
            has_previous_page: self.has_previous_page,
        }
    }
}

/// Parses a GraphQL `ID` as a UUID. A malformed id cannot name an existing
/// record, so it reads as NOT_FOUND for `what` ("Project", "Task"...).
pub fn parse_id(raw: &str, what: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw.trim()).map_err(|_| AppError::NotFound(format!("{what} not found.")))
}

/// A viewer standing for another user (assignees, notification recipients),
/// used to ask the Authorizer what *they* may see. It carries no token.
pub fn viewer_for_user(user_id: &str) -> Viewer {
    Viewer {
        user_id: user_id.to_string(),
        email: None,
        display_name: String::new(),
        roles: Vec::new(),
        token_expires_at: u64::MAX,
    }
}

/// Shorthand for a business rule error.
pub(crate) fn rule(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Validation {
        code,
        message: message.into(),
    }
}

/// `VERSION_CONFLICT` (HTTP 409): someone else changed the record since the
/// client read it.
pub(crate) fn version_conflict(what: &str) -> AppError {
    AppError::Conflict {
        code: "VERSION_CONFLICT",
        message: format!(
            "This {what} was changed by someone else; reload it and apply your edit again."
        ),
    }
}

/// Maps a unique violation to a conflict (HTTP 409) with a business code
/// (`PROJECT_KEY_TAKEN`, `RELATION_EXISTS`...), other errors unchanged.
pub(crate) fn on_unique_violation(
    error: sqlx::Error,
    code: &'static str,
    message: &str,
) -> AppError {
    match &error {
        sqlx::Error::Database(db) if db.is_unique_violation() => AppError::Conflict {
            code,
            message: message.to_string(),
        },
        _ => AppError::Database(error),
    }
}

impl<'a> TasksService<'a> {
    /// Publishes committed events to real-time subscribers and runs the
    /// notification consumer on them. Never fails: the change is committed.
    pub async fn after_commit(&self, events: Vec<DomainEvent>) {
        if events.is_empty() {
            return;
        }
        self.events.publish(events.clone()).await;
        notifications::consume(self.db, self.authorizer, self.events, &events).await;
    }

    /// The viewer's role in a project, if any.
    pub async fn member_role(
        connection: &mut PgConnection,
        project_id: Uuid,
        user_id: &str,
    ) -> Result<Option<ProjectMemberRole>, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT role FROM project_members WHERE project_id = $1 AND user_id = $2",
        )
        .bind(project_id)
        .bind(user_id)
        .fetch_optional(connection)
        .await?)
    }

    /// Decision for one permission in a project (see [`access`]). The
    /// engine reads committed data: call it before writing in the project,
    /// as every use case does.
    pub async fn decide(
        &self,
        viewer: &Viewer,
        project: &ProjectRow,
        permission: Permission,
    ) -> Result<Decision, AppError> {
        check_in_project(self.authorizer, viewer, project, None, permission).await
    }

    /// Requires a permission in a project. Viewers who cannot see the
    /// project get NOT_FOUND (named after `what`), others FORBIDDEN.
    pub async fn require_in_project(
        &self,
        viewer: &Viewer,
        project: &ProjectRow,
        permission: Permission,
        what: &str,
    ) -> Result<(), AppError> {
        // Someone who may not even read the tasks of this project must not
        // learn that a task exists: NOT_FOUND, never FORBIDDEN.
        if what == "Task" && self.decide(viewer, project, TASK_VIEW).await? != Decision::Allow {
            return enforce(Decision::DenyNotMember, what);
        }
        let decision = self.decide(viewer, project, permission).await?;
        enforce(decision, what)
    }

    /// Requires a permission on one task: grants on the task itself (the
    /// `task_collaborator` role) count as well as those on its project.
    /// Viewers who cannot read the task get NOT_FOUND.
    pub async fn require_on_task(
        &self,
        viewer: &Viewer,
        project: &ProjectRow,
        task_id: Uuid,
        permission: Permission,
    ) -> Result<(), AppError> {
        let on_task = |permission| {
            check_in_project(self.authorizer, viewer, project, Some(task_id), permission)
        };
        if on_task(TASK_VIEW).await? != Decision::Allow {
            return enforce(Decision::DenyNotMember, "Task");
        }
        if permission == TASK_VIEW {
            return Ok(());
        }
        enforce(on_task(permission).await?, "Task")
    }

    /// Can `user_id` read the project's tasks? Used for assignees and
    /// notification recipients.
    pub async fn user_can_view_tasks(
        &self,
        user_id: &str,
        project: &ProjectRow,
    ) -> Result<bool, AppError> {
        let viewer = viewer_for_user(user_id);
        Ok(self.decide(&viewer, project, TASK_VIEW).await? == Decision::Allow)
    }

    /// Loads a live (not deleted) project, optionally locking its row.
    pub async fn load_project(
        connection: &mut PgConnection,
        project_id: Uuid,
        lock: bool,
    ) -> Result<ProjectRow, AppError> {
        let sql = format!(
            "SELECT {PROJECT_COLUMNS} FROM projects p WHERE p.id = $1 AND p.deleted_at IS NULL{}",
            if lock { " FOR UPDATE" } else { "" }
        );
        sqlx::query_as(&sql)
            .bind(project_id)
            .fetch_optional(connection)
            .await?
            .ok_or_else(|| AppError::NotFound("Project not found.".into()))
    }

    /// Loads a project and requires a permission in it.
    pub async fn project_with(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        project_id: Uuid,
        permission: Permission,
        lock: bool,
    ) -> Result<ProjectRow, AppError> {
        let project = Self::load_project(connection, project_id, lock).await?;
        self.require_in_project(viewer, &project, permission, "Project")
            .await?;
        Ok(project)
    }

    /// Loads a task (deleted ones only when `include_deleted`), optionally
    /// locking its row.
    pub async fn load_task(
        connection: &mut PgConnection,
        task_id: Uuid,
        include_deleted: bool,
        lock: bool,
    ) -> Result<TaskRow, AppError> {
        let sql = format!(
            "SELECT {TASK_COLUMNS} FROM tasks t JOIN projects p ON p.id = t.project_id
              WHERE t.id = $1 AND p.deleted_at IS NULL{}{}",
            if include_deleted {
                ""
            } else {
                " AND t.deleted_at IS NULL"
            },
            if lock { " FOR UPDATE OF t" } else { "" }
        );
        sqlx::query_as(&sql)
            .bind(task_id)
            .fetch_optional(connection)
            .await?
            .ok_or_else(|| AppError::NotFound("Task not found.".into()))
    }

    /// Loads a task with its project and requires a permission on it.
    pub async fn task_with(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        task_id: Uuid,
        permission: Permission,
        lock: bool,
    ) -> Result<(TaskRow, ProjectRow), AppError> {
        let task = Self::load_task(connection, task_id, false, lock).await?;
        let project = Self::load_project(connection, task.project_id, false).await?;
        self.require_on_task(viewer, &project, task.id, permission)
            .await?;
        Ok((task, project))
    }

    /// A task the viewer may read (NOT_FOUND otherwise).
    pub async fn task(&self, viewer: &Viewer, task_id: Uuid) -> Result<TaskRow, AppError> {
        let mut connection = self.db.acquire().await?;
        let (task, _) = self
            .task_with(&mut connection, viewer, task_id, TASK_VIEW, false)
            .await?;
        Ok(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_ids_read_as_not_found() {
        let error = parse_id("nope", "Task").unwrap_err();
        assert_eq!(error.code(), "NOT_FOUND");
        assert_eq!(error.public_message(), "Task not found.");
        assert!(parse_id(&Uuid::now_v7().to_string(), "Task").is_ok());
    }

    #[test]
    fn conflicts_carry_their_code() {
        assert_eq!(version_conflict("task").code(), "VERSION_CONFLICT");
    }
}
