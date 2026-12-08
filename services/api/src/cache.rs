//! Redis client.
//!
//! Uses redis-rs's `ConnectionManager`: one multiplexed connection shared by
//! every clone, re-established in the background after a network failure.

use std::time::Duration;

use anyhow::Context;
use redis::aio::{ConnectionManager, ConnectionManagerConfig};

/// Builds a Redis handle without connecting yet, mirroring the lazy Postgres
/// pool: the API boots even if Redis is still starting, and `/ready` reports
/// it as down until it answers.
pub fn connect_lazy(redis_url: &str) -> anyhow::Result<ConnectionManager> {
    connection_manager(&client(redis_url)?)
}

/// Parses `REDIS_URL` into a client (no connection yet). The event broker
/// needs the client itself to open its dedicated pub/sub connection.
pub fn client(redis_url: &str) -> anyhow::Result<redis::Client> {
    redis::Client::open(redis_url).context("REDIS_URL is not a valid Redis URL")
}

/// Lazy connection manager over an existing client.
pub fn connection_manager(client: &redis::Client) -> anyhow::Result<ConnectionManager> {
    let config = ConnectionManagerConfig::new()
        // Short timeouts so a dead Redis makes `/ready` fail fast instead of hanging.
        .set_connection_timeout(Some(Duration::from_secs(3)))
        .set_response_timeout(Some(Duration::from_secs(3)));
    client
        .get_connection_manager_lazy(config)
        .context("could not create the Redis connection manager")
}
