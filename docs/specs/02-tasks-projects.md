# 02 - Tasks and projects

Status: ready for implementation once phase 1 and spec 01 tasks R1 to R3 are
merged (R4 caching is not blocking; R6 is needed for the project Access
panel only). Conventions: see [README.md](README.md).

## 1. Goals

1. **Projects**: containers of tasks with a short key (`ENG`), a lead,
   members, visibility (workspace or private), optional team, state, start
   and target dates, description, and their own **workflow** of statuses.
2. **Tasks** with: identifier (`ENG-123`), title, Markdown description,
   status, priority, multiple assignees, labels, start and due dates,
   estimate, sub-tasks, relations (blocks, duplicates, relates), comments
   with @mentions of people, groups, tasks, projects and docs, reactions on
   comments, a complete activity history, and subscriptions (who gets
   notified).
3. **Views**: list (grouped, sortable), board (columns by status or any
   grouping, drag and drop), calendar (by due date, drag to reschedule), with
   a filter language, display options and **saved views** (personal,
   project, workspace).
4. **Keyboard-first UX**: every action reachable from the keyboard, single
   key shortcuts on the focused task or selection, a command palette with
   task entries.
5. **Notifications inbox** (shared with chat): assigned, mentioned,
   commented, status changed, due soon, overdue; read, archive, snooze;
   per-kind preferences.
6. **Task-from-source hook**: a stable contract to create tasks from a chat
   message now (spec 03) and from an email later, with a backlink.
7. Real-time updates of every list, board and task detail.

## 2. Non-goals (this version)

- Real-time collaborative editing of descriptions (CRDT). Descriptions use
  optimistic concurrency (`VERSION_CONFLICT` with a merge dialog).
- Cycles / sprints, roadmaps / timelines (Gantt), initiatives above projects.
- Custom fields beyond the built-in ones (data model leaves room:
  `tasks.custom_fields JSONB` is **not** added now).
- Time tracking, recurring tasks, task templates, automations (rules on
  events). Events are designed so these can be added as consumers.
- Email notifications delivery and email-to-task ingestion (only the hooks
  and preferences columns).
- Import from other trackers.
- Guests and public sharing of projects.

## 3. User stories

| # | As | I want to | So that |
| --- | --- | --- | --- |
| U1 | member | press `C` anywhere, type a title, set status, assignee, priority and labels with the keyboard, and press `Mod+Enter` | I capture work in seconds |
| U2 | member | see my assigned tasks across projects, grouped by status, overdue first | I know what to do next |
| U3 | project lead | define statuses (Backlog, Todo, In progress, In review, Done, Canceled) and which transitions are allowed | the project follows our process |
| U4 | member | drag a card from "Todo" to "In progress" on the board | the status changes for everyone instantly |
| U5 | member | write `@ana can you check <task ENG-12>?` in a comment | Ana is notified and the task is linked both ways |
| U6 | member | mark ENG-15 as blocked by ENG-12 | the board shows ENG-15 as blocked until ENG-12 is done |
| U7 | member | break a task into sub-tasks and see progress (3/5) on the parent | big work stays manageable |
| U8 | member | filter "assignee is me AND priority is urgent or high AND due before next Friday", save it as "Hot", and pin it | I reuse it daily |
| U9 | project lead | publish a view "Release blockers" to the project | the whole team uses the same list |
| U10 | member | see on a calendar what is due this month and drag a task to another day | I can plan |
| U11 | member | read the full history of a task: who changed what and when | I can understand decisions |
| U12 | member | turn a chat message into a task with the message quoted and linked | conversations become tracked work |
| U13 | member | snooze a notification until tomorrow 9:00 | my inbox only shows what I can act on |
| U14 | member | select 12 tasks with `X` and set their label and assignee at once | triage is fast |
| U15 | member | open `ENG-12` from an old link after the task moved to project OPS | links never break |

## 4. Concepts and rules

- **Identifier**: `{project.key}-{task.number}`. Numbers are allocated per
  project from `projects.next_task_number` (never reused, even after
  deletion). Moving a task to another project allocates a new number and
  stores the old identifier as an alias.
- **Status categories**: `backlog`, `unstarted`, `started`, `completed`,
  `canceled`. Every status belongs to one category. A project has at least
  one status in `unstarted`, `completed` and `canceled`; one status is the
  default for new tasks; the category drives `completed_at` /
  `canceled_at`, progress, "open" filters, and blocked indicators.
- **Transitions**: if a project defines no transitions, any status change is
  allowed. If it defines some, only listed `(from, to)` pairs are allowed
  (`TRANSITION_NOT_ALLOWED`); admins with `project:manage_workflow` may
  bypass with `force: true` (audited in activity).
- **Priority**: `0 none`, `1 urgent`, `2 high`, `3 medium`, `4 low`. Sorting
  by priority puts `none` last.
- **Sub-tasks**: `parent_task_id`, same workspace, any project the actor can
  update in; depth max 5 (`SUBTASK_DEPTH_EXCEEDED`); no cycles
  (`PARENT_CYCLE`). Completing a parent does not complete children;
  the UI warns when open children remain.
- **Relations**: `blocks` (directed, cycles refused: `BLOCKING_CYCLE`),
  `duplicates` (directed: source duplicates target; setting it offers to
  cancel the source), `relates` (symmetric, stored with
  `source_task_id < target_task_id`). A task is **blocked** when it has at
  least one `blocks` relation from a task whose status category is not
  `completed` or `canceled`.
- **Ordering**: manual order inside a project (list without sort, board
  column) uses `sort_order TEXT`, a fractional index (base-62 string between
  neighbours; rebalance per project when a key exceeds 64 characters).
- **Project members** (`project_members`) give implicit roles
  (`project_lead`, `project_member`, `project_viewer`, spec 01 section 7.3).
  A private project is visible only through membership or resource-scoped
  grants; a workspace-visible project is visible to every workspace member
  through the `member` system role.
- **Subscriptions**: users subscribed to a task receive its notifications.
  Auto-subscribe: creator, assignees, mentioned users, commenters. Users can
  unsubscribe (`muted`), which wins over auto-subscribe until they
  re-subscribe.

## 5. Data model (Postgres DDL)

Migrations: `projects_core` (T2), `tasks_core` (T3), `tasks_comments`
(T5), `tasks_views` (T7), `notifications` (T9), `task_sources` (T12).
`entity_mentions` is created in T1 because chat (spec 03) writes it too.

```sql
-- Shared: mentions and entity links found in rich text (README, "Rich text
-- and mentions"). Written by tasks and chat on every create/edit of a text.
CREATE TYPE mention_target_kind AS ENUM
    ('user', 'group', 'task', 'project', 'doc', 'channel', 'message', 'channel_all', 'here');

CREATE TABLE entity_mentions (
    id             UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- Where the mention is written.
    source_kind    TEXT NOT NULL CHECK (source_kind IN
                       ('task_description', 'task_comment', 'project_description', 'chat_message')),
    source_id      UUID NOT NULL,
    -- The task or channel that controls who may read the source (for filtering).
    container_kind TEXT NOT NULL CHECK (container_kind IN ('task', 'project', 'channel')),
    container_id   UUID NOT NULL,
    target_kind    mention_target_kind NOT NULL,
    -- User ids are TEXT; other ids are UUIDs written as text. NULL for channel_all / here.
    target_id      TEXT,
    author_id      TEXT NOT NULL REFERENCES users(id),
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK ((target_kind IN ('channel_all', 'here')) = (target_id IS NULL))
);
CREATE UNIQUE INDEX entity_mentions_unique ON entity_mentions
    (source_kind, source_id, target_kind, target_id) NULLS NOT DISTINCT;
-- "Where was I / this task mentioned", newest first.
CREATE INDEX entity_mentions_target ON entity_mentions (workspace_id, target_kind, target_id, created_at DESC);
CREATE INDEX entity_mentions_source ON entity_mentions (source_kind, source_id);
```

```sql
-- Projects, their workflow and members.
CREATE TYPE project_visibility AS ENUM ('workspace', 'private');
CREATE TYPE project_state AS ENUM ('planned', 'active', 'paused', 'completed', 'canceled');
CREATE TYPE status_category AS ENUM ('backlog', 'unstarted', 'started', 'completed', 'canceled');
CREATE TYPE project_member_role AS ENUM ('lead', 'member', 'viewer');

CREATE TABLE projects (
    id               UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id     UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    team_id          UUID,   -- a group of kind 'team' (checked by the service)
    key              TEXT NOT NULL CHECK (key ~ '^[A-Z][A-Z0-9]{1,9}$'),
    name             TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    description      TEXT NOT NULL DEFAULT '' CHECK (octet_length(description) <= 200000),
    icon             TEXT CHECK (char_length(icon) <= 32),
    color            TEXT CHECK (color ~ '^#[0-9a-f]{6}$'),
    visibility       project_visibility NOT NULL DEFAULT 'workspace',
    state            project_state NOT NULL DEFAULT 'active',
    lead_user_id     TEXT REFERENCES users(id) ON DELETE SET NULL,
    start_date       DATE,
    target_date      DATE,
    next_task_number BIGINT NOT NULL DEFAULT 1 CHECK (next_task_number > 0),
    sort_order       TEXT NOT NULL,
    created_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    archived_at      TIMESTAMPTZ,
    deleted_at       TIMESTAMPTZ,
    deleted_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    version          INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, team_id) REFERENCES groups (workspace_id, id),
    CHECK (start_date IS NULL OR target_date IS NULL OR start_date <= target_date)
);
-- Keys stay reserved while a project is archived; freed after deletion.
CREATE UNIQUE INDEX projects_key_unique ON projects (workspace_id, key) WHERE deleted_at IS NULL;
CREATE INDEX projects_workspace_list ON projects (workspace_id, sort_order)
    WHERE deleted_at IS NULL AND archived_at IS NULL;
CREATE INDEX projects_team ON projects (team_id) WHERE deleted_at IS NULL;

CREATE TABLE project_members (
    workspace_id UUID NOT NULL,
    project_id   UUID NOT NULL,
    user_id      TEXT NOT NULL,
    role         project_member_role NOT NULL DEFAULT 'member',
    added_by     TEXT REFERENCES users(id) ON DELETE SET NULL,
    added_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, user_id),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
CREATE INDEX project_members_user ON project_members (workspace_id, user_id);

-- Statuses. project_id NULL = the workspace template copied into new projects.
CREATE TABLE workflow_statuses (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id   UUID,
    name         TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 40),
    category     status_category NOT NULL,
    color        TEXT NOT NULL CHECK (color ~ '^#[0-9a-f]{6}$'),
    description  TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 300),
    position     INTEGER NOT NULL,
    is_default   BOOLEAN NOT NULL DEFAULT false,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at   TIMESTAMPTZ,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects (workspace_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX workflow_statuses_name ON workflow_statuses (workspace_id, project_id, lower(name))
    NULLS NOT DISTINCT WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX workflow_statuses_one_default ON workflow_statuses (workspace_id, project_id)
    NULLS NOT DISTINCT WHERE is_default AND deleted_at IS NULL;
CREATE INDEX workflow_statuses_project ON workflow_statuses (project_id, position) WHERE deleted_at IS NULL;

-- Allowed transitions; none for a project = everything allowed.
CREATE TABLE workflow_transitions (
    project_id     UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    from_status_id UUID NOT NULL REFERENCES workflow_statuses(id) ON DELETE CASCADE,
    to_status_id   UUID NOT NULL REFERENCES workflow_statuses(id) ON DELETE CASCADE,
    PRIMARY KEY (project_id, from_status_id, to_status_id),
    CHECK (from_status_id <> to_status_id)
);
```

```sql
-- Tasks and everything attached to them.
CREATE EXTENSION IF NOT EXISTS pg_trgm;  -- title search fallback (tasks_title_trgm)

CREATE TYPE task_relation_kind AS ENUM ('blocks', 'duplicates', 'relates');

CREATE TABLE tasks (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id      UUID NOT NULL,
    number          BIGINT NOT NULL CHECK (number > 0),
    title           TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 500),
    description     TEXT NOT NULL DEFAULT '' CHECK (octet_length(description) <= 200000),
    status_id       UUID NOT NULL,
    -- Copy of the status category, kept in sync by the service, for cheap filters.
    status_category status_category NOT NULL,
    priority        SMALLINT NOT NULL DEFAULT 0 CHECK (priority BETWEEN 0 AND 4),
    parent_task_id  UUID,
    start_date      DATE,
    due_date        DATE,
    estimate        NUMERIC(6, 2) CHECK (estimate >= 0),
    sort_order      TEXT NOT NULL,
    creator_id      TEXT REFERENCES users(id) ON DELETE SET NULL,
    completed_at    TIMESTAMPTZ,
    canceled_at     TIMESTAMPTZ,
    -- Counters maintained by the service for list rendering without joins.
    subtask_count           INTEGER NOT NULL DEFAULT 0,
    subtask_completed_count INTEGER NOT NULL DEFAULT 0,
    comment_count           INTEGER NOT NULL DEFAULT 0,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    deleted_by      TEXT REFERENCES users(id) ON DELETE SET NULL,
    version         INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    UNIQUE (project_id, number),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects (workspace_id, id),
    FOREIGN KEY (workspace_id, status_id) REFERENCES workflow_statuses (workspace_id, id),
    FOREIGN KEY (workspace_id, parent_task_id) REFERENCES tasks (workspace_id, id),
    CHECK (parent_task_id IS NULL OR parent_task_id <> id),
    CHECK (start_date IS NULL OR due_date IS NULL OR start_date <= due_date)
);
CREATE INDEX tasks_project_order   ON tasks (project_id, sort_order) WHERE deleted_at IS NULL;
CREATE INDEX tasks_project_status  ON tasks (project_id, status_category, status_id) WHERE deleted_at IS NULL;
CREATE INDEX tasks_parent          ON tasks (parent_task_id) WHERE deleted_at IS NULL AND parent_task_id IS NOT NULL;
CREATE INDEX tasks_due             ON tasks (workspace_id, due_date)
    WHERE deleted_at IS NULL AND due_date IS NOT NULL AND status_category NOT IN ('completed', 'canceled');
CREATE INDEX tasks_updated         ON tasks (workspace_id, updated_at DESC, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX tasks_priority        ON tasks (project_id, priority) WHERE deleted_at IS NULL;
-- Title search fallback until the search module exists.
CREATE INDEX tasks_title_trgm      ON tasks USING gin (title gin_trgm_ops) WHERE deleted_at IS NULL;

-- Old identifiers of moved tasks and renamed project keys, so links keep working.
CREATE TABLE task_identifier_aliases (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_key  TEXT NOT NULL,
    number       BIGINT NOT NULL,
    task_id      UUID NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, project_key, number)
);

CREATE TABLE task_assignees (
    workspace_id UUID NOT NULL,
    task_id      UUID NOT NULL,
    user_id      TEXT NOT NULL,
    assigned_by  TEXT REFERENCES users(id) ON DELETE SET NULL,
    assigned_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (task_id, user_id),
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
CREATE INDEX task_assignees_user ON task_assignees (workspace_id, user_id);

-- Labels: workspace-wide (project_id NULL) or project-only.
CREATE TABLE labels (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id   UUID,
    name         TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 50),
    color        TEXT NOT NULL CHECK (color ~ '^#[0-9a-f]{6}$'),
    description  TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 300),
    created_by   TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at   TIMESTAMPTZ,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects (workspace_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX labels_name ON labels (workspace_id, project_id, lower(name))
    NULLS NOT DISTINCT WHERE deleted_at IS NULL;

CREATE TABLE task_labels (
    workspace_id UUID NOT NULL,
    task_id      UUID NOT NULL,
    label_id     UUID NOT NULL,
    added_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (task_id, label_id),
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, label_id) REFERENCES labels (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX task_labels_label ON task_labels (label_id);

CREATE TABLE task_relations (
    id             UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id   UUID NOT NULL,
    kind           task_relation_kind NOT NULL,
    source_task_id UUID NOT NULL,
    target_task_id UUID NOT NULL,
    created_by     TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (kind, source_task_id, target_task_id),
    FOREIGN KEY (workspace_id, source_task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, target_task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE,
    CHECK (source_task_id <> target_task_id),
    -- Symmetric relation stored once.
    CHECK (kind <> 'relates' OR source_task_id < target_task_id)
);
CREATE INDEX task_relations_target ON task_relations (target_task_id, kind);
CREATE INDEX task_relations_source ON task_relations (source_task_id, kind);

-- Who follows a task.
CREATE TABLE task_subscriptions (
    workspace_id UUID NOT NULL,
    task_id      UUID NOT NULL,
    user_id      TEXT NOT NULL,
    -- 'creator' | 'assignee' | 'mentioned' | 'commented' | 'manual'
    reason       TEXT NOT NULL,
    muted        BOOLEAN NOT NULL DEFAULT false,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (task_id, user_id),
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
CREATE INDEX task_subscriptions_user ON task_subscriptions (workspace_id, user_id) WHERE NOT muted;

-- Field-level history. One mutation = one batch_id.
CREATE TABLE task_activity (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL,
    task_id      UUID NOT NULL,
    batch_id     UUID NOT NULL,
    actor_id     TEXT REFERENCES users(id) ON DELETE SET NULL,   -- NULL = system
    -- 'created' | 'field_changed' | 'assignee_added' | 'assignee_removed' | 'label_added'
    -- | 'label_removed' | 'relation_added' | 'relation_removed' | 'moved_project'
    -- | 'parent_changed' | 'subtask_added' | 'subtask_removed' | 'deleted' | 'restored'
    -- | 'created_from_source' | 'transition_forced'
    kind         TEXT NOT NULL,
    field        TEXT,         -- 'title' | 'status' | 'priority' | 'due_date' | ...
    old_value    JSONB,
    new_value    JSONB,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX task_activity_task ON task_activity (task_id, created_at, id);
```

```sql
-- Comments (one level of replies), their revisions and reactions.
CREATE TABLE task_comments (
    id                UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id      UUID NOT NULL,
    task_id           UUID NOT NULL,
    parent_comment_id UUID REFERENCES task_comments(id),
    author_id         TEXT REFERENCES users(id) ON DELETE SET NULL,
    body              TEXT NOT NULL CHECK (octet_length(body) BETWEEN 1 AND 100000),
    edited_at         TIMESTAMPTZ,
    resolved_at       TIMESTAMPTZ,       -- threads can be resolved
    resolved_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at        TIMESTAMPTZ,
    deleted_by        TEXT REFERENCES users(id) ON DELETE SET NULL,
    version           INTEGER NOT NULL DEFAULT 1,
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX task_comments_task ON task_comments (task_id, created_at, id);
CREATE INDEX task_comments_parent ON task_comments (parent_comment_id) WHERE parent_comment_id IS NOT NULL;

CREATE TABLE task_comment_revisions (
    id         UUID PRIMARY KEY DEFAULT uuidv7(),
    comment_id UUID NOT NULL REFERENCES task_comments(id) ON DELETE CASCADE,
    body       TEXT NOT NULL,            -- the body before the edit
    edited_by  TEXT REFERENCES users(id) ON DELETE SET NULL,
    edited_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX task_comment_revisions_comment ON task_comment_revisions (comment_id, edited_at);

CREATE TABLE task_comment_reactions (
    comment_id UUID NOT NULL REFERENCES task_comments(id) ON DELETE CASCADE,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    emoji      TEXT NOT NULL CHECK (char_length(emoji) BETWEEN 1 AND 64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (comment_id, user_id, emoji)
);
```

```sql
-- Saved views.
CREATE TYPE view_layout AS ENUM ('list', 'board', 'calendar');
CREATE TYPE view_visibility AS ENUM ('personal', 'project', 'workspace');

CREATE TABLE saved_views (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    owner_id     TEXT REFERENCES users(id) ON DELETE SET NULL,
    project_id   UUID,     -- required when visibility = 'project'; optional scope for personal views
    name         TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    icon         TEXT,
    layout       view_layout NOT NULL DEFAULT 'list',
    -- Filter AST, section 7.3. Validated by the service.
    filter       JSONB NOT NULL,
    -- Grouping, sub-grouping, ordering, visible properties, options (7.4).
    display      JSONB NOT NULL,
    visibility   view_visibility NOT NULL DEFAULT 'personal',
    sort_order   TEXT NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at   TIMESTAMPTZ,
    version      INTEGER NOT NULL DEFAULT 1,
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects (workspace_id, id) ON DELETE CASCADE,
    CHECK (visibility <> 'project' OR project_id IS NOT NULL),
    CHECK (visibility <> 'personal' OR owner_id IS NOT NULL)
);
CREATE INDEX saved_views_owner ON saved_views (workspace_id, owner_id) WHERE deleted_at IS NULL AND visibility = 'personal';
CREATE INDEX saved_views_shared ON saved_views (workspace_id, visibility, project_id) WHERE deleted_at IS NULL AND visibility <> 'personal';

-- Sidebar pins (personal), for any view the user can see.
CREATE TABLE saved_view_pins (
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    view_id    UUID NOT NULL REFERENCES saved_views(id) ON DELETE CASCADE,
    sort_order TEXT NOT NULL,
    PRIMARY KEY (user_id, view_id)
);
```

```sql
-- Notifications inbox, shared by every module (tasks now, chat in spec 03).
CREATE TABLE notifications (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    recipient_id  TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- 'task.assigned' | 'task.mentioned' | 'task.commented' | 'task.status_changed'
    -- | 'task.due_soon' | 'task.overdue' | 'task.unblocked' | 'chat.mentioned'
    -- | 'project.member_added' | 'chat.dm' | 'chat.thread_reply'
    kind          TEXT NOT NULL,
    subject_kind  TEXT NOT NULL CHECK (subject_kind IN ('task', 'project', 'message', 'channel')),
    subject_id    UUID NOT NULL,
    actor_id      TEXT REFERENCES users(id) ON DELETE SET NULL,
    -- Same group_key = one inbox row, updated in place with the newest event ("3 new comments").
    group_key     TEXT NOT NULL,
    event_count   INTEGER NOT NULL DEFAULT 1,
    -- Small denormalised preview (title, identifier, excerpt) checked against access on read.
    payload       JSONB NOT NULL DEFAULT '{}'::jsonb,
    source_event_id UUID,               -- domain_events id, for idempotency
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    read_at       TIMESTAMPTZ,
    archived_at   TIMESTAMPTZ,
    snoozed_until TIMESTAMPTZ,
    emailed_at    TIMESTAMPTZ           -- for the later email channel
);
-- One open (non-archived) row per group per recipient.
CREATE UNIQUE INDEX notifications_open_group ON notifications (recipient_id, workspace_id, group_key)
    WHERE archived_at IS NULL;
CREATE INDEX notifications_inbox ON notifications (recipient_id, workspace_id, updated_at DESC, id DESC)
    WHERE archived_at IS NULL;
CREATE INDEX notifications_unread ON notifications (recipient_id, workspace_id)
    WHERE read_at IS NULL AND archived_at IS NULL;
CREATE INDEX notifications_snoozed ON notifications (snoozed_until) WHERE snoozed_until IS NOT NULL;
CREATE UNIQUE INDEX notifications_event_once ON notifications (recipient_id, source_event_id)
    WHERE source_event_id IS NOT NULL;

CREATE TABLE notification_preferences (
    user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    kind         TEXT NOT NULL,
    in_app       BOOLEAN NOT NULL DEFAULT true,
    email        BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (user_id, workspace_id, kind)
);

-- Dedupe for scheduled reminders (due soon, overdue).
CREATE TABLE task_reminders_sent (
    task_id   UUID NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    kind      TEXT NOT NULL CHECK (kind IN ('due_soon', 'overdue')),
    due_date  DATE NOT NULL,     -- re-sent if the due date changes
    sent_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (task_id, kind, due_date)
);
```

```sql
-- Where a task came from (chat message now, email later). Hook, section 8.
CREATE TABLE task_sources (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL,
    task_id      UUID NOT NULL,
    source_kind  TEXT NOT NULL CHECK (source_kind ~ '^[a-z][a-z_]{1,39}$'),  -- 'chat_message', 'email_message'
    source_id    TEXT NOT NULL,
    -- Copy of what the source looked like when the task was created.
    snapshot     JSONB NOT NULL,
    created_by   TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX task_sources_task ON task_sources (task_id);
-- "Tasks created from this message" backlink.
CREATE INDEX task_sources_source ON task_sources (workspace_id, source_kind, source_id);
```

Seed: on workspace creation (phase 1 hook) insert the workspace template
statuses: Backlog (backlog), Todo (unstarted, default), In progress
(started), In review (started), Done (completed), Canceled (canceled).
Existing workspaces get them in the migration.

## 6. Permissions

Declared in `services/api/src/tasks/permissions.rs` (see spec 01, 5.2):
`project:create`, `project:view`, `project:update`, `project:archive`,
`project:delete`, `project:manage_members`, `project:manage_workflow`,
`project:manage_any`, `task:view`, `task:create`, `task:update`,
`task:assign`, `task:delete`, `task:comment`, `comment:moderate`,
`label:manage`, `view:share`.

Scope resolvers registered by the module: `project` (chain: team if any,
workspace; private when `visibility = 'private'`), resource `task` (chain:
project, then the project's chain), resource `saved_view`.
Membership provider: `project_members`.

| Operation | Permission (scope) | Additional rule |
| --- | --- | --- |
| Read project, list its tasks | `project:view` / `task:view` (project) | |
| Create project | `project:create` (workspace, or team when `teamId` is set) | creator becomes `lead` member |
| Edit project fields | `project:update` (project) | changing `visibility` to private keeps current members; changing `teamId` needs `project:create` on the new team |
| Archive / delete project | `project:archive` / `project:delete` (project) | delete soft-deletes tasks too |
| Edit statuses / transitions | `project:manage_workflow` (project) | |
| Create task | `task:create` (project) | parent task: `task:update` on the parent |
| Edit task fields | `task:update` (task) | |
| Change assignees | `task:assign` (task) | assigning someone who cannot see the project: `ASSIGNEE_NO_ACCESS` |
| Move task to another project | `task:update` (task) and `task:create` (target project) | sub-tasks move along only if `includeSubtasks: true` |
| Delete / restore task | `task:delete` (project) | creator may delete their own task within 10 minutes of creation with `task:create` only |
| Comment, react | `task:comment` (task) | |
| Edit / delete own comment | `task:comment` (task) | author only |
| Delete others' comments, see revisions | `comment:moderate` (project) | revisions of own comments: author too |
| Labels | `label:manage` (workspace for workspace labels, project for project labels) | applying a label: `task:update` |
| Personal saved views | `task:view` on the workspace | owner only edits |
| Project / workspace views | `view:share` (project / workspace) | anyone who can see them can pin them |
| Notifications | own only | |

## 7. GraphQL schema additions

### 7.1 Types

```graphql
scalar Date

enum ProjectVisibility { WORKSPACE PRIVATE }
enum ProjectState { PLANNED ACTIVE PAUSED COMPLETED CANCELED }
enum StatusCategory { BACKLOG UNSTARTED STARTED COMPLETED CANCELED }
enum ProjectMemberRole { LEAD MEMBER VIEWER }
enum TaskRelationKind { BLOCKS DUPLICATES RELATES }
enum TaskRelationDirection { OUTGOING INCOMING }
enum ViewLayout { LIST BOARD CALENDAR }
enum ViewVisibility { PERSONAL PROJECT WORKSPACE }
enum Priority { NONE URGENT HIGH MEDIUM LOW }

type Project {
  id: ID!
  key: String!
  name: String!
  description: String!
  icon: String
  color: String
  visibility: ProjectVisibility!
  state: ProjectState!
  team: Group
  lead: User
  startDate: Date
  targetDate: Date
  statuses: [WorkflowStatus!]!
  transitions: [WorkflowTransition!]!
  labels: [Label!]!                 # workspace labels + this project's labels
  members(first: Int, after: String): ProjectMemberConnection!
  "Counts by status category, for progress bars."
  progress: ProjectProgress!
  viewerPermissions: [String!]!     # from spec 01 myPermissions, for UI gating
  isArchived: Boolean!
  createdAt: DateTime!
  updatedAt: DateTime!
  version: Int!
}

type ProjectProgress { total: Int!  backlog: Int!  unstarted: Int!  started: Int!  completed: Int!  canceled: Int! }
type ProjectMember { user: User!  role: ProjectMemberRole!  addedAt: DateTime! }

type WorkflowStatus {
  id: ID!
  name: String!
  category: StatusCategory!
  color: String!
  description: String!
  position: Int!
  isDefault: Boolean!
  taskCount: Int!
}
type WorkflowTransition { from: WorkflowStatus!  to: WorkflowStatus! }

type Label { id: ID!  name: String!  color: String!  description: String!  project: Project }

type Task {
  id: ID!
  identifier: String!               # "ENG-123"
  number: Int!
  project: Project!
  title: String!
  description: String!              # Markdown with tokens
  status: WorkflowStatus!
  priority: Priority!
  assignees: [User!]!
  labels: [Label!]!
  startDate: Date
  dueDate: Date
  estimate: Float
  parent: Task
  subtasks(first: Int, after: String): TaskConnection!
  subtaskCount: Int!
  subtaskCompletedCount: Int!
  relations: [TaskRelation!]!
  isBlocked: Boolean!
  comments(first: Int, after: String): TaskCommentConnection!
  commentCount: Int!
  activity(first: Int, after: String): TaskActivityConnection!
  "Comments and activity merged chronologically (detail page timeline)."
  timeline(first: Int, after: String, last: Int, before: String): TaskTimelineConnection!
  subscribers: [User!]!
  viewerIsSubscribed: Boolean!
  sources: [TaskSource!]!
  "Tasks, comments and messages that mention this task (backlinks)."
  mentionedIn(first: Int, after: String): MentionConnection!
  creator: User
  completedAt: DateTime
  canceledAt: DateTime
  createdAt: DateTime!
  updatedAt: DateTime!
  url: String!                      # app URL using the identifier
  viewerPermissions: [String!]!
  version: Int!
}

type TaskRelation {
  id: ID!
  kind: TaskRelationKind!
  "OUTGOING: this task blocks/duplicates the other. INCOMING: the other blocks/duplicates this one."
  direction: TaskRelationDirection!
  task: Task!                       # the other task
  createdAt: DateTime!
}

type TaskComment {
  id: ID!
  task: Task!
  parent: TaskComment
  replies: [TaskComment!]!
  author: User
  body: String!                     # empty when deleted
  isDeleted: Boolean!
  editedAt: DateTime
  revisions: [TaskCommentRevision!]!   # author or comment:moderate; [] otherwise
  reactions: [ReactionGroup!]!
  resolvedAt: DateTime
  resolvedBy: User
  createdAt: DateTime!
  version: Int!
}
type TaskCommentRevision { body: String!  editedBy: User  editedAt: DateTime! }
type ReactionGroup { emoji: String!  count: Int!  viewerReacted: Boolean!  users(first: Int = 10): [User!]! }

type TaskActivity {
  id: ID!
  batchId: ID!
  actor: User
  kind: String!
  field: String
  oldValue: JSON
  newValue: JSON
  createdAt: DateTime!
}

union TaskTimelineItem = TaskComment | TaskActivity

type TaskSource { kind: String!  sourceId: String!  snapshot: JSON!  createdBy: User  createdAt: DateTime! }

type Mention {
  id: ID!
  sourceKind: String!
  sourceId: ID!
  "The task or channel holding the text; null when the viewer cannot see it."
  container: MentionContainer
  excerpt: String                   # null when the viewer cannot see the source
  author: User
  createdAt: DateTime!
}
union MentionContainer = Task | Project   # chat adds Channel in spec 03

type SavedView {
  id: ID!
  name: String!
  icon: String
  layout: ViewLayout!
  filter: JSON!                     # Filter AST v1 (7.3)
  display: JSON!                    # Display options v1 (7.4)
  visibility: ViewVisibility!
  project: Project
  owner: User
  isPinned: Boolean!
  createdAt: DateTime!
  updatedAt: DateTime!
  version: Int!
}

type Notification {
  id: ID!
  kind: String!
  subject: NotificationSubject      # null if deleted or no longer visible
  actor: User
  eventCount: Int!
  payload: JSON!
  createdAt: DateTime!
  updatedAt: DateTime!
  readAt: DateTime
  archivedAt: DateTime
  snoozedUntil: DateTime
}
union NotificationSubject = Task | Project   # chat adds Message and Channel

type NotificationPreference { kind: String!  inApp: Boolean!  email: Boolean! }

type TaskGroup {
  "Group key: status id, assignee id, priority number, label id, project id, or 'none'."
  key: String!
  label: String!
  count: Int!
  tasks(first: Int, after: String): TaskConnection!
}

type TaskCalendarDay { date: Date!  tasks: [Task!]!  overflow: Int! }
```

Connections follow the README convention (`TaskConnection`,
`TaskCommentConnection`, `TaskActivityConnection`,
`TaskTimelineConnection`, `ProjectConnection`, `ProjectMemberConnection`,
`MentionConnection`, `NotificationConnection`, `SavedViewConnection`).

### 7.2 Queries, mutations, subscriptions

```graphql
input TaskQueryInput {
  workspaceId: ID!
  "Either a saved view, or an ad-hoc filter (or both: the filter is ANDed)."
  viewId: ID
  filter: JSON                      # Filter AST v1
  "Restrict to one project (also used by the project page)."
  projectId: ID
  orderBy: TaskOrder = MANUAL
  includeSubtasks: Boolean = true
  includeArchivedProjects: Boolean = false
}
enum TaskOrder { MANUAL PRIORITY DUE_DATE CREATED_DESC UPDATED_DESC TITLE STATUS }
enum TaskGroupBy { STATUS STATUS_CATEGORY ASSIGNEE PRIORITY LABEL PROJECT PARENT NONE }

input CreateProjectInput {
  workspaceId: ID!
  key: String!
  name: String!
  description: String
  icon: String
  color: String
  visibility: ProjectVisibility = WORKSPACE
  teamId: ID
  leadUserId: ID
  memberIds: [ID!]
  startDate: Date
  targetDate: Date
  "Copy statuses from this project instead of the workspace template."
  copyWorkflowFromProjectId: ID
}
input UpdateProjectInput {
  projectId: ID!
  expectedVersion: Int
  key: String                       # renaming the key adds aliases for every task
  name: String
  description: String
  icon: String
  color: String
  visibility: ProjectVisibility
  state: ProjectState
  teamId: ID
  clearTeam: Boolean
  leadUserId: ID
  clearLead: Boolean
  startDate: Date
  clearStartDate: Boolean
  targetDate: Date
  clearTargetDate: Boolean
}
input StatusInput { id: ID  name: String!  category: StatusCategory!  color: String!  description: String  isDefault: Boolean }
input SetWorkflowInput {
  projectId: ID!
  "Full ordered list. Missing existing statuses are deleted; their tasks move to `replacements`."
  statuses: [StatusInput!]!
  replacements: [StatusReplacementInput!]
  transitions: [TransitionInput!]   # empty list = everything allowed
}
input StatusReplacementInput { deletedStatusId: ID!  replacementStatusId: ID! }
input TransitionInput { fromStatusId: ID!  toStatusId: ID! }

input CreateTaskInput {
  projectId: ID!
  title: String!
  description: String
  statusId: ID                      # default status when omitted
  priority: Priority = NONE
  assigneeIds: [ID!]
  labelIds: [ID!]
  startDate: Date
  dueDate: Date
  estimate: Float
  parentTaskId: ID
  "Place after this task in manual order; end of list when omitted."
  afterTaskId: ID
  "Client-generated id for optimistic UI and retries."
  clientMutationId: ID
}
input UpdateTaskInput {
  taskId: ID!
  expectedVersion: Int              # required when description is set
  title: String
  description: String
  statusId: ID
  force: Boolean                    # bypass transitions (project:manage_workflow)
  priority: Priority
  startDate: Date
  clearStartDate: Boolean
  dueDate: Date
  clearDueDate: Boolean
  estimate: Float
  clearEstimate: Boolean
  parentTaskId: ID
  clearParent: Boolean
}
input TaskPatchInput {
  "Same fields as UpdateTaskInput minus taskId/expectedVersion/description, plus set operations."
  statusId: ID
  priority: Priority
  dueDate: Date
  clearDueDate: Boolean
  addAssigneeIds: [ID!]
  removeAssigneeIds: [ID!]
  addLabelIds: [ID!]
  removeLabelIds: [ID!]
  projectId: ID                     # move
}
input MoveTaskInput { taskId: ID!  "Manual order neighbours (either one)." afterTaskId: ID  beforeTaskId: ID  "Board: drop into another group." statusId: ID  assigneeId: ID  priority: Priority }
input CreateCommentInput { taskId: ID!  body: String!  parentCommentId: ID  clientMutationId: ID }
input SavedViewInput {
  workspaceId: ID!
  name: String!
  icon: String
  layout: ViewLayout!
  filter: JSON!
  display: JSON!
  visibility: ViewVisibility = PERSONAL
  projectId: ID
}
input TaskSourceInput { kind: String!  id: String! }
input CreateTaskFromSourceInput {
  workspaceId: ID!
  source: TaskSourceInput!
  "Overrides of the draft built by the source provider."
  task: CreateTaskInput!
  "Provider-specific options, passed to after_created (chat: { postReplyInThread: true })."
  options: JSON
}

extend type Query {
  projects(workspaceId: ID!, teamId: ID, includeArchived: Boolean = false, search: String,
           first: Int, after: String): ProjectConnection!                       # visible projects only
  project(id: ID!): Project                                                     # project:view
  projectByKey(workspaceId: ID!, key: String!): Project                         # project:view
  task(id: ID!): Task                                                           # task:view
  "Accepts current and old identifiers (aliases)."
  taskByIdentifier(workspaceId: ID!, identifier: String!): Task                 # task:view
  tasks(input: TaskQueryInput!, first: Int, after: String): TaskConnection!     # filtered by visibility
  taskGroups(input: TaskQueryInput!, groupBy: TaskGroupBy!, subGroupBy: TaskGroupBy): [TaskGroup!]!
  taskCalendar(input: TaskQueryInput!, from: Date!, to: Date!, perDayLimit: Int = 20): [TaskCalendarDay!]!
  "Quick search for pickers and the command palette (identifier exact, then title trigram)."
  searchTasks(workspaceId: ID!, query: String!, projectId: ID, first: Int = 20): [Task!]!
  labels(workspaceId: ID!, projectId: ID): [Label!]!
  savedViews(workspaceId: ID!, projectId: ID): [SavedView!]!                    # personal + shared visible
  savedView(id: ID!): SavedView
  myTasks(workspaceId: ID!, groupBy: TaskGroupBy = STATUS_CATEGORY): [TaskGroup!]!
  notifications(workspaceId: ID!, includeRead: Boolean = true, includeArchived: Boolean = false,
                kinds: [String!], first: Int, after: String): NotificationConnection!
  unreadNotificationCount(workspaceId: ID!): Int!
  notificationPreferences(workspaceId: ID!): [NotificationPreference!]!
  mentionsOf(workspaceId: ID!, targetKind: String!, targetId: ID!, first: Int, after: String): MentionConnection!
}

extend type Mutation {
  createProject(input: CreateProjectInput!): Project!
  updateProject(input: UpdateProjectInput!): Project!
  archiveProject(projectId: ID!): Project!
  unarchiveProject(projectId: ID!): Project!
  deleteProject(projectId: ID!): ID!
  restoreProject(projectId: ID!): Project!
  setProjectMembers(projectId: ID!, add: [ProjectMemberInput!], removeUserIds: [ID!]): Project!
  setWorkflow(input: SetWorkflowInput!): Project!
  reorderProjects(workspaceId: ID!, projectId: ID!, afterProjectId: ID): Project!

  createTask(input: CreateTaskInput!): Task!
  updateTask(input: UpdateTaskInput!): Task!
  "Multi-select edits; max 250 tasks; all-or-nothing."
  updateTasks(taskIds: [ID!]!, patch: TaskPatchInput!): [Task!]!
  moveTask(input: MoveTaskInput!): Task!
  moveTaskToProject(taskId: ID!, projectId: ID!, statusId: ID, includeSubtasks: Boolean = true): Task!
  setTaskAssignees(taskId: ID!, userIds: [ID!]!): Task!
  setTaskLabels(taskId: ID!, labelIds: [ID!]!): Task!
  addTaskRelation(taskId: ID!, kind: TaskRelationKind!, otherTaskId: ID!, direction: TaskRelationDirection = OUTGOING,
                  cancelDuplicate: Boolean = false): Task!
  removeTaskRelation(relationId: ID!): Task!
  deleteTasks(taskIds: [ID!]!): [ID!]!
  restoreTasks(taskIds: [ID!]!): [Task!]!
  subscribeToTask(taskId: ID!, subscribed: Boolean!): Task!

  createComment(input: CreateCommentInput!): TaskComment!
  updateComment(commentId: ID!, body: String!, expectedVersion: Int): TaskComment!
  deleteComment(commentId: ID!): ID!
  resolveCommentThread(commentId: ID!, resolved: Boolean!): TaskComment!
  toggleCommentReaction(commentId: ID!, emoji: String!): TaskComment!

  createLabel(workspaceId: ID!, projectId: ID, name: String!, color: String!, description: String): Label!
  updateLabel(labelId: ID!, name: String, color: String, description: String): Label!
  deleteLabel(labelId: ID!): ID!
  "Merges `sourceLabelId` into `targetLabelId` on every task, then deletes the source."
  mergeLabels(sourceLabelId: ID!, targetLabelId: ID!): Label!

  createSavedView(input: SavedViewInput!): SavedView!
  updateSavedView(viewId: ID!, input: SavedViewInput!, expectedVersion: Int): SavedView!
  deleteSavedView(viewId: ID!): ID!
  pinSavedView(viewId: ID!, pinned: Boolean!, afterViewId: ID): SavedView!

  createTaskFromSource(input: CreateTaskFromSourceInput!): Task!

  markNotificationsRead(ids: [ID!], all: Boolean, workspaceId: ID!): Int!
  markNotificationUnread(id: ID!): Notification!
  archiveNotifications(ids: [ID!], allRead: Boolean, workspaceId: ID!): Int!
  snoozeNotification(id: ID!, until: DateTime!): Notification!
  setNotificationPreference(workspaceId: ID!, kind: String!, inApp: Boolean!, email: Boolean!): NotificationPreference!
}
input ProjectMemberInput { userId: ID!  role: ProjectMemberRole! }

enum TaskEventType {
  CREATED UPDATED DELETED RESTORED MOVED
  COMMENT_ADDED COMMENT_UPDATED COMMENT_DELETED REACTION_CHANGED
  RELATION_CHANGED ACCESS_REVOKED
}
type TaskEvent {
  type: TaskEventType!
  taskId: ID!
  projectId: ID!
  "Current state after the change; null for DELETED and ACCESS_REVOKED."
  task: Task
  comment: TaskComment
  "Changed field names for UPDATED, so clients can patch caches."
  fields: [String!]!
  actor: User
  occurredAt: DateTime!
}
enum ProjectEventType { UPDATED ARCHIVED DELETED WORKFLOW_CHANGED MEMBERS_CHANGED LABELS_CHANGED ACCESS_REVOKED }
type ProjectEvent { type: ProjectEventType!  projectId: ID!  project: Project  actor: User  occurredAt: DateTime! }
type NotificationEvent { type: String!  notification: Notification  unreadCount: Int!  occurredAt: DateTime! }

extend type Subscription {
  "Task changes in a project (lists, boards). Sub-task and cross-project relations included."
  projectTaskEvents(projectId: ID!): TaskEvent!                 # project:view
  "Task changes across every project the viewer can see (My tasks, workspace views)."
  workspaceTaskEvents(workspaceId: ID!): TaskEvent!             # member; filtered per event
  taskEvents(taskId: ID!): TaskEvent!                           # task:view (detail page)
  projectEvents(workspaceId: ID!): ProjectEvent!                # member; filtered per event
  notificationEvents(workspaceId: ID!): NotificationEvent!      # own
}
```

### 7.3 Filter AST v1

Stored in `saved_views.filter` and accepted by `TaskQueryInput.filter`.
Validated by a JSON schema in `services/api/src/tasks/filter.rs` and
compiled to SQL with bound parameters only (no string concatenation of
values or field names outside a whitelist).

```json
{
  "v": 1,
  "op": "and",
  "conditions": [
    { "field": "assignee", "cmp": "in", "value": ["@me"] },
    { "field": "priority", "cmp": "in", "value": [1, 2] },
    { "field": "due_date", "cmp": "before", "value": { "relative": "end_of_next_week" } },
    { "op": "or", "conditions": [
      { "field": "label", "cmp": "in", "value": ["<label uuid>"] },
      { "field": "status_category", "cmp": "in", "value": ["started"] }
    ] }
  ]
}
```

| Field | Comparators | Values |
| --- | --- | --- |
| `project` | `in`, `not_in` | project ids |
| `status` | `in`, `not_in` | status ids |
| `status_category` | `in`, `not_in` | category names |
| `assignee` | `in`, `not_in`, `empty`, `not_empty` | user ids, `@me` |
| `creator` | `in`, `not_in` | user ids, `@me` |
| `label` | `in` (any of), `all`, `not_in`, `empty` | label ids |
| `priority` | `in`, `not_in`, `lte`, `gte` | 0..4 |
| `due_date`, `start_date`, `created_at`, `updated_at`, `completed_at` | `before`, `after`, `on`, `between`, `empty`, `not_empty` | `YYYY-MM-DD` or `{ "relative": "today" \| "tomorrow" \| "end_of_week" \| "end_of_next_week" \| "end_of_month" \| "past" \| "next_7_days" \| "last_7_days" \| "last_30_days" }` (resolved in the viewer's time zone, sent by the client in an `X-Timezone` header or `TaskQueryInput` context; UTC fallback) |
| `parent` | `in`, `empty` (top-level only), `not_empty` (sub-tasks only) | task ids |
| `relation` | `is_blocked`, `is_blocking`, `has_duplicates` | `true` |
| `subscriber` | `in` | `@me` |
| `team` | `in` | team ids |
| `text` | `contains` | string (title, identifier; description after the search module) |

Limits: depth 4, 50 conditions, 100 values per condition
(`INVALID_FILTER` with a JSON pointer to the faulty node).
Unknown ids are kept (they match nothing) so a view survives a deleted
label; the UI shows them as "Deleted label".

### 7.4 Display options v1

```json
{
  "v": 1,
  "group_by": "status",
  "sub_group_by": null,
  "order_by": "manual",
  "properties": ["identifier", "priority", "status", "assignees", "labels", "due_date", "estimate", "project"],
  "show_subtasks": true,
  "show_completed": "last_14_days",
  "show_empty_groups": false,
  "calendar_date_field": "due_date"
}
```

### 7.5 Error codes

| Code | When |
| --- | --- |
| `PROJECT_KEY_TAKEN` | key used by another live project |
| `INVALID_PROJECT_KEY` | key does not match `^[A-Z][A-Z0-9]{1,9}$` |
| `TEAM_NOT_FOUND` | `teamId` is not a live team of the workspace |
| `STATUS_IN_USE` | deleting statuses without replacements for their tasks |
| `WORKFLOW_INCOMPLETE` | the workflow lacks an `unstarted`, `completed` or `canceled` status, or a default |
| `TRANSITION_NOT_ALLOWED` | status change not in the project's transitions |
| `STATUS_NOT_IN_PROJECT` | `statusId` belongs to another project |
| `PARENT_CYCLE`, `SUBTASK_DEPTH_EXCEEDED` | sub-task rules |
| `BLOCKING_CYCLE` | `blocks` relation would create a cycle |
| `RELATION_EXISTS` (Conflict) | same relation already present |
| `ASSIGNEE_NO_ACCESS` | assignee cannot see the project |
| `TOO_MANY_ASSIGNEES` | more than 10 |
| `LABEL_NOT_APPLICABLE` | project label used on a task of another project |
| `LABEL_NAME_TAKEN` | duplicate label name in the same scope |
| `INVALID_FILTER`, `INVALID_DISPLAY` | AST validation failures |
| `ARCHIVED` | creating tasks in an archived project |
| `SOURCE_NOT_FOUND` | the task source provider cannot load the source or the viewer cannot read it |
| `UNKNOWN_SOURCE_KIND` | no provider registered for `source.kind` |
| `TOO_MANY_ITEMS` | batch over its limit |
| `VERSION_CONFLICT` | stale description or comment edit |

## 8. Task-from-source hook

```rust
// services/api/src/tasks/sources.rs

/// A module that can be turned into tasks (chat messages, emails...).
pub trait TaskSourceProvider: Send + Sync {
    /// Value of `task_sources.source_kind`, e.g. "chat_message".
    fn kind(&self) -> &'static str;

    /// Loads the source as the viewer sees it. Must return NOT_FOUND (mapped
    /// to SOURCE_NOT_FOUND) if the viewer cannot read it.
    fn load<'a>(&'a self, ctx: &'a ServiceContext, workspace_id: Uuid, source_id: &'a str)
        -> BoxFuture<'a, Result<TaskSourceDraft, AppError>>;

    /// Called after the task is committed (outside the transaction): e.g. chat
    /// posts a system reply in the thread when asked to.
    /// `options` is `CreateTaskFromSourceInput.options` as sent by the client
    /// (provider-specific; unknown keys are ignored). Errors here are logged
    /// and do not fail the mutation: the task already exists.
    fn after_created<'a>(&'a self, ctx: &'a ServiceContext, task: &'a TaskRow,
                         draft: &'a TaskSourceDraft, options: &'a serde_json::Value)
        -> BoxFuture<'a, Result<(), AppError>>;
}

pub struct TaskSourceDraft {
    pub suggested_title: String,               // first line, max 120 chars
    /// Markdown: quote of the source plus a `<message:UUID>` (or URL) link.
    pub description_markdown: String,
    pub suggested_assignee_ids: Vec<String>,   // e.g. users mentioned in the message
    pub suggested_due_date: Option<NaiveDate>,
    /// Stored in task_sources.snapshot: author, sent_at, excerpt, container ids.
    pub snapshot: serde_json::Value,
}
```

Flow of `createTaskFromSource`: resolve the provider by `kind`
(`UNKNOWN_SOURCE_KIND`), `load` (permission check of the source),
`require task:create` on the target project, merge the draft with the
input (input wins), create the task and the `task_sources` row in one
transaction, emit `task.created` with `{ "source": { "kind", "id" } }`,
then call `after_created`. The client calls `prepareTaskFromSource` first
to prefill the composer:

```graphql
type TaskSourceDraft { suggestedTitle: String!  descriptionMarkdown: String!  suggestedAssignees: [User!]!  suggestedDueDate: Date }
extend type Query { prepareTaskFromSource(workspaceId: ID!, source: TaskSourceInput!): TaskSourceDraft! }
```

Email (later): the email module registers `kind = "email_message"`; nothing
in this module changes.

## 9. Real-time events and notifications

Domain events (topic `project:{project_id}`, plus `task:{task_id}` for the
detail page; payloads hold ids and changed values):

| Event | Notifies |
| --- | --- |
| `project.created`, `project.updated`, `project.archived`, `project.unarchived`, `project.deleted`, `project.restored`, `project.workflow_changed`, `project.members_changed` | `project.members_changed`: added members get kind `project.member_added` (in-app, off by default) |
| `task.created` | assignees (except actor): `task.assigned` |
| `task.updated` (`fields`, `from`, `to`) | status change: subscribers get `task.status_changed`; tasks it blocked whose blockers are all done: their assignees get `task.unblocked` |
| `task.assignees_changed` | added assignees: `task.assigned` |
| `task.labels_changed`, `task.relation_added`, `task.relation_removed`, `task.moved`, `task.deleted`, `task.restored` | none |
| `task.comment.created` | subscribers: `task.commented`; mentioned users: `task.mentioned` (instead of `task.commented`) |
| `task.comment.updated` | newly mentioned users only: `task.mentioned` |
| `task.comment.deleted`, `task.comment.reaction_changed` | none |
| `task.mentioned` (description edit) | newly mentioned users |
| `task.due_soon`, `task.overdue` (scheduler) | assignees, or creator when unassigned |

Rules:

- The notification consumer reads `domain_events`, is idempotent by
  `source_event_id`, never notifies the actor, skips recipients who can no
  longer see the subject, respects `notification_preferences` (default:
  all in-app kinds on, email off), and groups by `group_key =
  "task:{id}"` (one inbox row per task with `event_count`).
- Group mentions (`<@group:...>`) expand to current members at write time;
  each member gets `task.mentioned`.
- Scheduler (leader-locked like the spec 01 sweeper), every 15 minutes:
  `due_soon` for tasks due tomorrow (in the assignee's time zone when known,
  else UTC) and `overdue` the day after the due date; deduped by
  `task_reminders_sent`.
- Snoozed notifications are hidden until `snoozed_until`; a job
  re-surfaces them (sets `snoozed_until = NULL`, `read_at = NULL`, bumps
  `updated_at`) and emits `notificationEvents`.
- Delivery to the client: `notificationEvents` on `user:{ws}:{user}`
  carrying the row and the new unread count.

Subscription filtering: `workspaceTaskEvents` checks `task:view` per event
for the subscriber (decision cached per project for the connection, dropped
on `myAccessChanged`).

## 10. UI

### 10.1 Routes

| Route | Screen |
| --- | --- |
| `/w/:ws/my-tasks` | My tasks (assigned to me, grouped by category, overdue on top) |
| `/w/:ws/inbox` | Notifications inbox (shared with chat) |
| `/w/:ws/projects` | Projects list (cards or table, progress bars, lead, target date) |
| `/w/:ws/projects/:key` | Project tasks (default view: list grouped by status) |
| `/w/:ws/projects/:key/board`, `/calendar` | Same filter, other layouts |
| `/w/:ws/projects/:key/settings` | Details, members and Access panel (spec 01), workflow editor, labels |
| `/w/:ws/views/:viewId` | Saved view |
| `/w/:ws/tasks/:identifier` | Task detail (full page); old identifiers redirect to the current one |

Sidebar: Inbox (unread badge), My tasks, pinned views, Projects (expandable,
favorites first), Teams.

### 10.2 List view

- Rows: identifier, priority icon, status icon, title, labels, assignee
  avatars, due date (red when overdue), sub-task progress `2/5`, blocked
  icon. Groups with counts, collapsible, "+" button to create in that group.
- Virtualized; keyset pagination per group; real-time inserts animate in.
- Inline edits by keyboard on the focused row (section 10.6) or by clicking
  a property (opens the same pickers).
- Multi-select with `X`, `Shift+click`, `Shift+J/K`; a bottom bar shows
  "12 selected" and the batch actions.

### 10.3 Board view

- Columns from `group_by` (default status; empty columns hidden unless
  `show_empty_groups`), optional swimlanes from `sub_group_by`.
- Drag and drop changes the grouping field and the manual order
  (`moveTask`). Invalid transitions show the column as not droppable while
  dragging (transitions are known client-side).
- Cards: identifier, title, priority, assignees, labels (max 3 + count),
  due date, sub-task progress.

### 10.4 Calendar view

- Month and week modes; tasks on their `calendar_date_field` (due date by
  default); tasks with start and due dates render as spans in week mode.
- Drag a task to another day to change the date; drag the edge of a span to
  change start or due date. Unscheduled tasks in a side tray (drag onto the
  calendar to schedule).
- `perDayLimit` with "+4 more" opening the day.

### 10.5 Task detail

- Page or side peek (`Space` on a row opens the peek; `Enter` the full page).
- Left: title (inline edit), description editor (Markdown with toolbar,
  `@` mention picker, `/` block menu for headings, lists, checklists, code,
  quote), sub-tasks list with inline create, relations section, timeline
  (comments and activity merged; activity collapsed into "Ana changed status
  and priority 3 times" when consecutive), comment composer at the bottom.
- Right: property panel: status, priority, assignees, labels, project,
  start / due dates, estimate, parent, subscribers (subscribe toggle),
  source ("Created from a message in #ops", link), created / updated.
- Description conflict: if `VERSION_CONFLICT`, show the remote version and
  the local draft side by side with "Keep mine" / "Take theirs" /
  "Copy mine and reload".

### 10.6 Keyboard shortcuts

Registered in `apps/app/src/lib/shortcuts.ts` (README convention). Single
keys act on the focused task, or on the selection when there is one.

| Keys | Action |
| --- | --- |
| `C` | Create task (in the current project / group) |
| `Shift+C` | Create sub-task of the focused task |
| `Mod+Enter` | Submit the create dialog / comment |
| `J` / `K` or arrows | Next / previous task |
| `Shift+J` / `Shift+K` | Extend selection |
| `X` | Toggle selection |
| `Mod+A` | Select all in the view |
| `Enter` | Open task |
| `Space` | Toggle peek panel |
| `Esc` | Close peek / clear selection / go back |
| `S` | Change status |
| `P` | Change priority; then `0`-`4` sets it directly |
| `A` | Assign (picker) |
| `I` | Assign to me (toggle) |
| `L` | Labels |
| `D` | Due date (natural language: "fri", "in 3 days", "2027-01-15") |
| `Shift+D` | Start date |
| `E` | Estimate |
| `M` | Move to project |
| `R` | Rename (edit title) |
| `Shift+P` | Set parent |
| `B` | Add relation (blocked by / blocks / duplicates / related) |
| `Mod+Shift+.` | Copy identifier; `Mod+Shift+,` copy link |
| `Mod+Backspace` | Delete (confirm) |
| `F` | Open filter builder; `Shift+F` clear filters |
| `V` | Switch layout (list → board → calendar) |
| `G` then `M` / `I` / `P` | Go to My tasks / Inbox / Projects |
| `Mod+K` | Command palette |
| `?` | Shortcut help |
| Inbox: `E` archive, `U` mark unread, `H` snooze, `Enter` open | |

### 10.7 Command palette entries

The palette (`Mod+K`, shared component `apps/app/src/components/command/`)
gets these providers:

- "Create task" (opens composer), "Create task in <project>", "Create
  project".
- Search tasks (identifier exact match first, then title), projects, saved
  views: open on `Enter`, peek on `Shift+Enter`.
- When a task is focused or selected: every single-key action above as a
  named entry ("Change status...", "Assign to...", "Set due date...",
  "Move to project...", "Copy link", "Delete"), then their sub-pickers in
  the palette itself (status names, people, dates).
- "Go to My tasks / Inbox / Projects / <project> board".
- "Save current view as...", "Switch to board / list / calendar".

## 11. Edge cases

1. Two users change the same field at the same time: last write wins per
   field; both see the final value through `taskEvents`; activity shows both
   changes in order.
2. Task moved to a project where the current status does not exist: the
   mutation requires `statusId` or maps by category to the target's first
   status of the same category; activity records `moved_project` and the
   status change.
3. Project key renamed: aliases inserted for every existing task number in
   the same transaction (bulk `INSERT ... SELECT`); large projects (100k
   tasks) take one statement, acceptable; links redirect.
4. Assignee removed from the workspace: assignment rows cascade; activity
   writes `assignee_removed` with actor NULL (system) through the member
   removal hook before the cascade.
5. Private project made workspace-visible and back: tasks' visibility
   follows; subscribers who lose access stop receiving notifications
   (checked at delivery); their open notifications render with `subject:
   null` ("You no longer have access").
6. Mention of a task the reader cannot see: token rendered "Unavailable";
   the mentioned task's backlinks list hides the source for users who
   cannot see it.
7. Deleting a parent task: sub-tasks are not deleted; they become top-level
   (`parent_changed` activity) unless `deleteTasks` includes them.
8. Deleting a status with tasks: `setWorkflow` requires replacements;
   saved views referencing the deleted status keep the id and show it as
   "Deleted status".
9. Board drag into a column filtered out by the view: allowed; the card
   disappears from the view with a toast "ENG-12 moved to Done (hidden by
   filter)" and an Undo.
10. Undo: every single-task mutation from the UI keeps the inverse patch for
    10 s (`Mod+Z`); batch undo for `updateTasks`.
11. `updateTasks` on 250 tasks across projects where the viewer lacks
    permission on one: whole batch fails with `FORBIDDEN` naming the task
    identifier (all-or-nothing).
12. Due date reminders across time zones: date stored as `DATE`; reminders
    use the assignee's stored time zone (profile field from phase 1 if
    present, else UTC) (open question Q3).
13. Comment edited after a mention was removed: `entity_mentions` rows are
    replaced on every edit; no "unmention" notification.
14. Very long descriptions (200 KB): accepted; list queries never select
    `description` (separate field resolver with a dataloader).
15. Creating a task with a `clientMutationId` twice (retry): second call
    returns the first task (unique per creator and client id held 24 h in
    Redis, or a `tasks.client_mutation_id` column if Redis is absent;
    decision in T3).

## 12. Test plan

Unit:
- Filter AST validation and compilation (golden SQL with parameters for
  each field and comparator, relative dates with fixed clock and time zone).
- Fractional index generation (between, before first, after last,
  rebalancing threshold).
- Rich-text token parser: every token type, malformed tokens kept as text,
  identifiers converted to tokens.
- Status transition rules, cycle detection for parents and blocks.

Integration (`#[sqlx::test]`):
- Numbering under concurrency: 50 parallel `createTask` in one project yield
  numbers 1..50 without gaps or duplicates.
- Move project: number reallocated, alias resolves, activity written.
- Visibility: member sees workspace projects, not private ones; lists and
  `searchTasks` never leak private tasks; `workspaceTaskEvents` filtered.
- Workflow change with replacements updates `status_category` of tasks.
- Notifications: each rule in section 9, idempotency (replaying an event
  creates nothing new), grouping, preferences, actor not notified, snooze
  resurface job.
- `createTaskFromSource` with a fake provider: source permission denied,
  draft merge, `task_sources` row, `after_created` called after commit.

GraphQL contract: each mutation's permission and error codes (section 6 and
7.5) for owner, admin, project member, project viewer, workspace member on
private project (NOT_FOUND), non-member (NOT_FOUND).

Web app (Vitest + Solid testing library; T13 adds the setup):
- Shortcut registry: no collisions, disabled while typing.
- List keyboard flow: create with `C`, navigate, `S` change status, `X`
  select + batch label.
- Board drag (pointer events simulated) calls `moveTask` with neighbours.
- Optimistic update rolled back on error with toast.

Load: seed 100k tasks in one workspace; list query p95 < 80 ms for a filtered
grouped view, board groups < 120 ms on local Postgres.

## 13. Task list (one agent each)

| ID | Task | Depends on | Deliverables and acceptance |
| --- | --- | --- | --- |
| T1 | Rich text and mentions core | phase 1 | `richtext.rs` token parser/renderer, identifier-to-token conversion hook, `entity_mentions` migration and repository, unit tests. Used by T5 and spec 03. |
| T2 | Projects and workflow backend | R3, T1 | `projects_core` migration, template statuses seed, project service (create, update, archive, delete, restore, members, workflow with replacements, transitions), scope resolver and membership provider registration, GraphQL for projects, tests. |
| T3 | Tasks core backend | T2 | `tasks_core` migration (tasks, aliases, assignees, labels, task_labels, relations, subscriptions, activity), numbering, fractional ordering, create/update/move/batch/delete/restore, relations with cycle checks, sub-task rules, activity batches, domain events, GraphQL types and mutations, tests. |
| T4 | Task queries: filters, groups, calendar | T3 | Filter AST v1 + display v1 validation and SQL compiler, `tasks`, `taskGroups`, `taskCalendar`, `myTasks`, `searchTasks`, `taskByIdentifier` with aliases, keyset cursors per order, visibility via `Authorizer::visible`, dataloaders, performance seed script and numbers in the PR. |
| T5 | Comments, reactions, timeline | T3, T1 | `tasks_comments` migration, comment service with revisions, mentions extraction, reactions, resolve threads, `timeline` merged connection, events, tests. |
| T6 | Real-time task subscriptions | T3, phase 1 bus | `projectTaskEvents`, `workspaceTaskEvents`, `taskEvents`, `projectEvents` with per-event access re-check and `ACCESS_REVOKED`, tests with two sockets. |
| T7 | Saved views backend | T4 | `tasks_views` migration, CRUD, sharing rules (`view:share`), pins, resource scope resolver for views, tests. |
| T8 | Labels backend | T3 | Label CRUD, merge, project vs workspace scope rules, tests. (Small; can merge with T7 if one agent is free.) |
| T9 | Notifications inbox backend | T3, T5 | `notifications` migration, consumer of domain events with rules of section 9, preferences, scheduler (due soon, overdue, snooze), `notificationEvents`, queries and mutations, tests. Built generic: chat (spec 03) only adds rules. |
| T10 | UI: projects and settings | T2, R9 | Projects list, create project dialog, project settings (details, members, Access panel from R9, workflow editor with drag ordering and transitions matrix, labels). |
| T11 | UI: list, board, calendar | T4, T6, T13 | The three layouts with grouping, virtualization, drag and drop, filter builder UI (chips + popovers), display options, multi-select bottom bar, optimistic updates and undo, real-time patches. |
| T12 | Task-from-source hook | T3 | `task_sources` migration, `TaskSourceProvider` registry, `prepareTaskFromSource`, `createTaskFromSource`, a test provider; backlink field `sources`. Chat implements the provider in spec 03 task C10. |
| T13 | UI foundations: shortcuts, palette, composer | phase 1 app routing | `shortcuts.ts` registry with `?` overlay, command palette component with provider API, Markdown editor component with `@` mention picker and token rendering (shared with chat), Vitest + `@solidjs/testing-library` setup in `apps/app`. |
| T14 | UI: task detail, create composer, my tasks, inbox | T5, T9, T11, T13 | Task page and peek, property panel, timeline, comment composer, conflict dialog, create-task composer, My tasks page, Inbox page with keyboard actions and preferences screen. |

## 14. Open questions

- Q1. Should status workflows be per project (spec) or per team, shared by
  all of the team's projects?
- Q2. Multiple assignees (spec, max 10) or a single owner plus
  collaborators?
- Q3. Where does a user's time zone live (FusionAuth profile, Lokkstep user
  settings)? Needed for reminders and relative date filters.
- Q4. Should `task:delete` default to members for their own tasks beyond the
  10-minute window?
- Q5. Should estimates be points (any number) or a fixed scale (1, 2, 3, 5,
  8) configurable per project?
- Q6. Is a "Triage" state for tasks created from chat/email by people
  outside the project wanted in v1?
