//! Drag the picture to a corner or pull its inner edge to resize it.
//! Store the preferred width before fitting it to the available space.
use super::Control;
use crate::app::{Act, App, Hit};
use crate::canvas::{Canvas, Rect};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placement {
    left: bool,
    top: bool,
    width: i32,
}

impl Default for Placement {
    fn default() -> Self {
        Self { left: false, top: false, width: 336 }
    }
}

impl Placement {
    pub fn load(t: &toml::Table) -> Self {
        let corner = t.get("video_corner").and_then(|v| v.as_str()).unwrap_or("");
        let width = t.get("floating_video_width").and_then(|v| v.as_integer()).unwrap_or(336);
        Self {
            left: matches!(corner, "top left" | "bottom left"),
            top: matches!(corner, "top left" | "top right"),
            width: width.clamp(192, 720) as i32,
        }
    }

    pub fn save(self, t: &mut toml::Table) {
        let corner = match (self.left, self.top) {
            (true, true) => "top left",
            (true, false) => "bottom left",
            (false, true) => "top right",
            (false, false) => "bottom right",
        };
        t.insert("video_corner".into(), corner.into());
        t.insert("floating_video_width".into(), i64::from(self.width).into());
    }

    fn fit(self, room: Rect, scale: f32) -> Rect {
        let w = ((self.width as f32 * scale).round() as i32).min(room.w).min(room.h * 16 / 9).max(0);
        let h = w * 9 / 16;
        let x = if self.left { room.x } else { room.right() - w };
        let y = if self.top { room.y } else { room.bottom() - h };
        Rect::new(x, y, w, h)
    }
}

pub(super) struct Grab {
    origin: (i32, i32),
    rect: Rect,
    resize: bool,
    moved: bool,
}

impl App {
    pub fn movie_down(&mut self) -> bool {
        if self.popup.is_some() {
            return false;
        }
        let (x, y) = self.mouse;
        let Some(Hit { act: Act::Movie(Control::Toggle), r, .. }) = self.hit(x, y) else {
            return false;
        };
        let rect = *r;
        let edge = self.px(14.);
        let Some(p) = self.film.as_mut().filter(|p| p.floating && p.area == rect) else {
            return false;
        };
        let distance = if self.cfg.video_place.left { rect.right() - x } else { x - rect.x };
        p.grab = Some(Grab { origin: (x, y), rect, resize: distance <= edge, moved: false });
        true
    }

    pub fn movie_pull(&mut self) -> bool {
        let far = self.px(4.);
        let Some(grab) = self.film.as_mut().and_then(|p| p.grab.as_mut()) else {
            return false;
        };
        let (dx, dy) = (self.mouse.0 - grab.origin.0, self.mouse.1 - grab.origin.1);
        grab.moved |= dx.abs().max(dy.abs()) >= far;
        if grab.moved {
            let at = &mut self.cfg.video_place;
            if grab.resize {
                let w = grab.rect.w + if at.left { dx } else { -dx };
                at.width = ((w as f32 / self.scale).round() as i32).clamp(192, 720);
            }
            self.all();
        }
        true
    }

    pub fn movie_up(&mut self) -> bool {
        let Some(p) = &mut self.film else {
            return false;
        };
        let Some(grab) = p.grab.take() else {
            return false;
        };
        if !grab.moved {
            if !grab.resize {
                self.control_film(Control::Toggle);
            }
            return true;
        }
        if !grab.resize {
            let r = p.area;
            self.cfg.video_place.left = r.x + r.w / 2 < self.size.0 / 2;
            self.cfg.video_place.top = r.y + r.h / 2 < p.bottom / 2;
        }
        self.cfg.save();
        self.all();
        true
    }

    pub(super) fn floating_rect(&self) -> Rect {
        let Some(p) = &self.film else {
            return Rect::default();
        };
        let pad = self.px(12.);
        let room = Rect::new(0, 0, self.size.0, p.bottom).inset(pad);
        if room.empty() {
            return Rect::default();
        }
        let place = self.cfg.video_place;
        let mut r = place.fit(room, self.scale);
        if let Some(g) = p.grab.as_ref().filter(|g| g.moved && !g.resize) {
            r.x = (g.rect.x + self.mouse.0 - g.origin.0).clamp(room.x, room.right() - r.w);
            r.y = (g.rect.y + self.mouse.1 - g.origin.1).clamp(room.y, room.bottom() - r.h);
        } else if !r.intersect(&self.cover).empty() {
            r = Placement { top: !place.top, ..place }.fit(room, self.scale);
        }
        r
    }

    pub(super) fn movie_grip(&mut self, cv: &mut Canvas, r: Rect) {
        if !self.hot(&r) && !self.film.as_ref().is_some_and(|p| p.grab.is_some()) {
            return;
        }
        let x = if self.cfg.video_place.left { r.right() - self.px(7.) } else { r.x + self.px(7.) };
        let h = self.px(34.).min(r.h / 3);
        let line = self.px(2.);
        let grip = Rect::new(x - line, r.y + (r.h - h) / 2, 2 * line, h);
        let c = &self.theme.colors;
        cv.rrect(grip.inset(-line), line * 2, c.bg);
        cv.rrect(grip, line, c.bright);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn floating_corner_and_size_survive_a_narrow_window_and_a_restart() {
        let mut config = toml::Table::new();
        for left in [false, true] {
            for top in [false, true] {
                let p = Placement { left, top, width: 422 };
                p.save(&mut config);
                let loaded = Placement::load(&config);
                assert_eq!(loaded, p);
                let small = loaded.fit(Rect::new(12, 12, 410, 142), 1.);
                assert!(small.bottom() <= 154);
                let big = loaded.fit(Rect::new(12, 12, 1200, 680), 1.5);
                assert_eq!(big.w, 633);
                assert_eq!(big.x == 12, left);
                assert_eq!(big.y == 12, top);
            }
        }
    }
}
