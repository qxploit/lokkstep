//! Lokkstep API as a library.
//!
//! `main.rs` (the server) and `bin/export_schema.rs` (the SDL exporter) both
//! build on these modules, and integration tests in `tests/` drive the same
//! router through [`routes::app`] without opening a socket.

pub mod accounts;
pub mod auth;
pub mod cache;
pub mod chat;
pub mod config;
pub mod db;
pub mod error;
pub mod events;
pub mod graphql;
pub mod notifications;
pub mod permissions;
pub mod rbac;
pub mod richtext;
pub mod routes;
pub mod state;
pub mod storage;
pub mod tasks;
pub mod telemetry;
pub mod tls;
pub mod workspaces;

pub use error::AppError;
pub use state::AppState;
