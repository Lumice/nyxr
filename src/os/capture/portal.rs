//! Each share and each settings subscription has a private bus. Closing it
//! also cancels a picker left open on hangup.

mod flatpak;
mod scheme;
pub(super) use flatpak::{allow_camera, camera_present, camera_remote};
pub(crate) use flatpak::{background, Background};
pub use scheme::watch_scheme;

use super::{find, library, Ptr, Res};
use std::ffi::{c_char, CStr, CString};
use std::os::fd::{BorrowedFd, OwnedFd};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

type Text = *const c_char;
const DESKTOP: Text = c"org.freedesktop.portal.Desktop".as_ptr();
const PATH: Text = c"/org/freedesktop/portal/desktop".as_ptr();
const CAST: Text = c"org.freedesktop.portal.ScreenCast".as_ptr();
const FAILED: &str = "The desktop portal couldn't share a screen. Check xdg-desktop-portal and its ScreenCast backend.";

pub struct Portal {
    bus: Ptr,
    fd: unsafe extern "C" fn(Ptr) -> i32,
    close: unsafe extern "C" fn(Ptr) -> Ptr,
    call: unsafe extern "C" fn(Ptr, Text, Text, Text, Text, Ptr, *mut Ptr, Text, ...) -> i32,
    process: unsafe extern "C" fn(Ptr, *mut Ptr) -> i32,
    wait: unsafe extern "C" fn(Ptr, u64) -> i32,
    read: unsafe extern "C" fn(Ptr, Text, ...) -> i32,
    rewind: unsafe extern "C" fn(Ptr, i32) -> i32,
    enter: unsafe extern "C" fn(Ptr, c_char, Text) -> i32,
    exit: unsafe extern "C" fn(Ptr) -> i32,
    skip: unsafe extern "C" fn(Ptr, Text) -> i32,
    signal: unsafe extern "C" fn(Ptr, Text, Text) -> i32,
    path: unsafe extern "C" fn(Ptr) -> Text,
    sender: unsafe extern "C" fn(Ptr) -> Text,
    release: unsafe extern "C" fn(Ptr) -> Ptr,
    session: CString,
}

struct Message(Ptr, unsafe extern "C" fn(Ptr) -> Ptr);

impl Drop for Message {
    fn drop(&mut self) {
        // SAFETY: the one reference returned by call or process, or null.
        unsafe {
            (self.1)(self.0);
        }
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        // SAFETY: the private bus and any outstanding request belong to us.
        unsafe {
            (self.close)(self.bus);
        }
    }
}

fn check(n: i32) -> Res<()> {
    if n > 0 {
        Ok(())
    } else {
        Err(FAILED.into())
    }
}

/// A Settings request uses its own short-lived bus, without starting a capture.
pub fn reduced_motion() -> Option<bool> {
    let p = Portal::open().ok()?;
    for method in [c"ReadOne", c"Read"] {
        if let Some(value) = p.setting(method, c"org.freedesktop.appearance", c"reduced-motion", c"u") {
            return Some(value == 1);
        }
        if let Some(value) = p.setting(method, c"org.gnome.desktop.interface", c"enable-animations", c"b") {
            return Some(value == 0);
        }
    }
    None
}

impl Portal {
    fn setting(&self, method: &CStr, group: &CStr, key: &CStr, kind: &CStr) -> Option<i32> {
        let mut reply = Message(null_mut(), self.release);
        // SAFETY: Settings.ReadOne takes two strings and returns a variant.
        // Old Read wraps it in another variant. sd-bus stores both u and b in 32 bits.
        unsafe {
            check((self.call)(
                self.bus,
                DESKTOP,
                PATH,
                c"org.freedesktop.portal.Settings".as_ptr(),
                method.as_ptr(),
                null_mut(),
                &mut reply.0,
                c"ss".as_ptr(),
                group.as_ptr(),
                key.as_ptr(),
            ))
            .ok()?;
            if method == c"Read" {
                check((self.enter)(reply.0, b'v' as c_char, c"v".as_ptr())).ok()?;
            }
            let mut value = 0i32;
            check((self.read)(reply.0, c"v".as_ptr(), kind.as_ptr(), &mut value)).ok()?;
            Some(value)
        }
    }

    pub fn open() -> Res<Self> {
        // Rechecking settings on focus must not take another dlopen reference.
        static LIB: std::sync::OnceLock<Res<usize>> = std::sync::OnceLock::new();
        let addr = LIB.get_or_init(|| {
            library(&["libsystemd.so.0"], "libsystemd, for the desktop portal,").map(|l| l.expose_provenance())
        });
        let l = std::ptr::with_exposed_provenance_mut(addr.clone()?);
        // SAFETY: signatures from sd-bus.h. No other thread uses this bus.
        unsafe {
            let open: unsafe extern "C" fn(*mut Ptr) -> i32 = find(l, "sd_bus_open_user")?;
            let timeout: unsafe extern "C" fn(Ptr, u64) -> i32 = find(l, "sd_bus_set_method_call_timeout")?;
            let mut p = Self {
                bus: null_mut(),
                session: CString::default(),
                fd: find(l, "sd_bus_get_fd")?,
                close: find(l, "sd_bus_flush_close_unref")?,
                call: find(l, "sd_bus_call_method")?,
                process: find(l, "sd_bus_process")?,
                wait: find(l, "sd_bus_wait")?,
                read: find(l, "sd_bus_message_read")?,
                rewind: find(l, "sd_bus_message_rewind")?,
                enter: find(l, "sd_bus_message_enter_container")?,
                exit: find(l, "sd_bus_message_exit_container")?,
                skip: find(l, "sd_bus_message_skip")?,
                signal: find(l, "sd_bus_message_is_signal")?,
                path: find(l, "sd_bus_message_get_path")?,
                sender: find(l, "sd_bus_message_get_sender")?,
                release: find(l, "sd_bus_message_unref")?,
            };
            if open(&mut p.bus) < 0 {
                return Err("Can't reach the desktop session bus.".into());
            }
            // Only the immediate method reply. Choosing can take as long as needed.
            timeout(p.bus, 3_000_000);
            Ok(p)
        }
    }

    fn next(&self) -> Res<Option<Message>> {
        // SAFETY: process fills in one owned reference or leaves the pointer null.
        unsafe {
            loop {
                let mut m = Message(null_mut(), self.release);
                match (self.process)(self.bus, &mut m.0) {
                    n if n < 0 => return Err(FAILED.into()),
                    0 => return Ok(None),
                    _ if !m.0.is_null() => return Ok(Some(m)),
                    _ => {}
                }
            }
        }
    }

    pub fn closed(&self) -> Res<bool> {
        while let Some(m) = self.next()? {
            if self.matches(&m, &self.session, c"org.freedesktop.portal.Session", c"Closed") {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn matches(&self, m: &Message, path: &CStr, interface: &CStr, name: &CStr) -> bool {
        // SAFETY: the path of a signal is valid until the message is released.
        unsafe { (self.signal)(m.0, interface.as_ptr(), name.as_ptr()) > 0 && CStr::from_ptr((self.path)(m.0)) == path }
    }

    fn answer(&self, reply: &Message, stop: &AtomicBool) -> Res<Message> {
        // SAFETY: read checks the signature and the reply outlives its path.
        unsafe {
            let mut path: Text = null();
            check((self.read)(reply.0, c"o".as_ptr(), &mut path))?;
            while !stop.load(Relaxed) {
                let Some(m) = self.next()? else {
                    if (self.wait)(self.bus, 50_000) < 0 {
                        return Err(FAILED.into());
                    }
                    continue;
                };
                if self.matches(&m, &self.session, c"org.freedesktop.portal.Session", c"Closed") {
                    break;
                }
                if self.matches(&m, CStr::from_ptr(path), c"org.freedesktop.portal.Request", c"Response") {
                    let mut status = 0u32;
                    check((self.read)(m.0, c"u".as_ptr(), &mut status))?;
                    match status {
                        0 => return Ok(m),
                        1 => break,
                        _ => return Err(FAILED.into()),
                    }
                }
            }
        }
        Err(String::new())
    }

    /// Stop at the value we need in the result dictionary.
    fn field(&self, m: &Message, key: &CStr) -> Res<()> {
        // SAFETY: the signature is checked at each step. Strings stay in m.
        unsafe {
            check((self.enter)(m.0, b'a' as c_char, c"{sv}".as_ptr()))?;
            loop {
                check((self.enter)(m.0, b'e' as c_char, c"sv".as_ptr()))?;
                let mut k: Text = null();
                check((self.read)(m.0, c"s".as_ptr(), &mut k))?;
                if CStr::from_ptr(k) == key {
                    return Ok(());
                }
                check((self.skip)(m.0, c"v".as_ptr()))?;
                if (self.exit)(m.0) < 0 {
                    return Err(FAILED.into());
                }
            }
        }
    }

    pub fn choose(&mut self, stop: &AtomicBool) -> Res<(OwnedFd, u32)> {
        let mut reply = Message(null_mut(), self.release);
        // SAFETY: arguments follow the ScreenCast signatures. Arrays begin with
        // their length. The remote fd belongs to its message, so duplicate it.
        unsafe {
            check((self.call)(
                self.bus,
                DESKTOP,
                PATH,
                CAST,
                c"CreateSession".as_ptr(),
                null_mut(),
                &mut reply.0,
                c"a{sv}".as_ptr(),
                1u32,
                c"session_handle_token".as_ptr(),
                c"s".as_ptr(),
                c"nyxr".as_ptr(),
            ))?;
            let made = self.answer(&reply, stop)?;
            self.field(&made, c"session_handle")?;
            let mut path: Text = null();
            check((self.read)(made.0, c"v".as_ptr(), c"s".as_ptr(), &mut path))?;
            self.session = CStr::from_ptr(path).to_owned();

            // One monitor or window, with the pointer in the picture.
            let mut reply = Message(null_mut(), self.release);
            check((self.call)(
                self.bus,
                DESKTOP,
                PATH,
                CAST,
                c"SelectSources".as_ptr(),
                null_mut(),
                &mut reply.0,
                c"oa{sv}".as_ptr(),
                path,
                2u32,
                c"types".as_ptr(),
                c"u".as_ptr(),
                3u32,
                c"cursor_mode".as_ptr(),
                c"u".as_ptr(),
                2u32,
            ))?;
            self.answer(&reply, stop)?;

            let mut reply = Message(null_mut(), self.release);
            check((self.call)(
                self.bus,
                DESKTOP,
                PATH,
                CAST,
                c"Start".as_ptr(),
                null_mut(),
                &mut reply.0,
                c"osa{sv}".as_ptr(),
                path,
                c"".as_ptr(),
                0u32,
            ))?;
            let chosen = self.answer(&reply, stop)?;
            self.field(&chosen, c"streams")?;
            let mut node = 0u32;
            for (kind, sig) in [(b'v', c"a(ua{sv})"), (b'a', c"(ua{sv})"), (b'r', c"ua{sv}")] {
                check((self.enter)(chosen.0, kind as c_char, sig.as_ptr()))?;
            }
            check((self.read)(chosen.0, c"u".as_ptr(), &mut node))?;
            if node == u32::MAX {
                return Err(FAILED.into());
            }

            let mut reply = Message(null_mut(), self.release);
            check((self.call)(
                self.bus,
                DESKTOP,
                PATH,
                CAST,
                c"OpenPipeWireRemote".as_ptr(),
                null_mut(),
                &mut reply.0,
                c"oa{sv}".as_ptr(),
                path,
                0u32,
            ))?;
            let mut fd = -1;
            check((self.read)(reply.0, c"h".as_ptr(), &mut fd))?;
            let fd = BorrowedFd::borrow_raw(fd).try_clone_to_owned().map_err(|e| e.to_string())?;
            Ok((fd, node))
        }
    }
}
