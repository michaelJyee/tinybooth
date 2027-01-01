//! Audio level metering, for the little VU meters next to each microphone.
//!
//! The audio thread calls [`LevelMeter::record`] with every buffer of samples;
//! the UI calls [`LevelMeter::take`] about ten times a second and gets the
//! loudest peak since its previous call.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// Quietest level we bother to show, in dBFS (decibels relative to full scale).
pub const FLOOR_DB: f32 = -60.0;

/// A microphone that never gets louder than this is silent, as if muted or
/// dead. It is one step of 16-bit sound, about -90 dBFS: the smallest change
/// from nothing at all that such a microphone can report. Even a quiet room
/// is normally louder, because the air and the electronics always hiss a little.
pub const SILENT_PEAK: f32 = 1.0 / 32768.0;

/// Samples from here up count as full scale: as loud as the format can say.
/// Just under `1.0`, because the top of 16-bit sound is 32767/32768.
pub const FULL_SCALE: f32 = 0.999;

/// This many moments at full scale in one buffer mean the sound is clipping
/// (its peaks are cut off flat). One or two can be a stray click.
pub const CLIPPED_MOMENTS: usize = 3;

/// Nothing but (almost) zeros? See [`SILENT_PEAK`].
pub fn is_silent(samples: &[f32]) -> bool {
    peak(samples) <= SILENT_PEAK
}

/// Is this buffer too loud, so that its peaks are cut off? See
/// [`CLIPPED_MOMENTS`]. `samples` are interleaved (`L R L R ...` for stereo);
/// a click that hits every channel at once still counts as one moment.
pub fn is_clipping(samples: &[f32], channels: u16) -> bool {
    samples
        .chunks(usize::from(channels.max(1)))
        .filter(|moment| moment.iter().any(|s| s.abs() >= FULL_SCALE))
        .count()
        >= CLIPPED_MOMENTS
}

/// Largest absolute sample value in a buffer, clamped to `0.0..=1.0`.
/// NaN samples (which can come from broken drivers) are ignored.
pub fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .map(|s| s.abs())
        .filter(|s| !s.is_nan())
        .fold(0.0f32, f32::max)
        .min(1.0)
}

/// Convert a linear amplitude (`1.0` = full scale) to dBFS. Silence maps to
/// [`FLOOR_DB`] instead of minus infinity.
pub fn to_dbfs(linear: f32) -> f32 {
    if linear <= 0.0 || linear.is_nan() {
        return FLOOR_DB;
    }
    (20.0 * linear.log10()).clamp(FLOOR_DB, 0.0)
}

/// Map a linear amplitude to how full a meter bar should be (`0.0..=1.0`).
/// Uses a decibel scale, because that's how loudness is perceived: speech at
/// a sensible level fills about two thirds of the bar.
pub fn meter_fraction(linear: f32) -> f32 {
    (to_dbfs(linear) - FLOOR_DB) / -FLOOR_DB
}

/// A lock-free "loudest peak since you last asked" cell, shared between the
/// audio thread (writer) and the UI (reader).
///
/// It stores an `f32` as its raw bits in an `AtomicU32`. For non-negative
/// floats, a larger number always has larger bits, so the atomic `fetch_max`
/// on the bits is a correct `max` on the floats — no locks needed in the
/// real-time audio callback.
#[derive(Clone, Debug, Default)]
pub struct LevelMeter(Arc<AtomicU32>);

impl LevelMeter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a buffer of samples (called from the audio thread).
    pub fn record(&self, samples: &[f32]) {
        let p = peak(samples);
        self.0.fetch_max(p.to_bits(), Ordering::Relaxed);
    }

    /// Return the peak since the previous `take` and reset it to silence.
    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_finds_largest_magnitude() {
        assert_eq!(peak(&[0.1, -0.7, 0.3]), 0.7);
        assert_eq!(peak(&[]), 0.0);
    }

    #[test]
    fn peak_clamps_and_ignores_nan() {
        assert_eq!(peak(&[2.5, -0.1]), 1.0);
        assert_eq!(peak(&[f32::NAN, 0.25]), 0.25);
    }

    #[test]
    fn only_near_digital_silence_is_silent() {
        assert!(is_silent(&[0.0; 8]), "a muted mic");
        assert!(is_silent(&[0.0, -SILENT_PEAK]), "the last bit flickers");
        assert!(!is_silent(&[0.0, 2.0 * SILENT_PEAK]));
        assert!(!is_silent(&[0.0, -0.0001]), "a very quiet room, -80 dBFS");
    }

    #[test]
    fn clipping_needs_more_than_a_stray_sample() {
        assert!(!is_clipping(&[0.9; 100], 1), "loud, but fine");
        assert!(!is_clipping(&[0.1, 1.0, -1.0, 0.1], 1), "a click");
        assert!(is_clipping(&[0.9, 1.0, 1.0, 1.0, 0.9], 1));
        assert!(
            is_clipping(&[1.7, 0.0, -2.5, 0.0, 1.2], 1),
            "float sound can go past 1"
        );
        let top = 32767.0 / 32768.0;
        assert!(is_clipping(&[top; 3], 1), "the loudest 16-bit sample");
    }

    #[test]
    fn clipping_counts_moments_not_channels() {
        let click = [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
        assert!(!is_clipping(&click, 4), "one moment on four channels");
        let left_only = [1.0, 0.0, 1.0, 0.0, 1.0, 0.0];
        assert!(is_clipping(&left_only, 2));
    }

    #[test]
    fn dbfs_conversion() {
        assert_eq!(to_dbfs(1.0), 0.0);
        assert!((to_dbfs(0.5) - -6.0206).abs() < 0.001);
        assert_eq!(to_dbfs(0.0), FLOOR_DB);
        assert_eq!(to_dbfs(1e-9), FLOOR_DB);
        assert_eq!(to_dbfs(f32::NAN), FLOOR_DB);
    }

    #[test]
    fn meter_fraction_spans_zero_to_one() {
        assert_eq!(meter_fraction(0.0), 0.0);
        assert_eq!(meter_fraction(1.0), 1.0);
        let half_scale = meter_fraction(0.5);
        assert!(half_scale > 0.85 && half_scale < 0.95, "{half_scale}");
    }

    #[test]
    fn meter_keeps_max_until_taken() {
        let meter = LevelMeter::new();
        meter.record(&[0.2]);
        meter.record(&[0.6, -0.1]);
        meter.record(&[0.3]);
        assert_eq!(meter.take(), 0.6);
        assert_eq!(meter.take(), 0.0, "take() resets to silence");
    }

    #[test]
    fn meter_is_shared_between_clones_and_threads() {
        let meter = LevelMeter::new();
        let writer = meter.clone();
        std::thread::spawn(move || writer.record(&[-0.9])).join().unwrap();
        assert_eq!(meter.take(), 0.9);
    }
}
