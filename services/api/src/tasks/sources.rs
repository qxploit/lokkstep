//! Task-from-source hook (spec section 8): turn something from another
//! module (a chat message now, an email later) into a task, with a backlink.
//!
//! A module registers a [`TaskSourceProvider`] for its `kind` once at
//! startup ([`register_provider`]). `prepareTaskFromSource` asks the
//! provider for a [`TaskSourceDraft`] to prefill the composer;
//! `createTaskFromSource` loads the draft again (the provider checks the
//! viewer may read the source), merges it with the client's input (input
//! wins), creates the task and its `task_sources` row in one transaction,
//! emits `task.created` with `{ "source": { "kind", "id" } }`, and finally
//! calls [`TaskSourceProvider::after_created`] outside the transaction.
//!
//! Nothing in this module changes when a new source kind is added.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, RwLock},
};

use chrono::NaiveDate;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{TasksService, model::TaskRow, rule, task_write::NewTask};
use crate::{AppError, auth::Viewer, permissions::Authorizer};

/// What a provider gets to load a source as the viewer sees it.
pub struct SourceContext<'a> {
    pub db: &'a PgPool,
    pub viewer: &'a Viewer,
    pub authorizer: &'a dyn Authorizer,
}

/// A source turned into a task proposal.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskSourceDraft {
    /// First line of the source, at most 120 characters.
    pub suggested_title: String,
    /// Markdown: a quote of the source plus a `<message:UUID>` (or URL) link.
    pub description_markdown: String,
    /// For example the users mentioned in a message.
    pub suggested_assignee_ids: Vec<String>,
    pub suggested_due_date: Option<NaiveDate>,
    /// Stored in `task_sources.snapshot`: author, sent_at, excerpt,
    /// container ids.
    pub snapshot: Value,
}

/// A module whose items can become tasks (chat messages, emails...).
pub trait TaskSourceProvider: Send + Sync {
    /// Value of `task_sources.source_kind`, e.g. "chat_message"
    /// (`^[a-z][a-z_]{1,39}$`).
    fn kind(&self) -> &'static str;

    /// Loads the source as the viewer sees it. Must return NOT_FOUND
    /// (reported as `SOURCE_NOT_FOUND`) if the viewer cannot read it.
    fn load<'a>(
        &'a self,
        ctx: &'a SourceContext<'a>,
        workspace_id: Uuid,
        source_id: &'a str,
    ) -> BoxFuture<'a, Result<TaskSourceDraft, AppError>>;

    /// Called after the task is committed, outside the transaction (chat
    /// posts a reply in the thread when asked to). `options` is
    /// `CreateTaskFromSourceInput.options` as sent by the client; unknown
    /// keys are ignored. Errors are logged and do not fail the mutation:
    /// the task already exists.
    fn after_created<'a>(
        &'a self,
        ctx: &'a SourceContext<'a>,
        task: &'a TaskRow,
        draft: &'a TaskSourceDraft,
        options: &'a Value,
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

/// Registered providers by kind.
static PROVIDERS: LazyLock<RwLock<HashMap<&'static str, Arc<dyn TaskSourceProvider>>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Registers (or replaces) the provider of its kind.
pub fn register_provider(provider: Arc<dyn TaskSourceProvider>) {
    PROVIDERS
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(provider.kind(), provider);
}

/// The provider of a kind (`UNKNOWN_SOURCE_KIND` when none is registered).
pub fn provider_for(kind: &str) -> Result<Arc<dyn TaskSourceProvider>, AppError> {
    PROVIDERS
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(kind)
        .cloned()
        .ok_or_else(|| {
            rule(
                "UNKNOWN_SOURCE_KIND",
                format!("Tasks cannot be created from \"{kind}\"."),
            )
        })
}

/// Merges a draft with the client's input: anything the client sent wins.
pub fn merge_draft(mut input: NewTask, draft: &TaskSourceDraft) -> NewTask {
    if input.title.trim().is_empty() {
        input.title = draft.suggested_title.clone();
    }
    if input.description.is_none() {
        input.description = Some(draft.description_markdown.clone());
    }
    if input.assignee_ids.is_empty() {
        input.assignee_ids = draft.suggested_assignee_ids.clone();
    }
    if input.due_date.is_none() {
        input.due_date = draft.suggested_due_date;
    }
    input
}

impl TasksService<'_> {
    /// Loads a draft through its provider, mapping "cannot read" to
    /// `SOURCE_NOT_FOUND`.
    async fn load_draft(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        kind: &str,
        source_id: &str,
    ) -> Result<(Arc<dyn TaskSourceProvider>, TaskSourceDraft), AppError> {
        self.require_in_workspace(
            viewer,
            workspace_id,
            crate::permissions::Permission::WorkspaceView,
        )
        .await?;
        let provider = provider_for(kind)?;
        let context = SourceContext {
            db: self.db,
            viewer,
            authorizer: self.authorizer,
        };
        let draft = provider
            .load(&context, workspace_id, source_id)
            .await
            .map_err(|error| match error {
                AppError::NotFound(_) | AppError::Forbidden(_) => rule(
                    "SOURCE_NOT_FOUND",
                    "This item does not exist or you cannot read it.",
                ),
                other => other,
            })?;
        Ok((provider, draft))
    }

    /// Draft used to prefill the task composer.
    pub async fn prepare_task_from_source(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        kind: &str,
        source_id: &str,
    ) -> Result<TaskSourceDraft, AppError> {
        Ok(self
            .load_draft(viewer, workspace_id, kind, source_id)
            .await?
            .1)
    }

    /// Creates a task from a source (see the module docs for the flow).
    /// Permission: `task:create` in the target project, plus the provider's
    /// own read check of the source.
    pub async fn create_task_from_source(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        kind: &str,
        source_id: &str,
        input: NewTask,
        options: Value,
    ) -> Result<TaskRow, AppError> {
        let (provider, draft) = self
            .load_draft(viewer, workspace_id, kind, source_id)
            .await?;
        let mut tx = self.db.begin().await?;
        let project = Self::load_project(&mut tx, input.project_id, false).await?;
        if project.workspace_id != workspace_id {
            return Err(AppError::NotFound("Project not found.".into()));
        }
        let client_sent_assignees = !input.assignee_ids.is_empty();
        let mut merged = merge_draft(input, &draft);
        if !client_sent_assignees {
            // Suggestions are hints: drop people who cannot see the project
            // instead of failing with ASSIGNEE_NO_ACCESS.
            let mut assignable = Vec::new();
            for user_id in merged.assignee_ids {
                if self
                    .user_can_view_tasks(&mut tx, &user_id, &project)
                    .await?
                {
                    assignable.push(user_id);
                }
            }
            merged.assignee_ids = assignable;
        }
        let source = json!({ "kind": kind, "id": source_id });
        let (task, events) = self
            .create_task_in(&mut tx, viewer, merged, Some(source))
            .await?;
        sqlx::query(
            "INSERT INTO task_sources (workspace_id, task_id, source_kind, source_id, snapshot, created_by)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(workspace_id)
        .bind(task.id)
        .bind(kind)
        .bind(source_id)
        .bind(&draft.snapshot)
        .bind(&viewer.user_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.after_commit(events).await;
        let context = SourceContext {
            db: self.db,
            viewer,
            authorizer: self.authorizer,
        };
        if let Err(error) = provider
            .after_created(&context, &task, &draft, &options)
            .await
        {
            tracing::warn!(%error, task_id = %task.id, kind, "task source after_created hook failed");
        }
        Ok(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> TaskSourceDraft {
        TaskSourceDraft {
            suggested_title: "From chat".into(),
            description_markdown: "> quoted".into(),
            suggested_assignee_ids: vec!["ana".into()],
            suggested_due_date: NaiveDate::from_ymd_opt(2026, 12, 24),
            snapshot: json!({}),
        }
    }

    #[test]
    fn the_client_input_wins_over_the_draft() {
        let input = NewTask {
            title: "My title".into(),
            assignee_ids: vec!["bob".into()],
            ..NewTask::default()
        };
        let merged = merge_draft(input, &draft());
        assert_eq!(merged.title, "My title");
        assert_eq!(merged.assignee_ids, vec!["bob"]);
        assert_eq!(merged.description.as_deref(), Some("> quoted"));
        assert_eq!(merged.due_date, NaiveDate::from_ymd_opt(2026, 12, 24));
    }

    #[test]
    fn empty_fields_take_the_draft() {
        let merged = merge_draft(NewTask::default(), &draft());
        assert_eq!(merged.title, "From chat");
        assert_eq!(merged.assignee_ids, vec!["ana"]);
    }

    #[test]
    fn unknown_kinds_are_refused() {
        let error = provider_for("carrier_pigeon").err().unwrap();
        assert_eq!(error.code(), "UNKNOWN_SOURCE_KIND");
    }
}
