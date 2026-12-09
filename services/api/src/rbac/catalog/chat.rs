//! Permissions of the chat module (spec 03). Declared here because the
//! system roles reference them; the module may move this file next to its
//! code without changing any name.

use super::{
    PermissionDef,
    scopes::{W, WT, WTR},
};
use crate::permissions::Permission;

const MODULE: &str = "chat";

pub const CHANNEL_CREATE_PUBLIC: Permission = Permission::new("channel:create_public");
pub const CHANNEL_CREATE_PRIVATE: Permission = Permission::new("channel:create_private");
pub const CHANNEL_VIEW: Permission = Permission::new("channel:view");
pub const CHANNEL_JOIN: Permission = Permission::new("channel:join");
pub const CHANNEL_POST: Permission = Permission::new("channel:post");
pub const CHANNEL_MENTION_ALL: Permission = Permission::new("channel:mention_all");
pub const CHANNEL_INVITE: Permission = Permission::new("channel:invite");
pub const CHANNEL_MANAGE: Permission = Permission::new("channel:manage");
pub const CHANNEL_MANAGE_ANY: Permission = Permission::new("channel:manage_any");
pub const MESSAGE_PIN: Permission = Permission::new("message:pin");
pub const MESSAGE_MODERATE: Permission = Permission::new("message:moderate");
pub const DM_CREATE: Permission = Permission::new("dm:create");
pub const ATTACHMENT_UPLOAD: Permission = Permission::new("attachment:upload");
pub const BOT_MANAGE: Permission = Permission::new("bot:manage");

const CHANNEL: &[&str] = &["channel"];

pub const PERMISSIONS: &[PermissionDef] = &[
    PermissionDef::new(CHANNEL_CREATE_PUBLIC, MODULE, WT, "Create public channels."),
    PermissionDef::new(
        CHANNEL_CREATE_PRIVATE,
        MODULE,
        WT,
        "Create private channels.",
    ),
    PermissionDef::new(
        CHANNEL_VIEW,
        MODULE,
        WTR,
        "See a channel and read its messages (public channels: without joining).",
    )
    .on_resources(CHANNEL),
    PermissionDef::new(CHANNEL_JOIN, MODULE, WTR, "Join a public channel.").on_resources(CHANNEL),
    PermissionDef::new(
        CHANNEL_POST,
        MODULE,
        WTR,
        "Post messages, reply in threads and react.",
    )
    .on_resources(CHANNEL),
    PermissionDef::new(
        CHANNEL_MENTION_ALL,
        MODULE,
        WTR,
        "Use the channel-wide and here mentions.",
    )
    .on_resources(CHANNEL),
    PermissionDef::new(CHANNEL_INVITE, MODULE, WTR, "Add members to a channel.")
        .on_resources(CHANNEL),
    PermissionDef::new(
        CHANNEL_MANAGE,
        MODULE,
        WTR,
        "Rename a channel, set its topic and posting policy, archive it, remove members.",
    )
    .on_resources(CHANNEL),
    PermissionDef::new(
        CHANNEL_MANAGE_ANY,
        MODULE,
        W,
        "Manage and archive private channels without reading them.",
    )
    .crossing_private(),
    PermissionDef::new(MESSAGE_PIN, MODULE, WTR, "Pin and unpin messages.").on_resources(CHANNEL),
    PermissionDef::new(
        MESSAGE_MODERATE,
        MODULE,
        WTR,
        "Delete other people's messages and see the edit history of any message.",
    )
    .on_resources(CHANNEL),
    PermissionDef::new(DM_CREATE, MODULE, W, "Start direct messages and group DMs."),
    PermissionDef::new(ATTACHMENT_UPLOAD, MODULE, W, "Upload files."),
    PermissionDef::new(
        BOT_MANAGE,
        MODULE,
        W,
        "Create bots and agents and rotate their tokens.",
    )
    .sensitive(),
];
