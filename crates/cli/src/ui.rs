//! Everything the CLI prints. Pure functions returning strings, so the exact
//! output is unit-tested.

use std::path::Path;

use tinybooth_core::manifest::TrackEntry;
use tinybooth_core::{DeviceInfo, DeviceKind, Permission, SessionReport};

/// Minimal ANSI styling, disabled when output isn't a terminal or `NO_COLOR`
/// is set (<https://no-color.org>).
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub color: bool,
}

impl Style {
    pub const PLAIN: Style = Style { color: false };

    fn wrap(self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
    pub fn bold(self, t: &str) -> String {
        self.wrap("1", t)
    }
    pub fn dim(self, t: &str) -> String {
        self.wrap("2", t)
    }
    pub fn red(self, t: &str) -> String {
        self.wrap("31", t)
    }
    pub fn green(self, t: &str) -> String {
        self.wrap("32", t)
    }
}

/// `/Users/me/Movies/x` → `~/Movies/x`.
pub fn tilde(path: &Path) -> String {
    let shown = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && shown.starts_with(&home) => format!("~{}", &shown[home.len()..]),
        _ => shown,
    }
}

/// `83_456` ms → `00:01:23`.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// A level meter like `▮▮▮▮▮▯▯▯▯▯` (`fraction` in `0.0..=1.0`).
pub fn meter(fraction: f32, width: usize) -> String {
    let filled = ((fraction.clamp(0.0, 1.0) * width as f32).round() as usize).min(width);
    format!("{}{}", "▮".repeat(filled), "▯".repeat(width - filled))
}

/// The `tinybooth devices` listing.
pub fn devices(list: &[DeviceInfo], style: Style) -> String {
    let mut out = String::new();
    let name_width = list.iter().map(|d| d.name.chars().count()).max().unwrap_or(0);
    for kind in DeviceKind::ALL {
        out.push_str(&style.bold(kind.heading()));
        out.push('\n');
        let of_kind: Vec<&DeviceInfo> = list.iter().filter(|d| d.kind == kind).collect();
        if of_kind.is_empty() {
            out.push_str(&format!("  {}\n", style.dim("none found")));
        }
        for d in of_kind {
            let label = format!("{:<8}", d.label());
            let detail = d.detail.as_deref().unwrap_or("");
            out.push_str(&format!(
                "  {}{:<name_width$}  {}\n",
                style.bold(&label),
                d.name,
                style.dim(detail)
            ));
        }
        out.push('\n');
    }
    out.push_str(&style.dim("Record with e.g.: tinybooth record cam:0 mic:0 screen"));
    out.push('\n');
    out
}

/// Printed when recording starts.
pub fn recording_header(dir: &Path, devices: &[DeviceInfo], until: Option<&str>, style: Style) -> String {
    let mut out = format!("{} Recording to {}\n", style.red("●"), style.bold(&tilde(dir)));
    for d in devices {
        out.push_str(&format!("  {:<8}{}\n", d.label(), d.name));
    }
    out.push_str(&style.dim(&match until {
        Some(d) => format!("Stops after {d}, or press Ctrl+C."),
        None => "Press Ctrl+C to stop.".to_string(),
    }));
    out.push('\n');
    out
}

/// The live status line: `00:00:12  mic0 ▮▮▮▯▯▯  mic1 ▮▯▯▯▯▯`.
pub fn status_line(elapsed_ms: u64, meters: &[(String, f32)], style: Style) -> String {
    let mut line = format!("{} {}", style.red("●"), clock(elapsed_ms));
    for (label, level) in meters {
        line.push_str(&format!("  {label} {}", meter(*level, 8)));
    }
    line
}

fn track_line(t: &TrackEntry, file_width: usize, style: Style) -> String {
    match &t.error {
        None => {
            let offset = t
                .start_offset_ms
                .map(|ms| format!("starts +{ms:.0} ms"))
                .unwrap_or_default();
            let note = t.note.as_deref().unwrap_or("");
            format!(
                "  {} {:<file_width$}  {}  {}\n",
                style.green("✓"),
                t.file,
                style.dim(note),
                style.dim(&offset)
            )
        }
        Some(err) => format!(
            "  {} {:<file_width$}  {}\n",
            style.red("✗"),
            t.file,
            style.red(err)
        ),
    }
}

/// Printed after recording stops.
pub fn summary(report: &SessionReport, style: Style) -> String {
    let m = &report.manifest;
    let mut out = format!("■ Stopped after {}\n", clock(m.duration_ms as u64));
    let file_width = m.tracks.iter().map(|t| t.file.len()).max().unwrap_or(0);
    for t in &m.tracks {
        out.push_str(&track_line(t, file_width, style));
    }
    if let Some(spread) = m.start_spread_ms() {
        if m.ok_tracks().count() > 1 {
            out.push_str(&style.dim(&format!(
                "  Tracks started within {spread:.0} ms of each other; exact offsets are in session.json.\n"
            )));
        }
    }
    out.push_str(&format!("Saved to {}\n", style.bold(&tilde(&report.dir))));
    out
}

/// One line of `tinybooth doctor`.
pub fn permission_line(kind: DeviceKind, permission: Permission, style: Style) -> String {
    let (mark, text) = match permission {
        Permission::Granted => (style.green("✓"), "allowed".to_string()),
        Permission::NotDetermined => (
            style.dim("?"),
            "not allowed yet (you'll be asked when you first record)".to_string(),
        ),
        Permission::Denied => (style.red("✗"), "denied".to_string()),
        Permission::Restricted => (style.red("✗"), "blocked by system policy".to_string()),
    };
    format!("  {mark} {:<12}{text}\n", kind.heading())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tinybooth_core::{SessionManifest, TrackEntry};

    fn devices_fixture() -> Vec<DeviceInfo> {
        let mut cam = DeviceInfo::new("c", DeviceKind::Camera, "FaceTime HD Camera").with_detail("1920x1080");
        cam.index = 0;
        let mic = DeviceInfo::new("m", DeviceKind::Microphone, "Shure MV7+").with_detail("48 kHz · 1 ch");
        vec![cam, mic]
    }

    #[test]
    fn clock_formats_hours_minutes_seconds() {
        assert_eq!(clock(0), "00:00:00");
        assert_eq!(clock(83_999), "00:01:23");
        assert_eq!(clock(3_723_000), "01:02:03");
    }

    #[test]
    fn meter_fills_proportionally() {
        assert_eq!(meter(0.0, 4), "▯▯▯▯");
        assert_eq!(meter(0.5, 4), "▮▮▯▯");
        assert_eq!(meter(1.0, 4), "▮▮▮▮");
        assert_eq!(meter(7.0, 4), "▮▮▮▮", "clamped");
        assert_eq!(meter(-1.0, 4), "▯▯▯▯");
    }

    #[test]
    fn devices_listing_groups_and_aligns() {
        let text = devices(&devices_fixture(), Style::PLAIN);
        assert_eq!(
            text,
            "Cameras\n  cam0    FaceTime HD Camera  1920x1080\n\n\
             Microphones\n  mic0    Shure MV7+          48 kHz · 1 ch\n\n\
             Screens\n  none found\n\n\
             Record with e.g.: tinybooth record cam:0 mic:0 screen\n"
        );
    }

    #[test]
    fn styling_is_off_when_plain() {
        assert_eq!(Style::PLAIN.red("x"), "x");
        assert_eq!(Style { color: true }.red("x"), "\x1b[31mx\x1b[0m");
    }

    #[test]
    fn header_mentions_folder_devices_and_how_to_stop() {
        let text = recording_header(Path::new("/tmp/s"), &devices_fixture(), None, Style::PLAIN);
        assert!(text.starts_with("● Recording to /tmp/s\n"));
        assert!(text.contains("  cam0    FaceTime HD Camera\n"));
        assert!(text.ends_with("Press Ctrl+C to stop.\n"));
        let timed = recording_header(Path::new("/tmp/s"), &[], Some("10s"), Style::PLAIN);
        assert!(timed.contains("Stops after 10s"));
    }

    #[test]
    fn status_line_shows_time_and_meters() {
        let line = status_line(5_000, &[("mic0".into(), 0.5), ("mic1".into(), 0.0)], Style::PLAIN);
        assert_eq!(line, "● 00:00:05  mic0 ▮▮▮▮▯▯▯▯  mic1 ▯▯▯▯▯▯▯▯");
    }

    #[test]
    fn summary_lists_files_offsets_and_errors() {
        let entry = |label: &str, file: &str, offset: Option<f64>, error: Option<&str>| TrackEntry {
            label: label.into(),
            kind: DeviceKind::Camera,
            device_name: "x".into(),
            device_id: "x".into(),
            file: file.into(),
            start_offset_ms: offset,
            end_offset_ms: None,
            note: Some("1920x1080 · H.264".into()),
            error: error.map(String::from),
        };
        let report = SessionReport {
            dir: PathBuf::from("/tmp/session"),
            manifest: SessionManifest {
                format_version: 1,
                app_version: "0.1.0".into(),
                started_at: chrono::DateTime::parse_from_rfc3339("2026-12-28T10:00:00Z").unwrap(),
                duration_ms: 61_500.0,
                tracks: vec![
                    entry("cam0", "cam0-a.mov", Some(12.0), None),
                    entry("cam1", "cam1-b.mov", Some(52.4), None),
                    entry("cam2", "cam2-c.mov", None, Some("unplugged")),
                ],
            },
        };
        let text = summary(&report, Style::PLAIN);
        assert!(text.starts_with("■ Stopped after 00:01:01\n"), "{text}");
        assert!(
            text.contains("✓ cam0-a.mov  1920x1080 · H.264  starts +12 ms"),
            "{text}"
        );
        assert!(text.contains("✗ cam2-c.mov  unplugged"), "{text}");
        assert!(text.contains("within 40 ms"), "{text}");
        assert!(text.ends_with("Saved to /tmp/session\n"));
    }

    #[test]
    fn permission_lines_are_actionable() {
        assert!(permission_line(DeviceKind::Camera, Permission::Granted, Style::PLAIN).contains("✓ Cameras"));
        assert!(
            permission_line(DeviceKind::Screen, Permission::NotDetermined, Style::PLAIN).contains("asked")
        );
        assert!(permission_line(DeviceKind::Microphone, Permission::Denied, Style::PLAIN).contains("✗"));
    }
}
