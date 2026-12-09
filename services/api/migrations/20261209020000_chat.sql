-- Chat: conversations (public and private channels, direct messages, group
-- DMs), messages with threads, edits, soft deletes, reactions and pins, read
-- state with unread mention counters, presence status, attachments, full-text
-- search and bots (see docs/specs/03-chat.md).
--
-- Differences from the spec DDL, because phase 1 is what exists today:
-- - `channels.team_id` has no foreign key yet: the `groups` table arrives with
--   the RBAC module; the key is added by that module's migration.
-- - Mentions are stored per message in `message_mentions`, already expanded
--   to the users they count for (direct, channel-wide, here, DM). The shared
--   `entity_mentions` table of the tasks module stores the raw tokens; chat
--   keeps its own expanded rows because unread mention counters need them.
-- - Small triggers keep three facts true whatever code path writes: every
--   workspace has a `#general` default channel, new workspace members join
--   the default channels, and `channels.member_count` matches
--   `channel_members`.

-- Bots and AI agents are users too (ids 'bot_<uuid v7>'), so membership,
-- authorship, mentions and permissions work the same for them.
CREATE TYPE user_kind AS ENUM ('human', 'bot');
ALTER TABLE users ADD COLUMN kind user_kind NOT NULL DEFAULT 'human';

CREATE TYPE channel_kind AS ENUM ('public', 'private', 'dm', 'group_dm');
CREATE TYPE channel_posting_policy AS ENUM ('everyone', 'admins');
CREATE TYPE channel_member_role AS ENUM ('admin', 'member');
CREATE TYPE channel_notify_level AS ENUM ('all', 'mentions', 'none');
CREATE TYPE message_kind AS ENUM ('user', 'system', 'bot');

-- One row per conversation, whatever its kind.
CREATE TABLE channels (
    id                   UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id         UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind                 channel_kind NOT NULL,
    -- Public and private channels only: lowercase, digits, '-' and '_'.
    name                 TEXT CHECK (name ~ '^[a-z0-9][a-z0-9_-]{0,79}$'),
    topic                TEXT NOT NULL DEFAULT '' CHECK (char_length(topic) <= 250),
    description          TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 1000),
    -- Team (group) owning the channel; foreign key added with the groups table.
    team_id              UUID,
    -- DMs and group DMs: sorted member ids joined by ',', so opening a DM
    -- with the same people finds the existing conversation.
    dm_key               TEXT,
    posting_policy       channel_posting_policy NOT NULL DEFAULT 'everyone',
    allow_thread_replies BOOLEAN NOT NULL DEFAULT true,
    is_default           BOOLEAN NOT NULL DEFAULT false,
    -- Last message sequence number handed out (see messages.seq).
    last_seq             BIGINT NOT NULL DEFAULT 0,
    last_message_at      TIMESTAMPTZ,
    -- Maintained by the channel_members trigger below.
    member_count         INTEGER NOT NULL DEFAULT 0,
    -- Set when a group DM was converted into a private channel.
    converted_from_id    UUID REFERENCES channels (id),
    created_by           TEXT REFERENCES users (id) ON DELETE SET NULL,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    archived_at          TIMESTAMPTZ,
    archived_by          TEXT REFERENCES users (id) ON DELETE SET NULL,
    deleted_at           TIMESTAMPTZ,
    deleted_by           TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- Optimistic concurrency: incremented by every update.
    version              INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    CHECK ((kind IN ('public', 'private')) = (name IS NOT NULL)),
    CHECK ((kind IN ('dm', 'group_dm')) = (dm_key IS NOT NULL)),
    CHECK (kind IN ('public', 'private') OR (team_id IS NULL AND NOT is_default)),
    CHECK (NOT is_default OR kind = 'public')
);
CREATE UNIQUE INDEX channels_name_unique ON channels (workspace_id, name)
    WHERE name IS NOT NULL AND deleted_at IS NULL;
CREATE UNIQUE INDEX channels_dm_unique ON channels (workspace_id, dm_key)
    WHERE dm_key IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX channels_browse ON channels (workspace_id, kind, name)
    WHERE deleted_at IS NULL AND kind = 'public';
CREATE INDEX channels_team ON channels (team_id) WHERE team_id IS NOT NULL AND deleted_at IS NULL;

-- Who is in a conversation, with their role and personal read state.
CREATE TABLE channel_members (
    workspace_id   UUID NOT NULL,
    channel_id     UUID NOT NULL,
    user_id        TEXT NOT NULL,
    role           channel_member_role NOT NULL DEFAULT 'member',
    joined_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    added_by       TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- Read state. Only goes backwards through markChannelUnread.
    last_read_seq  BIGINT NOT NULL DEFAULT 0,
    last_read_at   TIMESTAMPTZ,
    -- Unread mentions of this user after last_read_seq.
    mention_count  INTEGER NOT NULL DEFAULT 0 CHECK (mention_count >= 0),
    notify_level   channel_notify_level NOT NULL DEFAULT 'all',
    muted_until    TIMESTAMPTZ,             -- 'infinity' = muted until unmuted
    starred_at     TIMESTAMPTZ,
    -- DM / group DM closed from the sidebar; reopened by a new message.
    hidden_at      TIMESTAMPTZ,
    sidebar_order  TEXT,
    PRIMARY KEY (channel_id, user_id),
    FOREIGN KEY (workspace_id, channel_id) REFERENCES channels (workspace_id, id) ON DELETE CASCADE,
    -- Leaving the workspace removes the person from every conversation.
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
-- Sidebar: every conversation of a user.
CREATE INDEX channel_members_user ON channel_members (workspace_id, user_id);

CREATE TABLE messages (
    id                   UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id         UUID NOT NULL,
    channel_id           UUID NOT NULL,
    -- Per-channel sequence number, allocated from channels.last_seq in the
    -- send transaction: orders messages and drives read state.
    seq                  BIGINT NOT NULL,
    thread_root_id       UUID REFERENCES messages (id),
    author_id            TEXT REFERENCES users (id) ON DELETE SET NULL,
    kind                 message_kind NOT NULL DEFAULT 'user',
    body                 TEXT NOT NULL DEFAULT '' CHECK (octet_length(body) <= 40000),
    -- System message data ({"event": "member_joined", "userIds": [...]}) and bot blocks.
    metadata             JSONB NOT NULL DEFAULT '{}'::jsonb,
    client_message_id    UUID,
    also_sent_to_channel BOOLEAN NOT NULL DEFAULT false,
    -- Root-only thread counters.
    reply_count          INTEGER NOT NULL DEFAULT 0,
    last_reply_at        TIMESTAMPTZ,
    last_reply_seq       BIGINT,
    has_attachments      BOOLEAN NOT NULL DEFAULT false,
    pinned_at            TIMESTAMPTZ,
    pinned_by            TEXT REFERENCES users (id) ON DELETE SET NULL,
    edited_at            TIMESTAMPTZ,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Soft delete: the body stays until the purge job so moderators can audit.
    deleted_at           TIMESTAMPTZ,
    deleted_by           TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- Postgres full-text search fallback until the search module exists.
    search_tsv           tsvector GENERATED ALWAYS AS (to_tsvector('simple', coalesce(body, ''))) STORED,
    UNIQUE (workspace_id, id),
    UNIQUE (channel_id, seq),
    FOREIGN KEY (workspace_id, channel_id) REFERENCES channels (workspace_id, id) ON DELETE CASCADE,
    CHECK (thread_root_id IS NULL OR thread_root_id <> id),
    CHECK (thread_root_id IS NOT NULL OR NOT also_sent_to_channel)
);
-- Retries with the same client id return the first message.
CREATE UNIQUE INDEX messages_client_id ON messages (channel_id, author_id, client_message_id)
    WHERE client_message_id IS NOT NULL;
-- Channel timeline, newest first.
CREATE INDEX messages_timeline ON messages (channel_id, seq DESC)
    WHERE thread_root_id IS NULL OR also_sent_to_channel;
-- Thread replies in order.
CREATE INDEX messages_thread ON messages (thread_root_id, seq) WHERE thread_root_id IS NOT NULL;
-- "Messages from X", moderation, export.
CREATE INDEX messages_author ON messages (workspace_id, author_id, created_at DESC);
CREATE INDEX messages_pinned ON messages (channel_id, pinned_at DESC) WHERE pinned_at IS NOT NULL;
CREATE INDEX messages_search ON messages USING gin (search_tsv) WHERE deleted_at IS NULL;

-- Previous bodies of edited messages, oldest first.
CREATE TABLE message_revisions (
    id         UUID PRIMARY KEY DEFAULT uuidv7(),
    message_id UUID NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    body       TEXT NOT NULL,           -- the body before this edit
    edited_by  TEXT REFERENCES users (id) ON DELETE SET NULL,
    edited_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX message_revisions_message ON message_revisions (message_id, edited_at);

-- Who a message mentions, expanded to users: one row per user the mention
-- counts for. `reason` is 'user' (direct), 'group', 'channel' (<!channel>),
-- 'here' (<!here>) or 'dm' (every DM message counts as a mention).
CREATE TABLE message_mentions (
    workspace_id UUID NOT NULL,
    message_id   UUID NOT NULL,
    user_id      TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    reason       TEXT NOT NULL CHECK (reason IN ('user', 'group', 'channel', 'here', 'dm')),
    PRIMARY KEY (message_id, user_id),
    FOREIGN KEY (workspace_id, message_id) REFERENCES messages (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX message_mentions_user ON message_mentions (user_id, message_id);

CREATE TABLE message_reactions (
    message_id UUID NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- Unicode emoji (variation selectors stripped) or ':shortcode:'.
    emoji      TEXT NOT NULL CHECK (char_length(emoji) BETWEEN 1 AND 64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (message_id, user_id, emoji)
);
CREATE INDEX message_reactions_message ON message_reactions (message_id, emoji, created_at);

-- Who follows a thread, and how far they have read it.
CREATE TABLE thread_followers (
    workspace_id    UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    root_message_id UUID NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    user_id         TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- 'author' | 'replied' | 'mentioned' | 'manual'
    reason          TEXT NOT NULL CHECK (reason IN ('author', 'replied', 'mentioned', 'manual')),
    following       BOOLEAN NOT NULL DEFAULT true,
    last_read_seq   BIGINT NOT NULL DEFAULT 0,
    -- Copied from the root on every reply, so "threads with unread replies" is one index scan.
    last_reply_seq  BIGINT NOT NULL DEFAULT 0,
    last_reply_at   TIMESTAMPTZ,
    PRIMARY KEY (root_message_id, user_id)
);
CREATE INDEX thread_followers_user ON thread_followers (workspace_id, user_id, last_reply_at DESC)
    WHERE following;

-- Persisted part of presence: manual status and custom status text. The
-- live part (connected sessions) is in Redis.
CREATE TYPE presence_manual_status AS ENUM ('auto', 'away', 'dnd');
CREATE TABLE user_statuses (
    workspace_id      UUID NOT NULL,
    user_id           TEXT NOT NULL,
    manual_status     presence_manual_status NOT NULL DEFAULT 'auto',
    dnd_until         TIMESTAMPTZ,
    status_emoji      TEXT CHECK (char_length(status_emoji) <= 64),
    status_text       TEXT CHECK (char_length(status_text) <= 100),
    status_expires_at TIMESTAMPTZ,
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id),
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);

-- Attachments, stored through the storage abstraction (local disk or S3).
CREATE TYPE attachment_status AS ENUM ('pending', 'ready', 'rejected', 'deleted');

CREATE TABLE attachments (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    uploader_id   TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- ws/{workspace_id}/att/{attachment_id}/{safe file name}
    storage_key   TEXT NOT NULL UNIQUE,
    filename      TEXT NOT NULL CHECK (char_length(filename) BETWEEN 1 AND 255),
    content_type  TEXT NOT NULL CHECK (char_length(content_type) <= 255),
    declared_size BIGINT NOT NULL CHECK (declared_size > 0),
    size_bytes    BIGINT,                  -- measured after upload
    sha256        TEXT,
    width         INTEGER,
    height        INTEGER,
    status        attachment_status NOT NULL DEFAULT 'pending',
    reject_reason TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    ready_at      TIMESTAMPTZ,
    deleted_at    TIMESTAMPTZ,
    UNIQUE (workspace_id, id)
);
CREATE INDEX attachments_pending ON attachments (created_at) WHERE status = 'pending';
CREATE INDEX attachments_uploader ON attachments (workspace_id, uploader_id, created_at DESC);

-- An attachment belongs to at most one message.
CREATE TABLE message_attachments (
    workspace_id  UUID NOT NULL,
    message_id    UUID NOT NULL,
    attachment_id UUID NOT NULL UNIQUE,
    position      SMALLINT NOT NULL CHECK (position BETWEEN 0 AND 19),
    PRIMARY KEY (message_id, attachment_id),
    FOREIGN KEY (workspace_id, message_id) REFERENCES messages (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, attachment_id) REFERENCES attachments (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX message_attachments_message ON message_attachments (message_id, position);

-- Bots and AI agents.
CREATE TYPE bot_kind AS ENUM ('webhook', 'agent');
CREATE TYPE bot_trigger AS ENUM ('mentions', 'all_messages');

CREATE TABLE bots (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    -- The bot's user row: users.id = 'bot_<uuid>', users.kind = 'bot'.
    user_id       TEXT NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    kind          bot_kind NOT NULL,
    name          TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    description   TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    avatar_attachment_id UUID,
    -- webhook: HTTPS endpoint receiving events; agent: NULL (internal runtime).
    endpoint_url  TEXT CHECK (endpoint_url IS NULL OR endpoint_url ~ '^https://'),
    -- HMAC secret for webhook signatures, AES-256-GCM encrypted with
    -- BOT_SECRET_KEY (nonce || ciphertext); never returned after creation.
    signing_secret_ciphertext BYTEA,
    trigger       bot_trigger NOT NULL DEFAULT 'mentions',
    -- Runtime settings for agents (model, instructions, tools); opaque to chat.
    agent_config  JSONB NOT NULL DEFAULT '{}'::jsonb,
    disabled_at   TIMESTAMPTZ,
    created_by    TEXT REFERENCES users (id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at    TIMESTAMPTZ,
    CHECK ((kind = 'webhook') = (endpoint_url IS NOT NULL))
);
CREATE INDEX bots_workspace ON bots (workspace_id) WHERE deleted_at IS NULL;

-- API tokens of bots (Authorization: Bot <token>). Stored as SHA-256 only.
CREATE TABLE bot_tokens (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    bot_id       UUID NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    token_sha256 BYTEA NOT NULL UNIQUE,
    -- First characters, shown in the UI to recognise a token.
    token_prefix TEXT NOT NULL,
    created_by   TEXT REFERENCES users (id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at TIMESTAMPTZ,
    revoked_at   TIMESTAMPTZ
);

-- Outbox of events to deliver to bots, with retries.
CREATE TABLE bot_deliveries (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    bot_id          UUID NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    domain_event_id UUID NOT NULL,
    event_kind      TEXT NOT NULL,
    payload         JSONB NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    delivered_at    TIMESTAMPTZ,
    failed_at       TIMESTAMPTZ,
    last_error      TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (bot_id, domain_event_id)
);
CREATE INDEX bot_deliveries_due ON bot_deliveries (next_attempt_at)
    WHERE delivered_at IS NULL AND failed_at IS NULL;

-- ---------------------------------------------------------------- triggers

-- channels.member_count follows channel_members, including the cascading
-- deletes that happen when someone leaves the workspace.
CREATE FUNCTION chat_channel_member_count() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        UPDATE channels SET member_count = member_count + 1 WHERE id = NEW.channel_id;
    ELSE
        UPDATE channels SET member_count = greatest(member_count - 1, 0) WHERE id = OLD.channel_id;
    END IF;
    RETURN NULL;
END;
$$;
CREATE TRIGGER channel_members_count
    AFTER INSERT OR DELETE ON channel_members
    FOR EACH ROW EXECUTE FUNCTION chat_channel_member_count();

-- Every new workspace gets the default #general channel.
CREATE FUNCTION chat_create_general_channel() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO channels (workspace_id, kind, name, topic, is_default, created_by)
    VALUES (NEW.id, 'public', 'general', 'Company-wide announcements and conversation', true, NEW.created_by);
    RETURN NULL;
END;
$$;
CREATE TRIGGER workspaces_general_channel
    AFTER INSERT ON workspaces
    FOR EACH ROW EXECUTE FUNCTION chat_create_general_channel();

-- New human members join the workspace's default channels. Bots join
-- channels only when invited.
CREATE FUNCTION chat_join_default_channels() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.user_id LIKE 'bot\_%' THEN
        RETURN NULL;
    END IF;
    INSERT INTO channel_members (workspace_id, channel_id, user_id, last_read_seq)
    SELECT c.workspace_id, c.id, NEW.user_id, c.last_seq
      FROM channels c
     WHERE c.workspace_id = NEW.workspace_id
       AND c.is_default
       AND c.deleted_at IS NULL
       AND c.archived_at IS NULL
    ON CONFLICT DO NOTHING;
    RETURN NULL;
END;
$$;
CREATE TRIGGER workspace_members_default_channels
    AFTER INSERT ON workspace_members
    FOR EACH ROW EXECUTE FUNCTION chat_join_default_channels();

-- Existing workspaces get #general too, with their current members.
INSERT INTO channels (workspace_id, kind, name, topic, is_default, created_by)
SELECT w.id, 'public', 'general', 'Company-wide announcements and conversation', true, w.created_by
  FROM workspaces w;

INSERT INTO channel_members (workspace_id, channel_id, user_id)
SELECT c.workspace_id, c.id, m.user_id
  FROM channels c
  JOIN workspace_members m ON m.workspace_id = c.workspace_id
 WHERE c.is_default;
