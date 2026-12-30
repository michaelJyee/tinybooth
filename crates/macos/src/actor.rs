//! The "actor" pattern: one thread owns the Apple objects for one device.
//!
//! ```text
//!   caller                               actor thread (owns AVCaptureSession…)
//!   ──────                               ───────────────────────────────────
//!   open()   ── spawn ─────────────────► make()  (open the camera / screen)
//!            ◄── Ok / Err ──────────────
//!   start_recording(path) ─ Cmd::Start ► capture.start_recording(path)
//!            ◄── Ok / Err ──────────────
//!                                        capture.tick() every 250 ms
//!                                        (updates the health meter)
//!   stop_recording() ── Cmd::Stop ─────► capture.stop_recording() (waits for the file)
//!            ◄── TrackStats ────────────
//!   drop     ── channel closed ────────► stop if needed, release, exit
//! ```
//!
//! Health and preview images don't go through the actor: the capture code
//! writes them into a [`HealthMeter`] / [`PreviewSlot`], which are safe to read
//! from any thread at any time.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use objc2::rc::autoreleasepool;
use tinybooth_core::{
    DeviceInfo, Error, Health, HealthMeter, Preview, PreviewSlot, Result, Source, TrackStats, WindowShape,
};

/// How often [`Capture::tick`] runs.
const TICK: Duration = Duration::from_millis(250);

/// What runs on the actor thread. Doesn't need to be `Send`: it is created on
/// that thread and never leaves it.
pub trait Capture {
    fn start_recording(&mut self, path: &Path) -> Result<()>;
    fn stop_recording(&mut self) -> Result<TrackStats>;
    /// Called regularly; a chance to update health from the Apple objects.
    fn tick(&mut self) {}
}

enum Cmd {
    Start(PathBuf, Sender<Result<()>>),
    Stop(Sender<Result<TrackStats>>),
}

/// A [`Source`] that forwards to a [`Capture`] living on its own thread.
pub struct ActorSource {
    device: DeviceInfo,
    tx: Option<Sender<Cmd>>,
    handle: Option<JoinHandle<()>>,
    recording: bool,
    health: HealthMeter,
    preview: PreviewSlot,
    window: SharedShape,
}

/// How the recorded window fits its video, shared with the capture.
pub type SharedShape = Arc<Mutex<Option<WindowShape>>>;

/// Spawn the actor thread and build the capture there with `make`.
pub fn spawn<C, F>(
    device: &DeviceInfo,
    health: HealthMeter,
    preview: PreviewSlot,
    make: F,
) -> Result<ActorSource>
where
    C: Capture + 'static,
    F: FnOnce() -> Result<C> + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<Cmd>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
    let handle = std::thread::Builder::new()
        .name(format!("tinybooth-{}", device.label()))
        .spawn(move || {
            let mut capture = match autoreleasepool(|_| make()) {
                Ok(c) => {
                    let _ = ready_tx.send(Ok(()));
                    c
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            let mut recording = false;
            loop {
                let cmd = match rx.recv_timeout(TICK) {
                    Ok(cmd) => cmd,
                    Err(RecvTimeoutError::Timeout) => {
                        autoreleasepool(|_| capture.tick());
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                autoreleasepool(|_| match cmd {
                    Cmd::Start(path, reply) => {
                        let r = capture.start_recording(&path);
                        recording = r.is_ok();
                        let _ = reply.send(r);
                    }
                    Cmd::Stop(reply) => {
                        recording = false;
                        let _ = reply.send(capture.stop_recording());
                    }
                });
            }
            // The source was dropped while still recording: finish the file.
            if recording {
                autoreleasepool(|_| {
                    let _ = capture.stop_recording();
                });
            }
            // `capture` is dropped here, on its own thread, closing the device.
        })
        .map_err(|e| Error::device(device, format!("cannot start thread: {e}")))?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(ActorSource {
            device: device.clone(),
            tx: Some(tx),
            handle: Some(handle),
            recording: false,
            health,
            preview,
            window: SharedShape::default(),
        }),
        Ok(Err(e)) => {
            let _ = handle.join();
            Err(e)
        }
        Err(_) => {
            let _ = handle.join();
            Err(Error::device(device, "capture thread crashed while opening"))
        }
    }
}

impl ActorSource {
    /// Report [`Source::window_shape`] from here, where the capture puts it.
    pub fn with_window(mut self, window: SharedShape) -> Self {
        self.window = window;
        self
    }

    fn ask<T>(&self, make: impl FnOnce(Sender<Result<T>>) -> Cmd) -> Result<T> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .as_ref()
            .and_then(|tx| tx.send(make(reply_tx)).ok())
            .ok_or_else(|| Error::device(&self.device, "capture thread is gone"))?;
        reply_rx
            .recv()
            .unwrap_or_else(|_| Err(Error::device(&self.device, "capture thread crashed")))
    }
}

impl Source for ActorSource {
    fn start_recording(&mut self, path: &Path) -> Result<()> {
        if self.recording {
            return Err(Error::device(&self.device, "already recording"));
        }
        let path = path.to_path_buf();
        self.ask(|reply| Cmd::Start(path, reply))?;
        self.recording = true;
        Ok(())
    }

    fn stop_recording(&mut self) -> Result<TrackStats> {
        if !self.recording {
            return Ok(TrackStats::default());
        }
        self.recording = false;
        self.ask(Cmd::Stop)
    }

    fn health(&self) -> Health {
        self.health.snapshot()
    }

    fn preview(&self) -> Option<Preview> {
        self.preview.latest()
    }

    fn preview_seq(&self) -> Option<u64> {
        self.preview.seq()
    }

    fn window_shape(&self) -> Option<WindowShape> {
        *self.window.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set_previews(&self, on: bool) {
        self.preview.set_enabled(on);
    }
}

impl Drop for ActorSource {
    fn drop(&mut self) {
        // Closing the channel tells the thread to wrap up; then wait for it
        // so the file is complete before the program moves on.
        self.tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinybooth_core::{DeviceKind, MonotonicClock};

    struct Probe(Arc<Mutex<Vec<String>>>, std::thread::ThreadId);

    impl Capture for Probe {
        fn start_recording(&mut self, path: &Path) -> Result<()> {
            assert_eq!(std::thread::current().id(), self.1, "always on the actor thread");
            self.0.lock().unwrap().push(format!("start {}", path.display()));
            Ok(())
        }
        fn stop_recording(&mut self) -> Result<TrackStats> {
            self.0.lock().unwrap().push("stop".into());
            Ok(TrackStats::default())
        }
        fn tick(&mut self) {
            let mut log = self.0.lock().unwrap();
            if log.last().map(String::as_str) != Some("tick") {
                log.push("tick".into());
            }
        }
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.lock().unwrap().push("close".into());
        }
    }

    fn open(log: &Arc<Mutex<Vec<String>>>) -> ActorSource {
        let l = log.clone();
        let device = DeviceInfo::new("x", DeviceKind::Camera, "Test");
        let health = HealthMeter::new(MonotonicClock::shared());
        spawn(&device, health, PreviewSlot::new(), move || {
            Ok(Probe(l, std::thread::current().id()))
        })
        .unwrap()
    }

    fn events(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        log.lock()
            .unwrap()
            .iter()
            .filter(|e| *e != "tick")
            .cloned()
            .collect()
    }

    #[test]
    fn records_several_times_then_closes_on_drop() {
        let log = Arc::new(Mutex::new(vec![]));
        let mut src = open(&log);
        src.start_recording(Path::new("a.mov")).unwrap();
        src.stop_recording().unwrap();
        src.stop_recording().unwrap(); // second stop is a no-op
        src.start_recording(Path::new("b.mov")).unwrap();
        src.stop_recording().unwrap();
        drop(src);
        assert_eq!(
            events(&log),
            ["start a.mov", "stop", "start b.mov", "stop", "close"]
        );
    }

    #[test]
    fn dropping_while_recording_still_stops() {
        let log = Arc::new(Mutex::new(vec![]));
        let mut src = open(&log);
        src.start_recording(Path::new("a.mov")).unwrap();
        assert!(
            src.start_recording(Path::new("b.mov")).is_err(),
            "already recording"
        );
        drop(src);
        assert_eq!(events(&log), ["start a.mov", "stop", "close"]);
    }

    #[test]
    fn ticks_while_idle() {
        let log = Arc::new(Mutex::new(vec![]));
        let src = open(&log);
        std::thread::sleep(TICK * 2);
        drop(src);
        assert!(log.lock().unwrap().contains(&"tick".to_string()));
    }

    #[test]
    fn open_errors_are_returned() {
        let device = DeviceInfo::new("x", DeviceKind::Camera, "Test");
        let health = HealthMeter::new(MonotonicClock::shared());
        let err = spawn::<Probe, _>(&device, health, PreviewSlot::new(), || {
            Err(Error::Backend("camera busy".into()))
        })
        .err()
        .unwrap();
        assert_eq!(err.to_string(), "camera busy");
    }
}
