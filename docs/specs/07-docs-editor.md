# 07 - Docs: collaborative documents

Status: ready for implementation once phase 1, spec 01 tasks R1 to R3, and
spec 02 task T1 (rich text, `entity_mentions`) are merged. Task embeds need
spec 02 T3 and T7 (saved views); chat message embeds need spec 03 C2;
images and files need spec 03 C7 (storage); notifications need spec 02 T9.
Conventions: see [README.md](README.md).

## 1. Goals

1. **Documents** in a workspace, organised as a tree of pages (a doc can
   have child docs) and optionally attached to a project.
2. A **modern block editor**: paragraphs, headings, lists, to-dos, toggles,
   quotes, callouts, code blocks, tables, dividers, images and files,
   embeds; slash menu, drag handles, Markdown shortcuts, keyboard-first
   block selection.
3. **Real-time co-editing with a CRDT** (Yjs on the client, `yrs` on the
   server), live cursors and selections, presence avatars.
4. **Comments** anchored to text ranges, threaded, resolvable, with
   mentions and reactions; **suggestions** (track changes) that editors
   accept or reject.
5. **Mentions** of people, groups, tasks, projects, docs, channels and
   messages, using the shared tokens, feeding `entity_mentions` and
   notifications; **backlinks** ("Mentioned in").
6. **Version history**: automatic and named versions, view and compare,
   restore as a new change.
7. **Sharing and permissions**: workspace-wide default access, private
   docs, per-user and per-group roles (owner, editor, suggester,
   commenter, viewer), inheritance through the page tree and project, and
   read-only **public links**.
8. **Templates**: built-in and workspace templates with variables.
9. **Export** to Markdown and PDF; **import** from Markdown.
10. **Embeds** of tasks (live), task lists (from a saved view), chat
    messages and docs.
11. **Offline editing** in the web and desktop apps, merged on reconnect.
12. **Search hook**: an indexing contract driven by events, plus a Postgres
    full-text fallback.

## 2. Non-goals (this version)

- Spreadsheet-grade tables (formulas), databases inside docs, boards.
- Multi-column layouts, synced blocks (one block in several docs).
- Rich URL unfurling and third-party embeds (videos, design tools); a URL
  is a link or a plain bookmark card with the URL only.
- Import of Word, Google Docs or HTML files (Markdown only; Q3).
- AI writing features inside the editor (spec 05 agents can read and
  append through tools; inline AI is a later spec).
- End-to-end encryption of documents.
- Page-level analytics (who viewed), beyond "last viewed by you".
- Guests outside the workspace with edit rights (public links are
  read-only).

## 3. User stories

| # | As | I want to | So that |
| --- | --- | --- | --- |
| U1 | member | create a doc from the "Meeting notes" template inside the Q1 Launch project | notes live next to the work |
| U2 | member | type `/` and insert a to-do list, a table or a callout without the mouse | writing stays fast |
| U3 | member | edit the same doc with Ana and see her cursor live | we write together without conflicts |
| U4 | member | keep writing in the train without network and have it merge when I am back | offline is not a problem |
| U5 | member | select a sentence and comment "@Ben can you confirm?" | Ben gets notified with context |
| U6 | reviewer | suggest changes that the author accepts or rejects | review without overwriting |
| U7 | member | type `ENG-12` or `@` a task and see its live status in the doc | docs stay in sync with work |
| U8 | member | embed my "Open bugs" saved view | the doc shows the current list |
| U9 | member | quote a chat message as an embed | decisions are traced to the discussion |
| U10 | member | name a version "Sent to client" and compare it with today | I see what changed |
| U11 | owner of a doc | make it private and share it with the design group as commenters | sensitive drafts stay contained |
| U12 | member | publish a read-only public link to our changelog | outsiders can read it |
| U13 | member | export to PDF or Markdown | I can send it or move it |
| U14 | member | see where this doc is mentioned | I find related context |
| U15 | admin | create workspace templates (RFC, PRD) with variables like project name | docs are consistent |

## 4. Concepts and rules

### 4.1 Documents and tree

- A **doc** has a title (plain text, max 300 characters), an optional icon
  (emoji) and cover (attachment), a body (CRDT), an optional parent doc
  (tree depth max 10), an optional project (spec 02), an owner, and
  lifecycle columns (archived, deleted).
- Sibling order uses fractional index strings (`sort_key`, same helper as
  spec 02 board ordering).
- Moving a doc re-parents its whole subtree; moving into a descendant is
  refused (`PARENT_CYCLE`). Moving between projects re-evaluates access
  (4.3) and bumps the authorization epoch.

### 4.2 Body: schema, CRDT and materialised content

- The editor is built on **ProseMirror** (through the framework-agnostic
  Tiptap core, wrapped in Solid components in `apps/app/src/features/docs/editor/`),
  bound to a Yjs `XmlFragment` named `body` with the `y-prosemirror`
  binding; collaboration cursors use the Yjs awareness protocol. Library
  versions are pinned in task D3 after checking current releases.
- The **document schema** (node and mark names, attributes) is defined once
  in `packages/doc-schema` (`schema.json` plus generated TypeScript types)
  and mirrored in Rust (`services/api/src/docs/schema.rs`, generated from the
  same JSON by a build script) so the server can read and convert bodies.
  Schema versions are additive; a doc stores `schema_version`; a client
  with an older schema opens newer docs read-only (`SCHEMA_TOO_NEW`
  banner: "Update the app to edit this doc").
- Nodes (v1): `paragraph`, `heading` (levels 1 to 3), `bullet_list`,
  `ordered_list`, `list_item`, `todo_list`, `todo_item` (checked),
  `toggle` (summary + content, collapsed state per viewer, not in the
  CRDT), `blockquote`, `callout` (emoji, color), `code_block` (language,
  edited with CodeMirror 6 inside the node view), `horizontal_rule`,
  `table`, `table_row`, `table_cell`, `table_header`, `image`
  (attachment id, alt, width), `file` (attachment id), `embed_task`
  (task id), `embed_task_view` (saved view id, max rows), `embed_message`
  (message id), `embed_doc` (doc id), `bookmark` (URL), `mention`
  (inline atom holding a token: `<@user:..>`, `<task:..>`...), `hard_break`.
- Marks: `bold`, `italic`, `underline`, `strike`, `code`, `link` (href,
  `https`, `http`, `mailto` only), `highlight` (color), `comment` (thread
  id, see 4.5), `suggestion_insert` and `suggestion_delete` (suggestion id,
  author id, created at; see 4.6).
- Every block node has a stable `block_id` attribute (UUID v7, assigned by
  the client on creation) used for block links (`/d/:docId#b=<block_id>`),
  comments on whole blocks, and diffing.
- **Source of truth is the CRDT state.** The server materialises:
  - `content_markdown`: the body converted to Lokkstep Markdown with tokens
    (spec README rich text rules; embeds as `<task:UUID>` etc. on their own
    line; toggles as `<details>` are not allowed, so toggles export as a
    bold summary line plus indented content);
  - `content_text`: plain text for search and AI tools;
  - `word_count`, `outline` (headings with block ids, for the side outline);
  - mentions into `entity_mentions` (source kind `doc`).
  Materialisation runs debounced (5 s after the last update, at most every
  30 s during continuous editing) in the doc's owning instance.

### 4.3 Access

- **Visibility** (`docs.visibility`):
  - `workspace`: workspace members get the doc's `workspace_role` (`none`,
    `viewer`, `commenter`, `suggester`, `editor`; default `editor` for
    top-level docs, inherited for children);
  - `private`: only explicit members (`doc_members`) and members inherited
    from private ancestors.
- **Members** (`doc_members`): users or groups with a role `owner`,
  `editor`, `suggester`, `commenter`, `viewer`. The creator is `owner`.
  Roles map to implicit resource roles (spec 01 7.3): `doc_owner`,
  `doc_editor`, `doc_suggester`, `doc_commenter`, `doc_viewer`.
- **Inheritance**: the scope chain of a doc is doc -> parent docs (nearest
  first) -> project (if `project_id`) -> team -> workspace. Grants on an
  ancestor doc apply to descendants (a member of a parent is a member of
  the children) unless the child is `private` with `inherit_members =
  false`, which makes it a private scope boundary (spec 01 privacy rule).
  A doc attached to a private project is private to project members unless
  it has explicit members.
- **Public links** (`doc_public_links`): read-only, anonymous, optional
  expiry, optional inclusion of child docs, served at
  `/p/{token}` by the app (or a custom hostname, spec 06 `docs_public`);
  comments, suggestions, member names in mentions (shown as "Someone"),
  embeds of private items (shown as "Unavailable") are never exposed.
  Requires `doc:share_public` (sensitive).

### 4.4 Real-time sync

- WebSocket endpoint `/docs/sync` on the core (separate from
  `/graphql/ws` because frames are binary), authenticated like GraphQL
  subscriptions (cookie or token in the first message), Origin allowlist
  checked. One socket multiplexes many docs.
- Protocol (`services/api/src/docs/sync/protocol.rs`), binary frames:
  `[u8 type][16 bytes doc id][payload]` with types `SUBSCRIBE`,
  `UNSUBSCRIBE`, `SYNC_STEP_1` (state vector), `SYNC_STEP_2` (missing
  updates), `UPDATE`, `AWARENESS`, `ACK` (server sequence for an update),
  `ERROR` (code), `ACCESS` (role changed: the client switches to read-only
  or closes). The Yjs sync messages inside follow the standard Yjs sync
  protocol encoding so the client uses the stock Yjs encoders.
- Server role per subscription: `viewer`/`commenter` receive updates and
  awareness but cannot send `UPDATE` (dropped with `ERROR READ_ONLY`);
  `suggester` updates are validated (4.6); `editor`/`owner` updates are
  accepted after size checks.
- **Doc sessions**: the first subscriber on an instance loads the doc
  (latest snapshot + following updates) into an in-memory `yrs::Doc`; the
  instance applies, persists and broadcasts updates. Several instances can
  hold the same doc: each persisted update is published on Redis channel
  `doc:{id}` with the instance id; other instances apply it to their copy
  and forward it to their subscribers. Persistence order is the
  `doc_updates.seq` (allocated by the database); clients do not depend on
  it because Yjs updates commute.
- An update is acknowledged (`ACK seq`) only after it is committed in
  Postgres; the client keeps unacknowledged updates in its offline store
  and resends them after reconnect (idempotent: re-applying a Yjs update
  is a no-op).
- Sessions with no subscribers are unloaded after 60 s; materialisation
  and compaction run before unloading.

### 4.5 Comments

- A **thread** is anchored to a range: the client stores Yjs relative
  positions of the start and end (`Y.relativePositionToJSON`, encoded) in
  `doc_comment_threads.anchor`, plus the quoted text at creation, and adds
  a `comment` mark with the thread id over the range so the range renders
  highlighted and moves with edits. Whole-block threads anchor to a
  `block_id`.
- Comments are stored in Postgres (not in the CRDT): commenters need no
  edit rights, and comment permissions and notifications are server-side.
  Adding the `comment` mark is done by the server on behalf of commenters
  (a server-originated Yjs update), so commenters still cannot edit text.
- Threads: Markdown comments with mentions, edits with revisions (like
  task comments), reactions, resolve and reopen. When the anchored text is
  deleted, the thread becomes **detached**: listed in the comments panel
  with its quote and "The text this comment referred to was removed".
- Thread followers: author, repliers, mentioned users, doc owner (setting).

### 4.6 Suggestions

- Suggest mode: insertions are wrapped in `suggestion_insert`, deletions
  are not removed but marked `suggestion_delete` (rendered struck through
  in red), formatting changes are out of scope for v1 (suggesters cannot
  change marks other than through text insert/delete; Q4).
- Users with role `suggester` are always in suggest mode; editors can
  switch between Editing and Suggesting.
- **Server validation for suggesters**: the server applies the incoming
  update to a scratch copy of the doc, converts before/after to
  ProseMirror JSON, and accepts it only if every difference is (a) an
  insertion carrying a `suggestion_insert` mark with the sender's id, (b)
  the addition of a `suggestion_delete` mark with the sender's id, (c) the
  removal of the sender's own pending suggestions, or (d) `comment` marks
  added by the server. Anything else: `ERROR SUGGESTION_ONLY` and the
  client reverts (it reloads from the server state). The check is bounded
  (diff limited to the changed blocks found through `block_id`) and runs
  only for suggester connections.
- Accept / reject (editors): accept removes the mark (insert) or the text
  (delete); reject does the opposite. "Accept all" / "Reject all" per
  author or per doc. Each pending suggestion is listed in the comments
  panel as a card (author, time, the change) with Accept, Reject, Reply
  (a reply creates a comment thread linked to the suggestion id).
- Suggestion metadata (id, author, state) is mirrored in
  `doc_suggestions` by the materialiser for listing, notifications and
  counts.

### 4.7 Versions

- **Automatic versions**: after 10 minutes of editing activity, when the
  last editor leaves, or before a restore; deduplicated (no version if
  nothing changed). Kept: all from the last 7 days, then one per day for
  90 days, then one per week (retention job; named versions are always
  kept). Plan-based limits are open question Q5.
- **Named versions**: `nameDocVersion(docId, name)` snapshots now.
- A version stores the encoded Yjs state (`Y.encodeStateAsUpdate`), the
  Markdown, the title, and the authors who changed the doc since the
  previous version.
- **Compare**: the server renders both versions to ProseMirror JSON and
  computes a block-level diff by `block_id` (added, removed, changed
  blocks; inside changed text blocks a word-level diff), returned as a
  JSON structure the viewer renders.
- **Restore**: creates a new update on the current doc that replaces the
  body content with the version's content (computed as a diff applied as
  normal operations), so collaborators and offline clients merge it like
  any edit. History is never rewritten. A version named "Before restore"
  is taken first.

### 4.8 Offline

- Web: `y-indexeddb`-style persistence per doc in IndexedDB (implemented
  with the Yjs providers chosen in D5), for docs opened in the last 30
  days, max 50 docs or 200 MB (LRU eviction of synced docs only). The
  desktop app uses the same code (IndexedDB inside the webview).
- Offline, the editor works on the local copy; the header shows
  "Offline: changes saved on this device". Comments and suggestions
  require the network in v1 (Q6): the comment button shows "Available when
  online".
- On reconnect: `SYNC_STEP_1` exchange merges both sides; pending local
  updates are resent; the server applies permission checks to them as if
  they were live (a user who lost edit rights offline gets `READ_ONLY`,
  the client keeps an "Unsynced copy" the user can export as Markdown).
- Docs list and metadata use the urql offline cache (Graphcache with
  persisted storage) for the docs the user opened, so navigation works
  offline (D9).

### 4.9 Limits

Body state 20 MB (`DOC_TOO_LARGE` for updates that would exceed it), one
update 1 MB, 50 concurrent editors per doc (others are read-only with
"Too many editors"), 2,000 comment threads per doc, 500 embeds per doc,
tree depth 10, 10,000 docs per workspace before pagination-only views.

## 5. Data model (Postgres DDL)

Migrations: `docs_core` (D1), `docs_sync` (D2), `docs_comments` (D6),
`docs_versions` (D7), `docs_sharing` (D8), `docs_templates_exports` (D10),
`docs_search` (D11).

```sql
-- Docs core: documents, members, tree.

CREATE TYPE doc_visibility AS ENUM ('workspace', 'private');
CREATE TYPE doc_role AS ENUM ('owner', 'editor', 'suggester', 'commenter', 'viewer');
CREATE TYPE doc_workspace_role AS ENUM ('none', 'viewer', 'commenter', 'suggester', 'editor');

CREATE TABLE docs (
    id               UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id     UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    parent_doc_id    UUID,
    project_id       UUID,
    title            TEXT NOT NULL DEFAULT '' CHECK (char_length(title) <= 300),
    icon             TEXT CHECK (char_length(icon) <= 64),
    cover_attachment_id UUID,
    sort_key         TEXT NOT NULL,
    depth            SMALLINT NOT NULL DEFAULT 0 CHECK (depth BETWEEN 0 AND 9),
    visibility       doc_visibility NOT NULL DEFAULT 'workspace',
    -- What workspace members get when visibility = 'workspace'.
    workspace_role   doc_workspace_role NOT NULL DEFAULT 'editor',
    -- false: a private child does not inherit members of its ancestors.
    inherit_members  BOOLEAN NOT NULL DEFAULT true,
    owner_id         TEXT REFERENCES users(id) ON DELETE SET NULL,
    schema_version   SMALLINT NOT NULL DEFAULT 1,
    -- Materialised from the CRDT (section 4.2).
    content_markdown TEXT NOT NULL DEFAULT '',
    content_text     TEXT NOT NULL DEFAULT '',
    outline          JSONB NOT NULL DEFAULT '[]'::jsonb,
    word_count       INTEGER NOT NULL DEFAULT 0,
    materialized_seq BIGINT NOT NULL DEFAULT 0,
    -- Size of the CRDT state, for limits and compaction.
    state_bytes      BIGINT NOT NULL DEFAULT 0,
    -- Template this doc was created from (key), for analytics and "Update from template" later.
    template_key     TEXT,
    last_edited_at   TIMESTAMPTZ,
    last_edited_by   TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    archived_at      TIMESTAMPTZ,
    archived_by      TEXT REFERENCES users(id) ON DELETE SET NULL,
    deleted_at       TIMESTAMPTZ,
    deleted_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    version          INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, parent_doc_id) REFERENCES docs (workspace_id, id),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects (workspace_id, id),
    CHECK (parent_doc_id IS NULL OR parent_doc_id <> id)
);
-- Tree listing in order.
CREATE INDEX docs_children ON docs (workspace_id, parent_doc_id, sort_key) WHERE deleted_at IS NULL;
CREATE INDEX docs_project ON docs (project_id, sort_key) WHERE project_id IS NOT NULL AND deleted_at IS NULL;
-- "Recently edited" in the workspace.
CREATE INDEX docs_recent ON docs (workspace_id, last_edited_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX docs_owner ON docs (workspace_id, owner_id) WHERE deleted_at IS NULL;

CREATE TABLE doc_members (
    workspace_id   UUID NOT NULL,
    doc_id         UUID NOT NULL,
    principal_type TEXT NOT NULL CHECK (principal_type IN ('user', 'group')),
    principal_id   TEXT NOT NULL,
    role           doc_role NOT NULL,
    added_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    added_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (doc_id, principal_type, principal_id),
    FOREIGN KEY (workspace_id, doc_id) REFERENCES docs (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX doc_members_principal ON doc_members (workspace_id, principal_type, principal_id);

-- Per-user state: favorites, last visit (for "Recent"), collapsed toggles.
CREATE TABLE doc_user_state (
    workspace_id  UUID NOT NULL,
    doc_id        UUID NOT NULL,
    user_id       TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    favorited_at  TIMESTAMPTZ,
    last_viewed_at TIMESTAMPTZ,
    -- block ids of toggles the user collapsed.
    collapsed_blocks UUID[] NOT NULL DEFAULT '{}',
    PRIMARY KEY (doc_id, user_id),
    FOREIGN KEY (workspace_id, doc_id) REFERENCES docs (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX doc_user_state_recent ON doc_user_state (workspace_id, user_id, last_viewed_at DESC);
CREATE INDEX doc_user_state_fav ON doc_user_state (workspace_id, user_id, favorited_at DESC)
    WHERE favorited_at IS NOT NULL;

-- Shared tables gain doc kinds (spec 02 created them with closed lists).
ALTER TABLE entity_mentions DROP CONSTRAINT entity_mentions_source_kind_check;
ALTER TABLE entity_mentions ADD CONSTRAINT entity_mentions_source_kind_check CHECK (source_kind IN
    ('task_description', 'task_comment', 'project_description', 'chat_message', 'doc', 'doc_comment'));
ALTER TABLE entity_mentions DROP CONSTRAINT entity_mentions_container_kind_check;
ALTER TABLE entity_mentions ADD CONSTRAINT entity_mentions_container_kind_check CHECK (container_kind IN
    ('task', 'project', 'channel', 'doc'));
ALTER TABLE notifications DROP CONSTRAINT notifications_subject_kind_check;
ALTER TABLE notifications ADD CONSTRAINT notifications_subject_kind_check CHECK (subject_kind IN
    ('task', 'project', 'message', 'channel', 'doc', 'doc_comment'));
```

(The constraint names are Postgres's defaults for the spec 02 inline
checks; D1 reads the actual names from `pg_constraint` in its migration
test and adjusts if spec 02 named them differently. Specs 04 and 05 extend
`notifications.subject_kind` the same way with `automation` and
`agent_approval` in their notification tasks.)

```sql
-- CRDT persistence: append-only updates plus compacted snapshots.

CREATE TABLE doc_snapshots (
    doc_id       UUID PRIMARY KEY REFERENCES docs(id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL,
    -- Y.encodeStateAsUpdate of the doc after applying updates up to `upto_seq`.
    state        BYTEA NOT NULL,
    state_vector BYTEA NOT NULL,
    upto_seq     BIGINT NOT NULL,
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE doc_updates (
    doc_id       UUID NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
    seq          BIGINT NOT NULL,
    workspace_id UUID NOT NULL,
    update       BYTEA NOT NULL CHECK (octet_length(update) <= 1048576),
    user_id      TEXT REFERENCES users(id) ON DELETE SET NULL,
    -- 'client' | 'server' (comment marks, restore, templates, agent/automation appends)
    origin       TEXT NOT NULL DEFAULT 'client',
    -- Client-generated id of the update batch, for dedupe of resends after reconnect.
    client_update_id UUID,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (doc_id, seq)
);
CREATE UNIQUE INDEX doc_updates_client_id ON doc_updates (doc_id, client_update_id)
    WHERE client_update_id IS NOT NULL;

-- Per-doc sequence allocation (row lock is held only for the insert).
CREATE TABLE doc_sync_state (
    doc_id      UUID PRIMARY KEY REFERENCES docs(id) ON DELETE CASCADE,
    last_seq    BIGINT NOT NULL DEFAULT 0,
    -- Updates since the last snapshot: compaction runs over 500 updates or 5 MB.
    pending_updates INTEGER NOT NULL DEFAULT 0,
    pending_bytes   BIGINT NOT NULL DEFAULT 0
);
```

```sql
-- Comments and suggestions.

CREATE TABLE doc_comment_threads (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL,
    doc_id        UUID NOT NULL,
    -- Encoded Yjs relative positions {start, end}; NULL for block threads.
    anchor        BYTEA,
    block_id      UUID,
    quote         TEXT NOT NULL DEFAULT '' CHECK (char_length(quote) <= 1000),
    -- Thread started from a suggestion reply.
    suggestion_id UUID,
    is_detached   BOOLEAN NOT NULL DEFAULT false,
    resolved_at   TIMESTAMPTZ,
    resolved_by   TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    reply_count   INTEGER NOT NULL DEFAULT 0,
    deleted_at    TIMESTAMPTZ,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, doc_id) REFERENCES docs (workspace_id, id) ON DELETE CASCADE,
    CHECK (anchor IS NOT NULL OR block_id IS NOT NULL OR suggestion_id IS NOT NULL)
);
CREATE INDEX doc_comment_threads_doc ON doc_comment_threads (doc_id, resolved_at NULLS FIRST, created_at)
    WHERE deleted_at IS NULL;

CREATE TABLE doc_comments (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL,
    thread_id     UUID NOT NULL,
    author_id     TEXT REFERENCES users(id) ON DELETE SET NULL,
    body          TEXT NOT NULL CHECK (octet_length(body) BETWEEN 1 AND 20000),
    edited_at     TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at    TIMESTAMPTZ,
    deleted_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, thread_id) REFERENCES doc_comment_threads (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX doc_comments_thread ON doc_comments (thread_id, created_at);

CREATE TABLE doc_comment_revisions (
    id         UUID PRIMARY KEY DEFAULT uuidv7(),
    comment_id UUID NOT NULL REFERENCES doc_comments(id) ON DELETE CASCADE,
    body       TEXT NOT NULL,
    edited_by  TEXT REFERENCES users(id) ON DELETE SET NULL,
    edited_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE doc_comment_reactions (
    comment_id UUID NOT NULL REFERENCES doc_comments(id) ON DELETE CASCADE,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    emoji      TEXT NOT NULL CHECK (char_length(emoji) BETWEEN 1 AND 64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (comment_id, user_id, emoji)
);

CREATE TABLE doc_thread_followers (
    thread_id  UUID NOT NULL REFERENCES doc_comment_threads(id) ON DELETE CASCADE,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    following  BOOLEAN NOT NULL DEFAULT true,
    PRIMARY KEY (thread_id, user_id)
);

-- Mirror of pending suggestions found in the CRDT (materialiser-owned).
CREATE TABLE doc_suggestions (
    id            UUID PRIMARY KEY,           -- the suggestion id in the marks
    workspace_id  UUID NOT NULL,
    doc_id        UUID NOT NULL,
    author_id     TEXT REFERENCES users(id) ON DELETE SET NULL,
    -- 'insert' | 'delete' | 'replace' (adjacent delete + insert by the same author)
    kind          TEXT NOT NULL,
    inserted_text TEXT NOT NULL DEFAULT '',
    deleted_text  TEXT NOT NULL DEFAULT '',
    block_id      UUID,
    status        TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'accepted', 'rejected', 'withdrawn')),
    decided_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    decided_at    TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL,
    FOREIGN KEY (workspace_id, doc_id) REFERENCES docs (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX doc_suggestions_pending ON doc_suggestions (doc_id, created_at) WHERE status = 'pending';
```

```sql
-- Versions.

CREATE TABLE doc_versions (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL,
    doc_id        UUID NOT NULL,
    -- NULL for automatic versions.
    name          TEXT CHECK (char_length(name) BETWEEN 1 AND 120),
    kind          TEXT NOT NULL CHECK (kind IN ('auto', 'named', 'before_restore', 'import')),
    state         BYTEA NOT NULL,             -- Y.encodeStateAsUpdate at that moment
    upto_seq      BIGINT NOT NULL,
    title         TEXT NOT NULL,
    content_markdown TEXT NOT NULL,
    author_ids    TEXT[] NOT NULL DEFAULT '{}',   -- who changed the doc since the previous version
    created_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, doc_id) REFERENCES docs (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX doc_versions_doc ON doc_versions (doc_id, created_at DESC);
```

```sql
-- Sharing: public links.

CREATE TABLE doc_public_links (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL,
    doc_id        UUID NOT NULL,
    -- 32 random bytes, base32; the URL is /p/{token}.
    token         TEXT NOT NULL UNIQUE,
    include_children BOOLEAN NOT NULL DEFAULT false,
    -- Optional custom hostname (spec 06 custom_hostnames, target 'docs_public').
    custom_hostname_id UUID,
    expires_at    TIMESTAMPTZ,
    created_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at    TIMESTAMPTZ,
    last_viewed_at TIMESTAMPTZ,
    view_count    BIGINT NOT NULL DEFAULT 0,
    FOREIGN KEY (workspace_id, doc_id) REFERENCES docs (workspace_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX doc_public_links_live ON doc_public_links (doc_id) WHERE revoked_at IS NULL;
```

```sql
-- Templates and exports.

CREATE TABLE doc_templates (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    key           TEXT NOT NULL CHECK (key ~ '^[a-z][a-z0-9_-]{1,47}$'),
    name          TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    description   TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    icon          TEXT,
    -- Source doc kept in sync: the template body is the source doc's state at publish time.
    source_doc_id UUID REFERENCES docs(id) ON DELETE SET NULL,
    state         BYTEA NOT NULL,
    -- [{name, label, type: text|date|user|project, default}]
    variables     JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at    TIMESTAMPTZ
);
CREATE UNIQUE INDEX doc_templates_key ON doc_templates (workspace_id, key) WHERE deleted_at IS NULL;

CREATE TYPE doc_export_format AS ENUM ('markdown', 'pdf');
CREATE TYPE doc_export_status AS ENUM ('queued', 'running', 'ready', 'failed', 'expired');
CREATE TABLE doc_exports (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    doc_id        UUID NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
    requested_by  TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    format        doc_export_format NOT NULL,
    include_children BOOLEAN NOT NULL DEFAULT false,
    status        doc_export_status NOT NULL DEFAULT 'queued',
    storage_key   TEXT,
    error         TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at   TIMESTAMPTZ,
    expires_at    TIMESTAMPTZ             -- files deleted after 24 h
);
CREATE INDEX doc_exports_queue ON doc_exports (created_at) WHERE status = 'queued';
```

```sql
-- Search fallback until the search module exists.
ALTER TABLE docs ADD COLUMN search_tsv tsvector GENERATED ALWAYS AS (
    setweight(to_tsvector('simple', coalesce(title, '')), 'A') ||
    setweight(to_tsvector('simple', coalesce(content_text, '')), 'B')) STORED;
CREATE INDEX docs_search ON docs USING gin (search_tsv) WHERE deleted_at IS NULL;
```

## 6. Permissions

Declared in `services/api/src/docs/permissions.rs`:

| Permission | Scopes | Flags | Meaning |
| --- | --- | --- | --- |
| `doc:create` | workspace, team, project, resource(doc) | | Create docs (at resource scope: child docs) |
| `doc:view` | workspace, team, project, resource(doc) | | Read a doc, its comments and versions |
| `doc:comment` | workspace, team, project, resource(doc) | | Comment, reply, react, resolve own threads |
| `doc:suggest` | workspace, team, project, resource(doc) | | Make suggestions |
| `doc:edit` | workspace, team, project, resource(doc) | | Edit the body and title, accept/reject suggestions, resolve any thread, name and restore versions |
| `doc:share` | resource(doc) | | Change members, visibility and workspace role |
| `doc:share_public` | workspace, resource(doc) | sensitive | Create and revoke public links |
| `doc:move` | resource(doc) | | Move and re-parent, attach to a project |
| `doc:delete` | resource(doc) | | Archive and delete (with children) |
| `doc:export` | workspace | | Export to Markdown or PDF (any doc the user can view) |
| `doc:manage_any` | workspace | crosses_private | List, archive, delete and transfer ownership of private docs without reading them |
| `doc_template:manage` | workspace | | Create and edit workspace templates |
| `doc_comment:moderate` | workspace, resource(doc) | | Delete other people's comments, see comment edit history |

Implicit roles from `doc_members` and `docs.workspace_role`:

| Role | Permissions |
| --- | --- |
| `doc_owner` | all `doc:*` on the doc except `doc:manage_any`, plus `doc_comment:moderate` |
| `doc_editor` | doc:view, comment, suggest, edit, create, move, share (members only, not visibility to `workspace` if the doc is private: Q2) |
| `doc_suggester` | doc:view, comment, suggest |
| `doc_commenter` | doc:view, comment |
| `doc_viewer` | doc:view |

`docs.workspace_role` gives workspace members the corresponding role on
`visibility = workspace` docs (and their inheriting children).

System role mapping:

| Permission | owner | admin | member |
| --- | --- | --- | --- |
| doc:create, doc:export | yes | yes | yes |
| doc:share_public | yes | yes | yes (on docs where they hold `doc:share`; workspace setting can restrict to admins) |
| doc:manage_any, doc_template:manage, doc_comment:moderate | yes | yes | |

Scope resolver: resource `doc` with chain section 4.3; private when
`visibility = private` (and a boundary when `inherit_members = false`).
Membership provider: `doc_members` (users and groups) plus inherited
members from ancestors, cached per workspace epoch.

## 7. GraphQL schema additions

```graphql
enum DocVisibility { WORKSPACE PRIVATE }
enum DocRole { OWNER EDITOR SUGGESTER COMMENTER VIEWER }
enum DocWorkspaceRole { NONE VIEWER COMMENTER SUGGESTER EDITOR }
enum DocVersionKind { AUTO NAMED BEFORE_RESTORE IMPORT }
enum DocSuggestionStatus { PENDING ACCEPTED REJECTED WITHDRAWN }
enum DocExportFormat { MARKDOWN PDF }
enum DocExportStatus { QUEUED RUNNING READY FAILED EXPIRED }

type Doc {
  id: ID!
  title: String!
  icon: String
  cover: Attachment
  parent: Doc
  "Ancestors from the root, for breadcrumbs (only those the viewer can see; others as null)."
  path: [Doc]!
  children(first: Int, after: String): DocConnection!
  childCount: Int!
  project: Project
  visibility: DocVisibility!
  workspaceRole: DocWorkspaceRole!
  inheritMembers: Boolean!
  owner: User
  members: [DocMember!]!
  "Role of the viewer (effective)."
  viewerRole: DocRole
  viewerPermissions: [String!]!
  "Materialised Markdown with tokens (for AI tools, previews and API clients)."
  contentMarkdown: String!
  outline: [DocOutlineItem!]!
  wordCount: Int!
  schemaVersion: Int!
  lastEditedAt: DateTime
  lastEditedBy: User
  commentThreads(includeResolved: Boolean = false, first: Int, after: String): DocCommentThreadConnection!
  openThreadCount: Int!
  suggestions(status: DocSuggestionStatus = PENDING): [DocSuggestion!]!
  versions(first: Int, after: String): DocVersionConnection!
  publicLink: DocPublicLink
  "Docs, tasks and messages that mention this doc (visible to the viewer)."
  backlinks(first: Int, after: String): MentionConnection!     # type from spec 02
  isFavorite: Boolean!
  isArchived: Boolean!
  createdAt: DateTime!
  updatedAt: DateTime!
  version: Int!
  url: String!
}

type DocMember { principalType: String!  user: User  group: Group  role: DocRole!  inherited: Boolean!  inheritedFrom: Doc }
type DocOutlineItem { blockId: ID!  level: Int!  text: String! }

type DocCommentThread {
  id: ID!
  doc: Doc!
  quote: String!
  blockId: ID
  "Encoded relative positions for the client (base64)."
  anchor: String
  suggestion: DocSuggestion
  isDetached: Boolean!
  resolvedAt: DateTime
  resolvedBy: User
  comments: [DocComment!]!
  replyCount: Int!
  following: Boolean!
  createdBy: User
  createdAt: DateTime!
}
type DocComment {
  id: ID!
  thread: DocCommentThread!
  author: User
  body: String!
  isDeleted: Boolean!
  editedAt: DateTime
  revisions: [DocCommentRevision!]!            # author or doc_comment:moderate
  reactions: [ReactionGroup!]!                 # type from spec 02
  createdAt: DateTime!
}
type DocCommentRevision { body: String!  editedBy: User  editedAt: DateTime! }

type DocSuggestion {
  id: ID!
  author: User
  kind: String!
  insertedText: String!
  deletedText: String!
  blockId: ID
  status: DocSuggestionStatus!
  decidedBy: User
  decidedAt: DateTime
  createdAt: DateTime!
}

type DocVersion {
  id: ID!
  name: String
  kind: DocVersionKind!
  title: String!
  authors: [User!]!
  createdBy: User
  createdAt: DateTime!
  "Markdown of this version (for preview)."
  contentMarkdown: String!
}
"Block-level diff between two versions (or a version and now)."
type DocDiff { blocks: JSON!  stats: DocDiffStats! }
type DocDiffStats { added: Int!  removed: Int!  changed: Int! }

type DocPublicLink { id: ID!  url: String!  includeChildren: Boolean!  expiresAt: DateTime  createdBy: User  createdAt: DateTime!  viewCount: Int!  lastViewedAt: DateTime }

type DocTemplate { key: ID!  name: String!  description: String!  icon: String  builtIn: Boolean!  variables: JSON!  previewMarkdown: String! }

type DocExport { id: ID!  format: DocExportFormat!  status: DocExportStatus!  "Presigned, 5 minutes, when READY." url: String  error: String  createdAt: DateTime! }

type DocSearchHit { doc: Doc!  "Excerpt with <mark> around matches, HTML-escaped otherwise." highlight: String! }

"Ticket to open the binary sync socket for one or more docs (60 s)."
type DocSyncTicket { url: String!  token: String!  expiresAt: DateTime! }

input CreateDocInput {
  workspaceId: ID!
  parentDocId: ID
  projectId: ID
  title: String
  icon: String
  templateKey: String
  templateVariables: JSON
  visibility: DocVisibility
  "Position among siblings: after this doc (null = last)."
  afterDocId: ID
  "Initial Markdown (import), converted server-side."
  markdown: String
}
input UpdateDocInput {
  docId: ID!
  expectedVersion: Int
  title: String
  icon: String
  clearIcon: Boolean
  coverAttachmentId: ID
  clearCover: Boolean
}
input MoveDocInput { docId: ID!  parentDocId: ID  projectId: ID  clearProject: Boolean  afterDocId: ID }
input DocMemberInput { principalType: String!  principalId: ID!  role: DocRole }   # role null removes
input SetDocSharingInput {
  docId: ID!
  visibility: DocVisibility
  workspaceRole: DocWorkspaceRole
  inheritMembers: Boolean
  members: [DocMemberInput!]
  "Notify added members (default true)."
  notify: Boolean = true
  message: String
}
input CreateDocCommentThreadInput {
  docId: ID!
  "Base64 encoded relative positions from the client, or a block id."
  anchor: String
  blockId: ID
  quote: String!
  body: String!
  clientThreadId: ID!
}
input SaveDocTemplateInput { workspaceId: ID!  key: String!  name: String!  description: String  icon: String  sourceDocId: ID!  variables: JSON }
input DocSearchInput { workspaceId: ID!  query: String!  projectIds: [ID!]  authorIds: [ID!]  parentDocId: ID  updatedFrom: DateTime  updatedTo: DateTime }

extend type Query {
  doc(id: ID!): Doc                                                              # doc:view
  "Top level (parentDocId null) or children; project docs with projectId."
  docs(workspaceId: ID!, parentDocId: ID, projectId: ID, includeArchived: Boolean = false,
       first: Int, after: String): DocConnection!                               # doc:view per item
  recentDocs(workspaceId: ID!, first: Int = 20): [Doc!]!                         # viewer's visits
  favoriteDocs(workspaceId: ID!): [Doc!]!
  searchDocs(input: DocSearchInput!, first: Int, after: String): DocSearchHitConnection!
  docTemplates(workspaceId: ID!): [DocTemplate!]!
  docVersion(id: ID!): DocVersion
  "Diff between two versions; `toVersionId` null = current state."
  docDiff(docId: ID!, fromVersionId: ID!, toVersionId: ID): DocDiff!
  docExport(id: ID!): DocExport
  docSyncTicket(docIds: [ID!]!): DocSyncTicket!                                  # doc:view for each (max 20)
  "Public read: no session. Returns null for unknown, expired or revoked tokens."
  publicDoc(token: String!, docId: ID): PublicDoc
}

"What anonymous readers get: no members, no comments, mentions resolved to safe labels."
type PublicDoc { id: ID!  title: String!  icon: String  html: String!  children: [PublicDocLink!]!  updatedAt: DateTime! }
type PublicDocLink { id: ID!  title: String! }

extend type Mutation {
  createDoc(input: CreateDocInput!): Doc!                                        # doc:create at the target scope
  updateDoc(input: UpdateDocInput!): Doc!                                        # doc:edit
  moveDoc(input: MoveDocInput!): Doc!                                            # doc:move (+ doc:create on the new parent / project)
  duplicateDoc(docId: ID!, includeChildren: Boolean = false): Doc!               # doc:view + doc:create
  archiveDoc(docId: ID!): Doc!                                                   # doc:delete
  unarchiveDoc(docId: ID!): Doc!
  deleteDoc(docId: ID!): ID!                                                     # doc:delete; children too (soft)
  restoreDoc(docId: ID!): Doc!                                                   # within the purge window
  setDocSharing(input: SetDocSharingInput!): Doc!                                # doc:share
  transferDocOwnership(docId: ID!, userId: ID!): Doc!                            # owner or doc:manage_any
  setDocFavorite(docId: ID!, favorite: Boolean!): Doc!
  setDocCollapsedBlocks(docId: ID!, blockIds: [ID!]!): Boolean!

  createDocCommentThread(input: CreateDocCommentThreadInput!): DocCommentThread! # doc:comment
  replyToDocThread(threadId: ID!, body: String!, clientCommentId: ID!): DocComment!   # doc:comment
  editDocComment(commentId: ID!, body: String!): DocComment!                     # author
  deleteDocComment(commentId: ID!): ID!                                          # author or doc_comment:moderate
  resolveDocThread(threadId: ID!, resolved: Boolean!): DocCommentThread!         # thread author or doc:edit
  followDocThread(threadId: ID!, following: Boolean!): DocCommentThread!
  toggleDocCommentReaction(commentId: ID!, emoji: String!): DocComment!

  "Server-side accept/reject applied as a CRDT update (works without the editor open)."
  decideDocSuggestions(docId: ID!, suggestionIds: [ID!], authorId: ID, accept: Boolean!): [DocSuggestion!]!   # doc:edit

  nameDocVersion(docId: ID!, name: String!): DocVersion!                         # doc:edit
  renameDocVersion(versionId: ID!, name: String!): DocVersion!
  restoreDocVersion(versionId: ID!): Doc!                                        # doc:edit

  createDocPublicLink(docId: ID!, includeChildren: Boolean = false, expiresAt: DateTime,
                      customHostnameId: ID): DocPublicLink!                       # doc:share_public
  revokeDocPublicLink(linkId: ID!): ID!

  saveDocTemplate(input: SaveDocTemplateInput!): DocTemplate!                    # doc_template:manage
  deleteDocTemplate(workspaceId: ID!, key: String!): ID!

  exportDoc(docId: ID!, format: DocExportFormat!, includeChildren: Boolean = false): DocExport!   # doc:export + doc:view
  "Appends Markdown at the end of the body (server-side CRDT update). Used by agents and automations."
  appendToDoc(docId: ID!, markdown: String!): Doc!                               # doc:edit
}

enum DocEventType {
  DOC_UPDATED DOC_MOVED DOC_ARCHIVED DOC_DELETED SHARING_CHANGED
  THREAD_CREATED THREAD_UPDATED COMMENT_CREATED COMMENT_UPDATED COMMENT_DELETED
  SUGGESTIONS_CHANGED VERSION_CREATED ACCESS_REVOKED
}
type DocEvent {
  type: DocEventType!
  docId: ID!
  doc: Doc
  thread: DocCommentThread
  comment: DocComment
  version: DocVersion
  actor: User
  occurredAt: DateTime!
}
type DocTreeEvent { type: DocEventType!  doc: Doc  docId: ID!  parentDocId: ID  occurredAt: DateTime! }

extend type Subscription {
  "Metadata, comments, suggestions and versions of one doc (body sync is on /docs/sync)."
  docEvents(docId: ID!): DocEvent!                                               # doc:view
  "Tree changes (created, moved, renamed, archived) visible to the viewer in a workspace."
  docTreeEvents(workspaceId: ID!): DocTreeEvent!                                 # member
}
```

`MentionContainer` and `NotificationSubject` unions from spec 02 gain
`Doc` and `DocComment`. Mention target `doc` already exists in
`mention_target_kind`.

### 7.1 Error codes

| Code | When |
| --- | --- |
| `PARENT_CYCLE` | moving a doc under itself or a descendant |
| `TREE_TOO_DEEP` | depth over 10 |
| `DOC_TOO_LARGE` | update would push the state over 20 MB (sync `ERROR` and GraphQL for `appendToDoc`) |
| `UPDATE_TOO_LARGE` | single sync update over 1 MB |
| `READ_ONLY` | sync update from a viewer or commenter |
| `SUGGESTION_ONLY` | suggester update that changes content directly |
| `SCHEMA_TOO_NEW` | client schema older than the doc's |
| `TOO_MANY_EDITORS` | over 50 concurrent editors (read-only fallback) |
| `INVALID_ANCHOR` | comment anchor cannot be decoded or points outside the doc |
| `THREAD_RESOLVED` | replying to a resolved thread (UI reopens it first) |
| `NOT_AUTHOR` | editing someone else's comment |
| `TOO_MANY_THREADS` | over 2,000 threads |
| `SUGGESTION_NOT_PENDING` | deciding an already decided suggestion |
| `LAST_OWNER` (reused) | removing the last owner of a private doc |
| `PRIVATE_PARENT_SHARING` | making a child workspace-visible under a private parent that it inherits from |
| `PUBLIC_LINKS_DISABLED` | workspace setting forbids public links |
| `TEMPLATE_KEY_TAKEN` | duplicate template key |
| `TEMPLATE_VARIABLES_INVALID` | missing required variable or wrong type |
| `MARKDOWN_IMPORT_INVALID` | import over 5 MB or with unsupported constructs listed in `extensions.lines` |
| `EXPORT_NOT_AVAILABLE` (Unavailable) | PDF renderer not configured |
| `VERSION_CONFLICT`, `ARCHIVED`, `RATE_LIMITED`, `WORKSPACE_MISMATCH` | shared codes |

## 8. Sync server details

```
on SUBSCRIBE(doc, ticket):
  check doc:view (and role) -> session = DocSessions.get_or_load(doc)
  register connection with its role; send SYNC_STEP_1 (server state vector)
  and current awareness states
on SYNC_STEP_1(client vector): reply SYNC_STEP_2 with the missing updates
on SYNC_STEP_2 / UPDATE(bytes, client_update_id):
  role check (viewer/commenter -> READ_ONLY)
  size checks; schema check (decode, apply to a scratch doc for suggesters)
  BEGIN
    UPDATE doc_sync_state SET last_seq = last_seq + 1, pending_* += ... RETURNING last_seq
    INSERT doc_updates (seq, update, user, client_update_id) ON CONFLICT (client id) DO NOTHING
    UPDATE docs SET last_edited_at, last_edited_by, updated_at
  COMMIT
  apply to the in-memory doc; ACK to the sender; broadcast UPDATE to other
  local connections; publish to Redis doc:{id}
  schedule materialisation (debounced) and version check
on AWARENESS: relay to local connections and Redis (not stored), max 1 per 100 ms per client
access change (myAccessChanged epoch bump): re-check every connection on the
  doc; downgrade (ACCESS read-only) or close (ACCESS_REVOKED)
```

- Compaction: when `pending_updates > 500` or `pending_bytes > 5 MB`, the
  owning session encodes the full state, writes `doc_snapshots` with
  `upto_seq`, deletes `doc_updates` with `seq <= upto_seq` in one
  transaction. Versions keep their own states, so compaction does not
  lose history.
- Without Redis (single instance), Redis publishing is skipped; with
  several instances and no Redis, the core refuses to start the docs sync
  (`DOCS_SYNC_REQUIRES_REDIS` at startup when `INSTANCE_COUNT > 1` is
  configured).
- Garbage collection: Yjs GC is on; deleted content is not kept in the
  live state (versions hold history).
- Server-originated updates (comment marks, suggestions decided through
  GraphQL, restore, `appendToDoc`, template application) are produced by
  a server-side `yrs` transaction with `origin = 'server'` and the acting
  user id, persisted and broadcast like client updates.
- Converters (`docs/convert/`): CRDT -> ProseMirror JSON (schema-aware),
  ProseMirror JSON -> Markdown with tokens, Markdown -> ProseMirror JSON
  (import, `appendToDoc`, templates), ProseMirror JSON -> CRDT update.
  Round-trip tests cover every node and mark.

## 9. Embeds

| Node | Renders | Data | Access |
| --- | --- | --- | --- |
| `embed_task` | card: identifier, title, status, assignees, due date, live | GraphQL `task(id)` with `workspaceTaskEvents` updates | `task:view`, else "Unavailable task" |
| `embed_task_view` | compact list (max 50 rows, default 10) of a saved view, live | `tasks(viewId)` (spec 02) | the viewer's own access: rows they cannot see are not shown; the view itself must be visible to them |
| `embed_message` | quoted message with author, channel, time, attachments, "Open in chat" | `message(id)` | `channel:view`, else "Unavailable message" |
| `embed_doc` | linked doc card (icon, title, last edited) | `doc(id)` | `doc:view`, else "Unavailable doc" |
| `bookmark` | URL card (domain and URL only; no fetch) | none | none |

- Inserting: slash menu ("Task", "Task view", "Message", "Doc", "Link"),
  pasting a Lokkstep URL of a task, message or doc (offers "Embed" or
  "Mention"), or `Mod+Shift+V` paste as plain text.
- Embeds are tokens in `content_markdown` and rows in `entity_mentions`
  (so "Mentioned in" on tasks and messages lists the doc).
- Creating a task from a selection ("Create task from selection",
  `Mod+Alt+T`): uses spec 02 `TaskSourceProvider` with `kind = "doc"`
  (draft title = first line of the selection, description = the selection
  as a quote and a block link), then inserts an `embed_task` after the
  selection and keeps the selected text (the user can delete it).

## 10. Templates

- Built-in templates in code (`docs/templates/`, Markdown with variables
  converted at startup): Meeting notes, Project brief, Product
  requirements, Technical design (RFC), Weekly update, Retrospective,
  Decision record, Onboarding checklist.
- Workspace templates are saved from a source doc (`saveDocTemplate`); the
  template keeps a copy of the state at save time; editing the source doc
  does not change the template until saved again.
- Variables: `{{date}}`, `{{user}}`, `{{project}}`, custom ones declared
  in `variables` (text, date, user, project); filled in a dialog at
  creation; replaced in text and mentions (`{{user}}` becomes a
  `<@user:ID>` token).

## 11. Export and import

- **Markdown export**: server converter; tokens rendered as names with
  links (`[ENG-12 Fix login](https://app/.../tasks/ENG-12)`), entities the
  exporter cannot see as "Unavailable"; images and files as links (the
  export ZIP with assets is Q7); toggles and callouts as described in 4.2;
  include children as one file per doc in a ZIP with folders by tree.
- **PDF export**: the server renders the doc to sanitised HTML with the
  print stylesheet (Keystone tokens, IBM Plex fonts), then a renderer
  service converts it to PDF: `services/doc-render`, a small container
  running headless Chromium behind an internal HTTP API (`POST /render`
  with HTML, returns PDF), compose profile `docs`. Exports are async jobs
  (`doc_exports`), stored through `ObjectStore`, expire after 24 h.
  Without the renderer, `EXPORT_NOT_AVAILABLE` and the UI offers the
  browser's print dialog with the same stylesheet.
- **Markdown import**: `createDoc(markdown)` or drag and drop of `.md`
  files into the docs tree (one doc per file, folders become parents),
  max 5 MB per file; unsupported constructs (raw HTML) become escaped text
  and are reported.

## 12. Search hook

- Indexing contract (`docs/search.rs`):

```json
{
  "id": "doc uuid",
  "kind": "doc",
  "workspace_id": "uuid",
  "title": "text",
  "body_text": "content_text",
  "headings": ["..."],
  "project_id": "uuid | null",
  "parent_doc_id": "uuid | null",
  "owner_id": "text",
  "mentioned_user_ids": ["..."],
  "updated_at": "RFC 3339",
  "acl": { "scope": "doc", "doc_id": "uuid", "visibility": "workspace | private", "workspace_role": "none | viewer | ..." }
}
```

- Events that (re)index: `doc.created`, `doc.content_materialized`
  (debounced, at most once per minute per doc), `doc.renamed`,
  `doc.moved`, `doc.sharing_changed` (ACL), `doc.archived`,
  `doc.deleted` (remove). Comments are indexed as `doc_comment` documents
  with the doc's ACL.
- Query-time permission filter like chat: the searcher passes the set of
  private docs the viewer can read (from the membership provider) plus
  "visibility = workspace and workspace_role != none".
- `trait DocSearch` with `PgDocSearch` (D11) over `search_tsv`, ranked by
  `ts_rank` with title weight A; `searchDocs` query; command palette
  integration ("Search docs").

## 13. Domain events

| Event | Topic | Notes |
| --- | --- | --- |
| `doc.created`, `doc.renamed`, `doc.moved`, `doc.archived`, `doc.unarchived`, `doc.deleted`, `doc.restored` | `doc:{id}`, `ws:{ws}` (tree, only for workspace-visible docs), members' `user:` topics for private docs | |
| `doc.sharing_changed` | `doc:{id}`, affected users' `user:` topics | added and removed principals, role changes; bumps the authz epoch |
| `doc.content_materialized` | `doc:{id}` | `{word_count, materialized_seq, mentions_added}`; **debounced**, not per keystroke |
| `doc.mentioned` | mentioned users | from materialisation; only newly added mentions notify |
| `doc.comment.thread_created`, `doc.comment.created`, `doc.comment.edited`, `doc.comment.deleted`, `doc.comment.thread_resolved` | `doc:{id}` | |
| `doc.suggestion.created`, `doc.suggestion.decided` | `doc:{id}` | created from materialisation |
| `doc.version.created`, `doc.version.restored` | `doc:{id}` | |
| `doc.public_link.created`, `doc.public_link.revoked` | `doc:{id}` | audited in `module_audit_log` |
| `doc.exported` | requester's `user:` topic | audited |

Body updates are not domain events (volume): they travel on the sync
socket and Redis `doc:{id}` only.

Notifications (spec 02 T9 consumer):

| Kind | Recipients | Grouping |
| --- | --- | --- |
| `doc.mentioned` | users mentioned in the body (newly) | `doc:{id}` |
| `doc.comment_mentioned` | users mentioned in a comment | `doc_thread:{id}` |
| `doc.comment_reply` | thread followers except the author | `doc_thread:{id}` |
| `doc.shared` | users added as members (and group members) | `doc:{id}` |
| `doc.suggestion_created` | doc owner and editors who opted in | `doc:{id}` |
| `doc.suggestion_decided` | the suggestion's author | `doc:{id}` |

## 14. UI

### 14.1 Routes and layout

| Route | Screen |
| --- | --- |
| `/w/:ws/docs` | Docs home: Recent, Favorites, workspace tree, "New doc" and templates gallery |
| `/w/:ws/docs/:docId` | Editor (`#b=<blockId>` scrolls to a block; `#c=<threadId>` opens a thread) |
| `/w/:ws/docs/:docId/history` | Version history: list, preview, compare, restore |
| `/w/:ws/projects/:projectId/docs` | Docs tab of a project (spec 02 project page) |
| `/w/:ws/settings/docs` | Workspace templates, public links policy |
| `/p/:token` | Public read-only page (no session; SEO meta from title; `noindex` unless the owner enables indexing, Q8) |

Sidebar: a Docs section with Favorites and the tree (expand/collapse,
drag to reorder and re-parent, context menu: new child, duplicate, move,
copy link, archive, delete).

### 14.2 Editor

- Header: breadcrumbs, title (large, editable), presence avatars (click to
  jump to that person's cursor), mode switch (Editing / Suggesting /
  Viewing), Share button, comments toggle with open count, "..." (history,
  export, duplicate, template, move, archive, delete, word count).
- Body: max width 760 px, full-width toggle per doc (viewer preference);
  left gutter with drag handle (`⋮⋮`) and "+" on hover; slash menu with
  search and recently used; floating toolbar on selection (bold, italic,
  underline, strike, code, link, highlight, comment, suggest, turn into);
  `@` mention picker (people, groups, docs, tasks, projects, channels);
  `[[` doc link picker; task identifiers auto-linked; Markdown input rules
  (`# `, `## `, `### `, `- `, `* `, `1. `, `[] `, `> `, triple backtick,
  `---`, `**bold**`, `_italic_`, `` `code` ``).
- Right panel (toggle): comments and suggestions (filters: open, resolved,
  mine, suggestions), or outline.
- Collaboration: colored carets with name labels (fade after 3 s of
  inactivity), selection highlights, "Ana is editing" hint on blocks
  others are typing in, connection state in the header (Live, Offline,
  Reconnecting, Read-only and why).
- Block selection mode (`Esc` from text): arrows move between blocks,
  `Shift+arrows` extend, then move, duplicate, delete, turn into, comment
  on the whole block.
- Images: paste or drop uploads through spec 03 attachments; resize
  handles; alt text dialog.

### 14.3 Keyboard shortcuts

Text editing shortcuts apply only while the editor has focus and are
registered in the shared registry under the `editor` scope so the `?`
overlay lists them.

| Keys | Action |
| --- | --- |
| `G` then `O` (global) | Go to docs |
| `C` (docs home, no focus) | New doc |
| `Mod+Alt+N` | New child doc of the current doc |
| `/` (empty line or after a space) | Slash menu |
| `Mod+B` / `Mod+I` / `Mod+U` / `Mod+Shift+S` | Bold / italic / underline / strikethrough |
| `Mod+E` | Inline code |
| `Mod+Shift+L` | Link (the global `Mod+K` stays the command palette) |
| `Mod+Shift+H` | Highlight |
| `Mod+Alt+0` to `Mod+Alt+3` | Paragraph, heading 1 to 3 |
| `Mod+Shift+7` / `Mod+Shift+8` / `Mod+Shift+9` | Numbered list / bullet list / to-do list |
| `Mod+Enter` | Toggle the to-do checkbox, or open/close a toggle |
| `Tab` / `Shift+Tab` | Indent / outdent list item; in tables, next / previous cell |
| `Mod+Shift+Up` / `Mod+Shift+Down` | Move block up / down |
| `Mod+D` | Duplicate block |
| `Esc` | Block selection mode (then `Enter` to edit the block, `Backspace` to delete, arrows to move) |
| `Mod+Alt+M` | Comment on the selection |
| `Mod+Alt+T` | Create task from the selection |
| `Mod+Shift+E` | Cycle mode: Editing, Suggesting, Viewing (editors only) |
| `Mod+Alt+Shift+H` | Version history |
| `Mod+Shift+V` | Paste as plain text |
| `Mod+Z` / `Mod+Shift+Z` | Undo / redo (Yjs UndoManager: only the user's own changes) |
| `Mod+F` | Find in doc; `Mod+Alt+F` find and replace (editors) |
| `Mod+\` | Toggle the right panel |
| `Alt+Down` / `Alt+Up` (comments panel) | Next / previous thread or suggestion; `A` / `R` accept / reject the focused suggestion |

Command palette: "New doc", "New doc from template...", "Open doc...",
"Search docs", "Share this doc", "Export as PDF", "Export as Markdown",
"Copy link to block".

## 15. Security and abuse

- **Access on the sync socket**: checked at subscribe and on every access
  epoch change; read-only roles cannot write; suggesters are validated
  server-side; tickets are short-lived and bound to the user and doc set.
- **Content safety**: no raw HTML in the schema; links limited to safe
  schemes; pasted HTML is converted through the schema (unknown elements
  dropped); public pages render server-sanitised HTML with a strict
  Content Security Policy and `rel="nofollow noopener"` on links.
- **Public links**: unguessable tokens, revocable, optional expiry,
  never expose members, comments, suggestions, or private embedded items;
  rate limited per IP (60 views per minute); workspace admins can disable
  public links entirely; creation and revocation audited.
- **Resource abuse**: update size and state size caps, editors cap,
  awareness rate limit, comment rate limit (30 per minute per user),
  export rate limit (10 per hour per user), import size caps.
- **Data leakage through materialisation**: `content_markdown` is only
  served to viewers with `doc:view`; mentions of inaccessible items render
  "Unavailable" per viewer; search filters by ACL at query time.
- **Offline copies**: local IndexedDB stores are cleared on sign-out and
  when the server reports `ACCESS_REVOKED` for a doc (the unsynced-copy
  export is offered first if there are unsent changes).
- **Templates**: workspace templates can only reference entities of the
  same workspace; built-in templates contain no tokens.

## 16. Edge cases

1. Two users type in the same word at the same time: Yjs merges
   deterministically; no conflict dialog.
2. An editor goes offline for a week, someone deletes the section they
   edited: their insertions merge into the remaining structure (Yjs
   semantics); version history allows recovery.
3. A user's role drops from editor to commenter while they type: pending
   unacknowledged updates are rejected with `READ_ONLY`; the client shows
   "Your access changed; your last changes were not saved" with an export
   of the unsynced copy.
4. A comment's anchored text is deleted and the deletion is undone: the
   relative positions resolve again; `is_detached` is recomputed by the
   materialiser.
5. Suggester pastes a large block: allowed if it is fully wrapped in their
   `suggestion_insert` mark; the client's paste handler applies the mark.
6. Accepting a suggestion whose text was concurrently edited by its
   author: accept applies to the current marked range.
7. Moving a workspace-visible child under a private parent: it inherits
   privacy unless it has `inherit_members = false` and its own visibility;
   the UI warns that people may lose access.
8. Restoring a version while others are editing: restore is applied as
   normal operations; others see the content change live; their
   concurrent insertions merge (may land in restored content).
9. Embedded task deleted: the embed shows "Deleted task" with the
   identifier from its last known snapshot (kept in the node's attributes
   as `label_cache`, refreshed when viewed by someone with access).
10. Doc deleted while open: `ACCESS_REVOKED` with "This doc was deleted"
    and a Restore button for users with `doc:delete`.
11. Very large doc (5,000 blocks): the editor virtualises off-screen node
    views for embeds (live cards render when visible); materialisation
    stays under 200 ms (benchmark).
12. Schema upgrade: a new node type added in a release; older clients open
    docs containing it read-only (`SCHEMA_TOO_NEW`).
13. Instance crash with an in-memory session: nothing is lost because
    updates are acknowledged only after commit; another instance reloads
    from the snapshot and updates.
14. Same `client_update_id` resent after reconnect: deduplicated by the
    unique index; still re-applied in memory (idempotent).
15. Public link to a doc with child docs excluded: links to children
    render as plain text.

## 17. Test plan

Unit:
- Converters: round trips CRDT <-> ProseMirror JSON <-> Markdown for every
  node and mark (fixtures shared between Rust and TypeScript), token
  handling, toggles and callouts export, import of tricky Markdown.
- Schema mirror: Rust and TypeScript schemas generated from the same JSON
  are identical (test compares node and mark sets).
- Suggestion validator: allowed and forbidden diffs, including mark
  tampering and deleting others' suggestions.
- Block diff algorithm with moved, split and merged blocks.
- Version retention thinning.

Integration (`#[sqlx::test]`, with an in-process Yjs client from `yrs`):
- Two clients edit concurrently through the sync server; final states
  equal; updates persisted with gapless seqs; compaction preserves the
  state.
- Multi-instance: two core instances with Redis; a client on each; edits
  converge; one instance killed mid-session loses no acknowledged update.
- Offline resend with `client_update_id` dedupe.
- Permissions: viewer and commenter writes refused; suggester validation;
  access downgrade mid-session; private docs and inheritance boundaries;
  public link payload contains no members, comments or private embeds.
- Comments: anchors survive edits, detach and re-attach, notifications
  for mentions and replies.
- Materialisation: mentions written to `entity_mentions`, backlinks,
  notifications only for new mentions, search fallback.
- Versions: auto creation rules, named, compare, restore as new ops.
- Exports: Markdown content, PDF job with a fake renderer, expiry.

Web app:
- Editor commands and Markdown input rules, slash menu, block selection
  mode, keyboard shortcuts table, paste handling (HTML from other editors,
  Lokkstep URLs), comments panel interactions, suggestion accept/reject,
  offline banner and resend (component tests with a mocked provider).
- Playwright later: two browsers co-editing.

Load: 50 editors typing in one doc at 5 updates per second each: p95
broadcast latency under 150 ms on one instance; 1,000 open docs per
instance memory budget measured and documented.

## 18. Task list (one agent each)

| ID | Task | Depends on | Deliverables and acceptance |
| --- | --- | --- | --- |
| D1 | Docs schema and service | R3, T1 | `docs_core` migration (with the `entity_mentions` / `notifications` check updates), scope resolver with inheritance and boundaries, membership provider, permissions and implicit roles, CRUD, tree ordering and moves with cycle checks, favorites and recents, GraphQL for docs (metadata only), events, tests. |
| D2 | Doc schema package and converters | D1 | `packages/doc-schema` (JSON, TS types), Rust generated schema, converters CRDT <-> ProseMirror JSON <-> Markdown with tokens, Markdown import, shared fixtures, tests. |
| D3 | Sync server | D2 | `docs_sync` migration, `/docs/sync` binary WebSocket, tickets, protocol, sessions with `yrs`, persistence with seq and dedupe, ACKs, Redis fan-out, awareness relay, access re-checks, compaction, limits, materialisation scheduling, multi-instance tests. |
| D4 | Materialisation, mentions, backlinks | D3, T9 | Debounced materialiser (Markdown, text, outline, word count), `entity_mentions` sync, `doc.mentioned` notifications for new mentions, backlinks query, `appendToDoc` server updates, tests. |
| D5 | Editor (client) | D2, T13 | Solid wrapper around the ProseMirror/Tiptap core, all v1 nodes and marks with node views (CodeMirror code blocks, tables, images via attachments), slash menu, floating toolbar, drag handles, Markdown input rules, mention and doc-link pickers, block selection mode, Yjs binding, awareness cursors, offline persistence and banner, shortcuts 14.3, component tests. |
| D6 | Comments | D3, D5 | `docs_comments` migration, threads with anchors, server-applied comment marks, replies, edits, reactions, resolve, followers, detach detection, notifications, comments panel UI, tests. |
| D7 | Versions and history | D3 | `docs_versions` migration, automatic and named versions, retention thinning, block diff, restore as new ops, history page UI with compare, tests. |
| D8 | Sharing and public links | D1, D3 | `docs_sharing` migration, `setDocSharing` with inheritance rules, share dialog UI (members, groups, workspace role, visibility), public links with `/p/:token` server-rendered sanitised page, custom hostname hook (spec 06), workspace policy setting, audit, tests. |
| D9 | Suggestions | D6 | Suggest mode in the editor, server validator for suggesters, `doc_suggestions` mirror, accept/reject (client and `decideDocSuggestions`), notifications, suggestions in the comments panel, tests. |
| D10 | Templates, export, import | D2, D4 | `docs_templates_exports` migration, built-in templates, workspace templates with variables, Markdown export (single and ZIP tree), `services/doc-render` container and PDF jobs, print stylesheet, drag-and-drop Markdown import, tests. |
| D11 | Embeds and search | D4, D5, T7, C2 | `embed_task`, `embed_task_view`, `embed_message`, `embed_doc`, `bookmark` node views with live data and access fallbacks, URL paste handling, create task from selection (`TaskSourceProvider` kind `doc`), `docs_search` migration, indexing contract, `PgDocSearch`, `searchDocs`, palette integration, tests. |
| D12 | Docs home, sidebar tree, project tab | D1, D5 | Docs home (recent, favorites, templates gallery), sidebar tree with drag and drop and context menu, project Docs tab, breadcrumbs, offline cache of metadata, tests. |

## 19. Open questions

- Q1. Yjs (spec) or another CRDT with a native Rust core? Yjs was chosen for
  the ProseMirror binding maturity and the `yrs` server port; revisit only
  if benchmarks fail.
- Q2. Can editors (not owners) change a doc's visibility, or only owners
  and holders of `doc:share` granted explicitly?
- Q3. Which imports matter after Markdown (Word, Google Docs, HTML,
  another tool's export)?
- Q4. Formatting suggestions (bold, headings) in v1, or text only (spec)?
- Q5. Version retention per plan (spec: same for all plans)?
- Q6. Offline comments (queued and sent on reconnect) in v1?
- Q7. Markdown export with assets bundled in a ZIP, or links only (spec)?
- Q8. Can public docs be indexed by search engines (opt-in per doc)?
- Q9. Inline AI in the editor (rewrite, summarize selection) as part of
  docs v1, or through the spec 05 agents only?
