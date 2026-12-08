# 03 - Chat

Status: ready for implementation once phase 1, spec 01 tasks R1 to R3, and
spec 02 tasks T1 (rich text and mentions) are merged. Notifications (C9)
need spec 02 T9; message to task (C10) needs spec 02 T12.
Conventions: see [README.md](README.md).

## 1. Goals

1. **Conversations**: public channels, private channels, direct messages
   (two people) and group DMs (3 to 16 people), all in one model.
2. **Messages** with Markdown, mentions (people, groups, `<!channel>`,
   `<!here>`, channels, tasks, projects, docs, messages), attachments,
   **threads** (replies to a root message, optionally also sent to the
   channel), **reactions**, **edits with history**, **deletes** (soft, with
   a tombstone), pins.
3. **Read state**: per-member last read position, unread indicator per
   conversation, exact unread mention counts, "mark as unread", thread read
   state, a Threads view.
4. **Real time**: new messages, edits, reactions, thread updates and unread
   counters over GraphQL subscriptions; **typing indicators** and
   **presence** (online, away, do not disturb, offline, custom status)
   through ephemeral Redis topics.
5. **Attachments** behind a storage abstraction (S3-compatible or local
   disk) with presigned upload and download.
6. **Search hooks**: a stable indexing contract driven by domain events for
   the later search module, plus a Postgres full-text fallback now.
7. **Message to task** through the spec 02 task-from-source hook.
8. **Bots and AI agents as members** (hook): bot users that can be added to
   channels, receive events, and post through the API with their own token.

## 2. Non-goals (this version)

- Voice and video calls, screen sharing, huddles.
- Shared channels between workspaces, guests, external chat bridges.
- End-to-end encryption.
- Scheduled messages, reminders on messages, polls, workflows.
- Message retention policies and legal hold (soft delete and revisions are
  kept until the purge job; open question Q2).
- Rich link unfurling (previews of URLs); the `metadata` column leaves room.
- Custom emoji upload (reactions accept Unicode emoji and the shortcodes of
  a fixed built-in set).
- The search module itself (OpenSearch); only the contract and a fallback.
- An agent runtime; only the bot membership, delivery and posting hook.

## 3. User stories

| # | As | I want to | So that |
| --- | --- | --- | --- |
| U1 | member | browse and join public channels | I follow topics without being invited |
| U2 | member | create a private channel and invite three people | we discuss confidential work |
| U3 | member | send a DM to Ana, or a group DM to Ana, Ben and Chloé | quick conversations without a channel |
| U4 | member | reply in a thread and tick "also send to #ops" | the channel stays readable but important replies stay visible |
| U5 | member | edit a typo in my message, and others see "edited" and can view the previous versions | edits are transparent |
| U6 | member | delete my message | it shows "This message was deleted" for others, and thread replies stay |
| U7 | member | react with 👍 and see who reacted | lightweight acknowledgment |
| U8 | member | see which channels have unread messages and how many mentions I have | I triage fast |
| U9 | member | mark a message as unread | I come back to it later |
| U10 | member | see "Ana is typing..." and who is online | the conversation feels live |
| U11 | member | drop three files into the composer | I share documents and images |
| U12 | member | turn a message into a task with one shortcut | requests become tracked work (spec 02) |
| U13 | admin | add the "Deploy bot" to #ops; it posts deploy results and answers when mentioned | automation lives where people talk |
| U14 | member | mention `@design` (a group) | every member of the group is notified |
| U15 | member | search messages by words, in a channel or across the workspace, with "from:" and "in:" filters | I find past decisions |
| U16 | member | see a Threads view with the threads I follow and their unread replies | I do not miss answers |

## 4. Concepts and rules

- **Conversation kinds** (`channels.kind`): `public`, `private`, `dm`,
  `group_dm`. Public and private channels have a unique name per workspace
  (`^[a-z0-9][a-z0-9_-]{0,79}$`). DMs and group DMs have no name; their
  identity is `dm_key`, the sorted member ids joined with `,`, so opening a
  DM with the same people returns the existing conversation.
- **Membership** (`channel_members`) gives the implicit roles
  `channel_admin` / `channel_member` (spec 01, 7.3). Public channels are
  readable by workspace members with `channel:view` without joining
  (preview mode) and joinable with `channel:join`. Private channels, DMs and
  group DMs are private scopes (spec 01, 7.4): only members read them.
- **Group DM membership is fixed** at creation; adding people creates a new
  group DM (and the UI offers "Convert to private channel", which creates a
  private channel with the same members and links back: Q4).
- **Sequence**: every message (root, reply, system) gets a per-channel
  `seq` (BIGINT) allocated by `UPDATE channels SET last_seq = last_seq + 1
  ... RETURNING last_seq` in the send transaction. `seq` orders messages,
  drives read state, unread checks and gap detection after reconnects.
- **Timeline**: the channel timeline shows root messages
  (`thread_root_id IS NULL`) and replies with `also_sent_to_channel = true`.
  Replies live in the thread panel.
- **Threads**: one level (no replies to replies). A root message keeps
  `reply_count`, `last_reply_at` and a list of participants. People who
  posted in a thread, were mentioned in it, or started it follow it
  (`thread_followers`); others can follow or unfollow.
- **Edits**: author only; the previous body goes to `message_revisions`;
  `edited_at` set. Mentions are recomputed; only newly added mentions
  notify.
- **Deletes**: author, or `message:moderate`. Soft delete: `deleted_at`,
  `deleted_by`, body cleared from API responses (kept in the row until the
  purge job so moderators can audit within the purge window: Q2), reactions
  hidden, attachments marked deleted. A deleted root with replies stays as a
  tombstone; a deleted root without replies disappears from the timeline.
- **Posting policy**: `everyone` or `admins` (announcement channels;
  `channel_admin` and workspace admins can post, others can react and reply
  in threads if `allow_thread_replies`).
- **Default channels**: `is_default = true` channels are auto-joined by new
  workspace members (phase 1 member-added hook). A new workspace gets
  `#general` (default).
- **Limits**: message body 40,000 bytes; 20 attachments per message; 50
  distinct reactions per message; channel members unlimited, group DM 16;
  rate limit 10 messages per 10 s per user per channel
  (`RATE_LIMITED`), typing 1 event per 3 s.

## 5. Data model (Postgres DDL)

Migrations: `chat_core` (C1), `chat_attachments` (C7), `chat_search` (C8),
`chat_bots` (C11).

```sql
-- Chat core: conversations, members, messages, threads, reactions, pins.

-- Bots and AI agents are users too (ids 'bot_<uuid v7>'), so membership,
-- authorship, mentions and RBAC work the same for them.
CREATE TYPE user_kind AS ENUM ('human', 'bot');
ALTER TABLE users ADD COLUMN kind user_kind NOT NULL DEFAULT 'human';

CREATE TYPE channel_kind AS ENUM ('public', 'private', 'dm', 'group_dm');
CREATE TYPE channel_posting_policy AS ENUM ('everyone', 'admins');
CREATE TYPE channel_member_role AS ENUM ('admin', 'member');
CREATE TYPE channel_notify_level AS ENUM ('all', 'mentions', 'none');
CREATE TYPE message_kind AS ENUM ('user', 'system', 'bot');

CREATE TABLE channels (
    id                   UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id         UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    kind                 channel_kind NOT NULL,
    name                 TEXT CHECK (name ~ '^[a-z0-9][a-z0-9_-]{0,79}$'),
    topic                TEXT NOT NULL DEFAULT '' CHECK (char_length(topic) <= 250),
    description          TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 1000),
    team_id              UUID,
    -- Sorted member ids joined by ',' for dm / group_dm.
    dm_key               TEXT,
    posting_policy       channel_posting_policy NOT NULL DEFAULT 'everyone',
    allow_thread_replies BOOLEAN NOT NULL DEFAULT true,
    is_default           BOOLEAN NOT NULL DEFAULT false,
    last_seq             BIGINT NOT NULL DEFAULT 0,
    last_message_at      TIMESTAMPTZ,
    member_count         INTEGER NOT NULL DEFAULT 0,
    -- Set when a group DM was converted into a private channel.
    converted_from_id    UUID REFERENCES channels(id),
    created_by           TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    archived_at          TIMESTAMPTZ,
    archived_by          TEXT REFERENCES users(id) ON DELETE SET NULL,
    deleted_at           TIMESTAMPTZ,
    deleted_by           TEXT REFERENCES users(id) ON DELETE SET NULL,
    version              INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, team_id) REFERENCES groups (workspace_id, id),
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

CREATE TABLE channel_members (
    workspace_id   UUID NOT NULL,
    channel_id     UUID NOT NULL,
    user_id        TEXT NOT NULL,
    role           channel_member_role NOT NULL DEFAULT 'member',
    joined_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    added_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    -- Read state. Only goes backwards through markChannelUnread.
    last_read_seq  BIGINT NOT NULL DEFAULT 0,
    last_read_at   TIMESTAMPTZ,
    -- Unread mentions of this user (direct, group, channel_all, here) after last_read_seq.
    mention_count  INTEGER NOT NULL DEFAULT 0 CHECK (mention_count >= 0),
    notify_level   channel_notify_level NOT NULL DEFAULT 'all',
    muted_until    TIMESTAMPTZ,             -- 'infinity' = muted
    starred_at     TIMESTAMPTZ,
    -- DM / group DM closed from the sidebar; reopened by a new message.
    hidden_at      TIMESTAMPTZ,
    sidebar_order  TEXT,
    PRIMARY KEY (channel_id, user_id),
    FOREIGN KEY (workspace_id, channel_id) REFERENCES channels (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
-- Sidebar: every conversation of a user.
CREATE INDEX channel_members_user ON channel_members (workspace_id, user_id);

CREATE TABLE messages (
    id                   UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id         UUID NOT NULL,
    channel_id           UUID NOT NULL,
    seq                  BIGINT NOT NULL,
    thread_root_id       UUID REFERENCES messages(id),
    author_id            TEXT REFERENCES users(id) ON DELETE SET NULL,
    kind                 message_kind NOT NULL DEFAULT 'user',
    body                 TEXT NOT NULL DEFAULT '' CHECK (octet_length(body) <= 40000),
    -- System message data ({"event": "member_joined", "user_ids": [...]}) and bot blocks.
    metadata             JSONB NOT NULL DEFAULT '{}'::jsonb,
    client_message_id    UUID,
    also_sent_to_channel BOOLEAN NOT NULL DEFAULT false,
    -- Root-only counters.
    reply_count          INTEGER NOT NULL DEFAULT 0,
    last_reply_at        TIMESTAMPTZ,
    last_reply_seq       BIGINT,
    has_attachments      BOOLEAN NOT NULL DEFAULT false,
    pinned_at            TIMESTAMPTZ,
    pinned_by            TEXT REFERENCES users(id) ON DELETE SET NULL,
    edited_at            TIMESTAMPTZ,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at           TIMESTAMPTZ,
    deleted_by           TEXT REFERENCES users(id) ON DELETE SET NULL,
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

CREATE TABLE message_revisions (
    id         UUID PRIMARY KEY DEFAULT uuidv7(),
    message_id UUID NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    body       TEXT NOT NULL,           -- the body before this edit
    edited_by  TEXT REFERENCES users(id) ON DELETE SET NULL,
    edited_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX message_revisions_message ON message_revisions (message_id, edited_at);

CREATE TABLE message_reactions (
    message_id UUID NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- Unicode emoji or ':shortcode:' of the built-in set.
    emoji      TEXT NOT NULL CHECK (char_length(emoji) BETWEEN 1 AND 64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (message_id, user_id, emoji)
);
CREATE INDEX message_reactions_message ON message_reactions (message_id, emoji, created_at);

-- Who follows a thread, and how far they have read it.
CREATE TABLE thread_followers (
    workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    root_message_id UUID NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    user_id        TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- 'author' | 'replied' | 'mentioned' | 'manual'
    reason         TEXT NOT NULL,
    following      BOOLEAN NOT NULL DEFAULT true,
    last_read_seq  BIGINT NOT NULL DEFAULT 0,
    -- Copied from the root on every reply, so "threads with unread replies" is one index scan.
    last_reply_seq BIGINT NOT NULL DEFAULT 0,
    last_reply_at  TIMESTAMPTZ,
    PRIMARY KEY (root_message_id, user_id)
);
CREATE INDEX thread_followers_user ON thread_followers (workspace_id, user_id, last_reply_at DESC)
    WHERE following;

-- Persisted part of presence: manual status and custom status text.
CREATE TYPE presence_manual_status AS ENUM ('auto', 'away', 'dnd');
CREATE TABLE user_statuses (
    workspace_id  UUID NOT NULL,
    user_id       TEXT NOT NULL,
    manual_status presence_manual_status NOT NULL DEFAULT 'auto',
    dnd_until     TIMESTAMPTZ,
    status_emoji  TEXT CHECK (char_length(status_emoji) <= 64),
    status_text   TEXT CHECK (char_length(status_text) <= 100),
    status_expires_at TIMESTAMPTZ,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id),
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);
```

```sql
-- Attachments (storage abstraction, section 8).
CREATE TYPE attachment_status AS ENUM ('pending', 'ready', 'rejected', 'deleted');

CREATE TABLE attachments (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    uploader_id   TEXT REFERENCES users(id) ON DELETE SET NULL,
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
    FOREIGN KEY (workspace_id, attachment_id) REFERENCES attachments (workspace_id, id)
);
CREATE INDEX message_attachments_message ON message_attachments (message_id, position);
```

```sql
-- Search fallback until the search module exists (section 10).
ALTER TABLE messages ADD COLUMN search_tsv tsvector
    GENERATED ALWAYS AS (to_tsvector('simple', coalesce(body, ''))) STORED;
CREATE INDEX messages_search ON messages USING gin (search_tsv) WHERE deleted_at IS NULL;
```

```sql
-- Bots and AI agents (hook, section 12).
CREATE TYPE bot_kind AS ENUM ('webhook', 'agent');
CREATE TYPE bot_trigger AS ENUM ('mentions', 'all_messages');

CREATE TABLE bots (
    id            UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- The bot's user row: users.id = 'bot_<uuid>', users.kind = 'bot'.
    user_id       TEXT NOT NULL UNIQUE REFERENCES users(id) ON DELETE CASCADE,
    kind          bot_kind NOT NULL,
    name          TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    description   TEXT NOT NULL DEFAULT '' CHECK (char_length(description) <= 500),
    avatar_attachment_id UUID,
    -- webhook: HTTPS endpoint receiving events; agent: NULL (internal runtime).
    endpoint_url  TEXT CHECK (endpoint_url IS NULL OR endpoint_url ~ '^https://'),
    -- HMAC secret for webhook signatures, encrypted at rest (OpenBao transit
    -- or an app key); never returned after creation.
    signing_secret_ciphertext BYTEA,
    trigger       bot_trigger NOT NULL DEFAULT 'mentions',
    -- Runtime settings for agents (model, instructions, tools); opaque to chat.
    agent_config  JSONB NOT NULL DEFAULT '{}'::jsonb,
    disabled_at   TIMESTAMPTZ,
    created_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at    TIMESTAMPTZ,
    CHECK ((kind = 'webhook') = (endpoint_url IS NOT NULL))
);
CREATE INDEX bots_workspace ON bots (workspace_id) WHERE deleted_at IS NULL;

-- API tokens of bots (Authorization: Bot <token>). Stored as SHA-256.
CREATE TABLE bot_tokens (
    id           UUID PRIMARY KEY DEFAULT uuidv7(),
    bot_id       UUID NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    token_sha256 BYTEA NOT NULL UNIQUE,
    -- First 8 characters, shown in the UI to recognise a token.
    token_prefix TEXT NOT NULL,
    created_by   TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at TIMESTAMPTZ,
    revoked_at   TIMESTAMPTZ
);

-- Outbox of events to deliver to bots, with retries.
CREATE TABLE bot_deliveries (
    id             UUID PRIMARY KEY DEFAULT uuidv7(),
    bot_id         UUID NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    domain_event_id UUID NOT NULL,
    payload        JSONB NOT NULL,
    attempts       INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    delivered_at   TIMESTAMPTZ,
    failed_at      TIMESTAMPTZ,
    last_error     TEXT,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (bot_id, domain_event_id)
);
CREATE INDEX bot_deliveries_due ON bot_deliveries (next_attempt_at)
    WHERE delivered_at IS NULL AND failed_at IS NULL;
```

`entity_mentions` (spec 02 T1) stores message mentions with
`source_kind = 'chat_message'`, `container_kind = 'channel'`.
`notifications` (spec 02 T9) gets the chat kinds `chat.mentioned`,
`chat.dm`, `chat.thread_reply`.

## 6. Permissions

Declared in `services/api/src/chat/permissions.rs` (spec 01, 5.2):
`channel:create_public`, `channel:create_private`, `channel:view`,
`channel:join`, `channel:post`, `channel:mention_all`, `channel:invite`,
`channel:manage`, `channel:manage_any`, `message:pin`, `message:moderate`,
`dm:create`, `attachment:upload`, `bot:manage`.

Scope resolver: resource `channel` (chain: team if `team_id`, workspace;
private when kind is `private`, `dm` or `group_dm`). Membership provider:
`channel_members` (`admin` -> `channel_admin`, `member` ->
`channel_member`). Messages, reactions and attachments are checked on their
channel.

| Operation | Permission (scope) | Additional rule |
| --- | --- | --- |
| List channels in browser | `channel:view` (workspace) | public channels, plus private ones the viewer is a member of; `channel:manage_any` also lists private channels by name and member count (no content) |
| Read messages | `channel:view` (channel) | private kinds: membership only (privacy rule) |
| Join public channel | `channel:join` (channel) | |
| Leave | member | last member of a private channel may leave (channel becomes empty, still archivable by `channel:manage_any`); DMs cannot be left, only hidden |
| Create channel | `channel:create_public` / `channel:create_private` (workspace or team) | creator becomes `admin` member |
| Open DM / group DM | `dm:create` (workspace) | every participant must be a workspace member (`INVALID_PARTICIPANT`) |
| Invite to channel | `channel:invite` (channel) | private: inviter must be a member |
| Remove someone | `channel:manage` (channel) | not in DMs |
| Rename, topic, policy, archive | `channel:manage` (channel) or `channel:manage_any` (workspace, archive/members only) | `#general` default channel cannot be archived (`DEFAULT_CHANNEL`) |
| Post | `channel:post` (channel) | `posting_policy = admins`: also `channel:manage` for root messages; archived: `ARCHIVED` |
| `<!channel>` / `<!here>` | `channel:mention_all` (channel) | always allowed in DMs and group DMs |
| Edit message | author only | bots: their own messages |
| Delete message | author, or `message:moderate` (channel) | |
| See revisions | author, or `message:moderate` (channel) | Q3 |
| React | `channel:post` (channel) | allowed in announcement channels |
| Pin | `message:pin` (channel) | |
| Upload | `attachment:upload` (workspace) | attaching to a message: `channel:post` |
| Download | `channel:view` on the message's channel | uploader can download before attaching |
| Manage bots | `bot:manage` (workspace) | adding a bot to a channel: `channel:invite` |

## 7. GraphQL schema additions

```graphql
enum ChannelKind { PUBLIC PRIVATE DM GROUP_DM }
enum ChannelPostingPolicy { EVERYONE ADMINS }
enum ChannelMemberRole { ADMIN MEMBER }
enum ChannelNotifyLevel { ALL MENTIONS NONE }
enum MessageKind { USER SYSTEM BOT }
enum PresenceStatus { ONLINE AWAY DND OFFLINE }
enum ManualStatus { AUTO AWAY DND }
enum AttachmentStatus { PENDING READY REJECTED DELETED }

type Channel {
  id: ID!
  kind: ChannelKind!
  "Channel name without '#'; for DMs the other participants' names, computed for the viewer."
  name: String!
  topic: String!
  description: String!
  team: Group
  postingPolicy: ChannelPostingPolicy!
  allowThreadReplies: Boolean!
  isDefault: Boolean!
  isArchived: Boolean!
  memberCount: Int!
  "For DMs and group DMs: the participants other than the viewer."
  participants: [User!]!
  members(first: Int, after: String, search: String): ChannelMemberConnection!
  "Null when the viewer is not a member (preview of a public channel)."
  membership: ChannelMembership
  lastMessageAt: DateTime
  lastSeq: Int!                    # BIGINT exposed as Int (fits 2^53 safely for chat volumes; see Q6)
  pinnedMessages: [Message!]!
  viewerPermissions: [String!]!
  createdAt: DateTime!
  version: Int!
}

type ChannelMembership {
  role: ChannelMemberRole!
  joinedAt: DateTime!
  lastReadSeq: Int!
  hasUnread: Boolean!
  "Unread messages not written by the viewer, capped at 100 (100 means 99+)."
  unreadCount: Int!
  mentionCount: Int!
  notifyLevel: ChannelNotifyLevel!
  mutedUntil: DateTime
  isStarred: Boolean!
  isHidden: Boolean!
}

type ChannelMember { user: User!  role: ChannelMemberRole!  joinedAt: DateTime! }

type Message {
  id: ID!
  channel: Channel!
  seq: Int!
  kind: MessageKind!
  author: User
  "Markdown with tokens; empty when deleted."
  body: String!
  metadata: JSON!
  isDeleted: Boolean!
  editedAt: DateTime
  revisions: [MessageRevision!]!   # author or message:moderate; [] otherwise
  threadRoot: Message
  alsoSentToChannel: Boolean!
  replyCount: Int!
  lastReplyAt: DateTime
  "Up to 5 most recent repliers, for the thread summary under a root."
  replyParticipants: [User!]!
  thread: ThreadState              # viewer's follow/read state, roots only
  reactions: [ReactionGroup!]!     # type from spec 02
  attachments: [Attachment!]!
  pinnedAt: DateTime
  pinnedBy: User
  "Tasks created from this message (spec 02 task_sources)."
  linkedTasks: [Task!]!
  clientMessageId: ID
  createdAt: DateTime!
  url: String!
}

type MessageRevision { body: String!  editedBy: User  editedAt: DateTime! }
type ThreadState { following: Boolean!  lastReadSeq: Int!  unreadReplies: Int! }

type Attachment {
  id: ID!
  filename: String!
  contentType: String!
  sizeBytes: Int
  width: Int
  height: Int
  status: AttachmentStatus!
  "Presigned download URL valid 5 minutes; null unless READY and readable."
  url: String
  "Inline preview URL for images (same rules)."
  previewUrl: String
  uploader: User
  createdAt: DateTime!
}

type UploadTicket {
  attachment: Attachment!
  "HTTP method and URL for the upload (PUT), and headers the client must send."
  method: String!
  uploadUrl: String!
  headers: [HttpHeader!]!
  expiresAt: DateTime!
}
type HttpHeader { name: String!  value: String! }

type Presence {
  user: User!
  status: PresenceStatus!
  manualStatus: ManualStatus!
  dndUntil: DateTime
  statusEmoji: String
  statusText: String
  lastActiveAt: DateTime
}

type ThreadSummary { root: Message!  channel: Channel!  unreadReplies: Int!  lastReplyAt: DateTime!  replies(last: Int = 3): [Message!]! }

type MessageSearchHit { message: Message!  "Body excerpt with <mark> around matches, HTML-escaped otherwise." highlight: String! }

type ChatSidebar {
  starred: [Channel!]!
  channels: [Channel!]!            # public and private the viewer is a member of
  directMessages: [Channel!]!      # dm and group_dm not hidden, most recent first
  unreadThreads: Int!
}

input CreateChannelInput {
  workspaceId: ID!
  kind: ChannelKind!               # PUBLIC or PRIVATE
  name: String!
  topic: String
  description: String
  teamId: ID
  memberIds: [ID!]
  postingPolicy: ChannelPostingPolicy = EVERYONE
}
input UpdateChannelInput {
  channelId: ID!
  expectedVersion: Int
  name: String
  topic: String
  description: String
  postingPolicy: ChannelPostingPolicy
  allowThreadReplies: Boolean
  isDefault: Boolean
  "PUBLIC -> PRIVATE only (Q5 for the reverse)."
  kind: ChannelKind
}
input SendMessageInput {
  channelId: ID!
  body: String!
  threadRootId: ID
  alsoSendToChannel: Boolean = false
  attachmentIds: [ID!]
  "Required: client-generated UUID for optimistic UI and idempotent retries."
  clientMessageId: ID!
}
input MessageHistoryInput {
  channelId: ID!
  "Return messages around this seq (jump to a message / first unread)."
  aroundSeq: Int
  "Gap fill after reconnect: messages with seq > afterSeq, ascending."
  afterSeq: Int
}
input MessageSearchInput {
  workspaceId: ID!
  query: String!
  channelIds: [ID!]
  authorIds: [ID!]
  from: DateTime
  to: DateTime
  hasAttachments: Boolean
  inThreads: Boolean
}
input CreateUploadInput { workspaceId: ID!  filename: String!  contentType: String!  sizeBytes: Int! }
input CreateBotInput {
  workspaceId: ID!
  kind: String!                    # "webhook" | "agent"
  name: String!
  description: String
  endpointUrl: String
  trigger: String = "mentions"     # "mentions" | "all_messages"
  agentConfig: JSON
}

extend type Query {
  chatSidebar(workspaceId: ID!): ChatSidebar!                                   # member
  channels(workspaceId: ID!, search: String, includeArchived: Boolean = false,
           first: Int, after: String): ChannelConnection!                       # browse (section 6)
  channel(id: ID!): Channel                                                     # channel:view
  channelByName(workspaceId: ID!, name: String!): Channel
  "Timeline (roots + also-sent replies). Default: newest page; `before`/`last` to go back."
  messages(input: MessageHistoryInput!, first: Int, after: String, last: Int, before: String): MessageConnection!
  message(id: ID!): Message                                                     # channel:view
  threadReplies(rootId: ID!, first: Int, after: String, last: Int, before: String): MessageConnection!
  threads(workspaceId: ID!, unreadOnly: Boolean = false, first: Int, after: String): ThreadSummaryConnection!
  searchMessages(input: MessageSearchInput!, first: Int, after: String): MessageSearchHitConnection!
  presence(workspaceId: ID!, userIds: [ID!]!): [Presence!]!                     # max 500 ids
  reactionUsers(messageId: ID!, emoji: String!, first: Int, after: String): UserConnection!
  bots(workspaceId: ID!): [Bot!]!                                               # bot:manage
}

extend type Mutation {
  createChannel(input: CreateChannelInput!): Channel!
  updateChannel(input: UpdateChannelInput!): Channel!
  archiveChannel(channelId: ID!): Channel!
  unarchiveChannel(channelId: ID!): Channel!
  deleteChannel(channelId: ID!): ID!                                            # channel:manage, empty or archived only
  joinChannel(channelId: ID!): Channel!
  leaveChannel(channelId: ID!): ID!
  addChannelMembers(channelId: ID!, userIds: [ID!]!): Channel!                  # max 500 per call
  removeChannelMember(channelId: ID!, userId: ID!): Channel!
  setChannelMemberRole(channelId: ID!, userId: ID!, role: ChannelMemberRole!): ChannelMember!
  "Opens (or returns) the DM / group DM with exactly these users plus the viewer."
  openDirectMessage(workspaceId: ID!, userIds: [ID!]!): Channel!
  convertGroupDmToChannel(channelId: ID!, name: String!): Channel!
  setChannelPreferences(channelId: ID!, notifyLevel: ChannelNotifyLevel, mutedUntil: DateTime,
                        clearMute: Boolean, starred: Boolean, hidden: Boolean): ChannelMembership!

  sendMessage(input: SendMessageInput!): Message!
  editMessage(messageId: ID!, body: String!): Message!
  deleteMessage(messageId: ID!): ID!
  toggleReaction(messageId: ID!, emoji: String!): Message!
  pinMessage(messageId: ID!, pinned: Boolean!): Message!
  followThread(rootId: ID!, following: Boolean!): ThreadState!

  "Monotonic: ignored if seq <= current lastReadSeq."
  markChannelRead(channelId: ID!, seq: Int!): ChannelMembership!
  "Sets lastReadSeq to seq - 1 and recomputes mentionCount."
  markChannelUnread(channelId: ID!, seq: Int!): ChannelMembership!
  markAllChannelsRead(workspaceId: ID!): Int!
  markThreadRead(rootId: ID!, seq: Int!): ThreadState!

  "Ephemeral: not stored. Rate limited to 1 per 3 s per channel."
  setTyping(channelId: ID!, threadRootId: ID): Boolean!
  setManualStatus(workspaceId: ID!, status: ManualStatus!, dndUntil: DateTime): Presence!
  setCustomStatus(workspaceId: ID!, emoji: String, text: String, expiresAt: DateTime): Presence!

  createUpload(input: CreateUploadInput!): UploadTicket!
  completeUpload(attachmentId: ID!): Attachment!
  deleteAttachment(attachmentId: ID!): ID!                                      # uploader, unattached only

  createBot(input: CreateBotInput!): BotWithSecret!
  updateBot(botId: ID!, name: String, description: String, endpointUrl: String, trigger: String,
            agentConfig: JSON, disabled: Boolean): Bot!
  deleteBot(botId: ID!): ID!
  createBotToken(botId: ID!): BotTokenWithSecret!
  revokeBotToken(tokenId: ID!): ID!
}

type Bot { id: ID!  user: User!  kind: String!  name: String!  description: String!  endpointUrl: String  trigger: String!  disabled: Boolean!  tokens: [BotToken!]!  createdAt: DateTime! }
type BotToken { id: ID!  prefix: String!  createdAt: DateTime!  lastUsedAt: DateTime  revokedAt: DateTime }
"Secrets are returned once, at creation."
type BotWithSecret { bot: Bot!  signingSecret: String }
type BotTokenWithSecret { token: BotToken!  secret: String! }

enum ChannelEventType {
  MESSAGE_CREATED MESSAGE_UPDATED MESSAGE_DELETED
  REACTION_CHANGED THREAD_UPDATED MESSAGE_PINNED
  MEMBER_JOINED MEMBER_LEFT CHANNEL_UPDATED CHANNEL_ARCHIVED ACCESS_REVOKED
}
type ChannelEvent {
  type: ChannelEventType!
  channelId: ID!
  "Channel seq after the change (for gap detection); 0 for events that do not allocate one."
  seq: Int!
  message: Message
  "For THREAD_UPDATED: the root with new replyCount / lastReplyAt."
  threadRoot: Message
  userIds: [ID!]!
  actor: User
  occurredAt: DateTime!
}

enum InboxEventType { UNREAD_CHANGED CHANNEL_ADDED CHANNEL_REMOVED CHANNEL_UPDATED THREAD_UNREAD_CHANGED }
type ChatInboxEvent {
  type: InboxEventType!
  channelId: ID!
  channel: Channel
  lastSeq: Int!
  lastMessageAt: DateTime
  membership: ChannelMembership
  threadRootId: ID
  unreadThreads: Int
  occurredAt: DateTime!
}

type TypingEvent { channelId: ID!  threadRootId: ID  user: User!  "Hide after this moment unless refreshed." expiresAt: DateTime! }
type PresenceEvent { presence: Presence! }

extend type Subscription {
  "Everything visible in an open conversation (timeline, threads, reactions)."
  channelEvents(channelId: ID!): ChannelEvent!                                  # channel:view
  "Per-user counters and sidebar changes across all the viewer's conversations."
  chatInboxEvents(workspaceId: ID!): ChatInboxEvent!                            # member
  typing(channelId: ID!): TypingEvent!                                          # channel:view
  "Presence changes for the listed users (max 500); the client re-subscribes when the list changes."
  presence(workspaceId: ID!, userIds: [ID!]!): PresenceEvent!                   # member
}
```

`MentionContainer` and `NotificationSubject` unions from spec 02 gain
`Channel` and `Message`.

### 7.1 Error codes

| Code | When |
| --- | --- |
| `CHANNEL_NAME_TAKEN` | name used by a live channel |
| `INVALID_CHANNEL_NAME` | name does not match the pattern (the UI lowercases and replaces spaces with `-`) |
| `INVALID_PARTICIPANT` | DM participant not a workspace member, or a disabled bot |
| `GROUP_DM_TOO_LARGE` | more than 16 participants |
| `DM_IMMUTABLE` | adding or removing members, renaming, or archiving a DM / group DM |
| `NOT_A_MEMBER` | posting, reacting or marking read in a channel the viewer has not joined (public channel preview) |
| `ALREADY_MEMBER` (Conflict) | joining twice is not an error (idempotent); used only for `setChannelMemberRole` on non-members |
| `POSTING_RESTRICTED` | announcement channel, root message by a non-admin |
| `THREADS_DISABLED` | reply when `allowThreadReplies = false` |
| `INVALID_THREAD_ROOT` | root in another channel, is itself a reply, or is deleted without replies |
| `MESSAGE_TOO_LONG` | body over 40,000 bytes |
| `EMPTY_MESSAGE` | blank body and no attachment |
| `NOT_AUTHOR` | editing someone else's message |
| `MESSAGE_DELETED` | editing, reacting to or pinning a deleted message |
| `MENTION_ALL_FORBIDDEN` | `<!channel>` / `<!here>` without `channel:mention_all` (the message is refused, not stripped) |
| `TOO_MANY_REACTIONS` | over 50 distinct emoji on a message |
| `INVALID_EMOJI` | not a Unicode emoji sequence or a known shortcode |
| `ATTACHMENT_NOT_READY`, `ATTACHMENT_IN_USE`, `ATTACHMENT_NOT_OWNED` | attachment rules |
| `TOO_MANY_ATTACHMENTS` | over 20 |
| `UPLOAD_TOO_LARGE` | `sizeBytes` over `ATTACHMENT_MAX_BYTES` (default 100 MB) |
| `CONTENT_TYPE_BLOCKED` | content type in the blocklist (executables by default) |
| `UPLOAD_MISMATCH` | the stored object's size differs from the declared size, or is missing |
| `STORAGE_NOT_CONFIGURED` (Unavailable) | no storage backend configured |
| `DEFAULT_CHANNEL` | archiving or making private the default channel |
| `ARCHIVED` | writing into an archived channel |
| `RATE_LIMITED` | send or typing rate limits |
| `SEARCH_QUERY_INVALID` | empty or over 500 characters |

## 8. Attachments: storage abstraction

```rust
// services/api/src/storage/mod.rs

/// Where uploaded files live. One implementation per backend.
pub trait ObjectStore: Send + Sync {
    /// URL + headers for a direct client upload with an exact size and type.
    fn presign_put<'a>(&'a self, key: &'a str, content_type: &'a str, size_bytes: u64, ttl: Duration)
        -> BoxFuture<'a, Result<PresignedRequest, AppError>>;
    /// Short-lived download URL. `inline = false` forces Content-Disposition: attachment.
    fn presign_get<'a>(&'a self, key: &'a str, filename: &'a str, inline: bool, ttl: Duration)
        -> BoxFuture<'a, Result<String, AppError>>;
    /// Size and checksum of a stored object, None if missing.
    fn head<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<ObjectMeta>, AppError>>;
    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), AppError>>;
}

/// Optional content check after upload (virus scan, image dimensions).
pub trait AttachmentInspector: Send + Sync {
    fn inspect<'a>(&'a self, store: &'a dyn ObjectStore, attachment: &'a AttachmentRow)
        -> BoxFuture<'a, Result<Inspection, AppError>>;   // Ready{width,height} | Rejected{reason}
}
```

Implementations (task C7):

- `S3ObjectStore`: any S3-compatible endpoint (AWS, LocalStack from the
  compose `aws` profile, MinIO). Settings: `STORAGE_BACKEND=s3`,
  `STORAGE_BUCKET`, `STORAGE_REGION`, `STORAGE_ENDPOINT` (optional, for
  LocalStack), credentials from the standard AWS environment. Presigned PUT
  with `Content-Type` and `Content-Length` signed.
- `LocalFsObjectStore` for development and tests: `STORAGE_BACKEND=local`,
  `STORAGE_LOCAL_DIR` (default `./var/storage`). The API serves
  `PUT /storage/upload/{token}` and `GET /storage/file/{token}`, where the
  token is an HMAC-signed (key `STORAGE_SIGNING_KEY`), expiring description
  of the key, size and type. Paths are built only from the key, never from
  user input.
- Unset `STORAGE_BACKEND`: every upload mutation answers
  `STORAGE_NOT_CONFIGURED`; chat still works without files.

Flow: `createUpload` (checks `attachment:upload`, size limit, content type
blocklist, quota hook) inserts a `pending` row and returns the ticket
(15-minute TTL). The client PUTs the bytes, then calls `completeUpload`:
`head` verifies size (`UPLOAD_MISMATCH`), the inspector runs (images:
dimensions via the `image` crate reading the header only), status becomes
`ready`. `sendMessage` attaches only `ready` attachments uploaded by the
author and not attached elsewhere. A cleanup job deletes `pending` rows and
objects older than 24 h and objects of `deleted` attachments.
`Attachment.url` re-checks `channel:view` on every resolution (URLs are
short-lived; never cached in the HTTP response for more than their TTL).
SVG and HTML are always served with `Content-Disposition: attachment`.

## 9. Read state, unread counts, typing, presence

Read state:

- `hasUnread = channels.last_seq > membership.last_read_seq`, ignoring the
  viewer's own messages: when the viewer sends, their `last_read_seq` moves
  to the new seq in the same transaction.
- `unreadCount`: `SELECT count(*) FROM (SELECT 1 FROM messages WHERE
  channel_id = $1 AND seq > $2 AND (thread_root_id IS NULL OR
  also_sent_to_channel) AND author_id IS DISTINCT FROM $3 AND deleted_at IS
  NULL LIMIT 100) t` using `messages_timeline`; computed lazily in the
  field resolver with a dataloader, only for DMs and channels shown with a
  number.
- `mentionCount` is a counter: on send, `UPDATE channel_members SET
  mention_count = mention_count + 1 WHERE channel_id = $1 AND user_id =
  ANY($mentioned) AND user_id <> $author AND last_read_seq < $seq`, where
  `$mentioned` is the expansion of direct mentions, group mentions (members
  of the group who are channel members), `<!channel>` (all members) and
  `<!here>` (members whose presence is online at send time). DMs count every
  message from the other person as a mention.
- `markChannelRead(seq)`: `last_read_seq = GREATEST(last_read_seq, seq)`;
  if the new value equals `channels.last_seq`, `mention_count = 0`, else
  recompute from `entity_mentions` joined to `messages` with `seq >
  last_read_seq` (bounded by the unread range). The client calls it when
  the newest message is visible and the window has focus, debounced 500 ms.
- `markChannelUnread(seq)`: the only backwards move; recompute
  `mention_count` the same way.
- Every change emits `UNREAD_CHANGED` on `user:{ws}:{user}` so all the
  user's devices stay in sync.
- Threads: replies update `thread_followers.last_reply_seq` for every
  follower; `unreadReplies = count(replies with seq > last_read_seq, not by
  the viewer)`; the sidebar "Threads" badge is the number of followed
  threads with `last_reply_seq > last_read_seq`.

Typing:

- `setTyping` publishes `{user_id, thread_root_id, expires_at = now + 6 s}`
  to `typing:{channel_id}` (Redis pub/sub, not stored, not in the outbox).
  Clients call it at most every 3 s while the composer changes, and the
  sender's next message implicitly ends it (clients drop the indicator on
  `MESSAGE_CREATED` from that user). Without Redis: in-process broadcast
  (single instance only).

Presence:

- Connection-driven: each authenticated GraphQL WebSocket counts as a
  session. The server keeps `presence:{ws}:{user}` (Redis hash of session
  id -> last heartbeat, expiring 60 s) refreshed by the graphql-ws keepalive
  every 25 s. `ONLINE` when a session is active and the client reported user
  activity in the last 10 minutes (`setActivity` is folded into keepalive
  payloads; the app sends `active: true/false` from focus and input
  events), `AWAY` when sessions exist but idle, `OFFLINE` when none.
- Manual status from `user_statuses` overrides: `AWAY` always away; `DND`
  until `dnd_until` (notifications are still stored but not pushed as
  toasts or sounds).
- Changes publish to `presence:{ws}`; the `presence` subscription filters by
  the requested user ids. Presence is visible to every workspace member.

## 10. Search hooks

- Indexing contract (`services/api/src/chat/search.rs`, consumed by the
  later search module from domain events):

```json
{
  "id": "message uuid",
  "kind": "chat_message",
  "workspace_id": "uuid",
  "channel_id": "uuid",
  "channel_kind": "public | private | dm | group_dm",
  "thread_root_id": "uuid | null",
  "author_id": "text",
  "body_text": "Markdown rendered to plain text, tokens replaced by current labels",
  "mentioned_user_ids": ["..."],
  "has_attachments": true,
  "attachment_names": ["report.pdf"],
  "created_at": "RFC 3339",
  "edited_at": "RFC 3339 | null",
  "acl": { "scope": "channel", "channel_id": "uuid", "public": true }
}
```

- Events that (re)index: `chat.message.created`, `chat.message.edited`,
  `chat.message.deleted` (delete from index), `chat.channel.updated` (kind
  change updates `acl.public` for all its messages), `chat.channel.deleted`.
- Query-time permission filter: the searcher passes the viewer's member
  channel ids plus "public = true" to the index (never trusts stored ACL
  alone for private channels: member list is read at query time).
- `trait MessageSearch` with `search(viewer, input, page) ->
  Vec<(message_id, highlight)>`. C8 ships `PgMessageSearch` (the
  `search_tsv` column, `websearch_to_tsquery('simple', $q)`, `ts_headline`
  for highlights, filtered by `channel_id = ANY(visible channel ids)`); the
  search module later replaces the implementation behind the same trait.
- Query syntax handled by the client and translated to `MessageSearchInput`:
  `from:@ana`, `in:#ops`, `has:file`, `before:2026-12-01`,
  `after:2026-11-01`, quotes for phrases.

## 11. Message to task

Chat implements spec 02's `TaskSourceProvider` with `kind =
"chat_message"`:

- `load`: requires `channel:view` on the message's channel (else
  `SOURCE_NOT_FOUND`); draft title = first line of the plain-text body (max
  120 characters, ellipsis); description = the body as a Markdown quote,
  then "From <message:UUID> by <@user:ID> in <#channel:UUID>"; suggested
  assignees = users mentioned in the message (not the author); attachments
  listed as links (they stay owned by the message; not copied); snapshot =
  `{author_id, channel_id, thread_root_id, seq, created_at, excerpt}`.
- `after_created`: if `options.postReplyInThread` is `true`
  (`CreateTaskFromSourceInput.options`, spec 02 section 8), post a system
  reply in the message's thread: "Created <task:UUID>" (kind `system`).
- `Message.linkedTasks` reads `task_sources` by `(workspace_id,
  'chat_message', message id)`; tasks the viewer cannot see are omitted.
- UI: message action "Create task" (`T` on a focused message, and in the
  message menu) opens the spec 02 create composer prefilled from
  `prepareTaskFromSource`, with the project defaulting to the channel's
  team's most recent project the viewer used.

## 12. Bots and AI agents (hook)

- A bot is a `users` row (`kind = 'bot'`, id `bot_<uuid>`) plus a `bots`
  row. It is added to the workspace as a `workspace_members` row with role
  `member` (so RBAC, mentions and membership work unchanged) and can receive
  extra role assignments (spec 01). Bots cannot hold positions, own
  workspaces, or be workspace admins.
- Membership: bots join channels only by invitation (`addChannelMembers`).
  They appear in member lists with a "Bot" badge.
- **Delivery**: a consumer of domain events creates `bot_deliveries` rows
  for every bot member of the channel when `trigger = 'all_messages'`, or
  when the bot is mentioned (direct mention or DM to the bot) for
  `trigger = 'mentions'`. Events delivered: `chat.message.created`,
  `chat.message.edited`, `chat.reaction.changed` (all_messages only),
  `chat.channel.member_joined` (bot added).
- Webhook bots: a worker POSTs the payload (event type, message as in the
  search contract plus raw Markdown body, channel, thread root, author) to
  `endpoint_url` with headers `X-Lokkstep-Event`, `X-Lokkstep-Delivery`
  (delivery id), `X-Lokkstep-Timestamp` and `X-Lokkstep-Signature`
  (`sha256=` HMAC of `timestamp.body`); 10 s timeout; retries with
  exponential backoff (1 min, 5 min, 30 min, 2 h, 6 h), then `failed_at`
  and the bot shows "Delivery failing" in settings.
- Agent bots: the same deliveries are handed to an `AgentRuntime` trait
  (`fn handle(delivery) -> BoxFuture<Result<()>>`), no implementation in
  this spec; the default implementation logs and drops.
- **Posting**: bots call the same GraphQL API with `Authorization: Bot
  <token>`. The auth module gains a second credential type: the token is
  hashed (SHA-256) and looked up in `bot_tokens` (cached 60 s), producing a
  `Viewer` with the bot's user id and `kind = Bot`. Messages by bots get
  `kind = 'bot'`. Bots are rate limited like users (separate bucket per
  bot, 30 messages per 10 s per channel).
- Bots can post richer content through `metadata.blocks` (array of
  `{type: "section" | "context" | "divider", text}`) rendered by the app;
  interactive buttons are out of scope.

## 13. Real-time events

Domain events (outbox; topics in brackets):

| Event | Topic | Notes |
| --- | --- | --- |
| `chat.channel.created`, `chat.channel.updated`, `chat.channel.archived`, `chat.channel.unarchived`, `chat.channel.deleted` | `channel:{id}`, `ws:{ws}` (public only), members' `user:` topics | |
| `chat.channel.member_joined`, `chat.channel.member_left`, `chat.channel.member_role_changed` | `channel:{id}`, the member's `user:` topic | also a `system` message for joins and leaves in channels (not DMs), batched: "Ana and 3 others joined" within 5 minutes |
| `chat.message.created` | `channel:{id}`; members' `user:` topics as `UNREAD_CHANGED` | payload: message id, seq, thread root, author, mentioned user ids |
| `chat.message.edited`, `chat.message.deleted` | `channel:{id}` | |
| `chat.thread.replied` | `channel:{id}` (THREAD_UPDATED), followers' `user:` topics | |
| `chat.reaction.changed` | `channel:{id}` | payload: message id, emoji, user id, added/removed |
| `chat.message.pinned`, `chat.message.unpinned` | `channel:{id}` | |
| `chat.read_state.changed` | the user's `user:` topic only | not in `domain_events` (high volume): published directly to Redis after commit |

Notifications (spec 02 T9 consumer, rules added by C9):

| Kind | Recipients | Respecting |
| --- | --- | --- |
| `chat.mentioned` | mentioned users (direct, group, `<!channel>`, `<!here>`) who are channel members, except the author | channel `notify_level` (`none` mutes everything, `mentions` keeps it), `muted_until`, DND (stored, no push) |
| `chat.dm` | other participants of a DM / group DM | grouped by `group_key = "channel:{id}"` |
| `chat.thread_reply` | thread followers except the author | grouped by `group_key = "thread:{root_id}"` |

Messages in channels with `notify_level = 'all'` do not create inbox rows
(the unread state is enough); they can trigger desktop notifications on the
client from `chatInboxEvents`.

## 14. UI

### 14.1 Routes and layout

| Route | Screen |
| --- | --- |
| `/w/:ws/chat` | Redirects to the last opened conversation, or `#general` |
| `/w/:ws/chat/:channelId` | Conversation |
| `/w/:ws/chat/:channelId/t/:rootId` | Conversation with thread panel open |
| `/w/:ws/chat/:channelId/m/:messageId` | Conversation scrolled to a message (permalink) |
| `/w/:ws/chat/threads` | Threads view |
| `/w/:ws/chat/browse` | Channel browser |
| `/w/:ws/settings/bots` | Bots and tokens (admins) |

Sidebar chat section: Threads (badge), Starred, Channels, Direct messages.
Unread conversations in bold, mention badge with count, muted ones dimmed,
presence dot on DM avatars, typing hint ("...") next to a DM name. Sections
collapsible; right-click / menu: mark read, mute, star, leave / hide.

### 14.2 Conversation

- Header: name, topic (click to edit if allowed), member avatars + count
  (opens member panel), pinned messages, search in channel, "..." (settings,
  notification level, leave, archive).
- Timeline: virtualized, newest at the bottom, day separators, a "New
  messages" line at the first unread, messages from the same author within
  5 minutes grouped, "Jump to unread" and "Jump to present" pills. Loads
  older pages on scroll up (`last`/`before`), fills gaps on reconnect with
  `afterSeq`.
- Message: avatar, name, time (hover: full date), body (Markdown, tokens as
  chips: people with hover card and presence, tasks with status and
  identifier, channels), "(edited)" link opening revisions when allowed,
  attachments (images as thumbnails with lightbox, files as cards with size
  and download), reactions bar, thread summary ("5 replies, last 2 h ago"
  with avatars), linked tasks chips, system messages in muted style, bot
  badge.
- Hover toolbar: quick reactions (3 recent), add reaction, reply in thread,
  create task, more (edit, delete, copy link, pin, mark unread, follow
  thread).
- Public channel preview for non-members: read-only with a "Join" bar
  instead of the composer.

### 14.3 Composer

Shared Markdown editor from spec 02 T13: `@` people / groups / bots (with
presence), `#` channels, task identifiers auto-linked, `:` emoji
autocomplete, `/` for slash commands (`/task`, `/status`, `/mute`, `/leave`,
`/invite @x`); paste or drop files (upload progress per file, send disabled
until ready); draft saved per conversation in local storage; "Also send to
#channel" checkbox in the thread composer; mention of `<!channel>` in a
channel over 50 members asks for confirmation.

### 14.4 Thread panel and Threads view

Right panel with the root, replies, and its own composer. Threads view:
followed threads with unread first, each showing the root and the last 3
replies, inline reply.

### 14.5 Keyboard shortcuts

| Keys | Action |
| --- | --- |
| `Enter` / `Shift+Enter` | Send / new line (setting can swap to `Mod+Enter` to send) |
| `Up` in an empty composer | Edit your last message |
| `Mod+Up` in an empty composer | Focus the last message (message navigation mode) |
| `Up` / `Down` (message mode) | Previous / next message |
| `R` (message mode) | Add reaction |
| `T` (message mode) | Create task from message |
| `Shift+T` or `Enter` (message mode) | Reply in thread |
| `E` (message mode, own) | Edit |
| `Backspace` / `Delete` (message mode) | Delete (confirm) |
| `U` (message mode) | Mark unread from here |
| `P` (message mode) | Pin / unpin |
| `L` (message mode) | Copy link |
| `Esc` | Leave message mode / close thread / mark conversation read |
| `Shift+Esc` | Mark all conversations read |
| `Alt+Up` / `Alt+Down` | Previous / next conversation in the sidebar |
| `Alt+Shift+Up` / `Alt+Shift+Down` | Previous / next unread conversation |
| `Mod+K` | Command palette: jump to conversation (fuzzy over channels and people), with palette entries "New channel", "New message to...", "Browse channels", "Search messages", "Set status...", "Mute conversation" |
| `Mod+Shift+K` | New DM / group DM picker |
| `Mod+F` (in a conversation) | Search in this conversation |
| `G` then `C` / `T` | Go to chat / threads |

### 14.6 Other screens

Channel browser (search, joined filter, member counts, join buttons),
create channel dialog (name with live normalisation and availability check,
public/private, team, members), member panel (search, roles, remove, add),
channel settings, search results page (filters as chips, results grouped by
conversation, click jumps to the message), bot settings (create, token
shown once, delivery status), status picker (manual status, DND for 30 min /
1 h / until tomorrow, custom emoji and text with expiry).

## 15. Edge cases

1. Two messages sent at the same moment in one channel: the row lock on
   `channels` serialises `seq` allocation; each send holds it only for the
   short insert transaction. Channels with sustained high write rates are a
   later concern (Q6).
2. Client retries `sendMessage` after a timeout: the unique
   `(channel_id, author_id, client_message_id)` returns the original message
   (no duplicate, no second notification).
3. Event arrives over the socket before the mutation response: the client
   reconciles by `clientMessageId` (optimistic row replaced in place).
4. Reconnect after 10 minutes offline: client queries
   `messages(afterSeq: lastKnownSeq)` per open conversation and refetches
   `chatSidebar` for counters; if more than 500 messages are missing it
   reloads the newest page instead.
5. User removed from a private channel while it is open: `ACCESS_REVOKED`
   on `channelEvents`; the UI closes the conversation with a notice; their
   cached data is dropped.
6. Edit removes a mention: no notification; the existing inbox entry stays.
   Edit adds a mention: notifies the newly mentioned user only.
7. Message deleted after a task was created from it: the task keeps its
   snapshot and description; the link token renders "Deleted message".
8. Thread root deleted with replies: tombstone root, replies readable,
   thread still followable; root deleted without replies: removed from the
   timeline.
9. Public channel turned private: non-members lose preview access
   immediately (epoch bump, spec 01); search ACL reindexed by the event.
10. DM with a user who left the workspace: conversation stays readable for
    the other participant, composer disabled ("Ana is no longer in this
    workspace").
11. DM with yourself: allowed (notes to self), `dm_key` = your id only.
12. `<!here>` when presence is unknown (Redis down): treated as
    `<!channel>` for counting, but notifications only for members with an
    active session in the in-process registry; documented degradation.
13. Attachment uploaded but message never sent: pending or ready but
    unattached for 24 h, cleaned up by the job.
14. Huge channels (10,000 members) with `<!channel>`: mention counter update
    is one `UPDATE ... WHERE user_id = ANY(...)` statement; notifications
    are inserted by the async consumer in batches of 1,000, not in the send
    transaction.
15. Emoji normalisation: reactions store the emoji with variation selectors
    stripped (`👍` and `👍︎` count as one).
16. Bot loops: a bot's own messages never trigger deliveries to itself;
    deliveries to other bots are allowed but capped at 3 bot-to-bot hops per
    thread (hop count carried in message metadata).

## 16. Test plan

Unit:
- `dm_key` construction (sorting, self-DM, dedupe), channel name
  normalisation and validation, emoji validation and normalisation,
  mention expansion (direct, group, channel_all, here) with fixtures,
  webhook signature generation and verification helper, upload token HMAC
  (local backend).

Integration (`#[sqlx::test]`):
- 100 concurrent `sendMessage` in one channel: seqs 1..100 unique and
  gapless; `last_seq` = 100.
- Idempotent retry by `clientMessageId`.
- Read state: unread and mention counters through send, read, unread,
  partial read, thread replies, own messages; `markChannelRead` monotonic.
- Privacy: workspace admin cannot read a private channel or DM; can archive
  it with `channel:manage_any`; search never returns private messages to
  non-members.
- Edits write revisions; revisions visible only to author and moderators;
  deletes hide body, reactions, attachments.
- Attachments with `LocalFsObjectStore`: full flow, size mismatch, pending
  cleanup, download permission check; S3 flow against LocalStack behind an
  `#[ignore]` flag (needs an auth token).
- `PgMessageSearch`: words, phrases, filters, highlights, ACL.
- Bots: delivery creation per trigger, signature header, retry schedule,
  disabled bot gets nothing, bot token auth produces a bot `Viewer`.
- Message to task provider: draft content, permission check, system reply.

GraphQL subscriptions (two WebSocket clients against the test router):
- Message from A arrives on B's `channelEvents` with the right seq; B's
  `chatInboxEvents` gets `UNREAD_CHANGED`; typing from A arrives on B and
  not on A; presence goes ONLINE on connect, OFFLINE 60 s after the last
  session closes (with a shortened TTL in tests).

Web app:
- Timeline: grouping, day separators, unread line position, scroll anchoring
  when older pages load, gap fill.
- Composer: send on Enter, Shift+Enter newline, edit last with Up,
  attachments gate, `<!channel>` confirmation.
- Message mode keyboard flow and actions.

Load: 1 channel, 1M messages: newest page < 20 ms, jump to a seq < 30 ms;
sidebar for a user in 300 conversations < 100 ms.

## 17. Task list (one agent each)

| ID | Task | Depends on | Deliverables and acceptance |
| --- | --- | --- | --- |
| C1 | Chat schema and channel service | R3, T1 | `chat_core` migration (channels, members, messages, revisions, reactions, thread followers, user statuses, `users.kind`), scope resolver and membership provider, `#general` seed for new and existing workspaces, default channel auto-join hook, channel CRUD, join/leave/invite/remove/roles, DMs and group DMs with `dm_key`, conversion, GraphQL for channels and `chatSidebar`, tests. |
| C2 | Messages: send, edit, delete, threads | C1 | Seq allocation, idempotent send, mentions extraction and permission rules (`<!channel>`), threads with counters and followers, edits with revisions, deletes with tombstones, pins, `messages` / `threadReplies` / `message` queries with seq cursors and `aroundSeq` / `afterSeq`, rate limits, domain events, tests. |
| C3 | Reactions | C2 | `toggleReaction`, normalisation, limits, `ReactionGroup` resolver with dataloader, `reactionUsers`, events, tests. (Small; can merge with C2.) |
| C4 | Read state and unread counters | C2 | Counters per section 9, `markChannelRead/Unread`, `markAllChannelsRead`, `markThreadRead`, `threads` query, `unreadCount` dataloader, `chat.read_state.changed` direct publish, tests. |
| C5 | Chat subscriptions, typing, presence | C2, C4, phase 1 bus | `channelEvents`, `chatInboxEvents` with per-event access checks and `ACCESS_REVOKED`, `typing` with rate limit, presence registry on WebSocket sessions with keepalive, manual and custom status, `presence` subscription and query, tests with two sockets. |
| C6 | UI: sidebar, conversation, composer | C2, C4, C5, T13 | Sidebar chat section, conversation screen with virtualized timeline, unread line, jump pills, gap fill, composer with mentions / emoji / slash commands / drafts, typing and presence display, channel browser, create channel and DM dialogs, member panel, keyboard shortcuts 14.5. |
| C7 | Storage abstraction and attachments | C2 | `storage` module (`ObjectStore`, S3 and local implementations, signed local routes, config), `chat_attachments` migration, upload flow, inspector for images, cleanup job, `Attachment` resolvers, tests. |
| C8 | Search hook and Postgres fallback | C2 | `chat_search` migration, indexing contract struct and serializer from events, `MessageSearch` trait, `PgMessageSearch`, `searchMessages` query, tests. |
| C9 | Chat notifications | C2, T9 | Rules of section 13 in the notifications consumer, preferences kinds, DND handling, unions extended, tests. |
| C10 | Message to task | C2, T12 | `TaskSourceProvider` for `chat_message`, `linkedTasks`, system reply option, UI action and shortcut, tests. |
| C11 | Bots and agents hook | C2, R6 | `chat_bots` migration, bot service and GraphQL, bot token credential in the auth module, delivery consumer and webhook worker with retries and signatures, `AgentRuntime` trait with a logging implementation, bot settings UI, tests. |
| C12 | UI: threads, reactions, edits, attachments, search | C3, C6, C7, C8 | Thread panel and Threads view, reactions bar and picker, edit / delete / revisions dialog, message mode actions, uploads with progress, image lightbox, search page with filters and jump to message. |

## 18. Open questions

- Q1. Should workspace owners be able to read private channels and DMs
  (compliance export)? The spec says no (spec 01 Q1).
- Q2. Retention: are deleted message bodies and revisions purged after 30
  days (spec) or kept longer for moderation and legal reasons? Per plan?
- Q3. Who can see a message's edit history: everyone in the conversation, or
  only the author and moderators (spec)?
- Q4. Group DM membership: fixed (spec) or editable like a channel?
- Q5. Can a private channel become public (spec: no, only public to
  private)?
- Q6. Do we expect channels with sustained hundreds of messages per second
  (bot firehoses)? If so, `seq` allocation needs a different scheme
  (sequence per channel batch or Redis counter).
- Q7. Maximum upload size and storage quota per plan?
- Q8. Should bots be allowed to read public channels without being invited
  (workspace-wide event subscriptions)?
