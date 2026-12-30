//! Screens, applications and windows via ScreenCaptureKit.
//!
//! ```text
//! display / app / window ─► SCContentFilter ─► SCStream ─► SCRecordingOutput ─► screenN.mov
//!                                                           (hardware H.264)
//! ```
//!
//! A screen input records one of three things, told apart by its id:
//!
//! * a whole **display** (`"69733378"`, the CoreGraphics display id);
//! * an **application** (`"app:com.apple.Safari"`): the window of it that's
//!   in front, switching when another one is brought to the front;
//! * one **window** (`"win:com.apple.Safari:1234"`, the window number). If
//!   it's resized while recording, macOS scales it to fit the frame.
//!
//! Applications are recorded window by window rather than as a display with
//! only that application on it, because that leaves the rest of the picture
//! black. Cropping the display doesn't help: changing a stream's
//! configuration to follow a moved window makes `SCRecordingOutput` silently
//! stop writing (macOS 27). Changing its content filter is fine.
//!
//! Listing displays uses CoreGraphics, which needs no permission, so
//! `tinybooth devices` always shows your screens. Applications and windows
//! are only listed once the "Screen & System Audio Recording" permission is
//! granted (asking ScreenCaptureKit for them would otherwise show the
//! permission prompt). Recording needs that permission and macOS 15 or newer.
//!
//! Switching a screen on checks that it can be captured; the capture stream
//! itself is built when recording starts. Its health light shows the bit
//! rate written to disk and any error.
//!
//! An application or window can be recorded at a chosen size
//! ([`DeviceInfo::frame_size`]). Its window is then resized to that shape (see
//! [`crate::window`]) when it's switched on, the first time another window of
//! the application comes to the front, and, if it was changed since, when
//! recording starts. Without the permission for that, or if the window says
//! no, the video still has the chosen size, with bars around the window.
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
use objc2_app_kit::NSRunningApplication;
use objc2_av_foundation::{AVFileTypeQuickTimeMovie, AVVideoCodecTypeH264};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayCopyDisplayMode, CGDisplayIsBuiltin, CGDisplayMode, CGGetActiveDisplayList,
    CGMainDisplayID, CGRectMakeWithDictionaryRepresentation, CGWindowID, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCRecordingOutput, SCRecordingOutputConfiguration, SCRecordingOutputDelegate,
    SCScreenshotManager, SCShareableContent, SCStream, SCStreamConfiguration,
};
use tinybooth_core::{
    DeviceInfo, DeviceKind, Error, FrameSize, HealthMeter, PreviewSlot, RecordContext, Result, SharedClock,
    Source, TrackStats, WindowShape, preview::preview_size,
};

use crate::actor::{self, Capture, SharedShape};
use crate::camera::{BGRA, publish_preview, sample_jpeg};
use crate::permissions;
use crate::util::{AssertSend, RecState, describe};
use crate::window;

const FPS: i32 = 30;
/// Largest frame we encode. H.264 is only universally playable up to 4K, so
/// a 5K/6K display is scaled down (keeping its shape).
const MAX_SIZE: (usize, usize) = (3840, 2160);

/// Scale `(w, h)` down to fit inside `max`, keeping the aspect ratio and
/// even dimensions (video encoders require even sizes).
fn fit_within((w, h): (usize, usize), (max_w, max_h): (usize, usize)) -> (usize, usize) {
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
    let target = Target::parse(&device.id).ok_or_else(|| Error::device(device, "invalid screen id"))?;
    let health = HealthMeter::new(ctx.clock.clone());
    health.set_max_rate(FPS as f32);
    let preview = PreviewSlot::new();
    preview.set_enabled(ctx.previews);
    let device_for_thread = device.clone();
    let clock = ctx.clock.clone();
    let meter = health.clone();
    let slot = preview.clone();
    let shape = SharedShape::default();
    let shaper = device
        .frame_size
        .zip(bundle_of(&device.id))
        .map(|(size, bundle)| Shaper::new(size, bundle));
    let shape_for_thread = shape.clone();
    let source = actor::spawn(device, health, preview, move || {
        // Fails early (when switched on) if permission is missing or the
        // display, app or window is gone, rather than when recording starts.
        let area = capture_area(&target)
            .map_err(|e| Error::device(&device_for_thread, e))?
            .sized(device_for_thread.frame_size);
        Ok(ScreenCapture {
            device: device_for_thread,
            target,
            clock,
            health: meter,
            take: None,
            preview: ScreenPreview::new(area, slot),
            shaper,
            shape: shape_for_thread,
        })
    })?;
    Ok(Box::new(source.with_window(shape)))
}

/// What a screen input records.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// A whole display.
    Display(CGDirectDisplayID),
    /// The front window of an application, by bundle id.
    App(String),
    /// One window, by window number.
    Window(CGWindowID),
}

impl Target {
    fn parse(id: &str) -> Option<Target> {
        if let Some(bundle) = id.strip_prefix("app:") {
            return (!bundle.is_empty()).then(|| Target::App(bundle.to_string()));
        }
        if let Some(rest) = id.strip_prefix("win:") {
            return rest.rsplit(':').next()?.parse().ok().map(Target::Window);
        }
        id.parse().ok().map(Target::Display)
    }
}

/// The bundle id in an application's or window's input id.
pub fn bundle_of(id: &str) -> Option<&str> {
    let bundle = match id.strip_prefix("app:") {
        Some(bundle) => bundle,
        None => id.strip_prefix("win:")?.rsplit_once(':')?.0,
    };
    (!bundle.is_empty()).then_some(bundle)
}

/// The icon of the application an input records, as a 64×64-point PNG
/// (128 pixels on a Retina screen). `None` for displays.
pub fn app_icon(id: &str) -> Option<Vec<u8>> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize};

    let bundle = bundle_of(id)?;
    let workspace = NSWorkspace::sharedWorkspace();
    let url = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle))?;
    let path = url.path()?;
    let icon = workspace.iconForFile(&path);
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(64.0, 64.0));
    // SAFETY: `rect` is a valid pointer for the call; no context or hints.
    let image = unsafe { icon.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    // SAFETY: an empty properties dictionary is valid.
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(png.to_vec())
}

/// The ids and names of an application's input and its windows' inputs.
fn app_id(bundle: &str) -> String {
    format!("app:{bundle}")
}

fn window_id(bundle: &str, window: CGWindowID) -> String {
    format!("win:{bundle}:{window}")
}

/// Our own bundle id: Tinybooth doesn't offer to record itself.
const OWN_BUNDLE_ID: &str = "org.tinybooth.desktop";
/// Windows smaller than this (points) are palettes, menus and the like.
const MIN_WINDOW: (f64, f64) = (120.0, 80.0);

/// One window as listed for choosing.
struct ListedWindow {
    bundle: String,
    app_name: String,
    id: CGWindowID,
    title: String,
    width: f64,
    height: f64,
}

/// Normal, visible windows of other applications (front to back).
fn listed_windows(content: &SCShareableContent) -> Vec<ListedWindow> {
    // SAFETY: plain property reads of objects ScreenCaptureKit handed us.
    unsafe {
        content
            .windows()
            .iter()
            .filter(|w| w.windowLayer() == 0 && w.isOnScreen())
            .filter_map(|w| {
                let app = w.owningApplication()?;
                let bundle = app.bundleIdentifier().to_string();
                let frame = w.frame();
                let big_enough = frame.size.width >= MIN_WINDOW.0 && frame.size.height >= MIN_WINDOW.1;
                (big_enough && !bundle.is_empty() && bundle != OWN_BUNDLE_ID).then(|| ListedWindow {
                    bundle,
                    app_name: app.applicationName().to_string(),
                    id: w.windowID(),
                    title: w.title().map(|t| t.to_string()).unwrap_or_default(),
                    width: frame.size.width,
                    height: frame.size.height,
                })
            })
            .collect()
    }
}

/// Open applications and their windows, as inputs: per application, one
/// for whichever of its windows is in front, then one per titled window. Alphabetical by
/// application. Empty without the Screen Recording permission.
pub fn list_apps() -> Vec<DeviceInfo> {
    if permissions::check(DeviceKind::Screen) != tinybooth_core::Permission::Granted {
        return Vec::new();
    }
    let Ok(content) = shareable() else {
        return Vec::new();
    };
    let mut devices = apps_from(listed_windows(&content));
    for device in &mut devices {
        device.resizable = bundle_of(&device.id).is_some_and(window::takes_events);
    }
    devices
}

/// Group windows into application and window inputs (see [`list_apps`]).
fn apps_from(windows: Vec<ListedWindow>) -> Vec<DeviceInfo> {
    let mut apps: Vec<(String, String, Vec<ListedWindow>)> = Vec::new();
    for w in windows {
        match apps.iter_mut().find(|(bundle, ..)| *bundle == w.bundle) {
            Some((_, _, list)) => list.push(w),
            None => apps.push((w.bundle.clone(), w.app_name.clone(), vec![w])),
        }
    }
    apps.sort_by_key(|(_, name, _)| name.to_lowercase());
    let mut devices = Vec::new();
    for (bundle, name, windows) in apps {
        let count = windows.len();
        let mut app =
            DeviceInfo::new(app_id(&bundle), DeviceKind::Screen, name.clone()).with_detail(if count == 1 {
                "1 window".to_string()
            } else {
                format!("{count} windows")
            });
        app.app = Some(name.clone());
        devices.push(app);
        let mut seen: Vec<&str> = Vec::new();
        for w in windows.iter().filter(|w| !w.title.trim().is_empty()) {
            // Two windows with the same title can't be told apart by name.
            if seen.contains(&w.title.as_str()) {
                continue;
            }
            seen.push(&w.title);
            let mut window = DeviceInfo::new(
                window_id(&bundle, w.id),
                DeviceKind::Screen,
                format!("{name} \u{2014} {}", w.title),
            )
            .with_detail(format!("{}×{}", w.width.round(), w.height.round()));
            window.app = Some(name.clone());
            window.window = Some(w.title.clone());
            devices.push(window);
        }
    }
    devices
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

/// What ScreenCaptureKit can capture right now: displays, applications and
/// on-screen windows (needs permission).
fn shareable() -> std::result::Result<Retained<SCShareableContent>, String> {
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: ScreenCaptureKit passes valid (or null) pointers.
        let result = unsafe {
            match (Retained::retain(content), error.as_ref()) {
                (Some(content), _) => Ok(AssertSend(content)),
                (None, Some(error)) => Err(describe(error)),
                (None, None) => Err("no shareable content".to_string()),
            }
        };
        let _ = tx.send(result);
    });
    // SAFETY: the block lives until called.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &handler,
        )
    };
    Ok(rx
        .recv_timeout(TIMEOUT)
        .map_err(|_| "timed out asking macOS for the screen list".to_string())??
        .0)
}

fn display_by_id(content: &SCShareableContent, display_id: CGDirectDisplayID) -> Option<Retained<SCDisplay>> {
    // SAFETY: simple property reads.
    unsafe { content.displays().iter().find(|d| d.displayID() == display_id) }
}

/// The window of an application being captured.
struct AppWindow {
    pid: i32,
    id: CGWindowID,
}

impl AppWindow {
    /// The window to capture instead, if another one is in front now. With no
    /// windows left (all minimized, say) nothing changes until there is one.
    fn replacement(&self) -> Option<CGWindowID> {
        front_window(&app_windows(self.pid)).filter(|id| *id != self.id)
    }
}

/// The front window among `windows` (front to back). Ones much smaller than
/// the biggest are passed over: a small dialog shouldn't replace the window
/// it belongs to.
fn front_window(windows: &[(CGWindowID, CGRect)]) -> Option<CGWindowID> {
    let area = |frame: &CGRect| frame.size.width * frame.size.height;
    let biggest = windows.iter().map(|(_, frame)| area(frame)).fold(0.0, f64::max);
    windows
        .iter()
        .find(|(_, frame)| area(frame) >= biggest / 4.0)
        .map(|(id, _)| *id)
}

/// A process's normal, visible windows, front to back.
fn app_windows(pid: i32) -> Vec<(CGWindowID, CGRect)> {
    open_windows()
        .into_iter()
        .filter(|w| w.pid == pid)
        .map(|w| (w.id, w.frame))
        .collect()
}

/// A window on the screen, whatever application it belongs to.
struct OpenWindow {
    pid: i32,
    id: CGWindowID,
    /// In points, from the top left of the main display.
    frame: CGRect,
}

/// The window `target` records right now (`None` for displays).
fn current_window(target: &Target) -> Option<OpenWindow> {
    let mut windows = open_windows();
    let id = match target {
        Target::Display(_) => return None,
        Target::Window(id) => *id,
        Target::App(bundle) => {
            let bundle = NSString::from_str(bundle);
            let app = NSRunningApplication::runningApplicationsWithBundleIdentifier(&bundle).firstObject()?;
            let pid = app.processIdentifier();
            windows.retain(|w| w.pid == pid);
            front_window(&windows.iter().map(|w| (w.id, w.frame)).collect::<Vec<_>>())?
        }
    };
    windows.into_iter().find(|w| w.id == id)
}

/// All normal, visible windows, front to back. Asks the window server
/// directly: quick enough to do several times a second.
fn open_windows() -> Vec<OpenWindow> {
    let options = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(options, 0) else {
        return Vec::new();
    };
    // SAFETY: documented to be an array of dictionaries with string keys.
    let list: CFRetained<CFArray<CFDictionary<CFString, CFType>>> =
        unsafe { CFRetained::cast_unchecked(list) };
    let number = |window: &CFDictionary<CFString, CFType>, key: &CFString| {
        window.get(key)?.downcast_ref::<CFNumber>()?.as_f64()
    };
    // SAFETY: the keys are constants of the CoreGraphics framework.
    let (owner, layer, alpha, bounds, id) = unsafe {
        (
            kCGWindowOwnerPID,
            kCGWindowLayer,
            kCGWindowAlpha,
            kCGWindowBounds,
            kCGWindowNumber,
        )
    };
    list.iter()
        .filter_map(|window| {
            let normal = number(&window, layer)? == 0.0 && number(&window, alpha).unwrap_or(1.0) > 0.0;
            if !normal {
                return None;
            }
            let bounds = window.get(bounds)?;
            let mut frame = CGRect::default();
            // SAFETY: `frame` is valid for the call; the bounds are a
            // dictionary made for this function.
            unsafe {
                CGRectMakeWithDictionaryRepresentation(bounds.downcast_ref::<CFDictionary>(), &mut frame)
            }
            .then_some(OpenWindow {
                pid: number(&window, owner)? as i32,
                id: number(&window, id)? as CGWindowID,
                frame,
            })
        })
        .collect()
}

/// What to capture for a [`Target`].
struct CaptureArea {
    filter: Retained<SCContentFilter>,
    /// The size (pixels) to record it at.
    size: (usize, usize),
    /// Only for applications: which of its windows this is.
    app: Option<AppWindow>,
    /// Only for a window recorded at a chosen size: which one, and its size.
    framed: Option<(CGWindowID, CGSize)>,
    /// Pixels per point of its display (2 on Retina). Only for windows.
    scale: f64,
}

fn pixels(points: CGSize, scale: f64) -> (usize, usize) {
    let pixels = |length: f64| (length * scale).round() as usize;
    (pixels(points.width), pixels(points.height))
}

/// Where a window of size `window` goes in a picture of size `(w, h)`: as big
/// as fits, in the middle. macOS would put it in the top left corner.
fn centered(window: CGSize, (w, h): (usize, usize)) -> CGRect {
    let (w, h) = (w as f64, h as f64);
    if window.width <= 0.0 || window.height <= 0.0 {
        return CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w, h));
    }
    let scale = (w / window.width).min(h / window.height);
    let size = CGSize::new((window.width * scale).round(), (window.height * scale).round());
    let origin = CGPoint::new(
        ((w - size.width) / 2.0).round(),
        ((h - size.height) / 2.0).round(),
    );
    CGRect::new(origin, size)
}

impl CaptureArea {
    /// Center the window in a picture of size `size`, if it has a chosen
    /// size. In a recording this can't change once it has started.
    fn place(&self, config: &SCStreamConfiguration, size: (usize, usize)) {
        if let Some((_, window)) = self.framed {
            // SAFETY: plain object setup.
            unsafe { config.setDestinationRect(centered(window, size)) };
        }
    }

    /// Record at `size` whatever the window's own size, if there is one.
    fn sized(mut self, size: Option<FrameSize>) -> Self {
        if let Some(size) = size {
            self.size = (size.width as usize, size.height as usize);
        } else {
            self.framed = None;
        }
        self
    }

    fn window(content: &SCShareableContent, id: CGWindowID) -> std::result::Result<Self, String> {
        // SAFETY: standard ScreenCaptureKit setup with objects it handed us.
        unsafe {
            let window = content
                .windows()
                .iter()
                .find(|w| w.windowID() == id)
                .ok_or("window not found (closed?)")?;
            let filter = SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window);
            let scale = f64::from(filter.pointPixelScale()).max(1.0);
            let frame = window.frame();
            let size = pixels(frame.size, scale);
            Ok(CaptureArea {
                filter,
                size: fit_within(size, MAX_SIZE),
                app: None,
                framed: Some((id, frame.size)),
                scale,
            })
        }
    }

    /// If another window of the application is in front now, make that the
    /// one to capture and return true. The size stays: a video's can't change
    /// while recording, so the window is scaled to fit it.
    fn follow_front_window(&mut self) -> bool {
        let Some(app) = &mut self.app else { return false };
        let Some(id) = app.replacement() else { return false };
        // If it's gone again already, the next look finds another.
        let Ok(area) = shareable().and_then(|content| CaptureArea::window(&content, id)) else {
            return false;
        };
        app.id = id;
        self.filter = area.filter;
        if self.framed.is_some() {
            self.framed = area.framed;
        }
        true
    }
}

fn capture_area(target: &Target) -> std::result::Result<CaptureArea, String> {
    let content = shareable()?;
    match target {
        Target::Display(id) => {
            let display = display_by_id(&content, *id).ok_or("display not found (unplugged?)")?;
            // SAFETY: standard ScreenCaptureKit setup with objects it handed us.
            let filter = unsafe {
                SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &NSArray::new(),
                )
            };
            Ok(CaptureArea {
                filter,
                size: fit_within(pixel_size(*id).unwrap_or((1920, 1080)), MAX_SIZE),
                app: None,
                framed: None,
                scale: 1.0,
            })
        }
        Target::App(bundle) => {
            // SAFETY: simple property reads.
            let pid = unsafe {
                content
                    .applications()
                    .iter()
                    .find(|a| a.bundleIdentifier().to_string() == *bundle)
                    .ok_or("application not open")?
                    .processID()
            };
            let id = front_window(&app_windows(pid)).ok_or("application has no open windows")?;
            Ok(CaptureArea {
                app: Some(AppWindow { pid, id }),
                ..CaptureArea::window(&content, id)?
            })
        }
        Target::Window(id) => CaptureArea::window(&content, *id),
    }
}

/// Settings for a small screenshot of something `(w, h)` pixels big.
fn screenshot_config(area: &CaptureArea, show_cursor: bool) -> Retained<SCStreamConfiguration> {
    let (w, h) = area.size;
    let (width, height) = preview_size(w as u32, h as u32);
    // SAFETY: plain object setup.
    unsafe {
        let config = SCStreamConfiguration::new();
        config.setWidth(width as usize);
        config.setHeight(height as usize);
        config.setShowsCursor(show_cursor);
        // What the JPEG encoder takes.
        config.setPixelFormat(BGRA);
        // As in the recording (see `Take::new`).
        config.setScalesToFit(true);
        config.setPreservesAspectRatio(true);
        area.place(&config, (width as usize, height as usize));
        config
    }
}

/// A small JPEG of a display, application or window, for choosing one.
pub fn thumbnail(id: &str) -> Option<Vec<u8>> {
    let target = Target::parse(id)?;
    let area = capture_area(&target).ok()?.sized(None);
    let config = screenshot_config(&area, false);
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |sample: *mut CMSampleBuffer, _error: *mut NSError| {
        // SAFETY: ScreenCaptureKit passes a valid (or null) sample buffer.
        let jpeg = unsafe { sample.as_ref() }
            .and_then(sample_jpeg)
            .map(|(_, _, jpeg)| jpeg);
        let _ = tx.send(jpeg);
    });
    // SAFETY: the block is copied by ScreenCaptureKit.
    unsafe {
        SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
            &area.filter,
            &config,
            Some(&handler),
        );
    }
    rx.recv_timeout(Duration::from_secs(3)).ok().flatten()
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

/// Resizes the window being recorded to the shape chosen for it.
struct Shaper {
    size: FrameSize,
    /// The application whose window it is.
    bundle: String,
    /// The windows resized so far. Each is done once, so that the user can
    /// still change it; only starting a recording insists.
    done: Vec<CGWindowID>,
    /// The last window that wouldn't take the shape.
    refused: Option<CGWindowID>,
    /// Not allowed (yet): when to look again.
    look_again: Option<Instant>,
}

impl Shaper {
    fn new(size: FrameSize, bundle: &str) -> Self {
        Shaper {
            size,
            bundle: bundle.to_string(),
            done: Vec::new(),
            refused: None,
            look_again: None,
        }
    }

    /// Resize `window`, the one being recorded now, if that's still to do.
    /// `insist`: also if it was done before but has another shape now.
    /// Returns its size, and whether that fills the video.
    fn shape(&mut self, window: &OpenWindow, insist: bool) -> (CGSize, bool) {
        let (bundle, size) = (self.bundle.clone(), self.size);
        self.shape_with(
            window,
            insist,
            || window::permission(&bundle, false).is_granted(),
            || window::fit(window.pid, window.id, window.frame, size),
        )
    }

    /// [`Shaper::shape`], with what asks macOS passed in, for the tests.
    fn shape_with(
        &mut self,
        window: &OpenWindow,
        insist: bool,
        permitted: impl FnOnce() -> bool,
        fit: impl FnOnce() -> Option<CGSize>,
    ) -> (CGSize, bool) {
        let size = self.size;
        let filled = |now: CGSize| size.is_filled_by((now.width, now.height));
        let mut now = window.frame.size;
        let seen = self.done.contains(&window.id);
        if (!seen || (insist && !filled(now))) && self.allowed(insist, permitted) {
            if let Some(resized) = fit() {
                now = resized;
            }
            self.refused = (!filled(now)).then_some(window.id);
            if !seen {
                self.done.push(window.id);
            }
        }
        (now, filled(now))
    }

    /// Never asks the user: the app does, when a size is chosen. Looks at
    /// most once a second, unless it matters `now`.
    fn allowed(&mut self, now: bool, permitted: impl FnOnce() -> bool) -> bool {
        if !now && self.look_again.is_some_and(|at| Instant::now() < at) {
            return false;
        }
        let allowed = permitted();
        self.look_again = (!allowed).then(|| Instant::now() + Duration::from_secs(1));
        allowed
    }
}

struct ScreenCapture {
    device: DeviceInfo,
    target: Target,
    clock: SharedClock,
    health: HealthMeter,
    take: Option<Take>,
    preview: ScreenPreview,
    /// Only for an application or window with a chosen size.
    shaper: Option<Shaper>,
    /// The window being recorded, for the app.
    shape: SharedShape,
}

impl ScreenCapture {
    /// See how big the window being recorded is, and resize it if a size was
    /// chosen (see [`Shaper::shape`]).
    fn check_window(&mut self, insist: bool) {
        let Some(window) = current_window(&self.target) else {
            return;
        };
        let (now, fills) = match &mut self.shaper {
            Some(shaper) => shaper.shape(&window, insist),
            None => (window.frame.size, true),
        };
        let refused = self.shaper.as_ref().and_then(|s| s.refused) == Some(window.id);
        let (width, height) = fit_within(pixels(now, self.preview.area.scale), MAX_SIZE);
        *self.shape.lock().unwrap_or_else(|p| p.into_inner()) = Some(WindowShape {
            width: width as u32,
            height: height as u32,
            fills,
            refused: !fills && refused,
        });
    }
}

/// Small screenshots of what a screen input records, for its preview.
struct ScreenPreview {
    slot: PreviewSlot,
    area: CaptureArea,
    config: Retained<SCStreamConfiguration>,
    /// A screenshot has been asked for and hasn't arrived yet.
    pending: Arc<AtomicBool>,
    last: Option<Instant>,
}

impl ScreenPreview {
    fn new(area: CaptureArea, slot: PreviewSlot) -> Self {
        ScreenPreview {
            slot,
            config: screenshot_config(&area, true),
            area,
            pending: Arc::new(AtomicBool::new(false)),
            last: None,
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
        self.area.follow_front_window();
        if let Some((id, size)) = self.area.framed
            && let Some(window) = current_window(&Target::Window(id))
            && window.frame.size != size
        {
            // It was resized, so it goes somewhere else in the picture.
            self.area.framed = Some((id, window.frame.size));
        }
        if self.area.framed.is_some() {
            self.config = screenshot_config(&self.area, true);
        }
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
                &self.area.filter,
                &self.config,
                Some(&handler),
            );
        }
    }
}

/// One screen recording in progress.
struct Take {
    stream: Retained<SCStream>,
    area: CaptureArea,
    // Kept alive for the duration of the recording.
    _output: Retained<SCRecordingOutput>,
    _delegate: Retained<ScreenRecordingDelegate>,
    state: Arc<RecState>,
    path: PathBuf,
    resolution: String,
}

impl Take {
    fn new(device: &DeviceInfo, target: &Target, path: &Path, state: Arc<RecState>) -> Result<Self> {
        let area = capture_area(target)
            .map_err(|e| Error::device(device, e))?
            .sized(device.frame_size);
        let (width, height) = area.size;
        let path_str = path
            .to_str()
            .ok_or_else(|| Error::device(device, "output path is not valid UTF-8"))?;

        // SAFETY: standard ScreenCaptureKit setup, all on this (the actor) thread.
        unsafe {
            let config = SCStreamConfiguration::new();
            config.setWidth(width);
            config.setHeight(height);
            // A window resized while recording is scaled to fit, not cropped.
            config.setScalesToFit(true);
            config.setPreservesAspectRatio(true);
            area.place(&config, area.size);
            config.setMinimumFrameInterval(CMTime::new(1, FPS));
            config.setShowsCursor(true);
            // For an application or window that's the sound of the whole
            // application; for a display, everything the Mac plays.
            config.setCapturesAudio(device.records_audio());
            config.setExcludesCurrentProcessAudio(true);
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
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &area.filter,
                &config,
                None,
            );
            stream
                .addRecordingOutput_error(&output)
                .map_err(|e| Error::device(device, format!("cannot record screen: {}", describe(&e))))?;

            Ok(Take {
                stream,
                area,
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
        self.check_window(true);
        let state = Arc::new(RecState::new(self.clock.clone()));
        let take = Take::new(&self.device, &self.target, path, state.clone())?;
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
        self.check_window(false);
        self.preview.tick(self.take.is_some());
        let Some(take) = &mut self.take else { return };
        if take.area.follow_front_window() {
            // SAFETY: stream and filter are owned by this thread. Nobody waits
            // for the change: if it fails, the picture stays as it was.
            unsafe {
                take.stream
                    .updateContentFilter_completionHandler(&take.area.filter, None);
            }
        }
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
    fn windows_of_another_shape_go_in_the_middle() {
        let place = |w, h, size| {
            let r = centered(CGSize::new(w, h), size);
            (r.origin.x, r.origin.y, r.size.width, r.size.height)
        };
        let hd = (1920, 1080);
        assert_eq!(place(1280.0, 720.0, hd), (0.0, 0.0, 1920.0, 1080.0), "no bars");
        assert_eq!(place(1000.0, 1000.0, hd), (420.0, 0.0, 1080.0, 1080.0));
        assert_eq!(place(1600.0, 800.0, (1080, 1920)), (0.0, 690.0, 1080.0, 540.0));
        assert_eq!(place(0.0, 0.0, hd), (0.0, 0.0, 1920.0, 1080.0));
    }

    /// A window on the screen, and how a [`Shaper`] treats it.
    struct Desk {
        shaper: Shaper,
        permitted: bool,
        /// What a window becomes when it's resized.
        takes: CGSize,
        resizes: usize,
        looks: usize,
    }

    impl Desk {
        fn new() -> Self {
            Desk {
                shaper: Shaper::new(FrameSize::new(1920, 1080), "com.example.app"),
                permitted: true,
                takes: CGSize::new(1920.0, 1080.0),
                resizes: 0,
                looks: 0,
            }
        }

        /// Window `id`, now `(w, h)` big: does it fill the video?
        fn see(&mut self, id: CGWindowID, (w, h): (f64, f64), insist: bool) -> bool {
            let window = OpenWindow {
                pid: 1,
                id,
                frame: CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w, h)),
            };
            let (permitted, takes) = (self.permitted, self.takes);
            let (looks, resizes) = (&mut self.looks, &mut self.resizes);
            let look = || {
                *looks += 1;
                permitted
            };
            let fit = || {
                *resizes += 1;
                Some(takes)
            };
            self.shaper.shape_with(&window, insist, look, fit).1
        }
    }

    const ODD: (f64, f64) = (1440.0, 900.0);

    #[test]
    fn each_window_is_resized_once_then_left_to_the_user() {
        let mut desk = Desk::new();
        assert!(desk.see(1, ODD, false), "resized when first seen");
        assert!(!desk.see(1, ODD, false), "the user changed it: left alone");
        assert_eq!(desk.resizes, 1);
        assert!(desk.see(2, ODD, false), "another window came to the front");
        assert_eq!(desk.resizes, 2);
    }

    #[test]
    fn starting_a_recording_puts_the_shape_right() {
        let mut desk = Desk::new();
        desk.see(1, ODD, false);
        assert!(desk.see(1, ODD, true), "changed since: resized again");
        assert_eq!(desk.resizes, 2);
        assert!(desk.see(1, (1280.0, 720.0), true), "smaller, but the right shape");
        assert_eq!(desk.resizes, 2, "so it's left alone");
    }

    #[test]
    fn a_window_that_refuses_is_not_asked_over_and_over() {
        let mut desk = Desk::new();
        desk.takes = CGSize::new(1440.0, 900.0);
        for _ in 0..5 {
            assert!(!desk.see(1, ODD, false));
        }
        assert_eq!(desk.resizes, 1);
        assert_eq!(desk.shaper.refused, Some(1), "so the app can say so");
        desk.takes = CGSize::new(1920.0, 1080.0);
        assert!(desk.see(1, ODD, true), "it left full screen, say");
        assert_eq!(desk.shaper.refused, None);
    }

    #[test]
    fn nothing_is_resized_without_permission() {
        let mut desk = Desk::new();
        desk.permitted = false;
        for _ in 0..5 {
            assert!(!desk.see(1, ODD, false));
        }
        assert_eq!(desk.looks, 1, "not four times a second");
        assert!(!desk.see(1, ODD, true));
        assert_eq!(desk.looks, 2, "but always when a recording starts");
        assert_eq!((desk.resizes, desk.shaper.refused), (0, None));
        // Allowed in System Settings: noticed without a restart.
        desk.permitted = true;
        desk.shaper.look_again = Some(Instant::now());
        assert!(desk.see(1, ODD, false));
        assert_eq!(desk.resizes, 1);
    }

    #[test]
    fn sizes_are_shown_in_pixels() {
        let points = CGSize::new(1600.0, 1000.0);
        assert_eq!(pixels(points, 2.0), (3200, 2000), "Retina");
        assert_eq!(pixels(points, 1.0), (1600, 1000));
    }

    #[test]
    fn apps_show_their_front_window() {
        let window = |id, w, h| (id, CGRect::new(Default::default(), CGSize::new(w, h)));
        let (editor, other) = (window(1, 1200.0, 800.0), window(2, 900.0, 700.0));
        assert_eq!(front_window(&[editor, other]), Some(1));
        assert_eq!(
            front_window(&[other, editor]),
            Some(2),
            "in front, though smaller"
        );
        let dialog = window(3, 400.0, 200.0);
        assert_eq!(
            front_window(&[dialog, other, editor]),
            Some(2),
            "not a small dialog"
        );
        assert_eq!(front_window(&[dialog]), Some(3), "unless it's all there is");
        assert_eq!(front_window(&[]), None);
    }

    #[test]
    fn ids_say_what_to_record() {
        assert_eq!(Target::parse("69733378"), Some(Target::Display(69733378)));
        assert_eq!(
            Target::parse("app:com.apple.Safari"),
            Some(Target::App("com.apple.Safari".into()))
        );
        assert_eq!(
            Target::parse(&window_id("com.apple.Safari", 1234)),
            Some(Target::Window(1234))
        );
        assert_eq!(Target::parse("app:"), None);
        assert_eq!(Target::parse("win:com.apple.Safari:x"), None);
        assert_eq!(Target::parse("nonsense"), None);
    }

    #[test]
    fn bundle_ids_come_from_app_and_window_ids() {
        assert_eq!(bundle_of("app:com.apple.Safari"), Some("com.apple.Safari"));
        assert_eq!(bundle_of("win:com.apple.Safari:1234"), Some("com.apple.Safari"));
        assert_eq!(bundle_of("69733378"), None);
        assert_eq!(bundle_of("app:"), None);
    }

    #[test]
    fn finder_has_an_icon() {
        let png = app_icon("app:com.apple.finder").expect("Finder's icon");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(app_icon("69733378"), None, "displays have no app icon");
    }

    #[test]
    fn apps_list_all_windows_then_each_titled_window() {
        let w = |bundle: &str, app: &str, id: u32, title: &str| ListedWindow {
            bundle: bundle.into(),
            app_name: app.into(),
            id,
            title: title.into(),
            width: 1200.0,
            height: 800.0,
        };
        let devices = apps_from(vec![
            w("com.apple.Safari", "Safari", 1, "Show notes"),
            w("us.zoom.xos", "zoom.us", 2, "Meeting"),
            w("com.apple.Safari", "Safari", 3, "Guest bio"),
            w("com.apple.Safari", "Safari", 4, ""),
            w("com.apple.Safari", "Safari", 5, "Guest bio"),
        ]);
        let ids: Vec<&str> = devices.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "app:com.apple.Safari",
                "win:com.apple.Safari:1",
                "win:com.apple.Safari:3",
                "app:us.zoom.xos",
                "win:us.zoom.xos:2",
            ],
            "alphabetical; untitled and same-titled windows only via the app"
        );
        assert_eq!(devices[0].detail.as_deref(), Some("4 windows"));
        assert_eq!(devices[0].app.as_deref(), Some("Safari"));
        assert_eq!(devices[0].window, None);
        assert_eq!(devices[1].name, "Safari \u{2014} Show notes");
        assert_eq!(devices[1].window.as_deref(), Some("Show notes"));
        assert!(devices.iter().all(|d| d.kind == DeviceKind::Screen));
    }

    #[test]
    #[ignore = "needs an open app window and Screen Recording permission"]
    fn thumbnails_and_records_apps_and_windows() {
        let apps = list_apps();
        let app = apps
            .iter()
            .find(|d| d.window.is_none())
            .expect("an open application");
        let window = apps.iter().find(|d| d.window.is_some()).expect("a titled window");
        for device in [app, window] {
            let jpeg = thumbnail(&device.id).expect("a thumbnail");
            assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "{}", device.name);

            let dir = std::env::temp_dir().join(format!("tinybooth-app-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("take.mov");
            let ctx = RecordContext::new(Arc::new(tinybooth_core::MonotonicClock::new()));
            let mut source = open(device, &ctx).unwrap();
            source.start_recording(&path).unwrap();
            std::thread::sleep(Duration::from_secs(2));
            let stats = source.stop_recording().unwrap();
            eprintln!("{}: {:?}", device.name, stats.note);
            assert!(
                std::fs::metadata(&path).unwrap().len() > 1000,
                "{} wrote a file",
                device.name
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Resizes the front window of Safari (or `TINYBOOTH_TEST_APP`), once you
    /// allow it. Without that the video has the size anyway, with bars.
    #[test]
    #[ignore = "needs Safari open and Screen Recording permission"]
    fn records_a_window_at_a_chosen_size() {
        list(); // connects to the window server, as the app and CLI do
        let app = std::env::var("TINYBOOTH_TEST_APP").unwrap_or("Safari".into());
        let mut device = list_apps()
            .into_iter()
            .find(|d| d.name == app)
            .expect("that application, open");
        let mut sizes = vec![None];
        let mut allowed = tinybooth_core::Permission::Restricted;
        if device.resizable {
            allowed = window::permission(bundle_of(&device.id).unwrap(), true);
            sizes.extend([FrameSize::new(1920, 1080), FrameSize::new(1080, 1920)].map(Some));
        }
        let dir = std::env::temp_dir().join(format!("tinybooth-size-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("take.mov");
        for size in sizes {
            device.frame_size = size;
            let ctx = RecordContext::new(Arc::new(tinybooth_core::MonotonicClock::new()));
            let mut source = open(&device, &ctx).unwrap();
            std::thread::sleep(Duration::from_secs(1));
            source.start_recording(&path).unwrap();
            std::thread::sleep(Duration::from_secs(1));
            let shape = source.window_shape().unwrap();
            let note = source.stop_recording().unwrap().note.unwrap();
            eprintln!("{} ({allowed:?}) at {size:?}: {shape:?}, {note}", device.name);
            // The size shown for a window is the size of its video.
            let (width, height) = size.map_or((shape.width, shape.height), |s| (s.width, s.height));
            assert!(note.starts_with(&format!("{width}x{height} ")), "{note}");
            assert!(shape.fills || shape.refused || !allowed.is_granted());
        }
        std::fs::remove_dir_all(&dir).unwrap();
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
