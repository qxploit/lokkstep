//! GraphQL schema of the Lokkstep API.
//!
//! For now it only exposes a `health` query so the web app can check the full
//! chain (browser -> API -> database) through GraphQL. Real modules (accounts,
//! projects, domains...) add their own query/mutation objects here.

use async_graphql::{Context, EmptyMutation, EmptySubscription, Object, Schema, SimpleObject};
use async_graphql_axum::GraphQL;
use axum::{Router, response::Html, routing::get};

use crate::AppState;

/// The concrete schema type used by the router.
pub type LokkstepSchema = Schema<QueryRoot, EmptyMutation, EmptySubscription>;

/// Root of every GraphQL query.
pub struct QueryRoot;

/// Result of the `health` query.
#[derive(SimpleObject)]
struct Health {
    /// Always "ok" when the API answers.
    status: String,
    /// "ok", "not configured" or the database error message.
    database: String,
}

#[Object]
impl QueryRoot {
    /// Reports whether the API and its database are healthy.
    async fn health(&self, ctx: &Context<'_>) -> Health {
        let state = ctx.data_unchecked::<AppState>();
        let database = match &state.db {
            None => "not configured".to_string(),
            Some(pool) => match sqlx::query("SELECT 1").execute(pool).await {
                Ok(_) => "ok".to_string(),
                Err(err) => err.to_string(),
            },
        };
        Health { status: "ok".to_string(), database }
    }
}

/// Builds the schema and stores the shared state in it so resolvers can reach
/// the database through `ctx.data::<AppState>()`.
pub fn build_schema(state: AppState) -> LokkstepSchema {
    Schema::build(QueryRoot, EmptyMutation, EmptySubscription).data(state).finish()
}

/// Routes: `POST /graphql` executes queries, `GET /graphql` shows GraphiQL,
/// an in-browser playground to try queries during development.
pub fn router(schema: LokkstepSchema) -> Router<AppState> {
    Router::new().route(
        "/graphql",
        get(graphiql).post_service(GraphQL::new(schema)),
    )
}

async fn graphiql() -> Html<String> {
    Html(async_graphql::http::GraphiQLSource::build().endpoint("/graphql").finish())
}
