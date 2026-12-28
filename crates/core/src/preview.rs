//! Small live previews of cameras.
//!
//! The camera code shrinks frames in hardware to about [`PREVIEW_WIDTH`]
//! pixels wide, turns a few of them per second into JPEG images
//! ([`encode_bgra_jpeg`]) and puts the newest one in a [`PreviewSlot`]. The UI
//! polls the slot and only fetches the image when its `seq` number changed.
//!
//! Previews never slow the recording down: they are made from a separate,
//! tiny copy of the video, and if the preview code is late macOS simply
//! discards frames for it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Width previews are scaled to (height follows the camera's shape).
pub const PREVIEW_WIDTH: u32 = 320;
/// JPEG quality, 1–100. Small previews look fine at 70.
pub const JPEG_QUALITY: u8 = 70;
/// How often a new preview image is made while idle…
pub const INTERVAL_IDLE: Duration = Duration::from_millis(125);
/// …and while recording (fewer images, to leave even more headroom).
pub const INTERVAL_RECORDING: Duration = Duration::from_millis(250);

/// One preview image.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    /// Increases by one with every new image.
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub jpeg: Arc<Vec<u8>>,
}

#[derive(Debug, Default)]
struct SlotInner {
    latest: Mutex<Option<Preview>>,
    disabled: AtomicBool,
}

/// Holds the newest preview of one source. Cloning gives another handle to
/// the same slot.
#[derive(Clone, Debug, Default)]
pub struct PreviewSlot(Arc<SlotInner>);

impl PreviewSlot {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store a new image.
    pub fn publish(&self, width: u32, height: u32, jpeg: Vec<u8>) {
        let mut latest = self.0.latest.lock().unwrap_or_else(|p| p.into_inner());
        let seq = latest.as_ref().map_or(1, |p| p.seq + 1);
        *latest = Some(Preview {
            seq,
            width,
            height,
            jpeg: Arc::new(jpeg),
        });
    }

    /// The newest image, if any.
    pub fn latest(&self) -> Option<Preview> {
        self.0.latest.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The `seq` of the newest image (cheap: doesn't copy the image).
    pub fn seq(&self) -> Option<u64> {
        self.0
            .latest
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|p| p.seq)
    }

    /// Turn image-making on or off. While off, producers should skip the
    /// (small) JPEG work entirely.
    pub fn set_enabled(&self, on: bool) {
        self.0.disabled.store(!on, Ordering::Relaxed);
        if !on {
            *self.0.latest.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
    }

    pub fn is_enabled(&self) -> bool {
        !self.0.disabled.load(Ordering::Relaxed)
    }
}

/// Encode a BGRA image (4 bytes per pixel, rows `stride` bytes apart) as JPEG.
pub fn encode_bgra_jpeg(width: u32, height: u32, stride: usize, bgra: &[u8]) -> Option<Vec<u8>> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || stride < w * 4 || bgra.len() < stride * (h - 1) + w * 4 {
        return None;
    }
    // The encoder wants tightly packed rows; hardware buffers often pad them.
    let packed: std::borrow::Cow<[u8]> = if stride == w * 4 {
        std::borrow::Cow::Borrowed(&bgra[..w * h * 4])
    } else {
        let mut rows = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            rows.extend_from_slice(&bgra[row * stride..row * stride + w * 4]);
        }
        std::borrow::Cow::Owned(rows)
    };
    let mut out = Vec::with_capacity(w * h / 4);
    let encoder = jpeg_encoder::Encoder::new(&mut out, JPEG_QUALITY);
    encoder
        .encode(
            &packed,
            width as u16,
            height as u16,
            jpeg_encoder::ColorType::Bgra,
        )
        .ok()?;
    Some(out)
}

/// Preview height for a camera of `width`×`height`, scaled to
/// [`PREVIEW_WIDTH`] wide and rounded to an even number.
pub fn preview_size(width: u32, height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (PREVIEW_WIDTH, PREVIEW_WIDTH * 9 / 16);
    }
    let h = (PREVIEW_WIDTH as f64 * height as f64 / width as f64).round() as u32;
    (PREVIEW_WIDTH, (h / 2 * 2).max(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, stride: usize) -> Vec<u8> {
        let mut v = vec![0u8; stride * h];
        for row in 0..h {
            for px in 0..w {
                v[row * stride + px * 4..row * stride + px * 4 + 4].copy_from_slice(&[40, 80, 200, 255]);
            }
        }
        v
    }

    #[test]
    fn encodes_a_valid_jpeg() {
        let jpeg = encode_bgra_jpeg(32, 18, 32 * 4, &solid(32, 18, 128)).unwrap();
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "JPEG start marker");
        assert_eq!(&jpeg[jpeg.len() - 2..], &[0xFF, 0xD9], "JPEG end marker");
    }

    #[test]
    fn handles_padded_rows() {
        let stride = 32 * 4 + 64;
        assert!(encode_bgra_jpeg(32, 18, stride, &solid(32, 18, stride)).is_some());
    }

    #[test]
    fn rejects_bad_buffers() {
        assert!(encode_bgra_jpeg(0, 10, 0, &[]).is_none());
        assert!(
            encode_bgra_jpeg(10, 10, 20, &[0; 400]).is_none(),
            "stride too small"
        );
        assert!(
            encode_bgra_jpeg(10, 10, 40, &[0; 100]).is_none(),
            "buffer too short"
        );
    }

    #[test]
    fn a_320px_preview_is_small() {
        let (w, h) = preview_size(1920, 1080);
        let jpeg = encode_bgra_jpeg(
            w,
            h,
            w as usize * 4,
            &solid(w as usize, h as usize, w as usize * 4),
        )
        .unwrap();
        assert!(jpeg.len() < 20_000, "{} bytes", jpeg.len());
    }

    #[test]
    fn preview_size_keeps_shape() {
        assert_eq!(preview_size(1920, 1080), (320, 180));
        assert_eq!(preview_size(640, 480), (320, 240));
        assert_eq!(preview_size(1080, 1920), (320, 568));
        assert_eq!(preview_size(0, 0), (320, 180));
    }

    #[test]
    fn slot_counts_up_and_can_be_disabled() {
        let slot = PreviewSlot::new();
        assert_eq!(slot.seq(), None);
        slot.publish(2, 2, vec![1]);
        slot.publish(2, 2, vec![2]);
        assert_eq!(slot.seq(), Some(2));
        assert_eq!(*slot.latest().unwrap().jpeg, vec![2]);
        slot.set_enabled(false);
        assert!(!slot.is_enabled());
        assert_eq!(slot.latest(), None);
        slot.set_enabled(true);
        assert!(slot.is_enabled());
    }
}
