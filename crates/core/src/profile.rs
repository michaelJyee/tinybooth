//! Profiles: named, saved setups you can switch between.
//!
//! A profile says *which* inputs to record, what to *call* each one, and
//! *where* to save. For example "Podcast":
//!
//! ```json
//! {
//!   "format_version": 1,
//!   "name": "Podcast",
//!   "folder": "~/Movies/Podcast",
//!   "inputs": [
//!     { "kind": "camera", "device_id": "0x1430000…", "device_name": "Insta360 Link 2", "name": "Host", "on": true },
//!     { "kind": "microphone", "device_id": "BuiltInMic…", "device_name": "Shure MV7+", "name": "Host", "on": true }
//!   ]
//! }
//! ```
//!
//! An input's `name` ends up in the file name (`cam0-host.mov`) and in
//! `session.json`; its optional `description` ("Wide shot of both hosts") only
//! in the latter. Inputs are found again by their system id, or, if that
//! changed (a USB camera plugged into another port, say), by their device
//! name. See [`Profile::resolve`].
//!
//! Profiles are stored one file each by a [`ProfileStore`], in
//! `~/Library/Application Support/Tinybooth/profiles/` on macOS
//! (`~/.config/tinybooth/profiles/` elsewhere). The app and the CLI share them.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::device::{DeviceInfo, DeviceKind, FRAME_SIZES, FrameSize, VideoMode};
use crate::error::{Error, Result};
use crate::naming::slug;
use crate::studio::default_output_root;

pub const FORMAT_VERSION: u32 = 1;
/// Set this to keep profiles somewhere else (tests use it).
pub const CONFIG_ENV: &str = "TINYBOOTH_CONFIG_DIR";
/// Name of the profile created when there are none.
pub const DEFAULT_NAME: &str = "Default";
/// Longest allowed profile or input name.
pub const MAX_NAME_LEN: usize = 60;
/// Longest allowed input description.
pub const MAX_DESCRIPTION_LEN: usize = 300;

fn format_version() -> u32 {
    FORMAT_VERSION
}

/// See the [module docs](self).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default = "format_version")]
    pub format_version: u32,
    pub name: String,
    /// Where recordings go; `~` is allowed. `None` = the default folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default)]
    pub inputs: Vec<ProfileInput>,
}

/// One input a profile knows about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileInput {
    pub kind: DeviceKind,
    /// The system id it had when last seen.
    pub device_id: String,
    /// The device's own name, used to find it if its id changed.
    pub device_name: String,
    /// The user's name for it, e.g. "Host".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What it shows or hears, for whoever edits the recording, e.g. "Wide
    /// shot of both hosts".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Switched on (recorded) in this profile.
    #[serde(default)]
    pub on: bool,
    /// Cameras: also record the camera's own microphone into its video.
    /// Screens: also record the sound they play.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub audio: bool,
    /// Cameras: the resolution and frame rate to record in (`None` = auto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<VideoMode>,
    /// Applications and windows: the size to record at (`None` = as it is).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<FrameSize>,
}

/// A profile input together with the connected device it refers to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedInput {
    pub input: ProfileInput,
    /// `None` if the device isn't connected. Its `nickname` is the input's name.
    pub device: Option<DeviceInfo>,
}

/// Trim a user-typed name; `None` if blank.
pub fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.chars().take(MAX_NAME_LEN).collect())
}

/// Tidy a user-typed description into one line; `None` if blank.
pub fn clean_description(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then(|| line.chars().take(MAX_DESCRIPTION_LEN).collect())
}

/// `~/x` → `/Users/me/x`, so folders typed or saved with `~` work.
pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix('~'), home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    }
}

impl Profile {
    pub fn new(name: &str) -> Self {
        Profile {
            format_version: FORMAT_VERSION,
            name: clean_name(name).unwrap_or_else(|| DEFAULT_NAME.into()),
            folder: None,
            inputs: Vec::new(),
        }
    }

    /// The folder new recordings go into.
    pub fn output_root(&self) -> PathBuf {
        match self.folder.as_deref().map(str::trim) {
            Some(folder) if !folder.is_empty() => expand_home(folder),
            _ => default_output_root(),
        }
    }

    /// For each input, the position in `devices` of the device it refers to.
    ///
    /// First every input claims the device with its exact id; then inputs
    /// that are still unmatched claim an unclaimed device of the same kind
    /// and name. So two identical cameras keep their names when they are
    /// in the same ports, and one replugged camera is still found.
    fn matches(&self, devices: &[DeviceInfo]) -> Vec<Option<usize>> {
        let mut claimed = vec![false; devices.len()];
        let mut found: Vec<Option<usize>> = self
            .inputs
            .iter()
            .map(|input| {
                let pos = devices
                    .iter()
                    .enumerate()
                    .position(|(i, d)| !claimed[i] && d.kind == input.kind && d.id == input.device_id)?;
                claimed[pos] = true;
                Some(pos)
            })
            .collect();
        for (input, slot) in self.inputs.iter().zip(found.iter_mut()) {
            if slot.is_none() {
                let pos = devices
                    .iter()
                    .enumerate()
                    .position(|(i, d)| !claimed[i] && d.kind == input.kind && d.name == input.device_name);
                if let Some(pos) = pos {
                    claimed[pos] = true;
                    *slot = Some(pos);
                }
            }
        }
        found
    }

    /// Every input with the connected device it refers to (if any).
    pub fn resolve(&self, devices: &[DeviceInfo]) -> Vec<ResolvedInput> {
        self.inputs
            .iter()
            .zip(self.matches(devices))
            .map(|(input, pos)| ResolvedInput {
                input: input.clone(),
                device: pos.map(|p| apply(&devices[p], input)),
            })
            .collect()
    }

    /// `devices` with each one's profile name filled in.
    pub fn name_devices(&self, devices: &[DeviceInfo]) -> Vec<DeviceInfo> {
        let mut named = devices.to_vec();
        for (input, pos) in self.inputs.iter().zip(self.matches(devices)) {
            if let Some(p) = pos {
                named[p] = apply(&named[p], input);
            }
        }
        named
    }

    /// The switched-on inputs as devices to record, in device order, named.
    /// Fails if any of them isn't connected, rather than silently recording
    /// without it.
    pub fn recording_devices(&self, devices: &[DeviceInfo]) -> Result<Vec<DeviceInfo>> {
        let mut chosen = Vec::new();
        let mut missing = Vec::new();
        for r in self.resolve(devices).into_iter().filter(|r| r.input.on) {
            match r.device {
                Some(d) => chosen.push(d),
                None => missing.push(match &r.input.name {
                    Some(name) => format!("\u{201c}{name}\u{201d} ({})", r.input.device_name),
                    None => r.input.device_name.clone(),
                }),
            }
        }
        if !missing.is_empty() {
            let (what, verb) = if missing.len() == 1 {
                ("", "is")
            } else {
                ("s", "are")
            };
            return Err(Error::Profile(format!(
                "input{what} {} {verb} not connected. Plug {} in, or switch {} off in profile \u{201c}{}\u{201d}",
                missing.join(", "),
                if missing.len() == 1 { "it" } else { "them" },
                if missing.len() == 1 { "it" } else { "them" },
                self.name
            )));
        }
        if chosen.is_empty() {
            return Err(Error::NothingSelected);
        }
        chosen.sort_by_key(|d| (d.kind, d.index));
        Ok(chosen)
    }

    /// The input for `device` (one of `devices`), created if new. Its id and
    /// device name are refreshed, so a replugged device is remembered anew.
    pub fn input_mut(&mut self, device: &DeviceInfo, devices: &[DeviceInfo]) -> &mut ProfileInput {
        let target = devices
            .iter()
            .position(|d| d.id == device.id && d.kind == device.kind);
        let existing = target.and_then(|t| self.matches(devices).iter().position(|m| *m == Some(t)));
        let index = match existing {
            Some(i) => i,
            None => {
                self.inputs.push(ProfileInput {
                    kind: device.kind,
                    device_id: device.id.clone(),
                    device_name: device.name.clone(),
                    name: None,
                    description: None,
                    on: false,
                    audio: false,
                    mode: None,
                    size: None,
                });
                self.inputs.len() - 1
            }
        };
        let input = &mut self.inputs[index];
        input.device_id = device.id.clone();
        input.device_name = device.name.clone();
        input
    }

    /// Switch `device` on or off.
    pub fn set_on(&mut self, device: &DeviceInfo, devices: &[DeviceInfo], on: bool) {
        self.input_mut(device, devices).on = on;
    }

    /// Name `device` (`None` or blank removes the name).
    pub fn set_name(&mut self, device: &DeviceInfo, devices: &[DeviceInfo], name: Option<&str>) {
        self.input_mut(device, devices).name = name.and_then(clean_name);
    }

    /// Describe `device` (`None` or blank removes the description).
    pub fn set_description(&mut self, device: &DeviceInfo, devices: &[DeviceInfo], text: Option<&str>) {
        self.input_mut(device, devices).description = text.and_then(clean_description);
    }

    /// Record (or not) sound into the video file: a camera's own microphone,
    /// or what a screen plays.
    pub fn set_audio(&mut self, device: &DeviceInfo, devices: &[DeviceInfo], audio: bool) {
        self.input_mut(device, devices).audio = audio;
    }

    /// Record a camera in `mode` (`None` = automatic).
    pub fn set_mode(&mut self, device: &DeviceInfo, devices: &[DeviceInfo], mode: Option<VideoMode>) {
        self.input_mut(device, devices).mode = mode;
    }

    /// Record an application or window at `size` (`None` = as it is).
    pub fn set_size(&mut self, device: &DeviceInfo, devices: &[DeviceInfo], size: Option<FrameSize>) {
        self.input_mut(device, devices).size = size;
    }

    /// Add a device to this profile, switched on. Already added: just
    /// switched on.
    pub fn add(&mut self, device: &DeviceInfo, devices: &[DeviceInfo]) {
        self.set_on(device, devices, true);
    }

    /// Remove an input (connected or not) from this profile, by its saved id
    /// or the id of the connected device it refers to.
    pub fn remove(&mut self, kind: DeviceKind, device_id: &str, devices: &[DeviceInfo]) {
        let mut matches = self.matches(devices).into_iter();
        self.inputs.retain(|i| {
            let connected = matches.next().flatten().map(|p| &devices[p].id);
            let same = i.device_id == device_id || connected.is_some_and(|id| id == device_id);
            !(i.kind == kind && same)
        });
    }
}

/// `device` set up as `input` says: its name, description, audio, mode and size.
fn apply(device: &DeviceInfo, input: &ProfileInput) -> DeviceInfo {
    let mut d = device.clone().with_nickname(input.name.as_deref());
    d.description = input.description.clone();
    d.record_audio = input.audio && d.can_record_audio();
    // A mode this camera doesn't offer (say, the profile came from another
    // Mac) falls back to automatic rather than failing.
    d.video_mode = input.mode.filter(|m| d.modes.contains(m));
    d.frame_size = input.size.filter(|s| d.can_resize() && FRAME_SIZES.contains(s));
    d
}

/// Reads and writes profiles, one JSON file each, in a folder.
#[derive(Clone, Debug)]
pub struct ProfileStore {
    dir: PathBuf,
}

const ACTIVE_FILE: &str = "active-profile";

impl ProfileStore {
    /// A store in `dir` (created when first saving).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        ProfileStore { dir: dir.into() }
    }

    /// The store the app and CLI share (see the [module docs](self)).
    pub fn open_default() -> Self {
        Self::new(config_dir().join("profiles"))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_for(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{}.json", slug(name)))
    }

    fn read(path: &Path) -> Result<Profile> {
        let text = std::fs::read_to_string(path).map_err(|e| Error::io("reading", path, e))?;
        serde_json::from_str(&text)
            .map_err(|e| Error::Profile(format!("profile {} is not valid: {e}", path.display())))
    }

    /// Every readable profile, sorted by name. Unreadable files are skipped.
    pub fn list(&self) -> Result<Vec<Profile>> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(Error::io("reading", &self.dir, e)),
        };
        let mut profiles: Vec<Profile> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| Self::read(&p).ok())
            .collect();
        profiles.sort_by_key(|p| p.name.to_lowercase());
        Ok(profiles)
    }

    /// The profile called `name` (not case-sensitive).
    pub fn get(&self, name: &str) -> Result<Profile> {
        let wanted = name.trim().to_lowercase();
        self.list()?
            .into_iter()
            .find(|p| p.name.to_lowercase() == wanted || slug(&p.name) == slug(name))
            .ok_or_else(|| {
                Error::Profile(format!(
                    "there is no profile called \u{201c}{}\u{201d}. Run `tinybooth profiles` to see them",
                    name.trim()
                ))
            })
    }

    fn exists(&self, name: &str) -> bool {
        self.get(name).is_ok()
    }

    /// Save (create or overwrite) a profile.
    pub fn save(&self, profile: &Profile) -> Result<()> {
        let name =
            clean_name(&profile.name).ok_or_else(|| Error::Profile("a profile needs a name".into()))?;
        let path = self.path_for(&name);
        // Two different names mustn't share a file ("Podcast!" vs "podcast").
        if let Ok(other) = Self::read(&path) {
            if other.name.to_lowercase() != name.to_lowercase() {
                return Err(taken(&other.name));
            }
        }
        let mut profile = profile.clone();
        profile.name = name;
        profile.format_version = FORMAT_VERSION;
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::io("creating", &self.dir, e))?;
        let json = serde_json::to_string_pretty(&profile).map_err(|e| Error::Profile(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json + "\n").map_err(|e| Error::io("writing", &tmp, e))?;
        std::fs::rename(&tmp, &path).map_err(|e| Error::io("writing", &path, e))
    }

    /// Create a new profile, empty or as a copy of `copy_of`.
    pub fn create(&self, name: &str, copy_of: Option<&Profile>) -> Result<Profile> {
        let name = clean_name(name).ok_or_else(|| Error::Profile("a profile needs a name".into()))?;
        if self.exists(&name) {
            return Err(taken(&name));
        }
        let mut profile = copy_of.cloned().unwrap_or_else(|| Profile::new(&name));
        profile.name = name;
        self.save(&profile)?;
        Ok(profile)
    }

    /// Rename a profile (keeping it active if it was).
    pub fn rename(&self, old: &str, new: &str) -> Result<Profile> {
        let mut profile = self.get(old)?;
        let new = clean_name(new).ok_or_else(|| Error::Profile("a profile needs a name".into()))?;
        if slug(&new) != slug(&profile.name) && self.exists(&new) {
            return Err(taken(&new));
        }
        let was_active = self
            .active_name()
            .is_some_and(|a| a.to_lowercase() == profile.name.to_lowercase());
        let old_path = self.path_for(&profile.name);
        profile.name = new;
        let new_path = self.path_for(&profile.name);
        if new_path != old_path {
            let _ = std::fs::remove_file(&old_path);
        }
        self.save(&profile)?;
        if was_active {
            self.set_active(&profile.name)?;
        }
        Ok(profile)
    }

    /// Delete a profile.
    pub fn delete(&self, name: &str) -> Result<()> {
        let profile = self.get(name)?;
        let path = self.path_for(&profile.name);
        std::fs::remove_file(&path).map_err(|e| Error::io("deleting", &path, e))
    }

    /// The name saved as "in use" (it may no longer exist).
    pub fn active_name(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.dir.join(ACTIVE_FILE)).ok()?;
        clean_name(&text)
    }

    /// Remember `name` as the profile in use.
    pub fn set_active(&self, name: &str) -> Result<()> {
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::io("creating", &self.dir, e))?;
        let path = self.dir.join(ACTIVE_FILE);
        std::fs::write(&path, format!("{}\n", name.trim())).map_err(|e| Error::io("writing", &path, e))
    }

    /// The profile in use: the last one chosen, else the first one, else a
    /// newly created "Default".
    pub fn active(&self) -> Result<Profile> {
        if let Some(profile) = self.active_name().and_then(|n| self.get(&n).ok()) {
            return Ok(profile);
        }
        let profile = match self.list()?.into_iter().next() {
            Some(first) => first,
            None => self.create(DEFAULT_NAME, None)?,
        };
        self.set_active(&profile.name)?;
        Ok(profile)
    }
}

fn taken(name: &str) -> Error {
    Error::Profile(format!("a profile called \u{201c}{name}\u{201d} already exists"))
}

/// The user's home folder.
pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Where Tinybooth keeps its settings.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(CONFIG_ENV).filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = home_dir();
    if cfg!(target_os = "macos") {
        if let Some(home) = home {
            return home.join("Library/Application Support/Tinybooth");
        }
    } else if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return PathBuf::from(xdg).join("tinybooth");
    } else if let Some(home) = home {
        return home.join(".config/tinybooth");
    }
    PathBuf::from(".tinybooth")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Backend;
    use crate::device::assign_indices;
    use crate::fake::FakeBackend;

    fn devices() -> Vec<DeviceInfo> {
        assign_indices(FakeBackend::demo().devices().unwrap())
    }

    fn by_label(devices: &[DeviceInfo], label: &str) -> DeviceInfo {
        devices.iter().find(|d| d.label() == label).unwrap().clone()
    }

    fn podcast(devices: &[DeviceInfo]) -> Profile {
        let mut p = Profile::new("Podcast");
        p.folder = Some("~/Movies/Podcast".into());
        for (label, name) in [("cam0", "Host"), ("cam1", "Guest"), ("mic0", "Host")] {
            let d = by_label(devices, label);
            p.set_on(&d, devices, true);
            p.set_name(&d, devices, Some(name));
        }
        p
    }

    #[test]
    fn records_named_inputs_in_device_order() {
        let devices = devices();
        let chosen = podcast(&devices).recording_devices(&devices).unwrap();
        let names: Vec<_> = chosen
            .iter()
            .map(|d| (d.label(), d.display_name().to_string()))
            .collect();
        assert_eq!(
            names,
            [
                ("cam0".into(), "Host".into()),
                ("cam1".into(), "Guest".into()),
                ("mic0".into(), "Host".into())
            ]
        );
    }

    #[test]
    fn finds_a_replugged_device_by_name() {
        let mut devices = devices();
        let profile = podcast(&devices);
        devices[1].id = "new-usb-port-id".into(); // USB Camera A moved ports
        let resolved = profile.resolve(&devices);
        let guest = resolved
            .iter()
            .find(|r| r.input.name.as_deref() == Some("Guest"))
            .unwrap();
        assert_eq!(guest.device.as_ref().unwrap().id, "new-usb-port-id");
    }

    #[test]
    fn identical_devices_keep_their_own_names() {
        let mut devices = devices();
        devices[1].name = "Same Cam".into();
        devices[2].name = "Same Cam".into();
        let mut p = Profile::new("Twins");
        p.set_name(&devices[2].clone(), &devices, Some("Right"));
        p.set_name(&devices[1].clone(), &devices, Some("Left"));
        let named = p.name_devices(&devices);
        assert_eq!(named[1].display_name(), "Left");
        assert_eq!(named[2].display_name(), "Right");
    }

    #[test]
    fn camera_audio_is_only_used_when_the_camera_has_a_mic() {
        let mut devices = devices();
        devices[1].camera_mic = Some("usb-cam-a-mic".into());
        let mut p = Profile::new("Audio");
        for i in [0, 1] {
            p.set_on(&devices[i].clone(), &devices, true);
            p.set_audio(&devices[i].clone(), &devices, true);
        }
        let live = p.recording_devices(&devices).unwrap();
        assert!(!live[0].records_audio(), "cam0 has no mic");
        assert!(live[1].records_audio());
        p.set_on(&devices[1].clone(), &devices, false);
        assert!(
            p.inputs[1].audio,
            "switched off, it still remembers the audio choice"
        );
    }

    #[test]
    fn screens_can_record_audio_and_microphones_ignore_it() {
        let devices = devices();
        let mut p = Profile::new("Audio");
        for d in devices.iter().filter(|d| d.kind != DeviceKind::Camera) {
            p.set_on(d, &devices, true);
            p.set_audio(d, &devices, true);
        }
        let live = p.recording_devices(&devices).unwrap();
        assert!(live.iter().any(|d| d.kind == DeviceKind::Screen));
        for d in live {
            assert_eq!(d.records_audio(), d.kind == DeviceKind::Screen, "{}", d.label());
        }
    }

    #[test]
    fn missing_inputs_are_an_error_naming_them() {
        let all = devices();
        let profile = podcast(&all);
        let without_cam1: Vec<_> = all.iter().filter(|d| d.label() != "cam1").cloned().collect();
        let err = profile.recording_devices(&without_cam1).unwrap_err().to_string();
        assert!(
            err.contains("\u{201c}Guest\u{201d} (USB Camera A) is not connected"),
            "{err}"
        );
        assert!(err.contains("Podcast"), "{err}");
        assert!(matches!(
            Profile::new("Empty").recording_devices(&all),
            Err(Error::NothingSelected)
        ));
    }

    #[test]
    fn editing_reuses_the_same_input() {
        let devices = devices();
        let mut p = podcast(&devices);
        let cam0 = by_label(&devices, "cam0");
        p.set_on(&cam0, &devices, false);
        p.set_name(&cam0, &devices, Some("  Interviewer  "));
        assert_eq!(p.inputs.len(), 3);
        assert_eq!(p.inputs[0].name.as_deref(), Some("Interviewer"));
        p.set_name(&cam0, &devices, Some(" "));
        assert_eq!(p.inputs.len(), 3, "switched off and unnamed, but still added");
        assert_eq!(p.inputs[0].name, None);
    }

    #[test]
    fn descriptions_are_tidied_and_reach_the_recording() {
        let devices = devices();
        let mut p = podcast(&devices);
        let cam0 = by_label(&devices, "cam0");
        p.set_description(&cam0, &devices, Some("  Wide shot\n of   both hosts "));
        let chosen = p.recording_devices(&devices).unwrap();
        let recorded = chosen.iter().find(|d| d.id == cam0.id).unwrap();
        assert_eq!(recorded.description.as_deref(), Some("Wide shot of both hosts"));
        p.set_description(&cam0, &devices, Some(&"é".repeat(1000)));
        let long = p.inputs[0].description.as_deref().unwrap();
        assert_eq!(long.chars().count(), MAX_DESCRIPTION_LEN);
        p.set_description(&cam0, &devices, Some(" \n"));
        assert_eq!(p.inputs[0].description, None);
    }

    #[test]
    fn only_applications_and_windows_get_a_size() {
        let mut devices = devices();
        let mut safari = DeviceInfo::new("app:com.apple.Safari", DeviceKind::Screen, "Safari");
        safari.app = Some("Safari".into());
        safari.resizable = true;
        devices.push(safari.clone());
        let cam0 = devices[0].clone();
        let (hd, odd) = (FrameSize::new(1920, 1080), FrameSize::new(123, 45));
        let mut p = Profile::new("Sizes");
        for device in [&cam0, &safari] {
            p.add(device, &devices);
            p.set_size(device, &devices, Some(hd));
        }
        let sizes = |p: &Profile, devices: &[DeviceInfo]| -> Vec<_> {
            p.recording_devices(devices)
                .unwrap()
                .iter()
                .map(|d| d.frame_size)
                .collect()
        };
        assert_eq!(sizes(&p, &devices), [None, Some(hd)]);
        // An update of the application may stop letting others resize it.
        devices.last_mut().unwrap().resizable = false;
        assert_eq!(p.recording_devices(&devices).unwrap()[1].frame_size, None);
        devices.last_mut().unwrap().resizable = true;
        // Someone's own edit of the file.
        p.set_size(&safari, &devices, Some(odd));
        assert_eq!(sizes(&p, &devices), [None, None], "not offered: as it is");
    }

    #[test]
    fn profiles_from_before_sizes_still_open() {
        let json = r#"{ "name": "Old", "inputs": [
            { "kind": "screen", "device_id": "app:com.apple.Safari", "device_name": "Safari", "on": true } ] }"#;
        let old: Profile = serde_json::from_str(json).unwrap();
        assert_eq!(old.inputs[0].size, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("size"));
    }

    #[test]
    fn camera_modes_are_used_only_if_the_camera_offers_them() {
        let mut devices = devices();
        let hd = VideoMode {
            width: 1920,
            height: 1080,
            fps: 30,
        };
        let uhd = VideoMode {
            width: 3840,
            height: 2160,
            fps: 30,
        };
        devices[0].modes = vec![hd];
        let cam0 = devices[0].clone();
        let mut p = Profile::new("Modes");
        p.add(&cam0, &devices);
        p.set_mode(&cam0, &devices, Some(hd));
        assert_eq!(p.recording_devices(&devices).unwrap()[0].video_mode, Some(hd));
        p.set_mode(&cam0, &devices, Some(uhd));
        assert_eq!(
            p.recording_devices(&devices).unwrap()[0].video_mode,
            None,
            "not offered: automatic"
        );
        let json = serde_json::to_string(&p).unwrap();
        let back: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.inputs[0].mode, Some(uhd), "the choice itself is kept");
    }

    #[test]
    fn inputs_are_added_and_removed() {
        let devices = devices();
        let mut p = Profile::new("Show");
        let mic1 = by_label(&devices, "mic1");
        p.add(&mic1, &devices);
        p.add(&mic1, &devices);
        assert_eq!(p.inputs.len(), 1, "adding twice adds once");
        assert!(p.inputs[0].on, "added inputs start switched on");
        p.set_on(&mic1, &devices, false);
        p.add(&mic1, &devices);
        assert!(p.inputs[0].on);
        p.remove(DeviceKind::Microphone, &mic1.id, &devices);
        assert!(p.inputs.is_empty());
    }

    #[test]
    fn folder_expands_home_and_defaults() {
        let home = std::env::var("HOME").unwrap();
        let mut p = Profile::new("x");
        assert_eq!(p.output_root(), default_output_root());
        p.folder = Some("~/Movies/Podcast".into());
        assert_eq!(p.output_root(), PathBuf::from(&home).join("Movies/Podcast"));
        assert_eq!(expand_home("~"), PathBuf::from(&home));
        assert_eq!(expand_home("~other/x"), PathBuf::from("~other/x"));
    }

    #[test]
    fn store_saves_lists_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path().join("profiles"));
        assert!(store.list().unwrap().is_empty(), "missing folder = no profiles");
        let devices = devices();
        store.save(&podcast(&devices)).unwrap();
        store.create("Screen tutorial", None).unwrap();
        let names: Vec<_> = store.list().unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Podcast", "Screen tutorial"]);
        assert_eq!(
            store.get("podcast").unwrap(),
            podcast(&devices),
            "case-insensitive"
        );
        assert!(dir.path().join("profiles/screen-tutorial.json").exists());
        assert!(
            store
                .get("nope")
                .unwrap_err()
                .to_string()
                .contains("no profile called")
        );
    }

    #[test]
    fn store_refuses_duplicate_names() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path());
        store.create("Podcast", None).unwrap();
        assert!(
            store
                .create("podcast", None)
                .unwrap_err()
                .to_string()
                .contains("already exists")
        );
        assert!(
            store
                .save(&Profile::new("Podcast!"))
                .unwrap_err()
                .to_string()
                .contains("already exists")
        );
        assert!(store.create("   ", None).is_err());
    }

    #[test]
    fn duplicate_rename_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path());
        let devices = devices();
        let original = podcast(&devices);
        store.save(&original).unwrap();
        store.set_active("Podcast").unwrap();

        let copy = store.create("Podcast (copy)", Some(&original)).unwrap();
        assert_eq!(copy.inputs, original.inputs);

        store.rename("Podcast", "Show").unwrap();
        assert_eq!(store.active().unwrap().name, "Show", "rename keeps it active");
        assert!(store.get("Podcast").is_err());
        store.rename("show", "SHOW").unwrap();
        assert_eq!(store.get("show").unwrap().name, "SHOW", "case-only rename");
        assert!(store.rename("SHOW", "Podcast (copy)").is_err(), "name taken");

        store.delete("SHOW").unwrap();
        assert_eq!(
            store.active().unwrap().name,
            "Podcast (copy)",
            "falls back to another profile"
        );
    }

    #[test]
    fn active_creates_a_default_when_there_are_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path());
        assert_eq!(store.active().unwrap().name, DEFAULT_NAME);
        assert_eq!(store.list().unwrap().len(), 1);
    }

    #[test]
    fn unreadable_files_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("broken.json"), "{ not json").unwrap();
        let store = ProfileStore::new(dir.path());
        store.create("Ok", None).unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
    }

    #[test]
    fn json_is_readable_and_tolerant() {
        let p: Profile = serde_json::from_str(r#"{"name":"Minimal"}"#).unwrap();
        assert_eq!(p.format_version, FORMAT_VERSION);
        assert!(p.inputs.is_empty());
        let json = serde_json::to_string(&podcast(&devices())).unwrap();
        assert!(json.contains(r#""name":"Guest""#));
    }
}
