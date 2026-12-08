# 01 - RBAC, teams, groups, departments and positions

Status: ready for implementation once phase 1 (users, workspaces,
workspace_members, Authorizer, subscriptions, domain_events) is merged.
Conventions: see [README.md](README.md).

## 1. Goals

1. A **permission catalog**: every permission is a named `resource:action`
   declared in code by the module that owns the resource, with a description,
   the scope types where it can be granted, and flags. The catalog is synced
   to Postgres at startup so roles can reference it.
2. **Roles**: the three existing system workspace roles (`owner`, `admin`,
   `member`) keep working unchanged; modules add **system resource roles**
   (for example `project_lead`, `channel_member`); workspaces add **custom
   roles** made of any catalog permissions.
3. **Scoped role assignments**: a role is granted to a **principal** (user,
   group, job position, department) at a **scope** (workspace, team, project,
   or a single resource such as a channel, a task or a saved view), optionally
   until an expiry date.
4. **Teams and groups**: named sets of users. Teams can own projects and
   channels and act as a scope; groups are only principals (and mention
   targets).
5. **HR organisation**: departments (a tree), positions (job posts inside a
   department, with a reporting line to another position), and position
   holders (who holds which position, from when, until when). Holding a
   position grants every role assigned to that position, and to its
   department and parent departments, automatically; ending or changing the
   holding revokes them automatically.
6. **Effective-permission resolution** that is correct without caches, fast
   with them, and invalidated precisely on every change.
7. An **append-only audit log** of every grant and revoke, including the ones
   that happen indirectly (someone starts holding a position).
8. An **explanation API**: "why does X have (or not have) permission P on Y",
   returning every path that grants it.
9. **UI**: roles list, role editor, permissions matrix, assignments per
   scope, groups and teams, org chart, and an Access tab on each person.

## 2. Non-goals (this version)

- Explicit **deny** rules. Effective permissions are the union of grants;
  privacy comes from private resources (section 7.4), not from denies.
- Nested groups (a group inside a group). Departments are a tree; groups are
  flat.
- Attribute-based rules (conditions such as "only tasks I created").
  Ownership rules that modules need (edit your own comment) are written in
  the module, not as policy.
- Custom roles shared across workspaces, and organisation-level (multi
  workspace) administration.
- Approval workflows for access requests (an "access request" inbox can be
  built on the explanation API later).
- HR data beyond structure: salaries, contracts, leave. Positions carry only
  what access and reporting need.
- SCIM or directory sync. The data model leaves room for an `external_id`
  on groups, departments and positions.
- Changing the platform-wide FusionAuth roles (`Viewer::roles`); they stay
  out of workspace authorization.

## 3. User stories

| # | As | I want to | So that |
| --- | --- | --- | --- |
| U1 | workspace owner | create a "Finance reviewer" role with `task:view`, `task:comment` and `project:view` | auditors can read finance work without editing it |
| U2 | admin | grant "Finance reviewer" to the group "External auditors" on the project "FY27 close" only | they see that project and nothing else |
| U3 | admin | grant `project_lead` to the position "Head of Sales" on the "Sales" team | whoever holds that post leads every Sales project, now and after a hand-over |
| U4 | HR manager | move Dana from "Sales rep" to "Head of Sales" on 2027-01-01 | she gains the lead rights on that date and loses the rep rights on the same date, without anyone touching roles |
| U5 | admin | grant "Read-only" to the department "Finance" at workspace scope | everyone in Finance and its sub-departments can read the workspace |
| U6 | admin | give a contractor `project_member` on one project until 2027-03-31 | access ends by itself |
| U7 | member | see why I cannot edit a task | I know whom to ask |
| U8 | admin | ask "why does Sam have `channel:manage` on #ops" | I can see it comes from the position "Ops lead" via the department "Operations" and fix it at the source |
| U9 | owner | see a matrix of permissions by role and edit custom roles in place | I can review the whole policy in one screen |
| U10 | security reviewer | export the audit log for a date range, filtered by user | I can show who granted what and when |
| U11 | admin | see the org chart with reporting lines and vacant positions | I can manage the organisation where access is derived from |
| U12 | team lead | add and remove members of my team | without being a workspace admin |

## 4. Concepts

```
principal  = user | group (team or group) | position | department
scope      = workspace | team | project | resource(type, id)
grant      = role assignment: (role, principal, scope, expires_at?)
             | system workspace role (workspace_members.role)
             | implicit membership role (module membership rows, see 7.3)
effective permissions(user, scope) = union of permissions of every grant
             whose principal includes the user and whose scope is the
             scope itself or one of its ancestors (privacy rule 7.4)
```

Scope ancestry (each module registers how its resources resolve):

| Scope | Ancestors, nearest first |
| --- | --- |
| workspace | (none) |
| team | workspace |
| project | team (if `projects.team_id` is set), workspace |
| resource `task` | project of the task, then the project's ancestors |
| resource `channel` | team (if `channels.team_id`), workspace |
| resource `saved_view` | project (if the view belongs to one), then its ancestors; otherwise workspace |
| resource `doc` (later) | its container, then the container's ancestors |

Principal expansion for a user `u` at time `now`:

- the user `u`;
- every group and team where `u` is in `group_members`;
- every position `p` with a `position_holders` row for `u` where
  `starts_at <= now AND (ends_at IS NULL OR ends_at > now)`;
- every department that contains one of those positions, **and every
  ancestor of those departments** (a grant on "Finance" covers people in
  "Finance / Payables").

## 5. Permission catalog

### 5.1 Declaration in code

The current `enum Permission` (6 variants) becomes a small copyable handle,
so that each module declares its own permissions without editing a central
enum:

```rust
// services/api/src/permissions/catalog.rs

/// A named capability `resource:action`. Compare by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Permission(&'static str);

impl Permission {
    pub const fn new(name: &'static str) -> Self { Self(name) }
    pub fn name(self) -> &'static str { self.0 }
}

/// Everything the engine and the UI need to know about one permission.
pub struct PermissionDef {
    pub permission: Permission,
    /// Module that declares it: "workspace", "access", "tasks", "chat".
    pub module: &'static str,
    /// One sentence shown in the role editor.
    pub description: &'static str,
    /// Scope types where a role holding it may be assigned.
    pub scope_types: &'static [ScopeType],
    /// Resource types this permission applies to when granted at resource scope.
    pub resource_types: &'static [&'static str],
    /// Granted above a private resource, it still applies to it (7.4).
    pub crosses_private: bool,
    /// Shown with a warning in the role editor (data export, access admin).
    pub sensitive: bool,
}
```

- Each module exposes `pub const PERMISSIONS: &[PermissionDef]` in its
  `permissions.rs`, and named constants (`pub const TASK_VIEW: Permission =
  Permission::new("task:view");`).
- `permissions::catalog::all()` concatenates the module slices in a fixed
  order. A unit test asserts: names unique, `resource:action` regex
  `^[a-z][a-z_]*:[a-z][a-z_]*$`, every system role references only cataloged
  permissions, every permission has at least one scope type.
- At startup the catalog is upserted into `permissions` (section 6). A
  permission removed from code is marked `deprecated_at` (not deleted) so
  custom roles that hold it keep loading; deprecated permissions grant
  nothing and are shown struck through in the role editor.
- Each permission gets a dense index (sorted by name at startup) so a set of
  permissions is a fixed-size bitset (`PermissionSet`, `[u64; N]`).

### 5.2 Catalog (this spec plus specs 02 and 03)

Existing phase 1 names are kept exactly.

| Permission | Module | Scopes | Flags | Meaning |
| --- | --- | --- | --- | --- |
| `workspace:view` | workspace | workspace | | See the workspace and receive its events |
| `workspace:rename` | workspace | workspace | | Change the workspace name |
| `workspace:leave` | workspace | workspace | | Leave the workspace yourself |
| `workspace:delete` | workspace | workspace | sensitive | Delete the workspace |
| `members:view` | workspace | workspace | | List members and their system roles |
| `members:manage` | workspace | workspace | | Invite, change the system role of, and remove non-owner members |
| `members:manage_owners` | workspace | workspace | sensitive | Grant or remove the owner role, remove owners |
| `roles:view` | access | workspace | | See roles, the matrix and assignments |
| `roles:manage` | access | workspace | sensitive | Create, edit and delete custom roles |
| `roles:assign` | access | workspace, team, project, resource | sensitive | Grant and revoke role assignments at this scope |
| `groups:view` | access | workspace | | See groups and teams and their members |
| `groups:manage` | access | workspace | | Create, rename, delete groups and teams |
| `group:manage_members` | access | workspace, team | | Add and remove members of a group or team (team leads get it on their team) |
| `org:view` | access | workspace | | See departments, positions, reporting lines and holders |
| `org:manage` | access | workspace | sensitive | Edit departments and positions, assign and end position holdings |
| `audit:view` | access | workspace | sensitive, crosses_private | Read and export the access audit log |
| `access:explain` | access | workspace, team, project | crosses_private | Explain the access of other users (explaining your own access needs nothing) |
| `project:create` | tasks | workspace, team | | Create projects |
| `project:view` | tasks | workspace, team, project | | See a project and its settings |
| `project:update` | tasks | workspace, team, project | | Rename, describe, set lead, dates, state |
| `project:archive` | tasks | workspace, team, project | | Archive and unarchive |
| `project:delete` | tasks | workspace, team, project | sensitive | Delete a project and its tasks |
| `project:manage_members` | tasks | workspace, team, project | | Add and remove project members, change their project role |
| `project:manage_workflow` | tasks | workspace, team, project | | Edit statuses and transitions |
| `project:manage_any` | tasks | workspace | crosses_private | List, archive and manage members of private projects without being a member (content still hidden) |
| `task:view` | tasks | workspace, team, project, resource(task) | | Read tasks, comments and activity |
| `task:create` | tasks | workspace, team, project | | Create tasks and sub-tasks |
| `task:update` | tasks | workspace, team, project, resource(task) | | Edit fields, move between projects, relations |
| `task:assign` | tasks | workspace, team, project, resource(task) | | Change assignees |
| `task:delete` | tasks | workspace, team, project | | Delete tasks |
| `task:comment` | tasks | workspace, team, project, resource(task) | | Write comments and react |
| `comment:moderate` | tasks | workspace, team, project | | Edit history view and delete other people's comments |
| `label:manage` | tasks | workspace, project | | Create, rename, recolor, delete labels |
| `view:share` | tasks | workspace, team, project | | Publish saved views to the workspace or a project |
| `channel:create_public` | chat | workspace, team | | Create public channels |
| `channel:create_private` | chat | workspace, team | | Create private channels |
| `channel:view` | chat | workspace, team, resource(channel) | | See a channel and read its messages (public channels: without joining) |
| `channel:join` | chat | workspace, team, resource(channel) | | Join a public channel |
| `channel:post` | chat | workspace, team, resource(channel) | | Post messages, reply in threads, react |
| `channel:mention_all` | chat | workspace, team, resource(channel) | | Use `<!channel>` and `<!here>` |
| `channel:invite` | chat | workspace, team, resource(channel) | | Add members to a channel |
| `channel:manage` | chat | workspace, team, resource(channel) | | Rename, topic, posting policy, archive, remove members |
| `channel:manage_any` | chat | workspace | crosses_private | Manage and archive private channels without reading them |
| `message:pin` | chat | workspace, team, resource(channel) | | Pin and unpin messages |
| `message:moderate` | chat | workspace, team, resource(channel) | | Delete other people's messages, see edit history of any message |
| `dm:create` | chat | workspace | | Start DMs and group DMs |
| `attachment:upload` | chat | workspace | | Upload files |
| `bot:manage` | chat | workspace | sensitive | Create bots and agents, rotate their tokens |

### 5.3 System roles

System roles are defined in code (`permissions::system_roles`), synced to
`roles` / `role_permissions` with `workspace_id IS NULL` and
`is_system = true`, and cannot be edited or deleted.

Workspace roles (stored per member in `workspace_members.role`, unchanged):

| Permission | owner | admin | member |
| --- | --- | --- | --- |
| workspace:view, workspace:leave, members:view | yes | yes | yes |
| workspace:rename, members:manage | yes | yes | |
| workspace:delete, members:manage_owners | yes | | |
| roles:view, groups:view, org:view | yes | yes | yes |
| roles:manage, roles:assign, groups:manage, group:manage_members, org:manage, audit:view, access:explain | yes | yes | |
| project:create, project:view, task:view, task:create, task:update, task:assign, task:comment | yes | yes | yes |
| project:update, project:archive, project:manage_members, project:manage_workflow, label:manage, view:share, comment:moderate, task:delete | yes | yes | |
| project:delete, project:manage_any | yes | yes | |
| channel:create_public, channel:create_private, channel:view, channel:join, channel:post, dm:create, attachment:upload | yes | yes | yes |
| channel:invite | yes | yes | yes |
| channel:mention_all, channel:manage, message:pin, message:moderate, channel:manage_any, bot:manage | yes | yes | |

Note: `project:view`, `task:*` and `channel:view` granted at workspace scope
by the `member` role apply to **workspace-visible** projects and **public**
channels only (privacy rule 7.4).

System resource roles (assignable at their resource scope, also produced
implicitly by module membership rows, section 7.3):

| Role key | Scope | Permissions |
| --- | --- | --- |
| `team_lead` | team | group:manage_members, project:create, project:update, project:archive, project:manage_members, project:manage_workflow, label:manage, view:share, channel:create_public, channel:create_private, channel:manage, roles:assign, access:explain |
| `team_member` | team | project:view, project:create, task:view, task:create, task:update, task:assign, task:comment, channel:view, channel:join, channel:post |
| `project_lead` | project | project:view, project:update, project:archive, project:manage_members, project:manage_workflow, task:view, task:create, task:update, task:assign, task:delete, task:comment, comment:moderate, label:manage, view:share, roles:assign, access:explain |
| `project_member` | project | project:view, task:view, task:create, task:update, task:assign, task:comment |
| `project_viewer` | project | project:view, task:view, task:comment |
| `task_collaborator` | resource(task) | task:view, task:update, task:assign, task:comment |
| `channel_admin` | resource(channel) | channel:view, channel:post, channel:mention_all, channel:invite, channel:manage, message:pin, message:moderate, roles:assign |
| `channel_member` | resource(channel) | channel:view, channel:post, channel:invite, message:pin |
| `channel_reader` | resource(channel) | channel:view |

### 5.4 Custom roles

- Belong to one workspace, have a `key` (stable, `^[a-z][a-z0-9_]{1,47}$`,
  unique per workspace and distinct from system keys), a name, a
  description, a set of permissions and the list of scope types where they
  may be assigned (`assignable_scope_types`, computed as the intersection of
  what its permissions allow, editable down but not up).
- Editing the permissions of a role used by assignments is allowed; the
  editor shows how many principals and users it affects before saving
  (`rolePreviewChange`).
- Deleting a role with active assignments fails with `ROLE_IN_USE` unless
  `revokeAssignments: true` is passed (then every assignment is revoked and
  audited first).
- Limits: 200 custom roles per workspace (`TOO_MANY_ITEMS`).

## 6. Data model (Postgres DDL)

Migration `YYYYMMDDHHMMSS_access_rbac.sql` (task R2) and
`YYYYMMDDHHMMSS_access_org.sql` (task R5).

```sql
-- Access control: permission catalog, roles, groups and teams, role
-- assignments and the audit log. Departments, positions and holders follow
-- in the org migration. Workspace system roles stay in
-- workspace_members.role (phase 1).

CREATE EXTENSION IF NOT EXISTS btree_gist;  -- exclusion constraint on holdings

CREATE TYPE authz_scope_type AS ENUM ('workspace', 'team', 'project', 'resource');
CREATE TYPE authz_principal_type AS ENUM ('user', 'group', 'position', 'department');

-- Catalog, synced from code at startup (5.1). Never edited by users.
CREATE TABLE permissions (
    name            TEXT PRIMARY KEY CHECK (name ~ '^[a-z][a-z_]*:[a-z][a-z_]*$'),
    module          TEXT NOT NULL,
    description     TEXT NOT NULL,
    scope_types     authz_scope_type[] NOT NULL CHECK (cardinality(scope_types) > 0),
    resource_types  TEXT[] NOT NULL DEFAULT '{}',
    crosses_private BOOLEAN NOT NULL DEFAULT false,
    sensitive       BOOLEAN NOT NULL DEFAULT false,
    deprecated_at   TIMESTAMPTZ,
    synced_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- System roles (workspace_id NULL) and custom roles.
CREATE TABLE roles (
    id                     UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id           UUID REFERENCES workspaces(id) ON DELETE CASCADE,
    key                    TEXT NOT NULL CHECK (key ~ '^[a-z][a-z0-9_]{1,47}$'),
    name                   TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    description            TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    is_system              BOOLEAN NOT NULL DEFAULT false,
    assignable_scope_types authz_scope_type[] NOT NULL CHECK (cardinality(assignable_scope_types) > 0),
    -- For roles assignable at resource scope: the resource type, e.g. 'channel'.
    resource_type          TEXT,
    created_by             TEXT REFERENCES users(id) ON DELETE SET NULL,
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
    role_id         UUID NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    permission_name TEXT NOT NULL REFERENCES permissions(name),
    PRIMARY KEY (role_id, permission_name)
);
CREATE INDEX role_permissions_permission ON role_permissions (permission_name);

-- Teams (can be a scope, own projects and channels) and groups (principals only).
CREATE TYPE group_kind AS ENUM ('team', 'group');

CREATE TABLE groups (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    kind         group_kind NOT NULL,
    name         TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    -- Mention handle: @design. Unique per workspace among live groups.
    handle       TEXT NOT NULL CHECK (handle ~ '^[a-z0-9][a-z0-9_-]{1,39}$'),
    description  TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    icon         TEXT,
    color        TEXT CHECK (color ~ '^#[0-9a-f]{6}$'),
    external_id  TEXT,
    created_by   TEXT REFERENCES users(id) ON DELETE SET NULL,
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
    -- Team leads get the team_lead system role on the team (7.3).
    is_lead      BOOLEAN NOT NULL DEFAULT false,
    added_by     TEXT REFERENCES users(id) ON DELETE SET NULL,
    added_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (group_id, user_id),
    FOREIGN KEY (workspace_id, group_id) REFERENCES groups (workspace_id, id) ON DELETE CASCADE,
    -- Removing someone from the workspace removes them from its groups.
    -- The service revokes and audits explicitly first; the cascade is a safety net.
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
CREATE INDEX group_members_user ON group_members (workspace_id, user_id);

-- Role assignments. Exactly one principal column is set.
CREATE TABLE role_assignments (
    id                      UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id            UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    role_id                 UUID NOT NULL REFERENCES roles(id),
    principal_type          authz_principal_type NOT NULL,
    principal_user_id       TEXT,
    principal_group_id      UUID,
    principal_position_id   UUID,   -- FK added by the org migration
    principal_department_id UUID,   -- FK added by the org migration
    scope_type              authz_scope_type NOT NULL,
    -- workspace id for workspace scope; team, project or resource id otherwise.
    scope_id                UUID NOT NULL,
    resource_type           TEXT,
    granted_by              TEXT REFERENCES users(id) ON DELETE SET NULL,
    granted_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at              TIMESTAMPTZ,
    revoked_at              TIMESTAMPTZ,
    revoked_by              TEXT REFERENCES users(id) ON DELETE SET NULL,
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
        REFERENCES groups (workspace_id, id) ON DELETE CASCADE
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
-- Expiry sweeper (section 7.6).
CREATE INDEX role_assignments_expiring ON role_assignments (expires_at)
    WHERE revoked_at IS NULL AND expires_at IS NOT NULL;

-- Cache epochs mirrored in Postgres so the API works without Redis (7.5).
ALTER TABLE workspaces ADD COLUMN authz_epoch BIGINT NOT NULL DEFAULT 1;

-- Append-only audit log of every access change.
CREATE TABLE authz_audit_log (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    occurred_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- NULL = the system (expiry sweeper, scheduled position change).
    actor_user_id   TEXT,
    action          TEXT NOT NULL CHECK (action IN (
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
    -- The user whose access changed, when there is exactly one (for per-person history).
    target_user_id  TEXT,
    role_id         UUID,
    role_key        TEXT,      -- copied so the entry stays readable after role deletion
    assignment_id   UUID,
    principal_type  authz_principal_type,
    principal_id    TEXT,      -- user id, or UUID as text
    scope_type      authz_scope_type,
    scope_id        UUID,
    resource_type   TEXT,
    via_position_id   UUID,
    via_department_id UUID,
    via_group_id      UUID,
    -- before/after values, permission diffs, reason, expiry...
    details         JSONB NOT NULL DEFAULT '{}'::jsonb,
    request_id      TEXT
);
CREATE INDEX authz_audit_by_time   ON authz_audit_log (workspace_id, occurred_at DESC, id DESC);
CREATE INDEX authz_audit_by_target ON authz_audit_log (workspace_id, target_user_id, occurred_at DESC)
    WHERE target_user_id IS NOT NULL;
CREATE INDEX authz_audit_by_role   ON authz_audit_log (workspace_id, role_id, occurred_at DESC)
    WHERE role_id IS NOT NULL;
CREATE INDEX authz_audit_by_scope  ON authz_audit_log (workspace_id, scope_type, scope_id, occurred_at DESC)
    WHERE scope_id IS NOT NULL;

-- Rows are immutable. DELETE is allowed only by a workspace deletion
-- (ON DELETE CASCADE runs as a DELETE) or an explicit retention purge that
-- sets lokkstep.allow_audit_purge = 'on' for its transaction.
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
```

Note on the cascade: when a workspace is deleted, Postgres deletes the
`workspaces` row before cascading, so the `EXISTS` check is false and the
cascade passes; deleting log rows of a live workspace is refused.

Org migration (task R5):

```sql
-- HR organisation: departments (tree), positions (with reporting lines)
-- and who holds them over time. Roles granted to a position or department
-- apply to its current holders (01 spec, section 7).

CREATE TABLE departments (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    parent_id    UUID,
    name         TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    code         TEXT CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{0,19}$'),
    description  TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 1000),
    -- Position that heads the department (shown on the org chart).
    head_position_id UUID,
    sort_order   TEXT NOT NULL DEFAULT 'm',
    external_id  TEXT,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at   TIMESTAMPTZ,
    version      INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, parent_id) REFERENCES departments (workspace_id, id),
    CHECK (parent_id IS NULL OR parent_id <> id)
);
CREATE UNIQUE INDEX departments_sibling_name ON departments (workspace_id, parent_id, lower(name))
    NULLS NOT DISTINCT WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX departments_code ON departments (workspace_id, code)
    WHERE deleted_at IS NULL AND code IS NOT NULL;
CREATE INDEX departments_parent ON departments (parent_id) WHERE deleted_at IS NULL;

CREATE TABLE positions (
    id                     UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id           UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    department_id          UUID NOT NULL,
    title                  TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 120),
    code                   TEXT CHECK (code ~ '^[A-Z0-9][A-Z0-9_-]{0,19}$'),
    description            TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 2000),
    -- Solid reporting line; NULL for the top of the organisation.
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

-- Who holds which position, over time. Future-dated rows are allowed
-- (a promotion effective next month); ended rows are kept as history.
CREATE TABLE position_holders (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL,
    position_id   UUID NOT NULL,
    user_id       TEXT NOT NULL,
    is_primary    BOOLEAN NOT NULL DEFAULT true,
    starts_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    ends_at       TIMESTAMPTZ,
    assigned_by   TEXT REFERENCES users(id) ON DELETE SET NULL,
    ended_by      TEXT REFERENCES users(id) ON DELETE SET NULL,
    -- 'manual' | 'replaced' | 'position_deleted' | 'member_removed'
    end_reason    TEXT,
    -- Set when the start/end moment was turned into audit + cache bumps (7.6).
    start_applied_at TIMESTAMPTZ,
    end_applied_at   TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (ends_at IS NULL OR ends_at > starts_at),
    FOREIGN KEY (workspace_id, position_id) REFERENCES positions (workspace_id, id),
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE,
    -- The same person cannot hold the same position twice at the same time.
    EXCLUDE USING gist (
        position_id WITH =,
        user_id WITH =,
        tstzrange(starts_at, ends_at, '[)') WITH &&
    )
);
CREATE INDEX position_holders_user ON position_holders (workspace_id, user_id, starts_at, ends_at);
CREATE INDEX position_holders_position ON position_holders (position_id, starts_at, ends_at);
-- Sweeper: holdings whose start or end moment has passed but was not applied yet.
CREATE INDEX position_holders_pending_start ON position_holders (starts_at) WHERE start_applied_at IS NULL;
CREATE INDEX position_holders_pending_end ON position_holders (ends_at)
    WHERE ends_at IS NOT NULL AND end_applied_at IS NULL;

ALTER TABLE role_assignments
    ADD FOREIGN KEY (workspace_id, principal_position_id) REFERENCES positions (workspace_id, id),
    ADD FOREIGN KEY (workspace_id, principal_department_id) REFERENCES departments (workspace_id, id);
```

`max_holders` is enforced in the service under the org lock (7.7), since it
depends on overlapping time ranges.

## 7. Authorization engine

### 7.1 Trait changes (backwards compatible)

```rust
pub enum Scope {
    Workspace(Uuid),
    Team { workspace_id: Uuid, team_id: Uuid },
    Project { workspace_id: Uuid, project_id: Uuid },
    Resource { workspace_id: Uuid, resource_type: &'static str, resource_id: Uuid },
}

pub trait Authorizer: Send + Sync {
    /// Unchanged signature.
    fn check<'a>(&'a self, viewer: &'a Viewer, permission: Permission, scope: Scope)
        -> BoxFuture<'a, Result<Decision, AppError>>;

    /// Every permission the viewer holds at `scope`.
    fn effective<'a>(&'a self, viewer: &'a Viewer, scope: Scope)
        -> BoxFuture<'a, Result<PermissionSet, AppError>>;

    /// For list queries: which containers of `scope_type` inside the workspace
    /// grant `permission`. `All` means "every non-private one, plus `extra`".
    fn visible<'a>(&'a self, viewer: &'a Viewer, workspace_id: Uuid,
                   permission: Permission, scope_type: ScopeTypeOrResource)
        -> BoxFuture<'a, Result<Visibility, AppError>>;

    /// Full explanation with every path (section 7.8).
    fn explain<'a>(&'a self, subject_user_id: &'a str, permission: Permission, scope: Scope)
        -> BoxFuture<'a, Result<AccessExplanation, AppError>>;
}

pub enum Visibility {
    /// All non-private containers, plus these private ones.
    AllPublicPlus(Vec<Uuid>),
    /// Only these containers.
    Only(Vec<Uuid>),
    None,
}
```

`Decision` keeps `Allow`, `DenyNotMember` (renamed in docs to "no
visibility": reported as `NOT_FOUND` for the scope's type, e.g. "Project not
found.") and `DenyMissingPermission`. Rule: when the permission is missing,
the engine checks the scope's `*:view` permission (from the module's
`ScopeResolver`); if the viewer cannot see the scope either, the decision is
`DenyNotMember`, so outsiders cannot learn that a private project exists.

`require` maps `DenyNotMember` to `NOT_FOUND` with the scope's type name.
`SystemRoleAuthorizer` is replaced by `RbacAuthorizer`; the system-role
mapping functions stay (they feed the system roles).

### 7.2 Module hooks

Each module registers, at startup, in `permissions::registry`:

```rust
/// Resolves a scope's ancestors and privacy. One per scope/resource type.
pub trait ScopeResolver: Send + Sync {
    fn resource_type(&self) -> &'static str;          // "project", "task", "channel"
    fn view_permission(&self) -> Permission;            // used for hiding (7.1)
    /// Nearest first, the scope itself excluded, workspace last.
    /// Returns None if the resource does not exist (or is deleted).
    fn ancestors<'a>(&'a self, db: &'a PgPool, id: Uuid)
        -> BoxFuture<'a, Result<Option<ResolvedScope>, AppError>>;
}

pub struct ResolvedScope {
    pub workspace_id: Uuid,
    pub is_private: bool,
    pub chain: Vec<(ScopeKey, bool /* private */)>,
}

/// Turns module membership rows into implicit system resource roles (7.3).
pub trait MembershipProvider: Send + Sync {
    fn scope_type(&self) -> &'static str;               // "team", "project", "channel"
    fn roles_of<'a>(&'a self, db: &'a PgPool, workspace_id: Uuid, user_id: &'a str)
        -> BoxFuture<'a, Result<Vec<(Uuid /* scope id */, &'static str /* role key */)>, AppError>>;
}
```

Scope chains change rarely (a project moves to another team, a task moves to
another project); each resolver caches `ancestors` in-process for 60 s and
the moving mutation bumps the workspace epoch.

### 7.3 Implicit membership roles

Modules keep their own membership tables because they carry module data
(read state, notification level). Membership counts as a grant:

| Membership row | Implicit role at scope |
| --- | --- |
| `group_members` of a team, `is_lead = false` | `team_member` on the team |
| `group_members` of a team, `is_lead = true` | `team_lead` and `team_member` on the team |
| `project_members.role` (spec 02) | `project_lead` / `project_member` / `project_viewer` on the project |
| `channel_members.role` (spec 03) | `channel_admin` / `channel_member` on the channel |
| `task_assignees` (spec 02) | none (assignment does not grant access by itself) |

Adding or removing membership rows writes `membership.granted` /
`membership.revoked` audit entries and bumps the user's epoch.

### 7.4 Privacy rule

A scope is private when its module says so (project `visibility =
'private'`, channel `kind IN ('private', 'dm', 'group_dm')`). For a check on
scope `s` with chain `C = [s, a1, a2, ..., workspace]`:

1. Let `i` be the index of the **nearest private scope** in `C` (the scope
   itself or an ancestor; `None` if no scope in the chain is private).
2. Grants at scopes `C[0..=i]` (the private scope and everything below it)
   apply normally.
3. Grants at scopes above `C[i]` apply **only** for permissions flagged
   `crosses_private` (`project:manage_any`, `channel:manage_any`,
   `audit:view`, `access:explain`).

Consequence: owners and admins do not read private channels or private
projects unless they are members. They can still list them, archive them
and manage their members through the `*:manage_any` permissions, which never
include content permissions. (Open question Q1.)

### 7.5 Resolution algorithm and caching

```
fn effective(user u, scope s) -> PermissionSet:
  ws        = workspace_of(s)
  sys_role  = workspace_members.role(ws, u)          -- None => return EMPTY (no visibility)
  chain     = resolver(s).ancestors() prepended with s; private flags per entry
  i_priv    = index of nearest private entry, or None
  grants    = user_grants(ws, u)                     -- cached, see below
  result    = EMPTY
  for (k, entry) in chain.enumerate():
      g = grants.by_scope[entry.key] (union of role permission sets) or EMPTY
      if entry.key is the workspace: g = g | system_role_permissions(sys_role)
      if i_priv is Some and k > i_priv: g = g & CROSSES_PRIVATE_MASK
      result |= g
  result &= ~DEPRECATED_MASK
  return result

fn user_grants(ws, u) -> UserGrants:               -- map ScopeKey -> PermissionSet
  principals = {user u}
             ∪ groups(u)
             ∪ positions held by u at now()
             ∪ departments of those positions and all their ancestors
  rows  = role_assignments live (revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now()))
          WHERE principal IN principals
  rows += implicit membership roles from every MembershipProvider
  fold rows into by_scope[(scope_type, scope_id)] |= role_permissions(role)
  also return min(expires_at of rows, next start/end of u's holdings) as `valid_until`
```

`user_grants` is one SQL round trip for assignments (a CTE that expands
principals: `group_members`, `position_holders`, recursive `departments`)
plus one per membership provider (indexed by `(workspace_id, user_id)`).

Cache layers:

| Layer | Key | Value | TTL |
| --- | --- | --- | --- |
| Request | `(scope, permission)` | `Decision` | request lifetime |
| In-process (moka, 10k entries) | `(ws, ws_epoch, u, user_epoch)` | `UserGrants` | `min(60 s, valid_until - now)` |
| Redis | `authz:g:{ws}:{ws_epoch}:{u}:{user_epoch}` | `UserGrants` (bincode or JSON) | `min(10 min, valid_until - now)` |
| Role permission sets | `(role_id, role.version)` | `PermissionSet` | process lifetime |

Epochs:

- `authz:epoch:{ws}` (Redis `INCR`, mirrored in `workspaces.authz_epoch`):
  bumped by changes that can affect many users: role permissions edited or
  role deleted; assignment granted/revoked to a group, position or
  department; department or position moved or deleted; a resource moved to
  another container; project or channel privacy changed.
- `authz:uepoch:{ws}:{u}` (Redis `INCR`, no Postgres mirror): bumped by
  changes for one user: assignment to the user, group membership change,
  position holding started/ended, module membership change, system role
  change, member removed.
- Epochs are read once per request with one `MGET` and kept in the request
  context; WebSocket subscriptions re-read them before delivering each event
  (cheap, pipelined) so access changes apply to open sockets immediately.
- Bumps happen **after commit** (the service collects them during the
  transaction and runs them in the commit hook). A crash between commit and
  bump is bounded by the TTLs above; the epoch is also bumped by the outbox
  relay when it publishes `authz.*` events, which closes the gap.
- Without Redis: no Redis layer; the in-process layer uses
  `workspaces.authz_epoch` (read per request) and a user epoch of 0 with a
  10 s TTL.

`valid_until` makes expiries and future-dated holdings take effect at the
right second without waiting for the sweeper.

### 7.6 Time-based changes (sweeper)

A background task (`access::sweeper`, one leader across instances via
`pg_try_advisory_lock(hashtext('access_sweeper'))`) runs every 30 s:

1. Assignments with `expires_at <= now()` and `revoked_at IS NULL`: set
   `revoked_at = expires_at`, `revoke_reason = 'expired'`, write
   `assignment.expired` audit, emit `authz.assignment.expired`, bump epochs.
2. Holdings with `starts_at <= now()` and `start_applied_at IS NULL`: write
   `position.holder_started` and one `derived.granted` per role reachable
   through that position (position assignments plus department chain), set
   `start_applied_at`, bump the user epoch, emit events.
3. Same for `ends_at <= now()` with `end_applied_at IS NULL` and
   `derived.revoked`.

Correctness does not depend on the sweeper (resolution filters by time); the
sweeper makes the audit log and notifications complete.

### 7.7 Write-side rules

- **No escalation**: to create or edit a role, the actor needs
  `roles:manage` and must hold every permission they add at workspace scope
  (owners are exempt). To grant a role at scope `S`, the actor needs
  `roles:assign` at `S` and must hold every permission of the role at `S`.
  Violation: `ESCALATION_DENIED` (message lists the missing permissions).
- Role scope compatibility: granting a role at a scope type not in its
  `assignable_scope_types`, or at a resource type different from its
  `resource_type`, fails with `ROLE_SCOPE_MISMATCH`.
- The scope must exist and belong to the workspace (`INVALID_SCOPE`); the
  principal must exist and belong to the workspace (`INVALID_PRINCIPAL`).
- `LAST_OWNER` (phase 1) still applies to `workspace_members.role`.
- Org changes take a transaction-level advisory lock
  `pg_advisory_xact_lock(hashtext('org:' || workspace_id))`, then:
  - department move: recursive CTE refuses cycles (`DEPARTMENT_CYCLE`);
  - position `reports_to` change: refuses cycles (`REPORTING_CYCLE`);
  - holder add: refuses when overlapping holders would exceed `max_holders`
    (`POSITION_FULL`), unless `replaceCurrentHolder: true`, which ends the
    current holding at the new `starts_at` with `end_reason = 'replaced'`;
  - deleting a department with live positions or sub-departments fails with
    `DEPARTMENT_NOT_EMPTY`; deleting a position with current or future
    holders fails with `POSITION_HAS_HOLDERS` unless `endHoldings: true`.
- Deleting a principal (group, position, department) or a scope (project,
  channel, task) revokes its live assignments with reason
  `principal_deleted` / `scope_deleted` in the same transaction; modules call
  `access::on_scope_deleted(tx, scope)`.
- Removing a workspace member: the phase 1 removal path calls
  `access::on_member_removed(tx, ws, user)`, which revokes user assignments,
  ends holdings (`member_removed`), removes group memberships and audits each
  change before the row is deleted.

### 7.8 Explanation

`explain(subject, permission, scope)` re-runs the resolution **without
caches** and records, for each contributing grant, a path:

```
AccessPath {
  source: WORKSPACE_ROLE | ROLE_ASSIGNMENT | MEMBERSHIP,
  role: Role,                       -- owner / custom role / project_member...
  grantedAt: Scope,                 -- where the role is granted
  principal: Principal,             -- user, group, position, department
  via: [ViaStep]                    -- e.g. [position "Ops lead", department "Operations"]
  assignment: RoleAssignment?       -- with grantedBy, grantedAt, expiresAt
  blockedByPrivacy: Boolean         -- path exists but rule 7.4 discards it
}
```

The answer also includes `allowed`, `decision` (`ALLOWED`,
`MISSING_PERMISSION`, `NO_VISIBILITY`), the scope chain with privacy flags,
and `suggestions`: roles held elsewhere that contain the permission, and the
people who hold `roles:assign` on the nearest scope (whom to ask).

Who may call it: anyone for themselves; `access:explain` at the scope (or an
ancestor, crosses private) for other users. Explanations of a private scope
for a viewer without visibility are `NOT_FOUND`.

## 8. GraphQL schema additions

```graphql
enum ScopeType { WORKSPACE TEAM PROJECT RESOURCE }
enum PrincipalType { USER GROUP POSITION DEPARTMENT }
enum GroupKind { TEAM GROUP }
enum AccessSource { WORKSPACE_ROLE ROLE_ASSIGNMENT MEMBERSHIP }
enum AccessDecision { ALLOWED MISSING_PERMISSION NO_VISIBILITY }

type PermissionInfo {
  name: String!              # "task:view"
  module: String!
  description: String!
  scopeTypes: [ScopeType!]!
  resourceTypes: [String!]!
  crossesPrivate: Boolean!
  sensitive: Boolean!
  deprecated: Boolean!
}

type Scope {
  type: ScopeType!
  id: ID!
  resourceType: String
  "Display name of the scope (workspace, team, project, channel name, task identifier)."
  label: String!
  isPrivate: Boolean!
}

type Role {
  id: ID!
  key: String!
  name: String!
  description: String!
  isSystem: Boolean!
  assignableScopeTypes: [ScopeType!]!
  resourceType: String
  permissions: [String!]!
  "Live assignments; requires roles:view."
  assignments(first: Int, after: String): RoleAssignmentConnection!
  assignmentCount: Int!
  createdAt: DateTime!
  updatedAt: DateTime!
  version: Int!
}

union Principal = User | Group | Position | Department

type RoleAssignment {
  id: ID!
  role: Role!
  principal: Principal!
  scope: Scope!
  grantedBy: User
  grantedAt: DateTime!
  expiresAt: DateTime
  note: String
}

type Group {
  id: ID!
  kind: GroupKind!
  name: String!
  handle: String!
  description: String!
  icon: String
  color: String
  members(first: Int, after: String): GroupMemberConnection!
  memberCount: Int!
  createdAt: DateTime!
  version: Int!
}

type GroupMember { user: User!  isLead: Boolean!  addedAt: DateTime! }

type Department {
  id: ID!
  name: String!
  code: String
  description: String!
  parent: Department
  children: [Department!]!
  headPosition: Position
  positions: [Position!]!
  "People holding a position here or in a sub-department, now."
  headcount: Int!
  version: Int!
}

type Position {
  id: ID!
  title: String!
  code: String
  description: String!
  department: Department!
  reportsTo: Position
  directReports: [Position!]!
  maxHolders: Int
  "Current holders (at the time of the request)."
  holders: [PositionHolder!]!
  "Past, current and future holdings, newest first."
  holdings(first: Int, after: String): PositionHolderConnection!
  roleAssignments: [RoleAssignment!]!
  isVacant: Boolean!
  version: Int!
}

type PositionHolder {
  id: ID!
  position: Position!
  user: User!
  isPrimary: Boolean!
  startsAt: DateTime!
  endsAt: DateTime
  endReason: String
}

type ViaStep { principal: Principal! }

type AccessPath {
  source: AccessSource!
  role: Role!
  grantedAt: Scope!
  principal: Principal!
  via: [ViaStep!]!
  assignment: RoleAssignment
  blockedByPrivacy: Boolean!
}

type AccessExplanation {
  user: User!
  permission: PermissionInfo!
  scope: Scope!
  allowed: Boolean!
  decision: AccessDecision!
  scopeChain: [Scope!]!
  paths: [AccessPath!]!
  "Roles that would grant the permission here."
  candidateRoles: [Role!]!
  "People who can grant access at the nearest scope."
  canGrant: [User!]!
}

type EffectivePermission { name: String!  paths: [AccessPath!]! }

type AuditEntry {
  id: ID!
  occurredAt: DateTime!
  actor: User
  action: String!
  targetUser: User
  roleKey: String
  role: Role
  principalType: PrincipalType
  principal: Principal
  scope: Scope
  via: [ViaStep!]!
  details: JSON!
}

input ScopeInput { type: ScopeType!  id: ID!  resourceType: String }
input PrincipalInput { type: PrincipalType!  id: ID! }

input CreateRoleInput {
  workspaceId: ID!
  key: String!
  name: String!
  description: String
  permissions: [String!]!
  assignableScopeTypes: [ScopeType!]
  resourceType: String
  "Copy permissions from another role first, then apply `permissions` on top."
  copyFromRoleId: ID
}
input UpdateRoleInput {
  roleId: ID!
  expectedVersion: Int
  name: String
  description: String
  "Full replacement of the permission list."
  permissions: [String!]
  assignableScopeTypes: [ScopeType!]
}
input GrantRoleInput {
  workspaceId: ID!
  roleId: ID!
  principals: [PrincipalInput!]!   # max 100
  scope: ScopeInput!
  expiresAt: DateTime
  note: String
}
input AuditFilter {
  from: DateTime
  to: DateTime
  actions: [String!]
  targetUserId: ID
  actorUserId: ID
  roleId: ID
  scope: ScopeInput
}
input CreateGroupInput { workspaceId: ID!  kind: GroupKind!  name: String!  handle: String!  description: String  icon: String  color: String  memberIds: [ID!] }
input UpdateGroupInput { groupId: ID!  expectedVersion: Int  name: String  handle: String  description: String  icon: String  color: String }
input CreateDepartmentInput { workspaceId: ID!  name: String!  parentId: ID  code: String  description: String }
input UpdateDepartmentInput { departmentId: ID!  expectedVersion: Int  name: String  parentId: ID  clearParent: Boolean  code: String  description: String  headPositionId: ID }
input CreatePositionInput { workspaceId: ID!  departmentId: ID!  title: String!  code: String  description: String  reportsToPositionId: ID  maxHolders: Int }
input UpdatePositionInput { positionId: ID!  expectedVersion: Int  title: String  departmentId: ID  reportsToPositionId: ID  clearReportsTo: Boolean  code: String  description: String  maxHolders: Int  clearMaxHolders: Boolean }
input AssignPositionInput { positionId: ID!  userId: ID!  startsAt: DateTime  endsAt: DateTime  isPrimary: Boolean  replaceCurrentHolder: Boolean }
input RolePreviewInput { roleId: ID!  permissions: [String!]! }

type RoleChangePreview {
  added: [String!]!
  removed: [String!]!
  affectedAssignments: Int!
  "Distinct users whose effective permissions change somewhere."
  affectedUsers: Int!
  sampleUsers: [User!]!
}

extend type Query {
  permissionCatalog: [PermissionInfo!]!                                   # signed in
  roles(workspaceId: ID!, includeSystem: Boolean = true): [Role!]!        # roles:view
  role(id: ID!): Role                                                     # roles:view
  roleAssignments(workspaceId: ID!, scope: ScopeInput, principal: PrincipalInput,
                  roleId: ID, includeExpired: Boolean = false,
                  first: Int, after: String): RoleAssignmentConnection!   # roles:view (scope: roles:assign there also suffices)
  groups(workspaceId: ID!, kind: GroupKind, search: String,
         first: Int, after: String): GroupConnection!                     # groups:view
  group(id: ID!): Group                                                   # groups:view
  departments(workspaceId: ID!): [Department!]!                           # org:view (flat list, client builds the tree)
  department(id: ID!): Department                                         # org:view
  position(id: ID!): Position                                             # org:view
  positions(workspaceId: ID!, departmentId: ID, vacantOnly: Boolean,
            first: Int, after: String): PositionConnection!               # org:view
  "Effective permissions of a user at a scope, with sources."
  effectivePermissions(workspaceId: ID!, userId: ID, scope: ScopeInput!): [EffectivePermission!]!  # self or access:explain
  explainAccess(workspaceId: ID!, userId: ID, permission: String!, scope: ScopeInput!): AccessExplanation!  # self or access:explain
  "Viewer's own permission set at a scope, for UI gating."
  myPermissions(scope: ScopeInput!): [String!]!                           # signed in member
  auditLog(workspaceId: ID!, filter: AuditFilter, first: Int, after: String): AuditEntryConnection!  # audit:view
  rolePreviewChange(input: RolePreviewInput!): RoleChangePreview!         # roles:manage
}

extend type Mutation {
  createRole(input: CreateRoleInput!): Role!                              # roles:manage
  updateRole(input: UpdateRoleInput!): Role!                              # roles:manage
  deleteRole(roleId: ID!, revokeAssignments: Boolean = false): ID!        # roles:manage
  grantRole(input: GrantRoleInput!): [RoleAssignment!]!                   # roles:assign at scope
  revokeRoleAssignment(assignmentId: ID!, note: String): ID!              # roles:assign at scope
  updateRoleAssignmentExpiry(assignmentId: ID!, expiresAt: DateTime): RoleAssignment!  # roles:assign

  createGroup(input: CreateGroupInput!): Group!                           # groups:manage
  updateGroup(input: UpdateGroupInput!): Group!                           # groups:manage
  deleteGroup(groupId: ID!): ID!                                          # groups:manage
  addGroupMembers(groupId: ID!, userIds: [ID!]!): Group!                  # group:manage_members at workspace or team
  removeGroupMembers(groupId: ID!, userIds: [ID!]!): Group!               # group:manage_members (self-removal: always)
  setGroupLead(groupId: ID!, userId: ID!, isLead: Boolean!): GroupMember! # groups:manage, or team_lead on the team

  createDepartment(input: CreateDepartmentInput!): Department!            # org:manage
  updateDepartment(input: UpdateDepartmentInput!): Department!            # org:manage
  deleteDepartment(departmentId: ID!): ID!                                # org:manage
  createPosition(input: CreatePositionInput!): Position!                  # org:manage
  updatePosition(input: UpdatePositionInput!): Position!                  # org:manage
  deletePosition(positionId: ID!, endHoldings: Boolean = false): ID!      # org:manage
  assignPosition(input: AssignPositionInput!): PositionHolder!            # org:manage
  endPositionHolding(holderId: ID!, endsAt: DateTime, reason: String): PositionHolder!  # org:manage
}

type AccessChangedEvent {
  workspaceId: ID!
  "Scopes whose permissions changed for the viewer; empty = re-fetch everything."
  scopes: [Scope!]!
  occurredAt: DateTime!
}

type AccessAdminEvent {
  type: String!          # authz.* event type
  workspaceId: ID!
  roleId: ID
  assignmentId: ID
  groupId: ID
  departmentId: ID
  positionId: ID
  occurredAt: DateTime!
}

extend type Subscription {
  "Personal: the viewer's own permissions changed (UI re-gates, caches drop)."
  myAccessChanged(workspaceId: ID!): AccessChangedEvent!                  # member
  "Admin screens: roles, assignments, groups, org changed."
  accessAdminEvents(workspaceId: ID!): AccessAdminEvent!                  # roles:view or org:view
}
```

`JSON` is the async-graphql `Json<serde_json::Value>` scalar. `User` is the
phase 1 type.

### 8.1 Error codes

| Code | Raised when |
| --- | --- |
| `UNKNOWN_PERMISSION` | a permission name is not in the catalog or is deprecated (on add) |
| `PERMISSION_SCOPE_MISMATCH` | a role's `assignableScopeTypes` includes a scope type one of its permissions does not allow |
| `ROLE_KEY_TAKEN` | key already used in the workspace or by a system role |
| `SYSTEM_ROLE_IMMUTABLE` | editing, deleting or copying-over a system role |
| `ROLE_IN_USE` | deleting a role with live assignments without `revokeAssignments` |
| `ROLE_SCOPE_MISMATCH` | granting a role at a scope type or resource type it does not allow |
| `ESCALATION_DENIED` | the actor does not hold every permission being granted |
| `INVALID_SCOPE` | scope missing, deleted or in another workspace |
| `INVALID_PRINCIPAL` | principal missing, deleted, in another workspace, or a user who is not a member |
| `ASSIGNMENT_EXISTS` (Conflict) | same role, principal and scope already live |
| `EXPIRY_IN_PAST` | `expiresAt <= now()` |
| `GROUP_HANDLE_TAKEN` | handle already used |
| `TEAM_HAS_CONTENT` | deleting a team that still owns projects or channels (move or delete them first) |
| `DEPARTMENT_CYCLE`, `REPORTING_CYCLE` | the change would create a cycle |
| `DEPARTMENT_NOT_EMPTY` | deleting a department with live sub-departments or positions |
| `POSITION_FULL` | holders would exceed `maxHolders` |
| `POSITION_HAS_HOLDERS` | deleting a position with holdings without `endHoldings` |
| `HOLDING_OVERLAP` | same user, same position, overlapping dates (exclusion constraint) |
| `LAST_OWNER` | existing phase 1 rule |
| `TOO_MANY_ITEMS` | more than 100 principals in `grantRole`, more than 200 custom roles |
| `VERSION_CONFLICT` | stale `expectedVersion` |

## 9. Real-time events

Domain events (all in `domain_events`, topic `ws:{workspace_id}` unless
noted; every event that changes one user's access is also sent on
`user:{ws}:{user}` as `myAccessChanged`):

| Event | Payload |
| --- | --- |
| `authz.role.created` / `authz.role.updated` / `authz.role.deleted` | role_id, key, permissions added/removed |
| `authz.assignment.granted` / `authz.assignment.revoked` / `authz.assignment.expired` | assignment_id, role_id, principal, scope, expires_at |
| `authz.group.created` / `authz.group.updated` / `authz.group.deleted` | group_id, kind |
| `authz.group.members_added` / `authz.group.members_removed` | group_id, user_ids |
| `authz.department.created` / `authz.department.updated` / `authz.department.deleted` | department_id, parent_id |
| `authz.position.created` / `authz.position.updated` / `authz.position.deleted` | position_id, department_id, reports_to |
| `authz.position.holder_started` / `authz.position.holder_ended` | holder_id, position_id, user_id |

Fan-out to `myAccessChanged`: for user-level events, the affected user; for
group, position and department events, the outbox relay expands to current
members (capped at 5,000 users per event; above that it sends one
`myAccessChanged` with empty `scopes` on `ws:{workspace_id}` and clients
refetch).

## 10. UI

Routes (align the `/w/:workspaceId` prefix with phase 1 routing):

| Route | Screen |
| --- | --- |
| `/w/:ws/settings/access/roles` | Roles list |
| `/w/:ws/settings/access/roles/:roleId` | Role editor |
| `/w/:ws/settings/access/matrix` | Permissions matrix |
| `/w/:ws/settings/access/assignments` | Assignments explorer (filters: scope, principal, role) |
| `/w/:ws/settings/access/audit` | Audit log |
| `/w/:ws/settings/teams` and `/w/:ws/settings/teams/:groupId` | Teams and groups |
| `/w/:ws/settings/org` | Org chart and department tree |
| `/w/:ws/people/:userId/access` | A person's access (effective permissions, holdings, groups) |

Settings sidebar gets an "Access" section, visible when the viewer holds
`roles:view`, `groups:view` or `org:view` (from `myPermissions`).

### 10.1 Roles list

Table: name, key, type (System / Custom), scopes, permission count,
assignment count, last updated. Row click opens the editor. "New role"
button and `N` shortcut; "Duplicate" action creates a copy (key suffix
`_copy`).

### 10.2 Role editor

- Header: name (inline editable), key (editable only before first save),
  description, assignable scopes (chips).
- Body: permissions grouped by module, each with checkbox, name in monospace,
  description, scope badges, "sensitive" warning icon. A search field filters
  permissions. System roles are read-only with a "Duplicate to customize"
  button.
- Changes are a draft. The footer shows "+3 / -1 permissions, affects 4
  assignments and 27 people" from `rolePreviewChange`, with Save and Discard.
  Saving a change that adds a sensitive permission asks for confirmation.
- Tab "Assignments": live assignments of this role, grant button.

### 10.3 Permissions matrix

- Rows: permissions grouped by module (collapsible). Columns: system roles
  (locked, grey), then custom roles. Cells: filled check when granted.
- Toggling a custom-role cell stages a change; the header of each changed
  column shows a dot; one Save applies all staged changes, one
  `updateRole` per role, in a single batch with a combined preview.
- Filter bar: module, "only differences between selected roles", search.
- Sticky first column and header; virtualized rows.

### 10.4 Assignments and grant dialog

- Grant dialog (from a role, a scope's "Access" panel, or a person):
  principal picker (people, groups, teams, positions, departments; search
  across all with type icons), role picker filtered by the scope's allowed
  roles, scope (prefilled from context), optional expiry (date picker with
  presets 7 days / 30 days / end of quarter), note.
- Every project, team and channel gets an "Access" panel listing members
  (implicit membership roles) and assignments at that scope plus inherited
  ones (greyed, with "from workspace" / "from team Sales").

### 10.5 Org chart

- Left: department tree (drag to re-parent; drop refused with a message on
  cycle). Right: positions of the selected department as cards (title,
  holders' avatars, vacant badge, roles count), with lines to the
  `reportsTo` position. Toggle "Chart / List".
- Position side panel: details, holders with dates, holdings history,
  roles granted to the position, "Assign person" (date pickers for start and
  end; when full, an option "Replace current holder on that date").

### 10.6 Person access tab and "Why?"

- Effective permissions at a chosen scope (scope picker), grouped by module,
  each with a "Why?" link opening the explanation: one line per path, e.g.
  "Project member on FY27 close via group External auditors, granted by Ana
  on 2026-12-01, expires 2027-03-31". Paths blocked by privacy shown greyed
  with the reason.
- Holdings (current and future), groups, direct assignments, and the
  person's audit history.
- Anywhere a FORBIDDEN error is shown, the toast has "Why?" which opens
  `explainAccess` for the viewer, the permission and the scope (the error
  message already contains the permission name).

### 10.7 Audit log

Infinite list grouped by day, filters (date range, actor, target, action
type, role, scope), each entry in one sentence ("Ana granted Project member
to group External auditors on FY27 close, expires 2027-03-31"), and an
export to CSV of the current filter (client-side from paged queries, max
50,000 rows; server export is a later task).

### 10.8 Keyboard shortcuts

| Keys | Where | Action |
| --- | --- | --- |
| `G` then `A` | global | Go to Access settings |
| `G` then `O` | global | Go to org chart |
| `N` | roles list, org chart | New role / new position in the selected department |
| `/` | lists, matrix, role editor | Focus the filter |
| Arrow keys | matrix | Move cell focus |
| `Space` | matrix, role editor | Toggle the focused permission (custom roles) |
| `Mod+S` | role editor, matrix | Save staged changes (opens confirmation if sensitive) |
| `Esc` | editors | Discard staged changes (confirm if any) |
| `Mod+K`, then "Grant role..." / "Explain access..." | global | Open the grant dialog / the explanation dialog |

## 11. Edge cases

1. A user holds two positions whose roles overlap: union; revoking one keeps
   what the other grants; the explanation shows both paths.
2. Future-dated holding: no access before `starts_at` (resolution filters by
   time); `valid_until` in the cache equals `starts_at`.
3. Position changes department: holders' department-derived grants change;
   workspace epoch bump; audit `position.moved` with old and new department
   plus `derived.granted` / `derived.revoked` per affected holder and role.
4. Department moved under another parent: every holder below gains and loses
   ancestor grants; same treatment, capped expansion (5,000 users) for the
   per-user derived audit entries; above the cap one summary entry with the
   count.
5. Role edited while a user has an open WebSocket: epoch bump; the next
   event delivery re-checks; `myAccessChanged` makes the UI refetch
   `myPermissions`.
6. Assignment expires while the user is mid-request: the request finishes
   with the decision taken at its start (decisions are request-scoped).
7. A custom role holds a permission later removed from code: deprecated,
   grants nothing, editor shows it struck through with "Remove".
8. Granting to a group the actor is in, a role the actor does not hold:
   `ESCALATION_DENIED` (the rule looks at the role's permissions, not at
   who benefits).
9. Team lead removes themselves as lead: allowed; if no lead remains, team
   stays leaderless (no invariant).
10. Last owner leaves through a position ending: impossible; workspace
    ownership lives only in `workspace_members.role`, never in positions.
11. Scope deleted (project): assignments revoked with `scope_deleted`; if the
    project is restored within the purge window, assignments are **not**
    restored automatically (audit shows them; admin re-grants). Open
    question Q4.
12. A bot (spec 03) is a principal like a user: it can receive assignments,
    but cannot hold positions (`INVALID_PRINCIPAL`).
13. 10,000+ assignments in a workspace: resolution cost depends on the
    user's principals, not on workspace size; indexes are per principal.
14. Clock skew between instances: all time comparisons use Postgres `now()`
    in SQL, or the request start time fetched from Postgres for in-memory
    `valid_until` checks.
15. Redis down: fall back to Postgres epochs and short TTLs (7.5); no
    correctness loss, higher latency.

## 12. Test plan

Unit (pure Rust, no database):
- Catalog invariants (names, scopes, system roles reference known
  permissions, every `crosses_private` permission is not a content
  permission: the test holds an explicit allowlist).
- `effective()` over in-memory fixtures: chain union, privacy rule (grant
  above private scope ignored except `crosses_private`), deprecated mask,
  system role at workspace.
- Escalation check, scope compatibility, cycle detection helpers.
- `PermissionSet` bit operations and serialization round trip.

Integration (`#[sqlx::test]`, real Postgres):
- Migrations apply on an empty database and on a phase 1 database with data.
- Principal expansion: user in group, holding a position in a sub-department;
  grant on the parent department applies; ending the holding removes it.
- Expiry: assignment with `expires_at = now() + 2s` allowed, then denied
  after sleep (or with an injected clock); sweeper writes
  `assignment.expired` exactly once even with two concurrent sweepers.
- `max_holders`, replace current holder, `HOLDING_OVERLAP` from the
  exclusion constraint mapped to the right code.
- Audit log: every mutation writes the expected rows; UPDATE and DELETE on
  the log raise; workspace deletion cascades.
- Cache invalidation: grant, then check through `RbacAuthorizer` with Redis
  (test container or the compose Redis): allowed immediately; revoke:
  denied immediately; without Redis: same results.
- Explanation returns all paths for a user with three overlapping grants,
  and marks privacy-blocked paths.

GraphQL contract:
- Every mutation denies with the documented code for a member, succeeds for
  an admin, and `NOT_FOUND` for a non-member.
- `myAccessChanged` delivered to the affected user's socket after a grant;
  not delivered to others.

Performance:
- Benchmark (criterion or a `#[ignore]` test): 1,000 checks for a user with
  20 groups, 3 positions, 4-level department tree and 500 assignments:
  p99 under 50 µs with warm in-process cache; cold `user_grants` under 15 ms
  on local Postgres.

Web app:
- Role editor draft/preview/save flow, matrix keyboard navigation, grant
  dialog validation, "Why?" rendering for each path type (component tests).

## 13. Task list (one agent each)

| ID | Task | Depends on | Deliverables and acceptance |
| --- | --- | --- | --- |
| R1 | Catalog refactor and error variants | phase 1 | `Permission` handle + `PermissionDef`, `permissions/` folder (catalog, system_roles, registry), existing six permissions moved without changing names or behaviour, `Scope` enum extended, `AppError::Conflict` and `AppError::RateLimited` with tests, Postgres service in CI for `#[sqlx::test]`. All existing tests pass unchanged. |
| R2 | RBAC schema and catalog sync | R1 | Migration `access_rbac` (section 6, first block), startup sync of `permissions`, system roles and their `role_permissions`, deprecation marking, tests. |
| R3 | RbacAuthorizer core | R2 | `ScopeResolver` / `MembershipProvider` registry, `user_grants` SQL, `effective`, `check`, `visible`, privacy rule, request-scoped cache; `SystemRoleAuthorizer` replaced; unit + integration tests from section 12. No Redis yet. |
| R4 | Caching and invalidation | R3 | Epochs (Redis + Postgres mirror), in-process moka cache, Redis cache, `valid_until`, after-commit bump helper used by every write path, `myAccessChanged` subscription, tests with and without Redis, benchmark. |
| R5 | Org schema and services | R2 | Migration `access_org`, departments/positions/holders services with advisory lock, cycle checks, `max_holders`, replace flow, member-removal hook; principal expansion in R3's SQL extended to positions and departments. |
| R6 | Roles, assignments, groups GraphQL | R3, R5 | Section 8 queries and mutations for roles, assignments, groups and org; escalation rule; all error codes; audit writes for every change; SDL exported. |
| R7 | Audit log, sweeper, explanation | R6 | Sweeper (leader lock), derived audit expansion with caps, `auditLog` query with filters and cursor, `explainAccess`, `effectivePermissions`, `myPermissions`, `rolePreviewChange`. |
| R8 | UI: roles list, role editor, matrix | R6, R7 | Screens 10.1 to 10.3 with shortcuts, `myPermissions`-based gating helper `usePermission(scope, name)` in `apps/app/src/lib/access.ts`, component tests. |
| R9 | UI: teams, org chart, positions | R6 | Screens 10.4 and 10.5 (grant dialog, scope Access panel component reusable by projects and channels). |
| R10 | UI: person access, Why?, audit log | R7, R8 | Screens 10.6 and 10.7, FORBIDDEN toast with "Why?", CSV export. |

## 14. Open questions

- Q1. Should owners be able to read private channels and private projects
  (compliance access), possibly behind an audited "break glass" permission?
  The spec says no.
- Q2. Is a department principal meant to include sub-departments (spec: yes)?
- Q3. Do we need a "guest" system workspace role (sees only what is shared
  with them) before external collaborators arrive?
- Q4. Should restoring a deleted project or channel restore the assignments
  that were revoked by its deletion?
- Q5. Audit log retention: forever (spec) or a fixed period per plan?
- Q6. Should position holdings require approval (HR enters, manager
  confirms), or is `org:manage` enough?
