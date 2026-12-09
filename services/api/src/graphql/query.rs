//! Root `Query` type.

use async_graphql::{Context, ID, Object, ResultExt, SimpleObject};

use super::{
    app_state, current_viewer,
    types::{ViewerNode, Workspace},
    workspace_service,
};
use crate::{AppError, workspaces::parse_workspace_id};

/// Workspace and viewer queries; merged with the other modules into the
/// published `Query` type (see [`super::Query`]).
pub struct QueryRoot;

/// Result of the `health` query.
#[derive(SimpleObject)]
struct Health {
    /// Always "ok" when the API answers.
    status: String,
    /// "ok", "not configured" or the database error message.
    database: String,
    /// "ok", "not configured" or the Redis error message.
    redis: String,
}

#[Object(name = "CoreQuery")]
impl QueryRoot {
    /// Reports whether the API and its dependencies are healthy. Public.
    async fn health(&self, ctx: &Context<'_>) -> Health {
        let state = app_state(ctx);
        let (database, redis) = tokio::join!(state.check_database(), state.check_redis());
        Health {
            status: "ok".to_string(),
            database: database.describe(),
            redis: redis.describe(),
        }
    }

    /// The signed-in user. Fails with UNAUTHENTICATED without a valid token.
    async fn viewer(&self, ctx: &Context<'_>) -> async_graphql::Result<ViewerNode> {
        current_viewer(ctx).await.map(ViewerNode).extend()
    }

    /// A workspace the viewer belongs to. NOT_FOUND when it does not exist
    /// or the viewer is not a member (the two are not distinguished).
    async fn workspace(&self, ctx: &Context<'_>, id: ID) -> async_graphql::Result<Workspace> {
        async {
            let viewer = current_viewer(ctx).await?;
            let workspace_id = parse_workspace_id(&id)?;
            let record = workspace_service(app_state(ctx))?
                .get(&viewer, workspace_id)
                .await?;
            Ok::<_, AppError>(Workspace::from(record))
        }
        .await
        .extend()
    }
}
