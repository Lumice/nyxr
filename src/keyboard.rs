//! Keyboard focus follows the same visible controls as a click. A popup
//! replaces the hit list, so keep the opener separately on each level.

use crate::app::{Act, App, Hit, KeyIn, Popup, Screen, K};
use crate::canvas::{Canvas, Rect};
use crate::model::Id;
use std::mem::{discriminant, Discriminant};

#[derive(Default)]
pub struct Keyboard {
    // Conversation, search, popup, and a question above it.
    marks: [Option<Mark>; 4],
    level: usize,
    panel: Option<Discriminant<Popup>>,
    page: Option<Rect>,
}

#[derive(Clone, Copy)]
struct Mark {
    r: Rect,
    kind: Discriminant<Act>,
    id: Option<Id>,
}

fn middle(r: Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}

impl Hit {
    fn primary(&self) -> Option<&Act> {
        match &self.act {
            Act::Block | Act::Row => self.alt.as_ref(),
            Act::Grab
            | Act::Bar(_)
            | Act::Volume(_)
            | Act::Make(crate::maker::Do::Grab(_))
            | Act::Crop(crate::crop::Do::Move | crate::crop::Do::Zoom) => None,
            a => Some(a),
        }
    }

    fn mark(&self) -> Mark {
        let a = self.primary().unwrap_or(&self.act);
        // Rows can move under a stationary focus when a new message comes in.
        let id = match a {
            Act::Open(i)
            | Act::MsgMenu(i)
            | Act::Profile(i)
            | Act::FullProfile(i)
            | Act::Message(i)
            | Act::Jump(i)
            | Act::MarkRead(i)
            | Act::Levels(i)
            | Act::View(crate::app::Place::Guild(i))
            | Act::Goto(_, i) => Some(*i),
            Act::Volume(i) => Some(*i),
            Act::Mod(d) => Some(d.mark()),
            Act::Inbox(d) => d.mark(),
            _ => None,
        };
        Mark { r: self.r, kind: discriminant(a), id }
    }

    fn field(&self) -> bool {
        matches!(
            self.act,
            Act::CardField
                | Act::Field(_)
                | Act::SearchField
                | Act::PostTitle
                | Act::Editor(..)
                | Act::Poll(crate::polls::PollAct::Field(_))
                | Act::Make(crate::maker::Do::Focus(_))
                | Act::Desk(crate::admin::desk::Do::Focus(..))
                | Act::NewChan(crate::admin::make::Do::Field(_))
        )
    }

    fn cell(&self) -> bool {
        matches!(self.act, Act::Emoji(_) | Act::Gif(_) | Act::Fav(_) | Act::Sticker(_))
    }

    fn message(&self) -> bool {
        matches!(self.alt, Some(Act::MsgMenu(_))) && matches!(self.act, Act::Row)
    }
}

impl App {
    fn key_level(&self) -> usize {
        if self.popup.is_some() {
            2 + usize::from(self.under.is_some())
        } else {
            usize::from(self.search.as_ref().is_some_and(|s| s.focus))
        }
    }

    fn login_key_rect(&self, i: usize) -> Option<Rect> {
        if self.popup.is_none() && matches!(self.screen, Screen::Login { .. }) {
            self.login.key_rect(i)
        } else {
            None
        }
    }

    fn key_mark(&self, i: usize) -> Mark {
        let mut mark = self.hits[i].mark();
        if self.login_key_rect(i).is_some() {
            mark.id = Some(i as Id);
        }
        mark
    }

    fn stops(&self) -> impl DoubleEndedIterator<Item = (usize, &Hit)> {
        let search = self.key_level() == 1;
        // The arrows move a slider of a page. In a menu they go from row to row.
        let slides = matches!(self.popup, Some(Popup::Settings { .. }));
        self.hits.iter().enumerate().filter(move |(i, h)| {
            let login = self.login_key_rect(*i);
            let r = login.unwrap_or(h.r);
            let (x, y) = middle(r);
            r.w >= 4 && r.h >= 4 && x >= 0 && x < self.size.0
                && (login.is_some() || y >= 0 && y < self.size.1)
                && (!search || self.area_right.contains(x, y))
                // The first popup hit is the full-window outside click.
                && (*i != 0 || !matches!(h.act, Act::Close))
                && (h.primary().is_some() || slides && matches!(h.act, Act::Volume(_)))
        })
    }

    fn locate(&self, m: Mark) -> Option<usize> {
        let mut moved = None;
        for (i, _) in self.stops() {
            let other = self.key_mark(i);
            if m.kind == other.kind && m.id == other.id {
                if m.r == other.r {
                    return Some(i);
                }
                if m.id.is_some() {
                    moved = Some(i);
                }
            }
        }
        moved
    }

    pub fn keyboard_hit(&self) -> Option<&Hit> {
        let k = self.keyboard.as_ref()?;
        self.hits.get(self.locate(k.marks[k.level]?)?)
    }

    // Only harmless actions may receive focus automatically. In particular
    // confirmation menus always offer a way out as the default.
    fn initial(&self) -> Option<usize> {
        let stops = || self.stops();
        match &self.popup {
            Some(Popup::Menu { .. } | Popup::Way(_)) => {
                stops().find(|(_, h)| matches!(h.act, Act::Close)).or_else(|| {
                    stops().find(|(_, h)| {
                        matches!(
                            h.act,
                            Act::Reply(_)
                                | Act::Forward(_)
                                | Act::CopyText(_)
                                | Act::Settings(_)
                                | Act::FullProfile(_)
                                | Act::Admin(..)
                                | Act::FileAbout(_)
                                | Act::Open(_)
                                | Act::Profile(_)
                        )
                    })
                })
            }
            Some(Popup::Settings { page, .. }) => {
                stops().find(|(_, h)| matches!(h.act, Act::Settings(p) if p == *page))
            }
            Some(Popup::Friends { circle, .. }) => {
                stops().find(|(_, h)| matches!(h.act, Act::Friends(c) if c == *circle))
            }
            Some(Popup::Admin(a)) => stops().find(|(_, h)| matches!(h.act, Act::Admin(_, p) if p == a.page)),
            Some(Popup::Verify(_) | Popup::Case(_) | Popup::Gate(..)) => {
                stops().find(|(_, h)| matches!(h.act, Act::Close))
            }
            Some(Popup::Threads(t)) => stops().find(|(_, h)| matches!(h.act, Act::Threads(_, tab) if tab == t.tab)),
            Some(Popup::Inbox(p)) if p.bookmarks.is_some() => {
                stops().find(|(_, h)| matches!(h.act, Act::Bookmark(crate::bookmarks::Action::Open)))
            }
            Some(Popup::Inbox(p)) => {
                stops().find(|(_, h)| matches!(h.act, Act::Inbox(crate::inbox::Do::Tab(v)) if v == p.mentions))
            }
            _ => None,
        }
        .map(|(i, _)| i)
    }

    pub fn keyboard_start(&mut self) {
        self.stop_wheel();
        // A shortcut can replace a picker or settings page with another
        // of the same kind. Don't leave Enter on an old result.
        self.keyboard.get_or_insert_with(Default::default).panel = None;
        self.hint_drop();
    }

    /// Puts it on what does this, once that is drawn.
    pub fn keyboard_at(&mut self, act: &Act) {
        self.keyboard_start();
        let mark = Hit { r: Rect::default(), act: act.clone(), alt: None }.mark();
        let level = self.key_level();
        if let Some(k) = &mut self.keyboard {
            (k.level, k.panel) = (level, self.popup.as_ref().map(discriminant));
            k.marks[level] = Some(mark);
        }
        self.all();
    }

    /// Where it is, if that is inside of this.
    pub fn keyboard_in(&self, area: &Rect) -> Option<Rect> {
        let k = self.keyboard.as_ref().filter(|_| self.popup.is_none())?;
        let r = k.marks[0]?.r;
        let (x, y) = middle(r);
        (k.level == 0 && area.contains(x, y)).then_some(r)
    }

    pub fn keyboard_end(&mut self) {
        if self.keyboard.is_some() {
            self.keyboard = None;
            self.all();
        }
    }

    pub fn keyboard_view(&mut self, cv: &mut Canvas) {
        let Some(mut k) = self.keyboard.take() else { return };
        let level = self.key_level();
        let panel = self.popup.as_ref().map(discriminant);
        if level != k.level || panel != k.panel {
            if level >= k.level {
                k.marks[level] = self.initial().map(|i| self.key_mark(i));
            }
            k.marks[level + 1..].fill(None);
            (k.level, k.panel, k.page) = (level, panel, None);
        }
        let mark = &mut k.marks[level];
        let old = *mark;
        let found = if let Some(r) = k.page.take() {
            let (x, y) = middle(r);
            self.stops()
                .filter(|(_, h)| old.is_some_and(|m| m.kind == h.mark().kind))
                .min_by_key(|(_, h)| {
                    let (u, v) = middle(h.r);
                    (x - u).abs() + (y - v).abs()
                })
                .map(|(i, _)| i)
        } else {
            old.and_then(|m| self.locate(m))
        };
        *mark = found.map(|i| self.key_mark(i));
        if let Some(m) = mark.filter(|m| !m.r.empty()) {
            let c = &self.theme.colors;
            let rad = self.px(self.theme.shape.radius as f32);
            let line = self.px(1.0).max(1);
            // The dark or light edge keeps the accent visible on selected
            // buttons, custom themes and photographs.
            cv.outline(m.r, rad, line, crate::tint::pole(c.accent));
            cv.outline(m.r.inset(line), (rad - line).max(0), self.px(2.0).max(1), c.accent);
        }
        if level != 0 || mark.is_some() {
            self.keyboard = Some(k);
        }
    }

    /// The field of a form that is typed into. Nothing of it can be clicked.
    fn typed_into(&self) -> Option<usize> {
        let forms = matches!(self.popup, Some(Popup::Admin(_) | Popup::Make(_)));
        self.hits.iter().rposition(|h| {
            let (x, y) = middle(h.r);
            forms && matches!(h.act, Act::Block) && h.r.w == self.line.r.w && self.line.r.contains(x, y)
        })
    }

    fn direction(&self, at: usize, key: K) -> Option<usize> {
        let from = &self.hits[at];
        let (x, y) = middle(self.login_key_rect(at).unwrap_or(from.r));
        let vertical = matches!(key, K::Up | K::Down);
        let messages = vertical && from.message();
        let grid = from.cell() && key == K::Down;
        let list = vertical && self.popup.is_none() && self.area_side.contains(x, y);
        self.stops()
            .filter_map(|(i, h)| {
                let r = self.login_key_rect(i).unwrap_or(h.r);
                let (u, v) = middle(r);
                if messages && !h.message() || grid && !h.cell() || list && !self.area_side.contains(u, v) {
                    return None;
                }
                let (along, across) = match key {
                    K::Up => (y - v, u - x),
                    K::Down => (v - y, u - x),
                    K::Left => (x - u, v - y),
                    _ => (u - x, v - y),
                };
                // Prefer a neighbour in the same row or column.
                let lane = if vertical { r.w } else { r.h };
                (along > 0).then_some(((2 * across.abs() > lane, along + 2 * across.abs()), i))
            })
            .min()
            .map(|(_, i)| i)
    }

    fn activate(&mut self, i: usize, alternate: bool) {
        let h = &self.hits[i];
        let Some(a) = (if alternate { h.alt.as_ref() } else { h.primary() }).cloned() else { return };
        if matches!(a, Act::Editor(..)) {
            if let Some(s) = &mut self.search {
                s.focus = false;
            }
            if let Some(f) = &mut self.forum {
                f.in_title = false;
            }
            self.keyboard_end();
            return;
        }
        let compose = matches!(a, Act::Reply(_) | Act::Edit(_));
        let edit = h.field() || matches!(a, Act::WritePost(true));
        // Menus and profile cards open beside the key's target. Keep the
        // real pointer where it was for the next mouse event.
        let mouse = std::mem::replace(&mut self.mouse, middle(h.r));
        let menu = matches!(self.popup, Some(Popup::Menu { .. }));
        self.act(a);
        self.mouse = mouse;
        if compose {
            self.keyboard_end();
        } else if edit {
            if let Some(k) = &mut self.keyboard {
                k.marks[k.level] = None;
            }
        } else if menu && matches!(self.popup, Some(Popup::Menu { .. })) {
            // A submenu can have the same kind and depth as its parent.
            if let Some(k) = &mut self.keyboard {
                k.panel = None;
            }
        }
    }

    /// Leave text editing, completions and the existing list cursors alone
    /// until Tab explicitly moves away from them.
    pub fn navigate(&mut self, e: &KeyIn) -> bool {
        let level = self.key_level();
        let mark = self.keyboard.as_ref().and_then(|k| k.marks[k.level]);
        if e.k == K::Esc {
            if self.popup.is_none() && self.watch_fills() {
                self.keyboard_end();
                return self.watch_size(false);
            }
            if self.popup.is_none() {
                if let Some(s) = self.search.as_mut().filter(|s| s.focus && !s.offers.is_empty()) {
                    s.offers.clear();
                    s.pick = None;
                    self.all();
                    return true;
                }
                if level == 0 && mark.is_some() && !self.picking() && self.search.is_none() {
                    self.keyboard_end();
                    return true;
                }
            }
            return false;
        }
        if e.alt || e.ctrl && e.k != K::Tab || matches!(e.k, K::Char | K::Back | K::Del | K::Home | K::End) {
            if let Some(i) = mark.and_then(|m| self.locate(m)).filter(|&i| self.hits[i].field()) {
                self.activate(i, false);
            }
            if let Some(k) = &mut self.keyboard {
                if k.marks[k.level].take().is_some() {
                    self.all();
                }
            }
            return false;
        }
        if matches!(self.popup, Some(Popup::Report(_))) {
            return false;
        }
        let at = mark.and_then(|m| self.locate(m));
        if at.is_none() && !e.ctrl {
            if self.popup.is_none()
                && (self.comp.is_some()
                    || self.picking()
                    || self.forum.as_ref().is_some_and(|f| f.id == self.chan && f.writing && (e.shift || f.in_title))
                    || self.search.as_ref().is_some_and(|s| s.focus && !s.offers.is_empty()))
            {
                return false;
            }
            // Forms already use Tab between their own fields. Ctrl+Tab
            // leaves that cycle to reach buttons and the tabs of the window.
            if e.k == K::Tab
                && (matches!(
                    self.popup,
                    Some(
                        Popup::Maker(_)
                            | Popup::Polls(crate::polls::Panel::Form(_))
                            | Popup::Case(_)
                            | Popup::Forward(_)
                            | Popup::Bug(_)
                    )
                ) || self.form().is_some())
            {
                return false;
            }
        }
        let arrows = matches!(e.k, K::Left | K::Right | K::Up | K::Down);
        if at.is_none()
            && arrows
            && !matches!(self.popup, Some(Popup::Menu { .. } | Popup::Picker { .. }))
            && level != 1
        {
            return false;
        }
        if let Some(k) = self.keyboard.as_deref() {
            if k.level != level || k.panel != self.popup.as_ref().map(discriminant) {
                return true; // Waiting for the new window's first hit list.
            }
        }
        if e.k == K::Enter {
            if let Some(i) = at {
                if e.shift && self.hits[i].alt.is_none() {
                    self.keyboard_end();
                    return false;
                }
                self.activate(i, e.shift);
                return true;
            }
            return false;
        }
        if matches!(e.k, K::PgUp | K::PgDn) && (at.is_some() || self.popup.is_some()) && !self.zooming() {
            let dy = self.size.1 as f32 * if e.k == K::PgUp { 0.45 } else { -0.45 };
            self.keyboard_page(at, dy);
            return true;
        }
        if e.k != K::Tab && !arrows {
            return false;
        }
        if let (Some(&Act::Volume(u)), K::Left | K::Right) = (at.map(|i| &self.hits[i].act), e.k) {
            self.slide_by(u, e.k == K::Right);
            return true;
        }
        if let (Some(Act::Desk(crate::admin::desk::Do::Slide(s))), K::Left | K::Right) =
            (at.map(|i| &self.hits[i].act), e.k)
        {
            let s = s.clone();
            self.desk_step(&s, e.k == K::Right);
            return true;
        }
        // From the field that is typed into to what comes after it.
        let at = at.or_else(|| self.typed_into());
        let next = match at {
            Some(i) if arrows => self.direction(i, e.k),
            Some(i) if e.shift => {
                self.stops().rev().find(|(j, _)| *j < i).or_else(|| self.stops().next_back()).map(|x| x.0)
            }
            Some(i) => self.stops().find(|(j, _)| *j > i).or_else(|| self.stops().next()).map(|x| x.0),
            None if e.shift && self.popup.is_none() && self.screen == Screen::Main => {
                self.stops().find(|(_, h)| h.message()).or_else(|| self.stops().next_back()).map(|x| x.0)
            }
            None if e.shift && !matches!(self.popup, Some(Popup::Menu { .. })) => self.stops().next_back().map(|x| x.0),
            None if e.k == K::Down && level == 1 => {
                self.stops().find(|(_, h)| matches!(h.act, Act::Goto(..))).map(|x| x.0)
            }
            None if e.k == K::Down && matches!(self.popup, Some(Popup::Picker { .. })) => {
                self.stops().find(|(_, h)| h.cell()).map(|x| x.0)
            }
            None => self.initial().or_else(|| self.stops().next().map(|x| x.0)),
        };
        if let Some(i) = next {
            self.keyboard_start();
            let mark = self.key_mark(i);
            let k = self.keyboard.as_mut().unwrap();
            (k.level, k.panel) = (level, self.popup.as_ref().map(discriminant));
            k.marks[level] = Some(mark);
            if self.login_key_rect(i).is_some() {
                self.login_reveal(i);
            }
            if level == 0 {
                self.mod_keyed = self.keyboard_in(&self.area_right).is_some() && self.mod_open();
            }
            self.all();
        } else if let Some(i) = at.filter(|_| matches!(e.k, K::Up | K::Down)) {
            let step = self.hits[i].r.h.max(self.px(48.0)).min(self.size.1 / 3);
            self.keyboard_page(at, if e.k == K::Up { step as f32 } else { -step as f32 });
        }
        true
    }

    fn keyboard_page(&mut self, at: Option<usize>, dy: f32) {
        self.stop_wheel();
        let r = at.map(|i| self.hits[i].r);
        if let Some(k) = &mut self.keyboard {
            k.page = r;
        }
        self.wheel_at(dy, r.map_or(self.mouse, middle));
        self.all();
    }
}
