//! What Linux and the Mac do in the same way.

use crate::net::spawn;
use std::ffi::{c_void, CString};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The stack of our threads.
pub const STACK: usize = 512 << 10;

// ---- the program ----

/// Lets go of the memory of data in the program file. It is read from there again
/// when it is needed.
pub fn let_go(data: &'static [u8]) {
    const PAGE: usize = if cfg!(target_os = "macos") { 16384 } else { 4096 };
    let from = data.as_ptr() as usize;
    let (start, end) = (from.next_multiple_of(PAGE), (from + data.len()) / PAGE * PAGE);
    // SAFETY: only whole pages of data that nobody ever writes to, so the system
    // can bring them back unchanged.
    unsafe { libc::madvise(start as *mut _, end - start, libc::MADV_DONTNEED) };
}

/// How much of a processor this program has used, in milliseconds.
pub fn cpu() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid place for the result.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 * 1000.0 + t.tv_nsec as f64 / 1e6
}

/// Local (day number, hour, minute, day, month 0-11, year).
pub fn local(secs: i64) -> (i64, i32, i32, i32, usize, i32) {
    let t = secs as libc::time_t;
    // SAFETY: tm is plain data and localtime_r only writes to it.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    let day = (secs + tm.tm_gmtoff).div_euclid(86400);
    (day, tm.tm_hour, tm.tm_min, tm.tm_mday, tm.tm_mon.clamp(0, 11) as usize, tm.tm_year + 1900)
}

// ---- files ----

/// The folder of ours in a place that the person may have moved.
pub(super) fn xdg(var: &str, fallback: &str) -> PathBuf {
    // Tests can't get at anyone's own files, not even by mistake.
    if cfg!(test) {
        return PathBuf::from("/dev/null/nyxr");
    }
    let base = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute());
    base.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback)).join("nyxr")
}
/// Makes a folder that only this person can look into.
pub fn own_dir(d: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)
}
/// The same for a folder that is there already.
pub fn close_dir(d: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
}
/// Makes a new file that only this person can read.
pub fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

// ---- waiting ----

pub use libc::pollfd as Watched;
pub type Fd = RawFd;

/// Wakes a thread that waits for its sockets.
pub struct Wake(UnixStream);

impl Wake {
    /// The two ends: one to ring, one to wait for.
    pub fn pair() -> std::io::Result<(Wake, Wake)> {
        let (a, b) = UnixStream::pair()?;
        a.set_nonblocking(true)?;
        b.set_nonblocking(true)?;
        Ok((Wake(a), Wake(b)))
    }
    pub fn again(&self) -> std::io::Result<Wake> {
        self.0.try_clone().map(Wake)
    }
    pub fn ring(&self) {
        let _ = (&self.0).write(&[0]);
    }
    /// Forgets the rings. Says whether the other end is gone.
    pub fn drain(&self) -> bool {
        let mut sink = [0; 64];
        loop {
            match (&self.0).read(&mut sink) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    }
    pub fn watch(&self) -> Watched {
        watch(self.0.as_raw_fd(), false)
    }
}

/// Makes room for packets that come all at once, as those of a large picture do.
pub fn room(s: &impl AsRawFd, bytes: i32) {
    let n: libc::c_int = bytes;
    // SAFETY: an open socket and a valid int. If the system says no, less fits.
    unsafe {
        let size = std::mem::size_of_val(&n) as libc::socklen_t;
        libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVBUF, (&raw const n).cast(), size)
    };
}
pub fn raw(s: &impl AsRawFd) -> Fd {
    s.as_raw_fd()
}
/// Waits for something to read, and if `out` for room to write.
pub fn watch(fd: Fd, out: bool) -> Watched {
    Watched { fd, events: libc::POLLIN | if out { libc::POLLOUT } else { 0 }, revents: 0 }
}
pub fn poll(fds: &mut [Watched], timeout: Duration) {
    let ms = timeout.as_millis().min(i32::MAX as u128 - 1) as i32 + 1;
    // SAFETY: fds is a valid, exclusively borrowed slice for the call.
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
}

// ---- the desktop ----

pub(super) fn detach(c: Command) {
    #[cfg(target_os = "linux")]
    let c = super::linux::apart(c);
    let mut c = c;
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(mut child) = c.spawn() {
        spawn("wait", move || {
            let _ = child.wait();
        });
    }
}

/// Plays a video in mpv, if it is in one of the usual places or `more`.
pub(super) fn mpv_from(more: &[&str], u: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = std::env::split_paths(&path).chain(more.iter().map(PathBuf::from));
    let Some(mpv) = dirs.find_map(|d| Some(d.join("mpv")).filter(|p| p.is_file())) else { return false };
    let mut c = Command::new(mpv);
    c.args(["--force-window=immediate", "--", u]);
    detach(c);
    true
}

// ---- calls ----

/// Looks a library up. It is never closed again: dlopen counts, and a second call
/// finds it where it was.
pub(super) fn dlopen(names: &[&str], what: &str) -> Result<*mut c_void, String> {
    for n in names {
        let n = CString::new(*n).map_err(|e| e.to_string())?;
        // SAFETY: a C string; loading these well-known libraries has no side effects we depend on.
        let h = unsafe { libc::dlopen(n.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if !h.is_null() {
            return Ok(h);
        }
    }
    Err(format!("{what} is not installed ({})", names[0]))
}

/// Finds a function in a library, or null.
pub fn symbol(lib: *mut c_void, name: &str) -> *mut c_void {
    #[cfg(target_os = "android")]
    if lib.is_null() {
        return super::opus::symbol(lib, name);
    }
    let Ok(c) = CString::new(name) else { return std::ptr::null_mut() };
    // SAFETY: a library from `library`, which stays open, and a C string.
    unsafe { libc::dlsym(lib, c.as_ptr()) }
}
