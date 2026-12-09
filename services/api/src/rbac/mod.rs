//! Access control (spec `docs/specs/01-rbac-positions.md`): who may do what,
//! where, and why.
//!
//! # Concepts
//! ```text
//! principal  = user | group (team or group) | position | department
//! scope      = workspace | team | project | resource(type, id)
//! grant      = role assignment (role, principal, scope, expires_at?)
//!            | built-in workspace role (workspace_members.role)
//!            | implicit membership role (team members get team_member...)
//! effective permissions(user, scope) = union of the permissions of every
//!            grant whose principal includes the user and whose scope is the
//!            scope or one of its ancestors (minus the privacy rule)
//! ```
//!
//! # Map of the module
//! - [`catalog`]: every permission, declared per module in code, synced to
//!   Postgres at startup ([`sync`]); [`PermissionSet`] is a bitset of them;
//! - [`system_roles`]: built-in roles (owner, admin, member, team lead,
//!   project member, channel admin...);
//! - [`scopes`]: how scopes nest and which module memberships act as roles
//!   (modules register their resolvers there);
//! - [`resolve`] (pure rules), [`grants`] (SQL), [`cache`] and
//!   [`authorizer`]: the engine behind [`crate::permissions::Authorizer`];
//! - [`service`] and its use cases: [`roles`], [`assignments`], [`groups`],
//!   [`org`] (departments, positions, holders), [`queries`] (read side),
//!   [`explain`] ("why does X have access");
//! - [`audit`] (append-only log), [`events`] (`authz.*` domain events and
//!   after-commit invalidation), [`sweeper`] (expiries and scheduled
//!   holdings), [`hooks`] (called by the workspace module).

pub mod assignments;
pub mod audit;
pub mod authorizer;
pub mod cache;
pub mod catalog;
pub mod errors;
pub mod events;
pub mod explain;
pub mod grants;
pub mod groups;
pub mod hooks;
pub mod model;
pub mod org;
pub mod permission_set;
pub mod queries;
pub mod repo;
pub mod resolve;
pub mod roles;
pub mod scopes;
pub mod service;
pub mod sweeper;
pub mod sync;
pub mod system_roles;

pub use authorizer::{RbacAuthorizer, ScopeTypeOrResource, Visibility};
pub use explain::{AccessDecision, AccessExplanation};
pub use model::{GroupKind, PrincipalRef, PrincipalType, ScopeKey, ScopeType};
pub use permission_set::PermissionSet;
pub use service::AccessService;
