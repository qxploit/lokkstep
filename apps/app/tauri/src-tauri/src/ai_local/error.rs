//! Errors returned by the on-device AI commands.
//!
//! Every error reaches the TypeScript side as `{ code, message }` so the UI can
//! branch on a stable `code` (snake_case) and show `message` to the user.

use serde::{Serialize, Serializer, ser::SerializeStruct};

/// Everything that can go wrong in the local AI runtime.
#[derive(Debug, thiserror::Error)]
pub enum AiLocalError {
    /// The app was compiled without any inference backend
    /// (`--no-default-features` without an `ai-*` feature).
    #[error(
        "this build has no local AI engine; rebuild with the `ai-cpu` feature (or a GPU feature)"
    )]
    EngineNotBuilt,

    /// The caller asked for a backend this build was not compiled with,
    /// or whose device is missing on this machine.
    #[error("backend `{backend}` is not available: {reason}")]
    BackendUnavailable { backend: String, reason: String },

    /// The model id is not in the catalog.
    #[error("unknown model `{0}`")]
    UnknownModel(String),

    /// The model is in the catalog but its file has not been downloaded yet.
    #[error("model `{0}` is not downloaded")]
    ModelNotDownloaded(String),

    /// A download for this model is already running.
    #[error("model `{0}` is already downloading")]
    DownloadInProgress(String),

    /// The downloaded file does not match the catalog's SHA-256.
    #[error("checksum mismatch for `{model_id}`: expected {expected}, got {actual}")]
    ChecksumMismatch {
        model_id: String,
        expected: String,
        actual: String,
    },

    /// The download was cancelled by the user.
    #[error("download of `{0}` was cancelled")]
    DownloadCancelled(String),

    /// HTTP or network failure while downloading.
    #[error("download failed: {0}")]
    Download(String),

    /// No model is loaded, so chat cannot run.
    #[error("no model is loaded; call ai_local_load_model first")]
    NoModelLoaded,

    /// The inference engine failed (model load, context creation, decoding).
    #[error("inference engine error: {0}")]
    Engine(String),

    /// The request itself is invalid (empty messages, bad option values).
    #[error("invalid request: {0}")]
    InvalidRequest(String),

    /// Filesystem error (app data dir, model files).
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
}

impl AiLocalError {
    /// Stable machine-readable code sent to the UI.
    pub fn code(&self) -> &'static str {
        match self {
            Self::EngineNotBuilt => "engine_not_built",
            Self::BackendUnavailable { .. } => "backend_unavailable",
            Self::UnknownModel(_) => "unknown_model",
            Self::ModelNotDownloaded(_) => "model_not_downloaded",
            Self::DownloadInProgress(_) => "download_in_progress",
            Self::ChecksumMismatch { .. } => "checksum_mismatch",
            Self::DownloadCancelled(_) => "download_cancelled",
            Self::Download(_) => "download_failed",
            Self::NoModelLoaded => "no_model_loaded",
            Self::Engine(_) => "engine_error",
            Self::InvalidRequest(_) => "invalid_request",
            Self::Io(_) => "io_error",
        }
    }
}

/// Tauri needs command errors to be `Serialize`; we send `{ code, message }`.
impl Serialize for AiLocalError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("AiLocalError", 2)?;
        state.serialize_field("code", self.code())?;
        state.serialize_field("message", &self.to_string())?;
        state.end()
    }
}

pub type AiResult<T> = Result<T, AiLocalError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_as_code_and_message() {
        let json = serde_json::to_value(AiLocalError::UnknownModel("x".into())).unwrap();
        assert_eq!(json["code"], "unknown_model");
        assert_eq!(json["message"], "unknown model `x`");
    }
}
