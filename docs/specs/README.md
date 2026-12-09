# Lokkstep module specifications

Implementation-ready specifications for the modules that build on the phase 1
foundation of the Rust core (`services/api`): users, workspaces,
`workspace_members` with the `owner` / `admin` / `member` roles, the
`Authorizer` (`services/api/src/permissions.rs`), GraphQL subscriptions over
WebSocket fanned out through Redis, and the `domain_events` outbox.

| Spec | Module | Depends on |
| --- | --- | --- |
| [01-rbac-positions.md](01-rbac-positions.md) | Permission catalog, system and custom roles, scoped role assignments, teams and groups, departments and positions, effective-permission resolution, audit log, access explanations | phase 1 |
| [02-tasks-projects.md](02-tasks-projects.md) | Projects, workflows, tasks, sub-tasks, relations, comments, activity, list/board/calendar views, saved views, notifications inbox, task-from-source hook | phase 1, 01 (phases R1 to R3 at least) |
| [03-chat.md](03-chat.md) | Channels, DMs, group DMs, threads, reactions, edits and deletes with history, mentions, attachments, read state, typing, presence, search hooks, message to task, bots and agents as members | phase 1, 01 (R1 to R3; R6 for bots), 02 (T1 for mentions, T9 for notifications, T12 for message to task, T13 for the shared composer and shortcuts) |
| [04-automations.md](04-automations.md) | In-house workflow engine: event, schedule, signed webhook, inbound email, form and manual triggers; Lokkstep actions, HTTP, conditions, loops, delays, AI and sandboxed JavaScript steps, connectors framework; canvas editor and "Describe it" AI builder; durable idempotent execution with retries, timeouts and concurrency limits; run history with redaction; versions and rollback; secrets; plan limits and metering; shared `module_audit_log` and envelope encryption | phase 1, 01 (R1 to R3), 02 (T2 for task actions, T9 for notifications), 03 (C2 for chat actions, C7 for storage), 05 (AG2 for customer AI keys) |
| [05-ai-agents.md](05-ai-agents.md) | Configurable agents (personality presets, instructions, model source: server, own key, on-device), Lokkstep tool registry and MCP server scoped by RBAC, web search, memory with user controls, Lokkstep chat and external channels (Telegram, Discord, Slack, WhatsApp, email, website widget), human approvals, cost caps, tool-call audit, per-user sandboxes with official coding CLIs, BYO AI keys vault | phase 1, 01 (R1 to R3), 02 (T2), 03 (C2, C11), 04 (AU1, AU3, AU6, AU9) |
| [06-cloud-domains-email.md](06-cloud-domains-email.md) | Lokkstep Cloud: domain search, registration, transfer and renewal through a registrar adapter, DNS zones editor with templates and history, automatic TLS for custom hostnames, white-label mailboxes and aliases with SPF/DKIM/DMARC automation, reseller balance ledger, pricing from provider costs plus fees and margin, WHOIS privacy, ICANN reseller obligations, abuse handling, per-workspace AWS accounts | phase 1, 01 (R1 to R3), 03 (C7 for storage), 04 (AU1, AU5, AU6), gateway billing |
| [07-docs-editor.md](07-docs-editor.md) | Collaborative documents: block editor on ProseMirror, Yjs co-editing with a `yrs` sync server, comments and suggestions, mentions and backlinks, versions with compare and restore, sharing with inheritance and public links, templates, Markdown and PDF export, embeds of tasks, views and messages, offline edits, search hook | phase 1, 01 (R1 to R3), 02 (T1, T3, T7, T9, T13), 03 (C2, C7) |

Each spec has the same sections: goals, non-goals, user stories, data model
(Postgres DDL), GraphQL additions, permissions, real-time events, UI, edge
cases, test plan and a phased task list. Every task in a task list is sized
for one agent working alone and names its dependencies and acceptance
criteria.

## Phase 1 contract assumed by these specs

Phase 1 is being written in parallel. The specs assume the shapes below. If
the merged phase 1 differs, **phase 1 wins**: adapt column types and names in
the migrations of these specs, never the other way around, and record the
difference in the task's pull request.

| Object | Assumed shape |
| --- | --- |
| `users` | `id TEXT PRIMARY KEY` (the FusionAuth `sub`, as `Viewer::user_id` is a `String`), `email`, `display_name`, `created_at`, `updated_at` |
| `workspaces` | `id UUID PRIMARY KEY`, `name`, `created_at`, `updated_at` |
| `workspace_members` | `(workspace_id UUID, user_id TEXT)` primary key, `role workspace_role` (`owner`, `admin`, `member`), `joined_at` |
| `domain_events` | append-only outbox: `id UUID`, `workspace_id UUID`, `event_type TEXT`, `aggregate_type TEXT`, `aggregate_id TEXT`, `actor_user_id TEXT NULL`, `payload JSONB`, `occurred_at TIMESTAMPTZ`, `published_at TIMESTAMPTZ NULL`; written in the same transaction as the change, relayed to Redis by a publisher task |
| Event bus | `state.events`: publish after commit (through the outbox) and subscribe by topic from GraphQL subscription resolvers |
| Authorizer | `Authorizer::check(viewer, permission, scope) -> Decision` and `require(...)`; spec 01 extends both without breaking existing call sites |

## Cross-module conventions

### Code layout (Rust)

- One folder per module under `services/api/src/<module>/`:
  `mod.rs` (public surface and module docs), `model.rs` (row and domain
  types), `repo.rs` (SQL only), `service.rs` (business rules, transactions,
  permission checks, event emission), `graphql.rs` (query, mutation and
  subscription objects, thin: parse input, call the service, map errors),
  `permissions.rs` (the module's permission declarations, see spec 01),
  `events.rs` (event type names and payload structs).
- Resolvers never run SQL and never compare roles; they call the service, and
  the service calls `permissions::require` (or the batch helpers of spec 01).
- GraphQL objects are merged with `#[derive(MergedObject)]` /
  `MergedSubscription` in `graphql.rs`. After any schema change run
  `cargo run -p lokkstep-api --bin export-schema` and `bun run codegen` in
  `apps/app`; the schema test fails until `schema.graphql` is regenerated.
- Code is written for humans: precise names, and a comment on every public
  item and non-obvious block saying what it does and why (same style as
  `permissions.rs` and `error.rs`).

### Migrations

- sqlx migrations in `services/api/migrations/`, named
  `YYYYMMDDHHMMSS_<module>_<what>.sql`, applied at startup. One migration per
  task; never edit a migration that has been merged.
- Every migration starts with a comment block explaining what it creates and
  why, like `20261208000000_init.sql`.

### Identifiers

- Every new primary key is a `UUID` generated as **UUID v7**
  (`DEFAULT uuidv7()`, built into Postgres 18; Rust code that needs the id
  before insert uses `Uuid::now_v7()`). v7 ids sort by creation time, which
  keeps B-tree inserts local and gives a stable tie-breaker for cursors.
- User ids stay `TEXT` (phase 1). Bots and AI agents are rows in `users` too
  (spec 03), with ids of the form `bot_<uuid v7>` so they never collide with
  FusionAuth ids.
- GraphQL exposes every id as `ID!`. Ids are global within their type, not
  prefixed; clients always know the type from the field.
- Human-readable identifiers (task `ENG-123`, channel `#design`) are display
  values and lookup keys only; references in storage always use the UUID.

### Workspace isolation

- Every table that stores workspace data has `workspace_id UUID NOT NULL
  REFERENCES workspaces(id) ON DELETE CASCADE`, even when it could be
  derived through a parent, so that every query can filter by workspace and
  every index starts with it where it helps.
- A row may only reference rows of the same workspace. Where possible this is
  enforced with composite foreign keys `(workspace_id, x_id)`; otherwise the
  service checks it and a test covers it.
- A user who is not a member of the workspace gets `NOT_FOUND` for anything
  in it (existing `Decision::DenyNotMember` rule), never `FORBIDDEN`.

### Timestamps

- `TIMESTAMPTZ` everywhere, UTC, set by the database (`DEFAULT now()`).
  Columns: `created_at NOT NULL`, `updated_at NOT NULL` (set by the service in
  every `UPDATE`, not by a trigger, so tests can see it), and optional
  lifecycle columns named `<verb>_at` (`archived_at`, `deleted_at`,
  `completed_at`, `edited_at`, `revoked_at`).
- Calendar dates without a time (task start and due dates) are `DATE` and are
  interpreted in the viewer's time zone by the client.
- GraphQL uses the async-graphql `DateTime` scalar (RFC 3339, `chrono::DateTime<Utc>`)
  and a `Date` scalar (`YYYY-MM-DD`, `chrono::NaiveDate`).

### Optimistic concurrency

- Mutable aggregates have `version INTEGER NOT NULL DEFAULT 1`, incremented by
  every update. Update mutations accept an optional `expectedVersion`; when
  given and stale, the mutation fails with `VERSION_CONFLICT` and changes
  nothing. Field-level patches from keyboard edits omit it (last write wins
  per field); long-form text edits (descriptions) always send it.

### Soft delete

- User-visible content (projects, tasks, comments, messages, channels, saved
  views, roles, groups, departments, positions) is soft-deleted with
  `deleted_at TIMESTAMPTZ NULL` (and `deleted_by TEXT NULL` where moderation
  matters). Every read path filters `deleted_at IS NULL`; indexes used by
  those reads are partial (`WHERE deleted_at IS NULL`).
- Uniqueness constraints that must free a name after deletion are partial
  unique indexes (`... WHERE deleted_at IS NULL`).
- A purge job hard-deletes rows soft-deleted more than **30 days** ago
  (configurable, `PURGE_AFTER_DAYS`), children first. Audit tables
  (`authz_audit_log`) and `domain_events` are never purged by it.
- Archive is not delete: `archived_at` hides an item from default lists but
  keeps it fully readable and searchable.

### Domain events

- Event type names are `<module>.<aggregate>.<past_tense_verb>` in
  lowercase snake case segments: `task.created`, `task.status_changed`,
  `chat.message.edited`, `authz.assignment.granted`. The module prefix is the
  module folder name; when the module and the aggregate are the same word it
  is written once (`task.created`, not `tasks.task.created`).
- One event per business fact, written to `domain_events` in the same
  transaction as the change. Payloads are JSON objects with ids and the
  changed values (`{ "task_id": "...", "from": ..., "to": ... }`); they never
  embed rendered text a reader might not be allowed to see beyond what the
  event's topic audience may read.
- Events are the only input of downstream consumers (notifications, search
  indexing, bots, webhooks later). Consumers are idempotent by event id.

### Real-time topics

- The outbox publisher fans events out to Redis topics; subscription
  resolvers listen to topics through `state.events`. Topic names:
  `ws:{workspace_id}` (workspace-wide, low volume: membership, roles,
  projects), `project:{id}`, `task:{id}`, `channel:{id}`,
  `user:{workspace_id}:{user_id}` (personal: notifications, unread counters,
  access changes), plus ephemeral topics `typing:{channel_id}` and
  `presence:{workspace_id}` that bypass the outbox.
- Every event delivered to a subscriber is re-checked against the
  subscriber's current permissions before it is sent (access can change while
  a socket is open). A subscriber who loses access receives one
  `ACCESS_REVOKED` event for that topic and the stream ends.
- Each event carries `occurredAt` and, where ordering matters, a sequence
  number (`seq`) so clients can detect gaps and refetch with a query after a
  reconnect.

### Pagination

- Lists use Relay-style connections (async-graphql `connection::Connection`):
  arguments `first` (default 50, max 100) and `after`, plus `last` / `before`
  where a list is read backwards (chat history). `pageInfo { hasNextPage
  hasPreviousPage startCursor endCursor }`, `edges { cursor node }`, and
  `totalCount` only where it is cheap and documented.
- Cursors are opaque base64url of a JSON array of the sort key values plus
  the row id (keyset pagination, never `OFFSET`). A cursor from a different
  sort order is rejected with `INVALID_CURSOR`.

### Errors

- All errors go through `AppError`; GraphQL errors carry `extensions.code`.
  Existing codes: `NOT_FOUND`, `BAD_REQUEST`, `UNAUTHENTICATED`, `FORBIDDEN`,
  `UNAVAILABLE`, `INTERNAL`, and business codes through
  `AppError::Validation { code, message }` (for example `LAST_OWNER`).
- Two variants are added by spec 01 task R1 because these modules need them:
  - `AppError::Conflict { code, message }` -> HTTP 409, for
    `VERSION_CONFLICT`, `ALREADY_EXISTS` and specific duplicate codes;
  - `AppError::RateLimited { retry_after_seconds }` -> HTTP 429, code
    `RATE_LIMITED` (typing indicators, message sending, uploads).
- Business codes are `SCREAMING_SNAKE_CASE`, specific (`PARENT_CYCLE`, not
  `INVALID_INPUT`), listed in each spec, and never renamed once shipped.
  Messages are plain sentences that tell the user what to do.
- Generic shared codes: `VERSION_CONFLICT`, `INVALID_CURSOR`,
  `RATE_LIMITED`, `WORKSPACE_MISMATCH` (two ids from different workspaces in
  one request), `TOO_MANY_ITEMS` (batch over its limit), `ARCHIVED`
  (writing into an archived container).

### Rich text and mentions

- Long-form text (task descriptions, comments, chat messages) is stored as
  Markdown (CommonMark plus GFM tables, task lists and strikethrough) in a
  `TEXT` column. Raw HTML is not allowed and is escaped on render.
- Mentions and entity links are inline tokens inside the Markdown so they
  survive copy and paste between modules and render with the target's current
  name: `<@user:USER_ID>`, `<@group:UUID>`, `<#channel:UUID>`,
  `<task:UUID>`, `<project:UUID>`, `<doc:UUID>`, `<message:UUID>`, and the
  broadcast tokens `<!channel>` and `<!here>` (chat only). The composer
  inserts tokens; the server never trusts client-supplied labels.
- On write, the service parses tokens (one shared parser in
  `services/api/src/richtext.rs`, built in spec 02 task T1) and stores one row
  per mention in `entity_mentions` (spec 02). Targets the author cannot see
  are kept as tokens but render as "Unavailable" for viewers without access.
- Plain-text identifiers typed by users (`ENG-123`) are converted to
  `<task:UUID>` tokens by the composer when they resolve; the server also
  converts them on write so API clients get the same behaviour.

### Permissions

- Named `resource:action`, lowercase snake case, declared by the module that
  owns the resource (spec 01 section "Permission catalog"). Every mutation and
  every protected query names the permission it requires in its doc comment
  and in the spec.

### Keyboard shortcuts

- One registry in the app (`apps/app/src/lib/shortcuts.ts`, spec 02 task T13)
  so shortcuts never collide and the `?` overlay lists them. `Mod` means
  `Cmd` on macOS and `Ctrl` elsewhere. Single-key shortcuts only fire when no
  text field has focus. `Mod+K` (command palette), `?` (shortcut help) and
  `G` then a letter (go to) are global and reserved.

### Testing

- Pure logic: Rust unit tests next to the code (as in `permissions.rs`).
- SQL and services: integration tests with `#[sqlx::test]` against a real
  Postgres (spec 01 task R1 adds a Postgres service container to CI; today CI
  runs the API tests without a database).
- GraphQL contract: tests that execute documents against the schema built by
  `graphql::build_schema` with seeded data, asserting `extensions.code` on
  failures.
- Web app: Vitest and `@solidjs/testing-library` for components (added by
  spec 02 task T13), Playwright end-to-end flows later.
