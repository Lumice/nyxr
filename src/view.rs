//! Drawing. The whole window is described from scratch on every frame, but the
//! canvas clip means only the damaged part costs pixels, and message layouts
//! are cached while they are near the screen.

use crate::app::*;
use crate::bars::Pane;
use crate::calls::{Row, Seat};
use crate::canvas::{with_alpha, Canvas, Color, Rect};
use crate::express;
use crate::folders::{Do, Item, What};
use crate::friends::Circle;
use crate::haul::Load;
use crate::icons::{Caption, Sign};
use crate::images::{ImgReq, Pic};
use crate::keep::Keep;
use crate::mark::{Mark, Standing};
use crate::model::*;
use crate::net::At;
use crate::system::{self, Tap};
use crate::text::{self, Kind, Look, Run, Span, TextBlock};
use crate::theme::{Rule, Theme};
use crate::touch::Page;
use cosmic_text::{Cursor, Edit, Editor};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

mod activity;
mod blocks;
mod direct;
pub mod display;
mod edges;
mod embeds;
pub mod fonts;
pub mod found;
mod inbox;
mod long;
pub(crate) mod menu;
mod metrics;
pub(crate) mod phone;
mod profile;
pub mod server;
pub use metrics::Layout;
mod sidebar;
mod topic;

/// A folder's square in the server list, or the mark beside a server in an
/// open one (with key -1).
struct Tile {
    key: i64,
    color: Option<Color>,
    open: bool,
    servers: Vec<Id>,
}

/// One square of the server list: where it goes, its name, picture and ID.
type Entry = (Place, String, Option<String>, Id, Option<Tile>);

const FAV: &str = "Right-click to favourite";
const UNFAV: &str = "Right-click to remove from favourites";

/// How many conversations stand among the servers at most.
const WAITING: usize = 6;

/// Where a column begins, from its edge: titles, pictures, the composer.
pub(crate) const EDGE: f32 = 16.0;
/// Where the text of messages begins.
pub(crate) const TEXT: f32 = 64.0;

const HEAD: u8 = 1;
const DAY: u8 = 2;
const NEW: u8 = 4;
const ADD_REACTION: u8 = 16;

pub(crate) enum Pk {
    Text(TextBlock, Color),
    /// A table cell, and whether another cell precedes it in this row.
    Cell(TextBlock, Color, bool),
    /// Text that is part of a control and can't be selected.
    Mark(TextBlock, Color),
    /// Border colour, fill, corner radius.
    Box(Color, Color, i32),
    Pic(ImgReq, i32),
    Avatar(Box<User>),
    /// Whether someone is here, on their picture, and the colour below it.
    Here(Standing, Color),
    /// A server's picture, its name and ID.
    Icon(Option<String>, String, Id),
    Label(String, Face, Color),
    Clock(String, i64),
    CopyCode,
    AddReaction,
    Centre(String, Face, Color),
    /// One emoji that fills its place.
    Emoji(String),
    /// The star on a picture, which shows while the pointer is there.
    Star(Box<Keep>),
    /// The button that saves a film, beside the star: its address and name.
    Fetch(String, String),
    Audio(Box<crate::audio::Clip>),
    LoadText(Id, String),
    /// Lines of a text file that scroll by themselves: their colour, the file, and whether
    /// there are more of them above or below.
    Pane(TextBlock, Color, Id, bool),
    /// A button without a border until the pointer is there, and what it says of itself.
    Press(Sign, Caption),
    /// The card for an invite code, drawn from what is known by then.
    Invite(String),
    Gift(String),
    /// The line from someone's picture up to what they answer.
    Bend(Color),
    /// Lights up under the pointer, with this corner radius.
    Hover(i32),
    /// A label and whether it is the main action. The part's act is its own.
    Button(String, bool),
    /// A small button with an icon before its words, if it has any.
    Tool(Sign, String),
    /// An icon that does nothing by itself.
    Sign(Sign, Color),
    /// What the stream of this connection shows, and the colour around it.
    Shot(String, Color),
    /// How many reacted, the size of that, and with what. It rolls when it changes.
    Count(TextBlock, Color, f32, Box<Emoji>),
}

pub(crate) struct Part {
    pub r: Rect,
    pub k: Pk,
    pub act: Option<Act>,
}

pub(crate) struct Lay {
    pub h: i32,
    pub parts: Vec<Part>,
}

#[derive(Default)]
pub struct Cache {
    pub(crate) banner: Option<u64>,
    // Partial repaints still need the same click targets.
    rail_edges: edges::Edges,
    side_edges: edges::Edges,
    /// Visible draft lines and the counter below them.
    pub(crate) draft: Rect,
    lays: HashMap<Id, (u8, Lay, u64)>,
    /// The topic above the chat: its text, server and colour.
    topic: Option<((String, Id, Color), TextBlock)>,
    heights: HashMap<Id, (u8, i32)>,
    width: i32,
    pub expanded: HashSet<Id>,
    /// A message to centre, or place at a remembered height.
    pub jump: Option<(Id, Option<i32>)>,
    /// Messages that were found, laid out for a width, and how tall those out of sight are.
    cards: HashMap<(Id, i32, bool), found::Card>,
    tall: HashMap<(Id, i32, bool), i32>,
    /// Long ones that are shown whole.
    whole: HashSet<Id>,
    /// What they answer. Fluxer leaves that out of what was found.
    pub(crate) answers: HashMap<Id, found::Answer>,
    day: i64,
    tz_min: i64,
    /// Local day number cached per 15-minute UTC bucket to avoid repeated localtime_r calls.
    days: HashMap<i64, i64>,
    /// Only messages containing relative times need another layout on a timer.
    changes: HashMap<Id, i64>,
}

impl Cache {
    pub fn clear(&mut self) {
        self.topic = None;
        self.lays.clear();
        self.changes.clear();
        self.heights.clear();
        self.cards.clear();
        self.tall.clear();
        self.days.clear();
    }

    fn local_day(&mut self, secs: i64) -> i64 {
        // Every timezone offset and DST shift falls on a 15-minute boundary.
        let bucket = secs.div_euclid(900);
        if let Some(&day) = self.days.get(&bucket) {
            return day;
        }
        if self.days.len() >= 512 {
            self.days.clear();
        }
        let day = crate::local(secs).0;
        self.days.insert(bucket, day);
        day
    }
    /// Other messages are looked for, or none.
    pub fn forget_found(&mut self) {
        self.cards.clear();
        self.tall.clear();
        self.whole.clear();
        self.answers.clear();
    }
    /// What one of them answers is known now. They stay as tall as they were.
    pub(crate) fn answered(&mut self) {
        self.cards.clear();
    }
    /// The messages that were found may be others now, or say something else.
    pub fn found_changed(&mut self) {
        self.cards.clear();
        self.tall.clear();
    }
    /// "today" is part of what is laid out. Says whether it is another day or timezone offset.
    pub fn turn(&mut self, day: i64, tz_min: i64) -> bool {
        let new_day = std::mem::replace(&mut self.day, day) != day;
        let new_tz = std::mem::replace(&mut self.tz_min, tz_min) != tz_min;
        if new_day || new_tz {
            self.clear();
        }
        new_day || new_tz
    }
    pub fn forget(&mut self, id: Id) {
        self.lays.remove(&id);
        self.changes.remove(&id);
        self.heights.remove(&id);
        self.forget_card(id);
    }

    /// The same, only for where it is listed as something that was found.
    pub(crate) fn forget_card(&mut self, id: Id) {
        self.cards.retain(|k, _| k.0 != id);
        self.tall.retain(|k, _| k.0 != id);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    Ui,
    /// Keep the port or selection at the end of long device names.
    Device,
    Small,
    Regular,
    Name,
    Big,
    Emoji,
    /// A tag beside a name.
    Tag,
    /// What is written, and names, times and tags in messages: all of these follow the text size.
    Msg,
    MsgName,
    MsgSmall,
    MsgTag,
}

impl Face {
    fn get(self, t: &Theme, scale: f32, text: f32) -> (&str, f32, bool) {
        let follows = matches!(self, Face::Msg | Face::MsgName | Face::MsgSmall | Face::MsgTag);
        let scale = if follows { scale * text } else { scale };
        let (f, s, b) = match self {
            Face::Ui | Face::Device | Face::Msg => (&t.fonts.ui, t.fonts.size, false),
            Face::Tag | Face::MsgTag => (&t.fonts.ui, (t.fonts.size * 0.72).round(), true),
            Face::Small | Face::MsgSmall => (&t.fonts.ui, (t.fonts.size * 0.82).round(), false),
            Face::Regular => (&t.fonts.names, t.fonts.name_size, false),
            Face::Name | Face::MsgName => (&t.fonts.names, t.fonts.name_size, t.shape.bold_names),
            Face::Big => (&t.fonts.names, t.fonts.name_size * 2.0, t.shape.bold_names),
            Face::Emoji => return (text::EMOJI_FONT, 24.0 * scale, false),
        };
        (f, s * scale, b)
    }
}

/// What a reply shows of a message that is only pictures, files or the like.
const NO_WORDS: &str = "Message contains attached media";
const GONE: &str = "Original message was deleted";

/// The room between two blocks of a message, in heights of its letters, as Fluxer has it.
/// Where both ask for some, the larger counts.
fn room_between(before: Option<Kind>, kind: Kind) -> f32 {
    let quote = |k| matches!(k, Kind::Quote | Kind::Alert(_));
    let Some(before) = before else {
        return if matches!(kind, Kind::Head(_)) { 0.25 } else { 0.0 };
    };
    let above = match before {
        Kind::Head(_) => 0.75,
        Kind::Code if matches!(kind, Kind::Head(_) | Kind::Item(_)) || quote(kind) => 0.25,
        Kind::Code => 0.75,
        Kind::Table(_) if matches!(kind, Kind::Table(false)) => 0.0,
        Kind::Quote | Kind::Alert(_) | Kind::Table(_) => 0.25,
        _ => 0.0,
    };
    let below = match kind {
        Kind::Head(_) if matches!(before, Kind::Code | Kind::Table(_)) => 0.25,
        Kind::Head(_) => 1.25,
        Kind::Table(false) if matches!(before, Kind::Table(_)) => 0.0,
        Kind::Item(_) | Kind::Quote | Kind::Alert(_) | Kind::Table(_) | Kind::Code => 0.25,
        _ => 0.0,
    };
    f32::max(above, below)
}

/// A guild's channels in sidebar order: loose ones, then each category. Every
/// channel is followed by the threads in it that matter here.
pub fn guild_rows(d: &Data, g: Id, collapsed: &HashSet<Id>, open: Id) -> Vec<Id> {
    let shown = |c: &&Channel| c.guild_id == g && (matches!(c.kind, 0 | 2 | 4 | 5 | 13 | 998) || c.is_forum());
    let mut all: Vec<&Channel> = d.channels.values().filter(shown).collect();
    all.sort_by_key(|c| (c.is_voice(), c.position, c.id));
    let mut children: HashMap<Id, Vec<Id>> = HashMap::new();
    for c in all.iter().filter(|c| c.kind == 4) {
        children.insert(c.id, Vec::new());
    }
    let mut out: Vec<Id> = Vec::with_capacity(all.len());
    for c in all.iter().filter(|c| c.kind != 4) {
        if let Some(list) = children.get_mut(&c.parent_id) {
            list.push(c.id);
        } else {
            out.push(c.id);
        }
    }
    for cat in all.iter().filter(|c| c.kind == 4) {
        out.push(cat.id);
        // What is new stays in sight when the rest is folded away.
        let quiet = d.hushed(cat.id);
        let folded = collapsed.contains(&cat.id);
        if let Some(list) = children.get(&cat.id) {
            for &id in list {
                if !folded || id == open || d.badge_mentions(id) > 0 || !quiet && d.lit(id) {
                    out.push(id);
                }
            }
        }
    }
    let threads = d.followed(g, open);
    if threads.is_empty() {
        return out;
    }
    let under = |id: Id| threads.iter().filter(move |t| t.parent_id == id).map(|t| t.id);
    out.into_iter().flat_map(|id| std::iter::once(id).chain(under(id))).collect()
}

/// Asks the media proxy for a picture at the size it is drawn.
pub fn sized(url: &str, w: u32, anim: bool) -> String {
    // Fluxer's own avatars and banners already say how large they come.
    if url.contains("?size=") {
        return url.into();
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}format=webp&width={}{}", w.max(1), if anim { "&animated=true" } else { "" })
}

/// Whether a picture of someone, or a banner, is an animation.
fn moving(url: &str) -> bool {
    url.contains("/a_")
}

pub(crate) fn is_anim(m: &Media) -> bool {
    m.flags & 32 != 0 || m.content_type == "image/gif"
}

/// Whether it is a film that Fluxer passes on.
fn is_film(m: &Media) -> bool {
    m.content_type.starts_with("video/") && crate::web(&m.proxy_url)
}

pub fn fit(w: u32, h: u32, mw: i32, mh: i32, scale: f32) -> (i32, i32) {
    let (w, h) = if w == 0 || h == 0 { (320.0, 200.0) } else { (w as f32 * scale, h as f32 * scale) };
    let k = (mw as f32 / w).min(mh as f32 / h).min(1.0);
    (((w * k) as i32).max(24), ((h * k) as i32).max(24))
}

/// A length of time in the largest unit that fits it.
pub(crate) fn span(secs: u32) -> String {
    let (n, unit) = match secs {
        0..=59 => (secs, "second"),
        60..=3599 => (secs / 60, "minute"),
        _ => (secs / 3600, "hour"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

pub(crate) fn bytes(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{} KB", n / 1024),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn txt(&mut self, cv: &mut Canvas, s: &str, x: i32, cy: i32, w: i32, f: Face, c: Color) -> i32 {
        let t = self.theme.clone();
        let text = self.cfg.size(Sz::Text);
        let (fam, size, bold) = f.get(&t, self.scale, text);
        // Small text stands on the same line as the normal text beside it.
        let (lf, ls, lb) = match f {
            Face::Small => Face::Ui.get(&t, self.scale, text),
            Face::MsgSmall => Face::MsgName.get(&t, self.scale, text),
            _ => (fam, size, bold),
        };
        let low = self.fonts.cap(lf, ls, lb) / 2;
        self.fonts.text(cv, s, x, cy, low, w, fam, size, bold, c, f == Face::Device)
    }

    /// The sign of a channel in the middle of its column, which is `r`.
    pub fn mark_txt(&mut self, cv: &mut Canvas, s: &str, r: Rect, c: Color) {
        let t = self.theme.clone();
        let (fam, size, bold) = Face::Name.get(&t, self.scale, 1.0);
        self.fonts.mark(cv, s, r, fam, size, bold, c);
    }

    pub fn tw(&mut self, s: &str, f: Face) -> i32 {
        let t = self.theme.clone();
        let (fam, size, bold) = f.get(&t, self.scale, self.cfg.size(Sz::Text));
        self.fonts.width(s, fam, size, bold)
    }

    pub fn centre(&mut self, cv: &mut Canvas, s: &str, r: Rect, f: Face, c: Color) {
        let w = self.tw(s, f).min(r.w);
        let t = self.theme.clone();
        let (fam, size, bold) = f.get(&t, self.scale, self.cfg.size(Sz::Text));
        let low = self.fonts.cap(fam, size, bold) / 2;
        self.fonts.text(cv, s, r.x + (r.w - w) / 2, r.y + r.h / 2, low, r.w, fam, size, bold, c, f == Face::Device);
    }

    /// Lights up something that is filled already.
    pub fn glow(&mut self, cv: &mut Canvas, r: Rect, rad: i32, on: Color) {
        cv.rrect(r, rad, with_alpha(crate::tint::pole(on), 40));
    }

    pub fn on(&mut self, r: Rect, act: Act) {
        self.hits.push(Hit { r, act, alt: None });
    }

    /// A clickable label with a hover background. Returns its rectangle.
    pub fn button(&mut self, cv: &mut Canvas, r: Rect, s: &str, act: Act, strong: bool) {
        let c = self.theme.clone();
        let hot = self.hot(&r);
        let rad = self.px(c.shape.radius as f32);
        if strong {
            cv.rrect(r, rad, c.colors.accent);
            if hot {
                self.glow(cv, r, rad, c.colors.on_accent);
            }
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

    fn still_picture(&self, req: &ImgReq) -> Option<ImgReq> {
        (req.animate && !self.cfg.animate).then(|| req.still())
    }

    pub fn pic(&mut self, cv: &mut Canvas, r: Rect, req: &ImgReq, rad: i32) -> bool {
        self.pic_or_preview(cv, r, req, rad, None)
    }

    fn pic_or_preview(&mut self, cv: &mut Canvas, r: Rect, req: &ImgReq, rad: i32, preview: Option<u64>) -> bool {
        if !cv.visible(&r) {
            return true;
        }
        let bg = self.theme.colors.raised;
        let still = self.still_picture(req);
        let req = still.as_ref().unwrap_or(req);
        let (key, pic, fetch) = self.imgs.at(req, r.intersect(&cv.clip));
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
                if let Some(i) = preview.and_then(|key| self.imgs.preview(key, r.intersect(&cv.clip))) {
                    cv.image(r, i, rad);
                } else {
                    cv.rrect(r, rad, with_alpha(bg, 160));
                }
                true
            }
            Pic::Failed(_) => false,
        };
        if fetch && !self.net.image(req.clone()) {
            // The next time it is drawn it is asked for again.
            self.imgs.forget(key);
        }
        ok
    }

    pub(crate) fn icon(&mut self, cv: &mut Canvas, r: Rect, url: Option<String>, name: &str, id: Id, rad: i32) {
        if let Some(url) = url {
            let req = ImgReq { url, w: r.w as u32, h: r.h as u32, animate: false };
            if self.pic(cv, r, &req, rad) {
                return;
            }
        }
        let (bg, fg) = (self.theme.colors.avatars[(id % 6) as usize], self.theme.colors.avatar_text);
        cv.rrect(r, rad, bg);
        let s: String = name.chars().next().into_iter().flat_map(|c| c.to_uppercase()).collect();
        self.centre(cv, &s, r, Face::Name, fg);
    }

    /// How round pictures of people are, in percent of their size.
    pub fn round(&self) -> i32 {
        match self.cfg.faces {
            Faces::Theme => self.theme.shape.avatar_radius,
            Faces::Round => 50,
            Faces::Square => 0,
        }
    }

    pub fn avatar(&mut self, cv: &mut Canvas, r: Rect, u: &User, guild: Id) {
        let url = self.avatar_url(u, guild, if r.w > 128 { 300 } else { 128 });
        let rad = r.w * self.round() / 100;
        if let Some(url) = url.as_ref().filter(|u| self.lively && self.cfg.animate && moving(u) && cv.visible(&r)) {
            let url = url.replace("animated=false", "animated=true");
            let req = ImgReq { url, w: r.w as u32, h: r.h as u32, animate: true };
            let (_, pic, fetch) = self.imgs.at(&req, r.intersect(&cv.clip));
            let ready = matches!(pic, Pic::Still(_) | Pic::Anim(_));
            if fetch {
                self.net.image(req.clone());
            }
            // The still one stands in for it until then.
            if ready {
                self.pic(cv, r, &req, rad);
                return;
            }
        }
        let name = if guild == 0 { self.d.direct_name(u) } else { u.display() }.to_string();
        self.icon(cv, r, url, &name, u.id, rad);
    }

    /// The picture of someone in a row, which moves while the pointer is on the row.
    pub fn avatar_in(&mut self, cv: &mut Canvas, row: &Rect, r: Rect, u: &User, guild: Id) {
        self.lively = self.hot(row);
        self.avatar(cv, r, u, guild);
        self.lively = false;
    }

    pub(crate) fn avatar_url(&self, u: &User, guild: Id, size: u32) -> Option<String> {
        let own = self.d.guild(guild).and_then(|g| g.members.get(&u.id));
        if own.is_some_and(|m| m.no_avatar) {
            return None;
        }
        if let Some(m) = own.filter(|m| !m.avatar.is_empty()) {
            let (host, id) = (&self.net.http.media, u.id);
            return Some(format!(
                "{host}/guilds/{guild}/users/{id}/avatars/{}.webp?size={size}&animated=false",
                m.avatar
            ));
        }
        (!u.avatar.is_empty())
            .then(|| format!("{}/avatars/{}/{}.webp?size={size}&animated=false", self.net.http.media, u.id, u.avatar))
    }

    pub fn emoji_req(&self, e: &Emoji, px: i32) -> ImgReq {
        let px = px.max(1) as u32;
        let size = if px > 64 { 160 } else { 64 };
        let url = format!("{}/emojis/{}.webp?size={size}&animated={}", self.net.http.media, e.id, e.animated);
        ImgReq { url, w: px, h: px, animate: e.animated }
    }

    pub fn sticker_req(&self, s: &Emoji, px: i32) -> ImgReq {
        let url = format!("{}/stickers/{}.webp?size=160&animated={}", self.net.http.media, s.id, s.animated);
        ImgReq { url, w: px as u32, h: px as u32, animate: s.animated }
    }

    pub fn rule(&mut self, cv: &mut Canvas, x: i32, y: i32, w: i32) {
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
        #[cfg(any(windows, target_os = "macos", test))]
        {
            self.ime.caret = None;
        }
        let last_banner = self.lay.banner.take();
        self.stop_trying();
        self.fonts.previews(matches!(self.popup, Some(Popup::Fonts(_))));
        self.line_anew();
        self.hits.clear();
        self.touch.filters = Rect::default();
        self.signs.clear();
        self.haul.spots.clear();
        self.watch_covers();
        self.glows.get_mut().clear();
        self.bars.clear();
        self.panes.clear();
        self.texts.clear();
        self.dots.clear();
        let (due, began) = (self.minute.take(), Instant::now());
        self.polls_unseen();
        if let Some(p) = &mut self.player {
            p.area = Rect::default();
        }
        if let Some(p) = &mut self.film {
            p.area = Rect::default();
            p.bottom = self.size.1;
        }
        self.check_audience();
        let whole = cv.clip == Rect::new(0, 0, self.size.0, self.size.1);
        let now = crate::now();
        let (day, hour, min, ..) = crate::local(now);
        self.lay.changes.retain(|id, next| {
            if *next <= now {
                self.lay.lays.remove(id);
                self.lay.heights.remove(id);
                return false;
            }
            self.lay.lays.contains_key(id)
        });
        let tz_min = day * 1440 + hour as i64 * 60 + min as i64 - now.div_euclid(60);
        if self.lay.turn(day, tz_min) {
            self.midnight = None;
            if !whole {
                self.all();
            }
        }
        let left = 86400 - 3600 * hour - 60 * min - now.rem_euclid(60) as i32;
        self.midnight.get_or_insert_with(|| Instant::now() + Duration::from_secs(left.max(1) as u64));
        let anims = std::mem::take(&mut self.anims);
        if whole || !self.area_msgs.empty() && self.area_msgs.intersect(&cv.clip) == self.area_msgs {
            self.imgs.begin(cv.clip, whole);
        }
        let t = self.theme.clone();
        let (w, h) = self.size;
        self.popup_goes(cv);
        // The main view covers all of it itself, unless its lists let something through.
        if self.screen != Screen::Main || (t.colors.rail & t.colors.sidebar) >> 24 != 255 {
            cv.fill(Rect::new(0, 0, w, h), t.colors.bg);
        }
        match self.screen.clone() {
            Screen::Login { code, error, busy } => self.login_view(cv, code, error, busy),
            Screen::Server { address, error, warn, busy } => self.server_view(cv, &address, error, warn, busy),
            Screen::Leaving => self.centre(cv, "Signing out", Rect::new(0, 0, w, h), Face::Ui, t.colors.muted),
            Screen::Incompatible => self.centre(
                cv,
                "Update nyxr to connect to this server.",
                Rect::new(0, 0, w, h),
                Face::Ui,
                t.colors.muted,
            ),
            Screen::Connecting => {
                let s = match &self.offline {
                    Some(e) => format!("{} · Trying again", e.trim_end_matches('.')),
                    None => "Connecting".into(),
                };
                self.centre(cv, &s, Rect::new(0, 0, w, h), Face::Ui, t.colors.muted);
            }
            Screen::Main => {
                match self.motion.slide.take() {
                    Some(mut s) => {
                        self.slide_view(cv, &mut s);
                        self.motion.slide = Some(s);
                    }
                    None => self.main_view(cv),
                }
                self.movie_over(cv);
                self.watch_over(cv);
            }
        }
        if self.screen != Screen::Main || self.area_msgs.empty() || !self.reading_chat() {
            self.translate_shown(Default::default());
        }
        if matches!(self.screen, Screen::Connecting | Screen::Incompatible) {
            let bw = self.px(220.0).min(w);
            let line = self.px(if self.touch.on { 48. } else { 36. }).min(h / 4);
            self.button(cv, Rect::new((w - bw) / 2, h / 2 + line, bw, line), "Change server", Act::ChangeServer, false);
            // Nobody should be stuck with a server that is gone.
            if self.offline.is_some() || self.screen == Screen::Incompatible {
                self.others_view(cv, Rect::new((w - bw) / 2, h / 2 + 2 * line + self.px(8.0), bw, line));
            }
        }
        self.popup_moves();
        if self.popup.is_some() {
            self.popup_view(cv);
            self.link_view(cv);
        } else {
            self.tip_view(cv);
            self.glimpse_view(cv);
            self.peek_view(cv);
            self.hint_view(cv);
        }
        self.film_seen();
        self.request_video();
        self.haul_view(cv);
        self.carry_view(cv);
        self.popup_gone(cv);
        self.steer_view(cv);
        self.let_go_of_large();
        self.toast_view(cv);
        self.keyboard_view(cv);
        #[cfg(any(windows, target_os = "macos", test))]
        self.draw_composition(cv);
        for (k, r) in anims {
            // Animations outside the repainted part are still running.
            if !whole && r.intersect(&cv.clip) != r {
                self.anims.retain(|a| a.0 != k || a.1.intersect(&r) != a.1);
                self.anims.push((k, r));
            }
        }
        // Scrolling the last animation away may leave no next tick.
        if let Some(key) = last_banner.filter(|_| last_banner != self.lay.banner) {
            self.imgs.discard(key);
        }
        self.imgs.only(&self.anims);
        self.imgs.evict();
        // What became due just now may lie outside the repainted part, or be half drawn.
        if due.is_some_and(|t| t <= Instant::now() && (!whole || t > began)) {
            self.all();
        }
        let frame = self.imgs.frame;
        self.lay.lays.retain(|_, l| l.2 + 1 >= frame);
        self.lay.cards.retain(|_, l| l.used + 1 >= frame);
    }

    fn toast_view(&mut self, cv: &mut Canvas) {
        let Some((s, _)) = self.toast.clone() else { return };
        let t = self.theme.clone();
        let max = self.size.0 - self.px(40.0);
        let back = if self.undo.is_empty() { 0 } else { self.tw("Undo", Face::Ui) + self.px(28.0) };
        let w = (self.tw(&s, Face::Ui) + self.px(32.0) + back).min(max);
        // On the line of titles, where it covers neither messages nor a window.
        let lines = self.touch.on.then(|| self.wrap(&s, (w - back - self.px(20.)).max(1), Face::Ui));
        let lh = self.px(t.fonts.size * 1.35);
        let height = lines.as_ref().map_or_else(
            || self.px(32.),
            |lines| (lines.len() as i32 * lh + self.px(16.)).max(self.px(50.)).min(self.size.1),
        );
        let travel = if self.touch.on { height + self.px(8.) } else { self.px(48.) };
        let y = self.px(8.0) - (self.toast_off() * travel as f32) as i32;
        let r = Rect::new((self.size.0 - w) / 2, y, w, height);
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), t.colors.accent, t.colors.raised);
        let text = Rect::new(r.x, r.y, r.w - back, r.h);
        if let Some(lines) = lines {
            let mut line = Rect { y: y + (height - lh * lines.len() as i32) / 2, h: lh, ..text };
            for s in lines.iter() {
                self.centre(cv, s, line, Face::Ui, t.colors.bright);
                line.y += lh;
            }
        } else {
            self.centre(cv, &s, text.inset(self.px(8.0)), Face::Ui, t.colors.bright);
        }
        if back > 0 {
            self.on(r, Act::Block);
            let b = Rect::new(r.right() - back, r.y, back, r.h).inset(self.px(3.0));
            self.button(cv, b, "Undo", Act::Judge(crate::judge::Do::Undo), true);
        }
    }

    fn server_view(&mut self, cv: &mut Canvas, address: &str, error: Option<String>, warn: bool, busy: bool) {
        let c = self.theme.colors.clone();
        let (w, h) = self.size;
        let line = self.px(if self.touch.on { 48. } else { 40. }).min(h / 7);
        let width = self.px(360.0).min((w - self.px(24.0)).max(1));
        let mut r = Rect::new((w - width) / 2, h / 2 - 3 * line, width, line);
        self.centre(cv, "Fluxer server", r, Face::Name, c.bright);
        r.y += line;
        if busy {
            self.centre(cv, address, r, Face::Device, c.text);
            r.y += line;
            self.centre(cv, "Checking server…", r, Face::Ui, c.muted);
            r.y += line;
            self.button(cv, r, "Cancel", Act::ChangeServer, false);
            return;
        }
        self.field(cv, r, address, "chat.example.org");
        r.y += line;
        let message = if warn { "HTTP exposes your login to this network." } else { error.as_deref().unwrap_or("") };
        self.centre(cv, message, r, Face::Small, c.danger);
        r.y += line;
        if warn {
            self.button(cv, r, "Use insecure HTTP", Act::AllowHttp, true);
        } else {
            self.button(cv, r, "Continue", Act::CheckServer, true);
        }
        r.y += line + line / 5;
        self.button(cv, r, "Use fluxer.com", Act::HomeServer, false);
        if self.back.is_some() || self.cfg.instance != crate::instance::HOME {
            r.y += line;
            self.button(cv, r, "Back", Act::BackServer, false);
        }
    }

    fn login_view(&mut self, cv: &mut Canvas, code: Option<(String, String)>, error: Option<String>, busy: bool) {
        let c = self.theme.colors.clone();
        let (w, h) = self.size;
        let fresh = self.first_look.is_some() && !busy && code.is_none();
        let line = self.px(if self.touch.on { 48. } else { 40. }).min(h / if fresh { 10 } else { 8 });
        let pad = self.px(12.0);
        let mut r = Rect::new(pad, h / 2 - if fresh { line * 19 / 4 } else { 3 * line }, (w - 2 * pad).max(1), line);
        self.centre(cv, "nyxr", r, Face::Big, c.bright);
        r.y += line;
        let server = self.cfg.instance.strip_prefix("https://").unwrap_or(&self.cfg.instance).to_owned();
        self.centre(cv, &server, r, Face::Device, c.text);
        r.y += line;
        let bw = self.px(260.0).min(r.w);
        let btn = |r: Rect| Rect::new((w - bw) / 2, r.y, bw, line);
        if let Some((code, url)) = code {
            self.centre(cv, "Approve this code in your browser.", r, Face::Ui, c.muted);
            r.y += line;
            self.centre(cv, &code, r, Face::Big, c.accent);
            r.y += line;
            self.button(cv, btn(r), "Open in browser", Act::Url(url), true);
            r.y += line + line / 5;
            self.button(cv, btn(r), "Copy code", Act::CopyText(code), false);
        } else if busy {
            self.centre(cv, "Getting a sign-in code", r, Face::Ui, c.muted);
        } else {
            if let Some(s) = error {
                for message in s.lines().take(2) {
                    self.centre(cv, message, r, Face::Ui, c.danger);
                    r.y += line;
                }
            }
            if fresh {
                let title = Rect { h: line * 3 / 4, ..r };
                self.centre(cv, "Choose a look", title, Face::Ui, c.text);
                r.y += title.h;
                self.first_cards(cv, Rect { y: r.y + line / 4, h: 2 * line, ..r });
                r.y += 2 * line;
            }
            r.y += line / 2;
            self.button(cv, btn(r), "Sign in", Act::Login, true);
        }
        r.y += line + line / 5;
        self.button(cv, btn(r), "Change server", Act::ChangeServer, false);
        r.y += line + self.px(8.0);
        self.others_view(cv, btn(r));
    }

    /// The call panel and the user strip share the same left edge.
    pub(crate) fn footer(&self, side: Rect) -> (Rect, Rect) {
        let inset = self.px(self.metrics().inset);
        let x = if self.fluxer() { inset } else { side.x };
        let w = side.right() - self.px(1.) - inset - x;
        let h = self.px(self.metrics().user);
        let user = Rect::new(x, side.bottom() - inset - h, w, h);
        let bars = self.bars_height(w);
        (Rect::new(x, user.y - bars, w, bars), user)
    }

    fn main_view(&mut self, cv: &mut Canvas) {
        let (w, h) = self.size;
        if self.watch_fills() {
            (self.area_msgs, self.area_ed) = (Rect::default(), Rect::default());
            self.area_box = Rect::default();
            (self.area_side, self.area_right, self.area_rail) = Default::default();
            self.watch_view(cv, Rect::new(0, 0, w, h));
            return;
        }
        let page = self.paged().then_some(self.touch.page);
        let rail = if matches!(page, None | Some(Page::Lists)) { self.px(self.metrics().rail).min(w) } else { 0 };
        // Narrow windows give the space to the conversation.
        let side = match page {
            Some(Page::Lists) => w - rail,
            _ if w < self.px(640.0) => 0,
            _ => self.px(self.cfg.lists[0] as f32).min(w / 3),
        };
        let side_area = Rect::new(rail, 0, side, h);
        let rail_h = if side > 0 && self.fluxer() {
            let rail_h = self.footer(side_area).0.y.max(0);
            cv.fill(Rect::new(0, rail_h, rail, h - rail_h), self.theme.colors.rail);
            rail_h
        } else {
            h
        };
        if rail > 0 {
            self.rail_view(cv, Rect::new(0, 0, rail, rail_h));
        } else {
            self.area_rail = Rect::default();
        }
        if side > 0 {
            self.side_view(cv, side_area);
        } else {
            self.area_side = Rect::default();
        }
        // A hidden sidebar must not take the call controls with it.
        let bars = if side == 0 { self.bars_height(w - rail) } else { 0 };
        let h = h - bars;
        if bars > 0 {
            let r = Rect::new(rail, h, w - rail, bars);
            cv.fill(r, self.theme.colors.bg);
            self.bars_view(cv, r);
        }
        let x = rail + side;
        let left = w - x;
        let ch = self.d.channels.get(&self.chan);
        let many = ch.is_some_and(|c| c.guild_id != 0 || c.kind == 3);
        let mods = self.mod_open();
        let list = self.search.is_none()
            && (self.cfg.people || self.touch.on && self.touch.page == Page::People)
            && many
            && !mods;
        let mut right = match (self.search.is_some(), list) {
            (true, _) => self.px(340.0),
            _ if mods => self.mod_wide(),
            (_, true) => self.px(self.cfg.lists[1] as f32),
            _ => 0,
        };
        // The mod view gives way to the chat before it goes.
        let most = left - self.px(340.0);
        if mods && self.search.is_none() && most >= self.px(crate::modview::WIDTHS.0 as f32) {
            right = right.min(most);
        }
        if left - right < self.px(340.0) {
            // Too narrow for both: results cover the chat, the other two wait.
            // After a jump, show the conversation. Search brings the list back in place.
            right = if self.search.as_ref().is_some_and(|s| s.focus) { left } else { 0 };
        }
        let people = self.touch.on && self.touch.page == Page::People && many && self.search.is_none() && !mods;
        if people || self.touch.on && mods && right == 0 {
            right = left;
        }
        let shared = list && self.fluxer() && self.chan != 0;
        let shared = shared && page.is_none() && !self.touch.on;
        let top = if shared && right > 0 { (self.px(self.metrics().header) + self.px(1.)).min(h) } else { 0 };
        if right < left {
            let chat = Rect::new(x, 0, left - right, h);
            cv.fill(chat, self.theme.colors.bg);
            if shared && right > 0 {
                cv.fill(Rect::new(w - right, 0, right, top), self.theme.colors.bg);
            }
            self.chat_view(cv, chat, if shared { right } else { 0 });
            self.drop_view(cv, chat);
        } else {
            (self.area_msgs, self.area_ed) = (Rect::default(), Rect::default());
            self.area_box = Rect::default();
        }
        self.area_right = Rect::new(w - right, top, right, h - top);
        if right == 0 || !list {
            self.follow_people(None);
        }
        if right > 0 {
            let area = self.area_right;
            let c = self.theme.colors.clone();
            let old = cv.push_clip(area);
            cv.fill(area, if shared { c.bg } else { c.sidebar });
            if self.search.is_some() {
                self.search_view(cv, area);
            } else if mods {
                self.mod_view(cv, area);
            } else if people {
                self.area_right = self.people_head(cv, area);
                self.people_view(cv, self.area_right);
            } else {
                self.people_view(cv, area);
            }
            if page.is_none() {
                cv.fill(Rect::new(area.x, area.y, self.px(1.0), area.h), c.border);
            }
            cv.clip = old;
        }
    }

    pub(crate) fn badge_wide(&mut self, n: u32) -> i32 {
        let s = if n > 99 { "99+".to_string() } else { n.to_string() };
        (self.tw(&s, Face::Small) + self.px(8.0)).max(self.px(if self.fluxer() { 18. } else { 16. }))
    }

    pub(crate) fn badge(&mut self, cv: &mut Canvas, right: i32, cy: i32, n: u32) {
        let c = self.theme.colors.clone();
        let s = if n > 99 { "99+".to_string() } else { n.to_string() };
        let bh = self.px(if self.fluxer() { 18. } else { 16. });
        let bw = self.badge_wide(n);
        let r = Rect::new(right - bw, cy - bh / 2, bw, bh);
        let rad = if self.fluxer() { bh / 2 } else { self.px(self.theme.shape.radius as f32).min(bh / 2) };
        cv.rrect(r, rad, c.danger);
        self.centre(cv, &s, r, Face::Small, c.on_danger);
    }

    /// Who is typing in a channel of the sidebar: small pictures and moving
    /// dots. Gives the room it took.
    fn typing_view(&mut self, cv: &mut Canvas, chan: Id, right: i32, cy: i32, list: Rect) -> i32 {
        let who: Vec<User> =
            self.typing.iter().filter(|t| t.0 == chan).filter_map(|t| self.d.users.get(&t.1).cloned()).collect();
        if who.is_empty() {
            return 0;
        }
        let c = self.theme.colors.clone();
        let (d, step) = (self.px(4.0), self.px(6.0));
        let r = Rect::new(right - 2 * step - d, cy - d / 2, 2 * step + d, d);
        for i in 0..3 {
            let col = if i == self.dot { c.bright } else { c.faint };
            let q = Rect::new(r.x + i as i32 * step, r.y, d, d);
            cv.rrect(q, self.px(self.theme.shape.radius as f32).min(d / 2), col);
        }
        self.dots.push(r.intersect(&list));
        let mut x = r.x - self.px(4.0);
        // A conversation of two says who it is already.
        if self.d.channels.get(&chan).is_none_or(|c| c.kind != 1) {
            let (s, guild) = (self.px(16.0), self.guild_of(chan));
            for u in who.iter().take(3) {
                x -= s;
                self.avatar(cv, Rect::new(x, cy - s / 2, s, s), u, guild);
                x -= self.px(2.0);
            }
        }
        right - x + self.px(2.0)
    }

    fn rail_view(&mut self, cv: &mut Canvas, area: Rect) {
        self.area_rail = area;
        let t = self.theme.clone();
        let c = &t.colors;
        cv.fill(area, c.rail);
        let m = self.metrics();
        let flux = self.fluxer();
        if !flux {
            cv.fill(Rect::new(area.right() - self.px(1.0), 0, self.px(1.0), area.h), c.border);
        }
        let s = self.px(m.server);
        let gap = if flux { self.px(m.pitch) - s } else { self.px(m.pitch - m.server) };
        let start = if flux { self.px(6.) } else { gap };
        let news = self.updates.news.is_some() || self.updates.since.is_some() && !self.updates.seen;
        let inbox = self.touch.on || self.cfg.inbox_buttons[0];
        let count = 3 + i32::from(inbox) + i32::from(news) - i32::from(flux);
        let low = self.px(if self.paged() { 44. } else { 30. });
        let stride = low + self.px(4.);
        let short = flux && area.h < count * stride + gap + s + start;
        let foot = (if short { stride } else { count * stride }) + gap;
        let list = Rect::new(area.x, 0, area.w, (area.h - foot).max(0));
        let mut entries: Vec<Entry> =
            vec![(Place::Dms, "@".into(), None, 0, None), (Place::Favs, "★".into(), None, 0, None)];
        // Whoever wrote stands below the direct messages until that is read.
        let waits = |id: &Id| self.d.attention(&self.d.channels[id]) > 0;
        let waiting: Vec<Id> = self.d.dms().into_iter().filter(waits).take(WAITING).collect();
        entries.extend(waiting.iter().map(|id| (Place::Dms, self.d.chan_name(*id), None, *id, None)));
        for item in self.arranged() {
            let (servers, tile) = match item {
                Item::Server(g) => (vec![g], None),
                Item::Folder { key, name, color, servers } => {
                    let open = self.cfg.folders.contains(&key);
                    let tile = Tile { key, color, open, servers: servers.clone() };
                    entries.push((Place::Favs, name, None, 0, Some(tile)));
                    (if open { servers } else { vec![] }, Some(color))
                }
            };
            for g in servers.into_iter().filter_map(|g| self.d.guild(g)) {
                // In an open folder the colour of the folder stays beside it.
                let inside = tile.map(|color| Tile { key: -1, color, open: true, servers: vec![] });
                entries.push((Place::Guild(g.id), g.name.clone(), self.guild_picture(g), g.id, inside));
            }
        }
        // A line divides them from the servers.
        let own = 2 + waiting.len();
        let actions = if flux { 1 + usize::from(self.net.http.discovery) } else { 0 };
        let total = (entries.len() + actions) as i32 * (s + gap) + start + gap + self.px(2.0);
        self.rail_scroll = self.rail_scroll.min((total - list.h).max(0) as f32);
        self.haul.rail = list;
        let old = cv.push_clip(list);
        let mut y = start - self.rail_scroll as i32;
        // One pass over the channels instead of one per guild.
        let mut pings: HashMap<Id, (u32, bool)> = HashMap::new();
        let shown = !area.intersect(&old).empty();
        for ch in self.d.channels.values().filter(|_| shown) {
            let n = self.d.attention(ch);
            let new = self.d.unread(ch.id);
            if (n > 0 || new && self.d.badge_allows(ch.id, 0) && !self.d.muted(ch.id)) && !waiting.contains(&ch.id) {
                let e = pings.entry(ch.guild_id).or_default();
                e.0 = e.0.saturating_add(n);
                e.1 |= new;
            }
        }
        let mut edges = edges::Edges::default();
        let end = entries.len();
        for (i, (p, name, url, id, tile)) in entries.into_iter().enumerate() {
            if i == own {
                let w = s / 2 + self.px(4.0);
                cv.fill(Rect::new(area.x + (area.w - w) / 2, y, w, self.px(2.0)), c.border);
                y += gap + self.px(2.0);
            }
            let r = Rect::new(area.x + (area.w - s) / 2, y, s, s);
            y += s + gap;
            // The final drop position survives scrolling past the last server.
            let visible = !r.intersect(&list).empty();
            if visible || flux && i + 1 == end && r.bottom() <= list.y {
                match (&tile, p) {
                    (_, Place::Guild(g)) => self.haul_spot(r, list, Load::Server(What::Server(g)), true),
                    (Some(f), _) => self.haul_spot(r, list, Load::Server(What::Folder(f.key)), true),
                    _ => {}
                }
            }
            if !visible {
                if shown {
                    let mark = edges::Edges::rail_mark(self, p, id, tile.as_ref(), &pings);
                    edges.note(list, r, mark);
                }
                continue;
            }
            if let Some(f) = &tile {
                if f.key == -1 {
                    let x = area.right() - self.px(5.0);
                    let tint = f.color.unwrap_or(c.accent);
                    cv.fill(Rect::new(x, r.y - gap / 2, self.px(3.0), s + gap), tint);
                } else {
                    self.folder_tile(cv, r, &name, f.color, &f.servers, f.open);
                    if !f.open {
                        // What is inside lights the folder while it is closed.
                        let (mut n, mut new) = (0, false);
                        for g in &f.servers {
                            let (a, b) = pings.get(g).copied().unwrap_or_default();
                            (n, new) = (n + a, new || b);
                        }
                        let here = matches!(self.place, Place::Guild(g) if f.servers.contains(&g));
                        if here || new || self.hot(&r) {
                            self.server_mark(cv, r, self.indicator(s, here, self.hot(&r), new), here);
                        }
                        if n > 0 {
                            self.badge(cv, r.right() + self.px(5.0), r.bottom() - self.px(5.0), n);
                        }
                    }
                    let (act, alt) = (Do::Toggle(f.key), Do::Menu(f.key));
                    let hit = Hit { r: r.intersect(&list), act: Act::Folders(act), alt: Some(Act::Folders(alt)) };
                    self.hits.push(hit);
                    continue;
                }
            }
            if let (Place::Dms, 1..) = (p, id) {
                self.waiting_view(cv, r, list, id, &name);
                continue;
            }
            let on = self.place == p;
            let rad = if flux {
                if on || self.hot(&r) {
                    s * 3 / 10
                } else {
                    s / 2
                }
            } else {
                self.px((t.shape.radius * 3 / 2) as f32)
            };
            if id == 0 {
                let bg = if flux && on {
                    c.accent
                } else if on {
                    c.selected
                } else if self.hot(&r) {
                    c.hover
                } else {
                    c.raised
                };
                cv.rrect(r, rad, bg);
                let s = if p == Place::Favs { Sign::Favourites } else { Sign::Messages };
                let ink = match (flux, on) {
                    (true, true) => c.on_accent,
                    (true, false) => c.bright,
                    (false, true) => c.selected_text,
                    (false, false) => c.accent,
                };
                self.sign(cv, s, r, Face::Name, ink);
            } else {
                self.icon(cv, r, url, &name, id, rad);
            }
            let (n, unread) = match p {
                Place::Favs => (0, false),
                Place::Dms => {
                    let (n, new) = pings.get(&0).copied().unwrap_or_default();
                    (n + self.d.requests(), new)
                }
                Place::Guild(g) => pings.get(&g).copied().unwrap_or_default(),
            };
            let want = self.indicator(s, on, self.hot(&r), unread);
            // Partial repaints outside the rail did not count unread messages.
            let bh = if shown { self.rail_bar(p, want) } else { 0 };
            if bh > 0 {
                self.server_mark(cv, r, bh, on);
            }
            if n > 0 {
                self.badge(cv, r.right() + self.px(5.0), r.bottom() - self.px(5.0), n);
            }
            let hit = r.intersect(&list);
            let alt = if let Place::Guild(g) = p { Some(Act::GuildMenu(g)) } else { None };
            self.hits.push(Hit { r: hit, act: Act::View(p), alt });
        }
        if flux && end == own {
            let w = s / 2 + self.px(4.);
            cv.fill(Rect::new(area.x + (area.w - w) / 2, y, w, self.px(2.)), c.border);
            y += gap + self.px(2.);
        }
        use crate::join::Do as Server;
        for (sign, action) in [(Sign::Explore, Server::Explore), (Sign::Add, Server::Open)] {
            if !flux || sign == Sign::Explore && !self.net.http.discovery {
                continue;
            }
            let r = Rect::new(area.x + (area.w - s) / 2, y, s, s);
            y += s + gap;
            let hit = r.intersect(&list);
            if hit.empty() {
                continue;
            }
            let hot = self.hot(&hit);
            if hot {
                cv.rrect(r, s / 2, c.hover);
            }
            self.drawing(cv, Sign::Dashed, r, s, if hot { c.accent } else { c.border });
            self.sign(cv, sign, r, Face::Small, c.bright);
            self.on(hit, Act::Servers(action));
        }
        if shown {
            self.lay.rail_edges = edges;
        }
        self.lay.rail_edges.draw(self, cv, list, true);
        cv.clip = old;
        self.bar_beside(cv, Pane::Servers, list, total, self.rail_scroll);
        let b = low;
        let mut r = Rect::new(area.x + self.px(6.0), area.bottom() - foot + gap / 2, area.w - self.px(13.0), b);
        if short {
            let mut items = vec![("Find".into(), Act::Switcher), ("Look".into(), Act::Settings(crate::me::Page::Look))];
            if inbox {
                items.insert(0, ("Inbox".into(), Act::Inbox(crate::inbox::Do::OpenLeft)));
            }
            if news {
                items.push(("News".into(), Act::News(false)));
            }
            self.sign_button(cv, r.intersect(&area), Sign::More, Act::More(items));
            return;
        }
        if news {
            self.button(cv, r, "", Act::News(false), false);
            self.sign(cv, Sign::News, r, Face::Ui, c.accent);
            r.y += b + self.px(4.0);
        }
        if !flux {
            self.sign_button(cv, r, Sign::Add, Act::Servers(Server::Open));
            r.y += b + self.px(4.0);
        }
        if inbox {
            self.sign_button(cv, r, Sign::Inbox, Act::Inbox(crate::inbox::Do::OpenLeft));
            r.y += b + self.px(4.0);
        }
        self.sign_button(cv, r, Sign::Find, Act::Switcher);
        r.y += b + self.px(4.0);
        self.sign_button(cv, r, Sign::Look, Act::Settings(crate::me::Page::Look));
    }

    fn indicator(&self, side: i32, on: bool, hot: bool, unread: bool) -> i32 {
        match (on, hot, unread) {
            (false, false, false) => 0,
            _ if !self.fluxer() => {
                if on {
                    side
                } else {
                    side / 3
                }
            }
            (true, ..) => self.px(40.),
            (_, true, _) => self.px(20.),
            _ => self.px(8.),
        }
    }

    fn server_mark(&self, cv: &mut Canvas, r: Rect, h: i32, on: bool) {
        let c = &self.theme.colors;
        let y = r.y + (r.h - h) / 2;
        let w = self.px(3.);
        if self.fluxer() {
            cv.rrect(Rect::new(-w, y, 2 * w, h), w, c.bright);
        } else {
            cv.fill(Rect::new(0, y, w, h), if on { c.accent } else { c.text });
        }
    }

    /// A conversation with something new, among the servers.
    fn waiting_view(&mut self, cv: &mut Canvas, r: Rect, list: Rect, id: Id, name: &str) {
        let Some(ch) = self.d.channels.get(&id).cloned() else { return };
        match ch.recipients.first() {
            Some(u) if ch.kind == 1 => self.avatar_in(cv, &r, r, u, 0),
            _ => {
                let rad = r.w * self.round() / 100;
                self.icon(cv, r, self.group_picture(&ch), name, id, rad);
            }
        }
        let bh = if self.fluxer() {
            self.indicator(r.h, false, self.hot(&r), true)
        } else if self.hot(&r) {
            r.h / 2
        } else {
            r.h / 3
        };
        self.server_mark(cv, r, bh, false);
        self.badge(cv, r.right() + self.px(5.0), r.bottom() - self.px(5.0), self.d.attention(&ch));
        self.hits.push(Hit { r: r.intersect(&list), act: Act::Open(id), alt: Some(Act::ChanMenu(id)) });
    }

    fn side_view(&mut self, cv: &mut Canvas, area: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        let place = self.place;
        cv.fill(area, c.sidebar);
        let line = self.px(1.0);
        if !self.paged() {
            cv.fill(Rect::new(area.right() - line, 0, line, area.h), c.border);
        }
        let m = self.metrics();
        let flux = self.fluxer();
        let hh = self.px(m.header);
        let direct = flux && place == Place::Dms;
        let mut chans = self.side_channels().into_iter().peekable();
        let notes = if direct { chans.next_if(|id| self.d.channels[id].kind == 999) } else { None };
        // People are listed below the voice channel they are in.
        let mut rows: Vec<(Id, Row)> = Vec::new();
        let listed: Vec<Id> = chans.clone().collect();
        for id in chans {
            rows.push((id, Row::Channel));
            if self.d.channels.get(&id).is_some_and(|c| c.kind == 4) {
                rows.extend(self.faces_in(id, &listed).map(|row| (id, row)));
            }
            if matches!(place, Place::Guild(_)) && self.d.channels.get(&id).is_some_and(|c| c.is_voice()) {
                rows.extend(self.seat_rows(id).into_iter().map(|row| (id, row)));
            }
        }
        let (bars, user) = self.footer(area);
        let mut list = Rect::new(area.x, hh + line, area.w - line, (bars.y - hh - line).max(0));
        self.voice.spots.clear();
        let guild = matches!(place, Place::Guild(1..));
        let rh = self.px(if guild { m.channel } else { m.member });
        let start = self.px(if direct {
            8.
        } else if flux {
            4.
        } else if guild && rows.first().is_some_and(|r| self.d.channels.get(&r.0).is_some_and(|c| c.kind == 4)) {
            // A category brings its own room.
            0.
        } else {
            7.
        });
        let banner = match place {
            Place::Guild(id) if flux => {
                self.d.guild(id).and_then(|g| g.banner.as_deref()).filter(|hash| !hash.is_empty()).map(|hash| {
                    let w = list.w;
                    let h = (w * 9 / 16).min(area.h * 3 / 10).min(bars.y - rh).max(hh);
                    let url = format!("{}/banners/{id}/{hash}.webp?size={w}&animated=false", self.net.http.media);
                    ImgReq { url, w: w as u32, h: h as u32, animate: false }
                })
            }
            _ => None,
        };
        if banner.is_some() {
            // The picture takes the place of the line below the title, and moves with the list.
            (list.y, list.h) = (hh, (bars.y - hh).max(0));
        }
        self.area_side = list;
        let extra = banner.as_ref().map_or(0, |b| b.h as i32 - hh);
        let nav = if direct { (2 + i32::from(notes.is_some())) * rh } else { extra };
        let height = |a: &App, id, row: &Row| {
            if !guild {
                rh
            } else if matches!(row, Row::Faces(_)) {
                if flux {
                    a.px(32.)
                } else {
                    rh
                }
            } else if *row != Row::Channel {
                a.px(m.voice)
            } else if a.d.channels.get(&id).is_some_and(|c| c.kind == 4) {
                a.px(m.category)
            } else {
                rh
            }
        };
        let mut reveal = (!flux || list.h >= rh) && std::mem::take(&mut self.reveal_channel);
        if reveal && notes == Some(self.chan) {
            self.side_scroll = 0.;
        }
        let mut total = rows.len() as i32 * rh;
        if reveal || guild {
            total = 0;
            for (id, who) in &rows {
                let h = height(self, *id, who);
                if reveal && *id == self.chan {
                    let top = start + nav + total;
                    self.side_scroll = self.side_scroll.clamp((top + h - list.h).clamp(0, top) as f32, top as f32);
                    reveal = false;
                }
                total += h;
            }
        }
        total += nav + self.px(16.0);
        self.side_scroll = self.side_scroll.min((total - list.h).max(0) as f32);
        let mut title_col = c.bright;
        let mut count_col = c.muted;
        if let Some(req) = &banner {
            self.lay.banner = Some(req.key());
            let r = Rect::new(area.x, 0, list.w, req.h as i32);
            // Clip the same still as the list moves, keeping the title in place.
            let old = cv.push_clip(Rect { h: hh + (extra - self.side_scroll as i32).max(0), ..r });
            self.pic(cv, r, req, 0);
            // Keep white letters legible even on snow. Fade below both lines of type.
            let shade = hh + self.px(42.);
            let seen = r.intersect(&cv.clip);
            for y in seen.y..seen.bottom().min(shade) {
                let fade = ((y - hh + self.px(8.)) as f32 / self.px(50.).max(1) as f32).max(0.);
                let alpha = (194. - 38. * (y as f32 / hh.max(1) as f32).min(1.)) * (1. - fade).powi(2);
                cv.fill(Rect { y, h: 1, ..seen }, with_alpha(0, alpha as u8));
            }
            cv.clip = old;
            title_col = 0xffff_ffff;
            count_col = 0xffee_eeee;
        }
        let title = match place {
            Place::Favs => "Favourites".into(),
            Place::Dms => "Messages".into(),
            Place::Guild(g) => self.d.guild(g).map(|g| g.name.clone()).unwrap_or_default(),
        };
        let edge = self.px(EDGE);
        let mut tw = area.w - 2 * edge;
        if direct {
            self.quick_switcher(cv, Rect::new(area.x, 0, area.w - line, hh));
        } else if place == Place::Dms {
            let n = self.d.requests();
            let circle = if n > 0 { Circle::Requests } else { Circle::Friends };
            let mut right = area.right() - self.px(9.0);
            for (s, act) in
                [(Sign::Friends, Act::Friends(circle)), (Sign::Group, Act::Group(crate::group::Do::Pick(0)))]
            {
                if s == Sign::Group && self.d.dms_disabled {
                    continue;
                }
                let (w, h) = (self.sign_w(s), self.px(m.button));
                right -= w;
                self.sign_button(cv, Rect::new(right, (hh - h) / 2, w, h), s, act);
                if s == Sign::Friends && n > 0 {
                    self.badge(cv, right + w, (hh - h) / 2 + self.px(6.0), n);
                }
                tw -= w;
            }
        }
        if let Place::Guild(g) = place {
            if flux {
                let r = Rect::new(area.x, 0, area.w - line, hh);
                if self.hot(&r) {
                    cv.fill(r, if banner.is_some() { 0x2000_0000 } else { c.hover });
                }
                tw -= edge;
                self.centre(
                    cv,
                    "⌄",
                    Rect::new(area.x + edge + tw, 0, edge, hh),
                    Face::Name,
                    if banner.is_some() { title_col } else { c.text },
                );
                self.hits.push(Hit { r, act: Act::GuildMenu(g), alt: Some(Act::GuildMenu(g)) });
            }
        }
        let count = if let Place::Guild(g) = place { self.d.guild(g).and_then(|g| g.count) } else { None };
        let mut mid = hh / 2;
        if let Some((online, members)) = count {
            mid -= self.px(8.0);
            let s = crate::counts::label(online, members);
            self.txt(cv, &s, area.x + edge, hh / 2 + self.px(10.0), tw, Face::Small, count_col);
        }
        if !direct {
            self.txt(cv, &title, area.x + edge, mid, tw, Face::Name, title_col);
        }
        if banner.is_none() {
            self.rule(cv, area.x, hh, area.w - line);
        }

        let old = cv.push_clip(list);
        let mut y = list.y + start + extra - self.side_scroll as i32;
        if direct {
            self.direct_nav(cv, list, y, rh, notes);
            y += nav;
        } else if rows.is_empty() {
            let s = match place {
                Place::Favs if self.touch.on => "Hold a channel to add it here.",
                Place::Favs => "Right-click a channel to add it here.",
                Place::Dms => "Open Friends to start a chat.",
                _ => "Nothing here yet.",
            };
            self.txt(cv, s, area.x + edge, y + rh / 2, area.w - 2 * edge, Face::Small, c.muted);
        }
        let order = self.haul_channels();
        // Signs have a column, and so do the names after them.
        let (inset, col_w, step) = (self.px(8.0), self.px(m.icon), self.px(m.step));
        let shown = !list.intersect(&old).empty();
        let mut edges = edges::Edges::default();
        for (id, who) in rows {
            let h = height(self, id, &who);
            let r = Rect::new(area.x + inset, y + (h - rh).max(0), area.w - 2 * inset - line, h.min(rh) - line);
            y += h;
            if r.intersect(&list).empty() {
                if shown && who == Row::Channel && id != self.chan {
                    let mark = (self.d.badge_mentions(id), self.d.lit(id));
                    if (mark.0 > 0 || mark.1) && self.d.sees(id) {
                        edges.note(list, r, mark);
                    }
                }
                continue;
            }
            if order {
                let thread = self.d.channels.get(&id).filter(|c| c.is_thread()).map(|c| c.parent_id);
                self.haul_spot(r, list, Load::Channel(thread.unwrap_or(id)), who == Row::Channel && thread.is_none());
            }
            if self.d.channels.get(&id).is_some_and(|c| c.is_voice()) {
                let conn = match &who {
                    Row::Person(conns) => conns.first(),
                    Row::Device(conn) => Some(conn),
                    _ => None,
                };
                let person = conn.and_then(|c| self.d.voices.get(c)).map(|v| Seat::Person(v.user_id));
                self.voice.spots.push((r.intersect(&list), id, person.unwrap_or(Seat::Channel)));
            }
            if self.carry_over(id) {
                cv.rrect(r, self.px(t.shape.radius as f32), c.hover);
            }
            match who {
                Row::Channel => {}
                Row::Person(conns) => {
                    self.voice_row(cv, r, list, &conns);
                    continue;
                }
                Row::Faces(people) => {
                    self.faces_row(cv, r, list, id, &people);
                    continue;
                }
                Row::Device(conn) => {
                    self.device_row(cv, r, list, &conn);
                    continue;
                }
                Row::Audience => {
                    let s = format!("{} listening", self.d.stages.get(&id).map_or(0, |s| s.listeners));
                    let x = r.x + inset + step;
                    let mut col = c.faint;
                    if self.in_stage(id) {
                        let hit = r.intersect(&list);
                        if self.hot(&hit) {
                            cv.rrect(r, self.px(t.shape.radius as f32), c.hover);
                        }
                        col = c.accent;
                        self.on(hit, Act::Audience(id));
                    }
                    self.txt(cv, &s, x, r.y + r.h / 2, r.right() - x, Face::Small, col);
                    continue;
                }
            }
            let Some(ch) = self.d.channels.get(&id).cloned() else { continue };
            let cy = r.y + r.h / 2;
            let hit = r.intersect(&list);
            if !shown && place != Place::Favs && self.typing.is_empty() && !ch.is_dm() {
                let _ = self.hot(&r);
                let act = match ch.kind {
                    4 => Act::Collapse(id),
                    998 if !ch.url.is_empty() => self.leads(false, &ch.url),
                    998 => Act::Block,
                    2 | 13 => Act::Voice(id),
                    _ => Act::Open(id),
                };
                self.hits.push(Hit { r: hit, act, alt: Some(Act::ChanMenu(id)) });
                continue;
            }
            if ch.kind == 4 {
                let n = if t.shape.lowercase_categories { ch.name.to_lowercase() } else { ch.name.clone() };
                let open = !self.cfg.collapsed.contains(&id);
                let mark = match (flux, open) {
                    (true, true) => "⌄",
                    (true, false) => "›",
                    (false, true) => "-",
                    _ => "+",
                };
                let w = if flux { self.px(12.) } else { col_w };
                let col = if self.hot(&r) {
                    c.text
                } else if self.d.hushed(id) {
                    crate::tint::mix(c.muted, c.sidebar, 0.35)
                } else if flux {
                    c.faint
                } else {
                    c.muted
                };
                let (x, arrow, right) = if flux {
                    let arrow = r.right() - inset - w;
                    (r.x + inset, arrow, arrow - self.px(4.))
                } else {
                    (r.x + inset + step, r.x + inset, r.right() - inset)
                };
                self.mark_txt(cv, mark, Rect::new(arrow, r.y, w, r.h), col);
                self.txt(cv, &n, x, cy, right - x, Face::Small, col);
                self.hits.push(Hit { r: hit, act: Act::Collapse(id), alt: Some(Act::ChanMenu(id)) });
                continue;
            }
            let on = id == self.chan;
            let muted = self.d.hushed(id);
            let dim = crate::tint::mix(c.muted, c.sidebar, 0.35);
            let unread = self.d.lit(id) && !on;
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
            } else if muted && !self.hot(&r) {
                if flux && guild {
                    crate::tint::mix(c.faint, c.sidebar, 0.35)
                } else {
                    dim
                }
            } else if flux && guild {
                if self.hot(&r) {
                    c.text
                } else {
                    c.faint
                }
            } else {
                c.muted
            };
            if unread {
                if flux {
                    let b = self.px(8.);
                    let clip = cv.push_clip(list);
                    cv.rrect(Rect::new(area.x - b / 2, cy - b / 2, b, b), b / 2, c.bright);
                    cv.clip = clip;
                } else {
                    let b = self.px(14.0);
                    cv.fill(Rect::new(area.x, cy - b / 2, self.px(3.0), b), c.bright);
                }
            }
            let n = self.d.badge_mentions(id);
            let mut x = r.x + inset;
            let mut right = r.right() - inset;
            if n > 0 && !on {
                self.badge(cv, right, cy, n);
                right -= self.px(34.0);
            }
            if !on {
                right -= self.typing_view(cv, id, right, cy, list);
            }
            let there = if ch.is_voice() || ch.is_dm() { self.d.in_voice(id).len() } else { 0 };
            let count = match (ch.is_dm(), ch.user_limit) {
                (true, _) if there > 0 => "in a call".to_string(),
                _ if ch.kind == 13 => {
                    self.d.stages.get(&id).and_then(|s| s.topic.as_ref()).map_or("", |_| "live").to_string()
                }
                (false, 1..) => format!("{there}/{}", ch.user_limit),
                _ => String::new(),
            };
            if !count.is_empty() {
                let w = self.tw(&count, Face::Small);
                let tint = match (on, ch.is_dm() || ch.kind == 13) {
                    (true, _) => col,
                    (_, true) => c.accent,
                    _ => c.faint,
                };
                self.txt(cv, &count, right - w, cy, w, Face::Small, tint);
                right -= w + self.px(8.0);
            }
            let mut name = self.d.chan_name(id);
            if place == Place::Dms && self.d.pinned_dms.contains_key(&id) {
                let w = self.sign_w(Sign::PinnedChat);
                right -= w;
                self.sign(cv, Sign::PinnedChat, Rect::new(right, r.y, w, r.h), Face::Small, col);
            }
            if ch.is_dm() {
                let s = self.px(m.picture);
                let av = Rect::new(x, cy - s / 2, s, s);
                self.direct_picture(cv, &ch, av, &r, &name, if on { c.selected } else { c.sidebar });
                x += s + self.px(8.0);
            } else {
                if ch.is_thread() && place != Place::Favs {
                    x += step;
                }
                self.chan_mark(
                    cv,
                    &ch,
                    Rect::new(x, r.y, col_w, r.h),
                    if on || muted || flux && guild { col } else { c.faint },
                );
                x += step;
            }
            if place == Place::Favs {
                if let Some(f) = self.d.prefs.channels.iter().find(|f| f.channel == id && !f.nickname.is_empty()) {
                    name = f.nickname.clone();
                }
                if let Some(g) = self.d.guild(ch.guild_id).map(|g| g.name.clone()) {
                    let up = self.px(8.0);
                    self.txt(cv, &g, x, cy + up, right - x, Face::Small, if on { col } else { c.faint });
                    self.txt(cv, &name, x, cy - up, right - x, Face::Name, col);
                    self.hits.push(Hit { r: hit, act: Act::Open(id), alt: Some(Act::ChanMenu(id)) });
                    continue;
                }
            }
            let bot = ch.kind == 1 && ch.recipients.first().is_some_and(|u| u.bot);
            let room = if bot { right - x - self.px(38.0) } else { right - x };
            let face = if guild && !on && !unread { Face::Regular } else { Face::Name };
            let nw = self.txt(cv, &name, x, cy, room, face, col);
            if bot {
                let mut v = Vec::new();
                self.tag(&mut v, "BOT", x + nw + self.px(6.0), cy);
                self.parts_view(cv, &v, (0, 0), list, 0, 0);
            }
            let act = match ch.kind {
                998 if !ch.url.is_empty() => self.leads(false, &ch.url),
                998 => Act::Block,
                2 | 13 => Act::Voice(id),
                _ => Act::Open(id),
            };
            self.hits.push(Hit { r: hit, act, alt: Some(Act::ChanMenu(id)) });
        }
        if shown {
            self.lay.side_edges = edges;
        }
        self.lay.side_edges.draw(self, cv, list, false);
        cv.clip = old;
        self.bar_beside(cv, Pane::Channels, list, total, self.side_scroll);
        // Who is signed in.
        let me = self.d.me.clone();
        if flux {
            cv.boxed(user.union(&bars), self.px(t.shape.radius as f32 + 2.), line, c.border, c.input);
        }
        self.bars_view(cv, bars);
        if !flux || bars.h > 0 {
            cv.fill(Rect { h: line, ..user }, c.border);
        }
        let s = self.px(m.picture);
        let cy = user.y + user.h / 2;
        let av = Rect::new(user.x + if flux { self.px(14.) } else { edge }, cy - s / 2, s, s);
        self.avatar_in(cv, &av, av, &me, 0);
        self.mark_view(cv, av, self.mark_of(me.id), if flux { c.input } else { c.sidebar });
        let x = av.right() + self.px(8.0);
        let h = self.px(m.button);
        let mut right = if flux { user.right() - inset } else { area.right() - self.px(9.) };
        let sw = self.sign_w(Sign::Settings);
        let sr = Rect::new(right - sw, cy - self.px(m.button / 2.), sw, h);
        right = sr.x;
        let trouble = self.cfg.trouble.then(|| {
            let w = self.sign_w(Sign::Trouble);
            right -= w;
            Rect { x: right, w, ..sr }
        });
        if self.net.http.voice {
            let (mute, deaf) = (self.voice.muted || self.voice.deaf, self.voice.deaf);
            let mut tools = Vec::new();
            if self.my_part().is_none_or(|p| p == crate::stage::Part::Speaks) {
                tools.push((if mute { Sign::Unmute } else { Sign::Mute }, Act::Mute, mute));
            }
            tools.push((if deaf { Sign::Undeafen } else { Sign::Deafen }, Act::Deafen, deaf));
            let gap = self.px(4.);
            // Beside the wider list of nyxr the name keeps some room.
            let name = if flux { 0 } else { self.px(56.) };
            self.fit_tools(&mut tools, right - x - 2 * gap - name);
            for (sign, act, on) in tools.into_iter().rev() {
                let w = self.sign_w(sign);
                right -= w + gap;
                self.call_button(cv, Rect::new(right, cy - h / 2, w, h), sign, act, on);
            }
        }
        let r = Rect { w: right - user.x, ..user };
        self.hits.push(Hit { r, act: Act::FullProfile(me.id), alt: Some(Act::MeMenu) });
        self.beside_badge(cv, av);
        if let Some(r) = trouble {
            self.sign_button(cv, r, Sign::Trouble, Act::Trouble(crate::trouble::Do::Report));
        }
        // With words instead of icons, a narrow list has no room for a name.
        let w = (right - x - self.px(4.0)).max(0);
        let doing = self.my_status();
        let emoji = self.d.set.custom_status.symbol().filter(|_| !self.cfg.streamer);
        let up = if doing.is_empty() && emoji.is_none() { 0 } else { self.px(8.0) };
        self.txt(cv, me.display(), x, cy - up, w, Face::Name, c.text);
        let mut dx = 0;
        if let Some(e) = emoji.filter(|_| !flux || w >= self.px(16.)) {
            let side = self.px(16.0);
            self.pic(cv, Rect::new(x, cy, side, side), &self.emoji_req(&e, side), 0);
            dx = side + self.px(4.0);
        }
        self.txt(cv, &doing, x + dx, cy + self.px(8.0), w - dx, Face::Small, c.muted);
        self.sign_button(cv, sr, Sign::Settings, Act::Settings(crate::me::Page::Profile));
    }

    fn chat_view(&mut self, cv: &mut Canvas, chat: Rect, extension: i32) {
        let t = self.theme.clone();
        let c = &t.colors;
        self.area_msgs = Rect::default();
        self.area_ed = Rect::default();
        self.area_box = Rect::default();
        let area = Rect { w: chat.w + extension, ..chat };
        if self.chan == 0 {
            if self.d.guilds.is_empty() {
                let add = if self.cfg.icons { "+" } else { "add" };
                self.centre(cv, &format!("Use {add} to join or create a server."), area, Face::Ui, c.muted);
                return;
            }
            let find = self
                .cfg
                .keys
                .of(crate::keys::Cmd::Find)
                .filter(|_| !self.touch.on)
                .map(|k| format!(", or press {k} to find one"));
            let hint = format!("Pick a channel{}.", find.unwrap_or_default());
            self.centre(cv, &hint, area, Face::Ui, c.muted);
            return;
        }
        let m = self.metrics();
        let flux = self.fluxer();
        let hh = self.px(m.header);
        if flux {
            let rad = self.px((t.shape.radius + 6).min(14) as f32).min(hh / 2).min(area.w / 2);
            let corner = Rect::new(area.x, 0, rad, rad);
            let old = cv.push_clip(corner);
            cv.fill(corner, c.sidebar);
            cv.rrect(Rect { h: hh, ..area }, rad, c.bg);
            cv.clip = old;
        }
        let mut tool_hits = Vec::new();
        let ch = self.d.channels.get(&self.chan).cloned().unwrap_or_default();
        let name = self.d.chan_name(ch.id);
        let mut x = area.x + self.px(EDGE);
        // Icons have room around them. What shows of the last one ends at the edge.
        let end = area.right()
            - self.px(if flux {
                EDGE
            } else if self.cfg.icons {
                9.0
            } else {
                8.0
            });
        let about = self.d.stages.get(&ch.id).and_then(|s| s.topic.as_ref()).unwrap_or(&ch.topic).clone();
        let topic = if about.is_empty() {
            String::new()
        } else {
            text::plain(&self.cfg.display, &self.veil(&about), &|s| self.d.mention(s, ch.guild_id).0)
        };
        let mut right = end;
        let search = (Sign::Search, Act::Search, self.search.is_some());
        let mut tools = Vec::new();
        if !flux {
            tools.push(search.clone());
        }
        if self.can_follow(&ch) {
            tools.insert(0, (Sign::Follow, self.follow(ch.id), false));
        }
        if flux && ch.guild_id != 0 && (!ch.is_thread() || ch.member.is_some()) {
            // Threads keep notification choices with their membership actions.
            let action = if ch.is_thread() { Act::ChanMenu(ch.id) } else { Act::Levels(ch.id) };
            tools.push((Sign::Notifications, action, self.d.hushed(ch.id)));
        }
        if matches!(ch.kind, 0 | 5) && self.d.guild(ch.guild_id).is_some_and(|g| g.threads) {
            let on = matches!(&self.popup, Some(Popup::Threads(_)));
            tools.push((Sign::Threads, Act::Threads(ch.id, crate::threads::Tab::Active), on));
        }
        if ch.has_text() && !ch.is_forum() && self.cfg.display.translate {
            tools.push((Sign::TranslateChannel, Act::TranslateChannel(ch.id), self.auto_translated(ch.id)));
        }
        if !ch.is_forum() {
            tools.push((Sign::Pins, Act::Pins, matches!(self.popup, Some(Popup::Pins(_)))));
        }
        if flux && ch.kind != 999 && ch.has_text() && !ch.is_thread() {
            let saved = self.d.prefs.channels.iter().any(|f| f.channel == ch.id);
            tools.push((if saved { Sign::Unsave } else { Sign::Save }, Act::FavChan(ch.id), saved));
        }
        if ch.guild_id != 0 || ch.kind == 3 {
            tools.push((Sign::People, Act::People, self.cfg.people && self.search.is_none() && !self.mod_open()));
        }
        if self.d.moderates(ch.guild_id) {
            tools.push((Sign::Mods, Act::Mod(crate::modview::Do::Toggle), self.mod_open()));
        }
        let ours = self.voice.call.as_ref().is_some_and(|c| c.chan == ch.id);
        match ch.kind {
            _ if !self.net.http.voice => {}
            1..=3 | 13 if ours => tools.push((Sign::Leave, Act::Leave, true)),
            2 | 13 => tools.push((Sign::Join, Act::Join(ch.id), false)),
            1 | 3 if !self.d.in_voice(ch.id).is_empty() => tools.push((Sign::JoinCall, Act::Join(ch.id), false)),
            1 | 3 if ch.recipients.iter().any(|u| self.can_ring(ch.id, u.id)) => {
                tools.push((Sign::Call, Act::Call(ch.id), false))
            }
            _ => {}
        }
        if self.touch.on {
            if flux {
                tools.push(search);
            }
            self.phone_head(cv, area, &ch, &name, &topic, tools);
        } else {
            let gap = self.px(m.tool_gap);
            let room = end - x - self.px(62.);
            let mut search_w = 0;
            if flux {
                let inbox = (Sign::Inbox, Act::Inbox(crate::inbox::Do::Open), false);
                let own = self.cfg.inbox_buttons[1];
                let used: i32 = tools.iter().map(|t| self.sign_w(t.0) + gap).sum();
                let free = room - used - if own { self.sign_w(inbox.0) + gap } else { 0 };
                if free >= self.sign_w(Sign::Search) {
                    if self.search.is_none() {
                        search_w = (free - self.px(96.)).min(self.px(244.));
                    }
                    tools.push(search);
                } else {
                    // In a narrow header keep search ahead of the overflow menu.
                    tools.insert(0, search);
                }
                if own {
                    tools.push(inbox);
                }
            } else if self.cfg.inbox_buttons[1] {
                let open = matches!(&self.popup, Some(Popup::Inbox(i)) if !i.left);
                tools.push((Sign::Inbox, Act::Inbox(crate::inbox::Do::Open), open));
            }
            self.fit_spaced(&mut tools, room, gap);
            for (s, act, on) in tools.into_iter().rev() {
                if s == Sign::Search && search_w >= self.px(124.) {
                    let h = self.px(36.);
                    let r = Rect::new(right - search_w, (hh - h) / 2, search_w, h);
                    cv.rrect(r, self.px(12.), c.sidebar);
                    if self.hot(&r) {
                        cv.rrect(r, self.px(12.), c.hover);
                    }
                    let mut tx = r.x + self.px(12.);
                    if self.cfg.icons {
                        self.drawing(cv, Sign::Search, Rect { w: h, ..r }, self.px(16.), c.muted);
                        tx = r.x + h;
                    }
                    let label = if search_w >= self.px(180.) { "Search messages" } else { "Search" };
                    self.txt(cv, label, tx, hh / 2, r.right() - tx - self.px(8.), Face::Small, c.muted);
                    tool_hits.push(Hit { r, act, alt: None });
                    right = r.x - gap;
                    continue;
                }
                let (w, h) = (self.sign_w(s), self.px(m.button));
                let r = Rect::new(right - w, (hh - h) / 2, w, h);
                let hot = self.hot(&r);
                if hot {
                    cv.rrect(r, self.px(t.shape.radius as f32), c.hover);
                }
                let col = if on || hot { c.bright } else { c.muted };
                if flux && self.cfg.icons {
                    self.signs.push((r, Caption::Icon(s)));
                    self.drawing(cv, s, r, self.px(24.), col);
                } else {
                    self.sign(cv, s, r, Face::Small, col);
                }
                let alt = (s == Sign::TranslateChannel).then_some(Act::TranslateMenu);
                tool_hits.push(Hit { r, act, alt });
                right -= w + gap;
            }
            right -= self.px(10.0);
            if let Some(why) = self.offline.clone() {
                let s = format!("offline: {why}");
                let w = self.tw(&s, Face::Small).min((right - x - self.px(52.0)).max(0));
                self.txt(cv, &s, right - w, hh / 2, w, Face::Small, c.danger);
                right -= w + self.px(12.0);
            }
            if let Some(p) = self.d.channels.get(&ch.parent_id).filter(|_| ch.is_thread()) {
                let (m, s, id, sign) = (p.mark(), p.name.clone(), p.id, self.channel_sign(p));
                let side = self.px(16.);
                let step = if sign.is_some() { side + self.px(4.) } else { self.tw(m, Face::Name) };
                let r = Rect::new(x, 0, (step + self.tw(&s, Face::Name)).min((right - x) / 3), hh);
                let col = if self.hot(&r) { c.bright } else { c.muted };
                if let Some(sign) = sign {
                    self.drawing(cv, sign, Rect { w: side, ..r }, side.min(r.w).max(1), col);
                    self.txt(cv, &s, x + step, hh / 2, r.w - step, Face::Name, col);
                } else {
                    self.marked(cv, m, &s, r, col);
                }
                tool_hits.push(Hit { r, act: Act::Open(id), alt: Some(Act::ChanMenu(id)) });
                x = r.right() + self.px(8.0);
            }
            let nw = if flux && matches!(ch.kind, 1 | 3) {
                let s = self.px(m.picture).min((right - x).max(0));
                let av = Rect::new(x, (hh - s) / 2, s, s);
                if s > 0 {
                    self.direct_picture(cv, &ch, av, &av, &name, c.bg);
                }
                x += s + self.px(12.);
                self.txt(cv, &name, x, hh / 2, right - x, Face::Name, c.bright)
            } else if (right - x > self.px(68.) || self.cfg.icons && right - x >= self.px(40.)) && (flux || !ch.is_dm())
            {
                let w = self.px(if flux { 24. } else { m.icon });
                self.chan_mark(cv, &ch, Rect::new(x, 0, w, hh), c.muted);
                x += if flux { w + self.px(12.) } else { self.px(m.step) };
                // A long name must leave a way to open the full topic.
                let room = right - x;
                let reserved = if !flux && !topic.is_empty() && room >= self.px(148.) { self.px(76.) } else { 0 };
                self.txt(cv, &name, x, hh / 2, room - reserved, Face::Name, c.bright)
            } else {
                self.marked(cv, ch.mark(), &name, Rect::new(x, 0, right - x, hh), c.bright)
            };
            let mut tx = x + nw + self.px(if flux { 16. } else { 12. });
            for (_, s) in
                [(ch.archived(), "Closed"), (ch.locked(), "Locked")].into_iter().filter(|s| s.0 && ch.is_thread())
            {
                let w = self.tw(s, Face::Small) + self.px(14.);
                if right - tx > w {
                    let h = self.px(22.);
                    let r = Rect::new(tx, (hh - h) / 2, w, h);
                    cv.boxed(r, self.px(t.shape.radius as f32).min(h / 3), self.px(1.), c.border, c.raised);
                    self.centre(cv, s, r, Face::Small, c.muted);
                    tx += w + self.px(8.);
                }
            }
            if let Some((_, act)) = self.d.follow_item(ch.id) {
                let w = self.tw("Follow", Face::Small) + self.px(18.);
                if right - tx > w + self.px(12.) {
                    let h = self.px(26.);
                    let r = Rect::new(tx, (hh - h) / 2, w, h);
                    let rad = self.px(t.shape.radius as f32);
                    cv.boxed(r, rad, self.px(1.), c.border, if self.hot(&r) { c.hover } else { c.raised });
                    self.centre(cv, "Follow", r, Face::Small, c.bright);
                    tool_hits.push(Hit { r, act, alt: None });
                    tx += w + self.px(12.);
                }
            }
            if !topic.is_empty() && right - tx > self.px(if flux { 40. } else { 32. }) {
                let r = Rect::new(tx, 0, right - tx, hh);
                let col = if self.hot(&r) { c.bright } else { c.muted };
                // A dot divides it from the name.
                let d = self.px(4.);
                cv.rrect(Rect::new(tx, (hh - d) / 2, d, d), d / 2, c.faint);
                let step = d + self.px(10.);
                let r = Rect { x: tx + step, w: r.w - step, ..r };
                // Laid out once, unless names or times in it can change.
                let key = (self.veil(&about).into_owned(), ch.guild_id, col);
                let b = match self.lay.topic.take().filter(|k| k.0 == key) {
                    Some((_, b)) => b,
                    None => {
                        let runs = text::one_line(&self.cfg.display, &key.0);
                        self.rich(&runs, t.fonts.size * 0.86, col, 20_000, ch.guild_id, false)
                    }
                };
                let more = b.w > r.w;
                let dots = if more { self.tw("…", Face::Small) } else { 0 };
                let seen = Rect { w: (r.w - dots).max(0), ..r };
                let old = cv.push_clip(seen);
                let n = self.hits.len();
                self.block_view(cv, &b, col, Rect::new(r.x, (hh - b.h) / 2, b.w, b.h), (0, ch.guild_id), seen, &[]);
                cv.clip = old;
                if more {
                    self.txt(cv, "…", seen.right(), hh / 2, dots, Face::Small, col);
                }
                let same = |s: &Span| matches!(s, Span::Emoji(_) | Span::Link(_) | Span::External(_) | Span::Code);
                if b.spans.iter().all(same) {
                    self.lay.topic = Some((key, b));
                }
                tool_hits.push(Hit { r, act: Act::Topic, alt: Some(Act::ChanMenu(ch.id)) });
                // Its links and mentions work here too. What is hidden shows in the full text.
                let inside = self.hits.split_off(n);
                tool_hits.extend(inside.into_iter().filter(|h| !h.r.empty() && !matches!(h.act, Act::Spoiler(_))));
            }
            self.rule(cv, area.x, hh, area.w);
            self.hits.push(Hit { r: Rect::new(area.x, 0, area.w, hh), act: Act::Row, alt: Some(Act::ChanMenu(ch.id)) });
            self.hits.extend(tool_hits);
        }
        let area = chat;
        let mut below = hh + self.px(1.0);
        below += self.strips_view(cv, Rect::new(area.x, below, area.w, area.h - below));
        below += self.tabs_view(cv, Rect::new(area.x, below, area.w, area.h - below));
        below += self.watch_view(cv, Rect::new(area.x, below, area.w, area.h - below));
        if ch.is_forum() {
            let writing = self.forum.as_ref().is_some_and(|f| f.writing);
            // Drawn after the list, which may reach under it.
            self.forum_view(cv, Rect::new(area.x, below, area.w, area.h - below));
            if writing {
                let top = self.composer(cv, area);
                let top = self.post_head(cv, area, top);
                if let Some(p) = &mut self.film {
                    p.bottom = top;
                }
                let top = self.composer(cv, area);
                self.complete_view(cv, area, top);
                self.format_bar(cv, area);
            }
            return;
        }

        let top = self.composer(cv, area);
        if let Some(p) = &mut self.film {
            p.bottom = top;
        }
        let list = Rect::new(area.x, below, area.w, (top - below).max(0));
        self.messages_view(cv, list);
        self.complete_view(cv, area, top);
        self.format_bar(cv, area);
    }

    /// A channel's sign and name on one line. Gives their width.
    fn marked(&mut self, cv: &mut Canvas, sign: &str, name: &str, r: Rect, col: Color) -> i32 {
        let w = self.tw(sign, Face::Name);
        self.mark_txt(cv, sign, Rect::new(r.x, r.y, w, r.h), col);
        w + self.txt(cv, name, r.x + w, r.y + r.h / 2, r.w - w, Face::Name, col)
    }

    /// Draws the composer at the bottom and returns where it starts.
    fn composer(&mut self, cv: &mut Canvas, area: Rect) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let m = self.metrics();
        let flux = self.fluxer();
        let pad = self.px(if flux { m.inset } else { EDGE });
        let phone = self.touch.on;
        // What is said about typing and waiting stands above the box, not under it.
        let above = flux || phone;
        let foot = self.px(24.0);
        let btn = self.px(if phone {
            48.
        } else if flux {
            40.
        } else {
            36.
        });
        let pad = if phone { self.px(8.) } else { pad };
        let floor = self.px(if phone { 6. } else { m.inset });
        let bottom = area.bottom() - if above { floor } else { foot };
        let rad = self.px(t.shape.radius as f32 + if flux { 2. } else { 0. });
        let inner = self.px(8.);
        if let Some(why) = self.why_silenced(self.chan) {
            let left = self.d.quiet_until(self.chan) - crate::now();
            self.hush = (left > 0).then(|| Instant::now() + Duration::from_secs(left as u64 + 1));
            if flux {
                let why = if self.d.silenced(self.chan) == Some(crate::admin::Silence::Denied) {
                    if self.d.channels.get(&self.chan).is_some_and(|c| c.archived()) {
                        "This thread is closed."
                    } else {
                        "You can't send messages in this channel."
                    }
                } else {
                    &why
                };
                let lh = self.ed.with_buffer(|b| b.metrics().line_height as i32);
                let h = (lh + 2 * inner).max(self.px(m.composer));
                let r = Rect::new(area.x + pad, bottom - h, area.w - 2 * pad, h);
                cv.boxed(r, rad, self.px(t.shape.border as f32), crate::tint::mix(c.border, c.bg, 0.45), c.input);
                let cy = r.y + h / 2;
                let mut x = r.x + 2 * inner;
                if self.cfg.icons && r.w >= self.px(220.) {
                    let add = Rect::new(area.x + self.px(EDGE), cy - btn / 2, btn, btn);
                    self.drawing(cv, Sign::Plus, add, self.px(18.), c.faint);
                    x = area.x + self.px(m.text + 4.);
                }
                self.txt(cv, why, x, cy, r.right() - inner - x, Face::Msg, c.faint);
                return r.y - foot;
            }
            let r = Rect::new(area.x + pad, bottom - btn, area.w - 2 * pad, btn);
            cv.boxed(r, rad, self.px(t.shape.border as f32), c.border, c.bg);
            self.txt(cv, &why, r.x + self.px(12.0), r.y + btn / 2, r.w - self.px(24.0), Face::Ui, c.muted);
            return r.y - self.px(8.0);
        }
        self.hush = None;
        if self.picking() {
            let h = self.px(42.0);
            let r = Rect::new(area.x + pad, area.bottom() - foot - h, area.w - 2 * pad, h);
            self.pick_bar(cv, r);
            return r.y - self.px(8.0);
        }
        if self.recorder.is_some() {
            let h = self.px(52.0);
            let r = Rect::new(area.x + pad, area.bottom() - foot - h, area.w - 2 * pad, h);
            self.record_view(cv, r);
            return r.y - self.px(8.0);
        }
        let small = self.px(if phone { 2. } else { 4. });
        // What is written stands below what was written.
        let ex = if phone { area.x + pad + btn } else { area.x + self.px(m.text) };
        let ex = if flux && !phone {
            ex.min((area.right() - pad - inner - self.px(40.)).max(area.x + pad + inner))
        } else {
            ex
        };
        let (iw, gw) = (self.px(if phone { 44.0 } else { 32.0 }), self.px(40.0));
        // The microphone makes way for what is written, but keeps the rest where it is.
        let voice = self.can_record();
        let mic = voice && self.files.is_empty() && self.ed_text.is_empty() && self.editing.is_none();
        // All three tabs are also available from the emoji button.
        let room = area.right() - pad - inner - ex;
        // With fingers there is a button to send with, where the microphone is until then.
        let tight = room - if voice || phone || self.cfg.display.translate { iw + small } else { 0 };
        let compact = phone || tight - 2 * iw - gw - 3 * small < self.px(72.0);
        let translates = self.cfg.display.translate
            && !self.ed_text.is_empty()
            && (!compact || phone && tight - 2 * (iw + small) >= self.px(72.));
        let separate = !phone && (tight - iw - small < self.px(48.0) || flux && ex < area.x + self.px(m.text));
        let ew = if separate {
            room
        } else {
            let tools = if compact { iw + small } else { 2 * iw + gw + 3 * small };
            (if mic || phone || translates { tight } else { room })
                - tools
                - if phone && translates { iw + small } else { 0 }
        };
        let changed = self.ed.with_buffer(|b| b.size().0 != Some(ew.max(40) as f32));
        if changed {
            self.ed.with_buffer_mut(|b| b.set_size(Some(ew.max(40) as f32), None));
            self.ed.shape_as_needed(&mut self.fonts.fs, false);
        }
        let (lines, lh) =
            self.ed.with_buffer(|b| (b.layout_runs().count().max(1) as i32, b.metrics().line_height as i32));
        let ctx_h = self.px(if phone {
            48.
        } else if flux {
            40.
        } else {
            30.
        });
        let has_ctx = self.reply.is_some() || self.editing.is_some();
        let files_w = area.w - 2 * pad - 2 * inner;
        let files_h = self.strip_height(files_w);
        let extra = if has_ctx { ctx_h } else { 0 } + files_h;
        // Leave the title and at least one line of chat above a long draft.
        let controls = if separate { btn } else { 0 };
        let space = area.h - self.px(m.header + 48.) - foot - floor - extra - controls - 2 * inner;
        let shown = lines.min((space / lh.max(1)).clamp(1, 9));
        let box_h = (shown * lh + 2 * inner).max(self.px(m.composer));
        let height = box_h + extra + controls;
        let outer = Rect::new(area.x + pad, bottom - height, area.w - 2 * pad, height);
        cv.boxed(outer, rad, self.px(t.shape.border as f32), c.border, c.input);
        let mut y = outer.y;
        let tx = outer.x + inner + self.px(4.0);
        if has_ctx {
            let (mut x, cy, mut end) = (tx, y + ctx_h / 2, outer.right() - self.px(if phone { 48. } else { 40. }));
            if let Some(crate::reply::Reply::Mention { on, .. }) = self.reply {
                let w = self.tw("@ Off", Face::Ui).max(self.tw("@ On", Face::Ui)) + self.px(12.0);
                let r = Rect::new(end - w, y + self.px(3.0), w, ctx_h - self.px(6.0));
                self.button(cv, r, if on { "@ On" } else { "@ Off" }, Act::ReplyMention(false), on);
                end = r.x - self.px(6.0);
            }
            let of = self.reply.and_then(|r| self.log().msgs.iter().find(|m| m.id == r.id()).cloned());
            let what = if self.reply.is_some() { "Replying to" } else { "Editing your message" };
            x += self.txt(cv, what, x, cy, end - x, Face::Small, c.muted) + self.px(8.0);
            if let Some(m) = of {
                let guild = self.guild_of(self.chan);
                let (who, col, said) = self.quoted(&m, guild);
                let s = self.px(16.0);
                self.avatar(cv, Rect::new(x, cy - s / 2, s, s), &m.author, guild);
                x += s + self.px(6.0);
                let tint = col.map_or(c.text, |r| t.readable(r));
                x += self.txt(cv, &who, x, cy, end - x, Face::Small, tint) + self.px(8.0);
                if end - x > self.px(30.0) {
                    self.txt(cv, &said, x, cy, end - x, Face::Small, c.muted);
                }
                self.on(Rect::new(tx, y, end - tx, ctx_h), Act::Jump(m.id));
            }
            let one = self.px(1.0);
            cv.fill(Rect::new(outer.x + inner, y + ctx_h - one, outer.w - 2 * inner, one), c.border);
            let k = self.px(if phone { 44. } else { 24. });
            let r = Rect::new(outer.right() - k - small, y + (ctx_h - k) / 2, k, k);
            self.cross(cv, r, Act::CancelCtx);
            y += ctx_h;
        }
        self.strip_view(cv, (outer.x + inner, y), files_w);
        y += files_h;
        // On the last line of what is written.
        let by = if separate {
            outer.bottom() - btn
        } else {
            outer.bottom() - (lh + 2 * inner).max(self.px(m.composer)) / 2 - btn / 2
        };
        let polls = self.can_poll(self.chan);
        if polls || self.d.can_attach(self.chan) {
            let ax = if flux && !phone { area.x + self.px(EDGE) } else { outer.x };
            let r = Rect::new(ax + small, by + small, btn - 2 * small, btn - 2 * small);
            let (sign, act) = match polls {
                true => (Sign::Plus, Act::Poll(crate::polls::PollAct::Plus)),
                false => (Sign::Attach, Act::Attach),
            };
            self.sign_button(cv, r, sign, act);
        }
        let mut bx = outer.right() - small;
        if phone && !mic {
            bx -= iw;
            let r = Rect::new(bx, by + small, iw, btn - 2 * small);
            let ready = !self.ed_text.is_empty() || !self.files.is_empty();
            self.button(cv, r, "", Act::SendIt, false);
            self.drawing(cv, Sign::Send, r, self.px(22.0), if ready { c.accent } else { c.faint });
            bx -= small;
        } else if phone {
            // The microphone stands at the very end.
            bx -= iw + small;
        }
        for (s, tab) in [(Some(Sign::Emoji), Tab::Emoji), (None, Tab::Gifs), (Some(Sign::Saved), Tab::Favs)] {
            if tab == Tab::Gifs && !self.net.http.gifs {
                continue;
            }
            if compact && tab != Tab::Emoji {
                break;
            }
            let w = if s.is_some() { iw } else { gw };
            bx -= w;
            let r = Rect::new(bx, by + small, w, btn - 2 * small);
            bx -= small;
            match s {
                Some(s) => self.sign_button(cv, r, s, Act::Picker(tab, None)),
                None => self.button(cv, r, "GIF", Act::Picker(tab, None), false),
            }
        }

        if mic {
            let mx = if phone { outer.right() - small - iw } else { bx - iw };
            let r = Rect::new(mx, by + small, iw, btn - 2 * small);
            self.sign_button(cv, r, Sign::Record, Act::Record(crate::audio::Record::Start));
        } else if translates {
            let r = Rect::new(bx - iw, by + small, iw, btn - 2 * small);
            self.sign_button(cv, r, Sign::TranslateDraft, Act::TranslateDraft);
            if let Some(h) = self.hits.last_mut().filter(|h| matches!(h.act, Act::TranslateDraft)) {
                h.alt = Some(Act::DraftLangMenu);
            }
        }

        let vis = Rect::new(ex, y + (box_h - shown * lh) / 2, ew, shown * lh);
        let (_, cur_y) = self.ed.cursor_position().unwrap_or((0, 0));
        // The cursor's line comes into view when it moves, not while someone scrolls.
        let seen = (self.ed.cursor(), self.ed_text.len(), ew, shown);
        if std::mem::replace(&mut self.ed_seen, seen) != seen {
            self.ed_scroll = self.ed_scroll.clamp((cur_y - (shown - 1) * lh) as f32, cur_y as f32);
        }
        self.ed_scroll = self.ed_scroll.clamp(0.0, ((lines - shown) * lh) as f32);
        let off = self.ed_scroll as i32;
        self.area_ed = Rect::new(vis.x, vis.y - off, vis.w, lines * lh);
        self.area_box = Rect::new(outer.x, vis.y, outer.w, vis.h);
        let old = cv.push_clip(vis);
        if self.ed_text.is_empty() {
            let open = self.d.channels.get(&self.chan).filter(|c| c.is_thread());
            let s = if self.in_forum() {
                "What do you want to say?".into()
            } else if open.is_some_and(|c| c.archived()) {
                let post = open.and_then(|c| self.d.parent(c)).is_some_and(|p| p.is_forum());
                let what = if post { "post" } else { "thread" };
                format!("This {what} is closed. Sending a message will open it again.")
            } else {
                let prefix = match self.d.channels.get(&self.chan).filter(|_| flux) {
                    Some(ch) if ch.guild_id != 0 => "#",
                    Some(ch) if ch.kind == 1 => "@",
                    _ => "",
                };
                format!("Message {prefix}{}", self.d.chan_name(self.chan))
            };
            // Beside the cursor, not under it.
            self.txt(cv, &s, ex + small, vis.y + lh / 2, ew - small, Face::Msg, c.faint);
        }
        let typing = !self.search.as_ref().is_some_and(|s| s.focus)
            && !self.forum.as_ref().is_some_and(|f| f.id == self.chan && f.in_title);
        let keys = !self.touch.on || self.touch.typing;
        let caret = keys && self.focused && self.popup.is_none() && typing && !self.mod_held();
        self.draft_view(cv, (ex, vis.y - off), caret);
        cv.clip = old;
        // All of the box takes a click, not only the lines in it.
        let r = Rect::new(ex - inner / 2, y, ew + inner / 2, box_h);
        self.hits.push(Hit { r, act: Act::Editor(0, 0), alt: Some(Act::TextMenu) });
        self.chip_hits((ex, vis.y - off), vis);

        let guild = self.guild_of(self.chan);
        let who = self.typing.iter().filter(|t| t.0 == self.chan && self.d.users.contains_key(&t.1));
        let who: Vec<(String, Color)> = who
            .map(|t| {
                let col =
                    self.d.guild(guild).and_then(|g| g.color_of(t.1)).map(|r| self.theme.readable(r)).unwrap_or(c.text);
                (self.d.user_name(t.1, guild), col)
            })
            .collect();
        let status_y = if above { outer.y - foot } else { area.bottom() - foot };
        let footer = Rect::new(outer.x + small, status_y, outer.w - 2 * small, foot);
        let mid = if above { status_y + foot / 2 } else { area.bottom() - foot / 2 };
        self.lay.draft = vis.union(&footer);
        // What is on the left ends before what is on the right.
        let mut end = self.count_view(cv, footer);
        self.slow_at = Rect::default();
        self.slow_shown = crate::compose::wait_text(self.slow_left(self.chan));
        if let Some((s, waits)) = self.slow_words(self.chan) {
            let col = if waits { c.accent } else { c.faint };
            let w = self.tw(&s, Face::Small).min((end - footer.x).max(0));
            self.txt(cv, &s, end - w, mid, w, Face::Small, col);
            end -= w + inner;
            self.slow_at = Rect::new(outer.x, status_y, outer.w, foot);
        }
        // Everyone in the colour of their role.
        let mut line: Vec<(String, Color)> = Vec::new();
        match who.len() {
            0 => {}
            n @ 1..=3 => {
                for (i, p) in who.into_iter().enumerate() {
                    if i > 0 {
                        line.push((if i + 1 == n { " and " } else { ", " }.into(), c.muted));
                    }
                    line.push(p);
                }
                line.push((if n == 1 { " is typing" } else { " are typing" }.into(), c.muted));
            }
            _ => line.push(("Several people are typing".into(), c.muted)),
        }
        let mut x = outer.x + self.px(4.0);
        for (s, col) in line {
            x += self.txt(cv, &s, x, mid, (end - x).max(0), Face::Small, col);
        }
        if above {
            status_y
        } else {
            outer.y - self.px(8.0)
        }
    }

    /// Text being written, with its selection and cursor.
    pub fn draw_editor(&mut self, cv: &mut Canvas, ed: &Editor<'static>, at: (i32, i32), caret: bool) {
        self.draw_part(cv, ed, at, caret, &|_| true);
    }

    /// The same, but only the letters whose tag `show` lets through.
    pub(crate) fn draw_part(
        &mut self,
        cv: &mut Canvas,
        ed: &Editor<'static>,
        at: (i32, i32),
        caret: bool,
        show: &dyn Fn(usize) -> bool,
    ) {
        let c = self.theme.colors.clone();
        let lh = ed.with_buffer(|b| b.metrics().line_height as i32);
        if let Some((a, b)) = ed.selection_bounds() {
            ed.with_buffer(|buf| {
                for run in buf.layout_runs() {
                    for (x, w) in text::marked(&run, a, b) {
                        let r = Rect::new(at.0 + x as i32, at.1 + run.line_top as i32, w.ceil() as i32, lh);
                        cv.fill(r, with_alpha(c.accent, 90));
                    }
                }
            });
        }
        let fonts = &mut self.fonts;
        ed.with_buffer(|b| fonts.draw(cv, b, at.0, at.1, c.bright, show));
        if caret {
            let (cx, cy) = ed.cursor_position().unwrap_or((0, 0));
            let cursor = Rect::new(at.0 + cx, at.1 + cy, self.px(2.0), lh);
            #[cfg(any(windows, target_os = "macos", test))]
            {
                self.ime.caret = Some(cursor);
            }
            cv.fill(cursor, c.accent);
        }
    }

    fn complete_view(&mut self, cv: &mut Canvas, area: Rect, bottom: i32) {
        let Some(comp) = &self.comp else { return };
        if comp.mentions {
            return self.names_view(cv, area, bottom);
        }
        let items = comp.items.clone();
        let sel = comp.sel;
        let stickers = comp.stickers;
        let t = self.theme.clone();
        let c = &t.colors;
        let rh = self.target_height(28.);
        let p = self.px(4.);
        let total = items.len() as i32 * rh;
        let h =
            if self.touch.on { (total + 2 * p).min((bottom - area.y).max(rh + 2 * p)) } else { total + self.px(8.) };
        let w = self.px(320.0).min(area.w - 2 * self.px(EDGE));
        let r = Rect::new(area.x + self.px(EDGE), bottom - h, w, h);
        let view = r.inset(p);
        let scroll = if self.touch.on { comp.scroll.clamp(0., (total - view.h).max(0) as f32) } else { 0. };
        if let Some(comp) = self.comp.as_mut().filter(|_| self.touch.on) {
            comp.area = r;
            comp.scroll = scroll;
        }
        self.panel(cv, r);
        let old = cv.push_clip(if self.touch.on { view } else { cv.clip });
        for (i, item) in items.into_iter().enumerate() {
            let (s, e) = (item.label, item.emoji);
            let row = Rect::new(
                r.x + self.px(4.0),
                r.y + self.px(4.0) + i as i32 * rh - scroll as i32,
                r.w - self.px(8.0),
                rh,
            );
            let on = i == sel;
            if on || self.hot(&row) {
                cv.rrect(row, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
            }
            let mut x = row.x + self.px(8.0);
            if let Some(e) = e {
                let s = self.px(20.0);
                let req = if stickers { self.sticker_req(&e, s) } else { self.emoji_req(&e, s) };
                self.pic(cv, Rect::new(x, row.y + (rh - s) / 2, s, s), &req, 0);
                x += s + self.px(8.0);
            }
            let col = if on { c.selected_text } else { c.text };
            self.txt(cv, &s, x, row.y + rh / 2, row.right() - x, Face::Ui, col);
            self.on(if self.touch.on { row.intersect(&view) } else { row }, Act::Complete(i));
        }
        cv.clip = old;
    }

    /// A floating surface that keeps clicks from reaching what is below.
    pub fn panel(&mut self, cv: &mut Canvas, r: Rect) {
        self.popup_covers(cv, r);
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

    // The last button can wrap, so a change of permissions can change the height.
    fn reaction_button(&self, m: &Message) -> bool {
        self.fluxer() && !m.reactions.is_empty() && self.may_react(m)
    }

    fn flags(&mut self, log: &Log, i: usize) -> u8 {
        let m = &log.msgs[i];
        let mut f = if self.reaction_button(m) { ADD_REACTION } else { 0 };
        let Some(p) = i.checked_sub(1).map(|i| &log.msgs[i]) else { return f | HEAD | DAY };
        let (a, b) = (unix_secs(p.id), unix_secs(m.id));
        if a.div_euclid(900) != b.div_euclid(900) && self.lay.local_day(a) != self.lay.local_day(b) {
            f |= DAY | HEAD;
        }
        if log.mark != 0 && p.id <= log.mark && m.id > log.mark {
            f |= NEW | HEAD;
        }
        let plain = |k: u8| !system::is(k);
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

    /// When a message came, with its day unless that is clear without it.
    pub(crate) fn stamped(&self, at: i64) -> String {
        if !self.fluxer() && crate::local(at).0 == self.lay.day {
            return self.cfg.display.clock(at);
        }
        self.cfg.display.by_name(at, self.lay.day)
    }

    fn height(&mut self, log: &Log, i: usize, width: i32) -> i32 {
        let m = &log.msgs[i];
        let f = self.flags(log, i);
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
        let f = self.flags(log, i);
        let frame = self.imgs.frame;
        if m.poll.is_some() && self.poll_outdated(m.id) {
            self.lay.forget(m.id);
        }
        if let Some(l) = self.lay.lays.get_mut(&m.id) {
            if l.0 == f {
                l.2 = frame;
                return;
            }
        }
        let l = self.lay_message(m, f, width);
        let times = l.parts.iter().filter_map(|p| match &p.k {
            Pk::Text(b, _) | Pk::Cell(b, ..) => Some(&b.spans),
            _ => None,
        });
        if let Some(next) = times
            .flatten()
            .filter_map(|s| match s {
                Span::Time(_, next) if *next > 0 => Some(*next),
                _ => None,
            })
            .min()
        {
            self.lay.changes.insert(m.id, next);
        }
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
        // Messages being sent sit under the newest one.
        let foot = self.pending_height(chan);
        let before = log.scroll;
        let anchor = log.anchor.take().filter(|a| a.2 == log.scroll && log.scroll > 0.0);
        if let Some((j, offset)) = self.lay.jump.take() {
            if let Some(i) = log.msgs.iter().position(|m| m.id == j) {
                let below: i32 = (i..log.msgs.len()).map(|k| self.height(&log, k, area.w)).sum();
                let above = offset.map_or(area.h / 2, |y| area.h - pad - foot - y);
                log.scroll = (below - above).max(0) as f32;
            }
        } else if let Some((i, offset)) =
            anchor.and_then(|(id, offset, _)| log.msgs.binary_search_by_key(&id, |m| m.id).ok().map(|i| (i, offset)))
        {
            // Content below the reader may have grown, shrunk or gone away.
            let below: i32 = (i..log.msgs.len()).map(|k| self.height(&log, k, area.w)).sum();
            log.scroll = (below + offset + pad + foot - area.h).max(0) as f32 + log.scroll.fract();
        } else {
            for id in std::mem::take(&mut log.grew) {
                if let Ok(i) = log.msgs.binary_search_by_key(&id, |m| m.id) {
                    log.scroll += self.height(&log, i, area.w) as f32;
                }
            }
        }
        log.grew.clear();
        // Clamp at the top of the loaded history.
        if log.scroll > 0.0 {
            let mut y = area.bottom() - pad - foot + log.scroll as i32;
            for i in (0..log.msgs.len()).rev() {
                y -= self.height(&log, i, area.w);
                if y <= area.y + pad {
                    break;
                }
                if i == 0 {
                    log.scroll = (log.scroll - (y - area.y - pad) as f32).max(0.0);
                    if self.gliding() && self.popup.is_none() && !log.more {
                        self.stop_wheel();
                    }
                }
            }
        }
        let newest = log.msgs.last().map_or(0, |m| m.id);
        let still = log.scroll == 0.0 && !log.newer;
        self.chat_moves(chan, newest, foot, still, |a, was| {
            let i = log.msgs.iter().position(|m| m.id == was)?;
            Some((i + 1..log.msgs.len()).map(|k| a.height(&log, k, area.w)).sum())
        });
        let bottom = area.bottom() - pad - foot + log.scroll as i32;
        self.new_seen(&mut log, area, bottom);
        // Keep the bottom anchored and scroll posts under the edge of the banner.
        let inset = self.new_bar(cv, &log, area);
        self.area_msgs = Rect { y: area.y + inset, h: area.h - inset, ..area };
        cv.push_clip(self.area_msgs);
        let down = foot - self.motion.rise as i32;
        let mut y = area.bottom() - pad - down + log.scroll as i32;
        let mut top_seen = log.msgs.is_empty();
        let mut reading = None;
        let mut bar = None;
        // A parked chat must first catch up with edits, deletions and blocks.
        let translate = self.auto_translated(chan)
            && log.old.is_none()
            && self.offline.is_none()
            && !self.voice.hidden
            && self.reading_chat()
            && self.popup.is_none();
        let mut shown = Vec::new();
        self.bar = self.bar.filter(|b| b.1 == before && log.msgs.iter().any(|m| m.id == b.0));
        for i in (0..log.msgs.len()).rev() {
            let h = self.height(&log, i, area.w);
            y -= h;
            // The reading position must not move when the unread banner appears.
            if y < area.bottom() && y + h > area.y {
                if log.scroll > 0.0 && self.motion.rise == 0.0 {
                    log.anchor = Some((log.msgs[i].id, y - area.y, log.scroll));
                }
                if !still {
                    reading = Some((log.msgs[i].id, y - area.y));
                }
            }
            if y < area.bottom() && y + h > self.area_msgs.y {
                self.layout(&log, i, area.w);
                if translate {
                    let lay = &self.lay.lays[&log.msgs[i].id].1;
                    if !lay.parts.iter().any(|p| matches!(p.act, Some(Act::ShowMore(_)))) {
                        shown.push(i);
                    }
                }
                let r = Rect::new(area.x, y, area.w, h);
                if self.message_view(cv, &log.msgs[i], r, &t) {
                    bar = Some((i, r));
                }
                let drag = self.reply_drag(log.msgs[i].id);
                if drag > 0 {
                    self.reply_swipe(cv, r, drag);
                }
            }
            if y < area.y - self.px(500.0) {
                break;
            }
            top_seen = i == 0;
        }
        self.translate_shown(shown.iter().map(|&i| log.msgs[i].id).collect());
        for i in shown {
            self.translate_quietly(&log.msgs[i]);
        }
        if log.loaded && !log.loading {
            self.remember_reading(reading);
        }
        // Last, because it sticks out over the message above.
        self.bar = bar.map(|(i, r)| {
            let at = self.message_bar(cv, &log.msgs[i], r, &t);
            (log.msgs[i].id, log.scroll, at)
        });
        let fy = area.bottom() - pad - down + log.scroll as i32 + self.px(6.0);
        let text = self.metrics().text;
        self.pending_view(cv, chan, area.x + self.px(text), fy, area.w - self.px(text + EDGE));
        let need = top_seen && log.more && !log.loading && log.error.is_none();
        let oldest = log.msgs.first().map_or(0, |m| m.id);
        let fresh = log.newer && !log.loading && log.error.is_none() && log.scroll < area.h as f32;
        if let Some(at) = log.error {
            let w = self.px(210.0).min(area.w);
            let h = self.px(32.0);
            let y = match at {
                At::Before(_) => self.area_msgs.y + self.px(8.0),
                At::After(_) => area.bottom() - h - self.px(8.0),
                _ => area.y + (area.h - h) / 2,
            };
            let r = Rect::new(area.x + (area.w - w) / 2, y, w, h);
            cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
            self.button(cv, r, "Retry loading messages", Act::RetryHistory, false);
        } else if log.msgs.is_empty() {
            let s = match self.d.silenced(chan) {
                _ if log.loading => "Loading",
                Some(_) => "No messages yet. Check back later.",
                None => "Write the first message below.",
            };
            self.centre(cv, s, area, Face::Ui, c.muted);
        }
        if log.scroll > area.h as f32 || log.newer {
            let w = self.px(150.0);
            let h = self.px(if self.touch.on { 44. } else { 32. });
            let r = Rect::new(area.right() - w - self.px(EDGE), area.bottom() - h - self.px(8.), w, h);
            cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
            self.button(cv, r, "Jump to latest", Act::Bottom, false);
        }
        self.chat_fade(cv, area);
        self.chat_bar(cv, &log, area, foot + 2 * pad);
        // Repaint the banner too when a scroll reaches the first unread post.
        self.area_msgs = area;
        cv.clip = old;
        self.logs.insert(chan, log);
        if need && oldest != 0 {
            self.load(At::Before(oldest));
        } else if fresh && newest != 0 {
            self.load(At::After(newest));
        }
    }

    /// How far up the loaded history goes. What hasn't been on screen yet counts as if
    /// it were as high as the rest.
    fn chat_bar(&mut self, cv: &mut Canvas, log: &Log, area: Rect, around: i32) {
        let known = log.msgs.iter().filter_map(|m| self.lay.heights.get(&m.id).map(|h| h.1));
        let (n, sum) = known.fold((0, 0), |(n, sum), h| (n + 1, sum + h));
        if n > 0 {
            let total = (i64::from(sum) * log.msgs.len() as i64 / n) as i32 + around;
            let above = ((total - area.h) as f32 - log.scroll).max(0.0);
            self.bar_beside(cv, Pane::Chat, area, total, above);
        }
    }

    /// Notes when the first new message has been on screen.
    fn new_seen(&mut self, log: &mut Log, area: Rect, bottom: i32) {
        let Some(i) = log.msgs.iter().position(|m| m.id > log.mark).filter(|_| !log.told) else { return };
        if i == 0 && log.more {
            return;
        }
        let mut y = bottom;
        for k in (i..log.msgs.len()).rev() {
            y -= self.height(log, k, area.w);
            if y < area.y {
                return;
            }
        }
        log.told = y < area.bottom();
    }

    /// Says how much is new further up, and leads there.
    fn new_bar(&mut self, cv: &mut Canvas, log: &Log, area: Rect) -> i32 {
        if log.told || log.mark == 0 {
            return 0;
        }
        let mut news = log.msgs.iter().filter(|m| m.id > log.mark);
        let Some(first) = news.next() else { return 0 };
        let n = 1 + news.count();
        let whole = first.id != log.msgs[0].id || !log.more;
        let over = if log.newer { "More than " } else { "" };
        let what = if n == 1 { "message" } else { "messages" };
        // Only a full history knows the number and where it starts.
        let (s, to) = if whole {
            let t = unix_secs(first.id);
            let when = self.cfg.display.when(t);
            (format!("{over}{n} new {what} since {when}"), first.id)
        } else {
            (format!("More than {n} new {what}"), log.mark)
        };
        let t = self.theme.clone();
        let c = &t.colors;
        // From one side to the other: messages would be cut off beside a narrower one.
        let r = Rect { h: self.target_height(30.0).min(area.h / 2), ..area };
        cv.fill(r, crate::tint::over(c.bg, with_alpha(c.danger, 34)));
        let line = self.px(1.0);
        cv.fill(Rect::new(r.x, r.bottom() - line, r.w, line), c.danger);
        let pad = self.px(EDGE);
        let mut end = r.right() - pad;
        let read = "Mark as read";
        let w = self.tw(read, Face::Small) + self.px(16.0);
        if r.w - 2 * pad - w >= self.tw(&s, Face::Ui) {
            let b = Rect::new(r.right() - w - pad / 2, r.y, w, r.h);
            end = b.x;
            let col = if self.hot(&b) { c.bright } else { c.text };
            self.centre(cv, read, b, Face::Small, col);
            self.on(b, Act::ReadHere);
        }
        let to_new = Rect { w: end - r.x, ..r };
        let col = if self.hot(&to_new) { c.bright } else { c.text };
        self.txt(cv, &s, r.x + pad, r.y + r.h / 2, end - r.x - pad, Face::Ui, col);
        self.on(to_new, Act::ToNew(to));
        r.h
    }

    /// Draws a message. Says whether the pointer is on it.
    fn message_view(&mut self, cv: &mut Canvas, m: &Message, r: Rect, t: &Rc<Theme>) -> bool {
        let c = &t.colors;
        let clip = r.intersect(&self.area_msgs);
        self.hits.push(Hit { r: clip, act: Act::Row, alt: Some(Act::MsgMenu(m.id)) });
        let whole = r;
        let r = self.under_line(m.id, r);
        // The bar above must not steal hover from the row it belongs to.
        let mut hot = self.hot(&r.intersect(&clip));
        if let Some((id, _, at)) = self.bar {
            let (x, y) = self.mouse;
            if at.contains(x, y) && !self.cover.contains(x, y) && !self.haul.moves() {
                hot = id == m.id;
            }
        }
        // Nor do the buttons over what is being written let anything through.
        let below = self.format_at.contains(self.mouse.0, self.mouse.1);
        let hot = hot && self.popup.is_none() && !self.selecting() && !below;
        let pinged = self.d.calls_me(m);
        if pinged {
            // Not the colour of the mention itself, which has to stand out on it.
            cv.fill(r, with_alpha(c.highlight, 26));
            cv.fill(Rect::new(r.x, r.y, self.px(3.0), r.h), c.highlight);
        }
        if self.flash.is_some_and(|f| f.0 == m.id) {
            cv.fill(r, with_alpha(c.accent, 50));
        }
        if self.reply.is_some_and(|r| r.id() == m.id) {
            cv.fill(r, with_alpha(c.accent, 24));
            cv.fill(Rect::new(r.x, r.y, self.px(2.0), r.h), c.accent);
        }
        if hot {
            // The colour of a mention stays under the pointer.
            cv.fill(r, if pinged { with_alpha(c.highlight, 14) } else { c.hover });
        }
        if self.picked(m.id) {
            cv.fill(r, with_alpha(c.accent, 40));
        }
        let r = whole;
        self.poll_seen(m);
        if let Some(&next) = self.lay.changes.get(&m.id) {
            let at = std::time::UNIX_EPOCH + Duration::from_secs(next as u64);
            let wake = Instant::now() + at.duration_since(std::time::SystemTime::now()).unwrap_or_default();
            self.minute = Some(self.minute.map_or(wake, |t| t.min(wake)));
        }
        let Some((f, lay, used)) = self.lay.lays.remove(&m.id) else { return false };
        let guild = self.guild_of(m.channel_id);
        let area = self.area_msgs;
        if hot && self.fluxer() && f & HEAD == 0 && !self.cfg.display.compact && !self.picking() {
            let at = unix_secs(m.id);
            let when = self.cfg.display.clock(at);
            let w = self.px(self.metrics().text - 6.);
            let clock = Rect::new(r.x, r.y, w, self.px(self.metrics().name * self.cfg.size(Sz::Text)).min(r.h));
            if self.tw(&when, Face::MsgSmall) <= w {
                self.centre(cv, &when, clock, Face::MsgSmall, c.faint);
            }
            self.signs.push((clock.intersect(&area), Caption::Time(at)));
        }
        self.lively = hot;
        self.parts_view(cv, &lay.parts, (r.x, r.y), area, m.id, guild);
        self.lively = false;
        self.lay.lays.insert(m.id, (f, lay, used));
        if self.picking() {
            self.pick_view(cv, m.id, r);
            return false;
        }
        hot
    }

    fn divider(&self, flags: u8) -> i32 {
        if flags & (DAY | NEW) == 0 {
            0
        } else if self.fluxer() && flags & DAY == 0 {
            self.px(16.)
        } else {
            self.px(self.metrics().divider)
        }
    }

    /// A message without the line above it that says which day it is.
    fn under_line(&self, id: Id, r: Rect) -> Rect {
        let f = self.lay.lays.get(&id).map_or(0, |l| l.0);
        let line = self.divider(f);
        // The same room above the picture as below it.
        let h = line
            + if f & HEAD != 0 {
                self.px((self.cfg.display.gap(self.theme.shape.message_gap) - 4.0).max(0.0))
            } else {
                0
            };
        Rect::new(r.x, r.y + h, r.w, r.h - h)
    }

    /// What can be done with the message under the pointer.
    fn message_bar(&mut self, cv: &mut Canvas, m: &Message, r: Rect, t: &Rc<Theme>) -> Rect {
        let c = &t.colors;
        {
            let r = self.under_line(m.id, r);
            let (bw, bh) = (self.px(if self.cfg.icons { 32.0 } else { 52.0 }), self.px(self.metrics().button));
            let mut acts = Vec::new();
            if self.shift && self.may_delete(m) {
                acts.push((Sign::Delete, Act::Delete(m.id)));
            }
            match self.translate_here_item(m) {
                Some((_, a @ Act::Untranslate(_))) => acts.push((Sign::Untranslate, a)),
                Some((_, a)) => acts.push((Sign::Translate, a)),
                None => {}
            }
            let react = self.may_react(m);
            if react {
                acts.push((Sign::React, Act::Picker(Tab::Emoji, Some(m.id))));
            }
            if !self.system_dm(m.channel_id)
                && self.d.silenced(m.channel_id).is_none()
                && !matches!(m.kind, 18 | 21 | 99)
            {
                acts.push((Sign::Reply, Act::Reply(m.id)));
            }
            acts.push((Sign::More, Act::MsgMenu(m.id)));
            // All but Delete are also in More. Never put invisible buttons over the rail.
            let room = r.w - self.px(EDGE);
            if acts.len() as i32 * bw > room {
                acts.retain(|(s, _)| !matches!(s, Sign::Translate | Sign::Untranslate));
            }
            if acts.len() as i32 * bw > room {
                acts.retain(|(s, _)| *s != Sign::React);
            }
            if acts.len() as i32 * bw > room {
                acts.retain(|(s, _)| *s != Sign::Reply);
            }
            if self.fluxer() && acts.len() as i32 * bw > room {
                acts.retain(|(s, _)| *s != Sign::Delete);
            }
            let n = acts.len() as i32;
            // A translation may have grown under a button that is still in use.
            let held = self.bar.filter(|b| b.0 == m.id && b.2.contains(self.mouse.0, self.mouse.1));
            let y = held.map_or(r.y - bh / 2, |b| b.2.y);
            let y = y.min(self.area_msgs.bottom() - bh).max(self.area_msgs.y + self.px(2.0));
            let x = r.right() - self.px(EDGE) - n * bw;
            let cell = self.px(32.0);
            let room = (x - r.x - self.px(EDGE)) / cell;
            let quick = if react && self.cfg.quick_reactions && room > 0 {
                self.quick_reactions(room.min(3) as usize)
            } else {
                Vec::new()
            };
            let extra = quick.len() as i32 * cell;
            let bar = Rect::new(x - extra, y, n * bw + extra, bh);
            cv.boxed(bar, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
            for (i, e) in quick.into_iter().enumerate() {
                self.quick_button(cv, Rect::new(bar.x + i as i32 * cell, y, cell, bh), m.id, e);
            }
            for (i, (s, a)) in acts.into_iter().enumerate() {
                self.sign_button(cv, Rect::new(x + i as i32 * bw, y, bw, bh), s, a);
            }
            bar
        }
    }

    /// What a right click on something in a message opens. `msg` is 0 outside of messages.
    pub fn menu_of(&self, msg: Id) -> Option<Act> {
        self.listed.clone().or((msg != 0).then_some(Act::MsgMenu(msg)))
    }

    /// Until when a file can be had, in a line below it.
    fn expiry(&mut self, out: &mut Vec<Part>, a: &Attachment, x: i32, y: i32, w: i32) -> i32 {
        let Some(at) = iso_secs(&a.expires_at) else { return y };
        let r = Rect::new(x, y + self.px(3.0), w, self.px(18.0));
        let words = if at > crate::now() { "Expires on" } else { "Expired on" };
        let k = Pk::Label(format!("{words} {}", crate::date(at)), Face::Small, self.theme.colors.muted);
        out.push(Part { r, k, act: None });
        r.bottom()
    }

    /// Draws laid out parts at an offset. `msg` is 0 outside of messages.
    fn parts_view(&mut self, cv: &mut Canvas, parts: &[Part], at: (i32, i32), area: Rect, msg: Id, guild: Id) {
        let c = self.theme.colors.clone();
        let alt = self.menu_of(msg);
        // In a list of what was found nothing is selected.
        let text = msg != 0 && self.listed.is_none();
        for (n, p) in parts.iter().enumerate() {
            let pr = Rect::new(at.0 + p.r.x, at.1 + p.r.y, p.r.w, p.r.h);
            match &p.k {
                Pk::Box(b, bg, rad) => {
                    cv.boxed(pr, *rad, self.px(1.0), *b, *bg);
                    if p.act.is_some() && self.hot(&pr.intersect(&area)) && (msg == 0 || self.popup.is_none()) {
                        cv.rrect(pr, *rad, c.hover);
                    }
                }
                Pk::Pic(req, rad) => {
                    let film = match &p.act {
                        Some(Act::Film(url, _)) => Some(url),
                        Some(Act::Clip(z)) => Some(&z.proxy),
                        _ => None,
                    };
                    if let Some(url) = film {
                        if self.film_view(cv, pr, area, Some(url), alt.clone()) {
                            continue;
                        }
                    }
                    if !self.pic(cv, pr, req, *rad) {
                        cv.rrect(pr, *rad, c.raised);
                        if pr.w > self.px(80.0) && film.is_none() && !matches!(p.act, Some(Act::Play(_))) {
                            self.centre(cv, "Preview unavailable", pr, Face::Small, c.muted);
                        }
                    }
                    // Asked of the picture itself: only a part of the window may be painted.
                    let moves = self.cfg.animate && self.imgs.anim(req.key()).is_some();
                    if let (Some(Act::Clip(z)), true) = (&p.act, moves) {
                        self.hits.push(Hit { r: pr.intersect(&area), act: Act::Zoom(z.clone()), alt: alt.clone() });
                        continue;
                    }
                    let starts = matches!(p.act, Some(Act::Play(_) | Act::Out(crate::links::Way { play: true, .. })));
                    if film.is_some() || starts {
                        let b = self.px(40.0).min(pr.w).min(pr.h);
                        let button = Rect::new(pr.x + (pr.w - b) / 2, pr.y + (pr.h - b) / 2, b, b);
                        cv.rrect(button, b / 2, c.bg);
                        self.sign(cv, Sign::PlayAudio, button, Face::Small, c.bright);
                    }
                }
                Pk::Avatar(u) => self.avatar(cv, pr, u, guild),
                Pk::Bend(col) => cv.bend(pr, self.px(7.0), self.px(2.0), *col),
                Pk::Here(m, under) => self.standing_view(cv, pr, *m, *under),
                Pk::Icon(url, name, id) => {
                    let rad = self.px(self.theme.shape.radius as f32);
                    self.icon(cv, pr, url.clone(), name, *id, rad)
                }
                Pk::AddReaction => {
                    let hit = pr.intersect(&area);
                    let hot = self.hot(&hit);
                    if hot {
                        cv.rrect(pr, self.px(8.), c.hover);
                    }
                    let col = if hot { c.bright } else { c.faint };
                    if self.cfg.icons {
                        let side = self.px(20. * self.cfg.size(Sz::Reactions));
                        self.drawing(cv, Sign::React, pr, side, col);
                        self.signs.push((hit, Caption::Icon(Sign::React)));
                    } else {
                        self.centre(cv, "React", pr, Face::Small, col);
                    }
                }
                Pk::CopyCode => {
                    let col = if self.hot(&pr) { c.bright } else { c.muted };
                    self.sign(cv, Sign::CopyCode, pr, Face::Small, col);
                }
                Pk::Clock(label, secs) => {
                    self.txt(cv, label, pr.x, pr.y + pr.h / 2, pr.w, Face::MsgSmall, c.muted);
                    self.signs.push((pr.intersect(&area), Caption::Time(*secs)));
                }
                Pk::Label(s, face, col) => {
                    self.txt(cv, s, pr.x, pr.y + pr.h / 2, pr.w, *face, *col);
                    if matches!(p.act, Some(Act::Profile(_))) && self.hot(&pr.intersect(&area)) {
                        cv.fill(Rect::new(pr.x, pr.bottom() - self.px(2.0), pr.w, self.px(1.0)), *col);
                    }
                    if p.act.as_ref().is_some_and(|a| crate::links::address(a).is_some()) {
                        self.signs.push((pr.intersect(&area), Caption::Link));
                    }
                }
                Pk::Emoji(s) => self.fonts.emoji_in(cv, s, pr, c.text),
                Pk::Centre(s, face, col) => self.centre(cv, s, pr, *face, *col),
                Pk::LoadText(id, url) => {
                    if !pr.intersect(&area).empty() && msg != 0 {
                        self.fetch_text(msg, *id, url);
                    }
                }
                Pk::Audio(clip) => self.audio_view(cv, pr, area, clip, msg),
                Pk::Invite(code) => self.invite_card(cv, pr, code, area),
                Pk::Gift(code) => self.gift_card(cv, pr, code, area),
                Pk::Text(b, col) | Pk::Cell(b, col, _) => {
                    let mut sel = Vec::new();
                    if text {
                        self.texts.push((pr, msg, n));
                        sel = self.selected_boxes(b, msg, n);
                    }
                    self.block_view(cv, b, *col, pr, (msg, guild), area, &sel)
                }
                Pk::Pane(b, col, file, tall) => {
                    let most = ((b.w - pr.w).max(0), if *tall { b.h - pr.h } else { 0 });
                    let (dx, dy) = self.file_text.hold(msg, *file, most);
                    let seen = pr.intersect(&area);
                    if most != (0, 0) {
                        self.panes.push((seen, msg, *file, most));
                    }
                    let mut sel = Vec::new();
                    if text {
                        self.texts.push((pr, msg, n));
                        sel = self.selected_boxes(b, msg, n);
                    }
                    let old = cv.push_clip(pr);
                    let whole = Rect::new(pr.x - dx, pr.y - dy, b.w, b.h);
                    self.block_view(cv, b, *col, whole, (msg, guild), seen, &sel);
                    cv.clip = old;
                    self.pane_bars(cv, b, pr, (msg, *file), *tall);
                }
                Pk::Press(sign, caption) => {
                    let seen = pr.intersect(&area);
                    let hot = self.hot(&seen) && (msg == 0 || self.popup.is_none());
                    if hot {
                        cv.rrect(pr, self.px(self.theme.shape.radius as f32), c.hover);
                    }
                    let had = self.signs.len();
                    self.sign(cv, *sign, pr, Face::Small, if hot { c.bright } else { c.muted });
                    self.signs.truncate(had);
                    self.signs.push((seen, *caption));
                }
                Pk::Mark(b, col) => {
                    let own = self.hits.len();
                    self.block_view(cv, b, *col, pr, (msg, guild), area, &[]);
                    // An emoji here is part of what it is on: a reaction, or an answer of a poll.
                    let own = self.hits.split_off(own);
                    let card = |h: &Hit| matches!(h.act, Act::Express(express::Do::Card(_)));
                    self.hits.extend(own.into_iter().filter(|h| !card(h)));
                }
                Pk::Star(_) | Pk::Fetch(..) => {}
                Pk::Hover(rad) => {
                    if self.hot(&pr.intersect(&area)) && (msg == 0 || self.popup.is_none()) {
                        cv.rrect(pr, *rad, c.hover);
                    }
                }
                Pk::Button(s, _) if matches!(p.act, Some(Act::ShowMore(_))) => {
                    let hot = self.hot(&pr.intersect(&area));
                    self.txt(cv, s, pr.x, pr.y + pr.h / 2, pr.w, Face::Ui, if hot { c.bright } else { c.accent });
                }
                Pk::Tool(sign, s) => {
                    let rad = self.px(self.theme.shape.radius as f32);
                    let hot = self.hot(&pr.intersect(&area)) && self.popup.is_none();
                    cv.boxed(pr, rad, self.px(1.0), c.border, c.raised);
                    if hot {
                        cv.rrect(pr, rad, c.hover);
                    }
                    let col = if hot { c.bright } else { c.text };
                    let side = self.px(18.0);
                    let mut tx = pr.x + self.px(10.0);
                    if self.cfg.icons {
                        let x = if s.is_empty() { pr.x + (pr.w - side) / 2 } else { tx };
                        self.drawing(cv, *sign, Rect::new(x, pr.y, side, pr.h), side, col);
                        tx += side + self.px(6.0);
                    }
                    if s.is_empty() {
                        self.signs.push((pr.intersect(&area), Caption::Icon(*sign)));
                    } else {
                        self.txt(cv, s, tx, pr.y + pr.h / 2, pr.right() - tx, Face::Small, col);
                    }
                }
                Pk::Sign(s, col) => self.drawing(cv, *s, pr, pr.w.min(pr.h), *col),
                Pk::Shot(conn, around) => {
                    if let Some(why) = self.shot_view(cv, pr, conn) {
                        self.centre(cv, why, pr, Face::Small, c.muted);
                    }
                    cv.corners(pr, self.px(self.theme.shape.radius as f32), *around);
                    self.live_mark(cv, pr, conn);
                    if p.act.is_some() && self.hot(&pr.intersect(&area)) {
                        cv.rrect(pr, self.px(self.theme.shape.radius as f32), c.hover);
                    }
                }
                Pk::Count(b, col, size, emoji) => match self.rolled(msg, emoji) {
                    None => self.block_view(cv, b, *col, pr, (msg, guild), area, &[]),
                    Some((was, part, up)) => {
                        // The old number leaves the way the new one comes from.
                        let far = self.px(20.0);
                        let way = if up { 1 } else { -1 };
                        let off = (far as f32 * part) as i32;
                        let seen = Rect::new(
                            pr.x - self.px(8.0),
                            pr.y - self.px(2.0),
                            pr.w + self.px(16.0),
                            pr.h + self.px(4.0),
                        );
                        let old = cv.push_clip(seen.intersect(&area));
                        self.fonts.draw(cv, &b.buf, pr.x, pr.y + way * (far - off), *col, &|_| true);
                        if was > 0 {
                            let st = if self.fluxer() { text::BOLD } else { 0 };
                            let gone = self.styled_text(&was.to_string(), *size, *col, st);
                            self.fonts
                                .draw(cv, &gone.buf, pr.x + (pr.w - gone.w) / 2, pr.y - way * off, *col, &|_| true);
                        }
                        cv.clip = old;
                    }
                },
                Pk::Button(s, strong) => {
                    let n = self.hits.len();
                    self.button(cv, pr, s, Act::Block, *strong);
                    self.hits.truncate(n);
                }
            }
            if let Some(a) = &p.act {
                let alt = match a {
                    Act::Profile(u) | Act::FullProfile(u) => Some(Act::PersonMenu(*u, guild)),
                    Act::React(m, e) => Some(Act::Express(express::Do::Reaction(*m, e.clone()))),
                    Act::Express(express::Do::Card(p)) if msg != 0 && self.listed.is_none() => {
                        Some(Act::Express(express::Do::InMessage(msg, p.clone())))
                    }
                    _ => alt.clone(),
                };
                self.hits.push(Hit { r: pr.intersect(&area), act: a.clone(), alt });
            }
            if let Pk::Star(k) = &p.k {
                self.star_view(cv, k, pr, area, msg);
            }
            if let Pk::Fetch(url, name) = &p.k {
                self.fetch_view(cv, (url, name), pr, area, msg);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn block_view(
        &mut self,
        cv: &mut Canvas,
        b: &TextBlock,
        col: Color,
        r: Rect,
        (msg, guild): (Id, Id),
        area: Rect,
        selected: &[Rect],
    ) {
        let t = self.theme.clone();
        let c = &t.colors;
        let shown = self.revealed.contains(&msg);
        // An unknown one may be a thread that can be asked for.
        let guild_threads = self.d.guild(self.guild_of(self.chan)).is_some_and(|g| g.threads);
        let rects = text::span_rects(b, r.x, r.y);
        for (i, sr) in &rects {
            let act = match b.spans[*i].visible(shown) {
                Span::External(u) => Some(Act::Out(crate::links::Way { url: u.clone(), play: false })),
                Span::Link(u) => Some(self.leads(!b.veiled.contains(i), u)),
                Span::Jump(u) => Some(Act::Url(u.clone())),
                Span::Channel(c) if self.d.channels.contains_key(c) || guild_threads => Some(Act::Open(*c)),
                Span::User(u) | Span::Tap(Tap::Person(u)) => Some(Act::Profile(*u)),
                Span::Tap(Tap::Message(c, m)) => Some(Act::Goto(*c, *m)),
                Span::Tap(Tap::Thread(t)) if self.d.channels.contains_key(t) || guild_threads => Some(Act::Open(*t)),
                Span::Tap(Tap::Pins) => Some(Act::Pins),
                Span::Spoiler if !shown => Some(Act::Spoiler(msg)),
                Span::Emoji(e) if msg != 0 => Some(Act::Express(express::Do::Card(express::Piece::emoji(e)))),
                _ => None,
            };
            let to = sr.intersect(&area);
            match b.spans[*i].visible(shown) {
                Span::Time(secs, _) => {
                    self.signs.push((to, Caption::Time(*secs)));
                    cv.fill(*sr, c.code_bg);
                }
                Span::When(secs) => self.signs.push((to, Caption::Time(*secs))),
                Span::Edited(secs) => self.signs.push((to, Caption::Edited(*secs))),
                Span::Code => cv.fill(*sr, c.code_bg),
                Span::User(_) | Span::Role(_) | Span::Everyone | Span::Channel(_) | Span::Jump(_) => {
                    cv.fill(*sr, c.mention_bg)
                }
                Span::Spoiler => cv.fill(*sr, if shown { c.raised } else { c.faint }),
                Span::Link(_) | Span::External(_) | Span::Tap(_) if self.cfg.display.underline || self.hot(sr) => {
                    cv.fill(Rect::new(sr.x, sr.bottom() - self.px(3.0), sr.w, self.px(1.0)), c.link)
                }
                _ => {}
            }
            if act.as_ref().is_some_and(|a| crate::links::address(a).is_some()) {
                self.signs.push((to, Caption::Link));
            }
            if let Some(a) = act {
                let alt = match a {
                    Act::Profile(u) => Some(Act::PersonMenu(u, guild)),
                    Act::Express(express::Do::Card(ref p)) if self.listed.is_none() => {
                        Some(Act::Express(express::Do::InMessage(msg, p.clone())))
                    }
                    _ => self.menu_of(msg),
                };
                self.hits.push(Hit { r: sr.intersect(&area), act: a, alt });
            }
        }
        if msg != 0 && self.lively {
            self.emoji_hits(b, r, msg, area);
        }
        // Over the background of code and mentions, which would hide it.
        for s in selected {
            cv.fill(Rect::new(r.x + s.x, r.y + s.y, s.w, s.h), with_alpha(c.accent, 90));
        }
        let hidden = |meta: usize| {
            meta > 0 && matches!(b.spans[meta - 1].visible(shown), Span::Emoji(_))
                || meta > 0 && !shown && b.spans[meta - 1].visible(shown) == &Span::Spoiler
        };
        self.fonts.draw(cv, &b.buf, r.x, r.y, col, &|meta| !hidden(meta));
        for (i, sr) in rects {
            if let Span::Emoji(e) = b.spans[i].visible(shown) {
                let s = (sr.w - self.px(2.0)).min(sr.h).max(8);
                let pr = Rect::new(sr.x + (sr.w - s) / 2, sr.y + (sr.h - s) / 2, s, s);
                let req = self.emoji_req(e, s);
                if !self.pic(cv, pr, &req, 0) {
                    self.txt(cv, "?", pr.x, pr.y + s / 2, s, Face::Ui, c.muted);
                }
            }
        }
        if b.spans.iter().any(|s| matches!(s.visible(shown), Span::Emoji(_))) {
            // A line through the words goes over the pictures among them as well.
            let kept = |meta: usize| shown || meta == 0 || b.spans[meta - 1].visible(shown) != &Span::Spoiler;
            text::strikes(cv, &b.buf, r.x, r.y, col, &kept);
        }
    }

    /// Ordinary emoji are letters of the text. They can be pressed like any other.
    fn emoji_hits(&mut self, b: &TextBlock, r: Rect, msg: Id, area: Rect) {
        let mut found = Vec::new();
        for run in b.buf.layout_runs().filter(|run| !run.text.is_ascii()) {
            for g in run.glyphs.iter().filter(|g| g.metadata == 0) {
                let Some(e) = run.text.get(g.start..g.end).filter(|s| !s.is_ascii()).and_then(emojis::get) else {
                    continue;
                };
                let at =
                    Rect::new(r.x + g.x as i32, r.y + run.line_top as i32, g.w.ceil() as i32, run.line_height as i32);
                found.push((at, Emoji { name: e.as_str().into(), ..Default::default() }));
            }
        }
        for (at, e) in found {
            let p = express::Piece::emoji(&e);
            let alt = match self.listed {
                Some(_) => self.menu_of(msg),
                None => Some(Act::Express(express::Do::InMessage(msg, p.clone()))),
            };
            self.hits.push(Hit { r: at.intersect(&area), act: Act::Express(express::Do::Card(p)), alt });
        }
    }

    /// One unwrapped piece of text at an exact pixel size.
    pub(crate) fn plain_text(&mut self, s: &str, size: f32, col: Color) -> TextBlock {
        self.styled_text(s, size, col, 0)
    }

    fn styled_text(&mut self, s: &str, size: f32, col: Color, st: u8) -> TextBlock {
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
            tint: [col; 4],
            emoji: size,
            uni: 1.0,
        };
        let runs = [Run { text: s.into(), st, span: None }];
        self.fonts.layout(&runs, &look, 4000, &|_| (String::new(), None))
    }

    pub fn rich(&mut self, runs: &[Run], size: f32, col: Color, w: i32, guild: Id, big: bool) -> TextBlock {
        self.rich_lines(runs, size, col, w, guild, big, 1.45)
    }

    /// The same, with lines so many times as tall as the letters.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rich_lines(
        &mut self,
        runs: &[Run],
        size: f32,
        col: Color,
        w: i32,
        guild: Id,
        big: bool,
        tall: f32,
    ) -> TextBlock {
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
            line: if big { emoji * 1.15 } else { (size * tall).round() },
            uni: if big { 1.0 } else { k },
            color: col,
            link: c.link,
            mention: c.mention,
            code_color: c.code_text,
            tint: [c.code_keyword, c.code_string, c.code_number, c.code_comment],
            emoji: emoji + 2.0 * self.scale,
        };
        let d = &self.d;
        self.fonts.layout(runs, &look, w, &|s| {
            if matches!(s, Span::Edited(_)) {
                return (String::new(), Some(c.muted));
            }
            let (name, col) = d.mention(s, guild);
            (name, col.map(|r| t.readable(r)))
        })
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
        message: Option<(Id, Option<Run>)>,
    ) -> i32 {
        let (id, tail) = message.unwrap_or_default();
        let fold = id != 0 && self.cfg.display.fold && !self.lay.expanded.contains(&id);
        let limit = if self.fluxer() { long::DESKTOP_LINES } else { long::LINES };
        let start = y;
        let t = self.theme.clone();
        let c = &t.colors;
        let mut blocks = text::parse_with(&self.cfg.display, &self.veil(src));
        let big = tail.is_none() && text::only_emoji(&blocks);
        if let Some(run) = tail {
            match blocks.last_mut() {
                Some(b) if b.kind == Kind::Para => b.runs.push(run),
                _ => blocks.push(text::Block { kind: Kind::Small, gap: 0, runs: vec![run] }),
            }
        }
        let line = self.px(t.fonts.size * self.cfg.size(Sz::Text) * 1.45).max(1);
        let rem = t.fonts.size * self.cfg.size(Sz::Text);
        let mut last: Option<Kind> = None;
        for b in &blocks {
            let end = y;
            y += self.px(rem * room_between(last, b.kind)) + i32::from(b.gap) * line;
            last = Some(b.kind);
            let room = limit - (y - start) / line;
            if fold && room <= 0 {
                // Not below the empty lines, of which there can be many.
                return self.more_button(out, id, x, end, w);
            }
            let base = t.fonts.size;
            let indent = self.px(rem) + self.px(2.0);
            let (size, tall, col, dx) = match b.kind {
                Kind::Head(n) => (base * [1.375, 1.25, 1.125, 1.0][(n.max(1) as usize - 1).min(3)], 1.25, c.bright, 0),
                Kind::Small => (base * 0.8125, 1.375, c.muted, 0),
                Kind::Quote => (base, 1.45, c.muted, indent),
                Kind::Alert(_) => (base, 1.45, c.text, indent),
                Kind::Item(_) | Kind::Table(_) => {
                    let at = Rect::new(x, y, w, 0);
                    let left = (fold && self.fluxer()).then_some(room);
                    let (end, cut) = match b.kind {
                        Kind::Item(depth) => self.list_item(out, &b.runs, depth, at, guild, left),
                        Kind::Table(head) => self.table_row(out, &b.runs, head, at, guild, left),
                        _ => unreachable!(),
                    };
                    if cut {
                        return self.more_button(out, id, x, end, w);
                    }
                    y = end;
                    continue;
                }
                Kind::Code => (base * 0.84, 1.4, c.code_text, self.px(12.0)),
                Kind::Para => (base, 1.45, c.text, 0),
            };
            let copy = if b.kind == Kind::Code
                && !b.runs.iter().any(|r| matches!(r.span, Some(Span::Hidden(_) | Span::Spoiler)))
            {
                self.sign_w(Sign::CopyCode).min((w - 2 * dx) / 2).max(0)
            } else {
                0
            };
            let mut tb = self.rich_lines(&b.runs, size, col, w - 2 * dx - copy, guild, big, tall);
            let cut = fold && self.fold_text(&mut tb, room, b.kind == Kind::Code);
            let (tw, th) = (tb.w, tb.h);
            match b.kind {
                Kind::Code => {
                    let p = self.px(12.0);
                    let gap = self.px(4.0);
                    let r = Rect::new(x, y, w.min((tw + 2 * dx + copy).max(self.px(120.0))), th + 2 * p);
                    out.push(Part { r, k: Pk::Box(c.border, c.code_bg, self.px(t.shape.radius as f32)), act: None });
                    out.push(Part { r: Rect::new(x + dx, r.y + p, tw, th), k: Pk::Text(tb, col), act: None });
                    if copy > 0 {
                        let code: String = b.runs.iter().map(|r| r.text.as_str()).collect();
                        let button =
                            Rect::new(r.right() - copy - gap, r.y + gap, copy, self.px(28.0).min(r.h - 2 * gap));
                        out.push(Part {
                            r: button,
                            k: Pk::CopyCode,
                            act: Some(Act::CopyCode(text::clean(&code).as_ref().into())),
                        });
                    }
                    y = r.bottom();
                }
                Kind::Quote | Kind::Alert(_) => {
                    // The bar reaches a little past the words.
                    let p = self.px(rem * 0.25);
                    let wide = self.px(4.0);
                    let bar = Rect::new(x, y, wide, th + 2 * p);
                    let tint = match b.kind {
                        Kind::Alert(true) => c.danger,
                        Kind::Alert(_) => c.accent,
                        _ => c.faint,
                    };
                    let rad = if t.shape.radius > 0 { wide / 2 } else { 0 };
                    out.push(Part { r: bar, k: Pk::Box(tint, tint, rad), act: None });
                    out.push(Part { r: Rect::new(x + dx, y + p, tw, th), k: Pk::Text(tb, col), act: None });
                    y += th + 2 * p;
                }
                _ => {
                    out.push(Part { r: Rect::new(x, y, tw, th), k: Pk::Text(tb, col), act: None });
                    y += th;
                }
            }
            if cut {
                return self.more_button(out, id, x, y, w);
            }
        }
        y
    }

    /// Puts a star on the picture that was just laid out, if there is one.
    fn star(&self, out: &mut Vec<Part>, from: usize, keep: impl FnOnce() -> Keep) {
        let big = |p: &&Part| {
            matches!((&p.k, &p.act), (Pk::Pic(..), Some(Act::Zoom(_) | Act::Film(..) | Act::Clip(_) | Act::Play(_))))
                && p.r.w >= self.px(90.0)
                && p.r.h >= self.px(44.0)
        };
        if let Some(r) = out[from..].iter().rev().find(big).map(|p| p.r) {
            out.push(Part { r, k: Pk::Star(Box::new(keep())), act: None });
        }
    }

    fn star_view(&mut self, cv: &mut Canvas, k: &Keep, pic: Rect, area: Rect, msg: Id) {
        if self.popup.is_some() || !self.hot(&pic.intersect(&area)) {
            return;
        }
        self.kept_ask();
        let t = self.theme.clone();
        let c = &t.colors;
        let (n, gap) = (self.px(30.0), self.px(6.0));
        let r = Rect::new(pic.right() - n - gap, pic.y + gap, n, n);
        let saved = self.stars.find(k).is_some();
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
        let col = match (saved, self.hot(&r)) {
            (true, _) => c.accent,
            (_, true) => c.bright,
            _ => c.muted,
        };
        self.sign(cv, if saved { Sign::Unsave } else { Sign::Save }, r, Face::Ui, col);
        let alt = self.menu_of(msg);
        self.hits.push(Hit { r: r.intersect(&area), act: Act::Star(Box::new(k.clone())), alt });
    }

    /// The button that saves a film, left of the star.
    fn fetch_view(&mut self, cv: &mut Canvas, (url, name): (&str, &str), pic: Rect, area: Rect, msg: Id) {
        if self.popup.is_some() && self.listed.is_none() || !self.hot(&pic.intersect(&area)) {
            return;
        }
        let t = self.theme.clone();
        let c = &t.colors;
        let (n, gap) = (self.px(30.0), self.px(6.0));
        let r = Rect::new(pic.right() - 2 * (n + gap), pic.y + gap, n, n);
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
        let col = if self.hot(&r) { c.bright } else { c.muted };
        self.sign(cv, Sign::Download, r, Face::Ui, col);
        let (act, alt) = (Act::Save(url.into(), name.into()), self.menu_of(msg));
        self.hits.push(Hit { r: r.intersect(&area), act, alt });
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
        let anim = gif || is_anim(m);
        let r = Rect::new(x, y, mw, mh);
        let (pw, ph) = if anim { crate::images::lively(mw as u32, mh as u32) } else { (mw as u32, mh as u32) };
        let clip = video && anim && is_film(m);
        let req = if clip {
            ImgReq::film(&m.proxy_url, pw, ph)
        } else {
            let anim = anim && !video;
            ImgReq { url: sized(&m.proxy_url, pw, anim), w: pw, h: ph, animate: anim }
        };
        let act = if clip {
            Act::Clip(Box::new(Zoom { film: true, preview: Some(req.key()), ..Zoom::picture(m, open, true) }))
        } else if video {
            if is_film(m) && (open == m.url || open == m.proxy_url) {
                Act::Film(m.proxy_url.clone(), open.into())
            } else {
                self.original(open, &m.proxy_url, true)
            }
        } else {
            let z = Zoom {
                preview: Some(self.still_picture(&req).as_ref().unwrap_or(&req).key()),
                ..Zoom::picture(m, open, gif)
            };
            Act::Zoom(Box::new(z))
        };
        out.push(Part { r, k: Pk::Pic(req, self.px(t.shape.radius as f32)), act: Some(act) });
        y + mh + self.px(6.0)
    }

    fn embed(&mut self, out: &mut Vec<Part>, e: &Embed, group: &embeds::Gallery, at: Rect, guild: Id) -> i32 {
        let (x, y, w) = (at.x, at.y, at.w);
        let t = self.theme.clone();
        let c = &t.colors;
        // Fluxer could not read a picture that has no size, so there is
        // nothing to show for it.
        let usable = |m: &Option<Media>| m.as_ref().filter(|m| embeds::usable(m)).cloned();
        let bare = e.title.is_empty() && e.description.is_empty();
        // Fluxer passes films on, so that the other site doesn't learn who watches.
        let film = usable(&e.video).filter(|m| m.content_type.starts_with("video/")).map(|m| m.proxy_url);
        if group.active() && e.kind == "image" && bare {
            return self.gallery(out, group, x, y, w.min(self.px(480.0)));
        }
        if e.kind == "gifv" {
            // A thumbnail that moves is far cheaper than the film. Others are only a
            // still, or the film once more.
            let moves = [&e.thumbnail, &e.image].into_iter().flatten().any(|m| is_anim(m) && !is_film(m));
            if let Some(m) = usable(&e.video).filter(|m| is_film(m) && !moves) {
                return self.media(out, &m, x, y, w, &m.proxy_url, true, true);
            }
        }
        if e.kind == "gifv" || (e.kind == "image" && bare) {
            if let Some(m) = usable(&e.thumbnail).or_else(|| usable(&e.image)) {
                return self.media(out, &m, x, y, w, &e.url, e.kind == "gifv", false);
            }
            if let Some(m) = usable(&e.video) {
                return self.media(out, &m, x, y, w, film.as_ref().unwrap_or(&m.url), false, true);
            }
        }
        if e.kind == "video" && bare {
            if let Some(m) = usable(&e.video).or_else(|| usable(&e.thumbnail)) {
                return self.media(out, &m, x, y, w, film.as_ref().unwrap_or(&e.url), false, true);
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
            !group.active()
                && iw >= self.px(200.0)
                && video.is_none()
                && image.is_none()
                && !matches!(e.kind.as_str(), "article" | "image" | "video")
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
            let width = self.tw(&n.name, Face::MsgSmall).min(iw);
            let act = crate::web(&n.url).then(|| self.leads(false, &n.url));
            out.push(Part {
                r: Rect::new(ix, iy, width, lh),
                k: Pk::Label(n.name.clone(), Face::MsgSmall, if act.is_some() { c.link } else { c.muted }),
                act,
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
                out.push(Part { r: Rect::new(ix, iy, lh, lh), k: Pk::Pic(req, lh * self.round() / 100), act: None });
                nx += lh + gap;
            }
            let span = crate::web(&n.url).then(|| Span::Link(n.url.clone()));
            let runs = [Run { text: n.name.clone(), st: text::BOLD, span }];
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
        let fields = &e.fields[..e.fields.len().min(25)];
        iy = self.embed_fields(out, fields, Rect::new(ix, iy, iw, 0), guild);
        if group.active() {
            iy = self.gallery(out, group, ix, iy, iw);
        } else if small.is_none() {
            let is_video = video.is_some() || e.kind == "video";
            if let Some(m) = image.or(thumb) {
                let open = film.as_ref().unwrap_or(if e.url.is_empty() { &m.url } else { &e.url });
                iy = self.media(out, &m, ix, iy, iw, open, false, is_video);
            }
        }
        let mut foot = e.footer.as_ref().map(|f| f.name.clone()).unwrap_or_default();
        let made = iso_secs(&e.timestamp);
        let when = made.map(|s| format!("{} at {}", crate::day_name(s), self.cfg.display.clock(s)));
        if made.is_some() && !foot.is_empty() {
            foot.push_str(", ");
        }
        if made.is_some() || !foot.is_empty() {
            let mut nx = ix;
            if let Some(icon) = e.footer.as_ref().map(|n| &n.proxy_icon_url).filter(|s| !s.is_empty()) {
                let req = ImgReq { url: sized(icon, lh as u32, false), w: lh as u32, h: lh as u32, animate: false };
                out.push(Part { r: Rect::new(nx, iy, lh, lh), k: Pk::Pic(req, lh * self.round() / 100), act: None });
                nx += lh + gap;
            }
            let when = Run { text: when.unwrap_or_default(), st: 0, span: made.map(Span::When) };
            let runs = [Run { text: foot, st: 0, span: None }, when];
            let tb = self.rich(&runs, t.fonts.size * 0.82, c.muted, iw - (nx - ix), guild, false);
            let r = Rect::new(nx, iy, tb.w, tb.h);
            iy += tb.h.max(lh);
            out.push(Part { r, k: Pk::Text(tb, c.muted), act: None });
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
    pub(crate) fn body(
        &mut self,
        out: &mut Vec<Part>,
        s: &Snapshot,
        msg: Id,
        x: i32,
        mut y: i32,
        w: i32,
        guild: Id,
        tail: Option<Run>,
        // The channel and message, unless it was forwarded from elsewhere.
        at: Option<(Id, Id)>,
    ) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        // A message that is only the link of its own picture, GIF or video shows just that.
        // A forwarded one keeps the link, as in Fluxer.
        // Standalone embeds can be the entire message, for example a bot announcement.
        let previews = s.flags & SUPPRESS_EMBEDS == 0 && (self.cfg.display.previews || s.content.is_empty());
        let only = previews
            && at.is_some()
            && !s.embeds.is_empty()
            && s.embeds.iter().all(embeds::only_media)
            && embeds::only_link(&s.content);
        if !only && !s.content.is_empty() || tail.is_some() {
            y = self.markup(out, if only { "" } else { &s.content }, x, y, w, guild, Some((msg, tail))) + self.px(2.0);
        }
        let hidden = self.hide_downloads(at.map_or(self.chan, |a| a.0));
        for a in &s.attachments {
            let k = &a.media.content_type;
            let saves = !hidden || !k.starts_with("image/") && !k.starts_with("video/");
            let (img, vid) = (k.starts_with("image/"), k.starts_with("video/"));
            if a.media.proxy_url.is_empty() {
                let r = Rect::new(x, y, w, self.px(22.0));
                let s = format!("{} is no longer available", a.filename);
                out.push(Part { r, k: Pk::Label(s, Face::Ui, c.muted), act: None });
                y += self.px(26.0);
            } else if u64::from(a.media.flags) & crate::attach::SPOILER != 0 && !self.revealed.contains(&msg) {
                // Neither the picture nor the name is given away.
                let r = Rect::new(x, y + self.px(2.0), w.min(self.px(380.0)), self.px(64.0));
                let rad = self.px(t.shape.radius as f32);
                out.push(Part { r, k: Pk::Box(c.border, c.raised, rad), act: Some(Act::Spoiler(msg)) });
                let s = if self.touch.on { "Spoiler. Tap to show." } else { "Spoiler. Click to show." }.to_string();
                out.push(Part { r, k: Pk::Centre(s, Face::Ui, c.muted), act: None });
                y = r.bottom() + self.px(6.0);
                continue;
            } else if let Some(clip) = crate::audio::Clip::from_file(a, s.flags) {
                let r = Rect::new(x, y + self.px(2.0), w.min(self.px(340.0)), self.px(52.0));
                out.push(Part { r, k: Pk::Audio(clip), act: None });
                y = r.bottom() + self.px(6.0);
            } else if self.cfg.display.uploads
                && ((img && k != "image/svg+xml") || vid)
                && a.media.width > 0
                && a.media.height > 0
            {
                let from = out.len();
                y = self.media(out, &a.media, x, y + self.px(2.0), w, &a.media.url, false, vid);
                let film = out[from].r;
                if let Some(Act::Zoom(z)) = &mut out[from].act {
                    z.attachment = a.id;
                }
                self.star(out, from, || match at {
                    Some((chan, msg)) => Keep::file(chan, msg, a.id, &a.media.url),
                    None => Keep::url(&a.media.url),
                });
                if vid && saves && film.w >= self.px(90.0) && film.h >= self.px(44.0) {
                    let k = Pk::Fetch(a.media.url.clone(), a.filename.clone());
                    out.push(Part { r: film, k, act: None });
                }
            } else if let Some(end) = self.text_card(out, a, msg, Rect::new(x, y + self.px(2.0), w, 0)) {
                y = self.expiry(out, a, x, end, w) + self.px(6.0);
            } else {
                let act = if k.starts_with("audio/") {
                    Act::Play(a.media.url.clone())
                } else {
                    Act::Url(a.media.url.clone())
                };
                let r = Rect::new(x, y + self.px(2.0), w.min(self.px(380.0)), self.px(44.0));
                let rad = self.px(t.shape.radius as f32);
                out.push(Part { r, k: Pk::Box(c.border, c.raised, rad), act: Some(act) });
                let side = if saves { self.px(32.0) } else { 0 };
                let ir = Rect::new(r.x + self.px(12.0), r.y + self.px(3.0), r.w - self.px(24.0) - side, self.px(22.0));
                out.push(Part { r: ir, k: Pk::Label(a.filename.clone(), Face::Ui, c.link), act: None });
                let sr = Rect::new(ir.x, r.y + self.px(21.0), ir.w, self.px(18.0));
                out.push(Part { r: sr, k: Pk::Label(bytes(a.size), Face::Small, c.muted), act: None });
                if saves {
                    let b = Rect::new(r.right() - side - self.px(6.0), r.y + (r.h - side) / 2, side, side);
                    let k = Pk::Press(Sign::Download, Caption::Icon(Sign::Download));
                    out.push(Part { r: b, k, act: Some(Act::Save(a.media.url.clone(), a.filename.clone())) });
                }
                y = self.expiry(out, a, x, r.bottom(), w) + self.px(6.0);
            }
            if !a.description.is_empty() {
                let h = self.px(20.0);
                let line = a.description.replace('\n', " ");
                out.push(Part { r: Rect::new(x, y, w, h), k: Pk::Label(line, Face::Small, c.muted), act: None });
                y += h + self.px(2.0);
            }
        }
        for (n, e) in s.embeds.iter().enumerate().filter(|_| previews) {
            let Some(group) = embeds::Gallery::group(&s.embeds, n, at) else { continue };
            let from = out.len();
            y = self.embed(out, e, &group, Rect::new(x, y + self.px(2.0), w, 0), guild);
            if group.active() {
                continue;
            }
            let media = [&e.image, &e.video, &e.thumbnail].into_iter().flatten().next();
            let url = if e.kind == "gifv" { &e.url } else { media.map_or(&e.url, |m| &m.url) };
            self.star(out, from, || match at {
                Some((chan, msg)) => Keep::embed(chan, msg, n, e),
                None => Keep::url(url),
            });
        }
        for st in &s.stickers {
            let p = self.px(140.0);
            let act = Act::Express(express::Do::Card(express::Piece { e: st.clone(), sticker: true }));
            out.push(Part { r: Rect::new(x, y, p, p), k: Pk::Pic(self.sticker_req(st, p), 0), act: Some(act) });
            y += p + self.px(4.0);
        }
        y
    }

    /// A filled tag such as BOT, so automated accounts are easy to tell apart.
    fn tag(&mut self, out: &mut Vec<Part>, s: &str, x: i32, cy: i32) -> Rect {
        let t = self.theme.clone();
        let k = self.cfg.size(Sz::Text);
        let h = self.px(16.0 * k);
        let r = Rect::new(x, cy - h / 2, self.tw(s, Face::MsgTag) + self.px(10.0 * k), h);
        let a = t.colors.accent;
        out.push(Part { r, k: Pk::Box(a, a, self.px(t.shape.radius as f32).min(h / 3)), act: None });
        out.push(Part { r, k: Pk::Centre(s.into(), Face::MsgTag, t.colors.on_accent), act: None });
        r
    }

    /// Whose message is answered, their colour, and what it says.
    fn quoted(&self, r: &Message, guild: Id) -> (String, Option<Color>, String) {
        if r.webhook_id == 0 && self.d.blocked(r.author.id) {
            return (String::new(), None, "A message from someone you blocked".into());
        }
        let (who, col) = if r.webhook_id != 0 {
            (r.author.display().into(), None)
        } else {
            let col = self.d.guild(guild).and_then(|g| g.color_of(r.author.id));
            (self.d.user_name(r.author.id, guild), col)
        };
        // Without words of its own, a forwarded message says what it carries.
        let words = match r.message_snapshots.first() {
            Some(f) if r.content.is_empty() => &f.content,
            _ => r.displayed(),
        };
        let said = crate::polls::brief(r)
            .unwrap_or_else(|| text::plain(&self.cfg.display, words, &|s| self.d.mention(s, guild).0));
        let mut s: String = self.veil(&said).split_whitespace().collect::<Vec<_>>().join(" ");
        if s.is_empty() {
            s = NO_WORDS.into();
        }
        (who, col, s.chars().take(200).collect())
    }

    /// Whom a message answers and what they said, in one line. `none` stands there where that
    /// isn't known.
    fn reply_line(
        &mut self,
        out: &mut Vec<Part>,
        m: &Message,
        (r, none): (Option<&Message>, &str),
        Rect { x, y, w, h }: Rect,
        guild: Id,
        act: &dyn Fn(&Message) -> Act,
    ) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (who, col, said) = match r {
            Some(r) => self.quoted(r, guild),
            None => (String::new(), None, none.into()),
        };
        let at = out.len();
        let (s, small) = (self.px(16.0), self.px(6.0));
        let mut nx = x;
        if let Some(r) = r {
            if !self.cfg.display.compact && (r.webhook_id != 0 || !self.d.blocked(r.author.id)) {
                let ar = Rect::new(nx, y + (h - s) / 2, s, s);
                out.push(Part { r: ar, k: Pk::Avatar(Box::new(r.author.clone())), act: None });
                nx += s + small;
            }
        }
        let (tint, dot) = self.role_ink(col, c.text);
        if let Some(col) = dot {
            self.role_dot(out, &mut nx, y + h / 2, col);
        }
        // Someone the answer calls for has a sign before their name.
        let calls = |r: &Message| m.mentions.iter().any(|u| u.id == r.author.id);
        let who = match r {
            Some(r) if !who.is_empty() && calls(r) => format!("@{who}"),
            _ => who,
        };
        for (s, col) in [(who, tint), (said, c.muted)] {
            let room = x + w - nx;
            if s.is_empty() || room < small {
                continue;
            }
            if s == NO_WORDS || s == none {
                let size = (t.fonts.size * 0.82).round() * self.scale * self.cfg.size(Sz::Text);
                let tb = self.styled_text(&s, size, col, text::ITALIC);
                if tb.w <= room {
                    let r = Rect::new(nx, y + (h - tb.h) / 2, tb.w, tb.h);
                    nx += tb.w + small;
                    out.push(Part { r, k: Pk::Mark(tb, col), act: None });
                    continue;
                }
            }
            let sw = self.tw(&s, Face::MsgSmall).min(room);
            out.push(Part { r: Rect::new(nx, y, sw, h), k: Pk::Centre(s, Face::MsgSmall, col), act: None });
            nx += sw + small;
        }
        if let Some(r) = r {
            let r2 = Rect::new(x - small / 2, y + 1, nx - x, h - 2);
            let act = Some(act(r));
            out.insert(at, Part { r: r2, k: Pk::Hover(self.px(t.shape.radius as f32)), act });
        }
    }

    fn lay_message(&mut self, m: &Message, f: u8, width: i32) -> Lay {
        let t = self.theme.clone();
        let c = &t.colors;
        let guild = self.guild_of(m.channel_id);
        let mut out = Vec::new();
        let compact = self.cfg.display.compact;
        let x = self.px(if compact { EDGE } else { self.metrics().text });
        // Leave the toolbar clear of long lines when the chat has room.
        let actions = if width >= self.px(340.) { self.metrics().actions } else { 0. };
        let w = (width - x - self.px(EDGE + actions)).max(self.px(80.0));
        let mut y = 0;
        if f & (DAY | NEW) != 0 {
            let h = self.divider(f);
            let badge_w = if self.fluxer() && f & NEW != 0 { self.tw("NEW", Face::Tag) + self.px(16.) } else { 0 };
            let badge = badge_w > 0 && (f & DAY == 0 || width >= self.px(224.));
            let (s, col) = match (f & NEW != 0, f & DAY != 0) {
                (true, true) if badge => (crate::day_name(unix_secs(m.id)), c.danger),
                (true, true) => (format!("new, {}", crate::day_name(unix_secs(m.id))), c.danger),
                (true, false) => ("new".into(), c.danger),
                _ => (crate::day_name(unix_secs(m.id)), c.muted),
            };
            let tw = if badge && f & DAY == 0 { 0 } else { self.tw(&s, Face::Small) + self.px(20.0) };
            let line = if f & NEW != 0 { c.danger } else { c.border };
            let edge = self.px(if self.fluxer() { 20. } else { EDGE });
            let side = ((width - 2 * edge - tw) / 2).max(0);
            for lx in [edge, width - edge - side] {
                out.push(Part {
                    r: Rect::new(lx, y + h / 2, side, self.px(if self.fluxer() { 2. } else { 1. })),
                    k: Pk::Box(line, line, 0),
                    act: None,
                });
            }
            if tw > 0 {
                out.push(Part { r: Rect::new(edge + side, y, tw, h), k: Pk::Centre(s, Face::Small, col), act: None });
            }
            if badge {
                let r = Rect::new(width - edge - badge_w, y, badge_w, h);
                out.push(Part { r, k: Pk::Box(c.danger, c.danger, self.px(3.)), act: None });
                out.push(Part { r, k: Pk::Centre("NEW".into(), Face::Tag, c.on_danger), act: None });
            }
            y += h;
        }
        let mut least = self.px(4.0);
        if f & HEAD != 0 {
            y += self.px(self.cfg.display.gap(self.theme.shape.message_gap));
        }
        let at = unix_secs(m.id);
        let when = if f & display::SAMPLE != 0 { self.cfg.display.time(15, 8, 23) } else { self.cfg.display.clock(at) };
        if m.webhook_id == 0 && self.d.blocked(m.author.id) && !self.revealed.contains(&m.id) {
            let r = Rect::new(x, y, w, self.px(24.0));
            let s = if self.touch.on {
                "Blocked message. Tap to read."
            } else {
                "A message from someone you blocked. Click to read it."
            }
            .to_string();
            out.push(Part { r, k: Pk::Label(s, Face::Small, c.faint), act: Some(Act::Spoiler(m.id)) });
            return Lay { h: y + self.px(26.0), parts: out };
        }
        if let (21, Some(r)) = (m.kind, &m.referenced_message) {
            // A thread begins with the message it was started from.
            let h = self.px(20.0);
            let s = format!("Started from a message in {}{}", "#", self.d.chan_name(r.channel_id));
            let act = Some(Act::Goto(r.channel_id, r.id));
            out.push(Part { r: Rect::new(x, y, w, h), k: Pk::Label(s, Face::Small, c.muted), act });
            let mut first = (**r).clone();
            first.kind = 0;
            first.reactions.clear();
            // Votes are cast on the message itself.
            if first.poll.is_some() {
                first.content = crate::polls::brief(&first).unwrap_or_default();
                first.poll = None;
            }
            let l = self.lay_message(&first, HEAD, width);
            let dy = y + h - self.px(6.0);
            out.extend(l.parts.into_iter().map(|p| Part { r: Rect { y: p.r.y + dy, ..p.r }, ..p }));
            return Lay { h: l.h + dy, parts: out };
        }
        if m.kind == crate::polls::RESULT {
            let l = self.poll_result(m, x, y, w, guild);
            out.extend(l.parts);
            return Lay { h: l.h, parts: out };
        }
        if system::is(m.kind) {
            // Muted text that wraps, with the time after it.
            let mut runs = system::line(m, &self.d, guild);
            runs.push(Run { text: "  ".into(), st: 0, span: None });
            let when = if compact { when } else { self.stamped(at) };
            runs.push(Run { text: when, st: 0, span: Some(Span::When(at)) });
            let text = self.rich(&runs, self.theme.fonts.size * 0.95, c.muted, w, guild, false);
            let (tw, th) = (text.w, text.h);
            out.push(Part { r: Rect::new(x, y + self.px(2.0), tw, th), k: Pk::Text(text, c.muted), act: None });
            return Lay { h: y + th + self.px(4.0), parts: out };
        }
        if m.kind == 19 {
            let h = self.px(22.0 * self.cfg.size(Sz::Text).max(1.));
            // A line from the picture of whoever answers to what they answer.
            if !compact && f & HEAD != 0 {
                let r = Rect::new(self.px(35.0), y + h / 2 - self.px(1.0), x - self.px(39.0), h / 2 - self.px(1.0));
                out.push(Part { r, k: Pk::Bend(c.faint), act: None });
            }
            let act = |r: &Message| Act::Jump(r.id);
            self.reply_line(&mut out, m, (m.referenced_message.as_deref(), GONE), Rect::new(x, y, w, h), guild, &act);
            y += h;
        }
        let mut body_x = x;
        if compact || f & HEAD != 0 {
            let who = (m.webhook_id == 0 && f & display::SAMPLE == 0).then_some(Act::Profile(m.author.id));
            if !compact {
                let s = self.px(40.0);
                let ar = Rect::new(self.px(EDGE), y, s, s);
                least += ar.bottom();
                out.push(Part { r: ar, k: Pk::Avatar(Box::new(m.author.clone())), act: who.clone() });
            }
            let (name, col) = if f & display::SAMPLE != 0 {
                (m.author.display().to_string(), Some(t.original_colours().accent))
            } else if m.webhook_id != 0 {
                (m.author.display().to_string(), None)
            } else {
                (self.d.user_name(m.author.id, guild), self.d.guild(guild).and_then(|g| g.color_of(m.author.id)))
            };
            let h = self.px(self.metrics().name * self.cfg.size(Sz::Text));
            // Whoever began a thread or post is marked in it, also on the message it began with.
            let thread = [m.channel_id, self.chan]
                .iter()
                .filter_map(|id| self.d.channels.get(id))
                .find(|c| c.is_thread() && (c.id == m.channel_id || c.id == m.id));
            let began = m.webhook_id == 0 && thread.is_some_and(|t| t.owner_id == m.author.id);
            let tags: Vec<&str> =
                [(m.webhook_id != 0, "WEBHOOK"), (m.webhook_id == 0 && m.author.bot, "BOT"), (began, "OP")]
                    .into_iter()
                    .filter_map(|(on, s)| on.then_some(s))
                    .collect();
            // Keep the source of automated messages visible even with a long name.
            let gap = self.px(8.0);
            let near = self.px(4.0);
            let edges = self.px(10.0 * self.cfg.size(Sz::Text));
            let tag_w = tags.iter().map(|s| self.tw(s, Face::MsgTag) + edges + near).sum::<i32>()
                - near * i32::from(!tags.is_empty());
            let separate = tag_w > 0 && tag_w + gap + self.px(40.0) > w;
            let mut name_w = if separate || tag_w == 0 { w } else { w - tag_w - gap };
            let icon_size = self.px(18. * self.cfg.size(Sz::Text));
            let wide = f & display::SAMPLE == 0 && name_w > self.px(72.) + icon_size + gap;
            let icon = if wide { self.role_icon(m, guild, icon_size) } else { None };
            if icon.is_some() {
                name_w -= icon_size + gap;
            }
            let when = if !compact && f & display::SAMPLE == 0 {
                let full = self.stamped(at);
                if !separate && name_w - self.tw(&full, Face::MsgSmall) - gap >= self.px(72.) {
                    full
                } else {
                    when
                }
            } else {
                when
            };
            let sw = self.tw(&when, Face::MsgSmall);
            if !separate && name_w - sw - gap >= self.px(72.0) {
                name_w -= sw + gap;
            }
            let suffix = self.tw(&t.shape.author_suffix, Face::MsgName);
            let mut nx = x;
            let (ink, dot) = self.role_ink(col, c.bright);
            if let Some(col) = dot.filter(|_| name_w > self.px(48.0 * self.cfg.size(Sz::Text))) {
                self.role_dot(&mut out, &mut nx, y + h / 2, col);
            }
            for (s, col, act, reserve) in [
                (t.shape.author_prefix.clone(), c.muted, None, 0),
                (name, ink, who, suffix),
                (t.shape.author_suffix.clone(), c.muted, None, 0),
            ] {
                let room = x + name_w - nx - reserve;
                if s.is_empty() || room <= 0 {
                    continue;
                }
                let width = self.tw(&s, Face::MsgName).min(room);
                out.push(Part { r: Rect::new(nx, y, width + 1, h), k: Pk::Label(s, Face::MsgName, col), act });
                nx += width;
            }
            if let Some(k) = icon {
                let r = Rect::new(nx + gap, y + (h - icon_size) / 2, icon_size, icon_size);
                out.push(Part { r, k, act: None });
                nx = r.right();
            }
            if tag_w > 0 {
                if separate {
                    y += h;
                    nx = x - gap;
                }
                nx += gap - near;
                for s in tags {
                    nx = self.tag(&mut out, s, nx + near, y + h / 2).right();
                }
            }
            if nx + gap + sw <= x + w {
                let r = Rect::new(nx + gap, y, sw + 1, h);
                out.push(Part { r, k: Pk::Clock(when, at), act: None });
                nx = r.right();
            }
            // Let short headers share the first line. Keep media and long names full width.
            if compact
                && !separate
                && !m.content.is_empty()
                && m.embeds.is_empty()
                && m.attachments.is_empty()
                && m.stickers.is_empty()
                && x + w - nx - gap >= self.px(160.0 * self.cfg.size(Sz::Text))
            {
                body_x = nx + gap;
                least = y + h;
            } else {
                y += h;
            }
        }
        y = self.inside(&mut out, m, (x, body_x), y, w, guild, f & ADD_REACTION != 0);
        Lay { h: y.max(least), parts: out }
    }

    /// Lays out all that is in a message, below who wrote it. Its text begins at `first`,
    /// everything else at `x`. Gives the y below it.
    #[allow(clippy::too_many_arguments)]
    fn inside(
        &mut self,
        out: &mut Vec<Part>,
        m: &Message,
        (x, first): (i32, i32),
        mut y: i32,
        w: i32,
        guild: Id,
        add: bool,
    ) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let tail = m.edited_timestamp.as_deref().map(|s| Run {
            text: " (edited)".into(),
            st: 0,
            span: iso_secs(s).map(Span::Edited),
        });
        let own = Snapshot {
            flags: m.flags,
            content: m.displayed().into(),
            embeds: if m.source_deleted() || m.previews_hidden() { Vec::new() } else { m.embeds.clone() },
            attachments: m.attachments.clone(),
            stickers: m.stickers.clone(),
        };
        y = self.body(out, &own, m.id, first, y, w - (first - x), guild, tail, Some((m.channel_id, m.id)));
        if m.channel_id == self.chan && !m.source_deleted() {
            y = self.translation_parts(out, m.id, first, y, w - (first - x), guild);
        }
        y = self.poll_parts(out, m, x, y, w);
        for code in self.invite_codes(m) {
            let r = Rect::new(x, y + self.px(2.0), w.min(self.px(420.0)), self.invite_height());
            out.push(Part { r, k: Pk::Invite(code), act: None });
            y = r.bottom() + self.px(4.0);
        }
        for code in self.gift_codes(m) {
            let r = Rect::new(x, y + self.px(2.0), w.min(self.px(420.0)), self.invite_height());
            out.push(Part { r, k: Pk::Gift(code), act: None });
            y = r.bottom() + self.px(4.0);
        }
        for s in &m.message_snapshots {
            let start = y;
            let (h, dx) = (self.px(20.0), self.px(16.0));
            let mut hx = x + dx;
            if self.cfg.icons {
                let side = self.px(14.0);
                out.push(Part { r: Rect::new(hx, y, side, h), k: Pk::Sign(Sign::Forward, c.muted), act: None });
                hx += side + self.px(4.0);
            }
            let small = (t.fonts.size * 0.82).round() * self.scale * self.cfg.size(Sz::Text);
            let head = self.styled_text("Forwarded", small, c.muted, text::ITALIC);
            let r = Rect::new(hx, y + (h - head.h) / 2, head.w, head.h);
            out.push(Part { r, k: Pk::Mark(head, c.muted), act: None });
            y = self.body(out, s, m.id, x + dx, y + h, w - dx, guild, None, None);
            // Where it came from is named only to someone who can see it there.
            if let Some(r) = m.message_reference.filter(|r| r.kind == 1 && self.d.sees(r.channel_id)) {
                y = self.source_chip(out, (r.channel_id, r.message_id), (x + dx, y + self.px(2.0)), w - dx, guild);
            }
            let wide = self.px(4.0);
            let rad = if t.shape.radius > 0 { wide / 2 } else { 0 };
            out.push(Part { r: Rect::new(x, start, wide, y - start), k: Pk::Box(c.faint, c.faint, rad), act: None });
            y += self.px(4.0);
        }
        if !m.reactions.is_empty() {
            let flux = self.fluxer();
            let k = self.cfg.size(Sz::Reactions);
            let h = self.px(self.metrics().reaction * k);
            let gap = self.px(if flux { 4. } else { 5. });
            let es = self.px(k * if flux { 20. } else { 18. });
            let pad = self.px(if flux { 7. * k } else { 7. });
            let space = self.px(if flux { 6. * k } else { 6. });
            let mut rx = x;
            y += self.px(if flux { 4. } else { 2. });
            for r in &m.reactions {
                let n = r.count.to_string();
                let fg = if r.me {
                    c.bright
                } else if flux {
                    c.muted
                } else {
                    c.text
                };
                let size = t.fonts.size * if flux { 1. } else { 0.82 } * k * self.scale;
                let count = self.styled_text(&n, size, fg, if flux { text::BOLD } else { 0 });
                let nw = if flux { count.w.max(self.px(12. * k)) } else { count.w };
                let cw = es + nw + if flux { 2 * pad + space } else { self.px(22.) };
                if rx + cw > x + w && rx > x {
                    rx = x;
                    y += h + gap;
                }
                let base = if flux { c.sidebar } else { c.raised };
                let (border, fill) = match (r.me, flux) {
                    (true, true) => (c.accent, crate::tint::mix(base, c.accent, 0.22)),
                    (true, false) => (c.accent, crate::tint::over(base, c.mention_bg)),
                    (false, true) => (base, base),
                    (false, false) => (c.border, base),
                };
                let chip = Rect::new(rx, y, cw, h);
                let rad = self.px(if flux { 8. * k } else { t.shape.radius as f32 });
                out.push(Part { r: chip, k: Pk::Box(border, fill, rad), act: Some(Act::React(m.id, r.emoji.clone())) });
                let er = Rect::new(rx + pad, y + (h - es) / 2, es, es);
                if r.emoji.id != 0 {
                    out.push(Part { r: er, k: Pk::Pic(self.emoji_req(&r.emoji, es), 0), act: None });
                } else {
                    let tb = self.plain_text(&r.emoji.name, es as f32 * 0.8, c.text);
                    let tr = Rect::new(er.x + (es - tb.w) / 2, er.y + (es - tb.h) / 2, tb.w, tb.h);
                    out.push(Part { r: tr, k: Pk::Mark(tb, c.text), act: None });
                }
                let nr = Rect::new(er.right() + space + (nw - count.w) / 2, y + (h - count.h) / 2, count.w, count.h);
                let k = Pk::Count(count, fg, size, Box::new(r.emoji.clone()));
                out.push(Part { r: nr, k, act: None });
                rx += cw + gap;
            }
            if add {
                let width =
                    if self.cfg.icons { self.px(32. * k) } else { self.tw("React", Face::Small) + self.px(12.) };
                if rx + width > x + w {
                    rx = x;
                    y += h + gap;
                }
                let r = Rect::new(rx, y, width, h);
                out.push(Part { r, k: Pk::AddReaction, act: Some(Act::Picker(Tab::Emoji, Some(m.id))) });
            }
            y += h + self.px(4.0);
        }
        y = self.post_actions(out, m, x, y, w);
        // The thread started from it has the same ID.
        if let Some(th) =
            self.d.channels.get(&m.id).filter(|t| t.is_thread() && t.id != m.channel_id && t.id != self.chan)
        {
            let n = th.message_count;
            let name = format!("/{}", th.name);
            let sub = if n == 1 { "1 message".to_string() } else { format!("{n} messages") };
            let (h, gap) = (self.px(30.0), self.px(10.0));
            let sw = self.tw(&sub, Face::Small);
            let nw = self.tw(&name, Face::Name).min(w.min(self.px(420.0)) - sw - 3 * gap);
            y += self.px(2.0);
            let r = Rect::new(x, y, nw + sw + 3 * gap, h);
            let rad = self.px(t.shape.radius as f32);
            out.push(Part { r, k: Pk::Box(c.border, c.raised, rad), act: Some(Act::Open(m.id)) });
            let nr = Rect::new(x + gap, y, nw + 1, h);
            out.push(Part { r: nr, k: Pk::Label(name, Face::Name, c.link), act: None });
            let sr = Rect::new(nr.right() + gap, y, sw + 1, h);
            out.push(Part { r: sr, k: Pk::Label(sub, Face::Small, c.muted), act: None });
            y += h + self.px(4.0);
        }
        y
    }

    /// Below a forwarded message: the channel it is from, which leads there.
    fn source_chip(
        &mut self,
        out: &mut Vec<Part>,
        (chan, msg): (Id, Id),
        (x, y): (i32, i32),
        w: i32,
        guild: Id,
    ) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let Some(ch) = self.d.channels.get(&chan).cloned() else { return y };
        let from = self.d.guild(ch.guild_id).filter(|g| g.id != guild).map(|g| (g.id, g.name.clone()));
        let picture = from.as_ref().and_then(|f| self.d.guild(f.0)).and_then(|g| self.guild_picture(g));
        let (h, pad, gap, side) = (self.px(28.0), self.px(8.0), self.px(5.0), self.px(16.0));
        let start = out.len();
        let end = x + w - pad;
        let label = |out: &mut Vec<Part>, a: &mut App, x: &mut i32, s: String, col: Color| {
            let sw = a.tw(&s, Face::MsgSmall).min(end - *x);
            if sw > 0 {
                let k = Pk::Label(s, Face::MsgSmall, col);
                out.push(Part { r: Rect::new(*x, y, sw + 1, h), k, act: None });
                *x += sw + gap;
            }
        };
        let mut nx = x + pad;
        label(out, self, &mut nx, "From".into(), c.muted);
        if let Some((id, name)) = &from {
            let r = Rect::new(nx, y + (h - side) / 2, side, side);
            out.push(Part { r, k: Pk::Icon(picture, name.clone(), *id), act: None });
            nx += side + gap;
            label(out, self, &mut nx, name.clone(), c.muted);
        }
        let name = self.d.chan_name(chan);
        match self.channel_sign(&ch) {
            Some(s) => {
                out.push(Part { r: Rect::new(nx, y, side, h), k: Pk::Sign(s, c.muted), act: None });
                nx += side + self.px(2.0);
                label(out, self, &mut nx, name, c.bright);
            }
            None => label(out, self, &mut nx, format!("{}{name}", ch.mark()), c.bright),
        }
        label(out, self, &mut nx, "›".into(), c.muted);
        let r = Rect::new(x, y, (nx - gap + pad - x).min(w), h);
        let rad = self.px(t.shape.radius as f32).min(self.px(6.0));
        out.insert(start, Part { r, k: Pk::Box(c.border, c.raised, rad), act: Some(Act::Goto(chan, msg)) });
        r.bottom() + self.px(2.0)
    }

    /// Below the first message of a post: reacting to it, following it, and its link.
    fn post_actions(&mut self, out: &mut Vec<Part>, m: &Message, x: i32, mut y: i32, w: i32) -> i32 {
        let Some(ch) = self.d.channels.get(&m.channel_id).filter(|c| c.id == m.id && c.is_thread()).cloned() else {
            return y;
        };
        if self.listed.is_some() || !self.d.parent(&ch).is_some_and(|p| p.is_forum()) {
            return y;
        }
        let mut acts: Vec<(Sign, &str, Act)> = Vec::new();
        if !ch.archived() && !ch.locked() && self.may_react(m) {
            acts.push((Sign::React, "React to post", Act::Picker(Tab::Emoji, Some(m.id))));
        }
        if ch.member.is_some() {
            acts.push((Sign::Follow, "Following", self.unfollow(ch.id)));
        } else if self.can_follow(&ch) {
            acts.push((Sign::Follow, "Follow", self.follow(ch.id)));
        }
        acts.push((Sign::Link, if self.cfg.icons { "" } else { "Copy link" }, Act::CopyText(self.channel_link(ch.id))));
        let (h, gap, pad, side) = (self.px(32.0), self.px(8.0), self.px(10.0), self.px(18.0));
        let mut nx = x;
        y += self.px(6.0);
        for (sign, s, act) in acts {
            let icon = if self.cfg.icons { side } else { 0 };
            let words = if s.is_empty() { 0 } else { self.tw(s, Face::Small) };
            let between = if icon > 0 && words > 0 { self.px(6.0) } else { 0 };
            let bw = (icon + between + words + if words > 0 { 2 * pad } else { h - side }).min(w);
            if nx + bw > x + w && nx > x {
                (nx, y) = (x, y + h + gap);
            }
            out.push(Part { r: Rect::new(nx, y, bw, h), k: Pk::Tool(sign, s.into()), act: Some(act) });
            nx += bw + gap;
        }
        y += h + self.px(10.0);
        let c = &self.theme.colors;
        out.push(Part { r: Rect::new(x, y, w, self.px(1.0)), k: Pk::Box(c.border, c.border, 0), act: None });
        y + self.px(6.0)
    }

    // ---- popups ----

    // ---- selecting text ----

    fn text_part(&self, msg: Id, part: usize) -> Option<&TextBlock> {
        match &self.lay.lays.get(&msg)?.1.parts.get(part)?.k {
            Pk::Text(b, _) | Pk::Cell(b, ..) | Pk::Pane(b, ..) => Some(b),
            _ => None,
        }
    }

    /// How far a piece of text is scrolled inside its place.
    fn slid(&self, msg: Id, part: usize) -> (i32, i32) {
        match self.lay.lays.get(&msg).and_then(|l| l.1.parts.get(part)).map(|p| &p.k) {
            Some(Pk::Pane(_, _, file, _)) => self.file_text.at(msg, *file),
            _ => (0, 0),
        }
    }

    /// The place in the text closest to a point.
    pub fn spot(&self, x: i32, y: i32) -> Option<Spot> {
        let gap = |a: i32, b: i32, v: i32| (a - v).max(v - b + 1).max(0);
        let away = |r: &Rect| (gap(r.y, r.bottom(), y), gap(r.x, r.right(), x));
        let &(r, msg, part) = self.texts.iter().min_by_key(|(r, ..)| away(r))?;
        let b = self.text_part(msg, part)?;
        let (dx, dy) = self.slid(msg, part);
        let y = if y < r.y {
            return Some(Spot { msg, part, cur: Cursor::new(0, 0) });
        } else if y >= r.bottom() {
            return Some(Spot { msg, part, cur: end_of(b) });
        } else {
            y - r.y
        };
        Some(Spot { msg, part, cur: b.buf.hit((x - r.x + dx) as f32, (y + dy) as f32)? })
    }

    /// Where a piece of message text is on screen, for scripts.
    pub fn find_text(&self, s: &str) -> Option<Rect> {
        let has = |m, p| {
            self.text_part(m, p)
                .is_some_and(|b| text::slice(b, Cursor::new(0, 0), end_of(b), self.revealed.contains(&m)).contains(s))
        };
        let seen = |r: &Rect| r.y >= self.area_msgs.y && r.bottom() <= self.area_msgs.bottom();
        self.texts.iter().find(|(r, m, p)| seen(r) && has(*m, *p)).map(|t| t.0)
    }

    /// Where some words of a message are on screen, the lowest if there are several.
    pub fn find_phrase(&self, s: &str) -> Option<Rect> {
        self.texts.iter().rev().find_map(|&(at, m, p)| {
            let b = self.text_part(m, p)?;
            let (line, i) = b.buf.lines.iter().enumerate().find_map(|(n, l)| Some((n, l.text().find(s)?)))?;
            let (from, to) = (Cursor::new(line, i), Cursor::new(line, i + s.len()));
            let (top, h, (x, w)) = b
                .buf
                .layout_runs()
                .find_map(|r| Some((r.line_top, r.line_height, text::marked(&r, from, to).first().copied()?)))?;
            let (dx, dy) = self.slid(m, p);
            let r = Rect::new(at.x - dx + x as i32, at.y - dy + top as i32, w.ceil() as i32, h as i32);
            Some(r.intersect(&at))
                .filter(|r| !r.empty() && r.y >= self.area_msgs.y && r.bottom() <= self.area_msgs.bottom())
        })
    }

    /// The word at a point, as a selection.
    pub fn word(&self, x: i32, y: i32) -> Option<(Spot, Spot)> {
        self.texts.iter().find(|(r, ..)| r.contains(x, y))?;
        let s = self.spot(x, y)?;
        let line = self.text_part(s.msg, s.part)?.buf.lines.get(s.cur.line)?.text();
        let part_of = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '\'');
        let at = s.cur.index.min(line.len());
        let from = line[..at].char_indices().rev().take_while(|(_, c)| part_of(*c)).last().map_or(at, |(i, _)| i);
        let to = at + line[at..].chars().take_while(|c| part_of(*c)).map(char::len_utf8).sum::<usize>();
        let to_spot = |i| Spot { cur: Cursor::new(s.cur.line, i), ..s };
        (from < to).then(|| (to_spot(from), to_spot(to)))
    }

    /// All of the text at a point, as a selection.
    pub fn passage(&self, x: i32, y: i32) -> Option<(Spot, Spot)> {
        self.texts.iter().find(|(r, ..)| r.contains(x, y))?;
        let s = self.spot(x, y)?;
        let end = end_of(self.text_part(s.msg, s.part)?);
        Some((Spot { cur: Cursor::new(0, 0), ..s }, Spot { cur: end, ..s }))
    }

    /// Whether the pointer is where text can be selected.
    pub fn over_text(&self) -> bool {
        let (x, y) = self.mouse;
        self.selecting() || self.on_text() || self.line.r.contains(x, y) || {
            let plain = self.hit(x, y).is_some_and(|h| matches!(h.act, Act::Row));
            plain
                && self.popup.is_none()
                && self.area_msgs.contains(x, y)
                && self.texts.iter().any(|(r, ..)| r.contains(x, y))
        }
    }

    /// The selected range inside one piece of text.
    fn selected_in(&self, b: &TextBlock, msg: Id, part: usize) -> Option<(Cursor, Cursor)> {
        let (a, z) = self.sel?;
        let (a, z) = if a.key() <= z.key() { (a, z) } else { (z, a) };
        let me = (msg, part);
        if me < (a.msg, a.part) || me > (z.msg, z.part) {
            return None;
        }
        let from = if me == (a.msg, a.part) { a.cur } else { Cursor::new(0, 0) };
        let to = if me == (z.msg, z.part) { z.cur } else { end_of(b) };
        Some((from, to))
    }

    fn selected_boxes(&self, b: &TextBlock, msg: Id, part: usize) -> Vec<Rect> {
        let Some((from, to)) = self.selected_in(b, msg, part) else { return vec![] };
        let mut out = Vec::new();
        for run in b.buf.layout_runs() {
            for (x, w) in text::marked(&run, from, to) {
                out.push(Rect::new(x as i32, run.line_top as i32, w.ceil() as i32, run.line_height as i32));
            }
        }
        out
    }

    /// The selected text. Across several people's messages, each starts with a name.
    pub fn selected(&mut self) -> String {
        let Some((a, z)) = self.sel else { return String::new() };
        let (lo, hi) = (a.msg.min(z.msg), a.msg.max(z.msg));
        let (chan, guild) = (self.chan, self.guild_of(self.chan));
        let width = self.lay.width;
        let log = self.logs.remove(&chan).unwrap_or_default();
        let mut out: Vec<String> = Vec::new();
        let mut who = 0;
        for (i, m) in log.msgs.iter().enumerate().filter(|(_, m)| (lo..=hi).contains(&m.id)) {
            self.layout(&log, i, width);
            let Some(l) = self.lay.lays.get(&m.id) else { continue };
            let mut text = String::new();
            let mut first = true;
            for (n, p) in l.1.parts.iter().enumerate() {
                let (b, sep) = match &p.k {
                    Pk::Cell(b, _, true) => (b, '\t'),
                    Pk::Text(b, _) | Pk::Cell(b, _, false) | Pk::Pane(b, ..) => (b, '\n'),
                    _ => continue,
                };
                if let Some((from, to)) = self.selected_in(b, m.id, n) {
                    if !first {
                        text.push(sep);
                    }
                    text.push_str(&text::slice(b, from, to, self.revealed.contains(&m.id)));
                    first = false;
                }
            }
            if text.is_empty() {
                continue;
            }
            if lo != hi && who != m.author.id {
                who = m.author.id;
                out.push(format!("{}: {text}", self.d.user_name(who, guild)));
            } else {
                out.push(text);
            }
        }
        self.logs.insert(chan, log);
        out.join("\n")
    }

    // ---- right side ----

    /// Fluxer doesn't answer when the member list isn't for this account.
    pub fn people_hidden(&self, chan: &Channel) -> bool {
        chan.guild_id != 0 && !chan.is_thread() && !self.d.can_in(chan.id, crate::admin::PEOPLE)
    }

    /// The icon of the highest role with one, beside the name of who wrote a message.
    pub(crate) fn role_icon(&self, m: &Message, guild: Id, side: i32) -> Option<Pk> {
        if !self.cfg.display.role_icons || m.webhook_id != 0 {
            return None;
        }
        let role = self.d.guild(guild)?.icon_role(m.author.id)?;
        let emoji = || role.unicode_emoji.clone().filter(|s| !s.is_empty()).map(|s| Pk::Emoji(s.into()));
        self.role_picture(role, side).map(|req| Pk::Pic(req, 0)).or_else(emoji)
    }

    fn role_picture(&self, role: &Role, side: i32) -> Option<ImgReq> {
        let hash = role.icon.as_deref().filter(|s| !s.is_empty())?;
        let size = side.clamp(16, 512);
        let url = format!("{}/role-icons/{}/{hash}.webp?size={size}&animated=false", self.net.http.media, role.id);
        Some(ImgReq { url, w: side as u32, h: side as u32, animate: false })
    }

    fn people_view(&mut self, cv: &mut Canvas, area: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        let m = self.metrics();
        let flux = self.fluxer();
        let bg = if flux { c.bg } else { c.sidebar };
        let (rh, pad) = (self.px(m.member), self.px(8.0));
        let guild = self.guild_of(self.chan);
        // Servers begin with a heading, which goes on the line of the titles.
        let top = if flux {
            self.px(4.)
        } else if guild == 0 {
            pad
        } else {
            -self.px(4.0)
        };
        let mut rows: Vec<(usize, MemberRow)> = Vec::new();
        let mut scroll = 0;
        let total;
        if guild == 0 {
            self.follow_people(None);
            let Some(chan) = self.d.channels.get(&self.chan) else { return };
            total = chan.recipients.len() + 1;
            self.group_scroll = self.group_scroll.min((total as i32 * rh + top + pad - area.h).max(0) as f32);
            scroll = self.group_scroll as i32;
            let first = ((scroll - top).max(0) / rh) as usize;
            let all = chan.recipients.iter().map(|u| u.id).chain([self.d.me.id]);
            for (i, u) in all.enumerate().skip(first).take((area.h / rh) as usize + 2) {
                let mark = Some(self.d.mark(u)).filter(|m| *m != Mark::Away);
                let status =
                    if chan.owner_id == u { "Group owner".into() } else { self.d.friend_status(u).unwrap_or_default() };
                rows.push((i, MemberRow::Person(u, mark, status)));
            }
        } else {
            let same = self.people.as_ref().is_some_and(|p| p.chan == self.chan);
            total = self.people.as_ref().filter(|_| same).map_or(0, |p| p.total);
            if let Some(p) = self.people.as_mut().filter(|_| same) {
                p.scroll = p.scroll.min((total as i32 * rh + top + pad - area.h).max(0) as f32);
                scroll = p.scroll as i32;
            }
            let first = ((scroll - top).max(0) / rh) as usize;
            let last = first + (area.h / rh) as usize + 1;
            self.follow_people(Some((first, last.min(total.saturating_sub(1)).max(first))));
            if let Some(p) = &self.people {
                rows.extend((first..=last).filter_map(|i| Some((i, p.rows.get(&i)?.clone()))));
            }
        }
        if total == 0 {
            let Some(chan) = self.d.channels.get(&self.chan) else { return };
            let s = if self.people_hidden(chan) { "You can't see the members here." } else { "Loading" };
            self.txt(cv, s, area.x + 2 * pad, area.y + self.px(24.0), area.w - 3 * pad, Face::Small, c.muted);
        }
        let shown = cv.visible(&area);
        for (i, row) in rows {
            let y = area.y + top + i as i32 * rh - scroll;
            let r = Rect::new(area.x + pad, y, area.w - 2 * pad, rh - if flux { self.px(2.) } else { 0 });
            let x = r.x + pad;
            match row {
                MemberRow::Group(name, n, role) => {
                    if !shown {
                        continue;
                    }
                    let cy = r.bottom() - self.px(12.);
                    let mut x = x;
                    let group = self.d.guild(guild).and_then(|g| g.roles.get(&role)).filter(|_| role != 0);
                    let s = if flux {
                        format!("{} — {n}", group.map_or(&name, |r| &r.name))
                    } else {
                        format!("{name} {n}")
                    };
                    let icons = self.cfg.display.role_icons;
                    if let Some(role) = group.filter(|_| icons && cv.visible(&r)) {
                        let d = self.px(16.);
                        let icon = Rect::new(x, cy - d / 2, d, d);
                        if let Some(req) = self.role_picture(role, d) {
                            self.pic(cv, icon, &req, 0);
                            x += d + self.px(4.);
                        } else if let Some(emoji) = role.unicode_emoji.clone() {
                            self.fonts.emoji_in(cv, &emoji, icon, c.text);
                            x += d + self.px(4.);
                        }
                    }
                    self.txt(cv, &s, x, cy, r.right() - pad - x, Face::Small, c.muted);
                }
                MemberRow::Person(id, mark, status) => {
                    let hot = self.hot(&r) && self.popup.is_none();
                    if !shown && !hot {
                        self.hits.push(Hit {
                            r: r.intersect(&area),
                            act: Act::Profile(id),
                            alt: Some(Act::PersonMenu(id, guild)),
                        });
                        continue;
                    }
                    let here = mark != Some(Mark::Away);
                    if hot {
                        cv.rrect(r, self.px(t.shape.radius as f32), c.hover);
                    }
                    let u = self.d.users.get(&id).cloned().unwrap_or_default();
                    let rh = r.h;
                    let s = self.px(m.picture);
                    let ar = Rect::new(x, r.y + (rh - s) / 2, s, s);
                    self.avatar_in(cv, &r, ar, &u, guild);
                    if !here {
                        cv.fill(ar, with_alpha(bg, 150));
                    }
                    self.mark_view(cv, ar, mark.unwrap_or_default(), bg);
                    let role = self.d.guild(guild).and_then(|g| g.color_of(id));
                    let (col, dot) = self.role_ink(role, c.text);
                    let col = if here { col } else { c.faint };
                    let mut tx = ar.right() + if flux { self.px(10.) } else { pad };
                    if let Some(col) = dot.filter(|_| here) {
                        let d = self.px(8.0);
                        cv.rrect(Rect::new(tx, r.y + (rh - d) / 2, d, d), d / 2, col);
                        tx += d + self.px(5.0);
                    }
                    let mut tw = r.right() - tx - pad;
                    self.hits.push(Hit {
                        r: r.intersect(&area),
                        act: Act::Profile(id),
                        alt: Some(Act::PersonMenu(id, guild)),
                    });
                    if hot && self.can_message(id) {
                        let w = self.sign_w(Sign::Message).min(tw / 2);
                        let b = Rect::new(r.right() - w, r.y, w, rh);
                        let ink = if self.hot(&b) { c.bright } else { c.accent };
                        self.sign(cv, Sign::Message, b, Face::Small, ink);
                        self.hits.push(Hit {
                            r: b.intersect(&area),
                            act: Act::Message(id),
                            alt: Some(Act::PersonMenu(id, guild)),
                        });
                        tw -= w;
                    }
                    let name = self.d.user_name(id, guild);
                    let mid = r.y + rh / 2;
                    let status = if self.cfg.streamer && guild != 0 {
                        String::new()
                    } else if !self.cfg.streamer && status.is_empty() {
                        self.d.activity(id, guild).map(|v| self.d.activity_label(v)).unwrap_or_default()
                    } else {
                        status
                    };
                    // The tag stands right after the name.
                    let bw = if u.bot { self.tw("BOT", Face::Tag) + self.px(8.0) } else { 0 };
                    let room = if u.bot { tw - bw - self.px(5.0) } else { tw };
                    let cy = if status.is_empty() { mid } else { mid - self.px(8.0) };
                    let nw = self.txt(cv, &name, tx, cy, room, Face::Name, col);
                    if u.bot && room > 0 {
                        let h = self.px(15.0);
                        let b = Rect::new(tx + nw + self.px(5.0), cy - h / 2, bw, h);
                        cv.rrect(b, self.px(t.shape.radius as f32).min(self.px(4.0)), c.accent);
                        self.centre(cv, "BOT", b, Face::Tag, c.on_accent);
                    }
                    if !status.is_empty() {
                        let status = self.veil(&status);
                        self.txt(cv, &status, tx, mid + self.px(8.0), tw, Face::Small, c.muted);
                    }
                }
            }
        }
        self.bar_beside(cv, Pane::People, area, total as i32 * rh + top + pad, scroll as f32);
    }

    fn search_view(&mut self, cv: &mut Canvas, area: Rect) {
        let f = self.found_view(cv, area);
        self.offers_view(cv, f);
    }

    /// The field and what was found. Gives where the field is.
    fn found_view(&mut self, cv: &mut Canvas, area: Rect) -> Rect {
        let t = self.theme.clone();
        let c = &t.colors;
        let Some(mut s) = self.search.take() else { return Rect::default() };
        let pad = self.px(12.0);
        let fh = self.px(if self.touch.on { 44. } else { 34. });
        let close = self.px(if self.touch.on { 44. } else { 28. });
        let f = Rect::new(area.x + pad, (self.px(48.0) - fh) / 2, area.w - 2 * pad - close, fh);
        if s.focus {
            self.field(cv, f, &s.q, "Search messages");
        } else {
            cv.boxed(f, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.input);
            let (q, col) = if s.q.is_empty() { ("Search messages", c.faint) } else { (s.q.as_str(), c.text) };
            self.txt(cv, q, f.x + self.px(10.0), f.y + fh / 2, f.w - self.px(24.0), Face::Ui, col);
        }
        self.on(f, Act::SearchField);
        let cross = Rect::new(f.right() + self.px(8.0), f.y + (fh - close) / 2, close, close);
        self.cross(cv, cross, Act::CloseSearch);
        let tools =
            Rect::new(f.x, f.bottom() + self.px(3.0), area.w - 2 * pad, self.px(if self.touch.on { 44. } else { 28. }));
        self.search_tools_view(cv, &s, tools);
        let top = tools.bottom() + self.px(3.0);
        self.rule(cv, area.x, top, area.w);
        let view = Rect::new(area.x, top + self.px(3.0), area.w, area.h - top - self.px(3.0));
        // A page without anything still leads to the others.
        let list = !s.hits.is_empty() || s.page > 1;
        let note = match (&s.error, &s.done) {
            _ if list => "",
            (Some(e), _) => e,
            (_, None) if self.touch.on => "",
            (_, None) if s.offers.is_empty() => "Enter searches this server or conversation.",
            _ if s.done.is_none() => "",
            _ if s.busy => "Searching",
            _ => "No matches. Try fewer words or filters.",
        };
        let col = if s.error.is_some() { c.danger } else { c.muted };
        self.txt(cv, note, view.x + pad, view.y + self.px(22.0), view.w - 2 * pad, Face::Small, col);
        if list {
            let style = self.found_style(false);
            let hs = self.cards(&s.hits, view.w - 2 * pad, style);
            self.hits_view(cv, &mut s, view, &hs, style, Pane::Found);
        }
        self.search = Some(s);
        Rect { h: top - f.y, ..f }
    }

    /// The pinned messages, below their button.
    fn pins_view(&mut self, cv: &mut Canvas, s: &mut Search) {
        let c = self.theme.colors.clone();
        let (gap, edge) = (self.px(8.0), self.px(3.0));
        // The conversation ends where the list of people begins.
        let right = if self.area_msgs.empty() { self.size.0 } else { self.area_right.x };
        let w = self.px(400.0).min(right - 2 * gap);
        let top = self.px(48.0) + edge + gap;
        let head = self.px(40.0);
        let style = self.found_style(true);
        let hs = self.cards(&s.hits, w - 2 * edge - 2 * self.px(12.0), style);
        let all = if hs.is_empty() && !s.pin_page() { self.px(34.0) } else { self.hits_height(s, &hs, 1) + gap };
        let h = (head + all + edge).min(self.size.1 * 7 / 10);
        let r = Rect::new(right - gap - w, top, w, h);
        self.panel(cv, r);
        let (x, tw) = (r.x + self.px(12.0) + edge, r.w - 2 * self.px(12.0) - 2 * edge);
        self.txt(cv, "Pinned messages", x, r.y + head / 2, tw, Face::Name, c.bright);
        let view = Rect::new(r.x + edge, r.y + head, r.w - 2 * edge, r.h - head - edge);
        if hs.is_empty() && !s.pin_page() {
            let (note, col) = match &s.error {
                Some(e) => (e.as_str(), c.danger),
                _ if s.busy => ("Loading", c.muted),
                _ => ("Nothing is pinned here.", c.muted),
            };
            self.txt(cv, note, x, view.y + self.px(12.0), tw, Face::Small, col);
        } else {
            self.hits_view(cv, s, view, &hs, style, Pane::Page);
        }
    }

    /// How they are listed. All pins are from one channel, and so is a private conversation.
    fn found_style(&self, pins: bool) -> found::Style {
        found::Style { places: !pins && self.guild_of(self.chan) != 0, hides: true, inbox: false }
    }

    fn hits_height(&self, s: &Search, hs: &[(i32, i32)], pages: u32) -> i32 {
        let more = match pages {
            2.. => 2 * self.px(found::PAGER),
            _ if s.pin_page() => self.px(44.0),
            _ => 0,
        };
        self.px(30.0) + self.cards_high(hs) + more
    }

    /// Draws a list of messages below how many there are. `hs` is what `cards` gave.
    fn hits_view(
        &mut self,
        cv: &mut Canvas,
        s: &mut Search,
        view: Rect,
        hs: &[(i32, i32)],
        style: found::Style,
        pane: Pane,
    ) {
        let c = self.theme.colors.clone();
        let (pad, line) = (self.px(12.0), self.px(30.0));
        let (x, w) = (view.x + pad, view.w - 2 * pad);
        // The pins go on below, and what was found has pages.
        let pages = if matches!(pane, Pane::Found) { found::pages(s.total).max(s.page) } else { 1 };
        let all = self.hits_height(s, hs, pages);
        s.scroll = s.scroll.min((all - view.h).max(0) as f32);
        let y = view.y - s.scroll as i32;
        let old = cv.push_clip(view);
        let count = if let Some(e) = s.error.as_ref().filter(|_| matches!(pane, Pane::Found)) {
            e.clone()
        } else if pages > 1 && s.busy {
            "Loading".into()
        } else if s.before.is_some() {
            format!("{} loaded", s.hits.len())
        } else if s.total == 1 {
            "1 message".into()
        } else {
            format!("{} messages", s.total.max(s.hits.len() as u32))
        };
        let mut room = w;
        if s.error.is_some() && matches!(pane, Pane::Found) {
            let bw = self.tw("Try again", Face::Ui) + self.px(16.0);
            let r = Rect::new(x + w - bw, y + self.px(2.0), bw, line - self.px(4.0));
            self.button(cv, r, "Try again", Act::MoreFound, false);
            if let Some(h) = self.hits.last_mut() {
                h.r = h.r.intersect(&view);
            }
            room -= bw;
        }
        self.txt(cv, &count, x, y + line / 2, room, Face::Small, c.muted);
        let mut top = y + line;
        if pages > 1 {
            let h = self.px(found::PAGER);
            self.pager_view(cv, Rect::new(x, top, w, h), view, (s.page.max(1), pages), &Act::FoundPage);
            top += h;
            let end = Rect::new(x, top + self.cards_high(hs), w, h);
            self.pager_view(cv, end, view, (s.page.max(1), pages), &Act::FoundPage);
        }
        self.cards_view(cv, &s.hits, hs, Rect::new(x, top, w, 0), view, style);
        if s.pin_page() {
            let r = Rect::new(x, y + line + self.cards_high(hs) + self.px(4.0), w, self.px(34.0));
            if s.busy {
                self.centre(cv, "Loading", r, Face::Ui, c.muted);
            } else if !r.intersect(&view).empty() {
                let label = if s.error.is_some() { "Try again" } else { "Show more" };
                self.button(cv, r, label, Act::MoreFound, false);
                if let Some(h) = self.hits.last_mut() {
                    h.r = h.r.intersect(&view);
                }
            }
        }
        cv.clip = old;
        self.bar_beside(cv, pane, view, all, s.scroll);
    }

    fn popup_view(&mut self, cv: &mut Canvas) {
        let Some(p) = self.popup.take() else { return };
        if let Some(u) = self.under.take() {
            // Keys go to the window on top.
            let line = std::mem::take(&mut self.line);
            self.under = Some(Box::new(self.draw_popup(cv, *u)));
            self.line = line;
        }
        // Everything below stops reacting while a popup is open, but the buttons in the
        // message box lead from one of their menus straight to the next.
        let picker = matches!(p, Popup::Picker { react: None, .. });
        let beside = |a: &Act| picker && matches!(a, Act::Picker(_, None) | Act::Record(crate::audio::Record::Start));
        let kept: Vec<Hit> = self.hits.drain(..).filter(|h| beside(&h.act)).collect();
        self.signs.retain(|s| kept.iter().any(|h| h.r == s.0));
        let (w, h) = self.size;
        self.on(Rect::new(0, 0, w, h), Act::Close);
        self.hits.extend(kept);
        self.popup_uncover();
        self.popup = Some(self.draw_popup(cv, p));
        self.popup_fade(cv);
    }

    fn draw_popup(&mut self, cv: &mut Canvas, mut p: Popup) -> Popup {
        if self.cfg.streamer && p.private_form() {
            self.shell(cv, "Hidden in streamer mode", vec![]);
            return p;
        }
        match &mut p {
            Popup::Menu { x, y, items } => self.menu_view(cv, *x, *y, items),
            Popup::Switcher { q, sel, items } => self.switcher_view(cv, q, *sel, items),
            Popup::Accounts { sel } => self.accounts_view(cv, *sel),
            Popup::Forward(f) => self.forward_view(cv, f),
            Popup::Audience { scroll } => self.audience_view(cv, scroll),
            Popup::Gate(id, scope, _) => self.gate_view(cv, *id, *scope),
            Popup::Topic { scroll } => self.topic_view(cv, scroll),
            Popup::Zoom(z) => self.zoom_view(cv, z),
            Popup::Movie => self.movie_large(cv),
            Popup::Ask(a) => self.ask_view(cv, a),
            Popup::Verify(f) => self.verify_view(cv, f),
            Popup::Zone(p) => self.zone_view(cv, p),
            Popup::Fonts(p) => self.font_list(cv, p),
            Popup::File(w) => self.whole_view(cv, w),
            Popup::Languages(l) => self.languages_view(cv, l),
            Popup::Note(f) => self.note_view(cv, f),
            Popup::Bug(f) => self.trouble_view(cv, f),
            Popup::Way(w) => self.way_view(cv, w),
            Popup::Picker { tab, q, react, scroll } => *scroll = self.picker_view(cv, *tab, q, *react, *scroll),
            Popup::Profile(s) => s.scroll = self.profile_view(cv, s),
            Popup::Settings { page, scroll, q } => *scroll = self.settings_view(cv, *page, *scroll, q),
            Popup::Admin(a) => self.admin_view(cv, a),
            Popup::Make(m) => self.make_view(cv, m),
            Popup::Case(c) => self.case_view(cv, c),
            Popup::Report(r) => self.report_view(cv, r),
            Popup::Maker(m) => self.maker_view(cv, m),
            Popup::Threads(t) => self.threads_view(cv, t),
            Popup::Friends { circle, q, scroll } => *scroll = self.friends_view(cv, *circle, q, *scroll),
            Popup::Inbox(i) => self.inbox_view(cv, i),
            Popup::News { all, scroll } => *scroll = self.news_view(cv, *all, *scroll),
            Popup::Places(p) => self.join_view(cv, p),
            Popup::Group(p) => self.group_view(cv, p),
            Popup::Invite(f) => self.invite_view(cv, f),
            Popup::Polls(panel) => self.poll_panel(cv, panel),
            Popup::Pins(s) => self.pins_view(cv, s),
            Popup::Who(w) => self.who_view(cv, w),
            Popup::Piece(c) => self.piece_view(cv, c),
        }
        p
    }

    fn menu_view(&mut self, cv: &mut Canvas, x: i32, y: i32, items: &[(String, Act)]) {
        let t = self.theme.clone();
        let c = &t.colors;
        let phone = self.touch.on;
        let p = self.px(if phone { 8.0 } else { 5.0 });
        let gap = crate::admin::gap();
        let items = menu::rows(items, &gap);
        // A volume needs room for both its label and its track. Only the other rows shrink.
        let volume = self.px(50.0);
        let sliders = items.iter().filter(|(_, a)| matches!(a, Act::Volume(_) | Act::Quicks(_))).count() as i32;
        let lines = items.iter().filter(|(_, a)| matches!(a, Act::Block)).count() as i32;
        let thirds = (items.len() as i32 - sliders - lines) * 3 + lines;
        let fit = (self.size.1 - 4 * p - sliders * volume) * 3 / thirds.max(3);
        let rh = if phone {
            self.px(48.0)
        } else if fit >= self.px(t.fonts.size + 3.0) {
            fit.min(self.px(32.0))
        } else {
            self.px(26.0)
        };
        // A question has no use for them.
        let asking = matches!(items.last(), Some((_, Act::Close)));
        let drawn = items.iter().filter(|(s, a)| menu::glyph(s, a).is_some()).count();
        // One drawing alone would only push the words of all the others aside.
        let enough = if phone { drawn * 2 > items.len() - lines as usize } else { drawn > 0 };
        let icons = self.cfg.icons && !asking && enough;
        let side = self.px(if phone { 22.0 } else { 18.0 }).min(rh);
        let tail = if icons { side + self.px(14.0) } else { 0 };
        let mut w = self.px(if icons { 200.0 } else { 150.0 });
        for (s, a) in &items {
            // A volume has its percentage behind it.
            let more = match a {
                Act::Volume(_) => self.tw("100%", Face::Small) + self.px(8.0),
                Act::PickStream(_) | Act::Overview(_) => self.px(24.0),
                Act::Text(t, _) => self.tw(t.keys(), Face::Small) + self.px(16.0),
                _ => 0,
            };
            w = w.max(self.tw(s, Face::Ui) + more + self.px(34.0) + tail);
        }
        if sliders > 0 {
            w = w.max(self.px(230.0));
        }
        // Confirmations often name both a source and a destination.
        let asks = items.len() == 2 && matches!(items[1].1, Act::Close);
        if !asks {
            w = w.min(self.px(360.0));
        }
        let w = if phone { self.size.0 } else { w.min(self.size.0 - 2 * p) };
        let room = w - 2 * p - self.px(16.0) - tail;
        let split = if asks && self.size.1 >= 3 * rh + 4 * p && self.tw(&items[0].0, Face::Ui) > room {
            let question = &items[0].0;
            question.match_indices(' ').min_by_key(|(i, _)| i.abs_diff(question.len() / 2)).map(|(i, _)| i)
        } else {
            None
        };
        let tall = |a: &Act| match a {
            Act::Volume(_) | Act::Quicks(_) => volume,
            Act::Block => rh / 3,
            Act::Close => rh,
            _ if split.is_some() => 2 * rh,
            _ => rh,
        };
        let total = items.iter().map(|(_, a)| tall(a)).sum::<i32>();
        let (r, view) = if phone {
            let grip = self.px(phone::HANDLE);
            let r = self.sheet_panel(cv, (total + grip + p).min(self.size.1 * 4 / 5));
            (r, Rect::new(r.x + p, r.y + grip, r.w - 2 * p, r.h - grip - p))
        } else {
            let h = (total + 2 * p).min(self.size.1 - 2 * p);
            let r = Rect::new(x.min(self.size.0 - w - p).max(0), y.min(self.size.1 - h - p).max(0), w, h);
            self.panel(cv, r);
            (r, r.inset(p))
        };
        self.menu_scroll = self.menu_scroll.min((total - view.h).max(0) as f32);
        let mut y = view.y - self.menu_scroll as i32;
        let old = cv.push_clip(view);
        for (i, (s, a)) in items.iter().enumerate() {
            let row = Rect::new(r.x + p, y, r.w - 2 * p, tall(a));
            y += row.h;
            let seen = row.intersect(&view);
            if seen.empty() {
                continue;
            }
            if let Act::Volume(u) = a {
                self.volume_row(cv, row, *u);
                self.hits.last_mut().unwrap().r = seen;
                continue;
            }
            if let Some(on) = self.ticked(a, self.watch.as_ref()) {
                self.tick_row(cv, row, view, s, a.clone(), on);
                continue;
            }
            if let Act::Quicks(id) = a {
                self.quick_row(cv, row, *id, view);
                continue;
            }
            if s.is_empty() {
                cv.fill(Rect::new(row.x, row.y + row.h / 2, row.w, self.px(1.0)), c.border);
                self.on(seen, Act::Block);
                continue;
            }
            // While a volume is dragged, nothing else lights up.
            let off = matches!(a, Act::Text(_, false));
            let hot = self.hot(&seen) && self.slide.is_none() && !off;
            if hot {
                cv.rrect(row, self.px(t.shape.radius as f32), c.selected);
            }
            let danger =
                if matches!(items.last(), Some((_, Act::Close))) { i + 2 == items.len() } else { menu::red(s, a) };
            let col = if hot {
                c.selected_text
            } else if danger {
                c.danger
            } else if off {
                c.faint
            } else {
                c.text
            };
            let s = if let Act::LocalMute(u) = a { self.local_label(*u) } else { s };
            let face = if matches!(a, Act::Device(_)) { Face::Device } else { Face::Ui };
            // With fingers the drawings are what is looked for, so they come first.
            let lead = if phone { tail } else { 0 };
            let x = row.x + self.px(10.0) + lead;
            let cy = row.y + rh / 2;
            if let Some(at) = split.filter(|_| i == 0) {
                self.txt(cv, &s[..at], x, cy, room, face, col);
                self.txt(cv, &s[at + 1..], x, cy + rh, room, face, col);
            } else {
                self.txt(cv, s, x, cy, room, face, col);
            }
            if let Act::Text(t, _) = a {
                if !phone {
                    let w = self.tw(t.keys(), Face::Small);
                    let faint = if hot { col } else { c.faint };
                    self.txt(cv, t.keys(), row.right() - w - self.px(10.0), cy, w, Face::Small, faint);
                }
            }
            if let Some(sign) = menu::glyph(s, a).filter(|_| icons) {
                let left = if phone { row.x + self.px(10.0) } else { row.right() - side - self.px(8.0) };
                let at = Rect::new(left, row.y, side, rh);
                let faint = if hot || danger { col } else { c.muted };
                self.drawing(cv, sign, at, side, faint);
            }
            self.on(seen, a.clone());
        }
        cv.clip = old;
        if total > view.h && !view.empty() {
            let thumb = (view.h * view.h / total).max(p);
            let top = self.menu_scroll as i32 * (view.h - thumb) / (total - view.h);
            cv.fill(Rect::new(view.right(), view.y + top, self.px(2.0), thumb), c.muted);
        }
    }

    /// Keep the selection and any buttons below the results in the window.
    pub(crate) fn result_panel(
        &self,
        count: usize,
        sel: usize,
        fixed: i32,
        row: i32,
    ) -> (Rect, std::ops::Range<usize>) {
        let p = self.px(12.0);
        let w = self.px(460.0).min(self.size.0 - 2 * p);
        let fit = ((self.size.1 - fixed - 2 * p) / row.max(1)).max(1) as usize;
        let shown = count.min(fit);
        let first = sel.saturating_sub(shown / 2).min(count - shown);
        let h = fixed + shown.max(1) as i32 * row;
        let y = (self.size.1 / 6).min(self.size.1 - h - p).max(0);
        (Rect::new((self.size.0 - w) / 2, y, w, h), first..first + shown)
    }

    fn switcher_view(&mut self, cv: &mut Canvas, q: &str, sel: usize, items: &[crate::switcher::Choice]) {
        use crate::switcher::Choice;
        let t = self.theme.clone();
        let c = &t.colors;
        let drafts = q.trim_start().starts_with("draft:");
        #[cfg(target_os = "android")]
        let sharing = self.sharing();
        #[cfg(not(target_os = "android"))]
        let sharing = false;
        let phone = self.touch.on;
        let rh = self.px(if phone { 58. } else { 32. });
        let (p, fh) = (self.px(12.0), self.target_height(36.0));
        let (r, rows) = if phone {
            let r = self.full_panel(cv);
            (r, 0..items.len())
        } else {
            let (r, rows) = self.result_panel(items.len(), sel, fh + 3 * p, rh);
            self.panel(cv, r);
            (r, rows)
        };
        let w = r.w;
        let mut field = Rect::new(r.x + p, r.y + p, w - 2 * p, fh);
        if phone {
            let back = Rect::new(self.px(4.), field.y, fh, fh);
            self.sign_button(cv, back, Sign::Back, Act::Close);
            field.x = back.right() + self.px(4.);
            field.w = r.right() - p - field.x;
        }
        if !sharing && (drafts || self.has_draft(self.chan) || !self.drafts.is_empty()) {
            let bw = self.tw("Drafts", Face::Ui) + 2 * p;
            let button = Rect::new(field.right() - bw, field.y, bw, fh);
            self.button(cv, button, "Drafts", if drafts { Act::Switcher } else { Act::Drafts }, drafts);
            field.w -= bw + p;
        }
        let hint = if sharing {
            "Share to a conversation"
        } else if phone {
            "Find a conversation"
        } else {
            "Channels, people, settings or >commands"
        };
        self.field(cv, field, q, hint);
        let mut y = r.y + 2 * p + fh;
        if items.is_empty() {
            self.txt(cv, "No matches. Try a shorter name.", r.x + 2 * p, y + rh / 2, w, Face::Ui, c.muted);
        }
        let view = Rect::new(r.x, y, r.w, (r.bottom() - p - y).max(0));
        let old = cv.push_clip(if phone { view } else { cv.clip });
        if phone {
            self.menu_scroll = self.menu_scroll.min((items.len() as i32 * rh - view.h).max(0) as f32);
            y -= self.menu_scroll as i32;
        }
        for i in rows {
            let choice = items[i];
            let row = Rect::new(r.x + p, y, w - 2 * p, rh);
            if phone && row.intersect(&view).empty() {
                y += rh;
                continue;
            }
            let on = !phone && i == sel;
            if on || self.hot(&row) {
                cv.rrect(row, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
            }
            let (mark, name, about) = match choice {
                Choice::Channel(id) if self.d.sees(id) => {
                    let ch = &self.d.channels[&id];
                    let server = self.d.guild(ch.guild_id).map(|g| g.name.clone()).unwrap_or_default();
                    (ch.mark(), self.d.chan_name(id), server)
                }
                Choice::Channel(_) => ("", "Unavailable".into(), String::new()),
                Choice::Settings(name, _) => ("", name.into(), "Settings".into()),
                Choice::Command(cmd) => {
                    let key = self
                        .cfg
                        .keys
                        .of(cmd)
                        .filter(|_| !self.touch.on)
                        .map_or_else(|| "Command".into(), |k| k.to_string());
                    (">", crate::keys::label(cmd).into(), key)
                }
            };
            let col = if on { c.selected_text } else { c.text };
            let direct = match choice {
                Choice::Channel(id) => self.d.channels.get(&id).filter(|c| c.is_dm() && self.d.sees(id)).cloned(),
                _ => None,
            };
            let side = self.px(if phone {
                32.
            } else if direct.is_some() {
                24.
            } else if self.cfg.icons {
                16.
            } else {
                8.
            });
            let sign = Rect::new(row.x + p, y, side, rh);
            let ink = if on { col } else { c.faint };
            match choice {
                _ if direct.is_some() => {
                    let bg = if on { c.selected } else { c.raised };
                    let av = Rect::new(sign.x, y + (rh - side) / 2, side, side);
                    self.direct_picture(cv, direct.as_ref().unwrap(), av, &row, &name, bg);
                }
                Choice::Channel(id) if self.d.sees(id) => {
                    let ch = self.d.channels[&id].clone();
                    self.chan_mark(cv, &ch, sign, ink);
                }
                _ => self.mark_txt(cv, mark, sign, ink),
            }
            let tx = sign.right() + self.px(if direct.is_some() { 8. } else { 4. });
            if phone {
                let room = row.right() - tx - p;
                let who = direct
                    .as_ref()
                    .filter(|c| c.kind == 1)
                    .and_then(|c| c.recipients.first())
                    .map(|u| self.handle_of(u));
                let about = who.as_deref().unwrap_or(&about);
                let cy = y + rh / 2;
                let lines = self.wrap(&name, room, Face::Name);
                if lines.len() > 1 {
                    let step = self.px(18.);
                    let y = if about.is_empty() { cy - step / 2 } else { cy - step };
                    self.txt(cv, &lines[0], tx, y, room, Face::Name, col);
                    self.txt(cv, &lines[1], tx, y + step, room, Face::Name, col);
                    self.txt(cv, about, tx, cy + step, room, Face::Small, c.muted);
                } else {
                    let up = if about.is_empty() { 0 } else { self.px(10.) };
                    self.txt(cv, &name, tx, cy - up, room, Face::Name, col);
                    self.txt(cv, about, tx, cy + self.px(11.), room, Face::Small, c.muted);
                }
                self.on(row.intersect(&view), choice.act());
                y += rh;
                continue;
            }
            let gw = self.tw(&about, Face::Small).min(w / 3);
            let room = row.right() - gw - 2 * p - tx;
            // A long name leaves some room for the one it is known by.
            let known = direct.as_ref().filter(|c| c.kind == 1).and_then(|c| c.recipients.first());
            let most = if known.is_some() { room * 3 / 5 } else { room };
            let nw = self.txt(cv, &name, tx, row.y + rh / 2, most, Face::Name, col);
            if let Some(handle) = known.map(|u| self.handle_of(u)) {
                let x = tx + nw + self.px(8.0);
                let ink = if on { col } else { c.muted };
                self.txt(cv, &handle, x, row.y + rh / 2, (tx + room - x).max(0), Face::Small, ink);
            }
            self.txt(cv, &about, row.right() - gw - p, row.y + rh / 2, gw, Face::Small, if on { col } else { c.muted });
            self.on(row, choice.act());
            y += rh;
        }
        cv.clip = old;
    }

    fn zoom_image(&mut self, cv: &mut Canvas, z: &Zoom) {
        let c = self.theme.colors.clone();
        let (iw, ih) = z.fitted(self.size, self.scale);
        let r = z.rect(self.size, self.scale);
        let local = z.proxy.starts_with("waiting:");
        let (pw, ph) = if z.anim { crate::images::lively(iw as u32, ih as u32) } else { (iw as u32, ih as u32) };
        let req = if z.film {
            ImgReq::film(&z.proxy, pw, ph)
        } else {
            ImgReq { url: sized(&z.proxy, pw, z.anim), w: pw, h: ph, animate: z.anim }
        };
        if local {
            match &self.large {
                Some(i) => cv.image(r, i, 0),
                None => self.centre(cv, "Loading", r, Face::Ui, c.muted),
            }
        } else if !self.pic_or_preview(cv, r, &req, 0, z.preview) {
            self.centre(cv, "This picture could not be loaded.", r, Face::Ui, c.muted);
        }
        // Up close, a sharper one replaces the blurred one once it is there.
        let k = if local { 1.0 } else { z.sharp(iw) };
        if k > 1.0 {
            let (sw, sh) = ((iw as f32 * k) as u32, (ih as f32 * k) as u32);
            let req = ImgReq { url: sized(&z.proxy, sw, false), w: sw, h: sh, animate: false };
            let (_, pic, fetch) = self.imgs.at(&req, r.intersect(&cv.clip));
            if let Pic::Still(i) = pic {
                cv.image(r, i, 0);
            }
            if fetch {
                self.net.image(req);
            }
        }
    }

    fn zoom_view(&mut self, cv: &mut Canvas, z: &Zoom) {
        let c = self.theme.colors.clone();
        let (w, h) = self.size;
        cv.fill(Rect::new(0, 0, w, h), with_alpha(c.bg, 235));
        let bar = self.px(52.0);
        let local = z.proxy.starts_with("waiting:");
        let r = z.rect(self.size, self.scale);
        if self.touch.on && z.k <= 1. && z.off.0 != 0. {
            let step = if z.off.0 < 0. { 1 } else { -1 };
            if let Some(mut next) = self.beside_picture(z.attachment, step) {
                next.off.0 = z.off.0 + (step * w) as f32;
                self.zoom_image(cv, &next);
            }
        }
        self.zoom_image(cv, z);
        self.on(r, Act::Grab);
        self.picture_head(cv, z);
        // The controls stay readable on top of a large picture.
        let shown = (r.w as f32 / self.scale / z.w.max(1) as f32 * 100.0).round();
        let mut acts = vec![
            ("-".to_string(), self.px(32.0), Act::ZoomBy(-1)),
            (format!("{shown}%"), self.px(64.0), Act::ZoomBy(0)),
            ("+".into(), self.px(32.0), Act::ZoomBy(1)),
        ];
        if !self.hide_downloads(self.chan) {
            let label = if w < self.px(500.) { "Copy" } else { "Copy picture" };
            acts.push((label.into(), self.tw(label, Face::Ui) + self.px(20.), Act::CopyPicture(z.still())));
        }
        // A picture not yet sent has no original to open.
        if !local && !self.hide_downloads(self.chan) {
            let save = Act::Save(z.open.clone(), crate::save::name_in(&z.open));
            let open = if w < self.px(500.) { "Open" } else { "Open original" };
            for (s, act) in [("Save", save), (open, self.original(&z.open, &z.proxy, false))] {
                acts.push((s.into(), self.tw(s, Face::Ui) + self.px(24.0), act));
            }
        }
        let (pad, gap) = (self.px(4.0), self.px(4.0));
        let width = acts.iter().map(|a| a.1 + gap).sum::<i32>() - gap + 2 * pad;
        let all = Rect::new((w - width) / 2, h - bar + self.px(6.0), width, self.px(40.0));
        self.panel(cv, all);
        let mut x = all.x + pad;
        for (s, w, act) in acts {
            self.button(cv, Rect::new(x, all.y + pad, w, all.h - 2 * pad), &s, act, false);
            x += w + gap;
        }
    }

    fn picker_view(&mut self, cv: &mut Canvas, tab: Tab, q: &str, react: Option<Id>, scroll: f32) -> f32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let p = self.px(10.0);
        let w = self.px(468.0).min(self.size.0 - 2 * p);
        let h = self.px(500.0).min(self.size.1 - self.px(90.0));
        let phone = self.touch.on;
        let (r, w) = if phone {
            let h = (self.size.1 * 2 / 3).max(self.px(300.0)).min(self.size.1);
            (self.sheet_panel(cv, h), self.size.0)
        } else {
            let r = Rect::new(self.size.0 - w - self.px(14.0), self.size.1 - h - self.px(66.0), w, h);
            self.panel(cv, r);
            (r, w)
        };
        let th = self.px(if phone { 44.0 } else { 30.0 });
        let mut y = r.y + if phone { self.px(phone::HANDLE) } else { p };
        if react.is_none() && !self.choosing_status() {
            let tabs =
                [("Favourites", Tab::Favs), ("GIFs", Tab::Gifs), ("Emoji", Tab::Emoji), ("Stickers", Tab::Stickers)];
            let gifs = self.net.http.gifs;
            let tw = (w - 2 * p) / if gifs { 4 } else { 3 };
            for (i, (s, k)) in tabs.into_iter().filter(|(_, k)| gifs || *k != Tab::Gifs).enumerate() {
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
        let line = self.px(if phone { 44.0 } else { 34.0 });
        self.field(cv, Rect::new(r.x + p, y, w - 2 * p, line), q, hint);
        y += line + self.px(8.0);
        let foot = self.px(if phone { 44.0 } else { 24.0 });
        let grid = Rect::new(r.x + p, y, w - 2 * p, r.bottom() - y - foot - self.px(4.0));
        let old = cv.push_clip(grid);
        let first = self.hits.len();
        let (total, mut note) = match tab {
            Tab::Favs | Tab::Gifs => self.media_grid(cv, grid, tab, scroll),
            Tab::Emoji => self.emoji_grid(cv, grid, q, scroll),
            Tab::Stickers => self.sticker_grid(cv, grid, q, scroll),
        };
        cv.clip = old;
        for h in &mut self.hits[first..] {
            h.r = h.r.intersect(&grid);
        }
        let mut room = grid.w;
        if tab == Tab::Emoji {
            let strip = Rect::new(grid.x, r.bottom() - foot - self.px(3.0), grid.w, foot);
            room = self.tones(cv, strip, &mut note);
        }
        if matches!(tab, Tab::Favs | Tab::Gifs) {
            // The same switch as in the settings, so it counts everywhere.
            let s = if self.cfg.animate { "Autoplay on" } else { "Autoplay off" };
            let bw = self.tw(s, Face::Small) + 2 * p;
            let b = Rect::new(grid.right() - bw, r.bottom() - foot - self.px(3.0), bw, foot);
            self.button(cv, b, "", Act::Flip(crate::me::Flip::Animate), false);
            let col = if self.hot(&b) { c.bright } else { c.text };
            self.centre(cv, s, b, Face::Small, col);
            room -= bw + p;
        }
        if total == 0 {
            let old = cv.push_clip(grid);
            let loading = matches!(tab, Tab::Favs | Tab::Gifs) && self.grid_busy;
            let hint = match tab {
                _ if loading => "",
                _ if !q.trim().is_empty() => "Try a shorter search.",
                Tab::Favs if self.touch.on => "Hold a GIF to save it.",
                Tab::Favs => "Right-click a GIF to add it here.",
                _ => "",
            };
            let gap = self.px(24.0);
            let pair = !hint.is_empty() && grid.h >= gap * 2;
            let title = if pair { Rect { h: grid.h - gap, ..grid } } else { grid };
            self.centre(cv, &note, title, Face::Name, c.text);
            if pair {
                self.centre(cv, hint, Rect { y: title.y + gap, ..title }, Face::Small, c.muted);
            }
            cv.clip = old;
        } else {
            self.txt(cv, &note, grid.x, r.bottom() - foot / 2 - self.px(3.0), room, Face::Small, c.muted);
        }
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
            film: bool,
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
                    film: false,
                    name: g.title.clone(),
                    act,
                    alt,
                });
            }
        } else {
            for f in &self.favs {
                let (act, alt) = (Act::Fav(Box::new(f.clone())), Act::AskUnFav(f.id));
                let (url, w, h) = match gif_preview(&f.media) {
                    Some(m) => (m.proxy_src.clone(), m.width, m.height),
                    None => (self.net.http.passed(&f.proxy_url, &f.url), f.width, f.height),
                };
                let gif = f.kind == "gif" || f.is_gifv;
                let film = gif && f.media.is_empty() && f.content_type.starts_with("video/") && crate::web(&url);
                // Older favourites don't say whether a picture moves.
                let anim = gif || f.content_type.starts_with("image/");
                cells.push(Cell { url, w, h, anim, film, name: f.name.clone(), act, alt });
            }
        }
        let gap = self.px(6.0);
        let cw = (grid.w - gap) / 2;
        let mut cols = [0i32; 2];
        let mut note = match tab {
            _ if self.grid_busy => "Loading".into(),
            _ if cells.is_empty() => "Nothing found.".into(),
            Tab::Favs if self.touch.on => "Hold to remove".into(),
            _ if self.touch.on => "Hold to save".into(),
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
                let (w, h) = (cw as u32, ch as u32);
                let req = if e.film {
                    ImgReq::film(&e.url, w, h)
                } else {
                    ImgReq { url: sized(&e.url, w, e.anim), w, h, animate: e.anim }
                };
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

    pub(crate) fn emoji_grid(&mut self, cv: &mut Canvas, grid: Rect, q: &str, scroll: f32) -> (i32, String) {
        let c = self.theme.colors.clone();
        let q = q.trim().trim_matches(':').to_lowercase();
        let here = self.guild_of(self.chan);
        let cell = self.px(if self.touch.on { 46. } else { 42. });
        let cols = (grid.w / cell).max(1);
        let head = self.px(26.0);
        let mut y = grid.y - scroll as i32;
        let start = y;
        let mut note = String::new();

        // Favourites are stored as unicode:<name> or custom:<guild>:<id>.
        let chan = match self.popup {
            Some(Popup::Polls(crate::polls::Panel::Form(c))) => c,
            _ => self.chan,
        };
        let may = |g: Id| if self.choosing_status() { self.d.global_emoji } else { self.d.may_use_emoji(chan, g) };
        let mut sections: Vec<(String, Vec<Emoji>)> = Vec::new();
        let uni = |e: &'static emojis::Emoji| Emoji { id: 0, name: e.as_str().into(), animated: false };
        let resolve = |k: &String| {
            if let Some(n) = k.strip_prefix("unicode:") {
                return emojis::get(n)
                    .or_else(|| emojis::get_by_shortcode(n))
                    .or_else(|| text::emoji_named(n).and_then(emojis::get))
                    .filter(|e| text::has_picture(e))
                    .map(uni);
            }
            let id = crate::prefs::last_id(k)?;
            self.d.guilds.iter().filter(|g| may(g.id)).flat_map(|g| &g.emojis).find(|e| e.id == id).cloned()
        };
        let fav: Vec<_> = self.d.prefs.emoji.iter().filter_map(resolve).collect();
        let mut used = Vec::new();
        if q.is_empty() {
            for e in self.d.recent_emoji.iter().chain(&self.d.prefs.often_written).filter_map(resolve) {
                if !fav.contains(&e) && !used.contains(&e) {
                    used.push(e);
                    if used.len() == cols as usize * 2 {
                        break;
                    }
                }
            }
        }
        sections.push(("Favourites".into(), fav));
        sections.push(("Recently and often used".into(), used));
        let mut gs: Vec<&Guild> = self.d.guilds.iter().filter(|g| !g.emojis.is_empty() && may(g.id)).collect();
        gs.sort_by_key(|g| g.id != here);
        sections.extend(gs.iter().map(|g| (g.name.clone(), g.emojis.clone())));
        if q.is_empty() {
            for g in emojis::Group::iter() {
                sections.push((format!("{g:?}"), g.emojis().filter(|e| text::has_picture(e)).map(uni).collect()));
            }
        } else {
            for s in &mut sections {
                s.1.retain(|e| e.id != 0 && e.name.to_lowercase().contains(&q));
            }
            let also: HashSet<&str> = text::emoji_names().filter(|n| n.0.contains(&q)).map(|n| n.1).collect();
            let named = |e: &&'static emojis::Emoji| {
                text::has_picture(e)
                    && (e.name().contains(&q) || also.contains(e.as_str()) || e.shortcodes().any(|s| s.contains(&q)))
            };
            let hit = emojis::iter().filter(named);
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
                    let on = self.d.prefs.emoji.iter().any(|k| e.is_key(k));
                    note = format!("{}  {}", crate::tips::called(&e), if on { UNFAV } else { FAV });
                }
                let mut picked = e.clone();
                if e.id != 0 {
                    let req = self.emoji_req(&e, self.px(30.0));
                    self.pic(cv, r.inset(self.px(6.0)), &req, 0);
                } else {
                    picked.name = self.d.prefs.toned(&e.name).into();
                    self.centre(cv, &picked.name, r, Face::Emoji, c.text);
                }
                self.hits.push(Hit { r, act: Act::Emoji(picked), alt: Some(Act::FavEmoji(e)) });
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
            if !self.may_send_sticker(g.id) {
                continue;
            }
            let hit = g.stickers.iter().filter(|s| s.matches(&q)).map(|s| &s.image);
            v.extend(hit.map(|s| (!fav.contains(&s.id), g.id != here, s.clone())));
        }
        v.sort_by_key(|s| (s.0, s.1));
        let cols = 4;
        let cell = grid.w / cols;
        let mut note = if v.is_empty() {
            "No stickers.".to_string()
        } else if self.touch.on {
            String::new()
        } else {
            "Click to send".into()
        };
        let n = v.len() as i32;
        for (i, (other, _, s)) in v.into_iter().enumerate() {
            let (cx, cy) = (i as i32 % cols, i as i32 / cols);
            let r = Rect::new(grid.x + cx * cell, grid.y + cy * cell - scroll as i32, cell, cell);
            if r.intersect(&grid).empty() {
                continue;
            }
            if self.hot(&r) && self.hot(&grid) {
                cv.rrect(r, self.px(self.theme.shape.radius as f32), c.hover);
                note = format!("{}  {}", s.name, if other { FAV } else { UNFAV });
            }
            let ir = r.inset(self.px(6.0));
            let req = self.sticker_req(&s, ir.w);
            self.pic(cv, ir, &req, 0);
            self.hits.push(Hit { r, act: Act::Sticker(s.id), alt: Some(Act::FavSticker(s.id)) });
            if !other || self.hot(&r) && self.hot(&grid) {
                let b = Rect::new(r.right() - self.px(26.0), r.y + self.px(2.0), self.px(24.0), self.px(24.0));
                cv.rrect(b, self.px(self.theme.shape.radius as f32), with_alpha(c.raised, 220));
                let col = if !other || self.hot(&b) { c.accent } else { c.muted };
                self.sign(cv, if other { Sign::Save } else { Sign::Unsave }, b, Face::Ui, col);
                self.on(b, Act::FavSticker(s.id));
            }
        }
        ((n + cols - 1) / cols * cell, note)
    }
}

fn end_of(b: &TextBlock) -> Cursor {
    let n = b.buf.lines.len().saturating_sub(1);
    Cursor::new(n, b.buf.lines.last().map_or(0, |l| l.text().len()))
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
        for (id, kind, position, parent_id) in [
            (1, 4, 1, 0),
            (2, 0, 0, 1),
            (3, 2, 0, 1),
            (4, 0, 5, 1),
            (5, 0, 9, 0),
            (6, 4, 0, 0),
            (7, 14, 0, 0),
            (8, 13, 0, 1),
        ] {
            d.channels.insert(id, Channel { id, kind, position, parent_id, guild_id: 9, ..Default::default() });
        }
        assert_eq!(guild_rows(&d, 9, &HashSet::new(), 0), [5, 6, 1, 2, 4, 3, 8]);
        assert_eq!(guild_rows(&d, 9, &HashSet::from([1]), 0), [5, 6, 1]);
        // Folded away, except for what is open or new.
        assert_eq!(guild_rows(&d, 9, &HashSet::from([1]), 4), [5, 6, 1, 4]);
        d.reads.insert(2, (10, 0));
        d.channels.get_mut(&2).unwrap().last_message_id = 11;
        assert_eq!(guild_rows(&d, 9, &HashSet::from([1]), 0), [5, 6, 1, 2]);
    }

    #[test]
    fn pictures_fit_and_never_vanish() {
        assert_eq!(fit(4000, 2000, 400, 300, 1.0), (400, 200));
        assert_eq!(fit(10, 10, 400, 300, 1.0), (24, 24));
        assert_eq!(fit(1, 90000, 400, 300, 1.0).1, 300);
    }

    #[test]
    fn cached_local_day_matches_system_local_across_a_day_and_resets_on_day_or_tz_change() {
        let mut cache = Cache::default();
        let base = 1_700_000_000i64;
        for step in (0..=90_000).step_by(300) {
            let t = base + step;
            assert_eq!(cache.local_day(t), crate::local(t).0);
        }
        assert!(!cache.days.is_empty());
        // Midnight crossing clears cached day numbers.
        assert!(cache.turn(20_000, 120));
        assert!(cache.days.is_empty());
        let _ = cache.local_day(base);
        assert!(!cache.days.is_empty());
        // Same day, same timezone offset keeps cache intact.
        assert!(!cache.turn(20_000, 120));
        assert!(!cache.days.is_empty());
        // Same day, different timezone offset clears cached day numbers.
        assert!(cache.turn(20_000, 180));
        assert!(cache.days.is_empty());
    }
}
