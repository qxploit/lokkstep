-- Tasks and projects (spec docs/specs/02-tasks-projects.md).
--
-- Creates, in dependency order:
--   1. entity_mentions: mentions and entity links found in rich text. Shared
--      with chat, which writes it for chat messages.
--   2. projects, project_members, workflow_statuses, workflow_transitions:
--      containers of tasks with their own workflow of statuses.
--   3. tasks and what hangs off them: identifier aliases (old KEY-123 values
--      keep resolving after a move or a key rename), assignees, labels,
--      relations, subscriptions and the field-level activity history.
--   4. task_comments with their revisions and reactions.
--   5. saved_views and their sidebar pins.
--   6. notifications, notification_preferences and task_reminders_sent: the
--      inbox shared by every module (tasks now, chat later).
--   7. task_sources: where a task came from (chat message now, email later).
--   8. The workspace template of statuses, seeded for existing workspaces and,
--      through a trigger, for every new workspace.
--
-- Differences from the spec DDL, all because of what phase 1 provides today:
--   * projects.team_id has no foreign key: the groups table belongs to the
--     RBAC module and does not exist yet. The service rejects any team id
--     until it does (TEAM_NOT_FOUND).
--   * Every sort_order column uses COLLATE "C" so fractional index keys sort
--     by byte value whatever the database locale is.
--   * tasks.client_mutation_id makes createTask retries idempotent
--     (edge case 15: a column, so it works without Redis).

CREATE EXTENSION IF NOT EXISTS pg_trgm; -- title search fallback (tasks_title_trgm)

-- ------------------------------------------------------------------ mentions

CREATE TYPE mention_target_kind AS ENUM
    ('user', 'group', 'task', 'project', 'doc', 'channel', 'message', 'channel_all', 'here');

CREATE TABLE entity_mentions (
    id             UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id   UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    -- Where the mention is written.
    source_kind    TEXT NOT NULL CHECK (source_kind IN
                       ('task_description', 'task_comment', 'project_description', 'chat_message')),
    source_id      UUID NOT NULL,
    -- The task, project or channel that controls who may read the source.
    container_kind TEXT NOT NULL CHECK (container_kind IN ('task', 'project', 'channel')),
    container_id   UUID NOT NULL,
    target_kind    mention_target_kind NOT NULL,
    -- User ids are TEXT; other ids are UUIDs written as text. NULL for channel_all / here.
    target_id      TEXT,
    author_id      TEXT NOT NULL REFERENCES users (id),
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK ((target_kind IN ('channel_all', 'here')) = (target_id IS NULL))
);
CREATE UNIQUE INDEX entity_mentions_unique ON entity_mentions
    (source_kind, source_id, target_kind, target_id) NULLS NOT DISTINCT;
-- "Where was I / this task mentioned", newest first.
CREATE INDEX entity_mentions_target ON entity_mentions (workspace_id, target_kind, target_id, created_at DESC);
CREATE INDEX entity_mentions_source ON entity_mentions (source_kind, source_id);

-- ------------------------------------------------------- projects, workflow

CREATE TYPE project_visibility AS ENUM ('workspace', 'private');
CREATE TYPE project_state AS ENUM ('planned', 'active', 'paused', 'completed', 'canceled');
CREATE TYPE status_category AS ENUM ('backlog', 'unstarted', 'started', 'completed', 'canceled');
CREATE TYPE project_member_role AS ENUM ('lead', 'member', 'viewer');

CREATE TABLE projects (
    id               UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id     UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    team_id          UUID, -- a group of kind 'team'; foreign key added with the groups table
    key              TEXT NOT NULL CHECK (key ~ '^[A-Z][A-Z0-9]{1,9}$'),
    name             TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    description      TEXT NOT NULL DEFAULT '' CHECK (octet_length(description) <= 200000),
    icon             TEXT CHECK (char_length(icon) <= 32),
    color            TEXT CHECK (color ~ '^#[0-9a-f]{6}$'),
    visibility       project_visibility NOT NULL DEFAULT 'workspace',
    state            project_state NOT NULL DEFAULT 'active',
    lead_user_id     TEXT REFERENCES users (id) ON DELETE SET NULL,
    start_date       DATE,
    target_date      DATE,
    next_task_number BIGINT NOT NULL DEFAULT 1 CHECK (next_task_number > 0),
    sort_order       TEXT COLLATE "C" NOT NULL,
    created_by       TEXT REFERENCES users (id) ON DELETE SET NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    archived_at      TIMESTAMPTZ,
    deleted_at       TIMESTAMPTZ,
    deleted_by       TEXT REFERENCES users (id) ON DELETE SET NULL,
    version          INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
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
    added_by     TEXT REFERENCES users (id) ON DELETE SET NULL,
    added_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, user_id),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
CREATE INDEX project_members_user ON project_members (workspace_id, user_id);

-- Statuses. project_id NULL = the workspace template copied into new projects.
CREATE TABLE workflow_statuses (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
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
    project_id     UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    from_status_id UUID NOT NULL REFERENCES workflow_statuses (id) ON DELETE CASCADE,
    to_status_id   UUID NOT NULL REFERENCES workflow_statuses (id) ON DELETE CASCADE,
    PRIMARY KEY (project_id, from_status_id, to_status_id),
    CHECK (from_status_id <> to_status_id)
);

-- --------------------------------------------------------------------- tasks

CREATE TYPE task_relation_kind AS ENUM ('blocks', 'duplicates', 'relates');

CREATE TABLE tasks (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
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
    sort_order      TEXT COLLATE "C" NOT NULL,
    creator_id      TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- Client-generated id of the createTask call, so a retried call returns
    -- the task it already created instead of a duplicate.
    client_mutation_id TEXT CHECK (char_length(client_mutation_id) <= 100),
    completed_at    TIMESTAMPTZ,
    canceled_at     TIMESTAMPTZ,
    -- Counters maintained by the service for list rendering without joins.
    subtask_count           INTEGER NOT NULL DEFAULT 0,
    subtask_completed_count INTEGER NOT NULL DEFAULT 0,
    comment_count           INTEGER NOT NULL DEFAULT 0,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    deleted_by      TEXT REFERENCES users (id) ON DELETE SET NULL,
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
CREATE UNIQUE INDEX tasks_client_mutation ON tasks (creator_id, client_mutation_id)
    WHERE client_mutation_id IS NOT NULL;
-- Title search fallback until the search module exists.
CREATE INDEX tasks_title_trgm      ON tasks USING gin (title gin_trgm_ops) WHERE deleted_at IS NULL;

-- Old identifiers of moved tasks and renamed project keys, so links keep working.
CREATE TABLE task_identifier_aliases (
    workspace_id UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    project_key  TEXT NOT NULL,
    number       BIGINT NOT NULL,
    task_id      UUID NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, project_key, number)
);
CREATE INDEX task_identifier_aliases_task ON task_identifier_aliases (task_id);

CREATE TABLE task_assignees (
    workspace_id UUID NOT NULL,
    task_id      UUID NOT NULL,
    user_id      TEXT NOT NULL,
    assigned_by  TEXT REFERENCES users (id) ON DELETE SET NULL,
    assigned_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (task_id, user_id),
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
CREATE INDEX task_assignees_user ON task_assignees (workspace_id, user_id);

-- Labels: workspace-wide (project_id NULL) or project-only.
CREATE TABLE labels (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    project_id   UUID,
    name         TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 50),
    color        TEXT NOT NULL CHECK (color ~ '^#[0-9a-f]{6}$'),
    description  TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 300),
    created_by   TEXT REFERENCES users (id) ON DELETE SET NULL,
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
    created_by     TEXT REFERENCES users (id) ON DELETE SET NULL,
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
    actor_id     TEXT REFERENCES users (id) ON DELETE SET NULL, -- NULL = system
    -- 'created' | 'field_changed' | 'assignee_added' | 'assignee_removed' | 'label_added'
    -- | 'label_removed' | 'relation_added' | 'relation_removed' | 'moved_project'
    -- | 'parent_changed' | 'subtask_added' | 'subtask_removed' | 'deleted' | 'restored'
    -- | 'created_from_source' | 'transition_forced'
    kind         TEXT NOT NULL,
    field        TEXT, -- 'title' | 'status' | 'priority' | 'due_date' | ...
    old_value    JSONB,
    new_value    JSONB,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX task_activity_task ON task_activity (task_id, created_at, id);

-- ------------------------------------------------------------------ comments

-- Comments (one level of replies), their revisions and reactions.
CREATE TABLE task_comments (
    id                UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id      UUID NOT NULL,
    task_id           UUID NOT NULL,
    parent_comment_id UUID REFERENCES task_comments (id),
    author_id         TEXT REFERENCES users (id) ON DELETE SET NULL,
    body              TEXT NOT NULL CHECK (octet_length(body) BETWEEN 1 AND 100000),
    edited_at         TIMESTAMPTZ,
    resolved_at       TIMESTAMPTZ, -- threads can be resolved
    resolved_by       TEXT REFERENCES users (id) ON DELETE SET NULL,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at        TIMESTAMPTZ,
    deleted_by        TEXT REFERENCES users (id) ON DELETE SET NULL,
    version           INTEGER NOT NULL DEFAULT 1,
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX task_comments_task ON task_comments (task_id, created_at, id);
CREATE INDEX task_comments_parent ON task_comments (parent_comment_id) WHERE parent_comment_id IS NOT NULL;

CREATE TABLE task_comment_revisions (
    id         UUID PRIMARY KEY DEFAULT uuidv7(),
    comment_id UUID NOT NULL REFERENCES task_comments (id) ON DELETE CASCADE,
    body       TEXT NOT NULL, -- the body before the edit
    edited_by  TEXT REFERENCES users (id) ON DELETE SET NULL,
    edited_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX task_comment_revisions_comment ON task_comment_revisions (comment_id, edited_at);

CREATE TABLE task_comment_reactions (
    comment_id UUID NOT NULL REFERENCES task_comments (id) ON DELETE CASCADE,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    emoji      TEXT NOT NULL CHECK (char_length(emoji) BETWEEN 1 AND 64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (comment_id, user_id, emoji)
);

-- --------------------------------------------------------------- saved views

CREATE TYPE view_layout AS ENUM ('list', 'board', 'calendar');
CREATE TYPE view_visibility AS ENUM ('personal', 'project', 'workspace');

CREATE TABLE saved_views (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    owner_id     TEXT REFERENCES users (id) ON DELETE SET NULL,
    project_id   UUID, -- required when visibility = 'project'; optional scope for personal views
    name         TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    icon         TEXT,
    layout       view_layout NOT NULL DEFAULT 'list',
    -- Filter AST v1 (spec 7.3). Validated by the service.
    filter       JSONB NOT NULL,
    -- Grouping, sub-grouping, ordering, visible properties, options (spec 7.4).
    display      JSONB NOT NULL,
    visibility   view_visibility NOT NULL DEFAULT 'personal',
    sort_order   TEXT COLLATE "C" NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at   TIMESTAMPTZ,
    version      INTEGER NOT NULL DEFAULT 1,
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects (workspace_id, id) ON DELETE CASCADE,
    CHECK (visibility <> 'project' OR project_id IS NOT NULL),
    CHECK (visibility <> 'personal' OR owner_id IS NOT NULL)
);
CREATE INDEX saved_views_owner ON saved_views (workspace_id, owner_id)
    WHERE deleted_at IS NULL AND visibility = 'personal';
CREATE INDEX saved_views_shared ON saved_views (workspace_id, visibility, project_id)
    WHERE deleted_at IS NULL AND visibility <> 'personal';

-- Sidebar pins (personal), for any view the user can see.
CREATE TABLE saved_view_pins (
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    view_id    UUID NOT NULL REFERENCES saved_views (id) ON DELETE CASCADE,
    sort_order TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (user_id, view_id)
);

-- ------------------------------------------------------------- notifications

-- Notifications inbox, shared by every module (tasks now, chat later).
CREATE TABLE notifications (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    recipient_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- 'task.assigned' | 'task.mentioned' | 'task.commented' | 'task.status_changed'
    -- | 'task.due_soon' | 'task.overdue' | 'task.unblocked' | 'chat.mentioned'
    -- | 'project.member_added' | 'chat.dm' | 'chat.thread_reply'
    kind            TEXT NOT NULL,
    subject_kind    TEXT NOT NULL CHECK (subject_kind IN ('task', 'project', 'message', 'channel')),
    subject_id      UUID NOT NULL,
    actor_id        TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- Same group_key = one inbox row, updated in place with the newest event ("3 new comments").
    group_key       TEXT NOT NULL,
    event_count     INTEGER NOT NULL DEFAULT 1,
    -- Small denormalised preview (title, identifier, excerpt) checked against access on read.
    payload         JSONB NOT NULL DEFAULT '{}'::jsonb,
    source_event_id UUID, -- domain_events id, for idempotency
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    read_at         TIMESTAMPTZ,
    archived_at     TIMESTAMPTZ,
    snoozed_until   TIMESTAMPTZ,
    emailed_at      TIMESTAMPTZ -- for the later email channel
);
-- One open (non-archived) row per group per recipient.
CREATE UNIQUE INDEX notifications_open_group ON notifications (recipient_id, workspace_id, group_key)
    WHERE archived_at IS NULL;
CREATE INDEX notifications_inbox ON notifications (recipient_id, workspace_id, updated_at DESC, id DESC)
    WHERE archived_at IS NULL;
CREATE INDEX notifications_unread ON notifications (recipient_id, workspace_id)
    WHERE read_at IS NULL AND archived_at IS NULL;
CREATE INDEX notifications_snoozed ON notifications (snoozed_until) WHERE snoozed_until IS NOT NULL;
-- Which events already produced a notification for a recipient. A separate
-- table (not a unique index on notifications.source_event_id) because a
-- grouped row is updated in place by later events and keeps only the last id.
CREATE TABLE notification_deliveries (
    recipient_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    source_event_id UUID NOT NULL,
    delivered_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (recipient_id, source_event_id)
);

CREATE TABLE notification_preferences (
    user_id      TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL,
    in_app       BOOLEAN NOT NULL DEFAULT true,
    email        BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (user_id, workspace_id, kind)
);

-- Dedupe for scheduled reminders (due soon, overdue).
CREATE TABLE task_reminders_sent (
    task_id   UUID NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    kind      TEXT NOT NULL CHECK (kind IN ('due_soon', 'overdue')),
    due_date  DATE NOT NULL, -- re-sent if the due date changes
    sent_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (task_id, kind, due_date)
);

-- -------------------------------------------------------------- task sources

-- Where a task came from (chat message now, email later). Hook, spec section 8.
CREATE TABLE task_sources (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL,
    task_id      UUID NOT NULL,
    source_kind  TEXT NOT NULL CHECK (source_kind ~ '^[a-z][a-z_]{1,39}$'), -- 'chat_message', 'email_message'
    source_id    TEXT NOT NULL,
    -- Copy of what the source looked like when the task was created.
    snapshot     JSONB NOT NULL,
    created_by   TEXT REFERENCES users (id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, task_id) REFERENCES tasks (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX task_sources_task ON task_sources (task_id);
-- "Tasks created from this message" backlink.
CREATE INDEX task_sources_source ON task_sources (workspace_id, source_kind, source_id);

-- ------------------------------------------------- workspace status template

-- Inserts the default statuses (Backlog, Todo, In progress, In review, Done,
-- Canceled) as the template of one workspace. New projects copy the
-- template. A trigger (below) runs it for every new workspace so the
-- workspace code does not need to know about tasks.
CREATE FUNCTION seed_workflow_template(target_workspace UUID) RETURNS void
LANGUAGE sql AS $$
    INSERT INTO workflow_statuses (workspace_id, project_id, name, category, color, position, is_default)
    VALUES (target_workspace, NULL, 'Backlog',     'backlog',   '#8a8f98', 0, false),
           (target_workspace, NULL, 'Todo',        'unstarted', '#c7ccd4', 1, true),
           (target_workspace, NULL, 'In progress', 'started',   '#f2c94c', 2, false),
           (target_workspace, NULL, 'In review',   'started',   '#5e6ad2', 3, false),
           (target_workspace, NULL, 'Done',        'completed', '#4cb782', 4, false),
           (target_workspace, NULL, 'Canceled',    'canceled',  '#95a2b3', 5, false);
$$;

CREATE FUNCTION seed_workflow_template_on_workspace_insert() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM seed_workflow_template(NEW.id);
    RETURN NEW;
END;
$$;

CREATE TRIGGER workspaces_seed_workflow_template
    AFTER INSERT ON workspaces
    FOR EACH ROW EXECUTE FUNCTION seed_workflow_template_on_workspace_insert();

-- Existing workspaces get the template now.
SELECT seed_workflow_template(id) FROM workspaces;
