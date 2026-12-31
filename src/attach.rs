//! Files waiting to be sent: how they get in (dialog, clipboard, dropped on the
//! window), their small pictures and the strip above the composer.

use crate::app::{Act, App, Hit, Popup, Zoom};
use crate::canvas::{Canvas, Img, Rect};
use crate::icons::Sign;
use crate::net::{Clip, Ev, Tx};
use crate::upload::Source;
use crate::view::{bytes, Face};
use serde_json::{json, Value};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The most files one message takes.
const MOST: usize = 10;
/// Above this size, keep a file handle and stream from disk.
pub const HUGE: u64 = 100 << 20;
/// Pixels kept of a picture that is opened large before it is sent.
const LARGE: u64 = 4 << 20;

/// The flag of an attachment that stays covered until it is clicked.
pub const SPOILER: u64 = 8;

/// Where a paste, drop or file dialog started. Reading it can take a while.
#[derive(Clone, Copy, PartialEq)]
pub struct Target {
    account: u64,
    channel: u64,
    edit: Option<u64>,
    popup: Option<std::mem::Discriminant<Popup>>,
    profile: Option<u64>,
    search: bool,
    forum: Option<(bool, bool)>,
}

impl App {
    pub(crate) fn input_target(&self) -> Target {
        Target {
            account: self.d.me.id,
            channel: self.chan,
            edit: self.editing,
            popup: self.popup.as_ref().map(std::mem::discriminant),
            profile: match &self.popup {
                Some(Popup::Profile(s)) => Some(s.user),
                _ => None,
            },
            search: self.search.as_ref().is_some_and(|s| s.focus),
            forum: self.forum.as_ref().map(|f| (f.writing, f.in_title)),
        }
    }

    pub(crate) fn input_tx(&self) -> Tx {
        let target = self.input_target();
        let tx = self.net.tx.clone();
        Arc::new(move |ev| tx(Ev::Input(target, Box::new(ev))))
    }
}

pub struct Waiting {
    pub id: u64,
    pub name: String,
    pub data: Source,
    pub spoiler: bool,
    /// The description sent with it, for those who can't see it.
    pub about: String,
    /// A small picture of it, and how large the picture itself is.
    pub pic: Option<(Img, u32, u32)>,
}

impl Waiting {
    pub fn part(self) -> (String, Source) {
        (self.name, self.data)
    }
}

/// What Fluxer takes where no rule says otherwise.
const STOCK: u64 = 25 << 20;

/// One of the instance's limits for this account. Rules that name the account's
/// traits can only raise it, as in Fluxer.
pub fn limit(limits: &Value, traits: &[String], key: &str, stock: u64) -> u64 {
    let has = |t: &Value| t.as_str().is_some_and(|t| traits.iter().any(|x| x.eq_ignore_ascii_case(t)));
    let mut rules: Vec<(usize, u64)> = limits["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let f = &r["filters"];
            // Rules for servers with some feature don't speak of a person.
            if f["guildFeatures"].as_array().is_some_and(|g| !g.is_empty()) {
                return None;
            }
            let need = f["traits"].as_array().map_or(&[][..], Vec::as_slice);
            let value = r["overrides"][key].as_u64().unwrap_or(stock);
            need.iter().all(has).then_some((need.len(), value))
        })
        .collect();
    rules.sort_by_key(|r| r.0);
    rules.into_iter().fold(stock, |most, (need, value)| if need == 0 { value } else { most.max(value) })
}

pub fn max_size(limits: &Value, traits: &[String]) -> u64 {
    limit(limits, traits, "max_attachment_file_size", STOCK)
}

/// What a message says about each of the files that go with it.
pub fn listed(files: &[Waiting]) -> Vec<Value> {
    let one = |(i, f): (usize, &Waiting)| {
        let mut a = json!({"id": i, "filename": f.name});
        if !f.about.is_empty() {
            a["description"] = f.about.as_str().into();
        }
        if f.spoiler {
            a["flags"] = SPOILER.into();
        }
        a
    };
    files.iter().enumerate().map(one).collect()
}

/// Something dragged onto the window.
pub enum Drag {
    Over,
    Left,
    Files(Vec<PathBuf>),
    /// A picture that is not a file, such as one out of a web page.
    Data {
        name: String,
        data: Vec<u8>,
    },
    /// Addresses that are not files on this computer.
    Elsewhere,
}

/// The files of a `text/uri-list`, as file managers copy and drag them.
pub fn uri_paths(list: &str) -> Vec<PathBuf> {
    let one = |line: &str| {
        let rest = line.trim().strip_prefix("file://")?;
        // Only this computer's: nothing, or "localhost", before the path.
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        if !rest.starts_with('/') {
            return None;
        }
        let b = rest.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let hex = |at: usize| b.get(at).and_then(|c| (*c as char).to_digit(16));
            match (b[i], hex(i + 1), hex(i + 2)) {
                (b'%', Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                }
                (c, ..) => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        #[cfg(unix)]
        return Some(PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out)));
        #[cfg(not(unix))]
        Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
    };
    list.lines().filter(|l| !l.starts_with('#')).filter_map(one).collect()
}

pub type Picked = Box<dyn Fn(String, Vec<u8>) -> Ev + Send>;

/// Ordinary attachments may stream. Other pickers (icons, emoji) need the bytes.
pub fn read_files(paths: &[PathBuf], tx: &Tx, to: fn(String, Vec<u8>) -> Ev) {
    read_paths(paths, tx, to, true);
}

pub fn read_picked(paths: &[PathBuf], tx: &Tx, to: Option<Picked>) {
    match to {
        Some(to) => read_paths(paths, tx, to, false),
        None => read_paths(paths, tx, attached, true),
    }
}

fn stream_file(path: &std::path::Path, size: u64) -> bool {
    #[cfg(target_os = "android")]
    return crate::os::stream(path, size);
    #[cfg(not(target_os = "android"))]
    {
        let _ = path;
        size > HUGE
    }
}

fn read_paths(paths: &[PathBuf], tx: &Tx, to: impl Fn(String, Vec<u8>) -> Ev, stream: bool) {
    for path in paths {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match std::fs::metadata(path) {
            Ok(m) if m.is_dir() => tx(Ev::Failed(format!("{name} is a folder. Only files can be attached."))),
            // Pipes and devices have no size and may never end.
            Ok(m) if !m.is_file() => tx(Ev::Failed(format!("{name} is not an ordinary file."))),
            Ok(m) if stream && stream_file(path, m.len()) => match std::fs::File::open(path) {
                Ok(file) => tx(Ev::LargeFile(name, Source::Disk(Arc::new(file), m.len(), m.modified().ok()))),
                Err(e) => tx(Ev::Failed(format!("{name}: {e}"))),
            },
            Ok(m) if m.len() > HUGE => tx(Ev::Failed(format!("{name} is over 100 MB."))),
            Ok(_) => {
                use std::io::Read;
                let mut data = Vec::new();
                match std::fs::File::open(path).and_then(|f| f.take(HUGE + 1).read_to_end(&mut data)) {
                    Ok(n) if n as u64 > HUGE => tx(Ev::Failed(format!("{name} changed. Attach it again."))),
                    Ok(_) => tx(to(name, data)),
                    Err(e) => tx(Ev::Failed(format!("{name}: {e}"))),
                }
            }
            Err(e) => tx(Ev::Failed(format!("{name}: {e}"))),
        }
    }
}

pub fn attached(name: String, data: Vec<u8>) -> Ev {
    Ev::Clipboard(Clip::File { name, data })
}

/// The picture inside `bytes`, scaled to fit `w` by `h`, the way up it was
/// taken, and its own size.
pub(crate) fn shrink(bytes: &[u8], w: u32, h: u32) -> Option<(Img, u32, u32)> {
    use image::ImageDecoder;
    let mut rd = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    rd.limits(crate::images::limits(crate::images::MOST));
    let mut d = rd.into_decoder().ok()?;
    let turn = d.orientation().ok();
    let mut im = image::DynamicImage::from_decoder(d).ok()?;
    if let Some(t) = turn {
        im.apply_orientation(t);
    }
    let (ow, oh) = (im.width(), im.height());
    if ow > w || oh > h {
        im = im.thumbnail(w, h);
    }
    Some((crate::images::premul(&im.into_rgba8()), ow, oh))
}

fn is_picture(data: &[u8]) -> bool {
    use image::ImageFormat::{Gif, Jpeg, Png, WebP};
    matches!(image::guess_format(data), Ok(Png | Jpeg | Gif | WebP))
}

/// Decodes on a thread of its own, one picture at a time so memory stays low.
fn decode(tx: Tx, id: u64, data: Arc<Vec<u8>>, w: u32, h: u32, large: bool) {
    static ONE: Mutex<()> = Mutex::new(());
    crate::net::spawn("preview", move || {
        let _one = ONE.lock();
        let got = shrink(&data, w, h);
        drop(data);
        tx(Ev::Preview { id, got, large });
    });
}

impl App {
    pub fn add_file(&mut self, name: String, data: Source) {
        if self.files.len() >= MOST {
            return self.say("A message can carry 10 files.");
        }
        let most = if self.d.max_file == 0 { HUGE } else { self.d.max_file.min((1_u64 << 53) - 1) };
        if data.len() > most {
            let (size, most) = (bytes(data.len()), bytes(most));
            return self.say(format!("{name} is {size}. Files here can be up to {most}."));
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        match &data {
            Source::Disk(..) if !self.net.http.presigned && data.len() > HUGE => {
                return self.say("This server has large uploads turned off.")
            }
            Source::Memory(bytes) if is_picture(bytes) => {
                let (w, h) = (self.px(128.0), self.px(64.0));
                decode(self.net.tx.clone(), id, bytes.clone(), w as u32, h as u32, false);
            }
            _ => {}
        }
        self.files.push(Waiting { id, name, data, spoiler: false, about: String::new(), pic: None });
    }

    /// A decoded picture arrived. One that is no longer waiting is let go.
    pub fn previewed(&mut self, id: u64, got: Option<(Img, u32, u32)>, large: bool) {
        if !large {
            if let Some(f) = self.files.iter_mut().find(|f| f.id == id) {
                f.pic = got;
            }
        } else if self.zoomed_file() == Some(id) {
            self.large = got.map(|g| g.0);
        }
        self.all();
    }

    fn zoomed_file(&self) -> Option<u64> {
        match &self.popup {
            Some(Popup::Zoom(z)) => z.proxy.strip_prefix("waiting:")?.parse().ok(),
            _ => None,
        }
    }

    /// Gives files that are back in the composer what was said about them.
    pub fn restore_listed(&mut self, list: &Value) {
        for (f, a) in self.files.iter_mut().zip(list.as_array().into_iter().flatten()) {
            f.about = a["description"].as_str().unwrap_or_default().into();
            f.spoiler = a["flags"].as_u64().is_some_and(|n| n & SPOILER != 0);
        }
    }

    pub fn file_menu(&mut self, id: u64) {
        let Some(i) = self.files.iter().position(|f| f.id == id) else { return };
        let f = &self.files[i];
        let spoiler = if f.spoiler { "Not a spoiler" } else { "Mark as spoiler" };
        let about = if f.about.is_empty() { "Add a description" } else { "Edit the description" };
        let mut items = vec![
            (spoiler.into(), Act::FileSpoiler(id)),
            (about.into(), Act::FileAbout(id)),
            ("Rename".into(), Act::FileRename(id)),
        ];
        if i > 0 {
            items.push(("Move earlier".into(), Act::FileMove(id, -1)));
        }
        if i + 1 < self.files.len() {
            items.push(("Move later".into(), Act::FileMove(id, 1)));
        }
        items.push(("Remove".into(), Act::Unattach(i)));
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub fn file_move(&mut self, id: u64, by: isize) {
        let Some(i) = self.files.iter().position(|f| f.id == id) else { return };
        if let Some(j) = i.checked_add_signed(by).filter(|&j| j < self.files.len()) {
            self.files.swap(i, j);
        }
    }

    pub fn file_rename(&mut self, id: u64) {
        let Some(f) = self.files.iter().find(|f| f.id == id) else { return };
        let request = crate::admin::req("", id.to_string(), Value::Null, "");
        self.act(crate::admin::ask("Rename attachment".into(), &f.name, "File name", "filename", request));
    }

    pub fn rename_file(&mut self, id: u64, name: String) {
        if name.trim_matches(['.', ' ']).is_empty()
            || name.contains(['/', '\\', '"', '<', '>', ':', '|', '?', '*'])
            || name.contains(char::is_control)
        {
            return self.say("Use a file name without a path or special characters.");
        }
        if name.encode_utf16().count() > 255 {
            return self.say("Use a file name of up to 255 characters.");
        }
        if let Some(f) = self.files.iter_mut().find(|f| f.id == id) {
            f.name = name;
        }
        self.popup = None;
        self.all();
    }

    pub fn file_spoiler(&mut self, id: u64) {
        if let Some(f) = self.files.iter_mut().find(|f| f.id == id) {
            f.spoiler = !f.spoiler;
        }
    }

    pub fn file_about(&mut self, id: u64) {
        let Some(f) = self.files.iter().find(|f| f.id == id) else { return };
        let ask = crate::admin::Ask::describe(format!("Describe {}", f.name), f.about.clone(), id);
        self.over(Popup::Ask(ask));
    }

    pub fn describe(&mut self, id: u64, text: &str) {
        if let Some(f) = self.files.iter_mut().find(|f| f.id == id) {
            f.about = text.chars().take(4096).collect();
        }
    }

    /// Opens a waiting picture large.
    pub fn show_waiting(&mut self, id: u64) {
        let Some(f) = self.files.iter().find(|f| f.id == id) else { return };
        let Some((_, ow, oh)) = f.pic else { return };
        let k = (LARGE as f64 / (ow as f64 * oh as f64)).sqrt().min(1.0);
        let (w, h) = ((ow as f64 * k) as u32, (oh as f64 * k) as u32);
        let Source::Memory(data) = &f.data else { return };
        decode(self.net.tx.clone(), id, data.clone(), w.max(1), h.max(1), true);
        self.large = None;
        let z = Zoom { proxy: format!("waiting:{id}"), w: ow, h: oh, ..Default::default() };
        self.over(Popup::Zoom(z));
    }

    /// The large picture is only held while it is open.
    pub fn let_go_of_large(&mut self) {
        if self.large.is_some() && self.zoomed_file().is_none() {
            self.large = None;
            crate::give_back_memory();
        }
    }

    pub fn file_drag(&mut self, d: Drag) {
        self.dragging = matches!(d, Drag::Over);
        match d {
            Drag::Over | Drag::Left => {}
            Drag::Elsewhere => self.say("Only files and pictures from this computer can be dropped here."),
            Drag::Data { name, data } => self.on_ev(attached(name, data)),
            Drag::Files(paths) => {
                let tx = self.input_tx();
                crate::net::spawn("files", move || read_files(&paths, &tx, attached));
            }
        }
        self.all();
    }

    /// Why nothing can be attached here, if so.
    pub fn no_files(&self) -> Option<String> {
        if self.chan == 0 {
            Some("Open a conversation first to attach files.".into())
        } else if self.forum.as_ref().is_some_and(|f| f.id == self.chan && !f.writing) {
            Some("Start a post first, then add files to it.".into())
        } else if let Some(why) = self.why_silenced(self.chan) {
            Some(why)
        } else if !self.d.can_attach(self.chan) {
            Some("You can't attach files in this channel.".into())
        } else {
            None
        }
    }

    /// Where each waiting file sits in a strip `w` wide, and the strip's height.
    fn strip(&mut self, w: i32) -> (Vec<Rect>, i32) {
        if self.files.is_empty() {
            return (vec![], 0);
        }
        let (h, gap) = (self.px(72.0), self.px(8.0));
        let (mut x, mut y) = (0, gap);
        let mut out = Vec::with_capacity(self.files.len());
        for i in 0..self.files.len() {
            let f = &self.files[i];
            let cw = match &f.pic {
                // Wide enough for what may be written across the bottom.
                Some((p, ..)) => (p.w as i32 + self.px(8.0)).max(self.px(128.0)),
                None => {
                    let (name, size) = (f.name.clone(), bytes(f.data.len()));
                    let text = self.tw(&name, Face::Small).max(self.tw(&size, Face::Small));
                    (text + self.px(40.0)).clamp(self.px(96.0), self.px(200.0))
                }
            }
            .min(w);
            if x > 0 && x + cw > w {
                (x, y) = (0, y + h + gap);
            }
            out.push(Rect::new(x, y, cw, h));
            x += cw + gap;
        }
        (out, y + h)
    }

    pub fn strip_height(&mut self, w: i32) -> i32 {
        self.strip(w).1
    }

    pub fn strip_view(&mut self, cv: &mut Canvas, at: (i32, i32), w: i32) {
        let t = self.theme.clone();
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32);
        for (i, r) in self.strip(w).0.into_iter().enumerate() {
            let r = Rect::new(at.0 + r.x, at.1 + r.y, r.w, r.h);
            let (id, pic) = (self.files[i].id, self.files[i].pic.is_some());
            let back = if pic && self.hot(&r) { c.hover } else { c.raised };
            cv.boxed(r, rad.min(r.h / 4), self.px(t.shape.border as f32), c.border, back);
            if let Some((p, ..)) = &self.files[i].pic {
                let (pw, ph) = (p.w as i32, p.h as i32);
                cv.image(Rect::new(r.x + (r.w - pw) / 2, r.y + (r.h - ph) / 2, pw, ph), p, 0);
                self.hits.push(Hit { r, act: Act::ShowFile(id), alt: Some(Act::FileMenu(id)) });
            } else {
                self.hits.push(Hit { r, act: Act::FileMenu(id), alt: Some(Act::FileMenu(id)) });
                let (name, size) = (self.files[i].name.clone(), bytes(self.files[i].data.len()));
                let (x, tw) = (r.x + self.px(8.0), r.w - self.px(36.0));
                self.txt(cv, &name, x, r.y + r.h / 2 - self.px(8.0), tw, Face::Small, c.text);
                self.txt(cv, &size, x, r.y + r.h / 2 + self.px(8.0), tw, Face::Small, c.muted);
            }
            let (side, off) = (self.px(24.0), self.px(4.0));
            let x = Rect::new(r.right() - side - off, r.y + off, side, side);
            // Readable on top of a picture.
            cv.rrect(x, rad.min(side / 2), c.bg);
            self.cross(cv, x, Act::Unattach(i));
            let more = Rect::new(x.x, r.bottom() - side - off, side, side);
            cv.rrect(more, rad.min(side / 2), c.bg);
            if self.cfg.icons {
                self.sign_button(cv, more, Sign::More, Act::FileMenu(id));
            } else {
                self.button(cv, more, "\u{2026}", Act::FileMenu(id), false);
            }
            // What has been said about it.
            let (spoiler, about) = (self.files[i].spoiler, !self.files[i].about.is_empty());
            let said = match (spoiler, about) {
                (true, true) => "spoiler, text",
                (true, false) => "spoiler",
                (false, true) => "text",
                _ => continue,
            };
            let sw = (self.tw(said, Face::Tag) + self.px(8.0)).min(more.x - r.x - 2 * off);
            let h = self.px(16.0);
            let tag = Rect::new(r.x + off, r.bottom() - h - off, sw, h);
            cv.rrect(tag, rad.min(tag.h / 2), c.accent);
            self.centre(cv, said, tag, Face::Tag, c.on_accent);
        }
    }

    /// Shows where something dragged over the window will end up.
    pub fn drop_view(&mut self, cv: &mut Canvas, area: Rect) {
        if !self.dragging {
            return;
        }
        let t = self.theme.clone();
        let c = &t.colors;
        let text = match self.no_files() {
            Some(why) => why,
            None => format!("Drop to attach to {}", self.d.chan_name(self.chan)),
        };
        let r = area.inset(self.px(10.0));
        let edge = if self.no_files().is_some() { c.danger } else { c.accent };
        cv.fill(area, crate::canvas::with_alpha(c.bg, 215));
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(2.0), edge, c.raised);
        let face = if self.tw(&text, Face::Big) <= r.w - self.px(16.0) { Face::Big } else { Face::Ui };
        self.centre(cv, &text, r.inset(self.px(8.0)), face, c.bright);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_limit_follows_the_instance_rules() {
        let limits = json!({"rules": [
            {"id": "all", "overrides": {"max_attachment_file_size": 1000}},
            {"id": "paid", "filters": {"traits": ["premium"]}, "overrides": {"max_attachment_file_size": 5000}},
            {"id": "big", "filters": {"guildFeatures": ["X"]}, "overrides": {"max_attachment_file_size": 9000}},
        ]});
        assert_eq!(max_size(&limits, &[]), 1000);
        assert_eq!(max_size(&limits, &["Premium".into()]), 5000);
        assert_eq!(max_size(&Value::Null, &[]), 25 << 20);
    }

    #[test]
    fn copied_files_become_paths() {
        let list = "# comment\r\nfile:///home/a/My%20photo%20%231.png\r\nfile://localhost/tmp/x\r\n\
                    file://otherhost/etc/passwd\r\nhttps://example.org/a.png\r\nfile:///tmp/100%\r\n";
        let want = ["/home/a/My photo #1.png", "/tmp/x", "/tmp/100%"];
        assert_eq!(uri_paths(list), want.map(PathBuf::from));
    }

    #[test]
    fn previews_are_small() {
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(600, 200).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (img, w, h) = shrink(png.get_ref(), 128, 64).unwrap();
        assert_eq!((img.w, img.h, w, h), (128, 43, 600, 200));
        assert!(shrink(b"not a picture", 128, 64).is_none());
    }
}
