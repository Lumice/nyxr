//! Small pieces of macOS that the rest of the program uses through the same
//! shape as their Linux counterparts.

use crate::model::Id;
use crate::net::{Clip, Ev, Tx};
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey, NSModalResponse, NSModalResponseOK,
    NSOpenPanel, NSPasteboard, NSPasteboardTypeString, NSPasteboardTypeTIFF,
};
use objc2_foundation::{NSBundle, NSDictionary, NSError, NSString, NSURL, NSUUID};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use std::path::PathBuf;
use std::process::Command;

pub fn copy_text(s: &str) {
    unsafe {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        board.setString_forType(&NSString::from_str(s), NSPasteboardTypeString);
    }
}

/// Text first, then a picture. Screenshots arrive as TIFF and become PNG.
pub fn clipboard() -> Option<Clip> {
    unsafe {
        let board = NSPasteboard::generalPasteboard();
        if let Some(s) = board.stringForType(NSPasteboardTypeString) {
            return Some(Clip::Text(s.to_string()));
        }
        for (kind, name) in [
            ("public.png", "image.png"),
            ("public.jpeg", "image.jpg"),
            ("com.compuserve.gif", "image.gif"),
            ("org.webmproject.webp", "image.webp"),
        ] {
            if let Some(data) = board.dataForType(&NSString::from_str(kind)) {
                return Some(Clip::File { name: name.into(), data: data.to_vec() });
            }
        }
        let tiff = board.dataForType(NSPasteboardTypeTIFF)?;
        let pic = NSBitmapImageRep::imageRepWithData(&tiff)?;
        let empty = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::new();
        let png = pic.representationUsingType_properties(NSBitmapImageFileType::PNG, &empty)?;
        Some(Clip::File { name: "image.png".into(), data: png.to_vec() })
    }
}

/// The files that were copied, if it was files.
pub fn copied_files() -> Vec<PathBuf> {
    let board = NSPasteboard::generalPasteboard();
    let items = board.pasteboardItems().map(|i| i.to_vec()).unwrap_or_default();
    let kind = NSString::from_str("public.file-url");
    let urls = items.iter().filter_map(|i| i.stringForType(&kind)).filter_map(|s| NSURL::URLWithString(&s));
    urls.filter_map(|u| u.path()).map(|p| PathBuf::from(p.to_string())).collect()
}

/// The system knows whose a notification is by the app around the program. Without
/// one, asking for the notification centre ends the program.
fn in_app() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and this one has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "NyxrClicks"]
    #[ivars = Tx]
    struct Clicks;

    unsafe impl NSObjectProtocol for Clicks {}

    unsafe impl UNUserNotificationCenterDelegate for Clicks {
        /// We only tell about what is not on the screen, so show it also in front.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn shows(
            &self,
            _: &UNUserNotificationCenter,
            _: &UNNotification,
            done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(&self, _: &UNUserNotificationCenter, r: &UNNotificationResponse, done: &DynBlock<dyn Fn()>) {
            let chan = r.notification().request().content().threadIdentifier();
            if let Ok(chan) = chan.to_string().parse() {
                (self.ivars())(Ev::OpenChannel(chan));
            }
            done.call(());
        }
    }
);

/// From now on a click on a notification opens its channel. Has to be called before
/// the event loop runs, or the click that started us is lost.
pub fn watch_clicks(tx: Tx) {
    if !in_app() {
        return;
    }
    let me = Clicks::alloc().set_ivars(tx);
    // SAFETY: init of NSObject has this signature.
    let me: Retained<Clicks> = unsafe { msg_send![super(me), init] };
    UNUserNotificationCenter::currentNotificationCenter().setDelegate(Some(ProtocolObject::from_ref(&*me)));
    // The centre doesn't keep it alive.
    std::mem::forget(me);
}

/// Shows a notification. The first one asks whether we may.
pub fn notify(title: &str, body: &str, chan: Id) {
    if !in_app() {
        return notice(title, body);
    }
    let (title, body) = (title.to_string(), body.to_string());
    let answer = RcBlock::new(move |yes: Bool, _: *mut NSError| {
        if yes.as_bool() {
            show(&title, &body, chan);
        }
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &answer);
}

fn show(title: &str, body: &str, chan: Id) {
    let c = UNMutableNotificationContent::new();
    c.setTitle(&NSString::from_str(title));
    c.setBody(&NSString::from_str(body));
    if chan != 0 {
        // Also keeps the notifications of one channel together.
        c.setThreadIdentifier(&NSString::from_str(&chan.to_string()));
    }
    let id = NSUUID::UUID().UUIDString();
    let r = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &c, None);
    UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(&r, None);
}

/// A notification from outside an app, or from one that is about to end. Clicks on
/// it do nothing.
pub fn notice(title: &str, body: &str) {
    let show = "display notification (item 2 of argv) with title (item 1 of argv)";
    let _ =
        Command::new("osascript").args(["-e", "on run argv", "-e", show, "-e", "end run", "--", title, body]).output();
}

/// Opens the system's file dialog and returns at once. `then` gets the choice.
/// False when this is not the thread that has the windows.
pub fn choose_files(many: bool, then: impl Fn(Vec<PathBuf>) + 'static) -> bool {
    let Some(main) = MainThreadMarker::new() else { return false };
    let panel = NSOpenPanel::openPanel(main);
    panel.setAllowsMultipleSelection(many);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setPrompt(Some(&NSString::from_str("Attach")));
    let me = panel.clone();
    let done = RcBlock::new(move |answer: NSModalResponse| {
        if answer == NSModalResponseOK {
            let paths = me.URLs().to_vec().into_iter().filter_map(|u| u.path());
            then(paths.map(|p| PathBuf::from(p.to_string())).collect());
        }
    });
    panel.beginWithCompletionHandler(&done);
    true
}

/// Waits for the person to allow the microphone, the first time. Without this a call
/// would go on in silence.
pub fn ask_for_microphone() -> Result<(), String> {
    // Loaded here, so it isn't in memory before the first call.
    // SAFETY: the path is a C string, and the framework may stay loaded.
    unsafe {
        libc::dlopen(c"/System/Library/Frameworks/AVFoundation.framework/AVFoundation".as_ptr(), libc::RTLD_LAZY)
    };
    let Some(device) = AnyClass::get(c"AVCaptureDevice") else { return Ok(()) };
    // What AVMediaTypeAudio holds.
    let audio = NSString::from_str("soun");
    // SAFETY: both methods are as in AVCaptureDevice.h.
    let state: isize = unsafe { msg_send![device, authorizationStatusForMediaType: &*audio] };
    let yes = match state {
        // Not asked yet.
        0 => {
            let (tx, rx) = std::sync::mpsc::channel();
            let answer = RcBlock::new(move |yes: Bool| _ = tx.send(yes.as_bool()));
            // SAFETY: as above.
            let _: () = unsafe { msg_send![device, requestAccessForMediaType: &*audio, completionHandler: &*answer] };
            rx.recv().unwrap_or(false)
        }
        3 => true,
        _ => false,
    };
    let why = "nyxr may not use the microphone. Allow it in System Settings, Privacy & Security, Microphone";
    yes.then_some(()).ok_or_else(|| why.into())
}

/// The rate a sound device runs at.
pub fn device_rate(id: u32) -> Option<f64> {
    use objc2_core_audio::{
        kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
        AudioObjectGetPropertyData, AudioObjectPropertyAddress,
    };
    use std::ptr::{null, NonNull};
    let address = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyNominalSampleRate,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut hz = 0f64;
    let mut size = std::mem::size_of_val(&hz) as u32;
    // SAFETY: this property is one f64, and that is the room it gets.
    let status = unsafe {
        let (address, size) = (NonNull::from(&address), NonNull::from(&mut size));
        AudioObjectGetPropertyData(id, address, 0, null(), size, NonNull::from(&mut hz).cast())
    };
    (status == 0 && hz > 0.0).then_some(hz)
}

/// Persist the hardware UID: names can collide and numeric IDs change on reconnect.
pub fn device_uid(id: u32) -> Option<String> {
    use objc2_core_audio::{
        kAudioDevicePropertyDeviceUID, kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
        AudioObjectGetPropertyData, AudioObjectPropertyAddress,
    };
    use objc2_core_foundation::{CFRetained, CFString};
    use std::ptr::{null, NonNull};
    let address = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyDeviceUID,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut uid: *const CFString = null();
    let mut size = std::mem::size_of_val(&uid) as u32;
    // SAFETY: DeviceUID writes one owned CFString reference into the pointer-sized buffer.
    unsafe {
        if AudioObjectGetPropertyData(
            id,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut uid).cast(),
        ) != 0
        {
            return None;
        }
        Some(CFRetained::from_raw(NonNull::new(uid.cast_mut())?).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSArray;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    /// The system has to take notifications from an app with our kind of signature.
    /// Quiet permission is given without a question.
    #[test]
    #[ignore = "has to run as the program of an app"]
    fn the_system_takes_our_notifications() {
        assert!(in_app());
        let wait = Duration::from_secs(20);
        let centre = UNUserNotificationCenter::currentNotificationCenter();
        let (tx, rx) = channel();
        let answer = RcBlock::new(move |yes: Bool, e: *mut NSError| {
            // SAFETY: null or a valid error for as long as this runs.
            let why = unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string());
            drop(tx.send((yes.as_bool(), why)));
        });
        let quiet = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Provisional;
        centre.requestAuthorizationWithOptions_completionHandler(quiet, &answer);
        assert_eq!(rx.recv_timeout(wait), Ok((true, None)));
        show("Mira in #trails", "Which trail <is> this?", 42);
        std::thread::sleep(Duration::from_secs(3));
        let (tx, rx) = channel();
        let list = RcBlock::new(move |all: std::ptr::NonNull<NSArray<UNNotification>>| {
            // SAFETY: valid for as long as this runs.
            for n in unsafe { all.as_ref() }.to_vec() {
                let c = n.request().content();
                drop(tx.send((c.threadIdentifier().to_string(), c.body().to_string())));
            }
        });
        centre.getDeliveredNotificationsWithCompletionHandler(&list);
        assert_eq!(rx.recv_timeout(wait), Ok(("42".into(), "Which trail <is> this?".into())));
    }
}
