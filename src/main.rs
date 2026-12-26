//! nyxr: a small native client for Fluxer.

// Without this, Windows opens a console next to the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod admin;
mod age;
mod app;
mod ask;
mod attach;
mod audience;
mod audio;
mod bookmarks;
mod calls;
mod canvas;
mod compose;
mod counts;
mod denoise;
mod devices;
mod direct;
#[cfg(target_os = "linux")]
mod dnd;
mod echo;
mod film;
mod find;
mod folders;
mod format;
mod forward;
mod friends;
mod gift;
mod group;
mod haul;
mod here;
mod icons;
mod images;
mod inbox;
mod join;
mod judge;
mod jump;
mod keep;
mod keyboard;
mod keys;
mod links;
mod log;
mod maker;
mod mark;
mod me;
mod mention;
mod model;
mod motion;
mod moving;
mod net;
mod notes;
mod notify;
mod order;
mod os;
mod pins;
mod polls;
mod prefs;
mod quick;
mod recent;
mod reply;
mod report;
mod save;
mod script;
mod server;
mod shorthand;
mod slash;
mod snippet;
mod sounds;
mod stage;
mod stickers;
mod streamer;
mod switcher;
mod syntax;
mod system;
mod tabs;
mod talk;
mod text;
mod theme;
mod threads;
mod tint;
mod tips;
mod updates;
mod upload;
mod view;
mod voice;
mod watch;
mod webhooks;
mod window;

use net::{Ev, Tx};
pub use os::{cache_dir, config_dir, give_back_memory, local};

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

fn web(u: &str) -> bool {
    u.starts_with("https://") || u.starts_with("http://")
}

/// Only web links are ever opened, never files or other schemes.
pub fn open_url(u: &str) {
    if web(u) {
        os::open_url(u);
    }
}

/// Open externally on request or when the built-in player cannot decode a file.
pub fn play(u: &str) {
    if web(u) && !os::mpv(u) {
        os::open_url(u);
    }
}

pub fn copy(s: &str) {
    let s = s.to_string();
    net::spawn("copy", move || os::copy(&s));
}

pub fn paste(tx: Tx) {
    net::spawn("paste", move || os::paste(&tx));
}

pub fn pick_files(tx: Tx, many: bool, to: Option<attach::Picked>) {
    net::spawn("files", move || match os::pick(many) {
        Ok(paths) => attach::read_picked(&paths, &tx, to),
        Err(e) => tx(Ev::Failed(e)),
    });
}

fn main() {
    os::start();
    // ring needs far less memory than the default provider.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => window::run(String::new(), false),
        Some("--login") if args.len() == 1 => window::run(String::new(), true),
        Some(url) if args.len() == 1 && os::instance::link(url) => window::run(url.into(), false),
        Some("--script") if args.len() == 2 => script::run(&args[1]),
        Some("--formats") => println!("{}", voice::look().iter().map(|c| c.name()).collect::<Vec<_>>().join(" ")),
        Some("--version") => println!("nyxr {}", env!("CARGO_PKG_VERSION")),
        _ => println!(
            "Usage: nyxr [--version | fluxer://channels/...]\n\nSettings and themes live in {}",
            config_dir().display()
        ),
    }
}
