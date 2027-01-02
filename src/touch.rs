//! Fingers instead of a mouse, and one part of the window at a time where there is no
//! room for more.
mod picture;
use crate::app::*;
use crate::motion::Slide;
use std::time::{Duration, Instant};
use winit::event::TouchPhase;

/// What a small screen shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub enum Page {
    /// The servers and their channels.
    #[default]
    Lists,
    Chat,
    People,
}

/// What the finger that is down turned out to want.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    /// Still in place: a tap, or a long press.
    Unknown,
    /// The same, but it stopped something that glided, so it is no tap.
    Still,
    Scroll,
    Swipe,
    Reply(u64),
    Lift,
    Select,
    /// It moves something, as a mouse with its button down does.
    Hold,
    /// It has done what it was for.
    Done,
}

struct Finger {
    id: u64,
    from: (i32, i32),
    at: (i32, i32),
    since: Instant,
    want: Want,
    /// How fast it went lately, in pixels a second.
    speed: f32,
    last: Instant,
}

#[derive(Default)]
pub struct Touch {
    /// Whether fingers are what this is used with.
    pub on: bool,
    #[cfg(target_os = "android")]
    pub share: Option<crate::os::Incoming>,
    #[cfg(target_os = "android")]
    pub file_limit: u64,
    pub page: Page,
    finger: Option<Finger>,
    picture: picture::Gesture,
    /// A second one, to make a picture larger.
    other: Option<(u64, (i32, i32))>,
    /// A text field was tapped, so the keyboard should come.
    pub typing: bool,
    pub(crate) filters: crate::canvas::Rect,
    pub(crate) filter_scroll: f32,
    pub(crate) filter_max: f32,
    /// What the keyboard believes is written, and where its cursor and the start of its selection are.
    pub known: (String, usize, usize),
}

// Input arrives in batches. Give short intervals proportionally less weight.
fn velocity(speed: f32, distance: i32, secs: f32, scale: f32) -> f32 {
    let secs = secs.clamp(0.001, 0.12);
    let next = speed + (distance as f32 / secs - speed) * (1. - (-secs / 0.045).exp());
    next.clamp(-6000. * scale, 6000. * scale)
}

const LONG: Duration = Duration::from_millis(450);

/// What was cut out and put in between two texts: where, how much, and what.
fn change<'a>(old: &str, new: &'a str) -> (usize, usize, &'a str) {
    let start = old.char_indices().zip(new.chars()).find(|((_, a), b)| a != b).map(|((i, _), _)| i);
    let start = start.unwrap_or(old.len().min(new.len()));
    let (a, b) = (&old[start..], &new[start..]);
    let same: usize = a.chars().rev().zip(b.chars().rev()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum();
    (start, a.len() - same, &b[..b.len() - same])
}

fn far(a: (i32, i32), b: (i32, i32)) -> f32 {
    (((a.0 - b.0).pow(2) + (a.1 - b.1).pow(2)) as f32).sqrt()
}

impl App {
    /// Whether only one part fits on the screen.
    pub fn paged(&self) -> bool {
        self.touch.on && self.size.0 < self.px(640.0)
    }

    pub fn turn_to(&mut self, page: Page) {
        let from = std::mem::replace(&mut self.touch.page, page);
        if from != page {
            self.touch.typing = false;
            self.stop_wheel();
            self.all();
            self.motion.slide = None;
            if self.moves() && self.paged() {
                self.motion.slide = Some(Slide { from, to: page, part: 0.0, goal: Some(1.0), looks: None });
                self.move_on();
            }
        }
    }

    /// The page on that side, if there is one.
    fn beside_page(&self, left: bool) -> Option<Page> {
        if !self.paged() || self.popup.is_some() || self.screen != Screen::Main || self.watch_fills() {
            return None;
        }
        match (self.touch.page, left) {
            (Page::People, true) | (Page::Lists, false) => (self.chan != 0).then_some(Page::Chat),
            (Page::Chat, true) => Some(Page::Lists),
            (Page::Chat, false) => self.has_people().then_some(Page::People),
            _ => None,
        }
    }

    /// The page follows the finger, which has moved so far since it came down.
    fn drag_page(&mut self, dx: i32) {
        let w = self.size.0.max(1) as f32;
        if self.motion.slide.is_none() {
            let Some(to) = self.beside_page(dx > 0) else { return };
            self.stop_wheel();
            self.motion.slide = Some(Slide { from: self.touch.page, to, part: 0.0, goal: None, looks: None });
        }
        if let Some(s) = self.motion.slide.as_mut().filter(|s| s.goal.is_none()) {
            let way = if s.to < s.from { dx } else { -dx } as f32;
            s.part = (way / w).clamp(0.0, 1.0);
            self.all();
        }
    }

    /// The finger let go at this speed, in pixels a second.
    fn drop_page(&mut self, speed: f32) {
        let fast = 350.0 * self.scale;
        let moves = self.moves();
        let Some(s) = self.motion.slide.as_mut().filter(|s| s.goal.is_none()) else { return };
        let speed = if s.to < s.from { speed } else { -speed };
        let there = speed > fast || s.part > 0.4 && speed > -fast;
        s.goal = Some(if there { 1.0 } else { 0.0 });
        let to = s.to;
        if there {
            self.touch.page = to;
            self.touch.typing = false;
        }
        if moves {
            self.move_on();
        } else {
            self.motion.slide = None;
        }
        self.all();
    }

    /// A finger came down, moved or left.
    pub fn finger(&mut self, phase: TouchPhase, id: u64, at: (i32, i32)) {
        if self.cropping() {
            return self.crop_touch(phase, id, at);
        }
        if self.touch.on && self.zooming() && self.touch.finger.is_none() {
            return self.picture_touch(phase, id, at);
        }
        self.touch.picture = picture::Gesture::default();
        match phase {
            TouchPhase::Started => self.finger_down(id, at),
            TouchPhase::Moved => self.finger_move(id, at),
            TouchPhase::Ended | TouchPhase::Cancelled => self.finger_up(id, phase == TouchPhase::Cancelled),
        }
    }

    fn finger_down(&mut self, id: u64, at: (i32, i32)) {
        if self.touch.finger.is_some() {
            let video = self.over_video(at) && self.touch.finger.as_ref().is_some_and(|f| self.over_video(f.from));
            if (self.zooming() || video) && self.touch.other.is_none() {
                self.touch.other = Some((id, at));
            }
            return;
        }
        let now = Instant::now();
        // A finger on something that still glides only stops it.
        let glided = self.gliding();
        self.stop_wheel();
        if self.motion.slide.take_if(|s| s.goal.is_some()).is_some() {
            self.all();
        }
        let holds = self.zooming() || self.can_pan_video(at) || self.hit(at.0, at.1).is_some_and(|h| holds(&h.act));
        let want = if glided {
            Want::Still
        } else if holds {
            Want::Hold
        } else {
            Want::Unknown
        };
        self.touch.finger = Some(Finger { id, from: at, at, since: now, want, speed: 0.0, last: now });
        if want == Want::Hold {
            self.pointer(at.0, at.1);
            self.down();
        }
    }

    fn finger_move(&mut self, id: u64, at: (i32, i32)) {
        let slop = self.px(8.0) as f32;
        if let Some((other, was)) = self.touch.other {
            let Some(f) = &mut self.touch.finger else { return };
            let before = far(f.at, was);
            if id == f.id {
                f.at = at;
            } else if id == other {
                self.touch.other = Some((id, at));
            }
            let (a, b) = (f.at, self.touch.other.map_or(was, |o| o.1));
            f.want = Want::Done;
            self.press = None;
            if before > slop {
                let mid = ((a.0 + b.0) / 2, (a.1 + b.1) / 2);
                if self.zooming() {
                    self.zoom_by(far(a, b) / before, mid);
                } else {
                    self.pinch_video(far(a, b) / before, mid);
                }
            }
            return;
        }
        let Some(f) = self.touch.finger.as_ref().filter(|f| f.id == id) else { return };
        let mut want = f.want;
        if matches!(want, Want::Unknown | Want::Still) && far(at, f.from) >= slop {
            let (dx, dy) = (at.0 - f.from.0, at.1 - f.from.1);
            let across = dx.abs() * 2 > dy.abs() * 3;
            let (x, y) = f.from;
            want = if !across {
                Want::Scroll
            } else if self.popup.is_none() && self.hit(x, y).is_some_and(|h| matches!(h.act, Act::Editor(..))) {
                Want::Select
            } else if dx > 0
                && self.popup.is_none()
                && self.area_msgs.contains(x, y)
                && (!self.paged() || x > self.px(72.))
                && self.d.silenced(self.chan).is_none()
                && !self.system_dm(self.chan)
            {
                self.hits
                    .iter()
                    .rev()
                    .find_map(|h| match (&h.act, &h.alt) {
                        (Act::Row, Some(Act::MsgMenu(id))) if h.r.contains(x, y) => Some(Want::Reply(*id)),
                        _ => None,
                    })
                    .unwrap_or(Want::Swipe)
            } else {
                Want::Swipe
            };
            if want == Want::Select {
                let r = self.area_ed;
                press_text(&mut self.ed, &mut self.fonts.fs, (x - r.x, y - r.y), 1);
            }
        }
        let Some(f) = self.touch.finger.as_mut() else { return };
        f.want = want;
        let now = Instant::now();
        let was = std::mem::replace(&mut f.at, at);
        let (want, from) = (f.want, f.from);
        match want {
            Want::Scroll => {
                let dy = (at.1 - was.1) as f32;
                let secs = (now - f.last).as_secs_f32().max(0.001);
                f.speed = velocity(f.speed, at.1 - was.1, secs, self.scale);
                f.last = now;
                self.scroll_at(dy, from);
            }
            Want::Swipe => {
                let secs = (now - f.last).as_secs_f32().max(0.001);
                f.speed = velocity(f.speed, at.0 - was.0, secs, self.scale);
                f.last = now;
                self.drag_page(at.0 - from.0);
            }
            Want::Select => {
                let r = self.area_ed;
                press_text(&mut self.ed, &mut self.fonts.fs, (at.0 - r.x, at.1 - r.y), 0);
                self.snap(None);
                self.all();
            }
            Want::Reply(_) => self.dirty = self.dirty.union(&self.area_msgs),
            Want::Lift => {
                self.pointer(at.0, at.1);
                self.haul_on();
            }
            Want::Hold => {
                self.pointer(at.0, at.1);
                self.pull();
            }
            _ => {}
        }
    }

    pub(crate) fn reply_drag(&self, id: u64) -> i32 {
        self.touch
            .finger
            .as_ref()
            .filter(|f| f.want == Want::Reply(id))
            .map_or(0, |f| (f.at.0 - f.from.0).clamp(0, self.px(84.)))
    }

    fn scroll_at(&mut self, dy: f32, at: (i32, i32)) {
        if self.popup.is_none() && self.touch.filters.contains(at.0, at.1) {
            self.touch.filter_scroll = (self.touch.filter_scroll - dy).clamp(0., self.touch.filter_max);
            return self.all();
        }
        let was = std::mem::replace(&mut self.mouse, at);
        self.wheel(dy);
        self.mouse = was;
    }

    fn finger_up(&mut self, id: u64, cancelled: bool) {
        if self.touch.other.take_if(|o| o.0 == id).is_some() {
            return;
        }
        if self.touch.finger.as_ref().is_none_or(|f| f.id != id) {
            return;
        }
        let Some(f) = self.touch.finger.take() else { return };
        self.touch.other = None;
        match f.want {
            Want::Hold => self.up(),
            Want::Lift => {
                if cancelled || !self.haul.moves() {
                    self.haul_cancel();
                    if !cancelled {
                        self.pointer(f.from.0, f.from.1);
                        self.click(true);
                    }
                } else {
                    self.haul_drop();
                }
            }
            Want::Reply(id) => {
                self.all();
                if !cancelled
                    && f.at.0 - f.from.0 >= self.px(60.)
                    && self.popup.is_none()
                    && self.log().msgs.iter().any(|m| m.id == id && !matches!(m.kind, 18 | 21 | 99))
                {
                    self.act(Act::Reply(id));
                    self.touch.typing = true;
                }
            }
            Want::Select if !cancelled => {
                self.pointer(f.at.0, f.at.1);
                self.open_text_menu();
            }
            Want::Swipe if cancelled => {
                self.motion.slide = None;
                self.all();
            }
            Want::Swipe => {
                let speed = if f.last.elapsed() < Duration::from_millis(80) { f.speed } else { 0.0 };
                self.drop_page(speed);
            }
            _ if cancelled => {}
            // Pulled down by its handle, a menu goes.
            Want::Scroll if self.pulled_down(&f) => {
                self.key(KeyIn { k: K::Esc, text: String::new(), ctrl: false, shift: false, alt: false });
            }
            Want::Unknown => return self.tap(f.at),
            Want::Scroll
                if !self.touch.filters.contains(f.from.0, f.from.1) && f.last.elapsed() < Duration::from_millis(60) =>
            {
                self.glide(f.speed, f.from)
            }
            _ => {}
        }
        self.pointer(-1, -1);
    }

    fn pulled_down(&self, f: &Finger) -> bool {
        let Some(sheet) = self.motion.sheet.filter(|_| self.popup.is_some()) else { return false };
        let menu = matches!(self.popup, Some(Popup::Menu { .. })) && self.menu_scroll == 0.0;
        let held = f.from.1 < sheet.y + self.px(28.0) || menu;
        sheet.contains(f.from.0, f.from.1) && held && f.at.1 - f.from.1 > self.px(56.0)
    }

    /// Where a finger meant to press: a small button that it only just missed counts.
    fn near(&self, at: (i32, i32)) -> (i32, i32) {
        if self.hit(at.0, at.1).is_some_and(|h| !matches!(h.act, Act::Block)) {
            return at;
        }
        let (reach, small) = (self.px(12.0), self.px(44.0));
        let to = |r: &crate::canvas::Rect| {
            (at.0.clamp(r.x, (r.right() - 1).max(r.x)), at.1.clamp(r.y, (r.bottom() - 1).max(r.y)))
        };
        let far = |p: (i32, i32)| (p.0 - at.0).abs().max((p.1 - at.1).abs());
        let hits = self.hits.iter().filter(|h| !h.r.empty() && h.r.w.min(h.r.h) < small);
        let hits = hits.filter(|h| !matches!(h.act, Act::Block | Act::Row | Act::Close));
        hits.map(|h| to(&h.r)).filter(|p| far(*p) <= reach).min_by_key(|p| far(*p)).unwrap_or(at)
    }

    /// Whether the open channel has a list of people beside it.
    pub(crate) fn has_people(&self) -> bool {
        self.d.channels.get(&self.chan).is_some_and(|c| c.guild_id != 0 || c.kind == 3)
    }

    /// A short touch is a click.
    fn tap(&mut self, at: (i32, i32)) {
        let at = self.near(at);
        let act = self.hit(at.0, at.1).map(|h| h.act.clone());
        let chan = self.chan;
        self.pointer(at.0, at.1);
        // Sending must not put the keyboard away.
        let saves_favorite =
            matches!(act, Some(Act::Answer)) && matches!(&self.popup, Some(Popup::Ask(a)) if a.is_favorite_edit());
        let sends = (matches!(act, Some(Act::SendIt | Act::Complete(_) | Act::ReplyMention(_) | Act::Text(..)))
            || saves_favorite)
            && self.touch.typing;
        let field = matches!(self.popup, Some(Popup::Switcher { .. } | Popup::Picker { .. } | Popup::Ask(_)))
            && self.line.r.contains(at.0, at.1);
        self.touch.typing = sends || self.on_text() || self.on_line() || field;
        self.down();
        self.up();
        // Looking for something begins with writing.
        self.touch.typing |= matches!(act, Some(Act::Search | Act::SearchField)) && self.search.is_some()
            || matches!(act, Some(Act::Edit(_) | Act::Reply(_))) && self.in_messages();
        // A server brings its last channel along, but its list is what was asked for.
        let server = self.area_rail.contains(at.0, at.1);
        let opened = matches!(act, Some(Act::Open(_)));
        if self.touch.page != Page::Chat && self.chan != 0 && (opened || self.chan != chan && !server) {
            self.turn_to(Page::Chat);
        }
        // Nothing hovers once the finger is gone.
        self.pointer(-1, -1);
    }

    pub fn finger_wake(&self) -> Option<Instant> {
        self.touch.finger.as_ref().filter(|f| f.want == Want::Unknown).map(|f| f.since + LONG)
    }

    /// A finger that stays is the right button.
    pub fn finger_tick(&mut self, now: Instant) {
        if self.finger_wake().is_none_or(|t| t > now) {
            return;
        }
        let Some(f) = &mut self.touch.finger else { return };
        f.want = Want::Done;
        let at = f.at;
        self.pointer(at.0, at.1);
        #[cfg(target_os = "android")]
        if self.on_line() || self.hit(at.0, at.1).is_some_and(|h| h.alt.is_some()) {
            crate::os::haptic();
        }
        // Hold and release for the menu, or keep holding to move the row.
        if self.haul.spots.iter().any(|s| s.own && s.seen.contains(at.0, at.1)) && self.haul_pick() {
            if let Some(f) = &mut self.touch.finger {
                f.want = Want::Lift;
            }
            return;
        }
        self.click(true);
        self.pointer(-1, -1);
    }

    /// The way back. False when there is nothing left to go back to.
    pub fn step_back(&mut self) -> bool {
        self.touch.typing = false;
        let esc = KeyIn { k: K::Esc, text: String::new(), ctrl: false, shift: false, alt: false };
        if self.popup.is_some()
            || self.search.is_some()
            || self.comp.is_some()
            || self.sel.is_some()
            || self.reply.is_some()
            || self.editing.is_some()
            || matches!(self.screen, Screen::Server { .. })
        {
            self.key(esc);
            return true;
        }
        if self.watch_size(false) {
            return true;
        }
        if self.mod_escape() {
            return true;
        }
        if self.screen != Screen::Main || !self.paged() && self.touch.page != Page::People {
            return false;
        }
        match self.touch.page {
            Page::People => self.turn_to(Page::Chat),
            Page::Chat => self.turn_to(Page::Lists),
            Page::Lists => return false,
        }
        true
    }

    // ---- the keyboard on the screen ----

    /// Whether what is typed goes into the box for messages.
    pub fn in_messages(&self) -> bool {
        self.popup.is_none() && !self.search.as_ref().is_some_and(|s| s.focus) && self.screen == Screen::Main
    }

    /// What the field in use says, with the cursor and where the selection began. Nothing
    /// for fields that only take keys.
    pub fn in_field(&self) -> Option<(String, usize, usize)> {
        if !self.in_messages() {
            return self.line_written();
        }
        use cosmic_text::{Edit, Selection};
        let place = |c: cosmic_text::Cursor| {
            self.ed.with_buffer(|b| b.lines.iter().take(c.line).map(|l| l.text().len() + 1).sum::<usize>() + c.index)
        };
        let at = place(self.ed.cursor());
        let from = match self.ed.selection() {
            Selection::Normal(c) => place(c),
            _ => at,
        };
        Some((self.ed_string(), at, from))
    }

    /// The keyboard says what the field should say now. It is told by keys, which every
    /// field understands.
    pub fn rewrite(&mut self, new: String, at: usize, from: usize) {
        let (old, was, start) = std::mem::take(&mut self.touch.known);
        let press = |a: &mut App, k: K, n: usize, shift: bool| {
            for _ in 0..n {
                a.key(KeyIn { k, text: String::new(), ctrl: false, shift, alt: false });
            }
        };
        let go = |a: &mut App, s: &str, from: usize, to: usize, shift: bool| {
            let n = s[from.min(to)..from.max(to)].chars().count();
            press(a, if to < from { K::Left } else { K::Right }, n, shift);
        };
        let mut here = was;
        if old != new {
            if was != start {
                // To the left end of what is selected.
                press(self, K::Left, 1, false);
                here = was.min(start);
            }
            let (cut, less, more) = change(&old, &new);
            go(self, &old, here, cut + less, false);
            press(self, K::Back, old[cut..cut + less].chars().count(), false);
            if !more.is_empty() {
                self.typed(more);
            }
            here = cut + more.len();
        } else if was != start && (at, from) != (was, start) {
            press(self, K::Left, 1, false);
            here = was.min(start);
        }
        if (at, from) != (here, here) && (old != new || (at, from) != (was, start)) {
            go(self, &new, here, from, false);
            go(self, &new, from, at, true);
        }
        self.touch.known = (new, at, from);
    }
}

/// What follows the finger from the start.
fn holds(a: &Act) -> bool {
    use crate::film::Control;
    matches!(
        a,
        Act::Bar(_)
            | Act::Volume(_)
            | Act::Movie(Control::Seek(_) | Control::Volume(_))
            | Act::Desk(crate::admin::desk::Do::Slide(_))
            | Act::Make(crate::maker::Do::Grab(_))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flicks_do_not_depend_on_the_rate_of_input() {
        let run = |n: i32| (0..n).fold(0., |v, _| velocity(v, 240 / n, 0.24 / n as f32, 1.));
        assert!((run(12) - run(24)).abs() < 1.);
        assert_eq!(velocity(0., 1000, 0., 2.), 12000.);
    }

    #[test]
    fn a_change_is_found_between_two_texts() {
        assert_eq!(change("helo you", "hello you"), (3, 0, "l"));
        assert_eq!(change("teh ", "the "), (1, 2, "he"));
        assert_eq!(change("aa", "aaa"), (2, 0, "a"));
        assert_eq!(change("aaa", "a"), (1, 2, ""));
        assert_eq!(change("gr\u{fc}n", "gr\u{f6}n"), (2, 2, "\u{f6}"));
        assert_eq!(change("", ""), (0, 0, ""));
    }
}
