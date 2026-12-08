//! Lokkstep API as a library.
//!
//! `main.rs` (the server) and `bin/export_schema.rs` (the SDL exporter) both
//! build on these modules, and integration tests in `tests/` drive the same
//! router through [`routes::app`] without opening a socket.

pub mod cache;
pub mod config;
pub mod db;
pub mod error;
pub mod graphql;
pub mod routes;
pub mod state;
pub mod telemetry;

pub use error::AppError;
pub use state::AppState;
