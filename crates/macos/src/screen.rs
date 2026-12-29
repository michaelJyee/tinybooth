//! Screens via ScreenCaptureKit.
//!
//! ```text
//! SCDisplay ─► SCContentFilter ─► SCStream ─► SCRecordingOutput ─► screenN.mov
//!                                              (hardware H.264)
//! ```
//!
//! Listing displays uses CoreGraphics, which needs no permission, so
//! `tinybooth devices` always shows your screens. Recording needs the
//! "Screen & System Audio Recording" permission and macOS 15 or newer.
//!
//! Switching a screen on checks that it can be captured; the capture stream
//! itself is built when recording starts. Its health light shows the bit
//! rate written to disk and any error.
//!
//! Previews are small screenshots (`SCScreenshotManager`), about one a
//! second (one every two seconds while recording): enough to see what's on
//! the screen without the cost of a second video stream.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{AVFileTypeQuickTimeMovie, AVVideoCodecTypeH264};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayCopyDisplayMode, CGDisplayIsBuiltin, CGDisplayMode, CGGetActiveDisplayList,
    CGMainDisplayID,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCRecordingOutput, SCRecordingOutputConfiguration, SCRecordingOutputDelegate,
    SCScreenshotManager, SCShareableContent, SCStream, SCStreamConfiguration,
};
use tinybooth_core::{
    DeviceInfo, DeviceKind, Error, HealthMeter, PreviewSlot, RecordContext, Result, SharedClock, Source,
    TrackStats, preview::preview_size,
};

use crate::actor::{self, Capture};
use crate::camera::publish_preview;
use crate::util::{AssertSend, RecState, describe};

const FPS: i32 = 30;
/// Largest frame we encode. H.264 is only universally playable up to 4K, so
/// a 5K/6K display is scaled down (keeping its shape).
const MAX_SIZE: (usize, usize) = (3840, 2160);

/// Scale `(w, h)` down to fit inside `max`, keeping the aspect ratio and
/// even dimensions (video encoders require even sizes).
pub(crate) fn fit_within((w, h): (usize, usize), (max_w, max_h): (usize, usize)) -> (usize, usize) {
    if w == 0 || h == 0 {
        return (max_w, max_h);
    }
    let scale = f64::min(1.0, f64::min(max_w as f64 / w as f64, max_h as f64 / h as f64));
    let even = |v: f64| ((v.round() as usize) / 2 * 2).max(2);
    (even(w as f64 * scale), even(h as f64 * scale))
}
const TIMEOUT: Duration = Duration::from_secs(15);
/// How often a preview screenshot is taken while idle…
const PREVIEW_EVERY_IDLE: Duration = Duration::from_secs(1);
/// …and while recording (the recording comes first).
const PREVIEW_EVERY_RECORDING: Duration = Duration::from_secs(2);

/// Connected displays, main display first.
pub fn list() -> Vec<DeviceInfo> {
    let mut ids = [0 as CGDirectDisplayID; 16];
    let mut count = 0u32;
    // SAFETY: the buffer holds 16 entries and we pass 16 as its size.
    unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    let mut ids: Vec<CGDirectDisplayID> = ids[..count as usize].to_vec();
    let main = CGMainDisplayID();
    ids.sort_by_key(|id| *id != main);

    let mut external = 0;
    ids.into_iter()
        .map(|id| {
            let name = if CGDisplayIsBuiltin(id) {
                "Built-in Display".to_string()
            } else {
                external += 1;
                format!("External Display {external}")
            };
            let mut info = DeviceInfo::new(id.to_string(), DeviceKind::Screen, name);
            if let Some((w, h)) = pixel_size(id) {
                info.detail = Some(format!("{w}x{h}"));
            }
            info
        })
        .collect()
}

/// The display's native pixel size (e.g. 3024x1964 on a Retina MacBook).
fn pixel_size(id: CGDirectDisplayID) -> Option<(usize, usize)> {
    let mode = CGDisplayCopyDisplayMode(id)?;
    Some((
        CGDisplayMode::pixel_width(Some(&mode)),
        CGDisplayMode::pixel_height(Some(&mode)),
    ))
}

/// Open a screen: checks it can be captured; recording starts later.
pub fn open(device: &DeviceInfo, ctx: &RecordContext) -> Result<Box<dyn Source>> {
    if AnyClass::get(c"SCRecordingOutput").is_none() {
        return Err(Error::device(
            device,
            "screen recording needs macOS 15 (Sequoia) or newer",
        ));
    }
    let display_id: CGDirectDisplayID = device
        .id
        .parse()
        .map_err(|_| Error::device(device, "invalid display id"))?;
    let health = HealthMeter::new(ctx.clock.clone());
    let preview = PreviewSlot::new();
    preview.set_enabled(ctx.previews);
    let device_for_thread = device.clone();
    let clock = ctx.clock.clone();
    let meter = health.clone();
    let slot = preview.clone();
    let source = actor::spawn(device, health, preview, move || {
        // Fails early (when switched on) if permission is missing or the
        // display is gone, rather than when recording starts.
        let display = find_display(display_id).map_err(|e| Error::device(&device_for_thread, e))?;
        Ok(ScreenCapture {
            device: device_for_thread,
            display_id,
            clock,
            health: meter,
            take: None,
            preview: ScreenPreview::new(&display, display_id, slot),
        })
    })?;
    Ok(Box::new(source))
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and we don't implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "TinyboothScreenRecordingDelegate"]
    #[ivars = Arc<RecState>]
    struct ScreenRecordingDelegate;

    unsafe impl NSObjectProtocol for ScreenRecordingDelegate {}

    unsafe impl SCRecordingOutputDelegate for ScreenRecordingDelegate {
        #[unsafe(method(recordingOutputDidStartRecording:))]
        fn did_start_recording(&self, _output: &SCRecordingOutput) {
            self.ivars().mark_started();
        }

        #[unsafe(method(recordingOutput:didFailWithError:))]
        fn did_fail(&self, _output: &SCRecordingOutput, error: &NSError) {
            self.ivars().mark_finished(Some(describe(error)));
        }

        #[unsafe(method(recordingOutputDidFinishRecording:))]
        fn did_finish_recording(&self, _output: &SCRecordingOutput) {
            self.ivars().mark_finished(None);
        }
    }
);

impl ScreenRecordingDelegate {
    fn new(state: Arc<RecState>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(state);
        // SAFETY: NSObject's init is always safe to call on a fresh allocation.
        unsafe { msg_send![super(this), init] }
    }
}

/// Ask ScreenCaptureKit for the display with this id (needs permission).
fn find_display(display_id: CGDirectDisplayID) -> std::result::Result<Retained<SCDisplay>, String> {
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: ScreenCaptureKit passes valid (or null) pointers.
        let result = unsafe {
            match (content.as_ref(), error.as_ref()) {
                (Some(content), _) => Ok(AssertSend(content.displays())),
                (None, Some(error)) => Err(describe(error)),
                (None, None) => Err("no shareable content".to_string()),
            }
        };
        let _ = tx.send(result);
    });
    // SAFETY: the block lives until called.
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
    let displays = rx
        .recv_timeout(TIMEOUT)
        .map_err(|_| "timed out asking macOS for the screen list".to_string())??
        .0;
    displays
        .iter()
        // SAFETY: simple property read.
        .find(|d| unsafe { d.displayID() } == display_id)
        .ok_or_else(|| "display not found (unplugged?)".to_string())
}

/// Wait for a ScreenCaptureKit `(NSError?) -> ()` completion handler.
fn wait_for_completion(
    call: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>),
) -> std::result::Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: valid or null pointer from ScreenCaptureKit.
        let _ = tx.send(unsafe { error.as_ref() }.map(describe));
    });
    call(&handler);
    match rx.recv_timeout(TIMEOUT) {
        Ok(None) => Ok(()),
        Ok(Some(error)) => Err(error),
        Err(_) => Err("timed out waiting for ScreenCaptureKit".to_string()),
    }
}

struct ScreenCapture {
    device: DeviceInfo,
    display_id: CGDirectDisplayID,
    clock: SharedClock,
    health: HealthMeter,
    take: Option<Take>,
    preview: ScreenPreview,
}

/// Small screenshots of one display for its preview.
struct ScreenPreview {
    slot: PreviewSlot,
    filter: Retained<SCContentFilter>,
    config: Retained<SCStreamConfiguration>,
    /// A screenshot has been asked for and hasn't arrived yet.
    pending: Arc<AtomicBool>,
    last: Option<Instant>,
}

impl ScreenPreview {
    fn new(display: &SCDisplay, display_id: CGDirectDisplayID, slot: PreviewSlot) -> Self {
        let (w, h) = pixel_size(display_id).unwrap_or((1920, 1080));
        let (pw, ph) = preview_size(w as u32, h as u32);
        // SAFETY: plain object setup on the actor thread.
        unsafe {
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                display,
                &NSArray::new(),
            );
            let config = SCStreamConfiguration::new();
            config.setWidth(pw as usize);
            config.setHeight(ph as usize);
            config.setShowsCursor(true);
            config.setCapturesAudio(false);
            // 'BGRA': what the JPEG encoder takes.
            config.setPixelFormat(u32::from_be_bytes(*b"BGRA"));
            ScreenPreview {
                slot,
                filter,
                config,
                pending: Arc::new(AtomicBool::new(false)),
                last: None,
            }
        }
    }

    /// Take a screenshot if previews are on and the last one is old enough.
    /// It arrives (and is published) on another thread.
    fn tick(&mut self, recording: bool) {
        let every = if recording {
            PREVIEW_EVERY_RECORDING
        } else {
            PREVIEW_EVERY_IDLE
        };
        if !self.slot.is_enabled()
            || self.pending.load(Ordering::Relaxed)
            || self.last.is_some_and(|t| t.elapsed() < every)
        {
            return;
        }
        self.last = Some(Instant::now());
        self.pending.store(true, Ordering::Relaxed);
        let slot = self.slot.clone();
        let pending = self.pending.clone();
        let handler = RcBlock::new(move |sample: *mut CMSampleBuffer, _error: *mut NSError| {
            // SAFETY: ScreenCaptureKit passes a valid (or null) sample buffer.
            if let Some(sample) = unsafe { sample.as_ref() }
                && slot.is_enabled()
            {
                publish_preview(sample, &slot);
            }
            pending.store(false, Ordering::Relaxed);
        });
        // SAFETY: filter and config live on this thread; the block is copied
        // by ScreenCaptureKit and called once.
        unsafe {
            SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
                &self.filter,
                &self.config,
                Some(&handler),
            );
        }
    }
}

/// One screen recording in progress.
struct Take {
    stream: Retained<SCStream>,
    // Kept alive for the duration of the recording.
    _output: Retained<SCRecordingOutput>,
    _delegate: Retained<ScreenRecordingDelegate>,
    state: Arc<RecState>,
    path: PathBuf,
    resolution: String,
}

impl Take {
    fn new(
        device: &DeviceInfo,
        display_id: CGDirectDisplayID,
        path: &Path,
        state: Arc<RecState>,
    ) -> Result<Self> {
        let display = find_display(display_id).map_err(|e| Error::device(device, e))?;
        let (width, height) = fit_within(pixel_size(display_id).unwrap_or((1920, 1080)), MAX_SIZE);
        let path_str = path
            .to_str()
            .ok_or_else(|| Error::device(device, "output path is not valid UTF-8"))?;

        // SAFETY: standard ScreenCaptureKit setup, all on this (the actor) thread.
        unsafe {
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &display,
                &NSArray::new(),
            );
            let config = SCStreamConfiguration::new();
            config.setWidth(width);
            config.setHeight(height);
            config.setMinimumFrameInterval(CMTime::new(1, FPS));
            config.setShowsCursor(true);
            config.setCapturesAudio(false);
            config.setQueueDepth(6);

            let rec_config = SCRecordingOutputConfiguration::new();
            rec_config.setOutputURL(&NSURL::fileURLWithPath(&NSString::from_str(path_str)));
            if let Some(mov) = AVFileTypeQuickTimeMovie {
                rec_config.setOutputFileType(mov);
            }
            if let Some(h264) = AVVideoCodecTypeH264 {
                rec_config.setVideoCodecType(h264);
            }

            let delegate = ScreenRecordingDelegate::new(state.clone());
            let output = SCRecordingOutput::initWithConfiguration_delegate(
                SCRecordingOutput::alloc(),
                &rec_config,
                ProtocolObject::from_ref(&*delegate),
            );
            let stream =
                SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, None);
            stream
                .addRecordingOutput_error(&output)
                .map_err(|e| Error::device(device, format!("cannot record screen: {}", describe(&e))))?;

            Ok(Take {
                stream,
                _output: output,
                _delegate: delegate,
                state,
                path: path.to_path_buf(),
                resolution: format!("{width}x{height}"),
            })
        }
    }
}

impl Capture for ScreenCapture {
    fn start_recording(&mut self, path: &Path) -> Result<()> {
        let state = Arc::new(RecState::new(self.clock.clone()));
        let take = Take::new(&self.device, self.display_id, path, state.clone())?;
        let stream = &take.stream;
        // SAFETY: stream is owned by this thread.
        wait_for_completion(|h| unsafe { stream.startCaptureWithCompletionHandler(Some(h)) })
            .map_err(|e| Error::device(&self.device, format!("cannot start screen capture: {e}")))?;
        let events = state.wait(TIMEOUT, |e| e.started.is_some() || e.finished.is_some());
        if let Some(Some(error)) = events.finished {
            return Err(Error::device(&self.device, error));
        }
        self.take = Some(take);
        Ok(())
    }

    fn stop_recording(&mut self) -> Result<TrackStats> {
        let Some(take) = self.take.take() else {
            return Ok(TrackStats::default());
        };
        let stopped_at = take.state.now();
        let stream = &take.stream;
        // SAFETY: stream is owned by this thread.
        let stop_result =
            wait_for_completion(|h| unsafe { stream.stopCaptureWithCompletionHandler(Some(h)) });
        let events = take.state.wait(TIMEOUT, |e| e.finished.is_some());
        self.health.set_bytes(0);
        match (events.finished, stop_result) {
            (Some(Some(error)), _) => Err(Error::device(&self.device, error)),
            (Some(None), _) => Ok(TrackStats {
                first_media_at: events.started,
                last_media_at: Some(stopped_at),
                note: Some(format!("{} @ {FPS} fps · H.264", take.resolution)),
            }),
            (None, Err(e)) => Err(Error::device(&self.device, e)),
            (None, Ok(())) => Err(Error::device(
                &self.device,
                "timed out finishing the screen recording",
            )),
        }
    }

    fn tick(&mut self) {
        self.preview.tick(self.take.is_some());
        let Some(take) = &self.take else { return };
        if let Ok(meta) = std::fs::metadata(&take.path) {
            self.health.set_bytes(meta.len());
        }
        if let Some(Some(error)) = take.state.peek().finished {
            self.health.fail(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_within_scales_big_displays_to_4k() {
        assert_eq!(fit_within((5120, 2880), MAX_SIZE), (3840, 2160));
        assert_eq!(fit_within((6016, 3384), MAX_SIZE), (3840, 2160));
        assert_eq!(
            fit_within((3024, 1964), MAX_SIZE),
            (3024, 1964),
            "small enough already"
        );
        assert_eq!(
            fit_within((3456, 2234), MAX_SIZE),
            (3342, 2160),
            "tall MacBook screen"
        );
        assert_eq!(fit_within((7680, 2160), MAX_SIZE), (3840, 1080), "ultrawide");
        assert_eq!(fit_within((1921, 1081), (1920, 1080)).0 % 2, 0, "always even");
        assert_eq!(fit_within((0, 0), MAX_SIZE), MAX_SIZE);
    }

    #[test]
    #[ignore = "needs a display and Screen Recording permission"]
    fn previews_the_screen() {
        let Some(screen) = list().into_iter().next() else {
            return;
        };
        let ctx = RecordContext::new(Arc::new(tinybooth_core::MonotonicClock::new())).with_previews(true);
        let source = open(&screen, &ctx).unwrap();
        std::thread::sleep(Duration::from_secs(3));
        let preview = source.preview().expect("a preview within 3 s");
        assert_eq!(&preview.jpeg[..2], &[0xFF, 0xD8], "a JPEG");
        assert_eq!(preview.width, 320);
    }

    #[test]
    fn lists_at_least_one_display_with_a_size() {
        // CoreGraphics works without permissions, even in CI on macOS.
        let screens = list();
        if screens.is_empty() {
            return; // headless CI runner
        }
        assert!(screens[0].detail.as_deref().is_some_and(|d| d.contains('x')));
        assert!(screens.iter().all(|s| s.id.parse::<u32>().is_ok()));
    }
}
