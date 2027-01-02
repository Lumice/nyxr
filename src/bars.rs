//! Thin bars beside what scrolls. They stand in the margin, so nothing moves for them,
//! and can be dragged.

use crate::app::{Act, App, Popup};
use crate::canvas::{Canvas, Rect};
use crate::model::Id;

/// What a bar scrolls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pane {
    Servers,
    Channels,
    People,
    Found,
    Chat,
    Posts,
    Login,
    /// The list of the window on top.
    Page,
    /// The one on the left of the server settings.
    Side,
    /// The same, for what is wider than its window.
    Sideways,
    /// A text file in a message. True for sideways.
    File(Id, Id, bool),
}

/// A bar as it was drawn last.
struct Bar {
    pane: Pane,
    track: Rect,
    thumb: Rect,
    /// How far it can scroll.
    range: f32,
    across: bool,
}

#[derive(Default)]
pub struct Bars {
    shown: Vec<Bar>,
    /// Which one is held, and where on it.
    held: Option<(Pane, i32)>,
}

impl Bars {
    pub fn clear(&mut self) {
        self.shown.clear();
    }
}

/// Where the thumb begins on a track and how long it is, when `at` of `total` is above.
fn thumb(track: i32, view: i32, total: i32, at: f32, least: i32) -> (i32, i32) {
    let long = ((i64::from(track) * i64::from(view) / i64::from(total.max(1))) as i32).max(least).min(track);
    let part = (at / (total - view).max(1) as f32).clamp(0.0, 1.0);
    (((track - long) as f32 * part).round() as i32, long)
}

impl App {
    /// The bar at the right edge of `view`, if not all of `total` fits there. `at` is how
    /// much of it is above.
    pub(crate) fn bar_beside(&mut self, cv: &mut Canvas, pane: Pane, view: Rect, total: i32, at: f32) {
        let (w, off) = if pane == Pane::Servers { (2.0, 1.0) } else { (4.0, 3.0) };
        let (w, off, end) = (self.px(w), self.px(off), self.px(2.0));
        let track = Rect::new(view.right() - off - w, view.y + end, w, view.h - 2 * end);
        self.scroll_bar(cv, pane, track, (view.h, total, at), false);
    }

    /// A bar on `track`. `of` is how much is seen, how much there is, and how much is before it.
    pub(crate) fn scroll_bar(&mut self, cv: &mut Canvas, pane: Pane, track: Rect, of: (i32, i32, f32), across: bool) {
        let (view, total, at) = of;
        let length = if across { track.w } else { track.h };
        let least = self.px(24.0);
        if total <= view || length < 2 * least {
            return;
        }
        let (from, long) = thumb(length, view, total, at, least);
        // A little more than what is seen can be taken hold of.
        let near = self.px(2.0);
        let (thumb, grip) = if across {
            let r = Rect::new(track.x + from, track.y, long, track.h);
            (r, Rect::new(r.x, r.y - near, r.w, r.h + 2 * near))
        } else {
            let r = Rect::new(track.x, track.y + from, track.w, long);
            (r, Rect::new(r.x - near, r.y, r.w + 2 * near - self.px(1.0), r.h))
        };
        let lit = self.bars.held.is_some_and(|h| h.0 == pane) || self.hot(&grip);
        let c = &self.theme.colors;
        // Barely there until it is wanted.
        let col = if lit { c.faint } else { crate::tint::mix(c.bg, c.faint, 0.4) };
        let round = if self.theme.shape.radius > 0 { track.w.min(track.h) / 2 } else { 0 };
        cv.rrect(thumb, round, col);
        // A file may be half out of sight.
        let grip = if matches!(pane, Pane::File(..)) { grip.intersect(&self.area_msgs) } else { grip };
        if !grip.empty() {
            self.on(grip, Act::Bar(pane));
        }
        self.bars.shown.push(Bar { pane, track, thumb, range: (total - view) as f32, across });
    }

    /// The button went down on a bar.
    pub(crate) fn bar_down(&mut self) -> bool {
        let (x, y) = self.mouse;
        let Some(Act::Bar(pane)) = self.hit(x, y).map(|h| h.act.clone()) else { return false };
        let Some(b) = self.bars.shown.iter().rev().find(|b| b.pane == pane) else { return false };
        self.bars.held = Some((pane, if b.across { x - b.thumb.x } else { y - b.thumb.y }));
        self.stop_wheel();
        self.hint_drop();
        self.all();
        true
    }

    /// The pointer moved. True while a bar is held.
    pub(crate) fn bar_pull(&mut self) -> bool {
        let Some((pane, grip)) = self.bars.held else { return false };
        let Some(b) = self.bars.shown.iter().rev().find(|b| b.pane == pane) else { return true };
        let (x, y) = self.mouse;
        let (at, free) = if b.across {
            (x - grip - b.track.x, b.track.w - b.thumb.w)
        } else {
            (y - grip - b.track.y, b.track.h - b.thumb.h)
        };
        let (range, part) = (b.range, (at as f32 / free.max(1) as f32).clamp(0.0, 1.0));
        self.bar_to(pane, (range * part).round(), range);
        true
    }

    pub(crate) fn bar_up(&mut self) -> bool {
        let held = self.bars.held.take().is_some();
        if held {
            self.all();
        }
        held
    }

    fn bar_to(&mut self, pane: Pane, at: f32, range: f32) {
        let area = match pane {
            Pane::Servers => {
                self.rail_scroll = at;
                self.area_rail
            }
            Pane::Channels => {
                self.side_scroll = at;
                self.area_side
            }
            Pane::People => {
                match &mut self.people {
                    Some(p) if self.d.channels.get(&self.chan).is_some_and(|c| c.kind != 3) => p.scroll = at,
                    _ => self.group_scroll = at,
                }
                self.area_right
            }
            Pane::Found => {
                if let Some(s) = &mut self.search {
                    s.scroll = at;
                }
                self.area_right
            }
            Pane::Chat => {
                // A conversation counts from its end.
                let l = self.log();
                l.scroll = range - at;
                if l.loaded {
                    l.error = None;
                }
                self.area_msgs
            }
            Pane::Login => return self.login_scroll(at),
            Pane::Posts => {
                if let Some(f) = &mut self.forum {
                    f.scroll = at;
                }
                return self.all();
            }
            Pane::Sideways => {
                if let Some(Popup::File(w)) = &mut self.popup {
                    w.at.0 = at;
                }
                return self.all();
            }
            Pane::File(msg, file, across) => {
                self.file_text.scroll_to(msg, file, across, at);
                return self.all();
            }
            Pane::Side => {
                if let Some(Popup::Admin(a)) = &mut self.popup {
                    a.desk.side = at;
                }
                return self.all();
            }
            Pane::Page => {
                if let Some(s) = self.popup.as_mut().and_then(Popup::scroll) {
                    *s = at;
                }
                return self.all();
            }
        };
        self.dirty = self.dirty.union(&area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thumb_shows_how_much_there_is() {
        assert_eq!(thumb(100, 100, 400, 0.0, 10), (0, 25));
        assert_eq!(thumb(100, 100, 400, 300.0, 10), (75, 25));
        // Never too short to take hold of, nor past the end.
        assert_eq!(thumb(100, 100, 100_000, 99_900.0, 24), (76, 24));
        assert_eq!(thumb(100, 100, 400, 9000.0, 10), (75, 25));
    }
}
