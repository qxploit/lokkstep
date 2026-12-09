//! Domain events of the access module and the after-commit work of every
//! access change.
//!
//! Each write collects a [`ChangeSet`] while its transaction runs:
//! - the `authz.*` events, inserted into the `domain_events` outbox in the
//!   same transaction (one per business fact). Their payload carries
//!   `affectedUserIds` (whose access changed) or `workspaceWide: true`, which
//!   drives cache invalidation on every instance and the `myAccessChanged`
//!   subscription;
//! - which cache epochs must move. [`ChangeSet::bump_epochs`] moves them
//!   inside the transaction, so they commit with the change;
//! - after commit, [`ChangeSet::publish`] drops this instance's cache entries
//!   and publishes the events (other instances drop theirs when the events
//!   reach them through Redis).

use std::collections::BTreeSet;

use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{RbacAuthorizer, model::PrincipalRef};
use crate::{
    AppError,
    events::{DomainEvent, EventBroker},
};

/// Event type names, `authz.<aggregate>.<past tense verb>`.
pub mod kinds {
    pub const ROLE_CREATED: &str = "authz.role.created";
    pub const ROLE_UPDATED: &str = "authz.role.updated";
    pub const ROLE_DELETED: &str = "authz.role.deleted";
    pub const ASSIGNMENT_GRANTED: &str = "authz.assignment.granted";
    pub const ASSIGNMENT_UPDATED: &str = "authz.assignment.updated";
    pub const ASSIGNMENT_REVOKED: &str = "authz.assignment.revoked";
    pub const ASSIGNMENT_EXPIRED: &str = "authz.assignment.expired";
    pub const GROUP_CREATED: &str = "authz.group.created";
    pub const GROUP_UPDATED: &str = "authz.group.updated";
    pub const GROUP_DELETED: &str = "authz.group.deleted";
    pub const GROUP_MEMBERS_ADDED: &str = "authz.group.members_added";
    pub const GROUP_MEMBERS_REMOVED: &str = "authz.group.members_removed";
    pub const GROUP_LEAD_CHANGED: &str = "authz.group.lead_changed";
    pub const DEPARTMENT_CREATED: &str = "authz.department.created";
    pub const DEPARTMENT_UPDATED: &str = "authz.department.updated";
    pub const DEPARTMENT_DELETED: &str = "authz.department.deleted";
    pub const POSITION_CREATED: &str = "authz.position.created";
    pub const POSITION_UPDATED: &str = "authz.position.updated";
    pub const POSITION_DELETED: &str = "authz.position.deleted";
    /// A holding was recorded with a future start; `holder_started` follows
    /// at that moment.
    pub const POSITION_HOLDER_SCHEDULED: &str = "authz.position.holder_scheduled";
    pub const POSITION_HOLDER_STARTED: &str = "authz.position.holder_started";
    /// A holding got a future end date; `holder_ended` follows then.
    pub const POSITION_HOLDER_END_SCHEDULED: &str = "authz.position.holder_end_scheduled";
    pub const POSITION_HOLDER_ENDED: &str = "authz.position.holder_ended";
}

/// Above this many affected users, an event says `workspaceWide: true`
/// instead of listing them (spec 01, section 9).
pub const FAN_OUT_CAP: usize = 5_000;

/// Whose access an event changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Affects {
    /// Nobody's (a new role without assignments, a renamed group).
    Nobody,
    /// These users'.
    Users(Vec<String>),
    /// Possibly everyone's (a role edit, more than [`FAN_OUT_CAP`] users).
    Workspace,
}

impl Affects {
    /// Users from a list, switching to [`Affects::Workspace`] above the cap.
    pub fn users(mut users: Vec<String>) -> Self {
        users.sort();
        users.dedup();
        if users.len() > FAN_OUT_CAP {
            Self::Workspace
        } else {
            Self::Users(users)
        }
    }
}

/// Events and invalidations collected by one access write.
pub struct ChangeSet {
    workspace_id: Uuid,
    events: Vec<DomainEvent>,
    /// Members whose own epoch moves (direct grants, memberships, holdings).
    touched_users: BTreeSet<String>,
    /// Whether the workspace epoch moves (changes reaching many people).
    touched_workspace: bool,
}

impl ChangeSet {
    pub fn new(workspace_id: Uuid) -> Self {
        Self {
            workspace_id,
            events: Vec::new(),
            touched_users: BTreeSet::new(),
            touched_workspace: false,
        }
    }

    /// Writes one event to the outbox in the caller's transaction. Adds
    /// `workspaceId` and the fan-out fields to `payload` (an object).
    pub async fn record(
        &mut self,
        connection: &mut PgConnection,
        kind: &'static str,
        mut payload: Value,
        affects: Affects,
    ) -> Result<(), AppError> {
        payload["workspaceId"] = json!(self.workspace_id);
        match &affects {
            Affects::Nobody => {}
            Affects::Users(users) => payload["affectedUserIds"] = json!(users),
            Affects::Workspace => payload["workspaceWide"] = json!(true),
        }
        // Same insert as `crate::events::record`, which only accepts the
        // phase 1 event kinds; access events are named by `kinds` above.
        let event: DomainEvent = sqlx::query_as(
            "INSERT INTO domain_events (id, workspace_id, kind, payload)
             VALUES ($1, $2, $3, $4)
             RETURNING id, workspace_id, kind, payload, created_at",
        )
        .bind(Uuid::now_v7())
        .bind(self.workspace_id)
        .bind(kind)
        .bind(payload)
        .fetch_one(connection)
        .await?;
        self.events.push(event);
        Ok(())
    }

    /// The access of these members changed: their epoch moves.
    pub fn touch_users<I, S>(&mut self, users: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.touched_users.extend(users.into_iter().map(Into::into));
    }

    /// The access of possibly many members changed: the workspace epoch moves.
    pub fn touch_workspace(&mut self) {
        self.touched_workspace = true;
    }

    /// Moves the epochs inside the transaction (call just before commit).
    pub async fn bump_epochs(&self, connection: &mut PgConnection) -> Result<(), AppError> {
        if self.touched_workspace {
            sqlx::query("UPDATE workspaces SET authz_epoch = authz_epoch + 1 WHERE id = $1")
                .bind(self.workspace_id)
                .execute(&mut *connection)
                .await?;
        }
        if !self.touched_users.is_empty() {
            let users: Vec<&str> = self.touched_users.iter().map(String::as_str).collect();
            sqlx::query(
                "UPDATE workspace_members SET authz_epoch = authz_epoch + 1
                  WHERE workspace_id = $1 AND user_id = ANY($2)",
            )
            .bind(self.workspace_id)
            .bind(&users)
            .execute(&mut *connection)
            .await?;
        }
        Ok(())
    }

    /// After commit: drops this instance's cache entries (when the server
    /// runs the RBAC engine) and publishes the events.
    pub async fn publish(self, engine: Option<&RbacAuthorizer>, broker: &EventBroker) {
        if let Some(engine) = engine {
            let users: Vec<String> = self.touched_users.into_iter().collect();
            engine.forget(self.workspace_id, &users, self.touched_workspace);
        }
        broker.publish(self.events).await;
    }
}

/// Members whose access follows `principal` right now: the user, the
/// members of a group, the current holders of a position, the current
/// holders of any position in a department or its sub-departments.
pub async fn users_behind(
    connection: &mut PgConnection,
    workspace_id: Uuid,
    principal: &PrincipalRef,
) -> Result<Affects, AppError> {
    let limit = (FAN_OUT_CAP + 1) as i64;
    let users: Vec<String> = match principal {
        PrincipalRef::User(id) => vec![id.clone()],
        PrincipalRef::Group(group_id) => {
            sqlx::query_scalar(
                "SELECT user_id FROM group_members WHERE workspace_id = $1 AND group_id = $2
                  ORDER BY user_id LIMIT $3",
            )
            .bind(workspace_id)
            .bind(group_id)
            .bind(limit)
            .fetch_all(&mut *connection)
            .await?
        }
        PrincipalRef::Position(position_id) => {
            sqlx::query_scalar(
                "SELECT DISTINCT user_id FROM position_holders
                  WHERE workspace_id = $1 AND position_id = $2
                    AND starts_at <= now() AND (ends_at IS NULL OR ends_at > now())
                  ORDER BY user_id LIMIT $3",
            )
            .bind(workspace_id)
            .bind(position_id)
            .bind(limit)
            .fetch_all(&mut *connection)
            .await?
        }
        PrincipalRef::Department(department_id) => {
            sqlx::query_scalar(
                "WITH RECURSIVE subtree AS (
                     SELECT id, ARRAY[id] AS path FROM departments
                      WHERE workspace_id = $1 AND id = $2
                     UNION ALL
                     SELECT d.id, subtree.path || d.id
                       FROM departments d JOIN subtree ON d.parent_id = subtree.id
                      WHERE d.deleted_at IS NULL AND NOT d.id = ANY(subtree.path)
                 )
                 SELECT DISTINCT h.user_id
                   FROM position_holders h
                   JOIN positions p ON p.id = h.position_id AND p.deleted_at IS NULL
                  WHERE p.department_id IN (SELECT id FROM subtree)
                    AND h.starts_at <= now() AND (h.ends_at IS NULL OR h.ends_at > now())
                  ORDER BY h.user_id LIMIT $3",
            )
            .bind(workspace_id)
            .bind(department_id)
            .bind(limit)
            .fetch_all(&mut *connection)
            .await?
        }
    };
    Ok(Affects::users(users))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_fan_outs_become_workspace_wide() {
        let few = Affects::users(vec!["b".into(), "a".into(), "a".into()]);
        assert_eq!(few, Affects::Users(vec!["a".into(), "b".into()]));
        let many = Affects::users((0..=FAN_OUT_CAP).map(|i| i.to_string()).collect());
        assert_eq!(many, Affects::Workspace);
    }
}
