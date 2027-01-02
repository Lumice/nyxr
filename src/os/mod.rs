//! Everything that depends on the system. Each one offers the same names, so the
//! rest of nyxr doesn't ask where it runs.

/// Native notification sounds follow Focus and the system volume on macOS and Android.
pub const SYSTEM_SOUND: bool = cfg!(any(target_os = "macos", target_os = "android"));

#[cfg(any(windows, target_os = "android"))]
mod opus;
#[cfg(windows)]
pub use opus::symbol;

// Android's voice communication preset lets the device remove echo.
pub const SYSTEM_ECHO: bool = cfg!(target_os = "android");
pub const CLOSE_MUTED_MIC: bool = cfg!(target_os = "android");

#[cfg(not(target_os = "android"))]
pub fn microphone(_: u64) -> bool {
    true
}

#[cfg(not(target_os = "android"))]
pub fn route() -> Option<String> {
    None
}
#[cfg(not(target_os = "android"))]
pub fn select(_: &str) {}
#[cfg(not(target_os = "android"))]
pub fn has_focus() -> bool {
    true
}

#[cfg(any(test, target_os = "android"))]
#[path = "android/sps.rs"]
mod sps;

#[cfg(any(test, target_os = "android"))]
#[path = "android/turn.rs"]
mod turn;

#[cfg(not(target_os = "android"))]
pub fn camera_allowed() -> bool {
    true
}

/// Flatpak provides this file inside the sandbox.
pub(crate) fn flatpak() -> bool {
    cfg!(target_os = "linux") && std::path::Path::new("/.flatpak-info").is_file()
}

mod awake;
mod badge;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
mod bus;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
mod inline;
pub mod instance;
#[cfg(windows)]
mod registry;
pub mod startup;
pub mod tray;
pub use awake::{Awake, Keeper};
pub use badge::Badge;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
mod linux;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
mod pulse;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
pub use {linux::*, pulse::Sound};

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::*;

#[cfg(target_os = "macos")]
mod coreaudio;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mac_h264;
#[cfg(target_os = "macos")]
pub mod mac_menu;
#[cfg(target_os = "macos")]
pub use mac_h264::H264;
#[cfg(any(target_os = "macos", test))]
mod rate;
#[cfg(target_os = "macos")]
pub use {
    coreaudio::{devices, Sound},
    mac::*,
};

#[cfg(any(windows, target_os = "macos", test))]
pub mod ime;

#[cfg(windows)]
mod clip;
#[cfg(windows)]
mod com;
#[cfg(windows)]
mod h264;
#[cfg(windows)]
mod screencast;
#[cfg(windows)]
mod wasapi;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use {
    clip::{copy, copy_picture, paste, private_text},
    com::{pick, save_as},
    h264::{has_h264, H264},
    screencast::{capture, Picker},
    wasapi::{can_share_sound, devices, screen_sound, Sound},
    windows::*,
};

/// Lets fonts that the system brings along stand in for those the themes name.
#[cfg(not(target_os = "linux"))]
fn replace(db: &mut cosmic_text::fontdb::Database, list: &[(&str, &[&str])]) {
    for (name, others) in list {
        let has = |f: &cosmic_text::fontdb::FaceInfo, n: &str| f.families.iter().any(|x| x.0 == n);
        if db.faces().any(|f| has(f, name)) {
            continue;
        }
        let Some(other) = others.iter().find(|o| db.faces().any(|f| has(f, o))) else { continue };
        let mut same: Vec<_> = db.faces().filter(|f| has(f, other)).cloned().collect();
        for mut f in same.drain(..) {
            f.families = vec![(name.to_string(), cosmic_text::fontdb::Language::English_UnitedStates)];
            db.push_face_info(f);
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
#[cfg_attr(windows, path = "win_camera.rs")]
mod camera;
#[cfg(any(windows, target_os = "linux"))]
pub use camera::{camera, cameras, CameraFrame, Pixels};
#[cfg(target_os = "macos")]
mod mac_camera;
#[cfg(target_os = "macos")]
mod mac_pixels;
#[cfg(target_os = "macos")]
pub use mac_camera::{camera, cameras, CameraFrame};
#[cfg(not(any(windows, target_os = "linux", target_os = "macos", target_os = "android")))]
pub const NO_CAMERA: &str = "nyxr can't use a camera on this system yet.";
#[cfg(not(any(windows, target_os = "linux", target_os = "macos", target_os = "android")))]
pub fn cameras() -> Result<Vec<(String, String)>, String> {
    Err(NO_CAMERA.into())
}

#[cfg(any(windows, target_os = "macos", test))]
mod loopback;
#[cfg(target_os = "macos")]
mod mac_sound;
#[cfg(target_os = "macos")]
pub use mac_sound::{can_share_sound, ScreenAudio};
#[cfg(target_os = "linux")]
mod screen_sound;
#[cfg(target_os = "linux")]
pub use screen_sound::screen_sound;

/// Sends 20 ms at a time, 48 kHz interleaved stereo, excluding this process.
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn screen_sound(
    _: &std::sync::atomic::AtomicBool,
    _: impl FnMut(&[f32; 1920]) -> Result<(), String>,
) -> Result<(), String> {
    Err("Sharing sound isn't available on this system.".into())
}

#[cfg(target_os = "linux")]
mod capture;
#[cfg(target_os = "linux")]
pub use capture::{capture, reduced_motion, watch_scheme};
#[cfg(target_os = "linux")]
pub(crate) use {
    camera::PORTAL_CAMERA,
    capture::{discover_cameras, portal_camera},
};
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn reduced_motion() -> Option<bool> {
    None
}

/// SAFETY: `T` must be the function pointer type of `name` in the library.
pub unsafe fn find<T: Copy>(lib: *mut std::ffi::c_void, name: &str) -> Result<T, String> {
    let p = symbol(lib, name);
    if p.is_null() {
        return Err(format!("{name} is missing"));
    }
    Ok(std::mem::transmute_copy(&p))
}

/// A packed BGRA or RGBA picture borrowed from the desktop.
pub struct Desktop<'a> {
    pub source: (i32, i32, bool),
    pub stride: i32,
    pub data: &'a [u8],
}

#[cfg(target_os = "macos")]
mod mac_screen;
#[cfg(target_os = "macos")]
pub use mac_screen::capture;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos", target_os = "android")))]
pub fn capture(
    _: &std::sync::atomic::AtomicBool,
    _: &std::sync::Mutex<crate::voice::Quality>,
    _: impl FnMut(Option<Desktop>) -> Result<(), String>,
) -> Result<(), String> {
    Err("nyxr can't share a screen on this system yet.".into())
}

/// How many threads share work that is too much for one: up to four, and half of what
/// the computer can do at once.
pub fn hands() -> usize {
    static HANDS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *HANDS.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2)).min(4))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_ring_wakes_and_is_forgotten() {
        let (a, b) = Wake::pair().unwrap();
        let wait = |ms| {
            let t = Instant::now();
            poll(&mut [b.watch()], Duration::from_millis(ms));
            t.elapsed()
        };
        assert!(wait(80) >= Duration::from_millis(60), "nobody rang");
        let c = a.again().unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            c.ring();
        });
        assert!(wait(20_000) < Duration::from_secs(10), "slept through it");
        a.ring();
        a.ring();
        std::thread::sleep(Duration::from_millis(20));
        poll(&mut [b.watch()], Duration::MAX);
        b.drain();
        assert!(wait(80) >= Duration::from_millis(60), "still ringing");
        drop(a);
        std::thread::sleep(Duration::from_millis(20));
        assert!(b.drain(), "nobody said that the other end is gone");
    }

    #[test]
    fn local_time_is_a_real_time() {
        // Before 1970, a leap day, and both halves of a year.
        for t in [-86_401, 0, 951_782_400, 1_735_689_599, 1_736_900_000, 1_752_600_000] {
            let (day, h, m, d, mon, y) = local(t);
            let off = day * 86400 + i64::from(h) * 3600 + i64::from(m) * 60 - t.div_euclid(60) * 60;
            assert!(off.abs() <= 14 * 3600, "{t}: {off}");
            // The date and the day number say the same.
            let (y, mon) = if mon < 2 { (y - 1, mon as i32 + 10) } else { (y, mon as i32 - 2) };
            let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400);
            assert_eq!(i64::from(days + (153 * mon + 2) / 5 + d - 1 - 719_468), day, "{t}");
        }
    }

    #[test]
    fn the_session_file_is_private() {
        let dir = std::env::temp_dir().join(format!("nyxr-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tmp, path) = (dir.join("session.tmp"), dir.join("session"));
        std::fs::write(&path, "old").unwrap();
        assert!(readers(&path).len() > 1, "this test can't tell");
        let mut f = private_file(&tmp).unwrap();
        std::io::Write::write_all(&mut f, b"secret").unwrap();
        assert!(private_file(&tmp).is_err(), "it must be a new file");
        // Still open, as when it is really saved.
        std::fs::rename(&tmp, &path).unwrap();
        drop(f);
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        let who = readers(&path);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(who.len(), 1, "{who:?}");
    }

    /// Everyone a file allows anything.
    #[cfg(unix)]
    fn readers(path: &std::path::Path) -> Vec<&'static str> {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        [("me", 0o700), ("my group", 0o070), ("everyone", 0o007)]
            .iter()
            .filter(|w| mode & w.1 != 0)
            .map(|w| w.0)
            .collect()
    }
}

#[cfg_attr(target_os = "macos", path = "mac_movie.rs")]
#[cfg_attr(windows, path = "win_movie.rs")]
mod movie;
#[cfg(any(windows, target_os = "macos", test))]
mod movie_pixels;
pub use movie::Movie;
#[cfg(test)]
mod movie_tests;
/// Timestamps in milliseconds. Samples are stereo at 48 kHz.
#[derive(Debug)]
pub enum Sample {
    Video(i64, f32),
    Sound(i64),
    End,
}
