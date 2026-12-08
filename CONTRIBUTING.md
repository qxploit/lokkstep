# Contributing to Lokkstep

Start with the [architecture overview](docs/architecture/README.md) and [local development guide](docs/architecture/local-development.md).

## Commits and changelog

Use Conventional Commits with a short imperative subject and a scope when it helps locate the change. Examples include `feat(billing): add annual plan support`, `fix(auth): handle expired sessions`, and `docs(architecture): describe local services`.

Every change gets a dated entry under `Unreleased` in [CHANGELOG.md](CHANGELOG.md). Use `- YYYY-MM-DD: ...` under the appropriate Keep a Changelog heading, such as `Added`, `Changed`, `Fixed`, or `Security`. Describe the effect and include the component or path when useful.

## Code style

- Write for the next human. Use precise names for domain objects, state, and side effects. Explain what non-obvious code does and why it exists, especially invariants, compatibility behavior, and failure handling.
- Use Biome for files selected by `biome.jsonc`. It uses two spaces, LF, single quotes in JavaScript, and double quotes in JSX. The current top-level include patterns omit `web/**` despite the Next.js override.
- Use rustfmt and Clippy for Rust. Follow `.editorconfig`, `.gitattributes`, and `rustfmt.toml`.
- After changing GraphQL types, run `cargo run -p lokkstep-api --bin export-schema` from the root and `bun run codegen` from `apps/app`. Review generated changes with the source.

## Checks and hooks

Run these from the repository root unless a different directory is listed.

| Command | Purpose |
| --- | --- |
| `bun run lint` | Check Biome lint, formatting, and imports. |
| `bun run lint:fix` | Apply Biome fixes. |
| `bun run format` | Write Biome formatting. |
| `bun run ci:biome` | Run the read-only Biome CI check. |
| `bunx nx affected -t lint typecheck build --exclude=api` | Check affected JavaScript projects, matching CI. |
| `bun run test` from `apps/api` | Run gateway Vitest. |
| `bunx nx run api:test` | Test the Rust core. Set `DATABASE_URL` in the process environment to include the Postgres integration tests. |
| `cargo fmt --all -- --check` | Check Rust formatting. Apply with `cargo fmt --all`. |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Lint the Cargo workspace. |
| `cargo test --workspace --all-targets --locked` | Test the Cargo workspace, including Tauri. |
| `bun run deny` | Check Rust dependencies with cargo-deny. |
| `bun run secrets` | Scan Git history with redacted gitleaks output. |

Workspace-wide Cargo checks need Tauri's native prerequisites and `apps/app/dist/index.html`. Run `bun run build` from `apps/app` to produce the frontend. CI uses a placeholder page in the Rust job and verifies the app build separately.

The root `prepare` script installs Lefthook. Run `bun run prepare` if the hook is missing. Keep `gitleaks` and `rustfmt` on `PATH`. Pre-commit scans staged changes for secrets and applies Biome and rustfmt to matching staged files. Formatting fixes are re-staged automatically. Review the staged diff after fixes.

## Database migrations

- **Rust core.** Add a new `services/api/migrations/<UTC timestamp>_<description>.sql` file. The optional SQLx CLI can scaffold it with `sqlx migrate add add_workspace_index` from `services/api`. SQLx embeds migrations at build time, applies pending migrations at startup, and records them in `_sqlx_migrations`. Keep files LF and add a new migration whenever an applied one needs correction.
- **Gateway billing.** Edit `apps/api/src/billing/database/billing.schema.ts`. From `apps/api`, run `bun run db:generate`, review the SQL and metadata in `drizzle/`, then run `bun run db:migrate:billing` against local Postgres.
- **Gateway AI.** Edit `apps/api/src/ai/database/ai.schema.ts`. From `apps/api`, run `bun run db:generate:ai`, review `drizzle-ai/`, and run `bun run db:migrate:ai`. Each gateway schema has its own Drizzle journal. `bun run db:migrate` applies both sets. Include generated SQL and migration metadata together.
- **FusionAuth.** FusionAuth manages its own schema. Bootstrap config lives in `docker/fusionauth/kickstart.json`. Test bootstrap changes against a disposable identity database using the [reset procedure](docs/architecture/local-development.md).

Exercise migrations on an empty database and on a database at the previous version when existing data is affected. Keep migrations within the owning service.

## Secrets

- Never commit API keys, passwords, signing keys, tokens, or webhook secrets. Use placeholders in tracked `.env.example` files. Keep sandbox keys only in untracked local `.env` files and verify ignore rules with `git check-ignore <path>`.
- Use restricted Stripe sandbox keys for development. Keep the webhook signing secret in `apps/api/.env`. See the [billing runbook](apps/api/BILLING.md) for permissions and event forwarding. Use the deployment secrets manager for production credentials.
- Keep secrets out of logs and screenshots. Revoke and rotate any exposed secret.
