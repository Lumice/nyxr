//! nyxr: a small native client for Fluxer.

mod admin;
mod app;
mod ask;
mod calls;
mod canvas;
mod denoise;
mod echo;
mod friends;
mod images;
mod log;
#[cfg(target_os = "macos")]
mod mac;
mod me;
mod model;
mod net;
mod order;
mod prefs;
mod script;
mod text;
mod theme;
mod threads;
mod tips;
mod view;
mod voice;
mod window;

#[cfg(not(target_os = "macos"))]
use net::Clip;
use net::{Ev, Tx};
#[cfg(not(target_os = "macos"))]
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn xdg(var: &str, fallback: &str) -> PathBuf {
    let base = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute());
    base.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback)).join("nyxr")
}
pub fn config_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    return xdg("XDG_CONFIG_HOME", "Library/Application Support");
    #[cfg(not(target_os = "macos"))]
    xdg("XDG_CONFIG_HOME", ".config")
}
pub fn cache_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    return xdg("XDG_CACHE_HOME", "Library/Caches");
    #[cfg(not(target_os = "macos"))]
    xdg("XDG_CACHE_HOME", ".cache")
}

pub fn platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        std::env::consts::OS
    }
}

pub fn primary_key_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

/// Hands freed heap pages back to the system.
pub fn give_back_memory() {
    // SAFETY: malloc_trim has no preconditions.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::malloc_trim(0)
    };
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

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}
pub fn clock(secs: i64) -> String {
    let l = local(secs);
    format!("{:02}:{:02}", l.1, l.2)
}
/// The time of day of a moment that is already shifted to its time zone.
pub fn utc_clock(secs: i64) -> String {
    let m = secs.rem_euclid(86400) / 60;
    format!("{:02}:{:02}", m / 60, m % 60)
}
pub fn date(secs: i64) -> String {
    let l = local(secs);
    format!("{} {} {}", l.3, MONTHS[l.4], l.5)
}
pub fn day_name(secs: i64) -> String {
    let (l, today) = (local(secs), local(now()));
    match today.0 - l.0 {
        0 => "today".into(),
        1 => "yesterday".into(),
        _ => date(secs),
    }
}
/// A short moment: the time today, the day otherwise.
pub fn when(secs: i64) -> String {
    match day_name(secs).as_str() {
        "today" => clock(secs),
        d => d.into(),
    }
}
pub fn full_time(secs: i64) -> String {
    let l = local(secs);
    format!("{} {} {}, {:02}:{:02}", l.3, MONTHS[l.4], l.5, l.1, l.2)
}

fn detach(mut c: Command) {
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(mut child) = c.spawn() {
        net::spawn("wait", move || {
            let _ = child.wait();
        });
    }
}

fn web(u: &str) -> bool {
    u.starts_with("https://") || u.starts_with("http://")
}

/// Only web links are ever opened, never files or other schemes.
pub fn open_url(u: &str) {
    if web(u) {
        let mut c = Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
        c.arg(u);
        detach(c);
    }
}

/// Videos play in mpv when it is there, so no video code lives in here.
pub fn play(u: &str) {
    if !web(u) {
        return;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    // An app started from the Dock doesn't get Homebrew's folders.
    let brew = if cfg!(target_os = "macos") { &["/opt/homebrew/bin", "/usr/local/bin"][..] } else { &[] };
    let mut dirs = std::env::split_paths(&path).chain(brew.iter().map(PathBuf::from));
    if let Some(mpv) = dirs.find_map(|d| Some(d.join("mpv")).filter(|p| p.is_file())) {
        let mut c = Command::new(mpv);
        c.args(["--force-window=immediate", "--", u]);
        detach(c);
    } else {
        open_url(u);
    }
}

pub fn copy(s: &str) {
    let s = s.to_string();
    net::spawn("copy", move || {
        #[cfg(target_os = "macos")]
        mac::copy_text(&s);
        #[cfg(not(target_os = "macos"))]
        if let Ok(mut c) = Command::new("wl-copy").stdin(Stdio::piped()).stdout(Stdio::null()).spawn() {
            if let Some(mut i) = c.stdin.take() {
                let _ = i.write_all(s.as_bytes());
            }
            let _ = c.wait();
        }
    });
}

pub fn paste(tx: Tx) {
    net::spawn("paste", move || {
        #[cfg(target_os = "macos")]
        {
            let files = mac::copied_files();
            if files.is_empty() {
                mac::clipboard().into_iter().for_each(|clip| tx(Ev::Clipboard(clip)));
            }
            for f in files {
                read_file(&tx, f, |name, data| Ev::Clipboard(net::Clip::File { name, data }));
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let run =
                |args: &[&str]| Command::new("wl-paste").args(args).stderr(Stdio::null()).output().map(|o| o.stdout);
            let Ok(types) = run(&["-l"]) else {
                return tx(Ev::Failed("Pasting needs wl-clipboard installed.".into()));
            };
            let types = String::from_utf8_lossy(&types).into_owned();
            let has = |t: &str| types.lines().any(|l| l == t);
            if has("text/plain") || has("text/plain;charset=utf-8") || has("UTF8_STRING") {
                if let Ok(b) = run(&["-n", "-t", "text"]) {
                    tx(Ev::Clipboard(Clip::Text(String::from_utf8_lossy(&b).into_owned())));
                }
                return;
            }
            for (mime, name) in [
                ("image/png", "image.png"),
                ("image/jpeg", "image.jpg"),
                ("image/gif", "image.gif"),
                ("image/webp", "image.webp"),
            ] {
                if has(mime) {
                    if let Ok(data) = run(&["-t", mime]) {
                        tx(Ev::Clipboard(Clip::File { name: name.into(), data }));
                    }
                    return;
                }
            }
        }
    });
}

fn read_file(tx: &Tx, path: PathBuf, to: fn(String, Vec<u8>) -> Ev) {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match std::fs::metadata(&path) {
        Ok(m) if m.len() > 100 << 20 => tx(Ev::Failed(format!("{name} is over 100 MB"))),
        _ => match std::fs::read(&path) {
            Ok(data) => tx(to(name, data)),
            Err(e) => tx(Ev::Failed(format!("{name}: {e}"))),
        },
    }
}

#[cfg(target_os = "macos")]
pub fn pick_files(tx: Tx, many: bool, to: fn(String, Vec<u8>) -> Ev) {
    let failed = tx.clone();
    let read = move |paths: Vec<PathBuf>| {
        let tx = tx.clone();
        net::spawn("files", move || paths.into_iter().for_each(|p| read_file(&tx, p, to)));
    };
    if !mac::choose_files(many, read) {
        failed(Ev::Failed("Could not open the file dialog.".into()));
    }
}

/// Uses whichever desktop file dialog is installed.
#[cfg(not(target_os = "macos"))]
pub fn pick_files(tx: Tx, many: bool, to: fn(String, Vec<u8>) -> Ev) {
    net::spawn("files", move || {
        let tries: [(&str, &[&str]); 2] = [
            ("kdialog", &["--getopenfilename", ".", "--multiple", "--separate-output"]),
            ("zenity", &["--file-selection", "--multiple", "--separator=\n"]),
        ];
        for (prog, args) in tries {
            let args = args.iter().filter(|a| many || **a != "--multiple");
            let Ok(o) = Command::new(prog).args(args).stderr(Stdio::null()).output() else { continue };
            for p in String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.is_empty()) {
                read_file(&tx, p.into(), to);
            }
            return;
        }
        tx(Ev::Failed("Attaching files needs kdialog or zenity installed.".into()));
    });
}

fn main() {
    // Few arenas and a fixed mmap threshold keep freed memory from lingering.
    // SAFETY: called before any other thread exists.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 << 10);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 256 << 10);
    }
    // ring needs far less memory than the default provider.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => window::run(),
        Some("--script") if args.len() == 2 => script::run(&args[1]),
        Some("--version") => println!("nyxr {}", env!("CARGO_PKG_VERSION")),
        _ => println!("Usage: nyxr [--version]\n\nSettings and themes live in {}", config_dir().display()),
    }
}
