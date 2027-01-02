//! Incoming grants are short-lived. Java streams each one into its own directory.
//! Once opened, even a file kept for retry needs no name on disk.
use super::{ask, tell, Ask, Told};
use crate::app::{Act, App, Popup, Screen};
use crate::attach::{self, Picked};
use crate::net::{spawn, Clip, Ev, Http, Tx};
use crate::switcher::Choice;
use jni::objects::JClass;
use jni::EnvUnowned;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Files_incoming(
    _: EnvUnowned<'_>,
    _: JClass<'_>,
    id: i32,
    keyboard: bool,
) {
    tell(Told::Incoming(id, keyboard));
}

pub struct Incoming {
    text: String,
    paths: Vec<PathBuf>,
    shown: bool,
}

impl Drop for Incoming {
    fn drop(&mut self) {
        for p in &self.paths {
            let _ = std::fs::remove_file(p);
            if let Some(dir) = p.parent() {
                let _ = std::fs::remove_dir(dir);
            }
        }
    }
}

fn read(what: Ask, id: i32) -> Option<Incoming> {
    let bytes = ask(what, &[], id, 0, 0)?;
    let (text, paths): (String, Vec<PathBuf>) = serde_json::from_slice(&bytes).ok()?;
    Some(Incoming { text, paths, shown: false })
}

pub fn attachment_items() -> [(String, Act); 3] {
    [
        ("Photos and videos".into(), Act::PickFile(30)),
        ("Any file".into(), Act::PickFile(31)),
        ("Take a photo".into(), Act::PickFile(32)),
    ]
}

pub fn pick(many: bool, tx: &Tx, to: Option<Picked>) {
    if let Some(got) = read(Ask::Pick, many as i32) {
        attach::read_picked(&got.paths, tx, to);
    }
}

pub fn pick_crop() -> Result<Option<crate::crop::Picked>, String> {
    let Some(got) = read(Ask::Pick, 0) else { return Ok(None) };
    // Hold the file open before the dialog's copy is removed.
    got.paths.first().map(|p| crate::crop::open_picked(p)).transpose()
}

pub fn paste(tx: &Tx) {
    if let Some(got) = read(Ask::Clipboard, 0) {
        if !got.text.is_empty() {
            tx(Ev::Clipboard(Clip::Text(got.text.clone())));
        }
        attach::read_picked(&got.paths, tx, None);
    }
}

pub fn stream(path: &Path, size: u64) -> bool {
    if size <= 256 << 10 {
        return false;
    }
    let mut head = [0; 32];
    size > 8 << 20
        || std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_err()
        || image::guess_format(&head).is_err()
}

impl App {
    pub fn pick_attachment(&self, code: i32) {
        let tx = self.input_tx();
        spawn("files", move || {
            if let Some(got) = read(Ask::Pick, code) {
                attach::read_picked(&got.paths, &tx, None);
            }
        });
    }

    pub fn incoming(&mut self, id: i32, keyboard: bool) {
        let tx = self.input_tx();
        let compose = self.in_messages() && self.touch.typing;
        spawn("incoming", move || {
            let Some(got) = read(Ask::Incoming, id) else { return };
            if !keyboard {
                tell(Told::Share(got));
            } else if compose {
                attach::read_picked(&got.paths, &tx, None);
            }
        });
    }

    pub fn settle_files(&mut self) {
        let limit = self.d.max_file;
        if self.touch.file_limit != limit {
            self.touch.file_limit = limit;
            let n = if limit == 0 { attach::HUGE } else { limit };
            ask(Ask::Limit, &[], n as i32, (n >> 32) as i32, 0);
        }
        let Some(got) = &mut self.touch.share else { return };
        if got.shown {
            if !matches!(self.popup, Some(Popup::Switcher { .. })) || self.screen != Screen::Main {
                self.touch.share = None;
            }
        } else if self.screen == Screen::Main && matches!(self.popup, None | Some(Popup::Switcher { .. })) {
            got.shown = true;
            self.touch.typing = false;
            self.act(Act::Switcher);
            self.all();
        }
    }

    pub fn sharing(&self) -> bool {
        self.touch.share.as_ref().is_some_and(|s| s.shown)
    }

    fn destination(&self, id: u64) -> bool {
        self.d.channels.get(&id).is_some_and(|c| c.has_text() && !c.is_forum())
            && self.d.sees(id)
            && self.d.gate(id).is_none()
            && self.d.silenced(id).is_none()
            && (self.touch.share.as_ref().is_none_or(|s| s.paths.is_empty()) || self.d.can_attach(id))
    }

    pub fn destinations(&self, q: &str) -> Vec<Choice> {
        let mut items = crate::switcher::ranked(
            &self.d,
            self.opened_last().into_iter().rev(),
            self.chan,
            q,
            64,
            |choice| matches!(choice,Choice::Channel(id) if self.destination(id)),
        );
        if q.trim().is_empty() && self.destination(self.chan) {
            items.retain(|c| *c != Choice::Channel(self.chan));
            items.insert(0, Choice::Channel(self.chan));
        }
        items
    }

    pub fn share_here(&mut self, id: u64) {
        if !self.destination(id) {
            return self.say("Choose a conversation you can write to.");
        }
        self.open(id);
        if let Some(s) = &mut self.search {
            s.focus = false;
        }
        if self.chan != id || !self.in_messages() || self.editing.is_some() || self.recorder.is_some() {
            return self.say("Finish editing or recording first.");
        }
        let Some(got) = self.touch.share.take() else { return };
        self.turn_to(crate::touch::Page::Chat);
        if !got.text.is_empty() {
            let mut draft = self.ed_string();
            if !draft.is_empty() {
                draft.push('\n');
            }
            draft.push_str(&got.text.replace("\r\n", "\n"));
            self.replace_editor(&draft);
            self.edited();
        }
        let tx = self.input_tx();
        spawn("share", move || attach::read_picked(&got.paths, &tx, None));
        self.all();
    }
}

struct Temp(PathBuf, i32);

impl Temp {
    fn new() -> std::io::Result<(Self, std::fs::File)> {
        static NEXT: AtomicI32 = AtomicI32::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = super::cache_dir_in(&super::home()).join("outgoing");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(id.to_string());
        let file = std::fs::File::create_new(&path)?;
        Ok((Self(path, id), file))
    }

    fn offer(&self, name: &str, action: i32) -> Option<Vec<u8>> {
        let data = format!("{}\n{name}", self.0.display());
        ask(Ask::Export, data.as_bytes(), action, self.1, 0)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn copy_picture(png: Vec<u8>) -> Result<(), &'static str> {
    let bad = "Couldn't copy this picture.";
    let (temp, mut file) = Temp::new().map_err(|_| bad)?;
    file.write_all(&png).map_err(|_| bad)?;
    drop(file);
    temp.offer("picture.png", 2).ok_or(bad).map(drop)
}

#[derive(Clone, Copy)]
pub enum Export {
    Save = 0,
    Share = 1,
    Play = 3,
}

impl App {
    pub fn export(&mut self, url: String, name: String, action: Export) {
        if !crate::web(&url) {
            return self.say("File unavailable.");
        }
        let http = self.net.http.clone();
        let tx = self.net.tx.clone();
        self.say("Downloading");
        spawn("download", move || {
            let fetch = || -> Result<(), String> {
                let (temp, mut file) = Temp::new().map_err(|e| e.to_string())?;
                http.download(&url, &mut file)?;
                drop(file);
                temp.offer(&name, action as i32).ok_or("Couldn't open this file.")?;
                Ok(())
            };
            if let Err(e) = fetch() {
                tx(Ev::Failed(e));
            }
        });
    }

    pub fn play_file(&mut self, url: String) {
        self.stop_audio();
        self.export(url.clone(), crate::save::name_in(&url), Export::Play);
    }
}

/// The chat still owns the playback controls and position. MediaPlayer gets an
/// already downloaded file descriptor, never a URL or the account session.
pub fn sound_message(
    h: &Http,
    url: &str,
    stopped: impl Fn() -> bool,
    mut controls: impl FnMut(usize, usize) -> (usize, Option<usize>),
) -> Result<(), String> {
    let bad = "Try opening the file by its name.";
    let (temp, mut file) = Temp::new().map_err(|_| bad)?;
    let mut body = h.media(url)?;
    let mut input = body.as_reader();
    let mut buf = [0; 32768];
    let mut total = 0;
    while !stopped() {
        let n = input.read(&mut buf).map_err(|_| bad)?;
        if n == 0 {
            break;
        }
        total += n;
        if total > 128 << 20 {
            return Err(bad.into());
        }
        file.write_all(&buf[..n]).map_err(|_| bad)?;
    }
    drop(file);
    if stopped() {
        return Ok(());
    }
    let number = |b: Option<Vec<u8>>| String::from_utf8(b?).ok()?.parse::<i32>().ok();
    let length = number(temp.offer("", 4)).ok_or(bad)?;
    let command = |n| number(ask(Ask::Export, &[], 4, temp.1, n));
    let mut pos = 0;
    let mut rate = None;
    let result = loop {
        if stopped() {
            break Ok(());
        }
        let (speed, seek) = controls(pos * 48, length as usize * 48);
        let change = rate.replace(speed) != Some(speed) || seek.is_some();
        let cmd = if change { 1 + speed + 10 * seek.map_or(0, |n| n.min(10000) + 1) } else { 0 };
        match command(cmd as i32) {
            Some(-1) => break Ok(()),
            Some(ms) => pos = ms.max(0) as usize,
            None => break Err(bad.into()),
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    };
    command(-1);
    result
}
