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
//! * **iPhones and iPads** plugged in with a cable: their screen, through
//!   AVFoundation like a camera.
//! * **Permissions**: camera / microphone via `AVCaptureDevice`, screen via
//!   CoreGraphics.
//! * **Resizing windows** to record them in a chosen shape: Apple
//!   events, which macOS allows per application.
//! * **Staying awake** while recording: an IOKit power assertion.
//! * **Free disk space**: from Foundation, the number Finder shows.
//!
//! Full-size video never passes through Rust code: it goes straight from the
//! camera to the hardware encoder to disk, so recording three 1080p cameras
//! costs almost no CPU. Rust only sees a tiny 320-pixel copy of each camera
//! (for the health light and the preview).
//!
//! Apple's objects are not thread-safe in general, so every open device owns a
//! dedicated thread (an "actor") that creates, uses and destroys its objects;
//! the rest of the program just sends it `Start` / `Stop` messages. See
//! [`actor`].
//!
//! On other operating systems this crate is empty.

#[cfg(target_os = "macos")]
pub mod actor;
#[cfg(target_os = "macos")]
mod awake;
#[cfg(target_os = "macos")]
mod camera;
#[cfg(target_os = "macos")]
mod disk;
#[cfg(target_os = "macos")]
pub mod permissions;
#[cfg(target_os = "macos")]
mod phone;
#[cfg(target_os = "macos")]
pub mod runloop;
#[cfg(target_os = "macos")]
mod screen;
#[cfg(target_os = "macos")]
mod util;
#[cfg(target_os = "macos")]
mod window;

#[cfg(target_os = "macos")]
pub use backend::MacBackend;

#[cfg(target_os = "macos")]
mod backend {
    use std::path::Path;

    use tinybooth_core::backend::KeepAwake;
    use tinybooth_core::{Backend, DeviceInfo, DeviceKind, Permission, RecordContext, Result, Source};

    use crate::{awake::Awake, camera, disk, permissions, phone, screen, window};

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
        fn kinds(&self) -> &'static [DeviceKind] {
            &[DeviceKind::Camera, DeviceKind::Screen]
        }

        fn devices(&self) -> Result<Vec<DeviceInfo>> {
            let mut devices = camera::list();
            devices.extend(screen::list());
            devices.extend(phone::list());
            devices.extend(screen::list_apps());
            Ok(devices)
        }

        fn open(&self, device: &DeviceInfo, ctx: &RecordContext) -> Result<Box<dyn Source>> {
            match device.kind {
                DeviceKind::Camera => camera::open(device, ctx),
                DeviceKind::Screen if device.is_phone() => phone::open(device, ctx),
                DeviceKind::Screen => screen::open(device, ctx),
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

        fn thumbnail(&self, device: &DeviceInfo) -> Option<Vec<u8>> {
            match device.kind {
                DeviceKind::Screen => screen::thumbnail(&device.id),
                _ => None,
            }
        }

        fn app_icon(&self, device: &DeviceInfo) -> Option<Vec<u8>> {
            match device.kind {
                DeviceKind::Screen => screen::app_icon(&device.id),
                _ => None,
            }
        }

        fn resize_permission(&self, device: &DeviceInfo, ask: bool) -> Permission {
            match screen::bundle_of(&device.id) {
                Some(bundle) if device.kind == DeviceKind::Screen => window::permission(bundle, ask),
                _ => Permission::Restricted,
            }
        }

        fn keep_awake(&self, display: bool) -> Option<KeepAwake> {
            Some(Box::new(Awake::new(display)?))
        }

        fn free_space(&self, folder: &Path) -> Option<u64> {
            disk::free_space(folder)
        }
    }
}
