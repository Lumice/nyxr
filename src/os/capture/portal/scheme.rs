//! The Settings portal, on its own bus. Dropping the wake socket ends the
//! subscription even if the desktop never changes colour again.

use super::*;
use crate::net::{spawn, Ev, Tx};
use crate::os::{watch, Wake};

const SETTINGS: &CStr = c"org.freedesktop.portal.Settings";
const APPEARANCE: &CStr = c"org.freedesktop.appearance";
const KEY: &CStr = c"color-scheme";

pub fn watch_scheme(tx: Tx) -> Option<Wake> {
    let (keep, end) = Wake::pair().ok()?;
    spawn("appearance", move || {
        if listen(&tx, &end).is_err() && !end.drain() {
            tx(Ev::Scheme(None));
        }
    });
    Some(keep)
}

fn listen(tx: &Tx, end: &Wake) -> Res<()> {
    let p = Portal::open()?;
    let emit = |v| {
        if !end.drain() {
            tx(Ev::Scheme(match v {
                1 => Some(true),
                2 => Some(false),
                _ => None,
            }));
        }
    };
    // SAFETY: all calls use the signatures in sd-bus.h and the Settings
    // portal. The message owns its strings. Both sockets outlive poll.
    unsafe {
        let bus = (p.fd)(p.bus);
        if bus < 0 {
            return Err(FAILED.into());
        }
        let mut fds = [watch(bus, false), end.watch()];
        let rule = c"type='signal',sender='org.freedesktop.portal.Desktop',interface='org.freedesktop.portal.Settings',member='SettingChanged',arg0='org.freedesktop.appearance',arg1='color-scheme'";
        check((p.call)(
            p.bus,
            c"org.freedesktop.DBus".as_ptr(),
            c"/org/freedesktop/DBus".as_ptr(),
            c"org.freedesktop.DBus".as_ptr(),
            c"AddMatch".as_ptr(),
            null_mut(),
            null_mut(),
            c"s".as_ptr(),
            rule.as_ptr(),
        ))?;
        let mut value = 0u32;
        // The older Read wraps its result in an extra variant.
        for method in [c"ReadOne", c"Read"] {
            let mut reply = Message(null_mut(), p.release);
            let got = (p.call)(
                p.bus,
                DESKTOP,
                PATH,
                SETTINGS.as_ptr(),
                method.as_ptr(),
                null_mut(),
                &mut reply.0,
                c"ss".as_ptr(),
                APPEARANCE.as_ptr(),
                KEY.as_ptr(),
            );
            if got > 0 {
                if method == c"Read" {
                    check((p.enter)(reply.0, b'v' as c_char, c"v".as_ptr()))?;
                }
                check((p.read)(reply.0, c"v".as_ptr(), c"u".as_ptr(), &mut value))?;
                break;
            }
        }
        emit(value);
        loop {
            while let Some(m) = p.next()? {
                if !p.matches(&m, CStr::from_ptr(PATH), SETTINGS, c"SettingChanged") {
                    continue;
                }
                let (mut group, mut key): (Text, Text) = (null(), null());
                if (p.read)(m.0, c"ss".as_ptr(), &mut group, &mut key) > 0
                    && CStr::from_ptr(group) == APPEARANCE
                    && CStr::from_ptr(key) == KEY
                    && (p.read)(m.0, c"v".as_ptr(), c"u".as_ptr(), &mut value) > 0
                {
                    emit(value);
                }
            }
            if libc::poll(fds.as_mut_ptr(), 2, -1) < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(FAILED.into());
            }
            if fds[1].revents != 0 {
                return Ok(());
            }
        }
    }
}
