//! Tauri commands of the local AI runtime. The UI calls them with
//! `invoke("ai_local_...", { camelCaseArgs })`; see `AI_LOCAL.md` for the
//! full contract. Errors arrive as `{ code, message }`.

use super::backend::{Backend, BackendRecommendation};
use super::catalog::{self, CatalogModel, ModelFit};
use super::engine::{ChatJob, ChatMessage, ChatOptions, LoadJob, LoadedModelInfo};
use super::error::{AiLocalError, AiResult};
use super::hardware::HardwareProfile;
use super::models::{self, InstallState};
use super::{AiLocalState, EVENT_DOWNLOAD_PROGRESS, download_cancel_id, lock};
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Emitter, State};

/// Answer of `ai_local_hardware`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareReport {
    pub profile: HardwareProfile,
    pub recommendation: BackendRecommendation,
}

/// One row of `ai_local_models`: the catalog entry plus its state here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    #[serde(flatten)]
    pub model: CatalogModel,
    #[serde(flatten)]
    pub install: InstallState,
    pub downloading: bool,
    /// Whether it is the loaded model.
    pub loaded: bool,
    /// How it fits this machine: "gpu", "cpu" or "too_large".
    pub fit: ModelFit,
}

fn model_entry(state: &AiLocalState, model: CatalogModel) -> ModelEntry {
    let (_, recommendation) = state.hardware();
    let fit = catalog::classify_fit(
        &model,
        recommendation.max_gpu_resident_model_bytes,
        recommendation.max_model_bytes,
    );
    let downloading = lock(&state.downloads).contains(&model.id);
    let loaded = lock(&state.loaded)
        .as_ref()
        .is_some_and(|info| info.model_id == model.id);
    ModelEntry {
        install: state.store.install_state(&model),
        model,
        downloading,
        loaded,
        fit,
    }
}

fn find_model(model_id: &str) -> AiResult<CatalogModel> {
    catalog::find_model(model_id).ok_or_else(|| AiLocalError::UnknownModel(model_id.to_string()))
}

/// Hardware profile and the recommended backend / model size limits.
#[tauri::command]
pub async fn ai_local_hardware(state: State<'_, AiLocalState>) -> AiResult<HardwareReport> {
    let (profile, recommendation) = state.hardware().clone();
    Ok(HardwareReport {
        profile,
        recommendation,
    })
}

/// The catalog with install state, fit and loaded flag for each model.
#[tauri::command]
pub async fn ai_local_models(state: State<'_, AiLocalState>) -> AiResult<Vec<ModelEntry>> {
    Ok(catalog::builtin_catalog()
        .into_iter()
        .map(|model| model_entry(&state, model))
        .collect())
}

/// Downloads a catalog model (resuming a partial download) and verifies its
/// SHA-256. Resolves when the file is ready; progress arrives as
/// `ai-local://download-progress`. Cancel with
/// `ai_local_cancel({ requestId: "download:<modelId>" })`.
#[tauri::command]
pub async fn ai_local_download_model(
    app: tauri::AppHandle,
    state: State<'_, AiLocalState>,
    model_id: String,
) -> AiResult<ModelEntry> {
    let model = find_model(&model_id)?;
    if !lock(&state.downloads).insert(model_id.clone()) {
        return Err(AiLocalError::DownloadInProgress(model_id));
    }
    let cancel_id = download_cancel_id(&model_id);
    let cancel = Arc::new(AtomicBool::new(false));
    lock(&state.cancel_flags).insert(cancel_id.clone(), Arc::clone(&cancel));

    let result = models::download_model(
        &state.http,
        &state.store,
        &model,
        &model.download_url(),
        cancel,
        |progress| {
            let _ = app.emit(EVENT_DOWNLOAD_PROGRESS, progress);
        },
    )
    .await;

    lock(&state.cancel_flags).remove(&cancel_id);
    lock(&state.downloads).remove(&model_id);
    result?;
    Ok(model_entry(&state, model))
}

/// Deletes a model's file (and partial download). Unloads it first if it is
/// the loaded model. Returns whether anything was deleted.
#[tauri::command]
pub async fn ai_local_delete_model(
    state: State<'_, AiLocalState>,
    model_id: String,
) -> AiResult<bool> {
    let model = find_model(&model_id)?;
    if lock(&state.downloads).contains(&model_id) {
        return Err(AiLocalError::DownloadInProgress(model_id));
    }
    let is_loaded = lock(&state.loaded)
        .as_ref()
        .is_some_and(|info| info.model_id == model_id);
    if is_loaded {
        unload(&state).await?;
    }
    state.store.delete(&model)
}

/// Stops running chats (the engine runs one request at a time, so a pending
/// load would otherwise wait for them).
fn cancel_all_chats(state: &AiLocalState) {
    for (id, flag) in lock(&state.cancel_flags).iter() {
        if !id.starts_with("download:") {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

async fn unload(state: &AiLocalState) -> AiResult<()> {
    cancel_all_chats(state);
    if let Some(Ok(engine)) = state.engine.get() {
        let engine = engine.clone();
        tauri::async_runtime::spawn_blocking(move || engine.unload_blocking())
            .await
            .map_err(|e| AiLocalError::Engine(e.to_string()))??;
    }
    *lock(&state.loaded) = None;
    Ok(())
}

/// Loads a downloaded model (unloading the current one). `backend` forces a
/// backend ("cpu", "metal", "cuda", "vulkan", "rocm"); by default the
/// recommended one is used and a missing GPU falls back to the CPU.
/// `contextSize` overrides the context length in tokens.
#[tauri::command]
pub async fn ai_local_load_model(
    state: State<'_, AiLocalState>,
    model_id: String,
    backend: Option<Backend>,
    context_size: Option<u32>,
) -> AiResult<LoadedModelInfo> {
    let model = find_model(&model_id)?;
    if !state.store.install_state(&model).installed {
        return Err(AiLocalError::ModelNotDownloaded(model_id));
    }
    let (profile, recommendation) = state.hardware().clone();
    if let Some(requested) = backend
        && !recommendation.compiled_backends.contains(&requested)
    {
        return Err(AiLocalError::BackendUnavailable {
            backend: format!("{requested:?}"),
            reason: format!(
                "this build was not compiled with it; rebuild with `--features {}` (needs {})",
                requested.cargo_feature(),
                requested.build_requirement()
            ),
        });
    }
    // Refuse models that would push the machine into swapping.
    let memory_limit = (profile.total_memory_bytes.unwrap_or(u64::MAX) / 10 * 9)
        .saturating_add(recommendation.max_gpu_resident_model_bytes);
    if model.size_bytes > memory_limit {
        return Err(AiLocalError::InvalidRequest(format!(
            "{} needs more memory than this device has",
            model.name
        )));
    }

    let engine = state.engine()?;
    cancel_all_chats(&state);
    *lock(&state.loaded) = None;
    let job = LoadJob {
        model_id,
        path: state.store.model_path(&model),
        size_bytes: model.size_bytes,
        backend: backend.unwrap_or(recommendation.backend),
        explicit: backend.is_some(),
        recommendation,
        context_size,
    };
    let info = tauri::async_runtime::spawn_blocking(move || engine.load_blocking(job))
        .await
        .map_err(|e| AiLocalError::Engine(e.to_string()))??;
    *lock(&state.loaded) = Some(info.clone());
    Ok(info)
}

/// Unloads the current model and frees its memory.
#[tauri::command]
pub async fn ai_local_unload_model(state: State<'_, AiLocalState>) -> AiResult<()> {
    unload(&state).await
}

/// Starts a chat completion on the loaded model and returns its request id at
/// once. Text streams as `ai-local://token`, then exactly one
/// `ai-local://done` or `ai-local://error` with the same `requestId`.
#[tauri::command]
pub async fn ai_local_chat(
    state: State<'_, AiLocalState>,
    messages: Vec<ChatMessage>,
    options: Option<ChatOptions>,
) -> AiResult<String> {
    if messages.is_empty() {
        return Err(AiLocalError::InvalidRequest("messages is empty".into()));
    }
    if let Some(bad) = messages
        .iter()
        .find(|m| !matches!(m.role.as_str(), "system" | "user" | "assistant"))
    {
        return Err(AiLocalError::InvalidRequest(format!(
            "unknown role `{}` (use system, user or assistant)",
            bad.role
        )));
    }
    if lock(&state.loaded).is_none() {
        return Err(AiLocalError::NoModelLoaded);
    }
    let engine = state.engine()?;
    let request_id = uuid::Uuid::new_v4().to_string();
    let cancel = Arc::new(AtomicBool::new(false));
    lock(&state.cancel_flags).insert(request_id.clone(), Arc::clone(&cancel));
    let queued = engine.chat(ChatJob {
        request_id: request_id.clone(),
        messages,
        options: options.unwrap_or_default(),
        cancel,
    });
    if let Err(e) = queued {
        lock(&state.cancel_flags).remove(&request_id);
        return Err(e);
    }
    Ok(request_id)
}

/// Cancels a chat (by its request id) or a download (`download:<modelId>`).
/// Returns false when nothing with that id is running.
#[tauri::command]
pub async fn ai_local_cancel(state: State<'_, AiLocalState>, request_id: String) -> AiResult<bool> {
    Ok(match lock(&state.cancel_flags).get(&request_id) {
        Some(flag) => {
            flag.store(true, Ordering::Relaxed);
            true
        }
        None => false,
    })
}
