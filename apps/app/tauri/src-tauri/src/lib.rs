//! Lokkstep desktop shell (Tauri 2), plus the on-device AI runtime
//! (`ai_local`, see AI_LOCAL.md).

pub mod ai_local;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }
            // Local AI state: cheap to create; detection, downloads and the
            // llama.cpp engine only start when a command asks for them.
            app.manage(ai_local::AiLocalState::new(app.handle())?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ai_local::commands::ai_local_hardware,
            ai_local::commands::ai_local_models,
            ai_local::commands::ai_local_download_model,
            ai_local::commands::ai_local_delete_model,
            ai_local::commands::ai_local_load_model,
            ai_local::commands::ai_local_unload_model,
            ai_local::commands::ai_local_chat,
            ai_local::commands::ai_local_cancel,
        ])
        .run(tauri::generate_context!())
        .expect("error while building tauri application");
}
