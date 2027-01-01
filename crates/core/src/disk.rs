//! How much recording time still fits on the disk.
//!
//! Three small pieces, put together by [`Studio::status`](crate::Studio::status):
//!
//! * [`DiskWatch`] knows how much space is free. Asking a disk can take many
//!   seconds (an external drive that has to wake up), so a background thread
//!   asks, and everyone else gets the answer it came back with last.
//! * [`estimate`] guesses how fast an input fills the disk before it records,
//!   and [`SteadyRate`] moves from that guess to what is really measured.
//! * [`DiskStatus`] is the result: the time left, whether that's worth a
//!   warning, and how to say it. The app, the command line and the phone all
//!   show the same words.
//!
//! If the free space can't be found out there is simply no [`DiskStatus`].
//! That never stops anyone from recording.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;

use crate::backend::Source;
use crate::clock::SharedClock;
use crate::device::{DeviceInfo, DeviceKind};

/// Less time than this left: yellow.
pub const LOW: Duration = Duration::from_secs(30 * 60);
/// Less time than this left: red.
pub const CRITICAL: Duration = Duration::from_secs(5 * 60);
/// With less than this (in bytes) there's no point in starting: it would be
/// full within seconds. Not counted as free, so a file can still be finished.
pub const NO_ROOM: u64 = 20_000_000;

/// Ask the disk again when the answer is this old…
const REFRESH: Duration = Duration::from_secs(5);
/// …and stop believing it when it's this old (the disk no longer answers).
const FORGET: Duration = Duration::from_secs(30);

/// Is the time left worth a warning?
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskLevel {
    /// Plenty of time left.
    Fine,
    /// Yellow: less than [`LOW`].
    Low,
    /// Red: less than [`CRITICAL`].
    Critical,
}

/// How much more fits on the disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiskStatus {
    pub level: DiskLevel,
    /// The time left in words, such as "about 3 h left".
    pub text: String,
}

impl DiskStatus {
    /// With `free` bytes on the disk, filling up at `bits_per_second`.
    pub fn new(free: u64, bits_per_second: f64) -> Self {
        let left = time_left(free, bits_per_second);
        DiskStatus {
            level: match left {
                t if t < CRITICAL => DiskLevel::Critical,
                t if t < LOW => DiskLevel::Low,
                _ => DiskLevel::Fine,
            },
            text: describe(left),
        }
    }
}

fn time_left(free: u64, bits_per_second: f64) -> Duration {
    let bits = free.saturating_sub(NO_ROOM) as f64 * 8.0;
    // At least 1 bit per second, so this never divides by zero. Whole seconds
    // (`as` stops at the largest number there is) are precise enough.
    Duration::from_secs((bits / bits_per_second.max(1.0)) as u64)
}

/// "about 25 min left". Always rounded down, and more the more time there is:
/// it's an estimate, and shouldn't look like a countdown.
fn describe(left: Duration) -> String {
    let minutes = left.as_secs() / 60;
    match minutes {
        0 => "less than 1 min left".into(),
        1..10 => format!("about {minutes} min left"),
        10..60 => format!("about {} min left", minutes / 5 * 5),
        60..240 => {
            let half = if minutes % 60 >= 30 { ".5" } else { "" };
            format!("about {}{half} h left", minutes / 60)
        }
        240..1440 => format!("about {} h left", minutes / 60),
        _ => "over 24 h left".into(),
    }
}

// ------------------------------------------------------------- data rates --

/// How fast an input will fill the disk, in bits per second. Rather too much
/// than too little: a surprise should be a good one.
pub fn estimate(device: &DeviceInfo, source: &dyn Source) -> f64 {
    // Uncompressed sound: no need to guess.
    if let Some(bits) = source.fixed_bits_per_second() {
        return bits as f64;
    }
    let pixels = |width: u32, height: u32| f64::from(width) * f64::from(height);
    let video = match device.kind {
        // 48 kHz, two channels, 32 bits per sample.
        DeviceKind::Microphone => return 48_000.0 * 2.0 * 32.0,
        // 0.2 bits per pixel: 12 Mb/s (5.6 GB an hour) for 1080p at 30 fps,
        // which is also what "Auto" records if the camera can.
        DeviceKind::Camera => {
            let (size, fps) = match device.video_mode {
                Some(mode) => (pixels(mode.width, mode.height), mode.fps),
                None => (pixels(1920, 1080), 30),
            };
            size * f64::from(fps) * 0.2
        }
        // Half of that, as most of a screen stands still most of the time.
        // Up to 4K at 30 fps: 25 Mb/s (11 GB an hour).
        DeviceKind::Screen => {
            let chosen = device.frame_size.map(|s| pixels(s.width, s.height));
            let window = source.window_shape().map(|w| pixels(w.width, w.height));
            chosen.or(window).unwrap_or(pixels(3840, 2160)) * 30.0 * 0.1
        }
    };
    // Small pictures take more bits per pixel. The sound in a video is tiny.
    video.max(2_000_000.0) + if device.records_audio() { 256_000.0 } else { 0.0 }
}

/// The data rate of one track, without the jumps: video reaches the disk in
/// bursts, and a busy picture takes more than a quiet one. Starts at the
/// estimate and follows the measured rate, over about a minute.
#[derive(Clone, Debug)]
pub struct SteadyRate {
    bits_per_second: f64,
    updated: Duration,
}

impl SteadyRate {
    const SETTLE: Duration = Duration::from_secs(60);

    /// `now` is a clock reading, here and below.
    pub fn new(estimate: f64, now: Duration) -> Self {
        SteadyRate {
            bits_per_second: estimate,
            updated: now,
        }
    }

    /// Take in the latest measurement (`None`: there isn't one yet), and
    /// return the steady rate. Call it as often as you like: what counts is
    /// the time in between.
    pub fn update(&mut self, measured: Option<u64>, now: Duration) -> f64 {
        let passed = now.saturating_sub(self.updated).as_secs_f64();
        self.updated = now;
        if let Some(measured) = measured {
            // The share of the way to go: 0 right away, nearly 1 after minutes.
            let share = 1.0 - (-passed / Self::SETTLE.as_secs_f64()).exp();
            self.bits_per_second += (measured as f64 - self.bits_per_second) * share;
        }
        self.bits_per_second
    }
}

// -------------------------------------------------------------- free space --

/// Asks how many bytes are free on the disk with this (existing) folder.
/// `None` if that can't be found out.
pub type FreeSpace = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// Keeps an eye on the free space of one disk. See the [module docs](self).
pub struct DiskWatch {
    ask: FreeSpace,
    clock: SharedClock,
    shared: Arc<Shared>,
}

/// What the background thread shares with the rest.
#[derive(Default)]
struct Shared {
    watched: Mutex<Watched>,
    /// Signalled when an answer came in.
    answered: Condvar,
}

#[derive(Default)]
struct Watched {
    folder: Option<PathBuf>,
    /// Goes up when the folder changes, so a late answer about the old one
    /// is ignored.
    version: u64,
    /// The latest answer, and when it came.
    answer: Option<(Option<u64>, Duration)>,
    /// A thread is waiting for the disk right now.
    asking: bool,
}

impl Shared {
    // Only ever held for a moment, never while waiting for a disk.
    fn lock(&self) -> MutexGuard<'_, Watched> {
        self.watched.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl DiskWatch {
    pub fn new(ask: FreeSpace, clock: SharedClock) -> Self {
        DiskWatch {
            ask,
            clock,
            shared: Arc::default(),
        }
    }

    /// Watch the disk that `folder` is on, or would be on once it's created.
    pub fn watch(&self, folder: &Path) {
        let mut watched = self.shared.lock();
        if watched.folder.as_deref() != Some(folder) {
            *watched = Watched {
                folder: Some(folder.to_path_buf()),
                version: watched.version + 1,
                ..Watched::default()
            };
            self.ask_again(&mut watched);
        }
    }

    /// The free space in bytes, as of a few seconds ago. Never waits. `None`
    /// if it isn't known (yet).
    pub fn free(&self) -> Option<u64> {
        let mut watched = self.shared.lock();
        let age = self.age(&watched);
        if age.is_none_or(|age| age >= REFRESH) {
            self.ask_again(&mut watched);
        }
        let (free, _) = watched.answer.filter(|_| age < Some(FORGET))?;
        free
    }

    /// Is the disk certainly full? Waits for an answer if there's no recent
    /// one, but no longer than `patience`: a slow disk isn't a full one.
    pub fn is_full(&self, patience: Duration) -> bool {
        let full = |w: &Watched| matches!(w.answer, Some((Some(free), _)) if free < NO_ROOM);
        let mut watched = self.shared.lock();
        // "Full" is checked again: something may just have been deleted.
        if self.age(&watched).is_some_and(|age| age < REFRESH) && !full(&watched) {
            return false;
        }
        self.ask_again(&mut watched);
        let (watched, waited) = self
            .shared
            .answered
            .wait_timeout_while(watched, patience, |w| w.asking)
            .unwrap_or_else(|p| p.into_inner());
        !waited.timed_out() && full(&watched)
    }

    /// How old the latest answer is.
    fn age(&self, watched: &Watched) -> Option<Duration> {
        let (_, at) = watched.answer?;
        Some(self.clock.now().saturating_sub(at))
    }

    /// Ask the disk on a thread of its own, unless one is already waiting. A
    /// disk that never answers keeps that one thread, and nothing else.
    fn ask_again(&self, watched: &mut Watched) {
        let Some(folder) = watched.folder.clone().filter(|_| !watched.asking) else {
            return;
        };
        let version = watched.version;
        let (ask, clock, shared) = (self.ask.clone(), self.clock.clone(), self.shared.clone());
        let thread = std::thread::Builder::new().name("tinybooth-disk".into());
        let started = thread.spawn(move || {
            let free = nearest_existing(&folder).and_then(|f| ask(&f));
            let mut watched = shared.lock();
            if watched.version == version {
                watched.answer = Some((free, clock.now()));
                watched.asking = false;
                shared.answered.notify_all();
            }
        });
        watched.asking = started.is_ok();
    }
}

/// `folder`, or the closest folder above it that exists: recording creates
/// the rest. `None` for a drive that isn't plugged in, as the folder above
/// that (`/Volumes`) is on another disk.
fn nearest_existing(folder: &Path) -> Option<PathBuf> {
    let found = folder.ancestors().find(|f| f.exists());
    match found {
        Some(f) if f == Path::new("/Volumes") && f != folder => None,
        Some(f) => Some(f.to_path_buf()),
        // "Tinybooth", say: inside the folder we're running in.
        None => folder.is_relative().then(|| PathBuf::from(".")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Instant;

    use super::*;
    use crate::backend::{Backend, RecordContext};
    use crate::clock::{ManualClock, MonotonicClock};
    use crate::device::{FrameSize, VideoMode};
    use crate::fake::FakeBackend;

    const GB: u64 = 1_000_000_000;
    const PATIENT: Duration = Duration::from_secs(10);

    fn minutes(n: u64) -> Duration {
        Duration::from_secs(n * 60)
    }

    #[test]
    fn says_the_time_left_in_round_numbers() {
        for (left, text) in [
            (0, "less than 1 min left"),
            (1, "about 1 min left"),
            (9, "about 9 min left"),
            (14, "about 10 min left"),
            (59, "about 55 min left"),
            (60, "about 1 h left"),
            (95, "about 1.5 h left"),
            (239, "about 3.5 h left"),
            (299, "about 4 h left"),
            (23 * 60, "about 23 h left"),
            (24 * 60, "over 24 h left"),
        ] {
            assert_eq!(describe(minutes(left)), text, "{left} min");
        }
    }

    #[test]
    fn warns_below_thirty_and_five_minutes() {
        // 8 Mb/s is a megabyte per second.
        let after = |secs: u64| DiskStatus::new(NO_ROOM + secs * 1_000_000, 8e6);
        assert_eq!(after(1800).level, DiskLevel::Fine);
        assert_eq!(after(1799).level, DiskLevel::Low);
        assert_eq!(after(300).level, DiskLevel::Low);
        assert_eq!(after(299).level, DiskLevel::Critical);
        assert_eq!(DiskStatus::new(0, 8e6).level, DiskLevel::Critical);
        // Nothing arriving doesn't divide by zero.
        assert_eq!(DiskStatus::new(u64::MAX, 0.0).text, "over 24 h left");
        assert_eq!(
            serde_json::to_value(after(600)).unwrap(),
            serde_json::json!({ "level": "low", "text": "about 10 min left" })
        );
    }

    /// The estimate for a pretend device, after `change`.
    fn estimated(kind: DeviceKind, change: impl FnOnce(&mut DeviceInfo)) -> f64 {
        let backend = FakeBackend::demo();
        let mut device = backend
            .devices()
            .unwrap()
            .into_iter()
            .find(|d| d.kind == kind)
            .unwrap();
        change(&mut device);
        let ctx = RecordContext::new(MonotonicClock::shared());
        let source = backend.open(&device, &ctx).unwrap();
        estimate(&device, source.as_ref())
    }

    #[test]
    fn estimates_are_on_the_safe_side() {
        let gb_per_hour = |bits: f64| bits / 8.0 * 3600.0 / GB as f64;
        // The guide says: 2–5 GB per camera, and 0.7 GB per microphone.
        let camera = gb_per_hour(estimated(DeviceKind::Camera, |_| ()));
        assert!((5.0..7.0).contains(&camera), "{camera}");
        let mic = gb_per_hour(estimated(DeviceKind::Microphone, |_| ()));
        assert!((0.69..0.70).contains(&mic), "{mic}");
        let screen = gb_per_hour(estimated(DeviceKind::Screen, |_| ()));
        assert!((10.0..13.0).contains(&screen), "{screen}");
    }

    #[test]
    fn estimates_follow_the_size_and_frame_rate() {
        let camera = |width, height, fps| {
            estimated(DeviceKind::Camera, |d| {
                d.video_mode = Some(VideoMode { width, height, fps });
            })
        };
        let hd = camera(1920, 1080, 30);
        assert_eq!(hd, estimated(DeviceKind::Camera, |_| ()), "Auto");
        assert_eq!(camera(1920, 1080, 60), hd * 2.0);
        assert_eq!(camera(3840, 2160, 30), hd * 4.0);
        assert_eq!(camera(320, 240, 15), 2_000_000.0, "no less than this");

        let window = estimated(DeviceKind::Screen, |d| {
            d.frame_size = Some(FrameSize::new(1920, 1080));
        });
        assert!(window < estimated(DeviceKind::Screen, |_| ()));
        let with_sound = estimated(DeviceKind::Screen, |d| d.record_audio = true);
        assert!(with_sound > estimated(DeviceKind::Screen, |_| ()));
    }

    #[test]
    fn the_rate_moves_smoothly_from_the_estimate_to_what_is_measured() {
        let at = Duration::from_millis;
        let mut rate = SteadyRate::new(12e6, at(0));
        assert_eq!(rate.update(None, at(5_000)), 12e6, "nothing measured yet");
        // Video is written in bursts: nothing, then twice as much.
        let mut before = 12e6;
        for tick in 1..=1200 {
            let burst = if tick % 4 < 2 { 0 } else { 8_000_000 };
            let now = rate.update(Some(burst), at(5_000 + tick * 500));
            assert!((now - before).abs() < 200_000.0, "no jumps: {before} → {now}");
            before = now;
        }
        assert!((3.8e6..4.2e6).contains(&before), "{before}");
    }

    #[test]
    fn asking_more_often_makes_no_difference() {
        let after_30_s = |step: u64| {
            let mut rate = SteadyRate::new(12e6, Duration::ZERO);
            for ms in (step..=30_000).step_by(step as usize) {
                rate.update(Some(4_000_000), Duration::from_millis(ms));
            }
            rate.bits_per_second
        };
        assert!((after_30_s(100) - after_30_s(5_000)).abs() < 1.0);
    }

    /// Keep asking until the background thread has answered.
    fn eventually(what: impl Fn() -> bool) {
        let began = Instant::now();
        while !what() {
            assert!(began.elapsed() < PATIENT, "never happened");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn remembers_the_answer_and_asks_again_after_a_few_seconds() {
        let clock = Arc::new(ManualClock::new());
        let (free, asked) = (Arc::new(AtomicU64::new(7)), Arc::new(AtomicUsize::new(0)));
        let (f, a) = (free.clone(), asked.clone());
        let ask: FreeSpace = Arc::new(move |_| {
            a.fetch_add(1, Ordering::SeqCst);
            Some(f.load(Ordering::SeqCst))
        });
        let disk = DiskWatch::new(ask, clock.clone());
        assert_eq!(disk.free(), None, "nothing to watch yet");
        let root = tempfile::tempdir().unwrap();
        disk.watch(root.path());
        eventually(|| disk.free() == Some(7));

        free.store(5, Ordering::SeqCst);
        for _ in 0..100 {
            disk.watch(root.path());
            assert_eq!(disk.free(), Some(7));
        }
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        clock.advance(REFRESH);
        assert_eq!(disk.free(), Some(7), "the old answer, without waiting");
        eventually(|| disk.free() == Some(5));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_disk_that_hangs_holds_nothing_up() {
        let clock = Arc::new(ManualClock::new());
        let (wake, asleep) = mpsc::channel::<u64>();
        let asleep = Mutex::new(asleep);
        let asked = Arc::new(AtomicUsize::new(0));
        let a = asked.clone();
        let ask: FreeSpace = Arc::new(move |_| {
            a.fetch_add(1, Ordering::SeqCst);
            asleep.lock().unwrap().recv().ok()
        });
        let disk = DiskWatch::new(ask, clock.clone());
        let root = tempfile::tempdir().unwrap();
        disk.watch(root.path());
        wake.send(GB).unwrap();
        eventually(|| disk.free() == Some(GB));

        // From here on it's asleep.
        clock.advance(REFRESH);
        for _ in 0..100 {
            assert_eq!(disk.free(), Some(GB));
        }
        clock.advance(FORGET);
        assert_eq!(disk.free(), None, "too old to go by");
        assert!(!disk.is_full(Duration::from_millis(20)), "slow isn't full");
        eventually(|| asked.load(Ordering::SeqCst) == 2);
        wake.send(3).unwrap();
        eventually(|| disk.free() == Some(3));
        assert_eq!(asked.load(Ordering::SeqCst), 2, "one thread at a time");
    }

    #[test]
    fn a_late_answer_about_another_disk_is_ignored() {
        let (slow, fast) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (wake, asleep) = mpsc::channel::<()>();
        let (answered, done) = mpsc::channel::<()>();
        let asleep = Mutex::new((asleep, answered));
        let slow_path = slow.path().to_path_buf();
        let ask: FreeSpace = Arc::new(move |folder| {
            if folder != slow_path {
                return Some(2);
            }
            let both = asleep.lock().unwrap();
            both.0.recv().unwrap();
            both.1.send(()).unwrap();
            Some(1)
        });
        let disk = DiskWatch::new(ask, Arc::new(ManualClock::new()));
        disk.watch(slow.path());
        disk.watch(fast.path());
        eventually(|| disk.free() == Some(2));
        wake.send(()).unwrap();
        done.recv().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(disk.free(), Some(2));
    }

    #[test]
    fn full_is_checked_again_in_case_something_was_deleted() {
        let free = Arc::new(AtomicU64::new(NO_ROOM - 1));
        let f = free.clone();
        let ask: FreeSpace = Arc::new(move |_| Some(f.load(Ordering::SeqCst)));
        let disk = DiskWatch::new(ask, Arc::new(ManualClock::new()));
        disk.watch(tempfile::tempdir().unwrap().path());
        assert!(disk.is_full(PATIENT));
        free.store(NO_ROOM, Ordering::SeqCst);
        assert!(!disk.is_full(PATIENT));
    }

    #[test]
    fn unknown_is_not_full() {
        let disk = DiskWatch::new(Arc::new(|_| None), MonotonicClock::shared());
        disk.watch(Path::new("/"));
        assert!(!disk.is_full(PATIENT));
        assert_eq!(disk.free(), None);
    }

    #[test]
    fn a_missing_folder_counts_as_the_nearest_one_above() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        assert_eq!(nearest_existing(root).as_deref(), Some(root));
        let deep = root.join("not/there/yet");
        assert_eq!(nearest_existing(&deep).as_deref(), Some(root));
        let relative = nearest_existing(Path::new("no-such-folder/x"));
        assert_eq!(relative.as_deref(), Some(Path::new(".")));
    }

    #[test]
    fn an_unplugged_drive_is_unknown_rather_than_the_macs_own_disk() {
        let unplugged = Path::new("/Volumes/No such Tinybooth drive/Podcast");
        if cfg!(target_os = "macos") {
            assert_eq!(nearest_existing(unplugged), None);
        }
    }
}
