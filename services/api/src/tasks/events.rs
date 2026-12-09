//! Domain events of the tasks and projects module.
//!
//! One event per business fact, written to the `domain_events` outbox in the
//! same transaction as the change, then published after commit (see
//! [`crate::events`]). Names follow `<module>.<aggregate>.<verb>` with the
//! module written once when it equals the aggregate (`task.created`,
//! `task.comment.created`, `project.workflow_changed`).
//!
//! Payloads are camelCase JSON like the phase 1 events and always carry
//! `projectId` (and `taskId` for task events): real-time subscriptions route
//! events to the `project:{id}` and `task:{id}` audiences with them, and the
//! notification consumer reads them. They hold ids and changed values only,
//! never rendered text.

use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::events::DomainEvent;

// Project events (audience: the workspace, filtered by project visibility).
pub const PROJECT_CREATED: &str = "project.created";
pub const PROJECT_UPDATED: &str = "project.updated";
pub const PROJECT_ARCHIVED: &str = "project.archived";
pub const PROJECT_UNARCHIVED: &str = "project.unarchived";
pub const PROJECT_DELETED: &str = "project.deleted";
pub const PROJECT_RESTORED: &str = "project.restored";
pub const PROJECT_WORKFLOW_CHANGED: &str = "project.workflow_changed";
pub const PROJECT_MEMBERS_CHANGED: &str = "project.members_changed";
pub const PROJECT_LABELS_CHANGED: &str = "project.labels_changed";

// Task events (audience: `project:{projectId}` and `task:{taskId}`).
pub const TASK_CREATED: &str = "task.created";
pub const TASK_UPDATED: &str = "task.updated";
pub const TASK_ASSIGNEES_CHANGED: &str = "task.assignees_changed";
pub const TASK_LABELS_CHANGED: &str = "task.labels_changed";
pub const TASK_RELATION_ADDED: &str = "task.relation_added";
pub const TASK_RELATION_REMOVED: &str = "task.relation_removed";
pub const TASK_MOVED: &str = "task.moved";
pub const TASK_DELETED: &str = "task.deleted";
pub const TASK_RESTORED: &str = "task.restored";
pub const TASK_MENTIONED: &str = "task.mentioned";
pub const TASK_SUBSCRIPTION_CHANGED: &str = "task.subscription_changed";
pub const TASK_COMMENT_CREATED: &str = "task.comment.created";
pub const TASK_COMMENT_UPDATED: &str = "task.comment.updated";
pub const TASK_COMMENT_DELETED: &str = "task.comment.deleted";
pub const TASK_COMMENT_RESOLVED: &str = "task.comment.resolved";
pub const TASK_COMMENT_REACTION_CHANGED: &str = "task.comment.reaction_changed";
// Scheduler reminders (no subscriber stream; they feed notifications).
pub const TASK_DUE_SOON: &str = "task.due_soon";
pub const TASK_OVERDUE: &str = "task.overdue";

// Workspace-level changes of shared objects.
pub const LABEL_CHANGED: &str = "label.changed";
pub const SAVED_VIEW_CHANGED: &str = "saved_view.changed";

/// Inserts one event in the caller's transaction and returns it, ready to
/// publish once the transaction has committed.
///
/// Same table and columns as [`crate::events::record`], which takes the
/// phase 1 `EventKind` enum; module events use plain names so each module
/// owns its own list without editing a shared enum.
pub async fn record(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    kind: &'static str,
    payload: Value,
) -> Result<DomainEvent, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO domain_events (id, workspace_id, kind, payload)
         VALUES ($1, $2, $3, $4)
         RETURNING id, workspace_id, kind, payload, created_at",
    )
    .bind(Uuid::now_v7())
    .bind(workspace_id)
    .bind(kind)
    .bind(payload)
    .fetch_one(connection)
    .await
}

/// Is this a task event (routed to project and task streams)?
pub fn is_task_event(kind: &str) -> bool {
    kind.starts_with("task.") && kind != TASK_DUE_SOON && kind != TASK_OVERDUE
}

/// Is this a project event (routed to `projectEvents`)?
pub fn is_project_event(kind: &str) -> bool {
    kind.starts_with("project.")
}

/// Project id carried by an event payload.
pub fn project_id_of(event: &DomainEvent) -> Option<Uuid> {
    uuid_field(&event.payload, "projectId")
}

/// Task id carried by an event payload.
pub fn task_id_of(event: &DomainEvent) -> Option<Uuid> {
    uuid_field(&event.payload, "taskId")
}

/// Reads a UUID field of a JSON payload.
pub fn uuid_field(payload: &Value, field: &str) -> Option<Uuid> {
    payload.get(field)?.as_str()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_follow_the_convention() {
        for name in [
            PROJECT_CREATED,
            PROJECT_WORKFLOW_CHANGED,
            TASK_CREATED,
            TASK_COMMENT_REACTION_CHANGED,
            LABEL_CHANGED,
        ] {
            assert!(name.split('.').count() >= 2, "{name}");
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c == '.' || c == '_')
            );
        }
        assert!(is_task_event(TASK_COMMENT_CREATED));
        assert!(!is_task_event(TASK_DUE_SOON));
        assert!(is_project_event(PROJECT_MEMBERS_CHANGED));
    }

    #[test]
    fn ids_are_read_from_payloads() {
        let id = Uuid::now_v7();
        let payload = serde_json::json!({ "taskId": id.to_string(), "projectId": "bad" });
        assert_eq!(uuid_field(&payload, "taskId"), Some(id));
        assert_eq!(uuid_field(&payload, "projectId"), None);
        assert_eq!(uuid_field(&payload, "missing"), None);
    }
}
