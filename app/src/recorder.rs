//! [`Recorder`]: starting and stopping, for the window, the phone, and the menu
//! bar with its shortcut.
//!
//! Several places can press the button, perhaps at the same moment, so starting
//! and stopping happen in two steps:
//!
//! 1. *Claim* it ([`Recorder::claim_start`], [`Recorder::claim_stop`]). This
//!    is instant, and only one caller can win.
//! 2. [`Claim::run`] it, which can take many seconds (opening cameras,
//!    finishing files).
//!
//! In between, everyone can see what's going on ([`Recorder::now`]).

use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use tinybooth_core::{Profile, ProfileStore, Studio};

use crate::commands::{self, CmdResult, ReportView};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Starting,
    Recording,
    Finishing,
}

/// How the last take ended.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Outcome {
    /// False if it couldn't even start, so nothing was recorded.
    pub started: bool,
    pub duration_ms: f64,
    pub files: usize,
    /// Tracks that couldn't be saved.
    pub failed: usize,
    /// Some data went missing in a saved file.
    pub lossy: bool,
    /// Set if the take couldn't start, or couldn't be finished.
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Now {
    pub phase: Phase,
    /// Goes up with every take, so that a late "stop" can't end the next one.
    pub take: u64,
    pub last: Option<Outcome>,
}

/// What was done outside the window (on a phone, in the menu bar, with the
/// shortcut), for the window to follow.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RemoteEvent {
    Starting,
    Recording,
    Finishing,
    Saved { report: ReportView },
    Failed { error: String },
}

pub type Notify = Arc<dyn Fn(RemoteEvent) + Send + Sync>;

pub struct Recorder {
    studio: Arc<Studio>,
    profiles: Arc<Mutex<ProfileStore>>,
    now: Mutex<Now>,
    /// The profile as last read, for when the store is busy.
    profile: Mutex<Option<Profile>>,
}

impl Recorder {
    pub fn new(studio: Arc<Studio>, profiles: Arc<Mutex<ProfileStore>>) -> Self {
        Recorder {
            studio,
            profiles,
            now: Mutex::new(Now {
                phase: Phase::Idle,
                take: 0,
                last: None,
            }),
            profile: Mutex::new(None),
        }
    }

    pub fn studio(&self) -> &Studio {
        &self.studio
    }

    pub fn now(&self) -> Now {
        self.lock().clone()
    }

    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The profile in use. Never waits: while the store is busy (it is during
    /// a start), this is the profile as it was just before.
    pub fn profile(&self) -> Option<Profile> {
        let mut known = self.profile.lock().unwrap_or_else(|p| p.into_inner());
        if let Ok(store) = self.profiles.try_lock() {
            if let Ok(profile) = store.active() {
                *known = Some(profile);
            }
        }
        known.clone()
    }

    /// Claim the start of a take. `take` is the take the caller last saw; if
    /// there has been another since, the request is out of date.
    pub fn claim_start(self: &Arc<Self>, take: Option<u64>) -> CmdResult<Claim<Start>> {
        self.claim(Phase::Idle, Phase::Starting, take, Start)
    }

    /// Claim the end of the running take. `take` as in [`Self::claim_start`].
    pub fn claim_stop(self: &Arc<Self>, take: Option<u64>) -> CmdResult<Claim<Stop>> {
        self.claim(Phase::Recording, Phase::Finishing, take, Stop)
    }

    /// Start in the background, for anyone but the window: `notify` hears how
    /// it goes. Returns right away; an error means the claim was lost.
    pub fn start_and_tell(self: &Arc<Self>, take: Option<u64>, notify: &Notify) -> CmdResult<()> {
        let claim = self.claim_start(take)?;
        let notify = notify.clone();
        notify(RemoteEvent::Starting);
        tauri::async_runtime::spawn_blocking(move || {
            notify(match claim.run() {
                Ok(_) => RemoteEvent::Recording,
                Err(error) => RemoteEvent::Failed { error },
            });
        });
        Ok(())
    }

    /// Stop in the background, as in [`Self::start_and_tell`].
    pub fn stop_and_tell(self: &Arc<Self>, take: Option<u64>, notify: &Notify) -> CmdResult<()> {
        let claim = self.claim_stop(take)?;
        let notify = notify.clone();
        notify(RemoteEvent::Finishing);
        tauri::async_runtime::spawn_blocking(move || {
            notify(match claim.run() {
                Ok(report) => RemoteEvent::Saved { report },
                Err(error) => RemoteEvent::Failed { error },
            });
        });
        Ok(())
    }

    fn claim<K>(self: &Arc<Self>, from: Phase, to: Phase, take: Option<u64>, kind: K) -> CmdResult<Claim<K>> {
        let mut now = self.lock();
        if now.phase != from {
            return Err(match now.phase {
                Phase::Idle => "not recording",
                Phase::Starting => "a recording is already starting",
                Phase::Recording => "already recording",
                Phase::Finishing => "still finishing the last recording",
            }
            .into());
        }
        if take.is_some_and(|t| t != now.take) {
            return Err("that was for an earlier recording".into());
        }
        now.phase = to;
        if to == Phase::Starting {
            now.take += 1;
            now.last = None;
        }
        Ok(Claim {
            recorder: self.clone(),
            _kind: kind,
        })
    }
}

pub struct Start;
pub struct Stop;

/// The right to start or stop. However it ends (even in a panic), dropping it
/// sets the phase to what's really going on.
pub struct Claim<K> {
    recorder: Arc<Recorder>,
    _kind: K,
}

impl<K> Drop for Claim<K> {
    fn drop(&mut self) {
        let recording = self.recorder.studio.is_recording();
        self.recorder.lock().phase = if recording { Phase::Recording } else { Phase::Idle };
    }
}

impl Claim<Start> {
    /// Start recording the current profile. Returns the take's folder.
    pub fn run(self) -> CmdResult<String> {
        let r = &self.recorder;
        r.profile(); // remember it: the store is locked from here on
        let store = r.profiles.lock().unwrap_or_else(|p| p.into_inner());
        let result = commands::start_recording(&r.studio, &store);
        if let Err(error) = &result {
            r.lock().last = Some(Outcome {
                error: Some(error.clone()),
                ..Outcome::default()
            });
        }
        result
    }
}

impl Claim<Stop> {
    /// Stop, and finish the files.
    pub fn run(self) -> CmdResult<ReportView> {
        let r = &self.recorder;
        let result = commands::stop_recording(&r.studio);
        r.lock().last = Some(match &result {
            Ok(report) => {
                let failed = report.tracks.iter().filter(|t| t.entry.error.is_some()).count();
                Outcome {
                    started: true,
                    duration_ms: report.duration_ms,
                    files: report.tracks.len() - failed,
                    failed,
                    lossy: report
                        .tracks
                        .iter()
                        .any(|t| t.entry.error.is_none() && t.entry.dropouts > 0),
                    error: None,
                }
            }
            Err(error) => Outcome {
                started: true,
                error: Some(error.clone()),
                ..Outcome::default()
            },
        });
        result
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tinybooth_core::SessionManifest;
    use tinybooth_core::fake::FakeBackend;

    /// A recorder of pretend devices, with `inputs` switched on in its profile.
    pub(crate) fn recorder(inputs: &[&str]) -> (tempfile::TempDir, Arc<Recorder>) {
        recorder_with(FakeBackend::demo(), inputs)
    }

    pub(crate) fn recorder_with(backend: FakeBackend, inputs: &[&str]) -> (tempfile::TempDir, Arc<Recorder>) {
        let dir = tempfile::tempdir().unwrap();
        let studio = Studio::new(Box::new(backend));
        let store = ProfileStore::new(dir.path().join("profiles"));
        let out = dir.path().join("out");
        commands::set_folder(&studio, &store, out.to_str().unwrap()).unwrap();
        for id in inputs {
            commands::set_input(&studio, &store, id, Some(true), None).unwrap();
        }
        let recorder = Recorder::new(Arc::new(studio), Arc::new(Mutex::new(store)));
        (dir, Arc::new(recorder))
    }

    impl Recorder {
        pub(crate) fn studio_handle(&self) -> Arc<Studio> {
            self.studio.clone()
        }
    }

    #[test]
    fn one_take_from_start_to_finish() {
        let (_dir, r) = recorder(&["fake-cam-0", "fake-mic-0"]);
        let claim = r.claim_start(Some(0)).unwrap();
        assert_eq!(r.now().phase, Phase::Starting);
        claim.run().unwrap();
        assert_eq!((r.now().phase, r.now().take), (Phase::Recording, 1));
        let claim = r.claim_stop(Some(1)).unwrap();
        assert_eq!(r.now().phase, Phase::Finishing);
        claim.run().unwrap();
        assert_eq!(r.now().phase, Phase::Idle);
        let last = r.now().last.unwrap();
        assert_eq!((last.files, last.failed, last.error), (2, 0, None));
    }

    #[test]
    fn only_one_caller_wins() {
        let (_dir, r) = recorder(&["fake-mic-0"]);
        let claim = r.claim_start(None).unwrap();
        assert!(r.claim_start(None).is_err());
        assert!(r.claim_stop(None).is_err());
        claim.run().unwrap();
        assert!(r.claim_start(None).is_err());
        let claim = r.claim_stop(None).unwrap();
        assert!(r.claim_stop(None).is_err());
        claim.run().unwrap();
    }

    #[test]
    fn a_late_request_does_nothing() {
        let (_dir, r) = recorder(&["fake-mic-0"]);
        for _ in 0..2 {
            r.claim_start(None).unwrap().run().unwrap();
            if r.now().take == 1 {
                r.claim_stop(None).unwrap().run().unwrap();
            }
        }
        assert!(r.claim_stop(Some(1)).is_err());
        assert_eq!(r.now().phase, Phase::Recording);
        r.claim_stop(Some(2)).unwrap().run().unwrap();
        assert!(r.claim_start(Some(1)).is_err());
    }

    #[test]
    fn a_failed_start_says_why_and_can_be_tried_again() {
        let (_dir, r) = recorder(&[]);
        assert!(r.claim_start(None).unwrap().run().is_err());
        assert_eq!(r.now().phase, Phase::Idle);
        let last = r.now().last.unwrap();
        assert!(last.error.is_some() && !last.started);
        assert!(r.claim_start(None).is_ok());
    }

    #[test]
    fn an_abandoned_claim_lets_go() {
        let (_dir, r) = recorder(&["fake-mic-0"]);
        drop(r.claim_start(None).unwrap());
        assert_eq!(r.now().phase, Phase::Idle);
    }
    /// Every take saved so far. Each must be complete: a readable session.json,
    /// and a file for every track that didn't fail.
    fn saved_takes(dir: &tempfile::TempDir) -> Vec<SessionManifest> {
        std::fs::read_dir(dir.path().join("out"))
            .unwrap()
            .map(|entry| {
                let folder = entry.unwrap().path();
                let manifest = SessionManifest::read(&folder).unwrap();
                for track in manifest.ok_tracks() {
                    let text = std::fs::read_to_string(folder.join(&track.file)).unwrap();
                    assert!(text.ends_with("stopped\n"), "{} wasn't finished", track.file);
                }
                manifest
            })
            .collect()
    }

    #[test]
    fn a_hundred_takes_in_a_row() {
        let backend = FakeBackend::demo();
        let log = backend.log();
        let (dir, r) = recorder_with(backend, &["fake-cam-0", "fake-cam-1", "fake-mic-0"]);
        for take in 1..=100 {
            r.claim_start(Some(take - 1)).unwrap().run().unwrap();
            r.claim_stop(Some(take)).unwrap().run().unwrap();
        }
        let takes = saved_takes(&dir);
        assert_eq!(takes.len(), 100, "each take has its own folder");
        assert!(takes.iter().all(|t| t.ok_tracks().count() == 3));
        assert_eq!(log.count("awake"), log.count("may sleep"));
        assert!(log.count("open") <= 3, "devices stay open between takes");
    }

    /// The window and phones all press at the same moment.
    #[test]
    fn of_many_presses_at_once_exactly_one_counts() {
        let (dir, r) = recorder(&["fake-mic-0"]);
        let all_press = |press: &(dyn Fn() -> bool + Sync)| {
            let together = Barrier::new(4);
            std::thread::scope(|s| {
                let presses: Vec<_> = (0..4)
                    .map(|_| {
                        s.spawn(|| {
                            together.wait();
                            press()
                        })
                    })
                    .collect();
                presses
                    .into_iter()
                    .map(|p| p.join().unwrap())
                    .filter(|won| *won)
                    .count()
            })
        };
        for take in 0..50 {
            let start = || r.claim_start(Some(take)).is_ok_and(|c| c.run().is_ok());
            assert_eq!(all_press(&start), 1);
            assert_eq!(r.now().phase, Phase::Recording);
            let stop = || r.claim_stop(Some(take + 1)).is_ok_and(|c| c.run().is_ok());
            assert_eq!(all_press(&stop), 1);
            assert_eq!(r.now().phase, Phase::Idle);
        }
        assert_eq!(saved_takes(&dir).len(), 50);
    }

    /// Start and stop pressed over and over, in no particular order.
    #[test]
    fn frantic_presses_never_lose_a_take() {
        let (dir, r) = recorder(&["fake-cam-0", "fake-mic-0"]);
        let (started, stopped) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    for _ in 0..200 {
                        if let Ok(claim) = r.claim_start(None) {
                            claim.run().unwrap();
                            started.fetch_add(1, Ordering::Relaxed);
                        }
                        std::thread::yield_now();
                    }
                });
                s.spawn(|| {
                    for _ in 0..200 {
                        if let Ok(claim) = r.claim_stop(None) {
                            claim.run().unwrap();
                            stopped.fetch_add(1, Ordering::Relaxed);
                        }
                        std::thread::yield_now();
                    }
                });
            }
        });
        if let Ok(claim) = r.claim_stop(None) {
            claim.run().unwrap();
            stopped.fetch_add(1, Ordering::Relaxed);
        }
        let started = started.into_inner();
        assert!(started > 0);
        assert_eq!(started, stopped.into_inner());
        assert_eq!(saved_takes(&dir).len(), started);
        assert_eq!(r.now().take, started as u64);
    }

    #[test]
    fn one_file_that_cant_be_saved_leaves_the_others_and_the_next_take() {
        let backend = FakeBackend::demo().failing_stop("fake-cam-0");
        let (dir, r) = recorder_with(backend, &["fake-cam-0", "fake-cam-1", "fake-mic-0"]);
        for _ in 0..2 {
            r.claim_start(None).unwrap().run().unwrap();
            r.claim_stop(None).unwrap().run().unwrap();
            let last = r.now().last.unwrap();
            assert_eq!((last.files, last.failed, last.error), (2, 1, None));
        }
        let takes = saved_takes(&dir);
        assert_eq!(takes.len(), 2);
        assert!(takes.iter().all(|t| t.ok_tracks().count() == 2));
    }

    #[test]
    fn records_again_once_the_folder_is_usable() {
        let (dir, r) = recorder(&["fake-mic-0"]);
        let out = dir.path().join("out");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::write(&out, "a file where the folder should be").unwrap();
        assert!(r.claim_start(None).unwrap().run().is_err());
        assert_eq!(r.now().phase, Phase::Idle);
        assert!(!r.now().last.unwrap().started);

        std::fs::remove_file(&out).unwrap();
        r.claim_start(None).unwrap().run().unwrap();
        r.claim_stop(None).unwrap().run().unwrap();
        assert_eq!(saved_takes(&dir).len(), 1);
    }
}
