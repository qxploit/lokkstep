//! GraphQL surface of chat: `ChatQuery`, `ChatMutation` and
//! `ChatSubscription`, merged into the schema roots in `graphql/mod.rs`.
//!
//! Resolvers stay thin: parse ids and inputs, call [`ChatService`], wrap
//! rows into the object types of [`types`]. Errors go through [`run`] so
//! every one carries its stable `extensions.code`.

mod mutation;
mod query;
mod subscription;
pub mod types;

use std::future::Future;

use async_graphql::{Context, ErrorExtensions};

pub use mutation::ChatMutation;
pub use query::ChatQuery;
pub use subscription::ChatSubscription;

use super::app_state;
use crate::{AppError, chat::ChatService};

/// Runs a resolver body and converts its `AppError` into a GraphQL error
/// with `extensions.code` (never via `Display`, see `graphql/mod.rs`).
pub(crate) async fn run<T>(
    body: impl Future<Output = Result<T, AppError>>,
) -> async_graphql::Result<T> {
    body.await.map_err(|error| error.extend())
}

/// Chat use cases bound to this request's state.
pub(crate) fn service<'a>(ctx: &Context<'a>) -> Result<ChatService<'a>, AppError> {
    ChatService::from_state(app_state(ctx))
}
