# 0001 Run Nx, Bun, and Cargo in one repository

## Context

The application spans TypeScript projects and Rust crates. The Rust core and the Tauri shell share dependencies, and the client builds against the core's GraphQL schema.

## Decision

Use Bun workspaces for `apps/*`, `packages/*`, and `web`. Use Nx for project tasks and affected JavaScript builds. Keep the Rust service crates and the Tauri crate in a Cargo workspace with one lockfile and shared dependency versions. The Rust API also exposes Nx targets through `@monodon/rust`.

## Consequences

Contributors need both Bun and Rust. CI runs the Rust workspace checks through Cargo and uses Nx to select affected JavaScript projects. Schema changes can ship in the same change as client updates.

Sources [Bun workspace](../../../package.json), [Nx config](../../../nx.json), [Cargo workspace](../../../Cargo.toml), [CI](../../../.github/workflows/ci.yml).
