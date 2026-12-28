//! A pretend backend with no hardware behind it.
//!
//! It is used by the test suite (so every test runs on any machine, in CI, with
//! no camera attached) and by `TINYBOOTH_FAKE=1 tinybooth ...` so you can try
//! the CLI and app without granting permissions. Each "recording" writes a tiny
//! text file instead of media.
//!
//! Failures can be injected (`failing_open`, `failing_start`, ...) to test that
//! the session code cleans up properly when hardware misbehaves.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::backend::{Backend, Permission, RecordContext, Recorder, TrackStats};
use crate::clock::SharedClock;
use crate::device::{DeviceInfo, DeviceKind};
use crate::error::{Error, Result};

/// A shared, append-only list of what the fake backend was asked to do,
/// e.g. `["open cam-0", "start cam-0", "stop cam-0"]`.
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
        }
    }

    /// A realistic studio: three cameras, three microphones, one screen.
    pub fn demo() -> Self {
        let cam =
            |id: &str, name: &str| DeviceInfo::new(id, DeviceKind::Camera, name).with_detail("1920x1080");
        let mic = |id: &str, name: &str| {
            DeviceInfo::new(id, DeviceKind::Microphone, name).with_detail("48 kHz · 1 ch")
        };
        FakeBackend::new(vec![
            cam("fake-cam-0", "Built-in Camera"),
            cam("fake-cam-1", "USB Camera A"),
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

    /// Make `start()` fail for the device with this id.
    pub fn failing_start(mut self, device_id: &str) -> Self {
        self.fail_start = Some(device_id.into());
        self
    }

    /// Make `stop()` fail for the device with this id.
    pub fn failing_stop(mut self, device_id: &str) -> Self {
        self.fail_stop = Some(device_id.into());
        self
    }

    /// Pretend the first frame arrives this long after `start()`.
    pub fn with_start_latency(mut self, latency: Duration) -> Self {
        self.start_latency = latency;
        self
    }

    /// Report this permission for every kind.
    pub fn with_permission(mut self, permission: Permission) -> Self {
        self.permission = permission;
        self
    }

    /// A handle to the event log (clone it before handing the backend away).
    pub fn log(&self) -> FakeLog {
        self.log.clone()
    }
}

impl Backend for FakeBackend {
    fn name(&self) -> &'static str {
        "fake"
    }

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

    fn open(&self, device: &DeviceInfo, path: &Path, ctx: &RecordContext) -> Result<Box<dyn Recorder>> {
        self.log.push(format!("open {}", device.id));
        if self.fail_open.as_deref() == Some(device.id.as_str()) {
            return Err(Error::device(device, "device is busy (injected failure)"));
        }
        Ok(Box::new(FakeRecorder {
            device: device.clone(),
            path: path.to_path_buf(),
            clock: ctx.clock.clone(),
            log: self.log.clone(),
            fail_start: self.fail_start.as_deref() == Some(device.id.as_str()),
            fail_stop: self.fail_stop.as_deref() == Some(device.id.as_str()),
            start_latency: self.start_latency,
            level: self.level,
            first_media_at: None,
        }))
    }

    fn permission(&self, _kind: DeviceKind) -> Permission {
        self.permission
    }
}

struct FakeRecorder {
    device: DeviceInfo,
    path: PathBuf,
    clock: SharedClock,
    log: FakeLog,
    fail_start: bool,
    fail_stop: bool,
    start_latency: Duration,
    level: f32,
    first_media_at: Option<Duration>,
}

impl Recorder for FakeRecorder {
    fn start(&mut self) -> Result<()> {
        self.log.push(format!("start {}", self.device.id));
        if self.fail_start {
            return Err(Error::device(
                &self.device,
                "device disconnected (injected failure)",
            ));
        }
        let mut file = File::create(&self.path).map_err(|e| Error::io("creating", &self.path, e))?;
        writeln!(
            file,
            "fake recording of {} ({})",
            self.device.name,
            self.device.label()
        )
        .map_err(|e| Error::io("writing", &self.path, e))?;
        self.first_media_at = Some(self.clock.now() + self.start_latency);
        Ok(())
    }

    fn stop(&mut self) -> Result<TrackStats> {
        self.log.push(format!("stop {}", self.device.id));
        if self.fail_stop {
            return Err(Error::device(
                &self.device,
                "file could not be finalized (injected failure)",
            ));
        }
        if self.first_media_at.is_some() {
            let mut file = OpenOptions::new()
                .append(true)
                .open(&self.path)
                .map_err(|e| Error::io("opening", &self.path, e))?;
            writeln!(file, "stopped").map_err(|e| Error::io("writing", &self.path, e))?;
        }
        Ok(TrackStats {
            first_media_at: self.first_media_at,
            last_media_at: Some(self.clock.now()),
            note: None,
        })
    }

    fn level(&self) -> Option<f32> {
        (self.device.kind == DeviceKind::Microphone).then_some(self.level)
    }
}
