//! Input health: is each device delivering data as fast as it should?
//!
//! Every open source owns a [`HealthMeter`]. The capture code calls cheap,
//! lock-free methods on it as data arrives:
//!
//! * [`HealthMeter::frames`]: "n video frames / audio sample-frames arrived";
//! * [`HealthMeter::add_bytes`] / [`HealthMeter::set_bytes`]: data volume;
//! * [`HealthMeter::dropped`]: "a gap was detected, this much media is missing";
//! * [`HealthMeter::set_backlog`]: how far the disk writer is behind;
//! * [`HealthMeter::fail`]: the device reported an error.
//!
//! The UI asks for a [`HealthMeter::snapshot`] a few times a second and gets
//! a traffic light ([`HealthLevel`]) plus the numbers behind it.
//!
//! Gaps are found with a [`GapDetector`]: each frame or audio buffer has a
//! timestamp, and if the next one starts noticeably later than the previous
//! one ended, data went missing somewhere between the device and us (USB
//! bandwidth, a busy system, a loose cable…).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

use crate::clock::SharedClock;

/// A drop makes the light red for this long…
pub const RED_HOLD: Duration = Duration::from_secs(3);
/// …and then yellow for this long, so a brief glitch is still noticed.
pub const YELLOW_HOLD: Duration = Duration::from_secs(10);
/// Below this share of the expected rate, a source is "struggling".
pub const SLOW_RATIO: f32 = 0.9;
/// More queued buffers than this means the disk can't keep up.
pub const BACKLOG_LIMIT: u64 = 50;
/// Rates are measured over windows at least this long.
pub const WINDOW: Duration = Duration::from_secs(1);
/// No data for this long (when data is expected) means the signal is lost.
pub const SILENCE_LIMIT: Duration = Duration::from_secs(2);

/// The traffic light.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HealthLevel {
    /// Not enough information yet (just opened, or not running).
    Unknown,
    /// Green: data arrives at the expected rate.
    Good,
    /// Yellow: running slow, writer falling behind, or recovering from a drop.
    Struggling,
    /// Red: data was lost in the last few seconds, or the device failed.
    Dropping,
}

/// Health of one source at one moment.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Health {
    pub level: HealthLevel,
    /// Measured frames per second (video) or sample-frames per second (audio).
    pub rate: Option<f32>,
    /// What `rate` should be, if known.
    pub expected_rate: Option<f32>,
    /// The most frames per second this source records, for sources without a
    /// steady rate: a screen only sends a frame when something on it changes.
    /// For display only; it doesn't affect `level`.
    pub max_rate: Option<f32>,
    /// Measured data rate in bits per second.
    pub bits_per_second: Option<u64>,
    /// Number of gaps detected since the source was opened.
    pub dropouts: u64,
    /// Total media lost in those gaps, in milliseconds.
    pub lost_ms: f64,
    /// Why the light isn't green, in a few words.
    pub reason: Option<String>,
}

impl Health {
    pub fn unknown() -> Self {
        Health {
            level: HealthLevel::Unknown,
            rate: None,
            expected_rate: None,
            max_rate: None,
            bits_per_second: None,
            dropouts: 0,
            lost_ms: 0.0,
            reason: None,
        }
    }
}

impl Default for Health {
    fn default() -> Self {
        Self::unknown()
    }
}

/// Everything [`classify`] looks at. Separate from the meter so the rules
/// can be tested directly.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Observation {
    pub error: Option<String>,
    /// Time since the last detected gap.
    pub since_last_drop: Option<Duration>,
    /// Measured rate over the last window, if a window has completed.
    pub rate: Option<f32>,
    pub expected_rate: Option<f32>,
    pub backlog: u64,
    /// Time since data last arrived, if any ever did.
    pub since_last_data: Option<Duration>,
    /// Time since the meter was created.
    pub age: Duration,
}

/// The rules that turn an [`Observation`] into a traffic light.
pub fn classify(o: &Observation) -> (HealthLevel, Option<String>) {
    use HealthLevel::*;
    if let Some(e) = &o.error {
        return (Dropping, Some(e.clone()));
    }
    if matches!(o.since_last_drop, Some(t) if t < RED_HOLD) {
        return (Dropping, Some("data lost".into()));
    }
    if o.expected_rate.is_some() {
        match o.since_last_data {
            None if o.age >= SILENCE_LIMIT => return (Dropping, Some("no signal".into())),
            Some(t) if t >= SILENCE_LIMIT => return (Dropping, Some("no signal".into())),
            _ => {}
        }
    }
    if o.backlog > BACKLOG_LIMIT {
        return (Struggling, Some("disk is falling behind".into()));
    }
    if let (Some(rate), Some(expected)) = (o.rate, o.expected_rate) {
        if expected > 0.0 && rate < expected * SLOW_RATIO {
            return (
                Struggling,
                Some(format!("running slow ({rate:.0} of {expected:.0}/s)")),
            );
        }
    }
    if matches!(o.since_last_drop, Some(t) if t < YELLOW_HOLD) {
        return (Struggling, Some("recovering from a drop".into()));
    }
    if o.rate.is_none() && o.expected_rate.is_some() {
        return (Unknown, None); // still measuring
    }
    (Good, None)
}

/// Finds gaps in a stream of timestamped chunks (video frames or audio
/// buffers).
#[derive(Clone, Debug)]
pub struct GapDetector {
    tolerance: Duration,
    expected_next: Option<Duration>,
}

impl GapDetector {
    /// `tolerance`: how late a chunk may start before it counts as a gap.
    /// Use about half a frame for video, a few milliseconds for audio.
    pub fn new(tolerance: Duration) -> Self {
        GapDetector {
            tolerance,
            expected_next: None,
        }
    }

    /// Feed one chunk starting at `start` and lasting `length`. Returns the
    /// size of the gap before it, if there was one.
    pub fn observe(&mut self, start: Duration, length: Duration) -> Option<Duration> {
        let gap = self
            .expected_next
            .and_then(|expected| start.checked_sub(expected))
            .filter(|gap| *gap > self.tolerance);
        // Never move backwards (a duplicate or reordered chunk is not a gap).
        let end = start + length;
        self.expected_next = Some(self.expected_next.map_or(end, |e| e.max(end)));
        gap
    }

    /// Forget the previous chunk (e.g. after a pause).
    pub fn reset(&mut self) {
        self.expected_next = None;
    }
}

#[derive(Debug)]
struct Inner {
    clock: SharedClock,
    created: Duration,
    frames: AtomicU64,
    bytes: AtomicU64,
    dropouts: AtomicU64,
    lost_ns: AtomicU64,
    /// Clock reading (ns) of the last drop, `u64::MAX` = never.
    last_drop: AtomicU64,
    /// Clock reading (ns) of the last data, `u64::MAX` = never.
    last_data: AtomicU64,
    backlog: AtomicU64,
    /// `f32` bits; 0 = unknown.
    expected_rate: AtomicU64,
    /// `f32` bits; 0 = not set.
    max_rate: AtomicU64,
    error: Mutex<Option<String>>,
    window: Mutex<Window>,
}

#[derive(Debug, Default)]
struct Window {
    started: Duration,
    frames: u64,
    bytes: u64,
    rate: Option<f32>,
    bits_per_second: Option<u64>,
}

const NEVER: u64 = u64::MAX;

/// A shared, lock-free health counter for one source. Cloning gives another
/// handle to the same meter. See the [module docs](self).
#[derive(Clone, Debug)]
pub struct HealthMeter(Arc<Inner>);

impl HealthMeter {
    pub fn new(clock: SharedClock) -> Self {
        let created = clock.now();
        HealthMeter(Arc::new(Inner {
            clock,
            created,
            frames: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            dropouts: AtomicU64::new(0),
            lost_ns: AtomicU64::new(0),
            last_drop: AtomicU64::new(NEVER),
            last_data: AtomicU64::new(NEVER),
            backlog: AtomicU64::new(0),
            expected_rate: AtomicU64::new(0),
            max_rate: AtomicU64::new(0),
            error: Mutex::new(None),
            window: Mutex::new(Window {
                started: created,
                ..Window::default()
            }),
        }))
    }

    fn now_ns(&self) -> u64 {
        self.0.clock.now().as_nanos() as u64
    }

    /// The rate data should arrive at (frames/s for video, Hz for audio).
    pub fn set_expected_rate(&self, rate: f32) {
        self.0
            .expected_rate
            .store(rate.to_bits() as u64, Ordering::Relaxed);
    }

    /// The most frames per second this source records (see [`Health::max_rate`]).
    pub fn set_max_rate(&self, rate: f32) {
        self.0.max_rate.store(rate.to_bits() as u64, Ordering::Relaxed);
    }

    /// `n` frames (or audio sample-frames) arrived.
    pub fn frames(&self, n: u64) {
        self.0.frames.fetch_add(n, Ordering::Relaxed);
        self.0.last_data.store(self.now_ns(), Ordering::Relaxed);
    }

    /// `n` more bytes of data arrived.
    pub fn add_bytes(&self, n: u64) {
        self.0.bytes.fetch_add(n, Ordering::Relaxed);
    }

    /// The total so far is `n` bytes (e.g. the size of the file being written).
    pub fn set_bytes(&self, n: u64) {
        self.0.bytes.store(n, Ordering::Relaxed);
    }

    /// A gap was detected; `lost` worth of media is missing.
    pub fn dropped(&self, lost: Duration) {
        self.0.dropouts.fetch_add(1, Ordering::Relaxed);
        self.0
            .lost_ns
            .fetch_add(lost.as_nanos() as u64, Ordering::Relaxed);
        self.0.last_drop.store(self.now_ns(), Ordering::Relaxed);
    }

    /// How many chunks are waiting to be written to disk.
    pub fn set_backlog(&self, n: u64) {
        self.0.backlog.store(n, Ordering::Relaxed);
    }

    /// The device reported an error.
    pub fn fail(&self, message: impl Into<String>) {
        let mut slot = self.0.error.lock().unwrap_or_else(|p| p.into_inner());
        slot.get_or_insert_with(|| message.into());
    }

    /// Number of dropouts and total lost media so far.
    pub fn losses(&self) -> (u64, Duration) {
        (
            self.0.dropouts.load(Ordering::Relaxed),
            Duration::from_nanos(self.0.lost_ns.load(Ordering::Relaxed)),
        )
    }

    /// Current health. Cheap; call it as often as the UI refreshes.
    pub fn snapshot(&self) -> Health {
        let inner = &self.0;
        let now = inner.clock.now();
        let since = |at: &AtomicU64| match at.load(Ordering::Relaxed) {
            NEVER => None,
            ns => Some(now.saturating_sub(Duration::from_nanos(ns))),
        };

        let (rate, bits_per_second) = {
            let mut w = inner.window.lock().unwrap_or_else(|p| p.into_inner());
            let elapsed = now.saturating_sub(w.started);
            if elapsed >= WINDOW {
                let frames = inner.frames.load(Ordering::Relaxed);
                let bytes = inner.bytes.load(Ordering::Relaxed);
                let secs = elapsed.as_secs_f64();
                w.rate = Some((frames.saturating_sub(w.frames) as f64 / secs) as f32);
                let new_bytes = bytes.saturating_sub(w.bytes);
                w.bits_per_second = (bytes > 0).then_some((new_bytes as f64 * 8.0 / secs) as u64);
                w.started = now;
                w.frames = frames;
                w.bytes = bytes;
            }
            (w.rate, w.bits_per_second)
        };

        let known =
            |rate: &AtomicU64| Some(f32::from_bits(rate.load(Ordering::Relaxed) as u32)).filter(|r| *r > 0.0);
        let expected_rate = known(&inner.expected_rate);
        let observation = Observation {
            error: inner.error.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            since_last_drop: since(&inner.last_drop),
            rate: rate.filter(|_| inner.frames.load(Ordering::Relaxed) > 0 || expected_rate.is_some()),
            expected_rate,
            backlog: inner.backlog.load(Ordering::Relaxed),
            since_last_data: since(&inner.last_data),
            age: now.saturating_sub(inner.created),
        };
        let (level, reason) = classify(&observation);
        let (dropouts, lost) = self.losses();
        Health {
            level,
            rate: observation.rate,
            expected_rate,
            max_rate: known(&inner.max_rate),
            bits_per_second,
            dropouts,
            lost_ms: lost.as_secs_f64() * 1000.0,
            reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn healthy() -> Observation {
        Observation {
            rate: Some(30.0),
            expected_rate: Some(30.0),
            since_last_data: Some(ms(10)),
            age: ms(5000),
            ..Observation::default()
        }
    }

    #[test]
    fn classify_green_when_on_rate() {
        assert_eq!(classify(&healthy()), (HealthLevel::Good, None));
    }

    #[test]
    fn classify_red_on_error_or_recent_drop() {
        let o = Observation {
            error: Some("unplugged".into()),
            ..healthy()
        };
        assert_eq!(classify(&o), (HealthLevel::Dropping, Some("unplugged".into())));
        let o = Observation {
            since_last_drop: Some(ms(500)),
            ..healthy()
        };
        assert_eq!(classify(&o).0, HealthLevel::Dropping);
    }

    #[test]
    fn classify_yellow_while_recovering_then_green() {
        let o = |t| Observation {
            since_last_drop: Some(t),
            ..healthy()
        };
        assert_eq!(classify(&o(RED_HOLD + ms(1))).0, HealthLevel::Struggling);
        assert_eq!(classify(&o(YELLOW_HOLD + ms(1))).0, HealthLevel::Good);
    }

    #[test]
    fn classify_yellow_when_slow_or_backlogged() {
        let slow = Observation {
            rate: Some(24.0),
            ..healthy()
        };
        let (level, reason) = classify(&slow);
        assert_eq!(level, HealthLevel::Struggling);
        assert_eq!(reason.unwrap(), "running slow (24 of 30/s)");

        let barely = Observation {
            rate: Some(28.0),
            ..healthy()
        };
        assert_eq!(classify(&barely).0, HealthLevel::Good, "within 10% is fine");

        let backlog = Observation {
            backlog: BACKLOG_LIMIT + 1,
            ..healthy()
        };
        assert_eq!(classify(&backlog).0, HealthLevel::Struggling);
    }

    #[test]
    fn classify_red_when_signal_stops() {
        let stopped = Observation {
            since_last_data: Some(SILENCE_LIMIT),
            ..healthy()
        };
        assert_eq!(
            classify(&stopped),
            (HealthLevel::Dropping, Some("no signal".into()))
        );
        let never_started = Observation {
            since_last_data: None,
            rate: None,
            age: SILENCE_LIMIT,
            ..healthy()
        };
        assert_eq!(classify(&never_started).0, HealthLevel::Dropping);
    }

    #[test]
    fn classify_unknown_while_measuring() {
        let fresh = Observation {
            rate: None,
            since_last_data: None,
            age: ms(100),
            ..healthy()
        };
        assert_eq!(classify(&fresh).0, HealthLevel::Unknown);
    }

    #[test]
    fn classify_good_without_expected_rate() {
        // Screens: no fixed frame rate, so only errors/drops matter.
        let o = Observation {
            expected_rate: None,
            rate: None,
            since_last_data: None,
            ..healthy()
        };
        assert_eq!(classify(&o).0, HealthLevel::Good);
    }

    #[test]
    fn gap_detector_finds_missing_frames() {
        let frame = ms(33);
        let mut d = GapDetector::new(ms(16));
        assert_eq!(d.observe(ms(0), frame), None);
        assert_eq!(d.observe(ms(33), frame), None);
        assert_eq!(d.observe(ms(70), frame), None, "small jitter is tolerated");
        assert_eq!(d.observe(ms(203), frame), Some(ms(100)), "three frames missing");
        assert_eq!(d.observe(ms(236), frame), None);
    }

    #[test]
    fn gap_detector_ignores_duplicates_and_resets() {
        let mut d = GapDetector::new(ms(5));
        d.observe(ms(100), ms(10));
        assert_eq!(d.observe(ms(100), ms(10)), None, "same chunk twice");
        assert_eq!(d.observe(ms(95), ms(10)), None, "out of order");
        d.reset();
        assert_eq!(d.observe(ms(5000), ms(10)), None, "no gap right after reset");
    }

    #[test]
    fn meter_measures_rate_and_bitrate_over_a_window() {
        let clock = Arc::new(ManualClock::new());
        let meter = HealthMeter::new(clock.clone());
        meter.set_expected_rate(30.0);
        for _ in 0..30 {
            clock.advance(ms(33));
            meter.frames(1);
            meter.add_bytes(1000);
        }
        clock.set(ms(1000));
        let h = meter.snapshot();
        assert_eq!(h.level, HealthLevel::Good);
        assert_eq!(h.rate, Some(30.0));
        assert_eq!(h.bits_per_second, Some(240_000));
    }

    #[test]
    fn max_rate_is_reported_but_never_makes_a_still_screen_struggle() {
        let clock = Arc::new(ManualClock::new());
        let meter = HealthMeter::new(clock.clone());
        meter.set_max_rate(30.0);
        clock.set(ms(5000)); // no frames at all: nothing on the screen changed
        let h = meter.snapshot();
        assert_eq!(h.level, HealthLevel::Good);
        assert_eq!((h.rate, h.max_rate), (None, Some(30.0)));
    }

    #[test]
    fn meter_turns_red_then_yellow_then_green_after_a_drop() {
        let clock = Arc::new(ManualClock::new());
        let meter = HealthMeter::new(clock.clone());
        meter.set_expected_rate(10.0);
        let tick = |meter: &HealthMeter| {
            for _ in 0..10 {
                clock.advance(ms(100));
                meter.frames(1);
            }
            meter.snapshot()
        };
        assert_eq!(tick(&meter).level, HealthLevel::Good);
        meter.dropped(ms(200));
        assert_eq!(meter.snapshot().level, HealthLevel::Dropping);
        for _ in 0..3 {
            tick(&meter);
        }
        let h = tick(&meter);
        assert_eq!(h.level, HealthLevel::Struggling, "{h:?}");
        assert_eq!(h.dropouts, 1);
        assert_eq!(h.lost_ms, 200.0);
        for _ in 0..7 {
            tick(&meter);
        }
        assert_eq!(tick(&meter).level, HealthLevel::Good);
    }

    #[test]
    fn meter_keeps_first_error() {
        let meter = HealthMeter::new(Arc::new(ManualClock::new()));
        meter.fail("first");
        meter.fail("second");
        assert_eq!(meter.snapshot().reason.as_deref(), Some("first"));
    }

    #[test]
    fn set_bytes_handles_a_new_file_starting_at_zero() {
        let clock = Arc::new(ManualClock::new());
        let meter = HealthMeter::new(clock.clone());
        meter.set_bytes(5_000_000);
        clock.advance(WINDOW);
        meter.snapshot();
        meter.set_bytes(1000); // a new recording started
        clock.advance(WINDOW);
        assert_eq!(meter.snapshot().bits_per_second, Some(0), "no underflow");
    }
}
