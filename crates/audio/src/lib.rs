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
//! If the microphone loses data while recording, the mic thread writes
//! silence of the same length in its place, so what follows stays in sync
//! with the other tracks.
//!
//! The microphone is opened when you switch it on (so its meter and health
//! light are live) and recording only decides whether the mic thread writes
//! what arrives to a file. The real-time callback must never wait on the
//! disk, so it only hands buffers to a queue.

pub mod wav;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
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
/// for microphones (see `native_backends` in `tinybooth-platform`).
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
    /// Captured audio.
    Audio {
        samples: Vec<f32>,
        /// The clock reading when it was captured.
        captured_at: Duration,
        /// How much audio went missing just before it (usually zero).
        gap: Duration,
    },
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

impl Shared {
    /// Note what the microphone hears: for the level meter, and to warn if it's
    /// silent or too loud. Runs on the real-time audio thread.
    fn listen(&self, samples: &[f32]) {
        self.meter.record(samples);
        self.health.sound(samples, self.channels);
    }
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

    fn fixed_bits_per_second(&self) -> Option<u64> {
        // 32 bits per sample: see `WavSink`.
        Some(u64::from(self.config.sample_rate()) * u64::from(self.config.channels()) * 32)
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
    /// Length of all the gaps in this take so far…
    lost: Duration,
    /// …and the frames of silence written to fill them.
    filled: u64,
    error: Option<Error>,
}

impl Take {
    /// Write a buffer, after silence in place of the `gap` before it.
    fn write(&mut self, samples: &[f32], gap: Duration, sample_rate: u32) -> Result<()> {
        if !gap.is_zero() {
            // A gap is rarely a whole number of frames. Rounding the total,
            // not each gap, keeps the error below one frame however many
            // gaps there are.
            self.lost += gap;
            let total = frames_in(self.lost, sample_rate);
            self.sink.write_silence(total - self.filled)?;
            self.filled = total;
        }
        self.sink.write(samples)
    }
}

/// How many frames fit in `time`, to the nearest one. Whole-number math, so
/// it's exact for any length.
fn frames_in(time: Duration, sample_rate: u32) -> u64 {
    const SECOND: u128 = 1_000_000_000; // in nanoseconds
    ((time.as_nanos() * u128::from(sample_rate) + SECOND / 2) / SECOND) as u64
}

impl Writer {
    fn new(shared: Shared) -> Self {
        Writer { shared, take: None }
    }

    fn audio(&mut self, samples: &[f32], captured_at: Duration, gap: Duration) {
        if let Some(take) = &mut self.take {
            // The file begins with its first buffer, so a gap before that one
            // is not part of it: the track's start offset covers it.
            let gap = match take.first_media_at {
                Some(_) => gap,
                None => Duration::ZERO,
            };
            take.first_media_at.get_or_insert(captured_at);
            if take.error.is_none() {
                if let Err(e) = take.write(samples, gap, self.shared.sample_rate) {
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
            lost: Duration::ZERO,
            filled: 0,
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
    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Audio {
                samples,
                captured_at,
                gap,
            } => {
                let left = writer
                    .shared
                    .queued
                    .fetch_sub(1, Ordering::Relaxed)
                    .saturating_sub(1);
                writer.shared.health.set_backlog(left);
                writer.audio(&samples, captured_at, gap);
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
    let mut input = Input::new(tx, shared);
    device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], info: &cpal::InputCallbackInfo| {
                let ts = info.timestamp();
                let start = ts.capture.saturating_duration_since(StreamInstant::ZERO);
                // The samples were captured slightly before this callback ran.
                let latency = ts.callback.saturating_duration_since(ts.capture);
                input.receive(data, start, latency);
            },
            move |err| health.fail(err.to_string()),
            None,
        )
        .map_err(|e| format!("cannot open input stream: {e}"))
}

/// What the real-time callback does with each buffer, separate so it can be
/// tested without audio hardware.
struct Input {
    tx: Sender<Msg>,
    shared: Shared,
    gaps: GapDetector,
}

impl Input {
    fn new(tx: Sender<Msg>, shared: Shared) -> Self {
        Input {
            tx,
            shared,
            gaps: GapDetector::new(GAP_TOLERANCE),
        }
    }

    /// A buffer arrived. `start` is its capture time on the sound card's
    /// timeline, `latency` how long ago that was.
    ///
    /// This runs on the real-time audio thread: no locks, no disk.
    fn receive<T>(&mut self, data: &[T], start: Duration, latency: Duration)
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        let shared = &self.shared;
        let captured_at = shared.clock.now().saturating_sub(latency);

        let frames = data.len() as u64 / u64::from(shared.channels.max(1));
        let length = Duration::from_secs_f64(frames as f64 / f64::from(shared.sample_rate.max(1)));
        let gap = self.gaps.observe(start, length);
        if let Some(gap) = gap {
            shared.health.dropped(gap);
        }
        shared.health.frames(frames);
        shared.health.add_bytes(data.len() as u64 * 4);

        let samples = to_f32(data);
        shared.listen(&samples);
        shared.queued.fetch_add(1, Ordering::Relaxed);
        // Only the gap's length goes along; the mic thread makes the silence.
        let _ = self.tx.send(Msg::Audio {
            samples,
            captured_at,
            gap: gap.unwrap_or_default(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use tinybooth_core::{HealthLevel, ManualClock, SoundWarning};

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
        tx.send(Msg::Audio {
            samples,
            captured_at: Duration::from_millis(at_ms),
            gap: Duration::ZERO,
        })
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

    /// A pretend microphone at 48 kHz, connected to the real [`Input`] and
    /// [`Writer`]. Every sample it delivers is 0.5, so silence stands out.
    struct TestMic {
        clock: Arc<ManualClock>,
        input: Input,
        rx: Receiver<Msg>,
        writer: Writer,
        /// Capture time of the next buffer.
        now: Duration,
        dir: tempfile::TempDir,
    }

    impl TestMic {
        fn new(channels: u16) -> Self {
            let clock = Arc::new(ManualClock::new());
            let shared = Shared {
                channels,
                ..shared(clock.clone())
            };
            let (tx, rx) = mpsc::channel();
            TestMic {
                clock,
                input: Input::new(tx, shared.clone()),
                rx,
                writer: Writer::new(shared),
                now: Duration::from_secs(1),
                dir: tempfile::tempdir().unwrap(),
            }
        }

        fn start(&self) {
            let path = self.dir.path().join("t.wav");
            let sink = WavSink::create(&path, 48_000, self.input.shared.channels).unwrap();
            self.input.tx.send(Msg::Start(sink, mpsc::channel().0)).unwrap();
        }

        /// Deliver 480 frames (10 ms).
        fn buffer(&mut self) {
            let data = vec![0.5f32; 480 * usize::from(self.input.shared.channels)];
            self.input.receive(&data, self.now, Duration::ZERO);
            self.now += ms(10);
        }

        /// Lose this much audio.
        fn lose(&mut self, gap: Duration) {
            self.now += gap;
        }

        /// Stop recording and let the mic thread's loop handle everything
        /// sent so far.
        fn stop(&mut self) -> Result<TrackStats> {
            let (done_tx, done_rx) = mpsc::channel();
            self.input.tx.send(Msg::Stop(done_tx)).unwrap();
            self.input.tx.send(Msg::Close).unwrap();
            pump(&self.rx, &mut self.writer);
            done_rx.recv().unwrap()
        }

        /// The file as stretches of sound (`true`) or silence, in frames.
        fn file(&self) -> Vec<(bool, usize)> {
            let mut reader = hound::WavReader::open(self.dir.path().join("t.wav")).unwrap();
            let samples: Vec<f32> = reader.samples::<f32>().map(|s| s.unwrap()).collect();
            let mut runs: Vec<(bool, usize)> = Vec::new();
            for frame in samples.chunks(usize::from(self.input.shared.channels)) {
                let sound = frame[0] != 0.0;
                assert!(
                    frame.iter().all(|s| (*s != 0.0) == sound),
                    "channels stay together"
                );
                match runs.last_mut() {
                    Some((kind, n)) if *kind == sound => *n += 1,
                    _ => runs.push((sound, 1)),
                }
            }
            runs
        }
    }

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn gaps_become_silence_of_the_same_length() {
        for channels in [1, 2] {
            let mut mic = TestMic::new(channels);
            mic.start();
            mic.buffer();
            mic.lose(ms(20));
            mic.buffer();
            mic.buffer();
            mic.lose(ms(500));
            mic.buffer();
            let expected = [
                (true, 480),
                (false, 960),
                (true, 960),
                (false, 24_000),
                (true, 480),
            ];
            mic.stop().unwrap();
            assert_eq!(mic.file(), expected, "{channels} channels");
        }
    }

    #[test]
    fn a_mic_that_lost_data_stays_in_sync_with_one_that_did_not() {
        let (mut steady, mut shaky) = (TestMic::new(1), TestMic::new(2));
        steady.start();
        shaky.start();
        for n in 0..1000 {
            steady.buffer();
            if n % 97 == 50 {
                shaky.lose(ms(10)); // this buffer never arrives
            } else {
                shaky.buffer();
            }
        }
        steady.stop().unwrap();
        shaky.stop().unwrap();
        let frames = |mic: &TestMic| mic.file().iter().map(|r| r.1).sum::<usize>();
        assert!(shaky.input.shared.health.losses().0 >= 10);
        assert_eq!(frames(&steady), 480_000);
        assert_eq!(frames(&shaky), 480_000);
    }

    #[test]
    fn without_gaps_nothing_is_added() {
        for channels in [1, 2] {
            let mut mic = TestMic::new(channels);
            mic.start();
            for _ in 0..50 {
                mic.buffer();
                mic.lose(Duration::from_micros(300)); // jitter, not a gap
            }
            mic.stop().unwrap();
            assert_eq!(mic.file(), [(true, 50 * 480)], "{channels} channels");
            assert_eq!(mic.input.shared.health.losses().0, 0);
        }
    }

    #[test]
    fn a_gap_before_the_first_buffer_of_a_take_is_not_filled() {
        let mut mic = TestMic::new(1);
        mic.buffer(); // switched on, not recording yet
        mic.start();
        mic.lose(ms(100));
        mic.buffer();
        mic.lose(ms(10));
        mic.buffer();
        mic.stop().unwrap();
        assert_eq!(mic.file(), [(true, 480), (false, 480), (true, 480)]);
        assert_eq!(mic.input.shared.health.losses(), (2, ms(110)), "still counted");
    }

    #[test]
    fn gaps_while_not_recording_are_not_filled() {
        let mut mic = TestMic::new(1);
        mic.start();
        mic.buffer();
        mic.stop().unwrap();
        assert_eq!(mic.file(), [(true, 480)]);
        mic.buffer();
        mic.lose(ms(100));
        mic.buffer();
        mic.start(); // a second take starts clean
        mic.buffer();
        mic.buffer();
        mic.stop().unwrap();
        assert_eq!(mic.file(), [(true, 960)]);
        assert_eq!(mic.input.shared.health.losses(), (1, ms(100)));
    }

    #[test]
    fn rounding_does_not_add_up_over_many_gaps() {
        let mut mic = TestMic::new(1);
        mic.start();
        mic.buffer();
        // 240.4 frames each: rounded one by one, 1000 gaps would come out
        // 400 frames (8 ms) short.
        let gap = Duration::from_nanos(5_008_333);
        for _ in 0..1000 {
            mic.lose(gap);
            mic.buffer();
        }
        mic.stop().unwrap();
        let silence: usize = mic.file().iter().filter(|r| !r.0).map(|r| r.1).sum();
        assert_eq!(silence, 240_400);
    }

    #[test]
    fn silence_is_not_counted_as_received_audio() {
        let mut mic = TestMic::new(2);
        mic.start();
        mic.buffer();
        mic.lose(ms(980));
        mic.input.shared.meter.take(); // only what comes after this counts
        mic.buffer();
        assert_eq!(mic.input.shared.meter.take(), 0.5);
        mic.stop().unwrap(); // the silence is written now
        assert_eq!(mic.file()[1], (false, 47_040));
        assert_eq!(mic.input.shared.meter.take(), 0.0);
        mic.clock.advance(Duration::from_secs(1));
        let h = mic.input.shared.health.snapshot();
        assert_eq!(h.rate, Some(960.0), "two buffers, without the silence");
        assert_eq!(h.bits_per_second, Some(960 * 2 * 32));
        assert_eq!((h.dropouts, h.lost_ms), (1, 980.0));
    }

    #[test]
    fn a_gap_too_long_for_a_wav_file_ends_the_track_but_keeps_it() {
        let mut mic = TestMic::new(1);
        mic.start();
        mic.buffer();
        mic.lose(Duration::from_secs(10 * 3600)); // about 7 GB of silence
        mic.buffer();
        mic.buffer();
        let error = mic.stop().unwrap_err().to_string();
        assert!(error.contains("4 GB"), "{error}");
        let reason = mic.input.shared.health.snapshot().reason.unwrap();
        assert!(reason.contains("4 GB"), "the light says why: {reason}");
        assert_eq!(mic.file(), [(true, 480)], "what came before the gap is safe");
    }

    #[test]
    fn silence_that_fills_a_gap_is_not_a_muted_mic() {
        let mut mic = TestMic::new(1);
        mic.start();
        mic.buffer();
        mic.lose(Duration::from_secs(15));
        mic.clock.advance(Duration::from_secs(15));
        mic.buffer();
        mic.stop().unwrap(); // 15 s of silence is written now
        assert_eq!(mic.file()[1], (false, 15 * 48_000));
        // Once the light has recovered from the drop, nothing is left to warn about.
        for _ in 0..1100 {
            mic.clock.advance(ms(10));
            mic.buffer();
        }
        let h = mic.input.shared.health.snapshot();
        assert_eq!((h.level, h.sound), (HealthLevel::Good, None));
    }

    #[test]
    fn reading_the_level_does_not_hide_a_sound_warning() {
        let clock = Arc::new(ManualClock::new());
        let s = shared(clock.clone());
        s.listen(&[1.0; 10]);
        assert_eq!(s.meter.take(), 1.0); // the app asked first, and reset the meter
        assert_eq!(s.meter.take(), 0.0);
        assert_eq!(s.health.snapshot().sound, Some(SoundWarning::TooLoud));

        for _ in 0..=100 {
            clock.advance(Duration::from_millis(100));
            s.listen(&[0.0; 10]);
            s.meter.take();
        }
        assert_eq!(s.health.snapshot().sound, Some(SoundWarning::NoSound));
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
