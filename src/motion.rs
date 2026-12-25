//! Short movements: scrolling glides, new messages push the others up, popups
//! rise. Nothing here runs or takes memory while everything is still.

use crate::app::{App, Place, Popup};
use crate::canvas::{with_alpha, Canvas, Rect};
use crate::model::Id;
use std::mem::{discriminant, Discriminant};
use std::time::{Duration, Instant};

/// How long a popup or another channel takes to appear.
const APPEAR: f32 = 0.18;
/// How long a popup or notice takes to go.
const LEAVE: f32 = 0.14;
/// How long the rest of a profile takes to come in.
const FILL: f32 = 0.26;
/// What moves towards a place gets two thirds nearer in this time.
const PULL: f32 = 0.055;

pub struct Motion {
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
    spot: (i32, i32),
    /// How far the messages still have to move up for new ones.
    pub rise: f32,
    /// The open channel, its newest message, and the room below it.
    seen: (Id, Id, i32),
    /// When the open channel or popup appeared.
    chan: Option<Instant>,
    popup: Option<Instant>,
    /// The popup of the last picture and the one below it.
    kinds: [Option<Discriminant<Popup>>; 2],
    /// Where the popup is, and what it covers while it appears.
    covered: Option<(Rect, Vec<u32>)>,
    panel: Rect,
    /// A popup that was closed, how it looked and since when it goes.
    going: Option<(Rect, Vec<u32>, Instant)>,
    /// When the rest of a profile came, and the part of the window it changes.
    filled: Option<Instant>,
    pub card: Rect,
    /// The markers beside the servers: how tall they are and will be.
    bars: Vec<(Place, f32, f32)>,
}

impl Default for Motion {
    fn default() -> Motion {
        Motion {
            test: false,
            paced: false,
            step: Duration::from_millis(8),
            kept: true,
            at: None,
            last: None,
            wheel: 0.0,
            spot: (0, 0),
            rise: 0.0,
            seen: (0, 0, 0),
            chan: None,
            popup: None,
            kinds: [None; 2],
            covered: None,
            panel: Rect::default(),
            going: None,
            filled: None,
            card: Rect::default(),
            bars: Vec::new(),
        }
    }
}

/// How far along something is that began then: fast at first, and it comes to rest gently.
fn along(since: Instant, takes: f32) -> f32 {
    1.0 - (1.0 - since.elapsed().as_secs_f32() / takes).max(0.0).powi(3)
}

/// The part of the way to go in some time.
fn part(way: f32, secs: f32) -> f32 {
    if way.abs() < 1.0 {
        way
    } else {
        way * (1.0 - (-secs / PULL).exp())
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
    pub fn moves(&self) -> bool {
        self.cfg.smooth && (!self.headless || self.motion.test)
    }

    fn move_on(&mut self) {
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
        self.motion.wheel += dy;
        self.motion.spot = self.mouse;
        self.move_on();
    }

    /// Something else happened, so the wheel no longer counts.
    pub fn stop_wheel(&mut self) {
        self.motion.wheel = 0.0;
    }

    pub fn motion_step(&mut self, now: Instant) {
        let m = &mut self.motion;
        let secs = m.last.map_or(0.0, |l| (now - l).as_secs_f32()).min(0.05);
        (m.last, m.at) = (Some(now), Some(now + m.step));
        let mut busy = false;
        let d = part(m.wheel, secs);
        if d != 0.0 {
            m.wheel -= d;
            // The pointer may have moved on to something else since.
            let was = std::mem::replace(&mut self.mouse, self.motion.spot);
            self.wheel(d);
            self.mouse = was;
        }
        let m = &mut self.motion;
        busy |= m.wheel != 0.0;
        if m.rise != 0.0 {
            m.rise -= part(m.rise, secs);
            busy |= m.rise != 0.0;
            self.dirty = self.dirty.union(&self.area_msgs);
        }
        let mut turned = false;
        for b in m.bars.iter_mut().filter(|b| b.1 != b.2) {
            b.1 += part(b.2 - b.1, secs);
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
        if let Some((_, until)) = &self.toast {
            let left = until.saturating_duration_since(now);
            let shown = crate::app::TOAST.saturating_sub(left);
            if shown.as_secs_f32() < APPEAR + 0.05 || left.as_secs_f32() <= LEAVE {
                self.dirty = self.dirty.union(&Rect::new(0, 0, self.size.0, self.px(100.0)));
                busy = true;
            }
        }
        if !busy {
            (self.motion.at, self.motion.last) = (None, None);
        }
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
                let shown = crate::app::TOAST.saturating_sub(left).as_secs_f32();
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
        if was.0 != chan {
            self.motion.rise = 0.0;
            if was.0 != 0 {
                self.motion.chan = Some(Instant::now());
                self.move_on();
            }
            return;
        }
        // Someone who reads further up must not be moved, and a whole page isn't one message.
        if !still || was.1 == 0 {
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
            let a = (1.0 - along(t, APPEAR)) * 170.0;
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
    }

    /// The popup is drawn: lets it shine through and lowers it a little.
    pub fn popup_fade(&mut self, cv: &mut Canvas) {
        let (Some((r, old)), Some(t)) = (self.motion.covered.take(), self.motion.popup) else { return };
        let done = along(t, APPEAR);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_is_gone_whole_and_soon() {
        for way in [60.0f32, -300.0, 0.4] {
            let (mut left, mut steps) = (way, 0);
            while left != 0.0 {
                let d = part(left, 0.008);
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
    fn mixing_starts_and_ends_exactly() {
        for (a, b) in [(0x123456, 0xfedcba), (0xffffff, 0), (0, 0xffffff)] {
            assert_eq!((mix(a, b, 0), mix(a, b, 256)), (a, b));
        }
    }
}
