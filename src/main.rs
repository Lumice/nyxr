//! nyxr: a small native client for Fluxer.

mod admin;
mod app;
mod ask;
mod calls;
mod canvas;
mod denoise;
mod devices;
mod echo;
mod folders;
mod friends;
mod group;
mod here;
mod icons;
mod images;
mod inbox;
mod join;
mod keep;
mod keys;
mod links;
mod log;
mod maker;
mod me;
mod model;
mod motion;
mod net;
mod notes;
mod notify;
mod order;
mod prefs;
mod script;
mod server;
mod sounds;
mod stage;
mod streamer;
mod talk;
mod text;
mod theme;
mod threads;
mod tint;
mod tips;
mod view;
mod voice;
mod webhooks;
mod window;

use net::{Clip, Ev, Tx};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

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

/// Hands freed heap pages back to the system.
pub fn give_back_memory() {
    // SAFETY: malloc_trim has no preconditions.
    unsafe { libc::malloc_trim(0) };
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
        let mut c = Command::new("xdg-open");
        c.arg(u);
        detach(c);
    }
}

/// Videos play in mpv when it is there, so no video code lives in here.
pub fn play(u: &str) {
    if !web(u) {
        return;
    }
    let mpv = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("mpv").is_file()));
    if mpv {
        let mut c = Command::new("mpv");
        c.args(["--force-window=immediate", "--", u]);
        detach(c);
    } else {
        open_url(u);
    }
}

pub fn copy(s: &str) {
    let s = s.to_string();
    net::spawn("copy", move || {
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
        let run = |args: &[&str]| Command::new("wl-paste").args(args).stderr(Stdio::null()).output().map(|o| o.stdout);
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
    });
}

/// Uses whichever desktop file dialog is installed.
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
                let path = PathBuf::from(p);
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match std::fs::metadata(&path) {
                    Ok(m) if m.len() > 100 << 20 => tx(Ev::Failed(format!("{name} is over 100 MB"))),
                    _ => match std::fs::read(&path) {
                        Ok(data) => tx(to(name, data)),
                        Err(e) => tx(Ev::Failed(format!("{name}: {e}"))),
                    },
                }
            }
            return;
        }
        tx(Ev::Failed("Attaching files needs kdialog or zenity installed.".into()));
    });
}

fn main() {
    // Few arenas and a fixed mmap threshold keep freed memory from lingering.
    // SAFETY: called before any other thread exists.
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
