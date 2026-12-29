//! Names of session folders and track files.
//!
//! A recording produces a folder like:
//!
//! ```text
//! recording_1/
//!   cam0-built-in-camera.mov
//!   cam1-usb-camera-a.mov
//!   mic0-built-in-microphone.wav
//!   screen0-built-in-display.mov
//!   session.json
//! ```

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::device::DeviceInfo;
use crate::error::{Error, Result};

const MAX_SLUG_LEN: usize = 40;

/// Turn a device name into something safe for every file system:
/// lowercase ASCII letters, digits and single dashes.
///
/// `"Shure MV7 (USB) — Left"` becomes `"shure-mv7-usb-left"`.
pub fn slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    if out.len() > MAX_SLUG_LEN {
        out.truncate(MAX_SLUG_LEN);
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "device".to_string()
    } else {
        trimmed.to_string()
    }
}

/// File name for one device's track, e.g. `cam1-logitech-c920.mov`.
pub fn track_file_name(device: &DeviceInfo) -> String {
    format!(
        "{}-{}.{}",
        device.label(),
        slug(device.display_name()),
        device.kind.file_extension()
    )
}

const DIR_WORD: &str = "recording";

/// The name of the next session folder in `root`: `recording_1`,
/// `recording_2`, … Numbers go up from the highest one there, so a deleted
/// take leaves a gap instead of a later recording appearing among the
/// earlier ones.
pub fn next_session_dir_name(root: &Path) -> String {
    let highest = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| session_number(entry.file_name().to_str()?))
        .max()
        .unwrap_or(0);
    format!("{DIR_WORD}_{}", highest.saturating_add(1))
}

/// `recording_12` → 12 (`Recording_12` too: most Mac disks don't tell upper
/// and lower case apart).
fn session_number(folder: &str) -> Option<u32> {
    let (word, number) = folder.rsplit_once('_')?;
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    (digits && word.eq_ignore_ascii_case(DIR_WORD))
        .then(|| number.parse().ok())
        .flatten()
}

/// Create `root/name`, or `root/name-2`, `root/name-3`, ... if it already
/// exists. Never reuses an existing folder, so recordings are never mixed.
pub fn create_unique_dir(root: &Path, name: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(root).map_err(|e| Error::io("creating", root, e))?;
    for n in 1..10_000 {
        let candidate = if n == 1 {
            root.join(name)
        } else {
            root.join(format!("{name}-{n}"))
        };
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error::io("creating", &candidate, e)),
        }
    }
    Err(Error::Backend(format!(
        "too many sessions named {name} in {}",
        root.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceKind;

    #[test]
    fn slug_simplifies_names() {
        assert_eq!(slug("FaceTime HD Camera"), "facetime-hd-camera");
        assert_eq!(slug("Shure MV7 (USB) — Left"), "shure-mv7-usb-left");
        assert_eq!(slug("  --Weird__Name!!  "), "weird-name");
        assert_eq!(slug("Built-in Microphone"), "built-in-microphone");
    }

    #[test]
    fn slug_never_returns_empty() {
        assert_eq!(slug(""), "device");
        assert_eq!(slug("🎤🎤"), "device");
        assert_eq!(slug("麦克风"), "device");
    }

    #[test]
    fn slug_is_length_limited_without_trailing_dash() {
        let long = "a ".repeat(100);
        let s = slug(&long);
        assert!(s.len() <= MAX_SLUG_LEN);
        assert!(!s.ends_with('-'));
    }

    #[test]
    fn track_file_name_combines_label_slug_and_extension() {
        let mut cam = DeviceInfo::new("id", DeviceKind::Camera, "Logitech C920");
        cam.index = 1;
        assert_eq!(track_file_name(&cam), "cam1-logitech-c920.mov");
        let named = cam.clone().with_nickname(Some("Guest (left)"));
        assert_eq!(
            track_file_name(&named),
            "cam1-guest-left.mov",
            "the user's name wins"
        );
        let blank = cam.with_nickname(Some("   "));
        assert_eq!(
            track_file_name(&blank),
            "cam1-logitech-c920.mov",
            "blank names are ignored"
        );

        let mic = DeviceInfo::new("id", DeviceKind::Microphone, "Rode NT-USB");
        assert_eq!(track_file_name(&mic), "mic0-rode-nt-usb.wav");
    }

    #[test]
    fn session_folders_count_up_from_the_highest() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(next_session_dir_name(&root.path().join("missing")), "recording_1");
        assert_eq!(next_session_dir_name(root.path()), "recording_1");
        for dir in [
            "recording_1",
            "Recording_9",
            "recording_10",
            "take_40",
            "recording_x",
            "recording_",
            "2026-12-28_14-30-05",
        ] {
            std::fs::create_dir(root.path().join(dir)).unwrap();
        }
        assert_eq!(next_session_dir_name(root.path()), "recording_11");
    }

    #[test]
    fn create_unique_dir_never_reuses_a_folder() {
        let root = tempfile::tempdir().unwrap();
        let a = create_unique_dir(root.path(), "take").unwrap();
        let b = create_unique_dir(root.path(), "take").unwrap();
        let c = create_unique_dir(root.path(), "take").unwrap();
        assert_eq!(a.file_name().unwrap(), "take");
        assert_eq!(b.file_name().unwrap(), "take-2");
        assert_eq!(c.file_name().unwrap(), "take-3");
        assert!(a.is_dir() && b.is_dir() && c.is_dir());
    }

    #[test]
    fn create_unique_dir_creates_missing_parents() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("a/b/c");
        let dir = create_unique_dir(&nested, "s").unwrap();
        assert!(dir.is_dir());
    }
}
