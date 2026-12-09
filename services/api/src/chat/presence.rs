//! Presence: who is online, away, in do-not-disturb or offline.
//!
//! Two parts:
//! - **Live sessions**, ephemeral, in Redis: `lokkstep:presence:{ws}:{user}`
//!   is a hash of `s:{session id}` -> last heartbeat (Unix ms), plus
//!   `active_at` -> last reported user activity. The hash expires 60 s after
//!   the last heartbeat, so a crashed instance cannot leave people online
//!   forever. A session is an open `chatInboxEvents` subscription, which
//!   beats every 25 s while it lives (see the GraphQL subscription).
//!   Without Redis the same data lives in this process
//!   ([`PresenceRegistry`]), which is right for a single instance.
//! - **Manual status**, persisted in `user_statuses` (away, do not disturb
//!   until a time, custom emoji and text).
//!
//! [`presence_status`] combines both into the status everyone sees.

use std::{collections::HashMap, sync::Mutex, time::Duration};

use chrono::{DateTime, Utc};
use redis::aio::ConnectionManager;
use uuid::Uuid;

use serde_json::json;

use super::{
    ChatService, events,
    model::{ManualStatus, PresenceStatus, USER_COLUMNS, UserStatusRow, UserSummary},
    permissions::ChatPermission,
    rules::normalize_emoji,
};
use crate::{AppError, auth::Viewer};

/// A session without a heartbeat for this long is gone.
pub const SESSION_TTL: Duration = Duration::from_secs(60);
/// How often a live session beats.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(25);
/// Someone with no reported activity for this long is away.
pub const ACTIVE_WINDOW: Duration = Duration::from_secs(10 * 60);

const REDIS_PREFIX: &str = "lokkstep:presence:";
const ACTIVE_FIELD: &str = "active_at";

/// Live part of one person's presence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveState {
    /// At least one session beat within [`SESSION_TTL`].
    pub has_session: bool,
    /// Last reported activity (Unix ms), if any.
    pub last_active_ms: Option<i64>,
}

/// The status shown for someone: offline without a live session; otherwise
/// a manual "away" wins, then an unexpired "do not disturb", then online
/// when they were active in the last 10 minutes, else away.
pub fn presence_status(
    live: LiveState,
    manual: ManualStatus,
    dnd_until: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> PresenceStatus {
    if !live.has_session {
        return PresenceStatus::Offline;
    }
    match manual {
        ManualStatus::Away => return PresenceStatus::Away,
        ManualStatus::Dnd if dnd_until.is_none_or(|until| until > now) => {
            return PresenceStatus::Dnd;
        }
        _ => {}
    }
    let active_cutoff = now.timestamp_millis() - ACTIVE_WINDOW.as_millis() as i64;
    match live.last_active_ms {
        Some(active) if active >= active_cutoff => PresenceStatus::Online,
        _ => PresenceStatus::Away,
    }
}

/// One person's sessions in the in-process fallback.
#[derive(Debug, Default)]
struct LocalPresence {
    /// session id -> last heartbeat (Unix ms)
    sessions: HashMap<String, i64>,
    last_active_ms: Option<i64>,
}

/// Session registry: Redis when available, this process otherwise.
#[derive(Default)]
pub struct PresenceRegistry {
    local: Mutex<HashMap<(Uuid, String), LocalPresence>>,
}

fn redis_key(workspace_id: Uuid, user_id: &str) -> String {
    format!("{REDIS_PREFIX}{workspace_id}:{user_id}")
}

/// Reads one Redis presence hash into a [`LiveState`].
fn live_from_fields(fields: &HashMap<String, i64>, now_ms: i64) -> LiveState {
    let cutoff = now_ms - SESSION_TTL.as_millis() as i64;
    LiveState {
        has_session: fields
            .iter()
            .any(|(field, beat)| field.starts_with("s:") && *beat >= cutoff),
        last_active_ms: fields.get(ACTIVE_FIELD).copied(),
    }
}

impl PresenceRegistry {
    /// Records a heartbeat of `session_id`. `starting` marks a new session,
    /// which also counts as activity.
    pub async fn heartbeat(
        &self,
        redis: Option<&ConnectionManager>,
        workspace_id: Uuid,
        user_id: &str,
        session_id: &str,
        starting: bool,
        now_ms: i64,
    ) -> Result<(), AppError> {
        if let Some(redis) = redis {
            let key = redis_key(workspace_id, user_id);
            let mut pipe = redis::pipe();
            pipe.hset(&key, format!("s:{session_id}"), now_ms);
            if starting {
                pipe.hset(&key, ACTIVE_FIELD, now_ms);
            }
            pipe.pexpire(&key, SESSION_TTL.as_millis() as i64);
            let mut connection = redis.clone();
            let _: () = pipe.query_async(&mut connection).await?;
            return Ok(());
        }
        let mut local = self.local.lock().unwrap_or_else(|p| p.into_inner());
        let entry = local
            .entry((workspace_id, user_id.to_string()))
            .or_default();
        entry.sessions.insert(session_id.to_string(), now_ms);
        if starting {
            entry.last_active_ms = Some(now_ms);
        }
        Ok(())
    }

    /// Removes a session (its subscription ended).
    pub async fn end_session(
        &self,
        redis: Option<&ConnectionManager>,
        workspace_id: Uuid,
        user_id: &str,
        session_id: &str,
    ) -> Result<(), AppError> {
        if let Some(redis) = redis {
            let mut connection = redis.clone();
            let _: () = redis::cmd("HDEL")
                .arg(redis_key(workspace_id, user_id))
                .arg(format!("s:{session_id}"))
                .query_async(&mut connection)
                .await?;
            return Ok(());
        }
        let mut local = self.local.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = local.get_mut(&(workspace_id, user_id.to_string())) {
            entry.sessions.remove(session_id);
        }
        Ok(())
    }

    /// Records user activity (focus, typing) reported by the client.
    pub async fn mark_active(
        &self,
        redis: Option<&ConnectionManager>,
        workspace_id: Uuid,
        user_id: &str,
        now_ms: i64,
    ) -> Result<(), AppError> {
        if let Some(redis) = redis {
            let mut connection = redis.clone();
            let _: () = redis::cmd("HSET")
                .arg(redis_key(workspace_id, user_id))
                .arg(ACTIVE_FIELD)
                .arg(now_ms)
                .query_async(&mut connection)
                .await?;
            return Ok(());
        }
        let mut local = self.local.lock().unwrap_or_else(|p| p.into_inner());
        local
            .entry((workspace_id, user_id.to_string()))
            .or_default()
            .last_active_ms = Some(now_ms);
        Ok(())
    }

    /// Live state of each listed user. Fails only when Redis is configured
    /// and does not answer (callers then treat presence as unknown).
    pub async fn live_states(
        &self,
        redis: Option<&ConnectionManager>,
        workspace_id: Uuid,
        user_ids: &[String],
        now_ms: i64,
    ) -> Result<HashMap<String, LiveState>, AppError> {
        if let Some(redis) = redis {
            let mut pipe = redis::pipe();
            for user_id in user_ids {
                pipe.hgetall(redis_key(workspace_id, user_id));
            }
            let mut connection = redis.clone();
            let hashes: Vec<HashMap<String, i64>> = pipe.query_async(&mut connection).await?;
            return Ok(user_ids
                .iter()
                .cloned()
                .zip(hashes.iter().map(|fields| live_from_fields(fields, now_ms)))
                .collect());
        }
        let local = self.local.lock().unwrap_or_else(|p| p.into_inner());
        let cutoff = now_ms - SESSION_TTL.as_millis() as i64;
        Ok(user_ids
            .iter()
            .map(|user_id| {
                let state = local
                    .get(&(workspace_id, user_id.clone()))
                    .map(|entry| LiveState {
                        has_session: entry.sessions.values().any(|beat| *beat >= cutoff),
                        last_active_ms: entry.last_active_ms,
                    })
                    .unwrap_or_default();
                (user_id.clone(), state)
            })
            .collect())
    }
}

/// Someone's presence as shown to others.
#[derive(Debug, Clone, PartialEq)]
pub struct PresenceView {
    pub user: UserSummary,
    pub status: PresenceStatus,
    pub manual_status: ManualStatus,
    pub dnd_until: Option<DateTime<Utc>>,
    pub status_emoji: Option<String>,
    pub status_text: Option<String>,
    pub last_active_at: Option<DateTime<Utc>>,
}

/// Most users per presence query or subscription.
pub const MAX_PRESENCE_USERS: usize = 500;

impl ChatService<'_> {
    /// Presence of workspace members (at most 500 ids; unknown ids and
    /// non-members are skipped). Every member sees everyone's presence.
    pub async fn presence(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        user_ids: &[String],
    ) -> Result<Vec<PresenceView>, AppError> {
        self.require(viewer, workspace_id, ChatPermission::ChannelsView)
            .await?;
        if user_ids.len() > MAX_PRESENCE_USERS {
            return Err(AppError::Validation {
                code: "TOO_MANY_ITEMS",
                message: "Ask for at most 500 people at a time.".into(),
            });
        }
        let users: Vec<UserSummary> = sqlx::query_as(&format!(
            "SELECT {USER_COLUMNS} FROM users u
               JOIN workspace_members wm ON wm.user_id = u.id AND wm.workspace_id = $1
              WHERE u.id = ANY($2)"
        ))
        .bind(workspace_id)
        .bind(user_ids)
        .fetch_all(self.db)
        .await?;
        let ids: Vec<String> = users.iter().map(|u| u.id.clone()).collect();
        let statuses: Vec<UserStatusRow> = sqlx::query_as(
            "SELECT user_id, manual_status, dnd_until, status_emoji, status_text, status_expires_at
               FROM user_statuses WHERE workspace_id = $1 AND user_id = ANY($2)",
        )
        .bind(workspace_id)
        .bind(&ids)
        .fetch_all(self.db)
        .await?;
        let now = Utc::now();
        let live = self
            .runtime
            .presence
            .live_states(self.redis, workspace_id, &ids, now.timestamp_millis())
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "presence store unavailable: everyone shows offline");
                HashMap::new()
            });
        Ok(users
            .into_iter()
            .map(|user| {
                let status = statuses.iter().find(|s| s.user_id == user.id);
                let live = live.get(&user.id).copied().unwrap_or_default();
                presence_view(user, status, live, now)
            })
            .collect())
    }

    /// One person's presence (the viewer's, after a change).
    async fn own_presence(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
    ) -> Result<PresenceView, AppError> {
        self.presence(viewer, workspace_id, std::slice::from_ref(&viewer.user_id))
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| AppError::NotFound("Workspace not found.".into()))
    }

    /// Tells presence subscribers that someone's presence may have changed.
    pub async fn publish_presence(&self, workspace_id: Uuid, user_id: &str) {
        self.publish(vec![events::ephemeral(
            workspace_id,
            events::PRESENCE_CHANGED,
            json!({ "userId": user_id }),
        )])
        .await;
    }

    /// Sets the viewer's manual status (`dnd_until` only applies to DND).
    pub async fn set_manual_status(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        status: ManualStatus,
        dnd_until: Option<DateTime<Utc>>,
    ) -> Result<PresenceView, AppError> {
        self.require(viewer, workspace_id, ChatPermission::ChannelsView)
            .await?;
        let dnd_until = if status == ManualStatus::Dnd {
            dnd_until
        } else {
            None
        };
        sqlx::query(
            "INSERT INTO user_statuses (workspace_id, user_id, manual_status, dnd_until)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (workspace_id, user_id) DO UPDATE
                SET manual_status = EXCLUDED.manual_status, dnd_until = EXCLUDED.dnd_until,
                    updated_at = now()",
        )
        .bind(workspace_id)
        .bind(&viewer.user_id)
        .bind(status)
        .bind(dnd_until)
        .execute(self.db)
        .await?;
        self.publish_presence(workspace_id, &viewer.user_id).await;
        self.own_presence(viewer, workspace_id).await
    }

    /// Sets (or clears, with both `None`) the viewer's custom status.
    pub async fn set_custom_status(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        emoji: Option<String>,
        text: Option<String>,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<PresenceView, AppError> {
        self.require(viewer, workspace_id, ChatPermission::ChannelsView)
            .await?;
        let emoji = match emoji.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
            Some(emoji) => Some(normalize_emoji(emoji)?),
            None => None,
        };
        let text = text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        if text.as_ref().is_some_and(|t| t.chars().count() > 100) {
            return Err(AppError::BadRequest(
                "A custom status has at most 100 characters.".into(),
            ));
        }
        sqlx::query(
            "INSERT INTO user_statuses (workspace_id, user_id, status_emoji, status_text, status_expires_at)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (workspace_id, user_id) DO UPDATE
                SET status_emoji = EXCLUDED.status_emoji, status_text = EXCLUDED.status_text,
                    status_expires_at = EXCLUDED.status_expires_at, updated_at = now()",
        )
        .bind(workspace_id)
        .bind(&viewer.user_id)
        .bind(&emoji)
        .bind(&text)
        .bind(expires_at)
        .execute(self.db)
        .await?;
        self.publish_presence(workspace_id, &viewer.user_id).await;
        self.own_presence(viewer, workspace_id).await
    }

    /// Records whether the viewer is active (focus and input in the app) or
    /// idle; idle people show as away.
    pub async fn set_activity(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        active: bool,
    ) -> Result<PresenceView, AppError> {
        self.require(viewer, workspace_id, ChatPermission::ChannelsView)
            .await?;
        let now = Utc::now().timestamp_millis();
        let at = if active {
            now
        } else {
            now - ACTIVE_WINDOW.as_millis() as i64 - 1
        };
        self.runtime
            .presence
            .mark_active(self.redis, workspace_id, &viewer.user_id, at)
            .await?;
        self.publish_presence(workspace_id, &viewer.user_id).await;
        self.own_presence(viewer, workspace_id).await
    }
}

/// Combines the stored status and the live state.
fn presence_view(
    user: UserSummary,
    status: Option<&UserStatusRow>,
    live: LiveState,
    now: DateTime<Utc>,
) -> PresenceView {
    let manual = status
        .map(|s| s.manual_status)
        .unwrap_or(ManualStatus::Auto);
    let dnd_until = status.and_then(|s| s.dnd_until);
    let custom_valid = status.is_some_and(|s| s.status_expires_at.is_none_or(|at| at > now));
    PresenceView {
        status: presence_status(live, manual, dnd_until, now),
        manual_status: manual,
        dnd_until,
        status_emoji: status
            .filter(|_| custom_valid)
            .and_then(|s| s.status_emoji.clone()),
        status_text: status
            .filter(|_| custom_valid)
            .and_then(|s| s.status_text.clone()),
        last_active_at: live
            .last_active_ms
            .and_then(DateTime::<Utc>::from_timestamp_millis),
        user,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(active_minutes_ago: Option<i64>, now: DateTime<Utc>) -> LiveState {
        LiveState {
            has_session: true,
            last_active_ms: active_minutes_ago
                .map(|minutes| now.timestamp_millis() - minutes * 60_000),
        }
    }

    #[test]
    fn status_combines_sessions_activity_and_manual_status() {
        let now = Utc::now();
        assert_eq!(
            presence_status(LiveState::default(), ManualStatus::Auto, None, now),
            PresenceStatus::Offline
        );
        assert_eq!(
            presence_status(live(Some(1), now), ManualStatus::Auto, None, now),
            PresenceStatus::Online
        );
        assert_eq!(
            presence_status(live(Some(11), now), ManualStatus::Auto, None, now),
            PresenceStatus::Away,
            "idle for more than 10 minutes"
        );
        assert_eq!(
            presence_status(live(Some(1), now), ManualStatus::Away, None, now),
            PresenceStatus::Away
        );
        let later = now + chrono::Duration::minutes(30);
        assert_eq!(
            presence_status(live(Some(1), now), ManualStatus::Dnd, Some(later), now),
            PresenceStatus::Dnd
        );
        let earlier = now - chrono::Duration::minutes(1);
        assert_eq!(
            presence_status(live(Some(1), now), ManualStatus::Dnd, Some(earlier), now),
            PresenceStatus::Online,
            "expired do not disturb"
        );
    }

    #[tokio::test]
    async fn local_registry_tracks_sessions() {
        let registry = PresenceRegistry::default();
        let workspace = Uuid::now_v7();
        let now = Utc::now().timestamp_millis();
        registry
            .heartbeat(None, workspace, "ana", "s1", true, now)
            .await
            .unwrap();
        let users = vec!["ana".to_string(), "ben".to_string()];
        let states = registry
            .live_states(None, workspace, &users, now)
            .await
            .unwrap();
        assert!(states["ana"].has_session);
        assert_eq!(states["ana"].last_active_ms, Some(now));
        assert!(!states["ben"].has_session);

        // A session that stopped beating expires.
        let much_later = now + SESSION_TTL.as_millis() as i64 + 1;
        let states = registry
            .live_states(None, workspace, &users, much_later)
            .await
            .unwrap();
        assert!(!states["ana"].has_session);

        registry
            .end_session(None, workspace, "ana", "s1")
            .await
            .unwrap();
        let states = registry
            .live_states(None, workspace, &users, now)
            .await
            .unwrap();
        assert!(!states["ana"].has_session);
    }

    #[test]
    fn redis_hashes_are_read_like_local_entries() {
        let now = 1_000_000_000;
        let fields = HashMap::from([
            ("s:old".to_string(), now - 61_000),
            ("active_at".to_string(), now - 5),
        ]);
        assert_eq!(
            live_from_fields(&fields, now),
            LiveState {
                has_session: false,
                last_active_ms: Some(now - 5)
            }
        );
        let fields = HashMap::from([("s:new".to_string(), now - 1_000)]);
        assert!(live_from_fields(&fields, now).has_session);
    }
}
