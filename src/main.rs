//! nyxr: a small native client for Fluxer.

// Without this, Windows opens a console next to the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// What only `--script` uses.
#![cfg_attr(target_os = "android", allow(dead_code))]

mod accounts;
mod admin;
mod age;
mod app;
mod ask;
mod attach;
mod audience;
mod audio;
mod band;
mod bars;
mod beside;
mod bookmarks;
mod calls;
mod canvas;
mod colr;
mod compose;
mod counts;
mod denoise;
mod devices;
mod direct;
#[cfg(target_os = "linux")]
mod dnd;
mod echo;
mod express;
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
mod instance;
mod join;
mod judge;
mod jump;
mod keep;
mod keyboard;
mod keys;
mod line;
mod links;
mod log;
mod maker;
mod mark;
mod me;
mod mention;
mod menus;
mod model;
mod modview;
mod motion;
mod moving;
mod named;
mod net;
mod notes;
mod notices;
mod notify;
mod order;
mod os;
mod parked;
mod pins;
mod polls;
mod prefs;
mod quick;
mod recent;
mod reply;
mod report;
mod save;
mod script;
mod sendtr;
mod server;
mod shelf;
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
mod textmenu;
mod theme;
mod threads;
mod tint;
mod tips;
mod touch;
mod trace;
mod translate;
mod trouble;
mod undo;
mod updates;
mod upload;
mod view;
mod voice;
mod watch;
mod webhooks;
mod window;

use net::Tx;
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
    #[cfg(target_os = "android")]
    net::spawn("files", move || os::pick(many, &tx, to));
    #[cfg(not(target_os = "android"))]
    net::spawn("files", move || match os::pick(many) {
        Ok(paths) => attach::read_picked(&paths, &tx, to),
        Err(e) => tx(net::Ev::Failed(e)),
    });
}

#[cfg(not(target_os = "android"))]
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
