//! Quitting, without cutting a recording short.
//!
//! There are two ways out of the app, and both finish a running recording:
//!
//! * **Asking** ([`RunEvent::ExitRequested`](tauri::RunEvent), or closing the
//!   window): the exit is put off until the files are finished, and the window
//!   keeps working meanwhile. [`menu`] makes Command+Q go this way.
//! * **Being told** ([`RunEvent::Exit`](tauri::RunEvent)): Quit in the Dock,
//!   logging out or shutting down. macOS ends the app as soon as it has handled
//!   this event, so [`finish`] makes it wait.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use tauri::menu::{Menu, MenuEvent};
use tauri::{AppHandle, Wry};
use tinybooth_core::Studio;

/// How long the app may take to finish its files once it's told to end. A
/// camera that doesn't answer is given up after 20 seconds.
pub const PATIENCE: Duration = Duration::from_secs(30);

const QUIT: &str = "app-quit";

/// Tauri's usual menu, but with our own Quit item. The ready-made one ends the
/// app on the spot, without asking first.
pub fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    #[cfg(target_os = "macos")]
    if let Some(app_menu) = menu.items()?.first().and_then(|m| m.as_submenu()) {
        use tauri::menu::MenuItemBuilder;
        // It's the last one in the "Tinybooth" menu.
        let items = app_menu.items()?;
        if let Some(ready_made) = items.last().and_then(|i| i.as_predefined_menuitem()) {
            let quit = MenuItemBuilder::with_id(QUIT, "Quit Tinybooth")
                .accelerator("Command+Q")
                .build(app)?;
            app_menu.remove(ready_made)?;
            app_menu.append(&quit)?;
        }
    }
    Ok(menu)
}

/// Someone picked something in the menu (or pressed its keys).
pub fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    if event.id().as_ref() == QUIT {
        app.exit(0); // asks: see the top of this file
    }
}

/// Finish the files of a running recording, if there is one. Waits for that,
/// but no longer than `patience`. True if nothing is left to finish.
pub fn finish(studio: &Arc<Studio>, patience: Duration) -> bool {
    if !studio.is_recording() {
        return true;
    }
    let studio = studio.clone();
    within(patience, move || {
        // An error means that someone else just stopped it: also fine.
        let _ = studio.stop();
    })
}

/// Do `job`, on a thread of its own. False if it takes longer than `patience`.
fn within(patience: Duration, job: impl FnOnce() + Send + 'static) -> bool {
    let (done, wait) = mpsc::channel();
    std::thread::spawn(move || {
        job();
        let _ = done.send(());
    });
    wait.recv_timeout(patience).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::Recorder;
    use crate::recorder::tests::recorder;
    use std::path::PathBuf;
    use tinybooth_core::SessionManifest;

    fn start(r: &Arc<Recorder>) -> PathBuf {
        r.claim_start(None).unwrap().run().unwrap().into()
    }

    #[test]
    fn quitting_finishes_the_recording() {
        let (_dir, r) = recorder(&["fake-cam-0", "fake-mic-0", "fake-screen-0"]);
        let take = start(&r);
        assert!(SessionManifest::read(&take).is_err(), "only written at the end");
        assert!(finish(&r.studio_handle(), PATIENCE));
        assert!(!r.studio().is_recording());
        let manifest = SessionManifest::read(&take).unwrap();
        assert_eq!(manifest.tracks.len(), 3);
        for track in &manifest.tracks {
            assert!(track.error.is_none() && track.start_offset_ms.is_some());
            assert!(take.join(&track.file).is_file(), "{}", track.file);
        }
    }

    #[test]
    fn quitting_while_idle_has_nothing_to_wait_for() {
        let (_dir, r) = recorder(&["fake-mic-0"]);
        assert!(finish(&r.studio_handle(), Duration::ZERO));
    }

    #[test]
    fn quitting_several_times_at_once_is_fine() {
        let (_dir, r) = recorder(&["fake-cam-0", "fake-mic-0"]);
        let take = start(&r);
        std::thread::scope(|s| {
            let all: Vec<_> = (0..8)
                .map(|_| s.spawn(|| finish(&r.studio_handle(), PATIENCE)))
                .collect();
            for one in all {
                assert!(one.join().unwrap());
                assert!(
                    SessionManifest::read(&take).is_ok(),
                    "nobody leaves before it's done"
                );
            }
        });
    }

    #[test]
    fn a_device_that_hangs_does_not_keep_the_app_open_forever() {
        let (release, hang) = mpsc::channel::<()>();
        assert!(!within(Duration::from_millis(20), move || {
            let _ = hang.recv();
        }));
        drop(release);
    }
}
