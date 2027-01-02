//! How things look where only one part fits on the screen: rows and buttons that fingers
//! hit, menus that come from the bottom, windows that take all of the screen, and pages
//! that follow the finger.
use super::*;
use crate::motion::Slide;
use crate::touch::Page;

/// What a menu or a picker is held by.
pub(crate) const HANDLE: f32 = 20.0;
/// How dark it gets behind a menu, up to 255.
pub(crate) const SHADE: u32 = 120;
/// How much of the way of the page on top the one below it goes.
const BELOW: f32 = 0.3;

impl App {
    pub(crate) fn target_height(&self, normal: f32) -> i32 {
        self.px(if self.touch.on { normal.max(44.) } else { normal })
    }

    /// The top of a chat: the way back, its name, and what is needed most. The rest is
    /// in one menu.
    pub(super) fn phone_head(
        &mut self,
        cv: &mut Canvas,
        area: Rect,
        ch: &Channel,
        name: &str,
        topic: &str,
        tools: Vec<(Sign, Act, bool)>,
    ) {
        let t = self.theme.clone();
        let c = &t.colors;
        let m = self.metrics();
        let hh = self.px(m.header);
        let menu = Act::ChanMenu(ch.id);
        self.hits.push(Hit { r: Rect { h: hh, ..area }, act: Act::Row, alt: Some(menu.clone()) });
        let side = self.px(m.button);
        let edge = area.right() - self.px(4.0);
        let button = |i: i32| Rect::new(edge - (i + 1) * side, (hh - side) / 2, side, side);
        let back = Rect::new(area.x + self.px(4.0), (hh - side) / 2, side, side);
        if self.paged() {
            self.sign_button(cv, back, Sign::Back, Act::Turn(Page::Lists));
        }
        let n = self.title().1;
        if self.paged() && n > 0 {
            self.badge(cv, back.right(), back.y + self.px(10.0), n);
        }
        // A call must not be hidden in a menu, and neither the way to look for something.
        let first = |s: Sign| matches!(s, Sign::Leave | Sign::Join | Sign::JoinCall | Sign::Call | Sign::Search);
        let (shown, rest): (Vec<_>, Vec<_>) = tools.into_iter().partition(|t| first(t.0));
        let mut right = 0;
        if !rest.is_empty() {
            let mut items: Vec<_> = rest.into_iter().flat_map(|(s, a, on)| s.overflow(a, on)).collect();
            if self.cfg.display.translate && !self.ed_text.is_empty() {
                items.push(("Translate draft with Google".into(), Act::DraftLangMenu));
            }
            self.sign_button(cv, button(0), Sign::More, Act::More(items));
            right += 1;
        }
        for (s, act, on) in shown.into_iter().rev() {
            let r = button(right);
            self.sign_button(cv, r, s, act);
            if on {
                self.drawing(cv, s, r, self.px(22.0), c.bright);
            }
            right += 1;
        }
        let mut x = if self.paged() { back.right() + self.px(4.0) } else { area.x + self.px(12.0) };
        let end = area.right() - self.px(8.0) - right * side;
        let start = x;
        if matches!(ch.kind, 1 | 3) {
            let s = self.px(32.0);
            let av = Rect::new(x, (hh - s) / 2, s, s);
            self.direct_picture(cv, ch, av, &av, name, c.bg);
            x += s + self.px(10.0);
        } else {
            let w = self.px(20.0);
            self.chan_mark(cv, ch, Rect::new(x, 0, w, hh), c.muted);
            x += w + self.px(8.0);
        }
        let parent = self.d.channels.get(&ch.parent_id).filter(|_| ch.is_thread());
        let below = match (&self.offline, ch.archived(), parent) {
            (Some(why), ..) => format!("offline: {why}"),
            (_, true, _) => "Closed".into(),
            (.., Some(p)) => format!("{}{}", p.mark(), p.name),
            _ => topic.to_string(),
        };
        let up = if below.is_empty() { 0 } else { self.px(9.0) };
        self.txt(cv, name, x, hh / 2 - up, end - x, Face::Name, c.bright);
        if up > 0 {
            let col = if self.offline.is_some() { c.danger } else { c.muted };
            self.txt(cv, &below, x, hh / 2 + self.px(10.0), end - x, Face::Small, col);
        }
        let act = if topic.is_empty() { menu.clone() } else { Act::Topic };
        self.hits.push(Hit { r: Rect::new(start, 0, end - start, hh), act, alt: Some(menu) });
        self.rule(cv, area.x, hh, area.w);
    }

    /// The top of the page with the people of a chat. Gives what is left for them.
    pub(super) fn people_head(&mut self, cv: &mut Canvas, area: Rect) -> Rect {
        let m = self.metrics();
        let (hh, side) = (self.px(m.header), self.px(m.button));
        let c = self.theme.colors.clone();
        let back = Rect::new(area.x + self.px(4.0), (hh - side) / 2, side, side);
        self.sign_button(cv, back, Sign::Back, Act::Turn(Page::Chat));
        let (x, name) = (back.right() + self.px(4.0), self.d.chan_name(self.chan));
        let w = area.right() - self.px(8.0) - x;
        self.txt(cv, "Members", x, hh / 2 - self.px(9.0), w, Face::Name, c.bright);
        self.txt(cv, &name, x, hh / 2 + self.px(10.0), w, Face::Small, c.muted);
        self.rule(cv, area.x, hh, area.w);
        let top = hh + self.px(4.0);
        Rect { y: area.y + top, h: (area.h - top).max(0), ..area }
    }

    /// What comes up from the bottom edge, over a darker screen. What is in it starts below
    /// its handle.
    pub(crate) fn sheet_panel(&mut self, cv: &mut Canvas, h: i32) -> Rect {
        let (sw, sh) = self.size;
        let r = Rect::new(0, sh - h, sw, h);
        let all = Rect::new(0, 0, sw, sh);
        self.popup_covers(cv, all);
        self.motion.sheet = Some(r);
        cv.fill(all, SHADE << 24);
        let t = self.theme.clone();
        let rad = self.px((t.shape.radius as f32 * 2.0).min(20.0));
        cv.rrect(Rect { h: r.h + rad, ..r }, rad, self.sheet_color());
        let (w, line) = (self.px(36.0), self.px(4.0));
        let grip = Rect::new((sw - w) / 2, r.y + self.px(8.0), w, line);
        cv.rrect(grip, line / 2, t.colors.faint);
        self.on(r, Act::Block);
        r
    }

    fn sheet_color(&self) -> Color {
        let c = &self.theme.colors;
        crate::tint::over(c.bg, if self.theme.shape.rule == Rule::Double { c.bg } else { c.raised })
    }

    /// A window that takes the whole screen.
    pub(crate) fn full_panel(&mut self, cv: &mut Canvas) -> Rect {
        let r = Rect::new(0, 0, self.size.0, self.size.1);
        self.popup_covers(cv, r);
        self.motion.filling = true;
        cv.fill(r, self.sheet_color());
        self.on(r, Act::Block);
        r
    }

    /// The colours of what lies under the bars of the system, above and below.
    pub fn edge_colors(&self) -> (Color, Color) {
        let c = &self.theme.colors;
        let plain = match self.touch.page {
            _ if !self.paged() || self.screen != Screen::Main => (c.bg, c.bg),
            Page::Lists => (c.sidebar, c.sidebar),
            _ => (c.bg, c.bg),
        };
        if self.popup.is_none() {
            plain
        } else if self.motion.filling {
            (self.sheet_color(), self.sheet_color())
        } else if self.motion.sheet.is_some() {
            (crate::motion::mix(plain.0, 0xff00_0000, SHADE), self.sheet_color())
        } else {
            plain
        }
    }

    /// Reveal the reply arrow under the message as the finger moves it.
    pub(super) fn reply_swipe(&mut self, cv: &mut Canvas, r: Rect, drag: i32) {
        let r = r.intersect(&cv.clip);
        if r.empty() || drag >= r.w {
            return;
        }
        for y in r.y..r.bottom() {
            let at = (y * cv.w + r.x) as usize;
            cv.buf.copy_within(at..at + (r.w - drag) as usize, at + drag as usize);
        }
        let slot = Rect { w: drag, ..r };
        let c = &self.theme.colors;
        cv.fill(slot, c.bg);
        let col = if drag >= self.px(60.) { c.accent } else { c.muted };
        self.drawing(cv, Sign::Reply, slot, self.px(24.).min(drag).min(r.h), col);
    }

    /// The two pages while one takes the place of the other.
    pub(super) fn slide_view(&mut self, cv: &mut Canvas, s: &mut Slide) {
        let (w, h) = self.size;
        let all = Rect::new(0, 0, w, h);
        if s.looks.is_none() {
            if cv.clip != all {
                return self.main_view(cv);
            }
            let n = (self.hits.len(), self.signs.len());
            let page = self.touch.page;
            let look = |a: &mut App, cv: &mut Canvas, p| {
                a.touch.page = p;
                a.main_view(cv);
                cv.copy(all)
            };
            let to = look(self, cv, s.to);
            let from = look(self, cv, s.from);
            self.touch.page = page;
            // Nothing can be pressed on the way.
            self.hits.truncate(n.0);
            self.signs.truncate(n.1);
            s.looks = Some((from, to));
        }
        let Some((from, to)) = &s.looks else { return };
        // The one further to the right lies on top.
        let (under, over, part) = if s.to > s.from { (from, to, s.part) } else { (to, from, 1.0 - s.part) };
        let edge = ((w as f32 * (1.0 - part)) as i32).clamp(0, w);
        let back = ((w as f32 * part * BELOW) as i32).clamp(0, w - edge);
        for y in cv.clip.y..cv.clip.bottom() {
            let row = (y * w) as usize;
            let out = &mut cv.buf[(y * cv.w) as usize..][..w as usize];
            let (a, b) = out.split_at_mut(edge as usize);
            a.copy_from_slice(&under[row + back as usize..][..edge as usize]);
            b.copy_from_slice(&over[row..][..(w - edge) as usize]);
        }
        let line = self.px(1.0);
        cv.fill(Rect::new(edge - line, 0, line, h), self.theme.colors.border);
    }
}
