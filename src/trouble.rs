//! "Something's wrong": keeps a picture of the window, what nyxr was doing and what
//! went on in the last minutes, in a folder on this computer, and asks about it. That
//! makes a text for nyxr's bug page, which people post themselves. Nothing is sent.

use crate::app::*;
use crate::canvas::{Canvas, Rect};
use crate::view::Face;
use cosmic_text::{Attrs, Buffer, Edit, Editor, Family, Metrics, Shaping, Wrap};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// How many reports stay.
const KEEP: usize = 10;
/// How many of the last lines go into the text to post. GitHub takes 65536 characters.
const SHARED: usize = 200;
const PAGE: &str = "https://github.com/Lumice/nyxr/issues/new?template=bug.yml";
const ASKED: [&str; 3] = ["What happened?", "What did you expect?", "How can it be made to happen again?"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Report,
    /// The same about what is behind the settings, which close first.
    Behind,
    /// Shows the report being written about, or where they all are.
    Folder,
    Erase,
    /// Puts the pointer or typing into one of the answers.
    Field(usize),
    Save,
    /// Copies the text and opens nyxr's bug page.
    Post,
}

/// A saved report, and the answers being written.
pub struct Form {
    dir: PathBuf,
    state: String,
    events: Option<String>,
    fields: [Editor<'static>; 3],
    at: [(i32, i32); 3],
    pub(crate) on: usize,
    /// Posting was tried without saying what happened.
    missing: bool,
}

impl Form {
    fn answers(&self) -> [String; 3] {
        self.fields.each_ref().map(|ed| {
            let text = ed.with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"));
            text.trim().to_string()
        })
    }

    pub fn paste(&mut self, pages: &mut crate::undo::Pages, text: &str) {
        pages.put(&mut self.fields[self.on], text);
    }

    fn text(&self) -> String {
        let system = format!("nyxr {}\n{}", crate::updates::build(), crate::os::system());
        words(&self.answers(), &system, &self.state, self.events.as_deref())
    }

    /// Writes the text into the report, in place of the one before.
    fn keep(&self) -> std::io::Result<String> {
        let (text, path) = (self.text(), self.dir.join("report.md"));
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => write(&path, text.as_bytes())?,
        }
        Ok(text)
    }
}

/// The report as nyxr's bug page asks for it, without IDs.
fn words(answers: &[String; 3], system: &str, state: &str, events: Option<&str>) -> String {
    let mut out = String::new();
    for (asked, said) in ASKED.iter().zip(answers) {
        out += &format!("### {asked}\n\n{}\n\n", if said.is_empty() { "_Not said_" } else { said });
    }
    let lines: Vec<&str> = events.unwrap_or_default().lines().collect();
    let last = match events {
        None => "Not kept. The \"Something's wrong\" button was off.".into(),
        Some(_) if lines.is_empty() => "Nothing.".into(),
        Some(_) => lines[lines.len().saturating_sub(SHARED)..].join("\n"),
    };
    out += &format!("### Version, distribution and desktop\n\n{system}\n\n");
    out += &format!("### What nyxr was doing\n\n```\n{}\n```\n\n", state.trim_end());
    out += &format!("### Requests, errors and voice channels of the last five minutes\n\n```\n{last}\n```\n");
    mask(&out)
}

/// Gives servers, channels, people and messages letters in place of their IDs.
fn mask(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    let (mut known, mut count) = (HashMap::new(), HashMap::new());
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        let end = rest[start..].find(|c: char| !c.is_ascii_digit()).map_or(rest.len(), |n| start + n);
        out += &rest[..start];
        let id = &rest[start..end];
        rest = &rest[end..];
        let folder = out.strip_suffix('/').and_then(|b| b.rsplit(|c: char| !c.is_ascii_lowercase() && c != '-').next());
        let kind = match folder {
            _ if id == "0" => None,
            Some("guilds") => Some("server"),
            Some("channels") => Some("channel"),
            Some("users" | "members") => Some("user"),
            Some("messages") => Some("message"),
            _ if out.ends_with("\nserver: ") => Some("server"),
            _ if out.ends_with("\nchannel: ") || out.ends_with("call: channel ") => Some("channel"),
            // Any other ID. No time or size is that long.
            _ => (id.len() >= 15).then_some("id"),
        };
        match kind {
            None => out += id,
            Some(kind) => {
                let name = known.entry(id).or_insert_with(|| {
                    let n = count.entry(kind).or_insert(0u8);
                    *n = n.saturating_add(1);
                    match *n {
                        1..=26 => format!("{kind}-{}", (b'A' + *n - 1) as char),
                        n => format!("{kind}-{n}"),
                    }
                });
                out += name;
            }
        }
    }
    out + rest
}

fn dir() -> PathBuf {
    crate::cache_dir().join("trouble")
}

/// Whether a folder has the name of a report, such as `2026-12-28 09-43-07`.
fn named(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() >= 19
        && b.iter().take(19).enumerate().all(|(i, c)| match i {
            4 | 7 | 13 | 16 => *c == b'-',
            10 => *c == b' ',
            _ => c.is_ascii_digit(),
        })
}

/// Makes the folder for a new report, and removes the oldest ones.
fn make(dir: &Path, now: i64) -> std::io::Result<PathBuf> {
    crate::os::own_dir(dir)?;
    let name = crate::trace::stamp(now).replace(':', "-");
    let names = std::iter::once(name.clone()).chain((2..100).map(|n| format!("{name} {n}")));
    let new = names.map(|n| dir.join(n)).find(|p| !p.exists()).ok_or(std::io::ErrorKind::AlreadyExists)?;
    crate::os::own_dir(&new)?;
    let mut all: Vec<PathBuf> = (std::fs::read_dir(dir)?.flatten())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_str().is_some_and(named))
        .map(|e| e.path())
        .filter(|p| *p != new)
        .collect();
    all.sort();
    for old in all.iter().rev().skip(KEEP - 1) {
        let _ = std::fs::remove_dir_all(old);
    }
    Ok(new)
}

fn write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    crate::os::private_file(path)?.write_all(data)
}

fn kind(p: &Popup) -> String {
    match p {
        Popup::Picker { .. } => "emoji, stickers or GIFs",
        Popup::Switcher { .. } => "find a channel",
        Popup::Accounts { .. } => "accounts",
        Popup::Forward(_) => "forwarding",
        Popup::Audience { .. } => "audience",
        Popup::Topic { .. } => "topic",
        Popup::Gate(..) => "age check",
        Popup::Ask(_) => "a question",
        Popup::Verify(_) => "confirming who you are",
        Popup::Zone(_) => "time zone",
        Popup::Fonts(_) => "choosing a font",
        Popup::Note(_) => "a note",
        Popup::Bug(_) => "a report about a problem",
        Popup::File(_) => "a text file",
        Popup::Languages(_) => "choosing a language",
        Popup::Who(_) => "who reacted",
        Popup::Way(_) => "opening a link",
        Popup::Admin(a) => return format!("server settings {:?}", a.page),
        Popup::Make(_) => "making a channel",
        Popup::Case(_) => "moderating someone",
        Popup::Report(_) => "reporting to Fluxer",
        Popup::Threads(_) => "threads",
        Popup::Friends { .. } => "friends",
        Popup::Menu { .. } => "a menu",
        Popup::Zoom(_) => "a picture",
        Popup::Crop(_) => "cropping a picture",
        Popup::Movie => "a video",
        Popup::Profile(_) => "a profile",
        Popup::Settings { page, .. } => return format!("settings {page:?}"),
        Popup::Maker(_) => "making a theme",
        Popup::Inbox(_) => "inbox",
        Popup::News { .. } => "what's new",
        Popup::Places(_) => "joining a server",
        Popup::Group(_) => "a group",
        Popup::Invite(_) => "inviting",
        Popup::Polls(_) => "a poll",
        Popup::Pins(_) => "pinned messages",
        Popup::Piece(_) => "an emoji or a sticker",
    }
    .into()
}

impl App {
    pub fn trouble(&mut self, d: Do) {
        match d {
            // What is written about one problem must not get lost to the next.
            Do::Report | Do::Behind if self.bug.is_some() || matches!(self.popup, Some(Popup::Bug(_))) => {
                self.say("Finish the report you have open first.")
            }
            Do::Report => self.report_trouble(),
            Do::Behind => {
                // The settings, and what they may lie over.
                for _ in 0..2 {
                    self.close();
                }
                self.report_trouble();
            }
            Do::Folder => {
                let folder = match &self.popup {
                    Some(Popup::Bug(f)) => f.dir.clone(),
                    _ => dir(),
                };
                if let Err(e) = crate::os::own_dir(&folder) {
                    self.say(format!("Couldn't open the folder: {e}"))
                } else if self.headless {
                    println!("opened folder {}", folder.file_name().unwrap_or_default().to_string_lossy());
                } else {
                    crate::os::open_url(&folder.to_string_lossy());
                }
            }
            Do::Erase => {
                let Some(Popup::Bug(f)) = self.popup.take() else { return };
                self.close();
                self.say(match std::fs::remove_dir_all(&f.dir) {
                    Ok(()) => "Report deleted.".into(),
                    Err(e) => format!("Couldn't delete the report: {e}"),
                });
            }
            Do::Field(i) => {
                let n = self.presses();
                if let Some(Popup::Bug(f)) = &mut self.popup {
                    f.on = i;
                    let at = (self.mouse.0 - f.at[i].0, self.mouse.1 - f.at[i].1);
                    press_text(&mut f.fields[i], &mut self.fonts.fs, at, n);
                }
            }
            Do::Save => self.close(),
            Do::Post => {
                let Some(Popup::Bug(f)) = &mut self.popup else { return };
                if f.answers()[0].is_empty() {
                    (f.missing, f.on) = (true, 0);
                    return self.all();
                }
                let text = match f.keep() {
                    Ok(text) => text,
                    Err(e) => return self.say(format!("Couldn't save the report: {e}")),
                };
                self.close();
                self.copy(&text);
                if self.headless {
                    println!("opened {PAGE}");
                } else {
                    crate::open_url(PAGE);
                }
                self.say("Report copied. Paste it into the page that opened.");
            }
        }
    }

    fn report_trouble(&mut self) {
        // First of all, before anything changes.
        let picture = self.picture();
        let (state, events) = (self.state_words(), crate::trace::recent());
        let empty = || {
            let mut b = Buffer::new_empty(Metrics::new(14.0, 20.0));
            b.set_wrap(Wrap::WordOrGlyph);
            let attrs = Attrs::new().family(Family::Name(&self.theme.fonts.ui));
            b.set_text("", &attrs, Shaping::Advanced, None);
            Editor::new(b)
        };
        let fields = [empty(), empty(), empty()];
        let saved = make(&dir(), crate::now()).and_then(|dir| {
            write(&dir.join("state.txt"), state.as_bytes())?;
            if let Some(events) = &events {
                write(&dir.join("events.txt"), events.as_bytes())?;
            }
            if let Some(png) = picture {
                write(&dir.join("screen.png"), &png)?;
            }
            let f = Form { dir, state, events, fields, at: [(0, 0); 3], on: 0, missing: false };
            f.keep()?;
            Ok(f)
        });
        match saved {
            Err(e) => self.say(format!("Couldn't save the report: {e}")),
            Ok(f) => {
                self.bug = Some(Box::new(f));
                if self.popup.is_some() {
                    self.say("Report saved. Close what is open to say what went wrong.");
                }
                self.ask_trouble();
            }
        }
        self.all();
    }

    /// Asks about a new report, but never in place of something that is open.
    pub fn ask_trouble(&mut self) {
        if self.bug.is_some() && self.popup.is_none() && self.under.is_none() && self.screen == Screen::Main {
            self.popup = self.bug.take().map(Popup::Bug);
            self.all();
        }
    }

    /// Closing the questions keeps what was written.
    pub fn keep_trouble(&mut self) {
        let Some(Popup::Bug(f)) = &self.popup else { return };
        let done = f.keep();
        self.say(match done {
            Ok(_) => "Report saved.".into(),
            Err(e) => format!("Couldn't save the report: {e}"),
        });
    }

    pub fn trouble_key(&mut self, e: &KeyIn) {
        let Some(Popup::Bug(f)) = &mut self.popup else { return };
        if e.k == K::Tab {
            f.on = (f.on + if e.shift { 2 } else { 1 }) % 3;
        } else if let Edited::Copied(t) | Edited::Changed(Some(t)) =
            edit_key(&mut f.fields[f.on], &mut self.fonts, e, true)
        {
            self.copy(&t);
        }
        self.all();
    }

    pub fn trouble_view(&mut self, cv: &mut Canvas, f: &mut Form) {
        let t = self.theme.clone();
        let c = &t.colors;
        let p = self.px(16.0);
        let (sw, sh) = self.size;
        let w = self.px(540.0).min(sw - 2 * p);
        let h = self.px(500.0).min(sh - 2 * p);
        let r = Rect::new((sw - w) / 2, (sh - h) / 2, w, h);
        self.panel(cv, r);
        let (x, w) = (r.x + p, w - 2 * p);
        self.txt(cv, "Report a problem", x, r.y + p * 3 / 2, w, Face::Name, c.bright);
        let mut y = r.y + 3 * p;
        for text in [
            "Saved on this computer. Nothing is sent until you post it yourself.",
            "The picture shows your messages, so it isn't in the text for GitHub.",
        ] {
            self.txt(cv, text, x, y, w, Face::Small, c.muted);
            y += p * 5 / 4;
        }
        let (label, gap) = (p * 3 / 2, p / 2);
        let room = (r.bottom() - 4 * p - y - 3 * (label + gap)).max(0);
        let size = t.fonts.size * self.scale;
        for i in 0..3 {
            let (asked, col) = match i {
                0 if f.missing && f.answers()[0].is_empty() => ("What happened? This one is needed.".into(), c.danger),
                0 => (ASKED[0].into(), c.text),
                _ => (format!("{} (optional)", ASKED[i]), c.text),
            };
            self.txt(cv, &asked, x, y + label / 2, w, Face::Small, col);
            let field = Rect::new(x, y + label, w, room * [4, 3, 3][i] / 10);
            y = field.bottom() + gap;
            let edge = if f.on == i { c.accent } else { c.border };
            cv.boxed(field, self.px(t.shape.radius as f32), self.px(1.0), edge, c.input);
            let text = field.inset(self.px(7.0));
            let ed = &mut f.fields[i];
            ed.with_buffer_mut(|b| {
                b.set_metrics(Metrics::new(size, size * 1.4));
                b.set_size(Some(text.w as f32), Some(text.h as f32));
            });
            ed.shape_as_needed(&mut self.fonts.fs, false);
            f.at[i] = (text.x, text.y);
            let old = cv.push_clip(text);
            self.draw_editor(cv, &f.fields[i], f.at[i], self.focused && f.on == i);
            cv.clip = old;
            self.on(field, Act::Trouble(Do::Field(i)));
        }
        let (mut right, y) = (x + w, r.bottom() - 3 * p);
        for (i, (text, wide, d)) in [
            ("Report on GitHub", 160, Do::Post),
            ("Save", 80, Do::Save),
            ("Open folder", 120, Do::Folder),
            ("Delete", 80, Do::Erase),
        ]
        .into_iter()
        .enumerate()
        {
            let bw = self.px(wide as f32).min((w - 3 * gap) * wide / 440);
            right -= bw;
            self.button(cv, Rect::new(right, y, bw, 2 * p), text, Act::Trouble(d), i == 0);
            right -= gap;
        }
    }

    /// The window as it is now. Not while a password may be on it.
    fn picture(&mut self) -> Option<Vec<u8>> {
        let secret = |p: &Popup| matches!(p, Popup::Verify(_));
        if self.screen != Screen::Main || self.popup.as_ref().is_some_and(secret) {
            return None;
        }
        let (w, h) = self.size;
        let mut buf = vec![0; (w * h) as usize];
        self.paint(&mut Canvas { buf: &mut buf, w, clip: Rect::new(0, 0, w, h) });
        let px: Vec<u8> = buf.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        let im = image::RgbImage::from_raw(w as u32, h as u32, px)?;
        let mut png = std::io::Cursor::new(Vec::new());
        im.write_to(&mut png, image::ImageFormat::Png).ok()?;
        Some(png.into_inner())
    }

    /// What nyxr is doing, in numbers and its own words, never in anyone else's.
    pub fn state_words(&self) -> String {
        let mut v = vec![
            format!("time: {}", crate::trace::stamp(crate::now())),
            format!("nyxr: {} on {}", crate::updates::VERSION, crate::os::NAME),
            format!("connection: {}", self.offline.as_ref().map_or("fine".into(), |e| crate::trace::why(e))),
            format!(
                "Fluxer: {}",
                if crate::instance::official(&self.cfg.instance) { "the official one" } else { "another one" }
            ),
            format!("server: {}", self.guild_of(self.chan)),
            format!("channel: {}", self.chan),
        ];
        if let Some(c) = self.d.channels.get(&self.chan) {
            v.push(format!("channel type: {}", c.kind));
        }
        if let Some(l) = self.logs.get(&self.chan) {
            v.push(format!(
                "messages: {} loaded, loading {}, failed {}, older ones {}, newer ones {}, scrolled {}",
                l.msgs.len(),
                l.loading,
                l.error.is_some(),
                l.more,
                l.newer,
                l.scroll
            ));
        }
        for (what, p) in [("open on top", self.popup.as_ref()), ("open below", self.under.as_deref())] {
            v.push(format!("{what}: {}", p.map_or("nothing".into(), kind)));
        }
        v.push(format!("searching: {}, mod view: {}", self.search.is_some(), self.mod_open()));
        v.push(match &self.voice.call {
            None => "call: none".into(),
            Some(c) => format!(
                "call: channel {}, sound {}, answered {}, muted {}, deafened {}",
                c.chan,
                c.live,
                !c.conn.is_empty(),
                self.voice.muted,
                self.voice.deaf
            ),
        });
        let (w, h) = self.size;
        v.push(format!("window: {w} x {h}, scale {}, in front {}, pointer {:?}", self.scale, self.focused, self.mouse));
        v.push(format!(
            "settings: icons {}, animations {}, streamer mode {}, tabs {}, sizes {:?}",
            self.cfg.icons, self.cfg.animate, self.cfg.streamer, self.cfg.tab_bar, self.cfg.sizes
        ));
        v.join("\n") + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_reports_stay_and_nothing_else_is_touched() {
        let dir = std::env::temp_dir().join(format!("nyxr-trouble-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("my own")).unwrap();
        let made: Vec<_> = (0..KEEP as i64 + 3).map(|i| make(&dir, 1_700_000_000 + i).unwrap()).collect();
        assert!(made[..3].iter().all(|p| !p.exists()) && made[3..].iter().all(|p| p.exists()));
        assert!(dir.join("my own").exists());
        // Twice in a second makes two.
        assert_ne!(make(&dir, 1_700_000_100).unwrap(), make(&dir, 1_700_000_100).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_text_to_post_has_no_ids() {
        let said = ["It stopped at 1111111111111111111".to_string(), String::new(), "Open 2 channels".to_string()];
        let state = "time: 2026-12-28 15:12:28\nserver: 1111111111111111111\nchannel: 100\nmessages: 50 loaded\n";
        let events = "2026-12-28 15:08:40 GET /users/1222222222222222222/profile?… 200  after 258 ms\n\
                      2026-12-28 15:10:06 GET /channels/100/messages/7 200  after 295 ms\n\
                      2026-12-28 15:10:07 GET /channels/1333333333333333333/messages?… 200  after 210 ms\n\
                      2026-12-28 15:10:08 voice: /users/1222222222222222222 left /channels/1333333333333333333, connection …9f3a, 1 of theirs there now\n";
        let t = words(&said, "nyxr 1.2.3", state, Some(events));
        for has in [
            "### What did you expect?\n\n_Not said_",
            "nyxr 1.2.3",
            "Open 2 channels",
            "messages: 50 loaded",
            "\nchannel: channel-A\n",
            "15:08:40 GET /users/user-A/profile?… 200  after 258 ms",
            "/channels/channel-A/messages/message-A 200",
            "/channels/channel-B/messages?…",
            "voice: /users/user-A left /channels/channel-B, connection …9f3a, 1 of theirs there now",
        ] {
            assert!(t.contains(has), "no {has} in {t}");
        }
        assert!(!t.contains("11111") && !t.contains("12222") && !t.contains("13333"), "{t}");
        // The same one has the same name everywhere.
        let server = t.split("\nserver: ").nth(1).unwrap().lines().next().unwrap();
        assert!(t.contains(&format!("It stopped at {server}\n")), "{t}");
        assert!(words(&said, "", state, None).contains("button was off"));
    }

    #[test]
    fn a_long_history_still_fits_on_the_page() {
        let events = "x\n".repeat(SHARED * 3);
        let t = words(&Default::default(), "", "", Some(&events));
        assert_eq!(t.matches("\nx").count(), SHARED);
    }
}
