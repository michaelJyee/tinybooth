//! A pretend backend with no hardware behind it.
//!
//! It is used by the test suite (so every test runs on any machine, in CI, with
//! no camera attached) and by `TINYBOOTH_FAKE=1 tinybooth ...` so you can try
//! the CLI and app without granting permissions. Each "recording" writes a tiny
//! text file instead of media; fake cameras show a coloured preview image.
//!
//! Failures can be injected (`failing_open`, `failing_start`, ...) to test that
//! the session code cleans up properly when hardware misbehaves, and health
//! problems can be simulated (`with_health`, `with_sound`,
//! `dropping_while_recording`).

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::backend::{Backend, KeepAwake, Permission, RecordContext, Source, TrackStats};
use crate::clock::SharedClock;
use crate::device::{DeviceInfo, DeviceKind};
use crate::error::{Error, Result};
use crate::health::{Health, HealthLevel, SoundWarning};
use crate::preview::{Preview, PreviewSlot, encode_bgra_jpeg};

/// A shared, append-only list of what the fake backend was asked to do,
/// e.g. `["open cam-0", "start cam-0", "stop cam-0", "close cam-0"]`.
#[derive(Clone, Debug, Default)]
pub struct FakeLog(Arc<Mutex<Vec<String>>>);

impl FakeLog {
    fn push(&self, event: String) {
        self.0.lock().unwrap().push(event);
    }

    /// Snapshot of all events so far.
    pub fn events(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    /// Events starting with `prefix` (e.g. `"open"`).
    pub fn count(&self, prefix: &str) -> usize {
        self.events().iter().filter(|e| e.starts_with(prefix)).count()
    }
}

/// See the [module docs](self).
pub struct FakeBackend {
    devices: Vec<DeviceInfo>,
    kinds: &'static [DeviceKind],
    log: FakeLog,
    devices_error: Option<String>,
    fail_open: Option<String>,
    fail_start: Option<String>,
    fail_stop: Option<String>,
    start_latency: Duration,
    level: f32,
    permission: Permission,
    health: HashMap<String, HealthLevel>,
    sound: HashMap<String, SoundWarning>,
    drops_while_recording: HashMap<String, u64>,
    free_space: Option<u64>,
}

impl FakeBackend {
    pub fn new(devices: Vec<DeviceInfo>) -> Self {
        FakeBackend {
            devices,
            kinds: &DeviceKind::ALL,
            log: FakeLog::default(),
            devices_error: None,
            fail_open: None,
            fail_start: None,
            fail_stop: None,
            start_latency: Duration::ZERO,
            level: 0.5,
            permission: Permission::Granted,
            health: HashMap::new(),
            sound: HashMap::new(),
            drops_while_recording: HashMap::new(),
            free_space: None,
        }
    }

    /// A realistic studio: three cameras, three microphones, one screen.
    pub fn demo() -> Self {
        let cam = |id: &str, name: &str| DeviceInfo {
            modes: crate::device::video_modes([
                (3840, 2160, 1.0, 30.0),
                (1920, 1080, 1.0, 60.0),
                (1280, 720, 1.0, 60.0),
            ]),
            ..DeviceInfo::new(id, DeviceKind::Camera, name).with_detail("1920x1080")
        };
        let mic = |id: &str, name: &str| {
            DeviceInfo::new(id, DeviceKind::Microphone, name).with_detail("48 kHz · 1 ch")
        };
        FakeBackend::new(vec![
            cam("fake-cam-0", "Built-in Camera"),
            // A webcam with its own microphone (like most USB webcams).
            DeviceInfo {
                camera_mic: Some("fake-mic-1".into()),
                ..cam("fake-cam-1", "USB Camera A")
            },
            cam("fake-cam-2", "USB Camera B"),
            mic("fake-mic-0", "Built-in Microphone"),
            mic("fake-mic-1", "USB Microphone A"),
            mic("fake-mic-2", "USB Microphone B"),
            DeviceInfo::new("fake-screen-0", DeviceKind::Screen, "Built-in Display").with_detail("3024x1964"),
        ])
    }

    /// Restrict which kinds this backend claims to handle.
    pub fn handling(mut self, kinds: &'static [DeviceKind]) -> Self {
        self.kinds = kinds;
        self
    }

    /// Make `devices()` fail with this message.
    pub fn failing_devices(mut self, message: &str) -> Self {
        self.devices_error = Some(message.into());
        self
    }

    /// Make `open()` fail for the device with this id.
    pub fn failing_open(mut self, device_id: &str) -> Self {
        self.fail_open = Some(device_id.into());
        self
    }

    /// Make `start_recording()` fail for the device with this id.
    pub fn failing_start(mut self, device_id: &str) -> Self {
        self.fail_start = Some(device_id.into());
        self
    }

    /// Make `stop_recording()` fail for the device with this id.
    pub fn failing_stop(mut self, device_id: &str) -> Self {
        self.fail_stop = Some(device_id.into());
        self
    }

    /// Pretend the first frame arrives this long after `start_recording()`.
    pub fn with_start_latency(mut self, latency: Duration) -> Self {
        self.start_latency = latency;
        self
    }

    /// Report this permission for every kind.
    pub fn with_permission(mut self, permission: Permission) -> Self {
        self.permission = permission;
        self
    }

    /// Make a device report this health level (default: good).
    pub fn with_health(mut self, device_id: &str, level: HealthLevel) -> Self {
        self.health.insert(device_id.into(), level);
        self
    }

    /// Make a microphone that is otherwise fine silent or too loud.
    pub fn with_sound(mut self, device_id: &str, warning: SoundWarning) -> Self {
        self.sound.insert(device_id.into(), warning);
        self
    }

    /// Pretend the device loses data `n` times during each recording.
    pub fn dropping_while_recording(mut self, device_id: &str, n: u64) -> Self {
        self.drops_while_recording.insert(device_id.into(), n);
        self
    }

    /// Pretend this many bytes are free on the disk (default: unknown).
    pub fn with_free_space(mut self, bytes: u64) -> Self {
        self.free_space = Some(bytes);
        self
    }

    /// A handle to the event log (clone it before handing the backend away).
    pub fn log(&self) -> FakeLog {
        self.log.clone()
    }
}

impl Backend for FakeBackend {
    fn kinds(&self) -> &'static [DeviceKind] {
        self.kinds
    }

    fn devices(&self) -> Result<Vec<DeviceInfo>> {
        if let Some(msg) = &self.devices_error {
            return Err(Error::Backend(msg.clone()));
        }
        Ok(self
            .devices
            .iter()
            .filter(|d| self.kinds.contains(&d.kind))
            .cloned()
            .collect())
    }

    fn open(&self, device: &DeviceInfo, ctx: &RecordContext) -> Result<Box<dyn Source>> {
        self.log.push(format!("open {}", device.id));
        if self.fail_open.as_deref() == Some(device.id.as_str()) {
            return Err(Error::device(device, "device is busy (injected failure)"));
        }
        let previews = PreviewSlot::new();
        if ctx.previews && device.kind.has_preview() {
            publish_test_card(&previews, device.index);
        }
        let is = |id: &Option<String>| id.as_deref() == Some(device.id.as_str());
        Ok(Box::new(FakeSource {
            device: device.clone(),
            clock: ctx.clock.clone(),
            log: self.log.clone(),
            fail_start: is(&self.fail_start),
            fail_stop: is(&self.fail_stop),
            start_latency: self.start_latency,
            level: match self.sound.get(&device.id) {
                Some(SoundWarning::NoSound) => 0.0,
                Some(SoundWarning::TooLoud) => 1.0,
                None => self.level,
            },
            health_level: self.health.get(&device.id).copied().unwrap_or(HealthLevel::Good),
            sound: self.sound.get(&device.id).copied(),
            drops_per_recording: self.drops_while_recording.get(&device.id).copied().unwrap_or(0),
            dropouts: AtomicU64::new(0),
            previews,
            recording: None,
        }))
    }

    fn permission(&self, _kind: DeviceKind) -> Permission {
        self.permission
    }

    fn resize_permission(&self, _device: &DeviceInfo, _ask: bool) -> Permission {
        self.permission
    }

    fn thumbnail(&self, device: &DeviceInfo) -> Option<Vec<u8>> {
        let index = self.devices.iter().position(|d| d.id == device.id)?;
        test_card(index)
    }

    fn keep_awake(&self, display: bool) -> Option<KeepAwake> {
        let what = if display {
            "computer and display"
        } else {
            "computer"
        };
        self.log.push(format!("awake {what}"));
        Some(Box::new(FakeAwake(self.log.clone())))
    }

    fn free_space(&self, _folder: &Path) -> Option<u64> {
        self.free_space
    }
}

/// Notes in the log when the computer may sleep again.
struct FakeAwake(FakeLog);

impl Drop for FakeAwake {
    fn drop(&mut self) {
        self.0.push("may sleep".into());
    }
}

/// A coloured test image, a different colour per camera.
fn publish_test_card(slot: &PreviewSlot, index: usize) {
    if let Some(jpeg) = test_card(index) {
        slot.publish(160, 90, jpeg);
    }
}

/// A 160×90 JPEG in one of four colours.
fn test_card(index: usize) -> Option<Vec<u8>> {
    const COLORS: [[u8; 3]; 4] = [[70, 110, 220], [60, 170, 110], [200, 120, 60], [150, 80, 190]];
    let [r, g, b] = COLORS[index % COLORS.len()];
    let (w, h) = (160usize, 90usize);
    let mut bgra = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let shade = (x + y) as f32 / (w + h) as f32 * 0.5 + 0.5;
            bgra.extend_from_slice(&[
                (b as f32 * shade) as u8,
                (g as f32 * shade) as u8,
                (r as f32 * shade) as u8,
                255,
            ]);
        }
    }
    encode_bgra_jpeg(w as u32, h as u32, w * 4, &bgra)
}

struct FakeSource {
    device: DeviceInfo,
    clock: SharedClock,
    log: FakeLog,
    fail_start: bool,
    fail_stop: bool,
    start_latency: Duration,
    level: f32,
    health_level: HealthLevel,
    sound: Option<SoundWarning>,
    drops_per_recording: u64,
    dropouts: AtomicU64,
    previews: PreviewSlot,
    /// The file being written and when its first "frame" arrived.
    recording: Option<(PathBuf, Duration)>,
}

impl Source for FakeSource {
    fn start_recording(&mut self, path: &Path) -> Result<()> {
        self.log.push(format!("start {}", self.device.id));
        if self.fail_start {
            return Err(Error::device(
                &self.device,
                "device disconnected (injected failure)",
            ));
        }
        let mut file = File::create(path).map_err(|e| Error::io("creating", path, e))?;
        writeln!(
            file,
            "fake recording of {} ({})",
            self.device.name,
            self.device.label()
        )
        .map_err(|e| Error::io("writing", path, e))?;
        self.dropouts
            .fetch_add(self.drops_per_recording, Ordering::Relaxed);
        self.recording = Some((path.to_path_buf(), self.clock.now() + self.start_latency));
        Ok(())
    }

    fn stop_recording(&mut self) -> Result<TrackStats> {
        let Some((path, first_media_at)) = self.recording.take() else {
            return Ok(TrackStats::default());
        };
        self.log.push(format!("stop {}", self.device.id));
        if self.fail_stop {
            return Err(Error::device(
                &self.device,
                "file could not be finalized (injected failure)",
            ));
        }
        let mut file = OpenOptions::new()
            .append(true)
            .open(&path)
            .map_err(|e| Error::io("opening", &path, e))?;
        writeln!(file, "stopped").map_err(|e| Error::io("writing", &path, e))?;
        Ok(TrackStats {
            first_media_at: Some(first_media_at),
            last_media_at: Some(self.clock.now()),
            note: None,
        })
    }

    fn level(&self) -> Option<f32> {
        (self.device.kind == DeviceKind::Microphone).then_some(self.level)
    }

    fn fixed_bits_per_second(&self) -> Option<u64> {
        (self.device.kind == DeviceKind::Microphone).then_some(1_536_000)
    }

    fn health(&self) -> Health {
        let dropouts = self.dropouts.load(Ordering::Relaxed);
        let (rate, bits) = match self.device.kind {
            DeviceKind::Camera => (Some(30.0), self.recording.as_ref().map(|_| 8_000_000)),
            DeviceKind::Microphone => (Some(48_000.0), Some(1_536_000)),
            DeviceKind::Screen => (None, self.recording.as_ref().map(|_| 12_000_000)),
        };
        let slow = self.health_level == HealthLevel::Struggling;
        let sound = self.sound.filter(|_| self.health_level == HealthLevel::Good);
        Health {
            level: sound.map_or(self.health_level, |_| HealthLevel::Struggling),
            rate: rate.map(|r| if slow { r * 0.7 } else { r }),
            expected_rate: rate,
            max_rate: (self.device.kind == DeviceKind::Screen).then_some(30.0),
            bits_per_second: bits,
            dropouts: dropouts + u64::from(self.health_level == HealthLevel::Dropping) * 3,
            lost_ms: dropouts as f64 * 33.0,
            reason: match self.health_level {
                HealthLevel::Struggling => Some("running slow (21 of 30/s)".into()),
                HealthLevel::Dropping => Some("data lost".into()),
                _ => sound.map(|s| s.text().into()),
            },
            sound,
        }
    }

    fn preview(&self) -> Option<Preview> {
        self.previews.latest()
    }

    fn set_previews(&self, on: bool) {
        self.previews.set_enabled(on);
        if on && self.device.kind.has_preview() {
            publish_test_card(&self.previews, self.device.index);
        }
    }
}

impl Drop for FakeSource {
    fn drop(&mut self) {
        let _ = self.stop_recording();
        self.log.push(format!("close {}", self.device.id));
    }
}
