//! ScreenCaptureKit is newer than our macOS 11 deployment target. Load it
//! only when sharing and look up the macOS 14 picker separately.
use super::mac_pixels::{Image, BGRA};
use super::{mac_sound, Desktop, ScreenAudio};
use crate::voice::Quality;
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol};
use objc2::{
    define_class, extern_protocol, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message,
};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSPopUpButton};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{NSArray, NSError, NSPoint, NSRect, NSSize, NSString};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

type Obj = Retained<AnyObject>;
type Res<T> = Result<T, String>;
const OLD: &str = "Sharing a screen needs macOS 12.3 or later.";
const ACCESS: &str = "Allow nyxr in System Settings, Privacy & Security, Screen Recording, then reopen nyxr.";
const POLL: Duration = Duration::from_millis(100);

fn size(w: f64, h: f64, quality: Quality) -> Res<(usize, usize)> {
    if !w.is_finite() || !h.is_finite() || w < 1.0 || h < 1.0 {
        return Err("Choose a visible screen or window.".into());
    }
    let (w, h) = quality.fit(w as i32, h as i32);
    Ok((w as usize, h as usize))
}

struct Choice {
    filter: Obj,
    width: f64,
    height: f64,
}
// SAFETY: immutable SCContentFilter, handed from the picker callback to the stream.
unsafe impl Send for Choice {}
type Answer = Res<Option<Choice>>;

extern_protocol!(
    /// # Safety
    /// Implement all three picker replies with the selectors in SCContentSharingPicker.h.
    #[allow(clippy::missing_safety_doc, reason = "Clippy misses the safety section inside extern_protocol!")]
    unsafe trait SCContentSharingPickerObserver: NSObjectProtocol {}
);
extern_protocol!(
    /// # Safety
    /// Handle screen and audio samples on the serial output queue with the signature in SCStream.h.
    #[allow(clippy::missing_safety_doc, reason = "Clippy misses the safety section inside extern_protocol!")]
    unsafe trait SCStreamOutput: NSObjectProtocol {}
);
extern_protocol!(
    /// # Safety
    /// Accept stop notifications from any queue as specified in SCStream.h.
    #[allow(clippy::missing_safety_doc, reason = "Clippy misses the safety section inside extern_protocol!")]
    unsafe trait SCStreamDelegate: NSObjectProtocol {}
);

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "NyxrPicker"]
    #[ivars = mpsc::Sender<Answer>]
    struct Observer;
    unsafe impl NSObjectProtocol for Observer {}
    unsafe impl SCContentSharingPickerObserver for Observer {
        #[unsafe(method(contentSharingPicker:didCancelForStream:))]
        fn cancel(&self, _: &AnyObject, _: Option<&AnyObject>) {
            let _ = self.ivars().send(Ok(None));
        }
        #[unsafe(method(contentSharingPickerStartDidFailWithError:))]
        fn failed(&self, error: &NSError) {
            let _ = self.ivars().send(Err(error.localizedDescription().to_string()));
        }
        #[unsafe(method(contentSharingPicker:didUpdateWithFilter:forStream:))]
        fn picked(&self, _: &AnyObject, filter: &AnyObject, stream: Option<&AnyObject>) {
            if stream.is_some() { return; }
            // SAFETY: SCContentFilter has these properties from macOS 14.
            unsafe {
                let rect: NSRect = msg_send![filter, contentRect];
                let scale: f32 = msg_send![filter, pointPixelScale];
                let filter = filter.retain();
                let choice = Choice {
                    filter,
                    width: rect.size.width * f64::from(scale),
                    height: rect.size.height * f64::from(scale),
                };
                let _ = self.ivars().send(Ok(Some(choice)));
            }
        }
    }
);

struct Picker(Retained<Observer>);

impl Picker {
    fn present(class: &'static AnyClass, tx: mpsc::Sender<Answer>) -> Res<Self> {
        let config = AnyClass::get(c"SCContentSharingPickerConfiguration").ok_or(OLD)?;
        // SAFETY: SCContentSharingPicker.h. The picker is shared. Only allow
        // a single window or display, and keep the observer until capture ends.
        let observer: Retained<Observer> = unsafe { msg_send![super(Observer::alloc().set_ivars(tx)), init] };
        let listener = observer.clone();
        DispatchQueue::main().exec_sync(move || unsafe {
            let picker: Obj = msg_send![class, sharedPicker];
            let options: Obj = msg_send![config, new];
            let _: () = msg_send![&options, setAllowedPickerModes: 1usize | (1usize << 4)];
            let _: () = msg_send![&options, setAllowsChangingSelectedContent: false];
            let _: () = msg_send![&picker, setDefaultConfiguration: &*options];
            let _: () = msg_send![&picker, addObserver: &*listener];
            let _: () = msg_send![&picker, setActive: true];
            let _: () = msg_send![&picker, present];
        });
        Ok(Self(observer))
    }
}
impl Drop for Picker {
    fn drop(&mut self) {
        let listener = self.0.clone();
        DispatchQueue::main().exec_sync(move || unsafe {
            let class = AnyClass::get(c"SCContentSharingPicker").unwrap();
            let picker: Obj = msg_send![class, sharedPicker];
            let _: () = msg_send![&picker, removeObserver: &*listener];
            let _: () = msg_send![&picker, setActive: false];
        });
    }
}

// macOS 12.3 and 13 need an explicit choice from SCShareableContent.
fn older(tx: mpsc::Sender<Answer>) -> Res<()> {
    let class = AnyClass::get(c"SCShareableContent").ok_or(OLD)?;
    let done = RcBlock::new(move |content: *mut AnyObject, _: *mut NSError| {
        // SAFETY: SCShareableContent returns a snapshot, valid throughout this block.
        let Some(content) = (unsafe { content.as_ref() }) else {
            let _ = tx.send(Err(ACCESS.into()));
            return;
        };
        let choices = unsafe { choices(content) };
        let answer = tx.clone();
        DispatchQueue::main().exec_async(move || {
            let _ = answer.send(choose(choices));
        });
    });
    unsafe {
        let _: () = msg_send![class,
            getShareableContentExcludingDesktopWindows: true,
            onScreenWindowsOnly: true,
            completionHandler: &*done
        ];
    }
    Ok(())
}

unsafe fn choices(content: &AnyObject) -> Vec<(String, Choice)> {
    let mut list = Vec::new();
    let class = AnyClass::get(c"SCContentFilter").unwrap();
    let displays: Retained<NSArray> = msg_send![content, displays];
    let windows: Retained<NSArray> = msg_send![content, windows];
    for (i, d) in displays.to_vec().into_iter().enumerate() {
        let w: isize = msg_send![&d, width];
        let h: isize = msg_send![&d, height];
        let alloc: Allocated<AnyObject> = msg_send![class, alloc];
        let filter: Obj = msg_send![alloc, initWithDisplay: &*d, excludingWindows: &*NSArray::<AnyObject>::new()];
        list.push((format!("Screen {} ({w} × {h})", i + 1), Choice { filter, width: w as f64, height: h as f64 }));
    }
    for w in windows.to_vec() {
        let layer: isize = msg_send![&w, windowLayer];
        let rect: NSRect = msg_send![&w, frame];
        if layer != 0 || rect.size.width < 1.0 || rect.size.height < 1.0 {
            continue;
        }
        let app: Option<Obj> = msg_send![&w, owningApplication];
        let Some(app) = app else { continue };
        let name: Retained<NSString> = msg_send![&app, applicationName];
        let title: Option<Retained<NSString>> = msg_send![&w, title];
        let label = match title {
            Some(t) if !t.is_empty() => format!("{name} — {t}"),
            _ => name.to_string(),
        };
        let alloc: Allocated<AnyObject> = msg_send![class, alloc];
        let filter: Obj = msg_send![alloc, initWithDesktopIndependentWindow: &*w];
        list.push((label, Choice { filter, width: rect.size.width, height: rect.size.height }));
    }
    list
}

fn choose(mut list: Vec<(String, Choice)>) -> Answer {
    if list.is_empty() {
        return Err("No screen or window to share.".into());
    }
    let mtm = MainThreadMarker::new().unwrap();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Share a screen or window"));
    let frame = NSRect::new(NSPoint::ZERO, NSSize::new(360.0, 28.0));
    let menu = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), frame, false);
    for (i, (name, _)) in list.iter().enumerate() {
        // NSPopUpButton folds identical titles into a single item.
        menu.addItemWithTitle(&NSString::from_str(&format!("{}. {name}", i + 1)));
    }
    alert.setAccessoryView(Some(&menu));
    alert.addButtonWithTitle(&NSString::from_str("Share"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let answer = alert.runModal();
    let index = menu.indexOfSelectedItem() as usize;
    Ok((answer == NSAlertFirstButtonReturn && index < list.len()).then(|| list.swap_remove(index).1))
}

struct Channels {
    audio: Option<Arc<ScreenAudio>>,
    frames: mpsc::SyncSender<Image>,
    end: mpsc::Sender<Res<()>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "NyxrScreen"]
    #[ivars = Channels]
    struct Output;
    unsafe impl NSObjectProtocol for Output {}
    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn picture(&self, _: &AnyObject, sample: &CMSampleBuffer, kind: isize) {
            // The serial queue lends a live sample only for this callback.
            if !unsafe { sample.is_valid() && sample.data_is_ready() } {
                return;
            }
            if kind == 0 {
                if let Some(image) = Image::from_sample(sample) {
                    let _ = self.ivars().frames.try_send(image);
                }
            } else if kind == 1 {
                if let Some(audio) = &self.ivars().audio {
                    audio.receive(sample);
                }
            }
        }
    }
    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _: &AnyObject, error: &NSError) {
            let _ = self.ivars().end.send(stopped(error));
        }
    }
);

fn stopped(error: &NSError) -> Res<()> {
    match error.code() {
        -3817 => Ok(()), // Stop Sharing in the menu bar
        -3801 => Err(ACCESS.into()),
        _ => Err(error.localizedDescription().to_string()),
    }
}

fn configuration(w: f64, h: f64, quality: Quality) -> Res<Obj> {
    let (width, height) = size(w, h, quality)?;
    let class = AnyClass::get(c"SCStreamConfiguration").ok_or(OLD)?;
    // SAFETY: properties of SCStreamConfiguration from 12.3. Audio is off by default.
    unsafe {
        let config: Obj = msg_send![class, new];
        let _: () = msg_send![&config, setWidth: width];
        let _: () = msg_send![&config, setHeight: height];
        let _: () = msg_send![&config, setPixelFormat: BGRA];
        let _: () = msg_send![&config, setQueueDepth: 3isize];
        let _: () = msg_send![&config, setMinimumFrameInterval: CMTime::new(1, quality.fps as i32)];
        Ok(config)
    }
}

// SAFETY: stream, output and queue are the live objects below. Keep the
// original content filter, so a window only shares its application's audio.
unsafe fn change_sound(
    stream: &AnyObject,
    output: &Output,
    queue: &DispatchQueue,
    choice: &Choice,
    quality: Quality,
    audio: &Arc<ScreenAudio>,
    on: bool,
) -> Res<()> {
    let config = configuration(choice.width, choice.height, quality)?;
    if on && !mac_sound::enable(&config) {
        return Err("Cannot exclude the call.".into());
    }
    let change: Result<(), Retained<NSError>> = if on {
        msg_send![stream, addStreamOutput: output, type: 1isize, sampleHandlerQueue: queue, error: _]
    } else {
        msg_send![stream, removeStreamOutput: output, type: 1isize, error: _]
    };
    if on && change.is_err() {
        return Err("Cannot add sound.".into());
    }
    let listener = audio.clone();
    let done = RcBlock::new(move |error: *mut NSError| {
        if !error.is_null() {
            listener.fail();
        }
    });
    let _: () = msg_send![stream, updateConfiguration: &*config, completionHandler: &*done];
    Ok(())
}

fn stream(
    choice: Choice,
    stop: &AtomicBool,
    quality: &std::sync::Mutex<Quality>,
    audio: Option<Arc<ScreenAudio>>,
    mut take: impl FnMut(Option<Desktop>) -> Res<()>,
) -> Res<()> {
    let mut active = *quality.lock().unwrap();
    let config = configuration(choice.width, choice.height, active)?;
    let class = AnyClass::get(c"SCStream").ok_or(OLD)?;
    let (frames, rx) = mpsc::sync_channel(1);
    let (end, ended) = mpsc::channel();
    let queue = DispatchQueue::new("nyxr.screen", None);
    let end_signal = end.clone();
    let start = RcBlock::new(move |error: *mut NSError| {
        if let Some(e) = unsafe { error.as_ref() } {
            let _ = end.send(stopped(e));
        }
    });
    // SAFETY: register one screen output on a serial queue. The delegate
    // owns only senders so late callbacks cannot reach the caller's stack.
    unsafe {
        let channels = Channels { audio: audio.clone(), frames, end: end_signal };
        let output: Retained<Output> = msg_send![super(Output::alloc().set_ivars(channels)), init];
        let alloc: Allocated<AnyObject> = msg_send![class, alloc];
        let stream: Obj =
            msg_send![alloc, initWithFilter: &*choice.filter, configuration: &*config, delegate: &*output];
        let add: Result<(), Retained<NSError>> =
            msg_send![&stream, addStreamOutput: &*output, type: 0isize, sampleHandlerQueue: &*queue, error: _];
        add.map_err(|e| e.localizedDescription().to_string())?;
        if stop.load(Relaxed) {
            return Ok(());
        }
        let _: () = msg_send![&stream, startCaptureWithCompletionHandler: &*start];
        let began = Instant::now();
        let mut seen = false;
        let mut listening = false;
        let result = loop {
            if stop.load(Relaxed) {
                break Ok(());
            }
            if let Ok(result) = ended.try_recv() {
                break result;
            }
            let wanted = *quality.lock().unwrap();
            if wanted != active {
                let config = match configuration(choice.width, choice.height, wanted) {
                    Ok(c) => c,
                    Err(e) => break Err(e),
                };
                // New settings replace the old ones, those for sound included.
                if listening && !mac_sound::enable(&config) {
                    break Err("Cannot exclude the call.".into());
                }
                let _: () = msg_send![&stream, updateConfiguration: &*config, completionHandler: &*start];
                active = wanted;
            }
            if let Some(audio) = &audio {
                let on = audio.wanted();
                if on != listening {
                    if change_sound(&stream, &output, &queue, &choice, active, audio, on).is_ok() {
                        listening = on;
                    } else {
                        audio.fail();
                    }
                }
            }
            let step = match rx.recv_timeout(POLL) {
                Ok(image) => {
                    seen = true;
                    image.read(|p| take(Some(p)))
                }
                Err(_) if !seen && began.elapsed() > Duration::from_secs(10) => {
                    break Err("No picture arrived. Choose the screen or window again.".into())
                }
                Err(_) => take(None),
            };
            if let Err(e) = step {
                break Err(e);
            }
        };
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |_: *mut NSError| _ = tx.send(()));
        let _: () = msg_send![&stream, stopCaptureWithCompletionHandler: &*done];
        // Let the system release the stream before another share opens the picker.
        let _ = rx.recv_timeout(Duration::from_secs(2));
        result
    }
}

pub fn capture(
    stop: &AtomicBool,
    quality: &std::sync::Mutex<Quality>,
    audio: Option<Arc<ScreenAudio>>,
    take: impl FnMut(Option<Desktop>) -> Res<()>,
) -> Res<()> {
    static SHARING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A quick restart must wait for the old observer to leave the shared picker.
    let _guard = SHARING.lock().unwrap();
    if stop.load(Relaxed) {
        return Ok(());
    }
    load()?;
    autoreleasepool(|_| {
        let (tx, rx) = mpsc::channel();
        let _picker = if let Some(class) = AnyClass::get(c"SCContentSharingPicker") {
            Some(Picker::present(class, tx)?)
        } else {
            older(tx)?;
            None
        };
        while !stop.load(Relaxed) {
            match rx.recv_timeout(POLL) {
                Ok(Ok(Some(choice))) if !stop.load(Relaxed) => return stream(choice, stop, quality, audio, take),
                Ok(Err(e)) => return Err(e),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => break,
            }
        }
        Ok(())
    })
}

fn load() -> Res<()> {
    if !objc2::available!(macos = 12.3) {
        return Err(OLD.into());
    }
    super::unix::dlopen(
        &["/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit"],
        "ScreenCaptureKit",
    )
    .map_err(|_| OLD)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configure_screen_without_starting_capture() {
        if !objc2::available!(macos = 12.3) {
            assert_eq!(load().unwrap_err(), OLD);
            return;
        }
        load().unwrap();
        autoreleasepool(|_| unsafe {
            let config = configuration(2560., 1440., Quality::default()).unwrap();
            let width: usize = msg_send![&config, width];
            let height: usize = msg_send![&config, height];
            let format: u32 = msg_send![&config, pixelFormat];
            let interval: CMTime = msg_send![&config, minimumFrameInterval];
            assert_eq!((width, height, format), (1920, 1080, BGRA));
            assert_eq!(interval, CMTime::new(1, 30));
            if mac_sound::can_share_sound() {
                let off: bool = msg_send![&config, capturesAudio];
                assert!(!off);
                assert!(mac_sound::enable(&config));
                let excluded: bool = msg_send![&config, excludesCurrentProcessAudio];
                let channels: isize = msg_send![&config, channelCount];
                let rate: isize = msg_send![&config, sampleRate];
                assert!(excluded);
                assert_eq!((channels, rate), (2, 48000));
            }
            // Register the callback classes, checking their protocol signatures.
            use objc2::ClassType;
            let _ = Output::class();
            if objc2::available!(macos = 14.0) {
                let _ = Observer::class();
            }
        });
    }

    #[test]
    fn fit_a_display_or_window_without_upscaling() {
        assert_eq!(size(3840., 2160., Quality::default()).unwrap(), (1920, 1080));
        assert_eq!(size(1080., 1920., Quality::default()).unwrap(), (606, 1080));
        assert_eq!(size(721., 501., Quality::default()).unwrap(), (720, 500));
        assert!(size(f64::NAN, 720., Quality::default()).is_err());
        assert!(size(0., 720., Quality::default()).is_err());
    }
}
