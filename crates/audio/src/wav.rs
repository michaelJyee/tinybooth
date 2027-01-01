//! Writing audio to WAV files. Pure file I/O with no audio hardware, so it is
//! fully unit-tested.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cpal::{FromSample, Sample};
use tinybooth_core::{Error, Result};

/// How often the WAV header is rewritten so that a crash or power cut loses
/// at most this much audio.
pub const CHECKPOINT_EVERY: Duration = Duration::from_secs(2);

/// The most audio one WAV file can hold. Its header stores sizes as 32-bit
/// numbers, which stop at 4 GB; a little is kept free for the header itself.
const MAX_SAMPLES: u64 = (u32::MAX as u64 - 1024) / 4;

/// Silence is written in pieces of at most this many samples, so a long one
/// needs no more memory than a short one.
const SILENCE_CHUNK: usize = 4096;

/// Writes interleaved `f32` samples to a 32-bit float WAV file.
///
/// Float WAV keeps the microphone's full quality (nothing is rounded) and is
/// read by every editor (Premiere, Resolve, Final Cut, Audacity, Reaper...).
pub struct WavSink {
    writer: hound::WavWriter<BufWriter<File>>,
    path: PathBuf,
    channels: u16,
    samples: u64,
    last_checkpoint: Instant,
}

impl WavSink {
    pub fn create(path: &Path, sample_rate: u32, channels: u16) -> Result<Self> {
        if channels == 0 || sample_rate == 0 {
            return Err(Error::Backend(format!(
                "invalid audio format: {sample_rate} Hz, {channels} channels"
            )));
        }
        let spec = hound::WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let writer = hound::WavWriter::create(path, spec).map_err(|e| wav_error("creating", path, e))?;
        Ok(WavSink {
            writer,
            path: path.to_path_buf(),
            channels,
            samples: 0,
            last_checkpoint: Instant::now(),
        })
    }

    /// Append interleaved samples (`L R L R ...` for stereo). Writes nothing
    /// and fails if they don't fit in a WAV file any more.
    pub fn write(&mut self, interleaved: &[f32]) -> Result<()> {
        self.check_room(interleaved.len() as u64)?;
        for &s in interleaved {
            self.writer
                .write_sample(s)
                .map_err(|e| wav_error("writing", &self.path, e))?;
        }
        self.samples += interleaved.len() as u64;
        if self.last_checkpoint.elapsed() >= CHECKPOINT_EVERY {
            self.checkpoint()?;
        }
        Ok(())
    }

    /// Append this many frames of silence, on every channel. Writes nothing
    /// and fails if they don't fit in a WAV file any more.
    pub fn write_silence(&mut self, frames: u64) -> Result<()> {
        let mut left = frames.saturating_mul(u64::from(self.channels));
        // Check the whole length first, rather than fill the disk with hours
        // of silence only to fail at the end.
        self.check_room(left)?;
        while left > 0 {
            let n = left.min(SILENCE_CHUNK as u64);
            self.write(&[0.0; SILENCE_CHUNK][..n as usize])?;
            left -= n;
        }
        Ok(())
    }

    /// Fail if `samples` more would take the file past [`MAX_SAMPLES`].
    /// Going on would overflow the sizes in the header and make the whole
    /// file unreadable.
    fn check_room(&self, samples: u64) -> Result<()> {
        if self.samples.saturating_add(samples) > MAX_SAMPLES {
            return Err(Error::Backend(format!(
                "{} has reached the 4 GB limit of WAV files",
                self.path.display()
            )));
        }
        Ok(())
    }

    /// Make everything written so far readable even if we crash right now.
    pub fn checkpoint(&mut self) -> Result<()> {
        self.last_checkpoint = Instant::now();
        // Only flush on whole frames: a half-written stereo frame would make
        // hound report an error (the data itself is still safe).
        if self.samples % self.channels as u64 == 0 {
            self.writer
                .flush()
                .map_err(|e| wav_error("writing", &self.path, e))?;
        }
        Ok(())
    }

    /// Number of complete frames (one sample per channel) written.
    pub fn frames(&self) -> u64 {
        self.samples / self.channels as u64
    }

    /// Write the final header and close the file. Returns the frame count.
    pub fn finish(self) -> Result<u64> {
        let frames = self.frames();
        let path = self.path;
        self.writer
            .finalize()
            .map_err(|e| wav_error("finishing", &path, e))?;
        Ok(frames)
    }
}

fn wav_error(action: &'static str, path: &Path, e: hound::Error) -> Error {
    match e {
        hound::Error::IoError(io) => Error::io(action, path, io),
        other => Error::Backend(format!("{action} {}: {other}", path.display())),
    }
}

/// Convert any sample type a sound card might deliver (16-bit int, 32-bit
/// int, float, ...) into `f32` in the range `-1.0..=1.0`.
pub fn to_f32<T>(samples: &[T]) -> Vec<f32>
where
    T: Sample,
    f32: FromSample<T>,
{
    samples.iter().map(|s| s.to_sample::<f32>()).collect()
}

/// Describe an audio format for people: `48 kHz · 2 ch`.
pub fn describe_format(sample_rate: u32, channels: u16) -> String {
    let khz = sample_rate as f64 / 1000.0;
    let rate = if khz.fract() == 0.0 {
        format!("{khz:.0} kHz")
    } else {
        format!("{khz:.1} kHz")
    };
    format!("{rate} · {channels} ch")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_readable_float_wav() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut sink = WavSink::create(&path, 48_000, 2).unwrap();
        sink.write(&[0.5, -0.5, 0.25, -0.25]).unwrap();
        sink.write(&[1.0, -1.0]).unwrap();
        assert_eq!(sink.frames(), 3);
        assert_eq!(sink.finish().unwrap(), 3);

        let mut reader = hound::WavReader::open(&path).unwrap();
        let spec = reader.spec();
        assert_eq!(spec.sample_rate, 48_000);
        assert_eq!(spec.channels, 2);
        assert_eq!(spec.sample_format, hound::SampleFormat::Float);
        let samples: Vec<f32> = reader.samples::<f32>().map(|s| s.unwrap()).collect();
        assert_eq!(samples, [0.5, -0.5, 0.25, -0.25, 1.0, -1.0]);
    }

    #[test]
    fn checkpoint_makes_partial_file_readable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crash.wav");
        let mut sink = WavSink::create(&path, 44_100, 1).unwrap();
        sink.write(&[0.1, 0.2, 0.3]).unwrap();
        sink.checkpoint().unwrap();
        // Simulate a crash: the sink is leaked, never finalized.
        std::mem::forget(sink);

        let reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.len(), 3, "audio up to the checkpoint survives");
    }

    #[test]
    fn checkpoint_with_half_frame_is_harmless() {
        let dir = tempfile::tempdir().unwrap();
        let mut sink = WavSink::create(&dir.path().join("h.wav"), 48_000, 2).unwrap();
        sink.write(&[0.1]).unwrap(); // half a stereo frame
        sink.checkpoint().unwrap();
        sink.write(&[0.2]).unwrap();
        assert_eq!(sink.frames(), 1);
    }

    #[test]
    fn silence_longer_than_one_chunk_is_written_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.wav");
        // Three channels: chunks end in the middle of a frame.
        let mut sink = WavSink::create(&path, 48_000, 3).unwrap();
        sink.write(&[0.5; 3]).unwrap();
        sink.write_silence(10_000).unwrap();
        sink.write(&[0.5; 3]).unwrap();
        assert_eq!(sink.finish().unwrap(), 10_002);

        let mut reader = hound::WavReader::open(&path).unwrap();
        let samples: Vec<f32> = reader.samples::<f32>().map(|s| s.unwrap()).collect();
        assert_eq!(samples.len(), 30_006);
        assert!(samples[3..30_003].iter().all(|s| *s == 0.0));
        assert_eq!(samples[30_003..], [0.5; 3]);
    }

    #[test]
    fn a_full_file_refuses_more_and_stays_readable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("full.wav");
        let mut sink = WavSink::create(&path, 48_000, 1).unwrap();
        sink.write(&[0.5; 2]).unwrap();
        // Pretend 4 GB, less one sample, is already there.
        sink.samples = MAX_SAMPLES - 1;
        assert!(sink.write_silence(2).is_err());
        assert!(sink.write_silence(u64::MAX).is_err());
        assert!(sink.write(&[0.5; 2]).is_err());
        sink.write(&[0.5]).unwrap(); // exactly full is fine
        sink.finish().unwrap();
        assert_eq!(hound::WavReader::open(&path).unwrap().len(), 3);
    }

    #[test]
    fn rejects_nonsense_formats() {
        let dir = tempfile::tempdir().unwrap();
        assert!(WavSink::create(&dir.path().join("a.wav"), 48_000, 0).is_err());
        assert!(WavSink::create(&dir.path().join("b.wav"), 0, 1).is_err());
    }

    #[test]
    fn create_in_missing_folder_is_an_io_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = WavSink::create(&dir.path().join("nope/x.wav"), 48_000, 1)
            .err()
            .unwrap();
        assert!(matches!(err, Error::Io { .. }), "{err:?}");
    }

    #[test]
    fn converts_integer_samples_to_float() {
        let converted = to_f32::<i16>(&[0, i16::MAX, i16::MIN]);
        assert_eq!(converted[0], 0.0);
        assert!((converted[1] - 1.0).abs() < 1e-4);
        assert_eq!(converted[2], -1.0);

        let unsigned = to_f32::<u16>(&[32768]);
        assert!(unsigned[0].abs() < 1e-4, "u16 midpoint is silence");

        assert_eq!(to_f32::<f32>(&[0.25]), [0.25]);
    }

    #[test]
    fn describes_formats() {
        assert_eq!(describe_format(48_000, 1), "48 kHz · 1 ch");
        assert_eq!(describe_format(44_100, 2), "44.1 kHz · 2 ch");
    }
}
