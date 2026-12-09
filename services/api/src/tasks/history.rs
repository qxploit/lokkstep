//! Helpers shared by the task use cases: the activity history, task
//! subscriptions (who follows a task), mention extraction and the parent
//! counters. All of them write inside the caller's transaction.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{
    AppError,
    richtext::{self, IdentifierCandidate, MentionTarget},
};

/// One batch of activity rows: every row written by one mutation shares a
/// `batch_id`, so the timeline can show "Ana changed status and priority".
pub struct Activity {
    pub batch_id: Uuid,
    pub workspace_id: Uuid,
    /// `None` = done by the system (member removal, scheduler...).
    pub actor_id: Option<String>,
}

impl Activity {
    pub fn new(workspace_id: Uuid, actor_id: Option<&str>) -> Self {
        Self {
            batch_id: Uuid::now_v7(),
            workspace_id,
            actor_id: actor_id.map(str::to_string),
        }
    }

    /// Appends one activity row.
    pub async fn log(
        &self,
        connection: &mut PgConnection,
        task_id: Uuid,
        kind: &str,
        field: Option<&str>,
        old_value: Option<Value>,
        new_value: Option<Value>,
    ) -> Result<(), AppError> {
        sqlx::query(
            "INSERT INTO task_activity
                 (workspace_id, task_id, batch_id, actor_id, kind, field, old_value, new_value)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(self.workspace_id)
        .bind(task_id)
        .bind(self.batch_id)
        .bind(&self.actor_id)
        .bind(kind)
        .bind(field)
        .bind(old_value)
        .bind(new_value)
        .execute(connection)
        .await?;
        Ok(())
    }

    /// Shorthand for a `field_changed` row.
    pub async fn field_changed(
        &self,
        connection: &mut PgConnection,
        task_id: Uuid,
        field: &str,
        old_value: Value,
        new_value: Value,
    ) -> Result<(), AppError> {
        self.log(
            connection,
            task_id,
            "field_changed",
            Some(field),
            Some(old_value),
            Some(new_value),
        )
        .await
    }
}

/// Subscribes users to a task with a reason (`creator`, `assignee`,
/// `mentioned`, `commented`, `manual`). Existing rows are left alone, so a
/// user who muted the task stays muted (mute wins over auto-subscribe).
/// Users who are not workspace members are skipped.
pub async fn auto_subscribe(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    task_id: Uuid,
    user_ids: &[String],
    reason: &str,
) -> Result<(), AppError> {
    if user_ids.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO task_subscriptions (workspace_id, task_id, user_id, reason)
         SELECT $1, $2, m.user_id, $4
           FROM workspace_members m
          WHERE m.workspace_id = $1 AND m.user_id = ANY($3)
         ON CONFLICT (task_id, user_id) DO NOTHING",
    )
    .bind(workspace_id)
    .bind(task_id)
    .bind(user_ids)
    .bind(reason)
    .execute(connection)
    .await?;
    Ok(())
}

/// Where a text with mentions lives (`entity_mentions` source columns).
pub struct MentionSource<'a> {
    pub workspace_id: Uuid,
    /// `task_description`, `task_comment` or `project_description`.
    pub source_kind: &'a str,
    pub source_id: Uuid,
    /// `task` or `project`: whose access controls the source.
    pub container_kind: &'a str,
    pub container_id: Uuid,
    pub author_id: &'a str,
}

/// Replaces the stored mentions of a text (edge case 13: rows are rebuilt
/// on every edit, no "unmention" notification). Returns the users mentioned
/// now who were not mentioned before, for `task.mentioned` notifications.
pub async fn replace_mentions(
    connection: &mut PgConnection,
    source: &MentionSource<'_>,
    text: &str,
) -> Result<Vec<String>, AppError> {
    // Users mentioned before this edit (NULL rows are other target kinds).
    let previous_users: Vec<Option<String>> = sqlx::query_scalar(
        "DELETE FROM entity_mentions
          WHERE source_kind = $1 AND source_id = $2
         RETURNING CASE WHEN target_kind = 'user' THEN target_id END",
    )
    .bind(source.source_kind)
    .bind(source.source_id)
    .fetch_all(&mut *connection)
    .await?;
    let targets = richtext::parse_tokens(text);
    for target in &targets {
        sqlx::query(
            "INSERT INTO entity_mentions
                 (workspace_id, source_kind, source_id, container_kind, container_id,
                  target_kind, target_id, author_id)
             VALUES ($1, $2, $3, $4, $5, $6::mention_target_kind, $7, $8)
             ON CONFLICT DO NOTHING",
        )
        .bind(source.workspace_id)
        .bind(source.source_kind)
        .bind(source.source_id)
        .bind(source.container_kind)
        .bind(source.container_id)
        .bind(target.kind_name())
        .bind(target.target_id())
        .bind(source.author_id)
        .execute(&mut *connection)
        .await?;
    }
    let previous: HashSet<String> = previous_users.into_iter().flatten().collect();
    Ok(targets
        .into_iter()
        .filter_map(|target| match target {
            MentionTarget::User(id) if !previous.contains(&id) => Some(id),
            _ => None,
        })
        .collect())
}

/// Removes the stored mentions of a deleted text.
pub async fn delete_mentions(
    connection: &mut PgConnection,
    source_kind: &str,
    source_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM entity_mentions WHERE source_kind = $1 AND source_id = $2")
        .bind(source_kind)
        .bind(source_id)
        .execute(connection)
        .await?;
    Ok(())
}

/// Converts plain `ENG-123` identifiers of a workspace into `<task:UUID>`
/// tokens (current identifiers and aliases), so API clients get the same
/// result as the composer. Unknown identifiers stay as typed.
pub async fn convert_identifiers(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    text: &str,
) -> Result<String, AppError> {
    let candidates = richtext::find_identifier_candidates(text);
    if candidates.is_empty() {
        return Ok(text.to_string());
    }
    let keys: Vec<String> = candidates.iter().map(|c| c.project_key.clone()).collect();
    let numbers: Vec<i64> = candidates.iter().map(|c| c.number).collect();
    let rows: Vec<(String, i64, Uuid)> = sqlx::query_as(
        "WITH wanted AS (SELECT * FROM unnest($2::text[], $3::bigint[]) AS w(key, number))
         SELECT p.key, t.number, t.id
           FROM wanted w
           JOIN projects p ON p.workspace_id = $1 AND p.key = w.key AND p.deleted_at IS NULL
           JOIN tasks t ON t.project_id = p.id AND t.number = w.number AND t.deleted_at IS NULL
         UNION
         SELECT a.project_key, a.number, a.task_id
           FROM wanted w
           JOIN task_identifier_aliases a
             ON a.workspace_id = $1 AND a.project_key = w.key AND a.number = w.number",
    )
    .bind(workspace_id)
    .bind(&keys)
    .bind(&numbers)
    .fetch_all(connection)
    .await?;
    let resolved: HashMap<IdentifierCandidate, Uuid> = rows
        .into_iter()
        .map(|(project_key, number, id)| {
            (
                IdentifierCandidate {
                    project_key,
                    number,
                },
                id,
            )
        })
        .collect();
    Ok(richtext::replace_identifiers(text, &resolved))
}

/// Recomputes the sub-task counters of a parent task from its live
/// children. Called whenever a child is added, removed, moved, deleted,
/// restored or changes category.
pub async fn refresh_parent_counters(
    connection: &mut PgConnection,
    parent_id: Option<Uuid>,
) -> Result<(), AppError> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    sqlx::query(
        "UPDATE tasks SET
            subtask_count = (SELECT count(*) FROM tasks c
                              WHERE c.parent_task_id = $1 AND c.deleted_at IS NULL),
            subtask_completed_count = (SELECT count(*) FROM tasks c
                              WHERE c.parent_task_id = $1 AND c.deleted_at IS NULL
                                AND c.status_category = 'completed')
          WHERE id = $1",
    )
    .bind(parent_id)
    .execute(connection)
    .await?;
    Ok(())
}
