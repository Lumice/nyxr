//! Short movements: scrolling glides, new messages push the others up, popups
//! rise. Nothing here runs or takes memory while everything is still.

use crate::app::{App, Place, Popup, Screen};
use crate::canvas::{with_alpha, Canvas, Rect};
use crate::model::{Emoji, Id};
use crate::touch::Page;
use std::mem::{discriminant, Discriminant};
use std::time::{Duration, Instant};

/// How long a popup or another channel takes to appear.
const APPEAR: f32 = 0.18;
/// How long a popup or notice takes to go.
const LEAVE: f32 = 0.14;
/// How long the rest of a profile takes to come in.
const FILL: f32 = 0.26;
/// How long the number of a reaction takes to roll over.
const ROLL: f32 = 0.2;
/// What moves towards a place gets two thirds nearer in this time.
const PULL: f32 = 0.055;
/// The same after a finger let go of a list.
const GLIDE: f32 = 0.24;
/// The same for a page.
const SLIDE: f32 = 0.038;
/// This near to where the middle button was pressed nothing scrolls, in points.
const REST: f32 = 12.0;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Reduce {
    #[default]
    System,
    On,
    Off,
}

impl Reduce {
    pub fn load(t: &toml::Table) -> Self {
        match t.get("reduce_motion").and_then(|v| v.as_str()) {
            Some("on") => Self::On,
            Some("off") => Self::Off,
            // Older versions only saved whether gliding was enabled.
            None if t.get("smooth").and_then(|v| v.as_bool()) == Some(false) => Self::On,
            _ => Self::System,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// One page of a small screen on its way to take the place of another.
pub struct Slide {
    pub from: Page,
    pub to: Page,
    /// How much of the way it has come.
    pub part: f32,
    /// Where it goes by itself, once the finger let go: 0 is back.
    pub goal: Option<f32>,
    /// How both look.
    pub looks: Option<(Vec<u32>, Vec<u32>)>,
}

pub struct Motion {
    pub slide: Option<Slide>,
    /// A menu that comes from the bottom edge.
    pub sheet: Option<Rect>,
    /// A window that takes the whole screen.
    pub filling: bool,
    reduced: bool,
    pending: bool,
    /// For scripts, where nothing moves unless asked to.
    pub test: bool,
    /// The screen asks for every picture, so each one it shows is a step. Without
    /// that a clock makes the steps.
    pub paced: bool,
    /// Between two steps of the clock.
    pub step: Duration,
    /// Whether the picture about to be painted over is one of the last two.
    pub kept: bool,
    /// When the next step is due. None while nothing moves.
    pub at: Option<Instant>,
    last: Option<Instant>,
    /// How far is left to scroll, and where the pointer was.
    wheel: f32,
    /// It was let go of by a finger, and slows down more gently.
    glides: bool,
    spot: (i32, i32),
    /// How far the messages still have to move up for new ones.
    pub rise: f32,
    /// Where the middle button was pressed. The further the pointer is from there, the
    /// faster it scrolls.
    pub steer: Option<(i32, i32)>,
    /// The open channel, its newest message, and the room below it.
    seen: (Id, Id, i32),
    /// When the open channel or popup appeared.
    chan: Option<Instant>,
    /// How much of it is hidden at first, up to 255.
    veil: f32,
    popup: Option<Instant>,
    /// The popup of the last picture and the one below it.
    kinds: [Option<Discriminant<Popup>>; 2],
    /// Where the popup is, and what it covers while it appears.
    covered: Option<(Rect, Vec<u32>)>,
    pub(crate) panel: Rect,
    /// A popup that was closed, how it looked and since when it goes.
    going: Option<(Rect, Vec<u32>, Instant)>,
    /// When the rest of a profile came, and the part of the window it changes.
    filled: Option<Instant>,
    pub card: Rect,
    /// The markers beside the servers: how tall they are and will be.
    bars: Vec<(Place, f32, f32)>,
    /// Numbers of reactions that changed: on what message, with what, from how many, and when.
    rolls: Vec<(Id, Emoji, u32, bool, Instant)>,
}

impl Default for Motion {
    fn default() -> Motion {
        Motion {
            slide: None,
            sheet: None,
            filling: false,
            reduced: false,
            pending: false,
            test: false,
            paced: false,
            step: Duration::from_millis(8),
            kept: true,
            at: None,
            last: None,
            wheel: 0.0,
            glides: false,
            spot: (0, 0),
            rise: 0.0,
            steer: None,
            seen: (0, 0, 0),
            chan: None,
            veil: 0.0,
            popup: None,
            kinds: [None; 2],
            covered: None,
            panel: Rect::default(),
            going: None,
            filled: None,
            card: Rect::default(),
            bars: Vec::new(),
            rolls: Vec::new(),
        }
    }
}

impl Motion {
    pub fn stop_wheel(&mut self) {
        self.wheel = 0.0;
        self.glides = false;
    }

    /// Don't fade an old frame with private details over the new one.
    pub(crate) fn forget_popup(&mut self) {
        self.going = None;
        self.covered = None;
        self.panel = Rect::default();
    }

    /// What is known about the screen and the person's wishes, for another account.
    pub fn like(&self) -> Motion {
        let (reduced, pending, test, paced, step) = (self.reduced, self.pending, self.test, self.paced, self.step);
        Motion { reduced, pending, test, paced, step, ..Default::default() }
    }

    /// A window can move between screens without being resized.
    pub fn refresh(&mut self, rate: Option<u32>) {
        if let Some(hz) = rate.filter(|hz| (30_000..=1_000_000).contains(hz)) {
            self.step = Duration::from_secs_f64(1000.0 / f64::from(hz));
        }
    }

    /// The slide mixes rows of the whole panel. A picture arriving during it
    /// must not leave one patch at the final position.
    pub fn damage(&self, clip: Rect) -> Rect {
        if self.popup.is_some() && !clip.intersect(&self.panel).empty() {
            clip.union(&self.panel)
        } else {
            clip
        }
    }
}

/// How far along something is that began then: fast at first, and it comes to rest gently.
pub(crate) fn along(since: Instant, takes: f32) -> f32 {
    1.0 - (1.0 - since.elapsed().as_secs_f32() / takes).max(0.0).powi(3)
}

/// How fast to scroll in points a second, when the pointer is so many points from
/// where the middle button was pressed.
fn pace(far: f32) -> f32 {
    let far = far.signum() * (far.abs() - REST).max(0.0);
    (far * (6.0 + far.abs() * 0.06)).clamp(-9000.0, 9000.0)
}

/// The part of the way to go in some time.
fn part(way: f32, secs: f32, takes: f32) -> f32 {
    if way.abs() < 1.0 {
        way
    } else {
        way * (1.0 - (-secs / takes).exp())
    }
}

/// Mixes two pixels, `a` from 0 to 256.
pub fn mix(from: u32, to: u32, a: u32) -> u32 {
    let rb = ((from & 0xff00ff) * (256 - a) + (to & 0xff00ff) * a) >> 8 & 0xff00ff;
    let g = ((from & 0xff00) * (256 - a) + (to & 0xff00) * a) >> 8 & 0xff00;
    rb | g
}

/// Mixes what is there with a picture that was at `r`, `a` as in `mix`.
fn lay_over(cv: &mut Canvas, r: &Rect, was: &[u32], a: u32) {
    let part = r.intersect(&cv.clip);
    // What is empty may lie outside of either picture.
    if part.empty() {
        return;
    }
    let n = part.w as usize;
    for y in part.y..part.bottom() {
        let (to, from) = ((y * cv.w + part.x) as usize, ((y - r.y) * r.w + part.x - r.x) as usize);
        cv.buf[to..to + n].iter_mut().zip(&was[from..from + n]).for_each(|(p, w)| *p = mix(*w, *p, a));
    }
}

impl App {
    /// Whether the user wants less to move.
    pub fn reduced(&self) -> bool {
        match self.cfg.reduce {
            Reduce::System => self.motion.reduced,
            Reduce::On => true,
            Reduce::Off => false,
        }
    }

    pub fn moves(&self) -> bool {
        !self.reduced() && (!self.headless || self.motion.test)
    }

    /// Check at startup and on return to the window. Never wait for the desktop.
    pub fn ask_motion(&mut self) {
        if self.headless || self.cfg.reduce != Reduce::System || self.motion.pending {
            return;
        }
        let tx = self.net.desktop.clone();
        self.motion.pending = std::thread::Builder::new()
            .name("motion".into())
            .stack_size(crate::os::STACK)
            .spawn(move || tx(crate::net::Ev::Reduced(crate::os::reduced_motion())))
            .is_ok();
    }

    pub fn system_motion(&mut self, answer: Option<bool>) {
        self.motion.pending = false;
        if let Some(reduced) = answer {
            self.motion.reduced = reduced;
            if self.cfg.reduce == Reduce::System {
                self.finish_motion();
            }
        }
    }

    pub fn set_motion(&mut self, choice: Reduce) {
        self.cfg.reduce = choice;
        self.ask_motion();
        self.finish_motion();
    }

    /// Stop transitions in progress without interrupting manual scrolling.
    fn finish_motion(&mut self) {
        if self.moves() {
            return;
        }
        let m = &mut self.motion;
        m.wheel = 0.0;
        m.rise = 0.0;
        m.bars.clear();
        m.rolls.clear();
        m.chan = None;
        m.popup = None;
        m.going = None;
        m.covered = None;
        m.filled = None;
        if let Some(w) = &mut self.watch {
            w.changed = None;
        }
        if self.steer_speed() == 0.0 {
            self.motion.at = None;
        }
        self.all();
    }

    pub(crate) fn move_on(&mut self) {
        if self.motion.at.is_none() {
            let now = Instant::now();
            (self.motion.at, self.motion.last) = (Some(now + self.motion.step), Some(now));
        }
    }

    /// A wheel with notches. Touchpads already move smoothly by themselves.
    pub fn notch(&mut self, dy: f32) {
        if !self.moves() || self.zooming() {
            return self.wheel(dy);
        }
        if self.motion.wheel * dy < 0.0 {
            // The other way: at once.
            self.motion.wheel = 0.0;
        }
        self.motion.glides = false;
        self.motion.wheel += dy;
        self.motion.spot = self.mouse;
        self.move_on();
    }

    /// A finger let go of something at this speed, in pixels a second.
    pub fn glide(&mut self, speed: f32, at: (i32, i32)) {
        if !self.moves() || speed.abs() < 60.0 * self.scale {
            return;
        }
        (self.motion.wheel, self.motion.glides, self.motion.spot) = (speed * GLIDE, true, at);
        self.move_on();
    }

    pub fn gliding(&self) -> bool {
        self.motion.glides && self.motion.wheel.abs() > 60.0 * GLIDE * self.scale
    }

    /// Whether something under the pointer can be scrolled.
    fn can_scroll(&self) -> bool {
        let (x, y) = self.mouse;
        match &self.popup {
            Some(
                Popup::Zoom(_)
                | Popup::Menu { .. }
                | Popup::Ask(_)
                | Popup::Way(_)
                | Popup::Piece(_)
                | Popup::Accounts { .. }
                | Popup::Switcher { .. },
            ) => false,
            Some(_) => self.motion.panel.contains(x, y),
            None => {
                let forum = self.forum.as_ref().filter(|f| f.id == self.chan).map(|f| f.area);
                let login = matches!(self.screen, Screen::Login { .. }).then_some(self.login.view);
                let areas = [self.area_right, self.area_msgs, self.area_side, self.area_rail];
                let text = self.box_scrolls().then_some(self.area_box);
                areas.into_iter().chain(forum).chain(text).chain(login).any(|r| r.contains(x, y))
            }
        }
    }

    /// The middle button goes down: scrolling follows the pointer from here on.
    pub fn steer(&mut self) {
        if !self.steer_end() && !self.tab_mouse(true) && self.can_scroll() {
            self.stop_wheel();
            self.motion.steer = Some(self.mouse);
            self.dirty = self.dirty.union(&self.steer_mark(self.mouse));
        }
    }
    /// It comes up again. Whoever moved meanwhile only wanted to scroll until then.
    pub fn unsteer(&mut self) {
        if self.steer_speed() != 0.0 {
            self.steer_end();
        }
    }
    /// Ends that. Says whether there was something to end.
    pub fn steer_end(&mut self) -> bool {
        let Some(at) = self.motion.steer.take() else { return false };
        self.dirty = self.dirty.union(&self.steer_mark(at));
        true
    }
    /// The pointer moved.
    pub fn steer_on(&mut self) {
        if self.steer_speed() != 0.0 {
            self.move_on();
        }
    }
    /// How fast it scrolls down now, in pixels a second.
    pub fn steer_speed(&self) -> f32 {
        let far = self.motion.steer.map_or(0, |at| self.mouse.1 - at.1);
        pace(far as f32 / self.scale) * self.scale
    }
    fn steer_mark(&self, at: (i32, i32)) -> Rect {
        let s = self.px(28.0);
        Rect::new(at.0 - s / 2, at.1 - s / 2, s, s)
    }
    /// Shows where it began.
    pub fn steer_view(&self, cv: &mut Canvas) {
        let Some(at) = self.motion.steer else { return };
        let (r, c) = (self.steer_mark(at), &self.theme.colors);
        cv.boxed(r, r.w / 2, self.px(1.0), c.border, c.raised);
        let one = self.px(1.0);
        for i in 0..self.px(4.0) {
            // An arrow up and one down, row by row.
            let w = 2 * i + one;
            cv.fill(Rect::new(at.0 - w / 2, r.y + self.px(6.0) + i, w, 1), c.bright);
            cv.fill(Rect::new(at.0 - w / 2, r.bottom() - self.px(6.0) - i - 1, w, 1), c.bright);
        }
        let dot = self.px(3.0);
        cv.fill(Rect::new(at.0 - dot / 2, at.1 - dot / 2, dot, dot), c.muted);
    }

    /// Something else happened, so the wheel no longer counts.
    pub fn stop_wheel(&mut self) {
        self.motion.stop_wheel();
    }

    pub fn motion_step(&mut self, now: Instant) {
        let m = &mut self.motion;
        let secs = m.last.map_or(0.0, |l| (now - l).as_secs_f32()).min(0.05);
        // A slightly late timer should not shift every frame after it.
        let due = m.at.filter(|at| *at <= now && now - *at < m.step).unwrap_or(now);
        (m.last, m.at) = (Some(now), Some(due + m.step));
        let mut busy = false;
        let d = part(m.wheel, secs, if m.glides { GLIDE } else { PULL });
        if d != 0.0 {
            m.wheel -= d;
            // The pointer may have moved on to something else since.
            let was = std::mem::replace(&mut self.mouse, self.motion.spot);
            let at = self.motion.spot;
            let chat = self.motion.glides && self.popup.is_none() && self.area_msgs.contains(at.0, at.1);
            let d = if chat && d < 0. {
                // Brake as the newest line approaches, without leaving a gap after it.
                let left = self.log().scroll;
                if left <= 1. {
                    self.stop_wheel();
                    -left
                } else {
                    d.max(-left * (1. - (-secs / 0.04).exp()))
                }
            } else {
                d
            };
            if d != 0. {
                self.wheel(d);
            }
            self.mouse = was;
        }
        let m = &mut self.motion;
        busy |= m.wheel != 0.0;
        let speed = self.steer_speed();
        if let Some(at) = self.motion.steer.filter(|_| speed != 0.0) {
            busy = true;
            let was = std::mem::replace(&mut self.mouse, at);
            self.wheel(-speed * secs);
            self.mouse = was;
            self.dirty = self.dirty.union(&self.steer_mark(at));
        }
        let m = &mut self.motion;
        if m.rise != 0.0 {
            m.rise -= part(m.rise, secs, PULL);
            busy |= m.rise != 0.0;
            self.dirty = self.dirty.union(&self.area_msgs);
        }
        if !m.rolls.is_empty() {
            self.dirty = self.dirty.union(&self.area_msgs);
            // The message can also be among those that were found, or in the inbox.
            if self.search.is_some() || self.modview.is_some() {
                self.dirty = self.dirty.union(&self.area_right);
            }
            if self.popup.is_some() {
                self.dirty = self.dirty.union(&m.panel);
            }
            m.rolls.retain(|r| r.4.elapsed().as_secs_f32() < ROLL);
            busy |= !m.rolls.is_empty();
        }
        let mut arrived = false;
        if let Some(s) = &mut m.slide {
            if let Some(goal) = s.goal {
                let wide = self.size.0.max(1) as f32;
                s.part += part((goal - s.part) * wide, secs, SLIDE) / wide;
                self.dirty = Rect::new(0, 0, self.size.0, self.size.1);
                if (goal - s.part).abs() * wide < 1.0 {
                    m.slide = None;
                    arrived = true;
                } else {
                    busy = true;
                }
            }
        }
        let mut turned = false;
        for b in m.bars.iter_mut().filter(|b| b.1 != b.2) {
            b.1 += part(b.2 - b.1, secs, PULL);
            busy |= b.1 != b.2;
            turned = true;
        }
        if turned {
            self.dirty = self.dirty.union(&self.area_rail);
        }
        let over = |t: Instant| t.elapsed().as_secs_f32() >= APPEAR;
        if let Some(t) = m.chan {
            self.dirty = self.dirty.union(&self.area_msgs);
            m.chan = Some(t).filter(|t| !over(*t));
            busy |= m.chan.is_some();
        }
        if let Some(t) = m.popup {
            self.dirty = self.dirty.union(&m.panel);
            m.popup = Some(t).filter(|t| !over(*t));
            busy |= m.popup.is_some();
        }
        if let Some((r, _, t)) = &m.going {
            self.dirty = self.dirty.union(r);
            if t.elapsed().as_secs_f32() >= LEAVE {
                m.going = None;
            } else {
                busy = true;
            }
        }
        if let Some(t) = m.filled {
            self.dirty = self.dirty.union(&m.card);
            m.filled = Some(t).filter(|t| t.elapsed().as_secs_f32() < FILL);
            busy |= m.filled.is_some();
        }
        if arrived {
            self.all();
        }
        if let Some((_, until)) = &self.toast {
            let left = until.saturating_duration_since(now);
            let shown = self.toast_for.saturating_sub(left);
            if shown.as_secs_f32() < APPEAR + 0.05 || left.as_secs_f32() <= LEAVE {
                let height = if self.touch.on { self.size.1 } else { self.px(100.) };
                self.dirty = self.dirty.union(&Rect::new(0, 0, self.size.0, height));
                busy = true;
            }
        }
        if let Some(w) = &mut self.watch {
            if let Some(t) = w.changed {
                w.changed = Some(t).filter(|t| t.elapsed().as_secs_f32() < 0.14);
                busy |= w.changed.is_some();
                self.all();
            }
        }
        if !busy {
            (self.motion.at, self.motion.last) = (None, None);
        }
    }

    /// The number beside an emoji changed.
    pub fn roll(&mut self, msg: Id, emoji: &Emoji, from: u32, to: u32) {
        if from == to || to == 0 || !self.moves() || !self.focused {
            return;
        }
        self.motion.rolls.retain(|r| r.0 != msg || r.1 != *emoji);
        self.motion.rolls.push((msg, emoji.clone(), from, to > from, Instant::now()));
        self.move_on();
    }

    /// What it was before, how far along the change is, and whether it grew.
    pub(crate) fn rolled(&self, msg: Id, emoji: &Emoji) -> Option<(u32, f32, bool)> {
        let r = self.motion.rolls.iter().find(|r| r.0 == msg && r.1 == *emoji)?;
        Some((r.2, along(r.4, ROLL), r.3))
    }

    /// Starts a notice at the top edge.
    pub fn toast_moves(&mut self) {
        if self.moves() {
            self.move_on();
        }
    }
    /// When a notice has to start to leave.
    pub fn toast_wake(&self) -> Option<Instant> {
        let until = self.toast.as_ref()?.1;
        let still = self.motion.at.is_none() && self.moves();
        until.checked_sub(Duration::from_secs_f32(LEAVE)).filter(|_| still)
    }
    /// How far a notice is from its place, from 1 to 0 and back.
    pub fn toast_off(&self) -> f32 {
        match &self.toast {
            Some((_, until)) if self.moves() => {
                let left = until.saturating_duration_since(Instant::now());
                if left.as_secs_f32() < LEAVE {
                    return (1.0 - left.as_secs_f32() / LEAVE).powi(2);
                }
                let shown = self.toast_for.saturating_sub(left).as_secs_f32();
                (1.0 - shown / APPEAR).max(0.0).powi(3)
            }
            _ => 0.0,
        }
    }

    /// Notices what is new at the bottom of the open channel. `newer` measures the
    /// messages that came after one.
    pub fn chat_moves(
        &mut self,
        chan: Id,
        newest: Id,
        foot: i32,
        still: bool,
        newer: impl FnOnce(&mut App, Id) -> Option<i32>,
    ) {
        let was = std::mem::replace(&mut self.motion.seen, (chan, newest, foot));
        if was == self.motion.seen {
            return;
        }
        if !self.moves() || !self.focused {
            self.motion.rise = 0.0;
            return;
        }
        // Messages that had to be fetched first come out of an empty page.
        let came = was.0 == chan && was.1 == 0 && was.2 == 0 && newest != 0;
        if was.0 != chan || came {
            self.motion.rise = 0.0;
            if was.0 != 0 {
                self.motion.chan = Some(Instant::now());
                self.motion.veil = if came || newest == 0 { 255.0 } else { 170.0 };
                self.move_on();
            }
            return;
        }
        // Someone who reads further up must not be moved, and a whole page isn't one message.
        if !still || newest == 0 {
            return;
        }
        let Some(more) = newer(self, was.1).map(|h| h + foot - was.2) else { return };
        if more > 0 && more < self.area_msgs.h / 2 {
            self.motion.rise += more as f32;
            self.move_on();
        }
    }

    /// Another channel comes out of the background.
    pub fn chat_fade(&mut self, cv: &mut Canvas, area: Rect) {
        if let Some(t) = self.motion.chan {
            let a = (1.0 - along(t, APPEAR)) * self.motion.veil;
            cv.fill(area, with_alpha(self.theme.colors.bg, a as u8));
        }
    }

    /// How tall the marker beside a server is right now, on its way to `want`.
    pub fn rail_bar(&mut self, p: Place, want: i32) -> i32 {
        if !self.moves() {
            return want;
        }
        let want = want as f32;
        let bars = &mut self.motion.bars;
        let Some(b) = bars.iter_mut().find(|b| b.0 == p) else {
            bars.push((p, want, want));
            return want as i32;
        };
        b.2 = want;
        let now = b.1;
        if now != want {
            self.move_on();
        }
        now as i32
    }

    fn popup_kinds(&self) -> [Option<Discriminant<Popup>>; 2] {
        [self.popup.as_ref().map(discriminant), self.under.as_ref().map(|u| discriminant(&**u))]
    }

    /// Before anything is painted: keeps how a popup looked that was just closed.
    pub fn popup_goes(&mut self, cv: &Canvas) {
        let (now, was) = (self.popup_kinds()[0], self.motion.kinds);
        if now == was[0] {
            return;
        }
        let r = std::mem::take(&mut self.motion.panel);
        let closed = was[0].is_some() && (now.is_none() || now == was[1]);
        let seen = self.motion.kept && !r.empty() && r.intersect(&cv.clip) == r;
        self.motion.going = (closed && seen && self.moves()).then(|| (r, cv.copy(r), Instant::now()));
        if self.motion.going.is_some() {
            self.move_on();
        }
    }

    /// Lets it fade over what was below it.
    pub fn popup_gone(&mut self, cv: &mut Canvas) {
        if let Some((r, was, t)) = &self.motion.going {
            lay_over(cv, r, was, (along(*t, LEAVE) * 256.0) as u32);
        }
    }

    /// Before a popup is drawn: whether it is a new one.
    pub fn popup_moves(&mut self) {
        let kinds = self.popup_kinds();
        let was = std::mem::replace(&mut self.motion.kinds, kinds);
        if kinds[0] == was[0] {
            return;
        }
        (self.motion.popup, self.motion.filled) = (None, None);
        self.stop_wheel();
        // What was below another popup was there already.
        if kinds[0].is_some() && kinds[0] != was[1] && self.moves() {
            self.motion.popup = Some(Instant::now());
            self.move_on();
        }
    }

    /// The rest of the profile on show has come.
    pub fn card_fills(&mut self) {
        if self.moves() {
            self.motion.filled = Some(Instant::now());
            self.move_on();
        }
    }
    /// How far it has come in, while it does.
    pub fn card_filled(&self) -> Option<f32> {
        self.motion.filled.map(|t| along(t, FILL)).filter(|a| *a < 1.0)
    }

    /// The popup is about to cover this part.
    pub fn popup_covers(&mut self, cv: &Canvas, r: Rect) {
        let r = r.intersect(&Rect::new(0, 0, self.size.0, self.size.1));
        if self.motion.panel.empty() {
            self.motion.panel = r;
        }
        if self.motion.popup.is_none() || self.motion.covered.is_some() || r.intersect(&cv.clip) != r {
            return;
        }
        self.motion.panel = r;
        self.motion.covered = Some((r, cv.copy(r)));
    }

    /// Only the popup on top moves, not the one below it.
    pub fn popup_uncover(&mut self) {
        (self.motion.covered, self.motion.panel) = (None, Rect::default());
        (self.motion.sheet, self.motion.filling) = (None, false);
    }

    /// The popup is drawn: lets it shine through and lowers it a little.
    pub fn popup_fade(&mut self, cv: &mut Canvas) {
        let (Some((r, old)), Some(t)) = (self.motion.covered.take(), self.motion.popup) else { return };
        let done = along(t, APPEAR);
        if let Some(sheet) = self.motion.sheet {
            return rise(cv, r, &old, sheet, done);
        }
        let (a, low) = ((done * 256.0) as u32, ((1.0 - done) * self.px(10.0) as f32) as i32);
        // From the bottom, because every row takes from one above it.
        for y in (0..r.h).rev() {
            let to = ((r.y + y) * cv.w + r.x) as usize;
            let under = &old[(y * r.w) as usize..][..r.w as usize];
            if y < low {
                cv.buf[to..to + under.len()].copy_from_slice(under);
                continue;
            }
            let from = to - (low * cv.w) as usize;
            for (x, u) in under.iter().enumerate() {
                cv.buf[to + x] = mix(*u, cv.buf[from + x], a);
            }
        }
    }
}

/// A menu comes up from the bottom edge, while what is behind it gets darker.
fn rise(cv: &mut Canvas, all: Rect, old: &[u32], sheet: Rect, done: f32) {
    let low = ((1.0 - done) * sheet.h as f32) as i32;
    let dark = (done * crate::view::phone::SHADE as f32) as u32;
    let w = all.w as usize;
    for y in (all.y..all.bottom()).rev() {
        let to = (y * cv.w + all.x) as usize;
        if y - low >= sheet.y {
            let from = to - (low * cv.w) as usize;
            cv.buf.copy_within(from..from + w, to);
        } else {
            let under = &old[((y - all.y) * all.w) as usize..][..w];
            for (o, u) in cv.buf[to..to + w].iter_mut().zip(under) {
                *o = mix(*u, 0xff00_0000, dark);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_during_a_slide_keep_the_whole_popup_together() {
        let panel = Rect::new(150, 100, 300, 240);
        let patch = Rect::new(160, 120, 40, 40);
        let beside = Rect::new(0, 0, 40, 40);
        let mut m = Motion { panel, ..Default::default() };
        assert_eq!(m.damage(patch), patch);
        m.popup = Some(Instant::now());
        assert_eq!(m.damage(patch), panel);
        assert_eq!(m.damage(beside), beside);
    }

    #[test]
    fn moving_to_a_faster_screen_changes_the_clock() {
        let mut m = Motion::default();
        m.refresh(Some(60_000));
        assert_eq!(m.step, Duration::from_secs_f64(1.0 / 60.0));
        m.refresh(Some(144_000));
        m.refresh(None);
        m.refresh(Some(0));
        assert_eq!(m.step, Duration::from_secs_f64(1.0 / 144.0));
    }

    #[test]
    fn a_way_is_gone_whole_and_soon() {
        for way in [60.0f32, -300.0, 0.4] {
            let (mut left, mut steps) = (way, 0);
            while left != 0.0 {
                let d = part(left, 0.008, PULL);
                assert!(d.abs() <= left.abs() && d * way > 0.0);
                left -= d;
                steps += 1;
            }
            assert!(steps < 50, "{way} took {steps} steps");
        }
    }

    /// While a closed popup fades, the window can shrink, or something beside it change.
    #[test]
    fn a_popup_goes_whatever_is_repainted() {
        let r = Rect::new(80, 10, 20, 50);
        for (w, h, clip) in [
            (100, 60, Rect::new(0, 0, 100, 60)),
            (100, 60, Rect::new(0, 20, 30, 40)),
            (100, 60, Rect::new(90, 50, 10, 10)),
            (50, 30, Rect::new(0, 0, 50, 30)),
            (90, 20, Rect::new(0, 0, 90, 20)),
        ] {
            let mut buf = vec![0; (w * h) as usize];
            lay_over(&mut Canvas { buf: &mut buf, w, clip }, &r, &vec![0xffffff; (r.w * r.h) as usize], 0);
            let seen = r.intersect(&clip);
            for (i, p) in buf.iter().enumerate() {
                let (x, y) = (i as i32 % w, i as i32 / w);
                assert_eq!(*p != 0, seen.contains(x, y), "{x} {y} of {w} {h}");
            }
        }
    }

    #[test]
    fn scrolling_rests_near_the_middle_and_has_a_limit() {
        assert_eq!([0.0, 12.0, -12.0].map(pace), [0.0; 3]);
        assert!(pace(20.0) > 0.0 && pace(-20.0) == -pace(20.0) && pace(200.0) > 2.0 * pace(100.0));
        assert_eq!(pace(1e6), 9000.0);
    }

    #[test]
    fn mixing_starts_and_ends_exactly() {
        for (a, b) in [(0x123456, 0xfedcba), (0xffffff, 0), (0, 0xffffff)] {
            assert_eq!((mix(a, b, 0), mix(a, b, 256)), (a, b));
        }
    }
}
