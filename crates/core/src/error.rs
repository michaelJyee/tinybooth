//! One error type for the whole project.
//!
//! Every fallible function returns [`Result<T>`], which is shorthand for
//! `std::result::Result<T, Error>`. Messages are written for the person using
//! the app, not for programmers: they say what went wrong *and* what to do.

use std::path::PathBuf;

use crate::device::DeviceKind;

/// Everything that can go wrong while listing devices or recording.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("nothing to record: pick at least one camera, microphone or screen")]
    NothingSelected,

    #[error("`{input}` is not a valid source ({reason}). Try e.g. `cam:0`, `mic:1`, `screen`, `cam:all`")]
    BadSelector { input: String, reason: String },

    #[error("no {kind} matches `{query}`. Run `tinybooth devices` to see what is connected")]
    NoMatch { kind: DeviceKind, query: String },

    #[error("`{query}` matches more than one {kind} ({candidates}); use the number instead")]
    Ambiguous {
        kind: DeviceKind,
        query: String,
        candidates: String,
    },

    #[error("a recording is already running")]
    AlreadyRecording,

    #[error("nothing is being recorded")]
    NotRecording,

    #[error("{kind} access is {state}. {hint}")]
    PermissionDenied {
        kind: DeviceKind,
        state: String,
        hint: String,
    },

    /// A specific device failed (couldn't open, start or stop).
    #[error("{label} ({name}): {message}")]
    Device {
        label: String,
        name: String,
        message: String,
    },

    /// A platform backend failed in a way not tied to one device.
    #[error("{0}")]
    Backend(String),

    /// Something about a profile (missing, name taken, unreadable, ...).
    #[error("{0}")]
    Profile(String),

    /// Not even a few seconds would fit.
    #[error(
        "there is no room left to record in {folder}: the disk is full. Free up some space, or save to another disk"
    )]
    DiskFull { folder: PathBuf },

    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("could not read session manifest: {0}")]
    Manifest(#[from] serde_json::Error),
}

impl Error {
    /// Convenience constructor for [`Error::Io`].
    pub fn io(action: &'static str, path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io {
            action,
            path: path.into(),
            source,
        }
    }

    /// Convenience constructor for [`Error::Device`].
    pub fn device(device: &crate::device::DeviceInfo, message: impl std::fmt::Display) -> Self {
        Error::Device {
            label: device.label(),
            name: device.name.clone(),
            message: message.to_string(),
        }
    }
}

/// Shorthand used throughout the project.
pub type Result<T> = std::result::Result<T, Error>;
