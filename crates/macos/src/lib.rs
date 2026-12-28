//! # tinybooth-macos
//!
//! Cameras and screens on macOS, using Apple's own frameworks:
//!
//! * **Cameras**: AVFoundation. Each camera gets its own `AVCaptureSession`
//!   with an `AVCaptureMovieFileOutput`, which encodes H.264 in hardware
//!   (VideoToolbox) and writes a QuickTime `.mov` with movie fragments, so a
//!   crash loses at most a few seconds.
//! * **Screens**: ScreenCaptureKit with `SCRecordingOutput` (macOS 15+),
//!   also hardware-encoded straight to `.mov`.
//! * **Permissions**: camera / microphone via `AVCaptureDevice`, screen via
//!   CoreGraphics.
//!
//! Because Rust code never touches individual video frames, recording three
//! 1080p cameras costs almost no CPU.
//!
//! Apple's objects are not thread-safe in general, so every recorder owns a
//! dedicated thread (an "actor") that creates, uses and destroys its objects;
//! the rest of the program just sends it `Start` / `Stop` messages. See
//! [`actor`].
//!
//! On other operating systems this crate is empty.

#[cfg(target_os = "macos")]
pub mod actor;
#[cfg(target_os = "macos")]
mod camera;
#[cfg(target_os = "macos")]
pub mod permissions;
#[cfg(target_os = "macos")]
pub mod runloop;
#[cfg(target_os = "macos")]
mod screen;
#[cfg(target_os = "macos")]
mod util;

#[cfg(target_os = "macos")]
pub use backend::MacBackend;

#[cfg(target_os = "macos")]
mod backend {
    use std::path::Path;

    use tinybooth_core::{Backend, DeviceInfo, DeviceKind, Permission, RecordContext, Recorder, Result};

    use crate::{camera, permissions, screen};

    /// Cameras and screens on macOS. Microphones are handled by
    /// `tinybooth-audio`.
    #[derive(Debug, Default)]
    pub struct MacBackend;

    impl MacBackend {
        pub fn new() -> Self {
            MacBackend
        }
    }

    impl Backend for MacBackend {
        fn name(&self) -> &'static str {
            "macos"
        }

        fn kinds(&self) -> &'static [DeviceKind] {
            &[DeviceKind::Camera, DeviceKind::Screen]
        }

        fn devices(&self) -> Result<Vec<DeviceInfo>> {
            let mut devices = camera::list();
            devices.extend(screen::list());
            Ok(devices)
        }

        fn open(&self, device: &DeviceInfo, path: &Path, ctx: &RecordContext) -> Result<Box<dyn Recorder>> {
            match device.kind {
                DeviceKind::Camera => camera::open(device, path, ctx),
                DeviceKind::Screen => screen::open(device, path, ctx),
                DeviceKind::Microphone => Err(tinybooth_core::Error::Backend(
                    "microphones are recorded by the audio backend".into(),
                )),
            }
        }

        fn permission(&self, kind: DeviceKind) -> Permission {
            permissions::check(kind)
        }

        fn request_permission(&self, kind: DeviceKind) -> Permission {
            permissions::request(kind)
        }
    }
}
