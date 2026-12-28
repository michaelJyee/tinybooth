//! # tinybooth-audio
//!
//! Records microphones to WAV files. Built on [`cpal`] (cross-platform audio:
//! CoreAudio on macOS, WASAPI on Windows, ALSA/PipeWire on Linux), so this
//! crate already works on every platform.
//!
//! ## How microphone audio flows
//!
//! ```text
//!  sound card ──► cpal callback (real-time thread)
//!                   │  convert to f32, update level meter + health,
//!                   │  spot gaps in the capture timestamps
//!                   ▼
//!               channel (queue) ──► mic thread ──► WavSink ──► micN-....wav
//!                                    (only while recording; otherwise the
//!                                     audio is just measured and dropped)
//! ```
//!
//! The microphone is opened when you switch it on (so its meter and health
//! light are live) and recording only decides whether the mic thread writes
//! what arrives to a file. The real-time callback must never wait on the
//! disk, so it only hands buffers to a queue.

pub mod wav;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamInstant};
use tinybooth_core::health::GapDetector;
use tinybooth_core::level::LevelMeter;
use tinybooth_core::{
    Backend, DeviceInfo, DeviceKind, Error, Health, HealthMeter, Permission, RecordContext, Result,
    SharedClock, Source, TrackStats,
};

use crate::wav::{WavSink, describe_format, to_f32};

/// The microphone backend for the current platform's default audio system.
pub struct AudioBackend {
    host: cpal::Host,
}

impl AudioBackend {
    pub fn new() -> Self {
        AudioBackend {
            host: cpal::default_host(),
        }
    }

    fn find(&self, device: &DeviceInfo) -> Result<cpal::Device> {
        self.host
            .input_devices()
            .map_err(|e| Error::Backend(format!("cannot list microphones: {e}")))?
            .find(|d| device_id(d).as_deref() == Some(device.id.as_str()))
            .ok_or_else(|| Error::device(device, "not connected any more"))
    }
}

impl Default for AudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn device_id(d: &cpal::Device) -> Option<String> {
    d.id().ok().map(|id| id.to_string())
}

fn device_name(d: &cpal::Device) -> String {
    d.description()
        .map(|desc| desc.name().to_string())
        .unwrap_or_else(|_| d.to_string())
}

impl Backend for AudioBackend {
    fn name(&self) -> &'static str {
        "cpal"
    }

    fn kinds(&self) -> &'static [DeviceKind] {
        &[DeviceKind::Microphone]
    }

    fn devices(&self) -> Result<Vec<DeviceInfo>> {
        let devices = self
            .host
            .input_devices()
            .map_err(|e| Error::Backend(format!("cannot list microphones: {e}")))?;
        Ok(devices
            .filter_map(|d| {
                let id = device_id(&d)?;
                let mut info = DeviceInfo::new(id, DeviceKind::Microphone, device_name(&d));
                if let Ok(cfg) = d.default_input_config() {
                    info.detail = Some(describe_format(cfg.sample_rate(), cfg.channels()));
                }
                Some(info)
            })
            .collect())
    }

    fn open(&self, device: &DeviceInfo, ctx: &RecordContext) -> Result<Box<dyn Source>> {
        let cpal_device = self.find(device)?;
        let config = cpal_device
            .default_input_config()
            .map_err(|e| Error::device(device, format!("no usable input format: {e}")))?;
        MicSource::open(device.clone(), cpal_device, config, ctx.clock.clone()).map(|m| Box::new(m) as _)
    }

    #[cfg(target_os = "macos")]
    fn permission(&self, kind: DeviceKind) -> Permission {
        tinybooth_macos_permission(kind, false)
    }

    #[cfg(target_os = "macos")]
    fn request_permission(&self, kind: DeviceKind) -> Permission {
        tinybooth_macos_permission(kind, true)
    }
}

// Microphone permission on macOS is owned by AVFoundation; the macOS crate
// knows how to ask. On other platforms there's no prompt to worry about.
#[cfg(target_os = "macos")]
fn tinybooth_macos_permission(kind: DeviceKind, request: bool) -> Permission {
    PERMISSION_HOOK
        .get()
        .map(|hook| hook(kind, request))
        .unwrap_or(Permission::Granted)
}

/// A function the platform crate can install to answer permission questions
/// for microphones (see `tinybooth_macos::install`).
pub type PermissionHook = fn(DeviceKind, bool) -> Permission;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
static PERMISSION_HOOK: OnceLock<PermissionHook> = OnceLock::new();

/// Install the platform permission hook. Only the first call has an effect.
pub fn set_permission_hook(hook: PermissionHook) {
    let _ = PERMISSION_HOOK.set(hook);
}

/// Gaps in the capture timestamps shorter than this are ignored (jitter).
const GAP_TOLERANCE: Duration = Duration::from_millis(4);

/// What the real-time callback and the [`MicSource`] send to the mic thread.
enum Msg {
    /// Captured audio and the clock reading when it was captured.
    Audio(Vec<f32>, Duration),
    /// Start writing to this file.
    Start(WavSink, Sender<()>),
    /// Finish the file and report.
    Stop(Sender<Result<TrackStats>>),
    /// Close the device and end the thread.
    Close,
}

/// One open microphone. See the [crate docs](crate) for the data flow.
pub struct MicSource {
    device: DeviceInfo,
    config: cpal::SupportedStreamConfig,
    meter: LevelMeter,
    health: HealthMeter,
    tx: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
    recording: bool,
}

/// State shared between the real-time callback and the rest.
#[derive(Clone)]
struct Shared {
    clock: SharedClock,
    meter: LevelMeter,
    health: HealthMeter,
    /// Buffers sent but not yet handled by the mic thread.
    queued: Arc<AtomicU64>,
    sample_rate: u32,
    channels: u16,
}

impl MicSource {
    fn open(
        device: DeviceInfo,
        cpal_device: cpal::Device,
        config: cpal::SupportedStreamConfig,
        clock: SharedClock,
    ) -> Result<Self> {
        let health = HealthMeter::new(clock.clone());
        health.set_expected_rate(config.sample_rate() as f32);
        let shared = Shared {
            clock,
            meter: LevelMeter::new(),
            health: health.clone(),
            queued: Arc::new(AtomicU64::new(0)),
            sample_rate: config.sample_rate(),
            channels: config.channels(),
        };
        let (tx, rx) = mpsc::channel::<Msg>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();

        // cpal streams can't move between threads on every platform, so the
        // stream lives its whole life on this dedicated thread.
        let thread = {
            let (info, shared, tx) = (device.clone(), shared.clone(), tx.clone());
            std::thread::Builder::new()
                .name(format!("tinybooth-{}", device.label()))
                .spawn(move || run_mic(info, cpal_device, config, shared, tx, rx, ready_tx))
                .map_err(|e| Error::device(&device, format!("cannot start audio thread: {e}")))?
        };
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(MicSource {
                device,
                config,
                meter: shared.meter,
                health,
                tx,
                thread: Some(thread),
                recording: false,
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(Error::device(&device, "audio thread exited unexpectedly"))
            }
        }
    }

    fn gone(&self) -> Error {
        Error::device(&self.device, "audio thread is not running")
    }
}

impl Source for MicSource {
    fn start_recording(&mut self, path: &Path) -> Result<()> {
        if self.recording {
            return Err(Error::device(&self.device, "already recording"));
        }
        let sink = WavSink::create(path, self.config.sample_rate(), self.config.channels())?;
        let (done_tx, done_rx) = mpsc::channel();
        self.tx.send(Msg::Start(sink, done_tx)).map_err(|_| self.gone())?;
        done_rx.recv().map_err(|_| self.gone())?;
        self.recording = true;
        Ok(())
    }

    fn stop_recording(&mut self) -> Result<TrackStats> {
        if !self.recording {
            return Ok(TrackStats::default());
        }
        self.recording = false;
        let (done_tx, done_rx) = mpsc::channel();
        self.tx.send(Msg::Stop(done_tx)).map_err(|_| self.gone())?;
        done_rx.recv().map_err(|_| self.gone())?
    }

    fn level(&self) -> Option<f32> {
        Some(self.meter.take())
    }

    fn health(&self) -> Health {
        self.health.snapshot()
    }
}

impl Drop for MicSource {
    fn drop(&mut self) {
        let _ = self.stop_recording();
        let _ = self.tx.send(Msg::Close);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The mic thread: owns the stream; writes audio to a file while recording.
fn run_mic(
    info: DeviceInfo,
    device: cpal::Device,
    config: cpal::SupportedStreamConfig,
    shared: Shared,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ready: Sender<Result<()>>,
) {
    let stream = match build_stream(&device, &config, tx, shared.clone()) {
        Ok(stream) => stream,
        Err(e) => {
            let _ = ready.send(Err(Error::device(&info, e)));
            return;
        }
    };
    if let Err(e) = stream.play() {
        let _ = ready.send(Err(Error::device(&info, format!("cannot start: {e}"))));
        return;
    }
    let _ = ready.send(Ok(()));
    let mut writer = Writer::new(shared);
    pump(&rx, &mut writer);
    drop(stream);
}

/// The file-writing half of the mic thread, separate so it can be tested
/// without audio hardware.
struct Writer {
    shared: Shared,
    take: Option<Take>,
}

/// One recording in progress.
struct Take {
    sink: WavSink,
    first_media_at: Option<Duration>,
    error: Option<Error>,
}

impl Writer {
    fn new(shared: Shared) -> Self {
        Writer { shared, take: None }
    }

    fn audio(&mut self, samples: &[f32], captured_at: Duration) {
        if let Some(take) = &mut self.take {
            take.first_media_at.get_or_insert(captured_at);
            if take.error.is_none() {
                if let Err(e) = take.sink.write(samples) {
                    self.shared.health.fail(format!("cannot write audio: {e}"));
                    take.error = Some(e);
                }
            }
        }
    }

    fn start(&mut self, sink: WavSink) {
        self.take = Some(Take {
            sink,
            first_media_at: None,
            error: None,
        });
    }

    fn stop(&mut self) -> Result<TrackStats> {
        let Some(take) = self.take.take() else {
            return Ok(TrackStats::default());
        };
        let last_media_at = self.shared.clock.now();
        let frames = take.sink.finish()?;
        if let Some(e) = take.error {
            return Err(e);
        }
        let seconds = frames as f64 / self.shared.sample_rate as f64;
        let note = format!(
            "{} · {:.1} s",
            describe_format(self.shared.sample_rate, self.shared.channels),
            seconds
        );
        Ok(TrackStats {
            first_media_at: take.first_media_at,
            last_media_at: Some(last_media_at),
            note: Some(note),
        })
    }
}

/// Handle messages until the source is closed.
fn pump(rx: &Receiver<Msg>, writer: &mut Writer) {
    loop {
        let msg = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(msg) => msg,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match msg {
            Msg::Audio(samples, at) => {
                let left = writer
                    .shared
                    .queued
                    .fetch_sub(1, Ordering::Relaxed)
                    .saturating_sub(1);
                writer.shared.health.set_backlog(left);
                writer.audio(&samples, at);
            }
            Msg::Start(sink, done) => {
                writer.start(sink);
                let _ = done.send(());
            }
            Msg::Stop(done) => {
                // Audio captured before the stop request is already queued
                // ahead of it, so the file ends where it was asked to.
                let _ = done.send(writer.stop());
            }
            Msg::Close => break,
        }
    }
    let _ = writer.stop();
}

fn build_stream(
    device: &cpal::Device,
    config: &cpal::SupportedStreamConfig,
    tx: Sender<Msg>,
    shared: Shared,
) -> std::result::Result<cpal::Stream, String> {
    let stream_config = config.config();
    match config.sample_format() {
        SampleFormat::F32 => typed_stream::<f32>(device, stream_config, tx, shared),
        SampleFormat::F64 => typed_stream::<f64>(device, stream_config, tx, shared),
        SampleFormat::I16 => typed_stream::<i16>(device, stream_config, tx, shared),
        SampleFormat::I32 => typed_stream::<i32>(device, stream_config, tx, shared),
        SampleFormat::I8 => typed_stream::<i8>(device, stream_config, tx, shared),
        SampleFormat::U8 => typed_stream::<u8>(device, stream_config, tx, shared),
        SampleFormat::U16 => typed_stream::<u16>(device, stream_config, tx, shared),
        other => Err(format!("unsupported sample format {other}")),
    }
}

fn typed_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tx: Sender<Msg>,
    shared: Shared,
) -> std::result::Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let health = shared.health.clone();
    let mut gaps = GapDetector::new(GAP_TOLERANCE);
    let channels = u64::from(shared.channels.max(1));
    let rate = f64::from(shared.sample_rate.max(1));
    device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], info: &cpal::InputCallbackInfo| {
                // This runs on the real-time audio thread: no locks, no disk.
                let ts = info.timestamp();
                // The samples were captured slightly before this callback ran.
                let latency = ts.callback.saturating_duration_since(ts.capture);
                let captured_at = shared.clock.now().saturating_sub(latency);

                let frames = data.len() as u64 / channels;
                let length = Duration::from_secs_f64(frames as f64 / rate);
                let start = ts.capture.saturating_duration_since(StreamInstant::ZERO);
                if let Some(gap) = gaps.observe(start, length) {
                    shared.health.dropped(gap);
                }
                shared.health.frames(frames);
                shared.health.add_bytes(data.len() as u64 * 4);

                let samples = to_f32(data);
                shared.meter.record(&samples);
                shared.queued.fetch_add(1, Ordering::Relaxed);
                let _ = tx.send(Msg::Audio(samples, captured_at));
            },
            move |err| health.fail(err.to_string()),
            None,
        )
        .map_err(|e| format!("cannot open input stream: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    use tinybooth_core::{HealthLevel, ManualClock};

    fn shared(clock: SharedClock) -> Shared {
        Shared {
            health: HealthMeter::new(clock.clone()),
            clock,
            meter: LevelMeter::new(),
            queued: Arc::new(AtomicU64::new(0)),
            sample_rate: 48_000,
            channels: 1,
        }
    }

    fn audio(tx: &Sender<Msg>, s: &Shared, samples: Vec<f32>, at_ms: u64) {
        s.queued.fetch_add(1, Ordering::Relaxed);
        tx.send(Msg::Audio(samples, Duration::from_millis(at_ms)))
            .unwrap();
    }

    #[test]
    fn writes_only_while_recording() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.wav");
        let s = shared(Arc::new(ManualClock::new()));
        let (tx, rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let (stats_tx, stats_rx) = mpsc::channel();

        audio(&tx, &s, vec![0.9; 10], 5); // before recording: measured, not written
        tx.send(Msg::Start(WavSink::create(&path, 48_000, 1).unwrap(), done_tx))
            .unwrap();
        audio(&tx, &s, vec![0.1, 0.2], 20);
        audio(&tx, &s, vec![0.3], 30);
        tx.send(Msg::Stop(stats_tx)).unwrap();
        audio(&tx, &s, vec![0.9; 10], 40); // after: not written
        tx.send(Msg::Close).unwrap();

        pump(&rx, &mut Writer::new(s.clone()));
        done_rx.recv().unwrap();
        let stats = stats_rx.recv().unwrap().unwrap();
        assert_eq!(stats.first_media_at, Some(Duration::from_millis(20)));
        assert_eq!(hound::WavReader::open(&path).unwrap().len(), 3);
        assert_eq!(s.queued.load(Ordering::Relaxed), 0, "backlog drained");
    }

    #[test]
    fn closing_while_recording_still_finishes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.wav");
        let s = shared(Arc::new(ManualClock::new()));
        let (tx, rx) = mpsc::channel();
        let (done_tx, _done_rx) = mpsc::channel();
        tx.send(Msg::Start(WavSink::create(&path, 48_000, 1).unwrap(), done_tx))
            .unwrap();
        audio(&tx, &s, vec![0.5; 4], 0);
        drop(tx); // the stream went away
        pump(&rx, &mut Writer::new(s));
        assert_eq!(hound::WavReader::open(&path).unwrap().len(), 4);
    }

    #[test]
    fn a_failing_disk_turns_the_light_red() {
        let s = shared(Arc::new(ManualClock::new()));
        let mut writer = Writer::new(s.clone());
        let dir = tempfile::tempdir().unwrap();
        writer.start(WavSink::create(&dir.path().join("x.wav"), 48_000, 1).unwrap());
        writer.take.as_mut().unwrap().error = Some(Error::Backend("disk full".into()));
        s.health.fail("cannot write audio: disk full");
        assert_eq!(s.health.snapshot().level, HealthLevel::Dropping);
        assert!(writer.stop().is_err());
    }

    /// Talks to real audio hardware: run with `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs a microphone"]
    fn lists_real_microphones() {
        let devices = AudioBackend::new().devices().unwrap();
        for d in &devices {
            println!("{} {:?}", d.name, d.detail);
        }
        assert!(devices.iter().all(|d| d.kind == DeviceKind::Microphone));
    }
}
