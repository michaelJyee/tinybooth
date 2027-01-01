//! # tinybooth-platform
//!
//! One function, [`backend`], that returns everything this computer can
//! record. Both the CLI and the desktop app call it, so they always agree.
//!
//! | OS      | Cameras            | Microphones | Screens            |
//! |---------|--------------------|-------------|--------------------|
//! | macOS   | AVFoundation       | cpal        | ScreenCaptureKit   |
//! | Windows | *planned*          | cpal        | *planned*          |
//! | Linux   | *planned*          | cpal        | *planned*          |
//!
//! Set `TINYBOOTH_FAKE=1` to get pretend devices instead (no hardware or
//! permissions needed) — handy for trying the UI or writing tests.

use tinybooth_core::fake::FakeBackend;
use tinybooth_core::{Backend, CompositeBackend};

/// Name of the environment variable that switches to fake devices.
pub const FAKE_ENV: &str = "TINYBOOTH_FAKE";

/// True when `TINYBOOTH_FAKE` is set to anything but `0` or empty.
pub fn fake_requested() -> bool {
    std::env::var(FAKE_ENV).is_ok_and(|v| !v.is_empty() && v != "0")
}

/// All recording backends for this platform, combined into one.
pub fn backend() -> Box<dyn Backend> {
    if fake_requested() {
        // Show every health colour (and a muted microphone) so the UI can be tried without hardware.
        return Box::new(
            FakeBackend::demo()
                .with_free_space(50_000_000_000)
                .with_health("fake-cam-2", tinybooth_core::HealthLevel::Struggling)
                .with_health("fake-mic-2", tinybooth_core::HealthLevel::Dropping)
                .with_sound("fake-mic-1", tinybooth_core::SoundWarning::NoSound),
        );
    }
    Box::new(CompositeBackend::new(native_backends()))
}

#[cfg(target_os = "macos")]
fn native_backends() -> Vec<Box<dyn Backend>> {
    // On macOS, microphone permission is managed by AVFoundation, so let the
    // audio crate ask through the macOS crate.
    tinybooth_audio::set_permission_hook(|kind, request| {
        if request {
            tinybooth_macos::permissions::request(kind)
        } else {
            tinybooth_macos::permissions::check(kind)
        }
    });
    vec![
        Box::new(tinybooth_macos::MacBackend::new()),
        Box::new(tinybooth_audio::AudioBackend::new()),
    ]
}

#[cfg(not(target_os = "macos"))]
fn native_backends() -> Vec<Box<dyn Backend>> {
    vec![Box::new(tinybooth_audio::AudioBackend::new())]
}

/// Keep the main thread servicing OS events until `done()` is true.
///
/// Command-line programs call this on the main thread while the real work
/// runs on another thread: on macOS some permission prompts and capture
/// callbacks are delivered through the main thread's run loop.
pub fn run_main_loop_until(done: impl Fn() -> bool) {
    #[cfg(target_os = "macos")]
    tinybooth_macos::runloop::run_until(done);
    #[cfg(not(target_os = "macos"))]
    while !done() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinybooth_core::DeviceKind;

    #[test]
    fn native_backend_covers_microphones_everywhere() {
        // Doesn't touch hardware: only asks which kinds are supported.
        let kinds: Vec<DeviceKind> = native_backends()
            .iter()
            .flat_map(|b| b.kinds().to_vec())
            .collect();
        assert!(kinds.contains(&DeviceKind::Microphone));
        if cfg!(target_os = "macos") {
            assert!(kinds.contains(&DeviceKind::Camera));
            assert!(kinds.contains(&DeviceKind::Screen));
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn the_mac_can_be_kept_awake() {
        assert!(
            CompositeBackend::new(native_backends())
                .keep_awake(false)
                .is_some()
        );
    }
}
