//! Windows 10 and 11, straight on the system's own functions.

use crate::notify::Notice;
use std::ffi::{c_void, OsStr};
use std::os::windows::{ffi::OsStrExt, io::AsRawSocket, process::CommandExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Networking::WinSock::{
    setsockopt, WSAPoll, POLLRDNORM, POLLWRNORM, SOCKET, SOL_SOCKET, SO_RCVBUF, WSAPOLLFD,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GetProcessHeap, HeapCompact, HeapOptimizeResources, HeapSetInformation, VirtualUnlock,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, OpenProcessToken};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const NAME: &str = "Windows";

/// The system, for a report about a problem.
pub fn system() -> String {
    NAME.into()
}
/// The stack of our threads. Only what is used of it takes memory, and the system's
/// dialogs, which run on them, need more than we do.
pub const STACK: usize = 2 << 20;

pub fn reduced_motion() -> Option<bool> {
    let mut enabled = 0i32;
    // SAFETY: this query writes one BOOL into enabled.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0) };
    (ok != 0).then_some(enabled == 0)
}

/// Text the way Windows wants it.
pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// Reads text that ends with a zero.
///
/// # Safety
/// `p` must be null or such a text.
pub unsafe fn text(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let n = (0..).take_while(|i| *p.add(*i) != 0).count();
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

// ---- the program ----

/// Called first, before any other thread exists.
pub fn start() {
    // A program with a window has no console. Asked for its version, it borrows the
    // one it was called from.
    if std::env::args_os().len() > 1 {
        // SAFETY: no preconditions. It fails where there is no console, or one already.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

/// Hands freed heap pages back to the system.
pub fn give_back_memory() {
    /// HEAP_OPTIMIZE_RESOURCES_INFORMATION
    #[repr(C)]
    struct Optimize {
        version: u32,
        flags: u32,
    }
    let how = Optimize { version: 1, flags: 0 };
    // SAFETY: without a heap this means all of them, and `how` is what it asks for.
    unsafe {
        HeapSetInformation(null_mut(), HeapOptimizeResources, (&raw const how).cast(), size_of::<Optimize>());
        HeapCompact(GetProcessHeap(), 0);
    }
}

/// Lets go of the memory of data in the program file. It is read from there again
/// when it is needed.
pub fn let_go(data: &'static [u8]) {
    // SAFETY: unlocking what was never locked takes it out of the working set and
    // changes nothing else. It says that it failed then.
    unsafe { VirtualUnlock(data.as_ptr().cast(), data.len()) };
}

/// How much of a processor this program has used, in milliseconds.
pub fn cpu() -> f64 {
    let mut t = [FILETIME::default(); 4];
    let [made, over, system, own] = &mut t;
    // SAFETY: this process, and valid places for the results.
    unsafe { GetProcessTimes(GetCurrentProcess(), made, over, system, own) };
    let ms = |t: &FILETIME| (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) as f64 / 1e4;
    ms(&t[2]) + ms(&t[3])
}

/// Seconds between 1601, where Windows begins to count, and 1970.
const EPOCH: i64 = 11_644_473_600;

/// Local (day number, hour, minute, day, month 0-11, year).
pub fn local(secs: i64) -> (i64, i32, i32, i32, usize, i32) {
    let ticks = |s: i64| (s + EPOCH).max(0) as u64 * 10_000_000;
    let t = ticks(secs);
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let mut back = FILETIME::default();
    // SAFETY: plain data in and out.
    unsafe {
        FileTimeToSystemTime(&FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 }, &mut utc);
        if SystemTimeToTzSpecificLocalTimeEx(null(), &utc, &mut here) == 0 {
            here = utc;
        }
        SystemTimeToFileTime(&here, &mut back);
    }
    let t = u64::from(back.dwHighDateTime) << 32 | u64::from(back.dwLowDateTime);
    let day = (t as i64 / 10_000_000 - EPOCH).div_euclid(86400);
    let month = i32::from(here.wMonth).clamp(1, 12) as usize - 1;
    (day, here.wHour.into(), here.wMinute.into(), here.wDay.into(), month, here.wYear.into())
}

// ---- files ----

fn app_data(var: &str, fallback: &str) -> PathBuf {
    // Tests can't get at anyone's own files, not even by mistake. No name can have a "<" in it.
    if cfg!(test) {
        return PathBuf::from("<nowhere>");
    }
    let base = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = || PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("AppData").join(fallback);
    base.unwrap_or_else(home).join("nyxr")
}
pub fn config_dir() -> PathBuf {
    app_data("APPDATA", "Roaming")
}
pub fn cache_dir() -> PathBuf {
    app_data("LOCALAPPDATA", "Local")
}

/// Who runs this, as Windows writes it: S-1-5-21-...
fn user() -> std::io::Result<String> {
    let bad = std::io::Error::last_os_error;
    // SAFETY: every pointer is valid for its call, and what is opened is closed.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(bad());
        }
        // A TOKEN_USER with its SID behind it. u64 so that it lies right.
        let (mut buf, mut n) = ([0u64; 32], 0);
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut n);
        let failed = bad();
        CloseHandle(token);
        if ok == 0 {
            return Err(failed);
        }
        let mut s = null_mut();
        if ConvertSidToStringSidW((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut s) == 0 {
            return Err(bad());
        }
        let sid = text(s);
        LocalFree(s.cast());
        Ok(sid)
    }
}

/// Move a program without ever overwriting another copy.
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    // SAFETY: both paths are zero-terminated and live through the call.
    if unsafe { MoveFileW(wide(from).as_ptr(), wide(to).as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Makes a folder. Those in a person's AppData are closed to others already.
pub fn own_dir(d: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(d)
}
pub fn close_dir(_: &Path) {}

/// Makes a new file that only this person can read. What the folder allows others
/// doesn't count for it.
pub fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::io::FromRawHandle;
    // P: nothing from the folder. A, FA: allow everything, to one.
    let rules = wide(format!("D:P(A;;FA;;;{})", user()?));
    let path = wide(path);
    // SAFETY: texts that end with zero and valid places for the results.
    unsafe {
        let mut desc = null_mut();
        let made = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rules.as_ptr(),
            SDDL_REVISION_1,
            &mut desc,
            null_mut(),
        );
        if made == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let sec = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: desc,
            bInheritHandle: 0,
        };
        // Without this it could not be renamed while it is open.
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let f = CreateFileW(path.as_ptr(), GENERIC_WRITE, share, &sec, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, null_mut());
        let failed = std::io::Error::last_os_error();
        LocalFree(desc);
        if f == INVALID_HANDLE_VALUE {
            return Err(failed);
        }
        Ok(std::fs::File::from_raw_handle(f))
    }
}

// ---- waiting ----

pub type Watched = WSAPOLLFD;
pub type Fd = SOCKET;

/// The other end can't see that this one closes, so it is told.
impl Drop for Wake {
    fn drop(&mut self) {
        let _ = self.0.send(&[1]);
    }
}

/// Wakes a thread that waits for its sockets. Windows can only wait for sockets
/// together with other sockets, so this is a pair of them that talk to nobody else.
pub struct Wake(std::net::UdpSocket);

impl Wake {
    /// The two ends: one to ring, one to wait for.
    pub fn pair() -> std::io::Result<(Wake, Wake)> {
        use std::net::{Ipv4Addr, UdpSocket};
        let one = || UdpSocket::bind((Ipv4Addr::LOCALHOST, 0));
        let (a, b) = (one()?, one()?);
        a.connect(b.local_addr()?)?;
        b.connect(a.local_addr()?)?;
        a.set_nonblocking(true)?;
        b.set_nonblocking(true)?;
        Ok((Wake(a), Wake(b)))
    }
    pub fn again(&self) -> std::io::Result<Wake> {
        self.0.try_clone().map(Wake)
    }
    pub fn ring(&self) {
        let _ = self.0.send(&[0]);
    }
    /// Forgets the rings. Says whether the other end is gone.
    pub fn drain(&self) -> bool {
        let (mut sink, mut gone) = ([0; 8], false);
        while self.0.recv(&mut sink).is_ok() {
            gone |= sink[0] == 1;
        }
        gone
    }
    pub fn watch(&self) -> Watched {
        watch(raw(&self.0), false)
    }
}

/// Makes room for packets that come all at once, as those of a large picture do.
pub fn room(s: &impl AsRawSocket, bytes: i32) {
    let size = std::mem::size_of_val(&bytes) as i32;
    // SAFETY: an open socket and a valid int. If the system says no, less fits.
    unsafe { setsockopt(s.as_raw_socket() as SOCKET, SOL_SOCKET, SO_RCVBUF, (&raw const bytes).cast(), size) };
}
pub fn raw(s: &impl AsRawSocket) -> Fd {
    s.as_raw_socket() as Fd
}
/// Waits for something to read, and if `out` for room to write.
pub fn watch(fd: Fd, out: bool) -> Watched {
    WSAPOLLFD { fd, events: POLLRDNORM | if out { POLLWRNORM } else { 0 }, revents: 0 }
}
pub fn poll(fds: &mut [Watched], timeout: Duration) {
    let ms = timeout.as_millis().min(i32::MAX as u128 - 1) as i32 + 1;
    // SAFETY: fds is a valid, exclusively borrowed slice for the call.
    if unsafe { WSAPoll(fds.as_mut_ptr(), fds.len() as u32, ms) } < 0 {
        // Never spin when a socket is no good.
        std::thread::sleep(timeout.min(Duration::from_millis(100)));
    }
}

// ---- the desktop ----

pub fn open_url(u: &str) {
    let u = wide(u);
    crate::net::spawn("open", move || {
        let _com = super::com::Com::start();
        // SAFETY: texts that end with zero, alive during the call.
        unsafe { ShellExecuteW(null_mut(), wide("open").as_ptr(), u.as_ptr(), null(), null(), SW_SHOWNORMAL) };
    });
}

/// Plays a video in mpv. False when there is no mpv.
pub fn mpv(u: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(mpv) = std::env::split_paths(&path).map(|d| d.join("mpv.exe")).find(|p| p.is_absolute() && p.is_file())
    else {
        return false;
    };
    const NO_CONSOLE: u32 = 0x0800_0000;
    let mut c = std::process::Command::new(mpv);
    c.args(["--force-window=immediate", "--", u]).creation_flags(NO_CONSOLE);
    c.spawn().is_ok()
}

/// A window that is never seen, for what Windows only tells windows.
pub struct Hidden(pub HWND);

impl Hidden {
    pub fn new() -> Option<Hidden> {
        // SAFETY: a class that always exists, and no parent but the one for such windows.
        let w = unsafe {
            let none = null();
            let class = wide("STATIC");
            CreateWindowExW(0, class.as_ptr(), none, 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), null_mut(), null())
        };
        (!w.is_null()).then_some(Hidden(w))
    }
}
impl Drop for Hidden {
    fn drop(&mut self) {
        // SAFETY: made by this thread, and closed once.
        unsafe { DestroyWindow(self.0) };
    }
}

/// Puts text into a field of fixed size, cut if it must be.
fn fill(to: &mut [u16], s: &str) {
    let mut at = 0;
    for c in s.chars() {
        // The last place stays zero.
        if at + c.len_utf16() >= to.len() {
            break;
        }
        at += c.encode_utf16(&mut to[at..]).len();
    }
}

const TOLD: u32 = WM_APP + 1;
static BALLOONS: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

pub fn clear_notifications() {
    for w in BALLOONS.lock().unwrap().drain(..) {
        // SAFETY: the worker keeps this window until it removes it from the list.
        unsafe {
            PostMessageW(w as HWND, TOLD, 0, NIN_BALLOONHIDE as isize);
        }
    }
}

/// Hears from the notification and keeps it with the window: 1 for a click, 2 when
/// it is gone.
unsafe extern "system" fn hear(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == TOLD && GetWindowLongPtrW(w, GWLP_USERDATA) == 0 {
        match lp as u32 {
            NIN_BALLOONUSERCLICK | WM_LBUTTONUP => drop(SetWindowLongPtrW(w, GWLP_USERDATA, 1)),
            NIN_BALLOONTIMEOUT | NIN_BALLOONHIDE => drop(SetWindowLongPtrW(w, GWLP_USERDATA, 2)),
            _ => {}
        }
    }
    DefWindowProcW(w, m, wp, lp)
}

/// The shell reports presentation, full-screen, locked and quiet states.
pub fn quiet() -> bool {
    let mut state = QUNS_ACCEPTS_NOTIFICATIONS;
    // SAFETY: a writable QUERY_USER_NOTIFICATION_STATE for the duration of the call.
    let result = unsafe { SHQueryUserNotificationState(&mut state) };
    result >= 0
        && matches!(
            state,
            QUNS_NOT_PRESENT | QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE | QUNS_QUIET_TIME
        )
}

/// Shows a notification until it is gone. Windows only shows
/// them for programs with an icon next to the clock, so there is one meanwhile.
pub fn notify(title: &str, body: &str, notice: Notice, _click: bool, _: bool) -> Option<crate::net::Ev> {
    let win = Hidden::new()?;
    // SAFETY: plain data, a window of this thread, and a message loop for it.
    unsafe {
        SetWindowLongPtrW(win.0, GWLP_WNDPROC, hear as *const () as isize);
        let mut n: NOTIFYICONDATAW = std::mem::zeroed();
        n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        n.hWnd = win.0;
        n.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_INFO;
        n.uCallbackMessage = TOLD;
        n.hIcon = LoadIconW(GetModuleHandleW(null()), ICON as _);
        n.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_RESPECT_QUIET_TIME | NIIF_NOSOUND;
        n.hBalloonIcon = n.hIcon;
        fill(&mut n.szTip, "nyxr");
        fill(&mut n.szInfoTitle, title);
        // Without a text there would be no notification at all.
        fill(&mut n.szInfo, if body.is_empty() { " " } else { body });
        if Shell_NotifyIconW(NIM_ADD, &n) == 0 {
            return None;
        }
        BALLOONS.lock().unwrap().push(win.0 as usize);
        let until = Instant::now() + Duration::from_secs(30);
        while GetWindowLongPtrW(win.0, GWLP_USERDATA) == 0 {
            let left = until.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0 || MsgWaitForMultipleObjects(0, null(), 0, left, QS_ALLINPUT) != WAIT_OBJECT_0 {
                break;
            }
            let mut m = MSG::default();
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&m);
            }
        }
        BALLOONS.lock().unwrap().retain(|&w| w != win.0 as usize);
        Shell_NotifyIconW(NIM_DELETE, &n);
        (GetWindowLongPtrW(win.0, GWLP_USERDATA) == 1).then_some(crate::net::Ev::Notice(notice))
    }
}

/// Where late clicks go. Here `notify` waits for them.
pub fn hear_clicks(_: crate::net::Tx) {}

/// For what goes wrong before there is a window.
pub fn complain(msg: &str) {
    eprintln!("nyxr: {msg}");
    // SAFETY: texts that end with zero, alive during the call.
    unsafe { MessageBoxW(null_mut(), wide(msg).as_ptr(), wide("nyxr").as_ptr(), MB_OK | MB_ICONERROR) };
}

/// The icon in the program file. build.rs puts it there.
const ICON: u16 = 1;

/// What only this system knows about a window.
pub fn dress(a: winit::window::WindowAttributes, dark: bool) -> winit::window::WindowAttributes {
    use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
    let icon = |size: u32| winit::window::Icon::from_resource(ICON, Some((size, size).into())).ok();
    // An explicit choice at creation keeps WM_SETTINGCHANGE from replacing
    // the app's title bar theme with the system preference.
    let theme = if dark { winit::window::Theme::Dark } else { winit::window::Theme::Light };
    a.with_theme(Some(theme)).with_window_icon(icon(32)).with_taskbar_icon(icon(256)).with_drag_and_drop(true)
}
/// Brings the window to the front, also when it is put away.
pub fn raise(w: &winit::window::Window) {
    w.set_minimized(false);
    w.focus_window();
}

// ---- fonts ----

/// Lets fonts that come with Windows answer to the names in the themes, where the
/// real ones aren't installed.
pub fn stand_ins(db: &mut cosmic_text::fontdb::Database) {
    const FOR: [(&str, &[&str]); 5] = [
        ("Noto Color Emoji", &["Segoe UI Emoji"]),
        ("Noto Sans", &["Segoe UI"]),
        ("IBM Plex Mono", &["Consolas", "Courier New"]),
        ("Space Mono", &["Consolas", "Courier New"]),
        ("PxPlus IBM VGA 8x16", &["Consolas", "Courier New"]),
    ];
    super::replace(db, &FOR);
}

/// What fonts for a region of Chinese, Japanese or Korean are called.
pub fn cjk(region: &str) -> Vec<String> {
    let own: &[&str] = match region {
        "JP" => &["Yu Gothic UI", "Yu Gothic", "MS Gothic"],
        "KR" => &["Malgun Gothic"],
        "TC" | "HK" => &["Microsoft JhengHei UI", "Microsoft JhengHei"],
        _ => &["Microsoft YaHei UI", "Microsoft YaHei", "SimSun"],
    };
    own.iter()
        .map(|s| s.to_string())
        .chain([format!("Noto Sans CJK {region}"), format!("Noto Sans {region}")])
        .collect()
}

// ---- calls ----

/// Opus is part of the program here, so there is nothing to look for but that.
pub fn library(names: &[&str], what: &str) -> Result<*mut c_void, String> {
    if names[0].starts_with("libopus") {
        return Ok(null_mut());
    }
    Err(format!("{what} is not part of nyxr for Windows"))
}

/// Everyone a file allows anything, as Windows writes them.
#[cfg(test)]
pub fn readers(path: &Path) -> Vec<String> {
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
    // SAFETY: a text that ends with zero and valid places for the results.
    let rules = unsafe {
        let (mut desc, mut s) = (null_mut(), null_mut());
        let path = wide(path);
        let (kind, what, none) = (SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut());
        let e = GetNamedSecurityInfoW(path.as_ptr(), kind, what, none, none, null_mut(), null_mut(), &mut desc);
        assert_eq!(e, 0);
        ConvertSecurityDescriptorToStringSecurityDescriptorW(desc, SDDL_REVISION_1, what, &mut s, null_mut());
        LocalFree(desc);
        let rules = text(s);
        LocalFree(s.cast());
        rules
    };
    // D:P(A;;FA;;;S-1-5-21-...)
    let who = rules.split(')').filter_map(|r| r.rsplit_once(';')).map(|r| r.1.to_string());
    // Windows itself can read everything, and Wine always says so.
    who.filter(|w| w != "SY").collect()
}

#[test]
fn the_window_accepts_files_from_explorer() {
    // winit keeps the platform options private. Inspect them without creating a window.
    use winit::window::{Theme, Window};
    for (dark, theme) in [(true, Theme::Dark), (false, Theme::Light)] {
        let attrs = dress(Window::default_attributes(), dark);
        assert!(format!("{attrs:?}").contains("drag_and_drop: true"));
        assert_eq!(attrs.preferred_theme, Some(theme));
    }
}
