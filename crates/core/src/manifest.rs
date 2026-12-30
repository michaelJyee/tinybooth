//! `session.json`: the little file that explains a recording folder.
//!
//! It lists every track, which device it came from, and — most importantly —
//! `start_offset_ms`: how long after the session started that track's first
//! frame or sample arrived. To line the tracks up in an editor, shift each one
//! right by its offset (or trim the others by the difference).
//!
//! ```json
//! {
//!   "format_version": 1,
//!   "app_version": "0.1.0",
//!   "started_at": "2026-12-28T14:30:05.123+01:00",
//!   "duration_ms": 61234.5,
//!   "tracks": [
//!     { "label": "cam0", "kind": "camera", "device_name": "FaceTime HD Camera",
//!       "device_id": "...", "file": "cam0-facetime-hd-camera.mov",
//!       "start_offset_ms": 412.7, "end_offset_ms": 61230.1 }
//!   ]
//! }
//! ```

use std::path::Path;

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

use crate::device::DeviceKind;
use crate::error::{Error, Result};

/// File name of the manifest inside each session folder.
pub const FILE_NAME: &str = "session.json";

/// Bumped if the layout ever changes incompatibly.
pub const FORMAT_VERSION: u32 = 1;

/// Contents of `session.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionManifest {
    pub format_version: u32,
    pub app_version: String,
    /// The profile used for this recording, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Wall-clock time the session started, with time zone.
    pub started_at: DateTime<FixedOffset>,
    /// From session start until the last recorder stopped.
    pub duration_ms: f64,
    pub tracks: Vec<TrackEntry>,
}

/// One file in the session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackEntry {
    /// `cam0`, `mic1`, ...
    pub label: String,
    /// The user's name for this input (from the profile), e.g. "Host".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What the user says it shows or hears, e.g. "Wide shot of both hosts".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub kind: DeviceKind,
    pub device_name: String,
    pub device_id: String,
    /// File name relative to the session folder.
    pub file: String,
    /// When the first frame/sample arrived, relative to session start.
    pub start_offset_ms: Option<f64>,
    /// When the track stopped, relative to session start.
    pub end_offset_ms: Option<f64>,
    /// How many times data went missing during the recording (0 = clean).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dropouts: u64,
    /// Total media lost in those dropouts, in milliseconds.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub lost_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Set if this track failed; the other tracks are still fine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_zero_f64(n: &f64) -> bool {
    *n == 0.0
}

impl SessionManifest {
    /// Write `session.json` into `dir` (pretty-printed, so humans can read it).
    pub fn write(&self, dir: &Path) -> Result<()> {
        let path = dir.join(FILE_NAME);
        let json = serde_json::to_string_pretty(self)?;
        // Write to a temp file then rename: a crash can't leave half a file.
        let tmp = dir.join(format!(".{FILE_NAME}.tmp"));
        std::fs::write(&tmp, json + "\n").map_err(|e| Error::io("writing", &tmp, e))?;
        std::fs::rename(&tmp, &path).map_err(|e| Error::io("writing", &path, e))
    }

    /// Read `session.json` from `dir`.
    pub fn read(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE_NAME);
        let text = std::fs::read_to_string(&path).map_err(|e| Error::io("reading", &path, e))?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Tracks that recorded successfully.
    pub fn ok_tracks(&self) -> impl Iterator<Item = &TrackEntry> {
        self.tracks.iter().filter(|t| t.error.is_none())
    }

    /// Largest difference between track start offsets, in milliseconds —
    /// i.e. how far apart the tracks are before alignment.
    pub fn start_spread_ms(&self) -> Option<f64> {
        let offsets: Vec<f64> = self.ok_tracks().filter_map(|t| t.start_offset_ms).collect();
        let min = offsets.iter().copied().reduce(f64::min)?;
        let max = offsets.iter().copied().reduce(f64::max)?;
        Some(max - min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SessionManifest {
        SessionManifest {
            format_version: FORMAT_VERSION,
            app_version: "0.1.0".into(),
            profile: Some("Podcast".into()),
            started_at: DateTime::parse_from_rfc3339("2026-12-28T14:30:05.123+01:00").unwrap(),
            duration_ms: 1500.0,
            tracks: vec![
                TrackEntry {
                    label: "cam0".into(),
                    name: Some("Host".into()),
                    description: Some("Close-up of the host".into()),
                    kind: DeviceKind::Camera,
                    device_name: "Cam".into(),
                    device_id: "c0".into(),
                    file: "cam0-cam.mov".into(),
                    start_offset_ms: Some(120.0),
                    end_offset_ms: Some(1490.0),
                    dropouts: 2,
                    lost_ms: 66.7,
                    note: None,
                    error: None,
                },
                TrackEntry {
                    label: "mic0".into(),
                    name: None,
                    description: None,
                    kind: DeviceKind::Microphone,
                    device_name: "Mic".into(),
                    device_id: "m0".into(),
                    file: "mic0-mic.wav".into(),
                    start_offset_ms: Some(20.5),
                    end_offset_ms: Some(1495.0),
                    dropouts: 0,
                    lost_ms: 0.0,
                    note: Some("48 kHz, 1 ch".into()),
                    error: None,
                },
                TrackEntry {
                    label: "mic1".into(),
                    name: None,
                    description: None,
                    kind: DeviceKind::Microphone,
                    device_name: "Broken".into(),
                    device_id: "m1".into(),
                    file: "mic1-broken.wav".into(),
                    start_offset_ms: Some(0.0),
                    end_offset_ms: None,
                    dropouts: 0,
                    lost_ms: 0.0,
                    note: None,
                    error: Some("unplugged".into()),
                },
            ],
        }
    }

    #[test]
    fn round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let m = sample();
        m.write(dir.path()).unwrap();
        assert_eq!(SessionManifest::read(dir.path()).unwrap(), m);
        assert!(
            !dir.path().join(".session.json.tmp").exists(),
            "temp file cleaned up"
        );
    }

    #[test]
    fn json_is_human_readable_and_omits_empty_fields() {
        let json = serde_json::to_string_pretty(&sample()).unwrap();
        assert!(json.contains("\"kind\": \"camera\""));
        assert!(json.contains("\"start_offset_ms\": 120.0"));
        assert_eq!(
            json.matches("\"error\"").count(),
            1,
            "only the failed track has an error"
        );
        assert_eq!(json.matches("\"note\"").count(), 1);
        assert_eq!(json.matches("\"description\"").count(), 1);
        assert_eq!(
            json.matches("\"dropouts\"").count(),
            1,
            "only tracks with dropouts list them"
        );
        assert!(json.contains("\"lost_ms\": 66.7"));
    }

    #[test]
    fn spread_ignores_failed_tracks() {
        assert_eq!(sample().start_spread_ms(), Some(120.0 - 20.5));
        assert_eq!(sample().ok_tracks().count(), 2);
    }

    #[test]
    fn old_manifests_without_dropout_fields_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let mut json: serde_json::Value = serde_json::to_value(sample()).unwrap();
        for t in json["tracks"].as_array_mut().unwrap() {
            t.as_object_mut().unwrap().remove("dropouts");
            t.as_object_mut().unwrap().remove("lost_ms");
        }
        std::fs::write(dir.path().join(FILE_NAME), json.to_string()).unwrap();
        let m = SessionManifest::read(dir.path()).unwrap();
        assert!(m.tracks.iter().all(|t| t.dropouts == 0 && t.lost_ms == 0.0));
    }

    #[test]
    fn spread_is_none_without_offsets() {
        let mut m = sample();
        m.tracks.iter_mut().for_each(|t| t.start_offset_ms = None);
        assert_eq!(m.start_spread_ms(), None);
    }

    #[test]
    fn reading_missing_or_corrupt_manifest_fails_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(SessionManifest::read(dir.path()), Err(Error::Io { .. })));
        std::fs::write(dir.path().join(FILE_NAME), "{ not json").unwrap();
        assert!(matches!(
            SessionManifest::read(dir.path()),
            Err(Error::Manifest(_))
        ));
    }
}
