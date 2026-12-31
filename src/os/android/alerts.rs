//! Android owns the sounds, including Do Not Disturb and channel settings.
use super::{ask, Ask, Ev, JByteArray, JClass, Notice, Tx};
use crate::app::{App, Screen};
use jni::EnvUnowned;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

static RINGS: Mutex<Vec<(i32, Notice, std::time::Instant)>> = Mutex::new(Vec::new());

pub fn ringing(id: i32) -> Option<Notice> {
    let shown = SHOWN.lock().unwrap();
    let mut list = RINGS.lock().unwrap();
    let i = list
        .iter()
        .position(|(key, n, until)| *key == id && shown.contains(n) && *until > std::time::Instant::now())?;
    Some(list.swap_remove(i).1)
}

static STAY: AtomicBool = AtomicBool::new(true);
static CLICKS: OnceLock<Tx> = OnceLock::new();
static SHOWN: Mutex<Vec<Notice>> = Mutex::new(Vec::new());

fn yes(what: Ask, set: i32) -> bool {
    ask(what, &[], set, 0, 0).is_some_and(|s| s == [1])
}

pub fn quiet() -> bool {
    !yes(Ask::Allowed, 0)
}

pub fn stay() -> bool {
    STAY.load(Relaxed)
}

pub fn toggle_stay() {
    STAY.store(yes(Ask::Stay, i32::from(!stay())), Relaxed);
}

pub fn alert_settings() {
    ask(Ask::Settings, &[], 0, 0, 0);
}

pub fn signed_in(signed: bool, notify: bool) {
    ask(Ask::Signed, &[], signed as i32, notify as i32, 0);
}

fn tag(n: Notice) -> String {
    format!("{}/{}/{}/{}", n.server, n.account, n.chan, if n.message == 0 { "call" } else { "chat" })
}

pub fn notify(title: &str, body: &str, n: Notice, face: Option<(String, String)>, sound: bool) {
    if quiet() {
        return;
    }
    let tag = tag(n);
    let mut shown = SHOWN.lock().unwrap();
    shown.retain(|old| !old.same_chat(n));
    // Also forget messages dismissed in the shade, where Android limits the list.
    if shown.len() >= 64 {
        shown.remove(0);
    }
    shown.push(n);
    let call = n.message == 0 && n.chan != 0;
    let mut data = serde_json::to_vec(&(n.key(), tag, title, body, call, n.can_reply)).unwrap();
    let size = data.len();
    if let Some((origin, url)) = face {
        if let Some(bytes) = crate::images::cached(&origin, &url) {
            data.extend(bytes);
        }
    }
    let id = if call {
        static NEXT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);
        let id = NEXT.fetch_add(1, Relaxed);
        let mut list = RINGS.lock().unwrap();
        let now = std::time::Instant::now();
        list.retain(|(_, old, until)| !old.same_chat(n) && *until > now);
        list.push((id, n, now + std::time::Duration::from_secs(30)));
        id
    } else {
        0
    };
    ask(Ask::Post, &data, size as i32, sound as i32, id);
}

pub fn hear_clicks(tx: Tx) {
    STAY.store(yes(Ask::Stay, -1), Relaxed);
    let _ = CLICKS.set(tx);
    if let Some(data) = ask(Ask::Active, &[], 0, 0, 0) {
        let keys: Vec<String> = serde_json::from_slice(&data).unwrap_or_default();
        SHOWN.lock().unwrap().extend(keys.iter().filter_map(|s| Notice::parse(s)));
    }
    ask(Ask::Clicks, &[], 0, 0, 0);
}

pub fn clear_notifications() {
    SHOWN.lock().unwrap().clear();
    ask(Ask::Clear, &[], 0, 0, 0);
}

/// Check only chats with an outstanding notification, including after a fresh READY.
pub fn dismiss_read(a: &App) {
    SHOWN.lock().unwrap().retain(|n| {
        let here = a.screen == Screen::Main && a.ours(n);
        let d = if here { Some(&a.d) } else { a.beside.data(n) };
        let gone = !a.cfg.notify
            || a.cfg.streamer
            || n.chan != 0
                && match d {
                    Some(d) if d.me.id != 0 && n.message != 0 => d.read_to(n.chan) >= n.message,
                    Some(_) if here => a.voice.ring.as_ref().is_none_or(|r| r.0 != n.chan),
                    _ => a.screen == Screen::Main && a.cfg.accounts.whose(n).is_none(),
                };
        if gone {
            ask(Ask::Clear, tag(*n).as_bytes(), 0, 0, 0);
        }
        !gone
    });
}

pub fn end_ring(server: u128, account: u64, chan: u64) {
    let n = Notice { server, account, chan, ..Default::default() };
    SHOWN.lock().unwrap().retain(|old| !old.same_chat(n));
    ask(Ask::Clear, tag(n).as_bytes(), 0, 0, 0);
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Alerts_action<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    key: JByteArray<'a>,
    text: JByteArray<'a>,
) {
    let _ = env
        .with_env(|env| -> jni::errors::Result<()> {
            let key = env.convert_byte_array(&key)?;
            if let (Some(tx), Some(n)) = (CLICKS.get(), Notice::parse(&String::from_utf8_lossy(&key))) {
                if text.is_null() {
                    tx(Ev::Notice(n));
                } else {
                    let bytes = env.convert_byte_array(&text)?;
                    tx(Ev::ReplyNotice(Notice { can_reply: true, ..n }, String::from_utf8_lossy(&bytes).into_owned()));
                }
            }
            Ok(())
        })
        .into_outcome();
}

/// Only for a reply after Android has reclaimed the whole process. No window,
/// gateway or change of the active account is needed for this one request.
#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Main_reply<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    home: JByteArray<'a>,
    key: JByteArray<'a>,
    text: JByteArray<'a>,
) -> jni::sys::jboolean {
    let mut sent = false;
    let _ = env
        .with_env(|env| -> jni::errors::Result<()> {
            let home = env.convert_byte_array(&home)?;
            super::prepare(String::from_utf8_lossy(&home).into_owned().into());
            let key = env.convert_byte_array(&key)?;
            let text = env.convert_byte_array(&text)?;
            sent = reply(&String::from_utf8_lossy(&key), &String::from_utf8_lossy(&text)).is_some();
            Ok(())
        })
        .into_outcome();
    sent
}

fn reply(key: &str, text: &str) -> Option<()> {
    let n = Notice::parse(key)?;
    if n.message == 0 || text.trim().is_empty() {
        return None;
    }
    let accounts = crate::accounts::Accounts::load(crate::config_dir());
    let account = &accounts.list[accounts.whose(&n)?];
    let token = accounts.token_of(&account.key)?;
    let http = crate::net::Http::discover(&account.key.instance).ok()?;
    http.set_token(&token);
    let body = serde_json::json!({"content":text, "message_reference":{"message_id":n.message.to_string()},
        "allowed_mentions":{"parse":[],"replied_user":false}});
    http.call("POST", &format!("/channels/{}/messages", n.chan), Some(body)).ok()?;
    Some(())
}
