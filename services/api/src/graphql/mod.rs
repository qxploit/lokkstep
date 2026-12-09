//! GraphQL API of Lokkstep.
//!
//! - `POST /graphql` runs queries and mutations; `GET /graphql` serves
//!   GraphiQL, an in-browser playground for development.
//! - `GET /graphql/ws` upgrades to a WebSocket for subscriptions
//!   (`graphql-transport-ws`, the protocol of the `graphql-ws` npm client,
//!   and the legacy `graphql-ws` protocol).
//!
//! Authentication: the router attaches an [`AuthSession`] to every request
//! (HTTP) or connection (WebSocket); resolvers that need a user call
//! [`current_viewer`]. Authorization goes through the app's
//! [`crate::permissions::Authorizer`] via [`WorkspaceService`].
//!
//! Errors: resolvers run their logic as `Result<_, AppError>` and convert with
//! `ResultExt::extend`, so every error carries a stable `extensions.code`
//! (UNAUTHENTICATED, FORBIDDEN, NOT_FOUND, INVALID_WORKSPACE_NAME,
//! LAST_OWNER...) and server failures never leak details. Never use `?` on an
//! `AppError` directly inside a resolver: async-graphql would convert it with
//! `Display` and skip that sanitising.
//!
//! The schema's SDL is committed as `services/api/schema.graphql` for the web
//! app's codegen. After changing any type here, regenerate it with
//! `cargo run -p lokkstep-api --bin export-schema`; a test fails until you do.

pub mod chat;
mod mutation;
mod query;
mod rbac;
mod subscription;
pub mod tasks;
mod types;

use async_graphql::{
    Context, Data, MergedObject, MergedSubscription, Schema, SchemaBuilder,
    http::{ALL_WEBSOCKET_PROTOCOLS, GraphiQLSource},
};
use async_graphql_axum::{GraphQLProtocol, GraphQLRequest, GraphQLResponse, GraphQLWebSocket};
use axum::{
    Extension, Router,
    extract::{State, WebSocketUpgrade, ws::rejection::WebSocketUpgradeRejection},
    http::{HeaderMap, Method, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
pub use mutation::MutationRoot;
pub use query::QueryRoot;
pub use subscription::SubscriptionRoot;

use crate::{
    AppError, AppState,
    auth::{AuthSession, Viewer, authenticate, credentials},
    workspaces::WorkspaceService,
};

/// The published `Query` type: every module's queries merged. Each module
/// adds its own root object here, so modules never edit each other's files.
#[derive(MergedObject)]
#[graphql(name = "Query")]
pub struct Query(
    QueryRoot,
    rbac::RbacQuery,
    tasks::TasksQuery,
    chat::ChatQuery,
);

/// The published `Mutation` type (see [`Query`]).
#[derive(MergedObject)]
#[graphql(name = "Mutation")]
pub struct Mutation(
    MutationRoot,
    rbac::RbacMutation,
    tasks::TasksMutation,
    chat::ChatMutation,
);

/// The published `Subscription` type (see [`Query`]).
#[derive(MergedSubscription)]
#[graphql(name = "Subscription")]
pub struct Subscription(
    SubscriptionRoot,
    rbac::RbacSubscription,
    tasks::TasksSubscription,
    chat::ChatSubscription,
);

/// The concrete schema type used by the router.
pub type LokkstepSchema = Schema<Query, Mutation, Subscription>;

/// Path of the WebSocket endpoint for subscriptions.
pub const WEBSOCKET_PATH: &str = "/graphql/ws";

/// Schema builder with every type registered but no runtime data attached.
fn schema_builder() -> SchemaBuilder<Query, Mutation, Subscription> {
    Schema::build(
        Query(
            QueryRoot,
            rbac::RbacQuery,
            tasks::TasksQuery,
            chat::ChatQuery,
        ),
        Mutation(
            MutationRoot,
            rbac::RbacMutation,
            tasks::TasksMutation,
            chat::ChatMutation,
        ),
        Subscription(
            SubscriptionRoot,
            rbac::RbacSubscription,
            tasks::TasksSubscription,
            chat::ChatSubscription,
        ),
    )
}

/// Builds the schema and stores the shared state in it so resolvers can reach
/// the database through [`app_state`].
pub fn build_schema(state: AppState) -> LokkstepSchema {
    schema_builder().data(state).finish()
}

/// The schema in GraphQL SDL form, exactly as written to `schema.graphql`.
pub fn schema_sdl() -> String {
    schema_builder().finish().sdl()
}

/// GraphQL routes. The schema travels as an extension so handlers can reach
/// it next to the app state.
pub fn router(schema: LokkstepSchema) -> Router<AppState> {
    Router::new()
        .route("/graphql", get(graphiql).post(graphql_http))
        .route(WEBSOCKET_PATH, get(graphql_websocket))
        .layer(Extension(schema))
}

async fn graphiql() -> Html<String> {
    Html(
        GraphiQLSource::build()
            .endpoint("/graphql")
            .subscription_endpoint(WEBSOCKET_PATH)
            .finish(),
    )
}

/// Runs one query or mutation, with the caller's credential attached.
async fn graphql_http(
    Extension(schema): Extension<LokkstepSchema>,
    method: Method,
    headers: HeaderMap,
    request: GraphQLRequest,
) -> GraphQLResponse {
    let token = credentials::from_http_request(&method, &headers);
    schema
        .execute(request.into_inner().data(AuthSession::new(token)))
        .await
        .into()
}

/// Upgrades to a GraphQL WebSocket.
///
/// The token is taken from the `connection_init` payload when the client
/// sends one (desktop/mobile), else from the session cookie or Authorization
/// header of the upgrade request (browsers).
///
/// Browsers attach cookies to WebSocket handshakes from *any* site and CORS
/// does not apply to them, so the `Origin` header is checked against
/// `CORS_ORIGINS` here; otherwise a hostile page could open a socket as the
/// signed-in user (cross-site WebSocket hijacking). Requests without an
/// Origin come from non-browser clients, which cannot be tricked that way.
async fn graphql_websocket(
    Extension(schema): Extension<LokkstepSchema>,
    State(state): State<AppState>,
    headers: HeaderMap,
    // Extracted as Results so the Origin check below runs first and a
    // hostile origin is always refused with 403, whatever else is wrong.
    protocol: Result<GraphQLProtocol, StatusCode>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    if let Some(origin) = headers.get(header::ORIGIN) {
        let allowed = origin
            .to_str()
            .is_ok_and(|origin| state.allowed_origins.iter().any(|a| a == origin));
        if !allowed {
            return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
        }
    }
    let (protocol, upgrade) = match (protocol, upgrade) {
        (Ok(protocol), Ok(upgrade)) => (protocol, upgrade),
        (Err(status), _) => return (status, "unsupported WebSocket subprotocol").into_response(),
        (_, Err(rejection)) => return rejection.into_response(),
    };
    // Upgrade requests are GETs: the CSRF rule for cookies is the Origin check above.
    let handshake_token = credentials::from_http_request(&Method::GET, &headers);
    upgrade
        .protocols(ALL_WEBSOCKET_PROTOCOLS)
        .on_upgrade(move |socket| {
            GraphQLWebSocket::new(socket, schema, protocol)
                .on_connection_init(move |payload| async move {
                    let token = credentials::from_connection_init(&payload).or(handshake_token);
                    let mut data = Data::default();
                    data.insert(AuthSession::new(token));
                    Ok(data)
                })
                .serve()
        })
}

// ------------------------------------------------------- resolver helpers

/// The shared application state stored in the schema.
pub(crate) fn app_state<'a>(ctx: &Context<'a>) -> &'a AppState {
    ctx.data_unchecked::<AppState>()
}

/// The signed-in viewer of this request, or UNAUTHENTICATED.
pub(crate) async fn current_viewer(ctx: &Context<'_>) -> Result<Viewer, AppError> {
    let state = app_state(ctx);
    match ctx.data_opt::<AuthSession>() {
        Some(session) => session.viewer(state).await,
        // Executed without a session (e.g. directly in a test): no credential.
        None => authenticate(state, None).await,
    }
}

/// Workspace use cases bound to this request's state.
pub(crate) fn workspace_service(state: &AppState) -> Result<WorkspaceService<'_>, AppError> {
    let db = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::Unavailable("The database is not configured.".into()))?;
    Ok(WorkspaceService {
        db,
        events: &state.events,
        authorizer: state.authorizer.as_ref(),
    })
}
