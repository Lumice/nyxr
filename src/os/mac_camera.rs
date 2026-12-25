//! Enumerate without opening a camera. Ask permission and start the chosen
//! camera on the encoding thread, never the window thread.
use super::mac_pixels::{Image, BGRA};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_av_foundation::*;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::kCVPixelBufferPixelFormatTypeKey;
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    mpsc,
};
use std::time::{Duration, Instant};

pub struct CameraFrame<'a> {
    pub size: (i32, i32),
    pub stride: i32,
    pub data: &'a [u8],
}

const LOST: &str = "The camera was unplugged. Reconnect it and try again.";
const BUSY: &str = "The camera stopped. Close other apps using it and try again.";
const DENIED: &str = "Allow nyxr in System Settings, Privacy & Security, Camera, then try again.";
const POLL: Duration = Duration::from_millis(100);

pub fn cameras() -> Result<Vec<(String, String)>, String> {
    // All video devices, including external ones on macOS 11 through 13.
    #[allow(deprecated)]
    let devices = unsafe { AVCaptureDevice::devicesWithMediaType(AVMediaTypeVideo.unwrap()) };
    let mut list = Vec::new();
    for d in devices.to_vec() {
        // SAFETY: the array contains capture devices.
        unsafe {
            list.push((d.uniqueID().to_string(), d.localizedName().to_string()));
        }
    }
    if list.is_empty() {
        return Err("No camera found. Connect a camera and try again.".into());
    }
    Ok(list)
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "NyxrCamera"]
    #[ivars = mpsc::SyncSender<Image>]
    struct Output;
    unsafe impl NSObjectProtocol for Output {}
    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Output {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn picture(&self, _: &AVCaptureOutput, sample: &CMSampleBuffer, _: &AVCaptureConnection) {
            if let Some(image) = Image::from_sample(sample) {
                let _ = self.ivars().try_send(image);
            }
        }
    }
);

impl Output {
    fn new(tx: mpsc::SyncSender<Image>) -> Retained<Self> {
        // SAFETY: initialise NSObject once after installing the sender.
        unsafe { msg_send![super(Self::alloc().set_ivars(tx)), init] }
    }
}

fn permission(stop: &AtomicBool) -> Result<(), String> {
    // SAFETY: video is a valid media type. The copied block owns its sender
    // even if the call ends while the permission dialog is open.
    unsafe {
        let video = AVMediaTypeVideo.unwrap();
        match AVCaptureDevice::authorizationStatusForMediaType(video) {
            AVAuthorizationStatus::Authorized => return Ok(()),
            AVAuthorizationStatus::NotDetermined => {}
            _ => return Err(DENIED.into()),
        }
        let (tx, rx) = mpsc::channel();
        let reply = RcBlock::new(move |yes: Bool| _ = tx.send(yes.as_bool()));
        AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &reply);
        while !stop.load(Relaxed) {
            match rx.recv_timeout(POLL) {
                Ok(true) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => return Err(DENIED.into()),
            }
        }
    }
    Ok(())
}

pub fn camera(
    id: &str,
    stop: &AtomicBool,
    mut take: impl FnMut(CameraFrame) -> Result<(), String>,
) -> Result<(), String> {
    // SAFETY: configure a private session before starting it. Both delegate
    // and serial queue stay alive until the session has stopped.
    autoreleasepool(|_| unsafe {
        permission(stop)?;
        if stop.load(Relaxed) {
            return Ok(());
        }
        let device = AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id)).ok_or(LOST)?;
        let video = AVMediaTypeVideo.unwrap();
        if !device.hasMediaType(video) {
            return Err(LOST.into());
        }
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
            .map_err(|e| e.localizedDescription().to_string())?;
        let session = AVCaptureSession::new();
        if !session.canAddInput(&input) {
            return Err(BUSY.into());
        }
        session.addInput(&input);
        let preset = [AVCaptureSessionPreset1280x720, AVCaptureSessionPreset640x480, AVCaptureSessionPreset320x240]
            .into_iter()
            .find(|p| session.canSetSessionPreset(p))
            .ok_or("Choose a camera that supports video up to 720p.")?;
        session.setSessionPreset(preset);
        let output = AVCaptureVideoDataOutput::new();
        if !session.canAddOutput(&output) {
            return Err(BUSY.into());
        }
        session.addOutput(&output);
        if !output.availableVideoCVPixelFormatTypes().to_vec().iter().any(|n| n.as_u32() == BGRA) {
            return Err("This camera can't deliver colour video in BGRA. Try another camera.".into());
        }
        let key: &NSString = kCVPixelBufferPixelFormatTypeKey.as_ref();
        output.setVideoSettings(Some(&NSDictionary::<NSString>::from_slices(&[key], &[&NSNumber::new_u32(BGRA)])));
        output.setAlwaysDiscardsLateVideoFrames(true);
        if let Some(c) = output.connectionWithMediaType(video) {
            if c.isVideoMirroringSupported() {
                c.setAutomaticallyAdjustsVideoMirroring(false);
                c.setVideoMirrored(false);
            }
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let delegate = Output::new(tx);
        let queue = DispatchQueue::new("nyxr.camera", None);
        output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*delegate)), Some(&queue));
        if stop.load(Relaxed) {
            return Ok(());
        }
        session.startRunning();
        let mut last = Instant::now();
        let mut due = last;
        let result = loop {
            if stop.load(Relaxed) {
                break Ok(());
            }
            if !device.isConnected() {
                break Err(LOST.into());
            }
            if !session.isRunning() || last.elapsed() > Duration::from_secs(5) {
                break Err(BUSY.into());
            }
            let Ok(image) = rx.recv_timeout(POLL) else { continue };
            last = Instant::now();
            if last < due {
                continue;
            }
            let step = Duration::from_secs_f64(1.0 / 30.0);
            due = (due + step).max(last + step / 2);
            if let Err(e) =
                image.read(|p| take(CameraFrame { size: (p.source.0, p.source.1), stride: p.stride, data: p.data }))
            {
                break Err(e);
            }
        };
        session.stopRunning();
        output.setSampleBufferDelegate_queue(None, None);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_a_camera_delegate_without_an_input() {
        autoreleasepool(|_| unsafe {
            let queue = DispatchQueue::new("nyxr.test.camera", None);
            let (tx, _rx) = mpsc::sync_channel(1);
            let delegate = Output::new(tx);
            let output = AVCaptureVideoDataOutput::new();
            output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*delegate)), Some(&queue));
            assert!(output.sampleBufferDelegate().is_some());
            output.setSampleBufferDelegate_queue(None, None);
            assert!(output.sampleBufferDelegate().is_none());
        });
    }
}
