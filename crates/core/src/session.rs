//! A recording session: many recorders started and stopped together.
//!
//! The lifecycle is:
//!
//! 1. **Create** a fresh folder named after the current time.
//! 2. **Open** every recorder (slow work such as opening a camera happens here).
//! 3. **Read the clock** once: this is the session's time zero.
//! 4. **Start** every recorder *in parallel* so they begin as close together
//!    as possible.
//! 5. ... recording ...
//! 6. **Stop** every recorder in parallel, then write `session.json`.
//!
//! If anything fails during 2–4, everything already running is stopped and
//! the (still empty) folder is deleted, so a failed start leaves no mess.
//! If an [`ActiveSession`] is dropped without calling [`ActiveSession::stop`]
//! (e.g. the program panics), its recorders are still stopped so the media
//! files get finalized.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use chrono::{DateTime, Local};

use crate::backend::{Backend, RecordContext, Recorder, TrackStats};
use crate::clock::SharedClock;
use crate::device::DeviceInfo;
use crate::error::{Error, Result};
use crate::manifest::{FORMAT_VERSION, SessionManifest, TrackEntry};
use crate::naming;

/// One device being recorded to one file.
pub struct Track {
    pub device: DeviceInfo,
    /// File name inside the session folder.
    pub file: String,
    recorder: Box<dyn Recorder>,
}

/// A session that is currently recording. Call [`ActiveSession::stop`] to
/// finish it.
pub struct ActiveSession {
    dir: PathBuf,
    started_wall: DateTime<Local>,
    started_at: Duration,
    clock: SharedClock,
    tracks: Vec<Track>,
    finished: bool,
}

/// What you get back after stopping.
#[derive(Clone, Debug)]
pub struct SessionReport {
    pub dir: PathBuf,
    pub manifest: SessionManifest,
}

impl SessionReport {
    /// Human-readable problems, one per failed track.
    pub fn problems(&self) -> Vec<String> {
        self.manifest
            .tracks
            .iter()
            .filter_map(|t| t.error.as_ref().map(|e| format!("{}: {e}", t.label)))
            .collect()
    }
}

/// Start recording `devices` into a new folder under `root`.
pub fn start(
    backend: &dyn Backend,
    devices: &[DeviceInfo],
    root: &Path,
    clock: SharedClock,
) -> Result<ActiveSession> {
    if devices.is_empty() {
        return Err(Error::NothingSelected);
    }
    let started_wall = Local::now();
    let dir = naming::create_unique_dir(root, &naming::session_dir_name(&started_wall))?;

    match open_and_start(backend, devices, &dir, &clock) {
        Ok((tracks, started_at)) => Ok(ActiveSession {
            dir,
            started_wall,
            started_at,
            clock,
            tracks,
            finished: false,
        }),
        Err(e) => {
            // Nothing useful was recorded; don't leave an empty folder behind.
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

fn open_and_start(
    backend: &dyn Backend,
    devices: &[DeviceInfo],
    dir: &Path,
    clock: &SharedClock,
) -> Result<(Vec<Track>, Duration)> {
    let ctx = RecordContext {
        clock: clock.clone(),
        session_dir: dir.to_path_buf(),
    };

    // 2. Open everything first. On error, `tracks` is dropped, which drops
    //    (and thereby releases) every recorder opened so far.
    let mut tracks = Vec::with_capacity(devices.len());
    for device in devices {
        let file = naming::track_file_name(device);
        let recorder = backend.open(device, &dir.join(&file), &ctx)?;
        tracks.push(Track {
            device: device.clone(),
            file,
            recorder,
        });
    }

    // 3. Time zero.
    let started_at = clock.now();

    // 4. Start in parallel. `thread::scope` lets the threads borrow `tracks`
    //    and guarantees they have all finished when the block ends.
    let results: Vec<Result<()>> = thread::scope(|s| {
        let handles: Vec<_> = tracks
            .iter_mut()
            .map(|t| s.spawn(move || t.recorder.start()))
            .collect();
        handles.into_iter().map(join_result).collect()
    });

    if let Some(first_error) = results.iter().position(|r| r.is_err()) {
        // Stop the ones that did start, then report the first failure.
        let started: Vec<&mut Track> = tracks
            .iter_mut()
            .zip(&results)
            .filter(|(_, r)| r.is_ok())
            .map(|(t, _)| t)
            .collect();
        stop_all(started);
        let mut results = results;
        return Err(results.swap_remove(first_error).unwrap_err());
    }
    Ok((tracks, started_at))
}

/// Unwrap a thread's result, turning a panic inside a recorder into an error.
fn join_result<T>(handle: thread::ScopedJoinHandle<'_, Result<T>>) -> Result<T> {
    handle
        .join()
        .unwrap_or_else(|_| Err(Error::Backend("a recorder crashed".into())))
}

/// Stop recorders in parallel; one failing doesn't prevent the others.
fn stop_all(tracks: Vec<&mut Track>) -> Vec<Result<TrackStats>> {
    thread::scope(|s| {
        let handles: Vec<_> = tracks
            .into_iter()
            .map(|t| s.spawn(move || t.recorder.stop()))
            .collect();
        handles.into_iter().map(join_result).collect()
    })
}

fn millis(d: Duration) -> f64 {
    // Round to microseconds: plenty of precision, tidy JSON.
    (d.as_secs_f64() * 1_000_000.0).round() / 1000.0
}

impl ActiveSession {
    /// The session folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Time since the session started.
    pub fn elapsed(&self) -> Duration {
        self.clock.now().saturating_sub(self.started_at)
    }

    /// The tracks being recorded.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Current audio levels (see [`Recorder::level`]), one per track.
    pub fn levels(&self) -> Vec<(&DeviceInfo, Option<f32>)> {
        self.tracks
            .iter()
            .map(|t| (&t.device, t.recorder.level()))
            .collect()
    }

    /// Stop every recorder, write `session.json`, and report what happened.
    ///
    /// A failing track does not make this return an error: its failure is
    /// recorded in the manifest and the other tracks are kept. An error is
    /// only returned if the manifest itself can't be written.
    pub fn stop(mut self) -> Result<SessionReport> {
        self.finish()
    }

    fn finish(&mut self) -> Result<SessionReport> {
        self.finished = true;
        let results = stop_all(self.tracks.iter_mut().collect());
        let ended_at = self.clock.now();
        let start = self.started_at;
        let offset = |t: Option<Duration>| t.map(|t| millis(t.saturating_sub(start)));

        let tracks = self
            .tracks
            .iter()
            .zip(results)
            .map(|(track, result)| {
                let (stats, error) = match result {
                    Ok(stats) => (stats, None),
                    Err(e) => (TrackStats::default(), Some(e.to_string())),
                };
                let error = error.or_else(|| {
                    stats
                        .first_media_at
                        .is_none()
                        .then(|| "the device never delivered any data".to_string())
                });
                TrackEntry {
                    label: track.device.label(),
                    kind: track.device.kind,
                    device_name: track.device.name.clone(),
                    device_id: track.device.id.clone(),
                    file: track.file.clone(),
                    start_offset_ms: offset(stats.first_media_at),
                    end_offset_ms: offset(stats.last_media_at),
                    note: stats.note,
                    error,
                }
            })
            .collect();

        let manifest = SessionManifest {
            format_version: FORMAT_VERSION,
            app_version: crate::VERSION.to_string(),
            started_at: self.started_wall.fixed_offset(),
            duration_ms: millis(ended_at.saturating_sub(start)),
            tracks,
        };
        manifest.write(&self.dir)?;
        Ok(SessionReport {
            dir: self.dir.clone(),
            manifest,
        })
    }
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::backend::Backend;
    use crate::clock::{ManualClock, MonotonicClock};
    use crate::device::{DeviceKind, assign_indices};
    use crate::fake::FakeBackend;

    fn all_devices(backend: &FakeBackend) -> Vec<DeviceInfo> {
        assign_indices(backend.devices().unwrap())
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn records_every_device_to_its_own_file() {
        let backend = FakeBackend::demo();
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();

        let session = start(&backend, &devices, root.path(), MonotonicClock::shared()).unwrap();
        let report = session.stop().unwrap();

        assert_eq!(
            entries(&report.dir),
            [
                "cam0-built-in-camera.mov",
                "cam1-usb-camera-a.mov",
                "cam2-usb-camera-b.mov",
                "mic0-built-in-microphone.wav",
                "mic1-usb-microphone-a.wav",
                "mic2-usb-microphone-b.wav",
                "screen0-built-in-display.mov",
                "session.json",
            ]
        );
        assert_eq!(report.manifest.tracks.len(), 7);
        assert!(report.problems().is_empty());
        assert_eq!(SessionManifest::read(&report.dir).unwrap(), report.manifest);
    }

    #[test]
    fn opens_everything_before_starting_anything() {
        let backend = FakeBackend::demo();
        let log = backend.log();
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();
        start(&backend, &devices[..3], root.path(), MonotonicClock::shared())
            .unwrap()
            .stop()
            .unwrap();
        let events = log.events();
        let last_open = events.iter().rposition(|e| e.starts_with("open")).unwrap();
        let first_start = events.iter().position(|e| e.starts_with("start")).unwrap();
        assert!(last_open < first_start, "{events:?}");
        assert_eq!(events.iter().filter(|e| e.starts_with("stop")).count(), 3);
    }

    #[test]
    fn manifest_records_offsets_from_the_shared_clock() {
        let clock = Arc::new(ManualClock::new());
        clock.set(Duration::from_secs(100));
        let backend = FakeBackend::demo().with_start_latency(Duration::from_millis(40));
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();

        let session = start(&backend, &devices[..2], root.path(), clock.clone()).unwrap();
        clock.advance(Duration::from_millis(2500));
        assert_eq!(session.elapsed(), Duration::from_millis(2500));
        let report = session.stop().unwrap();

        assert_eq!(report.manifest.duration_ms, 2500.0);
        for t in &report.manifest.tracks {
            assert_eq!(t.start_offset_ms, Some(40.0), "{}", t.label);
            assert_eq!(t.end_offset_ms, Some(2500.0));
        }
        assert_eq!(report.manifest.start_spread_ms(), Some(0.0));
        assert_eq!(report.manifest.app_version, crate::VERSION);
    }

    #[test]
    fn failed_open_cleans_up_and_names_the_device() {
        let backend = FakeBackend::demo().failing_open("fake-mic-1");
        let log = backend.log();
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();

        let err = start(&backend, &devices, root.path(), MonotonicClock::shared())
            .err()
            .unwrap();
        assert!(err.to_string().contains("mic1"), "{err}");
        assert!(entries(root.path()).is_empty(), "session folder removed");
        assert!(
            !log.events().iter().any(|e| e.starts_with("start")),
            "nothing was started"
        );
    }

    #[test]
    fn failed_start_stops_the_others_and_cleans_up() {
        let backend = FakeBackend::demo().failing_start("fake-cam-1");
        let log = backend.log();
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();

        let err = start(&backend, &devices[..3], root.path(), MonotonicClock::shared())
            .err()
            .unwrap();
        assert!(err.to_string().contains("cam1"), "{err}");
        assert!(entries(root.path()).is_empty());

        let events = log.events();
        assert!(events.contains(&"stop fake-cam-0".to_string()));
        assert!(events.contains(&"stop fake-cam-2".to_string()));
        assert!(
            !events.contains(&"stop fake-cam-1".to_string()),
            "the failed one was never running"
        );
    }

    #[test]
    fn failed_stop_is_reported_but_keeps_other_tracks() {
        let backend = FakeBackend::demo().failing_stop("fake-mic-0");
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();

        let report = start(&backend, &devices, root.path(), MonotonicClock::shared())
            .unwrap()
            .stop()
            .unwrap();
        let problems = report.problems();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("mic0:"), "{problems:?}");
        assert_eq!(report.manifest.ok_tracks().count(), devices.len() - 1);
    }

    #[test]
    fn dropping_a_session_still_finalizes_it() {
        let backend = FakeBackend::demo();
        let log = backend.log();
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();

        let dir = {
            let session = start(&backend, &devices[..2], root.path(), MonotonicClock::shared()).unwrap();
            session.dir().to_path_buf()
            // `session` is dropped here without stop()
        };
        assert_eq!(log.events().iter().filter(|e| e.starts_with("stop")).count(), 2);
        assert!(dir.join("session.json").exists());
    }

    #[test]
    fn reports_levels_for_microphones_only() {
        let backend = FakeBackend::demo();
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();
        let session = start(&backend, &devices, root.path(), MonotonicClock::shared()).unwrap();
        for (device, level) in session.levels() {
            assert_eq!(
                level.is_some(),
                device.kind == DeviceKind::Microphone,
                "{}",
                device.label()
            );
        }
        session.stop().unwrap();
    }

    #[test]
    fn two_sessions_in_the_same_second_get_separate_folders() {
        let backend = FakeBackend::demo();
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();
        let a = start(&backend, &devices[..1], root.path(), MonotonicClock::shared()).unwrap();
        let b = start(&backend, &devices[1..2], root.path(), MonotonicClock::shared()).unwrap();
        assert_ne!(a.dir(), b.dir());
        a.stop().unwrap();
        b.stop().unwrap();
    }

    #[test]
    fn empty_device_list_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let err = start(&FakeBackend::demo(), &[], root.path(), MonotonicClock::shared())
            .err()
            .unwrap();
        assert!(matches!(err, Error::NothingSelected));
    }

    #[test]
    fn millis_rounds_to_microseconds() {
        assert_eq!(millis(Duration::from_nanos(1_234_567)), 1.235);
        assert_eq!(millis(Duration::from_secs(2)), 2000.0);
    }
}
