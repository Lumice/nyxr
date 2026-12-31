//! Keeps the computer awake while someone talks, shares or watches. The rest of nyxr only
//! says how much is wanted. A thread holds that, and is gone when nothing is wanted.
//! Every system ends it by itself when nyxr quits or crashes. Signing out and shutting
//! down stay possible.

use std::sync::mpsc::{channel, Receiver, Sender};

/// One thing that can be kept from happening while nobody touches the computer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    /// The computer going to sleep.
    Sleep,
    /// The screen turning off or locking.
    Screen,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Awake {
    #[default]
    Off,
    /// The computer stays on, but the screen may turn off.
    System,
    Screen,
}

impl Awake {
    fn parts(self) -> &'static [Part] {
        match self {
            Awake::Off => &[],
            Awake::System => &[Part::Sleep],
            Awake::Screen => &[Part::Sleep, Part::Screen],
        }
    }
}

/// Holds what was asked for last, until it is dropped.
#[derive(Default)]
pub struct Keeper {
    level: Awake,
    tx: Option<Sender<Awake>>,
}

impl Keeper {
    pub fn level(&self) -> Awake {
        self.level
    }

    /// Notes what is wanted. Without `real` nothing is asked of the system.
    pub fn set(&mut self, level: Awake, real: bool) {
        if level != self.level {
            self.level = level;
            if real {
                self.tell(level, system::hold);
            }
        }
    }

    fn tell<H: 'static>(&mut self, level: Awake, hold: fn(Part) -> Option<H>) {
        if level == Awake::Off {
            // The thread ends, and lets go of everything.
            self.tx = None;
            return;
        }
        if self.tx.as_ref().is_none_or(|tx| tx.send(level).is_err()) {
            let (tx, rx) = channel();
            let _ = tx.send(level);
            self.tx = Some(tx);
            crate::net::spawn("awake", move || keep(rx, hold));
        }
    }
}

fn keep<H>(rx: Receiver<Awake>, hold: fn(Part) -> Option<H>) {
    let mut held: Vec<(Part, Option<H>)> = Vec::new();
    while let Ok(level) = rx.recv() {
        let parts = level.parts();
        // What goes on being wanted is not let go of in between.
        held.retain(|(p, _)| parts.contains(p));
        for &p in parts {
            if !held.iter().any(|h| h.0 == p) {
                let got = hold(p);
                if got.is_none() {
                    crate::trace::note(|| format!("awake: nothing here can hold {p:?}"));
                }
                held.push((p, got));
            }
        }
    }
}

const WHO: &str = "nyxr";
fn why(p: Part) -> &'static str {
    match p {
        Part::Sleep => "In a call",
        Part::Screen => "Watching or sharing video",
    }
}

/// Each desktop has some of these. The first that answers is enough. All of them last as
/// long as the connection or the file they gave.
#[cfg(target_os = "android")]
mod system {
    pub struct Hold;

    pub fn hold(_: super::Part) -> Option<Hold> {
        None
    }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
mod system {
    use super::super::bus::{check, Bus, Message, Result};
    use super::{why, Part, WHO};
    use std::ffi::{CStr, CString};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::ptr::null_mut;

    pub enum Hold {
        Bus { _bus: Box<Bus> },
        File { _file: OwnedFd },
    }

    pub fn hold(p: Part) -> Option<Hold> {
        desktop(p).or_else(|_| portal(p)).or_else(|_| logind(p)).ok()
    }

    /// KDE and Xfce have both. GNOME, Cinnamon and MATE know the one for the screen.
    pub(super) fn desktop(p: Part) -> Result<Hold> {
        let (name, path, interface) = match p {
            Part::Sleep => (
                c"org.freedesktop.PowerManagement",
                c"/org/freedesktop/PowerManagement/Inhibit",
                c"org.freedesktop.PowerManagement.Inhibit",
            ),
            Part::Screen => {
                (c"org.freedesktop.ScreenSaver", c"/org/freedesktop/ScreenSaver", c"org.freedesktop.ScreenSaver")
            }
        };
        let bus = Bus::open()?;
        let (who, why) = (text(WHO)?, text(why(p))?);
        let mut m = Message(null_mut(), &bus);
        // SAFETY: Inhibit takes two strings. All of them outlive the call.
        unsafe {
            check((bus.call)(
                bus.raw,
                name.as_ptr(),
                path.as_ptr(),
                interface.as_ptr(),
                c"Inhibit".as_ptr(),
                null_mut(),
                &mut m.0,
                c"ss".as_ptr(),
                who.as_ptr(),
                why.as_ptr(),
            ))?;
        }
        drop(m);
        Ok(Hold::Bus { _bus: Box::new(bus) })
    }

    /// Asks whatever desktop there is, also from inside a sandbox.
    pub(super) fn portal(p: Part) -> Result<Hold> {
        let flag: u32 = match p {
            Part::Sleep => 4,
            Part::Screen => 8,
        };
        let bus = Bus::open()?;
        let why = text(why(p))?;
        let mut m = Message(null_mut(), &bus);
        // SAFETY: a window without a name, the flags, and one option holding a string.
        unsafe {
            check((bus.call)(
                bus.raw,
                c"org.freedesktop.portal.Desktop".as_ptr(),
                c"/org/freedesktop/portal/desktop".as_ptr(),
                c"org.freedesktop.portal.Inhibit".as_ptr(),
                c"Inhibit".as_ptr(),
                null_mut(),
                &mut m.0,
                c"sua{sv}".as_ptr(),
                c"".as_ptr(),
                flag,
                1i32,
                c"reason".as_ptr(),
                c"s".as_ptr(),
                why.as_ptr(),
            ))?;
        }
        drop(m);
        Ok(Hold::Bus { _bus: Box::new(bus) })
    }

    /// For window managers without any of that. This also stops sleep asked for by hand,
    /// so it comes last.
    pub(super) fn logind(p: Part) -> Result<Hold> {
        let what: &CStr = match p {
            Part::Sleep => c"sleep",
            Part::Screen => c"idle",
        };
        let bus = Bus::open_system()?;
        let (who, why) = (text(WHO)?, text(why(p))?);
        let mut m = Message(null_mut(), &bus);
        let mut fd = -1i32;
        // SAFETY: four strings, and a file in the answer. The message closes its own copy.
        unsafe {
            check((bus.call)(
                bus.raw,
                c"org.freedesktop.login1".as_ptr(),
                c"/org/freedesktop/login1".as_ptr(),
                c"org.freedesktop.login1.Manager".as_ptr(),
                c"Inhibit".as_ptr(),
                null_mut(),
                &mut m.0,
                c"ssss".as_ptr(),
                what.as_ptr(),
                who.as_ptr(),
                why.as_ptr(),
                c"block".as_ptr(),
            ))?;
            check((bus.read)(m.0, c"h".as_ptr(), &mut fd as *mut i32))?;
            let own = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3);
            check(own)?;
            Ok(Hold::File { _file: OwnedFd::from_raw_fd(own) })
        }
    }

    fn text(s: &str) -> Result<CString> {
        CString::new(s).map_err(|_| ())
    }
}

#[cfg(windows)]
mod system {
    use super::{why, Part, WHO};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Power::{
        PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows_sys::Win32::System::Threading::{
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
    };

    pub struct Hold(HANDLE);

    impl Drop for Hold {
        fn drop(&mut self) {
            // SAFETY: owned here. Closing it ends the request.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn hold(p: Part) -> Option<Hold> {
        let mut words = crate::os::wide(format!("{WHO}: {}", why(p)));
        let context = REASON_CONTEXT {
            // POWER_REQUEST_CONTEXT_VERSION
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: words.as_mut_ptr() },
        };
        let kind = match p {
            Part::Sleep => PowerRequestSystemRequired,
            Part::Screen => PowerRequestDisplayRequired,
        };
        // SAFETY: winbase.h. The words end with 0 and outlive the call, which copies them.
        unsafe {
            let h = PowerCreateRequest(&context);
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                return None;
            }
            let hold = Hold(h);
            (PowerSetRequest(h, kind) != 0).then_some(hold)
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::{why, Part, WHO};
    use objc2_core_foundation::CFString;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(kind: &CFString, level: u32, name: &CFString, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }

    pub struct Hold(u32);

    impl Drop for Hold {
        fn drop(&mut self) {
            // SAFETY: balances the one that was made below.
            unsafe { IOPMAssertionRelease(self.0) };
        }
    }

    pub fn hold(p: Part) -> Option<Hold> {
        let kind = CFString::from_str(match p {
            Part::Sleep => "PreventUserIdleSystemSleep",
            Part::Screen => "PreventUserIdleDisplaySleep",
        });
        let name = CFString::from_str(&format!("{WHO}: {}", why(p)));
        let mut id = 0;
        // SAFETY: IOPMLib.h. 255 is kIOPMAssertionLevelOn. Both strings are copied.
        let result = unsafe { IOPMAssertionCreateWithName(&kind, 255, &name, &mut id) };
        (result == 0).then_some(Hold(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// What was taken and let go of, in order.
    static LOG: Mutex<Vec<(Part, bool)>> = Mutex::new(Vec::new());

    struct Fake(Part);
    impl Drop for Fake {
        fn drop(&mut self) {
            LOG.lock().unwrap().push((self.0, false));
        }
    }
    fn fake(p: Part) -> Option<Fake> {
        LOG.lock().unwrap().push((p, true));
        Some(Fake(p))
    }
    fn next(want: &[(Part, bool)]) {
        let end = Instant::now() + Duration::from_secs(5);
        while LOG.lock().unwrap().len() < want.len() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(std::mem::take(&mut *LOG.lock().unwrap()), want);
    }

    #[test]
    fn each_part_is_held_once_and_let_go_of() {
        use Part::*;
        let mut k = Keeper::default();
        k.tell(Awake::System, fake);
        next(&[(Sleep, true)]);
        // The computer could fall asleep if this were let go of in between.
        k.tell(Awake::Screen, fake);
        next(&[(Screen, true)]);
        k.tell(Awake::System, fake);
        next(&[(Screen, false)]);
        k.tell(Awake::Off, fake);
        next(&[(Sleep, false)]);
        // Another call after that.
        k.tell(Awake::Screen, fake);
        next(&[(Sleep, true), (Screen, true)]);
        drop(k);
        next(&[(Sleep, false), (Screen, false)]);
    }

    #[test]
    fn nothing_is_asked_of_the_system_in_tests() {
        let mut k = Keeper::default();
        k.set(Awake::Screen, false);
        assert!(k.level() == Awake::Screen && k.tx.is_none());
    }

    /// Asks the real desktop: cargo test really_awake -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn really_awake() {
        for p in [Part::Sleep, Part::Screen] {
            for (name, got) in
                [("desktop", system::desktop(p)), ("portal", system::portal(p)), ("logind", system::logind(p))]
            {
                println!("{p:?} {name}: {}", got.is_ok());
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        let mut k = Keeper::default();
        for level in [Awake::System, Awake::Screen, Awake::Off] {
            k.set(level, true);
            println!("now {level:?}");
            std::thread::sleep(Duration::from_secs(8));
        }
    }
}
