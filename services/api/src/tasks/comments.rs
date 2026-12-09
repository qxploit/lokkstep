//! Comments on tasks: one level of replies, edits with revisions, soft
//! delete, resolvable threads, emoji reactions, mentions, and the timeline
//! that merges comments with the activity history.

use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    Page, TasksService, cursor,
    events::{self as task_events, record},
    history::{
        MentionSource, auto_subscribe, convert_identifiers, delete_mentions, replace_mentions,
    },
    model::{
        ActivityRow, COMMENT_COLUMNS, CommentRevisionRow, CommentRow, ProjectRow, ReactionGroupRow,
        TaskRow,
    },
    rule, version_conflict,
};
use crate::{
    AppError,
    auth::Viewer,
    events::DomainEvent,
    permissions::{Decision, Permission},
};

/// One entry of a task timeline.
#[derive(Debug, Clone)]
pub enum TimelineItem {
    Comment(CommentRow),
    Activity(ActivityRow),
}

impl TimelineItem {
    fn id(&self) -> Uuid {
        match self {
            Self::Comment(comment) => comment.id,
            Self::Activity(activity) => activity.id,
        }
    }
}

/// Trims and checks a comment body (1 byte to 100 KB).
pub fn validate_body(raw: &str) -> Result<String, AppError> {
    let body = raw.trim();
    if body.is_empty() || body.len() > 100_000 {
        return Err(rule(
            "INVALID_COMMENT",
            "A comment has between 1 character and 100 KB of text.",
        ));
    }
    Ok(body.to_string())
}

/// Most distinct emoji reactions a comment row shows users for.
const REACTION_USERS: i32 = 10;

impl TasksService<'_> {
    /// Loads a comment (deleted ones too), its task and project, and
    /// requires `task:view` on the task.
    async fn comment_with(
        &self,
        connection: &mut PgConnection,
        viewer: &Viewer,
        comment_id: Uuid,
        lock: bool,
    ) -> Result<(CommentRow, TaskRow, ProjectRow), AppError> {
        let comment: CommentRow = sqlx::query_as(&format!(
            "SELECT {COMMENT_COLUMNS} FROM task_comments WHERE id = $1{}",
            if lock { " FOR UPDATE" } else { "" }
        ))
        .bind(comment_id)
        .fetch_optional(&mut *connection)
        .await?
        .ok_or_else(|| AppError::NotFound("Comment not found.".into()))?;
        let (task, project) = self
            .task_with(
                connection,
                viewer,
                comment.task_id,
                Permission::TaskView,
                false,
            )
            .await
            .map_err(|error| match error {
                AppError::NotFound(_) => AppError::NotFound("Comment not found.".into()),
                other => other,
            })?;
        Ok((comment, task, project))
    }

    /// Keeps `tasks.comment_count` equal to the number of live comments.
    async fn refresh_comment_count(
        connection: &mut PgConnection,
        task_id: Uuid,
    ) -> Result<(), AppError> {
        sqlx::query(
            "UPDATE tasks SET comment_count = (SELECT count(*) FROM task_comments
                                                 WHERE task_id = $1 AND deleted_at IS NULL)
              WHERE id = $1",
        )
        .bind(task_id)
        .execute(connection)
        .await?;
        Ok(())
    }

    fn comment_event_payload(
        task: &TaskRow,
        comment_id: Uuid,
        viewer: &Viewer,
    ) -> serde_json::Map<String, serde_json::Value> {
        let mut payload = serde_json::Map::new();
        payload.insert("taskId".into(), json!(task.id));
        payload.insert("projectId".into(), json!(task.project_id));
        payload.insert("identifier".into(), json!(task.identifier()));
        payload.insert("commentId".into(), json!(comment_id));
        payload.insert("actorId".into(), json!(viewer.user_id));
        payload
    }

    /// Writes a comment (or a reply to a top-level comment).
    /// Permission: `task:comment`. Mentioned users and the author follow the
    /// task afterwards.
    pub async fn create_comment(
        &self,
        viewer: &Viewer,
        task_id: Uuid,
        body: &str,
        parent_comment_id: Option<Uuid>,
    ) -> Result<CommentRow, AppError> {
        let body = validate_body(body)?;
        let mut tx = self.db.begin().await?;
        let (task, _) = self
            .task_with(&mut tx, viewer, task_id, Permission::TaskComment, true)
            .await?;
        if let Some(parent) = parent_comment_id {
            let parent_ok: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM task_comments
                                 WHERE id = $1 AND task_id = $2 AND parent_comment_id IS NULL
                                   AND deleted_at IS NULL)",
            )
            .bind(parent)
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?;
            if !parent_ok {
                return Err(rule(
                    "INVALID_PARENT_COMMENT",
                    "Replies go under a live top-level comment of the same task.",
                ));
            }
        }
        let body = convert_identifiers(&mut tx, task.workspace_id, &body).await?;
        let comment: CommentRow = sqlx::query_as(&format!(
            "INSERT INTO task_comments (workspace_id, task_id, parent_comment_id, author_id, body)
             VALUES ($1, $2, $3, $4, $5) RETURNING {COMMENT_COLUMNS}"
        ))
        .bind(task.workspace_id)
        .bind(task_id)
        .bind(parent_comment_id)
        .bind(&viewer.user_id)
        .bind(&body)
        .fetch_one(&mut *tx)
        .await?;
        Self::refresh_comment_count(&mut tx, task_id).await?;
        let mentioned = replace_mentions(
            &mut tx,
            &MentionSource {
                workspace_id: task.workspace_id,
                source_kind: "task_comment",
                source_id: comment.id,
                container_kind: "task",
                container_id: task.id,
                author_id: &viewer.user_id,
            },
            &body,
        )
        .await?;
        auto_subscribe(&mut tx, task.workspace_id, task.id, &mentioned, "mentioned").await?;
        auto_subscribe(
            &mut tx,
            task.workspace_id,
            task.id,
            std::slice::from_ref(&viewer.user_id),
            "commented",
        )
        .await?;
        let mut payload = Self::comment_event_payload(&task, comment.id, viewer);
        payload.insert("parentCommentId".into(), json!(parent_comment_id));
        payload.insert("mentionedUserIds".into(), json!(mentioned));
        let event = record(
            &mut tx,
            task.workspace_id,
            task_events::TASK_COMMENT_CREATED,
            serde_json::Value::Object(payload),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(comment)
    }

    /// Edits the viewer's own comment; the previous body becomes a
    /// revision. Permission: `task:comment`, author only.
    pub async fn update_comment(
        &self,
        viewer: &Viewer,
        comment_id: Uuid,
        body: &str,
        expected_version: Option<i32>,
    ) -> Result<CommentRow, AppError> {
        let body = validate_body(body)?;
        let mut tx = self.db.begin().await?;
        let (comment, task, project) = self.comment_with(&mut tx, viewer, comment_id, true).await?;
        if comment.deleted_at.is_some() {
            return Err(AppError::NotFound("Comment not found.".into()));
        }
        self.require_in_project(&mut tx, viewer, &project, Permission::TaskComment, "Task")
            .await?;
        if comment.author_id.as_deref() != Some(viewer.user_id.as_str()) {
            return Err(AppError::Forbidden(
                "Only the author can edit a comment.".into(),
            ));
        }
        if let Some(expected) = expected_version
            && expected != comment.version
        {
            return Err(version_conflict("comment"));
        }
        let body = convert_identifiers(&mut tx, task.workspace_id, &body).await?;
        if body == comment.body {
            tx.commit().await?;
            return Ok(comment);
        }
        sqlx::query(
            "INSERT INTO task_comment_revisions (comment_id, body, edited_by) VALUES ($1, $2, $3)",
        )
        .bind(comment_id)
        .bind(&comment.body)
        .bind(&viewer.user_id)
        .execute(&mut *tx)
        .await?;
        let updated: CommentRow = sqlx::query_as(&format!(
            "UPDATE task_comments SET body = $2, edited_at = now(), updated_at = now(),
                    version = version + 1
              WHERE id = $1 RETURNING {COMMENT_COLUMNS}"
        ))
        .bind(comment_id)
        .bind(&body)
        .fetch_one(&mut *tx)
        .await?;
        let mentioned = replace_mentions(
            &mut tx,
            &MentionSource {
                workspace_id: task.workspace_id,
                source_kind: "task_comment",
                source_id: comment_id,
                container_kind: "task",
                container_id: task.id,
                author_id: &viewer.user_id,
            },
            &body,
        )
        .await?;
        auto_subscribe(&mut tx, task.workspace_id, task.id, &mentioned, "mentioned").await?;
        let mut payload = Self::comment_event_payload(&task, comment_id, viewer);
        payload.insert("mentionedUserIds".into(), json!(mentioned));
        let event = record(
            &mut tx,
            task.workspace_id,
            task_events::TASK_COMMENT_UPDATED,
            serde_json::Value::Object(payload),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(updated)
    }

    /// Deletes a comment: the author with `task:comment`, anyone else with
    /// `comment:moderate`. The row stays (replies keep their thread) with an
    /// empty body in the API.
    pub async fn delete_comment(&self, viewer: &Viewer, comment_id: Uuid) -> Result<(), AppError> {
        let mut tx = self.db.begin().await?;
        let (comment, task, project) = self.comment_with(&mut tx, viewer, comment_id, true).await?;
        if comment.deleted_at.is_some() {
            return Err(AppError::NotFound("Comment not found.".into()));
        }
        let is_author = comment.author_id.as_deref() == Some(viewer.user_id.as_str());
        let permission = if is_author {
            Permission::TaskComment
        } else {
            Permission::CommentModerate
        };
        self.require_in_project(&mut tx, viewer, &project, permission, "Task")
            .await?;
        sqlx::query(
            "UPDATE task_comments SET deleted_at = now(), deleted_by = $2, updated_at = now(),
                    version = version + 1
              WHERE id = $1",
        )
        .bind(comment_id)
        .bind(&viewer.user_id)
        .execute(&mut *tx)
        .await?;
        Self::refresh_comment_count(&mut tx, task.id).await?;
        delete_mentions(&mut tx, "task_comment", comment_id).await?;
        let event = record(
            &mut tx,
            task.workspace_id,
            task_events::TASK_COMMENT_DELETED,
            serde_json::Value::Object(Self::comment_event_payload(&task, comment_id, viewer)),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(())
    }

    /// Marks a thread (top-level comment) resolved or open again.
    /// Permission: `task:comment`.
    pub async fn resolve_comment_thread(
        &self,
        viewer: &Viewer,
        comment_id: Uuid,
        resolved: bool,
    ) -> Result<CommentRow, AppError> {
        let mut tx = self.db.begin().await?;
        let (comment, task, project) = self.comment_with(&mut tx, viewer, comment_id, true).await?;
        if comment.deleted_at.is_some() {
            return Err(AppError::NotFound("Comment not found.".into()));
        }
        if comment.parent_comment_id.is_some() {
            return Err(rule(
                "INVALID_PARENT_COMMENT",
                "Only top-level comments start a thread that can be resolved.",
            ));
        }
        self.require_in_project(&mut tx, viewer, &project, Permission::TaskComment, "Task")
            .await?;
        let updated: CommentRow = sqlx::query_as(&format!(
            "UPDATE task_comments SET resolved_at = CASE WHEN $2 THEN now() END,
                    resolved_by = CASE WHEN $2 THEN $3 END, updated_at = now()
              WHERE id = $1 RETURNING {COMMENT_COLUMNS}"
        ))
        .bind(comment_id)
        .bind(resolved)
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await?;
        let mut payload = Self::comment_event_payload(&task, comment_id, viewer);
        payload.insert("resolved".into(), json!(resolved));
        let event = record(
            &mut tx,
            task.workspace_id,
            task_events::TASK_COMMENT_RESOLVED,
            serde_json::Value::Object(payload),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(updated)
    }

    /// Adds the viewer's reaction, or removes it when already there.
    /// Permission: `task:comment`.
    pub async fn toggle_reaction(
        &self,
        viewer: &Viewer,
        comment_id: Uuid,
        emoji: &str,
    ) -> Result<CommentRow, AppError> {
        let emoji = emoji.trim();
        if emoji.is_empty() || emoji.chars().count() > 64 || emoji.chars().any(char::is_whitespace)
        {
            return Err(rule(
                "INVALID_REACTION",
                "A reaction is one emoji or a short emoji name without spaces.",
            ));
        }
        let mut tx = self.db.begin().await?;
        let (comment, task, project) = self
            .comment_with(&mut tx, viewer, comment_id, false)
            .await?;
        if comment.deleted_at.is_some() {
            return Err(AppError::NotFound("Comment not found.".into()));
        }
        self.require_in_project(&mut tx, viewer, &project, Permission::TaskComment, "Task")
            .await?;
        let removed = sqlx::query(
            "DELETE FROM task_comment_reactions WHERE comment_id = $1 AND user_id = $2 AND emoji = $3",
        )
        .bind(comment_id)
        .bind(&viewer.user_id)
        .bind(emoji)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        if !removed {
            sqlx::query(
                "INSERT INTO task_comment_reactions (comment_id, user_id, emoji) VALUES ($1, $2, $3)",
            )
            .bind(comment_id)
            .bind(&viewer.user_id)
            .bind(emoji)
            .execute(&mut *tx)
            .await?;
        }
        let mut payload = Self::comment_event_payload(&task, comment_id, viewer);
        payload.insert("emoji".into(), json!(emoji));
        payload.insert("added".into(), json!(!removed));
        let event: DomainEvent = record(
            &mut tx,
            task.workspace_id,
            task_events::TASK_COMMENT_REACTION_CHANGED,
            serde_json::Value::Object(payload),
        )
        .await?;
        tx.commit().await?;
        self.after_commit(vec![event]).await;
        Ok(comment)
    }

    // ---------------------------------------------------------------- reads

    /// A comment the viewer can read.
    pub async fn comment(&self, viewer: &Viewer, comment_id: Uuid) -> Result<CommentRow, AppError> {
        let mut connection = self.db.acquire().await?;
        Ok(self
            .comment_with(&mut connection, viewer, comment_id, false)
            .await?
            .0)
    }

    /// Top-level comments of a task, oldest first (deleted ones stay as
    /// placeholders so their replies keep a thread).
    pub async fn task_comments(
        &self,
        task_id: Uuid,
        first: Option<i32>,
        after: Option<&str>,
    ) -> Result<Page<CommentRow>, AppError> {
        let limit = cursor::page_size(first)?;
        let after = after.map(|c| cursor::decode("comments", c)).transpose()?;
        let mut rows: Vec<CommentRow> = sqlx::query_as(&format!(
            "SELECT {COMMENT_COLUMNS} FROM task_comments
              WHERE task_id = $1 AND parent_comment_id IS NULL AND ($2::uuid IS NULL OR id > $2)
              ORDER BY id LIMIT $3"
        ))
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
                .map(|row| (cursor::encode("comments", None, row.id), row))
                .collect(),
            has_next_page,
            has_previous_page: after.is_some(),
        })
    }

    /// Replies to a comment, oldest first.
    pub async fn comment_replies(&self, comment_id: Uuid) -> Result<Vec<CommentRow>, AppError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {COMMENT_COLUMNS} FROM task_comments WHERE parent_comment_id = $1 ORDER BY id"
        ))
        .bind(comment_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Previous bodies of a comment: for its author or `comment:moderate`
    /// holders; empty for everyone else.
    pub async fn comment_revisions(
        &self,
        viewer: &Viewer,
        comment: &CommentRow,
    ) -> Result<Vec<CommentRevisionRow>, AppError> {
        let is_author = comment.author_id.as_deref() == Some(viewer.user_id.as_str());
        if !is_author {
            let mut connection = self.db.acquire().await?;
            let task = Self::load_task(&mut connection, comment.task_id, true, false).await?;
            let project = Self::load_project(&mut connection, task.project_id, false).await?;
            if self
                .decide(
                    &mut connection,
                    viewer,
                    &project,
                    Permission::CommentModerate,
                )
                .await?
                != Decision::Allow
            {
                return Ok(Vec::new());
            }
        }
        Ok(sqlx::query_as(
            "SELECT body, edited_by, edited_at FROM task_comment_revisions
              WHERE comment_id = $1 ORDER BY edited_at, id",
        )
        .bind(comment.id)
        .fetch_all(self.db)
        .await?)
    }

    /// Reactions of a comment grouped by emoji, in order of first use.
    pub async fn comment_reactions(
        &self,
        comment_id: Uuid,
        viewer_id: &str,
    ) -> Result<Vec<ReactionGroupRow>, AppError> {
        Ok(sqlx::query_as(
            "SELECT emoji, count(*) AS count, bool_or(user_id = $2) AS viewer_reacted,
                    (array_agg(user_id ORDER BY created_at))[1:$3::int] AS user_ids
               FROM task_comment_reactions WHERE comment_id = $1
              GROUP BY emoji ORDER BY min(created_at)",
        )
        .bind(comment_id)
        .bind(viewer_id)
        .bind(REACTION_USERS)
        .fetch_all(self.db)
        .await?)
    }

    /// Comments and activity merged in time order (UUID v7 ids sort by
    /// creation time). Forward with `first`/`after`, backward with
    /// `last`/`before` (the detail page opens at the newest entries).
    pub async fn task_timeline(
        &self,
        task_id: Uuid,
        first: Option<i32>,
        after: Option<&str>,
        last: Option<i32>,
        before: Option<&str>,
    ) -> Result<Page<TimelineItem>, AppError> {
        let backward = last.is_some() || before.is_some();
        let limit = cursor::page_size(if backward { last } else { first })?;
        let after = after.map(|c| cursor::decode("timeline", c)).transpose()?;
        let before = before.map(|c| cursor::decode("timeline", c)).transpose()?;
        let (comparison, direction) = if backward {
            ("<", "DESC")
        } else {
            (">", "ASC")
        };
        let bound = if backward {
            before.as_ref().map(|c| c.id)
        } else {
            after.as_ref().map(|c| c.id)
        };
        let entries: Vec<(Uuid, bool)> = sqlx::query_as(&format!(
            "SELECT id, is_comment FROM (
                 SELECT id, true AS is_comment FROM task_comments
                  WHERE task_id = $1 AND parent_comment_id IS NULL
                 UNION ALL
                 SELECT id, false FROM task_activity WHERE task_id = $1) entries
              WHERE $2::uuid IS NULL OR id {comparison} $2
              ORDER BY id {direction} LIMIT $3"
        ))
        .bind(task_id)
        .bind(bound)
        .bind((limit + 1) as i64)
        .fetch_all(self.db)
        .await?;
        let has_more = entries.len() > limit;
        let mut entries: Vec<(Uuid, bool)> = entries.into_iter().take(limit).collect();
        if backward {
            entries.reverse();
        }
        let comment_ids: Vec<Uuid> = entries.iter().filter(|e| e.1).map(|e| e.0).collect();
        let activity_ids: Vec<Uuid> = entries.iter().filter(|e| !e.1).map(|e| e.0).collect();
        let comments: Vec<CommentRow> = sqlx::query_as(&format!(
            "SELECT {COMMENT_COLUMNS} FROM task_comments WHERE id = ANY($1)"
        ))
        .bind(&comment_ids)
        .fetch_all(self.db)
        .await?;
        let activity: Vec<ActivityRow> = sqlx::query_as(
            "SELECT id, task_id, batch_id, actor_id, kind, field, old_value, new_value, created_at
               FROM task_activity WHERE id = ANY($1)",
        )
        .bind(&activity_ids)
        .fetch_all(self.db)
        .await?;
        let mut items: Vec<TimelineItem> = comments
            .into_iter()
            .map(TimelineItem::Comment)
            .chain(activity.into_iter().map(TimelineItem::Activity))
            .collect();
        items.sort_by_key(TimelineItem::id);
        Ok(Page {
            items: items
                .into_iter()
                .map(|item| (cursor::encode("timeline", None, item.id()), item))
                .collect(),
            has_next_page: if backward { before.is_some() } else { has_more },
            has_previous_page: if backward { has_more } else { after.is_some() },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_bodies_are_trimmed_and_bounded() {
        assert_eq!(validate_body("  hi ").unwrap(), "hi");
        assert_eq!(validate_body("   ").unwrap_err().code(), "INVALID_COMMENT");
        assert_eq!(
            validate_body(&"x".repeat(100_001)).unwrap_err().code(),
            "INVALID_COMMENT"
        );
    }
}
