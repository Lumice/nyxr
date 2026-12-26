//! A second launch goes to the first window. Keep versions apart so that
//! restarting into an update works while the previous version is closing.

use crate::net::{Ev, Tx};
use std::fs::{File, TryLockError};
use std::io;
use std::path::Path;
use std::time::Duration;

const NAME: &str = concat!("nyxr-", env!("CARGO_PKG_VERSION"));
const LIMIT: usize = 512;

/// Only local navigation. Neither a different instance nor command-line
/// options can be passed through a desktop link.
pub fn link(s: &str) -> bool {
    s.len() <= LIMIT && s.starts_with("fluxer:") && !s.contains(['?', '#']) && crate::jump::parse(s, &[]).is_some()
}

/// Offer nyxr in Default apps. Never take over another program's choice.
#[cfg(any(windows, test))]
fn associations(exe: &str) -> [(&'static str, &'static str, String); 7] {
    [
        (r"Software\Classes\nyxr.fluxer", "", "URL:Fluxer".into()),
        (r"Software\Classes\nyxr.fluxer", "URL Protocol", String::new()),
        (r"Software\Classes\nyxr.fluxer\shell\open\command", "", format!(r#""{exe}" "%1""#)),
        (r"Software\nyxr\Capabilities", "ApplicationName", "nyxr".into()),
        (r"Software\nyxr\Capabilities", "ApplicationDescription", "Open Fluxer links in nyxr".into()),
        (r"Software\nyxr\Capabilities\URLAssociations", "fluxer", "nyxr.fluxer".into()),
        (r"Software\RegisteredApplications", "nyxr", r"Software\nyxr\Capabilities".into()),
    ]
}

#[cfg(windows)]
pub fn register() -> io::Result<()> {
    if cfg!(test) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let path = std::env::current_exe()?;
    let exe = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    for (key, name, value) in associations(exe) {
        super::registry::write(key, name, Some(&value))?;
    }
    Ok(())
}

pub struct Instance {
    _receiver: local::Receiver,
    _lock: File,
}

pub fn start(tx: Tx, url: &str) -> io::Result<Option<Instance>> {
    let dir = crate::config_dir();
    super::own_dir(&dir)?;
    start_in(&dir, tx, url)
}

fn start_in(dir: &Path, tx: Tx, url: &str) -> io::Result<Option<Instance>> {
    let lock = File::options().write(true).create(true).truncate(false).open(dir.join(format!("{NAME}.lock")))?;
    for _ in 0..20 {
        match lock.try_lock() {
            Ok(()) => return Ok(Some(Instance { _receiver: local::listen(dir, tx)?, _lock: lock })),
            Err(TryLockError::Error(e)) => return Err(e),
            Err(TryLockError::WouldBlock) => {
                if local::send(dir, url) {
                    return Ok(None);
                }
                // The first process may still be setting up its listener.
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, "nyxr is running but didn't answer"))
}

fn received(tx: &Tx, bytes: &[u8]) {
    if let Ok(url) = std::str::from_utf8(bytes) {
        if url.is_empty() || link(url) {
            tx(Ev::Launch(url.into()));
        }
    }
}

#[cfg(unix)]
mod local {
    use super::*;
    use std::os::unix::net::UnixDatagram;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    pub(super) struct Receiver {
        path: PathBuf,
        stopped: Arc<AtomicBool>,
    }

    impl Drop for Receiver {
        fn drop(&mut self) {
            self.stopped.store(true, Ordering::Relaxed);
            if let Ok(wake) = UnixDatagram::unbound() {
                let _ = wake.set_nonblocking(true);
                let _ = wake.send_to(&[], &self.path);
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub(super) fn listen(dir: &Path, tx: Tx) -> io::Result<Receiver> {
        let path = dir.join(format!("{NAME}.sock"));
        // Only the lock holder can remove a socket left by a crash.
        let _ = std::fs::remove_file(&path);
        let socket = UnixDatagram::bind(&path)?;
        let receiver = Receiver { path, stopped: Arc::default() };
        let stopped = receiver.stopped.clone();
        std::thread::Builder::new().name("launch".into()).stack_size(128 << 10).spawn(move || {
            let mut buf = [0; LIMIT + 1];
            while let Ok(n) = socket.recv(&mut buf) {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                received(&tx, &buf[..n]);
            }
        })?;
        Ok(receiver)
    }

    pub(super) fn send(dir: &Path, url: &str) -> bool {
        let Ok(socket) = UnixDatagram::unbound() else { return false };
        socket.set_nonblocking(true).is_ok() && socket.send_to(url.as_bytes(), dir.join(format!("{NAME}.sock"))).is_ok()
    }
}

#[cfg(windows)]
mod local {
    use super::*;
    use crate::os::{wide, Hidden};
    use std::ptr::null_mut;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    static TX: OnceLock<Tx> = OnceLock::new();
    pub(super) type Receiver = Hidden;

    unsafe extern "system" fn hear(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if m == WM_COPYDATA && lp != 0 {
            // SAFETY: Windows holds the structure and buffer until this handler returns.
            let data = &*(lp as *const COPYDATASTRUCT);
            if let Some(tx) = TX.get().filter(|_| data.cbData as usize <= LIMIT + 1 && !data.lpData.is_null()) {
                let b = std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize);
                if let Some(url) = b.strip_suffix(&[0]) {
                    received(tx, url);
                    return 1;
                }
            }
        }
        DefWindowProcW(w, m, wp, lp)
    }

    pub(super) fn listen(_: &Path, tx: Tx) -> io::Result<Receiver> {
        let win = Hidden::new().ok_or_else(io::Error::last_os_error)?;
        let _ = TX.set(tx);
        // SAFETY: a message-only window of this thread, text terminated by NUL.
        unsafe {
            SetWindowLongPtrW(win.0, GWLP_WNDPROC, hear as *const () as isize);
            if SetWindowTextW(win.0, wide(NAME).as_ptr()) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(win)
    }

    pub(super) fn send(_: &Path, url: &str) -> bool {
        let mut bytes = url.as_bytes().to_vec();
        bytes.push(0);
        let data = COPYDATASTRUCT { dwData: 0, cbData: bytes.len() as u32, lpData: bytes.as_mut_ptr().cast() };
        // SAFETY: the name, data and result all live until the call returns.
        unsafe {
            let w = FindWindowExW(HWND_MESSAGE, null_mut(), wide("STATIC").as_ptr(), wide(NAME).as_ptr());
            if w.is_null() {
                return false;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            AllowSetForegroundWindow(pid);
            let mut result = 0;
            let ptr = &data as *const _ as isize;
            SendMessageTimeoutW(w, WM_COPYDATA, 0, ptr, SMTO_ABORTIFHUNG, 100, &mut result) != 0 && result == 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};

    #[test]
    fn register_only_fluxer_without_replacing_a_default() {
        let entries = associations(r"C:\My apps\nyxr.exe");
        assert!(entries.iter().all(|(key, _, _)| !key.starts_with(r"Software\Classes\fluxer")));
        assert!(entries.iter().any(|(_, name, value)| *name == "fluxer" && value == "nyxr.fluxer"));
        assert!(entries
            .iter()
            .any(|(key, _, value)| key.ends_with("command") && value == r#""C:\My apps\nyxr.exe" "%1""#));
        assert!(include_str!("../../install.sh")
            .contains("<key>CFBundleURLSchemes</key><array><string>fluxer</string></array>"));
    }

    #[test]
    fn only_navigation_links_or_an_empty_launch_get_through() {
        let (send, events) = mpsc::channel();
        let tx: Tx = Arc::new(move |e| send.send(e).unwrap());
        for s in ["https://fluxer.com/channels/1/2", "fluxer://channels/1/2?instance=x", "--script", "fluxer:login"] {
            received(&tx, s.as_bytes());
        }
        received(&tx, &[255]);
        assert!(events.try_recv().is_err());
        received(&tx, b"fluxer://-/channels/@me/42/100");
        assert!(matches!(events.try_recv(), Ok(Ev::Launch(s)) if s == "fluxer://-/channels/@me/42/100"));
        received(&tx, b"");
        assert!(matches!(events.try_recv(), Ok(Ev::Launch(s)) if s.is_empty()));
    }

    #[cfg(unix)]
    #[test]
    fn a_second_launch_hands_over_its_link() {
        let dir = std::env::temp_dir().join(format!("nyxr-launch-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let (send, events) = mpsc::channel();
        let tx: Tx = Arc::new(move |e| drop(send.send(e)));
        let first = start_in(&dir, tx.clone(), "").unwrap().unwrap();
        let url = "fluxer://channels/1/2/3";
        assert!(start_in(&dir, tx.clone(), url).unwrap().is_none());
        assert!(matches!(events.recv_timeout(Duration::from_secs(2)), Ok(Ev::Launch(s)) if s == url));
        assert!(start_in(&dir, tx, "").unwrap().is_none());
        assert!(matches!(events.recv_timeout(Duration::from_secs(2)), Ok(Ev::Launch(s)) if s.is_empty()));
        drop(first);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
