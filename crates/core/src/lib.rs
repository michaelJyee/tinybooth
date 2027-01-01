//! # tinybooth-core
//!
//! The platform-independent heart of Tinybooth. Nothing in this crate talks to
//! real hardware: it defines *what* a recording is, and leaves *how* to capture
//! from a camera, microphone or screen to a [`Backend`] implementation living in
//! another crate (`tinybooth-macos`, `tinybooth-audio`, ...).
//!
//! The main pieces:
//!
//! | Module        | What it does                                                     |
//! |---------------|------------------------------------------------------------------|
//! | [`device`]    | Describes a capture device (camera / microphone / screen).       |
//! | [`backend`]   | The [`Backend`] and [`Source`] traits every platform implements.  |
//! | [`clock`]     | One shared monotonic clock so every track can be lined up.       |
//! | [`selection`] | Turns `cam:0`, `mic:usb`, `screen` into concrete devices.        |
//! | [`naming`]    | Session folder and per-track file names.                         |
//! | [`session`]   | Starts/stops all recorders together, writes the manifest.        |
//! | [`manifest`]  | The `session.json` written next to the media files.              |
//! | [`level`]     | Audio level metering helpers (for the VU meters).                |
//! | [`health`]    | Green/yellow/red: is each input delivering data on time?         |
//! | [`disk`]      | How much recording time still fits on the disk.                  |
//! | [`preview`]   | Small JPEG previews of cameras.                                   |
//! | [`profile`]   | Saved setups: which inputs, their names, the output folder.      |
//! | [`studio`]    | A thread-safe "recording desk" used by the CLI and the app.      |
//! | [`fake`]      | An in-memory backend used by tests and `TINYBOOTH_FAKE=1`.        |
//!
//! See `docs/ARCHITECTURE.md` at the repository root for a guided tour.

pub mod backend;
pub mod clock;
pub mod device;
pub mod disk;
pub mod error;
pub mod fake;
pub mod health;
pub mod level;
pub mod manifest;
pub mod naming;
pub mod preview;
pub mod profile;
pub mod selection;
pub mod session;
pub mod studio;

pub use backend::{Backend, CompositeBackend, Permission, RecordContext, Source, TrackStats, WindowShape};
pub use clock::{Clock, ManualClock, MonotonicClock, SharedClock};
pub use device::{DeviceInfo, DeviceKind, FRAME_SIZES, FrameSize, VideoMode};
pub use disk::{DiskLevel, DiskStatus};
pub use error::{Error, Result};
pub use health::{Health, HealthLevel, HealthMeter, SoundWarning};
pub use manifest::{SessionManifest, TrackEntry};
pub use preview::{Preview, PreviewSlot};
pub use profile::{Profile, ProfileStore};
pub use selection::Selector;
pub use session::{ActiveSession, SessionReport};
pub use studio::{Status, Studio, TrackStatus};

/// The version of Tinybooth, recorded in every `session.json`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
