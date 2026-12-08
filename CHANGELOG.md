# Changelog

All notable changes to Lokkstep are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- 2026-12-08: Rust toolchain pinned to 1.94.0 with rustfmt and clippy (`rust-toolchain.toml`).
- 2026-12-08: Root Cargo workspace (edition 2024) with shared dependency versions: tokio, axum 0.8, async-graphql 7, sqlx 0.8 (Postgres, rustls), serde, tower-http, tracing.
- 2026-12-08: Nx Rust support through the `@monodon/rust` plugin.
- 2026-12-08: `services/api` (`lokkstep-api`), the Rust API service:
  - `GET /health`: liveness probe;
  - `GET /ready`: readiness probe that checks Postgres;
  - `POST /graphql`: GraphQL endpoint with a `health` query, and the GraphiQL playground on `GET /graphql`;
  - configuration through `PORT` and `DATABASE_URL`, with a lazy connection pool so the API starts before the database;
  - Nx targets `build`, `test`, `lint` and `serve`.
- 2026-12-08: `apps/web` (`@lokkstep/web`), the web app:
  - SolidJS 1.9, Vite 8 and Tailwind CSS 4;
  - a home screen that shows API and database health through GraphQL (`VITE_API_URL`).
- 2026-12-08: `apps/web/tauri/src-tauri` (`lokkstep-desktop`), the Tauri 2 desktop shell:
  - product name "Lokkstep", identifier `com.lokkstep.app`, 1280×800 window;
  - logging plugin enabled in debug builds.
- 2026-12-08: `docker/docker-compose.yml` for local Postgres 18 with pgvector, and Redis Stack with RedisInsight on port 8001, both with named volumes.
- 2026-12-08: `.env.example` with local `DATABASE_URL`, `REDIS_URL`, `PORT` and `VITE_API_URL`.
- 2026-12-08: GNU AGPL v3 license (`LICENSE`, official text) and `NOTICE` (Copyright (C) 2026 Lokkstep, Inc.).
- 2026-12-08: Empty `README.md`, to be written later.
- 2026-12-08: This changelog.

### Changed

- 2026-12-08: Package manager switched from npm to Bun 1.4.5 (`bun.lock` replaces `package-lock.json`).
- 2026-12-08: Root package renamed from `@org/source` to `@lokkstep/source`.
- 2026-12-08: Workspaces set to `apps/*` and `packages/*`.
- 2026-12-08: License set to `AGPL-3.0-only` in `package.json`, `apps/web/package.json` and `Cargo.toml`.
- 2026-12-08: `.gitignore` now ignores Rust build output (`/target`, `/dist`) and local `.env` files.

### Removed

- 2026-12-08: The generated Nx template README.

## [0.0.0] - 2026-12-08

### Added

- Initial commit (`dc3273f`): empty Nx 24.1 workspace with npm, TypeScript and Prettier, an empty `packages/` folder, and editor/agent configs (`CLAUDE.md`, `AGENTS.md`, `.cursor`, `.codex`, `.gemini`, `.opencode`, `.vscode`).
