//! Things that are dragged with the mouse: channels, categories, roles, servers
//! and folders to another place, and the edges of the lists to another width.

use crate::admin::{Admin, CHANNELS};
use crate::app::{App, Place, Popup};
use crate::canvas::{with_alpha, Canvas, Rect};
use crate::folders::{To, What};
use crate::model::*;
use crate::order::rank;
use crate::view::Face;
use std::time::{Duration, Instant};
use winit::window::CursorIcon;

/// The least and the most a list can be wide, and what it is to begin with.
const WIDTHS: (i32, i32) = (150, 440);
pub const LISTS: [i32; 2] = [232, 224];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Load {
    Channel(Id),
    Role(Id),
    Server(What),
    /// The edge of the channel list (0) or of the member list (1).
    Edge(usize),
}

/// A row that can be dragged, or that something can be dropped beside.
pub struct Spot {
    /// All of it, and the part that can be seen and holds no buttons.
    pub r: Rect,
    pub seen: Rect,
    pub load: Load,
    /// Not something below it that only belongs to it, such as a thread.
    pub own: bool,
}

struct Held {
    load: Load,
    at: (i32, i32),
    moves: bool,
    /// Where it was drawn beside the pointer.
    seen: Rect,
}

#[derive(Default)]
pub struct Haul {
    pub spots: Vec<Spot>,
    /// Where the rows of a settings page are, and the servers.
    pub page: Rect,
    pub rail: Rect,
    held: Option<Held>,
    /// When an edge was last pressed: twice sets it back.
    edge: Option<Instant>,
}

/// How things stood before, in case Fluxer doesn't take the new order.
pub enum Old {
    Channels(Vec<(Id, Id, i32)>),
    Roles(Id, Vec<(Id, i32)>),
    Servers(Vec<Folder>),
}

enum Aim {
    Channel(Id, Id),
    Role(usize),
    Server(To),
}

impl Haul {
    /// Whether something is on its way, so that nothing lights up below it.
    pub fn moves(&self) -> bool {
        self.held.as_ref().is_some_and(|h| h.moves)
    }
}

impl App {
    /// The edge of a list that the pointer is on.
    fn edge(&self) -> Option<usize> {
        let (x, y) = self.mouse;
        if self.popup.is_some() || self.cover.contains(x, y) || self.watch_fills() {
            return None;
        }
        let near = |at: i32| (x - at).abs() <= self.px(4.0);
        if !self.area_side.empty() && near(self.area_side.right()) {
            return Some(0);
        }
        (self.search.is_none() && !self.area_right.empty() && near(self.area_right.x)).then_some(1)
    }

    /// How the pointer looks where it can take hold of something.
    pub fn grip_icon(&self) -> Option<CursorIcon> {
        match &self.haul.held {
            Some(Held { load: Load::Edge(_), .. }) => return Some(CursorIcon::ColResize),
            Some(h) if h.moves => return Some(CursorIcon::Grabbing),
            _ => {}
        }
        self.edge().map(|_| CursorIcon::ColResize).or_else(|| self.watch_icon())
    }

    /// The button went down on something that can be dragged. A click waits for the release then.
    pub fn haul_pick(&mut self) -> bool {
        let at = self.mouse;
        if let Some(e) = self.edge() {
            // A busy test machine may take longer between two presses.
            let twice = Duration::from_millis(if self.headless { 4000 } else { 400 });
            if self.haul.edge.take().is_some_and(|t| t.elapsed() < twice) {
                self.cfg.lists[e] = LISTS[e];
                self.cfg.save();
                self.all();
                return true;
            }
            self.haul.edge = Some(Instant::now());
            self.haul.held = Some(Held { load: Load::Edge(e), at, moves: false, seen: Rect::default() });
            return true;
        }
        if !matches!(self.popup, None | Some(Popup::Admin(_))) || self.cover.contains(at.0, at.1) {
            return false;
        }
        let spot = self.haul.spots.iter().find(|s| s.own && s.seen.contains(at.0, at.1));
        let Some(load) = spot.map(|s| s.load) else { return false };
        let may = match load {
            Load::Channel(id) => self.d.can(self.guild_of(id), CHANNELS),
            Load::Role(id) => self.haul_guild().is_some_and(|g| self.my_roles(g).contains(&id)),
            _ => true,
        };
        if may {
            self.haul.held = Some(Held { load, at, moves: false, seen: Rect::default() });
        }
        may
    }

    /// The server whose settings are open.
    fn haul_guild(&self) -> Option<Id> {
        match &self.popup {
            Some(Popup::Admin(a)) => Some(a.guild),
            _ => None,
        }
    }

    /// The pointer moved with something in hand. Says whether that is so.
    pub fn haul_on(&mut self) -> bool {
        let ((x, y), far) = (self.mouse, self.px(5.0));
        let (label, scale) = (self.haul_label(), self.scale);
        let Some(h) = &mut self.haul.held else { return false };
        h.moves |= (x - h.at.0).abs().max((y - h.at.1).abs()) >= far;
        if !h.moves {
            return true;
        }
        let (load, seen) = (h.load, h.seen);
        if let Load::Edge(e) = load {
            let w = if e == 0 { x - self.area_rail.right() } else { self.size.0 - x };
            let w = ((w as f32 / scale) as i32).clamp(WIDTHS.0, WIDTHS.1);
            if self.cfg.lists[e] != w {
                self.cfg.lists[e] = w;
                self.all();
            }
            return true;
        }
        let area = self.haul_area();
        self.dirty = self.dirty.union(&area).union(&seen).union(&label);
        // Near an end of the list it scrolls on, also while the pointer rests there.
        let edge = self.px(22.0);
        let up = y < area.y + edge;
        if !area.contains(x, y) || !up && y < area.bottom() - edge {
            self.pull_at = None;
        } else if self.pull_at.is_none_or(|t| t <= Instant::now()) {
            self.pull_at = Some(Instant::now() + Duration::from_millis(40));
            let step = self.px(if up { -14.0 } else { 14.0 }) as f32;
            let to = match (&mut self.popup, load) {
                (Some(Popup::Admin(Admin { scroll, .. })), _) => scroll,
                (_, Load::Server(_)) => &mut self.rail_scroll,
                _ => &mut self.side_scroll,
            };
            *to = (*to + step).max(0.0);
        }
        true
    }

    /// The button is up again. Says whether that was about something in hand.
    pub fn haul_drop(&mut self) -> bool {
        let aim = self.haul_aim().map(|a| a.0);
        let Some(h) = self.haul.held.take() else { return false };
        self.pull_at = None;
        self.all();
        if let Load::Edge(_) = h.load {
            if h.moves {
                self.haul.edge = None;
                self.cfg.save();
            }
            return true;
        }
        if !h.moves {
            self.click(false);
            return true;
        }
        match (aim, h.load) {
            (Some(Aim::Channel(home, before)), Load::Channel(id)) => self.move_channel(id, home, before),
            (Some(Aim::Role(n)), Load::Role(id)) => {
                if let Some(g) = self.haul_guild() {
                    self.move_role(g, id, n);
                }
            }
            (Some(Aim::Server(to)), Load::Server(what)) => {
                self.edit_folders(move |ids, f| crate::folders::put(ids, f, what, to));
            }
            _ => {}
        }
        true
    }

    /// Puts it back where it was. Says whether there was anything.
    pub fn haul_cancel(&mut self) -> bool {
        let had = self.haul.held.take().is_some();
        if had {
            self.pull_at = None;
            self.all();
        }
        had
    }

    /// The list it is dragged in.
    fn haul_area(&self) -> Rect {
        match self.haul.held.as_ref().map(|h| h.load) {
            Some(Load::Server(_)) => self.haul.rail,
            _ if self.popup.is_some() => self.haul.page,
            _ => self.area_side,
        }
    }

    /// Where it would go, and how that is shown: a line, or a frame around a row.
    fn haul_aim(&self) -> Option<(Aim, Rect)> {
        let h = self.haul.held.as_ref().filter(|h| h.moves)?;
        let area = self.haul_area();
        if !area.contains(self.mouse.0, self.mouse.1) {
            return None;
        }
        match h.load {
            Load::Channel(id) => self.channel_aim(id),
            Load::Role(id) => self.role_aim(id),
            Load::Server(w) => self.server_aim(w),
            Load::Edge(_) => None,
        }
    }

    /// A line across a row at some height.
    fn mark_at(&self, r: Rect, y: i32) -> Rect {
        let h = self.px(2.0);
        Rect::new(r.x, y - h / 2, r.w, h)
    }

    fn channel_aim(&self, id: Id) -> Option<(Aim, Rect)> {
        let all = &self.d.channels;
        let c = all.get(&id)?;
        let rows: Vec<(Rect, &Channel)> = self
            .haul
            .spots
            .iter()
            .filter_map(|s| if let Load::Channel(x) = s.load { Some((s.r, all.get(&x)?)) } else { None })
            .collect();
        let y = self.mouse.1;
        let mut i = rows.iter().rposition(|r| y >= r.0.y).unwrap_or(0);
        let (r, mut at) = *rows.get(i)?;
        let mut low = y > r.y + r.h / 2;
        let home = self.d.home(c);
        if c.kind == 4 {
            // Categories go between categories, with all that is in them.
            let of = |x: &Channel| if x.kind == 4 { x.id } else { self.d.home(x) };
            let block = |cat: Id| {
                let mut v = rows.iter().filter(|r| of(r.1) == cat).map(|r| r.0);
                let first = v.next()?;
                Some((first, v.next_back().unwrap_or(first).bottom()))
            };
            let (cat, peers) = (of(at), self.d.peers(c, 0));
            let n = match peers.iter().position(|p| *p == cat) {
                Some(n) => {
                    let (first, end) = block(cat)?;
                    n + usize::from(y > (first.y + end) / 2)
                }
                None if cat == 0 => 0,
                None => return None,
            };
            if n == self.d.number(c) {
                return None;
            }
            let line = match n {
                0 => block(*peers.first()?).map(|b| b.0.y),
                n => block(peers[n - 1]).map(|b| b.1),
            };
            let mark = line.map_or(Rect::default(), |y| self.mark_at(r, y));
            return Some((Aim::Channel(0, self.d.before(c, 0, n)), mark));
        }
        if at.kind == 4 && !low && i > 0 {
            // Above a category is the end of what stands before it.
            i -= 1;
            (at, low) = (rows[i].1, true);
        }
        let folded = |x: &Channel| self.popup.is_none() && self.cfg.collapsed.contains(&x.id);
        let (to, n) = if at.kind == 4 && low {
            (at.id, if folded(at) { usize::MAX } else { 0 })
        } else if at.kind == 4 {
            (0, 0)
        } else {
            let to = self.d.home(at);
            let peers = self.d.peers(c, to);
            let n = match rank(at).cmp(&rank(c)) {
                _ if at.id == id => self.d.number(c),
                std::cmp::Ordering::Less => 0,
                std::cmp::Ordering::Greater => peers.len(),
                std::cmp::Ordering::Equal => peers.iter().position(|p| *p == at.id)? + usize::from(low),
            };
            (to, n)
        };
        let n = n.min(self.d.peers(c, to).len());
        if (to, n) == (home, self.d.number(c)) {
            return None;
        }
        let before = self.d.before(c, to, n);
        if at.kind == 4 && low && folded(at) {
            return Some((Aim::Channel(to, before), rows[i].0));
        }
        let above = if before == 0 { to } else { before };
        let line = match rows.iter().rfind(|r| r.1.id == above) {
            Some(r) => r.0.bottom(),
            None if above == 0 => rows[0].0.y,
            None => return Some((Aim::Channel(to, before), Rect::default())),
        };
        Some((Aim::Channel(to, before), self.mark_at(r, line)))
    }

    fn role_aim(&self, id: Id) -> Option<(Aim, Rect)> {
        let g = self.haul_guild()?;
        let mine = self.my_roles(g);
        let rest: Vec<Id> = mine.iter().copied().filter(|r| *r != id).collect();
        let row = |id: Id| self.haul.spots.iter().find(|s| s.load == Load::Role(id)).map(|s| s.r);
        let y = self.mouse.1;
        // Behind the last one whose middle is above the pointer. Rows out of sight don't count.
        let above = |r: &Id| row(*r).is_some_and(|r| y > r.y + r.h / 2);
        let first = rest.iter().position(|r| row(*r).is_some())?;
        let n = rest.iter().rposition(above).map_or(first, |i| i + 1);
        if mine.iter().position(|r| *r == id) == Some(n) {
            return None;
        }
        let mark = match n {
            0 => rest.first().and_then(|r| row(*r)).map(|r| self.mark_at(r, r.y)),
            n => row(rest[n - 1]).map(|r| self.mark_at(r, r.bottom())),
        };
        Some((Aim::Role(n), mark.unwrap_or_default()))
    }

    fn server_aim(&self, what: What) -> Option<(Aim, Rect)> {
        let rows: Vec<(Rect, What)> = self
            .haul
            .spots
            .iter()
            .filter_map(|s| if let Load::Server(w) = s.load { Some((s.r, w)) } else { None })
            .collect();
        let y = self.mouse.1;
        let gap = self.px(4.0);
        let i = rows.iter().rposition(|r| y >= r.0.y - gap).unwrap_or(0);
        let (r, at) = *rows.get(i)?;
        let inside = |w: What| match w {
            What::Server(g) => self.folder_with(g),
            What::Folder(_) => None,
        };
        let part = (y - r.y) as f32 / r.h.max(1) as f32;
        let server = matches!(what, What::Server(_));
        let onto = server && (0.25..0.75).contains(&part) && inside(at).is_none();
        let to = match (at, inside(at)) {
            _ if onto => To::Into(at),
            // Below the last server of a folder that ends the list is outside of it.
            (_, Some(k)) if i + 1 == rows.len() && y > r.bottom() + gap => To::Beside(What::Folder(k), true),
            // The top of an open folder is before its first server.
            (What::Folder(k), _) if server && part >= 0.5 => match rows.get(i + 1) {
                Some((_, w)) if inside(*w) == Some(k) => To::Beside(*w, false),
                _ => To::Beside(at, true),
            },
            _ => To::Beside(at, part >= 0.5),
        };
        if !self.may_put(what, to) {
            return None;
        }
        let mark = match to {
            To::Into(_) => r,
            To::Beside(_, false) if !matches!(at, What::Folder(_)) || part < 0.5 => self.mark_at(r, r.y - gap),
            _ => self.mark_at(r, r.bottom() + gap),
        };
        Some((Aim::Server(to), mark))
    }

    fn haul_label(&self) -> Rect {
        let (x, y) = self.mouse;
        Rect::new(x + self.px(12.0), y + self.px(8.0), self.px(200.0), self.px(30.0))
    }

    /// What is dragged, beside the pointer, and where it would go.
    pub fn haul_view(&mut self, cv: &mut Canvas) {
        let area = self.haul_area();
        let mark = self.haul_aim().map(|a| a.1);
        let r = self.haul_label();
        let Some(h) = self.haul.held.as_mut().filter(|h| h.moves) else { return };
        h.seen = r;
        let load = h.load;
        let t = self.theme.clone();
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32);
        let name = match load {
            Load::Edge(e) => {
                let x = if e == 0 { self.area_side.right() } else { self.area_right.x };
                return cv.fill(Rect::new(x - self.px(1.0), 0, self.px(2.0), self.size.1), c.accent);
            }
            Load::Channel(id) => self.d.channels.get(&id).map(|c| format!("{}{}", c.mark(), c.name)),
            Load::Role(id) => self.haul_guild().and_then(|g| Some(self.d.guild(g)?.roles.get(&id)?.name.clone())),
            Load::Server(What::Server(g)) => self.d.guild(g).map(|g| g.name.clone()),
            Load::Server(What::Folder(k)) => Some(self.folder_name(k)),
        };
        let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| "Folder".into());
        let old = cv.push_clip(area);
        // Where it comes from fades.
        for s in self.haul.spots.iter().filter(|s| s.load == load) {
            cv.rrect(s.r, 0, with_alpha(if self.popup.is_some() { c.bg } else { c.sidebar }, 150));
        }
        if let Some(m) = mark {
            if m.h > self.px(2.0) {
                for r in [m, m.inset(self.px(1.0))] {
                    cv.fill(Rect { h: 1, ..r }, c.accent);
                    cv.fill(Rect { y: r.bottom() - 1, h: 1, ..r }, c.accent);
                    cv.fill(Rect { w: 1, ..r }, c.accent);
                    cv.fill(Rect { x: r.right() - 1, w: 1, ..r }, c.accent);
                }
            } else {
                cv.fill(m, c.accent);
            }
        }
        cv.clip = old;
        let gap = self.px(10.0);
        let w = (self.tw(&name, Face::Ui) + 2 * gap).min(r.w);
        let r = Rect { w, x: r.x.min(self.size.0 - w).max(0), ..r };
        cv.boxed(r, rad, self.px(1.0), c.border, c.raised);
        self.txt(cv, &name, r.x + gap, r.y + r.h / 2, w - 2 * gap, Face::Ui, c.bright);
    }

    /// Notes a row of the channel list or of the server list while it is drawn.
    pub fn haul_spot(&mut self, r: Rect, list: Rect, load: Load, own: bool) {
        self.haul.spots.push(Spot { r, seen: r.intersect(&list), load, own });
    }

    /// Whether the channels on show stand in an order that can be changed.
    pub fn haul_channels(&self) -> bool {
        self.popup.is_none() && matches!(self.place, Place::Guild(g) if self.d.can(g, CHANNELS))
    }
}
