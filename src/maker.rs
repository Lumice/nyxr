//! Themes in the settings: the list with a sample of each, making one from
//! three colours, and handing them on as text.

use crate::admin::{ask, colour, req, Line};
use crate::app::*;
use crate::canvas::{Canvas, Color, Rect};
use crate::theme::{self, Fonts, Theme};
use crate::tint;
use crate::view::Face;
use serde_json::Value;
use std::rc::Rc;

/// Where the pointer took hold of the colour picker.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Grip {
    Shade,
    Hue,
}

#[derive(Clone, Debug)]
pub enum Do {
    New,
    Edit(String),
    Copy(String),
    Paste,
    /// Deletes a theme. False asks first.
    Delete(String, bool),
    /// A text field: background, text, accent, name.
    Focus(usize),
    Grab(Grip),
    Accent(Color),
    /// Starts over from dark or light.
    Dark(bool),
    Round(bool),
    /// Saves. True also replaces what is there.
    Save(bool),
}

const FIELDS: [&str; 3] = ["Background", "Text", "Accent"];
const ACCENT: usize = 2;
const NAME: usize = 3;

const DARK: [Color; 2] = [0xff17_191c, 0xffd8_dadd];
const LIGHT: [Color; 2] = [0xfff4_f4f1, 0xff25_282c];
const ACCENTS: [Color; 9] = [
    0xffc9_5f4a,
    0xffcf_8a35,
    0xffb5_a642,
    0xff6f_a35a,
    0xff3f_9a8c,
    0xff4a_8cc4,
    0xff8d_82c4,
    0xffc2_6f96,
    0xff8c_9298,
];

/// Most letters in a name.
const LONGEST: usize = 32;
const HEADER: &str = "# nyxr theme:";

/// The theme being made. The window shows it until it is saved or put aside.
pub struct Maker {
    /// The theme that is changed, or none for a new one.
    file: Option<String>,
    /// Fonts and shape as they will be written.
    t: Theme,
    /// Those fonts as they are installed here.
    fonts: Fonts,
    /// What was chosen, before it was made readable.
    raw: [Color; 3],
    hex: [String; 4],
    on: usize,
    /// Typing replaces what is in the field.
    fresh: bool,
    hsv: [f32; 3],
    /// The parts of the picker on screen.
    at: [Rect; 2],
    pub scroll: f32,
}

impl Maker {
    fn new(file: Option<String>, mut t: Theme, fonts: Fonts) -> Maker {
        let raw = [t.colors.bg, t.colors.text, t.colors.accent].map(|c| c | 0xff00_0000);
        t.shape.contrast = t.shape.contrast.max(tint::BODY);
        let name = if file.is_none() { free_name("my theme") } else { String::new() };
        let [a, b, c] = raw.map(theme::hex_of);
        Maker {
            on: if file.is_none() { NAME } else { ACCENT },
            file,
            t,
            fonts,
            raw,
            hex: [a, b, c, name],
            fresh: true,
            hsv: tint::to_hsv(raw[ACCENT]),
            at: [Rect::default(); 2],
            scroll: 0.0,
        }
    }

    fn focus(&mut self, i: usize) {
        (self.on, self.fresh) = (i, true);
        self.hsv = tint::to_hsv(self.raw[self.picking()]);
    }

    /// The colour that the picker changes.
    fn picking(&self) -> usize {
        self.on.min(ACCENT)
    }

    fn set(&mut self, i: usize, c: Color) {
        self.raw[i] = c;
        self.hex[i] = theme::hex_of(c);
    }

    /// Takes over what was typed, if it is a colour already.
    fn typed(&mut self) {
        if self.on == NAME {
            self.hex[NAME] = self.hex[NAME].chars().filter(|c| !c.is_control()).take(LONGEST).collect();
            return;
        }
        let i = self.on;
        self.hex[i] = self.hex[i].trim().chars().take(7).collect();
        if let Some(c) = self.good(i) {
            self.raw[i] = c;
            self.hsv = tint::to_hsv(c);
        }
    }

    fn good(&self, i: usize) -> Option<Color> {
        colour(&self.hex[i]).filter(|_| !self.hex[i].is_empty()).map(|c| 0xff00_0000 | c)
    }

    fn paste(&mut self, s: &str) {
        if std::mem::take(&mut self.fresh) {
            self.hex[self.on].clear();
        }
        self.hex[self.on].extend(s.trim().chars().take(100));
        self.typed();
    }

    /// The pointer is at (x, y) of a part of the picker.
    fn drag(&mut self, g: Grip, x: i32, y: i32) {
        let r = self.at[g as usize];
        let part = |n: i32, len: i32| (n as f32 / (len - 1).max(1) as f32).clamp(0.0, 1.0);
        let across = part(x - r.x, r.w);
        match g {
            Grip::Shade => (self.hsv[1], self.hsv[2]) = (across, 1.0 - part(y - r.y, r.h)),
            // The last bit of the strip is the red it began with.
            Grip::Hue => self.hsv[0] = across.min(0.999),
        }
        let (i, c) = (self.picking(), tint::from_hsv(self.hsv));
        self.set(i, c);
    }

    fn theme(&self) -> Theme {
        let [bg, text, accent] = self.raw;
        Theme { colors: tint::derive(bg, text, accent), ..self.t.clone() }
    }
}

/// Whether a theme file holds just what this window writes. Anything else was
/// changed by a person, and is not replaced without asking.
fn untouched(src: &str) -> bool {
    theme::parse("", src).is_ok_and(|t| {
        let c = tint::derive(t.colors.bg, t.colors.text, t.colors.accent);
        Theme { colors: c, ..t }.to_toml() == src
    })
}

/// A name that is safe as a file and easy to read.
fn clean_name(s: &str) -> Option<String> {
    let s = s.trim();
    let ok = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_');
    let good = !s.is_empty() && s.chars().count() <= LONGEST && s.chars().all(ok);
    good.then(|| s.to_string())
}

fn taken(name: &str) -> bool {
    // Broken links count too: writing to one could end up anywhere.
    theme::is_builtin(name) || theme::file(name).is_none_or(|p| p.symlink_metadata().is_ok())
}

fn free_name(base: &str) -> String {
    let next = (2..).map(|n| format!("{base} {n}"));
    std::iter::once(base.to_string()).chain(next).find(|n| !taken(n)).unwrap_or_default()
}

/// Writes a theme. Unless told to replace, an existing file is an error.
fn write(name: &str, src: &str, replace: bool) -> Result<(), String> {
    use std::io::Write;
    let path = theme::file(name).ok_or("That name can't be used.")?;
    let put = || {
        std::fs::create_dir_all(theme::dir())?;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(!replace).create(replace).truncate(replace);
        o.open(&path)?.write_all(src.as_bytes())
    };
    put().map_err(|e: std::io::Error| format!("Could not save {}: {e}", path.display()))
}

/// Reads a theme that someone sent. Nothing in it is trusted.
fn shared(src: &str) -> Result<(String, Theme), String> {
    const NOT: &str = "What you copied is not a nyxr theme.";
    let src = src.trim();
    if src.len() > theme::MOST {
        return Err("What you copied is too long for a theme.".into());
    }
    let first = src.lines().next().unwrap_or_default();
    let name = first.strip_prefix(HEADER).and_then(clean_name).unwrap_or_else(|| "shared".into());
    let table: toml::Table = src.parse().map_err(|_| NOT)?;
    if !["colors", "fonts", "shape"].iter().any(|k| table.contains_key(*k)) {
        return Err(NOT.into());
    }
    let t = theme::parse(&name, src).map_err(|e| {
        let e: String = e.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
        format!("That theme has a mistake: {e}")
    })?;
    let plain = |s: &str, most: usize| s.chars().count() <= most && !s.chars().any(|c| c.is_control() || hidden(c));
    let (f, s, c) = (&t.fonts, &t.shape, &t.colors);
    if ![&f.ui, &f.names, &f.code].iter().all(|s| plain(s, 200)) {
        return Err("That theme has a font name that can't be right.".into());
    }
    if !plain(&s.author_prefix, 8) || !plain(&s.author_suffix, 8) {
        return Err("That theme puts too much around names.".into());
    }
    let back = [c.bg, c.sidebar, c.rail, c.raised, c.input];
    if back.iter().any(|b| b >> 24 != 255) {
        return Err("That theme has a background you can see through.".into());
    }
    let seen = |fg: Color, bg: Color| tint::contrast(tint::over(bg, fg), bg) >= 2.0;
    let text = back.iter().all(|b| seen(c.text, *b) && seen(c.bright, *b));
    if !text || !back.iter().all(|b| seen(c.selected_text, tint::over(*b, c.selected))) {
        return Err("Text could not be read in that theme.".into());
    }
    Ok((name, t))
}

/// Characters that show nothing or turn text around.
fn hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

impl App {
    /// A theme with its fonts replaced by those that are installed.
    pub fn dress(&self, mut t: Theme) -> Theme {
        t.fonts = self.fitting(&t.fonts);
        t.saturate(self.cfg.display.saturation);
        t
    }

    fn fitting(&self, f: &Fonts) -> Fonts {
        let pick = |s: &str| self.fonts.pick(s);
        let font = &self.cfg.display.font;
        let ui =
            if !font.is_empty() && self.fonts.families().any(|name| name == font) { font.clone() } else { pick(&f.ui) };
        Fonts { ui, names: pick(&f.names), code: pick(&f.code), ..f.clone() }
    }

    fn maker(&mut self) -> Option<&mut Maker> {
        match &mut self.popup {
            Some(Popup::Maker(m)) => Some(m),
            _ => None,
        }
    }

    /// Puts the saved theme back when the maker was left in any way.
    pub fn stop_trying(&mut self) {
        let is = |p: &Popup| matches!(p, Popup::Maker(_));
        let open = self.popup.as_ref().is_some_and(|p| is(p) || self.under.as_ref().is_some_and(|u| is(u)));
        if self.trying && !open {
            self.trying = false;
            let n = self.cfg.theme.clone();
            self.set_theme(&n);
        }
    }

    fn try_theme(&mut self) {
        let Some(m) = self.maker() else { return };
        let mut t = Theme { fonts: m.fonts.clone(), ..m.theme() };
        t.saturate(self.cfg.display.saturation);
        self.theme = Rc::new(t);
        self.trying = true;
        self.lay.clear();
        self.all();
    }

    fn open_maker(&mut self, file: Option<String>) {
        let name = file.clone().unwrap_or_else(|| self.cfg.theme.clone());
        let t = match theme::load(&name) {
            Ok(t) => t,
            Err(e) if file.is_some() => return self.say(format!("Theme {name}: {e}")),
            Err(_) => theme::load("plain").expect("built-in theme"),
        };
        let fonts = self.fitting(&t.fonts);
        self.under = None;
        self.popup = Some(Popup::Maker(Box::new(Maker::new(file, t, fonts))));
        self.try_theme();
    }

    /// Leaves the maker. The theme from before comes back.
    pub fn leave_maker(&mut self) -> bool {
        let open = self.maker().is_some();
        if open {
            self.popup = None;
            self.stop_trying();
            self.open_settings(crate::me::Page::Look);
            self.all();
        }
        open
    }

    pub fn make(&mut self, d: Do) {
        match d {
            Do::New => self.open_maker(None),
            Do::Edit(n) => self.open_maker(Some(n)),
            Do::Copy(n) => {
                if let Some(s) = theme::source(&n) {
                    let s = s.strip_prefix(HEADER).and_then(|s| s.split_once('\n')).map_or(s.as_str(), |s| s.1);
                    self.copy(&format!("{HEADER} {n}\n{s}"));
                    self.say(format!("Copied {n}. Paste it to a friend."));
                }
            }
            Do::Paste => self.paste(),
            Do::Delete(n, false) => {
                let (x, y) = self.mouse;
                let yes = Act::Make(Do::Delete(n.clone(), true));
                let items = vec![(format!("Delete the theme {n}"), yes), ("Keep it".into(), Act::Close)];
                self.over(Popup::Menu { x, y, items });
            }
            Do::Delete(n, true) => {
                let gone = theme::file(&n).ok_or("no such file".to_string());
                if let Err(e) = gone.and_then(|p| std::fs::remove_file(p).map_err(|e| e.to_string())) {
                    return self.say(format!("Could not delete {n}: {e}"));
                }
                if self.cfg.theme == n {
                    self.set_theme(if theme::is_builtin(&n) { &n } else { "wired" });
                }
            }
            Do::Save(sure) => return self.save_theme(sure),
            Do::Grab(_) => {}
            Do::Focus(_) | Do::Accent(_) | Do::Dark(_) | Do::Round(_) => {
                let Some(m) = self.maker() else { return };
                match d {
                    Do::Focus(i) => m.focus(i),
                    Do::Accent(c) => {
                        m.focus(ACCENT);
                        m.set(ACCENT, c);
                        m.hsv = tint::to_hsv(c);
                    }
                    Do::Dark(on) => {
                        let [bg, text] = if on { DARK } else { LIGHT };
                        m.set(0, bg);
                        m.set(1, text);
                        m.hsv = tint::to_hsv(m.raw[m.picking()]);
                    }
                    Do::Round(on) => (m.t.shape.radius, m.t.shape.avatar_radius) = if on { (8, 50) } else { (0, 0) },
                    _ => {}
                }
                self.try_theme();
            }
        }
        self.all();
    }

    fn save_theme(&mut self, sure: bool) {
        // The question that led here lay on top of the maker.
        if self.popup.is_none() {
            self.popup = self.under.take().map(|p| *p);
        }
        let Some(m) = self.maker() else { return };
        if (0..3).any(|i| m.good(i).is_none()) {
            return self.say("Write each colour like #9cbfae.");
        }
        let src = m.theme().to_toml();
        let file = m.file.clone();
        let Some(name) = file.clone().or_else(|| clean_name(&m.hex[NAME])) else {
            return self.say(format!("Use up to {LONGEST} letters, digits, spaces, - and _ in the name."));
        };
        let there = theme::file(&name).is_some_and(|p| p.symlink_metadata().is_ok());
        if !there && theme::is_builtin(&name) {
            return self.say(format!("{name} is built in. Choose another name."));
        }
        let ours = file.is_some() && theme::read(&name).is_some_and(|s| untouched(&s));
        if there && !ours && !sure {
            let what = if file.is_some() {
                format!("Replace what you wrote in {name}")
            } else {
                format!("Replace your theme {name}")
            };
            let (x, y) = self.mouse;
            let items = vec![(what, Act::Make(Do::Save(true))), ("Cancel".into(), Act::Close)];
            return self.over(Popup::Menu { x, y, items });
        }
        if let Err(e) = write(&name, &src, there) {
            return self.say(e);
        }
        (self.popup, self.trying) = (None, false);
        self.set_theme(&name);
        self.open_settings(crate::me::Page::Look);
    }

    pub fn rename_theme(&mut self, old: &str, new: &str) {
        let Some(new) = clean_name(new) else {
            return self.say(format!("Use up to {LONGEST} letters, digits, spaces, - and _ in the name."));
        };
        if new != old {
            if taken(&new) {
                return self.say(format!("There is already a theme called {new}."));
            }
            let (Some(from), Some(to)) = (theme::file(old), theme::file(&new)) else { return };
            if let Err(e) = std::fs::rename(from, to) {
                return self.say(format!("Could not rename {old}: {e}"));
            }
            if self.cfg.theme == old {
                self.set_theme(&new);
            }
        }
        self.popup = self.under.take().map(|p| *p);
        self.all();
    }

    /// Adds the theme in a copied text, and uses it.
    pub fn add_theme(&mut self, src: &str) {
        let done = shared(src).and_then(|(name, t)| {
            let name = free_name(&name);
            write(&name, &t.to_toml(), false).map(|_| name)
        });
        match done {
            Ok(n) => {
                self.set_theme(&n);
                self.say(format!("Added {n}."));
            }
            Err(e) => self.say(e),
        }
    }

    // ---- input ----

    pub fn maker_key(&mut self, e: &KeyIn) {
        let Some(m) = self.maker() else { return };
        let (n, first) = if m.file.is_none() { (4, NAME) } else { (3, 0) };
        match e.k {
            K::Enter => return self.save_theme(false),
            K::Tab => {
                let at = (m.on + n - first) % n + if e.shift { n - 1 } else { 1 };
                m.focus((at + first) % n);
            }
            K::Char if e.ctrl && e.text.eq_ignore_ascii_case("a") => m.fresh = true,
            _ => {
                if m.fresh && !e.ctrl && !e.alt && matches!(e.k, K::Char | K::Back) {
                    m.hex[m.on].clear();
                }
                let on = m.on;
                if edit_line(&mut m.hex[on], e) {
                    m.fresh = false;
                    m.typed();
                    return self.try_theme();
                }
            }
        }
        self.all();
    }

    pub fn maker_paste(&mut self, s: &str) {
        if let Some(m) = self.maker() {
            m.paste(s);
            self.try_theme();
        }
    }

    /// Takes hold of the picker, or lets go. Says whether it did.
    pub fn grab(&mut self, g: Option<Grip>) -> bool {
        let had = self.grip.is_some();
        self.grip = g;
        if g.is_some() {
            self.pull_colour();
        }
        had
    }

    pub fn pull_colour(&mut self) {
        let ((x, y), Some(g)) = (self.mouse, self.grip) else { return };
        let Some(m) = self.maker() else { return };
        let was = m.raw;
        m.drag(g, x, y);
        // Greys keep their hue in the strip, so it may have moved alone.
        if was != m.raw {
            self.try_theme();
        }
        self.all();
    }

    // ---- drawing ----

    /// The rows about themes in the settings.
    pub fn theme_lines(&self) -> Vec<Line> {
        let head = |s: &str| Line { text: s.into(), head: true, ..Default::default() };
        let row = |n: String, own: bool| {
            let t = theme::load(&n);
            let mut acts = Vec::new();
            if own && t.is_ok() {
                acts.push(("Edit", Act::Make(Do::Edit(n.clone()))));
            }
            if t.is_ok() {
                acts.push(("Copy", Act::Make(Do::Copy(n.clone()))));
            }
            if own {
                // The path stands for the theme, as there is nothing to ask Fluxer.
                let r = req("", n.clone(), Value::Null, "");
                acts.push(("Rename", ask(format!("Rename {n}"), &n, "Name", "theme", r)));
                acts.push(("Delete", Act::Make(Do::Delete(n.clone(), false))));
            }
            Line {
                on: Some(n == self.cfg.theme),
                main: Some(Act::Theme(n.clone())),
                sub: if t.is_err() { "has a mistake".into() } else { String::new() },
                sample: t.ok().map(Box::new),
                text: n,
                acts,
                ..Default::default()
            }
        };
        let mut v = vec![head("Your own themes")];
        v.extend(theme::own().into_iter().map(|n| row(n, true)));
        v.push(Line {
            text: "Make one from three colours, or paste one you copied".into(),
            col: Some(self.theme.colors.muted),
            acts: vec![("Make", Act::Make(Do::New)), ("Paste", Act::Make(Do::Paste))],
            ..Default::default()
        });
        v.push(Line {
            text: "They are files in".into(),
            sub: theme::dir().display().to_string(),
            col: Some(self.theme.colors.muted),
            ..Default::default()
        });
        v.push(head("Built in"));
        v.extend(theme::builtin().into_iter().map(|n| row(n, false)));
        v
    }

    /// A tiny window in the colours and corners of a theme.
    pub fn sample(&self, cv: &mut Canvas, r: Rect, t: &Theme) {
        let (c, one) = (&t.colors, self.px(1.0));
        let rad = (t.shape.radius * r.h / 40).min(self.px(6.0));
        let edge = self.theme.colors.border;
        cv.rrect(r, rad, edge);
        let r = r.inset(one);
        cv.rrect(r, (rad - one).max(0), c.bg);
        let (side, gap, bar) = (r.w * 3 / 10, self.px(4.0), self.px(3.0));
        cv.fill(Rect::new(r.x + rad, r.y, side - rad, r.h), c.sidebar);
        cv.fill(Rect::new(r.x, r.y + rad, rad, r.h - 2 * rad), c.sidebar);
        cv.fill(Rect::new(r.x + side, r.y, one, r.h), c.border);
        let row = Rect::new(r.x + one, r.y + r.h / 2 - self.px(4.0), side - 2 * one, self.px(8.0));
        cv.rrect(row, rad / 2, c.selected);
        cv.fill(Rect::new(row.x + bar, row.y + row.h / 2 - one / 2, row.w / 2, one.max(2)), c.selected_text);
        for y in [r.y + gap, r.bottom() - gap - one] {
            cv.fill(Rect::new(row.x + bar, y, row.w * 2 / 3, one.max(2)), c.muted);
        }
        let x = r.x + side + gap + one;
        let s = r.h - 2 * gap;
        cv.rrect(Rect::new(x, r.y + gap, s, s), s * t.shape.avatar_radius / 100, c.avatars[0]);
        let x = x + s + gap;
        let w = r.right() - x - gap;
        cv.fill(Rect::new(x, r.y + gap, w * 2 / 5, bar), c.bright);
        cv.fill(Rect::new(x, r.y + r.h / 2 - bar / 2, w, bar), c.text);
        let low = r.bottom() - gap - bar;
        cv.fill(Rect::new(x, low, w / 2, bar), c.text);
        cv.rrect(Rect::new(x + w / 2 + gap, low - one, w / 2 - gap, bar + 2 * one), rad / 2, c.accent);
    }

    pub fn maker_view(&mut self, cv: &mut Canvas, m: &mut Maker) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (p, gap) = (self.px(14.0), self.px(8.0));
        let rad = self.px(t.shape.radius as f32);
        let whole = Rect::new(0, 0, self.size.0, self.size.1);
        // A click beside it must not throw the colours away.
        self.on(whole, Act::Block);
        let (row, foot, title) = (self.px(34.0), self.px(52.0), self.px(42.0));
        let shade = self.px(118.0);
        let named = i32::from(m.file.is_none());
        let high = named * (row + gap) + 5 * row + 6 * gap + shade + self.px(16.0 + 24.0 + 20.0) + gap / 2;
        let w = self.px(320.0).min(whole.w - gap);
        let h = (title + high + foot).min(whole.h - 2 * gap);
        let r = Rect::new(whole.w - w - (whole.w - w).min(p), (whole.h - h) / 2, w, h);
        self.panel(cv, r);
        let head = m.file.as_ref().map_or("New theme".into(), |f| format!("Change {f}"));
        let (x, w) = (r.x + p, w - 2 * p);
        self.txt(cv, &head, x, r.y + self.px(24.0), w, Face::Name, c.bright);

        let body = Rect::new(r.x + gap / 2, r.y + title, r.w - gap, r.h - title - foot);
        m.scroll = m.scroll.min((high - body.h).max(0) as f32);
        let old = cv.push_clip(body);
        let first = self.hits.len();
        let mut y = body.y - m.scroll as i32;
        if m.file.is_none() {
            self.maker_field(cv, m, NAME, Rect::new(x, y, w, row));
            y += row + gap;
        }
        let half = w / 2;
        let round = m.t.shape.radius > 0;
        let dark = tint::pole(m.raw[0]) == 0xffff_ffff;
        for (i, (s, d, on)) in [
            ("Dark", Do::Dark(true), dark),
            ("Light", Do::Dark(false), !dark),
            ("Round", Do::Round(true), round),
            ("Square", Do::Round(false), !round),
        ]
        .into_iter()
        .enumerate()
        {
            let i = i as i32;
            self.tab(cv, Rect::new(x + i % 2 * half, y + i / 2 * (row + gap / 2), half, row), s, Act::Make(d), on);
        }
        y += 2 * row + gap / 2 + gap;
        let field = self.px(104.0);
        for (i, s) in FIELDS.iter().enumerate() {
            let sw = Rect::new(x, y + self.px(5.0), self.px(24.0), self.px(24.0));
            let now = [c.bg, c.text, c.accent][i];
            cv.boxed(sw, rad.min(sw.w / 2), self.px(1.0), c.muted, now);
            let tx = sw.right() + gap;
            let col = if m.picking() == i { c.bright } else { c.muted };
            self.txt(cv, s, tx, y + row / 2, x + w - field - tx, Face::Ui, col);
            self.on(Rect::new(x, y, w, row), Act::Make(Do::Focus(i)));
            self.maker_field(cv, m, i, Rect::new(x + w - field, y, field, row));
            y += row + gap / 2;
        }
        y += gap / 2;
        self.picker_part(cv, m, Rect::new(x, y, w, shade), Rect::new(x, y + shade + gap, w, self.px(16.0)));
        y += shade + self.px(16.0) + 2 * gap;
        let n = ACCENTS.len() as i32;
        let s = self.px(24.0);
        for (i, a) in ACCENTS.into_iter().enumerate() {
            let q = Rect::new(x + i as i32 * (w - s) / (n - 1), y, s, s);
            let on = m.raw[ACCENT] == a;
            let edge = if on || self.hot(&q) { c.bright } else { a };
            cv.rrect(q, rad.min(s / 2), edge);
            cv.boxed(q.inset(self.px(2.0)), rad.min(s / 2), self.px(1.0), if on { c.raised } else { a }, a);
            self.on(q, Act::Make(Do::Accent(a)));
        }
        y += s + gap;
        let shifted: Vec<&str> =
            (0..3).filter(|i| m.raw[*i] != [c.bg, c.text, c.accent][*i]).map(|i| FIELDS[i]).collect();
        if let Some(one) = shifted.first() {
            let what = if shifted.len() == 1 { one } else { "Colours" };
            let s = format!("{what} shifted to stay readable");
            self.txt(cv, &s, x, y + self.px(10.0), w, Face::Small, c.muted);
        }
        cv.clip = old;
        for h in &mut self.hits[first..] {
            h.r = h.r.intersect(&body);
        }
        let b = Rect::new(r.right() - p - half, r.bottom() - foot + gap, half, row);
        self.button(cv, b, "Save", Act::Make(Do::Save(false)), true);
        self.button(cv, Rect { x, ..b }, "Cancel", Act::Close, false);
    }

    fn maker_field(&mut self, cv: &mut Canvas, m: &Maker, i: usize, r: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        let on = m.on == i;
        let wrong = i != NAME && m.good(i).is_none();
        let edge = if wrong {
            c.danger
        } else if on {
            c.accent
        } else {
            c.border
        };
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), edge, c.input);
        let (s, pad) = (&m.hex[i], self.px(10.0));
        let (x, cy, room) = (r.x + pad, r.y + r.h / 2, r.w - 2 * pad);
        let all = on && m.fresh && !s.is_empty();
        let tw = self.tw(s, Face::Ui).min(room);
        if all {
            let h = self.px(20.0);
            let mark = Rect::new(x - self.px(2.0), cy - h / 2, tw + self.px(4.0), h);
            cv.fill(mark, c.selected);
        }
        let (s, col) = match s.as_str() {
            "" => (if i == NAME { "Name" } else { "#rrggbb" }, c.faint),
            s if all => (s, c.selected_text),
            s => (s, c.text),
        };
        self.txt(cv, s, x, cy, room, Face::Ui, col);
        if on && !all {
            cv.fill(Rect::new(x + tw + 1, r.y + r.h / 4, self.px(2.0), r.h / 2), c.accent);
        }
        self.on(r, Act::Make(Do::Focus(i)));
    }

    /// The field of shades, and the strip of hues below it.
    fn picker_part(&mut self, cv: &mut Canvas, m: &mut Maker, field: Rect, strip: Rect) {
        m.at = [field, strip];
        let [h, s, v] = m.hsv;
        let part = |n: i32, len: i32| n as f32 / (len - 1).max(1) as f32;
        cv.shade(field, |x, y| tint::from_hsv([h, part(x, field.w), 1.0 - part(y, field.h)]));
        cv.shade(strip, |x, _| tint::from_hsv([part(x, strip.w), 1.0, 1.0]));
        let (d, one) = (self.px(12.0), self.px(2.0));
        let (mx, my) = (field.x + (s * field.w as f32) as i32, field.y + ((1.0 - v) * field.h as f32) as i32);
        let old = cv.push_clip(field);
        let dot = Rect::new(mx - d / 2, my - d / 2, d, d);
        let here = tint::from_hsv(m.hsv);
        cv.boxed(dot, d / 2, one, tint::pole(here), here);
        cv.clip = old;
        let old = cv.push_clip(strip);
        let mx = strip.x + (h * strip.w as f32) as i32;
        let bar = Rect::new(mx - self.px(4.0), strip.y, self.px(8.0), strip.h);
        cv.boxed(bar, 0, one, 0xff00_0000, 0xffff_ffff);
        cv.clip = old;
        self.on(field, Act::Make(Do::Grab(Grip::Shade)));
        self.on(strip, Act::Make(Do::Grab(Grip::Hue)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dusk() -> Theme {
        theme::parse("dusk", &theme::source("dusk").unwrap()).unwrap()
    }

    #[test]
    fn a_made_theme_is_known_until_it_is_edited() {
        let mut m = Maker::new(Some("x".into()), dusk(), dusk().fonts);
        // The text is too dark here, so the file has a lighter one.
        m.raw = [0xff20_2830, 0xff30_3030, 0xffcf_8a35];
        let src = m.theme().to_toml();
        assert!(untouched(&src));
        assert!(!untouched(&src.replace("[colors]", "# mine\n[colors]")));
        assert!(!untouched(&src.replace("danger = \"#", "danger = \"#00")));
        assert!(!untouched(&theme::source("dusk").unwrap()));
        // Opening the file again and saving it changes nothing.
        let t = theme::parse("x", &src).unwrap();
        let again = Maker::new(Some("x".into()), t.clone(), t.fonts.clone());
        assert_eq!(again.theme().to_toml(), src);
    }

    #[test]
    fn the_picker_and_the_fields_agree() {
        let mut m = Maker::new(Some("x".into()), dusk(), dusk().fonts);
        m.at = [Rect::new(10, 10, 101, 101), Rect::new(10, 120, 101, 10)];
        m.focus(0);
        m.drag(Grip::Hue, -50, 0);
        m.drag(Grip::Shade, 500, -500);
        assert_eq!((m.raw[0], m.hex[0].as_str()), (0xffff_0000, "#ff0000"));
        m.drag(Grip::Shade, 10, 500);
        assert_eq!(m.raw[0], 0xff00_0000);
        // Black has no hue, but the strip stays where it was.
        m.drag(Grip::Hue, 60, 0);
        m.drag(Grip::Shade, 110, 10);
        assert_eq!(m.raw[0], 0xff00_ffff);
        m.focus(1);
        m.paste(" #12345 ");
        assert_eq!(m.raw[1], dusk().colors.text);
        assert!(m.good(1).is_none());
        m.paste("6");
        assert_eq!(m.raw[1], 0xff12_3456);
    }

    #[test]
    fn only_plain_names() {
        for bad in ["", "  ", "../x", "a/b", "a.b", ".x", "a\nb", "a\u{202e}b", &"x".repeat(33)] {
            assert_eq!(clean_name(bad), None, "{bad:?}");
        }
        assert_eq!(clean_name(" Größe 2_a-b ").as_deref(), Some("Größe 2_a-b"));
    }

    #[test]
    fn what_friends_send_is_checked() {
        let good = |s: &str| shared(s).map(|r| r.0);
        assert_eq!(good("# nyxr theme: moss\n[colors]\naccent = \"#88aa66\"").as_deref(), Ok("moss"));
        assert_eq!(good("# nyxr theme: ../../moss\n[colors]\naccent = \"#88aa66\"").as_deref(), Ok("shared"));
        for (n, _) in [("wired", 0), ("page", 0), ("carbon", 0)] {
            assert_eq!(good(&theme::source(n).unwrap()).as_deref(), Ok("shared"));
        }
        let deep = format!("[colors]\nbg = {}", "[".repeat(9000));
        for bad in [
            "",
            "hello there",
            "x = 1",
            "base = \"/etc/passwd\"\n[colors]",
            "[colors]\nbg = \"red\"",
            "[colors]\nbg = \"#é12345\"",
            "[colors]\nnope = \"#ffffff\"",
            "[colors]\nbg = \"#00000000\"",
            "[colors]\ntext = \"#100e18\"",
            "[colors]\ntext = \"#ffffff00\"",
            "[colors]\nselected = \"#ffffff\"",
            "[shape]\nauthor_prefix = \"far too long for this\"",
            "[shape]\nauthor_suffix = \"\\u202e\"",
            "[shape]\nradius = 99999999999999999999",
            "[fonts]\nui = \"a\\nb\"",
            "[files]\nx = 1\n[colors]",
            &deep,
            &format!("[colors]\n#{}", "x".repeat(theme::MOST)),
        ] {
            let e = good(bad).expect_err(bad);
            assert!(e.len() < 400 && !e.contains('\n'), "{e:?}");
        }
        assert!(good(&format!("[fonts]\nui = \"{}\"", "x".repeat(300))).is_err());
    }
}
