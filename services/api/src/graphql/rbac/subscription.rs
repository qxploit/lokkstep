//! Access subscriptions over WebSocket.
//!
//! - `myAccessChanged`: the viewer's own permissions changed (a grant to
//!   them, a group they are in, a position they hold, a role edit, their
//!   workspace role); the UI refetches `myPermissions` and drops caches;
//! - `accessAdminEvents`: every `authz.*` event of a workspace, for the
//!   admin screens. The viewer's right to watch is checked again before each
//!   event: one who lost it gets an `ACCESS_REVOKED` error and the stream
//!   ends.
//!
//! Both end with UNAUTHENTICATED when the access token expires, like
//! `workspaceEvents`.

use std::time::Duration;

use async_graphql::{Context, ErrorExtensions, ID, ResultExt, SimpleObject, Subscription};
use chrono::{DateTime, Utc};
use futures_util::Stream;
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use super::types::{ScopeNode, scope_node};
use crate::{
    AppError, AppState,
    auth::{TokenError, Viewer, unix_now, verifier::CLOCK_LEEWAY_SECONDS},
    events::DomainEvent,
    graphql::{app_state, current_viewer},
    permissions::{Authorizer, Decision, Scope, require},
    rbac::{
        AccessService, ScopeKey, ScopeType,
        catalog::{
            access::{ORG_VIEW, ROLES_VIEW},
            workspace::WORKSPACE_VIEW,
        },
    },
    workspaces::parse_workspace_id,
};

/// The viewer's permissions changed in a workspace.
#[derive(SimpleObject)]
pub struct AccessChangedEvent {
    pub workspace_id: ID,
    /// Scopes whose permissions changed for the viewer; empty = re-fetch
    /// everything.
    pub scopes: Vec<ScopeNode>,
    pub occurred_at: DateTime<Utc>,
}

/// An access change, for admin screens.
#[derive(SimpleObject)]
pub struct AccessAdminEvent {
    /// The `authz.*` event type.
    #[graphql(name = "type")]
    pub event_type: String,
    pub workspace_id: ID,
    pub role_id: Option<ID>,
    pub assignment_id: Option<ID>,
    pub group_id: Option<ID>,
    pub department_id: Option<ID>,
    pub position_id: Option<ID>,
    pub occurred_at: DateTime<Utc>,
}

fn payload_id(payload: &Value, field: &str) -> Option<ID> {
    payload[field].as_str().map(|id| ID(id.to_string()))
}

/// Does this event change `user_id`'s access in the workspace?
fn concerns(event: &DomainEvent, user_id: &str) -> bool {
    let payload = &event.payload;
    if event.kind.starts_with("authz.") {
        payload["workspaceWide"].as_bool() == Some(true)
            || payload["affectedUserIds"]
                .as_array()
                .is_some_and(|users| users.iter().any(|u| u.as_str() == Some(user_id)))
    } else {
        // Phase 1: a change of the viewer's workspace role, or their removal.
        matches!(
            event.kind.as_str(),
            "member.role_updated" | "member.removed"
        ) && payload["userId"].as_str() == Some(user_id)
    }
}

/// The scope named in an event payload (`scope: {type, id, resourceType}`).
fn event_scope(payload: &Value) -> Option<(ScopeKey, Option<String>)> {
    let scope = &payload["scope"];
    let scope_type: ScopeType = serde_json::from_value(scope["type"].clone()).ok()?;
    let id = Uuid::parse_str(scope["id"].as_str()?).ok()?;
    Some((
        ScopeKey::new(scope_type, id),
        scope["resourceType"].as_str().map(str::to_string),
    ))
}

/// Seconds until the viewer's token expires (plus the clock leeway).
fn seconds_left(viewer: &Viewer) -> u64 {
    viewer
        .token_expires_at
        .saturating_sub(unix_now())
        .saturating_add(CLOCK_LEEWAY_SECONDS)
}

async fn may_watch_admin(
    authorizer: &dyn Authorizer,
    viewer: &Viewer,
    workspace_id: Uuid,
) -> Result<bool, AppError> {
    let scope = Scope::Workspace(workspace_id);
    Ok(
        authorizer.check(viewer, ROLES_VIEW, scope).await? == Decision::Allow
            || authorizer.check(viewer, ORG_VIEW, scope).await? == Decision::Allow,
    )
}

/// Access subscriptions, merged into the root `Subscription`.
#[derive(Default)]
pub struct RbacSubscription;

#[Subscription]
impl RbacSubscription {
    /// The viewer's own permissions changed in the workspace (members
    /// only). Ends right after the viewer is removed from the workspace.
    async fn my_access_changed(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<AccessChangedEvent>> + use<>>
    {
        let state: AppState = app_state(ctx).clone();
        let (viewer, workspace_id) = async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            require(
                state.authorizer.as_ref(),
                &viewer,
                WORKSPACE_VIEW,
                Scope::Workspace(workspace_id),
            )
            .await?;
            Ok::<_, AppError>((viewer, workspace_id))
        }
        .await
        .extend()?;
        let mut receiver = state.events.subscribe();
        let seconds_left = seconds_left(&viewer);

        Ok(async_stream::stream! {
            let token_expiry = tokio::time::sleep(Duration::from_secs(seconds_left));
            tokio::pin!(token_expiry);
            loop {
                tokio::select! {
                    () = &mut token_expiry => {
                        yield Err(AppError::Unauthenticated(TokenError::Expired.to_string()).extend());
                        break;
                    }
                    received = receiver.recv() => match received {
                        Ok(event) => {
                            if event.workspace_id != Some(workspace_id) || !concerns(&event, &viewer.user_id) {
                                continue;
                            }
                            let mut scopes = Vec::new();
                            if let (Some((key, resource_type)), Ok(service)) =
                                (event_scope(&event.payload), AccessService::from_state(&state))
                            {
                                match scope_node(&service, key, resource_type.as_deref(), None).await {
                                    Ok(node) => scopes.push(node),
                                    Err(error) => tracing::warn!(%error, "could not describe an access event scope"),
                                }
                            }
                            yield Ok(AccessChangedEvent {
                                workspace_id: ID(workspace_id.to_string()),
                                scopes,
                                occurred_at: event.created_at,
                            });
                            if event.kind == "member.removed" {
                                break; // no access left to watch
                            }
                        }
                        Err(RecvError::Lagged(missed)) => {
                            tracing::warn!(missed, "an access subscriber missed events, asking for a full refetch");
                            yield Ok(AccessChangedEvent {
                                workspace_id: ID(workspace_id.to_string()),
                                scopes: Vec::new(),
                                occurred_at: Utc::now(),
                            });
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        })
    }

    /// Every access change of the workspace, for admin screens. Needs
    /// `roles:view` or `org:view`, re-checked before each event.
    async fn access_admin_events(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<AccessAdminEvent>> + use<>>
    {
        let state: AppState = app_state(ctx).clone();
        let (viewer, workspace_id) = async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let authorizer = state.authorizer.as_ref();
            require(
                authorizer,
                &viewer,
                WORKSPACE_VIEW,
                Scope::Workspace(workspace_id),
            )
            .await?;
            if !may_watch_admin(authorizer, &viewer, workspace_id).await? {
                return Err(AppError::Forbidden(
                    "You need the `roles:view` or `org:view` permission in this workspace.".into(),
                ));
            }
            Ok::<_, AppError>((viewer, workspace_id))
        }
        .await
        .extend()?;
        let mut receiver = state.events.subscribe();
        let seconds_left = seconds_left(&viewer);

        Ok(async_stream::stream! {
            let token_expiry = tokio::time::sleep(Duration::from_secs(seconds_left));
            tokio::pin!(token_expiry);
            loop {
                tokio::select! {
                    () = &mut token_expiry => {
                        yield Err(AppError::Unauthenticated(TokenError::Expired.to_string()).extend());
                        break;
                    }
                    received = receiver.recv() => match received {
                        Ok(event) => {
                            if event.workspace_id != Some(workspace_id) || !event.kind.starts_with("authz.") {
                                continue;
                            }
                            match may_watch_admin(state.authorizer.as_ref(), &viewer, workspace_id).await {
                                Ok(true) => {}
                                Ok(false) => {
                                    yield Err(AppError::Forbidden("Your access to these events was revoked.".into())
                                        .extend()
                                        .extend_with(|_, ext| ext.set("code", "ACCESS_REVOKED")));
                                    break;
                                }
                                Err(error) => {
                                    yield Err(error.extend());
                                    break;
                                }
                            }
                            let payload = &event.payload;
                            yield Ok(AccessAdminEvent {
                                event_type: event.kind.clone(),
                                workspace_id: ID(workspace_id.to_string()),
                                role_id: payload_id(payload, "roleId"),
                                assignment_id: payload_id(payload, "assignmentId"),
                                group_id: payload_id(payload, "groupId"),
                                department_id: payload_id(payload, "departmentId"),
                                position_id: payload_id(payload, "positionId"),
                                occurred_at: event.created_at,
                            });
                        }
                        Err(RecvError::Lagged(missed)) => {
                            tracing::warn!(missed, "an access admin subscriber missed events");
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn events_concern_the_listed_users_or_everyone() {
        let listed = event(
            "authz.assignment.granted",
            json!({ "affectedUserIds": ["u1"] }),
        );
        assert!(concerns(&listed, "u1"));
        assert!(!concerns(&listed, "u2"));
        let everyone = event("authz.role.updated", json!({ "workspaceWide": true }));
        assert!(concerns(&everyone, "u2"));
        let nobody = event("authz.role.created", json!({}));
        assert!(!concerns(&nobody, "u1"));
        let demoted = event("member.role_updated", json!({ "userId": "u1" }));
        assert!(concerns(&demoted, "u1"));
        assert!(!concerns(
            &event("workspace.renamed", json!({ "userId": "u1" })),
            "u1"
        ));
    }

    #[test]
    fn event_scopes_are_parsed_from_the_payload() {
        let id = Uuid::now_v7();
        let payload = json!({ "scope": { "type": "team", "id": id, "resourceType": null } });
        assert_eq!(
            event_scope(&payload),
            Some((ScopeKey::new(ScopeType::Team, id), None))
        );
        assert_eq!(event_scope(&json!({})), None);
    }
}
