-- Access control (spec 01): permission catalog, roles, teams and groups,
-- scoped role assignments, the HR organisation (departments, positions,
-- position holders over time) and the append-only access audit log.
--
-- The three built-in workspace roles stay in workspace_members.role
-- (phase 1); they are also mirrored as system rows in `roles` so the API can
-- show and explain them like any other role. Every other grant is a row of
-- role_assignments: a role given to a principal (user, group or team,
-- position, department) at a scope (workspace, team, project, one resource),
-- optionally until an expiry date.
--
-- Differences with the spec's DDL, because phase 1 wins:
-- - user ids are TEXT (FusionAuth `sub`), as in `users`;
-- - workspace_members also gets an `authz_epoch`: the per-user cache epoch is
--   kept in Postgres (not only in Redis) so cached permissions are always
--   checked against the database and stay correct without Redis.

-- Needed by the exclusion constraint that forbids overlapping holdings.
CREATE EXTENSION IF NOT EXISTS btree_gist;

CREATE TYPE authz_scope_type AS ENUM ('workspace', 'team', 'project', 'resource');
CREATE TYPE authz_principal_type AS ENUM ('user', 'group', 'position', 'department');

-- ---------------------------------------------------------------- catalog

-- Every permission the code declares, synced at startup. Never edited by
-- users. A permission removed from the code is marked deprecated (not
-- deleted) so custom roles that hold it keep loading; it grants nothing.
CREATE TABLE permissions (
    name            TEXT PRIMARY KEY CHECK (name ~ '^[a-z][a-z_]*:[a-z][a-z_]*$'),
    module          TEXT NOT NULL,
    description     TEXT NOT NULL,
    scope_types     authz_scope_type[] NOT NULL CHECK (cardinality(scope_types) > 0),
    resource_types  TEXT[] NOT NULL DEFAULT '{}',
    -- Granted above a private scope, it still applies to it.
    crosses_private BOOLEAN NOT NULL DEFAULT false,
    -- Shown with a warning in the role editor.
    sensitive       BOOLEAN NOT NULL DEFAULT false,
    deprecated_at   TIMESTAMPTZ,
    synced_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- ------------------------------------------------------------------ roles

-- System roles (workspace_id NULL, defined in code, read-only) and custom
-- roles (one workspace each).
CREATE TABLE roles (
    id                     UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id           UUID REFERENCES workspaces (id) ON DELETE CASCADE,
    key                    TEXT NOT NULL CHECK (key ~ '^[a-z][a-z0-9_]{1,47}$'),
    name                   TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    description            TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    is_system              BOOLEAN NOT NULL DEFAULT false,
    assignable_scope_types authz_scope_type[] NOT NULL CHECK (cardinality(assignable_scope_types) > 0),
    -- For roles assignable at resource scope: the resource type, e.g. 'channel'.
    resource_type          TEXT,
    created_by             TEXT REFERENCES users (id) ON DELETE SET NULL,
    created_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at             TIMESTAMPTZ,
    version                INTEGER NOT NULL DEFAULT 1,
    CHECK (is_system = (workspace_id IS NULL))
);
-- One live role per key per workspace; system keys share the NULL workspace.
CREATE UNIQUE INDEX roles_key_unique ON roles (workspace_id, key) NULLS NOT DISTINCT
    WHERE deleted_at IS NULL;
CREATE INDEX roles_workspace ON roles (workspace_id) WHERE deleted_at IS NULL;

CREATE TABLE role_permissions (
    role_id         UUID NOT NULL REFERENCES roles (id) ON DELETE CASCADE,
    permission_name TEXT NOT NULL REFERENCES permissions (name),
    PRIMARY KEY (role_id, permission_name)
);
CREATE INDEX role_permissions_permission ON role_permissions (permission_name);

-- -------------------------------------------------------- teams and groups

-- Teams can be a scope and own projects and channels; groups are only
-- principals (and mention targets).
CREATE TYPE group_kind AS ENUM ('team', 'group');

CREATE TABLE groups (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind         group_kind NOT NULL,
    name         TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    -- Mention handle: @design. Unique per workspace among live groups.
    handle       TEXT NOT NULL CHECK (handle ~ '^[a-z0-9][a-z0-9_-]{1,39}$'),
    description  TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    icon         TEXT,
    color        TEXT CHECK (color ~ '^#[0-9a-f]{6}$'),
    external_id  TEXT,
    created_by   TEXT REFERENCES users (id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at   TIMESTAMPTZ,
    version      INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id)
);
CREATE UNIQUE INDEX groups_handle_unique ON groups (workspace_id, handle) WHERE deleted_at IS NULL;
CREATE INDEX groups_workspace_kind ON groups (workspace_id, kind) WHERE deleted_at IS NULL;

CREATE TABLE group_members (
    workspace_id UUID NOT NULL,
    group_id     UUID NOT NULL,
    user_id      TEXT NOT NULL,
    -- Team leads get the team_lead system role on the team.
    is_lead      BOOLEAN NOT NULL DEFAULT false,
    added_by     TEXT REFERENCES users (id) ON DELETE SET NULL,
    added_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (group_id, user_id),
    FOREIGN KEY (workspace_id, group_id) REFERENCES groups (workspace_id, id) ON DELETE CASCADE,
    -- Removing someone from the workspace removes them from its groups.
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
CREATE INDEX group_members_user ON group_members (workspace_id, user_id);

-- ------------------------------------------------------------ organisation

-- Departments form a tree inside a workspace.
CREATE TABLE departments (
    id               UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id     UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    parent_id        UUID,
    name             TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    code             TEXT CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{0,19}$'),
    description      TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 1000),
    -- Position that heads the department (shown on the org chart).
    head_position_id UUID,
    sort_order       TEXT NOT NULL DEFAULT 'm',
    external_id      TEXT,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at       TIMESTAMPTZ,
    version          INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, parent_id) REFERENCES departments (workspace_id, id),
    CHECK (parent_id IS NULL OR parent_id <> id)
);
CREATE UNIQUE INDEX departments_sibling_name ON departments (workspace_id, parent_id, lower(name))
    NULLS NOT DISTINCT WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX departments_code ON departments (workspace_id, code)
    WHERE deleted_at IS NULL AND code IS NOT NULL;
CREATE INDEX departments_parent ON departments (parent_id) WHERE deleted_at IS NULL;

-- Job posts inside a department, with a solid reporting line.
CREATE TABLE positions (
    id                     UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id           UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    department_id          UUID NOT NULL,
    title                  TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 120),
    code                   TEXT CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{0,19}$'),
    description            TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 2000),
    -- NULL for the top of the organisation.
    reports_to_position_id UUID,
    -- NULL = unlimited holders (e.g. "Sales representative").
    max_holders            INTEGER CHECK (max_holders > 0),
    external_id            TEXT,
    created_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at             TIMESTAMPTZ,
    version                INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, department_id) REFERENCES departments (workspace_id, id),
    FOREIGN KEY (workspace_id, reports_to_position_id) REFERENCES positions (workspace_id, id),
    CHECK (reports_to_position_id IS NULL OR reports_to_position_id <> id)
);
CREATE INDEX positions_department ON positions (department_id) WHERE deleted_at IS NULL;
CREATE INDEX positions_reports_to ON positions (reports_to_position_id) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX positions_code ON positions (workspace_id, code)
    WHERE deleted_at IS NULL AND code IS NOT NULL;

ALTER TABLE departments ADD FOREIGN KEY (workspace_id, head_position_id)
    REFERENCES positions (workspace_id, id) DEFERRABLE INITIALLY DEFERRED;

-- Who holds which position, over time. Future-dated rows are allowed (a
-- promotion effective next month); ended rows are kept as history.
CREATE TABLE position_holders (
    id               UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id     UUID NOT NULL,
    position_id      UUID NOT NULL,
    user_id          TEXT NOT NULL,
    is_primary       BOOLEAN NOT NULL DEFAULT true,
    starts_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    ends_at          TIMESTAMPTZ,
    assigned_by      TEXT REFERENCES users (id) ON DELETE SET NULL,
    ended_by         TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- 'manual' | 'replaced' | 'position_deleted' | 'member_removed'
    end_reason       TEXT,
    -- Set once the start / end moment was turned into audit entries (the
    -- sweeper does it for future-dated moments).
    start_applied_at TIMESTAMPTZ,
    end_applied_at   TIMESTAMPTZ,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (ends_at IS NULL OR ends_at > starts_at),
    FOREIGN KEY (workspace_id, position_id) REFERENCES positions (workspace_id, id),
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE,
    -- The same person cannot hold the same position twice at the same time.
    CONSTRAINT position_holders_no_overlap EXCLUDE USING gist (
        position_id WITH =,
        user_id WITH =,
        tstzrange(starts_at, ends_at, '[)') WITH &&
    )
);
CREATE INDEX position_holders_user ON position_holders (workspace_id, user_id, starts_at, ends_at);
CREATE INDEX position_holders_position ON position_holders (position_id, starts_at, ends_at);
CREATE INDEX position_holders_pending_start ON position_holders (starts_at) WHERE start_applied_at IS NULL;
CREATE INDEX position_holders_pending_end ON position_holders (ends_at)
    WHERE ends_at IS NOT NULL AND end_applied_at IS NULL;

-- -------------------------------------------------------- role assignments

-- A role granted to exactly one principal at one scope.
CREATE TABLE role_assignments (
    id                      UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id            UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    role_id                 UUID NOT NULL REFERENCES roles (id),
    principal_type          authz_principal_type NOT NULL,
    principal_user_id       TEXT,
    principal_group_id      UUID,
    principal_position_id   UUID,
    principal_department_id UUID,
    scope_type              authz_scope_type NOT NULL,
    -- The workspace id for workspace scope; team, project or resource id otherwise.
    scope_id                UUID NOT NULL,
    resource_type           TEXT,
    granted_by              TEXT REFERENCES users (id) ON DELETE SET NULL,
    granted_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at              TIMESTAMPTZ,
    revoked_at              TIMESTAMPTZ,
    revoked_by              TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- 'manual' | 'expired' | 'principal_deleted' | 'scope_deleted' | 'role_deleted' | 'member_removed'
    revoke_reason           TEXT,
    note                    TEXT CHECK (char_length(note) <= 500),
    CHECK (num_nonnulls(principal_user_id, principal_group_id,
                        principal_position_id, principal_department_id) = 1),
    CHECK ((principal_type = 'user')       = (principal_user_id IS NOT NULL)),
    CHECK ((principal_type = 'group')      = (principal_group_id IS NOT NULL)),
    CHECK ((principal_type = 'position')   = (principal_position_id IS NOT NULL)),
    CHECK ((principal_type = 'department') = (principal_department_id IS NOT NULL)),
    CHECK ((scope_type = 'resource') = (resource_type IS NOT NULL)),
    CHECK (scope_type <> 'workspace' OR scope_id = workspace_id),
    CHECK (expires_at IS NULL OR expires_at > granted_at),
    CHECK ((revoked_at IS NULL) = (revoke_reason IS NULL)),
    FOREIGN KEY (workspace_id, principal_user_id)
        REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, principal_group_id)
        REFERENCES groups (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, principal_position_id)
        REFERENCES positions (workspace_id, id),
    FOREIGN KEY (workspace_id, principal_department_id)
        REFERENCES departments (workspace_id, id)
);
-- At most one live assignment of a role to a principal at a scope.
CREATE UNIQUE INDEX role_assignments_live_unique ON role_assignments
    (role_id, scope_type, scope_id, principal_user_id, principal_group_id,
     principal_position_id, principal_department_id) NULLS NOT DISTINCT
    WHERE revoked_at IS NULL;
CREATE INDEX role_assignments_by_user ON role_assignments (workspace_id, principal_user_id)
    WHERE revoked_at IS NULL AND principal_user_id IS NOT NULL;
CREATE INDEX role_assignments_by_group ON role_assignments (principal_group_id)
    WHERE revoked_at IS NULL AND principal_group_id IS NOT NULL;
CREATE INDEX role_assignments_by_position ON role_assignments (principal_position_id)
    WHERE revoked_at IS NULL AND principal_position_id IS NOT NULL;
CREATE INDEX role_assignments_by_department ON role_assignments (principal_department_id)
    WHERE revoked_at IS NULL AND principal_department_id IS NOT NULL;
CREATE INDEX role_assignments_by_scope ON role_assignments (workspace_id, scope_type, scope_id)
    WHERE revoked_at IS NULL;
CREATE INDEX role_assignments_by_role ON role_assignments (role_id) WHERE revoked_at IS NULL;
-- Expiry sweeper.
CREATE INDEX role_assignments_expiring ON role_assignments (expires_at)
    WHERE revoked_at IS NULL AND expires_at IS NOT NULL;

-- ------------------------------------------------------------ cache epochs

-- Cached permissions are stamped with these counters and recomputed when
-- they move. Workspace epoch: changes that can affect many users (role
-- permissions edited, grants to groups / positions / departments, org
-- moves). Member epoch: changes for one user (a direct grant, a group
-- membership, a position holding).
ALTER TABLE workspaces ADD COLUMN authz_epoch BIGINT NOT NULL DEFAULT 1;
ALTER TABLE workspace_members ADD COLUMN authz_epoch BIGINT NOT NULL DEFAULT 1;

-- --------------------------------------------------------------- audit log

-- Append-only record of every access change, including indirect ones
-- (someone starts holding a position and so gains its roles).
CREATE TABLE authz_audit_log (
    id                UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id      UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    occurred_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- NULL = the system (expiry sweeper, scheduled position change).
    actor_user_id     TEXT,
    action            TEXT NOT NULL CHECK (action IN (
        'role.created', 'role.updated', 'role.permissions_changed', 'role.deleted',
        'assignment.granted', 'assignment.revoked', 'assignment.expired',
        'workspace_role.changed', 'member.added', 'member.removed',
        'group.created', 'group.deleted', 'group.member_added', 'group.member_removed',
        'group.lead_changed',
        'department.created', 'department.moved', 'department.deleted',
        'position.created', 'position.moved', 'position.deleted',
        'position.holder_started', 'position.holder_ended',
        'derived.granted', 'derived.revoked',
        'membership.granted', 'membership.revoked'
    )),
    -- The user whose access changed, when there is exactly one.
    target_user_id    TEXT,
    role_id           UUID,
    -- Copied so the entry stays readable after the role is deleted.
    role_key          TEXT,
    assignment_id     UUID,
    principal_type    authz_principal_type,
    -- User id, or a UUID as text.
    principal_id      TEXT,
    scope_type        authz_scope_type,
    scope_id          UUID,
    resource_type     TEXT,
    via_position_id   UUID,
    via_department_id UUID,
    via_group_id      UUID,
    -- Before/after values, permission diffs, reason, expiry...
    details           JSONB NOT NULL DEFAULT '{}'::jsonb,
    request_id        TEXT
);
CREATE INDEX authz_audit_by_time   ON authz_audit_log (workspace_id, occurred_at DESC, id DESC);
CREATE INDEX authz_audit_by_target ON authz_audit_log (workspace_id, target_user_id, occurred_at DESC)
    WHERE target_user_id IS NOT NULL;
CREATE INDEX authz_audit_by_role   ON authz_audit_log (workspace_id, role_id, occurred_at DESC)
    WHERE role_id IS NOT NULL;
CREATE INDEX authz_audit_by_scope  ON authz_audit_log (workspace_id, scope_type, scope_id, occurred_at DESC)
    WHERE scope_id IS NOT NULL;

-- Rows are immutable. DELETE is allowed only by a workspace deletion (the
-- ON DELETE CASCADE runs after the workspace row is gone, so the EXISTS
-- check below is false) or by an explicit retention purge that sets
-- lokkstep.allow_audit_purge = 'on' for its transaction.
CREATE FUNCTION authz_audit_log_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        RAISE EXCEPTION 'authz_audit_log is append-only';
    END IF;
    IF TG_OP = 'DELETE'
       AND coalesce(current_setting('lokkstep.allow_audit_purge', true), '') <> 'on'
       AND EXISTS (SELECT 1 FROM workspaces w WHERE w.id = OLD.workspace_id) THEN
        RAISE EXCEPTION 'authz_audit_log rows cannot be deleted';
    END IF;
    RETURN OLD;
END $$;
CREATE TRIGGER authz_audit_log_guard BEFORE UPDATE OR DELETE ON authz_audit_log
    FOR EACH ROW EXECUTE FUNCTION authz_audit_log_guard();
