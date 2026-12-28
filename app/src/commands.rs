//! What the window's JavaScript can call (via `invoke("name", {...})`).
//!
//! The functions here are plain Rust taking a [`Studio`], so they are unit
//! tested without starting a window; `main.rs` wraps them as Tauri commands.

use std::path::{Path, PathBuf};

use base64::Engine;
use serde::Serialize;
use tinybooth_core::manifest::TrackEntry;
use tinybooth_core::studio::default_output_root;
use tinybooth_core::{DeviceInfo, DeviceKind, Studio};

/// A device as the UI sees it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DeviceView {
    pub id: String,
    pub label: String,
    pub kind: DeviceKind,
    pub name: String,
    pub detail: Option<String>,
}

impl From<&DeviceInfo> for DeviceView {
    fn from(d: &DeviceInfo) -> Self {
        DeviceView {
            id: d.id.clone(),
            label: d.label(),
            kind: d.kind,
            name: d.name.clone(),
            detail: d.detail.clone(),
        }
    }
}

/// Result of a finished recording, as the UI sees it.
#[derive(Clone, Debug, Serialize)]
pub struct ReportView {
    pub dir: String,
    pub duration_ms: f64,
    pub tracks: Vec<TrackEntry>,
    pub problems: Vec<String>,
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

pub fn default_folder() -> String {
    default_output_root().display().to_string()
}

/// `~/x` → `/Users/me/x`, so a folder typed or remembered with `~` works.
pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            PathBuf::from(home).join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    }
}

/// Switch on exactly these devices (opening cameras for preview and health,
/// closing the rest). Returns one message per device that couldn't be opened.
pub fn select_devices(studio: &Studio, ids: &[String]) -> CmdResult<Vec<String>> {
    // Devices unplugged since the list was shown are simply skipped.
    let devices: Vec<DeviceInfo> = studio
        .devices()
        .map_err(err)?
        .into_iter()
        .filter(|d| ids.contains(&d.id))
        .collect();
    let problems = studio.select(&devices).map_err(err)?;
    Ok(problems.iter().map(err).collect())
}

/// The newest preview of a camera as a `data:` URL for an `<img>`, or `None`.
pub fn preview(studio: &Studio, id: &str) -> Option<String> {
    let preview = studio.preview(id)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(preview.jpeg.as_slice());
    Some(format!("data:image/jpeg;base64,{encoded}"))
}

pub fn start_recording(studio: &Studio, ids: &[String], folder: &str) -> CmdResult<String> {
    let devices = studio.resolve_ids(ids).map_err(err)?;
    let root = if folder.trim().is_empty() {
        default_output_root()
    } else {
        expand_home(folder.trim())
    };
    let dir = studio.start(&devices, &root).map_err(err)?;
    Ok(dir.display().to_string())
}

pub fn stop_recording(studio: &Studio) -> CmdResult<ReportView> {
    let report = studio.stop().map_err(err)?;
    Ok(ReportView {
        dir: report.dir.display().to_string(),
        duration_ms: report.manifest.duration_ms,
        problems: report.problems(),
        tracks: report.manifest.tracks,
    })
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
    fn start_and_stop_round_trip() {
        let studio = studio();
        let root = tempfile::tempdir().unwrap();
        let ids = vec!["fake-cam-0".to_string(), "fake-mic-0".to_string()];
        let dir = start_recording(&studio, &ids, root.path().to_str().unwrap()).unwrap();
        assert!(Path::new(&dir).starts_with(root.path()));
        assert!(studio.status().recording);

        let report = stop_recording(&studio).unwrap();
        assert_eq!(report.dir, dir);
        assert_eq!(report.tracks.len(), 2);
        assert!(report.problems.is_empty());
        assert!(Path::new(&dir).join("session.json").exists());
    }

    #[test]
    fn selecting_opens_devices_with_previews_and_health() {
        let studio = studio();
        let ids = vec![
            "fake-cam-1".to_string(),
            "fake-mic-0".to_string(),
            "unplugged".to_string(),
        ];
        assert!(select_devices(&studio, &ids).unwrap().is_empty());
        let status = serde_json::to_value(studio.status()).unwrap();
        let tracks = status["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0]["health"]["level"], "good");
        assert!(tracks[0]["preview_seq"].is_u64());
        assert!(tracks[1]["meter"].is_number());

        let url = preview(&studio, "fake-cam-1").unwrap();
        assert!(url.starts_with("data:image/jpeg;base64,/9j/"), "JPEG magic bytes");
        assert!(preview(&studio, "fake-mic-0").is_none());

        select_devices(&studio, &[]).unwrap();
        assert!(studio.status().tracks.is_empty());
    }

    #[test]
    fn errors_become_readable_strings() {
        let studio = studio();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().to_str().unwrap();
        assert!(
            start_recording(&studio, &[], folder)
                .unwrap_err()
                .contains("nothing to record")
        );
        assert!(
            start_recording(&studio, &["gone".into()], folder)
                .unwrap_err()
                .contains("no longer connected")
        );
        assert_eq!(stop_recording(&studio).unwrap_err(), "nothing is being recorded");
    }

    #[test]
    fn expands_home_folder() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(expand_home("~/Movies"), PathBuf::from(&home).join("Movies"));
        assert_eq!(expand_home("~"), PathBuf::from(&home));
        assert_eq!(expand_home("/tmp/x"), PathBuf::from("/tmp/x"));
        assert_eq!(expand_home("~other/x"), PathBuf::from("~other/x"));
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
    fn default_folder_is_named_tinybooth() {
        assert!(default_folder().ends_with("Tinybooth"));
    }
}
