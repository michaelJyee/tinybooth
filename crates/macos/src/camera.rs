//! Cameras via AVFoundation.
//!
//! One camera = one `AVCaptureSession`, running from the moment the camera is
//! switched on, with two outputs:
//!
//! ```text
//!                                              ┌─► AVCaptureMovieFileOutput ─► camN.mov
//! AVCaptureDevice ─► AVCaptureSession ─────────┤     (full quality, hardware H.264,
//!                                              │      only while recording)
//!                                              └─► AVCaptureVideoDataOutput ─► health + preview
//!                                                    (scaled to 320 px wide in hardware)
//! ```
//!
//! The second output is tiny (about 1/36 of a 1080p frame), so watching every
//! frame for health and turning a few per second into JPEG previews costs very
//! little. It is set to *discard late frames*: if the preview code ever falls
//! behind, macOS drops frames for the preview only; the recording never waits.
//!
//! The session asks for 1080p and falls back to the camera's best preset.
//! UVC webcams deliver compressed MJPEG over USB on their own when the
//! bandwidth requires it, so three 1080p webcams fit on USB 2.0 busses.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession, AVCaptureDeviceFormat,
    AVCaptureDeviceInput, AVCaptureDevicePosition, AVCaptureDeviceTypeBuiltInWideAngleCamera,
    AVCaptureDeviceTypeExternal, AVCaptureDeviceTypeMicrophone, AVCaptureFileOutput,
    AVCaptureFileOutputRecordingDelegate, AVCaptureMovieFileOutput, AVCaptureOutput, AVCaptureSession,
    AVCaptureSessionPreset, AVCaptureSessionPreset1920x1080, AVCaptureSessionPresetHigh,
    AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate,
    AVErrorRecordingSuccessfullyFinishedKey, AVMediaTypeAudio, AVMediaTypeVideo,
};
use objc2_core_media::{CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString, NSURL,
};
use tinybooth_core::health::GapDetector;
use tinybooth_core::preview::{self, encode_bgra_jpeg};
use tinybooth_core::{
    DeviceInfo, DeviceKind, Error, HealthMeter, PreviewSlot, RecordContext, Result, SharedClock, Source,
    TrackStats, VideoMode,
};

use crate::actor::{self, Capture};
use crate::phone::PhoneScreen;
use crate::util::{RecState, describe};

/// How long to wait for a camera to deliver its first recorded frame.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for a file to be finalized after stopping.
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
/// A gap this many frames long (or longer) counts as dropped video. Cameras
/// lower their frame rate in dim light (30 → 15 fps); that shows up as
/// "running slow", not as dropped frames.
const GAP_FRAMES: f64 = 2.5;
/// Assumed frame rate when the camera doesn't say.
const DEFAULT_FPS: f64 = 30.0;
/// `kCVPixelFormatType_32BGRA`.
pub(crate) const BGRA: u32 = 0x4247_5241;

/// List connected cameras (built-in, USB/UVC, and Continuity cameras), each
/// with its own built-in microphone if it has one.
pub fn list() -> Vec<DeviceInfo> {
    let mics = microphones();
    // SAFETY: plain AVFoundation queries with valid constant arguments.
    unsafe {
        let types = NSArray::from_slice(&[
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            AVCaptureDeviceTypeExternal,
        ]);
        let discovery = AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &types,
            AVMediaTypeVideo,
            AVCaptureDevicePosition::Unspecified,
        );
        discovery
            .devices()
            .iter()
            .map(|d| {
                let (width, height) = dimensions(&d.activeFormat());
                DeviceInfo {
                    modes: modes(&d),
                    ..DeviceInfo::new(
                        d.uniqueID().to_string(),
                        DeviceKind::Camera,
                        d.localizedName().to_string(),
                    )
                    .with_detail(format!("{width}x{height}"))
                }
            })
            .map(|mut camera| {
                camera.camera_mic = tinybooth_core::device::camera_mic(&camera.name, &mics, BUILT_IN_MIC);
                camera
            })
            .collect()
    }
}

/// A camera format's `(width, height)` in pixels.
fn dimensions(format: &AVCaptureDeviceFormat) -> (u32, u32) {
    // SAFETY: plain property reads.
    let dims = unsafe { CMVideoFormatDescriptionGetDimensions(&format.formatDescription()) };
    (dims.width.max(0) as u32, dims.height.max(0) as u32)
}

/// The resolutions and frame rates `device` offers.
fn modes(device: &AVCaptureDevice) -> Vec<VideoMode> {
    // SAFETY: plain property reads.
    unsafe {
        let mut found = Vec::new();
        for format in device.formats().iter() {
            let (width, height) = dimensions(&format);
            for range in format.videoSupportedFrameRateRanges().iter() {
                found.push((width, height, range.minFrameRate(), range.maxFrameRate()));
            }
        }
        tinybooth_core::device::video_modes(found)
    }
}

/// `kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange` and `...FullRange`:
/// the formats AVFoundation records most efficiently, preferred when a
/// camera offers the same size in several pixel formats.
const PREFERRED_SUBTYPES: [u32; 2] = [0x3432_3076, 0x3432_3066]; // '420v', '420f'

/// Switch `device` into `mode`: pick the format with that size whose frame
/// rates include it, and set the frame rate. Call once the session is running
/// (a mode set before is undone when it starts).
///
/// SAFETY: call on the actor thread that owns the session.
unsafe fn apply_mode(device: &AVCaptureDevice, info: &DeviceInfo, mode: VideoMode) -> Result<()> {
    unsafe {
        let wanted = f64::from(mode.fps);
        let mut best = None;
        for format in device.formats().iter() {
            if dimensions(&format) != (mode.width, mode.height) {
                continue;
            }
            // The range that covers the rate, allowing 29.97 for "30".
            let Some(range) = format
                .videoSupportedFrameRateRanges()
                .iter()
                .find(|r| r.minFrameRate() - 0.5 <= wanted && wanted <= r.maxFrameRate() + 0.5)
            else {
                continue;
            };
            let subtype = format.formatDescription().media_sub_type();
            let preferred = PREFERRED_SUBTYPES.contains(&subtype);
            if best.is_none() || preferred {
                best = Some((format.clone(), range.clone()));
                if preferred {
                    break;
                }
            }
        }
        let (format, range) =
            best.ok_or_else(|| Error::device(info, format!("doesn't offer {mode} any more")))?;

        // One frame's duration. Asking for a rate outside the range makes
        // AVFoundation throw, so stay inside it: "30" on a 29.97 camera
        // becomes 29.97.
        let duration = if wanted >= range.maxFrameRate() {
            range.minFrameDuration()
        } else if wanted <= range.minFrameRate() {
            range.maxFrameDuration()
        } else {
            CMTime::new(1, mode.fps as i32)
        };

        device
            .lockForConfiguration()
            .map_err(|e| Error::device(info, format!("cannot change camera settings: {}", describe(&e))))?;
        let result = objc_try(info, &format!("cannot switch to {mode}"), || {
            device.setActiveFormat(&format);
            device.setActiveVideoMinFrameDuration(duration);
            device.setActiveVideoMaxFrameDuration(duration);
        });
        device.unlockForConfiguration();
        result
    }
}

/// Run AVFoundation calls that may throw an Objective-C exception (e.g. a
/// setting the camera rejects), turning one into an error instead of letting
/// it abort the whole app.
fn objc_try<R>(device: &DeviceInfo, what: &str, f: impl FnOnce() -> R) -> Result<R> {
    objc2::exception::catch(std::panic::AssertUnwindSafe(f)).map_err(|e| {
        let reason = e.map(|e| e.to_string()).unwrap_or_else(|| "unknown error".into());
        Error::device(device, format!("{what}: {reason}"))
    })
}

/// AVFoundation's id for the Mac's built-in microphone.
const BUILT_IN_MIC: &str = "BuiltInMicrophoneDevice";

/// Microphones as AVFoundation sees them: (unique id, name).
fn microphones() -> Vec<(String, String)> {
    // SAFETY: plain AVFoundation queries with valid constant arguments.
    unsafe {
        let types = NSArray::from_slice(&[AVCaptureDeviceTypeMicrophone, AVCaptureDeviceTypeExternal]);
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &types,
            AVMediaTypeAudio,
            AVCaptureDevicePosition::Unspecified,
        )
        .devices()
        .iter()
        .map(|d| (d.uniqueID().to_string(), d.localizedName().to_string()))
        .collect()
    }
}

/// Add the camera's own microphone to `session`, so its sound goes into the
/// same movie file. Only called when the camera has one and it's wanted.
///
/// SAFETY: call while `session` is being configured, on the actor thread.
unsafe fn add_camera_mic(session: &AVCaptureSession, device: &DeviceInfo, mic_id: &str) -> Result<()> {
    unsafe {
        let mic = AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(mic_id))
            .ok_or_else(|| Error::device(device, "the camera's microphone is not connected any more"))?;
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&mic).map_err(|e| {
            Error::device(
                device,
                format!("cannot open the camera's microphone: {}", describe(&e)),
            )
        })?;
        if !session.canAddInput(&input) {
            return Err(Error::device(device, "cannot record the camera's microphone"));
        }
        session.addInput(&input);
        Ok(())
    }
}

/// Open a camera: it starts running (health, preview) but doesn't record yet.
pub fn open(device: &DeviceInfo, ctx: &RecordContext) -> Result<Box<dyn Source>> {
    let health = HealthMeter::new(ctx.clock.clone());
    let preview = PreviewSlot::new();
    preview.set_enabled(ctx.previews);
    let feed = Arc::new(Feed::new(health.clone(), preview.clone()));
    let device_for_thread = device.clone();
    let clock = ctx.clock.clone();
    let source = actor::spawn(device, health, preview, move || {
        CameraCapture::new(device_for_thread, feed, clock)
    })?;
    Ok(Box::new(source))
}

/// What the video-frame delegate updates for every frame (on macOS's queue).
pub(crate) struct Feed {
    health: HealthMeter,
    preview: PreviewSlot,
    recording: AtomicBool,
    seen: AtomicBool,
    inner: Mutex<FeedInner>,
}

struct FeedInner {
    gaps: GapDetector,
    frame: Duration,
    last_preview: Option<Instant>,
}

impl Feed {
    fn new(health: HealthMeter, preview: PreviewSlot) -> Self {
        let feed = Feed {
            health,
            preview,
            recording: AtomicBool::new(false),
            seen: AtomicBool::new(false),
            inner: Mutex::new(FeedInner {
                gaps: GapDetector::new(Duration::ZERO),
                frame: Duration::ZERO,
                last_preview: None,
            }),
        };
        feed.set_fps(DEFAULT_FPS);
        feed
    }

    /// For a source that sends frames when it likes, at most `max_fps`: gaps
    /// between them are normal, not lost video.
    pub(crate) fn uneven(health: HealthMeter, preview: PreviewSlot, max_fps: f32) -> Self {
        let feed = Feed::new(health, preview);
        feed.health.set_max_rate(max_fps);
        let mut inner = feed.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.gaps = GapDetector::new(Duration::from_secs(u64::from(u32::MAX)));
        drop(inner);
        feed
    }

    /// Has any frame arrived yet?
    pub(crate) fn has_frames(&self) -> bool {
        self.seen.load(Ordering::Relaxed)
    }

    fn set_fps(&self, fps: f64) {
        let fps = if fps.is_finite() && fps > 0.0 {
            fps
        } else {
            DEFAULT_FPS
        };
        self.health.set_expected_rate(fps as f32);
        let frame = Duration::from_secs_f64(1.0 / fps);
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.frame = frame;
        // `observe` reports gaps beyond one frame + tolerance.
        inner.gaps = GapDetector::new(frame.mul_f64(GAP_FRAMES - 1.0));
    }

    /// A frame arrived (`dropped`: it was captured, and recorded, but came
    /// too late for the preview). Returns true if a preview should be made.
    fn frame(&self, pts: Option<Duration>, dropped: bool) -> bool {
        self.health.frames(1);
        self.seen.store(true, Ordering::Relaxed);
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(pts) = pts {
            let frame = inner.frame;
            if let Some(gap) = inner.gaps.observe(pts, frame) {
                self.health.dropped(gap);
            }
        }
        if dropped || !self.preview.is_enabled() {
            return false;
        }
        let interval = if self.recording.load(Ordering::Relaxed) {
            preview::INTERVAL_RECORDING
        } else {
            preview::INTERVAL_IDLE
        };
        let now = Instant::now();
        if inner
            .last_preview
            .is_some_and(|t| now.duration_since(t) < interval)
        {
            return false;
        }
        inner.last_preview = Some(now);
        true
    }
}

/// Presentation time of a sample buffer, if valid.
fn pts(sample: &CMSampleBuffer) -> Option<Duration> {
    // SAFETY: reading a property of a valid sample buffer.
    let seconds = unsafe { sample.presentation_time_stamp().seconds() };
    (seconds.is_finite() && seconds >= 0.0).then(|| Duration::from_secs_f64(seconds))
}

/// Turn a (small, BGRA) video frame into a JPEG preview.
pub(crate) fn publish_preview(sample: &CMSampleBuffer, slot: &PreviewSlot) {
    if let Some((w, h, jpeg)) = sample_jpeg(sample) {
        slot.publish(w, h, jpeg);
    }
}

/// A (small, BGRA) video frame as `(width, height, JPEG)`.
pub(crate) fn sample_jpeg(sample: &CMSampleBuffer) -> Option<(u32, u32, Vec<u8>)> {
    // SAFETY: the pixel buffer is locked while we read it, and the slice
    // covers exactly the locked rows.
    unsafe {
        let pixels = sample.image_buffer()?;
        if CVPixelBufferLockBaseAddress(&pixels, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        let base = CVPixelBufferGetBaseAddress(&pixels) as *const u8;
        let (w, h) = (CVPixelBufferGetWidth(&pixels), CVPixelBufferGetHeight(&pixels));
        let stride = CVPixelBufferGetBytesPerRow(&pixels);
        let mut out = None;
        if !base.is_null() && w > 0 && h > 0 {
            let data = std::slice::from_raw_parts(base, stride * h);
            out = encode_bgra_jpeg(w as u32, h as u32, stride, data).map(|jpeg| (w as u32, h as u32, jpeg));
        }
        CVPixelBufferUnlockBaseAddress(&pixels, CVPixelBufferLockFlags::ReadOnly);
        out
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and we don't implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "TinyboothVideoFrameDelegate"]
    #[ivars = Arc<Feed>]
    pub(crate) struct VideoFrameDelegate;

    unsafe impl NSObjectProtocol for VideoFrameDelegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for VideoFrameDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(&self, _output: &AVCaptureOutput, sample: &CMSampleBuffer, _connection: &AVCaptureConnection) {
            let feed = self.ivars();
            if feed.frame(pts(sample), false) {
                publish_preview(sample, &feed.preview);
            }
        }

        #[unsafe(method(captureOutput:didDropSampleBuffer:fromConnection:))]
        fn did_drop(&self, _output: &AVCaptureOutput, sample: &CMSampleBuffer, _connection: &AVCaptureConnection) {
            self.ivars().frame(pts(sample), true);
        }
    }
);

impl VideoFrameDelegate {
    pub(crate) fn new(feed: Arc<Feed>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(feed);
        // SAFETY: NSObject's init is always safe to call on a fresh allocation.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and we don't implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "TinyboothFileRecordingDelegate"]
    #[ivars = Arc<RecState>]
    pub(crate) struct FileRecordingDelegate;

    unsafe impl NSObjectProtocol for FileRecordingDelegate {}

    unsafe impl AVCaptureFileOutputRecordingDelegate for FileRecordingDelegate {
        #[unsafe(method(captureOutput:didStartRecordingToOutputFileAtURL:fromConnections:))]
        fn did_start_recording(
            &self,
            _output: &AVCaptureFileOutput,
            _file_url: &NSURL,
            _connections: &NSArray<AVCaptureConnection>,
        ) {
            self.ivars().mark_started();
        }

        #[unsafe(method(captureOutput:didFinishRecordingToOutputFileAtURL:fromConnections:error:))]
        fn did_finish_recording(
            &self,
            _output: &AVCaptureFileOutput,
            _file_url: &NSURL,
            _connections: &NSArray<AVCaptureConnection>,
            error: Option<&NSError>,
        ) {
            let failure = error.filter(|e| !finished_successfully(e)).map(describe);
            self.ivars().mark_finished(failure);
        }
    }
);

impl FileRecordingDelegate {
    fn new(state: Arc<RecState>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(state);
        // SAFETY: NSObject's init is always safe to call on a fresh allocation.
        unsafe { msg_send![super(this), init] }
    }
}

/// AVFoundation sometimes reports an "error" whose user info says the file
/// is actually complete and fine (e.g. the disk-space limit was reached).
fn finished_successfully(error: &NSError) -> bool {
    // SAFETY: reading a constant key, then a dictionary lookup.
    unsafe {
        let Some(key) = AVErrorRecordingSuccessfullyFinishedKey else {
            return false;
        };
        error
            .userInfo()
            .objectForKey(key)
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .is_some_and(|n| n.boolValue())
    }
}

/// A running camera, or the screen of a plugged-in phone (see [`crate::phone`]).
pub(crate) struct CameraCapture {
    pub(crate) device: DeviceInfo,
    pub(crate) clock: SharedClock,
    pub(crate) session: Retained<AVCaptureSession>,
    pub(crate) output: Retained<AVCaptureMovieFileOutput>,
    pub(crate) feed: Arc<Feed>,
    pub(crate) frames: Retained<AVCaptureVideoDataOutput>,
    // Kept alive while the session runs.
    pub(crate) _frame_delegate: Retained<VideoFrameDelegate>,
    pub(crate) _queue: DispatchRetained<DispatchQueue>,
    /// The recording in progress, if any.
    pub(crate) take: Option<(Retained<FileRecordingDelegate>, Arc<RecState>)>,
    pub(crate) resolution: String,
    /// Phones only.
    pub(crate) phone: Option<PhoneScreen>,
}

/// Settings asking for small BGRA frames, `width` wide.
pub(crate) fn small_bgra_settings(width: u32, height: u32) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys = [
        NSString::from_str("PixelFormatType"), // kCVPixelBufferPixelFormatTypeKey
        NSString::from_str("Width"),           // kCVPixelBufferWidthKey
        NSString::from_str("Height"),          // kCVPixelBufferHeightKey
    ];
    let values = [
        NSNumber::new_u32(BGRA),
        NSNumber::new_u32(width),
        NSNumber::new_u32(height),
    ];
    let keys: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let values: Vec<&AnyObject> = values.iter().map(|v| -> &AnyObject { v }).collect();
    NSDictionary::from_slices(&keys, &values)
}

impl CameraCapture {
    fn new(device: DeviceInfo, feed: Arc<Feed>, clock: SharedClock) -> Result<Self> {
        // SAFETY: standard AVFoundation setup, all on this (the actor) thread.
        unsafe {
            let av_device = AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(&device.id))
                .ok_or_else(|| Error::device(&device, "not connected any more"))?;
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&av_device)
                .map_err(|e| Error::device(&device, format!("cannot open camera: {}", describe(&e))))?;

            let session = AVCaptureSession::new();
            session.beginConfiguration();
            if !session.canAddInput(&input) {
                session.commitConfiguration();
                return Err(Error::device(&device, "camera is busy (in use by another app?)"));
            }
            session.addInput(&input);
            if device.records_audio()
                && let Some(mic_id) = device.camera_mic.as_deref()
                && let Err(e) = add_camera_mic(&session, &device, mic_id)
            {
                session.commitConfiguration();
                return Err(e);
            }

            // Automatic: 1080p if the camera can, otherwise its best. A chosen
            // mode is set on the camera itself below, once the session is
            // configured; macOS then switches the session to "input priority"
            // (the camera's format decides) by itself.
            if device.video_mode.is_none() {
                let preset: &AVCaptureSessionPreset = match AVCaptureSessionPreset1920x1080 {
                    p if session.canSetSessionPreset(p) => p,
                    _ => AVCaptureSessionPresetHigh,
                };
                session.setSessionPreset(preset);
            }

            let output = AVCaptureMovieFileOutput::new();
            // Write a recoverable fragment every 2 s: a crash loses at most that.
            output.setMovieFragmentInterval(CMTime::new(2, 1));
            if !session.canAddOutput(&output) {
                session.commitConfiguration();
                return Err(Error::device(&device, "cannot record this camera to a file"));
            }
            session.addOutput(&output);

            // The small frame feed for health and previews.
            let frames = AVCaptureVideoDataOutput::new();
            frames.setAlwaysDiscardsLateVideoFrames(true);
            let queue = DispatchQueue::new(&format!("tinybooth.{}.frames", device.label()), None);
            if session.canAddOutput(&frames) {
                session.addOutput(&frames);
            }
            session.commitConfiguration();

            // Previews are small copies with the recording's shape. Set before
            // the mode below: changing an output's settings later makes the
            // session re-apply its own choice of format.
            let (width, height) = match device.video_mode {
                Some(mode) => (mode.width, mode.height),
                None => dimensions(&av_device.activeFormat()),
            };
            let (pw, ph) = preview::preview_size(width, height);
            frames.setVideoSettings(Some(&small_bgra_settings(pw, ph)));
            let frame_delegate = VideoFrameDelegate::new(feed.clone());
            frames.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*frame_delegate)),
                Some(&queue),
            );

            session.startRunning();
            if !session.isRunning() {
                return Err(Error::device(&device, "camera did not start"));
            }

            // A chosen mode is set once the session runs: setting it earlier
            // is undone when the session starts.
            if let Some(mode) = device.video_mode {
                apply_mode(&av_device, &device, mode)?;
            }

            // Now that the format is settled, tell the health meter the frame rate.
            let frame = av_device.activeVideoMinFrameDuration().seconds();
            let fps = if frame.is_finite() && frame > 0.0 {
                1.0 / frame
            } else {
                DEFAULT_FPS
            };
            feed.set_fps(fps);

            let (width, height) = dimensions(&av_device.activeFormat());
            Ok(CameraCapture {
                resolution: format!(
                    "{width}x{height} @ {fps:.0} fps{}",
                    if device.records_audio() { " + audio" } else { "" }
                ),
                device,
                clock,
                session,
                output,
                feed,
                frames,
                _frame_delegate: frame_delegate,
                _queue: queue,
                take: None,
                phone: None,
            })
        }
    }
}

impl Capture for CameraCapture {
    fn start_recording(&mut self, path: &Path) -> Result<()> {
        let path_str = path
            .to_str()
            .ok_or_else(|| Error::device(&self.device, "output path is not valid UTF-8"))?;
        let state = Arc::new(RecState::new(self.clock.clone()));
        let delegate = FileRecordingDelegate::new(state.clone());
        // SAFETY: objects were created on this thread and are used only here.
        unsafe {
            if !self.session.isRunning() {
                return Err(Error::device(&self.device, "camera stopped (unplugged?)"));
            }
            self.output.startRecordingToOutputFileURL_recordingDelegate(
                &NSURL::fileURLWithPath(&NSString::from_str(path_str)),
                ProtocolObject::from_ref(&*delegate),
            );
        }
        let events = state.wait(START_TIMEOUT, |e| e.started.is_some() || e.finished.is_some());
        if let Some(Some(error)) = events.finished {
            return Err(Error::device(&self.device, error));
        }
        self.feed.recording.store(true, Ordering::Relaxed);
        self.take = Some((delegate, state));
        // If the first frame is slow we keep going; the manifest will say if
        // the camera never delivered anything.
        Ok(())
    }

    fn stop_recording(&mut self) -> Result<TrackStats> {
        let Some((_delegate, state)) = self.take.take() else {
            return Ok(TrackStats::default());
        };
        self.feed.recording.store(false, Ordering::Relaxed);
        // SAFETY: as above.
        unsafe { self.output.stopRecording() };
        let stopped_at = state.now();
        let events = state.wait(STOP_TIMEOUT, |e| e.finished.is_some());
        self.feed.health.set_bytes(0);
        match events.finished {
            None => Err(Error::device(&self.device, "timed out finishing the video file")),
            Some(Some(error)) => Err(Error::device(&self.device, error)),
            Some(None) => Ok(TrackStats {
                first_media_at: events.started,
                last_media_at: Some(stopped_at),
                note: Some(format!("{} · H.264", self.resolution)),
            }),
        }
    }

    fn tick(&mut self) {
        // Not while recording: changing an output could disturb the file.
        if self.take.is_none() {
            self.follow_rotation();
        }
        // SAFETY: as above.
        unsafe {
            if !self.session.isRunning() {
                self.feed.health.fail("camera stopped (unplugged?)");
            }
            if self.take.is_some() {
                // How much video has been written: this is the bit rate shown in the app.
                self.feed
                    .health
                    .set_bytes(self.output.recordedFileSize().max(0) as u64);
            }
        }
        if let Some((_, state)) = &self.take {
            if let Some(Some(error)) = state.peek().finished {
                self.feed.health.fail(error);
            }
        }
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        // SAFETY: as above; stops the camera (its light turns off).
        unsafe { self.session.stopRunning() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinybooth_core::{HealthLevel, ManualClock};

    fn feed(clock: Arc<ManualClock>) -> Feed {
        let feed = Feed::new(HealthMeter::new(clock), PreviewSlot::new());
        feed.set_fps(30.0);
        feed
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn steady_frames_are_healthy() {
        let clock = Arc::new(ManualClock::new());
        let feed = feed(clock.clone());
        for i in 0..60u64 {
            clock.set(ms(i * 1000 / 30));
            feed.frame(Some(Duration::from_secs_f64(i as f64 / 30.0)), false);
        }
        clock.set(ms(2000));
        let h = feed.health.snapshot();
        assert_eq!(h.dropouts, 0);
        assert_eq!(h.level, HealthLevel::Good, "{h:?}");
    }

    #[test]
    fn dim_light_half_rate_is_slow_not_dropped() {
        let clock = Arc::new(ManualClock::new());
        let feed = feed(clock.clone());
        for i in 0..30u64 {
            clock.set(ms(i * 1000 / 15));
            feed.frame(Some(Duration::from_secs_f64(i as f64 / 15.0)), false);
        }
        let h = feed.health.snapshot();
        assert_eq!(h.dropouts, 0);
        assert_eq!(h.level, HealthLevel::Struggling, "{h:?}");
    }

    #[test]
    fn missing_frames_count_as_a_dropout() {
        let clock = Arc::new(ManualClock::new());
        let feed = feed(clock);
        feed.frame(Some(ms(0)), false);
        feed.frame(Some(ms(33)), false);
        feed.frame(Some(ms(200)), false);
        assert_eq!(feed.health.losses().0, 1);
    }

    #[test]
    fn late_frames_still_count_as_captured() {
        let feed = feed(Arc::new(ManualClock::new()));
        assert!(feed.frame(Some(ms(0)), false), "first frame makes a preview");
        assert!(
            !feed.frame(Some(ms(33)), true),
            "dropped-for-preview frames make none"
        );
        feed.frame(Some(ms(66)), false);
        assert_eq!(feed.health.losses().0, 0);
    }

    #[test]
    fn previews_are_rate_limited_and_can_be_off() {
        let feed = feed(Arc::new(ManualClock::new()));
        assert!(feed.frame(None, false));
        assert!(!feed.frame(None, false), "too soon after the last one");
        feed.preview.set_enabled(false);
        feed.inner.lock().unwrap().last_preview = None;
        assert!(!feed.frame(None, false));
    }

    #[test]
    fn bgra_settings_have_three_keys() {
        assert_eq!(small_bgra_settings(320, 180).count(), 3);
    }

    /// Talks to real hardware: `cargo test -p tinybooth-macos -- --ignored`.
    #[test]
    #[ignore = "needs camera hardware"]
    fn lists_real_cameras() {
        for cam in list() {
            println!("{} {} {:?}", cam.id, cam.name, cam.detail);
        }
    }
}
