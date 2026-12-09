//! Attachments: the upload flow and its cleanup.
//!
//! 1. `createUpload` checks `attachments:upload`, the size limit and the
//!    blocklist, inserts a `pending` row and returns a presigned PUT
//!    (15 minutes).
//! 2. The client PUTs the bytes straight to the store.
//! 3. `completeUpload` checks the stored size against the declared one
//!    (UPLOAD_MISMATCH), reads image dimensions from the header, and marks
//!    the attachment `ready`.
//! 4. `sendMessage` attaches only `ready` files uploaded by the author and
//!    not attached elsewhere.
//!
//! Download URLs live 5 minutes and are only produced for someone who may
//! read the message's conversation (or the uploader, before attaching).
//! [`cleanup_attachments`] removes uploads never used within 24 hours and
//! the objects of deleted attachments.

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    ChatService, events,
    model::{ATTACHMENT_COLUMNS, AttachmentRow, AttachmentStatus},
    permissions::ChatPermission,
    rules::{is_blocked_upload, must_download, safe_file_name},
};
use crate::{
    AppError,
    auth::Viewer,
    storage::{ObjectStore, PresignedRequest, image_dimensions},
};

/// Lifetime of an upload ticket.
pub const UPLOAD_TTL: Duration = Duration::from_secs(15 * 60);
/// Lifetime of a download URL.
pub const DOWNLOAD_TTL: Duration = Duration::from_secs(5 * 60);
/// Unused uploads are removed after this long.
pub const UNUSED_UPLOAD_HOURS: i64 = 24;
/// Bytes read to find image dimensions.
const IMAGE_HEADER_BYTES: usize = 64 * 1024;

fn validation(code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Validation {
        code,
        message: message.into(),
    }
}

fn attachment_not_found() -> AppError {
    AppError::NotFound("Attachment not found.".into())
}

/// Storage key of an attachment: built only from ids and a sanitised name.
pub fn storage_key(workspace_id: Uuid, attachment_id: Uuid, filename: &str) -> String {
    format!(
        "ws/{workspace_id}/att/{attachment_id}/{}",
        safe_file_name(filename)
    )
}

impl ChatService<'_> {
    fn store(&self) -> Result<&Arc<dyn ObjectStore>, AppError> {
        self.runtime.storage.as_ref().ok_or_else(|| {
            validation(
                "STORAGE_NOT_CONFIGURED",
                "File uploads are not configured on this server.",
            )
        })
    }

    async fn find_attachment(&self, attachment_id: Uuid) -> Result<AttachmentRow, AppError> {
        sqlx::query_as(&format!(
            "SELECT {ATTACHMENT_COLUMNS} FROM attachments a WHERE a.id = $1"
        ))
        .bind(attachment_id)
        .fetch_optional(self.db)
        .await?
        .ok_or_else(attachment_not_found)
    }

    /// Starts an upload: a pending attachment and where to PUT the bytes.
    pub async fn create_upload(
        &self,
        viewer: &Viewer,
        workspace_id: Uuid,
        filename: &str,
        content_type: &str,
        size_bytes: i64,
    ) -> Result<(AttachmentRow, PresignedRequest), AppError> {
        self.require(viewer, workspace_id, ChatPermission::AttachmentsUpload)
            .await?;
        let store = self.store()?.clone();
        let filename = filename.trim();
        let content_type = content_type.trim().to_ascii_lowercase();
        if filename.is_empty()
            || filename.chars().count() > 255
            || filename.chars().any(char::is_control)
        {
            return Err(AppError::BadRequest(
                "The file name must have 1 to 255 characters and no control characters.".into(),
            ));
        }
        if content_type.is_empty() || content_type.len() > 255 || !content_type.contains('/') {
            return Err(AppError::BadRequest(
                "Give the file's MIME type, like image/png.".into(),
            ));
        }
        if size_bytes <= 0 {
            return Err(AppError::BadRequest("The file is empty.".into()));
        }
        if size_bytes as u64 > self.runtime.attachment_max_bytes {
            return Err(validation(
                "UPLOAD_TOO_LARGE",
                format!(
                    "Files are limited to {} MB.",
                    self.runtime.attachment_max_bytes / (1024 * 1024)
                ),
            ));
        }
        if is_blocked_upload(filename, &content_type) {
            return Err(validation(
                "CONTENT_TYPE_BLOCKED",
                "Executable files cannot be shared.",
            ));
        }
        let id = Uuid::now_v7();
        let key = storage_key(workspace_id, id, filename);
        let attachment: AttachmentRow = sqlx::query_as(&format!(
            "INSERT INTO attachments AS a (id, workspace_id, uploader_id, storage_key, filename, content_type, declared_size)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             RETURNING {ATTACHMENT_COLUMNS}"
        ))
        .bind(id)
        .bind(workspace_id)
        .bind(&viewer.user_id)
        .bind(&key)
        .bind(filename)
        .bind(&content_type)
        .bind(size_bytes)
        .fetch_one(self.db)
        .await?;
        let ticket = store
            .presign_put(&key, &content_type, size_bytes as u64, UPLOAD_TTL)
            .await?;
        Ok((attachment, ticket))
    }

    /// Confirms an upload once the bytes are stored.
    pub async fn complete_upload(
        &self,
        viewer: &Viewer,
        attachment_id: Uuid,
    ) -> Result<AttachmentRow, AppError> {
        let store = self.store()?.clone();
        let attachment = self.find_attachment(attachment_id).await?;
        if attachment.uploader_id.as_deref() != Some(viewer.user_id.as_str()) {
            return Err(attachment_not_found());
        }
        match attachment.status {
            AttachmentStatus::Ready => return Ok(attachment),
            AttachmentStatus::Pending => {}
            _ => return Err(attachment_not_found()),
        }
        let Some(meta) = store.head(&attachment.storage_key).await? else {
            return Err(validation(
                "UPLOAD_MISMATCH",
                "The file was not uploaded yet: send it to the upload URL first.",
            ));
        };
        if meta.size_bytes != attachment.declared_size as u64 {
            return Err(validation(
                "UPLOAD_MISMATCH",
                "The stored file size differs from the declared size: upload it again.",
            ));
        }
        let (width, height) = if attachment.content_type.starts_with("image/") {
            store
                .read_prefix(&attachment.storage_key, IMAGE_HEADER_BYTES)
                .await?
                .and_then(|bytes| image_dimensions(&bytes))
                .map(|(w, h)| (Some(w as i32), Some(h as i32)))
                .unwrap_or((None, None))
        } else {
            (None, None)
        };
        let mut tx = self.db.begin().await?;
        let ready: AttachmentRow = sqlx::query_as(&format!(
            "UPDATE attachments a
                SET status = 'ready', size_bytes = $2, sha256 = $3, width = $4, height = $5, ready_at = now()
              WHERE a.id = $1 AND a.status = 'pending'
             RETURNING {ATTACHMENT_COLUMNS}"
        ))
        .bind(attachment_id)
        .bind(meta.size_bytes as i64)
        .bind(&meta.sha256)
        .bind(width)
        .bind(height)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(attachment_not_found)?;
        let event = events::record(
            &mut tx,
            ready.workspace_id,
            events::ATTACHMENT_UPLOADED,
            json!({ "attachmentId": ready.id, "uploaderId": viewer.user_id, "sizeBytes": ready.size_bytes }),
        )
        .await?;
        tx.commit().await?;
        self.publish(vec![event]).await;
        Ok(ready)
    }

    /// Deletes one of the viewer's uploads that is not attached to a message.
    pub async fn delete_attachment(
        &self,
        viewer: &Viewer,
        attachment_id: Uuid,
    ) -> Result<Uuid, AppError> {
        let attachment = self.find_attachment(attachment_id).await?;
        if attachment.uploader_id.as_deref() != Some(viewer.user_id.as_str()) {
            return Err(validation(
                "ATTACHMENT_NOT_OWNED",
                "You can only delete your own uploads.",
            ));
        }
        let mut tx = self.db.begin().await?;
        let attached: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM message_attachments WHERE attachment_id = $1)",
        )
        .bind(attachment_id)
        .fetch_one(&mut *tx)
        .await?;
        if attached {
            return Err(validation(
                "ATTACHMENT_IN_USE",
                "This file is attached to a message: delete the message instead.",
            ));
        }
        sqlx::query("UPDATE attachments SET status = 'deleted', deleted_at = now() WHERE id = $1")
            .bind(attachment_id)
            .execute(&mut *tx)
            .await?;
        let event = events::record(
            &mut tx,
            attachment.workspace_id,
            events::ATTACHMENT_DELETED,
            json!({ "attachmentId": attachment_id, "deletedBy": viewer.user_id }),
        )
        .await?;
        tx.commit().await?;
        if let Some(store) = &self.runtime.storage
            && let Err(error) = store.delete(&attachment.storage_key).await
        {
            tracing::warn!(%error, "could not delete a stored file; the cleanup job retries");
        }
        self.publish(vec![event]).await;
        Ok(attachment_id)
    }

    /// Short-lived download URL of a ready attachment. Callers check that
    /// the viewer may read it first. Scripts-capable types never render
    /// inline.
    pub async fn download_url(
        &self,
        attachment: &AttachmentRow,
        inline: bool,
    ) -> Result<Option<String>, AppError> {
        let Some(store) = &self.runtime.storage else {
            return Ok(None);
        };
        if attachment.status != AttachmentStatus::Ready {
            return Ok(None);
        }
        let inline = inline && !must_download(&attachment.content_type);
        Ok(Some(
            store
                .presign_get(
                    &attachment.storage_key,
                    &attachment.filename,
                    &attachment.content_type,
                    inline,
                    DOWNLOAD_TTL,
                )
                .await?,
        ))
    }
}

/// Removes uploads never attached within 24 hours of `now` (pending or
/// ready), and the stored objects of deleted attachments. Returns how many
/// attachments were cleaned. Run periodically by the server.
pub async fn cleanup_attachments(
    pool: &PgPool,
    store: Option<&dyn ObjectStore>,
    now: DateTime<Utc>,
) -> Result<u64, AppError> {
    let cutoff = now - chrono::Duration::hours(UNUSED_UPLOAD_HOURS);
    let expired: Vec<(Uuid, String)> = sqlx::query_as(
        "UPDATE attachments a SET status = 'deleted', deleted_at = $2
          WHERE a.status IN ('pending', 'ready') AND a.created_at < $1
            AND NOT EXISTS (SELECT 1 FROM message_attachments ma WHERE ma.attachment_id = a.id)
         RETURNING a.id, a.storage_key",
    )
    .bind(cutoff)
    .bind(now)
    .fetch_all(pool)
    .await?;
    let Some(store) = store else {
        return Ok(expired.len() as u64);
    };
    // Objects of every deleted attachment (expired just now or deleted by
    // people); deleting a missing object is not an error, so this is safe
    // to repeat. Bounded per run.
    let deleted_keys: Vec<String> = sqlx::query_scalar(
        "SELECT storage_key FROM attachments WHERE status = 'deleted' ORDER BY deleted_at DESC LIMIT 1000",
    )
    .fetch_all(pool)
    .await?;
    for key in deleted_keys {
        if let Err(error) = store.delete(&key).await {
            tracing::warn!(%error, key, "could not delete a stored file");
        }
    }
    Ok(expired.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_keys_are_built_from_ids_and_safe_names() {
        let workspace = Uuid::now_v7();
        let attachment = Uuid::now_v7();
        assert_eq!(
            storage_key(workspace, attachment, "../../Q3 report.pdf"),
            format!("ws/{workspace}/att/{attachment}/_.._Q3_report.pdf")
        );
    }
}
