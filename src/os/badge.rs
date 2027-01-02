//! Mentions and direct messages on the app icon. No work between changes.

use crate::theme::Colors;
use winit::window::Window;

#[derive(Default)]
pub struct Badge {
    count: u32,
    #[cfg(target_os = "linux")]
    sender: Option<std::sync::mpsc::Sender<u32>>,
}

impl Badge {
    pub fn update(&mut self, win: &Window, count: u32, colors: &Colors) {
        if count != self.count {
            self.count = count;
            self.show(win, count, colors);
        }
    }

    #[cfg(target_os = "macos")]
    fn show(&self, _: &Window, count: u32, _: &Colors) {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        use objc2_foundation::NSString;
        let Some(main) = MainThreadMarker::new() else { return };
        let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
        NSApplication::sharedApplication(main).dockTile().setBadgeLabel(label.as_deref());
    }

    #[cfg(target_os = "linux")]
    fn show(&mut self, _: &Window, count: u32, _: &Colors) {
        if let Some(tx) = self.sender.take() {
            if tx.send(count).is_ok() {
                if count > 0 {
                    self.sender = Some(tx);
                }
                return;
            }
        }
        if count > 0 {
            let (tx, rx) = std::sync::mpsc::channel();
            self.sender = Some(tx);
            crate::net::spawn("badge", move || launcher(count, rx));
        }
    }

    #[cfg(windows)]
    fn show(&self, win: &Window, count: u32, colors: &Colors) {
        use super::com::{Com, Obj};
        use super::wide;
        use std::ffi::c_void;
        use std::ptr::null_mut;
        use windows_sys::core::GUID;
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIcon, DestroyIcon, HICON};
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let Ok(handle) = win.window_handle() else { return };
        let RawWindowHandle::Win32(w) = handle.as_raw() else { return };
        let _com = Com::start();
        let class = GUID::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);
        let kind = GUID::from_u128(0xea1afb91_9e28_4b86_90e9_9e9f8a5eefaf);
        let Ok(list) = Obj::make(&class, &kind) else { return };
        type Overlay = unsafe extern "system" fn(*mut c_void, HWND, HICON, *const u16) -> i32;
        // SAFETY: ITaskbarList3 in shobjidl.h, HrInit and SetOverlayIcon.
        // CreateIcon copies both buffers. The taskbar copies the icon.
        unsafe {
            if list.at::<unsafe extern "system" fn(*mut c_void) -> i32>(3)(list.ptr()) < 0 {
                return;
            }
            let icon = if count == 0 {
                null_mut()
            } else {
                let pixels = overlay(count, colors.danger, colors.on_danger);
                CreateIcon(null_mut(), 16, 16, 1, 32, [0; 32].as_ptr(), pixels.as_ptr().cast())
            };
            let text = wide(format!("{count} unread"));
            list.at::<Overlay>(18)(list.ptr(), w.hwnd.get() as HWND, icon, text.as_ptr());
            if !icon.is_null() {
                DestroyIcon(icon);
            }
        }
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    fn show(&self, _: &Window, _: u32, _: &Colors) {}
}

/// KDE and other launchers track the bus name. Keep the connection only
/// while a badge is visible. The window never waits for the session bus.
#[cfg(target_os = "linux")]
fn launcher(mut count: u32, rx: std::sync::mpsc::Receiver<u32>) {
    use std::ffi::{c_char, c_void};
    use std::ptr::null_mut;

    type Bus = *mut c_void;
    type Text = *const c_char;
    type Emit = unsafe extern "C" fn(Bus, Text, Text, Text, Text, ...) -> i32;
    let entry =
        if super::flatpak() { c"application://io.github.lumice.nyxr.desktop" } else { c"application://nyxr.desktop" };
    let Ok(lib) = super::library(&["libsystemd.so.0"], "libsystemd") else { return };
    // SAFETY: signatures from sd-bus.h. One thread owns the connection
    // and closes it before releasing the library.
    unsafe {
        let mut run = || -> Result<(), String> {
            let open: unsafe extern "C" fn(*mut Bus) -> i32 = super::find(lib, "sd_bus_open_user")?;
            let emit: Emit = super::find(lib, "sd_bus_emit_signal")?;
            let flush: unsafe extern "C" fn(Bus) -> i32 = super::find(lib, "sd_bus_flush")?;
            let close: unsafe extern "C" fn(Bus) -> Bus = super::find(lib, "sd_bus_flush_close_unref")?;
            let mut bus = null_mut();
            if open(&mut bus) < 0 {
                return Ok(());
            }
            loop {
                let sent = emit(
                    bus,
                    c"/nyxr".as_ptr(),
                    c"com.canonical.Unity.LauncherEntry".as_ptr(),
                    c"Update".as_ptr(),
                    c"sa{sv}".as_ptr(),
                    entry.as_ptr(),
                    2u32,
                    c"count".as_ptr(),
                    c"x".as_ptr(),
                    i64::from(count),
                    c"count-visible".as_ptr(),
                    c"b".as_ptr(),
                    i32::from(count > 0),
                );
                if sent < 0 || flush(bus) < 0 || count == 0 {
                    break;
                }
                count = rx.recv().unwrap_or_default();
            }
            close(bus);
            Ok(())
        };
        let _ = run();
        libc::dlclose(lib);
    }
}

/// A tiny 3 by 5 typeface for the 16-pixel taskbar overlay. The full
/// number is also in the window title and the accessible description.
#[cfg(any(windows, test))]
fn overlay(count: u32, bg: u32, ink: u32) -> [u32; 256] {
    const DIGITS: [[u8; 5]; 10] = [
        [0, 2, 7, 2, 0],
        [2, 6, 2, 2, 7],
        [7, 1, 7, 4, 7],
        [7, 1, 7, 1, 7],
        [5, 5, 7, 1, 1],
        [7, 4, 7, 1, 7],
        [7, 4, 7, 5, 7],
        [7, 1, 2, 2, 2],
        [7, 5, 7, 5, 7],
        [7, 5, 7, 1, 7],
    ];
    let mut px = [bg; 256];
    let mut draw = |at, digit: usize| {
        for y in 0..10 {
            for x in 0..6 {
                if DIGITS[digit][y / 2] & (4 >> (x / 2)) != 0 {
                    px[(y + 3) * 16 + at + x] = ink;
                }
            }
        }
    };
    if count > 9 {
        draw(1, 9);
        draw(9, 0);
    } else {
        draw(5, count as usize);
    }
    px
}

#[cfg(test)]
#[test]
fn taskbar_counts_fit_and_stop_at_nine_plus() {
    let labels: std::collections::HashSet<_> = (1..=10).map(|n| overlay(n, 0, 1)).collect();
    assert_eq!(labels.len(), 10);
    assert_eq!(overlay(10, 0, 1), overlay(u32::MAX, 0, 1));
    for label in labels {
        assert!(label.contains(&1));
        assert!(label.chunks(16).all(|row| row[0] == 0 && row[15] == 0));
    }
}
