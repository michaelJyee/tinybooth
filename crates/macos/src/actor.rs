//! The "actor" pattern: one thread owns the Apple objects for one recorder.
//!
//! ```text
//!   session thread                     actor thread (owns AVCaptureSession…)
//!   ──────────────                     ───────────────────────────────────
//!   open()  ── spawn ───────────────►  make()  (create camera/screen objects)
//!           ◄── Ok / Err ────────────
//!   start() ── Cmd::Start ──────────►  capture.start()
//!           ◄── Ok / Err ────────────
//!   stop()  ── Cmd::Stop ───────────►  capture.stop()   (waits for the file)
//!           ◄── TrackStats ──────────
//!   drop    ── channel closed ──────►  stop if needed, release, exit
//! ```

use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;

use objc2::rc::autoreleasepool;
use tinybooth_core::{DeviceInfo, Error, Recorder, Result, TrackStats};

/// What runs on the actor thread. Doesn't need to be `Send`: it is created on
/// that thread and never leaves it.
pub trait Capture {
    fn start(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<TrackStats>;
}

enum Cmd {
    Start(Sender<Result<()>>),
    Stop(Sender<Result<TrackStats>>),
}

/// A [`Recorder`] that forwards to a [`Capture`] living on its own thread.
pub struct ActorRecorder {
    device: DeviceInfo,
    tx: Option<Sender<Cmd>>,
    handle: Option<JoinHandle<()>>,
    running: bool,
}

/// Spawn the actor thread and build the capture there with `make`.
pub fn spawn<C, F>(device: &DeviceInfo, make: F) -> Result<ActorRecorder>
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
            let mut running = false;
            for cmd in rx {
                autoreleasepool(|_| match cmd {
                    Cmd::Start(reply) => {
                        let r = capture.start();
                        running = r.is_ok();
                        let _ = reply.send(r);
                    }
                    Cmd::Stop(reply) => {
                        running = false;
                        let _ = reply.send(capture.stop());
                    }
                });
            }
            // The recorder was dropped while still running: finish the file.
            if running {
                autoreleasepool(|_| {
                    let _ = capture.stop();
                });
            }
        })
        .map_err(|e| Error::device(device, format!("cannot start thread: {e}")))?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(ActorRecorder {
            device: device.clone(),
            tx: Some(tx),
            handle: Some(handle),
            running: false,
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

impl ActorRecorder {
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

impl Recorder for ActorRecorder {
    fn start(&mut self) -> Result<()> {
        self.ask(Cmd::Start)?;
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<TrackStats> {
        if !self.running {
            return Ok(TrackStats::default());
        }
        self.running = false;
        self.ask(Cmd::Stop)
    }
}

impl Drop for ActorRecorder {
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
    use std::sync::{Arc, Mutex};
    use tinybooth_core::DeviceKind;

    struct Probe(Arc<Mutex<Vec<&'static str>>>, std::thread::ThreadId);

    impl Capture for Probe {
        fn start(&mut self) -> Result<()> {
            assert_eq!(std::thread::current().id(), self.1, "always on the actor thread");
            self.0.lock().unwrap().push("start");
            Ok(())
        }
        fn stop(&mut self) -> Result<TrackStats> {
            self.0.lock().unwrap().push("stop");
            Ok(TrackStats::default())
        }
    }

    fn device() -> DeviceInfo {
        DeviceInfo::new("x", DeviceKind::Camera, "Test")
    }

    #[test]
    fn forwards_commands_to_the_owning_thread() {
        let log = Arc::new(Mutex::new(vec![]));
        let l = log.clone();
        let mut rec = spawn(&device(), move || Ok(Probe(l, std::thread::current().id()))).unwrap();
        rec.start().unwrap();
        rec.stop().unwrap();
        rec.stop().unwrap(); // second stop is a no-op
        drop(rec);
        assert_eq!(*log.lock().unwrap(), ["start", "stop"]);
    }

    #[test]
    fn dropping_while_running_still_stops() {
        let log = Arc::new(Mutex::new(vec![]));
        let l = log.clone();
        let mut rec = spawn(&device(), move || Ok(Probe(l, std::thread::current().id()))).unwrap();
        rec.start().unwrap();
        drop(rec);
        assert_eq!(*log.lock().unwrap(), ["start", "stop"]);
    }

    #[test]
    fn open_errors_are_returned() {
        let err = spawn::<Probe, _>(&device(), || Err(Error::Backend("camera busy".into())))
            .err()
            .unwrap();
        assert_eq!(err.to_string(), "camera busy");
    }
}
