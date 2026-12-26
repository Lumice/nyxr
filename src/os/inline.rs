//! The inline-reply extension returns text on the connection that sent
//! Notify. Keep that connection only for the lifetime of the notification.

use super::bus::{check, Bus, Message, Result, S};
use crate::net::Ev;
use crate::notify::Notice;
use std::ffi::{c_char, CStr, CString};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const NAME: &CStr = c"org.freedesktop.Notifications";
const PATH: &CStr = c"/org/freedesktop/Notifications";

// Some servers reuse the same numeric id for a whole conversation.
// Only the newest message behind the id can take the reply.
static ACTIVE: Mutex<Vec<(u32, Notice)>> = Mutex::new(Vec::new());

fn capable(b: &Bus) -> Result<bool> {
    let mut m = Message(null_mut(), b);
    // SAFETY: GetCapabilities takes nothing and returns one array of strings.
    unsafe {
        check((b.call)(
            b.raw,
            NAME.as_ptr(),
            PATH.as_ptr(),
            NAME.as_ptr(),
            c"GetCapabilities".as_ptr(),
            null_mut(),
            &mut m.0,
            null(),
        ))?;
        check((b.enter)(m.0, b'a' as c_char, c"s".as_ptr()))?;
        let mut cap: S = null();
        while (b.read)(m.0, c"s".as_ptr(), &mut cap as *mut S) > 0 {
            if CStr::from_ptr(cap) == c"inline-reply" {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Errors before delivery let the caller fall back to notify-send.
pub fn show(title: &str, body: &str, n: Notice) -> Result<Option<Ev>> {
    let b = Bus::open()?;
    if !capable(&b)? {
        return Err(());
    }
    b.watch(c"type='signal',sender='org.freedesktop.Notifications',interface='org.freedesktop.Notifications',path='/org/freedesktop/Notifications'")?;
    let title = CString::new(title).map_err(|_| ())?;
    let body = CString::new(body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")).map_err(|_| ())?;
    let group = CString::new(format!("nyxr-{}-{}", n.account, n.chan)).map_err(|_| ())?;
    let mut m = Message(null_mut(), &b);
    let mut id = 0u32;
    // SAFETY: six strings for three actions, four key/variant pairs for the
    // hints, followed by a signed expiry in milliseconds. Notify returns u32.
    unsafe {
        check((b.call)(
            b.raw,
            NAME.as_ptr(),
            PATH.as_ptr(),
            NAME.as_ptr(),
            c"Notify".as_ptr(),
            null_mut(),
            &mut m.0,
            c"susssasa{sv}i".as_ptr(),
            c"nyxr".as_ptr(),
            0u32,
            c"nyxr".as_ptr(),
            title.as_ptr(),
            body.as_ptr(),
            6u32,
            c"default".as_ptr(),
            c"Open".as_ptr(),
            c"inline-reply".as_ptr(),
            c"Reply".as_ptr(),
            c"read".as_ptr(),
            c"Mark as read".as_ptr(),
            4u32,
            c"desktop-entry".as_ptr(),
            c"s".as_ptr(),
            c"nyxr".as_ptr(),
            c"suppress-sound".as_ptr(),
            c"b".as_ptr(),
            1i32,
            c"x-dunst-stack-tag".as_ptr(),
            c"s".as_ptr(),
            group.as_ptr(),
            c"x-canonical-private-synchronous".as_ptr(),
            c"s".as_ptr(),
            group.as_ptr(),
            8000i32,
        ))?;
        if (b.read)(m.0, c"u".as_ptr(), &mut id as *mut u32) <= 0 {
            return Ok(None);
        }
    }
    {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        active.retain(|(old, _)| *old != id);
        active.push((id, n));
    }
    let event = listen(&b, m.sender(), id, n);
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(i) = active.iter().position(|a| *a == (id, n)) else { return Ok(None) };
    active.swap_remove(i);
    Ok(event)
}

fn listen(b: &Bus, sender: &[u8], id: u32, n: Notice) -> Option<Ev> {
    let until = Instant::now() + Duration::from_secs(120);
    loop {
        while let Some(m) = b.next().ok()? {
            if m.kind() != 4 || m.sender() != sender || m.path() != PATH.to_bytes() || m.interface() != NAME.to_bytes()
            {
                continue;
            }
            let mut got = 0u32;
            // SAFETY: only use output when the signature and id match.
            // Copy any reply before the incoming message is released.
            unsafe {
                if (b.read)(m.0, c"u".as_ptr(), &mut got as *mut u32) <= 0 || got != id {
                    continue;
                }
                let kind = m.member();
                if kind == b"NotificationClosed" {
                    return None;
                }
                let mut value: S = null();
                if (b.read)(m.0, c"s".as_ptr(), &mut value as *mut S) <= 0 {
                    continue;
                }
                let text = CStr::from_ptr(value);
                match (kind, text.to_bytes()) {
                    (b"ActionInvoked", b"default") => return Some(Ev::Notice(n)),
                    (b"ActionInvoked", b"read") => return Some(Ev::Notice(Notice { read: true, ..n })),
                    (b"NotificationReplied", _) => return Some(Ev::ReplyNotice(n, text.to_str().ok()?.into())),
                    _ => {}
                }
            }
        }
        let left = until.checked_duration_since(Instant::now())?.as_micros() as u64;
        // SAFETY: sd_bus_wait expects a relative timeout in microseconds.
        if unsafe { (b.sleep)(b.raw, left) } <= 0 {
            return None;
        }
    }
}
