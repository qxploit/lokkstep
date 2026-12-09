//! Bots and AI agents as workspace members.
//!
//! A bot is a `users` row (`kind = 'bot'`, id `bot_<uuid v7>`) plus a
//! `bots` row, and a plain `member` of the workspace, so membership,
//! mentions and permissions work unchanged. Bots join channels only when
//! invited.
//!
//! - **Posting**: bots call the GraphQL API with `Authorization: Bot
//!   <token>`. Tokens (`lkb_` + 64 hex characters) are shown once and
//!   stored as SHA-256 only ([`authenticate_bot_token`]).
//! - **Receiving**: message events in a bot's channels become rows of
//!   `bot_deliveries` in the same transaction as the message
//!   ([`enqueue_message_deliveries`]): every message for `all_messages`
//!   bots, mentions and DMs for `mentions` bots, never the bot's own
//!   messages, and no bot-to-bot replies past [`MAX_BOT_HOPS`] in a thread.
//! - **Delivering**: [`deliver_due`] (run by a background worker) POSTs
//!   each delivery to webhook bots, signed with HMAC-SHA256 of
//!   `timestamp.body` ([`sign_webhook`]), 10 s timeout, retries after 1 min,
//!   5 min, 30 min, 2 h and 6 h, then gives up. Agent bots get their
//!   deliveries through the [`super::hooks::AgentRuntime`] instead.

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{
    ChatRuntime, ChatService, events,
    messages::MAX_BOT_HOPS,
    model::{BOT_COLUMNS, BotKind, BotRow, BotTokenRow, BotTrigger, ChannelRow, MessageRow},
    permissions::ChatPermission,
};
use crate::{AppError, AppState, auth::Viewer, storage::local::hex};

/// Prefix of every bot token, so they are recognisable in logs and scanners.
pub const BOT_TOKEN_PREFIX: &str = "lkb_";
/// Prefix of webhook signing secrets.
pub const SIGNING_SECRET_PREFIX: &str = "whsec_";
/// Characters of a token kept to recognise it in the UI.
const TOKEN_DISPLAY_CHARS: usize = 12;
/// Bot sessions end after this long, like an access token would.
const BOT_SESSION_SECONDS: u64 = 3600;
/// Webhook timeout.
pub const WEBHOOK_TIMEOUT_SECONDS: u64 = 10;
/// Deliveries claimed per worker round.
const DELIVERY_BATCH: i64 = 20;

type HmacSha256 = Hmac<Sha256>;

fn validation(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Validation {
        code,
        message: message.into(),
    }
}

fn bot_not_found() -> AppError {
    AppError::NotFound("Bot not found.".into())
}

// --------------------------------------------------------------- secrets

/// A new random secret with a prefix: 64 hex characters (256 bits).
fn random_secret(prefix: &str) -> String {
    format!("{prefix}{}", hex(&super::random_secret_bytes()))
}

/// SHA-256 of a bot token, as stored in `bot_tokens.token_sha256`.
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// True when a credential is shaped like a bot token (never a JWT).
pub fn is_bot_token(token: &str) -> bool {
    token.starts_with(BOT_TOKEN_PREFIX)
}

/// Encrypts a signing secret: 12-byte random nonce followed by the
/// AES-256-GCM ciphertext.
pub fn seal_secret(key: &[u8; 32], secret: &str) -> Result<Vec<u8>, AppError> {
    let cipher = Aes256Gcm::new(key.into());
    let nonce_bytes: [u8; 12] = Uuid::new_v4().as_bytes()[..12]
        .try_into()
        .expect("12 bytes");
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), secret.as_bytes())
        .map_err(|_| AppError::Internal(anyhow::anyhow!("could not encrypt a bot secret")))?;
    let mut sealed = nonce_bytes.to_vec();
    sealed.extend_from_slice(&ciphertext);
    Ok(sealed)
}

/// Decrypts what [`seal_secret`] produced.
pub fn open_secret(key: &[u8; 32], sealed: &[u8]) -> Result<String, AppError> {
    let failed = || {
        AppError::Internal(anyhow::anyhow!(
            "could not decrypt a bot secret (wrong BOT_SECRET_KEY?)"
        ))
    };
    if sealed.len() < 12 {
        return Err(failed());
    }
    let (nonce, ciphertext) = sealed.split_at(12);
    let plain = Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| failed())?;
    String::from_utf8(plain).map_err(|_| failed())
}

/// `X-Lokkstep-Signature` value: `sha256=` + hex HMAC-SHA256 of
/// `{timestamp}.{body}` under the bot's signing secret.
pub fn sign_webhook(secret: &str, timestamp: i64, body: &str) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(format!("{timestamp}.{body}").as_bytes());
    format!("sha256={}", hex(&mac.finalize().into_bytes()))
}

/// How a bot checks a delivery: the signature matches (constant time) and
/// the timestamp is within `tolerance_seconds` of `now` (replay guard).
pub fn verify_webhook(
    secret: &str,
    timestamp: i64,
    body: &str,
    signature: &str,
    now: i64,
    tolerance_seconds: i64,
) -> bool {
    if (now - timestamp).abs() > tolerance_seconds {
        return false;
    }
    let Some(hex_signature) = signature.strip_prefix("sha256=") else {
        return false;
    };
    let Some(bytes) = decode_hex(hex_signature) else {
        return false;
    };
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(format!("{timestamp}.{body}").as_bytes());
    mac.verify_slice(&bytes).is_ok()
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Wait before retry number `attempts` (1-based count of failures so far),
/// or `None` when the delivery has failed for good.
pub fn retry_delay(attempts: i32) -> Option<chrono::Duration> {
    let minutes = match attempts {
        1 => 1,
        2 => 5,
        3 => 30,
        4 => 120,
        5 => 360,
        _ => return None,
    };
    Some(chrono::Duration::minutes(minutes))
}

// ---------------------------------------------------------- authentication

/// Turns a bot token into a [`Viewer`] for the bot's user, or
/// UNAUTHENTICATED for unknown, revoked or disabled bots. Updates
/// `last_used_at` at most once a minute.
pub async fn authenticate_bot_token(state: &AppState, token: &str) -> Result<Viewer, AppError> {
    let Some(pool) = &state.db else {
        return Err(AppError::Unavailable(
            "The database is not configured.".into(),
        ));
    };
    let found: Option<(Uuid, String, String)> = sqlx::query_as(
        "SELECT t.id, b.user_id, b.name FROM bot_tokens t JOIN bots b ON b.id = t.bot_id
          WHERE t.token_sha256 = $1 AND t.revoked_at IS NULL
            AND b.disabled_at IS NULL AND b.deleted_at IS NULL",
    )
    .bind(hash_token(token))
    .fetch_optional(pool)
    .await?;
    let Some((token_id, user_id, name)) = found else {
        return Err(AppError::Unauthenticated(
            "This bot token is invalid, revoked, or its bot is disabled.".into(),
        ));
    };
    sqlx::query(
        "UPDATE bot_tokens SET last_used_at = now()
          WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
    )
    .bind(token_id)
    .execute(pool)
    .await?;
    Ok(Viewer {
        user_id,
        email: None,
        display_name: name,
        roles: vec!["bot".to_string()],
        token_expires_at: crate::auth::unix_now() + BOT_SESSION_SECONDS,
    })
}

// --------------------------------------------------------------- deliveries

/// Delivery payload for a message event (the search contract plus the raw
/// Markdown body).
fn message_payload(kind: &str, channel: &ChannelRow, message: &MessageRow) -> Value {
    json!({
        "event": kind,
        "workspaceId": channel.workspace_id,
        "channel": { "id": channel.id, "kind": channel.kind, "name": channel.name },
        "message": {
            "id": message.id,
            "seq": message.seq,
            "threadRootId": message.thread_root_id,
            "authorId": message.author_id,
            "kind": message.kind,
            "body": if message.is_deleted() { "" } else { message.body.as_str() },
            "metadata": message.metadata,
            "hasAttachments": message.has_attachments,
            "createdAt": message.created_at,
            "editedAt": message.edited_at,
        },
    })
}

/// Queues deliveries of a message event to the bots of the channel, in the
/// caller's transaction. `direct_mentions` are the `<@user:...>` ids of the
/// body; `bot_hops` is the author's hop count (0 for people).
pub(crate) async fn enqueue_message_deliveries(
    connection: &mut PgConnection,
    channel: &ChannelRow,
    message: &MessageRow,
    direct_mentions: &[String],
    bot_hops: i64,
    event_kind: &str,
    event_id: Uuid,
) -> Result<(), AppError> {
    if bot_hops >= MAX_BOT_HOPS {
        return Ok(());
    }
    // `mentions` bots: mentioned directly, or any message of a DM with them.
    // Reactions only go to `all_messages` bots.
    let reaction = event_kind == events::REACTION_CHANGED;
    sqlx::query(
        "INSERT INTO bot_deliveries (bot_id, domain_event_id, event_kind, payload)
         SELECT b.id, $3, $4, $5
           FROM bots b JOIN channel_members cm ON cm.user_id = b.user_id AND cm.channel_id = $1
          WHERE b.disabled_at IS NULL AND b.deleted_at IS NULL
            AND b.user_id IS DISTINCT FROM $2
            AND (b.trigger = 'all_messages'
                 OR (NOT $7 AND (b.user_id = ANY($6) OR $8)))
         ON CONFLICT (bot_id, domain_event_id) DO NOTHING",
    )
    .bind(channel.id)
    .bind(&message.author_id)
    .bind(event_id)
    .bind(event_kind)
    .bind(message_payload(event_kind, channel, message))
    .bind(direct_mentions)
    .bind(reaction)
    .bind(channel.kind.is_direct())
    .execute(connection)
    .await?;
    Ok(())
}

/// Queues `chat.channel.member_joined` deliveries for bots among `user_ids`.
pub(crate) async fn enqueue_member_joined(
    connection: &mut PgConnection,
    channel: &ChannelRow,
    user_ids: &[String],
    event_id: Uuid,
) -> Result<(), AppError> {
    if !user_ids.iter().any(|id| super::messages::is_bot_user(id)) {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO bot_deliveries (bot_id, domain_event_id, event_kind, payload)
         SELECT b.id, $2, $3, $4 FROM bots b
          WHERE b.user_id = ANY($1) AND b.disabled_at IS NULL AND b.deleted_at IS NULL
         ON CONFLICT (bot_id, domain_event_id) DO NOTHING",
    )
    .bind(user_ids)
    .bind(event_id)
    .bind(events::MEMBER_JOINED)
    .bind(json!({
        "event": events::MEMBER_JOINED,
        "workspaceId": channel.workspace_id,
        "channel": { "id": channel.id, "kind": channel.kind, "name": channel.name },
    }))
    .execute(connection)
    .await?;
    Ok(())
}

/// One delivery claimed by the worker.
#[derive(Debug, Clone, sqlx::FromRow)]
struct DueDelivery {
    id: Uuid,
    bot_id: Uuid,
    event_kind: String,
    payload: Value,
    attempts: i32,
    kind: BotKind,
    endpoint_url: Option<String>,
    signing_secret_ciphertext: Option<Vec<u8>>,
}

/// Delivers the deliveries due at `now`; returns how many were attempted.
/// Each is claimed with `FOR UPDATE SKIP LOCKED` and pushed 2 minutes into
/// the future while it is attempted, so several instances can run the
/// worker without sending twice.
pub async fn deliver_due(
    pool: &PgPool,
    runtime: &ChatRuntime,
    http: &reqwest::Client,
    now: DateTime<Utc>,
) -> Result<usize, AppError> {
    let due: Vec<DueDelivery> = sqlx::query_as(
        "UPDATE bot_deliveries d SET next_attempt_at = $1 + interval '2 minutes'
           FROM bots b
          WHERE b.id = d.bot_id AND d.id IN (
                SELECT id FROM bot_deliveries
                 WHERE delivered_at IS NULL AND failed_at IS NULL AND next_attempt_at <= $1
                 ORDER BY next_attempt_at LIMIT $2
                 FOR UPDATE SKIP LOCKED)
         RETURNING d.id, d.bot_id, d.event_kind, d.payload, d.attempts, b.kind, b.endpoint_url,
                   b.signing_secret_ciphertext",
    )
    .bind(now)
    .bind(DELIVERY_BATCH)
    .fetch_all(pool)
    .await?;
    for delivery in &due {
        let outcome = attempt_delivery(runtime, http, delivery, now).await;
        match outcome {
            Ok(()) => {
                sqlx::query(
                    "UPDATE bot_deliveries SET delivered_at = now(), attempts = attempts + 1, last_error = NULL
                      WHERE id = $1",
                )
                .bind(delivery.id)
                .execute(pool)
                .await?;
            }
            Err(error) => {
                let attempts = delivery.attempts + 1;
                let next = retry_delay(attempts).map(|delay| now + delay);
                tracing::warn!(delivery_id = %delivery.id, attempts, %error, "bot delivery failed");
                sqlx::query(
                    "UPDATE bot_deliveries
                        SET attempts = $2, last_error = $3,
                            next_attempt_at = coalesce($4, next_attempt_at),
                            failed_at = CASE WHEN $4 IS NULL THEN now() END
                      WHERE id = $1",
                )
                .bind(delivery.id)
                .bind(attempts)
                .bind(error.chars().take(500).collect::<String>())
                .bind(next)
                .execute(pool)
                .await?;
            }
        }
    }
    Ok(due.len())
}

/// One attempt; the error text is stored in `last_error`.
async fn attempt_delivery(
    runtime: &ChatRuntime,
    http: &reqwest::Client,
    delivery: &DueDelivery,
    now: DateTime<Utc>,
) -> Result<(), String> {
    if delivery.kind == BotKind::Agent {
        return runtime
            .agent_runtime
            .handle(delivery.bot_id, &delivery.payload)
            .await
            .map_err(|error| error.public_message());
    }
    let url = delivery
        .endpoint_url
        .as_deref()
        .ok_or("webhook bot without endpoint")?;
    let key = runtime
        .bot_secret_key
        .as_deref()
        .ok_or("BOT_SECRET_KEY is not configured")?;
    let sealed = delivery
        .signing_secret_ciphertext
        .as_deref()
        .ok_or("webhook bot without signing secret")?;
    let secret = open_secret(key, sealed).map_err(|error| error.to_string())?;
    let body = delivery.payload.to_string();
    let timestamp = now.timestamp();
    let response = http
        .post(url)
        .timeout(std::time::Duration::from_secs(WEBHOOK_TIMEOUT_SECONDS))
        .header("Content-Type", "application/json")
        .header("X-Lokkstep-Event", &delivery.event_kind)
        .header("X-Lokkstep-Delivery", delivery.id.to_string())
        .header("X-Lokkstep-Timestamp", timestamp.to_string())
        .header(
            "X-Lokkstep-Signature",
            sign_webhook(&secret, timestamp, &body),
        )
        .body(body)
        .send()
        .await
        .map_err(|error| format!("request failed: {error}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!(
            "endpoint answered HTTP {}",
            response.status().as_u16()
        ))
    }
}

/// Runs [`deliver_due`] every few seconds, forever. Spawned by the server.
pub async fn run_delivery_worker(pool: PgPool, runtime: ChatRuntime) {
    let http = reqwest::Client::new();
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        interval.tick().await;
        if let Err(error) = deliver_due(&pool, &runtime, &http, Utc::now()).await {
            tracing::warn!(%error, "bot delivery round failed");
        }
    }
}

// ---------------------------------------------------------------- use cases

/// Input of [`ChatService::create_bot`].
#[derive(Debug, Clone)]
pub struct NewBot {
    pub workspace_id: Uuid,
    pub kind: BotKind,
    pub name: String,
    pub description: Option<String>,
    pub endpoint_url: Option<String>,
    pub trigger: Option<BotTrigger>,
    pub agent_config: Option<Value>,
}

/// Input of [`ChatService::update_bot`]; `None` leaves a field as is.
#[derive(Debug, Clone, Default)]
pub struct BotChanges {
    pub name: Option<String>,
    pub description: Option<String>,
    pub endpoint_url: Option<String>,
    pub trigger: Option<BotTrigger>,
    pub agent_config: Option<Value>,
    pub disabled: Option<bool>,
}

fn validate_bot_name(name: &str) -> Result<String, AppError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(AppError::BadRequest(
            "A bot name has 1 to 80 characters.".into(),
        ));
    }
    Ok(name.to_string())
}

fn validate_endpoint(url: &str) -> Result<String, AppError> {
    let url = url.trim();
    let host = url.strip_prefix("https://").unwrap_or("");
    if host.is_empty()
        || host.starts_with('/')
        || url.len() > 2000
        || url.contains(char::is_whitespace)
    {
        return Err(validation(
            "INVALID_BOT_ENDPOINT",
            "Webhook endpoints must be https:// URLs.",
        ));
    }
    Ok(url.to_string())
}

impl ChatService<'_> {
    /// Bots of a workspace (`bots:manage`).
    pub async fn bots(&self, viewer: &Viewer, workspace_id: Uuid) -> Result<Vec<BotRow>, AppError> {
        self.require(viewer, workspace_id, ChatPermission::BotsManage)
            .await?;
        Ok(sqlx::query_as(&format!(
            "SELECT {BOT_COLUMNS} FROM bots b WHERE b.workspace_id = $1 AND b.deleted_at IS NULL ORDER BY b.name"
        ))
        .bind(workspace_id)
        .fetch_all(self.db)
        .await?)
    }

    /// A bot the viewer may manage.
    async fn managed_bot(&self, viewer: &Viewer, bot_id: Uuid) -> Result<BotRow, AppError> {
        let bot: BotRow = sqlx::query_as(&format!(
            "SELECT {BOT_COLUMNS} FROM bots b WHERE b.id = $1 AND b.deleted_at IS NULL"
        ))
        .bind(bot_id)
        .fetch_optional(self.db)
        .await?
        .ok_or_else(bot_not_found)?;
        match self
            .decision(viewer, bot.workspace_id, ChatPermission::BotsManage)
            .await?
        {
            crate::permissions::Decision::Allow => Ok(bot),
            crate::permissions::Decision::DenyNotMember => Err(bot_not_found()),
            crate::permissions::Decision::DenyMissingPermission(_) => Err(AppError::Forbidden(
                "You do not have the `bots:manage` permission in this workspace.".into(),
            )),
        }
    }

    /// Tokens of a bot, newest first.
    pub async fn bot_tokens(&self, bot_id: Uuid) -> Result<Vec<BotTokenRow>, AppError> {
        Ok(sqlx::query_as(
            "SELECT id, bot_id, token_prefix, created_at, last_used_at, revoked_at
               FROM bot_tokens WHERE bot_id = $1 ORDER BY created_at DESC",
        )
        .bind(bot_id)
        .fetch_all(self.db)
        .await?)
    }

    /// Creates a bot user, its workspace membership and its bot row. Webhook
    /// bots get a signing secret, returned once.
    pub async fn create_bot(
        &self,
        viewer: &Viewer,
        input: NewBot,
    ) -> Result<(BotRow, Option<String>), AppError> {
        self.require(viewer, input.workspace_id, ChatPermission::BotsManage)
            .await?;
        let name = validate_bot_name(&input.name)?;
        let description = input.description.unwrap_or_default().trim().to_string();
        if description.chars().count() > 500 {
            return Err(AppError::BadRequest(
                "A bot description has at most 500 characters.".into(),
            ));
        }
        let (endpoint, secret, sealed) = match input.kind {
            BotKind::Webhook => {
                let endpoint = validate_endpoint(input.endpoint_url.as_deref().unwrap_or(""))?;
                let key = self.runtime.bot_secret_key.as_deref().ok_or_else(|| {
                    AppError::Unavailable(
                        "Webhook bots need BOT_SECRET_KEY to be configured on the server.".into(),
                    )
                })?;
                let secret = random_secret(SIGNING_SECRET_PREFIX);
                let sealed = seal_secret(key, &secret)?;
                (Some(endpoint), Some(secret), Some(sealed))
            }
            BotKind::Agent => {
                if input.endpoint_url.is_some() {
                    return Err(AppError::BadRequest(
                        "Agent bots have no endpoint URL.".into(),
                    ));
                }
                (None, None, None)
            }
        };
        let user_id = format!("bot_{}", Uuid::now_v7());
        let mut tx = self.db.begin().await?;
        sqlx::query("INSERT INTO users (id, display_name, kind) VALUES ($1, $2, 'bot')")
            .bind(&user_id)
            .bind(&name)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'member')",
        )
        .bind(input.workspace_id)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
        let bot: BotRow = sqlx::query_as(&format!(
            "INSERT INTO bots AS b (workspace_id, user_id, kind, name, description, endpoint_url,
                                    signing_secret_ciphertext, trigger, agent_config, created_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             RETURNING {BOT_COLUMNS}"
        ))
        .bind(input.workspace_id)
        .bind(&user_id)
        .bind(input.kind)
        .bind(&name)
        .bind(&description)
        .bind(&endpoint)
        .bind(&sealed)
        .bind(input.trigger.unwrap_or(BotTrigger::Mentions))
        .bind(input.agent_config.unwrap_or_else(|| json!({})))
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await?;
        let event = events::record(
            &mut tx,
            bot.workspace_id,
            events::BOT_CREATED,
            json!({ "botId": bot.id, "userId": bot.user_id, "kind": bot.kind, "createdBy": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok((bot, secret))
    }

    /// Changes a bot. Disabling it stops its tokens and deliveries.
    pub async fn update_bot(
        &self,
        viewer: &Viewer,
        bot_id: Uuid,
        changes: BotChanges,
    ) -> Result<BotRow, AppError> {
        let current = self.managed_bot(viewer, bot_id).await?;
        let name = match &changes.name {
            Some(name) => validate_bot_name(name)?,
            None => current.name.clone(),
        };
        let endpoint = match (&changes.endpoint_url, current.kind) {
            (Some(url), BotKind::Webhook) => Some(validate_endpoint(url)?),
            (Some(_), BotKind::Agent) => {
                return Err(AppError::BadRequest(
                    "Agent bots have no endpoint URL.".into(),
                ));
            }
            (None, _) => current.endpoint_url.clone(),
        };
        let description = changes
            .description
            .map(|d| d.trim().to_string())
            .unwrap_or(current.description.clone());
        if description.chars().count() > 500 {
            return Err(AppError::BadRequest(
                "A bot description has at most 500 characters.".into(),
            ));
        }
        let mut tx = self.db.begin().await?;
        let bot: BotRow = sqlx::query_as(&format!(
            "UPDATE bots b
                SET name = $2, description = $3, endpoint_url = $4,
                    trigger = coalesce($5, b.trigger), agent_config = coalesce($6, b.agent_config),
                    disabled_at = CASE WHEN $7 IS NULL THEN b.disabled_at
                                       WHEN $7 THEN coalesce(b.disabled_at, now()) END,
                    updated_at = now()
              WHERE b.id = $1
             RETURNING {BOT_COLUMNS}"
        ))
        .bind(bot_id)
        .bind(&name)
        .bind(&description)
        .bind(&endpoint)
        .bind(changes.trigger)
        .bind(changes.agent_config)
        .bind(changes.disabled)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE users SET display_name = $2 WHERE id = $1")
            .bind(&bot.user_id)
            .bind(&bot.name)
            .execute(&mut *tx)
            .await?;
        let event = events::record(
            &mut tx,
            bot.workspace_id,
            events::BOT_UPDATED,
            json!({ "botId": bot.id, "disabled": bot.disabled_at.is_some(), "updatedBy": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(bot)
    }

    /// Deletes a bot: revokes its tokens, removes it from the workspace (and
    /// so from every channel), keeps its messages.
    pub async fn delete_bot(&self, viewer: &Viewer, bot_id: Uuid) -> Result<Uuid, AppError> {
        let bot = self.managed_bot(viewer, bot_id).await?;
        let mut tx = self.db.begin().await?;
        sqlx::query("UPDATE bots SET deleted_at = now(), disabled_at = coalesce(disabled_at, now()) WHERE id = $1")
            .bind(bot_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE bot_tokens SET revoked_at = now() WHERE bot_id = $1 AND revoked_at IS NULL",
        )
        .bind(bot_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM workspace_members WHERE workspace_id = $1 AND user_id = $2")
            .bind(bot.workspace_id)
            .bind(&bot.user_id)
            .execute(&mut *tx)
            .await?;
        let event = events::record(
            &mut tx,
            bot.workspace_id,
            events::BOT_DELETED,
            json!({ "botId": bot_id, "deletedBy": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(bot_id)
    }

    /// Creates an API token for a bot; the token is returned once.
    pub async fn create_bot_token(
        &self,
        viewer: &Viewer,
        bot_id: Uuid,
    ) -> Result<(BotTokenRow, String), AppError> {
        let bot = self.managed_bot(viewer, bot_id).await?;
        let token = random_secret(BOT_TOKEN_PREFIX);
        let mut tx = self.db.begin().await?;
        let row: BotTokenRow = sqlx::query_as(
            "INSERT INTO bot_tokens (bot_id, token_sha256, token_prefix, created_by)
             VALUES ($1, $2, $3, $4)
             RETURNING id, bot_id, token_prefix, created_at, last_used_at, revoked_at",
        )
        .bind(bot_id)
        .bind(hash_token(&token))
        .bind(&token[..TOKEN_DISPLAY_CHARS])
        .bind(&viewer.user_id)
        .fetch_one(&mut *tx)
        .await?;
        let event = events::record(
            &mut tx,
            bot.workspace_id,
            events::BOT_TOKEN_CREATED,
            json!({ "botId": bot_id, "tokenId": row.id, "createdBy": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok((row, token))
    }

    /// Revokes a bot token.
    pub async fn revoke_bot_token(
        &self,
        viewer: &Viewer,
        token_id: Uuid,
    ) -> Result<Uuid, AppError> {
        let bot_id: Uuid = sqlx::query_scalar("SELECT bot_id FROM bot_tokens WHERE id = $1")
            .bind(token_id)
            .fetch_optional(self.db)
            .await?
            .ok_or_else(|| AppError::NotFound("Token not found.".into()))?;
        let bot = self.managed_bot(viewer, bot_id).await?;
        let mut tx = self.db.begin().await?;
        sqlx::query("UPDATE bot_tokens SET revoked_at = coalesce(revoked_at, now()) WHERE id = $1")
            .bind(token_id)
            .execute(&mut *tx)
            .await?;
        let event = events::record(
            &mut tx,
            bot.workspace_id,
            events::BOT_TOKEN_REVOKED,
            json!({ "botId": bot_id, "tokenId": token_id, "revokedBy": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(token_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_signatures_verify_and_expire() {
        let secret = "whsec_test";
        let body = r#"{"event":"chat.message.created"}"#;
        let signature = sign_webhook(secret, 1_700_000_000, body);
        assert!(signature.starts_with("sha256="));
        assert_eq!(signature.len(), "sha256=".len() + 64);
        assert!(verify_webhook(
            secret,
            1_700_000_000,
            body,
            &signature,
            1_700_000_100,
            300
        ));
        assert!(
            !verify_webhook(secret, 1_700_000_000, body, &signature, 1_700_000_400, 300),
            "too old"
        );
        assert!(!verify_webhook(
            "other",
            1_700_000_000,
            body,
            &signature,
            1_700_000_000,
            300
        ));
        assert!(!verify_webhook(
            secret,
            1_700_000_000,
            "{}",
            &signature,
            1_700_000_000,
            300
        ));
        assert!(
            !verify_webhook(secret, 1_700_000_001, body, &signature, 1_700_000_001, 300),
            "timestamp is signed"
        );
        assert!(!verify_webhook(
            secret,
            1_700_000_000,
            body,
            "sha256=zz",
            1_700_000_000,
            300
        ));
    }

    #[test]
    fn known_hmac_vector() {
        // HMAC-SHA256(key = "key", message = "1.hello"), computed with Python's hmac module.
        assert_eq!(
            sign_webhook("key", 1, "hello"),
            "sha256=9233658ef5e21fe59dba8abb099c978547d7626f87090a6a585c26a2a98a91f8"
        );
    }

    #[test]
    fn retries_back_off_then_stop() {
        let minutes: Vec<i64> = (1..=5)
            .map(|n| retry_delay(n).unwrap().num_minutes())
            .collect();
        assert_eq!(minutes, vec![1, 5, 30, 120, 360]);
        assert_eq!(retry_delay(6), None);
    }

    #[test]
    fn secrets_round_trip_and_need_the_key() {
        let key = [3u8; 32];
        let sealed = seal_secret(&key, "whsec_abc").unwrap();
        assert_ne!(&sealed[12..], b"whsec_abc");
        assert_eq!(open_secret(&key, &sealed).unwrap(), "whsec_abc");
        assert!(open_secret(&[4u8; 32], &sealed).is_err());
        assert!(open_secret(&key, &sealed[..5]).is_err());
    }

    #[test]
    fn tokens_are_recognisable_and_hashed() {
        let token = random_secret(BOT_TOKEN_PREFIX);
        assert!(is_bot_token(&token));
        assert_eq!(token.len(), BOT_TOKEN_PREFIX.len() + 64);
        assert!(!is_bot_token("eyJhbGciOiJSUzI1NiJ9.x.y"));
        assert_eq!(hash_token(&token).len(), 32);
        assert_ne!(hash_token(&token), hash_token("lkb_other"));
    }

    #[test]
    fn endpoints_must_be_https() {
        assert!(validate_endpoint("https://hooks.example.com/lokkstep").is_ok());
        for bad in [
            "http://x.io",
            "https://",
            "ftp://x",
            "https:///path",
            "https://a b",
        ] {
            assert_eq!(
                validate_endpoint(bad).unwrap_err().code(),
                "INVALID_BOT_ENDPOINT",
                "{bad}"
            );
        }
    }
}
