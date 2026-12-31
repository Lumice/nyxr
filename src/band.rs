//! The accounts as tabs along the top edge of the window. Everything else is drawn and
//! clicked as if the window began below them, so nothing else has to know that they are there.
use crate::accounts::Do;
use crate::app::*;
use crate::canvas::{Canvas, Rect};
use crate::icons::Sign;
use crate::view::Face;
use std::hash::{DefaultHasher, Hash, Hasher};

const HEIGHT: f32 = 40.0;
/// Of a tab with room to spare. Equal ones stay where they are when something arrives.
const WIDE: f32 = 200.0;
/// Below this only pictures are left.
const NARROW: f32 = 76.0;

#[derive(Default)]
pub struct Band {
    /// How high it is, 0 without tabs or anything of the system above them.
    pub h: i32,
    /// What the system covers at the top and at the bottom: its bars and the keyboard.
    pub top: i32,
    pub foot: i32,
    /// The colours under the bars of the system.
    edges: (u32, u32),
    mouse: Option<(i32, i32)>,
    /// A button went down below it and is still held, so what it drags may come up here.
    held: bool,
    /// The same for one that went down on it, whose release means nothing below.
    took: bool,
    tabs: Vec<(Rect, Do)>,
    look: u64,
    /// The pictures on them. They stay when another account comes into use.
    pub faces: Vec<u64>,
}

impl Band {
    fn over(&self) -> Option<usize> {
        let (x, y) = self.mouse?;
        self.tabs.iter().position(|t| t.0.contains(x, y))
    }
}

impl App {
    /// The size of the window with the tabs.
    pub fn whole(&self) -> (i32, i32) {
        (self.size.0, self.size.1 + self.band.h + self.band.foot)
    }

    fn band_look(&self) -> u64 {
        let (a, mut h) = (&self.cfg.accounts, DefaultHasher::new());
        for (i, k) in a.list.iter().enumerate() {
            (a.shown(i), a.below(i), &k.face, a.is_active(i), self.beside.unread_of(&k.key)).hash(&mut h);
        }
        h.finish()
    }

    /// Makes room for the tabs or takes it back, and has them drawn again if they changed.
    pub fn band_fit(&mut self) {
        let (w, whole) = self.whole();
        let wanted = self.cfg.account_tabs && self.cfg.accounts.list.len() > 1 && !self.watch_fills();
        let h = self.band.top + if wanted && whole >= self.px(320.0) { self.px(HEIGHT) } else { 0 };
        if h != self.band.h {
            self.band.h = h;
            self.size = (w, whole - h - self.band.foot);
            self.band.tabs.clear();
            self.all();
        }
        if self.band.top + self.band.foot > 0 {
            let edges = self.edge_colors();
            if std::mem::replace(&mut self.band.edges, edges) != edges {
                self.all();
            }
        }
        if h == self.band.top {
            return;
        }
        let look = self.band_look();
        if std::mem::replace(&mut self.band.look, look) != look {
            self.band_dirty();
        }
    }

    /// The system covers something else than before.
    pub fn covered(&mut self, top: i32, foot: i32) {
        if (top, foot) != (self.band.top, self.band.foot) {
            let (w, h) = self.whole();
            (self.band.top, self.band.foot) = (top, foot);
            self.resize(w, h, self.base);
        }
    }

    fn band_dirty(&mut self) {
        self.dirty = self.dirty.union(&Rect::new(0, -self.band.h, self.size.0, self.band.h));
    }

    /// The pointer moved, seen from the corner of the window. On the tabs this says whether
    /// it is over one.
    pub fn band_point(&mut self, x: i32, y: i32) -> Option<bool> {
        let old = self.band.over();
        let here = !self.band.held && (0..self.band.h).contains(&y);
        self.band.mouse = here.then_some((x, y));
        let now = self.band.over();
        if old != now {
            self.band_dirty();
        }
        here.then_some(now.is_some())
    }

    /// A mouse button went down or up. Returns whether that was for the tabs.
    pub fn band_click(&mut self, left: bool, press: bool) -> bool {
        if !press {
            self.band.held = false;
            return std::mem::take(&mut self.band.took);
        }
        if self.band.mouse.is_none() {
            self.band.held = true;
            return false;
        }
        self.steer_end();
        self.band.took = true;
        if let Some(i) = self.band.over().filter(|_| left) {
            let (r, act) = self.band.tabs[i];
            if matches!(act, Do::Use(i) if self.cfg.accounts.is_active(i)) {
                if self.popup.is_some() {
                    self.act(Act::Close);
                }
            } else {
                // If it has to ask first, it does so right below the tab.
                self.mouse = (r.x, 0);
                self.act(Act::Accounts(act));
                self.mouse = (-1, -1);
            }
        }
        true
    }

    /// Draws what lies in `clip` of the whole window.
    pub fn paint_whole(&mut self, buf: &mut [u32], w: i32, clip: Rect) {
        let (top, clip_foot) = (self.band.h, clip);
        let (above, below) = buf.split_at_mut((top * w) as usize);
        let rest = clip.down(-top).intersect(&Rect::new(0, 0, w, self.size.1));
        if !rest.empty() {
            self.paint(&mut Canvas { buf: below, w, clip: rest });
        }
        let clip = clip.intersect(&Rect::new(0, 0, w, top));
        if !clip.empty() {
            self.band_view(&mut Canvas { buf: above, w, clip });
        }
        let foot = clip_foot.intersect(&Rect::new(0, top + self.size.1, w, self.band.foot));
        if !foot.empty() {
            let col = self.edge_colors().1;
            Canvas { buf: below, w, clip: foot.down(-top) }.fill(foot.down(-top), col);
        }
    }

    fn band_view(&mut self, cv: &mut Canvas) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (w, h) = (cv.w, self.band.h);
        let all = Rect::new(0, 0, w, h);
        cv.fill(all, c.bg);
        cv.fill(all, if h == self.band.top { self.edge_colors().0 } else { c.rail });
        let over = self.band.over();
        self.band.tabs.clear();
        self.band.faces.clear();
        let (top, line) = (self.band.top, self.px(1.0));
        if h == top {
            return;
        }
        self.rule(cv, 0, h - line, w);
        let (edge, gap, th) = (self.px(8.0), self.px(4.0), self.px(28.0));
        let rad = self.px(t.shape.radius as f32).min(th / 2);
        let n = self.cfg.accounts.list.len();
        let share = (w - 2 * edge - th) / n.max(1) as i32 - gap;
        let bare = share < self.px(NARROW);
        let tw = if bare { th } else { share.min(self.px(WIDE)) };
        let mut r = Rect::new(edge, top + (h - top - line - th) / 2, tw, th);
        for i in 0..n {
            let active = self.cfg.accounts.is_active(i);
            let hot = over == Some(i);
            if active || hot {
                cv.rrect(r, rad, if active { c.selected } else { c.hover });
            }
            let ink = if active {
                c.selected_text
            } else if hot {
                c.bright
            } else {
                c.text
            };
            self.band_tab(cv, r, i, bare, ink);
            self.band.tabs.push((r, Do::Use(i)));
            r.x += tw + gap;
        }
        r.w = th;
        // While an account is being added, none of the others is in use.
        let adds = self.cfg.accounts.active.is_none();
        let hot = over == Some(n);
        if adds || hot {
            cv.rrect(r, rad, if adds { c.selected } else { c.hover });
        }
        let ink = if adds {
            c.selected_text
        } else if hot {
            c.bright
        } else {
            c.muted
        };
        self.drawing(cv, Sign::Plus, r, self.px(16.0), ink);
        self.band.tabs.push((r, Do::Add(true)));
    }

    fn band_tab(&mut self, cv: &mut Canvas, r: Rect, i: usize, bare: bool, ink: u32) {
        let c = self.theme.colors.clone();
        let a = self.cfg.accounts.list[i].clone();
        let (name, below) = (self.cfg.accounts.shown(i), self.cfg.accounts.below(i));
        let waits = self.beside.unread_of(&a.key);
        let (s, pad, cy) = (self.px(20.0), self.px(6.0), r.y + r.h / 2);
        let av = Rect::new(if bare { r.x + (r.w - s) / 2 } else { r.x + pad }, cy - s / 2, s, s);
        let face = Some(a.face).filter(|f| !f.is_empty());
        let req = face.clone().map(|url| crate::images::ImgReq { url, w: s as u32, h: s as u32, animate: false });
        self.icon(cv, av, face, &name, a.key.user, s * self.round() / 100);
        if let Some(req) = req {
            // When it arrives, what is drawn again has to be up here.
            self.band.faces.push(req.key());
            self.imgs.also(&req, Rect::new(0, -self.band.h, self.size.0, self.band.h));
        }
        if bare {
            if waits > 0 {
                self.badge(cv, r.right() + self.px(2.0), r.y + self.px(6.0), waits);
            }
            return;
        }
        let x = av.right() + self.px(8.0);
        let mut right = r.right() - self.px(8.0);
        if waits > 0 {
            right = r.right() - pad;
            self.badge(cv, right, cy, waits);
            right -= self.badge_wide(waits) + pad;
        }
        let used = self.txt(cv, &name, x, cy, right - x, Face::Ui, ink);
        let x = x + used + pad;
        if !below.is_empty() && right - x >= self.px(32.0) {
            let col = match self.cfg.accounts.is_active(i) {
                // The quiet colour can vanish on the one behind what is chosen.
                true => crate::tint::mix(c.selected_text, c.selected, 0.25),
                false if a.ended => c.danger,
                false => c.muted,
            };
            self.txt(cv, &below, x, cy, right - x, Face::Small, col);
        }
    }

    /// For tours: where the middle of a tab is.
    pub fn band_at(&self, i: usize) -> Option<(i32, i32)> {
        self.band.tabs.get(i).map(|(r, _)| (r.x + r.w / 2, r.y + r.h / 2))
    }

    /// For tours: the tabs, with what waits and which one is in use.
    pub fn band_words(&self) -> String {
        let a = &self.cfg.accounts;
        let tab = |i: usize| {
            let waits = self.beside.unread_of(&a.list[i].key);
            format!("{}{} {waits}", if a.is_active(i) { "*" } else { "" }, a.shown(i))
        };
        let n = if self.band.h == 0 { 0 } else { a.list.len() };
        format!("{} high, {:?}", self.band.h, (0..n).map(tab).collect::<Vec<_>>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{Key, Known};

    fn known(user: u64) -> Known {
        let key = Key { instance: crate::instance::HOME.into(), user };
        let name = format!("name{user}");
        Known { key, handle: name.clone(), name, ended: false, face: String::new() }
    }

    fn two() -> App {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, Config::from_table(Default::default()), 1.);
        a.headless = true;
        a.cfg.accounts.list = (1..3).map(known).collect();
        a.cfg.accounts.active = Some(a.cfg.accounts.list[0].key.clone());
        a.resize(900, 700, 1.);
        a
    }

    fn painted(a: &mut App) -> Vec<u32> {
        let (w, h) = a.whole();
        let mut buf = vec![0; (w * h) as usize];
        a.paint_whole(&mut buf, w, Rect::new(0, 0, w, h));
        buf
    }

    #[test]
    fn tabs_take_their_room_from_the_top_and_give_it_back() {
        let mut a = two();
        assert_eq!((a.size, a.whole()), ((900, 660), (900, 700)));
        a.cfg.account_tabs = false;
        a.band_fit();
        assert_eq!((a.size, a.whole()), ((900, 700), (900, 700)));
        a.cfg.account_tabs = true;
        a.band_fit();
        a.cfg.accounts.list.pop();
        a.band_fit();
        assert_eq!(a.size, (900, 700), "one account needs no tabs");
    }

    #[test]
    fn a_window_too_low_for_them_has_none() {
        let mut a = two();
        a.resize(900, 300, 1.);
        assert_eq!((a.size, a.band.h), ((900, 300), 0));
    }

    #[test]
    fn a_click_is_for_the_tabs_only_where_they_are() {
        let mut a = two();
        painted(&mut a);
        assert_eq!(a.band.tabs.len(), 3);
        assert_eq!(a.band_point(300, 200), None);
        assert!(!a.band_click(true, true));
        // What is dragged from below may come up here.
        assert_eq!(a.band_point(300, 10), None);
        assert!(!a.band_click(true, false));
        let (x, y) = a.band_at(1).unwrap();
        assert_eq!(a.band_point(x, y), Some(true));
        assert!(a.band_click(true, true) && a.band_click(true, false));
        assert!(!a.band_click(true, false));
        assert_eq!(a.band_point(890, 10), Some(false));
    }

    #[test]
    fn pointing_at_a_tab_draws_only_the_tabs_again() {
        let mut a = two();
        let first = painted(&mut a);
        a.dirty = Rect::default();
        let (x, y) = a.band_at(1).unwrap();
        a.band_point(x, y);
        assert_eq!(a.dirty, Rect::new(0, -40, 900, 40));
        let mut part = first.clone();
        a.paint_whole(&mut part, 900, Rect::new(0, 0, 900, 40));
        assert!(part != first && part[40 * 900..] == first[40 * 900..]);
        assert!(part == painted(&mut a));
    }

    #[test]
    fn pictures_drawn_before_anyone_can_fetch_them_are_asked_for_later() {
        let mut a = two();
        a.cfg.accounts.list[0].face = "http://127.0.0.1:1/a.webp".into();
        a.net = crate::net::Net::opening(std::sync::Arc::new(|_| ()));
        painted(&mut a);
        let key = a.band.faces[0];
        assert!(!a.imgs.knows(key));
        (a.net, ..) = crate::net::fake("http://127.0.0.1:1".into());
        painted(&mut a);
        assert!(a.imgs.knows(key));
    }

    #[test]
    fn many_accounts_fit_into_a_narrow_window() {
        let mut a = two();
        a.cfg.accounts.list.extend((3..9).map(known));
        a.resize(420, 700, 1.);
        painted(&mut a);
        assert_eq!(a.band.tabs.len(), 9);
        assert!(a.band.tabs.windows(2).all(|t| t[0].0.right() < t[1].0.x));
        assert!(a.band.tabs[8].0.right() <= 420);
    }
}
