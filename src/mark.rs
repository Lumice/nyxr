//! Whether someone is here, as a mark on the corner of their picture. Each kind has
//! a shape of its own, so that nobody has to tell the colours apart.

use crate::app::{App, Data};
use crate::canvas::{Canvas, Color, Rect};
use crate::model::{Id, Presence};

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Mark {
    /// Not here, or not known. This has no mark.
    #[default]
    Away,
    Online,
    Idle,
    Busy,
}

impl Mark {
    pub fn of(status: &str) -> Mark {
        match status {
            "" | "offline" | "invisible" => Mark::Away,
            "idle" => Mark::Idle,
            "dnd" => Mark::Busy,
            _ => Mark::Online,
        }
    }
}

impl From<&Presence> for Mark {
    fn from(p: &Presence) -> Mark {
        Mark::of(&p.status)
    }
}

impl Data {
    /// Fluxer only tells this about friends, and about the people of an open list.
    pub fn mark(&self, u: Id) -> Mark {
        if u == self.me.id {
            return Mark::of(&self.set.status);
        }
        self.here.get(&u).map_or(Mark::Away, Mark::from)
    }
}

impl App {
    /// The same, with what the list at the side says.
    pub fn mark_of(&self, u: Id) -> Mark {
        let known = self.d.mark(u);
        let listed = || self.people.as_ref().and_then(|p| p.mark(u)).unwrap_or_default();
        if known == Mark::Away {
            listed()
        } else {
            known
        }
    }

    /// Draws it on the corner of the picture in `r`, which lies on `under`.
    pub fn mark_view(&self, cv: &mut Canvas, r: Rect, m: Mark, under: Color) {
        let c = &self.theme.colors;
        let col = match m {
            Mark::Away => return,
            Mark::Online => c.online,
            Mark::Idle => c.idle,
            Mark::Busy => c.danger,
        };
        let s = (r.w * if r.w > self.px(60.0) { 20 } else { 32 } / 100).max(self.px(9.0));
        let gap = (s / 6).max(1);
        // Square pictures get square marks.
        let round = |s: i32| if self.theme.shape.avatar_radius < 20 { 0 } else { s / 2 };
        let at = Rect::new(r.right() - s + gap, r.bottom() - s + gap, s, s);
        cv.rrect(at.inset(-gap), round(s + 2 * gap), under);
        cv.rrect(at, round(s), col);
        match m {
            Mark::Idle => {
                let (cut, off) = if round(s) == 0 { (s / 2, 0) } else { (s * 2 / 3, gap / 2) };
                cv.rrect(Rect::new(at.x - off, at.y - off, cut, cut), round(cut), under);
            }
            Mark::Busy => {
                let (w, h) = (s * 6 / 10, (s / 5).max(2));
                cv.fill(Rect::new(at.x + (s - w) / 2, at.y + (s - h) / 2, w, h), under);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_fluxer_calls_them() {
        let all = ["", "offline", "invisible", "online", "idle", "dnd", "streaming"].map(Mark::of);
        use Mark::*;
        assert_eq!(all, [Away, Away, Away, Online, Idle, Busy, Online]);
    }
}
