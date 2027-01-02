//! The Mac: AppKit, and a few programs that every Mac has.

use super::unix::{detach, dlopen, mpv_from, xdg};
use crate::net::{Clip, Ev, Tx};
use crate::notify::Notice;
use block2::{DynBlock, RcBlock};
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey, NSModalResponse, NSModalResponseOK,
    NSOpenPanel, NSPasteboard, NSPasteboardTypeString, NSPasteboardTypeTIFF, NSSavePanel,
};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSArray, NSBundle, NSDictionary, NSError, NSSet, NSString, NSURL,
    NSUUID,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationAction,
    UNNotificationActionOptions, UNNotificationCategory, UNNotificationCategoryOptions,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse, UNNotificationSound,
    UNTextInputNotificationAction, UNTextInputNotificationResponse, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use std::ffi::c_void;
use std::path::PathBuf;
use std::process::Command;

pub const NAME: &str = "macOS";

/// The system, for a report about a problem.
pub fn system() -> String {
    NAME.into()
}

/// Called first, before any other thread exists.
pub fn start() {}
/// The system takes freed memory back by itself.
pub fn give_back_memory() {}

pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", "Library/Application Support")
}
pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", "Library/Caches")
}

// ---- the desktop ----

pub fn reduced_motion() -> Option<bool> {
    objc2::rc::autoreleasepool(|_| {
        Some(objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion())
    })
}

pub fn open_url(u: &str) {
    let mut c = Command::new("open");
    c.arg(u);
    detach(c);
}

/// Plays a video in mpv. False when there is no mpv.
pub fn mpv(u: &str) -> bool {
    // An app started from the Dock doesn't get Homebrew's folders.
    mpv_from(&["/opt/homebrew/bin", "/usr/local/bin"], u)
}

pub fn copy(s: &str) {
    unsafe {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        board.setString_forType(&NSString::from_str(s), NSPasteboardTypeString);
    }
}

pub fn copy_picture(png: Vec<u8>) -> Result<(), &'static str> {
    let data = objc2_foundation::NSData::with_bytes(&png);
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board
        .setData_forType(Some(&data), &NSString::from_str("public.png"))
        .then_some(())
        .ok_or("Couldn't copy the picture. Try again.")
}

pub fn private_text() -> Option<zeroize::Zeroizing<String>> {
    let board = NSPasteboard::generalPasteboard();
    let text = unsafe { board.stringForType(NSPasteboardTypeString)? };
    Some(zeroize::Zeroizing::new(text.to_string()))
}

pub fn paste(tx: &Tx) {
    // Files copied in Finder come before their names as text.
    let files = copied_files();
    if !files.is_empty() {
        return crate::attach::read_files(&files, tx, crate::attach::attached);
    }
    if let Some(clip) = clipboard() {
        tx(Ev::Clipboard(clip));
    }
}

/// Text first, then a picture. Screenshots arrive as TIFF and become PNG.
fn clipboard() -> Option<Clip> {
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
fn copied_files() -> Vec<PathBuf> {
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

    impl Clicks {
        #[unsafe(method(openLink:withReplyEvent:))]
        fn open_link(&self, event: &NSAppleEventDescriptor, _reply: Option<&NSAppleEventDescriptor>) {
            // SAFETY: keyDirectObject is the 32-bit Apple event keyword '----'.
            let value: Option<Retained<NSAppleEventDescriptor>> =
                unsafe { msg_send![event, paramDescriptorForKeyword: u32::from_be_bytes(*b"----")] };
            if let Some(text) = value.and_then(|v| v.stringValue()) {
                let url = text.to_string();
                if super::instance::link(&url) {
                    (self.ivars())(Ev::Launch(url));
                }
            }
        }
    }

    unsafe impl UNUserNotificationCenterDelegate for Clicks {
        /// We only tell about what is not on the screen, so show it also in front.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn shows(
            &self,
            _: &UNUserNotificationCenter,
            notification: &UNNotification,
            done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let mut options = UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List;
            if notification.request().content().sound().is_some() {
                options |= UNNotificationPresentationOptions::Sound;
            }
            done.call((options,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(&self, _: &UNUserNotificationCenter, r: &UNNotificationResponse, done: &DynBlock<dyn Fn()>) {
            let request = r.notification().request();
            let id = request.identifier().to_string();
            if let Some((account, message)) = id.split_once('/') {
                let chan = request.content().threadIdentifier().to_string();
                let thread = chan.split_once('/').and_then(|(s,c)| Some((s.parse().ok()?, c.parse().ok()?)));
                if let (Ok(account), Some((server, chan)), Ok(message)) = (account.parse(), thread, message.parse()) {
                    let action=r.actionIdentifier().to_string();
                    let n=Notice {server,account,chan,message,read:action=="read",can_reply:action=="reply"};
                    if n.can_reply {
                        if let Some(input)=r.downcast_ref::<UNTextInputNotificationResponse>() {
                            (self.ivars())(Ev::ReplyNotice(n,input.userText().to_string()));
                        }
                    } else {
                        (self.ivars())(Ev::Notice(n));
                    }
                }
            }
            done.call(());
        }
    }
);

/// From now on a click on a notification opens its channel. Has to be called before
/// the event loop runs, or the click that started us is lost.
pub fn hear_clicks(tx: Tx) {
    if !in_app() {
        return;
    }
    let me = Clicks::alloc().set_ivars(tx);
    // SAFETY: init of NSObject has this signature.
    let me: Retained<Clicks> = unsafe { msg_send![super(me), init] };
    let manager = NSAppleEventManager::sharedAppleEventManager();
    let get_url = u32::from_be_bytes(*b"GURL");
    // SAFETY: kInternetEventClass and kAEGetURL both use 'GURL'. The
    // selector takes the incoming descriptor and an optional reply.
    unsafe {
        let _: () = msg_send![&*manager, setEventHandler: &*me,
            andSelector: objc2::sel!(openLink:withReplyEvent:), forEventClass: get_url, andEventID: get_url];
    }
    let centre = UNUserNotificationCenter::currentNotificationCenter();
    centre.setDelegate(Some(ProtocolObject::from_ref(&*me)));
    let read = UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str("read"),
        &NSString::from_str("Mark as read"),
        UNNotificationActionOptions::AuthenticationRequired,
    );
    let reply =
        UNTextInputNotificationAction::actionWithIdentifier_title_options_textInputButtonTitle_textInputPlaceholder(
            &NSString::from_str("reply"),
            &NSString::from_str("Reply"),
            UNNotificationActionOptions::AuthenticationRequired,
            &NSString::from_str("Send"),
            &NSString::from_str("Write a reply"),
        );
    let writable = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str("writable"),
        &NSArray::<UNNotificationAction>::from_slice(&[&reply, &read]),
        &NSArray::new(),
        UNNotificationCategoryOptions::empty(),
    );
    let chat = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str("message"),
        &NSArray::from_retained_slice(&[read]),
        &NSArray::new(),
        UNNotificationCategoryOptions::empty(),
    );
    centre.setNotificationCategories(&NSSet::from_retained_slice(&[chat, writable]));
    // The centre doesn't keep it alive.
    std::mem::forget(me);
}

pub fn clear_notifications() {
    if in_app() {
        UNUserNotificationCenter::currentNotificationCenter().removeAllDeliveredNotifications();
    }
}

/// Let Notification Center enforce Focus for the banner and its sound.
/// Reading Focus status directly would require a separate user permission.
pub fn quiet() -> bool {
    false
}

/// Shows a notification and returns at once. The first one asks whether we may.
/// Clicks go to where `hear_clicks` says, also after hours.
pub fn notify(title: &str, body: &str, n: Notice, _: bool, sound: bool) -> Option<Ev> {
    if !in_app() {
        notice(title, body);
        return None;
    }
    let (title, body) = (title.to_string(), body.to_string());
    let answer = RcBlock::new(move |yes: Bool, _: *mut NSError| {
        if yes.as_bool() {
            show(&title, &body, n, sound);
        }
    });
    UNUserNotificationCenter::currentNotificationCenter().requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
        &answer,
    );
    None
}

fn show(title: &str, body: &str, n: Notice, sound: bool) {
    let c = UNMutableNotificationContent::new();
    if sound {
        c.setSound(Some(&UNNotificationSound::defaultSound()));
    }
    c.setTitle(&NSString::from_str(title));
    c.setBody(&NSString::from_str(body));
    if n.chan != 0 {
        // Also keeps the notifications of one channel together.
        c.setThreadIdentifier(&NSString::from_str(&format!("{}/{}", n.server, n.chan)));
    }
    if n.message != 0 {
        c.setCategoryIdentifier(&NSString::from_str(if n.can_reply { "writable" } else { "message" }));
    }
    let id = if n.chan == 0 {
        NSUUID::UUID().UUIDString()
    } else {
        NSString::from_str(&format!("{}/{}", n.account, n.message))
    };
    let r = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &c, None);
    UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(&r, None);
}

/// A notification from outside an app, or from one that is about to end. Clicks on
/// it do nothing.
fn notice(title: &str, body: &str) {
    let show = "display notification (item 2 of argv) with title (item 1 of argv)";
    let _ =
        Command::new("osascript").args(["-e", "on run argv", "-e", show, "-e", "end run", "--", title, body]).output();
}

/// For what goes wrong before there is a window. Opened from the Dock there is no
/// terminal to read this in.
pub fn complain(msg: &str) {
    eprintln!("nyxr: {msg}");
    notice("nyxr", msg);
}

/// What only this system knows about a window.
pub fn dress(a: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    a
}
/// Brings the window to the front.
pub fn raise(w: &winit::window::Window) {
    w.set_minimized(false);
    w.focus_window();
}

/// Asks for files. The dialog belongs to the thread that has the windows, and this
/// one waits for it.
pub fn pick(many: bool) -> Result<Vec<PathBuf>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    DispatchQueue::main().exec_async(move || choose_files(many, move |v| _ = tx.send(v)));
    // Nothing comes when it was cancelled.
    Ok(rx.recv().unwrap_or_default())
}

/// Asks where to save a file. `None` when cancelled. The dialog starts in the folder
/// used last, and asks before it replaces something.
pub fn save_as(name: &str) -> Option<PathBuf> {
    let (tx, rx) = std::sync::mpsc::channel();
    let name = name.to_string();
    DispatchQueue::main().exec_async(move || {
        let Some(main) = MainThreadMarker::new() else { return };
        let panel = NSSavePanel::savePanel(main);
        panel.setNameFieldStringValue(&NSString::from_str(&name));
        let me = panel.clone();
        let done = RcBlock::new(move |answer: NSModalResponse| {
            let path = me.URL().filter(|_| answer == NSModalResponseOK).and_then(|u| u.path());
            _ = tx.send(path.map(|p| PathBuf::from(p.to_string())));
        });
        panel.beginWithCompletionHandler(&done);
    });
    rx.recv().ok().flatten()
}

/// Opens the system's file dialog and returns at once. `then` gets the choice,
/// unless it was cancelled.
fn choose_files(many: bool, then: impl Fn(Vec<PathBuf>) + 'static) {
    let Some(main) = MainThreadMarker::new() else { return };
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
}

// ---- fonts ----

/// Fonts to use in place of those the themes name, unless those are installed.
pub fn stand_ins(db: &mut cosmic_text::fontdb::Database) {
    super::replace(
        db,
        &[
            ("Noto Sans", &[".SF NS", "Helvetica Neue"]),
            ("IBM Plex Mono", &["Menlo", "Monaco"]),
            ("Space Mono", &["Menlo", "Monaco"]),
            ("PxPlus IBM VGA 8x16", &["Menlo", "Monaco"]),
            ("DejaVu Sans Mono", &["Menlo", "Monaco"]),
            ("Courier Prime", &["Courier New", "Courier"]),
            ("Noto Serif", &["Charter", "Georgia"]),
            ("Roboto Condensed", &["Avenir Next Condensed"]),
        ],
    );
}

/// What fonts for a region of Chinese, Japanese or Korean are called.
pub fn cjk(region: &str) -> Vec<String> {
    let own: &[&str] = match region {
        "JP" => &["Hiragino Sans", "Hiragino Kaku Gothic ProN"],
        "KR" => &["Apple SD Gothic Neo"],
        "TC" => &["PingFang TC", "Heiti TC"],
        "HK" => &["PingFang HK", "Heiti TC"],
        _ => &["PingFang SC", "Hiragino Sans GB", "Heiti SC"],
    };
    let more = [format!("Noto Sans CJK {region}"), format!("Noto Sans {region}")];
    own.iter().map(|s| s.to_string()).chain(more).collect()
}

// ---- calls ----

/// Looks opus up: first the app's own copy, then Homebrew's.
pub fn library(_: &[&str], what: &str) -> Result<*mut c_void, String> {
    let names = [
        "libopus.0.dylib",
        "@loader_path/../Frameworks/libopus.0.dylib",
        "/opt/homebrew/lib/libopus.0.dylib",
        "/usr/local/lib/libopus.0.dylib",
    ];
    dlopen(&names, what)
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
        show("Mira in #trails", "Which trail <is> this?", Notice { chan: 42, ..Default::default() }, false);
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
        assert_eq!(rx.recv_timeout(wait), Ok(("0/42".into(), "Which trail <is> this?".into())));
    }
}
