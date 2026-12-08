//! Postgres connection pool and schema migrations.
//!
//! # Migrations
//!
//! Migration files live in `services/api/migrations/` and are embedded into the
//! binary at compile time by `sqlx::migrate!`, then applied at startup by
//! [`run_migrations`]. Applied versions are tracked in the `_sqlx_migrations`
//! table, so each file runs exactly once per database.
//!
//! To add one, create a new file named `<UTC timestamp>_<description>.sql`
//! (for example `20270115093000_create_projects.sql`). The easiest way is the
//! optional sqlx CLI:
//!
//! ```text
//! cargo install sqlx-cli --no-default-features --features rustls,postgres
//! cd services/api
//! sqlx migrate add create_projects         # creates migrations/<timestamp>_create_projects.sql
//! sqlx migrate run                         # applies pending migrations (uses DATABASE_URL)
//! sqlx migrate info                        # lists applied / pending versions
//! ```
//!
//! The CLI is never needed to build: creating the file by hand works the same.
//! Never edit a migration that has already been applied anywhere: its checksum
//! is stored, and a changed file makes startup fail. Write a new migration
//! instead. Files are pinned to LF line endings (see `.gitattributes`) so the
//! checksum is identical on Windows and Linux checkouts.

use std::time::Duration;

use anyhow::Context;
use sqlx::{PgPool, migrate::Migrator, postgres::PgPoolOptions};

/// All migrations of the API, embedded at compile time.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// How many times startup retries migrations while Postgres is still booting
/// (typical right after `docker compose up`), and the pause between tries.
const MIGRATION_ATTEMPTS: u32 = 10;
const MIGRATION_RETRY_DELAY: Duration = Duration::from_secs(2);

/// Creates the pool without connecting: connections open on first use, so a
/// slow database delays readiness instead of crashing the process.
pub fn connect_lazy(database_url: &str) -> anyhow::Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(3))
        .connect_lazy(database_url)
        .context("DATABASE_URL is not a valid Postgres connection string")
}

/// Applies every pending migration. Retries while the database is unreachable,
/// then gives up with the last error so the process exits and the orchestrator
/// restarts it. A broken migration (SQL error, checksum mismatch) is reported
/// at once because retrying cannot fix it.
pub async fn run_migrations(pool: &PgPool) -> anyhow::Result<()> {
    let mut attempt = 1;
    loop {
        match MIGRATOR.run(pool).await {
            Ok(()) => {
                tracing::info!(
                    count = MIGRATOR.iter().count(),
                    "database migrations are up to date"
                );
                return Ok(());
            }
            Err(sqlx::migrate::MigrateError::Execute(
                sqlx::Error::PoolTimedOut | sqlx::Error::Io(_),
            )) if attempt < MIGRATION_ATTEMPTS => {
                tracing::warn!(attempt, "database not reachable yet, retrying migrations");
                attempt += 1;
                tokio::time::sleep(MIGRATION_RETRY_DELAY).await;
            }
            Err(err) => return Err(err).context("failed to apply database migrations"),
        }
    }
}
