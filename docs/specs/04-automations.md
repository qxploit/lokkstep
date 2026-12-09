# 04 - Automations

Status: ready for implementation once phase 1 and spec 01 tasks R1 to R3 are
merged. Lokkstep actions on tasks and chat need spec 02 T2 and spec 03 C2;
the AI step needs the gateway internal AI endpoint (task AU9) and, for
customer keys, the key vault of spec 05 (AG2); the code step needs the
sandbox runner (AU7).
Conventions: see [README.md](README.md).

## 1. Goals

1. **Workflow automations built in-house**, inside the Rust core
   (`services/api/src/automations/`), with no third-party workflow engine.
2. **Triggers**: any Lokkstep domain event from the `domain_events` outbox
   (with a filter), cron schedules with a time zone, incoming webhooks
   (signed), inbound email to a per-trigger address, forms (internal or
   public), and manual runs.
3. **Steps**: Lokkstep actions (create task, post message, update a field,
   ...), HTTP requests, conditions (if / else, switch), loops (for each),
   delays (duration or until a date), transforms (set data), an **AI step**
   (summarize, classify, extract, draft) metered on the plan quota or the
   customer's own key, a **code step** (JavaScript) in an isolated sandbox
   with CPU, memory and time limits, and **connector** actions through a
   connectors framework.
4. **Editors**: a visual canvas (nodes and edges, inspector panel, live
   validation, test runs) and **"Describe it"**: the user writes what they
   want and the AI produces a draft graph they review before saving.
5. **Durable execution engine**: runs and step runs persisted in Postgres,
   at-least-once steps made safe by idempotency keys, retries with
   exponential backoff and jitter, timeouts per step, concurrency limits per
   workspace and per automation, delays that survive restarts.
6. **Observability**: run history with every step's input, output, logs,
   duration and error, with **redaction** of secrets and marked fields, and
   retention per plan.
7. **Versioning**: every publish creates an immutable version; rollback
   publishes an older version again; runs always reference the version they
   started with.
8. **Limits and cost**: runs, steps, code CPU time, HTTP calls, active
   automations and schedule frequency per plan, metered monthly per
   workspace.
9. **Secrets** stored encrypted and referenced by name (`secrets.NAME`),
   never shown again, never written to run data.

## 2. Non-goals (this version)

- Sub-workflows (an automation calling another one as a step); an HTTP step
  to another automation's webhook covers the need for now.
- Code steps in languages other than JavaScript (Python is open question Q3).
- Synchronous webhook responses built by the workflow (the webhook answers
  `202` with the run id; Q4).
- A public marketplace of community connectors or templates.
- Human approval steps inside automations (agents have approvals, spec 05;
  Q5 for automations).
- Polling triggers on third-party systems (connectors may declare them; the
  framework ships webhook-style connector triggers only).
- Running automations on customer infrastructure (self-hosted runners).
- Cross-workspace automations.

## 3. User stories

| # | As | I want to | So that |
| --- | --- | --- | --- |
| U1 | member | create "when a task in ENG moves to Done, post in #releases" from a template | the team sees shipped work without manual posts |
| U2 | member | run a weekly digest every Monday at 9:00 in Montreal time | the schedule follows my time zone and daylight saving |
| U3 | developer | receive signed webhooks from our CI and create a task when a build fails | failures become tracked work |
| U4 | support lead | send emails to `a-xxxx@in.lokkstep.com` and have the AI classify them into tasks per category | the inbox is triaged automatically |
| U5 | member | publish a public form that creates a task in a project | outsiders can request work without an account |
| U6 | member | write "every Friday summarize the done tasks of ENG and post it in #eng" and get a ready graph | I do not learn the editor first |
| U7 | member | add a JavaScript step that reshapes the webhook payload | odd payloads do not block me |
| U8 | member | see each run, open a failed step, read its input, output and error, and retry from that step | I debug without guessing |
| U9 | admin | store an API token once as a secret and use it in HTTP headers without anyone seeing it again | credentials do not leak through run history |
| U10 | member | roll back to yesterday's version after a bad edit | mistakes are cheap |
| U11 | admin | see how many runs and code seconds the workspace used this month against the plan | no surprise limits |
| U12 | admin | pause every automation of a person who left | nothing runs under an absent owner |
| U13 | member | loop over the 30 tasks returned by a search and update each | bulk work without scripts |
| U14 | member | wait 2 days after a task is created and remind the assignee if it is still open | follow-ups happen |

## 4. Concepts and rules

- **Automation**: a named workflow in a workspace with an owner, a status
  (`draft`, `active`, `paused`, `error_paused`), an editable **draft graph**
  and zero or more **published versions**. Exactly one version is current
  when the automation is active.
- **Graph** (`AutomationGraph`, JSON, schema version `1`): nodes and edges.
  Nodes have a stable `key` (`^[a-z][a-z0-9_]{0,47}$`, unique in the graph),
  a `type`, a `config` object validated against the node type's JSON
  Schema, a `position` (canvas only) and an optional `retry` / `timeout`
  override. Edges connect `(from_key, from_port)` to `to_key`; ports are
  `next` for plain steps, `true` / `false` for conditions, case names for
  switch, `each` / `done` for loops, `error` for an optional error branch on
  any step.
- **Triggers** are nodes of kind `trigger.*`; a graph has 1 to 5 triggers,
  all leading into the step graph. The trigger output is available to every
  step as `trigger` (with `trigger.key` saying which one fired).
- **Node types** (registry in `automations/nodes/`):

  | Type | Purpose |
  | --- | --- |
  | `trigger.event` | Domain event kinds (glob allowed: `task.*`) plus an optional CEL filter on the payload |
  | `trigger.schedule` | Cron (5 fields) and IANA time zone, or a simple interval (every N minutes / hours / days) |
  | `trigger.webhook` | Unique URL, signature verification preset, optional JSON Schema for the body |
  | `trigger.email` | Unique inbound address, sender allowlist, attachment handling |
  | `trigger.form` | Field list, visibility (workspace members or public), success message |
  | `trigger.manual` | Run button and API, with an input schema |
  | `action.<module>.<name>` | Lokkstep actions from the action registry (section 9) |
  | `http.request` | Method, URL, headers, query, body (JSON, form, text), auth from a secret or a connection |
  | `logic.condition` | CEL boolean, ports `true` / `false` |
  | `logic.switch` | CEL value matched against cases, `default` |
  | `logic.loop` | For each item of a CEL list, sequential or parallel (max 10), port `each` runs the body, `done` continues with collected outputs |
  | `logic.delay` | Duration (1 s to 30 days) or until a CEL timestamp |
  | `data.transform` | Object of CEL expressions producing a new value |
  | `logic.stop` | End the run as succeeded or failed with a message |
  | `ai.summarize`, `ai.classify`, `ai.extract`, `ai.draft` | AI step (section 11) |
  | `code.javascript` | Code step (section 12) |
  | `connector.<id>.<action>` | Connector action (section 13) |

- **Expressions**: values in configs are either literals or expressions
  written `{{ ... }}` in strings (interpolation) or a whole value
  `{"$expr": "..."}`. The language is **CEL** (Common Expression Language):
  side-effect free, bounded, typed, with no loops; a Rust CEL interpreter is
  picked in task AU2 (candidate: `cel-interpreter`), wrapped behind
  `automations::expr` so it can be replaced. Available variables: `trigger`,
  `steps.<key>.output`, `loop.item`, `loop.index`, `run.id`,
  `run.started_at`, `automation.id`, `workspace.id`, `env.now`. Added
  functions: `json(s)`, `string(x)`, `lower`, `upper`, `trim`, `split`,
  `join`, `date(s)`, `format_date(ts, pattern, tz)`, `add_duration`,
  `markdown_to_text`. Evaluation limits: 10 ms and 1 MB result per
  expression (`EXPRESSION_LIMIT`).
- **Secrets** are never CEL variables. They appear only in fields marked
  `secret_ref` in a node schema (HTTP header values, auth configs,
  connector credentials), written `{{ secrets.NAME }}`; the engine resolves
  them at the last moment in the step executor and redacts them from stored
  input, output, logs and errors.
- **Run identity (`run_as`)**: every automation runs as a principal whose
  permissions are checked at **each step** (never cached across steps longer
  than the run's authorization epoch):
  - `owner` (default): the automation owner, with their current
    permissions. If the owner leaves the workspace or loses
    `automation:run`, active automations are set to `error_paused`
    (`OWNER_INACTIVE`).
  - `service`: a dedicated bot user (`users.kind = 'bot'`, spec 03) created
    for the automation, with no permissions except those granted to it
    through spec 01 role assignments. Choosing `service` requires
    `automation:manage_service_identity`; granting it roles follows the
    normal `roles:assign` rules (no escalation).
  Actions write `actor_user_id` = the run identity and carry `{ "via":
  "automation", "automation_id", "run_id" }` in their event payloads, so
  activity feeds show "Ana via Weekly digest".
- **Versions**: `publishAutomation` validates the draft, freezes it into a
  new `automation_versions` row (`number` = previous + 1), makes it current,
  and (re)creates trigger registrations (schedule rows, webhook tokens,
  email addresses, form tokens) for that version. Trigger tokens survive
  publishes when the trigger node `key` is unchanged, so URLs and addresses
  stay stable. **Rollback** to version N copies its graph into a new version
  N' (history stays linear and auditable) and copies it into the draft.
- **Runs**: a run belongs to one version. States: `queued`, `running`,
  `waiting` (delay or retry backoff), `succeeded`, `failed`, `canceled`,
  `timed_out`, `skipped` (trigger matched but the run identity cannot see
  the subject, or a concurrency policy dropped it). Run time limit: plan
  value (default 24 h of wall time excluding delays; delays count toward a
  30-day hard ceiling).
- **Concurrency**: per workspace `max_concurrent_runs` (plan) and per
  automation `max_concurrency` (1 to plan max, default 5) with an overflow
  policy `queue` (default), `drop_new` or `cancel_oldest`. Queued runs wait
  in `queued` state; the scheduler starts them in `created_at` order.
- **Loop prevention**: events produced by a run carry `origin.run_id` and
  `origin.depth` (`depth` = triggering run depth + 1). An event trigger
  ignores events with `depth >= 5` (`CHAIN_TOO_DEEP`, recorded as a skipped
  run once per automation per hour) and, unless `allow_self_trigger` is
  set, events whose `origin.automation_id` is itself.
- **Limits per graph**: 200 nodes, 400 edges, 5 triggers, graph JSON 512 KB,
  loops nested at most 3 deep (`GRAPH_INVALID` with details), loop items
  per loop capped by plan (section 16).

## 5. Data model (Postgres DDL)

Migrations: `automations_core` (AU1), `automations_triggers` (AU4),
`automations_secrets_connectors` (AU6), `automations_usage` (AU10).

Note: the merged phase 1 `domain_events` table is `(id UUID, workspace_id
UUID NULL, kind TEXT, payload JSONB, created_at TIMESTAMPTZ)`. This spec uses
those names (`kind`, `created_at`), not the README's assumed `event_type` /
`occurred_at`.

```sql
-- Automations core: workflows, versions, runs, step runs, job queue.
-- A run is pinned to the version it started with, so editing or rolling
-- back never changes a run in progress.

CREATE TYPE automation_status AS ENUM ('draft', 'active', 'paused', 'error_paused');
CREATE TYPE automation_run_as AS ENUM ('owner', 'service');
CREATE TYPE automation_overflow AS ENUM ('queue', 'drop_new', 'cancel_oldest');
CREATE TYPE automation_run_status AS ENUM
    ('queued', 'running', 'waiting', 'succeeded', 'failed', 'canceled', 'timed_out', 'skipped');
CREATE TYPE automation_step_status AS ENUM
    ('pending', 'running', 'waiting', 'succeeded', 'failed', 'skipped', 'canceled');

CREATE TABLE automations (
    id                 UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id       UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name               TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    description        TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 2000),
    owner_id           TEXT NOT NULL REFERENCES users(id),
    status             automation_status NOT NULL DEFAULT 'draft',
    -- Why the engine paused it ('OWNER_INACTIVE', 'TOO_MANY_FAILURES', ...).
    status_reason      TEXT,
    run_as             automation_run_as NOT NULL DEFAULT 'owner',
    -- Bot user for run_as = 'service' (users.kind = 'bot').
    service_user_id    TEXT REFERENCES users(id),
    draft_graph        JSONB NOT NULL,
    current_version_id UUID,
    max_concurrency    SMALLINT NOT NULL DEFAULT 5 CHECK (max_concurrency BETWEEN 1 AND 100),
    overflow           automation_overflow NOT NULL DEFAULT 'queue',
    allow_self_trigger BOOLEAN NOT NULL DEFAULT false,
    -- Consecutive failed runs; 10 in a row sets error_paused (TOO_MANY_FAILURES).
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    -- Origin when created from a template or by the AI builder.
    template_key       TEXT,
    created_by         TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at         TIMESTAMPTZ,
    deleted_by         TEXT REFERENCES users(id) ON DELETE SET NULL,
    version            INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    CHECK ((run_as = 'service') = (service_user_id IS NOT NULL)),
    CHECK (octet_length(draft_graph::text) <= 524288)
);
CREATE INDEX automations_list ON automations (workspace_id, updated_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX automations_owner ON automations (workspace_id, owner_id) WHERE deleted_at IS NULL;

CREATE TABLE automation_versions (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL,
    automation_id UUID NOT NULL,
    number        INTEGER NOT NULL CHECK (number >= 1),
    graph         JSONB NOT NULL,                -- immutable after insert
    -- SHA-256 of the canonical graph JSON; publishing an identical graph is a no-op.
    graph_sha256  BYTEA NOT NULL,
    note          TEXT NOT NULL DEFAULT '' CHECK (char_length(note) <= 500),
    -- Set when this version was created by rolling back to an older one.
    restored_from_version_id UUID REFERENCES automation_versions(id),
    published_by  TEXT REFERENCES users(id) ON DELETE SET NULL,
    published_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (automation_id, number),
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, automation_id) REFERENCES automations (workspace_id, id) ON DELETE CASCADE
);
ALTER TABLE automations ADD CONSTRAINT automations_current_version_fk
    FOREIGN KEY (workspace_id, current_version_id) REFERENCES automation_versions (workspace_id, id);

CREATE TABLE automation_runs (
    id             UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id   UUID NOT NULL,
    automation_id  UUID NOT NULL,
    version_id     UUID NOT NULL,
    trigger_key    TEXT NOT NULL,
    -- 'event' | 'schedule' | 'webhook' | 'email' | 'form' | 'manual' | 'retry' | 'test'
    trigger_kind   TEXT NOT NULL,
    -- Dedupe of trigger deliveries: event id, schedule slot, webhook delivery id...
    trigger_dedupe_key TEXT NOT NULL,
    status         automation_run_status NOT NULL DEFAULT 'queued',
    status_reason  TEXT,
    -- Trigger output after redaction. Large values (> 256 KB) live in object
    -- storage and this column holds {"$blob": "<storage key>", "size": n}.
    trigger_data   JSONB NOT NULL DEFAULT '{}'::jsonb,
    -- Final output (value of the last step, or logic.stop message).
    output         JSONB,
    error          JSONB,                       -- {code, message, step_key}
    run_as_user_id TEXT NOT NULL REFERENCES users(id),
    started_by     TEXT REFERENCES users(id) ON DELETE SET NULL,   -- manual / test / retry
    -- Loop prevention (section 4).
    origin_depth   SMALLINT NOT NULL DEFAULT 0,
    parent_run_id  UUID REFERENCES automation_runs(id),            -- retry of a failed run
    is_test        BOOLEAN NOT NULL DEFAULT false,
    queued_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    started_at     TIMESTAMPTZ,
    finished_at    TIMESTAMPTZ,
    -- Hard deadline (plan limit); the reaper times out runs past it.
    deadline_at    TIMESTAMPTZ NOT NULL,
    -- Cost counters, updated as steps finish.
    step_count     INTEGER NOT NULL DEFAULT 0,
    code_cpu_ms    INTEGER NOT NULL DEFAULT 0,
    http_calls     INTEGER NOT NULL DEFAULT 0,
    ai_tokens      BIGINT NOT NULL DEFAULT 0,
    -- When run data (inputs, outputs, logs) was purged by retention.
    data_purged_at TIMESTAMPTZ,
    UNIQUE (workspace_id, id),
    UNIQUE (automation_id, trigger_key, trigger_dedupe_key),
    FOREIGN KEY (workspace_id, automation_id) REFERENCES automations (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, version_id) REFERENCES automation_versions (workspace_id, id)
);
-- Run history per automation, newest first.
CREATE INDEX automation_runs_history ON automation_runs (automation_id, queued_at DESC);
-- Workspace-wide run list with status filter.
CREATE INDEX automation_runs_workspace ON automation_runs (workspace_id, status, queued_at DESC);
-- Concurrency accounting and queued-run promotion.
CREATE INDEX automation_runs_active ON automation_runs (workspace_id, automation_id, status)
    WHERE status IN ('queued', 'running', 'waiting');
-- Reaper.
CREATE INDEX automation_runs_deadline ON automation_runs (deadline_at)
    WHERE status IN ('running', 'waiting');
-- Retention purge.
CREATE INDEX automation_runs_retention ON automation_runs (workspace_id, finished_at)
    WHERE data_purged_at IS NULL AND finished_at IS NOT NULL;

-- One row per execution of a node in a run. Loop bodies get one row per
-- iteration (iteration_path = '3' or '3.1' for nested loops).
CREATE TABLE automation_step_runs (
    id             UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id   UUID NOT NULL,
    run_id         UUID NOT NULL,
    node_key       TEXT NOT NULL,
    node_type      TEXT NOT NULL,
    iteration_path TEXT NOT NULL DEFAULT '',
    status         automation_step_status NOT NULL DEFAULT 'pending',
    attempt        SMALLINT NOT NULL DEFAULT 0,
    -- run_id:node_key:iteration_path, sent downstream as the idempotency key.
    idempotency_key TEXT NOT NULL,
    input          JSONB,                       -- resolved config, redacted
    output         JSONB,                       -- redacted; $blob when large
    logs           TEXT CHECK (octet_length(logs) <= 65536),
    error          JSONB,                       -- {code, message, retryable, details}
    next_attempt_at TIMESTAMPTZ,
    started_at     TIMESTAMPTZ,
    finished_at    TIMESTAMPTZ,
    duration_ms    INTEGER,
    UNIQUE (run_id, node_key, iteration_path),
    FOREIGN KEY (workspace_id, run_id) REFERENCES automation_runs (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX automation_step_runs_run ON automation_step_runs (run_id, started_at);

-- Durable job queue of the engine. One job = "advance this run" or "execute
-- this step attempt". Claimed with FOR UPDATE SKIP LOCKED; a lease that is
-- not renewed makes the job claimable again (worker crash).
CREATE TYPE automation_job_kind AS ENUM ('start_run', 'execute_step', 'resume_run', 'finish_run');
CREATE TABLE automation_jobs (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    run_id        UUID NOT NULL REFERENCES automation_runs(id) ON DELETE CASCADE,
    step_run_id   UUID REFERENCES automation_step_runs(id) ON DELETE CASCADE,
    kind          automation_job_kind NOT NULL,
    run_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    leased_until  TIMESTAMPTZ,
    leased_by     TEXT,                        -- worker id (host:pid:n)
    claims        INTEGER NOT NULL DEFAULT 0,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX automation_jobs_due ON automation_jobs (run_at) WHERE leased_until IS NULL;
CREATE INDEX automation_jobs_leased ON automation_jobs (leased_until) WHERE leased_until IS NOT NULL;
-- At most one pending job per step run.
CREATE UNIQUE INDEX automation_jobs_step_unique ON automation_jobs (step_run_id) WHERE step_run_id IS NOT NULL;

-- Receipts of Lokkstep actions executed by steps: a retried step with the
-- same idempotency key returns the stored result instead of acting twice.
CREATE TABLE automation_action_receipts (
    idempotency_key TEXT PRIMARY KEY,
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    action          TEXT NOT NULL,
    result          JSONB NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX automation_action_receipts_age ON automation_action_receipts (created_at);

-- Append-only audit of sensitive module operations (automations, agents,
-- cloud, docs sharing). Created here because this module ships first;
-- specs 05, 06 and 07 add rows with their own `module` value. Never purged
-- by the soft-delete purge job (same rule as authz_audit_log).
CREATE TABLE module_audit_log (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID REFERENCES workspaces(id) ON DELETE CASCADE,  -- NULL: platform-level entry
    occurred_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    module        TEXT NOT NULL CHECK (module ~ '^[a-z][a-z_]{1,31}$'),   -- 'automations'
    action        TEXT NOT NULL CHECK (action ~ '^[a-z][a-z_.]{1,63}$'), -- 'automation.published'
    actor_user_id TEXT,                    -- NULL = the system
    -- 'automation' | 'secret' | 'connection' | 'agent' | 'domain' | 'doc' ...
    subject_type  TEXT NOT NULL,
    subject_id    TEXT NOT NULL,
    -- Before/after values (never secret values), reason, ip hash, user agent.
    details       JSONB NOT NULL DEFAULT '{}'::jsonb,
    request_id    TEXT
);
CREATE INDEX module_audit_by_time ON module_audit_log (workspace_id, occurred_at DESC, id DESC);
CREATE INDEX module_audit_by_subject ON module_audit_log (subject_type, subject_id, occurred_at DESC);
```

```sql
-- Trigger registrations, derived from the current version on publish.

CREATE TABLE automation_event_subscriptions (
    workspace_id  UUID NOT NULL,
    automation_id UUID NOT NULL,
    trigger_key   TEXT NOT NULL,
    -- Exact kinds ('task.created') and prefixes ('task.' for 'task.*').
    kind_exact    TEXT[] NOT NULL DEFAULT '{}',
    kind_prefixes TEXT[] NOT NULL DEFAULT '{}',
    filter_cel    TEXT,
    PRIMARY KEY (automation_id, trigger_key),
    FOREIGN KEY (workspace_id, automation_id) REFERENCES automations (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX automation_event_subscriptions_ws ON automation_event_subscriptions (workspace_id);

-- Position of the event matcher in domain_events (one row per consumer).
CREATE TABLE automation_event_cursor (
    consumer      TEXT PRIMARY KEY,           -- 'automations.matcher'
    last_created_at TIMESTAMPTZ NOT NULL,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE automation_schedules (
    workspace_id  UUID NOT NULL,
    automation_id UUID NOT NULL,
    trigger_key   TEXT NOT NULL,
    cron          TEXT,                        -- 5 fields
    interval_seconds INTEGER CHECK (interval_seconds IS NULL OR interval_seconds >= 60),
    time_zone     TEXT NOT NULL DEFAULT 'UTC', -- IANA name, validated with chrono-tz
    next_run_at   TIMESTAMPTZ NOT NULL,
    last_run_at   TIMESTAMPTZ,
    PRIMARY KEY (automation_id, trigger_key),
    FOREIGN KEY (workspace_id, automation_id) REFERENCES automations (workspace_id, id) ON DELETE CASCADE,
    CHECK ((cron IS NULL) <> (interval_seconds IS NULL))
);
CREATE INDEX automation_schedules_due ON automation_schedules (next_run_at);

-- Stable public tokens for webhooks, inbound email and forms. Survive
-- publishes while the trigger key is unchanged; rotated on request.
CREATE TYPE automation_endpoint_kind AS ENUM ('webhook', 'email', 'form');
CREATE TABLE automation_endpoints (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL,
    automation_id UUID NOT NULL,
    trigger_key   TEXT NOT NULL,
    kind          automation_endpoint_kind NOT NULL,
    -- 32 random bytes, base32 lowercase: URL path, email local part, form path.
    token         TEXT NOT NULL UNIQUE,
    -- Webhook HMAC secret, encrypted (section 14); never returned after creation/rotation.
    signing_secret_ciphertext BYTEA,
    -- 'lokkstep_hmac' | 'github' | 'stripe' | 'shared_header' | 'none' (only with IP allowlist)
    verification  TEXT NOT NULL DEFAULT 'lokkstep_hmac',
    ip_allowlist  CIDR[] NOT NULL DEFAULT '{}',
    -- Public forms: anyone with the link; otherwise workspace members only.
    is_public     BOOLEAN NOT NULL DEFAULT false,
    disabled_at   TIMESTAMPTZ,
    rotated_at    TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (automation_id, trigger_key),
    FOREIGN KEY (workspace_id, automation_id) REFERENCES automations (workspace_id, id) ON DELETE CASCADE
);

-- Replay protection for webhooks: one row per accepted delivery, kept 7 days.
CREATE TABLE automation_webhook_receipts (
    endpoint_id   UUID NOT NULL REFERENCES automation_endpoints(id) ON DELETE CASCADE,
    delivery_key  TEXT NOT NULL,              -- provider delivery id, or sha256(signature)
    received_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    run_id        UUID,
    PRIMARY KEY (endpoint_id, delivery_key)
);
CREATE INDEX automation_webhook_receipts_age ON automation_webhook_receipts (received_at);

-- Form submissions (also the trigger data of the run).
CREATE TABLE automation_form_submissions (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    endpoint_id   UUID NOT NULL REFERENCES automation_endpoints(id) ON DELETE CASCADE,
    submitted_by  TEXT REFERENCES users(id) ON DELETE SET NULL,  -- NULL for public visitors
    data          JSONB NOT NULL,
    -- SHA-256 of the client IP with a daily salt (rate limiting, abuse), never the IP itself.
    ip_hash       BYTEA,
    run_id        UUID,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX automation_form_submissions_endpoint ON automation_form_submissions (endpoint_id, created_at DESC);
```

```sql
-- Secrets, connectors and connections.

CREATE TABLE workspace_secrets (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name          TEXT NOT NULL CHECK (name ~ '^[A-Z][A-Z0-9_]{0,63}$'),
    description   TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    -- Envelope encryption (section 14): data key encrypted by the KEK, value by the data key.
    wrapped_dek   BYTEA NOT NULL,
    ciphertext    BYTEA NOT NULL,
    kek_id        TEXT NOT NULL,              -- KEK version, for rotation
    -- Last 4 characters, shown as ••••abcd.
    value_hint    TEXT NOT NULL,
    created_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at  TIMESTAMPTZ,
    deleted_at    TIMESTAMPTZ
);
CREATE UNIQUE INDEX workspace_secrets_name ON workspace_secrets (workspace_id, name) WHERE deleted_at IS NULL;

-- Which automation versions reference which secrets (for "used by" and to
-- block deleting a secret that an active version needs).
CREATE TABLE automation_secret_refs (
    workspace_id UUID NOT NULL,
    version_id   UUID NOT NULL REFERENCES automation_versions(id) ON DELETE CASCADE,
    secret_name  TEXT NOT NULL,
    PRIMARY KEY (version_id, secret_name)
);
CREATE INDEX automation_secret_refs_name ON automation_secret_refs (workspace_id, secret_name);

-- A connection = credentials for one connector (OAuth tokens or API key),
-- shared in the workspace or private to its creator.
CREATE TYPE connection_visibility AS ENUM ('workspace', 'private');
CREATE TABLE connector_connections (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    connector_id  TEXT NOT NULL,              -- 'http_basic', 'github', ...
    name          TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    visibility    connection_visibility NOT NULL DEFAULT 'private',
    -- Account label from the provider ("acme-org"), for display only.
    external_account TEXT,
    wrapped_dek   BYTEA NOT NULL,
    ciphertext    BYTEA NOT NULL,             -- JSON credentials
    kek_id        TEXT NOT NULL,
    scopes        TEXT[] NOT NULL DEFAULT '{}',
    expires_at    TIMESTAMPTZ,                -- access token expiry (refreshed by the framework)
    status        TEXT NOT NULL DEFAULT 'ok', -- 'ok' | 'needs_reauth' | 'revoked'
    created_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at    TIMESTAMPTZ
);
CREATE INDEX connector_connections_ws ON connector_connections (workspace_id, connector_id) WHERE deleted_at IS NULL;

-- OAuth state for connection flows (10 minutes).
CREATE TABLE connector_oauth_states (
    state         TEXT PRIMARY KEY,           -- 32 random bytes
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    user_id       TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    connector_id  TEXT NOT NULL,
    pkce_verifier_ciphertext BYTEA NOT NULL,
    return_to     TEXT NOT NULL,
    expires_at    TIMESTAMPTZ NOT NULL
);
```

```sql
-- Metering per workspace per month (UTC), updated as runs finish.
CREATE TABLE automation_usage_monthly (
    workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    month          DATE NOT NULL CHECK (extract(day FROM month) = 1),
    runs           INTEGER NOT NULL DEFAULT 0,
    step_executions BIGINT NOT NULL DEFAULT 0,
    code_cpu_ms    BIGINT NOT NULL DEFAULT 0,
    http_calls     BIGINT NOT NULL DEFAULT 0,
    ai_tokens      BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (workspace_id, month)
);
```

Retention: run data (`trigger_data`, step `input` / `output` / `logs`, form
submission `data`, blobs) is purged after the plan's retention (section
16); the run rows and step statuses stay for one year, then are deleted.
`automation_versions` are kept while the automation exists.

## 6. Permissions

Declared in `services/api/src/automations/permissions.rs`:

| Permission | Scopes | Flags | Meaning |
| --- | --- | --- | --- |
| `automation:view` | workspace, resource(automation) | | See automations, their graphs and versions |
| `automation:create` | workspace | | Create automations (creator becomes owner) |
| `automation:update` | workspace, resource(automation) | | Edit the draft, settings, test steps |
| `automation:publish` | workspace, resource(automation) | | Publish, roll back, pause, resume |
| `automation:run` | workspace, resource(automation) | | Run manually; also required of the owner for the automation to keep running |
| `automation:delete` | workspace, resource(automation) | | Delete |
| `automation:view_runs` | workspace, resource(automation) | | See run history, statuses, errors and redacted data |
| `automation:manage_any` | workspace | crosses_private | Pause, transfer ownership and delete any automation, including private ones |
| `automation:manage_service_identity` | workspace | sensitive | Switch an automation to a service identity |
| `secret:manage` | workspace | sensitive | Create, replace and delete workspace secrets |
| `secret:use` | workspace | | Reference existing secrets in automations |
| `connection:manage` | workspace | | Create and delete connector connections (own); share them with the workspace |
| `connection:use_shared` | workspace | | Use workspace-shared connections in automations |

Rules:

- An automation is a private resource of its owner unless shared: the
  owner is implicit `automation_editor` (membership provider over
  `automations.owner_id` plus `automation_collaborators`, added in AU1 as
  `(automation_id, user_id, role 'editor' | 'viewer')`). Workspace-level
  `automation:view` from the member role applies to automations marked
  `shared_with_workspace = true` (column added in AU1, default true).
- Publishing re-checks the publisher's rights over everything the graph
  references: `secret:use` for each secret, `connection:use_shared` (or
  ownership) for each connection, and for `run_as = owner` the
  publisher must be the owner or hold `automation:manage_any`. Ownership
  transfer requires the new owner to accept (`acceptAutomationOwnership`),
  so nobody can make a workflow run under someone else's identity.
- At runtime every Lokkstep action checks the permission it needs as the
  run identity (`action:create_task` requires `task:create` on the target
  project, etc.). A denied step fails with `STEP_FORBIDDEN` (not
  retryable).
- Event triggers deliver an event only if the run identity can see its
  subject (`ScopeResolver` view permission of the aggregate); otherwise the
  run is recorded as `skipped` only in debug mode (not stored by default,
  so private activity is not revealed by run history).

System role mapping (added to spec 01 table 5.3):

| Permission | owner | admin | member |
| --- | --- | --- | --- |
| automation:view, automation:create, automation:view_runs, automation:run, secret:use, connection:manage, connection:use_shared | yes | yes | yes |
| automation:update, automation:publish, automation:delete (on own or shared-as-editor automations: through `automation_editor`) | yes | yes | yes |
| automation:manage_any, automation:manage_service_identity, secret:manage | yes | yes | |

Implicit resource roles: `automation_editor` (automation:view, update,
publish, run, delete, view_runs), `automation_viewer` (automation:view,
view_runs).

## 7. GraphQL schema additions

```graphql
enum AutomationStatus { DRAFT ACTIVE PAUSED ERROR_PAUSED }
enum AutomationRunAs { OWNER SERVICE }
enum AutomationOverflow { QUEUE DROP_NEW CANCEL_OLDEST }
enum AutomationRunStatus { QUEUED RUNNING WAITING SUCCEEDED FAILED CANCELED TIMED_OUT SKIPPED }
enum AutomationStepStatus { PENDING RUNNING WAITING SUCCEEDED FAILED SKIPPED CANCELED }
enum ConnectionVisibility { WORKSPACE PRIVATE }

type Automation {
  id: ID!
  name: String!
  description: String!
  owner: User!
  status: AutomationStatus!
  statusReason: String
  runAs: AutomationRunAs!
  serviceUser: User
  "Draft graph (AutomationGraph v1 JSON)."
  draftGraph: JSON!
  "True when the draft differs from the current version."
  hasUnpublishedChanges: Boolean!
  currentVersion: AutomationVersion
  versions(first: Int, after: String): AutomationVersionConnection!
  maxConcurrency: Int!
  overflow: AutomationOverflow!
  sharedWithWorkspace: Boolean!
  collaborators: [AutomationCollaborator!]!
  "Public URLs and addresses of webhook, email and form triggers of the current version."
  endpoints: [AutomationEndpoint!]!
  lastRun: AutomationRun
  "Runs in the last 30 days by status, for the list sparkline."
  runStats: AutomationRunStats!
  viewerPermissions: [String!]!
  createdAt: DateTime!
  updatedAt: DateTime!
  version: Int!
}

type AutomationCollaborator { user: User!  role: String! }   # "editor" | "viewer"
type AutomationRunStats { succeeded: Int!  failed: Int!  skipped: Int!  running: Int! }

type AutomationVersion {
  id: ID!
  number: Int!
  graph: JSON!
  note: String!
  restoredFrom: AutomationVersion
  publishedBy: User
  publishedAt: DateTime!
}

type AutomationEndpoint {
  id: ID!
  triggerKey: String!
  kind: String!                    # "webhook" | "email" | "form"
  "Webhook URL, form URL, or inbound email address."
  address: String!
  verification: String!
  isPublic: Boolean!
  disabled: Boolean!
  rotatedAt: DateTime
}
"Returned once, after creation or rotation."
type AutomationEndpointSecret { endpoint: AutomationEndpoint!  signingSecret: String! }

type AutomationRun {
  id: ID!
  automation: Automation!
  version: AutomationVersion!
  triggerKey: String!
  triggerKind: String!
  status: AutomationRunStatus!
  statusReason: String
  "Redacted. Null after retention purge or without automation:view_runs."
  triggerData: JSON
  output: JSON
  error: AutomationError
  runAs: User!
  startedBy: User
  isTest: Boolean!
  parentRun: AutomationRun
  queuedAt: DateTime!
  startedAt: DateTime
  finishedAt: DateTime
  durationMs: Int
  steps: [AutomationStepRun!]!
  usage: AutomationRunUsage!
  dataPurged: Boolean!
}
type AutomationRunUsage { steps: Int!  codeCpuMs: Int!  httpCalls: Int!  aiTokens: Int! }
type AutomationError { code: String!  message: String!  stepKey: String  retryable: Boolean! }

type AutomationStepRun {
  id: ID!
  nodeKey: String!
  nodeType: String!
  iterationPath: String!
  status: AutomationStepStatus!
  attempt: Int!
  input: JSON
  output: JSON
  logs: String
  error: AutomationError
  nextAttemptAt: DateTime
  startedAt: DateTime
  finishedAt: DateTime
  durationMs: Int
}

"Catalog entry for the canvas palette and the AI builder."
type AutomationNodeType {
  type: String!                    # "action.tasks.create_task"
  category: String!                # "trigger" | "lokkstep" | "logic" | "data" | "ai" | "code" | "http" | "connector"
  title: String!
  description: String!
  icon: String!
  configSchema: JSON!              # JSON Schema (draft 2020-12) with x-lokkstep extensions
  outputSchema: JSON
  ports: [String!]!
  "Permission the run identity needs at runtime, when static."
  requiredPermission: String
  hasSideEffects: Boolean!
  connectorId: String
}

type GraphValidationIssue {
  nodeKey: String
  "JSON pointer inside the node config."
  path: String
  code: String!
  message: String!
  severity: String!                # "error" | "warning"
}
type GraphValidation { valid: Boolean!  issues: [GraphValidationIssue!]! }

type WorkspaceSecret {
  id: ID!
  name: String!
  description: String!
  valueHint: String!
  usedBy: [Automation!]!
  createdBy: User
  createdAt: DateTime!
  updatedAt: DateTime!
  lastUsedAt: DateTime
}

type Connector {
  id: ID!
  name: String!
  description: String!
  icon: String!
  authKind: String!                # "none" | "api_key" | "basic" | "oauth2"
  actions: [AutomationNodeType!]!
  triggers: [AutomationNodeType!]!
}

type ConnectorConnection {
  id: ID!
  connector: Connector!
  name: String!
  visibility: ConnectionVisibility!
  externalAccount: String
  scopes: [String!]!
  status: String!
  createdBy: User
  createdAt: DateTime!
}

type AutomationUsage {
  month: Date!
  runs: Int!
  runsLimit: Int
  stepExecutions: Int!
  codeCpuMs: Int!
  codeCpuMsLimit: Int
  httpCalls: Int!
  aiTokens: Int!
  activeAutomations: Int!
  activeAutomationsLimit: Int
}

"Draft produced by the AI builder; nothing is saved until applied."
type AutomationDraftProposal {
  graph: JSON!
  "Plain-language explanation of what the graph does, shown before applying."
  explanation: String!
  validation: GraphValidation!
  "Secrets, connections or permissions the user must provide before publishing."
  missing: [String!]!
  aiUsage: AiUsageSummary!
}
type AiUsageSummary { inputTokens: Int!  outputTokens: Int!  costMicroUsd: Int! }

type AutomationTemplate { key: ID!  name: String!  description: String!  category: String!  graph: JSON! }

input CreateAutomationInput {
  workspaceId: ID!
  name: String!
  description: String
  "Start from a template or an AI proposal graph; empty graph otherwise."
  templateKey: String
  graph: JSON
}
input UpdateAutomationInput {
  automationId: ID!
  expectedVersion: Int!            # always required: graphs are long-form edits
  name: String
  description: String
  draftGraph: JSON
  maxConcurrency: Int
  overflow: AutomationOverflow
  sharedWithWorkspace: Boolean
  allowSelfTrigger: Boolean
}
input PublishAutomationInput { automationId: ID!  expectedVersion: Int!  note: String  activate: Boolean = true }
input RunAutomationInput {
  automationId: ID!
  "For trigger.manual: input matching its schema."
  input: JSON
  "Run the draft graph as a test run (is_test = true), not the current version."
  useDraft: Boolean = false
}
input TestStepInput {
  automationId: ID!
  nodeKey: String!
  "Sample context: { trigger: ..., steps: { key: { output } } }. Defaults to the last run's data."
  context: JSON
  "Required true for nodes with side effects; the UI asks for confirmation."
  allowSideEffects: Boolean = false
}
input RetryRunInput {
  runId: ID!
  "Retry from this failed step, reusing outputs of steps that succeeded; default: the failed step."
  fromNodeKey: String
  "Use the automation's current version instead of the run's version."
  useCurrentVersion: Boolean = false
}
input CreateSecretInput { workspaceId: ID!  name: String!  value: String!  description: String }
input CreateConnectionInput {
  workspaceId: ID!
  connectorId: ID!
  name: String!
  visibility: ConnectionVisibility = PRIVATE
  "For api_key / basic connectors; OAuth connectors use startConnectionOAuth."
  credentials: JSON
}
input GenerateAutomationInput {
  workspaceId: ID!
  prompt: String!                  # 1 to 4,000 characters
  "Refine an existing draft instead of starting from scratch."
  baseGraph: JSON
  modelTier: String = "default"    # "default" | "fast"
}

extend type Query {
  automations(workspaceId: ID!, search: String, status: [AutomationStatus!], ownerId: ID,
              first: Int, after: String): AutomationConnection!                 # automation:view
  automation(id: ID!): Automation                                                # automation:view
  automationRuns(workspaceId: ID!, automationId: ID, status: [AutomationRunStatus!],
                 from: DateTime, to: DateTime, first: Int, after: String): AutomationRunConnection!   # automation:view_runs
  automationRun(id: ID!): AutomationRun                                          # automation:view_runs
  automationNodeTypes(workspaceId: ID!): [AutomationNodeType!]!                  # member
  automationTemplates(workspaceId: ID!): [AutomationTemplate!]!                  # member
  validateAutomationGraph(workspaceId: ID!, graph: JSON!): GraphValidation!      # member
  workspaceSecrets(workspaceId: ID!): [WorkspaceSecret!]!                        # secret:use
  connectors: [Connector!]!                                                      # signed in
  connectorConnections(workspaceId: ID!): [ConnectorConnection!]!                # own + shared
  automationUsage(workspaceId: ID!, month: Date): AutomationUsage!               # member
  "Next N fire times of a schedule, for the trigger inspector."
  previewSchedule(cron: String, intervalSeconds: Int, timeZone: String!, count: Int = 5): [DateTime!]!
}

extend type Mutation {
  createAutomation(input: CreateAutomationInput!): Automation!                   # automation:create
  updateAutomation(input: UpdateAutomationInput!): Automation!                   # automation:update
  publishAutomation(input: PublishAutomationInput!): Automation!                 # automation:publish
  "Creates a new version from the graph of `versionId` and makes it current."
  rollbackAutomation(automationId: ID!, versionId: ID!, note: String): Automation!   # automation:publish
  pauseAutomation(automationId: ID!): Automation!                                # automation:publish
  resumeAutomation(automationId: ID!): Automation!                               # automation:publish
  deleteAutomation(automationId: ID!): ID!                                       # automation:delete
  setAutomationRunAs(automationId: ID!, runAs: AutomationRunAs!): Automation!    # manage_service_identity for SERVICE
  offerAutomationOwnership(automationId: ID!, userId: ID!): Automation!          # owner or manage_any
  acceptAutomationOwnership(automationId: ID!): Automation!                      # the offered user
  setAutomationCollaborator(automationId: ID!, userId: ID!, role: String): Automation!  # role null removes

  runAutomation(input: RunAutomationInput!): AutomationRun!                      # automation:run
  testAutomationStep(input: TestStepInput!): AutomationStepRun!                  # automation:update
  cancelAutomationRun(runId: ID!): AutomationRun!                                # automation:run
  retryAutomationRun(input: RetryRunInput!): AutomationRun!                      # automation:run

  rotateAutomationEndpoint(endpointId: ID!): AutomationEndpointSecret!           # automation:publish
  setAutomationEndpointDisabled(endpointId: ID!, disabled: Boolean!): AutomationEndpoint!

  createWorkspaceSecret(input: CreateSecretInput!): WorkspaceSecret!             # secret:manage
  replaceWorkspaceSecret(secretId: ID!, value: String!): WorkspaceSecret!        # secret:manage
  deleteWorkspaceSecret(secretId: ID!): ID!                                      # secret:manage

  createConnectorConnection(input: CreateConnectionInput!): ConnectorConnection! # connection:manage
  "Returns the provider authorization URL; the callback lands on /automations/oauth/callback."
  startConnectionOAuth(workspaceId: ID!, connectorId: ID!, name: String!,
                       visibility: ConnectionVisibility = PRIVATE, returnTo: String!): String!
  deleteConnectorConnection(connectionId: ID!): ID!

  "Runs the AI builder; never saves. Counts against the viewer's AI quota."
  generateAutomation(input: GenerateAutomationInput!): AutomationDraftProposal!  # automation:create
}

enum AutomationRunEventType { RUN_QUEUED RUN_STARTED STEP_UPDATED RUN_FINISHED ACCESS_REVOKED }
type AutomationRunEvent {
  type: AutomationRunEventType!
  run: AutomationRun!
  step: AutomationStepRun
  occurredAt: DateTime!
}

extend type Subscription {
  "Runs of one automation (list and canvas live status)."
  automationRunEvents(automationId: ID!): AutomationRunEvent!                    # automation:view_runs
  "Steps of one run (run detail page)."
  automationRunProgress(runId: ID!): AutomationRunEvent!                         # automation:view_runs
}
```

### 7.1 Error codes

| Code | When |
| --- | --- |
| `GRAPH_INVALID` | draft fails validation on publish; `extensions.issues` holds the `GraphValidationIssue` list |
| `GRAPH_TOO_LARGE` | over 200 nodes, 400 edges or 512 KB |
| `UNKNOWN_NODE_TYPE` | type not in the registry (or connector not installed) |
| `EXPRESSION_INVALID` | CEL parse or type error (validation) |
| `EXPRESSION_LIMIT` | CEL evaluation over 10 ms or 1 MB (runtime) |
| `NOTHING_TO_PUBLISH` | draft identical to the current version |
| `AUTOMATION_NOT_ACTIVE` | manual run of a paused automation without `useDraft` |
| `OWNER_INACTIVE` | resuming an automation whose owner can no longer run it |
| `SECRET_NOT_FOUND` | graph references an unknown secret name |
| `SECRET_IN_USE` | deleting a secret referenced by a current version |
| `SECRET_NAME_TAKEN` | duplicate secret name |
| `CONNECTION_NOT_USABLE` | private connection of someone else, or status `needs_reauth` / `revoked` |
| `PLAN_LIMIT_REACHED` | active automations, runs per month, schedule interval below the plan minimum, loop items; `extensions.limit` names it |
| `CONCURRENCY_LIMIT` | `drop_new` overflow on a manual run |
| `SCHEDULE_INVALID` | bad cron, interval under 60 s, unknown time zone |
| `STEP_FORBIDDEN` | run identity lacks the permission an action needs (runtime, in step error) |
| `SIDE_EFFECTS_NOT_CONFIRMED` | `testAutomationStep` on a side-effect node without `allowSideEffects` |
| `RUN_NOT_RETRYABLE` | retrying a run that did not fail, or whose data was purged |
| `RUN_FINISHED` | canceling a finished run |
| `OWNERSHIP_NOT_OFFERED` | accepting ownership that was not offered to the viewer |
| `AI_QUOTA_EXHAUSTED` | AI builder or AI step over the plan quota (also in step errors) |
| `AI_NOT_CONFIGURED` (Unavailable) | gateway AI missing and no customer key |
| `SANDBOX_UNAVAILABLE` (Unavailable) | the code runner is not running |
| `RATE_LIMITED` | webhook and form endpoint limits, mutation limits |

Step runtime error codes (in `AutomationError.code`, with `retryable`):
`HTTP_STATUS` (retryable for 408, 425, 429, 5xx), `HTTP_TIMEOUT`,
`HTTP_BLOCKED_DESTINATION`, `HTTP_RESPONSE_TOO_LARGE`, `CODE_TIMEOUT`,
`CODE_MEMORY_LIMIT`, `CODE_ERROR`, `CODE_OUTPUT_INVALID`, `AI_ERROR`,
`AI_OUTPUT_INVALID`, `STEP_FORBIDDEN`, `NOT_FOUND`, `VALIDATION`,
`STEP_TIMEOUT`, `LOOP_TOO_LARGE`, `CONNECTION_EXPIRED`.

## 8. Execution engine

### 8.1 Components

All in the core process, started by `automations::engine::spawn(state)`
(disabled with `AUTOMATIONS_ENGINE=off`, for API-only instances):

| Component | Role | Concurrency |
| --- | --- | --- |
| `EventMatcher` | Reads new `domain_events`, matches `automation_event_subscriptions`, creates runs | leader only (Postgres advisory lock `automations.matcher`) |
| `Scheduler` | Every 5 s: due `automation_schedules`, enqueues runs, computes `next_run_at`; promotes queued runs when concurrency frees up | leader only (`automations.scheduler`) |
| `Workers` | Claim `automation_jobs`, advance runs, execute steps | `AUTOMATION_WORKERS` per instance (default 8) |
| `Reaper` | Every 30 s: expired leases (reclaim), runs past `deadline_at` (`timed_out`) | leader only |
| `RetentionJob` | Hourly: purge run data past retention; receipts older than 30 days; webhook receipts older than 7 days | leader only |

### 8.2 Event matching

- The matcher keeps `automation_event_cursor.last_created_at`. Each tick
  (every 1 s, or immediately on a Redis notification of a new event) it
  reads events with `created_at > last_created_at - interval '10 seconds'`
  ordered by `created_at, id`, in batches of 500. The 10 s overlap covers
  transactions that commit out of order (a v7 id or a `created_at` taken
  before a slower commit); duplicates are harmless because run creation is
  unique on `(automation_id, trigger_key, trigger_dedupe_key = event id)`.
- Per workspace it loads subscriptions (cached, invalidated by
  `automation.published` / `paused` / `deleted` events), matches kinds, then
  evaluates the CEL filter with `event` = `{kind, payload, created_at,
  workspace_id}`.
- For each match: check the depth and self-trigger rules, check that the
  run identity can view the subject (the event's aggregate is found from
  the payload's id fields through an `EventSubjectResolver` registered per
  module: `task.*` -> `task_id`, `chat.*` -> `channel_id`...), then insert
  the run (status `queued`) and a `start_run` job in one transaction.

### 8.3 Run lifecycle

```
start_run   : check concurrency (workspace + automation); over limit ->
              overflow policy; else status running, create step runs for
              the trigger's successors (status pending) and execute_step
              jobs for them.
execute_step: lease job (60 s, renewed every 20 s while running); load the
              run's version graph and context; resolve config (CEL, then
              secrets); call NodeExecutor::execute with the idempotency key;
              store redacted input/output; then:
                success -> schedule successors (ports), or finish_run when
                           no step is pending or running
                retryable error and attempts left -> status waiting,
                           next_attempt_at = backoff, new job at that time
                error with an 'error' edge -> follow it, step 'failed' but
                           run continues
                otherwise -> run failed, other pending steps canceled
resume_run  : after a delay node's wake-up time; continues like success.
finish_run  : status succeeded/failed, counters into usage, event emitted,
              next queued run of this automation promoted.
```

- **Parallel branches**: when a node has several outgoing edges on the same
  port, successors run in parallel. A node with several incoming edges runs
  once per arrival (no implicit join) unless it is the loop `done` port;
  validation warns about multiple incoming edges. Explicit joins are open
  question Q6.
- **Context**: the step context is assembled from stored outputs of steps
  that succeeded in this run (`steps.<key>.output`; in loops, the current
  iteration's outputs shadow the others). Outputs over 256 KB are stored as
  blobs in the storage abstraction of spec 03 (`ObjectStore`, key
  `ws/{ws}/automations/runs/{run}/{step}.json`) and loaded on demand.
- **Retries**: per node type default (`http.request`: 3 attempts,
  `ai.*`: 2, `action.*`: 3, `code.javascript`: 1, others: 1), overridable
  per node up to 10. Backoff: `min(max_backoff, base * 2^(attempt-1))`
  with full jitter, base 10 s, max 1 h; a `Retry-After` header (HTTP 429 /
  503) is honoured up to 1 h.
- **Timeouts** per attempt: `http.request` 30 s (max 120 s), `ai.*` 120 s,
  `code.javascript` plan value (5 s / 30 s / 60 s), `action.*` 30 s,
  connector actions 60 s. A timed-out attempt is retryable.
- **Idempotency**: steps are at-least-once (a worker can crash after the
  side effect and before storing the result). Each executor receives
  `idempotency_key = run_id:node_key:iteration_path` (stable across
  attempts):
  - Lokkstep actions write `automation_action_receipts` in the **same
    transaction** as their change; a second execution returns the receipt.
  - `http.request` sends `Idempotency-Key: <key>` (configurable header
    name, can be disabled) so cooperating APIs dedupe.
  - Connector actions get the key and use the provider's idempotency
    mechanism when it has one (declared per action as
    `idempotency: native | key_header | none`; `none` actions show a "may
    run twice on retry" note in the inspector).
  - AI and code steps are pure (no side effects); re-execution is safe.
- **Delays** create a `resume_run` job at the wake-up time and set the
  run to `waiting`; no worker is held. Delays up to 30 days.
- **Cancel**: sets the run `canceled`, deletes its pending jobs; a step in
  flight finishes but its result is ignored (its side effects may have
  happened; the run detail says so).
- **Retry run**: creates a new run (`trigger_kind = 'retry'`,
  `parent_run_id`) with the same trigger data, copying the outputs of steps
  that succeeded before `fromNodeKey` and starting there.
- **Error pause**: 10 consecutive failed runs (not test runs) set
  `error_paused` with reason `TOO_MANY_FAILURES` and notify the owner.
- **Graceful shutdown**: workers stop claiming, wait up to 20 s for steps in
  flight, then release their leases (set `leased_until = now()`).

### 8.4 Concurrency and fairness

- Per workspace `max_concurrent_runs` (plan) counts runs in `running`
  (waiting runs do not count, so long delays do not block). Checked in
  `start_run` with `SELECT ... FOR UPDATE` on a per-workspace row
  (`automation_workspace_state(workspace_id, running_count)`, added in AU3)
  to avoid races between workers.
- Job claiming is fair across workspaces: workers claim with
  `ORDER BY run_at` but skip workspaces that already have
  `AUTOMATION_WORKSPACE_WORKER_SHARE` (default 25 %) of the instance's
  busy workers, so one noisy workspace cannot starve others.

## 9. Lokkstep actions

Action registry (`automations/actions/`), one struct per action with input
and output JSON Schemas, the permission it requires, and an `execute`
function that calls the owning module's **service** (never SQL), passing a
`ServiceContext` whose viewer is the run identity and whose
`via_automation` is set:

| Node type | Calls | Permission |
| --- | --- | --- |
| `action.tasks.create_task` | tasks service `create_task` | `task:create` (project) |
| `action.tasks.update_task` | `update_task` (status, fields, labels, assignees) | `task:update` / `task:assign` |
| `action.tasks.comment` | `create_comment` | `task:comment` |
| `action.tasks.search` | saved view or filter AST (spec 02 7.3), max 500 | `task:view` |
| `action.tasks.get` | `get_task` | `task:view` |
| `action.chat.post_message` | chat `send_message` (as the run identity or as the automation's bot) | `channel:post` |
| `action.chat.send_dm` | `open_direct_message` + `send_message` | `dm:create` |
| `action.chat.get_messages` | timeline read, max 200 | `channel:view` |
| `action.notifications.notify` | inbox notification of kind `automation.notice` to users | member |
| `action.email.send` | platform mailer (spec 06 mail later; SMTP setting now) to workspace members only in v1 | `automation:run` + Q7 |
| `action.docs.create_doc`, `action.docs.append` | docs service (spec 07) | `doc:create` / `doc:edit` |
| `action.agents.ask` | agents service (spec 05): one agent turn, returns the answer | `agent:use` |

New modules add actions by implementing `AutomationAction` in their own
folder and registering it; the canvas palette and the AI builder read the
registry, so nothing else changes.

## 10. HTTP step and outbound network policy

- URL must be `https://` (or `http://` only when
  `AUTOMATIONS_ALLOW_HTTP=true`, development). Methods: GET, POST, PUT,
  PATCH, DELETE, HEAD.
- **SSRF protection**: DNS is resolved by the engine; the request is refused
  (`HTTP_BLOCKED_DESTINATION`) if any resolved address is loopback,
  private (RFC 1918, RFC 4193), link-local (including `169.254.169.254`),
  CGNAT, multicast or reserved, or matches `AUTOMATIONS_BLOCKED_CIDRS`. The
  connection is made to the checked IP (no second resolution: no DNS
  rebinding). Redirects (max 5) are re-checked hop by hop. The core's own
  hostnames are blocked unless the target is a Lokkstep webhook endpoint
  (allowed, counts toward depth).
- Limits: request body 5 MB, response body 10 MB (`HTTP_RESPONSE_TOO_LARGE`),
  JSON responses parsed, others returned as text (UTF-8) or base64 with
  `content_type`.
- Auth helpers: bearer token, basic, API key header or query, HMAC signing
  of the body; all from `secret_ref` fields or a connection.
- Output: `{ status, headers (lowercased, Set-Cookie dropped), body }`.
  Option `fail_on_status` (default: 4xx and 5xx fail the step).

## 11. AI step

- Node types:
  - `ai.summarize`: `text` (expression), `style` (bullets, paragraph,
    tl;dr), `max_words`, `language` (default: workspace language).
  - `ai.classify`: `text`, `labels` (2 to 50, each with an optional
    description), `multi` (allow several), returns `{ labels: [...],
    confidence: 0..1, reasoning }`.
  - `ai.extract`: `text`, `schema` (JSON Schema, max 50 properties), returns
    an object valid against it (`AI_OUTPUT_INVALID` after one repair
    attempt).
  - `ai.draft`: `instructions`, `context` (expression), `format` (markdown,
    plain text, email), returns `{ text }`.
- Model source (node config `model`):
  - `server` (default): the Lokkstep server AI through the gateway, tier
    `default` or `fast`. Tokens count against the **run identity's** plan
    quota (owner) or, for `service` identities, against the automation
    owner's quota (Q8: workspace pools).
  - `key:<key id>`: a customer API key from the spec 05 vault (workspace or
    owner key); tokens are metered but not charged against the quota.
- Transport: the core calls the gateway's new internal endpoint
  `POST /internal/ai/complete` (task AU9), authenticated with a
  service-to-service JWT signed by the core (`INTERNAL_JWT_SIGNING_KEY`,
  audience `lokkstep-gateway-internal`, 60 s lifetime), body `{ user_id,
  workspace_id, source: { kind: "automation", automation_id, run_id,
  node_key }, tier, system, messages, output_schema?, max_output_tokens,
  key_id? }`. The gateway applies the quota, records `ai.usage_events`
  (with the new `workspace_id`, `source_kind` and `source_id` columns added
  by AU9) and returns `{ text | json, usage }`. The gateway's internal
  routes listen only on the private network (`INTERNAL_PORT`, not exposed).
- Prompting: a fixed system prompt per mode in the gateway
  (`ai-automation-prompts.ts`); user content is passed as data inside
  delimited blocks, never appended to the system prompt. Outputs are
  treated as untrusted data by later steps (they cannot change the graph or
  resolve secrets).
- Quota exhausted: step fails with `AI_QUOTA_EXHAUSTED`, not retryable; the
  run fails; the owner is notified once per day.

## 12. Code step sandbox

- Language: JavaScript (ES2023 subset supported by QuickJS) in a
  `code.javascript` node: `export default async function (input, ctx) {
  ... return value }`. `input` = an object built from expressions in the
  node config; `ctx` has `run`, `log(...)`, and declared secrets (only the
  names listed in the node's `secrets` field, as strings).
- **Isolation, in layers**:
  1. A separate binary `lokkstep-sandbox` (crate `services/sandbox`), run
     as a pool of processes by the core (or as its own container in
     production), with no database or network credentials, under an
     unprivileged user, with a seccomp profile and no network namespace
     access (Linux; on other OSes the code step is disabled unless
     `AUTOMATIONS_SANDBOX_UNSAFE_DEV=true`).
  2. Inside it, **Wasmtime** runs a QuickJS engine compiled to WebAssembly
     (WASI with no preopened directories, no sockets, no environment
     variables, clock limited to a monotonic clock and a fixed `Date`
     source). Each execution gets a fresh instance.
  3. Limits per execution: fuel (instruction budget) mapped to the plan's
     CPU time (5 s Free, 30 s Pro / Business, 60 s Max), wall-clock epoch
     interruption at the same value + 1 s, linear memory 64 MB (128 MB on
     Max), input 1 MB, output 1 MB (JSON-serializable, else
     `CODE_OUTPUT_INVALID`), logs 64 KB.
- Protocol between core and sandbox: length-prefixed JSON over stdin /
  stdout (`{ id, code, input, secrets, limits }` -> `{ id, ok, output,
  logs, cpu_ms, error }`). A sandbox process that exceeds limits is killed
  and replaced; the step fails with `CODE_TIMEOUT` or `CODE_MEMORY_LIMIT`.
- No `fetch` in v1: code is pure transformation; network goes through HTTP
  steps (which carry the SSRF policy and metering). Q3 covers npm packages
  and Python.
- The compiled QuickJS module is cached per sandbox process; user code is
  compiled per execution (cache by SHA-256 of the code, 100 entries).

## 13. Connectors framework

```rust
// services/api/src/automations/connectors/mod.rs

/// A third-party service usable from automations. Built in Rust, registered
/// at startup; the catalog, the canvas and the AI builder read it.
pub trait Connector: Send + Sync {
    fn id(&self) -> &'static str;                       // "github"
    fn manifest(&self) -> &ConnectorManifest;           // name, icon, auth, actions, triggers
    /// Executes one action with decrypted credentials. Must honour the
    /// idempotency declaration of the action.
    fn execute<'a>(&'a self, call: ConnectorCall<'a>) -> BoxFuture<'a, Result<serde_json::Value, StepError>>;
    /// Verifies and parses an incoming connector webhook into trigger data.
    fn parse_webhook<'a>(&'a self, req: &'a InboundRequest, conn: &'a Credentials)
        -> BoxFuture<'a, Result<Option<serde_json::Value>, StepError>> { /* default: None */ }
    /// OAuth2 refresh; default uses the manifest's token URL.
    fn refresh<'a>(&'a self, creds: &'a Credentials) -> BoxFuture<'a, Result<Credentials, StepError>>;
}

pub enum ConnectorAuth { None, ApiKey { header: &'static str }, Basic, OAuth2(OAuth2Manifest) }
```

- All outbound connector traffic goes through the same HTTP client and
  SSRF policy as `http.request`, so metering and blocking apply.
- OAuth2: authorization code with PKCE; client ids and secrets per
  connector from environment (`CONNECTOR_<ID>_CLIENT_ID` / `_SECRET`); a
  connector without them is hidden from the catalog. Tokens refresh 5
  minutes before expiry; a refresh failure sets `needs_reauth` and fails
  steps with `CONNECTION_EXPIRED` (not retryable) plus a notification to
  the connection owner.
- Ships in this spec: `http_auth` (reusable credentials for the generic
  HTTP step: bearer, basic, API key) and `smtp` (send email through the
  customer's own SMTP server). The first third-party connectors are open
  question Q2; each one is a separate task of the size of AU11.

## 14. Secrets and encryption

- Envelope encryption (module `services/api/src/crypto/envelope.rs`, shared
  with spec 05 and 06): a random 256-bit data key per secret encrypts the
  value with AES-256-GCM (associated data = `workspace_id || secret id`, so
  a ciphertext cannot be moved to another row); the data key is wrapped by
  the KEK through `KeyEncryptionProvider`:
  - `OpenBaoTransit` (production; the compose `secrets` profile runs
    OpenBao): `transit/encrypt/lokkstep-kek`, key versions = `kek_id`.
  - `LocalKek` (development only): `APP_KEK_BASE64` from the environment;
    the core refuses to start with it when `APP_ENV=production`.
- Values are decrypted only inside the step executor that needs them, kept
  in `secrecy::SecretString` (zeroized on drop), never logged.
- **Redaction**: before input, output, logs or errors are stored, the
  engine replaces every occurrence of every resolved secret value (and its
  base64 and URL-encoded forms) with `[secret:NAME]`, removes headers named
  `authorization`, `cookie`, `set-cookie`, `x-api-key`,
  `proxy-authorization`, and applies node-declared and user-declared
  redaction paths (`redact: ["body.card_number"]` on any node) with
  `[redacted]`. Form fields marked `sensitive` are redacted the same way.
- KEK rotation: a job rewraps data keys with the newest KEK version.

## 15. Triggers in detail

- **Webhook**: `POST https://<API_PUBLIC_URL>/hooks/a/{token}` (also PUT;
  GET answers 405 except for providers that need a GET verification
  handshake, declared by connector webhooks). Verification presets:
  - `lokkstep_hmac`: headers `X-Lokkstep-Timestamp` and
    `X-Lokkstep-Signature: sha256=<hex HMAC-SHA256(secret, timestamp + "." + raw body)>`,
    timestamp within 5 minutes, constant-time comparison (same scheme as
    spec 03 bot deliveries, so the helper is shared);
  - `github`-style and `stripe`-style presets implemented from each
    provider's published scheme in task AU4 (verified against their
    current docs in that task);
  - `shared_header`: a header name and a secret value compared in constant
    time (for senders that cannot sign);
  - `none` only with a non-empty IP allowlist.
  Body limit 1 MB (`413`), JSON or form or text. Replay protection via
  `automation_webhook_receipts`. Answer `202 {"run_id": "..."}`; `401` on a
  bad signature (no detail), `404` for unknown or disabled tokens, `429`
  over `webhook_rps` (plan, per endpoint, token bucket in Redis; in-process
  without Redis). The raw body is kept as trigger data (`body`,
  `headers` minus secrets, `query`).
- **Inbound email**: address `a-{token}@{AUTOMATIONS_INBOUND_EMAIL_DOMAIN}`.
  Delivery through an `InboundMailSource` trait: `WebhookMimeSource` (an
  email provider POSTs raw MIME to `/hooks/email/{provider}` with its own
  signature) and, later, the spec 06 mail module. MIME parsed with a Rust
  MIME parser chosen in AU5 (candidate: `mail-parser`); trigger data:
  `from`, `to`, `cc`, `subject`, `text`, `html` (sanitized), `headers`
  (selected), `spf`, `dkim`, `dmarc` results as reported by the receiving
  provider, `attachments` (stored through `ObjectStore`, max 25 MB total,
  given to steps as `{ name, content_type, size, url }` with short-lived
  URLs). Sender allowlist (exact addresses or `@domain`); others are
  dropped and counted.
- **Form**: route `/f/{token}` in the app (public forms render without a
  session). Fields: text, long text, email, number, date, select,
  multi-select, checkbox, file (uses uploads, max 10 MB per file). Public
  forms: rate limit 10 submissions per IP hash per hour, a honeypot field,
  and a pluggable `HumanCheck` (no provider required in v1; Q9). Members-only
  forms add `submitted_by`.
- **Schedule**: cron parsed with a Rust cron library chosen in AU4,
  evaluated in the trigger's time zone; DST rule: a local time that does
  not exist is skipped, a repeated local time fires once. Missed slots
  (engine down) fire **once** at catch-up, flagged `trigger.late = true`.
  Minimum interval per plan (Free 1 h, Pro 15 min, Business 5 min, Max
  1 min; placeholders, Q1).
- **Manual**: button in the editor and `runAutomation`; input validated
  against the trigger's input schema.

## 16. Plans, limits and metering

Limits live in `automations/limits.rs`, keyed by plan; the plan is read
from the gateway's billing tables through the same rule as the AI module
(`planFromSubscription`, ported to Rust in AU10 as `billing_plan::of_user`
over the `billing` schema, read-only). The plan of a workspace = the plan
of its owner (Q8). **All numbers below are placeholders, not decided:**

| Limit | Free | Pro | Business | Max |
| --- | --- | --- | --- | --- |
| Active automations | 5 | 50 | 200 | 1,000 |
| Runs per month | 500 | 10,000 | 50,000 | 250,000 |
| Steps per run | 50 | 200 | 500 | 1,000 |
| Concurrent runs per workspace | 2 | 10 | 25 | 100 |
| Code CPU per execution | 5 s | 30 s | 30 s | 60 s |
| Code CPU per month | 10 min | 5 h | 25 h | 100 h |
| Webhook requests per second per endpoint | 1 | 10 | 25 | 50 |
| Loop items per loop | 100 | 1,000 | 5,000 | 10,000 |
| Minimum schedule interval | 1 h | 15 min | 5 min | 1 min |
| Run data retention | 3 days | 14 days | 30 days | 90 days |

- When runs per month are exhausted, new triggers record nothing and the
  automation list shows a banner; manual test runs stay allowed (10 per
  day). At 80 % and 100 % the owner and admins get a notification.
- AI tokens are governed by the AI quota (section 11), not by this table.

## 17. Domain events

| Event | Topic | Notes |
| --- | --- | --- |
| `automation.created`, `automation.updated`, `automation.deleted` | `ws:{ws}` | `updated` once per save, payload lists changed fields (not the graph) |
| `automation.published` | `ws:{ws}` | `{automation_id, version_id, number, restored_from}` |
| `automation.paused`, `automation.resumed` | `ws:{ws}`, owner's `user:` topic | `reason` for engine pauses |
| `automation.ownership_changed` | `ws:{ws}` | |
| `automation.run.finished` | `automation:{id}` | `{run_id, status, error_code}`; in the outbox so other automations can react to failures (depth rules apply) |
| `automation.run.queued`, `automation.run.started`, `automation.step.updated` | `automation:{id}`, `automation_run:{run_id}` | **not** in `domain_events` (volume): published directly to Redis after commit |
| `secret.created`, `secret.replaced`, `secret.deleted` | `ws:{ws}` | payload has the name only, never the value |
| `connection.created`, `connection.deleted`, `connection.needs_reauth` | creator's `user:` topic | |

Publishes, rollbacks, run-as changes, ownership changes, secret operations
and connection changes also write a row in `module_audit_log` (section 5,
first block), the append-only audit table that specs 05, 06 and 07 reuse.
The spec 01 `authz_audit_log` keeps its closed `action` list for access
changes only.

Notifications (spec 02 T9 consumer): `automation.failed` (owner, grouped per
automation per day), `automation.paused` (owner), `automation.limit`
(owner and admins), `connection.needs_reauth` (connection owner).

## 18. UI

### 18.1 Routes

| Route | Screen |
| --- | --- |
| `/w/:ws/automations` | List: name, status pill, trigger icons, last run, 30-day run bars, owner; filters (mine, status), search; "New" menu (blank, template, Describe it) |
| `/w/:ws/automations/new/describe` | Describe it: prompt box, examples, proposal preview |
| `/w/:ws/automations/:id` | Canvas editor |
| `/w/:ws/automations/:id/runs` | Run history of one automation |
| `/w/:ws/automations/:id/runs/:runId` | Run detail |
| `/w/:ws/automations/:id/versions` | Versions with diff and rollback |
| `/w/:ws/automations/runs` | Workspace run history |
| `/w/:ws/settings/secrets` | Secrets (names, hints, used by) |
| `/w/:ws/settings/connections` | Connections |
| `/w/:ws/settings/usage` | Usage tab gains an Automations section |
| `/f/:token` | Form page (public or members) |

### 18.2 Canvas editor

- Layout: top bar (name, status, "Unpublished changes" dot, Test run,
  Publish, kebab: versions, run as, settings, delete), left palette
  (search; categories: Triggers, Lokkstep, Logic, Data, AI, Code, HTTP,
  Connectors), center canvas, right inspector, bottom drawer for the last
  test run's step results.
- Canvas: built in-house in Solid: nodes are DOM elements absolutely
  positioned in a transformed layer, edges are SVG cubic paths, ports as
  handles; auto-layout ("Tidy up") with a layered layout library chosen in
  AU12 (candidate: `elkjs`, loaded lazily). Pan with drag on empty space
  or `Space` + drag, zoom with `Mod` + wheel or pinch. Snap to an 8 px
  grid. Minimap toggle.
- Nodes show icon, title, a one-line summary of the config ("Post in
  #releases"), validation badge (red: error, amber: warning), and during
  and after test runs a status ring and duration.
- Inspector: form generated from the node's `configSchema` (text, number,
  select, toggles, key/value lists, JSON Schema editor for extract and
  manual inputs, code editor for code steps), each text field with an
  **expression mode**: inline `{{ }}` chips with autocomplete over
  `trigger`, `steps.<key>.output` (with types from `outputSchema` and the
  last run's sample data), `loop`, functions. Secret fields show a secret
  picker only. "Test this step" button with the sample context.
- Validation runs on every change (debounced 300 ms) through
  `validateAutomationGraph`; issues list in the inspector footer and as
  badges; Publish is disabled while errors exist.
- Draft autosave 1 s after the last change with `expectedVersion`; on
  `VERSION_CONFLICT` a banner offers "Reload" or "Overwrite" (the latter
  re-sends with the new version after showing who saved).
- Code editor: CodeMirror 6 (already a candidate for spec 07 code blocks)
  with JavaScript highlighting, linting off in v1, type hints for `input`
  from the node's input expressions.

### 18.3 Describe it

- Prompt box with examples; "Generate" calls `generateAutomation`. The
  gateway gives the model the node catalog (types, schemas, descriptions)
  and the workspace's names of projects, channels, secrets and connections
  the viewer can see (ids included), and asks for an `AutomationGraph` with
  structured output; the core validates it and fills `missing`.
- The proposal shows the explanation, a read-only canvas preview and
  issues; actions: "Use this" (creates the automation as a draft, or
  replaces the draft of an existing one after confirmation), "Refine"
  (follow-up prompt with `baseGraph`), "Discard". Nothing is published by
  the AI. In the editor, `Mod+I` opens the same panel to modify the
  current draft ("also post the summary in #eng"), shown as a graph diff
  (added, changed, removed nodes highlighted) before applying.

### 18.4 Runs and versions

- Run list: status icon, trigger, started, duration, run as, steps used;
  filters by status and date; live updates through `automationRunEvents`.
- Run detail: the version's graph with each node colored by status; a
  timeline list of step runs (loop iterations grouped and collapsible);
  selecting a step shows input, output (JSON tree viewer with copy path),
  logs, error, attempts with times; "Retry from here", "Retry with current
  version", "Cancel run". Purged data shows "Run data deleted after N days
  (plan retention)".
- Versions: list with number, note, publisher, date, "Current" badge;
  selecting two shows a graph diff and a JSON diff; "Roll back to this
  version" asks for a note.

### 18.5 Keyboard shortcuts

| Keys | Where | Action |
| --- | --- | --- |
| `G` then `A` | global | Go to automations |
| `C` | list | New automation (menu) |
| `/` | list, palette | Focus search |
| `Mod+I` | editor | Describe a change with AI |
| `N` or `Mod+Enter` on an edge | editor | Insert a node (opens palette at the selection) |
| `Tab` / `Shift+Tab` | editor | Next / previous node in flow order |
| arrow keys | editor | Move selection along edges (Up/Down follows flow, Left/Right switches parallel branches); with `Shift`, move the node 8 px |
| `Enter` | editor | Open the inspector for the selected node; in the inspector, `Esc` returns to the canvas |
| `Backspace` / `Delete` | editor | Delete selected nodes (edges reconnect around single-successor nodes) |
| `Mod+D` | editor | Duplicate selection |
| `Mod+C` / `Mod+V` | editor | Copy / paste nodes (as graph JSON; works across automations) |
| `Mod+Z` / `Mod+Shift+Z` | editor | Undo / redo (local history, 200 steps) |
| `Mod+S` | editor | Save draft now |
| `Mod+Shift+Enter` | editor | Test run with the last sample |
| `Mod+Shift+P` | editor | Publish (opens note dialog) |
| `F` | editor | Fit to screen; `1` zoom to 100 % |
| `+` / `-` | editor | Zoom |
| `L` | editor | Tidy up layout |
| `R` | run detail | Retry from the selected failed step |
| `J` / `K` | run list, run detail | Next / previous run or step |

Command palette entries: "New automation", "Describe an automation",
"Open automation...", "Run automation...", "Show failed runs", "Manage
secrets".

## 19. Security and abuse

- **Confused deputy**: runs act as a real principal with its current
  permissions (owner or service identity); publishing requires rights over
  every referenced secret and connection; ownership changes need consent.
- **Secrets**: encrypted at rest, write-only through the API, resolved only
  in executors, redacted everywhere, not available to CEL, given to code
  steps only when declared by name. Secret names are visible to
  `secret:use` holders; values to nobody.
- **SSRF**: section 10; the same client is used by connectors.
- **Sandbox escape**: separate process, no credentials in it, Wasm
  isolation, fuel and memory caps; the sandbox binary is updated with
  Wasmtime security releases (cargo-deny advisory check already in CI).
- **Webhook abuse**: unguessable tokens (256 bits), signature schemes,
  replay window, rate limits, body caps, rotation, disabling.
- **Public forms**: rate limits per IP hash, honeypot, optional human
  check, sizes and file type blocklist (spec 03 rules), data marked as
  untrusted in runs (AI steps receive it as data only).
- **Inbound email spam**: sender allowlist, provider spam verdicts, size
  caps, per-endpoint daily cap (1,000 messages).
- **Resource exhaustion**: plan limits, concurrency limits, workspace
  fairness share, loop caps, graph size caps, expression time caps, depth
  limit on event chains.
- **Prompt injection** via AI steps: outputs are data; AI steps have no
  tools in this spec, so injected text cannot trigger actions by itself;
  a classify or extract result feeding a condition is the user's explicit
  design.
- **Data exposure through run history**: runs of private automations are
  visible only to holders of `automation:view_runs` on that automation;
  event-triggered runs whose subject the viewer cannot see show the step
  list but the trigger data as "Hidden (no access to the source)".
- **Audit**: publishes, rollbacks, run-as changes, ownership transfers,
  secret and connection changes are audited.

## 20. Edge cases

1. Two editors save the draft at once: `expectedVersion` makes the second
   fail with `VERSION_CONFLICT`; the UI offers reload or overwrite.
2. A node is removed while runs of the old version are in flight: runs use
   their own version's graph; unaffected.
3. Publishing changes a webhook trigger's key: the old endpoint is disabled
   (404) and a new token is created; the publish dialog warns "The URL of
   trigger X will change".
4. Worker crashes after an HTTP POST and before storing the result: the
   step re-runs with the same `Idempotency-Key`; for receivers that ignore
   it, the inspector already warned.
5. A delay of 7 days and the automation is paused meanwhile: on wake-up the
   run continues (pause stops new runs only); "Pause and cancel waiting
   runs" is a separate option in the pause dialog.
6. The owner leaves the workspace: membership-removed hook sets every
   `run_as = owner` automation of theirs to `error_paused`
   (`OWNER_INACTIVE`), cancels their queued runs, and notifies admins, who
   can transfer ownership (offer + accept, or `automation:manage_any`
   assigns to themselves directly).
7. A secret is replaced while runs are waiting: steps resolve secrets at
   execution time, so later steps use the new value.
8. Event storm (10,000 `task.updated` in a minute from an import): runs per
   month and concurrency limits apply; the matcher batches; the UI shows
   "N runs queued". Imports tag their events `origin.bulk = true`, and
   event triggers ignore bulk events unless `include_bulk` is set.
9. DST change on a daily 02:30 schedule in a zone that skips 02:00 to
   03:00: that day's run is skipped, logged as `trigger.skipped_nonexistent_time`
   in the schedule history.
10. Clock skew on webhook signatures: 5-minute window; the error page for
    the sender (in the endpoint's delivery log) says "timestamp too old".
11. Loop over 0 items: `each` does not run; `done` receives `[]`.
12. Loop item output too big: collected outputs over 10 MB fail the loop
    with `LOOP_TOO_LARGE`; the inspector suggests not collecting outputs
    (`collect_outputs: false`).
13. Retry from a step after the data retention purge: `RUN_NOT_RETRYABLE`.
14. Code returns `undefined` or a function: `CODE_OUTPUT_INVALID` with the
    type found.
15. Deleting an automation with running runs: runs are canceled first;
    the delete is soft (30 days), endpoints disabled immediately.
16. The AI builder references a channel the user cannot see: impossible by
    construction (only visible names are given), and validation re-checks
    ids with the viewer's permissions (`missing` lists anything not
    accessible).
17. Expression returns a string where the action needs an id: validation
    uses output schemas when known; at runtime the action returns
    `VALIDATION` with the field path.
18. `domain_events` rows with `workspace_id IS NULL`: never matched
    (automations are per workspace).

## 21. Test plan

Unit:
- Graph validation: keys, ports, cycles (only loop bodies may return to
  the loop node), trigger count, schema validation of configs, expression
  parsing, size limits, multiple-incoming warning.
- CEL wrapper: variables, custom functions, time and size caps, secrets
  never resolvable.
- Redaction: plain, base64 and URL-encoded secret forms, header removal,
  declared paths, nested arrays.
- Backoff with jitter bounds; `Retry-After` parsing.
- Cron and interval next-fire computation with DST fixtures (America/Montreal,
  Europe/Paris, Australia/Lord_Howe half-hour shift).
- SSRF checker: every blocked range, IPv4-mapped IPv6, redirects, DNS with
  mixed public/private answers.
- Webhook signature schemes (shared helper with spec 03).
- Envelope encryption round trip, associated data binding, KEK rotation.

Integration (`#[sqlx::test]`):
- Event matcher: matching, CEL filter, out-of-order commits inside the 10 s
  window create exactly one run each, permission-based skipping, depth and
  self-trigger rules.
- Engine: linear run, parallel branches, condition, switch, loop
  sequential and parallel, delay with a fake clock, error edge, retries with
  fake time, timeout, cancel, retry from step, worker crash simulation (job
  lease expiry then re-execution with the same idempotency key and a single
  action receipt).
- Concurrency: per workspace and per automation limits with 50 concurrent
  trigger inserts; overflow policies.
- Publish and rollback: version numbers, endpoint token stability, secret
  refs, permission re-checks, ownership offer and accept.
- Owner leaves: automations paused, runs canceled.
- Plan limits and monthly usage counters.
- Retention purge.

Sandbox (`services/sandbox` tests):
- Infinite loop stops at the fuel limit; memory bomb stops at the cap;
  no filesystem, no network, no env; output validation; process crash
  recovery in the pool.

GraphQL contract: every mutation's permission and error code; redacted
fields hidden without `automation:view_runs`.

Gateway (Vitest): `/internal/ai/complete` auth (missing, expired, wrong
audience JWT), quota enforcement, usage rows with workspace and source,
customer-key path with a mocked provider, structured output for classify
and extract.

Web app: canvas keyboard navigation and editing, inspector expression
autocomplete, undo/redo, autosave conflict banner, run detail rendering,
Describe it proposal and diff view (component tests).

Load: 1,000 events per second into the matcher with 500 subscriptions in
one workspace: matcher lag under 2 s; 200 concurrent runs of 20 steps on
one instance with 8 workers: no lost or duplicated steps.

## 22. Task list (one agent each)

| ID | Task | Depends on | Deliverables and acceptance |
| --- | --- | --- | --- |
| AU1 | Schema and automation service | R3 | `automations_core` migration (plus `module_audit_log` with a small `audit::record` helper shared by later modules, `automation_collaborators`, `shared_with_workspace`, `automation_workspace_state`), permissions and system role mapping, scope resolver and membership provider, CRUD, draft save with versions, ownership offer/accept, GraphQL for automations and versions (no publish yet), events, tests. |
| AU2 | Graph model, node registry, validation, CEL | AU1 | `AutomationGraph` v1 types, node type registry with JSON Schemas, validator (section 4 limits and issues), CEL wrapper with functions and limits, `validateAutomationGraph`, `automationNodeTypes`, unit tests. |
| AU3 | Execution engine | AU2 | Job queue, workers with leases, run lifecycle (8.3), retries, timeouts, parallel branches, conditions, switch, loops, delays, transform, stop, cancel, retry run, reaper, concurrency and fairness, action receipts helper, publish (versions, current version), manual runs and test runs, subscriptions `automationRunEvents` / `automationRunProgress`, tests with a fake clock. |
| AU4 | Triggers: events, schedules, webhooks | AU3 | `automations_triggers` migration, event matcher with overlap window and subject check, scheduler with cron/interval/time zones/DST, webhook endpoints with presets, replay protection, rate limits, endpoint rotation and disabling, tests. |
| AU5 | Triggers: inbound email and forms | AU4, C7 | `InboundMailSource` with the MIME webhook source, parsing, attachments to storage, allowlist, caps; form endpoints, `/f/:token` public page in the app, submissions, rate limits, honeypot, `HumanCheck` trait, tests. |
| AU6 | Secrets, encryption, connections framework | AU1 | `crypto/envelope.rs` with OpenBao transit and local KEK providers, `automations_secrets_connectors` migration, secrets GraphQL, redaction engine, `Connector` trait, OAuth2 flow with PKCE and refresh, `http_auth` and `smtp` connectors, tests. |
| AU7 | Code step sandbox | AU3 | `services/sandbox` binary (Wasmtime + QuickJS Wasm), limits, protocol, process pool in the core, seccomp profile and Dockerfile, `code.javascript` node, tests from section 21. |
| AU8 | Lokkstep actions and HTTP step | AU3, T2, C2 | Action registry and the section 9 actions available at that time (tasks, chat, notifications), `ServiceContext.via_automation`, receipts in the same transaction, `http.request` with SSRF policy and limits, tests. |
| AU9 | AI step and gateway internal AI | AU3, AG2 (customer keys only) | Gateway `/internal/ai/complete` on the internal port with JWT auth, `ai.usage_events` columns `workspace_id`, `source_kind`, `source_id` (Drizzle migration), automation prompts; core client and the four `ai.*` nodes with structured output and repair; quota errors; tests on both sides. |
| AU10 | Plans, limits, usage, retention | AU3 | `billing_plan::of_user` (read-only over `billing`), limits table, enforcement points, `automations_usage` migration and counters, notifications at 80/100 %, retention job and blob cleanup, `automationUsage` query, usage section in settings, tests. |
| AU11 | Describe it (AI builder) | AU2, AU9 | `generateAutomation` (catalog and visible names to the model, structured output, validation, `missing`), refine with `baseGraph`, gateway prompt, tests with a mocked model. |
| AU12 | UI: list, canvas editor, inspector | AU2, AU3, T13 | Routes 18.1 (list, editor), canvas engine, palette, inspector with schema forms and expression mode, validation display, autosave and conflicts, test step and test run drawer, publish dialog, keyboard shortcuts 18.5, component tests. |
| AU13 | UI: runs, versions, Describe it, settings | AU11, AU12 | Run list and detail with live updates, retry and cancel, versions with diff and rollback, Describe it page and `Mod+I` panel with graph diff, secrets and connections settings pages, usage section. |
| AU14 | Templates and notifications | AU8, T9 | Ten built-in templates (task done -> post, weekly digest, form -> task, email -> classify -> task, failed CI webhook -> task, overdue reminder, new member welcome DM, ...), notification kinds of section 17 (migration extends the spec 02 `notifications.subject_kind` check with `automation`), tests that every template validates. |

## 23. Open questions

- Q1. Plan limits in section 16 are placeholders: what are the real
  numbers per plan, and should runs beyond the limit be sold as add-ons?
- Q2. Which third-party connectors first (GitHub, Google Workspace, Slack,
  Stripe, Notion, HubSpot...)? Each needs an OAuth app registration.
- Q3. Python code steps and npm packages in JavaScript steps: needed for
  v1? Both increase the sandbox surface.
- Q4. Should webhook triggers support synchronous responses built by the
  workflow (for example, chat platform slash commands)?
- Q5. Human approval steps inside automations ("wait for Ana to approve"),
  sharing the spec 05 approval system?
- Q6. Explicit join nodes (wait for all parallel branches) in v1, or later?
- Q7. Can `action.email.send` email people outside the workspace? This
  needs sending-domain verification (spec 06) and abuse controls.
- Q8. Billing unit: is the plan (and AI quota) of an automation the
  owner's personal plan, or will workspaces get pooled plans and quotas?
- Q9. Human check provider for public forms (none, a privacy-friendly
  captcha, or a proof-of-work challenge)?
- Q10. Should workspace admins be able to read run data of automations
  they do not own (support and compliance), given it may contain private
  content?
