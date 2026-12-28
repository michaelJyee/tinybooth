//! The shared clock.
//!
//! Every track is a separate file, so an editor needs to know *when* each one
//! started relative to the others. Tinybooth hands the same [`Clock`] to every
//! recorder; each recorder asks it "what time is it?" the moment its first
//! frame/sample actually arrives. Those readings end up in `session.json`.
//!
//! Times are a [`Duration`] since an arbitrary starting point — only the
//! differences between readings matter.

use std::fmt::Debug;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Something that tells the time. Must be monotonic (never goes backwards).
///
/// `Send + Sync` means one clock can be shared by many threads at once, which
/// is exactly what happens: each recorder runs on its own thread.
pub trait Clock: Send + Sync + Debug {
    fn now(&self) -> Duration;
}

/// A clock shared between threads. `Arc` = "atomically reference counted":
/// cloning it is cheap and every clone points at the same clock.
pub type SharedClock = Arc<dyn Clock>;

/// The real clock: wraps the operating system's monotonic timer.
#[derive(Debug)]
pub struct MonotonicClock {
    origin: Instant,
}

impl MonotonicClock {
    pub fn new() -> Self {
        MonotonicClock {
            origin: Instant::now(),
        }
    }

    /// A ready-to-share instance.
    pub fn shared() -> SharedClock {
        Arc::new(MonotonicClock::new())
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}

/// A clock that only moves when told to. Used in tests to make timing exact.
#[derive(Debug, Default)]
pub struct ManualClock {
    nanos: AtomicU64,
}

impl ManualClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Move the clock forward.
    pub fn advance(&self, by: Duration) {
        self.nanos.fetch_add(by.as_nanos() as u64, Ordering::SeqCst);
    }

    /// Jump to an absolute reading.
    pub fn set(&self, to: Duration) {
        self.nanos.store(to.as_nanos() as u64, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        Duration::from_nanos(self.nanos.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotonic_clock_never_goes_backwards() {
        let clock = MonotonicClock::new();
        let mut last = clock.now();
        for _ in 0..1000 {
            let now = clock.now();
            assert!(now >= last);
            last = now;
        }
    }

    #[test]
    fn manual_clock_moves_only_when_told() {
        let clock = ManualClock::new();
        assert_eq!(clock.now(), Duration::ZERO);
        clock.advance(Duration::from_millis(250));
        assert_eq!(clock.now(), Duration::from_millis(250));
        clock.set(Duration::from_secs(3));
        assert_eq!(clock.now(), Duration::from_secs(3));
    }

    #[test]
    fn shared_clock_is_one_clock() {
        let clock = Arc::new(ManualClock::new());
        let shared: SharedClock = clock.clone();
        let other = shared.clone();
        clock.advance(Duration::from_secs(1));
        assert_eq!(shared.now(), other.now());
        assert_eq!(other.now(), Duration::from_secs(1));
    }

    #[test]
    fn shared_clock_works_across_threads() {
        let clock = MonotonicClock::shared();
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let c = clock.clone();
                std::thread::spawn(move || c.now())
            })
            .collect();
        for h in handles {
            assert!(h.join().unwrap() <= clock.now());
        }
    }
}
