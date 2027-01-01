//! What the window's JavaScript can call (via `invoke("name", {...})`).
//!
//! The functions here are plain Rust taking a [`Studio`], so they are unit
//! tested without starting a window; `main.rs` wraps them as Tauri commands.

use std::collections::HashMap;
use std::path::Path;

use base64::Engine;
use serde::Serialize;
use tinybooth_core::manifest::TrackEntry;
use tinybooth_core::naming::track_file_name;
use tinybooth_core::{
    DeviceInfo, DeviceKind, FRAME_SIZES, FrameSize, Permission, Profile, ProfileStore, Studio, VideoMode,
};

/// A device as the UI sees it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DeviceView {
    pub id: String,
    pub label: String,
    pub kind: DeviceKind,
    pub name: String,
    pub detail: Option<String>,
    /// Sound can be recorded into its video file: cameras with their own
    /// microphone, and screens.
    pub has_audio: bool,
    /// Cameras: the resolutions and frame rates it offers, best first.
    pub modes: Vec<VideoMode>,
    /// Screens: the application this records (its front window, or `window`).
    pub app: Option<String>,
    /// Screens: a plugged-in iPhone or iPad.
    pub phone: bool,
    /// Screens: the title of the one window this records.
    pub window: Option<String>,
    /// Applications and windows: the sizes they can be recorded at. Empty if
    /// the application doesn't let others resize it.
    pub sizes: Vec<FrameSize>,
}

impl From<&DeviceInfo> for DeviceView {
    fn from(d: &DeviceInfo) -> Self {
        DeviceView {
            id: d.id.clone(),
            label: d.label(),
            kind: d.kind,
            name: d.name.clone(),
            detail: d.detail.clone(),
            has_audio: d.can_record_audio(),
            modes: d.modes.clone(),
            app: d.app.clone(),
            phone: d.is_phone(),
            window: d.window.clone(),
            sizes: if d.can_resize() {
                FRAME_SIZES.to_vec()
            } else {
                Vec::new()
            },
        }
    }
}

/// One input of the current profile, as the UI sees it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InputView {
    pub kind: DeviceKind,
    pub device_id: String,
    pub device_name: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub on: bool,
    /// Record sound into the video file: a camera's own microphone, or what
    /// a screen plays.
    pub audio: bool,
    /// Cameras: the chosen resolution and frame rate (`None` = auto).
    pub mode: Option<VideoMode>,
    /// Applications and windows: the chosen size (`None` = as it is).
    pub size: Option<FrameSize>,
    /// Id of the connected device this input refers to; `None` = unplugged.
    pub connected: Option<String>,
    /// The file it records to inside each recording's folder, e.g.
    /// `cam1-guest.mov` (`None` = unplugged).
    pub file: Option<String>,
}

/// The current profile plus the names of all profiles.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProfilesView {
    pub name: String,
    /// Where recordings go (full path).
    pub folder: String,
    pub inputs: Vec<InputView>,
    pub all: Vec<String>,
}

/// Result of a finished recording, as the UI sees it.
#[derive(Clone, Debug, Serialize)]
pub struct ReportView {
    pub dir: String,
    pub duration_ms: f64,
    pub tracks: Vec<TrackView>,
    pub problems: Vec<String>,
}

/// One recorded file: its `session.json` entry plus its size.
#[derive(Clone, Debug, Serialize)]
pub struct TrackView {
    #[serde(flatten)]
    pub entry: TrackEntry,
    /// `None` if the file isn't there (the track failed).
    pub size_bytes: Option<u64>,
}

/// Errors cross into JavaScript as plain strings.
pub type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn list_devices(studio: &Studio) -> CmdResult<Vec<DeviceView>> {
    Ok(studio
        .devices()
        .map_err(err)?
        .iter()
        .map(DeviceView::from)
        .collect())
}

/// These devices, set up as the profile says (e.g. camera audio). Devices
/// unplugged since the list was shown are simply skipped.
pub fn devices_to_select(
    studio: &Studio,
    store: &ProfileStore,
    ids: &[String],
) -> CmdResult<Vec<DeviceInfo>> {
    let profile = store.active().map_err(err)?;
    Ok(profile
        .name_devices(&studio.devices().map_err(err)?)
        .into_iter()
        .filter(|d| ids.contains(&d.id))
        .collect())
}

/// Switch on exactly these devices (opening cameras for preview and health,
/// closing the rest). Returns one message per device that couldn't be opened.
///
/// This can take many seconds, so it doesn't use the profiles: they can be
/// changed meanwhile.
pub fn select_devices(studio: &Studio, devices: &[DeviceInfo]) -> CmdResult<Vec<String>> {
    let problems = studio.select(devices).map_err(err)?;
    Ok(problems.iter().map(err).collect())
}

/// The newest preview of a camera as a `data:` URL for an `<img>`, or `None`.
pub fn preview(studio: &Studio, id: &str) -> Option<String> {
    let preview = studio.preview(id)?;
    Some(data_url("image/jpeg", &preview.jpeg))
}

/// A still picture of a screen, application or window (switched on or not),
/// for the "Add screen" dialog.
pub fn screen_thumbnail(studio: &Studio, id: &str) -> Option<String> {
    studio.thumbnail(id).map(|jpeg| data_url("image/jpeg", &jpeg))
}

/// The icon of the application a screen input records, for the dialog.
pub fn app_icon(studio: &Studio, id: &str) -> Option<String> {
    studio.app_icon(id).map(|png| data_url("image/png", &png))
}

fn data_url(mime: &str, bytes: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{encoded}")
}

// ---------------------------------------------------------------- profiles --

/// The current profile (creating "Default" if there are none).
pub fn profiles_state(studio: &Studio, store: &ProfileStore) -> CmdResult<ProfilesView> {
    let profile = store.active().map_err(err)?;
    let devices = studio.devices().map_err(err)?;
    profiles_view(studio, store, profile, &devices)
}

fn profiles_view(
    studio: &Studio,
    store: &ProfileStore,
    profile: Profile,
    devices: &[DeviceInfo],
) -> CmdResult<ProfilesView> {
    // Every change of profile or folder comes through here.
    studio.set_folder(&profile.output_root());
    let inputs = profile
        .resolve(devices)
        .into_iter()
        .map(|r| InputView {
            kind: r.input.kind,
            device_id: r.input.device_id,
            device_name: r.input.device_name,
            name: r.input.name,
            description: r.input.description,
            on: r.input.on,
            audio: r.input.audio,
            mode: r.input.mode,
            size: r.input.size,
            file: r.device.as_ref().map(track_file_name),
            connected: r.device.map(|d| d.id),
        })
        .collect();
    Ok(ProfilesView {
        folder: profile.output_root().display().to_string(),
        name: profile.name,
        inputs,
        all: store.list().map_err(err)?.into_iter().map(|p| p.name).collect(),
    })
}

fn not_while_recording(studio: &Studio) -> CmdResult<()> {
    if studio.is_recording() {
        return Err("stop recording first".into());
    }
    Ok(())
}

/// The connected device with this id.
fn connected<'a>(devices: &'a [DeviceInfo], id: &str) -> CmdResult<&'a DeviceInfo> {
    devices
        .iter()
        .find(|d| d.id == id)
        .ok_or_else(|| "that device is no longer connected".to_string())
}

/// Change the current profile with `edit`, save it, and return the new state.
fn edit_profile(
    studio: &Studio,
    store: &ProfileStore,
    edit: impl FnOnce(&mut Profile, &[DeviceInfo]) -> CmdResult<()>,
) -> CmdResult<ProfilesView> {
    not_while_recording(studio)?;
    let mut profile = store.active().map_err(err)?;
    let devices = studio.devices().map_err(err)?;
    edit(&mut profile, &devices)?;
    store.save(&profile).map_err(err)?;
    // Not `profiles_state`: that would list the devices again, which is slow.
    profiles_view(studio, store, profile, &devices)
}

pub fn switch_profile(studio: &Studio, store: &ProfileStore, name: &str) -> CmdResult<ProfilesView> {
    not_while_recording(studio)?;
    let profile = store.get(name).map_err(err)?;
    store.set_active(&profile.name).map_err(err)?;
    profiles_state(studio, store)
}

/// Create a profile (empty, or a copy of the current one) and switch to it.
pub fn create_profile(
    studio: &Studio,
    store: &ProfileStore,
    name: &str,
    duplicate: bool,
) -> CmdResult<ProfilesView> {
    not_while_recording(studio)?;
    let current = if duplicate {
        Some(store.active().map_err(err)?)
    } else {
        None
    };
    let profile = store.create(name, current.as_ref()).map_err(err)?;
    store.set_active(&profile.name).map_err(err)?;
    profiles_state(studio, store)
}

pub fn rename_profile(studio: &Studio, store: &ProfileStore, name: &str) -> CmdResult<ProfilesView> {
    not_while_recording(studio)?;
    let current = store.active().map_err(err)?;
    store.rename(&current.name, name).map_err(err)?;
    profiles_state(studio, store)
}

/// Delete the current profile; another one (or a new "Default") takes over.
pub fn delete_profile(studio: &Studio, store: &ProfileStore) -> CmdResult<ProfilesView> {
    not_while_recording(studio)?;
    let current = store.active().map_err(err)?;
    store.delete(&current.name).map_err(err)?;
    profiles_state(studio, store)
}

/// Switch a connected device on/off and/or name it (`""` removes the name).
pub fn set_input(
    studio: &Studio,
    store: &ProfileStore,
    id: &str,
    on: Option<bool>,
    name: Option<String>,
) -> CmdResult<ProfilesView> {
    edit_profile(studio, store, |profile, devices| {
        let device = connected(devices, id)?;
        if let Some(on) = on {
            profile.set_on(device, devices, on);
        }
        if let Some(name) = name {
            profile.set_name(device, devices, Some(&name));
        }
        Ok(())
    })
}

/// Say what a connected device shows or hears (`""` removes it).
pub fn set_description(
    studio: &Studio,
    store: &ProfileStore,
    id: &str,
    text: &str,
) -> CmdResult<ProfilesView> {
    edit_profile(studio, store, |profile, devices| {
        let device = connected(devices, id)?;
        profile.set_description(device, devices, Some(text));
        Ok(())
    })
}

/// Record (or not) sound into the video file: a camera's own microphone, or
/// what a screen plays.
pub fn set_audio(studio: &Studio, store: &ProfileStore, id: &str, audio: bool) -> CmdResult<ProfilesView> {
    edit_profile(studio, store, |profile, devices| {
        let device = connected(devices, id)?;
        if !device.can_record_audio() {
            return Err(format!("{} has no sound to record with its video", device.name));
        }
        profile.set_audio(device, devices, audio);
        Ok(())
    })
}

/// Record a camera at `mode` (a resolution and frame rate it offers), or
/// automatically (`None`).
pub fn set_camera_mode(
    studio: &Studio,
    store: &ProfileStore,
    id: &str,
    mode: Option<VideoMode>,
) -> CmdResult<ProfilesView> {
    edit_profile(studio, store, |profile, devices| {
        let device = connected(devices, id)?;
        if let Some(mode) = mode
            && !device.modes.contains(&mode)
        {
            return Err(format!("{} doesn't offer {mode}", device.name));
        }
        profile.set_mode(device, devices, mode);
        Ok(())
    })
}

/// Record an application or window at `size`, or as big as it is (`None`).
pub fn set_frame_size(
    studio: &Studio,
    store: &ProfileStore,
    id: &str,
    size: Option<FrameSize>,
) -> CmdResult<ProfilesView> {
    edit_profile(studio, store, |profile, devices| {
        let device = connected(devices, id)?;
        if let Some(size) = size
            && !(device.can_resize() && FRAME_SIZES.contains(&size))
        {
            return Err(format!("{} can't be recorded at {size}", device.name));
        }
        profile.set_size(device, devices, size);
        Ok(())
    })
}

/// Add a connected device to the current profile, switched on.
pub fn add_input(studio: &Studio, store: &ProfileStore, id: &str) -> CmdResult<ProfilesView> {
    edit_profile(studio, store, |profile, devices| {
        let device = connected(devices, id)?;
        profile.add(device, devices);
        Ok(())
    })
}

/// Remove an input (connected or not) from the current profile. `device_id`
/// is the saved id or the connected device's: they differ for a device that
/// was found again by its name.
pub fn forget_input(
    studio: &Studio,
    store: &ProfileStore,
    kind: DeviceKind,
    device_id: &str,
) -> CmdResult<ProfilesView> {
    edit_profile(studio, store, |profile, devices| {
        profile.remove(kind, device_id, devices);
        Ok(())
    })
}

pub fn set_folder(studio: &Studio, store: &ProfileStore, folder: &str) -> CmdResult<ProfilesView> {
    edit_profile(studio, store, |profile, _| {
        profile.folder = Some(folder.trim().to_string()).filter(|f| !f.is_empty());
        Ok(())
    })
}

/// Record the current profile's switched-on inputs into its folder.
pub fn start_recording(studio: &Studio, store: &ProfileStore) -> CmdResult<String> {
    let profile = store.active().map_err(err)?;
    let devices = profile
        .recording_devices(&studio.devices().map_err(err)?)
        .map_err(err)?;
    let dir = studio
        .start_with_profile(&devices, &profile.output_root(), Some(profile.name.clone()))
        .map_err(err)?;
    Ok(dir.display().to_string())
}

pub fn stop_recording(studio: &Studio) -> CmdResult<ReportView> {
    let report = studio.stop().map_err(err)?;
    Ok(ReportView {
        dir: report.dir.display().to_string(),
        duration_ms: report.manifest.duration_ms,
        problems: report.problems(),
        tracks: report
            .manifest
            .tracks
            .into_iter()
            .map(|entry| TrackView {
                size_bytes: std::fs::metadata(report.dir.join(&entry.file))
                    .ok()
                    .map(|m| m.len()),
                entry,
            })
            .collect(),
    })
}

/// Move a recorded take (a session folder) to the Trash, so a bad take is
/// one click to get rid of but can still be recovered.
///
/// Refuses anything that isn't a Tinybooth session folder (one with a
/// `session.json` inside), and the take currently being recorded. `remove`
/// does the actual removal: the Trash in the app, plain deletion in tests.
pub fn delete_take(
    studio: &Studio,
    path: &Path,
    remove: impl FnOnce(&Path) -> CmdResult<()>,
) -> CmdResult<()> {
    if !path.is_dir() {
        return Err(format!("{} no longer exists", path.display()));
    }
    if !path.join(tinybooth_core::manifest::FILE_NAME).is_file() {
        return Err(format!(
            "{} is not a Tinybooth recording, so it was left alone",
            path.display()
        ));
    }
    if studio.recording_dir().as_deref() == Some(path) {
        return Err("this take is still being recorded".into());
    }
    remove(path)
}

/// Move `path` to the system Trash.
pub fn move_to_trash(path: &Path) -> CmdResult<()> {
    trash::delete(path).map_err(|e| format!("could not move {} to the Trash: {e}", path.display()))
}

/// Permission for each kind of input, without asking.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PermissionsView {
    pub camera: Permission,
    pub microphone: Permission,
    pub screen: Permission,
}

pub fn permissions(studio: &Studio) -> PermissionsView {
    let backend = studio.backend();
    PermissionsView {
        camera: backend.permission(DeviceKind::Camera),
        microphone: backend.permission(DeviceKind::Microphone),
        screen: backend.permission(DeviceKind::Screen),
    }
}

/// The "Allow access" button: let macOS ask, if it hasn't yet; otherwise
/// (the answer was no) open the right page of System Settings with `open`.
pub fn allow_access(
    studio: &Studio,
    kind: DeviceKind,
    open: impl FnOnce(&str) -> CmdResult<()>,
) -> CmdResult<Permission> {
    let state = studio.backend().request_permission(kind);
    if !state.is_granted()
        && let Some(url) = tinybooth_core::studio::privacy_settings_url(kind)
    {
        open(url)?;
    }
    Ok(state)
}

/// For each of these applications and windows: may Tinybooth resize it?
/// Doesn't ask. "restricted": it can't be resized by others.
pub fn resize_permissions(studio: &Studio, ids: &[String]) -> HashMap<String, Permission> {
    ids.iter()
        .map(|id| (id.clone(), resize_permission(studio, id, false)))
        .collect()
}

fn resize_permission(studio: &Studio, id: &str, ask: bool) -> Permission {
    let device = DeviceInfo::new(id, DeviceKind::Screen, "");
    studio.backend().resize_permission(&device, ask)
}

/// Let macOS ask whether Tinybooth may resize this application's windows, if
/// it hasn't yet. With `settings` ("Allow access"), an earlier no opens the
/// page of System Settings where it can be changed: macOS asks only once.
pub fn allow_resize(
    studio: &Studio,
    id: &str,
    settings: bool,
    open: impl FnOnce(&str) -> CmdResult<()>,
) -> CmdResult<Permission> {
    let state = resize_permission(studio, id, true);
    if settings
        && !matches!(state, Permission::Granted | Permission::Restricted)
        && let Some(url) = tinybooth_core::studio::resize_settings_url()
    {
        open(url)?;
    }
    Ok(state)
}

/// Open a link (e.g. a System Settings page) with the system.
pub fn open_link(url: &str) -> CmdResult<()> {
    let status = std::process::Command::new("open")
        .arg(url)
        .status()
        .map_err(err)?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("could not open {url}"))
    }
}

/// Show a file or folder in Finder / Explorer / the file manager.
pub fn reveal(path: &Path) -> CmdResult<()> {
    if !path.exists() {
        return Err(format!("{} no longer exists", path.display()));
    }
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    } else if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("explorer");
        c.arg(path);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };
    cmd.spawn().map(|_| ()).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinybooth_core::fake::FakeBackend;

    fn studio() -> Studio {
        Studio::new(Box::new(FakeBackend::demo())).with_previews(true)
    }

    fn store() -> (tempfile::TempDir, ProfileStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path());
        (dir, store)
    }

    fn select(studio: &Studio, store: &ProfileStore, ids: &[String]) -> CmdResult<Vec<String>> {
        select_devices(studio, &devices_to_select(studio, store, ids)?)
    }

    #[test]
    fn lists_devices_with_labels() {
        let devices = list_devices(&studio()).unwrap();
        assert_eq!(devices.len(), 7);
        assert_eq!(devices[0].label, "cam0");
        let json = serde_json::to_value(&devices[3]).unwrap();
        assert_eq!(json["kind"], "microphone");
        assert_eq!(json["label"], "mic0");
    }

    #[test]
    fn the_status_says_what_fits_in_the_profiles_folder() {
        let studio = Studio::new(Box::new(FakeBackend::demo().with_free_space(1_000_000_000)));
        let (_dir, store) = store();
        let out = tempfile::tempdir().unwrap();
        set_folder(&studio, &store, out.path().to_str().unwrap()).unwrap();
        set_input(&studio, &store, "fake-cam-0", Some(true), None).unwrap();
        select(&studio, &store, &["fake-cam-0".into()]).unwrap();
        for _ in 0..1000 {
            let json = serde_json::to_value(studio.status()).unwrap();
            if !json["disk"].is_null() {
                assert_eq!(json["disk"]["level"], "low");
                assert_eq!(json["disk"]["text"], "about 10 min left");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never said how much fits");
    }

    #[test]
    fn first_launch_gets_a_default_profile() {
        let (_dir, store) = store();
        let view = profiles_state(&studio(), &store).unwrap();
        assert_eq!(view.name, "Default");
        assert_eq!(view.all, ["Default"]);
        assert!(view.inputs.is_empty());
        assert!(view.folder.ends_with("Tinybooth"));
    }

    #[test]
    fn named_profile_records_named_files_into_its_folder() {
        let studio = studio();
        let (_dir, store) = store();
        let out = tempfile::tempdir().unwrap();
        create_profile(&studio, &store, "Podcast", false).unwrap();
        set_folder(&studio, &store, out.path().to_str().unwrap()).unwrap();
        set_input(&studio, &store, "fake-cam-1", Some(true), Some("Guest".into())).unwrap();
        let view = set_input(&studio, &store, "fake-mic-0", Some(true), None).unwrap();
        assert_eq!(view.name, "Podcast");
        assert_eq!(view.inputs.len(), 2);
        assert_eq!(view.inputs[0].connected.as_deref(), Some("fake-cam-1"));

        let dir = start_recording(&studio, &store).unwrap();
        assert!(Path::new(&dir).starts_with(out.path()));
        let report = stop_recording(&studio).unwrap();
        let files: Vec<_> = report.tracks.iter().map(|t| t.entry.file.as_str()).collect();
        assert_eq!(files, ["cam1-guest.mov", "mic0-built-in-microphone.wav"]);
        assert_eq!(report.tracks[0].entry.name.as_deref(), Some("Guest"));

        // The UI gets each file's size next to its `session.json` fields.
        let size = std::fs::metadata(Path::new(&dir).join("cam1-guest.mov"))
            .unwrap()
            .len();
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["tracks"][0]["size_bytes"], size);
        assert_eq!(json["tracks"][0]["file"], "cam1-guest.mov");
    }

    #[test]
    fn switching_duplicating_renaming_and_deleting() {
        let studio = studio();
        let (_dir, store) = store();
        create_profile(&studio, &store, "Podcast", false).unwrap();
        set_input(&studio, &store, "fake-cam-0", Some(true), Some("Host".into())).unwrap();
        let view = set_description(&studio, &store, "fake-cam-0", " Wide shot of both hosts ").unwrap();
        assert_eq!(
            view.inputs[0].description.as_deref(),
            Some("Wide shot of both hosts")
        );

        let copy = create_profile(&studio, &store, "Podcast 2", true).unwrap();
        assert_eq!(copy.name, "Podcast 2");
        assert_eq!(
            copy.inputs[0].name.as_deref(),
            Some("Host"),
            "duplicate copies inputs"
        );
        assert_eq!(copy.all, ["Podcast", "Podcast 2"]);

        let renamed = rename_profile(&studio, &store, "Interview").unwrap();
        assert_eq!(renamed.name, "Interview");
        assert!(
            create_profile(&studio, &store, "podcast", false)
                .unwrap_err()
                .contains("already exists")
        );

        let back = switch_profile(&studio, &store, "Podcast").unwrap();
        assert_eq!(back.name, "Podcast");
        let after = delete_profile(&studio, &store).unwrap();
        assert_eq!(after.all, ["Interview"]);
        assert_eq!(after.name, "Interview");
    }

    #[test]
    fn inputs_say_which_file_they_record_to() {
        let studio = studio();
        let (_dir, store) = store();
        add_input(&studio, &store, "fake-cam-1").unwrap();
        let view = profiles_state(&studio, &store).unwrap();
        assert_eq!(view.inputs[0].file.as_deref(), Some("cam1-usb-camera-a.mov"));
        let view = set_input(&studio, &store, "fake-cam-1", None, Some("Guest".into())).unwrap();
        assert_eq!(
            view.inputs[0].file.as_deref(),
            Some("cam1-guest.mov"),
            "named inputs use their name"
        );
    }

    #[test]
    fn renaming_an_input_and_clearing_the_name() {
        let studio = studio();
        let (_dir, store) = store();
        set_input(&studio, &store, "fake-mic-2", None, Some("  Guest  ".into())).unwrap();
        let view = profiles_state(&studio, &store).unwrap();
        assert_eq!(view.inputs[0].name.as_deref(), Some("Guest"));
        assert!(!view.inputs[0].on, "naming doesn't switch it on");
        let view = set_input(&studio, &store, "fake-mic-2", None, Some("".into())).unwrap();
        assert_eq!(view.inputs[0].name, None);
    }

    #[test]
    fn screen_thumbnails_are_jpeg_data_urls() {
        let studio = studio();
        let url = screen_thumbnail(&studio, "fake-screen-0").expect("a thumbnail");
        assert!(url.starts_with("data:image/jpeg;base64,"));
        assert_eq!(screen_thumbnail(&studio, "gone"), None);
    }

    #[test]
    fn choosing_the_size_of_an_application() {
        let mut safari = DeviceInfo::new("app:com.apple.Safari", DeviceKind::Screen, "Safari");
        safari.app = Some("Safari".into());
        safari.resizable = true;
        let display = DeviceInfo::new("1", DeviceKind::Screen, "Display");
        let studio = Studio::new(Box::new(FakeBackend::new(vec![safari, display])));
        let (_dir, store) = store();
        let views = list_devices(&studio).unwrap();
        assert_eq!(views[0].sizes, FRAME_SIZES);
        assert!(views[1].sizes.is_empty(), "a display has its own size");

        let hd = Some(FrameSize::new(1920, 1080));
        let safari = "app:com.apple.Safari";
        add_input(&studio, &store, safari).unwrap();
        let view = set_frame_size(&studio, &store, safari, hd).unwrap();
        assert_eq!(view.inputs[0].size, hd);
        let chosen = devices_to_select(&studio, &store, &[safari.into()]).unwrap();
        assert_eq!(chosen[0].frame_size, hd, "it reaches the input that's opened");

        for (id, size) in [("1", hd), (safari, Some(FrameSize::new(123, 45)))] {
            let error = set_frame_size(&studio, &store, id, size).unwrap_err();
            assert!(error.contains("can't be recorded at"), "{error}");
        }
        let view = set_frame_size(&studio, &store, safari, None).unwrap();
        assert_eq!(view.inputs[0].size, None);
    }

    #[test]
    fn each_profile_keeps_its_own_size() {
        let id = "app:com.apple.Safari";
        let mut safari = DeviceInfo::new(id, DeviceKind::Screen, "Safari");
        safari.app = Some("Safari".into());
        safari.resizable = true;
        let studio = Studio::new(Box::new(FakeBackend::new(vec![safari])));
        let (dir, store) = store();
        let (hd, tall) = (FrameSize::new(1920, 1080), FrameSize::new(1080, 1920));
        create_profile(&studio, &store, "Podcast", false).unwrap();
        add_input(&studio, &store, id).unwrap();
        set_frame_size(&studio, &store, id, Some(hd)).unwrap();
        let copy = create_profile(&studio, &store, "Shorts", true).unwrap();
        assert_eq!(copy.inputs[0].size, Some(hd), "a copy starts the same");
        set_frame_size(&studio, &store, id, Some(tall)).unwrap();

        // As after quitting: read from the files again.
        let store = ProfileStore::new(dir.path());
        assert_eq!(
            profiles_state(&studio, &store).unwrap().inputs[0].size,
            Some(tall)
        );
        let podcast = switch_profile(&studio, &store, "Podcast").unwrap();
        assert_eq!(podcast.inputs[0].size, Some(hd));

        // Not in the middle of a recording: the video can't change size.
        let out = tempfile::tempdir().unwrap();
        set_folder(&studio, &store, out.path().to_str().unwrap()).unwrap();
        start_recording(&studio, &store).unwrap();
        assert!(set_frame_size(&studio, &store, id, None).is_err());
        stop_recording(&studio).unwrap();
        assert_eq!(profiles_state(&studio, &store).unwrap().inputs[0].size, Some(hd));
    }

    #[test]
    fn allowing_to_resize_windows() {
        let opened = std::cell::RefCell::new(Vec::new());
        let open = |url: &str| {
            opened.borrow_mut().push(url.to_string());
            Ok(())
        };
        let safari = "app:com.apple.Safari";
        let with = |p| Studio::new(Box::new(FakeBackend::demo().with_permission(p)));
        let state = allow_resize(&with(Permission::Granted), safari, true, open);
        assert_eq!(state.unwrap(), Permission::Granted);
        let state = allow_resize(&with(Permission::Restricted), safari, true, open);
        assert_eq!(state.unwrap(), Permission::Restricted);
        let denied = with(Permission::Denied);
        assert_eq!(
            resize_permissions(&denied, &[safari.into()])[safari],
            Permission::Denied
        );
        allow_resize(&denied, safari, false, open).unwrap();
        assert!(opened.borrow().is_empty(), "macOS's own question is enough");
        // The button works every time, however often it's clicked.
        allow_resize(&denied, safari, true, open).unwrap();
        allow_resize(&denied, safari, true, open).unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(opened.borrow().len(), 2);
            assert!(opened.borrow()[1].ends_with("Privacy_Automation"));
        }
    }

    #[test]
    fn choosing_a_camera_mode() {
        let studio = studio();
        let (_dir, store) = store();
        let hd60 = VideoMode {
            width: 1920,
            height: 1080,
            fps: 60,
        };
        let cams = list_devices(&studio).unwrap();
        assert!(cams[0].modes.contains(&hd60));

        add_input(&studio, &store, "fake-cam-0").unwrap();
        let view = set_camera_mode(&studio, &store, "fake-cam-0", Some(hd60)).unwrap();
        assert_eq!(view.inputs[0].mode, Some(hd60));
        let odd = VideoMode {
            width: 123,
            height: 45,
            fps: 7,
        };
        assert!(
            set_camera_mode(&studio, &store, "fake-cam-0", Some(odd))
                .unwrap_err()
                .contains("doesn't offer")
        );
        let view = set_camera_mode(&studio, &store, "fake-cam-0", None).unwrap();
        assert_eq!(view.inputs[0].mode, None, "back to automatic");

        // The chosen mode reaches the device that's opened and recorded.
        set_camera_mode(&studio, &store, "fake-cam-0", Some(hd60)).unwrap();
        let out = tempfile::tempdir().unwrap();
        set_folder(&studio, &store, out.path().to_str().unwrap()).unwrap();
        start_recording(&studio, &store).unwrap();
        let report = stop_recording(&studio).unwrap();
        assert_eq!(report.tracks.len(), 1);
    }

    #[test]
    fn adding_and_removing_inputs() {
        let studio = studio();
        let (_dir, store) = store();
        assert!(profiles_state(&studio, &store).unwrap().inputs.is_empty());
        let view = add_input(&studio, &store, "fake-cam-2").unwrap();
        assert_eq!(view.inputs.len(), 1);
        assert!(view.inputs[0].on, "added switched on");
        let view = set_input(&studio, &store, "fake-cam-2", Some(false), None).unwrap();
        assert_eq!(view.inputs.len(), 1, "switched off, still added");
        let view = forget_input(&studio, &store, DeviceKind::Camera, "fake-cam-2").unwrap();
        assert!(view.inputs.is_empty());
        assert!(add_input(&studio, &store, "unplugged").is_err());
    }

    #[test]
    fn unplugged_inputs_are_shown_and_can_be_forgotten() {
        let studio = studio();
        let (_dir, store) = store();
        let mut p = store.active().unwrap();
        p.inputs.push(tinybooth_core::profile::ProfileInput {
            kind: DeviceKind::Camera,
            device_id: "gone".into(),
            device_name: "Old Webcam".into(),
            name: Some("Wide".into()),
            description: None,
            on: true,
            audio: false,
            mode: None,
            size: None,
        });
        store.save(&p).unwrap();
        let view = profiles_state(&studio, &store).unwrap();
        assert_eq!(view.inputs[0].connected, None);
        let err = start_recording(&studio, &store).unwrap_err();
        assert!(
            err.contains("Old Webcam") && err.contains("not connected"),
            "{err}"
        );
        let view = forget_input(&studio, &store, DeviceKind::Camera, "gone").unwrap();
        assert!(view.inputs.is_empty());
    }

    #[test]
    fn a_device_found_again_by_name_can_be_removed() {
        let studio = studio();
        let (_dir, store) = store();
        add_input(&studio, &store, "fake-cam-1").unwrap();
        // It had another id when it was added (say, another USB port).
        let mut p = store.active().unwrap();
        p.inputs[0].device_id = "old-port".into();
        store.save(&p).unwrap();
        let view = profiles_state(&studio, &store).unwrap();
        assert_eq!(view.inputs[0].connected.as_deref(), Some("fake-cam-1"));

        let view = forget_input(&studio, &store, DeviceKind::Camera, "fake-cam-1").unwrap();
        assert!(view.inputs.is_empty());
    }

    #[test]
    fn camera_audio_is_saved_and_only_offered_for_cameras_with_a_mic() {
        let studio = studio();
        let (_dir, store) = store();
        let cams: Vec<_> = list_devices(&studio)
            .unwrap()
            .into_iter()
            .filter(|d| d.kind == DeviceKind::Camera)
            .collect();
        assert!(!cams[0].has_audio && cams[1].has_audio);

        let view = set_audio(&studio, &store, "fake-cam-1", true).unwrap();
        assert!(view.inputs[0].audio);
        assert!(!view.inputs[0].on, "the checkbox doesn't switch the camera on");
        let err = set_audio(&studio, &store, "fake-cam-0", true).unwrap_err();
        assert!(err.contains("no sound"), "{err}");

        // Switched on, it's opened with its audio.
        set_input(&studio, &store, "fake-cam-1", Some(true), None).unwrap();
        select(&studio, &store, &["fake-cam-1".to_string()]).unwrap();
        let out = tempfile::tempdir().unwrap();
        set_folder(&studio, &store, out.path().to_str().unwrap()).unwrap();
        start_recording(&studio, &store).unwrap();
        stop_recording(&studio).unwrap();
        assert!(!set_audio(&studio, &store, "fake-cam-1", false).unwrap().inputs[0].audio);
    }

    #[test]
    fn screen_audio_is_off_until_ticked() {
        let studio = studio();
        let (_dir, store) = store();
        let screens: Vec<_> = list_devices(&studio)
            .unwrap()
            .into_iter()
            .filter(|d| d.kind == DeviceKind::Screen)
            .collect();
        assert!(!screens.is_empty() && screens.iter().all(|d| d.has_audio));
        let view = add_input(&studio, &store, &screens[0].id).unwrap();
        assert!(!view.inputs[0].audio);
        let view = set_audio(&studio, &store, &screens[0].id, true).unwrap();
        assert!(view.inputs[0].audio && view.inputs[0].on);
        assert!(set_audio(&studio, &store, "fake-mic-0", true).is_err());
    }

    #[test]
    fn profiles_cannot_change_while_recording() {
        let studio = studio();
        let (_dir, store) = store();
        let out = tempfile::tempdir().unwrap();
        set_folder(&studio, &store, out.path().to_str().unwrap()).unwrap();
        set_input(&studio, &store, "fake-mic-0", Some(true), None).unwrap();
        start_recording(&studio, &store).unwrap();
        assert_eq!(
            create_profile(&studio, &store, "X", false).unwrap_err(),
            "stop recording first"
        );
        assert_eq!(
            set_input(&studio, &store, "fake-mic-1", Some(true), None).unwrap_err(),
            "stop recording first"
        );
        stop_recording(&studio).unwrap();
    }

    #[test]
    fn selecting_opens_devices_with_previews_and_health() {
        let studio = studio();
        let (_dir, store) = store();
        let ids = vec![
            "fake-cam-1".to_string(),
            "fake-mic-0".to_string(),
            "unplugged".to_string(),
        ];
        assert!(select(&studio, &store, &ids).unwrap().is_empty());
        let status = serde_json::to_value(studio.status()).unwrap();
        let tracks = status["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0]["health"]["level"], "good");
        assert!(tracks[0]["preview_seq"].is_u64());
        assert!(tracks[1]["meter"].is_number());

        let url = preview(&studio, "fake-cam-1").unwrap();
        assert!(url.starts_with("data:image/jpeg;base64,/9j/"), "JPEG magic bytes");
        assert!(preview(&studio, "fake-mic-0").is_none());

        select(&studio, &store, &[]).unwrap();
        assert!(studio.status().tracks.is_empty());
    }

    #[test]
    fn errors_become_readable_strings() {
        let studio = studio();
        let (_dir, store) = store();
        assert!(
            start_recording(&studio, &store)
                .unwrap_err()
                .contains("nothing to record")
        );
        assert_eq!(stop_recording(&studio).unwrap_err(), "nothing is being recorded");
        assert!(
            switch_profile(&studio, &store, "nope")
                .unwrap_err()
                .contains("no profile called")
        );
    }

    fn record_a_take(studio: &Studio, root: &Path) -> String {
        let (_dir, store) = store();
        set_folder(studio, &store, root.to_str().unwrap()).unwrap();
        set_input(studio, &store, "fake-mic-0", Some(true), None).unwrap();
        start_recording(studio, &store).unwrap();
        stop_recording(studio).unwrap().dir
    }

    fn really_delete(path: &Path) -> CmdResult<()> {
        std::fs::remove_dir_all(path).map_err(err)
    }

    #[test]
    fn deletes_a_finished_take() {
        let studio = studio();
        let root = tempfile::tempdir().unwrap();
        let take = record_a_take(&studio, root.path());
        delete_take(&studio, Path::new(&take), really_delete).unwrap();
        assert!(!Path::new(&take).exists());
        assert!(
            root.path().exists(),
            "only the take goes, not the folder around it"
        );
    }

    #[test]
    fn refuses_to_delete_anything_that_is_not_a_take() {
        let studio = studio();
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("precious.txt"), "keep me").unwrap();
        let err = delete_take(&studio, folder.path(), really_delete).unwrap_err();
        assert!(err.contains("not a Tinybooth recording"), "{err}");
        assert!(folder.path().join("precious.txt").exists());
        assert!(delete_take(&studio, Path::new("/definitely/not/here"), really_delete).is_err());
    }

    #[test]
    fn refuses_to_delete_the_take_being_recorded() {
        let studio = studio();
        let root = tempfile::tempdir().unwrap();
        let (_dir, store) = store();
        set_folder(&studio, &store, root.path().to_str().unwrap()).unwrap();
        set_input(&studio, &store, "fake-mic-0", Some(true), None).unwrap();
        let dir = start_recording(&studio, &store).unwrap();
        // session.json only exists after stopping; fake one to reach the check.
        std::fs::write(Path::new(&dir).join("session.json"), "{}").unwrap();
        let err = delete_take(&studio, Path::new(&dir), really_delete).unwrap_err();
        assert_eq!(err, "this take is still being recorded");
        stop_recording(&studio).unwrap();
    }

    #[test]
    fn reveal_rejects_missing_paths() {
        assert!(reveal(Path::new("/definitely/not/here")).is_err());
    }

    /// The window has no system title bar, so dragging it relies on this
    /// permission. Without it, Tauri silently ignores every drag.
    #[test]
    fn window_can_be_dragged() {
        let caps: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        let perms = caps["permissions"].as_array().unwrap();
        assert!(perms.iter().any(|p| p == "core:window:allow-start-dragging"));
        assert!(
            include_str!("../ui/index.html")
                .matches("data-tauri-drag-region")
                .count()
                >= 3
        );
    }

    #[test]
    fn allow_access_opens_settings_only_when_not_allowed() {
        let opened = std::cell::RefCell::new(Vec::new());
        let open = |url: &str| {
            opened.borrow_mut().push(url.to_string());
            Ok(())
        };
        let allowed = studio();
        assert_eq!(
            allow_access(&allowed, DeviceKind::Screen, open).unwrap(),
            Permission::Granted
        );
        assert!(opened.borrow().is_empty());
        assert_eq!(permissions(&allowed).camera, Permission::Granted);

        let denied = Studio::new(Box::new(FakeBackend::demo().with_permission(Permission::Denied)));
        assert_eq!(permissions(&denied).screen, Permission::Denied);
        let open = |url: &str| {
            opened.borrow_mut().push(url.to_string());
            Ok(())
        };
        assert_eq!(
            allow_access(&denied, DeviceKind::Screen, open).unwrap(),
            Permission::Denied
        );
        if cfg!(target_os = "macos") {
            assert_eq!(opened.borrow().len(), 1);
            assert!(opened.borrow()[0].ends_with("Privacy_ScreenCapture"));
        }
    }
}
