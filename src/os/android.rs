//! Android: a small class in Java, `android/`, does what only Java can.

use super::unix::dlopen;
use crate::calls::Device;
use crate::net::{Clip, Ev, Tx};
use crate::notify::Notice;
use jni::objects::{JByteArray, JClass, JValue};
use jni::refs::Global;
use jni::sys::jint;
use jni::{jni_sig, jni_str, EnvUnowned, JavaVM};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use winit::platform::android::activity::AndroidApp;
use zeroize::Zeroizing;

mod look;
pub use look::*;

pub const NAME: &str = "Android";

static APP: OnceLock<AndroidApp> = OnceLock::new();
static MAIN: OnceLock<Global<JClass<'static>>> = OnceLock::new();
static TX: Mutex<Option<Tx>> = Mutex::new(None);

/// What Java tells.
pub enum Told {
    /// What the bars of the system and the keyboard cover, at the top and at the bottom,
    /// and whether the keyboard is there.
    Covers(i32, i32, bool),
    /// The field should say this, with the cursor and the start of the selection. The last
    /// number is counted up with every change.
    Field(Zeroizing<String>, usize, usize, i32),
    /// The key of the keyboard that sends.
    Enter,
    Frame,
    Edges(i32, i32, f32),
}

/// What Java is asked for, by the numbers it knows.
#[derive(Clone, Copy)]
enum Ask {
    Open = 1,
    Copy = 2,
    Paste = 3,
    Keyboard = 4,
    Field = 5,
    Bars = 6,
    Leave = 7,
    Say = 8,
    System = 9,
    Frame = 60,
    Haptic = 61,
    Select = 62,
}

#[no_mangle]
fn android_main(app: AndroidApp) {
    let home = app.internal_data_path().unwrap_or_default();
    // SAFETY: nothing else of ours runs yet that reads these.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("TMPDIR", cache_dir_in(&home));
    }
    let _ = std::fs::create_dir_all(cache_dir_in(&home));
    std::panic::set_hook(Box::new(|p| complain(&p.to_string())));
    if APP.set(app).is_err() {
        // The window was closed for good and opened again, and the first one never ends.
        std::process::exit(0);
    }
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    crate::window::run(String::new(), false);
    std::process::exit(0);
}

pub fn app() -> AndroidApp {
    APP.get().expect("started by Android").clone()
}

/// Where Java's news go from here on.
pub fn listen(tx: Tx) {
    *TX.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    // It may have told something before anyone listened.
    ask(Ask::System, &[], 1, 0, 0);
}

fn tell(t: Told) {
    if let Some(tx) = &*TX.lock().unwrap_or_else(|e| e.into_inner()) {
        tx(Ev::Android(t));
    }
}

fn ask(what: Ask, data: &[u8], a: i32, b: i32, c: i32) -> Option<Vec<u8>> {
    let main = MAIN.get()?;
    let vm = JavaVM::singleton().ok()?;
    let got = vm.attach_current_thread(|env| -> jni::errors::Result<Option<Vec<u8>>> {
        let data = env.byte_array_from_slice(data)?;
        let args = [JValue::Int(what as i32), JValue::Object(&data), JValue::Int(a), JValue::Int(b), JValue::Int(c)];
        let got = env.call_static_method(main, jni_str!("asked"), jni_sig!("(I[BIII)[B"), &args)?.l()?;
        if got.is_null() {
            return Ok(None);
        }
        let got = env.cast_local::<JByteArray>(got)?;
        env.convert_byte_array(&got).map(Some)
    });
    got.ok()?
}

/// Java's class, before anything else.
#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Main_hello<'a>(mut env: EnvUnowned<'a>, class: JClass<'a>) {
    let _ = env
        .with_env(|env| -> jni::errors::Result<()> {
            let _ = MAIN.set(env.new_global_ref(class)?);
            Ok(())
        })
        .into_outcome();
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Main_covers<'a>(
    _: EnvUnowned<'a>,
    _: JClass<'a>,
    top: jint,
    foot: jint,
    keys: jni::sys::jboolean,
) {
    tell(Told::Covers(top, foot, keys));
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Main_enter<'a>(_: EnvUnowned<'a>, _: JClass<'a>) {
    tell(Told::Enter);
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Main_field<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    text: JByteArray<'a>,
    at: jint,
    from: jint,
    count: jint,
) {
    let _ = env
        .with_env(|env| -> jni::errors::Result<()> {
            let bytes = Zeroizing::new(env.convert_byte_array(&text)?);
            let text = Zeroizing::new(String::from_utf8_lossy(&bytes).into_owned());
            let (at, from) = (bytes_in(&text, at), bytes_in(&text, from));
            tell(Told::Field(text, at, from, count));
            Ok(())
        })
        .into_outcome();
}

/// Java counts in UTF-16.
fn bytes_in(s: &str, units: i32) -> usize {
    let mut left = units.max(0) as usize;
    for (i, c) in s.char_indices() {
        if left < c.len_utf16() {
            return i;
        }
        left -= c.len_utf16();
    }
    s.len()
}

fn units_in(s: &str, bytes: usize) -> i32 {
    s[..bytes].encode_utf16().count() as i32
}

// ---- the keyboard ----

/// Shows or hides it. Without `text` the field takes keys only, such as one for a password.
pub fn keyboard(show: bool, text: bool, lines: bool) {
    ask(Ask::Keyboard, &[], show as i32, text as i32, lines as i32);
}

/// The field changed other than by the keyboard. `count` is the last change of the
/// keyboard's that this knows of.
pub fn field(text: &str, at: usize, from: usize, count: i32) {
    ask(Ask::Field, text.as_bytes(), units_in(text, at), units_in(text, from), count);
}

// ---- the program ----

/// How the bars of the system look over ours.
pub fn bars(top: bool, foot: bool) {
    ask(Ask::Bars, &[], top as i32, foot as i32, 0);
}

/// Back to where the person came from. nyxr stays.
pub fn leave() {
    ask(Ask::Leave, &[], 0, 0, 0);
}

pub fn system() -> String {
    let got = ask(Ask::System, &[], 0, 0, 0).unwrap_or_default();
    format!("Android {}", String::from_utf8_lossy(&got))
}

/// Hands freed heap pages back to the system.
pub fn give_back_memory() {
    extern "C" {
        fn mallopt(what: i32, value: i32) -> i32;
    }
    const PURGE: i32 = -101;
    // SAFETY: part of Android's C library since version 8, and takes any numbers.
    unsafe { mallopt(PURGE, 0) };
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}
fn cache_dir_in(home: &std::path::Path) -> PathBuf {
    home.parent().unwrap_or(home).join("cache")
}
pub fn config_dir() -> PathBuf {
    home().join("nyxr")
}
pub fn cache_dir() -> PathBuf {
    cache_dir_in(&home()).join("nyxr")
}

pub fn open_url(u: &str) {
    ask(Ask::Open, u.as_bytes(), 0, 0, 0);
}

pub fn mpv(_: &str) -> bool {
    false
}

pub fn copy(s: &str) {
    ask(Ask::Copy, s.as_bytes(), 0, 0, 0);
}

pub fn copy_picture(_: Vec<u8>) -> Result<(), &'static str> {
    Err("nyxr can't copy pictures on Android yet.")
}

pub fn private_text() -> Option<Zeroizing<String>> {
    let got = Zeroizing::new(ask(Ask::Paste, &[], 0, 0, 0)?);
    Some(Zeroizing::new(std::str::from_utf8(&got).ok().filter(|s| s.len() <= 1024)?.to_owned()))
}

pub fn paste(tx: &Tx) {
    if let Some(got) = ask(Ask::Paste, &[], 0, 0, 0) {
        tx(Ev::Clipboard(Clip::Text(String::from_utf8_lossy(&got).into_owned())));
    }
}

pub fn pick(_: bool) -> Result<Vec<PathBuf>, String> {
    Err("nyxr can't attach files on Android yet.".into())
}

// ---- notifications ----

pub fn quiet() -> bool {
    true
}
pub fn notify(_: &str, _: &str, _: Notice, _: bool, _: bool) -> Option<Ev> {
    None
}
pub fn hear_clicks(_: Tx) {}
pub fn clear_notifications() {}

pub fn complain(msg: &str) {
    ask(Ask::Say, msg.as_bytes(), 0, 0, 0);
}

pub fn dress(a: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    a
}
pub fn raise(_: &winit::window::Window) {}

// ---- fonts ----

/// Android's own fonts, which nothing else finds.
pub fn stand_ins(db: &mut cosmic_text::fontdb::Database) {
    db.load_fonts_dir("/system/fonts");
    super::replace(
        db,
        &[
            ("Noto Sans", &["Roboto"]),
            ("IBM Plex Mono", &["Droid Sans Mono"]),
            ("Space Mono", &["Droid Sans Mono"]),
            ("PxPlus IBM VGA 8x16", &["Droid Sans Mono"]),
            ("DejaVu Sans Mono", &["Droid Sans Mono"]),
            ("Courier Prime", &["Cutive Mono", "Droid Sans Mono"]),
            ("Roboto Condensed", &["Roboto"]),
        ],
    );
}

pub fn cjk(region: &str) -> Vec<String> {
    ["Noto Sans CJK", "Noto Serif CJK"].map(|f| format!("{f} {region}")).into()
}

// ---- calls ----

pub fn library(names: &[&str], what: &str) -> Result<*mut c_void, String> {
    dlopen(names, what)
}

pub fn devices() -> Vec<Device> {
    vec![]
}

pub struct Sound;

impl Sound {
    pub fn open(_: bool, _: &str) -> Result<Sound, String> {
        Err("nyxr can't use sound on Android yet.".into())
    }
    pub fn read(&mut self, _: &mut [f32]) -> bool {
        false
    }
    pub fn write(&mut self, _: &[f32]) -> bool {
        false
    }
}
