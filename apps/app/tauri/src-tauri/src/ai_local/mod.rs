//! On-device AI: run GGUF chat models locally on the device's accelerator.
//!
//! - [`hardware`]: what the machine has (GPUs, memory, CPU features).
//! - [`backend`]: which accelerator to use and how big a model fits.
//! - [`catalog`]: the built-in list of recommended models.
//! - [`models`]: model files on disk, download with resume + SHA-256.
//! - [`engine`]: the llama.cpp thread that loads a model and streams tokens.
//! - [`commands`]: the Tauri commands and events the UI uses.
//!
//! See `AI_LOCAL.md` at the crate root for the design and the UI contract.

pub mod backend;
pub mod catalog;
pub mod commands;
pub mod engine;
pub mod error;
pub mod hardware;
pub mod models;

use backend::BackendRecommendation;
use engine::{EngineEvent, EngineHandle, LoadedModelInfo};
use error::AiResult;
use hardware::HardwareProfile;
use models::ModelStore;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, Manager};

/// Event with one generated piece of text ([`engine::TokenEvent`]).
pub const EVENT_TOKEN: &str = "ai-local://token";
/// Event sent once when a chat request ends ([`engine::DoneEvent`]).
pub const EVENT_DONE: &str = "ai-local://done";
/// Event sent when a chat request fails ([`engine::ErrorEvent`]).
pub const EVENT_ERROR: &str = "ai-local://error";
/// Event with download progress ([`models::DownloadProgress`]).
pub const EVENT_DOWNLOAD_PROGRESS: &str = "ai-local://download-progress";

/// Cancel id of a model download, accepted by `ai_local_cancel`.
pub fn download_cancel_id(model_id: &str) -> String {
    format!("download:{model_id}")
}

/// Installs `ring` as the process-wide rustls crypto provider. reqwest is
/// built without a provider (the workspace avoids aws-lc-rs, a C library), so
/// this must run before the first HTTP client is created. Safe to call often.
// rustls 0.23.48 deprecates the `ring` provider (it lacks post-quantum key
// exchange). We keep it on purpose: it is the provider the whole workspace
// uses (services/api, sqlx) and it avoids aws-lc-rs's C build. Model
// downloads are public files whose integrity is checked by SHA-256 anyway.
#[allow(deprecated)]
pub fn install_crypto_provider() {
    // Fails only when a provider is already installed: fine.
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Shared state of the local AI runtime, managed by Tauri.
pub struct AiLocalState {
    app: AppHandle,
    store: ModelStore,
    http: reqwest::Client,
    /// Started on first model load, so llama.cpp costs nothing until used.
    engine: OnceLock<Result<EngineHandle, String>>,
    /// Cancel flags of running chats (by request id) and downloads
    /// (by `download:<model id>`).
    cancel_flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    /// Model ids being downloaded now (one download per model).
    downloads: Mutex<HashSet<String>>,
    loaded: Mutex<Option<LoadedModelInfo>>,
    hardware: OnceLock<(HardwareProfile, BackendRecommendation)>,
}

impl AiLocalState {
    /// Builds the state; models live in `<app data dir>/models`.
    pub fn new(app: &AppHandle) -> AiResult<Self> {
        install_crypto_provider();
        let data_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| error::AiLocalError::Io(std::io::Error::other(e.to_string())))?;
        let http = reqwest::Client::builder()
            .user_agent(concat!("lokkstep-desktop/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| error::AiLocalError::Download(e.to_string()))?;
        Ok(Self {
            app: app.clone(),
            store: ModelStore::new(data_dir.join("models")),
            http,
            engine: OnceLock::new(),
            cancel_flags: Arc::default(),
            downloads: Mutex::default(),
            loaded: Mutex::default(),
            hardware: OnceLock::new(),
        })
    }

    /// Hardware profile and recommendation, detected once per run.
    pub fn hardware(&self) -> &(HardwareProfile, BackendRecommendation) {
        self.hardware.get_or_init(|| {
            let profile = hardware::detect();
            let recommendation = backend::recommend(&profile, &backend::compiled_backends());
            (profile, recommendation)
        })
    }

    /// The engine thread, started on first use. Its events become Tauri events.
    fn engine(&self) -> AiResult<EngineHandle> {
        let started = self.engine.get_or_init(|| {
            let app = self.app.clone();
            let flags = Arc::clone(&self.cancel_flags);
            let sink: engine::EventSink = Arc::new(move |event| {
                // Emit failures mean the window is gone; nothing to do then.
                let _ = match event {
                    EngineEvent::Token(token) => app.emit(EVENT_TOKEN, token),
                    EngineEvent::Done(done) => {
                        lock(&flags).remove(&done.request_id);
                        app.emit(EVENT_DONE, done)
                    }
                    EngineEvent::Error(error) => {
                        lock(&flags).remove(&error.request_id);
                        app.emit(EVENT_ERROR, error)
                    }
                };
            });
            EngineHandle::spawn(sink).map_err(|e| e.to_string())
        });
        match started {
            Ok(handle) => Ok(handle.clone()),
            Err(_) if !cfg!(feature = "ai-cpu") => Err(error::AiLocalError::EngineNotBuilt),
            Err(message) => Err(error::AiLocalError::Engine(message.clone())),
        }
    }
}

/// Locks a mutex, recovering the data if a panicking thread poisoned it
/// (the maps here stay consistent across a panic).
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
