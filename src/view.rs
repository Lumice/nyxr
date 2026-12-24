//! Drawing. The whole window is described from scratch on every frame, but the
//! canvas clip means only the damaged part costs pixels, and message layouts
//! are cached while they are near the screen.

use crate::app::*;
use crate::canvas::{with_alpha, Canvas, Color, Rect};
use crate::images::{ImgReq, Pic};
use crate::model::*;
use crate::text::{self, Kind, Look, Run, Span, TextBlock};
use crate::theme::{Rule, Theme};
use cosmic_text::Edit;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const HEAD: u8 = 1;
const DAY: u8 = 2;
const NEW: u8 = 4;

enum Pk {
    Text(TextBlock, Color),
    /// Border colour, fill, corner radius.
    Box(Color, Color, i32),
    Pic(ImgReq, i32),
    Avatar(Box<User>),
    Label(String, Face, Color),
    Centre(String, Face, Color),
}

struct Part {
    r: Rect,
    k: Pk,
    act: Option<Act>,
}

struct Lay {
    h: i32,
    parts: Vec<Part>,
}

#[derive(Default)]
pub struct Cache {
    lays: HashMap<Id, (u8, Lay, u64)>,
    heights: HashMap<Id, (u8, i32)>,
    width: i32,
    pub jump: Option<Id>,
}

impl Cache {
    pub fn clear(&mut self) {
        self.lays.clear();
        self.heights.clear();
    }
    pub fn forget(&mut self, id: Id) {
        self.lays.remove(&id);
        self.heights.remove(&id);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    Ui,
    Small,
    Name,
    Big,
    Emoji,
    /// Names, times and tags inside messages, which follow the text size.
    MsgName,
    MsgSmall,
    Tag,
}

impl Face {
    fn get(self, t: &Theme, scale: f32, text: f32) -> (&str, f32, bool) {
        let scale = if matches!(self, Face::MsgName | Face::MsgSmall | Face::Tag) { scale * text } else { scale };
        let (f, s, b) = match self {
            Face::Ui => (&t.fonts.ui, t.fonts.size, false),
            Face::Tag => (&t.fonts.ui, (t.fonts.size * 0.72).round(), true),
            Face::Small | Face::MsgSmall => (&t.fonts.ui, (t.fonts.size * 0.82).round(), false),
            Face::Name | Face::MsgName => (&t.fonts.names, t.fonts.name_size, t.shape.bold_names),
            Face::Big => (&t.fonts.names, t.fonts.name_size * 2.0, t.shape.bold_names),
            Face::Emoji => return (text::EMOJI_FONT, 24.0 * scale, false),
        };
        (f, s * scale, b)
    }
}

/// A guild's channels in sidebar order: loose ones, then each category.
pub fn guild_rows(d: &Data, g: Id, collapsed: &HashSet<Id>) -> Vec<Id> {
    let mut all: Vec<&Channel> =
        d.channels.values().filter(|c| c.guild_id == g && matches!(c.kind, 0 | 2 | 4 | 5 | 998)).collect();
    all.sort_by_key(|c| (c.kind == 2, c.position, c.id));
    let cats: HashSet<Id> = all.iter().filter(|c| c.kind == 4).map(|c| c.id).collect();
    let mut out: Vec<Id> = all.iter().filter(|c| c.kind != 4 && !cats.contains(&c.parent_id)).map(|c| c.id).collect();
    for cat in all.iter().filter(|c| c.kind == 4) {
        out.push(cat.id);
        if !collapsed.contains(&cat.id) {
            out.extend(all.iter().filter(|c| c.kind != 4 && c.parent_id == cat.id).map(|c| c.id));
        }
    }
    out
}

/// Asks the media proxy for a picture at the size it is drawn.
fn sized(url: &str, w: u32, anim: bool) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}format=webp&width={}{}", w.max(1), if anim { "&animated=true" } else { "" })
}

fn is_anim(m: &Media) -> bool {
    m.flags & 32 != 0 || m.content_type == "image/gif"
}

fn fit(w: u32, h: u32, mw: i32, mh: i32, scale: f32) -> (i32, i32) {
    let (w, h) = if w == 0 || h == 0 { (320.0, 200.0) } else { (w as f32 * scale, h as f32 * scale) };
    let k = (mw as f32 / w).min(mh as f32 / h).min(1.0);
    (((w * k) as i32).max(24), ((h * k) as i32).max(24))
}

fn bytes(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{} KB", n / 1024),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

const AVATARS: [Color; 6] = [0xff4641d9, 0xfff0b100, 0xff00bba7, 0xff2b7fff, 0xffad46ff, 0xff6a7282];

impl App {
    #[allow(clippy::too_many_arguments)]
    fn txt(&mut self, cv: &mut Canvas, s: &str, x: i32, cy: i32, w: i32, f: Face, c: Color) -> i32 {
        let t = self.theme.clone();
        let (fam, size, bold) = f.get(&t, self.scale, self.cfg.size(Sz::Text));
        self.fonts.text(cv, s, x, cy, w, fam, size, bold, c)
    }

    fn tw(&mut self, s: &str, f: Face) -> i32 {
        let t = self.theme.clone();
        let (fam, size, bold) = f.get(&t, self.scale, self.cfg.size(Sz::Text));
        self.fonts.width(s, fam, size, bold)
    }

    fn centre(&mut self, cv: &mut Canvas, s: &str, r: Rect, f: Face, c: Color) {
        let w = self.tw(s, f).min(r.w);
        self.txt(cv, s, r.x + (r.w - w) / 2, r.y + r.h / 2, r.w, f, c);
    }

    fn on(&mut self, r: Rect, act: Act) {
        self.hits.push(Hit { r, act, alt: None });
    }

    /// A clickable label with a hover background. Returns its rectangle.
    fn button(&mut self, cv: &mut Canvas, r: Rect, s: &str, act: Act, strong: bool) {
        let c = self.theme.clone();
        let hot = self.hot(&r);
        let rad = self.px(c.shape.radius as f32);
        if strong {
            cv.rrect(r, rad, c.colors.accent);
        } else if hot {
            cv.rrect(r, rad, c.colors.hover);
        }
        let col = if strong {
            c.colors.on_accent
        } else if hot {
            c.colors.bright
        } else {
            c.colors.muted
        };
        self.centre(cv, s, r, Face::Ui, col);
        self.on(r, act);
    }

    fn pic(&mut self, cv: &mut Canvas, r: Rect, req: &ImgReq, rad: i32) -> bool {
        if !cv.visible(&r) {
            return true;
        }
        let bg = self.theme.colors.raised;
        let (key, pic, fetch) = self.imgs.get(req);
        let ok = match pic {
            Pic::Still(i) => {
                cv.image(r, i, rad);
                true
            }
            Pic::Anim(a) => {
                cv.image(r, &a.cur, rad);
                self.anims.push((key, r.intersect(&cv.clip)));
                true
            }
            Pic::Loading => {
                cv.rrect(r, rad, with_alpha(bg, 160));
                true
            }
            Pic::Failed(_) => false,
        };
        if fetch {
            self.net.image(req.clone());
        }
        ok
    }

    fn icon(&mut self, cv: &mut Canvas, r: Rect, url: Option<String>, name: &str, id: Id, rad: i32) {
        if let Some(url) = url {
            let req = ImgReq { url, w: r.w as u32, h: r.h as u32, animate: false };
            if self.pic(cv, r, &req, rad) {
                return;
            }
        }
        cv.rrect(r, rad, AVATARS[(id % 6) as usize]);
        let s: String = name.chars().next().into_iter().flat_map(|c| c.to_uppercase()).collect();
        self.centre(cv, &s, r, Face::Name, 0xffff_ffff);
    }

    fn avatar(&mut self, cv: &mut Canvas, r: Rect, u: &User, guild: Id) {
        let url = self.avatar_url(u, guild);
        let rad = r.w * self.theme.shape.avatar_radius / 100;
        let name = u.display().to_string();
        self.icon(cv, r, url, &name, u.id, rad);
    }

    fn avatar_url(&self, u: &User, guild: Id) -> Option<String> {
        let own = self.d.guild(guild).and_then(|g| g.members.get(&u.id));
        if own.is_some_and(|m| m.no_avatar) {
            return None;
        }
        if let Some(m) = own.filter(|m| !m.avatar.is_empty()) {
            let (host, id) = (&self.net.http.media, u.id);
            return Some(format!("{host}/guilds/{guild}/users/{id}/avatars/{}.webp?size=128&animated=false", m.avatar));
        }
        (!u.avatar.is_empty())
            .then(|| format!("{}/avatars/{}/{}.webp?size=128&animated=false", self.net.http.media, u.id, u.avatar))
    }

    fn emoji_req(&self, e: &Emoji, px: i32) -> ImgReq {
        let px = px.max(1) as u32;
        let size = if px > 64 { 160 } else { 64 };
        let url = format!("{}/emojis/{}.webp?size={size}&animated={}", self.net.http.media, e.id, e.animated);
        ImgReq { url, w: px, h: px, animate: e.animated }
    }

    fn sticker_req(&self, s: &Emoji, px: i32) -> ImgReq {
        let url = format!("{}/stickers/{}.webp?size=160&animated={}", self.net.http.media, s.id, s.animated);
        ImgReq { url, w: px as u32, h: px as u32, animate: s.animated }
    }

    fn rule(&mut self, cv: &mut Canvas, x: i32, y: i32, w: i32) {
        let (c, t) = (self.theme.colors.border, self.px(1.0));
        match self.theme.shape.rule {
            Rule::None => {}
            Rule::Single => cv.fill(Rect::new(x, y, w, t), c),
            Rule::Double => {
                cv.fill(Rect::new(x, y - 2 * t, w, t), c);
                cv.fill(Rect::new(x, y, w, t), c);
            }
        }
    }

    pub fn paint(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        let whole = cv.clip == Rect::new(0, 0, self.size.0, self.size.1);
        let anims = std::mem::take(&mut self.anims);
        // Partial repaints skip most pictures, which are still in use.
        self.imgs.frame += u64::from(whole);
        let t = self.theme.clone();
        let (w, h) = self.size;
        cv.fill(Rect::new(0, 0, w, h), t.colors.bg);
        match self.screen.clone() {
            Screen::Login { code, error, busy } => self.login_view(cv, code, error, busy),
            Screen::Connecting => {
                let s = match &self.offline {
                    Some(e) => format!("Can't reach Fluxer: {e}. Trying again."),
                    None => "Connecting".into(),
                };
                self.centre(cv, &s, Rect::new(0, 0, w, h), Face::Ui, t.colors.muted);
            }
            Screen::Main => self.main_view(cv),
        }
        if self.popup.is_some() {
            self.popup_view(cv);
        }
        self.toast_view(cv);
        for (k, r) in anims {
            // Animations outside the repainted part are still running.
            if !whole && r.intersect(&cv.clip) != r {
                self.anims.retain(|a| a.0 != k || a.1.intersect(&r) != a.1);
                self.anims.push((k, r));
            }
        }
        self.imgs.evict();
        let frame = self.imgs.frame;
        self.lay.lays.retain(|_, l| l.2 + 1 >= frame);
    }

    fn toast_view(&mut self, cv: &mut Canvas) {
        let Some((s, _)) = self.toast.clone() else { return };
        let t = self.theme.clone();
        let max = self.size.0 - self.px(40.0);
        let w = (self.tw(&s, Face::Ui) + self.px(28.0)).min(max);
        let r = Rect::new((self.size.0 - w) / 2, self.px(56.0), w, self.px(34.0));
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), t.colors.accent, t.colors.raised);
        self.centre(cv, &s, r.inset(self.px(8.0)), Face::Ui, t.colors.bright);
    }

    fn login_view(&mut self, cv: &mut Canvas, code: Option<(String, String)>, error: Option<String>, busy: bool) {
        let c = self.theme.colors.clone();
        let (w, h) = self.size;
        let line = self.px(40.0);
        let mut r = Rect::new(0, h / 2 - 3 * line, w, line);
        self.centre(cv, "nyxr", r, Face::Big, c.bright);
        r.y += line + line / 2;
        let bw = self.px(260.0);
        let btn = |r: Rect| Rect::new((w - bw) / 2, r.y, bw, line);
        if let Some((code, url)) = code {
            self.centre(cv, "Approve this device in Fluxer with the code", r, Face::Ui, c.muted);
            r.y += line;
            self.centre(cv, &code, r, Face::Big, c.accent);
            r.y += line + line / 2;
            self.button(cv, btn(r), "Open in browser", Act::Url(url), true);
            r.y += line + self.px(8.0);
            self.button(cv, btn(r), "Copy code", Act::CopyText(code), false);
        } else if busy {
            self.centre(cv, "Getting a sign-in code", r, Face::Ui, c.muted);
        } else {
            let s = error.clone().unwrap_or_else(|| "Sign in through your browser. No password is typed here.".into());
            self.centre(cv, &s, r, Face::Ui, if error.is_some() { c.danger } else { c.muted });
            r.y += line + line / 2;
            self.button(cv, btn(r), "Sign in", Act::Login, true);
        }
    }

    fn main_view(&mut self, cv: &mut Canvas) {
        let (w, h) = self.size;
        let rail = self.px(60.0);
        // Narrow windows give the space to the conversation.
        let side = if w < self.px(640.0) { 0 } else { self.px(232.0).min(w / 3) };
        self.rail_view(cv, Rect::new(0, 0, rail, h));
        if side > 0 {
            self.side_view(cv, Rect::new(rail, 0, side, h));
        } else {
            self.area_side = Rect::default();
        }
        let x = rail + side;
        self.chat_view(cv, Rect::new(x, 0, w - x, h));
    }

    fn badge(&mut self, cv: &mut Canvas, right: i32, cy: i32, n: u32) {
        let c = self.theme.colors.clone();
        let s = if n > 99 { "99+".to_string() } else { n.to_string() };
        let bh = self.px(17.0);
        let bw = (self.tw(&s, Face::Small) + self.px(8.0)).max(bh);
        let r = Rect::new(right - bw, cy - bh / 2, bw, bh);
        cv.rrect(r, self.px(self.theme.shape.radius as f32).min(bh / 2), c.danger);
        self.centre(cv, &s, r, Face::Small, c.on_accent);
    }

    fn rail_view(&mut self, cv: &mut Canvas, area: Rect) {
        self.area_rail = area;
        let t = self.theme.clone();
        let c = &t.colors;
        cv.fill(area, c.rail);
        cv.fill(Rect::new(area.right() - self.px(1.0), 0, self.px(1.0), area.h), c.border);
        let s = self.px(40.0);
        let gap = self.px(8.0);
        let foot = 2 * (self.px(30.0) + self.px(4.0)) + gap;
        let list = Rect::new(area.x, 0, area.w, area.h - foot);
        let total = (self.d.guilds.len() as i32 + 2) * (s + gap) + gap;
        self.rail_scroll = self.rail_scroll.min((total - list.h).max(0) as f32);
        let old = cv.push_clip(list);
        let mut y = gap - self.rail_scroll as i32;
        let mut entries: Vec<(Place, String, Option<String>, Id)> =
            vec![(Place::Favs, "★".into(), None, 0), (Place::Dms, "@".into(), None, 0)];
        for g in &self.d.guilds {
            let url = (!g.icon.is_empty())
                .then(|| format!("{}/icons/{}/{}.webp?size=128&animated=false", self.net.http.media, g.id, g.icon));
            entries.push((Place::Guild(g.id), g.name.clone(), url, g.id));
        }
        // One pass over the channels instead of one per guild.
        let mut pings: HashMap<Id, (u32, bool)> = HashMap::new();
        for ch in self.d.channels.values() {
            let e = pings.entry(ch.guild_id).or_default();
            let muted = self.d.muted(ch.id);
            if !muted {
                e.0 += self.d.mentions(ch.id);
                e.1 |= self.d.unread(ch.id);
            }
        }
        for (p, name, url, id) in entries {
            let r = Rect::new(area.x + (area.w - s) / 2, y, s, s);
            y += s + gap;
            if r.intersect(&list).empty() {
                continue;
            }
            let on = self.place == p;
            let rad = self.px((t.shape.radius * 3 / 2) as f32);
            if id == 0 {
                let bg = if on {
                    c.selected
                } else if self.hot(&r) {
                    c.hover
                } else {
                    c.raised
                };
                cv.rrect(r, rad, bg);
                self.centre(cv, &name, r, Face::Name, if on { c.selected_text } else { c.accent });
            } else {
                self.icon(cv, r, url, &name, id, rad);
            }
            let (n, unread) = match p {
                Place::Favs => (0, false),
                Place::Dms => pings.get(&0).copied().unwrap_or_default(),
                Place::Guild(g) => pings.get(&g).copied().unwrap_or_default(),
            };
            let bar = self.px(3.0);
            if on || unread || self.hot(&r) {
                let bh = if on { s } else { s / 3 };
                cv.fill(Rect::new(area.x, r.y + (s - bh) / 2, bar, bh), if on { c.accent } else { c.text });
            }
            if n > 0 {
                self.badge(cv, r.right() + self.px(5.0), r.bottom() - self.px(5.0), n);
            }
            let hit = r.intersect(&list);
            let alt = if let Place::Guild(g) = p { Some(Act::GuildMenu(g)) } else { None };
            self.hits.push(Hit { r: hit, act: Act::View(p), alt });
        }
        cv.clip = old;
        let b = self.px(30.0);
        let mut r = Rect::new(area.x + self.px(6.0), area.bottom() - foot + gap / 2, area.w - self.px(13.0), b);
        self.button(cv, r, "find", Act::Switcher, false);
        r.y += b + self.px(4.0);
        self.button(cv, r, "look", Act::Themes, false);
    }

    fn side_view(&mut self, cv: &mut Canvas, area: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        let place = self.place;
        cv.fill(area, c.sidebar);
        let line = self.px(1.0);
        cv.fill(Rect::new(area.right() - line, 0, line, area.h), c.border);
        let hh = self.px(48.0);
        let title = match place {
            Place::Favs => "Favourites".into(),
            Place::Dms => "Direct messages".into(),
            Place::Guild(g) => self.d.guild(g).map(|g| g.name.clone()).unwrap_or_default(),
        };
        self.txt(cv, &title, area.x + self.px(14.0), hh / 2, area.w - self.px(28.0), Face::Name, c.bright);
        self.rule(cv, area.x, hh, area.w - line);

        let rows: Vec<Id> = match place {
            Place::Favs => {
                let ch = &self.d.channels;
                self.d.prefs.channels.iter().map(|f| f.channel).filter(|c| ch.contains_key(c)).collect()
            }
            Place::Dms => {
                let mut v: Vec<&Channel> = self.d.channels.values().filter(|c| c.is_dm()).collect();
                v.sort_by_key(|c| std::cmp::Reverse((c.last_message_id.max(1), c.id)));
                v.iter().map(|c| c.id).collect()
            }
            Place::Guild(g) => guild_rows(&self.d, g, &self.cfg.collapsed),
        };
        let foot = self.px(44.0);
        let list = Rect::new(area.x, hh + line, area.w - line, area.h - hh - line - foot);
        self.area_side = list;
        let rh =
            if place == Place::Guild(0) || !matches!(place, Place::Guild(_)) { self.px(38.0) } else { self.px(28.0) };
        let total = rows.len() as i32 * rh + self.px(16.0);
        self.side_scroll = self.side_scroll.min((total - list.h).max(0) as f32);
        let old = cv.push_clip(list);
        let mut y = list.y + self.px(6.0) - self.side_scroll as i32;
        if rows.is_empty() {
            let s = if place == Place::Favs { "Right-click a channel to add it here." } else { "Nothing here yet." };
            self.txt(cv, s, area.x + self.px(14.0), y + rh / 2, area.w - self.px(24.0), Face::Small, c.muted);
        }
        for id in rows {
            let r = Rect::new(area.x + self.px(6.0), y, area.w - self.px(13.0), rh - self.px(1.0));
            y += rh;
            if r.intersect(&list).empty() {
                continue;
            }
            let Some(ch) = self.d.channels.get(&id).cloned() else { continue };
            let cy = r.y + r.h / 2;
            let hit = r.intersect(&list);
            if ch.kind == 4 {
                let n = if t.shape.lowercase_categories { ch.name.to_lowercase() } else { ch.name.clone() };
                let open = !self.cfg.collapsed.contains(&id);
                let col = if self.hot(&r) { c.text } else { c.muted };
                self.txt(cv, if open { "-" } else { "+" }, r.x + self.px(4.0), cy, r.w, Face::Name, col);
                self.txt(cv, &n, r.x + self.px(18.0), cy, r.w - self.px(24.0), Face::Name, col);
                self.on(hit, Act::Collapse(id));
                continue;
            }
            let on = id == self.chan;
            let muted = self.d.muted(id);
            let unread = self.d.unread(id) && !muted && !on;
            let rad = self.px(t.shape.radius as f32);
            if on {
                cv.rrect(r, rad, c.selected);
            } else if self.hot(&r) {
                cv.rrect(r, rad, c.hover);
            }
            let col = if on {
                c.selected_text
            } else if unread {
                c.bright
            } else if muted {
                c.faint
            } else {
                c.muted
            };
            if unread {
                let b = self.px(6.0);
                cv.rrect(Rect::new(area.x, cy - b / 2, b / 2, b), 0, c.text);
            }
            let n = self.d.mentions(id);
            let mut x = r.x + self.px(8.0);
            let mut right = r.right() - self.px(6.0);
            if n > 0 && !on {
                self.badge(cv, right, cy, n);
                right -= self.px(34.0);
            }
            let mut name = self.d.chan_name(id);
            if ch.is_dm() {
                let s = self.px(26.0);
                let av = Rect::new(x, cy - s / 2, s, s);
                match ch.recipients.first() {
                    Some(u) if ch.kind == 1 => self.avatar(cv, av, &u.clone(), 0),
                    _ => {
                        let rad = s * t.shape.avatar_radius / 100;
                        self.icon(cv, av, None, &name, id, rad)
                    }
                }
                x += s + self.px(8.0);
            } else {
                let mark = match ch.kind {
                    2 => "~",
                    5 => "!",
                    998 => ">",
                    _ => "#",
                };
                x += self.txt(cv, mark, x, cy, r.w, Face::Name, if on { col } else { c.faint }) + self.px(5.0);
            }
            if place == Place::Favs {
                if let Some(f) = self.d.prefs.channels.iter().find(|f| f.channel == id && !f.nickname.is_empty()) {
                    name = f.nickname.clone();
                }
                if let Some(g) = self.d.guild(ch.guild_id).map(|g| g.name.clone()) {
                    let gy = cy + self.px(9.0);
                    self.txt(cv, &g, x, gy, right - x, Face::Small, if on { col } else { c.faint });
                    self.txt(cv, &name, x, cy - self.px(7.0), right - x, Face::Name, col);
                    self.hits.push(Hit { r: hit, act: Act::Open(id), alt: Some(Act::ChanMenu(id)) });
                    continue;
                }
            }
            let bot = ch.kind == 1 && ch.recipients.first().is_some_and(|u| u.bot);
            let room = if bot { right - x - self.px(38.0) } else { right - x };
            let nw = self.txt(cv, &name, x, cy, room, Face::Name, col);
            if bot {
                let mut v = Vec::new();
                self.tag(&mut v, "BOT", x + nw + self.px(6.0), cy);
                self.parts_view(cv, &v, (0, 0), list, 0, 0);
            }
            let act = if ch.kind == 998 { Act::Block } else { Act::Open(id) };
            self.hits.push(Hit { r: hit, act, alt: Some(Act::ChanMenu(id)) });
        }
        cv.clip = old;
        // Who is signed in.
        let me = self.d.me.clone();
        let y = area.h - foot;
        cv.fill(Rect::new(area.x, y, area.w - line, line), c.border);
        let s = self.px(28.0);
        let cy = y + foot / 2;
        self.avatar(cv, Rect::new(area.x + self.px(12.0), cy - s / 2, s, s), &me, 0);
        self.on(Rect::new(area.x, y, area.w - line, foot), Act::Profile(me.id));
        self.txt(cv, me.display(), area.x + self.px(48.0), cy, area.w - self.px(60.0), Face::Name, c.text);
    }

    fn chat_view(&mut self, cv: &mut Canvas, area: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        self.area_msgs = Rect::default();
        self.area_ed = Rect::default();
        if self.chan == 0 {
            self.centre(cv, "Pick a channel, or press Ctrl+K to find one.", area, Face::Ui, c.muted);
            return;
        }
        let hh = self.px(48.0);
        let ch = self.d.channels.get(&self.chan).cloned().unwrap_or_default();
        let mark = if ch.is_dm() { "@" } else { "#" };
        let name = format!("{mark}{}", self.d.chan_name(ch.id));
        let x = area.x + self.px(16.0);
        let end = area.right() - self.px(16.0);
        let nw = self.txt(cv, &name, x, hh / 2, end - x, Face::Name, c.bright);
        let topic = text::plain(&ch.topic, &|s| self.d.mention(s, ch.guild_id).0);
        let mut right = end;
        if let Some(why) = self.offline.clone() {
            let s = format!("offline: {why}");
            let w = self.tw(&s, Face::Small).min(area.w / 2);
            self.txt(cv, &s, end - w, hh / 2, w, Face::Small, c.danger);
            right -= w + self.px(12.0);
        }
        let tx = x + nw + self.px(16.0);
        if !topic.is_empty() && right - tx > self.px(40.0) {
            self.txt(cv, &topic, tx, hh / 2, right - tx, Face::Small, c.muted);
        }
        self.rule(cv, area.x, hh, area.w);
        self.hits.push(Hit { r: Rect::new(area.x, 0, area.w, hh), act: Act::Row, alt: Some(Act::ChanMenu(ch.id)) });

        let top = self.composer(cv, area);
        let list = Rect::new(area.x, hh + self.px(1.0), area.w, top - hh - self.px(1.0));
        self.messages_view(cv, list);
        self.complete_view(cv, area, top);
    }

    /// Draws the composer at the bottom and returns where it starts.
    fn composer(&mut self, cv: &mut Canvas, area: Rect) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let pad = self.px(14.0);
        let foot = self.px(22.0);
        let btn = self.px(34.0);
        let inner = self.px(8.0);
        let ew = area.w - 2 * pad - 2 * inner - btn - 3 * self.px(46.0);
        let changed = self.ed.with_buffer(|b| b.size().0 != Some(ew.max(40) as f32));
        if changed {
            self.ed.with_buffer_mut(|b| b.set_size(Some(ew.max(40) as f32), None));
            self.ed.shape_as_needed(&mut self.fonts.fs, false);
        }
        let (lines, lh) =
            self.ed.with_buffer(|b| (b.layout_runs().count().max(1) as i32, b.metrics().line_height as i32));
        let shown = lines.min(9);
        let box_h = (shown * lh + 2 * inner).max(btn);
        let ctx_h = self.px(26.0);
        let has_ctx = self.reply.is_some() || self.editing.is_some();
        let extra = if has_ctx { ctx_h } else { 0 } + if self.files.is_empty() { 0 } else { ctx_h };
        let outer = Rect::new(area.x + pad, area.bottom() - foot - box_h - extra, area.w - 2 * pad, box_h + extra);
        let rad = self.px(t.shape.radius as f32);
        cv.boxed(outer, rad, self.px(t.shape.border as f32), c.border, c.input);
        let mut y = outer.y;
        let tx = outer.x + inner + self.px(4.0);
        if has_ctx {
            let s = match (self.reply, self.editing) {
                (Some(id), _) => {
                    let guild = self.guild_of(self.chan);
                    let who = self.log().msgs.iter().find(|m| m.id == id).map(|m| m.author.id);
                    format!("Replying to {}", who.map_or("a message".into(), |u| self.d.user_name(u, guild)))
                }
                _ => "Editing your message".into(),
            };
            self.txt(cv, &s, tx, y + ctx_h / 2, outer.w - self.px(60.0), Face::Small, c.accent);
            let r = Rect::new(outer.right() - self.px(30.0), y + self.px(3.0), self.px(24.0), ctx_h - self.px(4.0));
            self.button(cv, r, "x", Act::CancelCtx, false);
            y += ctx_h;
        }
        if !self.files.is_empty() {
            let names: Vec<(usize, String)> = self
                .files
                .iter()
                .enumerate()
                .map(|(i, f)| (i, format!("{} ({}) x", f.0, bytes(f.1.len() as u64))))
                .collect();
            let mut x = tx;
            for (i, n) in names {
                let w = (self.tw(&n, Face::Small) + self.px(12.0)).min(self.px(220.0));
                if x + w > outer.right() {
                    break;
                }
                let r = Rect::new(x, y + self.px(3.0), w, ctx_h - self.px(6.0));
                cv.rrect(r, rad.min(r.h / 2), if self.hot(&r) { c.hover } else { c.raised });
                self.txt(cv, &n, x + self.px(6.0), r.y + r.h / 2, w - self.px(12.0), Face::Small, c.text);
                self.on(r, Act::Unattach(i));
                x += w + self.px(6.0);
            }
            y += ctx_h;
        }
        let by = outer.bottom() - btn;
        let small = self.px(3.0);
        self.button(
            cv,
            Rect::new(outer.x + small, by + small, btn - 2 * small, btn - 2 * small),
            "+",
            Act::Attach,
            false,
        );
        let mut bx = outer.right() - small;
        for (s, tab) in [(":)", Tab::Emoji), ("GIF", Tab::Gifs), ("★", Tab::Favs)] {
            let w = self.px(44.0);
            bx -= w;
            let r = Rect::new(bx, by + small, w - small, btn - 2 * small);
            self.button(cv, r, s, Act::Picker(tab, None), false);
        }

        let ex = outer.x + btn + inner;
        let vis = Rect::new(ex, y + (box_h - shown * lh) / 2, ew, shown * lh);
        let (_, cur_y) = self.ed.cursor_position().unwrap_or((0, 0));
        // Keep the cursor's line in view once the text is taller than the box.
        let off = (cur_y + lh - shown * lh).max(0);
        self.area_ed = Rect::new(vis.x, vis.y - off, vis.w, lines * lh);
        let old = cv.push_clip(vis);
        if self.ed_text.is_empty() {
            let s = format!("Message {}", self.d.chan_name(self.chan));
            self.txt(cv, &s, ex, vis.y + lh / 2, ew, Face::Ui, c.faint);
        }
        if let Some((a, b)) = self.ed.selection_bounds() {
            let mut boxes = Vec::new();
            self.ed.with_buffer(|buf| {
                for run in buf.layout_runs() {
                    for (x, w) in run.highlight(a, b) {
                        boxes.push(Rect::new(ex + x as i32, vis.y - off + run.line_top as i32, w.ceil() as i32, lh));
                    }
                }
            });
            for r in boxes {
                cv.fill(r, with_alpha(c.accent, 90));
            }
        }
        let fonts = &mut self.fonts;
        self.ed.with_buffer(|b| fonts.draw(cv, b, ex, vis.y - off, c.bright, &|_| true));
        if self.focused && self.popup.is_none() {
            let (cx, cy) = self.ed.cursor_position().unwrap_or((0, 0));
            cv.fill(Rect::new(ex + cx, vis.y - off + cy, self.px(2.0), lh), c.accent);
        }
        cv.clip = old;
        self.on(vis, Act::Editor(0, 0));

        let guild = self.guild_of(self.chan);
        let who: Vec<String> =
            self.typing.iter().filter(|t| t.0 == self.chan).map(|t| self.d.user_name(t.1, guild)).collect();
        let s = match who.len() {
            0 => String::new(),
            1 => format!("{} is typing", who[0]),
            2 | 3 => format!("{} are typing", who.join(", ")),
            _ => "Several people are typing".into(),
        };
        if !s.is_empty() {
            self.txt(cv, &s, outer.x + self.px(4.0), area.bottom() - foot / 2, outer.w, Face::Small, c.muted);
        }
        outer.y - self.px(8.0)
    }

    fn complete_view(&mut self, cv: &mut Canvas, area: Rect, bottom: i32) {
        let Some(comp) = &self.comp else { return };
        let items: Vec<_> = comp.items.iter().map(|i| (i.0.clone(), i.2.clone())).collect();
        let sel = comp.sel;
        let t = self.theme.clone();
        let c = &t.colors;
        let rh = self.px(28.0);
        let h = items.len() as i32 * rh + self.px(8.0);
        let w = self.px(320.0).min(area.w - self.px(28.0));
        let r = Rect::new(area.x + self.px(14.0), bottom - h, w, h);
        self.panel(cv, r);
        for (i, (s, e)) in items.into_iter().enumerate() {
            let row = Rect::new(r.x + self.px(4.0), r.y + self.px(4.0) + i as i32 * rh, r.w - self.px(8.0), rh);
            let on = i == sel;
            if on || self.hot(&row) {
                cv.rrect(row, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
            }
            let mut x = row.x + self.px(8.0);
            if let Some(e) = e.filter(|e| !e.name.is_empty()) {
                let s = self.px(20.0);
                let req = self.emoji_req(&e, s);
                self.pic(cv, Rect::new(x, row.y + (rh - s) / 2, s, s), &req, 0);
                x += s + self.px(8.0);
            }
            let col = if on { c.selected_text } else { c.text };
            self.txt(cv, &s, x, row.y + rh / 2, row.right() - x, Face::Ui, col);
            self.on(row, Act::Complete(i));
        }
    }

    /// A floating surface that keeps clicks from reaching what is below.
    fn panel(&mut self, cv: &mut Canvas, r: Rect) {
        let t = self.theme.clone();
        let rad = self.px(t.shape.radius as f32);
        let one = self.px(1.0);
        if t.shape.rule == Rule::Double {
            cv.boxed(r, rad, one, t.colors.faint, t.colors.bg);
            cv.boxed(r.inset(2 * one), rad, one, t.colors.faint, t.colors.bg);
        } else {
            cv.boxed(r, rad, one, t.colors.border, t.colors.raised);
        }
        self.on(r, Act::Block);
    }

    // ---- messages ----

    fn flags(log: &Log, i: usize) -> u8 {
        let m = &log.msgs[i];
        let Some(p) = i.checked_sub(1).map(|i| &log.msgs[i]) else { return HEAD | DAY };
        let mut f = 0;
        let (a, b) = (unix_secs(p.id), unix_secs(m.id));
        if crate::local(a).0 != crate::local(b).0 {
            f |= DAY | HEAD;
        }
        if log.mark != 0 && p.id <= log.mark && m.id > log.mark {
            f |= NEW | HEAD;
        }
        let plain = |k: u8| matches!(k, 0 | 19);
        if m.author.id != p.author.id
            || m.author.username != p.author.username
            || b - a > 420
            || m.kind == 19
            || !plain(m.kind)
            || !plain(p.kind)
        {
            f |= HEAD;
        }
        f
    }

    fn height(&mut self, log: &Log, i: usize, width: i32) -> i32 {
        let m = &log.msgs[i];
        let f = Self::flags(log, i);
        if let Some((g, h)) = self.lay.heights.get(&m.id) {
            if *g == f {
                return *h;
            }
        }
        self.layout(log, i, width);
        self.lay.heights[&m.id].1
    }

    fn layout(&mut self, log: &Log, i: usize, width: i32) {
        let m = &log.msgs[i];
        let f = Self::flags(log, i);
        let frame = self.imgs.frame;
        if let Some(l) = self.lay.lays.get_mut(&m.id) {
            if l.0 == f {
                l.2 = frame;
                return;
            }
        }
        let l = self.lay_message(m, f, width);
        self.lay.heights.insert(m.id, (f, l.h));
        self.lay.lays.insert(m.id, (f, l, frame));
    }

    fn messages_view(&mut self, cv: &mut Canvas, area: Rect) {
        self.area_msgs = area;
        let t = self.theme.clone();
        let c = &t.colors;
        let chan = self.chan;
        let mut log = self.logs.remove(&chan).unwrap_or_default();
        if self.lay.width != area.w {
            self.lay.clear();
            self.lay.width = area.w;
        }
        let pad = self.px(8.0);
        let old = cv.push_clip(area);
        for id in std::mem::take(&mut log.grew) {
            if let Some(i) = log.msgs.iter().position(|m| m.id == id) {
                log.scroll += self.height(&log, i, area.w) as f32;
            }
        }
        if let Some(j) = self.lay.jump.take() {
            if let Some(i) = log.msgs.iter().position(|m| m.id == j) {
                let below: i32 = (i..log.msgs.len()).map(|k| self.height(&log, k, area.w)).sum();
                log.scroll = (below - area.h / 2).max(0) as f32;
            }
        }
        // Messages being sent sit under the newest one.
        let mut foot = 0;
        let mine: Vec<String> = self.pending.iter().filter(|p| p.channel == chan).map(|p| p.text.clone()).collect();
        if !mine.is_empty() {
            foot = mine.len() as i32 * self.px(22.0) + self.px(6.0);
        }
        // Walk up from the newest message. When the top of what is loaded
        // turns out to be on screen, the scroll position was too large.
        for _ in 0..2 {
            let mut y = area.bottom() - pad - foot + log.scroll as i32;
            for i in (0..log.msgs.len()).rev() {
                y -= self.height(&log, i, area.w);
                if y < area.y - area.h {
                    break;
                }
                if i == 0 && y > area.y + pad && log.scroll > 0.0 {
                    log.scroll = (log.scroll - (y - area.y - pad) as f32).max(0.0);
                }
            }
        }
        let mut y = area.bottom() - pad - foot + log.scroll as i32;
        let mut top_seen = log.msgs.is_empty();
        for i in (0..log.msgs.len()).rev() {
            let h = self.height(&log, i, area.w);
            y -= h;
            if y < area.bottom() && y + h > area.y {
                self.layout(&log, i, area.w);
                self.message_view(cv, &log.msgs[i], Rect::new(area.x, y, area.w, h), &t);
            }
            if y < area.y - self.px(500.0) {
                break;
            }
            top_seen = i == 0;
        }
        let mut fy = area.bottom() - pad - foot + log.scroll as i32 + self.px(6.0);
        for s in mine {
            let s = if s.is_empty() { "Sending".into() } else { s };
            self.txt(cv, &s, area.x + self.px(64.0), fy + self.px(11.0), area.w - self.px(80.0), Face::Ui, c.faint);
            fy += self.px(22.0);
        }
        let need = top_seen && log.more && !log.loading && log.error.is_none();
        let oldest = log.msgs.first().map_or(0, |m| m.id);
        if log.msgs.is_empty() {
            let s = match &log.error {
                Some(e) => format!("Couldn't load messages: {e}"),
                None if log.loading => "Loading".into(),
                None => "No messages yet.".into(),
            };
            self.centre(cv, &s, area, Face::Ui, c.muted);
        }
        if log.scroll > area.h as f32 {
            let w = self.px(150.0);
            let r = Rect::new(area.right() - w - self.px(20.0), area.bottom() - self.px(38.0), w, self.px(30.0));
            cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
            self.button(cv, r, "Jump to latest", Act::Bottom, false);
        }
        cv.clip = old;
        self.logs.insert(chan, log);
        if need && oldest != 0 {
            self.load(oldest);
        }
    }

    fn message_view(&mut self, cv: &mut Canvas, m: &Message, r: Rect, t: &Rc<Theme>) {
        let c = &t.colors;
        let clip = r.intersect(&self.area_msgs);
        // The bar above must not steal hover from the row it belongs to.
        let hot = self.hot(&clip) && self.popup.is_none();
        let me = self.d.me.id;
        let pinged = m.mentions.iter().any(|u| u.id == me) || m.mention_everyone;
        if pinged {
            cv.fill(r, c.mention_bg);
            cv.fill(Rect::new(r.x, r.y, self.px(2.0), r.h), c.mention);
        }
        if hot {
            cv.fill(r, c.hover);
        }
        self.hits.push(Hit { r: clip, act: Act::Row, alt: Some(Act::MsgMenu(m.id)) });
        let Some((f, lay, used)) = self.lay.lays.remove(&m.id) else { return };
        let guild = self.guild_of(m.channel_id);
        let area = self.area_msgs;
        self.parts_view(cv, &lay.parts, (r.x, r.y), area, m.id, guild);
        self.lay.lays.insert(m.id, (f, lay, used));
        if hot {
            let (bw, bh) = (self.px(52.0), self.px(26.0));
            let n = 3;
            let y = (r.y - bh / 2).max(self.area_msgs.y + self.px(2.0));
            let bar = Rect::new(r.right() - self.px(20.0) - n * bw, y, n * bw, bh);
            cv.boxed(bar, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
            let acts = [
                (":)", Act::Picker(Tab::Emoji, Some(m.id))),
                ("reply", Act::Reply(m.id)),
                ("more", Act::MsgMenu(m.id)),
            ];
            for (i, (s, a)) in acts.into_iter().enumerate() {
                self.button(cv, Rect::new(bar.x + i as i32 * bw, bar.y, bw, bh), s, a, false);
            }
        }
    }

    /// Draws laid out parts at an offset. `msg` is 0 outside of messages.
    fn parts_view(&mut self, cv: &mut Canvas, parts: &[Part], at: (i32, i32), area: Rect, msg: Id, guild: Id) {
        let c = self.theme.colors.clone();
        let alt = (msg != 0).then_some(Act::MsgMenu(msg));
        for p in parts {
            let pr = Rect::new(at.0 + p.r.x, at.1 + p.r.y, p.r.w, p.r.h);
            match &p.k {
                Pk::Box(b, bg, rad) => cv.boxed(pr, *rad, self.px(1.0), *b, *bg),
                Pk::Pic(req, rad) => {
                    if !self.pic(cv, pr, req, *rad) {
                        cv.rrect(pr, *rad, c.raised);
                        if pr.w > self.px(80.0) {
                            self.centre(cv, "Preview unavailable", pr, Face::Small, c.muted);
                        }
                    }
                }
                Pk::Avatar(u) => self.avatar(cv, pr, u, guild),
                Pk::Label(s, face, col) => {
                    self.txt(cv, s, pr.x, pr.y + pr.h / 2, pr.w, *face, *col);
                    if matches!(p.act, Some(Act::Profile(_))) && self.hot(&pr.intersect(&area)) {
                        cv.fill(Rect::new(pr.x, pr.bottom() - self.px(2.0), pr.w, self.px(1.0)), *col);
                    }
                }
                Pk::Centre(s, face, col) => self.centre(cv, s, pr, *face, *col),
                Pk::Text(b, col) => self.block_view(cv, b, *col, pr, msg, area),
            }
            if let Some(a) = &p.act {
                self.hits.push(Hit { r: pr.intersect(&area), act: a.clone(), alt: alt.clone() });
            }
        }
    }

    fn block_view(&mut self, cv: &mut Canvas, b: &TextBlock, col: Color, r: Rect, msg: Id, area: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        let shown = self.revealed.contains(&msg);
        let rects = text::span_rects(b, r.x, r.y);
        for (i, sr) in &rects {
            let act = match &b.spans[*i] {
                Span::Link(u) => Some(Act::Url(u.clone())),
                Span::Channel(c) if self.d.channels.contains_key(c) => Some(Act::Open(*c)),
                Span::User(u) => Some(Act::Profile(*u)),
                Span::Spoiler if !shown => Some(Act::Spoiler(msg)),
                _ => None,
            };
            match &b.spans[*i] {
                Span::Code => cv.fill(*sr, c.code_bg),
                Span::User(_) | Span::Role(_) | Span::Everyone | Span::Channel(_) => cv.fill(*sr, c.mention_bg),
                Span::Spoiler => cv.fill(*sr, if shown { c.raised } else { c.faint }),
                Span::Link(_) if self.hot(sr) => {
                    cv.fill(Rect::new(sr.x, sr.bottom() - self.px(3.0), sr.w, self.px(1.0)), c.link)
                }
                _ => {}
            }
            if let Some(a) = act {
                self.hits.push(Hit { r: sr.intersect(&area), act: a, alt: (msg != 0).then_some(Act::MsgMenu(msg)) });
            }
        }
        let hidden = |meta: usize| {
            meta > 0 && matches!(b.spans[meta - 1], Span::Emoji(_))
                || meta > 0 && !shown && b.spans[meta - 1] == Span::Spoiler
        };
        self.fonts.draw(cv, &b.buf, r.x, r.y, col, &|meta| !hidden(meta));
        for (i, sr) in rects {
            if let Span::Emoji(e) = &b.spans[i] {
                let s = (sr.w - self.px(2.0)).min(sr.h).max(8);
                let pr = Rect::new(sr.x + (sr.w - s) / 2, sr.y + (sr.h - s) / 2, s, s);
                let req = self.emoji_req(e, s);
                if !self.pic(cv, pr, &req, 0) {
                    self.txt(cv, "?", pr.x, pr.y + s / 2, s, Face::Ui, c.muted);
                }
            }
        }
    }

    /// One unwrapped piece of text at an exact pixel size.
    fn plain_text(&mut self, s: &str, size: f32, col: Color) -> TextBlock {
        let t = self.theme.clone();
        let look = Look {
            family: &t.fonts.ui,
            code: &t.fonts.code,
            size,
            line: (size * 1.35).round(),
            color: col,
            link: col,
            mention: col,
            code_color: col,
            emoji: size,
            uni: 1.0,
        };
        let runs = [Run { text: s.into(), st: 0, span: None }];
        self.fonts.layout(&runs, &look, 4000, &|_| (String::new(), None))
    }

    fn rich(&mut self, runs: &[Run], size: f32, col: Color, w: i32, guild: Id, big: bool) -> TextBlock {
        let t = self.theme.clone();
        let c = &t.colors;
        let k = self.cfg.size(Sz::Emoji);
        let size = size * self.scale * self.cfg.size(Sz::Text);
        let emoji = if big { 44.0 * self.scale * k } else { (size * 1.45 * k).round() };
        let size = if big { 38.0 * self.scale * k } else { size };
        let look = Look {
            family: &t.fonts.ui,
            code: &t.fonts.code,
            size,
            line: if big { emoji * 1.15 } else { (size * 1.45).round() },
            uni: if big { 1.0 } else { k },
            color: col,
            link: c.link,
            mention: c.mention,
            code_color: c.code_text,
            emoji: emoji + 2.0 * self.scale,
        };
        let d = &self.d;
        self.fonts.layout(runs, &look, w, &|s| d.mention(s, guild))
    }

    /// Lays out marked-up text at (x, y) and returns the y below it.
    #[allow(clippy::too_many_arguments)]
    fn markup(
        &mut self,
        out: &mut Vec<Part>,
        src: &str,
        x: i32,
        mut y: i32,
        w: i32,
        guild: Id,
        tail: Option<&str>,
    ) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let mut blocks = text::parse(src);
        let big = tail.is_none() && text::only_emoji(&blocks);
        if let Some(s) = tail {
            let run = Run { text: format!(" {s}"), st: 0, span: None };
            match blocks.last_mut() {
                Some(b) if b.kind == Kind::Para => b.runs.push(run),
                _ => blocks.push(text::Block { kind: Kind::Small, runs: vec![run] }),
            }
        }
        let gap = self.px(4.0);
        for b in &blocks {
            let base = t.fonts.size;
            let (size, col, dx) = match b.kind {
                Kind::Head(1) => (base * 1.6, c.bright, 0),
                Kind::Head(2) => (base * 1.35, c.bright, 0),
                Kind::Head(_) => (base * 1.15, c.bright, 0),
                Kind::Small => (base * 0.82, c.muted, 0),
                Kind::Quote => (base, c.muted, self.px(12.0)),
                Kind::Code => (base * 0.94, c.code_text, self.px(10.0)),
                Kind::Para => (base, c.text, 0),
            };
            let tb = self.rich(&b.runs, size, col, w - 2 * dx, guild, big);
            let (tw, th) = (tb.w, tb.h);
            match b.kind {
                Kind::Code => {
                    let p = self.px(8.0);
                    let r = Rect::new(x, y + gap / 2, w.min((tw + 2 * dx).max(self.px(120.0))), th + 2 * p);
                    out.push(Part { r, k: Pk::Box(c.border, c.code_bg, self.px(t.shape.radius as f32)), act: None });
                    out.push(Part { r: Rect::new(x + dx, r.y + p, tw, th), k: Pk::Text(tb, col), act: None });
                    y = r.bottom() + gap;
                }
                Kind::Quote => {
                    let bar = Rect::new(x, y, self.px(3.0), th);
                    out.push(Part { r: bar, k: Pk::Box(c.accent, c.accent, 0), act: None });
                    out.push(Part { r: Rect::new(x + dx, y, tw, th), k: Pk::Text(tb, col), act: None });
                    y += th;
                }
                _ => {
                    out.push(Part { r: Rect::new(x, y, tw, th), k: Pk::Text(tb, col), act: None });
                    y += th;
                }
            }
        }
        y
    }

    #[allow(clippy::too_many_arguments)]
    fn media(
        &mut self,
        out: &mut Vec<Part>,
        m: &Media,
        x: i32,
        y: i32,
        w: i32,
        open: &str,
        gif: bool,
        video: bool,
    ) -> i32 {
        let t = self.theme.clone();
        let (mw, mh) = fit(m.width, m.height, w.min(self.px(420.0)), self.px(300.0), self.scale);
        let anim = !video && (gif || is_anim(m));
        let r = Rect::new(x, y, mw, mh);
        let req = ImgReq { url: sized(&m.proxy_url, mw as u32, anim), w: mw as u32, h: mh as u32, animate: anim };
        let act = if video {
            Act::Play(open.into())
        } else {
            let z = Zoom { proxy: m.proxy_url.clone(), open: open.into(), w: m.width, h: m.height, anim };
            Act::Zoom(Box::new(z))
        };
        out.push(Part { r, k: Pk::Pic(req, self.px(t.shape.radius as f32)), act: Some(act) });
        if video {
            let b = self.px(64.0).min(mw);
            let p = Rect::new(x + (mw - b) / 2, y + (mh - self.px(28.0)) / 2, b, self.px(28.0));
            out.push(Part {
                r: p,
                k: Pk::Box(t.colors.border, t.colors.bg, self.px(t.shape.radius as f32)),
                act: None,
            });
            out.push(Part { r: p, k: Pk::Centre("play".into(), Face::Ui, t.colors.bright), act: None });
        }
        y + mh + self.px(6.0)
    }

    fn embed(&mut self, out: &mut Vec<Part>, e: &Embed, x: i32, y: i32, w: i32, guild: Id) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        // Fluxer could not read a picture that has no size, so there is
        // nothing to show for it.
        let usable = |m: &Option<Media>| m.clone().filter(|m| !m.proxy_url.is_empty() && m.width > 0 && m.height > 0);
        let bare = e.title.is_empty() && e.description.is_empty();
        if e.kind == "gifv" || (e.kind == "image" && bare) {
            // The still or animated thumbnail is far cheaper than its video.
            if let Some(m) = usable(&e.thumbnail).or_else(|| usable(&e.image)) {
                return self.media(out, &m, x, y, w, &e.url, e.kind == "gifv", false);
            }
            if let Some(m) = usable(&e.video) {
                return self.media(out, &m, x, y, w, &m.url, false, true);
            }
        }
        if e.kind == "video" && bare {
            if let Some(m) = usable(&e.video).or_else(|| usable(&e.thumbnail)) {
                return self.media(out, &m, x, y, w, &e.url, false, true);
            }
        }
        let w = w.min(self.px(480.0));
        let slot = out.len();
        let p = self.px(12.0);
        let (ix, mut iw) = (x + p, w - 2 * p);
        let mut iy = y + self.px(10.0);
        let k = self.cfg.size(Sz::Text);
        let lh = self.px(20.0 * k);
        let gap = self.px(6.0);
        let (video, image, thumb) = (usable(&e.video), usable(&e.image), usable(&e.thumbnail));
        // A lone thumbnail sits beside the text, except on articles.
        let small = thumb.clone().filter(|_| {
            video.is_none() && image.is_none() && !matches!(e.kind.as_str(), "article" | "image" | "video")
        });
        let mut low = 0;
        if let Some(m) = &small {
            let s = self.px(80.0);
            let (tw, th) = fit(m.width, m.height, s, s, self.scale);
            let mut v = Vec::new();
            self.media(&mut v, m, ix + iw - tw, iy, tw, if e.url.is_empty() { &m.url } else { &e.url }, false, false);
            for part in &mut v {
                part.r = Rect::new(ix + iw - tw, iy, tw, th);
            }
            out.extend(v);
            low = iy + th;
            iw -= tw + p;
        }
        if let Some(n) = e.provider.as_ref().filter(|n| !n.name.is_empty()) {
            out.push(Part {
                r: Rect::new(ix, iy, iw, lh),
                k: Pk::Label(n.name.clone(), Face::MsgSmall, c.muted),
                act: None,
            });
            iy += lh;
        }
        if let Some(n) = e.author.as_ref().filter(|n| !n.name.is_empty()) {
            let mut nx = ix;
            if !n.proxy_icon_url.is_empty() {
                let req = ImgReq {
                    url: sized(&n.proxy_icon_url, lh as u32, false),
                    w: lh as u32,
                    h: lh as u32,
                    animate: false,
                };
                out.push(Part {
                    r: Rect::new(ix, iy, lh, lh),
                    k: Pk::Pic(req, lh * t.shape.avatar_radius / 100),
                    act: None,
                });
                nx += lh + gap;
            }
            let runs = [Run { text: n.name.clone(), st: text::BOLD, span: None }];
            let tb = self.rich(&runs, t.fonts.size, c.text, iw - (nx - ix), guild, false);
            let (tw, th) = (tb.w, tb.h);
            out.push(Part { r: Rect::new(nx, iy, tw, th), k: Pk::Text(tb, c.text), act: None });
            iy += th.max(lh) + gap;
        }
        if !e.title.is_empty() {
            let link = !e.url.is_empty();
            let runs = [Run { text: e.title.clone(), st: text::BOLD, span: link.then(|| Span::Link(e.url.clone())) }];
            let tb = self.rich(&runs, t.fonts.size * 1.12, c.bright, iw, guild, false);
            let r = Rect::new(ix, iy, tb.w, tb.h);
            iy += tb.h + gap;
            out.push(Part { r, k: Pk::Text(tb, c.bright), act: None });
        }
        if !e.description.is_empty() {
            let mut d = e.description.clone();
            if d.len() > 4500 {
                let cut = (0..=4500).rev().find(|i| d.is_char_boundary(*i)).unwrap_or(0);
                d.truncate(cut);
                d.push('…');
            }
            iy = self.markup(out, &d, ix, iy, iw, guild, None) + gap;
        }
        for f in e.fields.iter().take(25) {
            iy = self.markup(out, &format!("**{}**", f.name), ix, iy, iw, guild, None);
            iy = self.markup(out, &f.value, ix, iy, iw, guild, None) + gap;
        }
        if small.is_none() {
            let is_video = video.is_some() || e.kind == "video";
            if let Some(m) = image.or(thumb) {
                iy = self.media(out, &m, ix, iy, iw, if e.url.is_empty() { &m.url } else { &e.url }, false, is_video);
            }
        }
        let mut foot = e.footer.as_ref().map(|f| f.name.clone()).unwrap_or_default();
        if let Some(s) = iso_secs(&e.timestamp) {
            if !foot.is_empty() {
                foot.push_str(", ");
            }
            foot += &format!("{} at {}", crate::day_name(s), crate::clock(s));
        }
        if !foot.is_empty() {
            out.push(Part { r: Rect::new(ix, iy, iw, lh), k: Pk::Label(foot, Face::MsgSmall, c.muted), act: None });
            iy += lh;
        }
        iy = iy.max(low);
        let h = iy - y + self.px(8.0);
        if h <= self.px(18.0) {
            return y;
        }
        let bar = e.color.map_or(c.accent, |c| 0xff00_0000 | c);
        let rad = self.px(t.shape.radius as f32);
        out.insert(slot, Part { r: Rect::new(x, y, self.px(3.0), h), k: Pk::Box(bar, bar, 0), act: None });
        out.insert(slot, Part { r: Rect::new(x, y, w, h), k: Pk::Box(c.border, c.raised, rad), act: None });
        y + h + self.px(6.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn body(
        &mut self,
        out: &mut Vec<Part>,
        s: &Snapshot,
        x: i32,
        mut y: i32,
        w: i32,
        guild: Id,
        tail: Option<&str>,
    ) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        // A message that is only the link of its own GIF or picture shows
        // just the picture.
        let only = s.embeds.len() == 1
            && matches!(s.embeds[0].kind.as_str(), "gifv" | "image")
            && !s.content.trim().contains(char::is_whitespace)
            && s.content.trim().starts_with("http");
        if !only && (!s.content.is_empty() || tail.is_some()) {
            y = self.markup(out, &s.content, x, y, w, guild, tail) + self.px(2.0);
        }
        for a in &s.attachments {
            let k = &a.media.content_type;
            let (img, vid) = (k.starts_with("image/"), k.starts_with("video/"));
            if a.media.proxy_url.is_empty() {
                let r = Rect::new(x, y, w, self.px(22.0));
                let s = format!("{} is no longer available", a.filename);
                out.push(Part { r, k: Pk::Label(s, Face::Ui, c.muted), act: None });
                y += self.px(26.0);
            } else if ((img && k != "image/svg+xml") || vid) && a.media.width > 0 && a.media.height > 0 {
                y = self.media(out, &a.media, x, y + self.px(2.0), w, &a.media.url, false, vid);
            } else {
                let act = if k.starts_with("audio/") {
                    Act::Play(a.media.url.clone())
                } else {
                    Act::Url(a.media.url.clone())
                };
                let r = Rect::new(x, y + self.px(2.0), w.min(self.px(380.0)), self.px(44.0));
                let rad = self.px(t.shape.radius as f32);
                out.push(Part { r, k: Pk::Box(c.border, c.raised, rad), act: Some(act) });
                let ir = Rect::new(r.x + self.px(12.0), r.y + self.px(3.0), r.w - self.px(24.0), self.px(22.0));
                out.push(Part { r: ir, k: Pk::Label(a.filename.clone(), Face::Ui, c.link), act: None });
                let sr = Rect::new(ir.x, ir.bottom() - self.px(2.0), ir.w, self.px(18.0));
                out.push(Part { r: sr, k: Pk::Label(bytes(a.size), Face::Small, c.muted), act: None });
                y = r.bottom() + self.px(6.0);
            }
        }
        for e in &s.embeds {
            y = self.embed(out, e, x, y + self.px(2.0), w, guild);
        }
        for st in &s.stickers {
            let p = self.px(140.0);
            out.push(Part { r: Rect::new(x, y, p, p), k: Pk::Pic(self.sticker_req(st, p), 0), act: None });
            y += p + self.px(4.0);
        }
        y
    }

    /// A filled tag such as BOT, so automated accounts are easy to tell apart.
    fn tag(&mut self, out: &mut Vec<Part>, s: &str, x: i32, cy: i32) -> Rect {
        let t = self.theme.clone();
        let k = self.cfg.size(Sz::Text);
        let h = self.px(16.0 * k);
        let r = Rect::new(x, cy - h / 2, self.tw(s, Face::Tag) + self.px(10.0 * k), h);
        let a = t.colors.accent;
        out.push(Part { r, k: Pk::Box(a, a, self.px(t.shape.radius as f32).min(h / 3)), act: None });
        out.push(Part { r, k: Pk::Centre(s.into(), Face::Tag, t.colors.on_accent), act: None });
        r
    }

    fn lay_message(&mut self, m: &Message, f: u8, width: i32) -> Lay {
        let t = self.theme.clone();
        let c = &t.colors;
        let guild = self.guild_of(m.channel_id);
        let mut out = Vec::new();
        let x = self.px(64.0);
        let w = (width - x - self.px(20.0)).max(self.px(80.0));
        let mut y = 0;
        if f & (DAY | NEW) != 0 {
            let h = self.px(28.0);
            let (s, col) = match (f & NEW != 0, f & DAY != 0) {
                (true, true) => (format!("new, {}", crate::day_name(unix_secs(m.id))), c.danger),
                (true, false) => ("new".into(), c.danger),
                _ => (crate::day_name(unix_secs(m.id)), c.muted),
            };
            let tw = self.tw(&s, Face::Small) + self.px(20.0);
            let line = if f & NEW != 0 { c.danger } else { c.border };
            let edge = self.px(16.0);
            let side = ((width - 2 * edge - tw) / 2).max(0);
            for lx in [edge, width - edge - side] {
                out.push(Part {
                    r: Rect::new(lx, y + h / 2, side, self.px(1.0)),
                    k: Pk::Box(line, line, 0),
                    act: None,
                });
            }
            out.push(Part { r: Rect::new(edge + side, y, tw, h), k: Pk::Centre(s, Face::Small, col), act: None });
            y += h;
        }
        if f & HEAD != 0 {
            y += self.px(10.0);
        }
        let when = crate::clock(unix_secs(m.id));
        if !matches!(m.kind, 0 | 19) {
            let who = self.d.user_name(m.author.id, guild);
            let s = match m.kind {
                1 => format!("{who} added someone"),
                2 => format!("{who} left or removed someone"),
                3 => format!("{who} started a call"),
                4 => format!("{who} renamed this to {}", m.content),
                5 => format!("{who} changed the icon"),
                6 => format!("{who} pinned a message"),
                7 => format!("{who} joined"),
                12 => format!("{who} followed an announcement channel"),
                18 => format!("{who} started a thread: {}", m.content),
                _ if m.content.is_empty() => format!("{who} did something this version can't show"),
                _ => m.content.clone(),
            };
            let r = Rect::new(x, y, w, self.px(24.0));
            out.push(Part { r, k: Pk::Label(format!("{s}  {when}"), Face::Ui, c.muted), act: None });
            return Lay { h: y + self.px(26.0), parts: out };
        }
        if m.kind == 19 {
            let h = self.px(20.0);
            let (s, act) = match &m.referenced_message {
                Some(r) => {
                    let who = if r.webhook_id != 0 {
                        r.author.display().into()
                    } else {
                        self.d.user_name(r.author.id, guild)
                    };
                    let mut s = text::plain(&r.content, &|s| self.d.mention(s, guild).0);
                    if s.is_empty() {
                        s = "an attachment".into();
                    }
                    (format!("re {who}: {}", s.chars().take(160).collect::<String>()), Some(Act::Jump(r.id)))
                }
                None => ("re a deleted message".into(), None),
            };
            out.push(Part { r: Rect::new(x, y, w, h), k: Pk::Label(s, Face::Small, c.muted), act });
            y += h;
        }
        if f & HEAD != 0 {
            let s = self.px(38.0);
            let ar = Rect::new(self.px(14.0), y + self.px(1.0), s, s);
            let who = (m.webhook_id == 0).then_some(Act::Profile(m.author.id));
            out.push(Part { r: ar, k: Pk::Avatar(Box::new(m.author.clone())), act: who.clone() });
            let (name, col) = if m.webhook_id != 0 {
                (m.author.display().to_string(), None)
            } else {
                (self.d.user_name(m.author.id, guild), self.d.guild(guild).and_then(|g| g.color_of(m.author.id)))
            };
            let h = self.px(22.0 * self.cfg.size(Sz::Text));
            let tag = if m.webhook_id != 0 {
                "WEBHOOK"
            } else if m.author.bot {
                "BOT"
            } else {
                ""
            };
            let mut nx = x;
            for (s, face, col, act) in [
                (t.shape.author_prefix.clone(), Face::MsgName, c.muted, None),
                (name, Face::MsgName, col.unwrap_or(c.bright), who),
                (t.shape.author_suffix.clone(), Face::MsgName, c.muted, None),
                (tag.into(), Face::Tag, c.on_accent, None),
                (when, Face::MsgSmall, c.muted, None),
            ] {
                if s.is_empty() {
                    continue;
                }
                let gap = if matches!(face, Face::MsgSmall | Face::Tag) { self.px(8.0) } else { 0 };
                let room = (x + w - nx - gap).max(0);
                let sw = self.tw(&s, face).min(room);
                if face == Face::Tag {
                    let r = self.tag(&mut out, &s, nx + gap, y + h / 2);
                    nx = r.right();
                    continue;
                }
                out.push(Part { r: Rect::new(nx + gap, y, sw + 1, h), k: Pk::Label(s, face, col), act });
                nx += sw + gap;
            }
            y += h;
        }
        let tail = m.edited_timestamp.is_some().then_some("(edited)");
        let own = Snapshot {
            content: m.content.clone(),
            embeds: m.embeds.clone(),
            attachments: m.attachments.clone(),
            stickers: m.stickers.clone(),
        };
        y = self.body(&mut out, &own, x, y, w, guild, tail);
        for s in &m.message_snapshots {
            let r = Rect::new(x, y, w, self.px(20.0));
            out.push(Part { r, k: Pk::Label("Forwarded".into(), Face::Small, c.muted), act: None });
            let start = r.bottom();
            let dx = self.px(12.0);
            y = self.body(&mut out, s, x + dx, start, w - dx, guild, None);
            out.push(Part {
                r: Rect::new(x, start, self.px(3.0), y - start),
                k: Pk::Box(c.border, c.border, 0),
                act: None,
            });
        }
        if !m.reactions.is_empty() {
            let k = self.cfg.size(Sz::Reactions);
            let (h, gap) = (self.px(26.0 * k), self.px(5.0));
            let es = self.px(18.0 * k);
            let mut rx = x;
            y += self.px(2.0);
            for r in &m.reactions {
                let n = r.count.to_string();
                let count = self.plain_text(&n, self.theme.fonts.size * 0.82 * k * self.scale, c.text);
                let nw = count.w;
                let cw = es + nw + self.px(22.0);
                if rx + cw > x + w && rx > x {
                    rx = x;
                    y += h + gap;
                }
                let (b, bg, fg) = if r.me { (c.accent, c.mention_bg, c.bright) } else { (c.border, c.raised, c.text) };
                let chip = Rect::new(rx, y, cw, h);
                let rad = self.px(t.shape.radius as f32);
                // Drawn opaque first so a translucent fill doesn't show the border.
                out.push(Part { r: chip, k: Pk::Box(b, c.raised, rad), act: Some(Act::React(m.id, r.emoji.clone())) });
                if r.me {
                    out.push(Part { r: chip.inset(self.px(1.0)), k: Pk::Box(bg, bg, 0), act: None });
                }
                let er = Rect::new(rx + self.px(7.0), y + (h - es) / 2, es, es);
                if r.emoji.id != 0 {
                    out.push(Part { r: er, k: Pk::Pic(self.emoji_req(&r.emoji, es), 0), act: None });
                } else {
                    let tb = self.plain_text(&r.emoji.name, es as f32 * 0.8, c.text);
                    let tr = Rect::new(er.x + (es - tb.w) / 2, er.y + (es - tb.h) / 2, tb.w, tb.h);
                    out.push(Part { r: tr, k: Pk::Text(tb, c.text), act: None });
                }
                let nr = Rect::new(er.right() + self.px(6.0), y + (h - count.h) / 2, nw, count.h);
                out.push(Part { r: nr, k: Pk::Text(count, fg), act: None });
                rx += cw + gap;
            }
            y += h + self.px(4.0);
        }
        Lay { h: y.max(self.px(4.0)), parts: out }
    }

    // ---- popups ----

    fn popup_view(&mut self, cv: &mut Canvas) {
        let Some(p) = self.popup.take() else { return };
        // Everything below stops reacting while a popup is open.
        self.hits.clear();
        let (w, h) = self.size;
        self.on(Rect::new(0, 0, w, h), Act::Close);
        match &p {
            Popup::Menu { x, y, items } => self.menu_view(cv, *x, *y, items),
            Popup::Themes => self.themes_view(cv),
            Popup::Switcher { q, sel } => self.switcher_view(cv, q, *sel),
            Popup::Zoom(z) => self.zoom_view(cv, z),
            Popup::Picker { .. } | Popup::Profile { .. } => {}
        }
        let p = match p {
            Popup::Picker { tab, q, react, scroll } => {
                let scroll = self.picker_view(cv, tab, &q, react, scroll);
                Popup::Picker { tab, q, react, scroll }
            }
            Popup::Profile { user, x, y, scroll, data } => {
                let scroll = self.profile_view(cv, user, (x, y), scroll, &data);
                Popup::Profile { user, x, y, scroll, data }
            }
            p => p,
        };
        self.popup = Some(p);
    }

    fn profile_view(
        &mut self,
        cv: &mut Canvas,
        user: Id,
        at: (i32, i32),
        scroll: f32,
        data: &Option<Result<Box<Profile>, String>>,
    ) -> f32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let guild = self.guild_of(self.chan);
        let known = self.d.users.get(&user).cloned().unwrap_or(User { id: user, ..Default::default() });
        let full = data.as_ref().and_then(|d| d.as_ref().ok());
        let empty = ProfileData::default();
        let own = full.and_then(|p| p.guild_member_profile.as_ref()).unwrap_or(&empty);
        let base = full.map_or(&empty, |p| &p.user_profile);
        let pick = |a: &str, b: &str| if a.is_empty() { b.to_string() } else { a.to_string() };

        let w = self.px(330.0).min(self.size.0);
        let p = self.px(16.0);
        let (ix, iw) = (p, w - 2 * p);
        let rad = self.px(t.shape.radius as f32);
        let mut out: Vec<Part> = Vec::new();
        let edge = self.px(3.0);
        let bh = self.px(96.0);
        let accent = own.accent_color.or(base.accent_color).map_or(c.accent, |a| 0xff00_0000 | a);
        let strip = Rect::new(edge, edge, w - 2 * edge, bh);
        out.push(Part { r: strip, k: Pk::Box(accent, accent, rad), act: None });
        let host = self.net.http.media.clone();
        let banner = if !own.banner.is_empty() {
            Some(format!("{host}/guilds/{guild}/users/{user}/banners/{}.webp?size=600&animated=false", own.banner))
        } else {
            (!base.banner.is_empty())
                .then(|| format!("{host}/banners/{user}/{}.webp?size=600&animated=false", base.banner))
        };
        if let Some(url) = banner {
            let req = ImgReq { url, w: strip.w as u32, h: strip.h as u32, animate: false };
            out.push(Part { r: strip, k: Pk::Pic(req, rad), act: None });
        }
        let s = self.px(76.0);
        let ar = Rect::new(ix, bh - s / 2, s, s);
        let ring = self.px(4.0);
        let arad = (s + 2 * ring) * t.shape.avatar_radius / 100;
        let bg = if t.shape.rule == Rule::Double { c.bg } else { c.raised };
        out.push(Part { r: ar.inset(-ring), k: Pk::Box(bg, bg, arad), act: None });
        out.push(Part { r: ar, k: Pk::Avatar(Box::new(known.clone())), act: None });

        let mut y = ar.bottom() + self.px(10.0);
        let line = self.px(20.0);
        let name = self.d.user_name(user, guild);
        let col = self.d.guild(guild).and_then(|g| g.color_of(user)).unwrap_or(c.bright);
        let nw = self.tw(&name, Face::Name).min(iw - self.px(60.0));
        out.push(Part { r: Rect::new(ix, y, nw + 1, line), k: Pk::Label(name, Face::Name, col), act: None });
        if known.bot {
            self.tag(&mut out, "BOT", ix + nw + self.px(8.0), y + line / 2);
        }
        y += line;
        let mut under = known.username.clone();
        let pronouns = pick(&own.pronouns, &base.pronouns);
        if !pronouns.is_empty() {
            under += &format!(", {pronouns}");
        }
        out.push(Part { r: Rect::new(ix, y, iw, line), k: Pk::Label(under, Face::Small, c.muted), act: None });
        y += line;
        let badges: Vec<&str> = full
            .map_or(vec![], |p| p.profile_badges.iter().map(|b| b.label.as_str()).filter(|l| !l.is_empty()).collect());
        if !badges.is_empty() {
            let tb = self.rich(
                &[Run { text: badges.join(", "), st: 0, span: None }],
                t.fonts.size * 0.82,
                c.accent,
                iw,
                guild,
                false,
            );
            let (tw, th) = (tb.w, tb.h);
            out.push(Part { r: Rect::new(ix, y, tw, th), k: Pk::Text(tb, c.accent), act: None });
            y += th;
        }
        y += self.px(8.0);
        let head = |out: &mut Vec<Part>, y: &mut i32, s: &str| {
            out.push(Part { r: Rect::new(ix, *y, iw, line), k: Pk::Label(s.into(), Face::Small, c.muted), act: None });
            *y += line;
        };
        match data {
            None => head(&mut out, &mut y, "Loading"),
            Some(Err(e)) => {
                let e = format!("Couldn't load this profile: {e}");
                head(&mut out, &mut y, &e);
            }
            Some(Ok(pr)) => {
                let bio = pick(&own.bio, &base.bio);
                if !bio.is_empty() {
                    y = self.markup(&mut out, &bio, ix, y, iw, guild, None) + self.px(10.0);
                }
                if let Some(o) = pr.timezone_offset {
                    let there = crate::utc_clock(crate::now() + o as i64 * 60);
                    head(&mut out, &mut y, &format!("Local time {there}"));
                }
                head(&mut out, &mut y, &format!("On Fluxer since {}", crate::date(unix_secs(user))));
                if let Some(j) = pr.guild_member.as_ref().and_then(|m| iso_secs(&m.joined_at)) {
                    head(&mut out, &mut y, &format!("Joined this server {}", crate::date(j)));
                }
                let names = |v: Vec<String>| {
                    let more = v.len().saturating_sub(4);
                    let s = v.into_iter().take(4).collect::<Vec<_>>().join(", ");
                    if more > 0 {
                        format!("{s} and {more} more")
                    } else {
                        s
                    }
                };
                let gs: Vec<String> =
                    pr.mutual_guilds.iter().filter_map(|g| self.d.guild(g.id)).map(|g| g.name.clone()).collect();
                let fs: Vec<String> = pr.mutual_friends.iter().map(|u| u.display().to_string()).collect();
                for (title, v) in [("Servers in common", gs), ("Friends in common", fs)] {
                    if v.is_empty() || user == self.d.me.id {
                        continue;
                    }
                    y += self.px(6.0);
                    head(&mut out, &mut y, title);
                    let runs = [Run { text: names(v), st: 0, span: None }];
                    let tb = self.rich(&runs, t.fonts.size, c.text, iw, guild, false);
                    let (tw, th) = (tb.w, tb.h);
                    out.push(Part { r: Rect::new(ix, y, tw, th), k: Pk::Text(tb, c.text), act: None });
                    y += th;
                }
            }
        }
        // Roles, highest first, each in its own colour.
        let mut roles: Vec<(i32, String, u32)> = Vec::new();
        if let Some(g) = self.d.guild(guild) {
            let ids = g.members.get(&user).map(|m| m.roles.clone()).unwrap_or_default();
            let all = ids.iter().filter_map(|r| g.roles.get(r));
            roles.extend(all.map(|r| (-r.position, r.name.clone(), r.color)));
        }
        roles.sort();
        if !roles.is_empty() {
            y += self.px(6.0);
            head(&mut out, &mut y, "Roles");
            let (h, gap) = (self.px(22.0), self.px(5.0));
            let mut rx = ix;
            for (_, name, color) in roles {
                let col = if color == 0 { c.text } else { 0xff00_0000 | color };
                let rw = (self.tw(&name, Face::Small) + self.px(14.0)).min(iw);
                if rx + rw > ix + iw && rx > ix {
                    rx = ix;
                    y += h + gap;
                }
                let r = Rect::new(rx, y, rw, h);
                out.push(Part { r, k: Pk::Box(c.border, bg, rad.min(h / 2)), act: None });
                out.push(Part { r: r.inset(self.px(2.0)), k: Pk::Centre(name, Face::Small, col), act: None });
                rx += rw + gap;
            }
            y += h + gap;
        }
        y += self.px(8.0);
        let foot = self.px(46.0);
        let h = (y + foot).min(self.size.1 - self.px(16.0));
        let m = self.px(8.0);
        let r = Rect::new((at.0 + m).min(self.size.0 - w - m).max(0), at.1.min(self.size.1 - h - m).max(m), w, h);
        self.panel(cv, r);
        let body = Rect::new(r.x, r.y + edge, r.w, r.h - foot - edge);
        let scroll = scroll.min((y - (h - foot)).max(0) as f32);
        let old = cv.push_clip(body);
        self.parts_view(cv, &out, (r.x, r.y - scroll as i32), body, 0, guild);
        cv.clip = old;
        let mut b = Rect::new(r.x + p, r.bottom() - foot + self.px(6.0), self.px(104.0), self.px(30.0));
        if user != self.d.me.id {
            self.button(cv, b, "Message", Act::Message(user), true);
            b.x += b.w + m;
        }
        self.button(cv, b, "Copy ID", Act::CopyText(user.to_string()), false);
        scroll
    }

    fn menu_view(&mut self, cv: &mut Canvas, x: i32, y: i32, items: &[(String, Act)]) {
        let t = self.theme.clone();
        let c = &t.colors;
        let rh = self.px(30.0);
        let p = self.px(5.0);
        let mut w = self.px(150.0);
        for (s, _) in items {
            w = w.max(self.tw(s, Face::Ui) + self.px(34.0));
        }
        let w = w.min(self.px(360.0));
        let h = items.len() as i32 * rh + 2 * p;
        let r = Rect::new(x.min(self.size.0 - w - p).max(0), y.min(self.size.1 - h - p).max(0), w, h);
        self.panel(cv, r);
        for (i, (s, a)) in items.iter().enumerate() {
            let row = Rect::new(r.x + p, r.y + p + i as i32 * rh, r.w - 2 * p, rh);
            let hot = self.hot(&row);
            if hot {
                cv.rrect(row, self.px(t.shape.radius as f32), c.selected);
            }
            let danger = matches!(a, Act::Delete(_) | Act::AskDelete(_));
            let col = if hot {
                c.selected_text
            } else if danger {
                c.danger
            } else {
                c.text
            };
            self.txt(cv, s, row.x + self.px(10.0), row.y + rh / 2, row.w - self.px(16.0), Face::Ui, col);
            self.on(row, a.clone());
        }
    }

    fn themes_view(&mut self, cv: &mut Canvas) {
        let t = self.theme.clone();
        let c = &t.colors;
        let names = crate::theme::names();
        let rh = self.px(34.0);
        let (w, h) = (self.px(360.0), self.px(118.0) + (names.len() + SIZES.len()) as i32 * rh + self.px(34.0));
        let r = Rect::new((self.size.0 - w) / 2, ((self.size.1 - h) / 2).max(0), w, h);
        self.panel(cv, r);
        let x = r.x + self.px(18.0);
        self.txt(cv, "Theme", x, r.y + self.px(26.0), w, Face::Name, c.bright);
        let mut y = r.y + self.px(46.0);
        for n in names {
            let row = Rect::new(r.x + self.px(8.0), y, w - self.px(16.0), rh);
            let on = n == t.name;
            if on || self.hot(&row) {
                cv.rrect(row, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
            }
            self.txt(cv, &n, x, row.y + rh / 2, w, Face::Ui, if on { c.selected_text } else { c.text });
            // The theme's own colours, so it can be judged before switching.
            if let Ok(th) = crate::theme::load(&n) {
                let s = self.px(14.0);
                let mut sx = row.right() - self.px(10.0) - s;
                for col in [th.colors.mention, th.colors.accent, th.colors.text, th.colors.bg] {
                    cv.boxed(Rect::new(sx, row.y + (rh - s) / 2, s, s), 0, 1, th.colors.border, col);
                    sx -= s;
                }
            }
            self.on(row, Act::Theme(n));
            y += rh;
        }
        let s = format!("Add your own in {}", crate::theme::dir().display());
        self.txt(cv, &s, x, y + self.px(20.0), w - self.px(36.0), Face::Small, c.muted);
        y += self.px(36.0);
        self.txt(cv, "Size", x, y + self.px(12.0), w, Face::Name, c.bright);
        y += self.px(28.0);
        for (what, name) in SIZES {
            let label = match what {
                Sz::Zoom => "Everything",
                Sz::Text => "Message text",
                Sz::Emoji => "Emoji",
                Sz::Reactions => "Reactions",
            };
            debug_assert!(!name.is_empty());
            self.txt(cv, label, x, y + rh / 2, w / 2, Face::Ui, c.text);
            let (bw, pw) = (self.px(32.0), self.px(64.0));
            let mut bx = r.right() - self.px(16.0) - 2 * bw - pw;
            let pct = format!("{}%", self.cfg.sizes[what as usize]);
            for (s, bw, act) in
                [("-", bw, Act::Size(what, -1)), (&pct, pw, Act::Size(what, 0)), ("+", bw, Act::Size(what, 1))]
            {
                self.button(cv, Rect::new(bx, y + self.px(3.0), bw, rh - self.px(6.0)), s, act, false);
                bx += bw;
            }
            y += rh;
        }
        y -= self.px(34.0);
        let b = Rect::new(r.x + self.px(8.0), y + self.px(38.0), self.px(84.0), self.px(26.0));
        self.button(cv, b, "Sign out", Act::Logout, false);
    }

    fn field(&mut self, cv: &mut Canvas, r: Rect, q: &str, hint: &str) {
        let t = self.theme.clone();
        let c = &t.colors;
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.accent, c.input);
        let x = r.x + self.px(10.0);
        let w = self.txt(
            cv,
            if q.is_empty() { hint } else { q },
            x,
            r.y + r.h / 2,
            r.w - self.px(24.0),
            Face::Ui,
            if q.is_empty() { c.faint } else { c.bright },
        );
        let cx = if q.is_empty() { x } else { x + w + 1 };
        cv.fill(Rect::new(cx, r.y + r.h / 4, self.px(2.0), r.h / 2), c.accent);
    }

    fn switcher_view(&mut self, cv: &mut Canvas, q: &str, sel: usize) {
        let t = self.theme.clone();
        let c = &t.colors;
        let items = self.switch_items(q);
        let rh = self.px(32.0);
        let p = self.px(10.0);
        let w = self.px(460.0).min(self.size.0 - 2 * p);
        let h = self.px(38.0) + 3 * p + items.len().max(1) as i32 * rh;
        let r = Rect::new((self.size.0 - w) / 2, self.size.1 / 6, w, h);
        self.panel(cv, r);
        self.field(cv, Rect::new(r.x + p, r.y + p, w - 2 * p, self.px(38.0)), q, "Find a channel or person");
        let mut y = r.y + 2 * p + self.px(38.0);
        if items.is_empty() {
            self.txt(cv, "Nothing matches.", r.x + 2 * p, y + rh / 2, w, Face::Ui, c.muted);
        }
        for (i, id) in items.into_iter().enumerate() {
            let row = Rect::new(r.x + p, y, w - 2 * p, rh);
            let on = i == sel;
            if on || self.hot(&row) {
                cv.rrect(row, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
            }
            let ch = self.d.channels.get(&id).cloned().unwrap_or_default();
            let s = format!("{}{}", if ch.is_dm() { "@" } else { "#" }, self.d.chan_name(id));
            let col = if on { c.selected_text } else { c.text };
            let g = self.d.guild(ch.guild_id).map(|g| g.name.clone()).unwrap_or_default();
            let gw = self.tw(&g, Face::Small).min(w / 3);
            self.txt(cv, &s, row.x + p, row.y + rh / 2, row.w - gw - 3 * p, Face::Name, col);
            self.txt(cv, &g, row.right() - gw - p, row.y + rh / 2, gw, Face::Small, if on { col } else { c.muted });
            self.on(row, Act::Open(id));
            y += rh;
        }
    }

    fn zoom_view(&mut self, cv: &mut Canvas, z: &Zoom) {
        let c = self.theme.colors.clone();
        let (w, h) = self.size;
        cv.fill(Rect::new(0, 0, w, h), with_alpha(c.bg, 235));
        let bar = self.px(52.0);
        let (iw, ih) = fit(z.w, z.h, w - self.px(40.0), h - 2 * bar, self.scale);
        let r = Rect::new((w - iw) / 2, (h - ih) / 2, iw, ih);
        let req = ImgReq { url: sized(&z.proxy, iw as u32, z.anim), w: iw as u32, h: ih as u32, animate: z.anim };
        if !self.pic(cv, r, &req, 0) {
            self.centre(cv, "This picture could not be loaded.", r, Face::Ui, c.muted);
        }
        let b = self.px(180.0);
        let br = Rect::new((w - b) / 2, h - bar + self.px(8.0), b, self.px(34.0));
        self.button(cv, br, "Open original", Act::Url(z.open.clone()), false);
    }

    fn picker_view(&mut self, cv: &mut Canvas, tab: Tab, q: &str, react: Option<Id>, scroll: f32) -> f32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let p = self.px(10.0);
        let w = self.px(468.0).min(self.size.0 - 2 * p);
        let h = self.px(500.0).min(self.size.1 - self.px(90.0));
        let r = Rect::new(self.size.0 - w - self.px(14.0), self.size.1 - h - self.px(66.0), w, h);
        self.panel(cv, r);
        let th = self.px(30.0);
        let mut y = r.y + p;
        if react.is_none() {
            let tabs =
                [("Favourites", Tab::Favs), ("GIFs", Tab::Gifs), ("Emoji", Tab::Emoji), ("Stickers", Tab::Stickers)];
            let tw = (w - 2 * p) / 4;
            for (i, (s, k)) in tabs.into_iter().enumerate() {
                let b = Rect::new(r.x + p + i as i32 * tw, y, tw, th);
                let on = k == tab;
                if on || self.hot(&b) {
                    cv.rrect(b, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
                }
                self.centre(cv, s, b, Face::Ui, if on { c.selected_text } else { c.muted });
                // Picking the open tab again must not close the popup.
                self.on(b, if on { Act::Block } else { Act::Picker(k, None) });
            }
            y += th + self.px(6.0);
        }
        let hint = match tab {
            Tab::Favs => "Search favourites",
            Tab::Gifs => "Search GIFs",
            Tab::Emoji if react.is_some() => "React with",
            Tab::Emoji => "Search emoji",
            Tab::Stickers => "Search stickers",
        };
        self.field(cv, Rect::new(r.x + p, y, w - 2 * p, self.px(34.0)), q, hint);
        y += self.px(42.0);
        let foot = self.px(24.0);
        let grid = Rect::new(r.x + p, y, w - 2 * p, r.bottom() - y - foot - self.px(4.0));
        let old = cv.push_clip(grid);
        let first = self.hits.len();
        let (total, note) = match tab {
            Tab::Favs | Tab::Gifs => self.media_grid(cv, grid, tab, scroll),
            Tab::Emoji => self.emoji_grid(cv, grid, q, scroll),
            Tab::Stickers => self.sticker_grid(cv, grid, q, scroll),
        };
        cv.clip = old;
        for h in &mut self.hits[first..] {
            h.r = h.r.intersect(&grid);
        }
        self.txt(cv, &note, grid.x, r.bottom() - foot / 2 - self.px(3.0), grid.w, Face::Small, c.muted);
        let max = (total - grid.h).max(0) as f32;
        if tab == Tab::Favs && self.fav_next.is_some() && !self.grid_busy && scroll > max - 2.0 * grid.h as f32 {
            // The popup is out of `self` while it is drawn.
            self.popup = Some(Popup::Picker { tab, q: q.into(), react, scroll });
            self.fetch_grid(true);
            self.popup = None;
        }
        scroll.min(max)
    }

    fn media_grid(&mut self, cv: &mut Canvas, grid: Rect, tab: Tab, scroll: f32) -> (i32, String) {
        struct Cell {
            url: String,
            w: u32,
            h: u32,
            anim: bool,
            name: String,
            act: Act,
            alt: Act,
        }
        let c = self.theme.colors.clone();
        let mut cells: Vec<Cell> = Vec::new();
        if tab == Tab::Gifs {
            for g in &self.gifs {
                let Some(f) = gif_preview(&g.media) else { continue };
                let (act, alt) = (Act::Gif(Box::new(g.clone())), Act::FavGif(Box::new(g.clone())));
                cells.push(Cell {
                    url: f.proxy_src.clone(),
                    w: f.width,
                    h: f.height,
                    anim: true,
                    name: g.title.clone(),
                    act,
                    alt,
                });
            }
        } else {
            for f in &self.favs {
                let (act, alt) = (Act::Fav(Box::new(f.clone())), Act::UnFav(f.id));
                let (url, w, h) = match gif_preview(&f.media) {
                    Some(m) => (m.proxy_src.clone(), m.width, m.height),
                    None => (f.proxy_url.clone(), f.width, f.height),
                };
                let anim = f.kind == "gif" || f.is_gifv || f.content_type == "image/gif";
                cells.push(Cell { url, w, h, anim, name: f.name.clone(), act, alt });
            }
        }
        let gap = self.px(6.0);
        let cw = (grid.w - gap) / 2;
        let mut cols = [0i32; 2];
        let mut note = match tab {
            _ if self.grid_busy => "Loading".into(),
            _ if cells.is_empty() => "Nothing found.".into(),
            Tab::Favs => "Click to send, right-click to remove".into(),
            _ => "Click to send, right-click to favourite".to_string(),
        };
        let rad = self.px(self.theme.shape.radius as f32);
        for e in cells {
            let i = usize::from(cols[1] < cols[0]);
            let ch = if e.w == 0 || e.h == 0 {
                self.px(44.0)
            } else {
                (cw as i64 * e.h as i64 / e.w as i64).clamp(self.px(40.0) as i64, self.px(320.0) as i64) as i32
            };
            let r = Rect::new(grid.x + i as i32 * (cw + gap), grid.y + cols[i] - scroll as i32, cw, ch);
            cols[i] += ch + gap;
            if r.intersect(&grid).empty() {
                continue;
            }
            cv.rrect(r, rad, c.raised);
            if e.url.is_empty() || e.w == 0 {
                self.centre(cv, &e.name, r.inset(gap), Face::Small, c.text);
            } else {
                let req = ImgReq { url: sized(&e.url, cw as u32, e.anim), w: cw as u32, h: ch as u32, animate: e.anim };
                if !self.pic(cv, r, &req, rad) {
                    self.centre(cv, &e.name, r.inset(gap), Face::Small, c.muted);
                }
            }
            if self.hot(&r) && self.hot(&grid) {
                let b = self.px(2.0);
                for s in [
                    Rect::new(r.x, r.y, r.w, b),
                    Rect::new(r.x, r.bottom() - b, r.w, b),
                    Rect::new(r.x, r.y, b, r.h),
                    Rect::new(r.right() - b, r.y, b, r.h),
                ] {
                    cv.fill(s, c.accent);
                }
                if !e.name.is_empty() && !self.grid_busy {
                    note = format!("{note}: {}", e.name);
                }
            }
            self.hits.push(Hit { r, act: e.act, alt: Some(e.alt) });
        }
        (cols[0].max(cols[1]), note)
    }

    fn emoji_grid(&mut self, cv: &mut Canvas, grid: Rect, q: &str, scroll: f32) -> (i32, String) {
        let c = self.theme.colors.clone();
        let q = q.trim().trim_matches(':').to_lowercase();
        let here = self.guild_of(self.chan);
        let cell = self.px(42.0);
        let cols = (grid.w / cell).max(1);
        let head = self.px(26.0);
        let mut y = grid.y - scroll as i32;
        let start = y;
        let mut note = String::new();

        // Favourites are stored as unicode:<name> or custom:<guild>:<id>.
        let mut sections: Vec<(String, Vec<Emoji>)> = Vec::new();
        let uni = |e: &'static emojis::Emoji| Emoji { id: 0, name: e.as_str().into(), animated: false };
        let fav: Vec<Emoji> = self
            .d
            .prefs
            .emoji
            .iter()
            .filter_map(|k| {
                if let Some(n) = k.strip_prefix("unicode:") {
                    return emojis::get_by_shortcode(n).or_else(|| emojis::get(n)).map(uni);
                }
                let id: Id = k.rsplit(':').next()?.parse().ok()?;
                self.d.guilds.iter().flat_map(|g| &g.emojis).find(|e| e.id == id).cloned()
            })
            .collect();
        sections.push(("Favourites".into(), fav));
        let mut gs: Vec<&Guild> = self.d.guilds.iter().filter(|g| !g.emojis.is_empty()).collect();
        gs.sort_by_key(|g| g.id != here);
        sections.extend(gs.iter().map(|g| (g.name.clone(), g.emojis.clone())));
        if q.is_empty() {
            for g in emojis::Group::iter() {
                sections.push((format!("{g:?}"), g.emojis().map(uni).collect()));
            }
        } else {
            for s in &mut sections {
                s.1.retain(|e| e.id != 0 && e.name.to_lowercase().contains(&q));
            }
            let hit = emojis::iter().filter(|e| e.name().contains(&q) || e.shortcodes().any(|s| s.contains(&q)));
            sections.push(("Emoji".into(), hit.map(uni).collect()));
        }
        for (title, items) in sections.into_iter().filter(|s| !s.1.is_empty()) {
            if y + head > grid.y && y < grid.bottom() {
                self.txt(cv, &spaced(&title), grid.x, y + head / 2, grid.w, Face::Small, c.muted);
            }
            y += head;
            let rows = (items.len() as i32 + cols - 1) / cols;
            for (i, e) in items.into_iter().enumerate() {
                let (cx, cy) = (i as i32 % cols, i as i32 / cols);
                let r = Rect::new(grid.x + cx * cell, y + cy * cell, cell, cell);
                if r.bottom() < grid.y || r.y > grid.bottom() {
                    continue;
                }
                if self.hot(&r) && self.hot(&grid) {
                    cv.rrect(r, self.px(self.theme.shape.radius as f32), c.hover);
                    note = if e.id != 0 {
                        format!(":{}:", e.name)
                    } else {
                        emojis::get(&e.name)
                            .map_or(String::new(), |e| e.shortcode().map_or(e.name().to_string(), |s| format!(":{s}:")))
                    };
                }
                if e.id != 0 {
                    let req = self.emoji_req(&e, self.px(30.0));
                    self.pic(cv, r.inset(self.px(6.0)), &req, 0);
                } else {
                    self.centre(cv, &e.name, r, Face::Emoji, c.text);
                }
                self.on(r, Act::Emoji(e));
            }
            y += rows * cell;
        }
        if y == start {
            note = "Nothing found.".into();
        }
        (y - start, note)
    }

    fn sticker_grid(&mut self, cv: &mut Canvas, grid: Rect, q: &str, scroll: f32) -> (i32, String) {
        let c = self.theme.colors.clone();
        let q = q.trim().to_lowercase();
        let here = self.guild_of(self.chan);
        let fav = &self.d.prefs.stickers;
        let mut v: Vec<(bool, bool, Emoji)> = Vec::new();
        for g in &self.d.guilds {
            let hit = g.stickers.iter().filter(|s| s.name.to_lowercase().contains(&q));
            v.extend(hit.map(|s| (!fav.contains(&s.id), g.id != here, s.clone())));
        }
        v.sort_by_key(|s| (s.0, s.1));
        let cols = 4;
        let cell = grid.w / cols;
        let mut note = if v.is_empty() { "No stickers.".to_string() } else { "Click to send".into() };
        let n = v.len() as i32;
        for (i, (_, _, s)) in v.into_iter().enumerate() {
            let (cx, cy) = (i as i32 % cols, i as i32 / cols);
            let r = Rect::new(grid.x + cx * cell, grid.y + cy * cell - scroll as i32, cell, cell);
            if r.intersect(&grid).empty() {
                continue;
            }
            if self.hot(&r) && self.hot(&grid) {
                cv.rrect(r, self.px(self.theme.shape.radius as f32), c.hover);
                note = s.name.clone();
            }
            let ir = r.inset(self.px(6.0));
            let req = self.sticker_req(&s, ir.w);
            self.pic(cv, ir, &req, 0);
            self.on(r, Act::Sticker(s.id));
        }
        ((n + cols - 1) / cols * cell, note)
    }
}

/// "SmileysAndEmotion" as words.
fn spaced(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && ch.is_uppercase() && out.ends_with(|c: char| c.is_lowercase()) {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_order() {
        let mut d = Data::default();
        for (id, kind, position, parent_id) in
            [(1, 4, 1, 0), (2, 0, 0, 1), (3, 2, 0, 1), (4, 0, 5, 1), (5, 0, 9, 0), (6, 4, 0, 0), (7, 13, 0, 0)]
        {
            d.channels.insert(id, Channel { id, kind, position, parent_id, guild_id: 9, ..Default::default() });
        }
        assert_eq!(guild_rows(&d, 9, &HashSet::new()), [5, 6, 1, 2, 4, 3]);
        assert_eq!(guild_rows(&d, 9, &HashSet::from([1])), [5, 6, 1]);
    }

    #[test]
    fn pictures_fit_and_never_vanish() {
        assert_eq!(fit(4000, 2000, 400, 300, 1.0), (400, 200));
        assert_eq!(fit(10, 10, 400, 300, 1.0), (24, 24));
        assert_eq!(fit(1, 90000, 400, 300, 1.0).1, 300);
    }
}
