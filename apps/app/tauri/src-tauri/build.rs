// Declares the app's own commands so Tauri generates an `allow-<command>`
// permission for each; windows may only call the ones their capability lists
// (see capabilities/default.json and permissions/ai-local.toml).
const APP_COMMANDS: &[&str] = &[
    "ai_local_hardware",
    "ai_local_models",
    "ai_local_download_model",
    "ai_local_delete_model",
    "ai_local_load_model",
    "ai_local_unload_model",
    "ai_local_chat",
    "ai_local_cancel",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(APP_COMMANDS)),
    )
    .expect("failed to run tauri-build");
}
