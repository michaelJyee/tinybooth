//! The screen of an iPhone or iPad plugged in with a cable, the way QuickTime
//! Player records it. Nothing has to be installed on the phone.
//!
//! macOS offers a plugged-in (and trusted) phone's screen as an AVFoundation
//! capture device, much like a camera, but only to programs that ask for such
//! devices through CoreMediaIO first (see [`allow_phones`]). It delivers
//! picture and sound together ("muxed"), at the phone's own resolution.
//!
//! So this lists them as screens, and records them with the same session,
//! movie file and preview as a camera ([`CameraCapture`]). It needs the
//! *camera* permission, not the screen recording one.

use std::ffi::c_void;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_av_foundation::{
    AVCaptureDevice, AVCaptureDeviceDiscoverySession, AVCaptureDeviceInput, AVCaptureDevicePosition,
    AVCaptureDeviceTypeExternal, AVCaptureInputPort, AVCaptureMovieFileOutput, AVCaptureSession,
    AVCaptureVideoDataOutput, AVMediaTypeAudio, AVMediaTypeMuxed, AVMediaTypeVideo,
};
use objc2_core_media::{CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_foundation::{NSArray, NSString};
use tinybooth_core::device::PHONE_ID_PREFIX;
use tinybooth_core::{
    DeviceInfo, DeviceKind, Error, HealthMeter, PreviewSlot, RecordContext, Result, SharedClock, Source,
    preview,
};

use crate::actor;
use crate::camera::{CameraCapture, Feed, VideoFrameDelegate, small_bgra_settings};
use crate::util::describe;

/// Phones send up to this many frames a second.
const MAX_FPS: f32 = 60.0;
/// The first picture takes about five seconds to arrive.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(15);
/// How long macOS may take to notice a phone after [`allow_phones`].
const APPEAR_TIMEOUT: Duration = Duration::from_millis(1500);
/// macOS's helper doesn't start twice within this time (10 s, and a bit).
const HELPER_PAUSE: Duration = Duration::from_secs(11);

#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreMediaIO", kind = "framework")]
unsafe extern "C" {
    fn CMIOObjectSetPropertyData(
        object: u32,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> i32;
}

/// Ask macOS to offer phones' screens to this process, once a phone is
/// plugged in. Returns when that was done, or `None` if not (yet).
///
/// Doing so starts a helper of macOS's, which stops with the last process
/// using it, and which launchd doesn't start again within ten seconds.
/// Asking in between fails, and this process then never sees any phone. So
/// the time is noted in a file, for a Tinybooth started right after another.
fn allow_phones() -> Option<Instant> {
    static ALLOWED: Mutex<Option<Instant>> = Mutex::new(None);
    let mut allowed = ALLOWED.lock().unwrap_or_else(|p| p.into_inner());
    if allowed.is_some() {
        return *allowed;
    }
    let note = std::env::temp_dir().join("tinybooth-phone-helper");
    if !plugged_in() || asked_recently(&note) {
        return None;
    }
    let _ = std::fs::write(&note, "");
    let address = PropertyAddress {
        selector: u32::from_be_bytes(*b"yes "), // kCMIOHardwarePropertyAllowScreenCaptureDevices
        scope: u32::from_be_bytes(*b"glob"),    // kCMIOObjectPropertyScopeGlobal
        element: 0,                             // kCMIOObjectPropertyElementMain
    };
    let on: u32 = 1;
    // SAFETY: object 1 is kCMIOObjectSystemObject; the pointers are valid
    // for the call and the size matches. If it fails, no phones show up.
    unsafe { CMIOObjectSetPropertyData(1, &address, 0, std::ptr::null(), 4, (&raw const on).cast()) };
    *allowed = Some(Instant::now());
    *allowed
}

/// Was `note` written less than [`HELPER_PAUSE`] ago?
fn asked_recently(note: &Path) -> bool {
    std::fs::metadata(note)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < HELPER_PAUSE))
}

/// Plugged-in iPhones and iPads, as screens.
pub fn list() -> Vec<DeviceInfo> {
    let Some(allowed) = allow_phones() else {
        return Vec::new(); // the app looks again every few seconds
    };
    loop {
        let phones = connected();
        // Give macOS a moment right after asking.
        if !phones.is_empty() || allowed.elapsed() > APPEAR_TIMEOUT {
            return phones;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn connected() -> Vec<DeviceInfo> {
    // SAFETY: plain AVFoundation queries with valid constant arguments.
    unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &NSArray::from_slice(&[AVCaptureDeviceTypeExternal]),
            AVMediaTypeMuxed,
            AVCaptureDevicePosition::Unspecified,
        )
        .devices()
        .iter()
        .filter(|d| d.modelID().to_string() == "iOS Device")
        .map(|d| {
            DeviceInfo::new(
                format!("{PHONE_ID_PREFIX}{}", d.uniqueID()),
                DeviceKind::Screen,
                d.localizedName().to_string(),
            )
            .with_detail("Plugged in")
        })
        .collect()
    }
}

/// Is an iPhone or iPad on a USB port (trusted or not)?
fn plugged_in() -> bool {
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceNameMatching(name: *const std::ffi::c_char) -> *mut c_void;
        fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
        fn IOObjectRelease(object: u32) -> i32;
    }
    [c"iPhone", c"iPad"].iter().any(|name| {
        // SAFETY: the name is a C string; IOServiceGetMatchingService consumes
        // the dictionary; a found service is released.
        unsafe {
            let service = IOServiceGetMatchingService(0, IOServiceNameMatching(name.as_ptr()));
            service != 0 && IOObjectRelease(service) == 0
        }
    })
}

/// Open a phone's screen: it starts running (health, preview) but doesn't
/// record yet.
pub fn open(device: &DeviceInfo, ctx: &RecordContext) -> Result<Box<dyn Source>> {
    let health = HealthMeter::new(ctx.clock.clone());
    let preview = PreviewSlot::new();
    preview.set_enabled(ctx.previews);
    let feed = Arc::new(Feed::uneven(health.clone(), preview.clone(), MAX_FPS));
    let device_for_thread = device.clone();
    let clock = ctx.clock.clone();
    let source = actor::spawn(device, health, preview, move || {
        capture(device_for_thread, feed, clock)
    })?;
    Ok(Box::new(source))
}

fn capture(device: DeviceInfo, feed: Arc<Feed>, clock: SharedClock) -> Result<CameraCapture> {
    let id = device.id.strip_prefix(PHONE_ID_PREFIX).unwrap_or(&device.id);
    // SAFETY: standard AVFoundation setup, all on this (the actor) thread.
    unsafe {
        let phone = AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id))
            .ok_or_else(|| Error::device(&device, "not connected any more"))?;
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&phone)
            .map_err(|e| Error::device(&device, format!("cannot open the phone: {}", describe(&e))))?;

        let session = AVCaptureSession::new();
        session.beginConfiguration();
        let output = AVCaptureMovieFileOutput::new();
        // Write a recoverable fragment every 2 s: a crash loses at most that.
        output.setMovieFragmentInterval(CMTime::new(2, 1));
        let frames = AVCaptureVideoDataOutput::new();
        frames.setAlwaysDiscardsLateVideoFrames(true);
        let ready = session.canAddInput(&input) && {
            session.addInput(&input);
            session.canAddOutput(&output)
        };
        if ready {
            session.addOutput(&output);
            if session.canAddOutput(&frames) {
                session.addOutput(&frames);
            }
            // Its sound comes along with the picture: keep it only if wanted.
            for connection in output.connections().iter() {
                let carries = |kind| {
                    connection
                        .inputPorts()
                        .iter()
                        .any(|p| Some(&*p.mediaType()) == kind)
                };
                connection.setEnabled(
                    carries(AVMediaTypeVideo) || (carries(AVMediaTypeAudio) && device.records_audio()),
                );
            }
        }
        session.commitConfiguration();
        if !ready {
            return Err(Error::device(
                &device,
                "the phone is busy (in use by another app?)",
            ));
        }

        let queue = DispatchQueue::new(&format!("tinybooth.{}.frames", device.label()), None);
        frames.setVideoSettings(Some(&small_bgra_settings(320, 692)));
        let frame_delegate = VideoFrameDelegate::new(feed.clone());
        frames.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*frame_delegate)), Some(&queue));
        session.startRunning();

        // Wait for the picture, so that recordings start right away.
        let started = Instant::now();
        while !feed.has_frames() {
            if !session.isRunning() || started.elapsed() > FIRST_FRAME_TIMEOUT {
                session.stopRunning();
                return Err(Error::device(
                    &device,
                    "no picture from the phone. Unlock it, tap Trust if it asks, and switch it on again",
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        let screen = input
            .ports()
            .iter()
            .find(|p| Some(&*p.mediaType()) == AVMediaTypeVideo);
        let mut capture = CameraCapture {
            resolution: String::new(),
            device,
            clock,
            session,
            output,
            feed,
            frames,
            _frame_delegate: frame_delegate,
            _queue: queue,
            take: None,
            phone: screen.map(|port| PhoneScreen { port, size: (0, 0) }),
        };
        capture.follow_rotation();
        Ok(capture)
    }
}

/// Where to look up the size of the phone's picture, which changes when the
/// phone is turned.
pub(crate) struct PhoneScreen {
    port: Retained<AVCaptureInputPort>,
    size: (u32, u32),
}

impl CameraCapture {
    /// Phones only: when the picture's size changed, give the preview the same
    /// shape.
    pub(crate) fn follow_rotation(&mut self) {
        let Some(phone) = &mut self.phone else { return };
        // SAFETY: plain property reads, on the thread that owns the session.
        let Some(format) = (unsafe { phone.port.formatDescription() }) else {
            return;
        };
        // SAFETY: as above.
        let size = unsafe { CMVideoFormatDescriptionGetDimensions(&format) };
        let size = (size.width.max(0) as u32, size.height.max(0) as u32);
        if size == phone.size || size.0 == 0 || size.1 == 0 {
            return;
        }
        phone.size = size;
        let (width, height) = preview::preview_size(size.0, size.1);
        // SAFETY: as above.
        unsafe {
            self.frames
                .setVideoSettings(Some(&small_bgra_settings(width, height)))
        };
        let audio = if self.device.records_audio() {
            " + audio"
        } else {
            ""
        };
        self.resolution = format!("{}x{}{audio}", size.0, size.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_only_after_a_recent_ask() {
        let dir = std::env::temp_dir().join(format!("tinybooth-phone-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let note = dir.join("note");
        assert!(!asked_recently(&note), "never asked");
        std::fs::write(&note, "").unwrap();
        assert!(asked_recently(&note));
        let file = std::fs::File::options().write(true).open(&note).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        assert!(!asked_recently(&note), "long ago");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
