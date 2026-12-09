//! Where uploaded files live: the [`ObjectStore`] abstraction.
//!
//! Clients never send file bytes through GraphQL. They ask for an upload
//! ticket (a short-lived presigned URL), PUT the bytes straight to the
//! store, then confirm; downloads use short-lived presigned URLs too. One
//! implementation per backend:
//!
//! - [`local::LocalFsObjectStore`] (`STORAGE_BACKEND=local`): files on the
//!   API's disk, for development and tests. The API itself serves the signed
//!   `PUT /storage/upload/{token}` and `GET /storage/file/{token}` routes
//!   ([`router`]).
//! - An S3-compatible store (AWS, LocalStack, MinIO) comes later behind the
//!   same trait; nothing outside this module changes then.
//!
//! Without a backend, upload mutations answer `STORAGE_NOT_CONFIGURED` and
//! chat works without files.

pub mod local;

use std::time::Duration;

use axum::{
    Router,
    routing::{get, put},
};
use chrono::{DateTime, Utc};
use futures_util::future::BoxFuture;

use crate::{AppError, AppState};

/// How a client must send a direct upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresignedRequest {
    /// HTTP method, `PUT`.
    pub method: String,
    pub url: String,
    /// Headers the client must send exactly as given (they are signed).
    pub headers: Vec<(String, String)>,
    pub expires_at: DateTime<Utc>,
}

/// What the store knows about a stored object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectMeta {
    pub size_bytes: u64,
    /// Hex SHA-256 of the content, when the backend can tell.
    pub sha256: Option<String>,
}

/// One storage backend. Keys look like `ws/{workspace}/att/{id}/{file}` and
/// are always built by the server, never taken from user input.
pub trait ObjectStore: Send + Sync {
    /// URL and headers for a direct client upload with an exact size and type.
    fn presign_put<'a>(
        &'a self,
        key: &'a str,
        content_type: &'a str,
        size_bytes: u64,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<PresignedRequest, AppError>>;

    /// Short-lived download URL. `inline = false` forces
    /// `Content-Disposition: attachment`.
    fn presign_get<'a>(
        &'a self,
        key: &'a str,
        filename: &'a str,
        content_type: &'a str,
        inline: bool,
        ttl: Duration,
    ) -> BoxFuture<'a, Result<String, AppError>>;

    /// Size and checksum of a stored object, `None` if it is missing.
    fn head<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<ObjectMeta>, AppError>>;

    /// The first `max_bytes` bytes of an object (image headers for the
    /// inspector), `None` if it is missing.
    fn read_prefix<'a>(
        &'a self,
        key: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, AppError>>;

    /// Removes an object. Deleting a missing object is not an error.
    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), AppError>>;
}

/// Routes of the local backend (signed upload and download). They answer
/// 404 when the local backend is not the one configured.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/storage/upload/{token}", put(local::upload))
        .route("/storage/file/{token}", get(local::download))
}

/// Width and height read from the header of a PNG, GIF, JPEG or WebP
/// image, or `None` for other formats. Reads only the first bytes, never
/// decodes the image.
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let be16 = |b: &[u8], i: usize| -> Option<u32> {
        Some(u32::from(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?])))
    };
    let le16 = |b: &[u8], i: usize| -> Option<u32> {
        Some(u32::from(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?])))
    };
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
        let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
        return Some((width, height));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some((le16(bytes, 6)?, le16(bytes, 8)?));
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return match bytes.get(12..16)? {
            b"VP8X" => {
                let size = bytes.get(24..30)?;
                let width = 1 + u32::from_le_bytes([size[0], size[1], size[2], 0]);
                let height = 1 + u32::from_le_bytes([size[3], size[4], size[5], 0]);
                Some((width, height))
            }
            b"VP8 " => Some((le16(bytes, 26)? & 0x3FFF, le16(bytes, 28)? & 0x3FFF)),
            b"VP8L" => {
                let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
                Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
            }
            _ => None,
        };
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        // Walk the JPEG segments until a start-of-frame marker.
        let mut index = 2;
        while index + 9 < bytes.len() {
            if bytes[index] != 0xFF {
                return None;
            }
            let marker = bytes[index + 1];
            let length = be16(bytes, index + 2)? as usize;
            let is_start_of_frame =
                matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
            if is_start_of_frame {
                return Some((be16(bytes, index + 7)?, be16(bytes, index + 5)?));
            }
            index += 2 + length;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_image_dimensions_from_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        assert_eq!(image_dimensions(&png), Some((640, 480)));

        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[0x20, 0x03, 0x58, 0x02]);
        assert_eq!(image_dimensions(&gif), Some((800, 600)));

        // SOI, an APP0 segment of length 4, then SOF0 with 1080 x 1920.
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x07,
            0x80, 0x04, 0x38, 0x03, 0x00, 0x00,
        ];
        assert_eq!(image_dimensions(&jpeg), Some((1080, 1920)));

        assert_eq!(image_dimensions(b"%PDF-1.7"), None);
        assert_eq!(image_dimensions(b"\x89PNG\r\n\x1a\n"), None, "truncated");
    }
}
