//! Small pieces of macOS that the rest of the program uses through the same
//! shape as their Linux counterparts.

use crate::net::Clip;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey, NSPasteboard, NSPasteboardTypeString,
    NSPasteboardTypeTIFF,
};
use objc2_foundation::{NSDictionary, NSString};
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

/// macOS notifications. Unlike the Linux helper, these do not report clicks.
pub fn notify(title: &str, body: &str) {
    let _ = Command::new("osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 2 of argv) with title (item 1 of argv)",
            "-e",
            "end run",
            "--",
        ])
        .args([title, body])
        .output();
}

/// The open-panel of osascript, which can be driven from any thread. Empty means cancelled.
pub fn choose_files(many: bool) -> Result<Vec<PathBuf>, String> {
    let pick = if many {
        "set picks to choose file with prompt \"Attach\" multiple selections allowed true"
    } else {
        "set picks to {choose file with prompt \"Attach\"}"
    };
    let out = Command::new("osascript")
        .args(["-e", "on run argv"])
        .args(["-e", pick])
        .args(["-e", "set out to \"\""])
        .args(["-e", "repeat with f in picks"])
        .args(["-e", "set out to out & POSIX path of f & linefeed"])
        .args(["-e", "end repeat"])
        .args(["-e", "return out"])
        .args(["-e", "end run"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        if why.contains("User canceled") || why.contains("(-128)") {
            return Ok(vec![]);
        }
        return Err(why.trim().trim_matches('.').into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect())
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
