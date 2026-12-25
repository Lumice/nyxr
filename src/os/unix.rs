//! Linux: libc, and small programs that every desktop has.

use crate::calls::Device;
use crate::net::{spawn, Clip, Ev, Tx};
use std::ffi::{c_void, CString};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const NAME: &str = "Linux";
/// The stack of our threads.
pub const STACK: usize = 512 << 10;

// ---- the program ----

/// Called first, before any other thread exists.
pub fn start() {
    // Few arenas and a fixed mmap threshold keep freed memory from lingering.
    // SAFETY: called before any other thread exists.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 << 10);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 256 << 10);
    }
}

/// Hands freed heap pages back to the system.
pub fn give_back_memory() {
    // SAFETY: malloc_trim has no preconditions.
    unsafe { libc::malloc_trim(0) };
}

/// Lets go of the memory of data in the program file. It is read from there again
/// when it is needed.
pub fn let_go(data: &'static [u8]) {
    const PAGE: usize = 4096;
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

fn xdg(var: &str, fallback: &str) -> PathBuf {
    // Tests can't get at anyone's own files, not even by mistake.
    if cfg!(test) {
        return PathBuf::from("/dev/null/nyxr");
    }
    let base = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute());
    base.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback)).join("nyxr")
}
pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}
pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache")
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
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32 + 1;
    // SAFETY: fds is a valid, exclusively borrowed slice for the call.
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
}

// ---- the desktop ----

fn detach(mut c: Command) {
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(mut child) = c.spawn() {
        spawn("wait", move || {
            let _ = child.wait();
        });
    }
}

pub fn open_url(u: &str) {
    let mut c = Command::new("xdg-open");
    c.arg(u);
    detach(c);
}

/// Plays a video in mpv. False when there is no mpv.
pub fn mpv(u: &str) -> bool {
    let mpv = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("mpv").is_file()));
    if mpv {
        let mut c = Command::new("mpv");
        c.args(["--force-window=immediate", "--", u]);
        detach(c);
    }
    mpv
}

pub fn copy(s: &str) {
    #[cfg(target_os = "linux")]
    if crate::dnd::copy(s) {
        return;
    }
    if let Some(mut c) = hand_over(s) {
        let _ = c.wait();
    }
}

/// Leaves text with `wl-copy`, which keeps it when we are gone.
pub fn hand_over(s: &str) -> Option<std::process::Child> {
    let mut c =
        Command::new("wl-copy").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
    let _ = c.stdin.take()?.write_all(s.as_bytes());
    Some(c)
}

pub fn paste(tx: &Tx) {
    #[cfg(target_os = "linux")]
    match crate::dnd::held() {
        Some(crate::dnd::Held::Ours(t)) => return tx(Ev::Clipboard(Clip::Text(t.to_string()))),
        Some(crate::dnd::Held::Theirs(types)) => return paste_from(tx, &types, crate::dnd::read),
        None => {}
    }
    let run = |args: &[&str]| Command::new("wl-paste").args(args).stderr(Stdio::null()).output().map(|o| o.stdout);
    let Ok(types) = run(&["-l"]) else {
        return tx(Ev::Failed("Pasting needs wl-clipboard installed.".into()));
    };
    let types: Vec<String> = String::from_utf8_lossy(&types).lines().map(String::from).collect();
    paste_from(tx, &types, |t| run(&["-n", "-t", t]).ok());
}

/// Takes the best of the kinds that the clipboard comes in.
fn paste_from(tx: &Tx, types: &[String], read: impl Fn(&str) -> Option<Vec<u8>>) {
    let has = |t: &&str| types.iter().any(|l| l == t);
    // Files copied in a file manager come before their names as text.
    if has(&"text/uri-list") {
        let list = read("text/uri-list").unwrap_or_default();
        let paths = crate::attach::uri_paths(&String::from_utf8_lossy(&list));
        if !paths.is_empty() {
            return crate::attach::read_files(&paths, tx, crate::attach::attached);
        }
    }
    let text = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"].into_iter().find(has);
    let picture = [
        ("image/png", "image.png"),
        ("image/jpeg", "image.jpg"),
        ("image/gif", "image.gif"),
        ("image/webp", "image.webp"),
    ];
    let picture = picture.into_iter().find(|p| has(&p.0));
    let Some(mime) = text.or(picture.map(|p| p.0)) else { return };
    tx(match (read(mime), picture) {
        (None, _) => Ev::Failed("What was copied could not be read.".into()),
        (Some(data), Some((_, name))) if text.is_none() => Ev::Clipboard(Clip::File { name: name.into(), data }),
        (Some(data), _) => Ev::Clipboard(Clip::Text(String::from_utf8_lossy(&data).into_owned())),
    });
}

/// Uses whichever desktop file dialog is installed.
pub fn pick(many: bool) -> Result<Vec<PathBuf>, String> {
    let tries: [(&str, &[&str]); 2] = [
        ("kdialog", &["--getopenfilename", ".", "--multiple", "--separate-output"]),
        ("zenity", &["--file-selection", "--multiple", "--separator=\n"]),
    ];
    for (prog, args) in tries {
        let args = args.iter().filter(|a| many || **a != "--multiple");
        let Ok(o) = Command::new(prog).args(args).stderr(Stdio::null()).output() else { continue };
        let found = String::from_utf8_lossy(&o.stdout).into_owned();
        return Ok(found.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect());
    }
    Err("Attaching files needs kdialog or zenity installed.".into())
}

/// Shows a notification until it is gone. True if it was clicked, which only counts
/// with `click`.
pub fn notify(title: &str, body: &str, click: bool) -> bool {
    // Notification bodies may be read as markup.
    let body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let out = Command::new("notify-send")
        .args(["-a", "nyxr", "-t", "8000"])
        .args(if click { &["-A", "default=Open"][..] } else { &[] })
        .args(["--", title, &body])
        .output();
    out.is_ok_and(|o| o.stdout.starts_with(b"default"))
}

/// For what goes wrong before there is a window. Opened from a menu there is no
/// terminal to read this in.
pub fn complain(msg: &str) {
    eprintln!("nyxr: {msg}");
    let _ = Command::new("notify-send").args(["-a", "nyxr", "nyxr", msg]).status();
}

/// What only this system knows about a window.
pub fn dress(a: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    winit::platform::wayland::WindowAttributesExtWayland::with_name(a, "nyxr", "nyxr")
}
/// Brings the window to the front.
pub fn raise(w: &winit::window::Window) {
    w.focus_window();
}

// ---- fonts ----

/// Fonts to use in place of those the themes name. Linux has or can get all of them.
pub fn stand_ins(_: &mut cosmic_text::fontdb::Database) {}

/// What fonts for a region of Chinese, Japanese or Korean are called.
pub fn cjk(region: &str) -> Vec<String> {
    ["Noto Sans CJK", "Noto Sans", "Source Han Sans", "Noto Serif CJK"].map(|f| format!("{f} {region}")).into()
}

// ---- calls ----

/// Looks a library up. It is never closed again: dlopen counts, and a second call
/// finds it where it was.
pub fn library(names: &[&str], what: &str) -> Result<*mut c_void, String> {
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
    let Ok(c) = CString::new(name) else { return std::ptr::null_mut() };
    // SAFETY: a library from `library`, which stays open, and a C string.
    unsafe { libc::dlsym(lib, c.as_ptr()) }
}

/// The sound devices there are, as PulseAudio and PipeWire tell it.
pub fn devices() -> Vec<Device> {
    #[derive(serde::Deserialize)]
    struct Found {
        name: String,
        #[serde(default)]
        description: String,
    }
    let ask = |mic: bool| {
        let what = if mic { "sources" } else { "sinks" };
        let out = Command::new("pactl").args(["-f", "json", "list", what]).output();
        let found: Vec<Found> = out.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default();
        // What the speakers play can be recorded too, but nobody means that.
        let real = found.into_iter().filter(|f| !f.name.ends_with(".monitor"));
        real.map(|f| Device {
            mic,
            name: if f.description.is_empty() { f.name.clone() } else { f.description },
            id: f.name,
        })
        .collect::<Vec<_>>()
    };
    let mut v = ask(true);
    v.extend(ask(false));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_pasted_before_pictures() {
        let got = |types: &[&str]| {
            let (tx, rx) = std::sync::mpsc::channel();
            let tx: Tx = std::sync::Arc::new(move |e| drop(tx.send(e)));
            let types: Vec<String> = types.iter().map(|t| t.to_string()).collect();
            paste_from(&tx, &types, |t| (t != "image/gif").then(|| t.into()));
            match rx.try_recv() {
                Ok(Ev::Clipboard(Clip::Text(t))) => t,
                Ok(Ev::Clipboard(Clip::File { name, .. })) => name,
                Ok(Ev::Failed(_)) => "failed".into(),
                _ => "nothing".into(),
            }
        };
        assert_eq!(got(&["image/png", "text/plain", "UTF8_STRING"]), "UTF8_STRING");
        // No file is named in the list, so the picture counts.
        assert_eq!(got(&["text/uri-list", "image/jpeg"]), "image.jpg");
        assert_eq!(got(&["image/gif"]), "failed");
        assert_eq!(got(&["text/html"]), "nothing");
    }
}
