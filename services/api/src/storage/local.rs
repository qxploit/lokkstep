//! Local disk storage for development and tests (`STORAGE_BACKEND=local`).
//!
//! Files live under `STORAGE_LOCAL_DIR`, at the path given by their key.
//! "Presigned" URLs point at the API itself: `PUT /storage/upload/{token}`
//! and `GET /storage/file/{token}`, where the token is a base64url JSON
//! description of the allowed operation (key, size, type, expiry) followed by
//! its HMAC-SHA256 under `STORAGE_SIGNING_KEY`. Nobody can forge a token for
//! another key, size or moment, and paths are built only from the key (which
//! the server generated), never from anything in the request.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use axum::{
    Json,
    body::{Body, Bytes},
    extract::{Path as UrlPath, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use futures_util::{StreamExt, future::BoxFuture};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{ObjectMeta, ObjectStore, PresignedRequest};
use crate::{AppError, AppState, chat::rules::must_download};

type HmacSha256 = Hmac<Sha256>;

/// What a signed token allows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenClaims {
    /// `put` (upload) or `get` (download).
    pub op: String,
    pub key: String,
    /// Exact size of the upload, in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Content type of the upload, or the one to serve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// Download file name (Content-Disposition).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default)]
    pub inline: bool,
    /// Expiry, seconds since the Unix epoch.
    pub expires_at: i64,
}

/// Signs and checks storage tokens.
#[derive(Clone)]
pub struct TokenSigner {
    key: Vec<u8>,
}

impl TokenSigner {
    pub fn new(key: impl Into<Vec<u8>>) -> Self {
        Self { key: key.into() }
    }

    fn mac(&self) -> HmacSha256 {
        HmacSha256::new_from_slice(&self.key).expect("HMAC accepts keys of any length")
    }

    /// `base64url(json).base64url(hmac)`.
    pub fn sign(&self, claims: &TokenClaims) -> String {
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).expect("claims serialize"));
        let mut mac = self.mac();
        mac.update(payload.as_bytes());
        let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        format!("{payload}.{signature}")
    }

    /// The claims of a token whose signature is valid and which has not
    /// expired at `now` (Unix seconds), for the operation `op`.
    pub fn verify(&self, token: &str, op: &str, now: i64) -> Option<TokenClaims> {
        let (payload, signature) = token.split_once('.')?;
        let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
        let mut mac = self.mac();
        mac.update(payload.as_bytes());
        mac.verify_slice(&signature).ok()?;
        let claims: TokenClaims =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
        (claims.op == op && claims.expires_at > now).then_some(claims)
    }
}

/// Files on the local disk.
pub struct LocalFsObjectStore {
    root: PathBuf,
    signer: TokenSigner,
    /// Base URL clients use to reach this API, e.g. `http://localhost:8080`.
    public_url: String,
}

impl LocalFsObjectStore {
    pub fn new(root: impl Into<PathBuf>, signing_key: &[u8], public_url: &str) -> Self {
        Self {
            root: root.into(),
            signer: TokenSigner::new(signing_key),
            public_url: public_url.trim_end_matches('/').to_string(),
        }
    }

    pub fn signer(&self) -> &TokenSigner {
        &self.signer
    }

    /// Disk path of a key. Refuses anything but `a-z A-Z 0-9 . - _`
    /// segments, so a key can never climb out of the root.
    pub fn path_for(&self, key: &str) -> Result<PathBuf, AppError> {
        let mut path = self.root.clone();
        for segment in key.split('/') {
            let valid = !segment.is_empty()
                && !segment.starts_with('.')
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
            if !valid {
                return Err(AppError::BadRequest("Invalid storage key.".into()));
            }
            path.push(segment);
        }
        Ok(path)
    }

    fn expiry(ttl: Duration) -> (i64, chrono::DateTime<Utc>) {
        let expires_at = Utc::now() + chrono::Duration::from_std(ttl).unwrap_or_default();
        (expires_at.timestamp(), expires_at)
    }
}

fn io_error(error: std::io::Error) -> AppError {
    AppError::Internal(anyhow::Error::new(error).context("local storage"))
}

impl ObjectStore for LocalFsObjectStore {
    fn presign_put<'a>(
        &'a self,
        key: &'a str,
        content_type: &'a str,
        size_bytes: u64,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<PresignedRequest, AppError>> {
        Box::pin(async move {
            self.path_for(key)?;
            let (expires_unix, expires_at) = Self::expiry(ttl);
            let token = self.signer.sign(&TokenClaims {
                op: "put".into(),
                key: key.into(),
                size: Some(size_bytes),
                content_type: Some(content_type.into()),
                filename: None,
                inline: false,
                expires_at: expires_unix,
            });
            Ok(PresignedRequest {
                method: "PUT".into(),
                url: format!("{}/storage/upload/{token}", self.public_url),
                headers: vec![("Content-Type".into(), content_type.into())],
                expires_at,
            })
        })
    }

    fn presign_get<'a>(
        &'a self,
        key: &'a str,
        filename: &'a str,
        content_type: &'a str,
        inline: bool,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<String, AppError>> {
        Box::pin(async move {
            self.path_for(key)?;
            let (expires_unix, _) = Self::expiry(ttl);
            let token = self.signer.sign(&TokenClaims {
                op: "get".into(),
                key: key.into(),
                size: None,
                content_type: Some(content_type.into()),
                filename: Some(filename.into()),
                inline,
                expires_at: expires_unix,
            });
            Ok(format!("{}/storage/file/{token}", self.public_url))
        })
    }

    fn head<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<ObjectMeta>, AppError>> {
        Box::pin(async move {
            let path = self.path_for(key)?;
            let mut file = match tokio::fs::File::open(&path).await {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(io_error(error)),
            };
            let mut hasher = Sha256::new();
            let mut size = 0u64;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let read = file.read(&mut buffer).await.map_err(io_error)?;
                if read == 0 {
                    break;
                }
                size += read as u64;
                hasher.update(&buffer[..read]);
            }
            Ok(Some(ObjectMeta {
                size_bytes: size,
                sha256: Some(hex(&hasher.finalize())),
            }))
        })
    }

    fn read_prefix<'a>(
        &'a self,
        key: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, AppError>> {
        Box::pin(async move {
            let path = self.path_for(key)?;
            let file = match tokio::fs::File::open(&path).await {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(io_error(error)),
            };
            let mut bytes = Vec::with_capacity(max_bytes.min(64 * 1024));
            file.take(max_bytes as u64)
                .read_to_end(&mut bytes)
                .await
                .map_err(io_error)?;
            Ok(Some(bytes))
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let path = self.path_for(key)?;
            match tokio::fs::remove_file(&path).await {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(io_error(error)),
            }
        })
    }
}

/// Lowercase hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn plain_error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({ "error": { "code": code, "message": message } })),
    )
        .into_response()
}

/// `PUT /storage/upload/{token}`: stores the request body at the token's
/// key. The body must have exactly the signed size and content type; it is
/// written to a temporary file and moved into place only when complete.
pub(super) async fn upload(
    State(state): State<AppState>,
    UrlPath(token): UrlPath<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(store) = state.chat.local_storage.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(claims) = store.signer.verify(&token, "put", Utc::now().timestamp()) else {
        return plain_error(
            StatusCode::FORBIDDEN,
            "INVALID_UPLOAD_TOKEN",
            "This upload link is invalid or has expired: ask for a new one.",
        );
    };
    let expected_size = claims.size.unwrap_or(0);
    let sent_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if let Some(expected_type) = &claims.content_type
        && !sent_type.eq_ignore_ascii_case(expected_type)
    {
        return plain_error(
            StatusCode::BAD_REQUEST,
            "UPLOAD_MISMATCH",
            "Send the Content-Type header given with the upload ticket.",
        );
    }
    let path = match store.path_for(&claims.key) {
        Ok(path) => path,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    match write_body(&path, body, expected_size).await {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(WriteError::TooLarge) => plain_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "UPLOAD_MISMATCH",
            "The file is larger than declared.",
        ),
        Err(WriteError::SizeMismatch) => plain_error(
            StatusCode::BAD_REQUEST,
            "UPLOAD_MISMATCH",
            "The file size differs from the declared size.",
        ),
        Err(WriteError::Io(error)) => {
            tracing::error!(%error, "local storage upload failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

enum WriteError {
    TooLarge,
    SizeMismatch,
    Io(std::io::Error),
}

/// Streams `body` into `path` through `path.partial`, enforcing the size.
async fn write_body(path: &Path, body: Body, expected_size: u64) -> Result<(), WriteError> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(WriteError::Io)?;
    }
    let partial = path.with_extension("partial");
    let result = async {
        let mut file = tokio::fs::File::create(&partial)
            .await
            .map_err(WriteError::Io)?;
        let mut written = 0u64;
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| WriteError::Io(std::io::Error::other(error)))?;
            written += chunk.len() as u64;
            if written > expected_size {
                return Err(WriteError::TooLarge);
            }
            file.write_all(&chunk).await.map_err(WriteError::Io)?;
        }
        file.flush().await.map_err(WriteError::Io)?;
        if written != expected_size {
            return Err(WriteError::SizeMismatch);
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => tokio::fs::rename(&partial, path)
            .await
            .map_err(WriteError::Io),
        Err(error) => {
            let _ = tokio::fs::remove_file(&partial).await;
            Err(error)
        }
    }
}

/// `GET /storage/file/{token}`: serves the token's object. Scripts-capable
/// types (SVG, HTML...) are always downloads, never rendered inline.
pub(super) async fn download(
    State(state): State<AppState>,
    UrlPath(token): UrlPath<String>,
) -> Response {
    let Some(store) = state.chat.local_storage.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(claims) = store.signer.verify(&token, "get", Utc::now().timestamp()) else {
        return plain_error(
            StatusCode::FORBIDDEN,
            "INVALID_DOWNLOAD_TOKEN",
            "This download link is invalid or has expired.",
        );
    };
    let Ok(path) = store.path_for(&claims.key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(mut file) = tokio::fs::File::open(&path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let content_type = claims
        .content_type
        .clone()
        .unwrap_or_else(|| "application/octet-stream".into());
    let inline = claims.inline && !must_download(&content_type);
    let disposition = content_disposition(claims.filename.as_deref().unwrap_or("file"), inline);
    let stream = async_stream::stream! {
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            match file.read(&mut buffer).await {
                Ok(0) => break,
                Ok(read) => yield Ok::<Bytes, std::io::Error>(Bytes::copy_from_slice(&buffer[..read])),
                Err(error) => {
                    yield Err(error);
                    break;
                }
            }
        }
    };
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CACHE_CONTROL, "private, max-age=300".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

/// `Content-Disposition` with an ASCII fallback name and the exact UTF-8
/// name (RFC 6266 / RFC 8187).
pub fn content_disposition(filename: &str, inline: bool) -> String {
    let kind = if inline { "inline" } else { "attachment" };
    let ascii: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = filename
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("{kind}; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims(op: &str, expires_at: i64) -> TokenClaims {
        TokenClaims {
            op: op.into(),
            key: "ws/a/att/b/file.txt".into(),
            size: Some(5),
            content_type: Some("text/plain".into()),
            filename: None,
            inline: false,
            expires_at,
        }
    }

    #[test]
    fn tokens_are_signed_scoped_and_expire() {
        let signer = TokenSigner::new(b"secret".to_vec());
        let now = Utc::now().timestamp();
        let token = signer.sign(&claims("put", now + 60));
        assert_eq!(
            signer.verify(&token, "put", now),
            Some(claims("put", now + 60))
        );
        assert_eq!(signer.verify(&token, "get", now), None, "wrong operation");
        assert_eq!(signer.verify(&token, "put", now + 61), None, "expired");
        assert_eq!(
            TokenSigner::new(b"other".to_vec()).verify(&token, "put", now),
            None,
            "other key"
        );
        // Changing the payload (e.g. a bigger size) breaks the signature.
        let (_, signature) = token.split_once('.').unwrap();
        let mut forged = claims("put", now + 60);
        forged.size = Some(5_000_000);
        let forged_payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&forged).unwrap());
        assert_eq!(
            signer.verify(&format!("{forged_payload}.{signature}"), "put", now),
            None
        );
    }

    #[test]
    fn keys_cannot_escape_the_root() {
        let store = LocalFsObjectStore::new("root", b"k", "http://x");
        assert!(store.path_for("ws/1/att/2/report.pdf").is_ok());
        for bad in [
            "../etc/passwd",
            "ws//x",
            "/abs",
            "ws/..",
            "ws/a b",
            "ws/.hidden",
            "C:\\x",
        ] {
            assert!(store.path_for(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn content_disposition_escapes_names() {
        assert_eq!(
            content_disposition("rapport été.pdf", false),
            "attachment; filename=\"rapport__t_.pdf\"; filename*=UTF-8''rapport%20%C3%A9t%C3%A9.pdf"
        );
        assert!(content_disposition("a\"b", true).starts_with("inline; filename=\"a_b\""));
    }
}
