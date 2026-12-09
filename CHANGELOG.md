# Changelog

All notable changes to Lokkstep are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-09

### Added

- 2026-12-09: Access control (RBAC, spec 01): permission catalog declared per module as named `resource:action` handles and synced to Postgres at startup; system roles (owner, admin, member, team lead and member, project lead, member and viewer, task collaborator, channel admin, member and reader) and custom roles with an escalation rule and scope checks; role assignments to users, groups, positions and departments at workspace, team, project or resource scope, with expiry.
- 2026-12-09: Access engine `RbacAuthorizer`: principal expansion (user, groups, held positions, departments and their ancestors), privacy rule for private projects and conversations, implicit membership roles, a cache stamped with Postgres epochs and invalidated through the event bus, "why does X have access" explanations, a sweeper for expiries and scheduled holdings.
- 2026-12-09: Organisation: groups and teams, departments, positions with reporting lines and holders over time; append-only access audit log and `authz.*` domain events; GraphQL `RbacQuery`, `RbacMutation` and `RbacSubscription` (`myAccessChanged`, `accessAdminEvents`); migration `20261209000000_access_rbac_and_org`.
- 2026-12-09: Tasks and projects (spec 02): projects with members, workflows of statuses and transitions, tasks with `KEY-123` identifiers that survive moves and key renames, assignees, labels, relations with cycle checks, sub-tasks, comments with revisions and reactions, activity, filters, saved views and pins, keyset pagination; migration `20261209010000_tasks_projects`.
- 2026-12-09: Shared notifications inbox with per-kind preferences, due-soon and overdue reminders and snoozes; shared rich text tokens (`richtext.rs`: mentions, entity links, plain identifiers turned into task links); GraphQL `TasksQuery`, `TasksMutation` and `TasksSubscription`.
- 2026-12-09: Chat (spec 03): public and private channels, DMs and group DMs, messages with idempotent sends, threads, edits with history, soft deletes, reactions, pins, mentions, read state and unread mention counters, typing and presence through Redis; migration `20261209020000_chat`.
- 2026-12-09: Chat attachments behind an `ObjectStore` trait with a local disk backend and signed URLs, Postgres full-text message search behind a `MessageSearch` trait, bots and AI agents as users with tokens and signed webhook deliveries with retries; GraphQL `ChatQuery`, `ChatMutation` and `ChatSubscription`.
- 2026-12-09: Integration of access, tasks and chat: projects, tasks and channels are scopes of the access engine (resolvers, `project_members` and `channel_members` as implicit roles, team content checks), so role assignments on a project, a task, a channel or a team really apply; projects and channels can belong to a team (`project:create` / `channel:create_*` on the team); migration `20261209030000_integration` adds the foreign keys from `projects.team_id` and `channels.team_id` to teams.
- 2026-12-09: Chat notifications (`chat.mentioned`, `chat.dm`, `chat.thread_reply`) land in the shared inbox with their own preferences; `Notification.subject` can be a message or a conversation.
- 2026-12-09: `packages/ui` (`@lokkstep/ui`): Keystone SolidJS component library on Kobalte (buttons, inputs, selects, checkboxes, switches, radio groups, dialogs, popovers, tooltips, menus, tabs, segmented control, badges, tag chips, avatars, cards, toasts, skeletons, spinners, Kbd, empty states, dense list rows, icon rail and section panel primitives, command palette) with the 36 Keystone icons generated from `brand/keystone/icons`, IBM Plex Sans and Mono fonts (@fontsource 5.3.0).
- 2026-12-09: App shell redesign: icon rail, section panel and dense content area on every signed-in route; command palette (Ctrl/Cmd+K) for navigation, theme switch and sign out; system, dark and light themes stored locally.
- 2026-12-09: App `/inbox` demo with fictional sample messages (search, filters, favorites, in-memory drafts) clearly labelled as sample data, and a hidden `/design` gallery of every component in dark and light.
- 2026-12-09: Implementation specs `docs/specs/04-automations.md` (in-house workflow engine with event, cron, signed webhook, email, form and manual triggers, HTTP with SSRF protection, AI and sandboxed JavaScript steps, durable execution, versions, secrets, plan limits), `05-ai-agents.md` (configurable agents with personality presets, RBAC-scoped tools and MCP server, memory controls, chat and external channels, human approvals bound to the exact action, cost caps, audit, user-signed-in sandboxes, BYO keys), `06-cloud-domains-email.md` (registrar, DNS, TLS, white-label mailboxes, reseller balance ledger, prices from costs plus fees plus margin, ICANN reseller obligations, abuse handling) and `07-docs-editor.md` (block editor with CRDT co-editing, comments and suggestions, versions, sharing, templates, export, embeds, offline edits), each with DDL, GraphQL, permissions, events, UI, security, tests and task list; index updated.
- 2026-12-09: Gateway "bring your own AI keys" vault (`apps/api/src/ai/keys`): users store API keys from their own provider accounts in the new `ai.provider_keys` table with envelope encryption (a random AES-256-GCM data key per secret, wrapped by the `AI_KEYS_MASTER_KEY` master key, associated data binding each ciphertext to its row), behind a `KeyWrapper` interface ready for AWS KMS; keys are never logged or returned (label and last 4 characters only), decrypted only in memory at call time, and erased on revoke. Without the master key the vault is off (503 `ai_keys_not_configured`) and the rest of the gateway keeps working.
- 2026-12-09: Gateway endpoints `POST /ai/keys` (checks the key with the provider before storing it), `GET /ai/keys`, `DELETE /ai/keys/:id` and `GET /ai/providers` (registry with the models your key can use, cached 5 minutes), all signed in; workspace-level keys usable by members holding `ai_keys:use` and managed with `ai_keys:manage` (owner and admin for now, read from the core's workspace memberships).
- 2026-12-09: Provider registry for Anthropic, OpenAI, Google Gemini API, Mistral AI, xAI, DeepSeek, Cohere, Groq, Together AI and OpenRouter, checked against each official API reference: endpoints, key headers, a key check call and models list parsing.
- 2026-12-09: `POST /ai/chat` accepts `{ keyId, model }`: the reply streams from the provider of that key, normalized to the existing `thinking` / `delta` / `done` / `error` SSE events (Anthropic, OpenAI-compatible, Gemini and Cohere stream formats), skips the plan quota, and is recorded in `ai.usage_events` with the new `byo`, `provider` and `provider_key_id` columns at a cost of 0; plan usage and quotas exclude it.
- 2026-12-09: Migration `drizzle-ai/0001_byo_provider_keys.sql`, `AI_KEYS_MASTER_KEY` placeholders in both `.env.example` files, `apps/api/AI_KEYS.md` (vault, master key setup, KMS path, permissions, providers, compliance rules: customer-owned keys billed by the provider, no resale, sharing or pooling, no consumer "Sign in with" logins), and 43 Vitest tests with mocked fetch (encryption round trip and tamper detection, key absent from responses and logs, verify on add, revoke, workspace permissions, quota bypass, per-provider stream normalization).
- 2026-12-09: Website home rebuilt as a premium landing page: hero with the WebGL2 `KeystoneField` point terrain behind it and the HTML app mock (sidebar, tasks, chat, looping command palette) inside `TiltCard`; bento pillars with live mini visuals (kanban, streaming AI answer, roles matrix, deploy log); accessible journey tabs; cloud desktops section (Windows desktops for teams, Mac machines for developers only, Linux desktops); workstation kit composition from the Keystone hardware illustrations; keyboard-first section with keycap chips; security and privacy section that separates what is available from what is coming; final call to action band.
- 2026-12-09: Website theme system: dark by default with a header toggle stored in localStorage, theme-aware Keystone lockup, IBM Plex fonts, scroll reveal, and every ambient animation switched off for reduced motion.
- 2026-12-09: Rich website footer with Product, Company and Account link groups.
- 2026-12-09: Pricing page: monthly/yearly toggle with per-plan yearly savings (Business $120, Max $240 per seat per year), Pro monthly only with a 30-day trial on a first subscription, plan comparison table, FAQ accordion on native details elements, taxes extra.

### Changed

- 2026-12-09: `Permission` is a named handle instead of an enum (phase 1 spellings kept as constants); each module declares its permissions once next to its code (`tasks/permissions.rs`, `chat/permissions.rs`) with singular names: `project:*`, `task:*`, `comment:moderate`, `label:manage`, `view:share`, `channel:*`, `message:pin`, `message:moderate`, `dm:create`, `attachment:upload`, `bot:manage`.
- 2026-12-09: The GraphQL root types are merged objects (core, access, tasks and chat parts); chat reactions use the shared `ReactionGroup` type (`viewerReacted`, `users`) instead of a chat-only one with the same name.
- 2026-12-09: Conflicts answer HTTP 409 with `AppError::Conflict` (`VERSION_CONFLICT`, `PROJECT_KEY_TAKEN`, `LABEL_NAME_TAKEN`, `RELATION_EXISTS`, `CHANNEL_NAME_TAKEN`) and chat rate limits answer HTTP 429 with `AppError::RateLimited`.
- 2026-12-09: Chat mention parsing uses the shared rich text parser, which now ignores tokens inside inline code and fenced code blocks for every module.
- 2026-12-09: `workspaceEvents` no longer forwards chat events, which have their own access-checked streams.
- 2026-12-09: Home, Settings, Billing, Assistant and 404 pages rebuilt with `@lokkstep/ui` on the Keystone tokens; the old app Button component removed.
- 2026-12-09: App compiler aligned on the workspace TypeScript 6.0.3 (Nx project graph failed with TypeScript 7).
- 2026-12-09: Dense list rows use fixed sender and time columns so subjects line up across rows.
- 2026-12-09: Auth front sign-in restyled with the Keystone tokens: logo, raised card, amber Continue button with icon, signed-in and error states, ambient glow; route handlers untouched.
- 2026-12-09: Website honesty pass: the workspace modules (tasks, chat, docs, email, calendar, CRM, search), mobile on-device AI and every journey step are labelled Coming soon, since only accounts, billing and the AI assistant are available today.

### Security

- 2026-12-09: Private projects, private channels, DMs and group DMs only take grants made on them: workspace owners and admins do not read them unless they are members, and manage them only through `project:manage_any` / `channel:manage_any` (archive, members, never content). Outsiders get NOT_FOUND, never FORBIDDEN.
- 2026-12-09: Membership changes in projects and channels are audited (`membership.granted` / `membership.revoked`) and move the member's cache epoch in the same transaction, so a removed member loses access on their next request.
- 2026-12-09: The phase 1 `SystemRoleAuthorizer` fallback answers "no visibility" for anything narrower than a workspace, so it can never open a private project or channel.

## [0.1.0] - 2026-12-08

### Added

- 2026-12-08: Public GitHub repository https://github.com/qxploit/lokkstep (full history pushed after a clean gitleaks scan of all commits), and a lefthook `post-commit` job that pushes every commit to `origin` automatically.
- 2026-12-08: Website 3D components in `web/components/three-d/`: `KeystoneField` (raw WebGL2 animated point terrain with amber crests and pointer parallax, pauses off screen, still frame for reduced motion, no 3D library) and `TiltCard` (CSS 3D tilt toward the pointer with a light sheen, disabled for reduced motion and touch), plus an unlisted `/lab/3d` test page.
- 2026-12-08: Transparent adaptive favicon `brand/keystone/app-icons/favicon-transparent.svg` (rust on light tabs, amber on dark tabs, no background tile), used as `/favicon.svg` by the website, the auth front and the app.
- 2026-12-08: `packages/tokens` (`@lokkstep/tokens`): design tokens generated from `brand/keystone/tokens.json` into `dist/tokens.css` (`--lk-*` variables, dark by default, light via `data-theme="light"` or the system preference, reduced motion), `dist/tailwind.css` (Tailwind CSS 4 `@theme inline` mapping: `bg-canvas`, `text-muted`, `bg-action`, `rounded-medium`, `shadow-raised`...) and `dist/tokens.json`; `bun run build` regenerates them.
- 2026-12-08: Vulkan GPU backend for on-device AI verified on Windows (GTX 1650, Vulkan SDK 1.4.363): 43.7 tokens/s with 25 layers offloaded on Qwen2.5 0.5B (CPU: 64.6 tokens/s for this small model); `AI_LOCAL.md` documents the Ninja + MSVC build needed to avoid the Windows path length limit.
- 2026-12-08: Keystone brand kit in `brand/keystone/`: logo system (primary, stacked, symbol, monochrome, small sizes, clear-space diagram), app icons for macOS, Windows, iOS, Android and favicon, 36 product icons on a 24 px grid, illustrations, hardware and packaging illustrations (mini PC four views, keyboard, mouse, monitor with boot screen, badge front and back, box and insert) with a hardware branding brief, marketing templates (social formats, website hero, email header and signature, slides, business card, letterhead), motion, bilingual voice and tone, and accessibility guides, plus an offline light and dark preview.
- 2026-12-08: Public website `web/` content: home (product pillars, idea-to-company journey, calls to action), pricing (Free, Pro, Business, Max per seat with monthly/yearly toggle, unbuilt modules marked "Coming soon"), features and about pages, shared header and footer, metadata, sitemap and robots, dark theme with a light theme from the system preference.
- 2026-12-08: Three more brand directions in `brand/directions/` (Keystone, True North, Momentum) with SVG logos, palettes with WCAG AA tables, open-licensed type pairings, guides and previews, plus `brand/README.md` comparing them.
- 2026-12-08: `brand/DECISION.md`: Keystone from `brand/codex/01-keystone/` is the chosen Lokkstep identity; other directions are archived for history.
- 2026-12-08: On-device AI runtime in the desktop app (`apps/app/tauri/src-tauri/src/ai_local`): runs GGUF chat models locally through llama.cpp (llama-cpp-2 0.1.161) on the CPU, with cargo features `ai-cpu` (default), `ai-metal`, `ai-cuda`, `ai-vulkan` and `ai-rocm` for Apple, NVIDIA, AMD and other GPUs; impossible feature/target combinations fail at compile time.
- 2026-12-08: Hardware detection for local AI: GPUs with vendor and dedicated memory (Windows DXGI, macOS sysctl, Linux sysfs + nvidia-smi), total RAM, CPU name and SIMD features (AVX2/AVX-512/NEON), plus a backend recommendation with maximum model sizes, thread count and a rebuild hint when the build lacks the best backend.
- 2026-12-08: Built-in catalog of eight permissively licensed GGUF chat models (Apache-2.0 / MIT, 0.5 GB to 5 GB), each pinned to a repository commit with its exact size and SHA-256.
- 2026-12-08: Model manager: downloads only on explicit request into the app data dir, resumes partial downloads with HTTP Range, verifies SHA-256 before installing, lists and deletes models.
- 2026-12-08: Local inference engine on a dedicated thread: one model loaded at a time, GPU layer offload sized from free VRAM, context size from available memory, chat template read from the model, streaming tokens and cancellation.
- 2026-12-08: Tauri commands `ai_local_hardware`, `ai_local_models`, `ai_local_download_model`, `ai_local_delete_model`, `ai_local_load_model`, `ai_local_unload_model`, `ai_local_chat` and `ai_local_cancel`, and events `ai-local://token`, `ai-local://done`, `ai-local://error` and `ai-local://download-progress`, allowed for the main window through the `ai-local` permission set.
- 2026-12-08: `apps/app/tauri/src-tauri/AI_LOCAL.md`: engine choice, backend features and build requirements, backend selection rules, model catalog and the TypeScript command/event contract.
- 2026-12-08: Tests for hardware parsing, backend selection, memory planning, catalog validation, SHA-256, resumed downloads and UTF-8 token streaming, plus an ignored end-to-end generation test (`LOKKSTEP_TEST_GGUF`); measured 64.6 tokens/s on CPU (i5-11400F, Qwen2.5 0.5B Q4_K_M). GPU backends are not verified yet.
- 2026-12-08: Core (`services/api`) verifies FusionAuth access tokens itself (defense in depth): RS256 only, checks issuer, audience (client id), `exp` and `nbf` (5 s leeway), and requires a non-empty `sub`; reads the token from an `Authorization: Bearer` header or the `lokkstep_session` cookie; jsonwebtoken 12.0.0 (pure-Rust crypto).
- 2026-12-08: Core JWKS cache for FusionAuth's `/.well-known/jwks.json`: refreshes every 10 minutes, reloads on an unknown `kid` at most once every 30 s, merges concurrent reloads, keeps serving cached keys while FusionAuth is down, keeps at most 32 keys.
- 2026-12-08: Core settings `FUSIONAUTH_URL`, `FUSIONAUTH_ISSUER`, `FUSIONAUTH_CLIENT_ID` (unset: signed-in operations answer UNAUTHENTICATED with a clear message; health still works) and `CORS_ORIGINS` (default http://localhost:5173).
- 2026-12-08: Core `Viewer` axum extractor and per-request GraphQL auth session (token checked lazily, at most once per request).
- 2026-12-08: Migration `20261208120000_workspaces_foundation`: `users` (FusionAuth `sub` as id), `workspaces` (unique URL-safe slug), `workspace_members` (role enum owner/admin/member) and the `domain_events` outbox (UUID v7 ids, JSONB payload).
- 2026-12-08: User upserted on every authenticated request (`last_seen_at` written at most every 5 minutes); on first sign-in a personal workspace is created with the user as owner, in the same transaction.
- 2026-12-08: Authorization module: a single `Authorizer` interface (`check(viewer, permission, scope)`) used by every resolver, named `resource:action` permissions mapped from the built-in owner/admin/member roles in one place, and a "keep at least one owner" rule enforced under a workspace row lock.
- 2026-12-08: GraphQL `viewer`, `workspace(id)`, `createWorkspace`, `renameWorkspace`, `updateMemberRole` and `removeMember`, with stable error codes (UNAUTHENTICATED, FORBIDDEN, NOT_FOUND, INVALID_WORKSPACE_NAME, LAST_OWNER).
- 2026-12-08: GraphQL subscriptions over WebSocket at `/graphql/ws` (graphql-transport-ws and legacy graphql-ws), authenticated by the cookie or a `connection_init` token; `workspaceEvents(workspaceId)` is members only, ends when the token expires and right after the viewer is removed from the workspace.
- 2026-12-08: Domain events outbox: every mutation writes its event in the same transaction and publishes it after commit through a Redis pub/sub broker (`lokkstep:events:*`), so events reach subscribers on every core instance; base for a future Kafka relay.
- 2026-12-08: Core tests (63): token verification with a locally generated RSA key and JWKS, permission and role rules, CORS and WebSocket origin checks, DB integration tests against Postgres when `DATABASE_URL` is set (including concurrent owner demotions), and a two-instance Redis fan-out test when `REDIS_URL` is set.
- 2026-12-08: Brand directions "Keystone" and "Relay" in `brand/codex/`: SVG logos, symbol, app icon and favicon, 12 product icons, empty-state and onboarding illustrations, social share image, badge card and mini PC front, `tokens.json` (colors with WCAG AA contrast ratios, radii, spacing, shadows, motion, OFL typography), brand guides and offline light and dark previews.
- 2026-12-08: Gateway AI module (`apps/api/src/ai`) on the Anthropic Claude API with @anthropic-ai/sdk 1.18.0: tiers `default` (claude-opus-5-5, effort medium) and `fast` (claude-sonnet-5-5, effort low), configurable with `AI_MODEL_DEFAULT`, `AI_MODEL_FAST`, `AI_EFFORT_DEFAULT`, `AI_EFFORT_FAST` and `AI_MAX_OUTPUT_TOKENS` (default 16000).
- 2026-12-08: Gateway `POST /ai/chat` (signed in): streams the reply as Server-Sent Events (`thinking`, `delta`, then `done` with input/output/cache tokens, stop reason, cost estimate and updated quota, or `error`); aborts the upstream request when the client disconnects; prompt caching on the fixed server system prompt and on the conversation; server-side refusal fallback (`server-side-fallback-2026-07-01`, `fallbacks: "default"`).
- 2026-12-08: Gateway `GET /ai/usage`: this month's tokens, quota, remaining tokens, request count and estimated cost for the user's plan.
- 2026-12-08: `ai` Postgres schema (Drizzle) with table `usage_events` (user, model, tier, input/output/cache-write/cache-read tokens, cost estimate in micro-USD, stop reason, aborted, created_at); scripts `db:generate:ai`, `db:migrate:ai`, `db:migrate:billing`; `db:migrate` now applies billing then ai.
- 2026-12-08: Per-plan monthly token quotas (`AI_QUOTA_FREE_TOKENS`, `AI_QUOTA_PRO_TOKENS`, `AI_QUOTA_BUSINESS_TOKENS`, `AI_QUOTA_MAX_TOKENS`; placeholder values 50K / 2M / 5M / 20M, not decided), checked before every Claude call using the user's plan from the billing tables; 429 `ai_quota_exhausted` with plan, quota, usage and reset date.
- 2026-12-08: App Assistant page `/assistant` (sidebar link): streaming chat (fetch + SSE reader, credentials included), Stop button, Escape to stop, Enter to send, Shift+Enter for a new line, model choice (best quality / faster), usage and quota bar, "AI not configured yet" state on 503 and "Monthly quota used up" state on 429.
- 2026-12-08: App `AiProvider` interface (`apps/app/src/lib/ai`) with the `ServerAiProvider` implementation, ready for an on-device `LocalAiProvider` and a hybrid router.
- 2026-12-08: Vitest tests for the AI module with a mocked Anthropic client: streaming relay, client abort cancels upstream, quota enforcement, paid-plan quota, 503 without key or database, usage recording with cost estimate, upstream error mapping before and after the stream starts.
- 2026-12-08: Implementation specs in `docs/specs/`: `README.md` (shared conventions: ids, timestamps, soft delete, event naming, cursor pagination, error codes, mention tokens), `01-rbac-positions.md` (permission catalog, system and custom roles, scoped role assignments to users, groups, positions and departments, departments and positions with reporting lines, access resolution with caching, audit log, access explanations), `02-tasks-projects.md` (projects, workflows, tasks, sub-tasks, relations, comments, activity, list/board/calendar and saved views, notifications inbox, task-from-source hook) and `03-chat.md` (channels, DMs, threads, reactions, edit history, attachments, read state, typing and presence, search hook, message to task, bots and agents), each with Postgres DDL, GraphQL schema, permissions, events, UI, edge cases, test plan and task list.
- 2026-12-08: Architecture documentation: `docs/architecture/README.md` (system diagram, ports, Postgres schema ownership, sign-in, refresh, GraphQL, checkout and webhook flows), eight architecture decision records in `docs/architecture/adr/`, a local development guide, and `CONTRIBUTING.md` (commits and changelog, code style, checks, hooks, migrations, secrets).
- 2026-12-08: Gateway billing module (`apps/api/src/billing`): Stripe Checkout for per-seat subscriptions and one-time purchases, Customer Portal, Stripe Tax (`automatic_tax`, required billing address saved on the customer, tax ID collection), with stripe 23.2.0 pinned to API version 2026-11-18.endive.
- 2026-12-08: Gateway endpoints `GET /billing/plans` (active catalog prices by lookup key, cached 60 s), `GET /billing/me`, `POST /billing/checkout` (`{ lookupKey, seats? }`; subscription or payment mode from the price type; 30-day trial on Pro for a first subscription; 409 when a subscription is already live) and `POST /billing/portal`, documented in OpenAPI.
- 2026-12-08: `POST /billing/webhooks` (public): checks the Stripe signature on the raw request body; fulfils one-time purchases on `checkout.session.completed` / `checkout.session.async_payment_succeeded` based on `payment_status`; syncs subscriptions by re-reading them from Stripe on `customer.subscription.*`, `invoice.paid` and `invoice.payment_failed`; marks refunded and disputed purchases.
- 2026-12-08: `billing` Postgres schema managed by Drizzle ORM 0.45.4 + postgres.js 3.4.10 (drizzle-kit 0.31.11): `customers`, `subscriptions` (status, lookup key, seats, current period end, cancel at period end), `purchases`, `processed_webhook_events`; scripts `db:generate` and `db:migrate`.
- 2026-12-08: `bun run stripe:seed`: idempotently creates Lokkstep Pro ($40/seat/month, 30-day trial), Business ($90 monthly or $960 yearly per seat), Max ($220 monthly or $2,400 yearly per seat) and a placeholder "Lokkstep Setup (TEST)" in a Stripe sandbox (tax code txcd_10000000, prices tax-exclusive); refuses live keys.
- 2026-12-08: App Billing page `/settings/billing` (sidebar and Settings links): Free shown as the current plan when there is no subscription, monthly/yearly toggle with yearly savings, seat count, Subscribe / free-trial buttons, one-time purchases, purchase history, "Manage billing", messages after returning from Checkout that wait for the webhook to confirm, and a "Billing is not configured yet" state on 503.
- 2026-12-08: `apps/api/BILLING.md`: sandbox and restricted-key setup with the permissions needed, webhook setup, seeding, Customer Portal and Stripe Tax registrations, current sandbox state (head office Newark DE, test registrations QC QST + CA simplified GST/HST, verified 100.00 CAD to Montreal = 114.98).
- 2026-12-08: Vitest tests for billing: checkout mode, seats and trial, customer reuse and replacement, 503 when not configured, plan caching, invalid or changed webhook signature returns 400, webhook idempotency, rollback on failure, subscription sync, one-time purchase fulfilment.
- 2026-12-08: Stripe sandbox (Thomaxis Labs account) configured for development: restricted test key (one-time payments + subscriptions templates) stored only in the untracked apps/api/.env, default Customer Portal configuration, Stripe Tax head office and test registrations.
- 2026-12-08: `apps/auth/AGENTS.md`, the coding-agent notes that `next dev` generates for Next.js 16 (kept in git so the tree stays clean when the dev server runs).
- 2026-12-08: Gateway auth: `SessionAuthGuard` accepts the access token from the `lokkstep_session` cookie or an `Authorization: Bearer` header and verifies it with jose 6.3.1 against FusionAuth's JWKS (cached 10 minutes, RS256 only), checking issuer, audience (client id) and expiry; 401 JSON when the token is missing or invalid, 503 when the server is not configured or FusionAuth's keys cannot be loaded.
- 2026-12-08: Gateway `GET /me` (protected) returning `{ id, email, roles }`, documented in OpenAPI with cookie and bearer auth.
- 2026-12-08: Gateway env settings `FUSIONAUTH_URL`, `FUSIONAUTH_ISSUER` (defaults to `FUSIONAUTH_URL`) and `FUSIONAUTH_CLIENT_ID`, with Vitest tests for the guard (valid cookie, valid bearer, missing, expired, wrong audience, unknown signing key, malformed).
- 2026-12-08: Auth front `POST /refresh`: rotates the access token with the refresh_token grant and rewrites the session cookie; answers CORS with credentials only for allowlisted app origins and refuses other origins.
- 2026-12-08: Auth front `/signin?return_to=<url>`, checked against `AUTH_ALLOWED_RETURN_ORIGINS`, kept in a short-lived httpOnly cookie and checked again in /callback before redirecting, so it cannot be used as an open redirect.
- 2026-12-08: Auth front stores the refresh token in a separate host-only httpOnly cookie (`lokkstep_refresh`) that is never shared with the app or the gateway.
- 2026-12-08: Auth front `AUTH_COOKIE_DOMAIN` setting to share the session cookie with sibling subdomains in production (e.g. `.lokkstep.com`); unset locally.
- 2026-12-08: App session gate: on load the app calls the gateway's `GET /me` with credentials (TanStack Query) and shows a loading state; on 401 it tries `POST /refresh` once, then redirects to `/signin?return_to=<current url>`.
- 2026-12-08: App sidebar shows the signed-in user's email and a "Sign out" button that posts a form to the auth front's `/signout`.
- 2026-12-08: `VITE_GATEWAY_URL` (default http://localhost:3000) and `VITE_AUTH_URL` (default http://localhost:3002) in the root `.env.example`.
- 2026-12-08: Auth front logs the OAuth error code, description and reason (never tokens) when FusionAuth refuses a sign-in.
- 2026-12-08: Root dev dependencies @biomejs/biome 2.6.10 and lefthook 2.3.2, with scripts `lint`, `lint:fix`, `format`, `ci:biome`, `deny`, `secrets` and `prepare` (installs the git hooks).
- 2026-12-08: Optional local services in docker/docker-compose.yml behind compose profiles (auth, events, search, aws, mail, observability, secrets, all); the default `docker compose up -d` still starts only postgres and redis.
- 2026-12-08: FusionAuth 1.72.0 (profile auth, port 9011) with its own Postgres 16.16 database and a kickstart file that creates the API key, the "Lokkstep" OAuth application (redirects http://localhost:3002/callback for the auth front and http://localhost:5173/auth/callback, PKCE) and a local admin user from environment variables.
- 2026-12-08: Kafka 4.4.0 in KRaft single-node mode (profile events, port 9092 for the host, kafka:29092 inside compose).
- 2026-12-08: OpenSearch 3.10.1 single node with the analysis-icu plugin, security disabled for local use, 512 MB heap (profile search, ports 9200/9600).
- 2026-12-08: LocalStack 2026.11.2 for S3, SQS, SNS, SES, DynamoDB and KMS (profile aws, port 4566; requires a LocalStack auth token, not verified yet).
- 2026-12-08: Mailpit 1.34.1 email catcher (profile mail, SMTP 1025, web UI 8025).
- 2026-12-08: Grafana LGTM 0.42.0 for OpenTelemetry traces, logs and metrics (profile observability, OTLP 4317/4318, Grafana on 3001).
- 2026-12-08: OpenBao 2.7.3 secrets manager in dev mode (profile secrets, port 8200).
- 2026-12-08: docker/README.md describing every local service, its profile, ports and start/stop commands.
- 2026-12-08: Public marketing website `web/` (`@lokkstep/website`): Next.js 16.5.1 App Router, React 19.3.1, Tailwind CSS 4.3.5, minimal home page, dev/start on port 3003.
- 2026-12-08: API gateway `apps/api` (`@lokkstep/api`): NestJS 12.6.3 (ESM) for desktop and mobile clients in front of the Rust core, env config (`PORT` default 3000, `CORE_API_URL` default http://localhost:8080, `CORS_ORIGINS`), global validation pipe, CORS, OpenAPI docs at `/docs`.
- 2026-12-08: Gateway health endpoints: `GET /health` (gateway status) and `GET /health/core` (probes the Rust API `/ready`, answers 503 with a report when the core is down or unreachable), with Vitest unit tests.
- 2026-12-08: Authentication front `apps/auth` (`@lokkstep/auth`) for authentication.lokkstep.com: Next.js 16.5.1 + Tailwind CSS 4.3.5, OAuth 2.0 Authorization Code + PKCE sign-in against FusionAuth (`/signin`, `/callback`, `/signout`), server-side token exchange, httpOnly session cookie, dev/start on port 3002.
- 2026-12-08: `.env.example` files for `apps/api` and `apps/auth` (FusionAuth URL, client Id, optional client secret, redirect URI).
- 2026-12-08: `.gitattributes` storing all text files with LF line endings (CRLF only for .bat/.cmd/.ps1) and marking binary types, ending "LF will be replaced by CRLF" warnings on Windows.
- 2026-12-08: `.editorconfig` with shared whitespace rules (2 spaces, 4 for Rust, LF, UTF-8).
- 2026-12-08: `rustfmt.toml` (edition and style 2024, stable options only) for consistent Rust formatting.
- 2026-12-08: `deny.toml` cargo-deny policy: RustSec advisories, AGPL-3.0-only compatible license allowlist, crates.io-only sources, no wildcard versions, OpenSSL banned in favour of rustls.
- 2026-12-08: Biome 2.6.10 formatter and linter config (`biome.jsonc`) for apps/** and packages/**, with Solid rules and Tailwind 4 CSS support.
- 2026-12-08: `.gitleaks.toml` secret scanning on top of the default gitleaks rules, allowing only local development placeholders.
- 2026-12-08: lefthook pre-commit hook configuration (`lefthook.yml`) running gitleaks, Biome and rustfmt on staged files.
- 2026-12-08: GitHub Actions CI with SHA-pinned actions: Rust fmt/clippy/test on the whole workspace including the Tauri desktop crate, cargo-deny, Biome + `nx affected` typecheck/build for the web app on Bun 1.4.5, and a gitleaks history scan.
- 2026-12-08: API typed configuration from environment (PORT, DATABASE_URL, REDIS_URL, RUST_LOG, OTEL_EXPORTER_OTLP_ENDPOINT) with clear startup errors that never print connection strings.
- 2026-12-08: API `AppError` type mapping to HTTP JSON errors and GraphQL errors with a stable `code` extension; internal causes are logged, not exposed.
- 2026-12-08: Database migrations with sqlx, applied at startup; first migration enables pgvector and creates the `app_meta` table.
- 2026-12-08: Optional Redis connection (redis 1.8, auto-reconnecting connection manager) from REDIS_URL, checked by `/ready` and the GraphQL `health` query.
- 2026-12-08: OpenTelemetry tracing over OTLP/HTTP when OTEL_EXPORTER_OTLP_ENDPOINT is set (opentelemetry 0.33, tracing-opentelemetry 0.34); plain logs otherwise.
- 2026-12-08: `export-schema` binary writing the GraphQL SDL to `services/api/schema.graphql` for web codegen, with a `--check` mode and a test that fails when the file is outdated.
- 2026-12-08: API tests for config parsing, error mapping, `/health`, `/ready` and the GraphQL health query, run in memory without a database.
- 2026-12-08: Web app routing with @solidjs/router 0.16.3: app shell layout (sidebar + main area), Home, Settings placeholder and 404 pages, lazily loaded.
- 2026-12-08: GraphQL client in the web app: urql (@urql/core 6.0.4, @urql/solid 1.0.1) over HTTP, with graphql-ws 6.5.0 subscriptions wired and ready.
- 2026-12-08: Typed GraphQL codegen (@graphql-codegen/cli 8.0.0, client preset 7.0.1) generating typed documents into apps/web/src/graphql/generated; `bun run codegen` script.
- 2026-12-08: TanStack Query for Solid (@tanstack/solid-query 5.108.7) with an app-wide QueryClientProvider for non-GraphQL data.
- 2026-12-08: UI primitives: @kobalte/core 0.13.15 and a Tailwind-styled Button component (primary, secondary, ghost) in the dark theme.
- 2026-12-08: effect 4.2.1 added to the web app dependencies (not used yet).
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

- 2026-12-08: `README.md` written: logo, status (early development), pillars and their status, what works today, stack, repository layout, getting started, documentation links, license and security reporting.
- 2026-12-08: The desktop crate's `build.rs` declares the app commands so each needs an explicit capability permission; `capabilities/default.json` grants the `ai-local` set to the main window.
- 2026-12-08: Core GraphQL schema now has Mutation and Subscription roots plus the `DateTime` and `JSON` scalars; `services/api/schema.graphql` regenerated.
- 2026-12-08: Core HTTPS clients use rustls with the `ring` provider installed at startup instead of pulling aws-lc-rs.
- 2026-12-08: `BillingModule` exports `BillingDatabase` so the AI module can read the user's plan.
- 2026-12-08: App session helper `refreshSession` is exported; the assistant refreshes an expired session once before giving up.
- 2026-12-08: Root and `apps/api` `.env.example` list `ANTHROPIC_API_KEY` (placeholder), the AI model and effort settings, and the placeholder quotas.
- 2026-12-08: The gateway is created with `rawBody: true` so webhook signatures are checked on the exact bytes received.
- 2026-12-08: `.env.example` and `apps/api/.env.example` list `STRIPE_API_KEY`, `STRIPE_WEBHOOK_SECRET`, `APP_URL` and the gateway's `DATABASE_URL` (placeholders only).
- 2026-12-08: The Settings sidebar link now matches only `/settings` exactly; Billing has its own link.
- 2026-12-08: FusionAuth kickstart sets the default tenant issuer to http://localhost:9011, generates an RSA 2048 RS256 signing key and uses it for the Lokkstep application's access and id tokens (JWT enabled, access tokens 15 minutes, refresh tokens 30 days), so services verify tokens through http://localhost:9011/.well-known/jwks.json.
- 2026-12-08: The Lokkstep FusionAuth application uses the `Compatibility` scope handling policy so access tokens carry the user's email for `GET /me`.
- 2026-12-08: Auth front /callback now also stores the refresh token and returns to the validated `return_to` URL; /signout clears both the session and refresh cookies.
- 2026-12-08: `apps/api/.env.example` sets `CORS_ORIGINS=http://localhost:5173` and documents the FusionAuth verification settings.
- 2026-12-08: docker/README.md and docker-compose comments describe the new kickstart steps and how to reset only the FusionAuth containers and volumes.
- 2026-12-08: The Lokkstep application moved from `apps/web` to `apps/app` and its package was renamed from `@lokkstep/web` to `@lokkstep/app`, so it is no longer confused with the `web/` marketing site; Cargo workspace, Biome, CI and .gitattributes paths updated.
- 2026-12-08: The pre-commit hook now runs the project's own Biome instead of downloading it on each commit.
- 2026-12-08: .env.example now lists placeholder settings for FusionAuth, Kafka, OpenSearch, LocalStack/AWS, SMTP, OpenTelemetry and OpenBao.
- 2026-12-08: Biome accepts NestJS parameter decorators and no longer forces `import type` in apps/api, where dependency injection needs runtime class references.
- 2026-12-08: Root `package.json` workspaces now include `web`; `bun.lock` updated with the Next.js, NestJS, Tailwind CSS and Vitest dependencies.
- 2026-12-08: Replaced the generated Nx Cloud/npm CI workflow with the Bun + Rust workflow above.
- 2026-12-08: Web GraphQL codegen now reads the schema exported by the Rust API (`services/api/schema.graphql`); the hand-written copy in apps/web was removed.
- 2026-12-08: Tauri desktop crate formatted with rustfmt (2024 style); all text files renormalized to LF.
- 2026-12-08: API split into a library plus binaries; graceful shutdown on Ctrl+C/SIGTERM; `/ready` now reports database and Redis status separately.
- 2026-12-08: GraphQL root query type renamed from `QueryRoot` to `Query`, and `health` gained a `redis` field.
- 2026-12-08: Web home page reads API health through the typed GraphQL query instead of a raw fetch, with a "Check again" action.
- 2026-12-08: Web app solid-js upgraded from 1.9.7 to 1.9.20 (required by Kobalte 0.13.15).
- 2026-12-08: Package manager switched from npm to Bun 1.4.5 (`bun.lock` replaces `package-lock.json`).
- 2026-12-08: Root package renamed from `@org/source` to `@lokkstep/source`.
- 2026-12-08: Workspaces set to `apps/*` and `packages/*`.
- 2026-12-08: License set to `AGPL-3.0-only` in `package.json`, `apps/web/package.json` and `Cargo.toml`.
- 2026-12-08: `.gitignore` now ignores Rust build output (`/target`, `/dist`) and local `.env` files.

### Fixed

- 2026-12-08: README logo uses absolute raw URLs so it renders in every GitHub view (including the mobile app), not only on the repository page.
- 2026-12-08: App home page always showed "API unreachable": urql 6 sends short queries as GET, and the API answers GET /graphql with the GraphiQL page. The GraphQL client now always uses POST; the home page also shows the underlying error message and the Redis status.
- 2026-12-08: FusionAuth kickstart now allows the auth front origin (http://localhost:3002) and sends users back to it after logout; sign-in from the auth front was refused with "Invalid origin uri". The running local FusionAuth was updated through its API. Full sign-in, httpOnly session and sign-out verified end to end in a browser.
- 2026-12-08: Auth front build: restored React `className` attributes that the Solid lint rules had rewritten to `class`; Solid rules now apply only to apps/web, React and Next.js rules to web/ and apps/auth.
- 2026-12-08: Web entry point fails with a clear error when `<div id="root">` is missing instead of using a non-null assertion.
- 2026-12-08: Biome formatting applied to remaining web files (imports order, CSS, tsconfig).

### Security

- 2026-12-08: Core CORS is an explicit allowlist from `CORS_ORIGINS` with credentials, replacing the permissive CORS; wildcards are rejected at startup.
- 2026-12-08: Core refuses WebSocket upgrades whose `Origin` is not allowlisted (prevents cross-site WebSocket hijacking with the session cookie).
- 2026-12-08: Core only accepts the session cookie on GET/HEAD or JSON requests (CSRF guard against cross-site form posts); Bearer tokens are unaffected.
- 2026-12-08: Non-members asking for a workspace get NOT_FOUND, the same answer as for a missing workspace, so workspace ids cannot be probed.
- 2026-12-08: Without `ANTHROPIC_API_KEY` (or without `DATABASE_URL` for metering) every `/ai` route answers 503 before authentication and the gateway still boots; the key is passed only explicitly to the SDK and is never logged.
- 2026-12-08: Clients cannot send `system`-role messages or replace the server system prompt; their optional instructions are appended after it and cannot override it; replies are rendered as plain text in the app.
- 2026-12-08: Anthropic receives only a SHA-256 hash of the user id in `metadata.user_id`; Claude API errors are mapped to stable codes without exposing credentials.
- 2026-12-08: Billing uses a restricted Stripe key read from the environment and never logged; without a key or database every `/billing` route answers 503 and the gateway still starts.
- 2026-12-08: Webhooks are refused (400) without a valid Stripe signature, and each Stripe event is applied at most once (event id stored in the same transaction as its changes).
- 2026-12-08: Checkout accepts only the catalog's lookup keys, so a client cannot buy an arbitrary price on the Stripe account.
- 2026-12-08: Gateway CORS sends credentials only to the explicit `CORS_ORIGINS` list; with an empty list any origin may call but without cookies, instead of reflecting every origin with credentials allowed.
- 2026-12-08: Session tokens are verified by signature (RS256 via JWKS), issuer, audience and expiry before any protected gateway route runs.

### Removed

- 2026-12-08: The generated Nx template README.

## [0.0.0] - 2026-12-08

### Added

- Initial commit (`dc3273f`): empty Nx 24.1 workspace with npm, TypeScript and Prettier, an empty `packages/` folder, and editor/agent configs (`CLAUDE.md`, `AGENTS.md`, `.cursor`, `.codex`, `.gemini`, `.opencode`, `.vscode`).
