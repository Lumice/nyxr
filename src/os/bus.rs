//! A private sd-bus connection for desktop workers. Like the screen picker,
//! load libsystemd only on demand. No connection is shared between threads.

use std::ffi::{c_char, c_void, CStr};
use std::ptr::null_mut;

pub(super) type P = *mut c_void;
pub(super) type S = *const c_char;
type TrackHandler = unsafe extern "C" fn(P, P) -> i32;
type Handler = unsafe extern "C" fn(P, P, P) -> i32;
pub(super) type Result<T> = std::result::Result<T, ()>;

pub(super) fn check(n: i32) -> Result<()> {
    if n < 0 {
        Err(())
    } else {
        Ok(())
    }
}

struct Library(P);
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: balances exactly the reference obtained by library.
        unsafe {
            libc::dlclose(self.0);
        }
    }
}

pub(super) struct Bus {
    pub raw: P,
    _lib: Library,
    close: unsafe extern "C" fn(P) -> P,
    process: unsafe extern "C" fn(P, *mut P) -> i32,
    release: unsafe extern "C" fn(P) -> P,
    flush: unsafe extern "C" fn(P) -> i32,
    fd: unsafe extern "C" fn(P) -> i32,
    get: unsafe extern "C" fn(P, S, S, S, S, P, c_char, P) -> i32,
    subscribe: unsafe extern "C" fn(P, *mut P, S, Option<Handler>, P) -> i32,
    track: unsafe extern "C" fn(P, *mut P, Option<TrackHandler>, P) -> i32,
    track_sender: unsafe extern "C" fn(P, P) -> i32,
    track_count: unsafe extern "C" fn(P) -> u32,
    untrack: unsafe extern "C" fn(P) -> P,
    path: unsafe extern "C" fn(P) -> S,
    member: unsafe extern "C" fn(P) -> S,
    sender: unsafe extern "C" fn(P) -> S,
    interface: unsafe extern "C" fn(P) -> S,
    pub enter: unsafe extern "C" fn(P, c_char, S) -> i32,
    pub sleep: unsafe extern "C" fn(P, u64) -> i32,
    kind: unsafe extern "C" fn(P, *mut u8) -> i32,
    pub call: unsafe extern "C" fn(P, S, S, S, S, P, *mut P, S, ...) -> i32,
    pub read: unsafe extern "C" fn(P, S, ...) -> i32,
    pub emit: unsafe extern "C" fn(P, S, S, S, S, ...) -> i32,
    pub reply: unsafe extern "C" fn(P, *mut P) -> i32,
    pub append: unsafe extern "C" fn(P, S, ...) -> i32,
    pub bytes: unsafe extern "C" fn(P, c_char, *const c_void, usize) -> i32,
    pub begin: unsafe extern "C" fn(P, c_char, S) -> i32,
    pub end: unsafe extern "C" fn(P) -> i32,
    pub send: unsafe extern "C" fn(P, P, *mut u64) -> i32,
}

impl Drop for Bus {
    fn drop(&mut self) {
        // SAFETY: self owns this private connection or a null pointer.
        unsafe {
            (self.close)(self.raw);
        }
    }
}

pub(super) struct Message<'a>(pub P, pub &'a Bus);
impl Drop for Message<'_> {
    fn drop(&mut self) {
        // SAFETY: one reference from process, call or new_method_return.
        unsafe {
            (self.1.release)(self.0);
        }
    }
}

pub(super) struct Peer<'a>(P, &'a Bus);

impl Peer<'_> {
    pub fn gone(&self) -> bool {
        // SAFETY: this track belongs to the bus processing the disconnect.
        unsafe { (self.1.track_count)(self.0) == 0 }
    }
}

impl Drop for Peer<'_> {
    fn drop(&mut self) {
        // SAFETY: balances track_new while the bus is still live.
        unsafe { (self.1.untrack)(self.0) };
    }
}

impl<'a> Message<'a> {
    pub fn follow(&self) -> Result<Peer<'a>> {
        let mut track = null_mut();
        // SAFETY: no callbacks. The track owns a copy of the sender name.
        unsafe {
            check((self.1.track)(self.1.raw, &mut track, None, null_mut()))?;
            let peer = Peer(track, self.1);
            check((self.1.track_sender)(track, self.0))?;
            Ok(peer)
        }
    }

    pub fn path(&self) -> &[u8] {
        self.field(self.1.path)
    }
    pub fn sender(&self) -> &[u8] {
        self.field(self.1.sender)
    }
    pub fn interface(&self) -> &[u8] {
        self.field(self.1.interface)
    }
    pub fn member(&self) -> &[u8] {
        self.field(self.1.member)
    }
    fn field(&self, get: unsafe extern "C" fn(P) -> S) -> &[u8] {
        // SAFETY: text belongs to this message.
        unsafe {
            let p = get(self.0);
            if p.is_null() {
                &[]
            } else {
                CStr::from_ptr(p).to_bytes()
            }
        }
    }
    pub fn kind(&self) -> u8 {
        let mut kind = 0;
        // SAFETY: one byte for the D-Bus type.
        unsafe {
            (self.1.kind)(self.0, &mut kind);
        }
        kind
    }
}

impl Bus {
    pub fn open() -> Result<Self> {
        let lib = Library(super::library(&["libsystemd.so.0"], "libsystemd").map_err(|_| ())?);
        macro_rules! f {
            ($name:literal) => {
                super::find(lib.0, concat!("sd_bus_", $name)).map_err(|_| ())?
            };
        }
        // SAFETY: signatures from sd-bus.h. All pointers stay on this thread
        // and the library stays loaded until the last message is released.
        unsafe {
            let open: unsafe extern "C" fn(*mut P) -> i32 = f!("open_user");
            let timeout: unsafe extern "C" fn(P, u64) -> i32 = f!("set_method_call_timeout");
            let mut bus = Self {
                raw: null_mut(),
                close: f!("flush_close_unref"),
                process: f!("process"),
                release: f!("message_unref"),
                flush: f!("flush"),
                fd: f!("get_fd"),
                get: f!("get_property_trivial"),
                subscribe: f!("add_match"),
                track: f!("track_new"),
                track_sender: f!("track_add_sender"),
                track_count: f!("track_count"),
                untrack: f!("track_unref"),
                path: f!("message_get_path"),
                member: f!("message_get_member"),
                sender: f!("message_get_sender"),
                interface: f!("message_get_interface"),
                enter: f!("message_enter_container"),
                sleep: f!("wait"),
                kind: f!("message_get_type"),
                call: f!("call_method"),
                read: f!("message_read"),
                emit: f!("emit_signal"),
                reply: f!("message_new_method_return"),
                append: f!("message_append"),
                bytes: f!("message_append_array"),
                begin: f!("message_open_container"),
                end: f!("message_close_container"),
                send: f!("send"),
                _lib: lib,
            };
            check(open(&mut bus.raw))?;
            check(timeout(bus.raw, 1_000_000))?;
            Ok(bus)
        }
    }

    pub fn watch(&self, rule: &CStr) -> Result<()> {
        // SAFETY: no handler. process returns matching signals to us.
        unsafe { check((self.subscribe)(self.raw, null_mut(), rule.as_ptr(), None, null_mut())) }
    }

    pub fn boolean(&self, name: &CStr, path: &CStr, key: &CStr) -> Result<bool> {
        let mut value = 0i32;
        // SAFETY: a D-Bus boolean writes a C int.
        unsafe {
            check((self.get)(
                self.raw,
                name.as_ptr(),
                path.as_ptr(),
                name.as_ptr(),
                key.as_ptr(),
                null_mut(),
                b'b' as c_char,
                (&mut value as *mut i32).cast(),
            ))?;
        }
        Ok(value != 0)
    }

    pub fn next(&self) -> Result<Option<Message<'_>>> {
        loop {
            let mut m = Message(null_mut(), self);
            // SAFETY: initialized output, owned by m after the call.
            let n = unsafe { (self.process)(self.raw, &mut m.0) };
            check(n)?;
            if n == 0 {
                return Ok(None);
            }
            if !m.0.is_null() {
                return Ok(Some(m));
            }
        }
    }

    /// Wait for D-Bus or a control socket without a timer.
    pub fn wait(&self, control: i32) -> Result<bool> {
        // SAFETY: the two descriptors are borrowed and poll writes only revents.
        unsafe {
            check((self.flush)(self.raw))?;
            let fd = (self.fd)(self.raw);
            check(fd)?;
            let mut fds = [fd, control].map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
            loop {
                if libc::poll(fds.as_mut_ptr(), 2, -1) >= 0 {
                    break;
                }
                if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    return Err(());
                }
            }
            if fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return Err(());
            }
            Ok(fds[1].revents != 0)
        }
    }
}
