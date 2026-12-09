//! GraphQL API of the access module (spec 01, section 8): roles,
//! assignments, groups and teams, departments and positions, effective
//! permissions, explanations, the audit log and access subscriptions.
//!
//! [`RbacQuery`], [`RbacMutation`] and [`RbacSubscription`] are merged into
//! the schema roots in [`super`]. Resolvers stay thin: they parse input,
//! call [`AccessService`] (which checks permissions) and map records to the
//! GraphQL types of [`types`]. Errors go through `ResultExt::extend` so they
//! carry `extensions.code` (see [`crate::rbac::errors`] for the codes).

mod inputs;
mod mutation;
mod pagination;
mod query;
mod subscription;
mod types;

use async_graphql::Context;

pub use mutation::RbacMutation;
pub use query::RbacQuery;
pub use subscription::RbacSubscription;

use super::app_state;
use crate::{AppError, rbac::AccessService};

/// Access use cases bound to this request's state.
pub(crate) fn access_service<'a>(ctx: &Context<'a>) -> Result<AccessService<'a>, AppError> {
    AccessService::from_state(app_state(ctx))
}
