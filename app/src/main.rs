//! The Tinybooth desktop app: a small window (HTML/CSS/JS in `ui/`) on top of
//! the same [`Studio`] the CLI uses.

// Don't open a console window next to the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::{Manager, RunEvent, State, WindowEvent};
use tinybooth_core::{Status, Studio};

use crate::commands::{CmdResult, DeviceView, ReportView};

type SharedStudio = Arc<Studio>;

/// Run slow work (opening cameras, finishing files) off the UI thread, so the
/// window stays responsive and macOS can deliver its callbacks.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| format!("internal error: {e}"))?
}

#[tauri::command]
async fn list_devices(studio: State<'_, SharedStudio>) -> CmdResult<Vec<DeviceView>> {
    let studio = studio.inner().clone();
    blocking(move || commands::list_devices(&studio)).await
}

#[tauri::command]
fn default_folder() -> String {
    commands::default_folder()
}

#[tauri::command]
async fn start_recording(
    studio: State<'_, SharedStudio>,
    ids: Vec<String>,
    folder: String,
) -> CmdResult<String> {
    let studio = studio.inner().clone();
    blocking(move || commands::start_recording(&studio, &ids, &folder)).await
}

#[tauri::command]
async fn stop_recording(studio: State<'_, SharedStudio>) -> CmdResult<ReportView> {
    let studio = studio.inner().clone();
    blocking(move || commands::stop_recording(&studio)).await
}

#[tauri::command]
fn status(studio: State<'_, SharedStudio>) -> Status {
    studio.status()
}

#[tauri::command]
async fn select_devices(studio: State<'_, SharedStudio>, ids: Vec<String>) -> CmdResult<Vec<String>> {
    let studio = studio.inner().clone();
    blocking(move || commands::select_devices(&studio, &ids)).await
}

#[tauri::command]
fn preview(studio: State<'_, SharedStudio>, id: String) -> Option<String> {
    commands::preview(&studio, &id)
}

#[tauri::command]
async fn set_previews(studio: State<'_, SharedStudio>, on: bool) -> CmdResult<()> {
    let studio = studio.inner().clone();
    blocking(move || {
        studio.set_previews(on);
        Ok(())
    })
    .await
}

#[tauri::command]
fn reveal(path: String) -> CmdResult<()> {
    commands::reveal(&PathBuf::from(path))
}

/// If a recording is running when the user quits, finish the files first.
fn stop_then_exit(app: &tauri::AppHandle) {
    let studio = app.state::<SharedStudio>().inner().clone();
    let app = app.clone();
    std::thread::spawn(move || {
        let _ = studio.stop();
        app.exit(0);
    });
}

fn main() {
    // The app shows small camera previews; the CLI doesn't.
    let studio: SharedStudio = Arc::new(Studio::new(tinybooth_platform::backend()).with_previews(true));

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(studio)
        .invoke_handler(tauri::generate_handler![
            list_devices,
            default_folder,
            start_recording,
            stop_recording,
            status,
            select_devices,
            preview,
            set_previews,
            reveal
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<SharedStudio>().is_recording() {
                    api.prevent_close();
                    stop_then_exit(window.app_handle());
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("failed to start Tinybooth");

    app.run(|app, event| {
        if let RunEvent::ExitRequested { api, .. } = event {
            if app.state::<SharedStudio>().is_recording() {
                api.prevent_exit();
                stop_then_exit(app);
            }
        }
    });
}
