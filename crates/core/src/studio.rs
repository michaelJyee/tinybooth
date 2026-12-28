//! [`Studio`]: the recording desk shared by the CLI and the desktop app.
//!
//! It wraps a [`Backend`] and at most one running session behind a `Mutex`,
//! so it can be called safely from any thread (the app's UI calls arrive on
//! different threads). It also checks OS permissions before recording.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use crate::backend::{Backend, Permission};
use crate::clock::{MonotonicClock, SharedClock};
use crate::device::{DeviceInfo, DeviceKind, assign_indices};
use crate::error::{Error, Result};
use crate::level::meter_fraction;
use crate::selection::{self, Selector};
use crate::session::{self, ActiveSession, SessionReport};

/// Snapshot of what's happening, for status displays.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Status {
    pub recording: bool,
    pub elapsed_ms: u64,
    pub dir: Option<PathBuf>,
    pub tracks: Vec<TrackLevel>,
}

/// One track in a [`Status`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TrackLevel {
    pub label: String,
    pub kind: DeviceKind,
    pub name: String,
    /// How full the level meter should be (`0.0..=1.0`); `None` for video.
    pub meter: Option<f32>,
}

/// See the [module docs](self).
pub struct Studio {
    backend: Box<dyn Backend>,
    clock: SharedClock,
    active: Mutex<Option<ActiveSession>>,
}

impl Studio {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        Self::with_clock(backend, MonotonicClock::shared())
    }

    /// Use a specific clock (tests use a [`crate::ManualClock`]).
    pub fn with_clock(backend: Box<dyn Backend>, clock: SharedClock) -> Self {
        Studio {
            backend,
            clock,
            active: Mutex::new(None),
        }
    }

    pub fn backend(&self) -> &dyn Backend {
        self.backend.as_ref()
    }

    /// Connected devices, grouped by kind and numbered.
    pub fn devices(&self) -> Result<Vec<DeviceInfo>> {
        Ok(assign_indices(self.backend.devices()?))
    }

    /// Resolve `cam:0`-style selectors against the connected devices.
    pub fn resolve(&self, selectors: &[Selector]) -> Result<Vec<DeviceInfo>> {
        selection::resolve(selectors, &self.devices()?)
    }

    /// Look up devices by their backend ids (what the app sends).
    pub fn resolve_ids(&self, ids: &[String]) -> Result<Vec<DeviceInfo>> {
        if ids.is_empty() {
            return Err(Error::NothingSelected);
        }
        let devices = self.devices()?;
        ids.iter()
            .map(|id| {
                devices
                    .iter()
                    .find(|d| &d.id == id)
                    .cloned()
                    .ok_or_else(|| Error::Backend(format!("device `{id}` is no longer connected")))
            })
            .collect()
    }

    /// Make sure the OS allows recording every kind in `devices`, asking the
    /// user if they haven't decided yet.
    pub fn ensure_permissions(&self, devices: &[DeviceInfo]) -> Result<()> {
        let mut kinds: Vec<DeviceKind> = devices.iter().map(|d| d.kind).collect();
        kinds.sort();
        kinds.dedup();
        for kind in kinds {
            let mut state = self.backend.permission(kind);
            if state == Permission::NotDetermined {
                state = self.backend.request_permission(kind);
            }
            if !state.is_granted() {
                return Err(Error::PermissionDenied {
                    kind,
                    state: match state {
                        Permission::Restricted => "restricted".into(),
                        Permission::NotDetermined => "not granted yet".into(),
                        _ => "denied".into(),
                    },
                    hint: permission_hint(kind),
                });
            }
        }
        Ok(())
    }

    /// Start recording `devices` into a new folder under `root`.
    /// Returns the session folder.
    pub fn start(&self, devices: &[DeviceInfo], root: &Path) -> Result<PathBuf> {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if active.is_some() {
            return Err(Error::AlreadyRecording);
        }
        self.ensure_permissions(devices)?;
        let session = session::start(self.backend.as_ref(), devices, root, self.clock.clone())?;
        let dir = session.dir().to_path_buf();
        *active = Some(session);
        Ok(dir)
    }

    /// Stop the running session.
    pub fn stop(&self) -> Result<SessionReport> {
        let session = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .ok_or(Error::NotRecording)?;
        session.stop()
    }

    pub fn is_recording(&self) -> bool {
        self.active.lock().map(|a| a.is_some()).unwrap_or(false)
    }

    /// What's happening right now, including fresh audio levels.
    pub fn status(&self) -> Status {
        let active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        match active.as_ref() {
            None => Status::default(),
            Some(session) => Status {
                recording: true,
                elapsed_ms: session.elapsed().as_millis() as u64,
                dir: Some(session.dir().to_path_buf()),
                tracks: session
                    .levels()
                    .into_iter()
                    .map(|(device, level)| TrackLevel {
                        label: device.label(),
                        kind: device.kind,
                        name: device.name.clone(),
                        meter: level.map(meter_fraction),
                    })
                    .collect(),
            },
        }
    }
}

/// Where to go to fix a missing permission.
pub fn permission_hint(kind: DeviceKind) -> String {
    if cfg!(target_os = "macos") {
        let pane = match kind {
            DeviceKind::Camera => "Camera",
            DeviceKind::Microphone => "Microphone",
            DeviceKind::Screen => "Screen & System Audio Recording",
        };
        format!(
            "Open System Settings → Privacy & Security → {pane}, allow the app you run Tinybooth from \
             (Tinybooth or your terminal), then restart it."
        )
    } else {
        format!("Allow {kind} access for Tinybooth in your system's privacy settings, then try again.")
    }
}

/// The default place recordings go: `~/Movies/Tinybooth` on macOS,
/// `~/Videos/Tinybooth` elsewhere, or `./Tinybooth` if there's no home folder.
pub fn default_output_root() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let folder = if cfg!(target_os = "macos") {
        "Movies"
    } else {
        "Videos"
    };
    match home {
        Some(home) => home.join(folder).join("Tinybooth"),
        None => PathBuf::from("Tinybooth"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::clock::ManualClock;
    use crate::fake::FakeBackend;

    fn studio() -> Studio {
        Studio::new(Box::new(FakeBackend::demo()))
    }

    #[test]
    fn lists_numbered_devices() {
        let labels: Vec<String> = studio().devices().unwrap().iter().map(|d| d.label()).collect();
        assert_eq!(
            labels,
            ["cam0", "cam1", "cam2", "mic0", "mic1", "mic2", "screen0"]
        );
    }

    #[test]
    fn full_record_cycle() {
        let clock = Arc::new(ManualClock::new());
        let studio = Studio::with_clock(Box::new(FakeBackend::demo()), clock.clone());
        let root = tempfile::tempdir().unwrap();
        let devices = studio
            .resolve(&["cam:all".parse().unwrap(), "mic:all".parse().unwrap()])
            .unwrap();
        assert_eq!(devices.len(), 6);

        assert!(!studio.is_recording());
        let dir = studio.start(&devices, root.path()).unwrap();
        assert!(studio.is_recording());

        clock.advance(Duration::from_millis(1234));
        let status = studio.status();
        assert!(status.recording);
        assert_eq!(status.elapsed_ms, 1234);
        assert_eq!(status.dir.as_deref(), Some(dir.as_path()));
        assert_eq!(status.tracks.len(), 6);
        assert!(
            status
                .tracks
                .iter()
                .filter(|t| t.kind == DeviceKind::Camera)
                .all(|t| t.meter.is_none())
        );
        assert!(
            status
                .tracks
                .iter()
                .filter(|t| t.kind == DeviceKind::Microphone)
                .all(|t| t.meter.is_some())
        );

        let report = studio.stop().unwrap();
        assert_eq!(report.dir, dir);
        assert!(!studio.is_recording());
        assert_eq!(studio.status(), Status::default());
    }

    #[test]
    fn refuses_double_start_and_stop_when_idle() {
        let studio = studio();
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(studio.stop(), Err(Error::NotRecording)));
        let devices = studio.resolve(&["mic:0".parse().unwrap()]).unwrap();
        studio.start(&devices, root.path()).unwrap();
        assert!(matches!(
            studio.start(&devices, root.path()),
            Err(Error::AlreadyRecording)
        ));
        studio.stop().unwrap();
    }

    #[test]
    fn failed_start_leaves_studio_idle() {
        let studio = Studio::new(Box::new(FakeBackend::demo().failing_start("fake-cam-0")));
        let root = tempfile::tempdir().unwrap();
        let devices = studio.devices().unwrap();
        assert!(studio.start(&devices, root.path()).is_err());
        assert!(!studio.is_recording());
        // ... and can be used again afterwards.
        let mic = studio.resolve(&["mic:0".parse().unwrap()]).unwrap();
        studio.start(&mic, root.path()).unwrap();
        studio.stop().unwrap();
    }

    #[test]
    fn denied_permission_explains_how_to_fix_it() {
        let studio = Studio::new(Box::new(FakeBackend::demo().with_permission(Permission::Denied)));
        let root = tempfile::tempdir().unwrap();
        let devices = studio.resolve(&["cam:0".parse().unwrap()]).unwrap();
        let err = studio.start(&devices, root.path()).unwrap_err();
        let msg = err.to_string();
        assert!(matches!(
            err,
            Error::PermissionDenied {
                kind: DeviceKind::Camera,
                ..
            }
        ));
        assert!(msg.contains("camera access is denied"), "{msg}");
        assert!(msg.contains("Privacy"), "{msg}");
        assert!(
            root.path().read_dir().unwrap().next().is_none(),
            "no folder created"
        );
    }

    #[test]
    fn resolves_devices_by_id() {
        let studio = studio();
        let found = studio
            .resolve_ids(&["fake-mic-2".into(), "fake-cam-0".into()])
            .unwrap();
        assert_eq!(
            found.iter().map(|d| d.label()).collect::<Vec<_>>(),
            ["mic2", "cam0"]
        );
        assert!(studio.resolve_ids(&["gone".into()]).is_err());
        assert!(matches!(studio.resolve_ids(&[]), Err(Error::NothingSelected)));
    }

    #[test]
    fn studio_is_usable_from_many_threads() {
        let studio = Arc::new(studio());
        let root = tempfile::tempdir().unwrap();
        let devices = studio.devices().unwrap();
        studio.start(&devices, root.path()).unwrap();
        let readers: Vec<_> = (0..8)
            .map(|_| {
                let s = studio.clone();
                std::thread::spawn(move || s.status().recording)
            })
            .collect();
        assert!(readers.into_iter().all(|h| h.join().unwrap()));
        studio.stop().unwrap();
    }

    #[test]
    fn default_output_root_ends_in_tinybooth() {
        assert!(default_output_root().ends_with("Tinybooth"));
    }
}
