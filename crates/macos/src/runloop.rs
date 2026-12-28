//! Keeping the main thread responsive in command-line programs.
//!
//! Some macOS callbacks (permission prompts, some capture notifications) are
//! delivered on the *main* thread's run loop. A GUI app runs that loop
//! automatically; a command-line tool must do it itself. [`run_until`] spins
//! the main run loop until a condition becomes true, so the CLI does its
//! recording work on a background thread and calls this on the main thread.

use std::time::{Duration, Instant};

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};

/// Run the current thread's run loop until `done()` returns true.
pub fn run_until(done: impl Fn() -> bool) {
    let run_loop = NSRunLoop::currentRunLoop();
    while !done() {
        autoreleasepool(|_| {
            let began = Instant::now();
            let until = NSDate::dateWithTimeIntervalSinceNow(0.05);
            // SAFETY: reading an immutable constant exported by Foundation.
            let mode = unsafe { NSDefaultRunLoopMode };
            run_loop.runMode_beforeDate(mode, &until);
            // With nothing scheduled, the run loop returns immediately; don't
            // burn a CPU core spinning.
            if began.elapsed() < Duration::from_millis(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }
}
