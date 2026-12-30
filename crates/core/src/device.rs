//! Capture devices: cameras, microphones and screens.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The three kinds of things Tinybooth can record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    Camera,
    Microphone,
    Screen,
}

impl DeviceKind {
    /// All kinds, in the order they are shown to the user.
    pub const ALL: [DeviceKind; 3] = [DeviceKind::Camera, DeviceKind::Microphone, DeviceKind::Screen];

    /// The short prefix used in labels and file names: `cam`, `mic`, `screen`.
    pub fn short(self) -> &'static str {
        match self {
            DeviceKind::Camera => "cam",
            DeviceKind::Microphone => "mic",
            DeviceKind::Screen => "screen",
        }
    }

    /// Whether switched-on devices of this kind show a small picture preview.
    pub fn has_preview(self) -> bool {
        matches!(self, DeviceKind::Camera | DeviceKind::Screen)
    }

    /// Plural, human-friendly heading: `Cameras`, `Microphones`, `Screens`.
    pub fn heading(self) -> &'static str {
        match self {
            DeviceKind::Camera => "Cameras",
            DeviceKind::Microphone => "Microphones",
            DeviceKind::Screen => "Screens",
        }
    }

    /// File extension of the track this kind produces.
    ///
    /// Video goes into QuickTime `.mov` (hardware H.264, crash-tolerant
    /// fragments); audio goes into uncompressed `.wav`.
    pub fn file_extension(self) -> &'static str {
        match self {
            DeviceKind::Camera | DeviceKind::Screen => "mov",
            DeviceKind::Microphone => "wav",
        }
    }

    /// Parse the many ways a person might type a kind (`cam`, `camera`,
    /// `webcam`, `mic`, `audio`, `display`, ...). Case-insensitive.
    pub fn parse(s: &str) -> Option<DeviceKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cam" | "cams" | "camera" | "cameras" | "webcam" | "video" => Some(DeviceKind::Camera),
            "mic" | "mics" | "microphone" | "microphones" | "audio" => Some(DeviceKind::Microphone),
            "screen" | "screens" | "display" | "displays" | "monitor" => Some(DeviceKind::Screen),
            _ => None,
        }
    }
}

impl fmt::Display for DeviceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DeviceKind::Camera => "camera",
            DeviceKind::Microphone => "microphone",
            DeviceKind::Screen => "screen",
        })
    }
}

/// Start of the ids of plugged-in iPhones' and iPads' screens.
pub const PHONE_ID_PREFIX: &str = "phone:";

/// One device that can be recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// Backend-specific stable identifier (e.g. an AVFoundation unique ID).
    pub id: String,
    pub kind: DeviceKind,
    /// Position among devices of the same kind, starting at 0. This is the
    /// number people type: `cam:0`, `mic:2`.
    pub index: usize,
    /// Human-readable name, e.g. "FaceTime HD Camera".
    pub name: String,
    /// Optional one-line extra info, e.g. "1920x1080" or "48 kHz, 2 ch".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The name the user gave this input in a profile, e.g. "Host". Used in
    /// file names and `session.json` instead of the device's own name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    /// What the user says this input shows or hears, e.g. "Wide shot of both
    /// hosts". Goes into `session.json` for whoever edits the recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Cameras only: the system id of the camera's own built-in microphone,
    /// if it has one (e.g. most USB webcams, an iPhone via Continuity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_mic: Option<String>,
    /// Also record sound into the video file: a camera's own microphone, or
    /// what a screen's applications play. See [`DeviceInfo::records_audio`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub record_audio: bool,
    /// Cameras only: the resolutions and frame rates it offers, best first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<VideoMode>,
    /// Cameras only: the mode to record in. `None` = automatic (1080p if the
    /// camera can, otherwise its best).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_mode: Option<VideoMode>,
    /// Screens only: set when this records an application ("Safari", its
    /// front window) or one of its windows, rather than a whole display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Screens only: the title of the one window this records, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    /// Applications and windows only: the application lets others resize its
    /// windows, so a [`frame_size`](DeviceInfo::frame_size) can be chosen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resizable: bool,
    /// Applications and windows only: the size to record at. The window is
    /// resized to that shape if macOS allows. `None` = as big as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_size: Option<FrameSize>,
}

/// The size of a recorded application or window, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FrameSize {
    pub width: u32,
    pub height: u32,
}

/// The sizes offered for applications and windows.
pub const FRAME_SIZES: [FrameSize; 5] = [
    FrameSize::new(1920, 1080), // 16:9: YouTube, presentations
    FrameSize::new(1280, 720),
    FrameSize::new(1080, 1920), // 9:16: Shorts, Reels, TikTok
    FrameSize::new(1080, 1080), // square posts
    FrameSize::new(1440, 1080), // 4:3
];

impl FrameSize {
    pub const fn new(width: u32, height: u32) -> Self {
        FrameSize { width, height }
    }

    /// Its shape in whole numbers, 16 and 9 say, and how many times bigger
    /// this is.
    fn shape(self) -> (u32, u32, u32) {
        let (mut a, mut b) = (self.width, self.height);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        (self.width / a, self.height / a, a)
    }

    /// The biggest size of exactly this shape that is no bigger than this
    /// one and fits in `(width, height)`.
    pub fn fit_shape_in(self, (width, height): (u32, u32)) -> (u32, u32) {
        let (w, h, most) = self.shape();
        let times = most.min(width / w).min(height / h).max(1);
        (w * times, h * times)
    }

    /// The smallest size of exactly this shape that `(width, height)` fits in.
    pub fn shape_around(self, (width, height): (u32, u32)) -> (u32, u32) {
        let (w, h, _) = self.shape();
        let times = width.div_ceil(w).max(height.div_ceil(h)).max(1);
        (w * times, h * times)
    }

    /// Does something `(width, height)` big fill this frame, leaving no bars
    /// worth mentioning? (Some windows only come in steps, like a terminal's
    /// whole characters.)
    pub fn is_filled_by(self, (width, height): (f64, f64)) -> bool {
        if width <= 0.0 || height <= 0.0 {
            return false;
        }
        let shape = f64::from(self.width) / f64::from(self.height);
        (width / height / shape - 1.0).abs() < 0.015
    }
}

impl fmt::Display for FrameSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}×{}", self.width, self.height)
    }
}

/// A camera's resolution and frame rate, e.g. 1920×1080 at 30 fps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VideoMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl fmt::Display for VideoMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}×{} · {} fps", self.width, self.height, self.fps)
    }
}

/// Frame rates offered from a camera's (often continuous) ranges.
const COMMON_FPS: [u32; 6] = [60, 50, 30, 25, 24, 15];

/// Turn what a camera reports, one `(width, height, min fps, max fps)` per
/// format, into a tidy list of modes: the common frame rates each range
/// covers plus its top rate, without duplicates, biggest and fastest first.
pub fn video_modes(formats: impl IntoIterator<Item = (u32, u32, f64, f64)>) -> Vec<VideoMode> {
    let mut modes: Vec<VideoMode> = Vec::new();
    for (width, height, min, max) in formats {
        if width == 0 || height == 0 || max.is_nan() || max < 1.0 {
            continue;
        }
        let top = max.round() as u32;
        let rates = COMMON_FPS
            .iter()
            .copied()
            .filter(|&r| f64::from(r) >= min - 0.5 && f64::from(r) <= max + 0.5)
            .chain([top]);
        for fps in rates {
            let mode = VideoMode { width, height, fps };
            if !modes.contains(&mode) {
                modes.push(mode);
            }
        }
    }
    modes.sort_by_key(|m| std::cmp::Reverse((u64::from(m.width) * u64::from(m.height), m.fps)));
    modes
}

impl DeviceInfo {
    /// Create a device with index 0; [`assign_indices`] numbers them properly.
    pub fn new(id: impl Into<String>, kind: DeviceKind, name: impl Into<String>) -> Self {
        DeviceInfo {
            id: id.into(),
            kind,
            index: 0,
            name: name.into(),
            detail: None,
            nickname: None,
            description: None,
            camera_mic: None,
            record_audio: false,
            modes: Vec::new(),
            video_mode: None,
            app: None,
            window: None,
            resizable: false,
            frame_size: None,
        }
    }

    /// Can this be recorded at a chosen size? Most applications and windows
    /// can; a whole display is as big as it is.
    pub fn can_resize(&self) -> bool {
        self.kind == DeviceKind::Screen && self.resizable
    }

    /// Is this the screen of a plugged-in iPhone or iPad?
    pub fn is_phone(&self) -> bool {
        self.kind == DeviceKind::Screen && self.id.starts_with(PHONE_ID_PREFIX)
    }

    /// The kind whose permission is needed to open this device. macOS treats
    /// a phone's screen as a camera.
    pub fn permission_kind(&self) -> DeviceKind {
        if self.is_phone() {
            DeviceKind::Camera
        } else {
            self.kind
        }
    }

    /// Can sound be recorded into this device's video file? Cameras need a
    /// microphone of their own; screens always can.
    pub fn can_record_audio(&self) -> bool {
        match self.kind {
            DeviceKind::Camera => self.camera_mic.is_some(),
            DeviceKind::Screen => true,
            DeviceKind::Microphone => false,
        }
    }

    /// Will sound be recorded into this device's video file?
    pub fn records_audio(&self) -> bool {
        self.record_audio && self.can_record_audio()
    }

    /// Builder-style helper to attach [`DeviceInfo::nickname`]. Blank names
    /// are ignored.
    pub fn with_nickname(mut self, nickname: Option<&str>) -> Self {
        self.nickname = nickname
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(String::from);
        self
    }

    /// The user's name for this input if there is one, else the device name.
    pub fn display_name(&self) -> &str {
        self.nickname.as_deref().unwrap_or(&self.name)
    }

    /// Builder-style helper to attach [`DeviceInfo::detail`].
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Short label such as `cam0`, `mic2`, `screen0`.
    pub fn label(&self) -> String {
        format!("{}{}", self.kind.short(), self.index)
    }
}

/// The id of the camera's own microphone among `mics` (id, name), if any.
///
/// In order of preference:
/// 1. the same hardware by name (see [`same_hardware`]);
/// 2. the Mac's FaceTime camera and its built-in microphone (`built_in_mic`
///    is that microphone's id);
/// 3. a maker's virtual camera ("Insta360 Virtual Camera", made by the
///    Insta360 app from a real one) and that maker's microphone, if exactly
///    one is connected.
pub fn camera_mic(camera: &str, mics: &[(String, String)], built_in_mic: &str) -> Option<String> {
    let id = |pos: Option<usize>| pos.map(|p| mics[p].0.clone());
    if let Some(found) = id(mics.iter().position(|(_, name)| same_hardware(camera, name))) {
        return Some(found);
    }
    if camera.starts_with("FaceTime") {
        if let Some(found) = id(mics.iter().position(|(mic_id, _)| mic_id == built_in_mic)) {
            return Some(found);
        }
    }
    let lower = camera.to_lowercase();
    let maker = lower.split_whitespace().next()?;
    if lower.split_whitespace().any(|w| w == "virtual") {
        let same_maker: Vec<usize> = (0..mics.len())
            .filter(|&p| mics[p].1.to_lowercase().split_whitespace().next() == Some(maker))
            .collect();
        if let [only] = same_maker[..] {
            return id(Some(only));
        }
    }
    None
}

/// Does the microphone named `mic` belong to the camera named `camera`?
///
/// macOS lists a webcam's built-in mic as a separate device, usually under
/// the same name ("Insta360 Link 2" twice) or with "Camera"/"Microphone"
/// swapped ("Sam's iPhone Camera" / "Sam's iPhone Microphone"). Compare the
/// names with those words removed.
pub fn same_hardware(camera: &str, mic: &str) -> bool {
    const GENERIC: [&str; 7] = ["camera", "webcam", "video", "microphone", "mic", "audio", "input"];
    let words = |name: &str| -> Vec<String> {
        name.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty() && !GENERIC.contains(w))
            .map(String::from)
            .collect()
    };
    let (c, m) = (words(camera), words(mic));
    !c.is_empty() && c == m
}

/// Group devices by kind (cameras, then microphones, then screens) while
/// keeping each backend's own order, and number them `0, 1, 2...` per kind.
pub fn assign_indices(mut devices: Vec<DeviceInfo>) -> Vec<DeviceInfo> {
    // `sort_by_key` is stable: devices of the same kind keep their order.
    devices.sort_by_key(|d| d.kind);
    let mut counters = [0usize; 3];
    for device in &mut devices {
        let slot = DeviceKind::ALL
            .iter()
            .position(|k| *k == device.kind)
            .unwrap_or(0);
        device.index = counters[slot];
        counters[slot] += 1;
    }
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kind_aliases_case_insensitively() {
        assert_eq!(DeviceKind::parse("CAM"), Some(DeviceKind::Camera));
        assert_eq!(DeviceKind::parse("webcam"), Some(DeviceKind::Camera));
        assert_eq!(DeviceKind::parse(" Mic "), Some(DeviceKind::Microphone));
        assert_eq!(DeviceKind::parse("audio"), Some(DeviceKind::Microphone));
        assert_eq!(DeviceKind::parse("display"), Some(DeviceKind::Screen));
        assert_eq!(DeviceKind::parse("speaker"), None);
    }

    #[test]
    fn labels_use_kind_prefix_and_index() {
        let mut d = DeviceInfo::new("x", DeviceKind::Microphone, "USB Mic");
        d.index = 2;
        assert_eq!(d.label(), "mic2");
    }

    #[test]
    fn extensions_match_media_type() {
        assert_eq!(DeviceKind::Camera.file_extension(), "mov");
        assert_eq!(DeviceKind::Screen.file_extension(), "mov");
        assert_eq!(DeviceKind::Microphone.file_extension(), "wav");
    }

    #[test]
    fn assign_indices_groups_by_kind_and_keeps_order() {
        let devices = vec![
            DeviceInfo::new("m-a", DeviceKind::Microphone, "Mic A"),
            DeviceInfo::new("c-a", DeviceKind::Camera, "Cam A"),
            DeviceInfo::new("s-a", DeviceKind::Screen, "Screen A"),
            DeviceInfo::new("c-b", DeviceKind::Camera, "Cam B"),
            DeviceInfo::new("m-b", DeviceKind::Microphone, "Mic B"),
        ];
        let labelled: Vec<(String, String)> = assign_indices(devices)
            .into_iter()
            .map(|d| (d.label(), d.id))
            .collect();
        assert_eq!(
            labelled,
            vec![
                ("cam0".into(), "c-a".into()),
                ("cam1".into(), "c-b".into()),
                ("mic0".into(), "m-a".into()),
                ("mic1".into(), "m-b".into()),
                ("screen0".into(), "s-a".into()),
            ]
        );
    }

    #[test]
    fn serializes_kind_in_lowercase() {
        let json = serde_json::to_string(&DeviceKind::Microphone).unwrap();
        assert_eq!(json, "\"microphone\"");
    }

    #[test]
    fn pairs_cameras_with_their_own_microphones() {
        assert!(same_hardware("Insta360 Link 2", "Insta360 Link 2"));
        assert!(same_hardware(
            "michael's iPhone Camera",
            "michael\u{2019}s iPhone Microphone"
        ));
        assert!(same_hardware("Logitech BRIO", "Logitech BRIO Audio"));
        assert!(!same_hardware("FaceTime HD Camera", "MacBook Pro Microphone"));
        assert!(!same_hardware("Insta360 Virtual Camera", "Insta360 Link 2"));
        assert!(
            !same_hardware("Camera", "Microphone"),
            "generic names never match"
        );
    }

    #[test]
    fn finds_each_cameras_own_microphone() {
        let mics: Vec<(String, String)> = [
            ("usb-insta", "Insta360 Link 2"),
            ("BuiltInMicrophoneDevice", "MacBook Pro Microphone"),
            ("shure", "Shure MV7+"),
            ("phone", "Sam\u{2019}s iPhone Microphone"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let find = |camera: &str| camera_mic(camera, &mics, "BuiltInMicrophoneDevice");
        assert_eq!(find("Insta360 Link 2").as_deref(), Some("usb-insta"));
        assert_eq!(
            find("Insta360 Virtual Camera").as_deref(),
            Some("usb-insta"),
            "the maker's mic"
        );
        assert_eq!(
            find("FaceTime HD Camera").as_deref(),
            Some("BuiltInMicrophoneDevice")
        );
        assert_eq!(find("Sam's iPhone Camera").as_deref(), Some("phone"));
        assert_eq!(find("OBS Virtual Camera"), None, "no OBS microphone");
        assert_eq!(find("Logitech BRIO"), None);

        // Two microphones from the same maker: don't guess.
        let mut two = mics.clone();
        two.push(("usb-insta-2".into(), "Insta360 Link".into()));
        assert_eq!(camera_mic("Insta360 Virtual Camera", &two, ""), None);
    }

    #[test]
    fn frame_sizes_keep_their_shape_on_small_screens() {
        let hd = FrameSize::new(1920, 1080);
        assert_eq!(hd.fit_shape_in((2560, 1400)), (1920, 1080), "fits as it is");
        assert_eq!(hd.fit_shape_in((1512, 900)), (1504, 846), "MacBook, exactly 16:9");
        let tall = FrameSize::new(1080, 1920);
        assert_eq!(tall.fit_shape_in((2560, 1360)), (765, 1360));
        assert_eq!(hd.fit_shape_in((0, 0)), (16, 9), "never nothing");
        // A window that won't go below 1400 points wide.
        let small = FrameSize::new(1280, 720);
        assert_eq!(small.shape_around((1400, 720)), (1408, 792));
        assert_eq!(small.shape_around((1280, 720)), (1280, 720));
        for size in FRAME_SIZES {
            let (w, h) = size.fit_shape_in((1512, 900));
            assert_eq!(w * size.height, h * size.width, "{size} keeps its shape");
            assert!(size.is_filled_by((f64::from(w), f64::from(h))));
        }
    }

    #[test]
    fn a_frame_is_filled_by_its_own_shape() {
        let hd = FrameSize::new(1920, 1080);
        assert!(hd.is_filled_by((960.0, 540.0)));
        assert!(hd.is_filled_by((1918.0, 1073.0)), "a terminal, a few points off");
        assert!(!hd.is_filled_by((1440.0, 900.0)), "16:10");
        assert!(!hd.is_filled_by((0.0, 0.0)));
    }

    #[test]
    fn video_modes_offer_common_rates_biggest_first() {
        let modes = video_modes([
            (1280, 720, 1.0, 60.0),
            (1920, 1080, 5.0, 30.0),
            (1920, 1080, 5.0, 30.0), // the same, in another pixel format
            (3840, 2160, 29.97, 29.97),
            (0, 0, 1.0, 30.0), // nonsense is skipped
        ]);
        let labels: Vec<String> = modes.iter().map(|m| m.to_string()).collect();
        assert_eq!(
            labels,
            [
                "3840×2160 · 30 fps",
                "1920×1080 · 30 fps",
                "1920×1080 · 25 fps",
                "1920×1080 · 24 fps",
                "1920×1080 · 15 fps",
                "1280×720 · 60 fps",
                "1280×720 · 50 fps",
                "1280×720 · 30 fps",
                "1280×720 · 25 fps",
                "1280×720 · 24 fps",
                "1280×720 · 15 fps",
            ]
        );
    }
}
