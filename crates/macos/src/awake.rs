//! Keeping the Mac awake while recording.
//!
//! macOS lets a program ask for this with a *power assertion*: "someone needs
//! the Mac, don't go to sleep just because nobody touches it". The assertion
//! counts until it's released, or until the program ends (even in a crash).
//! `pmset -g assertions` in Terminal lists the current ones.
//!
//! It only prevents sleeping from being idle. Closing the lid, choosing
//! Sleep, or an empty battery still puts the Mac to sleep.

use objc2_core_foundation::CFString;

type IOPMAssertionID = u32;
const LEVEL_ON: u32 = 255; // kIOPMAssertionLevelOn

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: *const CFString,
        level: u32,
        name: *const CFString,
        id: *mut IOPMAssertionID,
    ) -> i32;
    fn IOPMAssertionRelease(id: IOPMAssertionID) -> i32;
}

/// The Mac stays awake until this is dropped.
#[derive(Debug)]
pub struct Awake(IOPMAssertionID);

impl Awake {
    /// Keep the Mac awake and, if `display`, its display on too. `None` if
    /// macOS refuses.
    pub fn new(display: bool) -> Option<Self> {
        // Keeping the display on keeps the Mac awake as well.
        let kind = CFString::from_str(if display {
            "PreventUserIdleDisplaySleep"
        } else {
            "PreventUserIdleSystemSleep"
        });
        let name = CFString::from_str("Tinybooth is recording");
        let mut id = 0;
        // SAFETY: both strings live through the call (macOS keeps its own
        // copies), and `id` is a valid place for the result.
        let result = unsafe { IOPMAssertionCreateWithName(&*kind, LEVEL_ON, &*name, &mut id) };
        (result == 0).then_some(Awake(id))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: the id came from IOPMAssertionCreateWithName and is
        // released only here.
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The assertions this process holds, as macOS lists them.
    fn held() -> String {
        let out = std::process::Command::new("pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        let ours = format!("pid {}(", std::process::id());
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.contains(&ours))
            .collect::<Vec<_>>()
            .join("\n")
    }

    // One test, as the assertions belong to the whole process.
    #[test]
    fn macos_is_kept_awake_until_dropped() {
        assert_eq!(held(), "");
        let awake = Awake::new(false).unwrap();
        let list = held();
        assert!(list.contains("PreventUserIdleSystemSleep"), "{list}");
        assert!(list.contains("Tinybooth is recording"), "{list}");
        assert!(!list.contains("DisplaySleep"), "the display may turn off: {list}");
        drop(awake);
        assert_eq!(held(), "");

        let awake = Awake::new(true).unwrap();
        let list = held();
        assert!(list.contains("PreventUserIdleDisplaySleep"), "{list}");
        drop(awake);
        assert_eq!(held(), "");
    }
}
