//! The two traits every platform implements: [`Backend`] and [`Recorder`].
//!
//! A *trait* in Rust is like an interface: a list of methods a type promises
//! to provide. The session code only ever talks to `dyn Backend` / `dyn
//! Recorder` ("some type implementing this trait"), so it works the same with
//! real hardware on macOS, a future Windows backend, or the fake test backend.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::clock::SharedClock;
use crate::device::{DeviceInfo, DeviceKind};
use crate::error::{Error, Result};

/// Whether the operating system lets us use a kind of device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Granted,
    Denied,
    /// The user hasn't been asked yet; the OS will prompt on first use.
    NotDetermined,
    /// Blocked by policy (e.g. parental controls / MDM).
    Restricted,
}

impl Permission {
    pub fn is_granted(self) -> bool {
        self == Permission::Granted
    }
}

/// Everything a recorder needs besides the device itself.
#[derive(Clone, Debug)]
pub struct RecordContext {
    /// The session-wide clock. Read it when the first frame/sample arrives.
    pub clock: SharedClock,
    /// The session folder the file lives in.
    pub session_dir: PathBuf,
}

/// What a recorder reports once it has stopped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackStats {
    /// Clock reading when the first frame/sample was written. `None` if the
    /// device never delivered anything.
    pub first_media_at: Option<Duration>,
    /// Clock reading when recording stopped.
    pub last_media_at: Option<Duration>,
    /// Optional informational note shown to the user (e.g. "48 kHz, 2 ch").
    pub note: Option<String>,
}

/// A source of devices, and the factory for recorders.
///
/// A backend usually covers some kinds only: the macOS backend does cameras
/// and screens, the audio backend does microphones. [`CompositeBackend`]
/// glues several together.
pub trait Backend: Send + Sync {
    /// Short name for diagnostics, e.g. `"avfoundation"`.
    fn name(&self) -> &'static str;

    /// Which kinds of device this backend handles.
    fn kinds(&self) -> &'static [DeviceKind];

    /// List currently connected devices. Indices are assigned later.
    fn devices(&self) -> Result<Vec<DeviceInfo>>;

    /// Prepare a recorder that will write `device` to `path`. It must not
    /// start capturing yet: all recorders are opened first, then started
    /// together, so they begin as close in time as possible.
    fn open(&self, device: &DeviceInfo, path: &Path, ctx: &RecordContext) -> Result<Box<dyn Recorder>>;

    /// Current OS permission for a kind of device.
    fn permission(&self, _kind: DeviceKind) -> Permission {
        Permission::Granted
    }

    /// Ask the OS for permission (may show a system prompt) and wait for it.
    fn request_permission(&self, kind: DeviceKind) -> Permission {
        self.permission(kind)
    }
}

/// One running capture writing to one file.
///
/// `Send` means it can be moved to another thread — needed because the app
/// keeps recorders in shared state.
pub trait Recorder: Send {
    /// Begin capturing. Should return quickly.
    fn start(&mut self) -> Result<()>;

    /// Stop capturing and finish the file (wait until it is fully written).
    fn stop(&mut self) -> Result<TrackStats>;

    /// Peak audio level since the last call, `0.0..=1.0`. `None` for video.
    fn level(&self) -> Option<f32> {
        None
    }
}

/// Several backends presented as one.
pub struct CompositeBackend {
    backends: Vec<Box<dyn Backend>>,
}

impl CompositeBackend {
    pub fn new(backends: Vec<Box<dyn Backend>>) -> Self {
        CompositeBackend { backends }
    }

    fn for_kind(&self, kind: DeviceKind) -> Result<&dyn Backend> {
        self.backends
            .iter()
            .find(|b| b.kinds().contains(&kind))
            .map(|b| b.as_ref())
            .ok_or_else(|| {
                Error::Backend(format!(
                    "recording from a {kind} is not supported on this platform yet"
                ))
            })
    }
}

impl Backend for CompositeBackend {
    fn name(&self) -> &'static str {
        "composite"
    }

    fn kinds(&self) -> &'static [DeviceKind] {
        &DeviceKind::ALL
    }

    /// Lists devices from every backend. One backend failing (say, a missing
    /// permission) doesn't hide the devices of the others; an error is only
    /// returned when *every* backend fails.
    fn devices(&self) -> Result<Vec<DeviceInfo>> {
        let mut all = Vec::new();
        let mut first_error = None;
        let mut any_ok = false;
        for backend in &self.backends {
            match backend.devices() {
                Ok(list) => {
                    any_ok = true;
                    all.extend(list);
                }
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        match (any_ok, first_error) {
            (false, Some(e)) => Err(e),
            _ => Ok(all),
        }
    }

    fn open(&self, device: &DeviceInfo, path: &Path, ctx: &RecordContext) -> Result<Box<dyn Recorder>> {
        self.for_kind(device.kind)?.open(device, path, ctx)
    }

    fn permission(&self, kind: DeviceKind) -> Permission {
        self.for_kind(kind)
            .map(|b| b.permission(kind))
            .unwrap_or(Permission::Restricted)
    }

    fn request_permission(&self, kind: DeviceKind) -> Permission {
        self.for_kind(kind)
            .map(|b| b.request_permission(kind))
            .unwrap_or(Permission::Restricted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeBackend;

    #[test]
    fn composite_merges_devices_and_routes_by_kind() {
        let cams = FakeBackend::new(vec![DeviceInfo::new("c", DeviceKind::Camera, "Cam")])
            .handling(&[DeviceKind::Camera]);
        let mics = FakeBackend::new(vec![DeviceInfo::new("m", DeviceKind::Microphone, "Mic")])
            .handling(&[DeviceKind::Microphone]);
        let cam_log = cams.log();
        let mic_log = mics.log();
        let composite = CompositeBackend::new(vec![Box::new(cams), Box::new(mics)]);

        let devices = composite.devices().unwrap();
        assert_eq!(devices.len(), 2);

        let dir = tempfile::tempdir().unwrap();
        let ctx = RecordContext {
            clock: crate::clock::MonotonicClock::shared(),
            session_dir: dir.path().into(),
        };
        composite
            .open(&devices[1], &dir.path().join("m.wav"), &ctx)
            .unwrap();
        assert!(cam_log.events().is_empty());
        assert_eq!(mic_log.events(), vec!["open m"]);
    }

    #[test]
    fn composite_reports_unsupported_kinds() {
        let composite = CompositeBackend::new(vec![Box::new(
            FakeBackend::new(vec![]).handling(&[DeviceKind::Microphone]),
        )]);
        let screen = DeviceInfo::new("s", DeviceKind::Screen, "Display");
        let dir = tempfile::tempdir().unwrap();
        let ctx = RecordContext {
            clock: crate::clock::MonotonicClock::shared(),
            session_dir: dir.path().into(),
        };
        let err = composite
            .open(&screen, &dir.path().join("s.mov"), &ctx)
            .err()
            .unwrap();
        assert!(err.to_string().contains("not supported"));
        assert_eq!(composite.permission(DeviceKind::Screen), Permission::Restricted);
    }

    #[test]
    fn composite_tolerates_one_failing_backend() {
        let ok = FakeBackend::new(vec![DeviceInfo::new("m", DeviceKind::Microphone, "Mic")]);
        let broken = FakeBackend::new(vec![]).failing_devices("camera permission denied");
        let composite = CompositeBackend::new(vec![Box::new(broken), Box::new(ok)]);
        assert_eq!(composite.devices().unwrap().len(), 1);
    }

    #[test]
    fn composite_fails_when_every_backend_fails() {
        let a = FakeBackend::new(vec![]).failing_devices("a broke");
        let b = FakeBackend::new(vec![]).failing_devices("b broke");
        let composite = CompositeBackend::new(vec![Box::new(a), Box::new(b)]);
        assert_eq!(composite.devices().unwrap_err().to_string(), "a broke");
    }
}
