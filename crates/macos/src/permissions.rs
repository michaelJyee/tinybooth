//! Asking macOS for permission to use the camera, microphone and screen.
//!
//! macOS attributes the permission to the *app* that runs Tinybooth: the
//! Tinybooth app itself, or your terminal (Terminal, iTerm, VS Code, ...)
//! when using the CLI.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio, AVMediaTypeVideo};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use tinybooth_core::{DeviceKind, Permission};

fn media_type(kind: DeviceKind) -> Option<&'static objc2_av_foundation::AVMediaType> {
    // SAFETY: reading immutable constants exported by AVFoundation.
    unsafe {
        match kind {
            DeviceKind::Camera => AVMediaTypeVideo,
            DeviceKind::Microphone => AVMediaTypeAudio,
            DeviceKind::Screen => None,
        }
    }
}

/// Current permission, without prompting.
pub fn check(kind: DeviceKind) -> Permission {
    match kind {
        DeviceKind::Screen => {
            if CGPreflightScreenCaptureAccess() {
                Permission::Granted
            } else {
                // macOS doesn't tell "denied" apart from "never asked".
                Permission::NotDetermined
            }
        }
        _ => {
            let Some(media) = media_type(kind) else {
                return Permission::Restricted;
            };
            // SAFETY: valid media type constant.
            let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) };
            match status {
                AVAuthorizationStatus::Authorized => Permission::Granted,
                AVAuthorizationStatus::Denied => Permission::Denied,
                AVAuthorizationStatus::Restricted => Permission::Restricted,
                _ => Permission::NotDetermined,
            }
        }
    }
}

/// Ask for permission, showing the system prompt if the user hasn't decided
/// yet, and wait (up to two minutes) for the answer.
pub fn request(kind: DeviceKind) -> Permission {
    match kind {
        DeviceKind::Screen => {
            // Shows the prompt (once per app). The grant only takes effect
            // after the app restarts, which the error hint explains.
            if CGRequestScreenCaptureAccess() {
                Permission::Granted
            } else {
                Permission::Denied
            }
        }
        _ => {
            let current = check(kind);
            if current != Permission::NotDetermined {
                return current;
            }
            let Some(media) = media_type(kind) else {
                return Permission::Restricted;
            };
            let (tx, rx) = mpsc::channel();
            let handler = RcBlock::new(move |granted: Bool| {
                let _ = tx.send(granted.as_bool());
            });
            // SAFETY: valid media type; the block lives until called.
            unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &handler) };
            match rx.recv_timeout(Duration::from_secs(120)) {
                Ok(true) => Permission::Granted,
                Ok(false) => Permission::Denied,
                Err(_) => Permission::NotDetermined,
            }
        }
    }
}
