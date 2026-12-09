//! Root `Mutation` type. Each mutation writes its domain event in the same
//! transaction (see [`crate::workspaces`]).

use async_graphql::{Context, ID, Object, ResultExt};

use super::{
    app_state, current_viewer,
    types::{Workspace, WorkspaceMember},
    workspace_service,
};
use crate::{AppError, permissions::WorkspaceRole, workspaces::parse_workspace_id};

/// Workspace mutations; merged into the published `Mutation` type (see
/// [`super::Mutation`]).
pub struct MutationRoot;

#[Object(name = "CoreMutation")]
impl MutationRoot {
    /// Creates a workspace owned by the viewer.
    /// Errors: UNAUTHENTICATED, INVALID_WORKSPACE_NAME.
    async fn create_workspace(
        &self,
        ctx: &Context<'_>,
        name: String,
    ) -> async_graphql::Result<Workspace> {
        async {
            let viewer = current_viewer(ctx).await?;
            let record = workspace_service(app_state(ctx))?
                .create(&viewer, &name)
                .await?;
            Ok::<_, AppError>(Workspace::from(record))
        }
        .await
        .extend()
    }

    /// Renames a workspace (owners and admins). The slug does not change.
    /// Errors: UNAUTHENTICATED, NOT_FOUND, FORBIDDEN, INVALID_WORKSPACE_NAME.
    async fn rename_workspace(
        &self,
        ctx: &Context<'_>,
        id: ID,
        name: String,
    ) -> async_graphql::Result<Workspace> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&id)?;
            let record = workspace_service(app_state(ctx))?
                .rename(&viewer, workspace_id, &name)
                .await?;
            Ok::<_, AppError>(Workspace::from(record))
        }
        .await
        .extend()
    }

    /// Changes a member's role. Owners and admins manage members; only
    /// owners grant or take away the owner role.
    /// Errors: UNAUTHENTICATED, NOT_FOUND, FORBIDDEN, LAST_OWNER.
    async fn update_member_role(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        user_id: ID,
        role: WorkspaceRole,
    ) -> async_graphql::Result<WorkspaceMember> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            let member = workspace_service(app_state(ctx))?
                .update_member_role(&viewer, workspace_id, &user_id, role)
                .await?;
            Ok::<_, AppError>(WorkspaceMember::from(member))
        }
        .await
        .extend()
    }

    /// Removes a member (owners and admins; only owners remove owners). Any
    /// member may remove themselves to leave. Returns true on success.
    /// Errors: UNAUTHENTICATED, NOT_FOUND, FORBIDDEN, LAST_OWNER.
    async fn remove_member(
        &self,
        ctx: &Context<'_>,
        workspace_id: ID,
        user_id: ID,
    ) -> async_graphql::Result<bool> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&workspace_id)?;
            workspace_service(app_state(ctx))?
                .remove_member(&viewer, workspace_id, &user_id)
                .await?;
            Ok::<_, AppError>(true)
        }
        .await
        .extend()
    }
}
