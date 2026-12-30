//! Resizing other applications' windows, to record them in a chosen shape.
//!
//! This sends the application Apple events, the messages AppleScript is made
//! of: "get the bounds of every window", "set the bounds of window 12". macOS
//! asks the user once per application ("Tinybooth wants to control Safari").
//! The alternative, the accessibility interface, works with any application
//! but needs a permission to control the whole Mac.
//!
//! Applications that don't take such messages (Zoom, Slack) say so in their
//! `Info.plist`, so nobody is asked about those. Others can still say no:
//! windows may have a smallest or a fixed size, or be in full screen. [`fit`]
//! does what it can and reports what the window ended up as.

use std::collections::BTreeMap;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSRunningApplication, NSScreen, NSWorkspace};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID, CGWindowID};
use objc2_core_services::AEDeterminePermissionToAutomateTarget;
use objc2_foundation::{
    NSAppleEventDescriptor as Descriptor, NSAppleEventSendOptions, NSBundle, NSNumber, NSString,
};
use tinybooth_core::{FrameSize, Permission};

/// How long to wait for an application that doesn't answer.
const TIMEOUT_S: f64 = 2.0;
/// Room for the menu bar, if macOS doesn't say how big it is.
const MENU_BAR: f64 = 40.0;

/// Any kind of event (`typeWildCard`).
const ANY: u32 = code(b"****");
/// macOS's answers about permission, besides 0 for yes.
const NOT_PERMITTED: i32 = -1743;

/// The four-letter codes Apple events are made of.
const fn code(letters: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*letters)
}

/// May we resize the windows of this application (by bundle id)?
/// `Restricted` if it doesn't take Apple events. With `ask`, macOS asks the
/// user if they haven't decided, and this waits for the answer: don't call it
/// on the main thread then.
pub fn permission(bundle: &str, ask: bool) -> Permission {
    if !takes_events(bundle) {
        return Permission::Restricted;
    }
    let id = NSString::from_str(bundle);
    let Some(app) = NSRunningApplication::runningApplicationsWithBundleIdentifier(&id).firstObject() else {
        return Permission::NotDetermined;
    };
    let target = Descriptor::descriptorWithProcessIdentifier(app.processIdentifier());
    // SAFETY: the description belongs to `target`, which outlives the call.
    match unsafe { AEDeterminePermissionToAutomateTarget(target.aeDesc().cast(), ANY, ANY, ask) } {
        0 => Permission::Granted,
        NOT_PERMITTED => Permission::Denied,
        _ => Permission::NotDetermined,
    }
}

/// Does the application say it can be scripted? Remembered, as it's asked for
/// every open application every few seconds.
pub fn takes_events(bundle: &str) -> bool {
    static KNOWN: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());
    let mut known = KNOWN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(answer) = known.get(bundle) {
        return *answer;
    }
    let answer = look_up_takes_events(bundle);
    known.insert(bundle.to_string(), answer);
    answer
}

fn look_up_takes_events(bundle: &str) -> bool {
    let id = NSString::from_str(bundle);
    let info = |key: &str| {
        let url = NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&id)?;
        NSBundle::bundleWithURL(&url)?.objectForInfoDictionaryKey(&NSString::from_str(key))
    };
    if info("OSAScriptingDefinition").is_some() {
        return true;
    }
    // Written as a boolean by some and as "Yes" by others.
    info("NSAppleScriptEnabled").is_some_and(|value| {
        value.downcast_ref::<NSNumber>().is_some_and(|n| n.boolValue())
            || value.downcast_ref::<NSString>().is_some_and(|s| s.boolValue())
    })
}

/// Resize window `id` of process `pid`, which is at `frame`, to the shape of
/// `size`: as big as that in points, or as fits on its screen. Returns the
/// size it has now, or `None` if the application doesn't know the window.
pub fn fit(pid: i32, id: CGWindowID, frame: CGRect, size: FrameSize) -> Option<CGSize> {
    let window = Window::find(pid, id, frame)?;
    let area = visible_area(frame);
    let room = (area.size.width as u32, area.size.height as u32);
    fit_with(size, room, |size| window.resize(size, area))
}

/// Find a size that fits in `room` and that the window takes. `resize` gives
/// it a size and returns the one it took.
fn fit_with(
    size: FrameSize,
    room: (u32, u32),
    mut resize: impl FnMut((u32, u32)) -> Option<CGSize>,
) -> Option<CGSize> {
    let wanted = size.fit_shape_in(room);
    let now = resize(wanted)?;
    if !size.is_filled_by((now.width, now.height)) {
        // It has a smallest size that's another shape: go bigger instead.
        let bigger = size.shape_around((now.width.ceil() as u32, now.height.ceil() as u32));
        if bigger != wanted && bigger.0 <= room.0 && bigger.1 <= room.1 {
            return resize(bigger);
        }
    }
    Some(now)
}

/// Where to put something `size` big so that it's inside `area`, as near to
/// `position` as possible.
fn keep_inside(position: CGPoint, size: CGSize, area: CGRect) -> CGPoint {
    let along = |at: f64, length: f64, start: f64, room: f64| at.min(start + room - length).max(start);
    CGPoint::new(
        along(position.x, size.width, area.origin.x, area.size.width),
        along(position.y, size.height, area.origin.y, area.size.height),
    )
}

/// A window as its application knows it.
struct Window {
    app: Retained<Descriptor>,
    /// Says which window: "window id 12".
    this: Retained<Descriptor>,
}

impl Window {
    fn find(pid: i32, id: CGWindowID, frame: CGRect) -> Option<Window> {
        let app = Descriptor::descriptorWithProcessIdentifier(pid);
        // SAFETY: four bytes of data, as given.
        let all = unsafe {
            let all = code(b"all ").to_ne_bytes();
            Descriptor::descriptorWithDescriptorType_bytes_length(code(b"abso"), all.as_ptr().cast(), 4)
        }?;
        let windows = object(b"cwin", b"indx", &all, &Descriptor::nullDescriptor())?;
        let ids = get(&app, b"ID  ", &windows)?;
        let frames = get(&app, b"pbnd", &windows)?;
        // Most applications use the window server's number as the id; browsers
        // made from Chromium have their own, so go by the place then. (The
        // list is front to back.)
        let there: Vec<_> = (1..=ids.numberOfItems())
            .filter(|&i| {
                frames
                    .descriptorAtIndex(i)
                    .and_then(|d| rect_of(&d))
                    .is_some_and(|r| near(r, frame))
            })
            .filter_map(|i| ids.descriptorAtIndex(i))
            .collect();
        let found = there
            .iter()
            .find(|d| d.int32Value() == id as i32)
            .or(there.first())?;
        let this = object(b"cwin", b"ID  ", found, &Descriptor::nullDescriptor())?;
        Some(Window { app, this })
    }

    /// Give it this size, moving it if it would stick out of `area`. Returns
    /// the size it took.
    fn resize(&self, (w, h): (u32, u32), area: CGRect) -> Option<CGSize> {
        let size = CGSize::new(f64::from(w), f64::from(h));
        let at = keep_inside(self.frame()?.origin, size, area);
        let bounds = Descriptor::listDescriptor();
        for (i, edge) in [at.x, at.y, at.x + size.width, at.y + size.height]
            .iter()
            .enumerate()
        {
            let edge = Descriptor::descriptorWithInt32(edge.round() as i32);
            bounds.insertDescriptor_atIndex(&edge, i as isize + 1);
        }
        // If it fails, reading the size back tells.
        let _ = send(
            &self.app,
            b"setd",
            &*property(b"pbnd", &self.this)?,
            Some(&bounds),
        );
        // Some applications take a moment.
        for _ in 0..10 {
            if self.frame()?.size == size {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        Some(self.frame()?.size)
    }

    fn frame(&self) -> Option<CGRect> {
        rect_of(&*get(&self.app, b"pbnd", &self.this)?)
    }
}

/// "The `want` of `from` whose `form` is `which`", in Apple event terms.
fn object(
    want: &[u8; 4],
    form: &[u8; 4],
    which: &Descriptor,
    from: &Descriptor,
) -> Option<Retained<Descriptor>> {
    let record = Descriptor::recordDescriptor();
    record.setDescriptor_forKeyword(&Descriptor::descriptorWithTypeCode(code(want)), code(b"want"));
    record.setDescriptor_forKeyword(&Descriptor::descriptorWithEnumCode(code(form)), code(b"form"));
    record.setDescriptor_forKeyword(which, code(b"seld"));
    record.setDescriptor_forKeyword(from, code(b"from"));
    record.coerceToDescriptorType(code(b"obj "))
}

fn property(name: &[u8; 4], of: &Descriptor) -> Option<Retained<Descriptor>> {
    object(
        b"prop",
        b"prop",
        &Descriptor::descriptorWithTypeCode(code(name)),
        of,
    )
}

fn get(app: &Descriptor, name: &[u8; 4], of: &Descriptor) -> Option<Retained<Descriptor>> {
    send(app, b"getd", &*property(name, of)?, None)
}

/// Send the application a "get" or "set" and return what it answers.
fn send(
    app: &Descriptor,
    event: &[u8; 4],
    object: &Descriptor,
    data: Option<&Descriptor>,
) -> Option<Retained<Descriptor>> {
    // -1 and 0: let macOS number it; not part of a transaction.
    let event = Descriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
        code(b"core"),
        code(event),
        Some(app),
        -1,
        0,
    );
    event.setParamDescriptor_forKeyword(object, code(b"----"));
    if let Some(data) = data {
        event.setParamDescriptor_forKeyword(data, code(b"data"));
    }
    let options = NSAppleEventSendOptions::WaitForReply | NSAppleEventSendOptions::NeverInteract;
    let reply = event
        .sendEventWithOptions_timeout_error(options, TIMEOUT_S)
        .ok()?;
    reply.paramDescriptorForKeyword(code(b"----"))
}

/// A window's bounds: a QuickDraw rectangle (four 16-bit numbers from the
/// top) or a list of four numbers from the left.
fn rect_of(bounds: &Descriptor) -> Option<CGRect> {
    let [left, top, right, bottom] = if bounds.descriptorType() == code(b"qdrt") {
        let data = bounds.data().to_vec();
        let edge = |i: usize| Some(f64::from(i16::from_ne_bytes([*data.get(i)?, *data.get(i + 1)?])));
        [edge(2)?, edge(0)?, edge(6)?, edge(4)?]
    } else if bounds.numberOfItems() == 4 {
        let edge = |i| Some(f64::from(bounds.descriptorAtIndex(i)?.int32Value()));
        [edge(1)?, edge(2)?, edge(3)?, edge(4)?]
    } else {
        return None;
    };
    Some(CGRect::new(
        CGPoint::new(left, top),
        CGSize::new(right - left, bottom - top),
    ))
}

/// The same place, give or take rounding.
fn near(a: CGRect, b: CGRect) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() < 2.0;
    near(a.origin.x, b.origin.x)
        && near(a.origin.y, b.origin.y)
        && near(a.size.width, b.size.width)
        && near(a.size.height, b.size.height)
}

/// The part of the screen a window at `frame` is on that the menu bar and
/// the Dock leave free. In points, from the top left of the main display.
fn visible_area(frame: CGRect) -> CGRect {
    let (tx, rx) = mpsc::channel();
    // AppKit only answers on the main thread.
    DispatchQueue::main().exec_async(move || {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let screens: Vec<CGRect> = NSScreen::screens(main).iter().map(|s| s.visibleFrame()).collect();
        let _ = tx.send(screens);
    });
    let main = CGDisplayBounds(CGMainDisplayID());
    let screens = rx.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
    screens
        .into_iter()
        // AppKit counts from the bottom left.
        .map(|s| {
            let top = main.size.height - (s.origin.y + s.size.height);
            CGRect::new(CGPoint::new(s.origin.x, top), s.size)
        })
        .max_by(|a, b| overlap(*a, frame).total_cmp(&overlap(*b, frame)))
        .unwrap_or(CGRect::new(
            CGPoint::new(main.origin.x, main.origin.y + MENU_BAR),
            CGSize::new(main.size.width, main.size.height - MENU_BAR),
        ))
}

/// How much (in square points) `a` and `b` have in common.
fn overlap(a: CGRect, b: CGRect) -> f64 {
    let along = |a: f64, a_len: f64, b: f64, b_len: f64| ((a + a_len).min(b + b_len) - a.max(b)).max(0.0);
    along(a.origin.x, a.size.width, b.origin.x, b.size.width)
        * along(a.origin.y, a.size.height, b.origin.y, b.size.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    #[test]
    fn windows_move_only_as_far_as_needed() {
        let area = rect(0.0, 40.0, 2560.0, 1400.0);
        let size = CGSize::new(1920.0, 1080.0);
        let put = |x, y| {
            let p = keep_inside(CGPoint::new(x, y), size, area);
            (p.x, p.y)
        };
        assert_eq!(put(100.0, 100.0), (100.0, 100.0), "fits where it is");
        assert_eq!(put(900.0, 700.0), (640.0, 360.0), "pulled back in");
        assert_eq!(put(-50.0, 0.0), (0.0, 40.0), "below the menu bar");
        // On a second display, left of the main one.
        let left = keep_inside(
            CGPoint::new(-300.0, 50.0),
            size,
            rect(-2560.0, 0.0, 2560.0, 1440.0),
        );
        assert_eq!((left.x, left.y), (-1920.0, 50.0));
    }

    #[test]
    fn reads_both_kinds_of_bounds() {
        let want = rect(646.0, -283.0, 997.0, 818.0);
        let list = Descriptor::listDescriptor();
        for (i, edge) in [646, -283, 1643, 535].into_iter().enumerate() {
            list.insertDescriptor_atIndex(&Descriptor::descriptorWithInt32(edge), i as isize + 1);
        }
        assert_eq!(rect_of(&list), Some(want));
        let bytes: Vec<u8> = [-283i16, 646, 535, 1643]
            .iter()
            .flat_map(|e| e.to_ne_bytes())
            .collect();
        // SAFETY: the length is that of the data.
        let quickdraw = unsafe {
            Descriptor::descriptorWithDescriptorType_bytes_length(code(b"qdrt"), bytes.as_ptr().cast(), 8)
        };
        assert_eq!(rect_of(&quickdraw.unwrap()), Some(want));
        assert_eq!(rect_of(&Descriptor::descriptorWithInt32(5)), None);
    }

    #[test]
    fn only_applications_that_take_events_are_asked_about() {
        assert!(takes_events("com.apple.finder"));
        assert!(!takes_events("com.example.not-installed"));
        assert_eq!(
            permission("com.example.not-installed", true),
            Permission::Restricted
        );
    }

    /// Fit a window that's never smaller than `least` on a big screen, and
    /// return the sizes it was given and the one it ended up with.
    fn fit_stubborn(least: (u32, u32)) -> (Vec<(u32, u32)>, (f64, f64)) {
        let mut given = Vec::new();
        let end = fit_with(FrameSize::new(1280, 720), (2560, 1400), |size| {
            given.push(size);
            Some(CGSize::new(
                f64::from(size.0.max(least.0)),
                f64::from(size.1.max(least.1)),
            ))
        });
        let end = end.unwrap();
        (given, (end.width, end.height))
    }

    #[test]
    fn windows_with_a_smallest_size_are_made_bigger_to_keep_the_shape() {
        assert_eq!(fit_stubborn((0, 0)), (vec![(1280, 720)], (1280.0, 720.0)));
        let (given, end) = fit_stubborn((1400, 300));
        assert_eq!(given, [(1280, 720), (1408, 792)]);
        assert_eq!(end, (1408.0, 792.0));
        // The right shape would be bigger than the screen: leave it.
        let (given, end) = fit_stubborn((1000, 1400));
        assert_eq!((given.len(), end), (1, (1280.0, 1400.0)));
        let gone = fit_with(FrameSize::new(1280, 720), (2560, 1400), |_| None);
        assert_eq!(gone, None, "closed meanwhile");
    }

    #[test]
    fn overlap_is_the_shared_area() {
        let a = rect(0.0, 0.0, 100.0, 100.0);
        assert_eq!(overlap(a, rect(50.0, 50.0, 100.0, 100.0)), 2500.0);
        assert_eq!(overlap(a, rect(200.0, 0.0, 10.0, 10.0)), 0.0);
    }

    #[test]
    fn there_is_room_on_the_screen() {
        // Tests don't run the main thread's loop, so this is the fallback.
        let area = visible_area(rect(0.0, 0.0, 10.0, 10.0));
        let screen = CGDisplayBounds(CGMainDisplayID());
        assert!(area.size.height < screen.size.height || screen.size.height == 0.0);
    }
}
