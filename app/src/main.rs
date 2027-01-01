//! The Tinybooth desktop app: a small window (HTML/CSS/JS in `ui/`) on top of
//! the same [`Studio`] the CLI uses.

// Don't open a console window next to the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod menubar;
mod quit;
mod recorder;
mod remote;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tauri::{Emitter, Manager, RunEvent, State, WindowEvent};
use tinybooth_core::profile::config_dir;
use tinybooth_core::{DeviceKind, FrameSize, Permission, ProfileStore, Status, Studio, VideoMode};

use crate::commands::{CmdResult, DeviceView, ProfilesView, ReportView};
use crate::menubar::ShortcutView;
use crate::quit::Next;
use crate::recorder::{Notify, Recorder};
use crate::remote::{Remote, RemoteView};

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
async fn start_recording(recorder: State<'_, Arc<Recorder>>) -> CmdResult<String> {
    let recorder = recorder.inner().clone();
    blocking(move || recorder.claim_start(None)?.run()).await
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
async fn set_description(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    id: String,
    text: String,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::set_description(s, p, &id, &text)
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
async fn stop_recording(recorder: State<'_, Arc<Recorder>>) -> CmdResult<ReportView> {
    let recorder = recorder.inner().clone();
    blocking(move || recorder.claim_stop(None)?.run()).await
}

/// Switch the phone remote on or off (see `remote.rs`).
#[tauri::command]
async fn set_remote(remote: State<'_, Arc<Remote>>, on: bool) -> CmdResult<RemoteView> {
    let remote = remote.inner().clone();
    blocking(move || {
        if on {
            remote.turn_on()?;
        } else {
            remote.turn_off();
        }
        Ok(remote.view())
    })
    .await
}

#[tauri::command]
async fn remote_state(remote: State<'_, Arc<Remote>>) -> CmdResult<RemoteView> {
    let remote = remote.inner().clone();
    blocking(move || Ok(remote.view())).await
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
    let devices = with_profiles(&studio, &profiles, move |s, p| {
        commands::devices_to_select(s, p, &ids)
    })
    .await?;
    // The profile lock is free again while the devices open.
    let studio = studio.inner().clone();
    blocking(move || commands::select_devices(&studio, &devices)).await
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

/// Record an application or window at a chosen size (`null` = as it is).
#[tauri::command]
async fn set_frame_size(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    id: String,
    size: Option<FrameSize>,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::set_frame_size(s, p, &id, size)
    })
    .await
}

/// Record (or not) a camera's microphone, or a screen's sound, with its video.
#[tauri::command]
async fn set_audio(
    studio: State<'_, SharedStudio>,
    profiles: State<'_, SharedProfiles>,
    id: String,
    audio: bool,
) -> CmdResult<ProfilesView> {
    with_profiles(&studio, &profiles, move |s, p| {
        commands::set_audio(s, p, &id, audio)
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

/// May Tinybooth resize these applications' windows (no prompts)?
#[tauri::command]
async fn resize_permissions(
    studio: State<'_, SharedStudio>,
    ids: Vec<String>,
) -> CmdResult<HashMap<String, Permission>> {
    let studio = studio.inner().clone();
    blocking(move || Ok(commands::resize_permissions(&studio, &ids))).await
}

/// Ask to resize an application's windows, and wait for the answer;
/// `settings` opens System Settings if it's no.
#[tauri::command]
async fn allow_resize(studio: State<'_, SharedStudio>, id: String, settings: bool) -> CmdResult<Permission> {
    let studio = studio.inner().clone();
    blocking(move || commands::allow_resize(&studio, &id, settings, commands::open_link)).await
}

#[tauri::command]
fn reveal(path: String) -> CmdResult<()> {
    commands::reveal(&PathBuf::from(path))
}

/// The shortcut that works in any application (see `menubar.rs`).
#[tauri::command]
fn shortcut(shortcut: State<'_, ShortcutView>) -> ShortcutView {
    shortcut.inner().clone()
}

/// Bring the window to the front, wherever it is.
fn show_window(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.show(); // in case the whole app is hidden (Command+H)
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Finish the running recording, then quit.
fn stop_then_exit(app: &tauri::AppHandle) {
    let recorder = app.state::<Arc<Recorder>>().inner().clone();
    let app = app.clone();
    std::thread::spawn(move || {
        quit::stop(&recorder);
        app.exit(0);
    });
}

/// The user wants to quit. True if that can happen right now; otherwise it's
/// being taken care of.
fn may_quit(app: &tauri::AppHandle) -> bool {
    match quit::next(app.state::<Arc<Recorder>>().inner()) {
        Next::Quit => return true,
        Next::Wait => stop_then_exit(app),
        Next::Ask => {
            show_window(app);
            let _ = app.emit("quit", ()); // `onQuit` in app.js
        }
    }
    false
}

/// "Stop and quit", the answer to that question.
#[tauri::command]
fn stop_and_quit(app: tauri::AppHandle) {
    stop_then_exit(&app);
}

fn main() {
    // The app shows small camera previews; the CLI doesn't.
    let studio: SharedStudio = Arc::new(Studio::new(tinybooth_platform::backend()).with_previews(true));
    // Pretend devices get their own profiles, so trying fake mode never
    // clutters your real ones.
    let profile_dir = if tinybooth_platform::fake_requested() {
        "profiles-fake"
    } else {
        "profiles"
    };
    let profiles: SharedProfiles = Arc::new(Mutex::new(ProfileStore::new(config_dir().join(profile_dir))));
    // The window, the phone remote and the menu bar all record through this.
    let recorder = Arc::new(Recorder::new(studio.clone(), profiles.clone()));

    let app = tauri::Builder::default()
        // Only one Tinybooth at a time: two copies would fight over the same
        // cameras and microphones. Starting a second one (from anywhere: the
        // Dock, a .dmg, `make app`) brings the running one to the front
        // instead. Registered first, so the second copy quits before it
        // opens any device.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_window(app)
        }))
        .plugin(tauri_plugin_dialog::init())
        .menu(quit::menu)
        .on_menu_event(quit::on_menu_event)
        .manage(studio)
        .manage(profiles)
        .manage(recorder.clone())
        .setup(move |app| {
            // Tell the window what the phone or the menu bar does, so it can
            // follow along.
            let handle = app.handle().clone();
            let notify: Notify = Arc::new(move |event| {
                let _ = handle.emit("remote", event);
            });
            app.manage(Arc::new(Remote::new(recorder.clone(), notify.clone())));
            app.manage(menubar::set_up(app.handle(), recorder, notify, show_window));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_devices,
            start_recording,
            stop_recording,
            stop_and_quit,
            set_remote,
            remote_state,
            shortcut,
            status,
            select_devices,
            profiles_state,
            switch_profile,
            create_profile,
            rename_profile,
            delete_profile,
            set_input,
            set_description,
            set_audio,
            set_camera_mode,
            set_frame_size,
            add_input,
            forget_input,
            set_folder,
            delete_take,
            permissions,
            allow_access,
            allow_resize,
            resize_permissions,
            preview,
            screen_thumbnail,
            app_icon,
            set_previews,
            reveal
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if !may_quit(window.app_handle()) {
                    api.prevent_close();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("failed to start Tinybooth");

    // See `quit.rs` for the two ways out.
    app.run(|app, event| match event {
        RunEvent::ExitRequested { api, .. } => {
            if !may_quit(app) {
                api.prevent_exit();
            }
        }
        RunEvent::Exit if !quit::finish(&app.state::<SharedStudio>(), quit::PATIENCE) => {
            eprintln!("gave up waiting for the recording to finish");
        }
        _ => {}
    });
}
