//! Settings of the chat module, read once at startup.
//!
//! | Variable               | Default                  | Meaning |
//! |------------------------|--------------------------|---------|
//! | `STORAGE_BACKEND`      | unset                    | `local` (files on this server's disk) or unset (no uploads: `STORAGE_NOT_CONFIGURED`); `s3` is reserved for the S3 backend, not built yet |
//! | `STORAGE_LOCAL_DIR`    | `./var/storage`          | Root folder of the local backend |
//! | `STORAGE_SIGNING_KEY`  | random per process       | HMAC key of local upload/download URLs; set it when several instances share a disk |
//! | `PUBLIC_API_URL`       | `http://localhost:8080`  | Base URL clients use to reach this API (local storage URLs point at it) |
//! | `ATTACHMENT_MAX_BYTES` | `104857600` (100 MB)     | Largest upload |
//! | `BOT_SECRET_KEY`       | unset                    | Base64 of 32 bytes: encrypts webhook bots' signing secrets at rest; unset = webhook bots cannot be created |
//!
//! Same rules as [`crate::config`]: empty values count as unset, and a bad
//! value fails startup with the variable's name.

use base64::{Engine, engine::general_purpose::STANDARD};
use thiserror::Error;

/// Default largest upload: 100 MB.
pub const DEFAULT_ATTACHMENT_MAX_BYTES: u64 = 100 * 1024 * 1024;

/// Which storage backend serves attachments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageBackend {
    /// Uploads are refused with STORAGE_NOT_CONFIGURED.
    None,
    /// Files under this folder.
    Local { dir: String },
}

/// All chat settings.
#[derive(Clone, PartialEq, Eq)]
pub struct ChatConfig {
    pub storage: StorageBackend,
    /// `None`: a random key is generated at startup.
    pub storage_signing_key: Option<String>,
    pub public_api_url: String,
    pub attachment_max_bytes: u64,
    /// 32-byte AES key for bot signing secrets.
    pub bot_secret_key: Option<[u8; 32]>,
}

impl std::fmt::Debug for ChatConfig {
    /// Keys are never printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatConfig")
            .field("storage", &self.storage)
            .field(
                "storage_signing_key",
                &self.storage_signing_key.as_ref().map(|_| "<set>"),
            )
            .field("public_api_url", &self.public_api_url)
            .field("attachment_max_bytes", &self.attachment_max_bytes)
            .field(
                "bot_secret_key",
                &self.bot_secret_key.as_ref().map(|_| "<set>"),
            )
            .finish()
    }
}

/// Why the chat settings could not be read.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ChatConfigError {
    #[error(
        "STORAGE_BACKEND must be `local` or unset (the `s3` backend is not available yet), got {0:?}"
    )]
    InvalidStorageBackend(String),
    #[error("ATTACHMENT_MAX_BYTES must be a positive number of bytes, got {0:?}")]
    InvalidAttachmentMaxBytes(String),
    #[error("BOT_SECRET_KEY must be the base64 encoding of exactly 32 bytes")]
    InvalidBotSecretKey,
}

impl ChatConfig {
    /// Reads the settings from the process environment.
    pub fn from_env() -> Result<Self, ChatConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads the settings through `lookup` (tests pass a map).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ChatConfigError> {
        let read = |name: &str| {
            lookup(name)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let storage = match read("STORAGE_BACKEND").as_deref() {
            None => StorageBackend::None,
            Some("local") => StorageBackend::Local {
                dir: read("STORAGE_LOCAL_DIR").unwrap_or_else(|| "./var/storage".into()),
            },
            Some(other) => return Err(ChatConfigError::InvalidStorageBackend(other.into())),
        };
        let attachment_max_bytes = match read("ATTACHMENT_MAX_BYTES") {
            None => DEFAULT_ATTACHMENT_MAX_BYTES,
            Some(value) => value
                .parse::<u64>()
                .ok()
                .filter(|bytes| *bytes > 0)
                .ok_or(ChatConfigError::InvalidAttachmentMaxBytes(value))?,
        };
        let bot_secret_key = match read("BOT_SECRET_KEY") {
            None => None,
            Some(value) => Some(
                STANDARD
                    .decode(value)
                    .ok()
                    .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                    .ok_or(ChatConfigError::InvalidBotSecretKey)?,
            ),
        };
        Ok(Self {
            storage,
            storage_signing_key: read("STORAGE_SIGNING_KEY"),
            public_api_url: read("PUBLIC_API_URL")
                .unwrap_or_else(|| "http://localhost:8080".into())
                .trim_end_matches('/')
                .to_string(),
            attachment_max_bytes,
            bot_secret_key,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn config(pairs: &[(&str, &str)]) -> Result<ChatConfig, ChatConfigError> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        ChatConfig::from_lookup(|name| map.get(name).cloned())
    }

    #[test]
    fn defaults_run_without_storage_or_bot_key() {
        let config = config(&[]).unwrap();
        assert_eq!(config.storage, StorageBackend::None);
        assert_eq!(config.attachment_max_bytes, DEFAULT_ATTACHMENT_MAX_BYTES);
        assert_eq!(config.public_api_url, "http://localhost:8080");
        assert!(config.bot_secret_key.is_none());
    }

    #[test]
    fn reads_every_setting() {
        let key = STANDARD.encode([7u8; 32]);
        let config = config(&[
            ("STORAGE_BACKEND", "local"),
            ("STORAGE_LOCAL_DIR", "/data"),
            ("PUBLIC_API_URL", "https://api.example.com/"),
            ("ATTACHMENT_MAX_BYTES", "1000"),
            ("BOT_SECRET_KEY", &key),
        ])
        .unwrap();
        assert_eq!(
            config.storage,
            StorageBackend::Local {
                dir: "/data".into()
            }
        );
        assert_eq!(config.public_api_url, "https://api.example.com");
        assert_eq!(config.attachment_max_bytes, 1000);
        assert_eq!(config.bot_secret_key, Some([7u8; 32]));
        assert!(
            !format!("{config:?}").contains(&key),
            "keys are not printed"
        );
    }

    #[test]
    fn bad_values_name_their_variable() {
        assert!(matches!(
            config(&[("STORAGE_BACKEND", "s3")]),
            Err(ChatConfigError::InvalidStorageBackend(_))
        ));
        assert!(matches!(
            config(&[("ATTACHMENT_MAX_BYTES", "0")]),
            Err(ChatConfigError::InvalidAttachmentMaxBytes(_))
        ));
        assert_eq!(
            config(&[("BOT_SECRET_KEY", "c2hvcnQ=")]).unwrap_err(),
            ChatConfigError::InvalidBotSecretKey
        );
    }
}
