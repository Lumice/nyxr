//! The window of the server and channel settings, and what its pages are made of. A page
//! is a list of items that say what they show and what a click on them does.

use super::desk::{Desk, Of, Pad, Slide};
use super::*;
use crate::bars::Pane;
use crate::icons::{Glyph, Sign};
use crate::images::ImgReq;
use crate::tint;
use std::collections::HashMap;
use std::rc::Rc;

/// How wide the handle of a slider is.
pub const KNOB: f32 = 12.0;

/// One entry of the list on the left.
pub enum Entry {
    Head(String),
    Gap,
    Page {
        sign: Option<Sign>,
        text: String,
        act: Act,
        on: bool,
        danger: bool,
    },
    /// A role or a person.
    Who {
        dot: Option<Color>,
        face: Option<Box<User>>,
        text: String,
        /// Below the name.
        sub: String,
        end: String,
        act: Act,
        alt: Option<Act>,
        on: bool,
        /// Has changes that aren't saved.
        changed: bool,
    },
    Find {
        q: String,
        hint: &'static str,
        focus: bool,
        act: Act,
    },
    Button(String, Act),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Quiet,
    Good,
    Warn,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Plain,
    Strong,
    Danger,
}

/// A picture that can be changed.
pub enum Show {
    /// One that is here already.
    Mine(std::rc::Rc<crate::canvas::Img>),
    /// There is none. The first letter of a name stands in, if there is one.
    None(String, Id),
    Url(String),
    /// Just chosen, and not sent yet.
    New(Of, String),
}

pub enum Item {
    /// A heading, and more about what follows.
    Head(String, String),
    Text(String),
    Notice(Tone, String, Vec<(String, Act)>),
    Gap(f32),
    Field {
        label: String,
        help: String,
        q: String,
        hint: &'static str,
        /// Stands before what is typed.
        lead: String,
        focus: bool,
        act: Option<Act>,
        most: usize,
        /// What is wrong with it.
        bad: String,
    },
    /// Text of several lines. The one being edited has its editor in the desk.
    Area {
        label: String,
        help: String,
        q: String,
        hint: &'static str,
        focus: bool,
        act: Option<Act>,
        most: usize,
    },
    Switch {
        text: String,
        help: String,
        on: bool,
        act: Option<Act>,
        /// Why it can't be changed, or what to know before doing so.
        why: String,
    },
    /// One of several choices, with what it means.
    Card {
        sign: Option<Sign>,
        text: String,
        help: String,
        on: bool,
        act: Option<Act>,
        dot: Option<Color>,
    },
    /// Opens a menu to choose from.
    Choose {
        text: String,
        help: String,
        now: String,
        act: Option<Act>,
    },
    Slider {
        text: String,
        help: String,
        now: String,
        /// Which of the stops it is at.
        at: usize,
        stops: usize,
        act: Option<Box<Slide>>,
    },
    Picture {
        label: String,
        help: String,
        show: Show,
        size: (f32, f32),
        round: bool,
        acts: Vec<(String, Act)>,
    },
    Colours(Vec<(Color, Act, bool)>),
    Buttons(Vec<(String, Act, Style)>),
    Tabs(Vec<(String, Act, bool)>),
    /// Denied, left open or allowed in a channel.
    Rule {
        text: String,
        help: String,
        now: Option<bool>,
        acts: [Option<Act>; 3],
        /// What comes of it, and whether that is good.
        note: (String, Option<bool>),
    },
    /// What a message by someone with this role looks like.
    Sample(Color, Option<Box<str>>),
    Row(Box<Line>),
}

impl Item {
    pub fn head(s: &str) -> Item {
        Item::Head(s.into(), String::new())
    }

    pub fn button(s: &str, act: Act, style: Style) -> Item {
        Item::Buttons(vec![(s.into(), act, style)])
    }
}

/// One page of the settings.
pub struct Sheet {
    pub title: String,
    pub dot: Option<Color>,
    pub about: String,
    pub body: Body,
}

pub enum Body {
    Items(Vec<Item>),
    /// Rows, the way other windows have them.
    List(Listing),
}

/// Text broken into lines, for as long as nothing about it changes.
#[derive(Default)]
pub struct Wraps(HashMap<(String, i32, u32), Rc<Vec<String>>>);

/// Breaks text at its spaces. `wide` measures a piece of it.
fn broken(s: &str, w: i32, wide: &mut dyn FnMut(&str) -> i32) -> Vec<String> {
    let space = wide(" ").max(1);
    let mut lines = Vec::new();
    for part in s.split('\n') {
        let (mut line, mut used) = (String::new(), 0);
        for word in part.split(' ') {
            let long = wide(word);
            if used > 0 && used + space + long > w {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            if long > w {
                // An address or the like, cut wherever it has to be.
                for c in word.chars() {
                    let one = wide(c.encode_utf8(&mut [0; 4]));
                    if used > 0 && used + one > w {
                        lines.push(std::mem::take(&mut line));
                        used = 0;
                    }
                    line.push(c);
                    used += one;
                }
                continue;
            }
            if used > 0 {
                line.push(' ');
                used += space;
            }
            line.push_str(word);
            used += long;
        }
        lines.push(line);
    }
    lines
}

impl App {
    pub(crate) fn wrap(&mut self, s: &str, w: i32, f: Face) -> Rc<Vec<String>> {
        if s.is_empty() {
            return Rc::default();
        }
        // The width of one letter says which font and size this is for.
        let key = (s.to_string(), w, (self.tw("m", f) * 64 + self.tw("i", f)) as u32);
        if let Some(l) = self.wraps.0.get(&key) {
            return l.clone();
        }
        if self.wraps.0.len() > 600 {
            self.wraps.0.clear();
        }
        let lines = Rc::new(broken(s, w.max(1), &mut |s| self.tw(s, f)));
        self.wraps.0.insert(key, lines.clone());
        lines
    }

    fn line_height(&self, f: Face) -> i32 {
        let size = self.theme.fonts.size * if f == Face::Small { 0.82 } else { 1.0 };
        (size * self.scale * 1.42).round() as i32
    }

    /// How tall text is once it is broken into lines.
    pub(super) fn para_h(&mut self, s: &str, w: i32, f: Face) -> i32 {
        self.wrap(s, w, f).len() as i32 * self.line_height(f)
    }

    /// Text in several lines from `y` on. Returns where it ends.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn para(&mut self, cv: &mut Canvas, s: &str, x: i32, y: i32, w: i32, f: Face, col: Color) -> i32 {
        let lh = self.line_height(f);
        let lines = self.wrap(s, w, f);
        for (i, l) in lines.iter().enumerate() {
            let cy = y + i as i32 * lh + lh / 2;
            if cv.visible(&Rect::new(x, cy - lh / 2, w, lh)) {
                self.txt(cv, l, x, cy, w + 4, f, col);
            }
        }
        y + lines.len() as i32 * lh
    }

    /// Something that can be clicked, as far as it is in sight.
    fn on_in(&mut self, view: &Rect, r: Rect, act: Act) {
        let r = r.intersect(view);
        if !r.empty() {
            self.on(r, act);
        }
    }

    // ---- the window ----

    /// Draws the window and the list on the left, and returns where the page goes.
    pub(crate) fn desk_shell(
        &mut self,
        cv: &mut Canvas,
        title: &str,
        mut side: Vec<Entry>,
        desk: &mut Desk,
        sheet: &Sheet,
    ) -> Rect {
        let t = self.theme.clone();
        let c = &t.colors;
        let pad = self.px(EDGE);
        self.strip = Rect::default();
        let (w, h) = (self.px(1100.0).min(self.size.0 - 2 * pad), self.px(840.0).min(self.size.1 - 2 * pad));
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 2, w, h);
        let r = if self.paged() {
            self.full_panel(cv)
        } else {
            self.panel(cv, r);
            r
        };
        let wide = self.size.0 >= self.px(720.0);
        let side_button = self.target_height(28.);
        let close = Rect::new(r.right() - pad - side_button, r.y + self.px(12.0), side_button, side_button);
        let mut x = r.x + pad;
        desk.side_at = Rect::default();
        if wide {
            let line = self.px(t.shape.border.max(1) as f32);
            let place = Rect::new(r.x + line, r.y + line, self.px(226.0), r.h - 2 * line);
            cv.fill(Rect::new(place.right(), place.y, self.px(1.0), place.h), c.border);
            self.txt(cv, title, place.x + pad, r.y + self.px(26.0), place.w - 2 * pad, Face::Name, c.bright);
            let top = self.px(46.0);
            let list = Rect::new(place.x, place.y + top, place.w, place.h - top - self.px(6.0));
            self.entries_view(cv, list, std::mem::take(&mut side), desk);
            x = place.right() + self.px(28.0);
        }
        self.cross(cv, close, Act::Close);
        let mut y = r.y + self.px(12.0);
        let right = r.right() - if wide { self.px(28.0) } else { pad };
        let mut room = close.x - pad - x;
        let mut heading = sheet.title.as_str();
        if !wide {
            // The list is a menu here.
            let mut items: Vec<(String, Act)> = Vec::new();
            let mut now = String::from("Pages");
            for e in side {
                match e {
                    Entry::Page { text, act, on, .. } | Entry::Who { text, act, on, .. } => {
                        if on {
                            now.clone_from(&text);
                        }
                        items.push((text, act));
                    }
                    Entry::Head(_) | Entry::Gap => items.push(gap()),
                    Entry::Button(text, act) => items.push((text, act)),
                    Entry::Find { .. } => {}
                }
            }
            if self.touch.on && now == sheet.title {
                heading = title;
            }
            let act = Act::More(items);
            let bw = self.framed_width(&now, &act).min(room / 2);
            let ink = self.ink();
            self.framed(cv, Rect::new(close.x - pad - bw, y, bw, side_button), None, &now, act, ink);
            room -= bw + pad;
        }
        let cy = y + side_button / 2;
        let mut tx = x;
        if let Some(dot) = sheet.dot {
            let d = self.px(12.0);
            cv.rrect(Rect::new(tx, cy - d / 2, d, d), d / 2, dot);
            tx += d + self.px(8.0);
        }
        self.txt(cv, heading, tx, cy, room - (tx - x), Face::Name, c.bright);
        y += if self.touch.on { side_button + self.px(6.) } else { self.px(34.) };
        if !sheet.about.is_empty() && r.h > self.px(400.0) {
            y = self.para(cv, &sheet.about, x, y - self.px(3.0), right - x, Face::Small, c.muted) + self.px(10.0);
        }
        self.rule(cv, x, y, right - x);
        y += self.px(8.0);
        let mut area = Rect::new(x, y, right - x, r.bottom() - y - pad / 2);
        if desk.dirty() {
            let h = self.px(50.0);
            area.h -= h + self.px(6.0);
            self.unsaved_bar(cv, Rect::new(area.x, area.bottom() + self.px(6.0), area.w, h - self.px(4.0)), desk);
        }
        area
    }

    /// What is changed and not saved, and the two ways out of that.
    fn unsaved_bar(&mut self, cv: &mut Canvas, r: Rect, desk: &Desk) {
        let t = self.theme.clone();
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32);
        let pad = self.px(EDGE);
        let edge = if desk.warned { c.danger } else { c.accent };
        cv.boxed(r, rad, self.px(if desk.warned { 2.0 } else { 1.0 }), edge, c.bg);
        let h = self.px(32.0);
        let y = r.y + (r.h - h) / 2;
        let mut x = r.right() - self.px(8.0);
        if !desk.busy {
            for (s, act, strong) in
                [("Save changes", Act::Desk(desk::Do::Save), true), ("Reset", Act::Desk(desk::Do::Reset), false)]
            {
                let w = self.tw(s, Face::Ui) + self.px(28.0);
                x -= w;
                self.button(cv, Rect::new(x, y, w, h), s, act, strong);
                x -= self.px(4.0);
            }
        }
        let words = match (desk.busy, desk.warned) {
            (true, _) => "Saving",
            (_, true) => "Save or reset your changes first",
            _ => "You have unsaved changes",
        };
        let col = if desk.warned { c.danger } else { c.bright };
        self.txt(cv, words, r.x + pad, r.y + r.h / 2, x - r.x - pad, Face::Ui, col);
    }

    fn entries_view(&mut self, cv: &mut Canvas, list: Rect, side: Vec<Entry>, desk: &mut Desk) {
        let t = self.theme.clone();
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32);
        let (edge, inner) = (self.px(8.0), self.px(8.0));
        let icons = self.cfg.icons;
        let tall = |e: &Entry| match e {
            Entry::Head(_) => 32.0,
            Entry::Gap => 10.0,
            Entry::Page { .. } => 34.0,
            Entry::Who { sub, .. } if !sub.is_empty() => 44.0,
            Entry::Who { .. } => 32.0,
            Entry::Find { .. } | Entry::Button(..) => 40.0,
        };
        let total: i32 = side.iter().map(|e| self.px(tall(e))).sum();
        desk.side = desk.side.clamp(0.0, (total - list.h).max(0) as f32);
        desk.side_at = list;
        let old = cv.push_clip(list);
        let mut y = list.y - desk.side as i32;
        for e in side {
            let row = Rect::new(list.x, y, list.w, self.px(tall(&e)));
            y += row.h;
            let seen = row.intersect(&list);
            if seen.empty() {
                continue;
            }
            let b = Rect::new(row.x + edge, row.y + self.px(1.0), row.w - 2 * edge, row.h - self.px(2.0));
            let cy = b.y + b.h / 2;
            match e {
                Entry::Gap => cv.fill(Rect::new(b.x + inner, cy, b.w - 2 * inner, self.px(1.0)), c.border),
                Entry::Head(s) => {
                    self.txt(cv, &s, b.x + inner, row.bottom() - self.px(11.0), b.w - inner, Face::Small, c.muted);
                }
                Entry::Page { sign, text, act, on, danger } => {
                    let hot = self.hot(&b.intersect(&list));
                    if on || hot {
                        cv.rrect(b, rad, if on { c.selected } else { c.hover });
                    }
                    let col = match (on, danger, hot) {
                        (true, ..) => c.selected_text,
                        (_, true, _) => c.danger,
                        (_, _, true) => c.bright,
                        _ => c.text,
                    };
                    let mut x = b.x + inner;
                    if let Some(s) = sign.filter(|_| icons) {
                        let n = self.px(17.0);
                        let quiet = if on || danger || hot { col } else { c.muted };
                        self.drawing(cv, s, Rect::new(x, cy - n / 2, n, n), n, quiet);
                        x += n + self.px(9.0);
                    }
                    self.txt(cv, &text, x, cy, b.right() - x - inner / 2, Face::Ui, col);
                    self.on_in(&list, b, act);
                }
                Entry::Who { dot, face, text, sub, end, act, alt, on, changed } => {
                    let hot = self.hot(&b.intersect(&list));
                    if on || hot {
                        cv.rrect(b, rad, if on { c.selected } else { c.hover });
                    }
                    let mut x = b.x + inner;
                    if let Some(u) = &face {
                        let n = self.px(20.0);
                        self.avatar(cv, Rect::new(x, cy - n / 2, n, n), u, 0);
                        x += n + self.px(8.0);
                    } else {
                        let n = self.px(10.0);
                        cv.rrect(Rect::new(x, cy - n / 2, n, n), n / 2, dot.unwrap_or(c.faint));
                        x += n + self.px(8.0);
                    }
                    let (col, quiet) = if on { (c.selected_text, c.selected_text) } else { (c.text, c.muted) };
                    let mut right = b.right() - inner;
                    if !end.is_empty() {
                        let w = self.tw(&end, Face::Small);
                        right -= w;
                        self.txt(cv, &end, right, cy, w, Face::Small, quiet);
                        right -= inner;
                    }
                    if changed {
                        let n = self.px(6.0);
                        right -= n;
                        cv.rrect(Rect::new(right, cy - n / 2, n, n), n / 2, if on { col } else { c.accent });
                        right -= inner;
                    }
                    let off = if sub.is_empty() { 0 } else { self.px(8.0) };
                    let col = if on || !hot { col } else { c.bright };
                    self.txt(cv, &text, x, cy - off, right - x, Face::Ui, col);
                    if !sub.is_empty() {
                        self.txt(cv, &sub, x, cy + off, right - x, Face::Small, quiet);
                    }
                    let r = b.intersect(&list);
                    self.hits.push(Hit { r, act, alt });
                }
                Entry::Find { q, hint, focus, act } => {
                    let r = Rect { y: b.y + self.px(1.0), h: self.px(32.0), ..b };
                    self.one_line(cv, r, &list, &q, hint, focus, act);
                }
                Entry::Button(s, act) => {
                    let r = Rect { y: b.y + self.px(1.0), h: self.px(32.0), ..b };
                    let ink = self.ink();
                    self.framed(cv, r, Some(&list), &s, act, ink);
                }
            }
        }
        cv.clip = old;
        self.bar_beside(cv, Pane::Side, list, total, desk.side);
    }

    /// A field of one line. Without the cursor a click brings it there.
    #[allow(clippy::too_many_arguments)]
    fn one_line(&mut self, cv: &mut Canvas, r: Rect, view: &Rect, q: &str, hint: &str, focus: bool, act: Act) {
        if focus {
            self.field(cv, r, q, hint);
            self.on_in(view, r, Act::Block);
            return;
        }
        let t = self.theme.clone();
        let c = &t.colors;
        let hot = self.hot(&r.intersect(view));
        let edge = if hot { c.muted } else { self.ink().edge };
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), edge, c.input);
        let (s, col) = if q.is_empty() { (hint, c.faint) } else { (q, c.text) };
        self.txt(cv, s, r.x + self.px(10.0), r.y + r.h / 2, r.w - self.px(20.0), Face::Ui, col);
        self.on_in(view, r, act);
    }

    // ---- the pages ----

    /// How much room the text of an item leaves to what stands on its right.
    fn beside(&self, w: i32, control: f32) -> i32 {
        (w - self.px(control)).max(w / 3)
    }

    fn item_h(&mut self, it: &mut Item, area: Rect) -> i32 {
        let w = area.w;
        let gap = self.px(10.0);
        let label = |a: &mut App, label: &str, help: &str| {
            let name = if label.is_empty() { 0 } else { a.px(22.0) };
            let more = if help.is_empty() { 0 } else { a.para_h(help, w, Face::Small) + a.px(6.0) };
            name + more
        };
        match it {
            Item::Head(_, about) => {
                let more = if about.is_empty() { 0 } else { self.para_h(about, w, Face::Small) + self.px(6.0) };
                self.px(46.0) + more
            }
            Item::Text(s) => self.para_h(s, w, Face::Small) + gap,
            Item::Notice(_, s, acts) => {
                let below = if acts.is_empty() { 0 } else { self.px(36.0) };
                self.para_h(s, w - self.px(28.0), Face::Ui) + self.px(20.0) + below + gap
            }
            Item::Gap(n) => self.px(*n),
            Item::Field { label: l, help, bad, .. } => {
                let bad = if bad.is_empty() { 0 } else { self.px(20.0) };
                label(self, l, help) + self.target_height(36.0) + bad + gap
            }
            Item::Area { label: l, help, .. } => label(self, l, help) + self.px(96.0) + gap,
            Item::Switch { text, help, why, .. } => {
                let room = self.beside(w, 64.0);
                let mut h = if self.touch.on {
                    (self.para_h(text, room, Face::Ui) + self.px(18.)).max(self.px(44.))
                } else {
                    self.px(38.)
                };
                for s in [&*help, &*why].into_iter().filter(|s| !s.is_empty()) {
                    h += self.para_h(s, room, Face::Small);
                }
                h + if help.is_empty() && why.is_empty() { 0 } else { self.px(4.0) }
            }
            Item::Card { help, .. } => {
                let room = w - self.px(76.0);
                let more = if help.is_empty() { 0 } else { self.para_h(help, room, Face::Small) + self.px(3.0) };
                self.px(38.0) + more + self.px(6.0)
            }
            Item::Choose { help, .. } => {
                let room = self.beside(w, 240.0);
                let more = if help.is_empty() { 0 } else { self.para_h(help, room, Face::Small) + self.px(4.0) };
                (self.px(38.0) + more).max(self.px(46.0))
            }
            Item::Slider { help, .. } => {
                let more = if help.is_empty() { 0 } else { self.para_h(help, w, Face::Small) + self.px(4.0) };
                self.px(66.0) + more
            }
            Item::Picture { size, help, .. } => {
                let (pw, ph) = (self.px(size.0).min(w), self.px(size.1));
                if w - pw < self.px(200.0) {
                    // The words stand below it.
                    return ph
                        + self.px(if self.touch.on { 80. } else { 66. })
                        + self.para_h(help, w, Face::Small)
                        + 2 * gap;
                }
                let text = self.px(if self.touch.on { 76. } else { 62. })
                    + self.para_h(help, w - pw - self.px(20.0), Face::Small);
                ph.max(text) + 2 * gap
            }
            Item::Colours(v) => {
                let each = self.px(30.0);
                let rows = (v.len() as i32 * each + w - 1) / w.max(1);
                rows.max(1) * each + gap
            }
            Item::Buttons(v) => {
                let step = self.px(if self.touch.on { 50. } else { 38. });
                let rows = self.button_places(v, w).last().map_or(1, |r| r.y / step + 1);
                rows * step + self.px(6.0)
            }
            Item::Tabs(_) => self.px(46.0),
            Item::Rule { help, note, .. } => {
                let room = self.beside(w, 130.0);
                let mut h = self.px(38.0);
                for s in [&*help, &note.0].into_iter().filter(|s| !s.is_empty()) {
                    h += self.para_h(s, room, Face::Small);
                }
                h + self.px(4.0)
            }
            Item::Sample(..) => self.px(72.0),
            Item::Row(l) => self.fit(l, area).h,
        }
    }

    /// Where each of some buttons goes, in rows from the left.
    fn button_places(&mut self, v: &[(String, Act, Style)], w: i32) -> Vec<Rect> {
        let (mut x, mut y) = (0, 0);
        let mut out = Vec::new();
        for (s, act, _) in v {
            let bw = self.framed_width(s, act).min(w);
            if x > 0 && x + bw > w {
                (x, y) = (0, y + self.px(if self.touch.on { 50. } else { 38. }));
            }
            out.push(Rect::new(x, y, bw, self.target_height(32.0)));
            x += bw + self.px(8.0);
        }
        out
    }

    /// Draws the items of a page, and returns how far they are scrolled.
    pub(crate) fn items_view(
        &mut self,
        cv: &mut Canvas,
        area: Rect,
        mut items: Vec<Item>,
        scroll: f32,
        mut desk: Option<&mut Desk>,
    ) -> f32 {
        let pad = self.px(EDGE);
        let heights: Vec<i32> = items.iter_mut().map(|i| self.item_h(i, area)).collect();
        let total: i32 = heights.iter().sum();
        let view = Rect::new(area.x - pad / 2, area.y, area.w + pad, area.h);
        let scroll = scroll.clamp(0.0, (total - view.h).max(0) as f32);
        let old = cv.push_clip(view);
        self.haul.page = view;
        self.haul.spots.clear();
        if let Some(p) = desk.as_mut().and_then(|d| d.pad.as_mut()) {
            p.at = Rect::default();
        }
        let ink = self.ink();
        let mut y = view.y - scroll as i32;
        let mut parted = false;
        for (it, h) in items.into_iter().zip(heights) {
            let r = Rect::new(area.x, y, area.w, h);
            y += h;
            // Rows below each other have a line between them.
            let row = matches!(it, Item::Switch { .. } | Item::Choose { .. } | Item::Slider { .. } | Item::Rule { .. })
                || matches!(&it, Item::Row(l) if !l.head);
            let line = std::mem::replace(&mut parted, row) && row;
            // Not whether it has to be drawn: it can be clicked in any case.
            if r.intersect(&view).empty() {
                continue;
            }
            if line {
                cv.fill(Rect::new(r.x, r.y, r.w, self.px(1.0)), ink.line);
            }
            self.item_view(cv, area, view, r, it, desk.as_deref_mut(), ink);
        }
        cv.clip = old;
        self.bar_beside(cv, Pane::Page, view, total, scroll);
        scroll
    }

    /// The name of a field and what there is to know about it. Returns where the field goes.
    #[allow(clippy::too_many_arguments)]
    fn label_view(&mut self, cv: &mut Canvas, r: Rect, label: &str, help: &str, count: (usize, usize)) -> i32 {
        let c = self.theme.colors.clone();
        let mut y = r.y;
        if !label.is_empty() {
            self.txt(cv, label, r.x, y + self.px(9.0), r.w, Face::Ui, c.bright);
            // Only near the limit.
            if count.1 > 0 && count.0 * 5 >= count.1 * 4 {
                let s = format!("{} of {}", count.0, count.1);
                let w = self.tw(&s, Face::Small);
                self.txt(cv, &s, r.right() - w, y + self.px(9.0), w, Face::Small, c.muted);
            }
            y += self.px(22.0);
        }
        if !help.is_empty() {
            y = self.para(cv, help, r.x, y - self.px(2.0), r.w, Face::Small, c.muted) + self.px(6.0) + self.px(2.0);
        }
        y
    }

    #[allow(clippy::too_many_arguments)]
    fn item_view(
        &mut self,
        cv: &mut Canvas,
        area: Rect,
        view: Rect,
        r: Rect,
        it: Item,
        desk: Option<&mut Desk>,
        ink: Ink,
    ) {
        let t = self.theme.clone();
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32);
        let one = self.px(1.0);
        let units = |s: &str| s.encode_utf16().count();
        match it {
            Item::Gap(_) => {}
            Item::Head(s, about) => {
                self.head_view(cv, &s, r.x, r.right(), r.y + self.px(28.0));
                self.para(cv, &about, r.x, r.y + self.px(42.0), r.w, Face::Small, c.muted);
            }
            Item::Text(s) => {
                self.para(cv, &s, r.x, r.y, r.w, Face::Small, c.muted);
            }
            Item::Notice(tone, s, acts) => {
                let edge = match tone {
                    Tone::Quiet => ink.edge,
                    Tone::Good => c.online,
                    Tone::Warn => c.idle,
                };
                let b = Rect { h: r.h - self.px(10.0), ..r };
                cv.boxed(b, rad, one, edge, tint::mix(c.bg, edge, 0.08));
                let side = self.px(3.0);
                cv.fill(Rect::new(b.x + one, b.y + rad.max(one), side, b.h - 2 * rad.max(one)), edge);
                let x = b.x + self.px(16.0);
                let y = self.para(cv, &s, x, b.y + self.px(10.0), b.w - self.px(28.0), Face::Ui, c.text);
                let mut x = x;
                for (s, act) in acts {
                    let w = self.framed_width(&s, &act);
                    self.framed(cv, Rect::new(x, y + self.px(6.0), w, self.px(30.0)), Some(&view), &s, act, ink);
                    x += w + self.px(8.0);
                }
            }
            Item::Field { label, help, q, hint, lead, focus, act, most, bad } => {
                let y = self.label_view(cv, r, &label, &help, (units(&q), most));
                let mut f = Rect::new(r.x, y, r.w, self.target_height(36.0));
                if !lead.is_empty() {
                    let w = (self.tw(&lead, Face::Ui) + self.px(10.0)).min(f.w / 2);
                    self.txt(cv, &lead, f.x, f.y + f.h / 2, w, Face::Ui, c.muted);
                    f.x += w;
                    f.w -= w;
                }
                match act {
                    Some(act) => self.one_line(cv, f, &view, &q, hint, focus, act),
                    None => {
                        cv.boxed(f, rad, one, ink.line, c.bg);
                        let s = if q.is_empty() { hint } else { &q };
                        self.txt(cv, s, f.x + self.px(10.0), f.y + f.h / 2, f.w - self.px(20.0), Face::Ui, c.muted);
                    }
                }
                if !bad.is_empty() {
                    self.txt(cv, &bad, f.x, f.bottom() + self.px(11.0), f.w, Face::Small, c.danger);
                }
            }
            Item::Area { label, help, q, hint, focus, act, most } => {
                let y = self.label_view(cv, r, &label, &help, (units(&q), most));
                let f = Rect::new(r.x, y, r.w, self.px(96.0));
                let text = f.inset(self.px(9.0));
                let pad = desk.and_then(|d| d.pad.as_mut()).filter(|_| focus);
                let live = act.is_some();
                let edge = if pad.is_some() { c.accent } else { ink.edge };
                cv.boxed(f, rad, one, edge, if live { c.input } else { c.bg });
                let clip = cv.push_clip(text.inset(-self.px(2.0)));
                match pad {
                    Some(p) => self.pad_view(cv, p, text, view),
                    None => {
                        let (s, col) = if q.is_empty() { (hint, c.faint) } else { (&*q, c.text) };
                        self.para(cv, s, text.x, text.y, text.w, Face::Ui, if live { col } else { c.muted });
                    }
                }
                cv.clip = clip;
                if let Some(act) = act {
                    self.on_in(&view, f, act);
                }
            }
            Item::Switch { text, help, on, act, why } => {
                let live = act.is_some();
                let room = self.beside(r.w, 64.0);
                let hot = self.hot(&r.intersect(&view)) && live;
                if hot {
                    let wide = Rect::new(view.x, r.y + one, view.w, r.h - one);
                    cv.rrect(wide, rad, c.hover);
                }
                let cy = r.y + self.px(19.0);
                let col = if live { c.bright } else { c.muted };
                let mut y = if self.touch.on {
                    self.para(cv, &text, r.x, r.y + self.px(9.), room, Face::Ui, col) + self.px(4.)
                } else {
                    self.txt(cv, &text, r.x, cy, room, Face::Ui, col);
                    r.y + self.px(33.)
                };
                if !help.is_empty() {
                    y = self.para(cv, &help, r.x, y, room, Face::Small, c.muted);
                }
                if !why.is_empty() {
                    let col = tint::readable(c.idle, &[c.raised, c.bg], 4.5);
                    self.para(cv, &why, r.x, y, room, Face::Small, col);
                }
                let (w, h) = (self.px(36.0), self.px(20.0));
                self.mark_box(cv, Rect::new(r.right() - w, cy - h / 2, w, h), Mark::Switch, on, live, ink);
                if let Some(act) = act {
                    self.on_in(&view, Rect { x: view.x, w: view.w, ..r }, act);
                }
            }
            Item::Card { sign, text, help, on, act, dot } => {
                let live = act.is_some() || on;
                let b = Rect { h: r.h - self.px(6.0), ..r };
                let hot = self.hot(&b.intersect(&view)) && act.is_some();
                let edge = if on { c.accent } else { ink.edge };
                let back = match (on, hot) {
                    (true, _) => tint::mix(c.bg, c.accent, 0.10),
                    (_, true) => tint::over(c.bg, c.hover),
                    _ => c.bg,
                };
                cv.boxed(b, rad, one, edge, back);
                let cy = b.y + self.px(19.0);
                let s = self.px(18.0);
                self.mark_box(cv, Rect::new(b.x + self.px(12.0), cy - s / 2, s, s), Mark::One, on, live, ink);
                let mut x = b.x + self.px(42.0);
                let below = x;
                if let Some(sign) = sign.filter(|_| self.cfg.icons) {
                    self.drawing(cv, sign, Rect::new(x, cy - s / 2, s, s), s, if on { c.bright } else { c.muted });
                    x += s + self.px(8.0);
                }
                if let Some(dot) = dot {
                    let d = self.px(9.0);
                    cv.rrect(Rect::new(x, cy - d / 2, d, d), d / 2, dot);
                    x += d + self.px(8.0);
                }
                let room = b.right() - x - self.px(12.0);
                self.txt(cv, &text, x, cy, room, Face::Ui, if live { c.bright } else { c.muted });
                let y = b.y + self.px(33.0);
                self.para(cv, &help, below, y, r.w - self.px(76.0), Face::Small, c.muted);
                if let Some(act) = act {
                    self.on_in(&view, b, act);
                }
            }
            Item::Choose { text, help, now, act } => {
                let room = self.beside(r.w, 240.0);
                let cy = if help.is_empty() { r.y + r.h / 2 } else { r.y + self.px(19.0) };
                self.txt(cv, &text, r.x, cy, room, Face::Ui, if act.is_some() { c.bright } else { c.muted });
                self.para(cv, &help, r.x, r.y + self.px(33.0), room, Face::Small, c.muted);
                let w = self.px(220.0).min(r.w - room);
                let h = self.target_height(32.);
                let b = Rect::new(r.right() - w, r.y + (r.h - h) / 2, w, h);
                let live = act.is_some();
                let hot = live && self.hot(&b.intersect(&view));
                cv.boxed(b, rad, one, if hot { c.muted } else { ink.edge }, if live { c.input } else { c.bg });
                let col = if live { c.text } else { c.muted };
                self.txt(cv, &now, b.x + self.px(10.0), b.y + b.h / 2, b.w - self.px(34.0), Face::Ui, col);
                self.arrow(cv, b.right() - self.px(14.0), b.y + b.h / 2, true, c.muted);
                if let Some(act) = act {
                    self.on_in(&view, b, act);
                }
            }
            Item::Slider { text, help, now, at, stops, act } => {
                let cy = r.y + self.px(19.0);
                let w = self.tw(&now, Face::Ui);
                let live = act.is_some();
                self.txt(cv, &text, r.x, cy, r.w - w - self.px(12.0), Face::Ui, if live { c.bright } else { c.muted });
                self.txt(cv, &now, r.right() - w, cy, w, Face::Ui, c.accent);
                let y = self.para(cv, &help, r.x, r.y + self.px(33.0), r.w, Face::Small, c.muted);
                self.track_view(cv, Rect::new(r.x, y, r.w, self.px(28.0)), (at, stops), act, &view, ink);
            }
            Item::Picture { label, help, show, size, round, acts } => {
                let (pw, ph) = (self.px(size.0).min(r.w), self.px(size.1));
                let p = Rect::new(r.x, r.y + self.px(4.0), pw, ph);
                let prad = if round { p.w * t.shape.avatar_radius.min(50) / 100 } else { rad };
                match show {
                    Show::Mine(img) => self.cover(cv, p, &img, prad),
                    Show::Url(url) => {
                        let req = ImgReq { url, w: p.w as u32, h: p.h as u32, animate: false };
                        self.pic(cv, p, &req, prad);
                    }
                    Show::New(of, key) => match desk.and_then(|d| d.pictures.get(&(of, key))) {
                        // The middle of it, as the server will cut it.
                        Some((img, ..)) => self.cover(cv, p, img, prad),
                        None => cv.rrect(p, prad, c.raised),
                    },
                    Show::None(name, id) if !name.is_empty() => self.icon(cv, p, None, &name, id, prad),
                    Show::None(..) => {
                        cv.boxed(p, prad, one, ink.edge, c.bg);
                        let s = if size.0 < 100.0 { "None" } else { "No picture" };
                        self.centre(cv, s, p, Face::Small, c.faint);
                    }
                }
                let (x, y, room) = if r.w - pw < self.px(200.0) {
                    (r.x, p.bottom() + self.px(4.0), r.w)
                } else {
                    (p.right() + self.px(20.0), p.y, r.w - pw - self.px(20.0))
                };
                self.txt(cv, &label, x, y + self.px(10.0), room, Face::Ui, c.bright);
                let y = self.para(cv, &help, x, y + self.px(22.0), room, Face::Small, c.muted) + self.px(6.0);
                let mut bx = x;
                for (s, act) in acts {
                    let w = self.framed_width(&s, &act);
                    self.framed(cv, Rect::new(bx, y, w, self.target_height(30.0)), Some(&view), &s, act, ink);
                    bx += w + self.px(8.0);
                }
            }
            Item::Colours(v) => {
                let (each, s) = (self.px(30.0), self.px(24.0));
                let (mut x, mut y) = (r.x, r.y);
                for (col, act, on) in v {
                    if x + s > r.right() {
                        (x, y) = (r.x, y + each);
                    }
                    let b = Rect::new(x, y, s, s);
                    let lit = on || self.hot(&b.intersect(&view));
                    cv.boxed(
                        b,
                        rad.min(s / 2),
                        self.px(if on { 3.0 } else { 1.0 }),
                        if lit { c.bright } else { ink.edge },
                        col,
                    );
                    self.on_in(&view, b, act);
                    x += each;
                }
            }
            Item::Buttons(v) => {
                let places = self.button_places(&v, r.w);
                for ((s, act, style), p) in v.into_iter().zip(places) {
                    let b = Rect::new(r.x + p.x, r.y + self.px(3.0) + p.y, p.w, p.h);
                    if style == Style::Strong {
                        cv.rrect(b, rad, c.accent);
                        self.centre(cv, &s, b, Face::Ui, c.on_accent);
                        self.on_in(&view, b, act);
                    } else {
                        let ink = if style == Style::Danger { Ink { edge: c.danger, ..ink } } else { ink };
                        self.framed(cv, b, Some(&view), &s, act, ink);
                        if style == Style::Danger {
                            self.centre(cv, &s, b, Face::Ui, c.danger);
                        }
                    }
                }
            }
            Item::Tabs(v) => {
                let mut x = r.x;
                let h = self.px(32.0);
                for (s, act, on) in v {
                    let w = self.tw(&s, Face::Ui) + self.px(28.0);
                    let b = Rect::new(x, r.y + self.px(2.0), w, h);
                    if on {
                        cv.rrect(b, rad, c.selected);
                    } else if self.hot(&b.intersect(&view)) {
                        cv.rrect(b, rad, c.hover);
                    }
                    self.centre(cv, &s, b, Face::Ui, if on { c.selected_text } else { c.text });
                    self.on_in(&view, b, act);
                    x += w + self.px(4.0);
                }
            }
            Item::Rule { text, help, now, acts, note } => {
                let room = self.beside(r.w, 130.0);
                let cy = r.y + self.px(19.0);
                let live = acts.iter().any(Option::is_some);
                self.txt(cv, &text, r.x, cy, room, Face::Ui, if live { c.bright } else { c.muted });
                let y = self.para(cv, &help, r.x, r.y + self.px(33.0), room, Face::Small, c.muted);
                let col = match note.1 {
                    Some(true) => tint::readable(c.online, &[c.raised, c.bg], 4.5),
                    Some(false) => tint::readable(c.danger, &[c.raised, c.bg], 4.5),
                    None => c.faint,
                };
                self.para(cv, &note.0, r.x, y, room, Face::Small, col);
                self.rule_marks(
                    cv,
                    Rect::new(r.right() - self.px(108.0), cy - self.px(15.0), self.px(108.0), self.px(30.0)),
                    &view,
                    now,
                    acts,
                    ink,
                );
            }
            Item::Sample(col, emoji) => {
                let b = Rect { h: r.h - self.px(10.0), ..r };
                cv.boxed(b, rad, one, ink.line, c.bg);
                let me = self.d.me.clone();
                let s = self.px(36.0);
                let av = Rect::new(b.x + self.px(12.0), b.y + (b.h - s) / 2, s, s);
                self.avatar(cv, av, &me, 0);
                let x = av.right() + self.px(12.0);
                let col = if col == 0 { c.bright } else { t.readable(col) };
                let tw = self.txt(cv, me.display(), x, av.y + self.px(8.0), b.right() - x, Face::Name, col);
                if let Some(e) = emoji {
                    self.txt(cv, &e, x + tw + self.px(6.0), av.y + self.px(8.0), self.px(30.0), Face::Ui, c.text);
                }
                let y = av.y + self.px(28.0);
                self.txt(cv, "This is how a message will look.", x, y, b.right() - x, Face::Ui, c.text);
            }
            Item::Row(mut l) => {
                if l.head {
                    return self.head_view(cv, &l.text, r.x, r.right(), r.bottom() - self.px(15.0));
                }
                let fit = self.fit(&mut l, area);
                self.row_view(cv, area, view, Rect { x: view.x, w: view.w, ..r }, *l, fit, ink, rad);
            }
        }
    }

    fn pad_view(&mut self, cv: &mut Canvas, p: &mut Pad, text: Rect, view: Rect) {
        use cosmic_text::{Edit, Metrics};
        let size = self.theme.fonts.size * self.scale;
        let lh = self.line_height(Face::Ui);
        p.ed.with_buffer_mut(|b| {
            b.set_metrics(Metrics::new(size, lh as f32));
            b.set_size(Some(text.w as f32), None);
        });
        crate::text::color_emoji(&mut p.ed);
        p.ed.shape_as_needed(&mut self.fonts.fs, false);
        // Keep the cursor in view.
        let (_, cy) = p.ed.cursor_position().unwrap_or((0, 0));
        let off = (cy + lh - text.h).max(0);
        self.draw_editor(cv, &p.ed, (text.x, text.y - off), self.focused);
        let seen = text.intersect(&view);
        p.at = if seen.empty() { seen } else { Rect::new(text.x, text.y - off, text.w, text.h + off) };
    }

    /// Fills a place with the middle of a picture.
    fn cover(&mut self, cv: &mut Canvas, r: Rect, img: &crate::canvas::Img, rad: i32) {
        let (w, h) = (img.w.max(1) as i64, img.h.max(1) as i64);
        // As wide as the place, or as tall, whichever covers all of it.
        let (dw, dh) = if w * i64::from(r.h) > h * i64::from(r.w) {
            ((w * i64::from(r.h) / h) as i32, r.h)
        } else {
            (r.w, (h * i64::from(r.w) / w) as i32)
        };
        let clip = cv.push_clip(r);
        cv.image(
            Rect::new(r.x - (dw - r.w) / 2, r.y - (dh - r.h) / 2, dw, dh),
            img,
            if (dw, dh) == (r.w, r.h) { rad } else { 0 },
        );
        cv.clip = clip;
    }

    fn track_view(
        &mut self,
        cv: &mut Canvas,
        r: Rect,
        (at, stops): (usize, usize),
        act: Option<Box<Slide>>,
        view: &Rect,
        ink: Ink,
    ) {
        let c = self.theme.colors.clone();
        let knob = self.px(KNOB);
        let cy = r.y + r.h / 2;
        let line = self.px(4.0);
        let last = stops.saturating_sub(1).max(1) as i32;
        let free = r.w - knob;
        let x = |i: usize| r.x + knob / 2 + free * i as i32 / last;
        let round = if self.theme.shape.radius > 0 { line / 2 } else { 0 };
        cv.rrect(Rect::new(r.x + knob / 2, cy - line / 2, free, line), round, ink.edge);
        let full = if act.is_some() { c.accent } else { c.faint };
        cv.rrect(Rect::new(r.x + knob / 2, cy - line / 2, x(at) - r.x - knob / 2, line), round, full);
        if stops <= 20 {
            for i in 0..stops {
                let on = i <= at;
                cv.fill(
                    Rect::new(x(i) - self.px(1.0), cy - self.px(4.0), self.px(2.0), self.px(8.0)),
                    if on { full } else { ink.edge },
                );
            }
        }
        let hot = act.is_some() && self.hot(&r.intersect(view));
        let k = Rect::new(x(at) - knob / 2, cy - knob * 3 / 4, knob, knob * 3 / 2);
        let round = if self.theme.shape.radius > 0 { knob / 2 } else { 0 };
        cv.boxed(k, round, self.px(2.0), c.bg, if hot { c.bright } else { full });
        if let Some(s) = act {
            self.on_in(view, r, Act::Desk(desk::Do::Slide(s)));
        }
    }

    /// The three states of a permission in a channel: a cross, a dash and a tick.
    fn rule_marks(
        &mut self,
        cv: &mut Canvas,
        r: Rect,
        view: &Rect,
        now: Option<bool>,
        acts: [Option<Act>; 3],
        ink: Ink,
    ) {
        let c = self.theme.colors.clone();
        let rad = self.px(self.theme.shape.radius as f32).min(r.h / 2);
        let one = self.px(1.0);
        cv.outline(r, rad, one, ink.edge);
        let w = r.w / 3;
        for ((i, act), is) in acts.into_iter().enumerate().zip([Some(false), None, Some(true)]) {
            let b = Rect::new(r.x + i as i32 * w, r.y, w, r.h);
            let on = now == is;
            let hot = act.is_some() && !on && self.hot(&b.intersect(view));
            let back = match is {
                Some(false) => c.danger,
                None => ink.quiet,
                Some(true) => tint::readable(c.online, &[c.bg], 3.0),
            };
            let inside = b.inset(2 * one);
            let col = if on {
                cv.rrect(inside, (rad - 2 * one).max(0), back);
                tint::pole(back)
            } else {
                if hot {
                    cv.rrect(inside, (rad - 2 * one).max(0), c.hover);
                }
                match (act.is_some(), is) {
                    (false, _) => c.faint,
                    (_, None) => c.muted,
                    _ => tint::readable(back, &[c.raised, c.bg], 3.0),
                }
            };
            let n = self.px(14.0);
            let sign = match is {
                Some(false) => Glyph::Cross,
                None => Glyph::Dash,
                Some(true) => Glyph::Check,
            };
            self.drawing(cv, Sign::Menu(sign), b, n + self.px(2.0), col);
            self.on_in(view, b, act.unwrap_or(Act::Block));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_breaks_at_spaces_and_only_cuts_what_is_too_long() {
        let mut wide = |s: &str| s.chars().count() as i32;
        assert_eq!(broken("one two three", 7, &mut wide), ["one two", "three"]);
        assert_eq!(broken("a\nb", 7, &mut wide), ["a", "b"]);
        assert_eq!(broken("abcdefghij k", 4, &mut wide), ["abcd", "efgh", "ij k"]);
        assert_eq!(broken("fits", 4, &mut wide), ["fits"]);
    }
}
