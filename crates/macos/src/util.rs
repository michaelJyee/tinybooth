//! Small helpers shared by the camera and screen recorders.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use objc2_foundation::NSError;
use tinybooth_core::SharedClock;

/// Wrapper that lets a value cross a thread boundary.
///
/// Apple's object types are conservatively marked "not `Send`" in Rust. We use
/// this only to hand an object from a completion handler to the one thread
/// that will own it from then on, which is safe.
pub(crate) struct AssertSend<T>(pub T);
// SAFETY: see the type docs — ownership is transferred, never shared.
unsafe impl<T> Send for AssertSend<T> {}

/// Readable text for an `NSError`.
pub(crate) fn describe(error: &NSError) -> String {
    error.localizedDescription().to_string()
}

/// What a recording delegate has observed so far.
#[derive(Debug, Default, Clone)]
pub(crate) struct Events {
    /// Clock reading when the first media was written.
    pub started: Option<Duration>,
    /// `Some(None)` = finished fine, `Some(Some(msg))` = finished with error.
    pub finished: Option<Option<String>>,
}

/// State shared between a delegate (called by macOS on its own queue) and
/// the recorder thread waiting for it.
#[derive(Debug)]
pub(crate) struct RecState {
    clock: SharedClock,
    events: Mutex<Events>,
    changed: Condvar,
}

impl RecState {
    pub fn new(clock: SharedClock) -> Self {
        RecState {
            clock,
            events: Mutex::new(Events::default()),
            changed: Condvar::new(),
        }
    }

    pub fn mark_started(&self) {
        let now = self.clock.now();
        let mut e = self.events.lock().unwrap();
        e.started.get_or_insert(now);
        self.changed.notify_all();
    }

    pub fn mark_finished(&self, error: Option<String>) {
        let mut e = self.events.lock().unwrap();
        e.finished.get_or_insert(error);
        self.changed.notify_all();
    }

    /// The events so far, without waiting.
    pub fn peek(&self) -> Events {
        self.events.lock().unwrap().clone()
    }

    /// Wait until `done(events)` is true or `timeout` passes. Returns the
    /// latest events either way.
    pub fn wait(&self, timeout: Duration, done: impl Fn(&Events) -> bool) -> Events {
        let deadline = Instant::now() + timeout;
        let mut e = self.events.lock().unwrap();
        while !done(&e) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            e = self.changed.wait_timeout(e, left).unwrap().0;
        }
        e.clone()
    }

    pub fn now(&self) -> Duration {
        self.clock.now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tinybooth_core::{ManualClock, MonotonicClock};

    #[test]
    fn wait_returns_once_event_arrives() {
        let state = Arc::new(RecState::new(MonotonicClock::shared()));
        let s = state.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            s.mark_started();
        });
        let e = state.wait(Duration::from_secs(5), |e| e.started.is_some());
        assert!(e.started.is_some());
    }

    #[test]
    fn wait_times_out() {
        let state = RecState::new(MonotonicClock::shared());
        let begun = Instant::now();
        let e = state.wait(Duration::from_millis(50), |e| e.finished.is_some());
        assert!(e.finished.is_none());
        assert!(begun.elapsed() >= Duration::from_millis(50));
    }

    #[test]
    fn first_start_and_finish_win() {
        let clock = Arc::new(ManualClock::new());
        let state = RecState::new(clock.clone());
        clock.set(Duration::from_secs(1));
        state.mark_started();
        clock.set(Duration::from_secs(2));
        state.mark_started();
        state.mark_finished(None);
        state.mark_finished(Some("late".into()));
        let e = state.peek();
        assert_eq!(e.started, Some(Duration::from_secs(1)));
        assert_eq!(e.finished, Some(None));
    }
}
