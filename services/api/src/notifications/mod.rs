//! Notifications inbox, shared by every module (tasks and chat).
//!
//! # Data model
//! One `notifications` row per recipient and *group* (`group_key`, e.g.
//! `task:{id}`): later events about the same subject update the open row in
//! place, bump `event_count` ("3 new comments") and mark it unread again.
//! `notification_deliveries` remembers which domain event already reached
//! which recipient, so replaying an event creates nothing new.
//! `notification_preferences` holds per-kind switches (in-app on and email
//! off by default; `project.member_added` is off by default).
//!
//! # Consumer
//! [`consume`] turns committed domain events into notifications. It runs
//! right after the transaction that wrote the events (see
//! `TasksService::after_commit`), is idempotent by event id, never notifies
//! the actor, skips recipients who can no longer see the subject, and
//! respects preferences. Chat delivers its own notifications (mentions,
//! DMs, thread replies) through [`chat::InboxNotifier`], which writes the
//! same rows.
//!
//! # Scheduler
//! [`spawn_scheduler`] runs every 15 minutes on one instance at a time (a
//! Postgres advisory lock elects the leader): due-soon and overdue
//! reminders (deduplicated by `task_reminders_sent`) and re-surfacing of
//! snoozed notifications.
//!
//! # Real time
//! Every change of an inbox row is announced to the recipient as an
//! ephemeral `notification.changed` event (not stored in the outbox);
//! `notificationEvents` subscribers re-read the row and the unread count.

pub mod chat;

use crate::tasks::permissions::PROJECT_VIEW;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    AppError, AppState,
    auth::Viewer,
    events::{DomainEvent, EventBroker},
    permissions::{Authorizer, Permission},
    tasks::{
        TasksService,
        events::{self as task_events, uuid_field},
        viewer_for_user,
    },
};

/// Ephemeral event kind telling a recipient their inbox changed.
pub const NOTIFICATION_CHANGED: &str = "notification.changed";

/// Notification kinds produced by the tasks module.
pub const TASK_ASSIGNED: &str = "task.assigned";
pub const TASK_MENTIONED: &str = "task.mentioned";
pub const TASK_COMMENTED: &str = "task.commented";
pub const TASK_STATUS_CHANGED: &str = "task.status_changed";
pub const TASK_DUE_SOON: &str = "task.due_soon";
pub const TASK_OVERDUE: &str = "task.overdue";
pub const TASK_UNBLOCKED: &str = "task.unblocked";
pub const PROJECT_MEMBER_ADDED: &str = "project.member_added";

/// Notification kinds produced by chat (see [`chat::InboxNotifier`]).
pub const CHAT_MENTIONED: &str = "chat.mentioned";
pub const CHAT_DM: &str = "chat.dm";
pub const CHAT_THREAD_REPLY: &str = "chat.thread_reply";

/// Every kind with its in-app default, for the preferences screen.
pub const KINDS: [(&str, bool); 11] = [
    (TASK_ASSIGNED, true),
    (TASK_MENTIONED, true),
    (TASK_COMMENTED, true),
    (TASK_STATUS_CHANGED, true),
    (TASK_DUE_SOON, true),
    (TASK_OVERDUE, true),
    (TASK_UNBLOCKED, true),
    (PROJECT_MEMBER_ADDED, false),
    (CHAT_MENTIONED, true),
    (CHAT_DM, true),
    (CHAT_THREAD_REPLY, true),
];

/// How often the scheduler runs.
const SCHEDULER_PERIOD: Duration = Duration::from_secs(15 * 60);
/// Advisory lock key electing the scheduler leader ("lokkstep reminders").
const SCHEDULER_LOCK_KEY: i64 = 0x6c6b_7374_7265_6d31;

/// A row of `notifications`.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct NotificationRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub recipient_id: String,
    pub kind: String,
    pub subject_kind: String,
    pub subject_id: Uuid,
    pub actor_id: Option<String>,
    pub group_key: String,
    pub event_count: i32,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
    pub archived_at: Option<DateTime<Utc>>,
    pub snoozed_until: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "id, workspace_id, recipient_id, kind, subject_kind, subject_id, actor_id, \
     group_key, event_count, payload, created_at, updated_at, read_at, archived_at, snoozed_until";

/// One notification to deliver.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    pub recipient_id: String,
    pub kind: &'static str,
    pub subject_kind: &'static str,
    pub subject_id: Uuid,
    pub project_id: Option<Uuid>,
}

// --------------------------------------------------------------------- rules

fn user_list(payload: &Value, field: &str) -> Vec<String> {
    payload
        .get(field)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn uuid_list(payload: &Value, field: &str) -> Vec<Uuid> {
    user_list(payload, field)
        .iter()
        .filter_map(|id| id.parse().ok())
        .collect()
}

/// Who gets what for one event (spec section 9). Recipients that need the
/// database (subscribers, assignees of unblocked tasks) are resolved by
/// [`consume`]; this function only reads the payload, so it is unit tested.
///
/// Returns explicit deliveries plus a "subscribers of the task get this
/// kind" instruction (with users to leave out).
pub fn rules_for(event: &DomainEvent) -> (Vec<Delivery>, Option<(&'static str, Vec<String>)>) {
    let payload = &event.payload;
    let task_id = uuid_field(payload, "taskId");
    let project_id = uuid_field(payload, "projectId");
    let to_task = |users: Vec<String>, kind: &'static str| -> Vec<Delivery> {
        let Some(task_id) = task_id else {
            return Vec::new();
        };
        users
            .into_iter()
            .map(|recipient_id| Delivery {
                recipient_id,
                kind,
                subject_kind: "task",
                subject_id: task_id,
                project_id,
            })
            .collect()
    };
    match event.kind.as_str() {
        task_events::TASK_CREATED => (
            to_task(user_list(payload, "assigneeIds"), TASK_ASSIGNED),
            None,
        ),
        task_events::TASK_ASSIGNEES_CHANGED => (
            to_task(user_list(payload, "addedUserIds"), TASK_ASSIGNED),
            None,
        ),
        task_events::TASK_UPDATED => {
            let status_changed = payload
                .get("changes")
                .and_then(|changes| changes.get("status"))
                .is_some();
            (
                Vec::new(),
                status_changed.then(|| (TASK_STATUS_CHANGED, Vec::new())),
            )
        }
        task_events::TASK_COMMENT_CREATED => {
            let mentioned = user_list(payload, "mentionedUserIds");
            (
                to_task(mentioned.clone(), TASK_MENTIONED),
                // Mentioned users get `task.mentioned` instead.
                Some((TASK_COMMENTED, mentioned)),
            )
        }
        task_events::TASK_COMMENT_UPDATED => (
            to_task(user_list(payload, "mentionedUserIds"), TASK_MENTIONED),
            None,
        ),
        task_events::TASK_MENTIONED => {
            (to_task(user_list(payload, "userIds"), TASK_MENTIONED), None)
        }
        task_events::TASK_DUE_SOON => (
            to_task(user_list(payload, "recipientIds"), TASK_DUE_SOON),
            None,
        ),
        task_events::TASK_OVERDUE => (
            to_task(user_list(payload, "recipientIds"), TASK_OVERDUE),
            None,
        ),
        task_events::PROJECT_MEMBERS_CHANGED => {
            let Some(project_id) = project_id else {
                return (Vec::new(), None);
            };
            (
                user_list(payload, "newMemberIds")
                    .into_iter()
                    .map(|recipient_id| Delivery {
                        recipient_id,
                        kind: PROJECT_MEMBER_ADDED,
                        subject_kind: "project",
                        subject_id: project_id,
                        project_id: Some(project_id),
                    })
                    .collect(),
                None,
            )
        }
        _ => (Vec::new(), None),
    }
}

// ------------------------------------------------------------------ consumer

/// Turns committed events into notifications. Never fails the caller:
/// errors are logged (the events stay in the outbox for a later replay).
pub async fn consume(
    db: &PgPool,
    authorizer: &dyn Authorizer,
    broker: &EventBroker,
    events: &[DomainEvent],
) {
    for event in events {
        if let Err(error) = consume_one(db, authorizer, broker, event).await {
            tracing::error!(%error, event_id = %event.id, kind = %event.kind, "notification consumer failed");
        }
    }
}

async fn consume_one(
    db: &PgPool,
    authorizer: &dyn Authorizer,
    broker: &EventBroker,
    event: &DomainEvent,
) -> Result<(), AppError> {
    let Some(workspace_id) = event.workspace_id else {
        return Ok(());
    };
    let (mut deliveries, subscribers_rule) = rules_for(event);
    let mut connection = db.acquire().await?;
    if let (Some((kind, excluded)), Some(task_id)) =
        (subscribers_rule, uuid_field(&event.payload, "taskId"))
    {
        let subscribers: Vec<String> = sqlx::query_scalar(
            "SELECT user_id FROM task_subscriptions WHERE task_id = $1 AND NOT muted",
        )
        .bind(task_id)
        .fetch_all(&mut *connection)
        .await?;
        let project_id = uuid_field(&event.payload, "projectId");
        deliveries.extend(
            subscribers
                .into_iter()
                .filter(|user| !excluded.contains(user))
                .map(|recipient_id| Delivery {
                    recipient_id,
                    kind,
                    subject_kind: "task",
                    subject_id: task_id,
                    project_id,
                }),
        );
    }
    // Tasks this change unblocked: their assignees hear about it.
    if event.kind == task_events::TASK_UPDATED {
        for unblocked in uuid_list(&event.payload, "unblockedTaskIds") {
            let rows: Vec<(String, Uuid)> = sqlx::query_as(
                "SELECT a.user_id, t.project_id FROM task_assignees a JOIN tasks t ON t.id = a.task_id
                  WHERE a.task_id = $1",
            )
            .bind(unblocked)
            .fetch_all(&mut *connection)
            .await?;
            deliveries.extend(rows.into_iter().map(|(recipient_id, project_id)| Delivery {
                recipient_id,
                kind: TASK_UNBLOCKED,
                subject_kind: "task",
                subject_id: unblocked,
                project_id: Some(project_id),
            }));
        }
    }
    let actor = event.payload.get("actorId").and_then(Value::as_str);
    let service = TasksService {
        db,
        events: broker,
        authorizer,
    };
    let mut seen = std::collections::HashSet::new();
    for delivery in deliveries {
        // One notification per recipient and subject for this event; the
        // actor is never notified of their own action.
        if Some(delivery.recipient_id.as_str()) == actor
            || !seen.insert((delivery.recipient_id.clone(), delivery.subject_id))
        {
            continue;
        }
        if !wants_in_app(
            &mut connection,
            &delivery.recipient_id,
            workspace_id,
            delivery.kind,
        )
        .await?
        {
            continue;
        }
        let Some(preview) = subject_preview(&service, &mut connection, &delivery).await? else {
            continue; // the recipient cannot see the subject (any more)
        };
        if let Some(notification_id) = deliver(
            &mut connection,
            workspace_id,
            event,
            actor,
            &delivery,
            preview,
        )
        .await?
        {
            announce(
                broker,
                workspace_id,
                &delivery.recipient_id,
                notification_id,
            )
            .await;
        }
    }
    Ok(())
}

/// In-app preference of a user for a kind (defaults from [`KINDS`]).
async fn wants_in_app(
    connection: &mut PgConnection,
    user_id: &str,
    workspace_id: Uuid,
    kind: &str,
) -> Result<bool, AppError> {
    let stored: Option<bool> = sqlx::query_scalar(
        "SELECT in_app FROM notification_preferences
          WHERE user_id = $1 AND workspace_id = $2 AND kind = $3",
    )
    .bind(user_id)
    .bind(workspace_id)
    .bind(kind)
    .fetch_optional(connection)
    .await?;
    Ok(stored.unwrap_or_else(|| default_in_app(kind)))
}

/// Default in-app switch of a kind (unknown kinds: on).
pub fn default_in_app(kind: &str) -> bool {
    KINDS
        .iter()
        .find(|(name, _)| *name == kind)
        .is_none_or(|(_, default)| *default)
}

/// Small preview stored with the notification, or `None` when the
/// recipient cannot see the subject.
async fn subject_preview(
    service: &TasksService<'_>,
    connection: &mut PgConnection,
    delivery: &Delivery,
) -> Result<Option<Value>, AppError> {
    match delivery.subject_kind {
        "task" => {
            let Ok(task) =
                TasksService::load_task(connection, delivery.subject_id, false, false).await
            else {
                return Ok(None);
            };
            let project = TasksService::load_project(connection, task.project_id, false).await?;
            if !service
                .user_can_view_tasks(&delivery.recipient_id, &project)
                .await?
            {
                return Ok(None);
            }
            Ok(Some(json!({
                "identifier": task.identifier(),
                "title": task.title,
                "projectId": task.project_id,
            })))
        }
        "project" => {
            let Ok(project) =
                TasksService::load_project(connection, delivery.subject_id, false).await
            else {
                return Ok(None);
            };
            let viewer = viewer_for_user(&delivery.recipient_id);
            if service.decide(&viewer, &project, PROJECT_VIEW).await?
                != crate::permissions::Decision::Allow
            {
                return Ok(None);
            }
            Ok(Some(json!({ "key": project.key, "name": project.name })))
        }
        _ => Ok(None),
    }
}

/// Inserts or updates the recipient's open row of the group, once per
/// event. Returns the notification id, or `None` when this event was
/// already delivered to this recipient.
async fn deliver(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    event: &DomainEvent,
    actor: Option<&str>,
    delivery: &Delivery,
    preview: Value,
) -> Result<Option<Uuid>, AppError> {
    let mut tx = sqlx::Acquire::begin(&mut *connection).await?;
    let first_time = sqlx::query(
        "INSERT INTO notification_deliveries (recipient_id, source_event_id) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(&delivery.recipient_id)
    .bind(event.id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if !first_time {
        tx.rollback().await?;
        return Ok(None);
    }
    let group_key = format!("{}:{}", delivery.subject_kind, delivery.subject_id);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO notifications (workspace_id, recipient_id, kind, subject_kind, subject_id,
                                    actor_id, group_key, payload, source_event_id)
         VALUES ($1, $2, $3, $4, $5, (SELECT id FROM users WHERE id = $6), $7, $8, $9)
         ON CONFLICT (recipient_id, workspace_id, group_key) WHERE archived_at IS NULL
         DO UPDATE SET kind = EXCLUDED.kind, actor_id = EXCLUDED.actor_id,
                       payload = EXCLUDED.payload, source_event_id = EXCLUDED.source_event_id,
                       event_count = notifications.event_count + 1,
                       updated_at = now(), read_at = NULL
         RETURNING id",
    )
    .bind(workspace_id)
    .bind(&delivery.recipient_id)
    .bind(delivery.kind)
    .bind(delivery.subject_kind)
    .bind(delivery.subject_id)
    .bind(actor)
    .bind(&group_key)
    .bind(preview)
    .bind(event.id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(id))
}

/// Tells the recipient's open `notificationEvents` streams that a row
/// changed. Ephemeral: not written to the outbox.
pub async fn announce(
    broker: &EventBroker,
    workspace_id: Uuid,
    recipient_id: &str,
    notification_id: Uuid,
) {
    broker
        .publish(vec![DomainEvent {
            id: Uuid::now_v7(),
            workspace_id: Some(workspace_id),
            kind: NOTIFICATION_CHANGED.into(),
            payload: json!({ "recipientId": recipient_id, "notificationId": notification_id }),
            created_at: Utc::now(),
        }])
        .await;
}

// ----------------------------------------------------------- inbox use cases

/// Inbox use cases for one viewer.
pub struct Inbox<'a> {
    pub db: &'a PgPool,
    pub events: &'a EventBroker,
    pub authorizer: &'a dyn Authorizer,
}

impl Inbox<'_> {
    async fn require_member(&self, viewer: &Viewer, workspace_id: Uuid) -> Result<(), AppError> {
        crate::permissions::require(
            self.authorizer,
            viewer,
            Permission::WorkspaceView,
            crate::permissions::Scope::Workspace(workspace_id),
        )
        .await
    }

    /// The viewer's notifications, newest activity first. Snoozed rows are
    /// hidden until their time comes.
    // One parameter per `notifications` field argument, passed straight
    // through from the resolver.
    #[allow(clippy::too_many_arguments)]
    pub async fn list(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        include_read: bool,
        include_archived: bool,
        kinds: Option<Vec<String>>,
        first: Option<i32>,
        after: Option<&str>,
    ) -> Result<crate::tasks::Page<NotificationRow>, AppError> {
        use crate::tasks::cursor;
        self.require_member(viewer, workspace_id).await?;
        let limit = cursor::page_size(first)?;
        let after = after
            .map(|c| cursor::decode("notifications", c))
            .transpose()?;
        let mut rows: Vec<NotificationRow> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM notifications
              WHERE recipient_id = $1 AND workspace_id = $2
                AND ($3 OR read_at IS NULL)
                AND ($4 OR archived_at IS NULL)
                AND (snoozed_until IS NULL OR snoozed_until <= now())
                AND ($5::text[] IS NULL OR kind = ANY($5))
                AND ($6::timestamptz IS NULL OR (updated_at, id) < ($6, $7))
              ORDER BY updated_at DESC, id DESC LIMIT $8"
        ))
        .bind(&viewer.user_id)
        .bind(workspace_id)
        .bind(include_read)
        .bind(include_archived)
        .bind(kinds)
        .bind(
            after
                .as_ref()
                .and_then(|c| c.key.as_deref())
                .and_then(|k| DateTime::parse_from_rfc3339(k).ok())
                .map(|d| d.with_timezone(&Utc)),
        )
        .bind(after.as_ref().map(|c| c.id))
        .bind((limit + 1) as i64)
        .fetch_all(self.db)
        .await?;
        let has_next_page = rows.len() > limit;
        rows.truncate(limit);
        Ok(crate::tasks::Page {
            items: rows
                .into_iter()
                .map(|row| {
                    let key = row
                        .updated_at
                        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
                    (cursor::encode("notifications", Some(&key), row.id), row)
                })
                .collect(),
            has_next_page,
            has_previous_page: after.is_some(),
        })
    }

    /// Unread, visible (not archived, not snoozed) notifications.
    pub async fn unread_count(&self, viewer: &Viewer, workspace_id: Uuid) -> Result<i64, AppError> {
        self.require_member(viewer, workspace_id).await?;
        unread_count(self.db, &viewer.user_id, workspace_id).await
    }

    /// Loads one of the viewer's notifications.
    pub async fn get(&self, viewer: &Viewer, id: Uuid) -> Result<NotificationRow, AppError> {
        sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM notifications WHERE id = $1 AND recipient_id = $2"
        ))
        .bind(id)
        .bind(&viewer.user_id)
        .fetch_optional(self.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Notification not found.".into()))
    }

    async fn announce_all(&self, viewer: &Viewer, workspace_id: Uuid, ids: &[Uuid]) {
        for id in ids {
            announce(self.events, workspace_id, &viewer.user_id, *id).await;
        }
    }

    /// Marks notifications read (`ids`, or every unread one with `all`).
    /// Returns how many changed.
    pub async fn mark_read(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        ids: Option<Vec<Uuid>>,
        all: bool,
    ) -> Result<i64, AppError> {
        self.require_member(viewer, workspace_id).await?;
        if ids.is_none() && !all {
            return Err(AppError::BadRequest("Give ids, or all: true.".into()));
        }
        let changed: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE notifications SET read_at = now()
              WHERE recipient_id = $1 AND workspace_id = $2 AND read_at IS NULL
                AND ($3 OR id = ANY($4))
             RETURNING id",
        )
        .bind(&viewer.user_id)
        .bind(workspace_id)
        .bind(all)
        .bind(ids.unwrap_or_default())
        .fetch_all(self.db)
        .await?;
        self.announce_all(viewer, workspace_id, &changed).await;
        Ok(changed.len() as i64)
    }

    /// Marks one notification unread again.
    pub async fn mark_unread(
        &self,
        viewer: &Viewer,
        id: Uuid,
    ) -> Result<NotificationRow, AppError> {
        let row: NotificationRow = sqlx::query_as(&format!(
            "UPDATE notifications SET read_at = NULL WHERE id = $1 AND recipient_id = $2
             RETURNING {COLUMNS}"
        ))
        .bind(id)
        .bind(&viewer.user_id)
        .fetch_optional(self.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Notification not found.".into()))?;
        announce(self.events, row.workspace_id, &viewer.user_id, row.id).await;
        Ok(row)
    }

    /// Archives notifications (`ids`, or every read one with `all_read`).
    pub async fn archive(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        ids: Option<Vec<Uuid>>,
        all_read: bool,
    ) -> Result<i64, AppError> {
        self.require_member(viewer, workspace_id).await?;
        if ids.is_none() && !all_read {
            return Err(AppError::BadRequest("Give ids, or allRead: true.".into()));
        }
        let changed: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE notifications SET archived_at = now(), read_at = COALESCE(read_at, now())
              WHERE recipient_id = $1 AND workspace_id = $2 AND archived_at IS NULL
                AND (($3 AND read_at IS NOT NULL) OR id = ANY($4))
             RETURNING id",
        )
        .bind(&viewer.user_id)
        .bind(workspace_id)
        .bind(all_read)
        .bind(ids.unwrap_or_default())
        .fetch_all(self.db)
        .await?;
        self.announce_all(viewer, workspace_id, &changed).await;
        Ok(changed.len() as i64)
    }

    /// Hides a notification until `until` (which must be in the future).
    pub async fn snooze(
        &self,
        viewer: &Viewer,
        id: Uuid,
        until: DateTime<Utc>,
    ) -> Result<NotificationRow, AppError> {
        if until <= Utc::now() {
            return Err(AppError::Validation {
                code: "INVALID_SNOOZE",
                message: "Snooze until a moment in the future.".into(),
            });
        }
        let row: NotificationRow = sqlx::query_as(&format!(
            "UPDATE notifications SET snoozed_until = $3 WHERE id = $1 AND recipient_id = $2
             RETURNING {COLUMNS}"
        ))
        .bind(id)
        .bind(&viewer.user_id)
        .bind(until)
        .fetch_optional(self.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Notification not found.".into()))?;
        announce(self.events, row.workspace_id, &viewer.user_id, row.id).await;
        Ok(row)
    }

    /// Every known kind with the viewer's settings (defaults when unset).
    pub async fn preferences(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<Vec<(String, bool, bool)>, AppError> {
        self.require_member(viewer, workspace_id).await?;
        let stored: Vec<(String, bool, bool)> = sqlx::query_as(
            "SELECT kind, in_app, email FROM notification_preferences
              WHERE user_id = $1 AND workspace_id = $2",
        )
        .bind(&viewer.user_id)
        .bind(workspace_id)
        .fetch_all(self.db)
        .await?;
        let mut result: Vec<(String, bool, bool)> = KINDS
            .iter()
            .map(|(kind, in_app)| {
                stored
                    .iter()
                    .find(|(k, _, _)| k == kind)
                    .cloned()
                    .unwrap_or(((*kind).to_string(), *in_app, false))
            })
            .collect();
        // Kinds added by other modules that the user configured.
        for row in stored {
            if !result.iter().any(|(k, _, _)| *k == row.0) {
                result.push(row);
            }
        }
        Ok(result)
    }

    /// Stores one preference.
    pub async fn set_preference(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        kind: &str,
        in_app: bool,
        email: bool,
    ) -> Result<(String, bool, bool), AppError> {
        self.require_member(viewer, workspace_id).await?;
        let valid = !kind.is_empty()
            && kind.len() <= 64
            && kind
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '.' || c == '_');
        if !valid {
            return Err(AppError::BadRequest(
                "A notification kind looks like task.assigned.".into(),
            ));
        }
        sqlx::query(
            "INSERT INTO notification_preferences (user_id, workspace_id, kind, in_app, email)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (user_id, workspace_id, kind)
             DO UPDATE SET in_app = EXCLUDED.in_app, email = EXCLUDED.email",
        )
        .bind(&viewer.user_id)
        .bind(workspace_id)
        .bind(kind)
        .bind(in_app)
        .bind(email)
        .execute(self.db)
        .await?;
        Ok((kind.to_string(), in_app, email))
    }
}

/// Unread, visible notifications of a user in a workspace.
pub async fn unread_count(db: &PgPool, user_id: &str, workspace_id: Uuid) -> Result<i64, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM notifications
          WHERE recipient_id = $1 AND workspace_id = $2 AND read_at IS NULL
            AND archived_at IS NULL AND (snoozed_until IS NULL OR snoozed_until <= now())",
    )
    .bind(user_id)
    .bind(workspace_id)
    .fetch_one(db)
    .await?)
}

// ----------------------------------------------------------------- scheduler

/// Records due-soon (due tomorrow) and overdue (due date passed) reminder
/// events for open tasks, once per task, kind and due date, then hands them
/// to the consumer. Recipients: assignees, or the creator when unassigned.
/// Dates are compared in UTC until users have a stored time zone.
pub async fn run_reminders(
    db: &PgPool,
    authorizer: &dyn Authorizer,
    broker: &EventBroker,
    today: NaiveDate,
) -> Result<usize, AppError> {
    let mut tx = db.begin().await?;
    let due: Vec<(Uuid, Uuid, Uuid, NaiveDate, String)> = sqlx::query_as(
        "SELECT t.id, t.workspace_id, t.project_id, t.due_date,
                CASE WHEN t.due_date < $1 THEN 'overdue' ELSE 'due_soon' END
           FROM tasks t JOIN projects p ON p.id = t.project_id
          WHERE t.deleted_at IS NULL AND p.deleted_at IS NULL AND t.due_date IS NOT NULL
            AND t.status_category NOT IN ('completed', 'canceled')
            AND (t.due_date = $1 + 1 OR t.due_date < $1)
            AND NOT EXISTS (SELECT 1 FROM task_reminders_sent r
                             WHERE r.task_id = t.id AND r.due_date = t.due_date
                               AND r.kind = CASE WHEN t.due_date < $1 THEN 'overdue' ELSE 'due_soon' END)
          LIMIT 1000",
    )
    .bind(today)
    .fetch_all(&mut *tx)
    .await?;
    let mut events = Vec::new();
    for (task_id, workspace_id, project_id, due_date, kind) in due {
        sqlx::query(
            "INSERT INTO task_reminders_sent (task_id, kind, due_date) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
        )
        .bind(task_id)
        .bind(&kind)
        .bind(due_date)
        .execute(&mut *tx)
        .await?;
        let recipients: Vec<String> = sqlx::query_scalar(
            "SELECT user_id FROM task_assignees WHERE task_id = $1
             UNION ALL
             SELECT creator_id FROM tasks
              WHERE id = $1 AND creator_id IS NOT NULL
                AND NOT EXISTS (SELECT 1 FROM task_assignees WHERE task_id = $1)",
        )
        .bind(task_id)
        .fetch_all(&mut *tx)
        .await?;
        let event_kind = if kind == "overdue" {
            task_events::TASK_OVERDUE
        } else {
            task_events::TASK_DUE_SOON
        };
        events.push(
            task_events::record(
                &mut tx,
                workspace_id,
                event_kind,
                json!({
                    "taskId": task_id,
                    "projectId": project_id,
                    "dueDate": due_date,
                    "recipientIds": recipients,
                }),
            )
            .await?,
        );
    }
    tx.commit().await?;
    let count = events.len();
    consume(db, authorizer, broker, &events).await;
    Ok(count)
}

/// Brings snoozed notifications back (unread, on top) once their time has
/// come. Returns how many came back.
pub async fn resurface_snoozed(db: &PgPool, broker: &EventBroker) -> Result<usize, AppError> {
    let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "UPDATE notifications SET snoozed_until = NULL, read_at = NULL, updated_at = now()
          WHERE snoozed_until IS NOT NULL AND snoozed_until <= now()
         RETURNING id, workspace_id, recipient_id",
    )
    .fetch_all(db)
    .await?;
    for (id, workspace_id, recipient) in &rows {
        announce(broker, *workspace_id, recipient, *id).await;
    }
    Ok(rows.len())
}

/// One scheduler pass, on the leader only.
pub async fn scheduler_tick(state: &AppState) -> Result<(), AppError> {
    let Some(db) = &state.db else {
        return Ok(());
    };
    let mut tx = db.begin().await?;
    let leader: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(SCHEDULER_LOCK_KEY)
        .fetch_one(&mut *tx)
        .await?;
    if !leader {
        return Ok(());
    }
    let today: NaiveDate = sqlx::query_scalar("SELECT (now() AT TIME ZONE 'UTC')::date")
        .fetch_one(&mut *tx)
        .await?;
    let reminders = run_reminders(db, state.authorizer.as_ref(), &state.events, today).await?;
    let resurfaced = resurface_snoozed(db, &state.events).await?;
    // Holding the transaction until here keeps other instances out.
    tx.commit().await?;
    if reminders + resurfaced > 0 {
        tracing::info!(reminders, resurfaced, "notification scheduler pass");
    }
    Ok(())
}

/// Starts the scheduler loop in the background (no-op without a database).
pub fn spawn_scheduler(state: AppState) {
    if state.db.is_none() {
        return;
    }
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(SCHEDULER_PERIOD);
        loop {
            interval.tick().await;
            if let Err(error) = scheduler_tick(&state).await {
                tracing::warn!(%error, "notification scheduler pass failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str, payload: Value) -> DomainEvent {
        DomainEvent {
            id: Uuid::now_v7(),
            workspace_id: Some(Uuid::now_v7()),
            kind: kind.into(),
            payload,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn created_tasks_notify_their_assignees() {
        let task = Uuid::now_v7();
        let (deliveries, subscribers) = rules_for(&event(
            task_events::TASK_CREATED,
            json!({ "taskId": task, "projectId": Uuid::now_v7(), "assigneeIds": ["ana", "bob"] }),
        ));
        assert!(subscribers.is_none());
        assert_eq!(deliveries.len(), 2);
        assert!(
            deliveries
                .iter()
                .all(|d| d.kind == TASK_ASSIGNED && d.subject_id == task)
        );
    }

    #[test]
    fn status_changes_go_to_subscribers_other_updates_do_not() {
        let status = event(
            task_events::TASK_UPDATED,
            json!({ "taskId": Uuid::now_v7(), "changes": { "status": { "from": "a", "to": "b" } } }),
        );
        assert_eq!(rules_for(&status).1.map(|r| r.0), Some(TASK_STATUS_CHANGED));
        let title = event(
            task_events::TASK_UPDATED,
            json!({ "taskId": Uuid::now_v7(), "changes": { "title": { "from": "a", "to": "b" } } }),
        );
        assert!(rules_for(&title).1.is_none());
    }

    #[test]
    fn mentioned_users_get_mentioned_instead_of_commented() {
        let (deliveries, subscribers) = rules_for(&event(
            task_events::TASK_COMMENT_CREATED,
            json!({ "taskId": Uuid::now_v7(), "mentionedUserIds": ["ana"] }),
        ));
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].kind, TASK_MENTIONED);
        let (kind, excluded) = subscribers.unwrap();
        assert_eq!(kind, TASK_COMMENTED);
        assert_eq!(excluded, vec!["ana"]);
    }

    #[test]
    fn silent_events_notify_nobody() {
        for kind in [
            task_events::TASK_LABELS_CHANGED,
            task_events::TASK_MOVED,
            task_events::TASK_DELETED,
            task_events::TASK_COMMENT_REACTION_CHANGED,
        ] {
            let (deliveries, subscribers) =
                rules_for(&event(kind, json!({ "taskId": Uuid::now_v7() })));
            assert!(deliveries.is_empty() && subscribers.is_none(), "{kind}");
        }
    }

    #[test]
    fn member_added_is_off_by_default() {
        assert!(!default_in_app(PROJECT_MEMBER_ADDED));
        assert!(default_in_app(TASK_ASSIGNED));
        assert!(default_in_app("chat.mentioned"));
    }
}
