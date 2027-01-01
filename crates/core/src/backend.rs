//! The two traits every platform implements: [`Backend`] and [`Source`].
//!
//! A *trait* in Rust is like an interface: a list of methods a type promises
//! to provide. The session code only ever talks to `dyn Backend` / `dyn
//! Source` ("some type implementing this trait"), so it works the same with
//! real hardware on macOS, a future Windows backend, or the fake test backend.
//!
//! A source's life:
//!
//! ```text
//!  Backend::open ──► Source (device is open: health, levels, preview run)
//!                      │  start_recording(path) ─► writing a file
//!                      │  stop_recording()      ─► file finished, still open
//!                      │  start_recording(path) ─► ... (as often as you like)
//!                      ▼
//!                    drop  ─► device closed
//! ```

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::clock::SharedClock;
use crate::device::{DeviceInfo, DeviceKind};
use crate::error::{Error, Result};
use crate::health::Health;
use crate::preview::Preview;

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

/// Everything a source needs besides the device itself.
#[derive(Clone, Debug)]
pub struct RecordContext {
    /// The shared clock. Read it when the first recorded frame/sample arrives.
    pub clock: SharedClock,
    /// Whether to make preview images (the app does; the CLI doesn't).
    pub previews: bool,
}

impl RecordContext {
    pub fn new(clock: SharedClock) -> Self {
        RecordContext {
            clock,
            previews: false,
        }
    }

    pub fn with_previews(mut self, on: bool) -> Self {
        self.previews = on;
        self
    }
}

/// What a source reports once a recording has stopped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackStats {
    /// Clock reading when the first recorded frame/sample arrived. `None` if
    /// the device never delivered anything.
    pub first_media_at: Option<Duration>,
    /// Clock reading when recording stopped.
    pub last_media_at: Option<Duration>,
    /// Optional informational note shown to the user (e.g. "48 kHz · 1 ch").
    pub note: Option<String>,
}

/// The window an application or window input records. See [`Source::window_shape`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct WindowShape {
    /// The size of its video in pixels, if it's recorded at the window's own
    /// size: that of the window now, but no more than 4K.
    pub width: u32,
    pub height: u32,
    /// It has the shape chosen for its video ([`DeviceInfo::frame_size`]), or
    /// none was chosen. If not, the video gets bars.
    pub fills: bool,
    /// We resized it, but it wouldn't take the shape.
    pub refused: bool,
}

/// Keeps the computer awake until it is dropped. See [`Backend::keep_awake`].
pub type KeepAwake = Box<dyn Send>;

/// A source of devices, and the factory for [`Source`]s.
///
/// A backend usually covers some kinds only: the macOS backend does cameras
/// and screens, the audio backend does microphones. [`CompositeBackend`]
/// glues several together.
pub trait Backend: Send + Sync {
    /// Which kinds of device this backend handles.
    fn kinds(&self) -> &'static [DeviceKind];

    /// List currently connected devices. Indices are assigned later.
    fn devices(&self) -> Result<Vec<DeviceInfo>>;

    /// Open a device. It starts delivering data (for health, level meters and
    /// previews) but writes no file until [`Source::start_recording`].
    fn open(&self, device: &DeviceInfo, ctx: &RecordContext) -> Result<Box<dyn Source>>;

    /// Current OS permission for a kind of device.
    fn permission(&self, _kind: DeviceKind) -> Permission {
        Permission::Granted
    }

    /// Ask the OS for permission (may show a system prompt) and wait for it.
    fn request_permission(&self, kind: DeviceKind) -> Permission {
        self.permission(kind)
    }

    /// A small still picture (JPEG) of a screen, application or window, for
    /// choosing what to add. `None` if the backend can't make one.
    fn thumbnail(&self, _device: &DeviceInfo) -> Option<Vec<u8>> {
        None
    }

    /// The icon (PNG) of the application a screen input records, if it
    /// records one.
    fn app_icon(&self, _device: &DeviceInfo) -> Option<Vec<u8>> {
        None
    }

    /// May we resize the windows of the application `device` records? Only
    /// needed for a chosen size ([`DeviceInfo::frame_size`]) without bars.
    /// `Restricted` if that application can't be resized by others at all.
    ///
    /// With `ask` the OS asks the user if they haven't decided yet, and this
    /// waits for the answer.
    fn resize_permission(&self, _device: &DeviceInfo, _ask: bool) -> Permission {
        Permission::Restricted
    }

    /// Stop the computer from going to sleep on its own, and with `display`
    /// also its display from turning off, until the result is dropped. `None`
    /// if this backend can't.
    fn keep_awake(&self, _display: bool) -> Option<KeepAwake> {
        None
    }

    /// How many bytes are free on the disk that `folder` (which exists) is
    /// on. `None` if this backend can't tell. May take long, so it's called on
    /// a thread of its own (see [`crate::disk`]).
    fn free_space(&self, _folder: &Path) -> Option<u64> {
        None
    }
}

/// One open device. Dropping it closes the device (finishing any file first).
///
/// `Send` means it can be moved to another thread, which is needed because
/// the app keeps sources in shared state.
pub trait Source: Send {
    /// Begin writing to `path`. Should return quickly.
    fn start_recording(&mut self, path: &Path) -> Result<()>;

    /// Stop writing and finish the file (wait until it is fully written).
    /// The device stays open. Does nothing if not recording.
    fn stop_recording(&mut self) -> Result<TrackStats>;

    /// Peak audio level since the last call, `0.0..=1.0`. `None` for video.
    fn level(&self) -> Option<f32> {
        None
    }

    /// How fast its file grows, for sources where that's always the same
    /// (uncompressed sound). `None` for video.
    fn fixed_bits_per_second(&self) -> Option<u64> {
        None
    }

    /// Is data arriving as it should? See [`crate::health`].
    fn health(&self) -> Health {
        Health::unknown()
    }

    /// The newest preview image, for sources that make them.
    fn preview(&self) -> Option<Preview> {
        None
    }

    /// Sequence number of the newest preview (cheap; no image copy).
    fn preview_seq(&self) -> Option<u64> {
        self.preview().map(|p| p.seq)
    }

    /// The window being recorded, and whether it fits the size chosen for its
    /// video. `None` for anything but applications and windows.
    fn window_shape(&self) -> Option<WindowShape> {
        None
    }

    /// Turn preview images on or off.
    fn set_previews(&self, _on: bool) {}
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

    fn open(&self, device: &DeviceInfo, ctx: &RecordContext) -> Result<Box<dyn Source>> {
        self.for_kind(device.kind)?.open(device, ctx)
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

    fn thumbnail(&self, device: &DeviceInfo) -> Option<Vec<u8>> {
        self.for_kind(device.kind).ok()?.thumbnail(device)
    }

    fn app_icon(&self, device: &DeviceInfo) -> Option<Vec<u8>> {
        self.for_kind(device.kind).ok()?.app_icon(device)
    }

    fn resize_permission(&self, device: &DeviceInfo, ask: bool) -> Permission {
        self.for_kind(device.kind)
            .map(|b| b.resize_permission(device, ask))
            .unwrap_or(Permission::Restricted)
    }

    /// The first backend that can keeps the computer awake for all of them.
    fn keep_awake(&self, display: bool) -> Option<KeepAwake> {
        self.backends.iter().find_map(|b| b.keep_awake(display))
    }

    /// From the first backend that knows.
    fn free_space(&self, folder: &Path) -> Option<u64> {
        self.backends.iter().find_map(|b| b.free_space(folder))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::MonotonicClock;
    use crate::fake::FakeBackend;

    fn ctx() -> RecordContext {
        RecordContext::new(MonotonicClock::shared())
    }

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

        drop(composite.open(&devices[1], &ctx()).unwrap());
        assert!(cam_log.events().is_empty());
        assert_eq!(mic_log.events(), vec!["open m", "close m"]);
    }

    #[test]
    fn composite_reports_unsupported_kinds() {
        let composite = CompositeBackend::new(vec![Box::new(
            FakeBackend::new(vec![]).handling(&[DeviceKind::Microphone]),
        )]);
        let screen = DeviceInfo::new("s", DeviceKind::Screen, "Display");
        let err = composite.open(&screen, &ctx()).err().unwrap();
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
