-- Foundation of the workspace platform: users, workspaces, memberships and
-- the domain events outbox. Every later module (tasks, chat, docs...) hangs
-- its data off a workspace and records its changes as domain events.

-- One row per FusionAuth user who has used Lokkstep. FusionAuth owns the
-- identity (password, MFA, sessions); this table exists so other tables can
-- reference users with foreign keys. Upserted on every authenticated request.
CREATE TABLE users (
    id           TEXT PRIMARY KEY,                 -- FusionAuth user id (token `sub`)
    email        TEXT,                             -- from the token; NULL for username-only accounts
    display_name TEXT,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now() -- written at most every 5 minutes
);

-- Case-insensitive lookups by email (invitations, admin search).
CREATE INDEX users_email_lower_idx ON users (lower(email));

-- Built-in ("system") roles inside a workspace. Declaration order matters:
-- ORDER BY role lists owners first, then admins, then members.
CREATE TYPE workspace_role AS ENUM ('owner', 'admin', 'member');

CREATE TABLE workspaces (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(), -- the API writes UUID v7
    name       TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    -- Unique, URL-safe, never changes on rename so links keep working.
    slug       TEXT NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    created_by TEXT NOT NULL REFERENCES users (id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE workspace_members (
    workspace_id UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    user_id      TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    role         workspace_role NOT NULL DEFAULT 'member',
    joined_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id)
);

-- "Which workspaces is this user in?" (the primary key covers the reverse).
CREATE INDEX workspace_members_user_idx ON workspace_members (user_id);

-- Transactional outbox: each mutation inserts its event here in the same
-- transaction as the change. Real-time delivery reads it after commit; a
-- Kafka relay will later stream new rows (in `id` order, UUID v7 is
-- time-ordered) to other services. No foreign key on workspace_id on purpose:
-- the history must outlive the workspace it describes.
CREATE TABLE domain_events (
    id           UUID PRIMARY KEY,
    workspace_id UUID,                          -- NULL for events outside any workspace
    kind         TEXT NOT NULL,                 -- e.g. 'workspace.renamed'
    payload      JSONB NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX domain_events_workspace_idx ON domain_events (workspace_id, created_at);
