//! Cameras via AVFoundation.
//!
//! One camera = one `AVCaptureSession`:
//!
//! ```text
//! AVCaptureDevice ─► AVCaptureDeviceInput ─► AVCaptureSession ─► AVCaptureMovieFileOutput ─► camN.mov
//!                                                                   (hardware H.264)
//! ```
//!
//! The session asks for 1080p and falls back to the camera's best preset.
//! UVC webcams deliver compressed MJPEG over USB on their own when the
//! bandwidth requires it, so three 1080p webcams fit on USB 2.0 busses.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession, AVCaptureDeviceInput,
    AVCaptureDevicePosition, AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternal,
    AVCaptureFileOutput, AVCaptureFileOutputRecordingDelegate, AVCaptureMovieFileOutput, AVCaptureSession,
    AVCaptureSessionPreset, AVCaptureSessionPreset1920x1080, AVCaptureSessionPresetHigh,
    AVErrorRecordingSuccessfullyFinishedKey, AVMediaTypeVideo,
};
use objc2_core_media::{CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_foundation::{NSArray, NSError, NSNumber, NSObject, NSObjectProtocol, NSString, NSURL};
use tinybooth_core::{DeviceInfo, DeviceKind, Error, RecordContext, Recorder, Result, TrackStats};

use crate::actor::{self, Capture};
use crate::util::{RecState, describe};

/// How long to wait for a camera to deliver its first frame.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for a file to be finalized after stopping.
const STOP_TIMEOUT: Duration = Duration::from_secs(20);

/// List connected cameras (built-in, USB/UVC, and Continuity cameras).
pub fn list() -> Vec<DeviceInfo> {
    // SAFETY: plain AVFoundation queries with valid constant arguments.
    unsafe {
        let types = NSArray::from_slice(&[
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            AVCaptureDeviceTypeExternal,
        ]);
        let discovery = AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &types,
            AVMediaTypeVideo,
            AVCaptureDevicePosition::Unspecified,
        );
        discovery
            .devices()
            .iter()
            .map(|d| {
                let dims = CMVideoFormatDescriptionGetDimensions(&d.activeFormat().formatDescription());
                DeviceInfo::new(
                    d.uniqueID().to_string(),
                    DeviceKind::Camera,
                    d.localizedName().to_string(),
                )
                .with_detail(format!("{}x{}", dims.width, dims.height))
            })
            .collect()
    }
}

/// Prepare a camera recorder (opens the camera, doesn't record yet).
pub fn open(device: &DeviceInfo, path: &Path, ctx: &RecordContext) -> Result<Box<dyn Recorder>> {
    let device_for_thread = device.clone();
    let path = path.to_path_buf();
    let state = Arc::new(RecState::new(ctx.clock.clone()));
    let recorder = actor::spawn(device, move || {
        CameraCapture::new(device_for_thread, &path, state)
    })?;
    Ok(Box::new(recorder))
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and we don't implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "TinyboothFileRecordingDelegate"]
    #[ivars = Arc<RecState>]
    struct FileRecordingDelegate;

    unsafe impl NSObjectProtocol for FileRecordingDelegate {}

    unsafe impl AVCaptureFileOutputRecordingDelegate for FileRecordingDelegate {
        #[unsafe(method(captureOutput:didStartRecordingToOutputFileAtURL:fromConnections:))]
        fn did_start_recording(
            &self,
            _output: &AVCaptureFileOutput,
            _file_url: &NSURL,
            _connections: &NSArray<AVCaptureConnection>,
        ) {
            self.ivars().mark_started();
        }

        #[unsafe(method(captureOutput:didFinishRecordingToOutputFileAtURL:fromConnections:error:))]
        fn did_finish_recording(
            &self,
            _output: &AVCaptureFileOutput,
            _file_url: &NSURL,
            _connections: &NSArray<AVCaptureConnection>,
            error: Option<&NSError>,
        ) {
            let failure = error.filter(|e| !finished_successfully(e)).map(describe);
            self.ivars().mark_finished(failure);
        }
    }
);

impl FileRecordingDelegate {
    fn new(state: Arc<RecState>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(state);
        // SAFETY: NSObject's init is always safe to call on a fresh allocation.
        unsafe { msg_send![super(this), init] }
    }
}

/// AVFoundation sometimes reports an "error" whose user info says the file
/// is actually complete and fine (e.g. the disk-space limit was reached).
fn finished_successfully(error: &NSError) -> bool {
    // SAFETY: reading a constant key, then a dictionary lookup.
    unsafe {
        let Some(key) = AVErrorRecordingSuccessfullyFinishedKey else {
            return false;
        };
        error
            .userInfo()
            .objectForKey(key)
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .is_some_and(|n| n.boolValue())
    }
}

struct CameraCapture {
    device: DeviceInfo,
    session: Retained<AVCaptureSession>,
    output: Retained<AVCaptureMovieFileOutput>,
    delegate: Retained<FileRecordingDelegate>,
    url: Retained<NSURL>,
    state: Arc<RecState>,
    resolution: String,
}

impl CameraCapture {
    fn new(device: DeviceInfo, path: &Path, state: Arc<RecState>) -> Result<Self> {
        // SAFETY: standard AVFoundation setup, all on this (the actor) thread.
        unsafe {
            let av_device = AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(&device.id))
                .ok_or_else(|| Error::device(&device, "not connected any more"))?;
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&av_device)
                .map_err(|e| Error::device(&device, format!("cannot open camera: {}", describe(&e))))?;

            let session = AVCaptureSession::new();
            session.beginConfiguration();
            if !session.canAddInput(&input) {
                session.commitConfiguration();
                return Err(Error::device(&device, "camera is busy (in use by another app?)"));
            }
            session.addInput(&input);

            let preset: &AVCaptureSessionPreset = match AVCaptureSessionPreset1920x1080 {
                p if session.canSetSessionPreset(p) => p,
                _ => AVCaptureSessionPresetHigh,
            };
            session.setSessionPreset(preset);

            let output = AVCaptureMovieFileOutput::new();
            // Write a recoverable fragment every 2 s: a crash loses at most that.
            output.setMovieFragmentInterval(CMTime::new(2, 1));
            if !session.canAddOutput(&output) {
                session.commitConfiguration();
                return Err(Error::device(&device, "cannot record this camera to a file"));
            }
            session.addOutput(&output);
            session.commitConfiguration();

            let dims = CMVideoFormatDescriptionGetDimensions(&av_device.activeFormat().formatDescription());
            let path_str = path
                .to_str()
                .ok_or_else(|| Error::device(&device, "output path is not valid UTF-8"))?;
            Ok(CameraCapture {
                url: NSURL::fileURLWithPath(&NSString::from_str(path_str)),
                delegate: FileRecordingDelegate::new(state.clone()),
                resolution: format!("{}x{}", dims.width, dims.height),
                device,
                session,
                output,
                state,
            })
        }
    }
}

impl Capture for CameraCapture {
    fn start(&mut self) -> Result<()> {
        // SAFETY: objects were created on this thread and are used only here.
        unsafe {
            self.session.startRunning();
            if !self.session.isRunning() {
                return Err(Error::device(&self.device, "camera did not start"));
            }
            self.output.startRecordingToOutputFileURL_recordingDelegate(
                &self.url,
                ProtocolObject::from_ref(&*self.delegate),
            );
        }
        let events = self
            .state
            .wait(START_TIMEOUT, |e| e.started.is_some() || e.finished.is_some());
        if let Some(Some(error)) = events.finished {
            // SAFETY: as above.
            unsafe { self.session.stopRunning() };
            return Err(Error::device(&self.device, error));
        }
        // If the first frame is slow we keep going; the manifest will say if
        // the camera never delivered anything.
        Ok(())
    }

    fn stop(&mut self) -> Result<TrackStats> {
        // SAFETY: as above.
        unsafe { self.output.stopRecording() };
        let stopped_at = self.state.now();
        let events = self.state.wait(STOP_TIMEOUT, |e| e.finished.is_some());
        // SAFETY: as above.
        unsafe { self.session.stopRunning() };
        match events.finished {
            None => Err(Error::device(&self.device, "timed out finishing the video file")),
            Some(Some(error)) => Err(Error::device(&self.device, error)),
            Some(None) => Ok(TrackStats {
                first_media_at: events.started,
                last_media_at: Some(stopped_at),
                note: Some(format!("{} · H.264", self.resolution)),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Talks to real hardware: `cargo test -p tinybooth-macos -- --ignored`.
    #[test]
    #[ignore = "needs camera hardware"]
    fn lists_real_cameras() {
        for cam in list() {
            println!("{} {} {:?}", cam.id, cam.name, cam.detail);
        }
    }
}
