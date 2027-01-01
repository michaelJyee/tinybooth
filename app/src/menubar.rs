//! Recording while another application is in front: the menu bar item, with
//! the recording time, and a shortcut that works everywhere.
//!
//! Both do the same as the phone remote: claim the start or stop from the
//! [`Recorder`], and send the window the same events to follow. The shortcut
//! is a macOS "hot key", which needs no permission: macOS tells us about this
//! one key combination, and we never see any other typing.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItem, MenuItemBuilder};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::recorder::{Notify, Phase, Recorder, RemoteEvent};

/// Control+Option+Command+R on a Mac (`Alt` is the Option key).
const SHORTCUT: &str = "Ctrl+Alt+Super+R";
/// The same, as people see it written.
const SHORTCUT_LABEL: &str = if cfg!(target_os = "macos") {
    "⌃⌥⌘R"
} else {
    SHORTCUT
};

// The items in the menu.
const RECORD: &str = "menubar-record";
const OPEN: &str = "menubar-open";
const QUIT: &str = "menubar-quit";

/// How often the time is looked up, so that each second shows up on time.
const REFRESH: Duration = Duration::from_millis(200);

/// The shortcut, for the window to mention.
#[derive(Clone, Debug, Serialize)]
pub struct ShortcutView {
    pub label: &'static str,
    /// False if the system wouldn't let us have it.
    pub available: bool,
}

/// Add the menu bar item and the shortcut. Tinybooth works without either, so
/// a problem here is no reason not to open. `show_window` brings the window to
/// the front.
pub fn set_up(
    app: &AppHandle,
    recorder: Arc<Recorder>,
    notify: Notify,
    show_window: fn(&AppHandle),
) -> ShortcutView {
    // The window may be out of sight, so it comes forward if there's trouble.
    // If all is well it stays where it is.
    let handle = app.clone();
    let notify: Notify = Arc::new(move |event| {
        let trouble = is_trouble(&event);
        notify(event);
        if trouble {
            show_window(&handle);
        }
    });

    let presses = Arc::new(Mutex::new(Presses::default()));
    let (r, n, p) = (recorder.clone(), notify.clone(), presses.clone());
    let registered = app
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .map_err(|e| e.to_string())
        .and_then(|()| {
            app.global_shortcut()
                .on_shortcut(SHORTCUT, move |_app, _shortcut, event| {
                    let down = event.state() == ShortcutState::Pressed;
                    if lock(&p).key(down, Instant::now()) {
                        toggle(&r, &n);
                    }
                })
                .map_err(|e| e.to_string())
        });
    if let Err(e) = &registered {
        eprintln!("the shortcut {SHORTCUT_LABEL} isn't available: {e}");
    }
    let available = registered.is_ok();

    let r = recorder.clone();
    let on_record = move || {
        if lock(&presses).counts(Instant::now()) {
            toggle(&r, &notify);
        }
    };
    if let Err(e) = add_item(app, recorder, available, on_record, show_window) {
        eprintln!("couldn't add the menu bar item: {e}");
    }
    ShortcutView {
        label: SHORTCUT_LABEL,
        available,
    }
}

fn lock(presses: &Mutex<Presses>) -> std::sync::MutexGuard<'_, Presses> {
    presses.lock().unwrap_or_else(|p| p.into_inner())
}

/// Start if nothing is recording, stop if something is. In between (starting,
/// finishing) it does nothing.
fn toggle(recorder: &Arc<Recorder>, notify: &Notify) {
    let now = recorder.now();
    // An error means that someone else (the window, a phone) was just faster.
    let _ = match now.phase {
        Phase::Idle => recorder.start_and_tell(Some(now.take), notify),
        Phase::Recording => recorder.stop_and_tell(Some(now.take), notify),
        Phase::Starting | Phase::Finishing => Ok(()),
    };
}

/// Something the user has to know about, even with the window out of sight.
fn is_trouble(event: &RemoteEvent) -> bool {
    match event {
        RemoteEvent::Failed { .. } => true,
        RemoteEvent::Saved { report } => report.tracks.iter().any(|t| t.entry.error.is_some()),
        _ => false,
    }
}

/// Tells real presses from a key that repeats while held down, and from
/// accidental double presses.
#[derive(Default)]
struct Presses {
    /// When the key last went down (or repeated), until it's let go.
    down: Option<Instant>,
    /// The last press that counted.
    counted: Option<Instant>,
}

impl Presses {
    /// A second press this soon is a slip of the finger.
    const DOUBLE: Duration = Duration::from_millis(600);
    /// A held key repeats more often than this. If we somehow never hear that
    /// it was let go, this keeps the shortcut from being stuck for good.
    const RELEASE_MISSED: Duration = Duration::from_secs(3);

    /// The key went down or up. True if that's a press to act on.
    fn key(&mut self, down: bool, now: Instant) -> bool {
        if !down {
            self.down = None;
            return false;
        }
        let before = self.down.replace(now);
        let repeat = before.is_some_and(|at| now.duration_since(at) < Self::RELEASE_MISSED);
        !repeat && self.counts(now)
    }

    /// False if this comes right after the last press that counted.
    fn counts(&mut self, now: Instant) -> bool {
        let double = self
            .counted
            .is_some_and(|at| now.duration_since(at) < Self::DOUBLE);
        if !double {
            self.counted = Some(now);
        }
        !double
    }
}

// ------------------------------------------------------------------ item --

/// What the menu bar shows.
#[derive(Clone, Debug, Default, PartialEq)]
struct View {
    /// Next to the icon: the recording time, or nothing.
    time: String,
    red: bool,
    /// The first item in the menu, and whether it can be clicked.
    action: &'static str,
    enabled: bool,
}

impl View {
    /// `elapsed` is `None` if the studio is too busy to say: then the time
    /// stays as it was (in `before`) until the next look.
    fn new(phase: Phase, elapsed: Option<Duration>, before: &View) -> View {
        let (action, enabled) = match phase {
            Phase::Idle => ("Start Recording", true),
            Phase::Starting => ("Starting…", false),
            Phase::Recording => ("Stop Recording", true),
            Phase::Finishing => ("Finishing…", false),
        };
        let red = matches!(phase, Phase::Recording | Phase::Finishing);
        let time = match elapsed {
            _ if !red => String::new(),
            Some(elapsed) => clock(elapsed),
            None => before.time.clone(),
        };
        View {
            time,
            red,
            action,
            enabled,
        }
    }
}

/// `04:09`, and from an hour on `1:04:09`.
fn clock(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    let (hours, minutes, seconds) = (s / 3600, s / 60 % 60, s % 60);
    if hours == 0 {
        format!("{minutes:02}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

fn add_item(
    app: &AppHandle,
    recorder: Arc<Recorder>,
    shortcut: bool,
    on_record: impl Fn() + Send + Sync + 'static,
    show_window: fn(&AppHandle),
) -> tauri::Result<()> {
    let mut record = MenuItemBuilder::with_id(RECORD, "Start Recording");
    if shortcut {
        record = record.accelerator(SHORTCUT);
    }
    let record = record.build(app)?;
    let mut menu = MenuBuilder::new(app).item(&record);
    if !shortcut {
        let why = MenuItemBuilder::new(format!("{SHORTCUT_LABEL} is taken by another app")).enabled(false);
        menu = menu.item(&why.build(app)?);
    }
    let menu = menu
        .separator()
        .text(OPEN, "Open Tinybooth")
        .separator()
        .text(QUIT, "Quit Tinybooth")
        .build()?;

    let tray = TrayIconBuilder::new()
        .icon(icon(false))
        .icon_as_template(true)
        .tooltip("Tinybooth")
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            RECORD => on_record(),
            OPEN => show_window(app),
            // Asks to exit, and `main.rs` finishes a running recording first.
            // (Tauri's ready-made Quit item would end the app on the spot.)
            QUIT => app.exit(0),
            _ => {}
        })
        .build(app)?;

    std::thread::spawn(move || keep_current(&recorder, &tray, &record));
    Ok(())
}

/// Runs for as long as the app does, on its own thread. It follows the
/// recorder itself, so it's right whoever started: this menu, the shortcut,
/// the window or a phone.
fn keep_current(recorder: &Recorder, tray: &TrayIcon<Wry>, record: &MenuItem<Wry>) {
    let mut shown = View::default();
    loop {
        let view = View::new(recorder.now().phase, recorder.studio().elapsed(), &shown);
        // Nothing to be done if one of these fails; the next change tries again.
        if view.red != shown.red {
            let _ = tray.set_icon_with_as_template(Some(icon(view.red)), !view.red);
        }
        if view.time != shown.time {
            // Not `None`: on a Mac that leaves the old text where it is.
            let _ = tray.set_title(Some(&view.time));
        }
        if view.action != shown.action {
            let _ = record.set_text(view.action);
            let _ = record.set_enabled(view.enabled);
        }
        shown = view;
        std::thread::sleep(REFRESH);
    }
}

/// The icon: a record button, or a red dot while recording. It's drawn here
/// (36 pixels for 18 points, so it's sharp on a Retina display).
///
/// The record button is black on transparent, which macOS calls a template: it
/// recolours it to suit a light or dark menu bar. Red is fine on both.
fn icon(red: bool) -> Image<'static> {
    const SIZE: u32 = 36;
    let color = if red { [255, 59, 48] } else { [0, 0, 0] };
    let centre = (SIZE as f32 - 1.0) / 2.0;
    // How much of a pixel, `d` from the centre, is inside a disc: 0 to 1.
    let disc = |radius: f32, d: f32| (radius - d + 0.5).clamp(0.0, 1.0);
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let d = (x as f32 - centre).hypot(y as f32 - centre);
            let alpha = if red {
                disc(12.0, d)
            } else {
                disc(14.5, d) - disc(11.5, d) + disc(7.0, d) // a ring and a dot
            };
            rgba.extend(color);
            rgba.push((alpha * 255.0) as u8);
        }
    }
    Image::new_owned(rgba, SIZE, SIZE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::tests::{recorder, recorder_with};
    use tauri_plugin_global_shortcut::Shortcut;
    use tinybooth_core::SessionManifest;
    use tinybooth_core::fake::FakeBackend;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn the_time_reads_like_a_clock() {
        let text = |s| clock(Duration::from_secs(s));
        assert_eq!(text(0), "00:00");
        assert_eq!(text(9), "00:09");
        assert_eq!(text(3599), "59:59");
        assert_eq!(text(3600), "1:00:00");
        assert_eq!(text(36_000 + 4 * 60 + 9), "10:04:09");
        assert_eq!(clock(Duration::from_millis(1999)), "00:01");
    }

    #[test]
    fn a_held_key_is_one_press() {
        let (t, mut p) = (Instant::now(), Presses::default());
        assert!(p.key(true, t));
        for ms in (500..10_000).step_by(90) {
            assert!(!p.key(true, at(t, ms)), "repeated after {ms} ms");
        }
        assert!(!p.key(false, at(t, 10_000)));
        assert!(p.key(true, at(t, 10_100)));
    }

    #[test]
    fn a_double_press_is_one_press() {
        let (t, mut p) = (Instant::now(), Presses::default());
        assert!(p.key(true, t));
        p.key(false, at(t, 80));
        assert!(!p.key(true, at(t, 250)));
        p.key(false, at(t, 330));
        assert!(!p.counts(at(t, 400)), "the menu counts too");
        assert!(p.key(true, at(t, 700)), "but a later one is meant");
    }

    #[test]
    fn a_missed_release_does_not_break_the_shortcut() {
        let (t, mut p) = (Instant::now(), Presses::default());
        assert!(p.key(true, t));
        assert!(p.key(true, at(t, 5_000)));
    }

    #[test]
    fn shows_what_the_recorder_does() {
        let secs = |s| Some(Duration::from_secs(s));
        let idle = View::new(Phase::Idle, None, &View::default());
        assert_eq!((idle.time.as_str(), idle.red, idle.enabled), ("", false, true));
        assert_eq!(idle.action, "Start Recording");
        assert!(!View::new(Phase::Starting, None, &idle).enabled);

        let recording = View::new(Phase::Recording, secs(75), &idle);
        assert_eq!((recording.time.as_str(), recording.red), ("01:15", true));
        assert_eq!(recording.action, "Stop Recording");
        // Busy: keep the time, don't guess or jump back to zero.
        assert_eq!(View::new(Phase::Recording, None, &recording), recording);

        let finishing = View::new(Phase::Finishing, None, &recording);
        assert_eq!((finishing.time.as_str(), finishing.enabled), ("01:15", false));
        assert_eq!(View::new(Phase::Idle, None, &finishing), idle);
    }

    /// Starting and finishing happen in the background.
    fn wait_for(r: &Recorder, phase: Phase) {
        for _ in 0..500 {
            if r.now().phase == phase {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never got to {phase:?}");
    }

    fn listener() -> (Notify, Arc<Mutex<Vec<bool>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let log = heard.clone();
        let notify: Notify = Arc::new(move |event| log.lock().unwrap().push(is_trouble(&event)));
        (notify, heard)
    }

    fn wait_to_hear(heard: &Mutex<Vec<bool>>, expected: &[bool]) {
        for _ in 0..500 {
            if heard.lock().unwrap().len() >= expected.len() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*heard.lock().unwrap(), expected);
    }

    #[test]
    fn toggling_starts_then_stops() {
        let (_dir, r) = recorder(&["fake-cam-0", "fake-mic-0"]);
        let (notify, heard) = listener();
        toggle(&r, &notify);
        wait_for(&r, Phase::Recording);
        wait_to_hear(&heard, &[false, false]); // starting, recording
        assert!(r.studio().elapsed().is_some());
        toggle(&r, &notify);
        wait_for(&r, Phase::Idle);
        wait_to_hear(&heard, &[false; 4]); // … finishing, saved
        assert_eq!((r.now().take, r.now().last.unwrap().files), (1, 2));
        assert!(r.studio().elapsed().is_none());
    }

    #[test]
    fn a_press_while_starting_or_finishing_does_nothing() {
        let (_dir, r) = recorder(&["fake-mic-0"]);
        let (notify, heard) = listener();
        let claim = r.claim_start(None).unwrap();
        toggle(&r, &notify);
        assert_eq!(r.now().phase, Phase::Starting);
        claim.run().unwrap();
        let claim = r.claim_stop(None).unwrap();
        toggle(&r, &notify);
        assert_eq!(r.now().phase, Phase::Finishing);
        claim.run().unwrap();
        assert_eq!((r.now().phase, r.now().take), (Phase::Idle, 1));
        assert!(heard.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failed_start_is_trouble() {
        let (_dir, r) = recorder(&[]); // nothing to record
        let (notify, heard) = listener();
        toggle(&r, &notify);
        wait_to_hear(&heard, &[false, true]);
    }

    #[test]
    fn a_full_disk_is_trouble_and_says_so() {
        let (dir, r) = recorder_with(FakeBackend::demo().with_free_space(0), &["fake-mic-0"]);
        let (notify, heard) = listener();
        toggle(&r, &notify);
        wait_to_hear(&heard, &[false, true]);
        let error = r.now().last.unwrap().error.unwrap();
        assert!(error.contains("disk is full"), "{error}");
        assert!(!dir.path().join("out").exists(), "no empty folder left behind");
    }

    #[test]
    fn stops_a_take_that_the_window_started() {
        let (_dir, r) = recorder(&["fake-cam-0", "fake-mic-0"]);
        let take = r.claim_start(None).unwrap().run().unwrap();
        let (notify, heard) = listener();
        toggle(&r, &notify);
        wait_to_hear(&heard, &[false, false]); // finishing, saved
        let manifest = SessionManifest::read(take.as_ref()).unwrap();
        assert_eq!(manifest.tracks.len(), 2);
    }

    #[test]
    fn the_shortcut_is_one_tauri_understands() {
        assert!(SHORTCUT.parse::<Shortcut>().is_ok());
    }

    #[test]
    fn the_idle_icon_is_a_template_and_recording_looks_different() {
        let (idle, red) = (icon(false), icon(true));
        assert_eq!(idle.rgba().len(), 36 * 36 * 4);
        assert!(idle.rgba().chunks(4).all(|p| p[..3] == [0, 0, 0]));
        assert!(idle.rgba().chunks(4).any(|p| p[3] == 255) && idle.rgba()[3] == 0);
        assert_ne!(idle.rgba(), red.rgba());
    }
}
