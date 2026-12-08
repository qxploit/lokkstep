# 0002 Keep the core API in Rust

## Context

The core serves the product's GraphQL schema, persists product data, and delivers subscription updates.

## Decision

Use axum for HTTP and WebSocket routing, async-graphql for the schema and operations, and SQLx for Postgres access and migrations. Expose queries and mutations over HTTP and subscriptions over WebSocket. Use Redis for pub/sub.

## Consequences

The core owns its schema and database migrations. SQL migrations are embedded in the binary and applied at startup when Postgres is configured. Schema changes may require re-exporting the GraphQL SDL and regenerating typed client operations.

Sources [Rust dependencies](../../../services/api/Cargo.toml), [GraphQL routing](../../../services/api/src/graphql/mod.rs), [database startup](../../../services/api/src/db.rs).
