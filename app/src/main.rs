//! The Tinybooth desktop app: a small window (HTML/CSS/JS in `ui/`) on top of
//! the same [`Studio`] the CLI uses.

// Don't open a console window next to the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::{Emitter, Manager, RunEvent, State, WindowEvent};
use tinybooth_core::profile::config_dir;
use tinybooth_core::{DeviceKind, Permission, ProfileStore, SettingsStore, Status, Studio, VideoMode};

use crate::commands::{CmdResult, DeviceView, ProfilesView, ReportView, SettingsView};

type SharedStudio = Arc<Studio>;
/// The lock makes profile edits happen one at a time.
type SharedProfiles = Arc<Mutex<ProfileStore>>;

/// Run a profile command off the UI thread, holding the profile lock.
async fn with_profiles<T: Send + 'static>(
    studio: &State<'_, SharedStudio>,
    profiles: &State<'_, SharedProfiles>,
    work: impl FnOnce(&Studio, &ProfileStore) -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    let studio = studio.inner().clone();
    let profiles = profiles.inner().clone();
    blocking(move || {
        let store = profiles.lock().unwrap_or_else(|p| p.into_inner());
        work(&studio, &store)
    })
    .await
}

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
async fn start_recording(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
) -> CmdResult<String> {
    with_profiles(&studio, &profiles, commands::start_recording).await
}

#[tauri::command]
async fn profiles_state(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, commands::profiles_state).await
}

#[tauri::command]
async fn switch_profile(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    name: String,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::switch_profile(s, p, &name)
    })
    .await
}

#[tauri::command]
async fn create_profile(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    name: String,
    duplicate: bool,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::create_profile(s, p, &name, duplicate)
    })
    .await
}

#[tauri::command]
async fn rename_profile(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    name: String,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::rename_profile(s, p, &name)
    })
    .await
}

#[tauri::command]
async fn delete_profile(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, commands::delete_profile).await
}

#[tauri::command]
async fn set_input(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    id: String,
    on: Option<bool>,
    name: Option<String>,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::set_input(s, p, &id, on, name)
    })
    .await
}

#[tauri::command]
async fn forget_input(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    kind: DeviceKind,
    device_id: String,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::forget_input(s, p, kind, &device_id)
    })
    .await
}

#[tauri::command]
async fn set_folder(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    folder: String,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::set_folder(s, p, &folder)
    })
    .await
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
async fn select_devices(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    ids: Vec<String>,
) -> CmdResult<Vec<String>> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::select_devices(s, p, &ids)
    })
    .await
}

/// Add a connected device to the current profile, switched on.
#[tauri::command]
async fn add_input(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    id: String,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| commands::add_input(s, p, &id)).await
}

/// Record a camera at a chosen resolution and frame rate (`null` = auto).
#[tauri::command]
async fn set_camera_mode(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    id: String,
    mode: Option<VideoMode>,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::set_camera_mode(s, p, &id, mode)
    })
    .await
}

/// Record (or not) a camera's own microphone with its video.
#[tauri::command]
async fn set_camera_audio(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    id: String,
    audio: bool,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::set_camera_audio(s, p, &id, audio)
    })
    .await
}

#[tauri::command]
fn preview(studio: State<'_, SharedStudio>, id: String) -> Option<String> {
    commands::preview(&studio, &id)
}

/// Screenshots can take a moment, so this runs off the main thread.
#[tauri::command]
async fn screen_thumbnail(studio: State<'_, SharedStudio>, id: String) -> CmdResult<Option<String>> {
    let studio = studio.inner().clone();
    blocking(move || Ok(commands::screen_thumbnail(&studio, &id))).await
}

#[tauri::command]
async fn app_icon(studio: State<'_, SharedStudio>, id: String) -> CmdResult<Option<String>> {
    let studio = studio.inner().clone();
    blocking(move || Ok(commands::app_icon(&studio, &id))).await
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

/// Move a finished take to the Trash (after the user confirmed in the UI).
#[tauri::command]
async fn delete_take(studio: State<'_, SharedStudio>, path: String) -> CmdResult<()> {
    let studio = studio.inner().clone();
    blocking(move || commands::delete_take(&studio, &PathBuf::from(path), commands::move_to_trash)).await
}

/// Permission for each kind of input (no prompts).
#[tauri::command]
fn permissions(studio: State<'_, SharedStudio>) -> commands::PermissionsView {
    commands::permissions(&studio)
}

/// "Allow access": ask macOS, or open the right page of System Settings.
#[tauri::command]
async fn allow_access(studio: State<'_, SharedStudio>, kind: DeviceKind) -> CmdResult<Permission> {
    let studio = studio.inner().clone();
    blocking(move || commands::allow_access(&studio, kind, commands::open_link)).await
}

#[tauri::command]
fn reveal(path: String) -> CmdResult<()> {
    commands::reveal(&PathBuf::from(path))
}

#[tauri::command]
async fn settings_state(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    settings: State<'_, SettingsStore>,
) -> CmdResult<SettingsView> {
    let settings = settings.inner().clone();
    with_profiles(&studio, &profiles, move |_, p| {
        commands::settings_state(&settings, p)
    })
    .await
}

#[tauri::command]
async fn set_folder_names(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    settings: State<'_, SettingsStore>,
    numbered: bool,
    word: String,
) -> CmdResult<SettingsView> {
    let settings = settings.inner().clone();
    with_profiles(&studio, &profiles, move |s, p| {
        commands::set_folder_names(s, &settings, p, numbered, &word)
    })
    .await
}

const SETTINGS_MENU_ID: &str = "settings";

/// The usual menu bar, plus "Settings…" (⌘,) where Mac apps have it: in the
/// app's own menu, below "About". On other systems, at the top of "File".
fn menu_bar(app: &tauri::AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::default(app)?;
    let settings = MenuItem::with_id(app, SETTINGS_MENU_ID, "Settings…", true, Some("CmdOrCtrl+,"))?;
    let line = PredefinedMenuItem::separator(app)?;
    if let Some(first) = menu.items()?.first().and_then(|item| item.as_submenu()) {
        let position = if cfg!(target_os = "macos") { 2 } else { 0 };
        first.insert_items(&[&settings, &line], position)?;
    }
    Ok(menu)
}

/// Bring the window to the front.
fn show_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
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
    // Pretend devices get their own profiles, so trying fake mode never
    // clutters your real ones.
    let (profile_dir, settings_file) = if tinybooth_platform::fake_requested() {
        ("profiles-fake", "settings-fake.json")
    } else {
        ("profiles", "settings.json")
    };
    let settings = SettingsStore::new(config_dir().join(settings_file));
    studio.set_folder_names(settings.load().folder_names);
    let profiles: SharedProfiles = Arc::new(Mutex::new(ProfileStore::new(config_dir().join(profile_dir))));

    let app = tauri::Builder::default()
        // Only one Tinybooth at a time: two copies would fight over the same
        // cameras and microphones. Starting a second one (from anywhere: the
        // Dock, a .dmg, `make app`) brings the running one to the front
        // instead. Registered first, so the second copy quits before it
        // opens any device.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .manage(studio)
        .manage(profiles)
        .manage(settings)
        .menu(menu_bar)
        .on_menu_event(|app, event| {
            if event.id() == SETTINGS_MENU_ID {
                show_window(app);
                let _ = app.emit("open-settings", ()); // the window shows them
            }
        })
        .invoke_handler(tauri::generate_handler![
            list_devices,
            start_recording,
            stop_recording,
            status,
            select_devices,
            profiles_state,
            switch_profile,
            create_profile,
            rename_profile,
            delete_profile,
            set_input,
            set_camera_audio,
            set_camera_mode,
            add_input,
            forget_input,
            set_folder,
            delete_take,
            settings_state,
            set_folder_names,
            permissions,
            allow_access,
            preview,
            screen_thumbnail,
            app_icon,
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
