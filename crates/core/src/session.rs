//! A recording session: many sources recorded together, each to its own file.
//!
//! The lifecycle is:
//!
//! 1. **Open** every device ([`open_all`]). The app does this as soon as you
//!    switch a device on, so its preview and health are live; the CLI does it
//!    right before recording. Opening is the slow part (cameras take ~1 s).
//! 2. **Begin** ([`begin`]): create a fresh folder named after the current
//!    time, read the clock once (time zero), and start every source writing
//!    its file *in parallel* so they begin as close together as possible.
//! 3. ... recording ...
//! 4. **Finish** ([`ActiveSession::finish`]): stop every source in parallel,
//!    then write `session.json`. The devices stay open, so the app can hand
//!    them back for previews ([`ActiveSession::into_sources`]).
//!
//! If anything fails while beginning, everything already writing is stopped
//! and the (still empty) folder is deleted, so a failed start leaves no mess.
//! If an [`ActiveSession`] is dropped without finishing (e.g. the program
//! panics), its sources are still stopped so the media files get finalized.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use chrono::{DateTime, Local};

use crate::backend::{Backend, RecordContext, Source, TrackStats};
use crate::clock::SharedClock;
use crate::device::DeviceInfo;
use crate::error::{Error, Result};
use crate::manifest::{FORMAT_VERSION, SessionManifest, TrackEntry};
use crate::naming;

/// An open device, ready to record.
pub type Opened = (DeviceInfo, Box<dyn Source>);

/// One device being recorded to one file.
pub struct Track {
    pub device: DeviceInfo,
    /// File name inside the session folder.
    pub file: String,
    source: Box<dyn Source>,
    /// Dropouts and lost time before this recording began.
    losses_at_start: (u64, f64),
}

impl Track {
    /// The open device behind this track (for levels, health, previews).
    pub fn source(&self) -> &dyn Source {
        self.source.as_ref()
    }
}

/// A session that is currently recording. Call [`ActiveSession::stop`] or
/// [`ActiveSession::finish`] to end it.
pub struct ActiveSession {
    dir: PathBuf,
    started_wall: DateTime<Local>,
    started_at: Duration,
    clock: SharedClock,
    tracks: Vec<Track>,
    finished: bool,
    profile: Option<String>,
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

/// Open several devices. If one fails, the ones already opened are closed
/// again and the error is returned.
pub fn open_all(backend: &dyn Backend, devices: &[DeviceInfo], ctx: &RecordContext) -> Result<Vec<Opened>> {
    let results = open_each(backend, devices, ctx);
    let mut opened = Vec::with_capacity(results.len());
    for result in results {
        // Returning early drops `opened`, which closes those devices.
        opened.push(result?);
    }
    Ok(opened)
}

/// Open several devices in parallel, returning each result separately.
pub fn open_each(backend: &dyn Backend, devices: &[DeviceInfo], ctx: &RecordContext) -> Vec<Result<Opened>> {
    thread::scope(|s| {
        let handles: Vec<_> = devices
            .iter()
            .map(|d| s.spawn(move || backend.open(d, ctx).map(|source| (d.clone(), source))))
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err(Error::Backend("opening a device crashed".into())))
            })
            .collect()
    })
}

/// Open `devices` and record them into a new folder under `root`.
/// (The CLI's path: no previews, devices open only while recording.)
pub fn start(
    backend: &dyn Backend,
    devices: &[DeviceInfo],
    root: &Path,
    clock: SharedClock,
) -> Result<ActiveSession> {
    if devices.is_empty() {
        return Err(Error::NothingSelected);
    }
    let sources = open_all(backend, devices, &RecordContext::new(clock.clone()))?;
    begin(sources, root, clock).map_err(|(e, _sources)| e)
}

/// Start recording already-open sources into a new folder under `root`.
///
/// On failure the sources are handed back (still open) with the error.
pub fn begin(
    sources: Vec<Opened>,
    root: &Path,
    clock: SharedClock,
) -> std::result::Result<ActiveSession, (Error, Vec<Opened>)> {
    if sources.is_empty() {
        return Err((Error::NothingSelected, sources));
    }
    let started_wall = Local::now();
    let dir = match naming::create_unique_dir(root, &naming::session_dir_name(&started_wall)) {
        Ok(dir) => dir,
        Err(e) => return Err((e, sources)),
    };

    let mut tracks: Vec<Track> = sources
        .into_iter()
        .map(|(device, source)| {
            let health = source.health();
            Track {
                file: naming::track_file_name(&device),
                device,
                source,
                losses_at_start: (health.dropouts, health.lost_ms),
            }
        })
        .collect();

    // Time zero.
    let started_at = clock.now();

    // Start in parallel. `thread::scope` lets the threads borrow `tracks` and
    // guarantees they have all finished when the block ends.
    let results: Vec<Result<()>> = thread::scope(|s| {
        let handles: Vec<_> = tracks
            .iter_mut()
            .map(|t| {
                let path = dir.join(&t.file);
                s.spawn(move || t.source.start_recording(&path))
            })
            .collect();
        handles.into_iter().map(join_result).collect()
    });

    if let Some(first_error) = results.iter().position(|r| r.is_err()) {
        // Stop the ones that did start, tidy up, and hand the sources back.
        let started: Vec<&mut Track> = tracks
            .iter_mut()
            .zip(&results)
            .filter(|(_, r)| r.is_ok())
            .map(|(t, _)| t)
            .collect();
        stop_all(started);
        let _ = std::fs::remove_dir_all(&dir);
        let mut results = results;
        let error = results.swap_remove(first_error).unwrap_err();
        return Err((error, tracks.into_iter().map(|t| (t.device, t.source)).collect()));
    }

    Ok(ActiveSession {
        dir,
        started_wall,
        started_at,
        clock,
        tracks,
        finished: false,
        profile: None,
    })
}

/// Unwrap a thread's result, turning a panic inside a source into an error.
fn join_result<T>(handle: thread::ScopedJoinHandle<'_, Result<T>>) -> Result<T> {
    handle
        .join()
        .unwrap_or_else(|_| Err(Error::Backend("a recorder crashed".into())))
}

/// Stop sources in parallel; one failing doesn't prevent the others.
fn stop_all(tracks: Vec<&mut Track>) -> Vec<Result<TrackStats>> {
    thread::scope(|s| {
        let handles: Vec<_> = tracks
            .into_iter()
            .map(|t| s.spawn(move || t.source.stop_recording()))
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

    /// Record which profile this session uses (written to `session.json`).
    pub fn set_profile(&mut self, profile: Option<String>) {
        self.profile = profile;
    }

    /// The tracks being recorded.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Current audio levels (see [`Source::level`]), one per track.
    pub fn levels(&self) -> Vec<(&DeviceInfo, Option<f32>)> {
        self.tracks
            .iter()
            .map(|t| (&t.device, t.source.level()))
            .collect()
    }

    /// Stop every track, write `session.json`, and close the devices.
    pub fn stop(mut self) -> Result<SessionReport> {
        self.finish()
    }

    /// Stop every track and write `session.json`. The devices stay open;
    /// take them back with [`ActiveSession::into_sources`].
    ///
    /// A failing track does not make this return an error: its failure is
    /// recorded in the manifest and the other tracks are kept. An error is
    /// only returned if the manifest itself can't be written.
    pub fn finish(&mut self) -> Result<SessionReport> {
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
                let health = track.source.health();
                let (drops_before, lost_before) = track.losses_at_start;
                TrackEntry {
                    label: track.device.label(),
                    name: track.device.nickname.clone(),
                    kind: track.device.kind,
                    device_name: track.device.name.clone(),
                    device_id: track.device.id.clone(),
                    file: track.file.clone(),
                    start_offset_ms: offset(stats.first_media_at),
                    end_offset_ms: offset(stats.last_media_at),
                    dropouts: health.dropouts.saturating_sub(drops_before),
                    lost_ms: ((health.lost_ms - lost_before).max(0.0) * 1000.0).round() / 1000.0,
                    note: stats.note,
                    error,
                }
            })
            .collect();

        let manifest = SessionManifest {
            format_version: FORMAT_VERSION,
            app_version: crate::VERSION.to_string(),
            profile: self.profile.clone(),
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

    /// Finish (if not already) and hand back the still-open devices.
    pub fn into_sources(mut self) -> Vec<Opened> {
        if !self.finished {
            let _ = self.finish();
        }
        std::mem::take(&mut self.tracks)
            .into_iter()
            .map(|t| (t.device, t.source))
            .collect()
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
    fn opens_everything_before_recording_anything_and_closes_after() {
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
        assert_eq!(log.count("stop"), 3);
        assert_eq!(log.count("close"), 3, "stop() closes the devices");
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
        assert!(entries(root.path()).is_empty(), "no session folder created");
        assert_eq!(log.count("start"), 0, "nothing was recorded");
        assert_eq!(
            log.count("close"),
            log.count("open") - 1,
            "every opened device closed again"
        );
    }

    #[test]
    fn failed_start_stops_the_others_and_hands_sources_back() {
        let backend = FakeBackend::demo().failing_start("fake-cam-1");
        let log = backend.log();
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();
        let ctx = RecordContext::new(MonotonicClock::shared());
        let sources = open_all(&backend, &devices[..3], &ctx).unwrap();

        let (err, sources) = begin(sources, root.path(), MonotonicClock::shared())
            .err()
            .unwrap();
        assert!(err.to_string().contains("cam1"), "{err}");
        assert!(entries(root.path()).is_empty());
        assert_eq!(sources.len(), 3, "all sources returned, still open");
        assert_eq!(log.count("close"), 0);

        let events = log.events();
        assert!(events.contains(&"stop fake-cam-0".to_string()));
        assert!(events.contains(&"stop fake-cam-2".to_string()));
        assert!(
            !events.contains(&"stop fake-cam-1".to_string()),
            "the failed one never ran"
        );
    }

    #[test]
    fn sources_survive_a_recording_and_can_record_again() {
        let backend = FakeBackend::demo();
        let log = backend.log();
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();
        let ctx = RecordContext::new(MonotonicClock::shared());
        let sources = open_all(&backend, &devices[..2], &ctx).unwrap();

        let mut first = begin(sources, root.path(), MonotonicClock::shared())
            .ok()
            .unwrap();
        first.finish().unwrap();
        let sources = first.into_sources();
        assert_eq!(log.count("close"), 0, "still open after the first take");

        let second = begin(sources, root.path(), MonotonicClock::shared())
            .ok()
            .unwrap();
        second.stop().unwrap();
        assert_eq!(log.count("open"), 2, "never reopened");
        assert_eq!(log.count("start"), 4);
        assert_eq!(
            std::fs::read_dir(root.path()).unwrap().count(),
            2,
            "two session folders"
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
    fn input_names_and_profile_go_into_files_and_manifest() {
        let backend = FakeBackend::demo();
        let devices = all_devices(&backend);
        let named = vec![
            devices[0].clone().with_nickname(Some("Host")),
            devices[3].clone().with_nickname(Some("Host")),
            devices[4].clone(),
        ];
        let root = tempfile::tempdir().unwrap();
        let mut session = start(&backend, &named, root.path(), MonotonicClock::shared()).unwrap();
        session.set_profile(Some("Podcast".into()));
        let report = session.stop().unwrap();
        assert_eq!(
            entries(&report.dir),
            [
                "cam0-host.mov",
                "mic0-host.wav",
                "mic1-usb-microphone-a.wav",
                "session.json"
            ]
        );
        let m = SessionManifest::read(&report.dir).unwrap();
        assert_eq!(m.profile.as_deref(), Some("Podcast"));
        assert_eq!(m.tracks[0].name.as_deref(), Some("Host"));
        assert_eq!(
            m.tracks[0].device_name, "Built-in Camera",
            "real device name kept too"
        );
        assert_eq!(m.tracks[2].name, None);
    }

    #[test]
    fn counts_dropouts_that_happened_during_the_recording() {
        let backend = FakeBackend::demo().dropping_while_recording("fake-cam-2", 4);
        let devices = all_devices(&backend);
        let root = tempfile::tempdir().unwrap();
        let report = start(&backend, &devices[..3], root.path(), MonotonicClock::shared())
            .unwrap()
            .stop()
            .unwrap();
        let by_label = |l: &str| {
            report
                .manifest
                .tracks
                .iter()
                .find(|t| t.label == l)
                .unwrap()
                .clone()
        };
        assert_eq!(by_label("cam2").dropouts, 4);
        assert_eq!(by_label("cam2").lost_ms, 132.0);
        assert_eq!(by_label("cam0").dropouts, 0);
        assert!(
            report.problems().is_empty(),
            "dropouts are warnings, not failures"
        );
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
        assert_eq!(log.count("stop"), 2);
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
        let (err, _) = begin(vec![], root.path(), MonotonicClock::shared())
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
