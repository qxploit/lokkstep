//! Core subscriptions, merged into the root `Subscription` (served over
//! WebSocket at `/graphql/ws`).

use std::time::Duration;

use async_graphql::{Context, ErrorExtensions, ID, ResultExt, Subscription};
use futures_util::Stream;
use tokio::sync::broadcast::error::RecvError;

use super::{app_state, current_viewer, types::WorkspaceEvent, workspace_service};
use crate::{
    AppError,
    auth::{TokenError, unix_now, verifier::CLOCK_LEEWAY_SECONDS},
    events::EventKind,
    permissions::Permission,
    workspaces::parse_workspace_id,
};

/// Core part of the root `Subscription`.
#[derive(Default)]
pub struct CoreSubscription;

#[Subscription]
impl CoreSubscription {
    /// Live events of one workspace (members only; NOT_FOUND otherwise).
    ///
    /// The stream ends with an UNAUTHENTICATED error when the access token
    /// expires (reconnect with a fresh token), and right after the event
    /// telling the viewer they were removed from the workspace.
    async fn workspace_events(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
    ) -> async_graphql::Result<impl Stream<Item = async_graphql::Result<WorkspaceEvent>> + use<>>
    {
        let state = app_state(ctx).clone();
        let (viewer, workspace_id) = async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            workspace_service(&state)?
                .require(&viewer, Permission::WorkspaceView, workspace_id)
                .await?;
            Ok::<_, AppError>((viewer, workspace_id))
        }
        .await
        .extend()?;

        let mut receiver = state.events.subscribe();
        let seconds_left = viewer
            .token_expires_at
            .saturating_sub(unix_now())
            .saturating_add(CLOCK_LEEWAY_SECONDS);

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
                            // Chat events have their own, access-checked
                            // subscriptions (private channels must not leak).
                            if event.workspace_id != Some(workspace_id)
                                || event.kind.starts_with(crate::chat::events::PREFIX)
                            {
                                continue;
                            }
                            let viewer_was_removed = event.kind == EventKind::MemberRemoved.as_str()
                                && event.payload["userId"].as_str() == Some(viewer.user_id.as_str());
                            yield Ok(WorkspaceEvent::from(&*event));
                            if viewer_was_removed {
                                break; // no longer allowed to watch this workspace
                            }
                        }
                        Err(RecvError::Lagged(missed)) => {
                            tracing::warn!(missed, "a subscriber was too slow and missed events");
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        })
    }
}
