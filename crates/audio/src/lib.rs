//! # tinybooth-audio
//!
//! Records microphones to WAV files. Built on [`cpal`] (cross-platform audio:
//! CoreAudio on macOS, WASAPI on Windows, ALSA/PipeWire on Linux), so this
//! crate already works on every platform.
//!
//! ## How a microphone recording flows
//!
//! ```text
//!  sound card ──► cpal callback (real-time thread)
//!                   │  convert to f32, update level meter,
//!                   │  note the time of the very first buffer
//!                   ▼
//!               channel (queue) ──► writer thread ──► WavSink ──► micN-....wav
//! ```
//!
//! The real-time callback must never wait on the disk, so it only hands
//! buffers to a queue; a separate writer thread does the file I/O.

pub mod wav;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use tinybooth_core::level::LevelMeter;
use tinybooth_core::{
    Backend, DeviceInfo, DeviceKind, Error, Permission, RecordContext, Recorder, Result, SharedClock,
    TrackStats,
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

    fn open(&self, device: &DeviceInfo, path: &Path, ctx: &RecordContext) -> Result<Box<dyn Recorder>> {
        let cpal_device = self.find(device)?;
        let config = cpal_device
            .default_input_config()
            .map_err(|e| Error::device(device, format!("no usable input format: {e}")))?;
        Ok(Box::new(MicRecorder {
            device: device.clone(),
            cpal_device: Some(cpal_device),
            config,
            path: path.to_path_buf(),
            clock: ctx.clock.clone(),
            meter: LevelMeter::new(),
            worker: None,
        }))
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

/// Records one microphone. See the [crate docs](crate) for the data flow.
pub struct MicRecorder {
    device: DeviceInfo,
    cpal_device: Option<cpal::Device>,
    config: cpal::SupportedStreamConfig,
    path: PathBuf,
    clock: SharedClock,
    meter: LevelMeter,
    worker: Option<Worker>,
}

struct Worker {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Result<TrackStats>>,
}

/// State shared between the real-time callback and the recorder.
#[derive(Clone)]
struct Shared {
    clock: SharedClock,
    meter: LevelMeter,
    first_media_at: Arc<OnceLock<Duration>>,
    stream_error: Arc<Mutex<Option<String>>>,
}

impl Recorder for MicRecorder {
    fn start(&mut self) -> Result<()> {
        let device = self
            .cpal_device
            .take()
            .ok_or_else(|| Error::device(&self.device, "already started"))?;
        let sink = WavSink::create(&self.path, self.config.sample_rate(), self.config.channels())?;
        let shared = Shared {
            clock: self.clock.clone(),
            meter: self.meter.clone(),
            first_media_at: Arc::new(OnceLock::new()),
            stream_error: Arc::new(Mutex::new(None)),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();

        // cpal streams can't move between threads on every platform, so the
        // stream lives its whole life on this dedicated thread.
        let config = self.config;
        let info = self.device.clone();
        let stop_flag = stop.clone();
        let handle = std::thread::Builder::new()
            .name(format!("tinybooth-{}", info.label()))
            .spawn(move || run_stream(info, device, config, sink, shared, stop_flag, ready_tx))
            .map_err(|e| Error::device(&self.device, format!("cannot start audio thread: {e}")))?;

        match ready_rx.recv() {
            Ok(Ok(())) => {
                self.worker = Some(Worker { stop, handle });
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                let _ = handle.join();
                Err(Error::device(&self.device, "audio thread exited unexpectedly"))
            }
        }
    }

    fn stop(&mut self) -> Result<TrackStats> {
        let Some(worker) = self.worker.take() else {
            return Ok(TrackStats::default());
        };
        worker.stop.store(true, Ordering::SeqCst);
        worker
            .handle
            .join()
            .unwrap_or_else(|_| Err(Error::device(&self.device, "audio thread crashed")))
    }

    fn level(&self) -> Option<f32> {
        Some(self.meter.take())
    }
}

impl Drop for MicRecorder {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn run_stream(
    info: DeviceInfo,
    device: cpal::Device,
    config: cpal::SupportedStreamConfig,
    mut sink: WavSink,
    shared: Shared,
    stop: Arc<AtomicBool>,
    ready: Sender<Result<()>>,
) -> Result<TrackStats> {
    let (tx, rx) = mpsc::channel::<Vec<f32>>();
    let stream = match build_stream(&device, &config, tx, shared.clone()) {
        Ok(stream) => stream,
        Err(e) => {
            let _ = ready.send(Err(Error::device(&info, &e)));
            return Err(Error::device(&info, e));
        }
    };
    if let Err(e) = stream.play() {
        let message = format!("cannot start: {e}");
        let _ = ready.send(Err(Error::device(&info, &message)));
        return Err(Error::device(&info, message));
    }
    let _ = ready.send(Ok(()));

    let write_result = pump(&rx, &mut sink, &stop);
    drop(stream); // stops the callbacks; the sender inside it is dropped too
    // Write whatever arrived between the stop request and the stream closing.
    let drain_result = rx.try_iter().try_for_each(|buf| sink.write(&buf));
    let last_media_at = shared.clock.now();
    let frames = sink.finish()?;
    write_result?;
    drain_result?;

    let seconds = frames as f64 / config.sample_rate() as f64;
    let mut note = format!(
        "{} · {:.1} s",
        describe_format(config.sample_rate(), config.channels()),
        seconds
    );
    if let Some(err) = shared.stream_error.lock().unwrap().take() {
        note.push_str(&format!(" · warning: {err}"));
    }
    Ok(TrackStats {
        first_media_at: shared.first_media_at.get().copied(),
        last_media_at: Some(last_media_at),
        note: Some(note),
    })
}

/// Move buffers from the queue to the file until asked to stop.
fn pump(rx: &Receiver<Vec<f32>>, sink: &mut WavSink, stop: &AtomicBool) -> Result<()> {
    while !stop.load(Ordering::SeqCst) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(buf) => sink.write(&buf)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

fn build_stream(
    device: &cpal::Device,
    config: &cpal::SupportedStreamConfig,
    tx: Sender<Vec<f32>>,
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
    tx: Sender<Vec<f32>>,
    shared: Shared,
) -> std::result::Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let errors = shared.stream_error.clone();
    device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], info: &cpal::InputCallbackInfo| {
                // This runs on the real-time audio thread: no locks, no disk.
                if shared.first_media_at.get().is_none() {
                    // The samples were captured slightly before this callback
                    // ran; subtract that latency for a more precise start time.
                    let ts = info.timestamp();
                    let latency = ts.callback.saturating_duration_since(ts.capture);
                    let _ = shared
                        .first_media_at
                        .set(shared.clock.now().saturating_sub(latency));
                }
                let samples = to_f32(data);
                shared.meter.record(&samples);
                let _ = tx.send(samples);
            },
            move |err| {
                if let Ok(mut slot) = errors.lock() {
                    slot.get_or_insert_with(|| err.to_string());
                }
            },
            None,
        )
        .map_err(|e| format!("cannot open input stream: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pump_writes_until_stopped_then_returns() {
        let dir = tempfile::tempdir().unwrap();
        let mut sink = WavSink::create(&dir.path().join("p.wav"), 48_000, 1).unwrap();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        tx.send(vec![0.1, 0.2]).unwrap();
        tx.send(vec![0.3]).unwrap();

        let stopper = stop.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            stopper.store(true, Ordering::SeqCst);
        });
        pump(&rx, &mut sink, &stop).unwrap();
        t.join().unwrap();
        assert_eq!(sink.frames(), 3);
    }

    #[test]
    fn pump_returns_when_the_stream_goes_away() {
        let dir = tempfile::tempdir().unwrap();
        let mut sink = WavSink::create(&dir.path().join("d.wav"), 48_000, 1).unwrap();
        let (tx, rx) = mpsc::channel();
        tx.send(vec![0.5]).unwrap();
        drop(tx);
        pump(&rx, &mut sink, &AtomicBool::new(false)).unwrap();
        assert_eq!(sink.frames(), 1);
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
