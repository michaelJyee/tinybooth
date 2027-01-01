//! [`Studio`]: the recording desk shared by the CLI and the desktop app.
//!
//! It owns a [`Backend`], the devices that are currently switched on
//! ("armed"), and at most one running session, all behind a `Mutex` so it
//! can be called from any thread.
//!
//! * The app calls [`Studio::select`] whenever you switch a device on or off.
//!   Switched-on devices are opened right away, so their preview, level meter
//!   and health light are live. Switched-off devices are closed.
//! * [`Studio::start`] records the switched-on devices (opening any that
//!   aren't open yet, e.g. from the CLI). They are not reopened, so there is
//!   no gap or flicker when recording begins.
//! * [`Studio::stop`] finishes the files; the devices stay open for the next
//!   take.
//!
//! It also keeps an eye on how much recording time still fits on the disk
//! (see [`crate::disk`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use serde::Serialize;

use crate::backend::{Backend, KeepAwake, Permission, RecordContext, Source, WindowShape};
use crate::clock::{MonotonicClock, SharedClock};
use crate::device::{DeviceInfo, DeviceKind, assign_indices};
use crate::disk::{self, DiskStatus, DiskWatch, SteadyRate};
use crate::error::{Error, Result};
use crate::health::Health;
use crate::level::meter_fraction;
use crate::preview::Preview;
use crate::profile::home_dir;
use crate::selection::{self, Selector};
use crate::session::{self, ActiveSession, Opened, SessionReport};

/// How long starting a recording waits to hear whether the disk is full.
const DISK_PATIENCE: Duration = Duration::from_secs(2);

/// Snapshot of what's happening, for status displays.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Status {
    pub recording: bool,
    pub elapsed_ms: u64,
    pub dir: Option<PathBuf>,
    /// One entry per switched-on device.
    pub tracks: Vec<TrackStatus>,
    /// How much recording time fits on the disk, with the devices that are
    /// switched on. `None` if there are none, or it can't be found out.
    pub disk: Option<DiskStatus>,
    /// True if the studio was busy (opening devices) and couldn't answer;
    /// the other fields are empty then. Just ask again.
    pub busy: bool,
}

/// One switched-on device in a [`Status`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TrackStatus {
    pub id: String,
    pub label: String,
    pub kind: DeviceKind,
    pub name: String,
    /// How full the level meter should be (`0.0..=1.0`); `None` for video.
    pub meter: Option<f32>,
    pub health: Health,
    /// Sequence number of the newest preview image, if there is one.
    pub preview_seq: Option<u64>,
    /// See [`Source::window_shape`].
    pub window: Option<WindowShape>,
}

impl TrackStatus {
    fn of(device: &DeviceInfo, source: &dyn Source) -> Self {
        TrackStatus {
            id: device.id.clone(),
            label: device.label(),
            kind: device.kind,
            name: device.name.clone(),
            meter: source.level().map(meter_fraction),
            health: source.health(),
            preview_seq: source.preview_seq(),
            window: source.window_shape(),
        }
    }
}

#[derive(Default)]
struct State {
    /// Open devices not currently recording.
    armed: Vec<Opened>,
    session: Option<ActiveSession>,
    /// How fast each track of the session fills the disk.
    rates: Vec<SteadyRate>,
    /// Held while recording, so the computer doesn't go to sleep.
    awake: Option<KeepAwake>,
}

/// See the [module docs](self).
pub struct Studio {
    backend: Arc<dyn Backend>,
    clock: SharedClock,
    disk: DiskWatch,
    previews: AtomicBool,
    /// From the moment a recording is asked for until its files are finished.
    /// Kept beside `state` so that asking never waits for devices to open.
    recording: AtomicBool,
    state: Mutex<State>,
}

impl Studio {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        Self::with_clock(backend, MonotonicClock::shared())
    }

    /// Use a specific clock (tests use a [`crate::ManualClock`]).
    pub fn with_clock(backend: Box<dyn Backend>, clock: SharedClock) -> Self {
        // Shared with the thread that asks for the free space.
        let backend: Arc<dyn Backend> = Arc::from(backend);
        let disk = {
            let backend = backend.clone();
            DiskWatch::new(Arc::new(move |f: &Path| backend.free_space(f)), clock.clone())
        };
        Studio {
            backend,
            clock,
            disk,
            previews: AtomicBool::new(false),
            recording: AtomicBool::new(false),
            state: Mutex::new(State::default()),
        }
    }

    /// Make preview images for cameras (the app turns this on).
    pub fn with_previews(self, on: bool) -> Self {
        self.previews.store(on, Ordering::Relaxed);
        self
    }

    pub fn backend(&self) -> &dyn Backend {
        self.backend.as_ref()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Like [`Studio::lock`], but `None` straight away if the studio is busy.
    fn try_lock(&self) -> Option<MutexGuard<'_, State>> {
        match self.state.try_lock() {
            Ok(state) => Some(state),
            Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    fn context(&self) -> RecordContext {
        RecordContext::new(self.clock.clone()).with_previews(self.previews.load(Ordering::Relaxed))
    }

    /// Say where the next recording goes, so that [`Studio::status`] can tell
    /// how much fits there. Does nothing while recording.
    pub fn set_folder(&self, folder: &Path) {
        if !self.is_recording() {
            self.disk.watch(folder);
        }
    }

    /// Connected devices, grouped by kind and numbered.
    pub fn devices(&self) -> Result<Vec<DeviceInfo>> {
        Ok(assign_indices(self.backend.devices()?))
    }

    /// Resolve `cam:0`-style selectors against the connected devices.
    pub fn resolve(&self, selectors: &[Selector]) -> Result<Vec<DeviceInfo>> {
        selection::resolve(selectors, &self.devices()?)
    }

    /// Make sure the OS allows using `kind`, asking the user if they haven't
    /// decided yet.
    pub fn ensure_permission(&self, kind: DeviceKind) -> Result<()> {
        let mut state = self.backend.permission(kind);
        if state == Permission::NotDetermined {
            state = self.backend.request_permission(kind);
        }
        if state.is_granted() {
            return Ok(());
        }
        Err(Error::PermissionDenied {
            kind,
            state: match state {
                Permission::Restricted => "restricted".into(),
                Permission::NotDetermined => "not granted yet".into(),
                _ => "denied".into(),
            },
            hint: permission_hint(kind),
        })
    }

    /// [`Studio::ensure_permission`] for every kind in `devices`.
    pub fn ensure_permissions(&self, devices: &[DeviceInfo]) -> Result<()> {
        let mut kinds: Vec<DeviceKind> = devices.iter().flat_map(needs_permission).collect();
        kinds.sort();
        kinds.dedup();
        kinds.into_iter().try_for_each(|k| self.ensure_permission(k))
    }

    /// Switch on exactly `devices`: open the new ones, close the others.
    ///
    /// Returns one error per device that couldn't be opened; the rest are
    /// switched on regardless. Not allowed while recording.
    pub fn select(&self, devices: &[DeviceInfo]) -> Result<Vec<Error>> {
        let mut state = self.lock();
        if state.session.is_some() {
            return Err(Error::AlreadyRecording);
        }
        Ok(self.arm(&mut state, devices))
    }

    fn arm(&self, state: &mut State, devices: &[DeviceInfo]) -> Vec<Error> {
        let mut problems = Vec::new();

        // Close what's no longer wanted (dropping a source closes it).
        // A camera whose audio setting changed is re-opened.
        state
            .armed
            .retain(|(d, _)| devices.iter().any(|w| same_setup(w, d)));

        // Check permissions once per kind, then open what's missing in parallel.
        let mut to_open: Vec<DeviceInfo> = Vec::new();
        let mut denied: Vec<DeviceKind> = Vec::new();
        for device in devices {
            let already = state.armed.iter().any(|(d, _)| same_setup(d, device));
            let kinds = needs_permission(device);
            if already || kinds.iter().any(|k| denied.contains(k)) {
                continue;
            }
            if let Some((kind, e)) = kinds
                .iter()
                .find_map(|&k| self.ensure_permission(k).err().map(|e| (k, e)))
            {
                denied.push(kind);
                problems.push(e);
                continue;
            }
            to_open.push(device.clone());
        }
        for result in session::open_each(self.backend.as_ref(), &to_open, &self.context()) {
            match result {
                Ok(opened) => state.armed.push(opened),
                Err(e) => problems.push(e),
            }
        }

        // Keep the caller's order (and its numbering).
        let mut ordered = Vec::with_capacity(state.armed.len());
        for device in devices {
            if let Some(pos) = state.armed.iter().position(|(d, _)| same_setup(d, device)) {
                let (_, source) = state.armed.swap_remove(pos);
                ordered.push((device.clone(), source));
            }
        }
        state.armed = ordered;
        problems
    }

    /// Record `devices` into a new folder under `root`. Devices already
    /// switched on are reused; others are opened; any other switched-on
    /// devices are switched off. Returns the session folder.
    pub fn start(&self, devices: &[DeviceInfo], root: &Path) -> Result<PathBuf> {
        self.start_with_profile(devices, root, None)
    }

    /// [`Studio::start`], noting the profile's name in `session.json`.
    pub fn start_with_profile(
        &self,
        devices: &[DeviceInfo],
        root: &Path,
        profile: Option<String>,
    ) -> Result<PathBuf> {
        if devices.is_empty() {
            return Err(Error::NothingSelected);
        }
        let mut state = self.lock();
        if state.session.is_some() {
            return Err(Error::AlreadyRecording);
        }
        self.recording.store(true, Ordering::Relaxed);
        let started = self.begin(&mut state, devices, root, profile);
        self.recording.store(started.is_ok(), Ordering::Relaxed);
        started
    }

    fn begin(
        &self,
        state: &mut State,
        devices: &[DeviceInfo],
        root: &Path,
        profile: Option<String>,
    ) -> Result<PathBuf> {
        self.ensure_permissions(devices)?;
        // Little room is only worth a warning (see `status`).
        self.disk.watch(root);
        if self.disk.is_full(DISK_PATIENCE) {
            return Err(Error::DiskFull {
                folder: root.to_path_buf(),
            });
        }
        if let Some(problem) = self.arm(state, devices).into_iter().next() {
            return Err(problem);
        }
        // A display that turned off would leave nothing to record of a screen
        // (a plugged-in phone has its own).
        let display = devices
            .iter()
            .any(|d| d.kind == DeviceKind::Screen && !d.is_phone());
        let awake = self.backend.keep_awake(display);
        let sources = std::mem::take(&mut state.armed);
        match session::begin(sources, root, self.clock.clone()) {
            Ok(mut session) => {
                session.set_profile(profile);
                let dir = session.dir().to_path_buf();
                let now = self.clock.now();
                state.rates = session
                    .tracks()
                    .iter()
                    .map(|t| SteadyRate::new(disk::estimate(&t.device, t.source()), now))
                    .collect();
                state.session = Some(session);
                state.awake = awake;
                Ok(dir)
            }
            Err((error, sources)) => {
                state.armed = sources;
                Err(error)
            }
        }
    }

    /// Stop the running session. The devices stay switched on.
    pub fn stop(&self) -> Result<SessionReport> {
        let mut state = self.lock();
        let mut session = state.session.take().ok_or(Error::NotRecording)?;
        let report = session.finish();
        state.awake = None; // only now: the files are finished
        state.armed = session.into_sources();
        self.recording.store(false, Ordering::Relaxed);
        report
    }

    /// Never waits, even while devices are being opened.
    pub fn is_recording(&self) -> bool {
        self.recording.load(Ordering::Relaxed)
    }

    /// How long the running session has been recording. Never waits: `None` if
    /// nothing is recording, or if the studio is too busy to say.
    ///
    /// Unlike [`Studio::status`], looking at this doesn't reset the level
    /// meters, so it's safe to ask alongside whoever draws those.
    pub fn elapsed(&self) -> Option<Duration> {
        self.try_lock()?.session.as_ref().map(|s| s.elapsed())
    }

    /// The folder being recorded into, if recording.
    pub fn recording_dir(&self) -> Option<PathBuf> {
        self.lock().session.as_ref().map(|s| s.dir().to_path_buf())
    }

    /// Turn preview images on or off for every open camera.
    pub fn set_previews(&self, on: bool) {
        self.previews.store(on, Ordering::Relaxed);
        let state = self.lock();
        for (_, source) in &state.armed {
            source.set_previews(on);
        }
        if let Some(session) = &state.session {
            for track in session.tracks() {
                track.source().set_previews(on);
            }
        }
    }

    /// A still picture (JPEG) of a screen, application or window (by id), for
    /// choosing what to add. Works whether or not it's switched on.
    pub fn thumbnail(&self, id: &str) -> Option<Vec<u8>> {
        self.backend
            .thumbnail(&DeviceInfo::new(id, DeviceKind::Screen, ""))
    }

    /// The icon (PNG) of the application a screen input records (by id).
    pub fn app_icon(&self, id: &str) -> Option<Vec<u8>> {
        self.backend
            .app_icon(&DeviceInfo::new(id, DeviceKind::Screen, ""))
    }

    /// The newest preview image of a switched-on device. Never waits: returns
    /// `None` if the studio is busy opening devices.
    pub fn preview(&self, id: &str) -> Option<Preview> {
        let state = self.try_lock()?;
        let from_session = state
            .session
            .iter()
            .flat_map(|s| s.tracks())
            .find(|t| t.device.id == id)
            .and_then(|t| t.source().preview());
        from_session.or_else(|| {
            state
                .armed
                .iter()
                .find(|(d, _)| d.id == id)
                .and_then(|(_, s)| s.preview())
        })
    }

    /// What's happening right now: recording state, and the level, health and
    /// preview number of every switched-on device.
    ///
    /// Never waits: if the studio is busy opening devices, it returns a
    /// [`Status`] with `busy: true` straight away.
    pub fn status(&self) -> Status {
        let Some(mut state) = self.try_lock() else {
            return Status {
                busy: true,
                ..Status::default()
            };
        };
        // Borrow the fields one by one: `rates` changes while `session` is read.
        let State {
            armed,
            session,
            rates,
            ..
        } = &mut *state;
        match session {
            None => Status {
                disk: self.disk_status(armed.iter().map(|(d, s)| disk::estimate(d, s.as_ref()))),
                tracks: armed
                    .iter()
                    .map(|(d, s)| TrackStatus::of(d, s.as_ref()))
                    .collect(),
                ..Status::default()
            },
            Some(session) => {
                let tracks: Vec<TrackStatus> = session
                    .tracks()
                    .iter()
                    .map(|t| TrackStatus::of(&t.device, t.source()))
                    .collect();
                let now = self.clock.now();
                let measured = session
                    .tracks()
                    .iter()
                    .zip(&tracks)
                    .zip(rates)
                    .map(|((t, s), rate)| {
                        let fixed = t.source().fixed_bits_per_second();
                        rate.update(fixed.or(s.health.bits_per_second), now)
                    });
                Status {
                    recording: true,
                    elapsed_ms: session.elapsed().as_millis() as u64,
                    dir: Some(session.dir().to_path_buf()),
                    disk: self.disk_status(measured),
                    tracks,
                    busy: false,
                }
            }
        }
    }

    /// What fits on the disk at these data rates, one per device (bits/s).
    fn disk_status(&self, rates: impl Iterator<Item = f64>) -> Option<DiskStatus> {
        let total: f64 = rates.sum();
        if total <= 0.0 {
            return None; // nothing switched on
        }
        Some(DiskStatus::new(self.disk.free()?, total))
    }
}

/// The System Settings page where `kind` access is allowed (macOS), as a
/// link the `open` command understands.
pub fn privacy_settings_url(kind: DeviceKind) -> Option<&'static str> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    Some(match kind {
        DeviceKind::Camera => "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
        DeviceKind::Microphone => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
        DeviceKind::Screen => "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
    })
}

/// The System Settings page where controlling another application (to
/// resize its window) is allowed (macOS). See [`Backend::resize_permission`].
pub fn resize_settings_url() -> Option<&'static str> {
    cfg!(target_os = "macos")
        .then_some("x-apple.systempreferences:com.apple.preference.security?Privacy_Automation")
}

/// Where to go to fix a missing permission.
pub fn permission_hint(kind: DeviceKind) -> String {
    if cfg!(target_os = "macos") {
        let pane = match kind {
            DeviceKind::Camera => "Camera",
            DeviceKind::Microphone => "Microphone",
            DeviceKind::Screen => "Screen & System Audio Recording",
        };
        format!(
            "Open System Settings → Privacy & Security → {pane}, allow the app you run Tinybooth from \
             (Tinybooth or your terminal), then restart it."
        )
    } else {
        format!("Allow {kind} access for Tinybooth in your system's privacy settings, then try again.")
    }
}

/// The default place recordings go: `~/Movies/Tinybooth` on macOS,
/// `~/Videos/Tinybooth` elsewhere, or `./Tinybooth` if there's no home folder.
pub fn default_output_root() -> PathBuf {
    let folder = if cfg!(target_os = "macos") {
        "Movies"
    } else {
        "Videos"
    };
    match home_dir() {
        Some(home) => home.join(folder).join("Tinybooth"),
        None => PathBuf::from("Tinybooth"),
    }
}

/// Same device, opened the same way (so an open one can be reused). One
/// whose audio, mode or size changed is opened again.
fn same_setup(a: &DeviceInfo, b: &DeviceInfo) -> bool {
    a.id == b.id
        && a.kind == b.kind
        && a.records_audio() == b.records_audio()
        && a.video_mode == b.video_mode
        && a.frame_size == b.frame_size
}

/// The permissions needed to open `device`: a camera recording its own
/// microphone needs microphone permission too.
fn needs_permission(device: &DeviceInfo) -> Vec<DeviceKind> {
    if device.kind == DeviceKind::Camera && device.records_audio() {
        vec![device.kind, DeviceKind::Microphone]
    } else {
        vec![device.permission_kind()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;
    use crate::disk::DiskLevel;
    use crate::fake::FakeBackend;
    use crate::health::{HealthLevel, SoundWarning};

    fn studio() -> Studio {
        Studio::new(Box::new(FakeBackend::demo()))
    }

    fn ids(studio: &Studio, labels: &[&str]) -> Vec<DeviceInfo> {
        let all = studio.devices().unwrap();
        labels
            .iter()
            .map(|l| all.iter().find(|d| d.label() == *l).unwrap().clone())
            .collect()
    }

    #[test]
    fn lists_numbered_devices() {
        let labels: Vec<String> = studio().devices().unwrap().iter().map(|d| d.label()).collect();
        assert_eq!(
            labels,
            ["cam0", "cam1", "cam2", "mic0", "mic1", "mic2", "screen0"]
        );
    }

    #[test]
    fn full_record_cycle() {
        let clock = Arc::new(ManualClock::new());
        let studio = Studio::with_clock(Box::new(FakeBackend::demo()), clock.clone());
        let root = tempfile::tempdir().unwrap();
        let devices = studio
            .resolve(&["cam:all".parse().unwrap(), "mic:all".parse().unwrap()])
            .unwrap();
        assert_eq!(devices.len(), 6);

        assert!(!studio.is_recording());
        assert_eq!(studio.recording_dir(), None);
        let dir = studio.start(&devices, root.path()).unwrap();
        assert!(studio.is_recording());
        assert_eq!(studio.recording_dir().as_deref(), Some(dir.as_path()));

        clock.advance(Duration::from_millis(1234));
        let status = studio.status();
        assert!(status.recording);
        assert_eq!(status.elapsed_ms, 1234);
        assert_eq!(studio.elapsed(), Some(Duration::from_millis(1234)));
        assert_eq!(status.dir.as_deref(), Some(dir.as_path()));
        assert_eq!(status.tracks.len(), 6);
        let cams = status.tracks.iter().filter(|t| t.kind == DeviceKind::Camera);
        assert!(cams.clone().all(|t| t.meter.is_none()));
        assert!(cams.clone().all(|t| t.health.level == HealthLevel::Good));
        let mics = status.tracks.iter().filter(|t| t.kind == DeviceKind::Microphone);
        assert!(mics.clone().all(|t| t.meter.is_some()));

        let report = studio.stop().unwrap();
        assert_eq!(report.dir, dir);
        assert!(!studio.is_recording());
        assert_eq!(studio.status().tracks.len(), 6, "devices stay on after stopping");
    }

    #[test]
    fn stays_awake_exactly_while_recording() {
        let backend = FakeBackend::demo();
        let log = backend.log();
        let studio = Studio::new(Box::new(backend));
        let root = tempfile::tempdir().unwrap();

        let devices = ids(&studio, &["mic0"]);
        studio.select(&devices).unwrap();
        assert_eq!(log.count("awake"), 0, "not just for being switched on");
        studio.start(&devices, root.path()).unwrap();
        studio.stop().unwrap();
        assert_eq!(
            log.events(),
            [
                "open fake-mic-0",
                "awake computer",
                "start fake-mic-0",
                "stop fake-mic-0",
                "may sleep"
            ]
        );

        // Recording a screen needs the display on; a phone's screen doesn't.
        studio.start(&ids(&studio, &["screen0"]), root.path()).unwrap();
        assert_eq!(log.count("awake computer and display"), 1);
        studio.stop().unwrap();
        assert_eq!(log.count("may sleep"), 2);
    }

    #[test]
    fn a_plugged_in_phone_lets_the_display_turn_off() {
        let id = format!("{}x", crate::device::PHONE_ID_PREFIX);
        let phone = DeviceInfo::new(id, DeviceKind::Screen, "My iPhone");
        let backend = FakeBackend::new(vec![phone]);
        let log = backend.log();
        let studio = Studio::new(Box::new(backend));
        let root = tempfile::tempdir().unwrap();
        studio.start(&studio.devices().unwrap(), root.path()).unwrap();
        assert_eq!(log.count("awake computer"), 1);
        assert_eq!(log.count("awake computer and display"), 0);
    }

    #[test]
    fn may_sleep_again_if_recording_could_not_start() {
        let backend = FakeBackend::demo().failing_start("fake-cam-0");
        let log = backend.log();
        let studio = Studio::new(Box::new(backend));
        let root = tempfile::tempdir().unwrap();
        let cam0 = ids(&studio, &["cam0"]);
        studio.start(&cam0, root.path()).unwrap_err();
        assert_eq!(log.count("awake"), 1);
        assert_eq!(log.count("may sleep"), 1);
    }

    #[test]
    fn selecting_opens_and_closes_devices() {
        let backend = FakeBackend::demo();
        let log = backend.log();
        let studio = Studio::new(Box::new(backend));

        assert!(
            studio
                .select(&ids(&studio, &["cam0", "mic1"]))
                .unwrap()
                .is_empty()
        );
        // Devices open in parallel, so in any order.
        let mut opened = log.events();
        opened.sort();
        assert_eq!(opened, ["open fake-cam-0", "open fake-mic-1"]);
        let labels: Vec<_> = studio.status().tracks.iter().map(|t| t.label.clone()).collect();
        assert_eq!(labels, ["cam0", "mic1"]);

        // Switch cam0 off and cam2 on: only those two change.
        studio.select(&ids(&studio, &["mic1", "cam2"])).unwrap();
        assert_eq!(log.count("open"), 3);
        assert_eq!(log.events().last().unwrap(), "open fake-cam-2");
        assert!(log.events().contains(&"close fake-cam-0".to_string()));
        let labels: Vec<_> = studio.status().tracks.iter().map(|t| t.label.clone()).collect();
        assert_eq!(labels, ["mic1", "cam2"], "caller's order is kept");

        studio.select(&[]).unwrap();
        assert!(studio.status().tracks.is_empty());
        assert_eq!(log.count("close"), 3);
    }

    #[test]
    fn changing_the_camera_mode_reopens_the_camera() {
        let backend = FakeBackend::demo();
        let log = backend.log();
        let studio = Studio::new(Box::new(backend));
        let mut cam = ids(&studio, &["cam0"]);
        studio.select(&cam).unwrap();
        cam[0].video_mode = Some(crate::VideoMode {
            width: 1280,
            height: 720,
            fps: 60,
        });
        studio.select(&cam).unwrap();
        studio.select(&cam).unwrap();
        assert_eq!(log.count("open"), 2, "once more for the new mode, then reused");
    }

    #[test]
    fn changing_the_frame_size_reopens_the_application() {
        let mut safari = DeviceInfo::new("app:com.apple.Safari", DeviceKind::Screen, "Safari");
        safari.app = Some("Safari".into());
        safari.resizable = true;
        let backend = FakeBackend::new(vec![safari.clone()]);
        let log = backend.log();
        let studio = Studio::new(Box::new(backend));
        studio.select(&[safari.clone()]).unwrap();
        safari.frame_size = Some(crate::FrameSize::new(1920, 1080));
        studio.select(&[safari.clone()]).unwrap();
        studio.select(&[safari]).unwrap();
        assert_eq!(log.count("open"), 2, "once more for the new size, then reused");
    }

    #[test]
    fn turning_camera_audio_on_reopens_the_camera() {
        let backend = FakeBackend::demo();
        let log = backend.log();
        let studio = Studio::new(Box::new(backend));
        let mut cam = ids(&studio, &["cam0"]);
        cam[0].camera_mic = Some("fake-mic-0".into());
        studio.select(&cam).unwrap();
        studio.select(&cam).unwrap();
        assert_eq!(log.count("open"), 1, "same setup: reused");

        cam[0].record_audio = true;
        studio.select(&cam).unwrap();
        assert_eq!(log.count("open"), 2, "audio changed: opened again");
        assert_eq!(log.count("close"), 1);
    }

    #[test]
    fn only_camera_audio_needs_the_microphone_permission() {
        let mut devices = FakeBackend::demo().devices().unwrap();
        for d in &mut devices {
            d.record_audio = true;
            d.camera_mic = (d.kind == DeviceKind::Camera).then(|| "mic".into());
            let expected = match d.kind {
                DeviceKind::Camera => vec![DeviceKind::Camera, DeviceKind::Microphone],
                kind => vec![kind],
            };
            assert_eq!(needs_permission(d), expected);
        }
    }

    #[test]
    fn a_phones_screen_needs_the_camera_permission() {
        let phone = DeviceInfo::new("phone:abc", DeviceKind::Screen, "iPhone");
        assert!(phone.is_phone());
        assert_eq!(needs_permission(&phone), [DeviceKind::Camera]);
        let display = DeviceInfo::new("69733378", DeviceKind::Screen, "Built-in Display");
        assert_eq!(needs_permission(&display), [DeviceKind::Screen]);
    }

    #[test]
    fn recording_reuses_open_devices_without_reopening() {
        let backend = FakeBackend::demo();
        let log = backend.log();
        let studio = Studio::new(Box::new(backend));
        let root = tempfile::tempdir().unwrap();
        let devices = ids(&studio, &["cam0", "cam1", "mic0"]);

        studio.select(&devices).unwrap();
        studio.start(&devices, root.path()).unwrap();
        studio.stop().unwrap();
        studio.start(&devices, root.path()).unwrap();
        studio.stop().unwrap();

        assert_eq!(log.count("open"), 3, "opened once, recorded twice");
        assert_eq!(log.count("start"), 6);
        assert_eq!(log.count("close"), 0);
    }

    #[test]
    fn one_broken_device_doesnt_block_the_others() {
        let studio = Studio::new(Box::new(FakeBackend::demo().failing_open("fake-cam-1")));
        let problems = studio.select(&ids(&studio, &["cam0", "cam1", "cam2"])).unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].to_string().contains("cam1"));
        assert_eq!(studio.status().tracks.len(), 2);
    }

    #[test]
    fn cannot_change_selection_while_recording() {
        let studio = studio();
        let root = tempfile::tempdir().unwrap();
        studio.start(&ids(&studio, &["mic0"]), root.path()).unwrap();
        assert!(matches!(studio.select(&[]), Err(Error::AlreadyRecording)));
        assert_eq!(studio.status().tracks.len(), 1);
        studio.stop().unwrap();
    }

    #[test]
    fn refuses_double_start_and_stop_when_idle() {
        let studio = studio();
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(studio.stop(), Err(Error::NotRecording)));
        let devices = ids(&studio, &["mic0"]);
        studio.start(&devices, root.path()).unwrap();
        assert!(matches!(
            studio.start(&devices, root.path()),
            Err(Error::AlreadyRecording)
        ));
        studio.stop().unwrap();
        assert!(matches!(
            studio.start(&[], root.path()),
            Err(Error::NothingSelected)
        ));
    }

    #[test]
    fn failed_start_leaves_studio_idle_with_devices_on() {
        let studio = Studio::new(Box::new(FakeBackend::demo().failing_start("fake-cam-0")));
        let root = tempfile::tempdir().unwrap();
        let devices = studio.devices().unwrap();
        assert!(studio.start(&devices, root.path()).is_err());
        assert!(!studio.is_recording());
        assert_eq!(studio.status().tracks.len(), 7, "devices handed back");
        // ... and can be used again afterwards.
        let mic = ids(&studio, &["mic0"]);
        studio.start(&mic, root.path()).unwrap();
        studio.stop().unwrap();
    }

    #[test]
    fn denied_permission_explains_how_to_fix_it() {
        let studio = Studio::new(Box::new(FakeBackend::demo().with_permission(Permission::Denied)));
        let root = tempfile::tempdir().unwrap();
        let devices = ids(&studio, &["cam0"]);
        let err = studio.start(&devices, root.path()).unwrap_err();
        let msg = err.to_string();
        assert!(matches!(
            err,
            Error::PermissionDenied {
                kind: DeviceKind::Camera,
                ..
            }
        ));
        assert!(msg.contains("camera access is denied"), "{msg}");
        assert!(msg.to_lowercase().contains("privacy"), "{msg}");
        assert!(
            root.path().read_dir().unwrap().next().is_none(),
            "no folder created"
        );

        let problems = studio.select(&devices).unwrap();
        assert!(matches!(problems[0], Error::PermissionDenied { .. }));
    }

    #[test]
    fn previews_only_for_switched_on_cameras_and_screens_when_enabled() {
        let studio = Studio::new(Box::new(FakeBackend::demo())).with_previews(true);
        studio
            .select(&ids(&studio, &["cam1", "mic0", "screen0"]))
            .unwrap();
        let status = studio.status();
        assert!(status.tracks[0].preview_seq.is_some(), "camera has a preview");
        assert!(status.tracks[1].preview_seq.is_none(), "microphone doesn't");
        assert!(status.tracks[2].preview_seq.is_some(), "screen has a preview");
        let jpeg = studio.preview("fake-cam-1").unwrap().jpeg;
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        assert!(studio.preview("fake-cam-0").is_none(), "switched-off camera");

        studio.set_previews(false);
        assert!(studio.preview("fake-cam-1").is_none());
        studio.set_previews(true);
        assert!(studio.preview("fake-cam-1").is_some());

        // Previews are off by default (the CLI doesn't need them).
        let cli = Studio::new(Box::new(FakeBackend::demo()));
        cli.select(&ids(&cli, &["cam0"])).unwrap();
        assert!(cli.status().tracks[0].preview_seq.is_none());
    }

    #[test]
    fn thumbnails_of_known_screens_only() {
        let studio = Studio::new(Box::new(FakeBackend::demo()));
        let jpeg = studio.thumbnail("fake-screen-0").expect("a thumbnail");
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        assert!(studio.thumbnail("no-such-screen").is_none());
    }

    #[test]
    fn status_reports_health() {
        let studio = Studio::new(Box::new(
            FakeBackend::demo()
                .with_health("fake-cam-1", HealthLevel::Struggling)
                .with_health("fake-mic-2", HealthLevel::Dropping),
        ));
        studio.select(&ids(&studio, &["cam0", "cam1", "mic2"])).unwrap();
        let levels: Vec<HealthLevel> = studio.status().tracks.iter().map(|t| t.health.level).collect();
        assert_eq!(
            levels,
            [HealthLevel::Good, HealthLevel::Struggling, HealthLevel::Dropping]
        );
    }

    #[test]
    fn a_sound_warning_is_not_counted_as_lost_data() {
        let dir = tempfile::tempdir().unwrap();
        let studio = Studio::new(Box::new(
            FakeBackend::demo().with_sound("fake-mic-0", SoundWarning::NoSound),
        ));
        studio.select(&ids(&studio, &["mic0"])).unwrap();
        let health = studio.status().tracks[0].health.clone();
        assert_eq!(health.level, HealthLevel::Struggling);
        // The names the app's window looks for.
        let json = serde_json::to_value(&health).unwrap();
        assert_eq!(
            (&json["sound"], &json["reason"]),
            (&"no_sound".into(), &"no sound".into())
        );
        studio.start(&ids(&studio, &["mic0"]), dir.path()).unwrap();
        let track = &studio.stop().unwrap().manifest.tracks[0];
        assert_eq!((track.dropouts, track.lost_ms), (0, 0.0));
    }

    #[test]
    fn status_never_waits_for_a_busy_studio() {
        let studio = studio();
        let _held = studio.state.lock().unwrap();
        assert!(studio.status().busy);
        assert_eq!(studio.elapsed(), None);
        assert!(!studio.is_recording(), "doesn't wait either");
    }

    /// The studio's disk status, once the background thread has answered.
    fn disk_of(studio: &Studio) -> DiskStatus {
        for _ in 0..1000 {
            if let Some(disk) = studio.status().disk {
                return disk;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("never said how much fits");
    }

    #[test]
    fn tells_how_much_recording_fits_on_the_disk() {
        let clock = Arc::new(ManualClock::new());
        // About an hour of one camera, by the estimate.
        let backend = FakeBackend::demo().with_free_space(6_000_000_000);
        let studio = Studio::with_clock(Box::new(backend), clock.clone());
        let root = tempfile::tempdir().unwrap();
        // The folder needn't exist yet.
        studio.set_folder(&root.path().join("new/folder"));
        assert_eq!(studio.status().disk, None, "nothing switched on");

        studio.select(&ids(&studio, &["cam0"])).unwrap();
        assert_eq!(disk_of(&studio).text, "about 1 h left");
        assert_eq!(disk_of(&studio).level, DiskLevel::Fine);
        studio.select(&ids(&studio, &["cam0", "cam1", "cam2"])).unwrap();
        assert_eq!(disk_of(&studio).text, "about 20 min left");
        assert_eq!(disk_of(&studio).level, DiskLevel::Low);

        // It starts from the estimate, and ends up at the pretend camera's
        // measured 8 Mb/s.
        let cam0 = ids(&studio, &["cam0"]);
        studio.start(&cam0, root.path()).unwrap();
        assert_eq!(disk_of(&studio).text, "about 1 h left");
        for _ in 0..600 {
            clock.advance(Duration::from_secs(1));
            studio.status();
        }
        assert_eq!(disk_of(&studio).text, "about 1.5 h left");
        studio.stop().unwrap();
    }

    #[test]
    fn little_room_warns_but_still_records() {
        let backend = FakeBackend::demo().with_free_space(disk::NO_ROOM);
        let studio = Studio::new(Box::new(backend));
        let root = tempfile::tempdir().unwrap();
        studio.start(&ids(&studio, &["mic0"]), root.path()).unwrap();
        let disk = disk_of(&studio);
        assert_eq!(disk.level, DiskLevel::Critical);
        assert_eq!(disk.text, "less than 1 min left");
        studio.stop().unwrap();
    }

    #[test]
    fn a_full_disk_is_refused_before_anything_is_created() {
        let backend = FakeBackend::demo().with_free_space(1000);
        let log = backend.log();
        let studio = Studio::new(Box::new(backend));
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Podcast");
        let err = studio.start(&ids(&studio, &["mic0"]), &folder).unwrap_err();
        assert!(matches!(err, Error::DiskFull { .. }));
        assert!(err.to_string().contains("disk is full"), "{err}");
        assert!(!folder.exists());
        assert_eq!(log.count("open"), 0);
        assert!(!studio.is_recording());
    }

    #[test]
    fn records_when_the_free_space_is_unknown() {
        let studio = studio();
        let root = tempfile::tempdir().unwrap();
        studio.start(&ids(&studio, &["mic0"]), root.path()).unwrap();
        assert_eq!(studio.status().disk, None);
        studio.stop().unwrap();
    }

    #[test]
    fn a_disk_that_hangs_delays_neither_status_nor_stop() {
        let mut studio = studio();
        // Answers only once `wake` is dropped, at the end of the test.
        let (wake, asleep) = std::sync::mpsc::channel::<()>();
        let asleep = Mutex::new(asleep);
        let ask = move |_: &Path| {
            let _ = asleep.lock().unwrap().recv();
            None
        };
        studio.disk = DiskWatch::new(Arc::new(ask), studio.clock.clone());
        let root = tempfile::tempdir().unwrap();
        let mic0 = ids(&studio, &["mic0"]);
        studio.set_folder(root.path());
        studio.select(&mic0).unwrap();
        studio.start(&mic0, root.path()).unwrap(); // gives up waiting
        let began = std::time::Instant::now();
        for _ in 0..100 {
            let status = studio.status();
            assert!(status.recording && status.disk.is_none());
        }
        studio.stop().unwrap();
        assert!(began.elapsed() < Duration::from_secs(1));
        drop(wake);
    }

    #[test]
    fn studio_is_usable_from_many_threads() {
        let studio = Arc::new(studio());
        let root = tempfile::tempdir().unwrap();
        let devices = studio.devices().unwrap();
        studio.start(&devices, root.path()).unwrap();
        let readers: Vec<_> = (0..8)
            .map(|_| {
                let s = studio.clone();
                // Another reader may hold the lock for a moment: ask again.
                std::thread::spawn(move || {
                    loop {
                        let status = s.status();
                        if !status.busy {
                            break status.recording;
                        }
                    }
                })
            })
            .collect();
        assert!(readers.into_iter().all(|h| h.join().unwrap()));
        studio.stop().unwrap();
    }

    #[test]
    fn default_output_root_ends_in_tinybooth() {
        assert!(default_output_root().ends_with("Tinybooth"));
    }
}
