//! GraphQL schema of the Lokkstep API.
//!
//! For now it only exposes a `health` query so the web app can check the full
//! chain (browser -> API -> database/Redis) through GraphQL. Real modules
//! (accounts, projects, domains...) add their own query/mutation objects here.
//!
//! The schema's SDL is committed as `services/api/schema.graphql` for the web
//! app's codegen. After changing any type here, regenerate it with
//! `cargo run -p lokkstep-api --bin export-schema`; a test fails until you do.

use async_graphql::{
    Context, EmptyMutation, EmptySubscription, Object, Schema, SchemaBuilder, SimpleObject,
};
use async_graphql_axum::GraphQL;
use axum::{Router, response::Html, routing::get};

use crate::state::AppState;

/// The concrete schema type used by the router.
pub type LokkstepSchema = Schema<QueryRoot, EmptyMutation, EmptySubscription>;

/// Root of every GraphQL query, published as `Query` in the schema.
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

#[Object(name = "Query")]
impl QueryRoot {
    /// Reports whether the API and its dependencies are healthy.
    async fn health(&self, ctx: &Context<'_>) -> Health {
        let state = ctx.data_unchecked::<AppState>();
        let (database, redis) = tokio::join!(state.check_database(), state.check_redis());
        Health {
            status: "ok".to_string(),
            database: database.describe(),
            redis: redis.describe(),
        }
    }
}

/// Schema builder with every type registered but no runtime data attached.
fn schema_builder() -> SchemaBuilder<QueryRoot, EmptyMutation, EmptySubscription> {
    Schema::build(QueryRoot, EmptyMutation, EmptySubscription)
}

/// Builds the schema and stores the shared state in it so resolvers can reach
/// the database through `ctx.data::<AppState>()`.
pub fn build_schema(state: AppState) -> LokkstepSchema {
    schema_builder().data(state).finish()
}

/// The schema in GraphQL SDL form, exactly as written to `schema.graphql`.
pub fn schema_sdl() -> String {
    schema_builder().finish().sdl()
}

/// Routes: `POST /graphql` executes queries, `GET /graphql` shows GraphiQL,
/// an in-browser playground to try queries during development.
pub fn router(schema: LokkstepSchema) -> Router<AppState> {
    Router::new().route("/graphql", get(graphiql).post_service(GraphQL::new(schema)))
}

async fn graphiql() -> Html<String> {
    Html(
        async_graphql::http::GraphiQLSource::build()
            .endpoint("/graphql")
            .finish(),
    )
}
