//! The inbox: what mentioned you lately, and the channels with something new.

use crate::admin::{Line, Listing};
use crate::app::*;
use crate::canvas::{Canvas, Rect};
use crate::model::*;
use crate::net::Ev;
use crate::text::{self, Run, TextBlock};
use crate::view::Face;
use serde_json::{json, Value};
use std::collections::HashMap;

const PAGE: usize = 25;
// The kinds of mention left out, as bits of `Config::inbox_off`.
const EVERYONE: u8 = 1;
const ROLES: u8 = 2;
const SERVERS: u8 = 4;

#[derive(Clone, Copy, Debug)]
pub enum Do {
    /// Opens the inbox, or closes it.
    Open,
    /// Shows the mentions, or the unread channels.
    Tab(bool),
    Filter(u8),
    More,
    Remove(Id),
    ReadMentions,
    /// Goes to a channel, and to one message of it if not 0.
    Visit(Id, Id),
    AskReadAll,
    ReadAll,
}

/// Held only while the inbox is open.
#[derive(Default)]
pub struct Inbox {
    pub mentions: bool,
    pub bookmarks: Option<Box<crate::bookmarks::Bookmarks>>,
    pub scroll: f32,
    hits: Vec<Message>,
    /// The question whose answer is awaited.
    want: Option<String>,
    more: bool,
    error: Option<String>,
    texts: HashMap<Id, TextBlock>,
    /// The width and letter size the texts were made for.
    made: (i32, u32),
}

impl Data {
    /// The channels with something to read, the latest first.
    pub fn inbox_unread(&self) -> Vec<Id> {
        let mut v: Vec<(Id, Id)> = (self.channels.values())
            .filter(|c| c.has_text() && self.in_inbox(c))
            .map(|c| (c.last_message_id, c.id))
            .collect();
        v.sort_unstable_by(|a, b| b.cmp(a));
        v.into_iter().map(|c| c.1).collect()
    }

    /// Mentions pass through a mute, but never through a disabled badge.
    fn in_inbox(&self, c: &Channel) -> bool {
        let n = self.mentions(c.id);
        if n == 0 && !self.unread(c.id) {
            return false;
        }
        self.badge_allows(c.id, n) && (n > 0 || !self.muted(c.id))
    }

    pub fn badge_mentions(&self, id: Id) -> u32 {
        let n = self.mentions(id);
        if n > 0 && self.badge_allows(id, n) {
            n
        } else {
            0
        }
    }

    /// A DM may arrive without a mention count. Its unread icon still counts once.
    pub fn attention(&self, c: &Channel) -> u32 {
        let n = self.mentions(c.id);
        if (n == 0 && !(c.is_dm() && self.unread(c.id))) || !self.badge_allows(c.id, n) || self.muted(c.id) {
            return 0;
        }
        n.max(1)
    }

    pub fn badge_allows(&self, id: Id, mentions: u32) -> bool {
        let Some(c) = self.channels.get(&id) else { return false };
        let set = |v: Option<i32>| v.filter(|l| (0..=2).contains(l));
        let guild = self.gset.get(&c.guild_id);
        let over = |id: Id| guild?.channel_overrides.get(&id.to_string())?.unread_badges;
        let level = set(over(c.id))
            .or_else(|| set(over(c.parent_id)))
            .or_else(|| set(guild.and_then(|g| g.unread_badges)))
            .unwrap_or(0);
        level != 2 && (mentions > 0 || level == 0)
    }
}

impl App {
    /// The open inbox, also while a menu lies over it.
    pub fn inbox(&mut self) -> Option<&mut Inbox> {
        match (&mut self.popup, &mut self.under) {
            (Some(Popup::Inbox(i)), _) => Some(i),
            (_, Some(u)) => match &mut **u {
                Popup::Inbox(i) => Some(i),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn inbox_act(&mut self, d: Do) {
        match d {
            Do::Open => {
                if matches!(self.popup, Some(Popup::Inbox(_))) {
                    self.popup = None;
                } else {
                    self.under = None;
                    self.popup = Some(Popup::Inbox(Inbox { mentions: true, ..Default::default() }));
                    self.fetch_mentions(false);
                }
            }
            Do::Tab(mentions) => {
                let Some(i) = self.inbox() else { return };
                if i.bookmarks.take().is_some() || i.mentions != mentions {
                    (i.mentions, i.scroll) = (mentions, 0.0);
                    if mentions {
                        self.fetch_mentions(false);
                    }
                }
            }
            Do::Filter(bit) => {
                self.cfg.inbox_off ^= bit;
                self.cfg.save();
                self.fetch_mentions(false);
            }
            Do::More => self.fetch_mentions(true),
            Do::Remove(id) => {
                self.unmention(id);
                self.net.fire("DELETE", format!("/users/@me/mentions/{id}"), None);
            }
            Do::ReadMentions => self.read_mentions(),
            Do::Visit(chan, msg) => {
                (self.popup, self.under) = (None, None);
                if msg != 0 {
                    self.act(Act::Goto(chan, msg));
                } else {
                    self.open(chan);
                }
            }
            Do::AskReadAll => {
                let (x, y) = self.mouse;
                let items =
                    vec![("Mark every channel as read".into(), Act::Inbox(Do::ReadAll)), ("Cancel".into(), Act::Close)];
                self.over(Popup::Menu { x, y, items });
            }
            Do::ReadAll => {
                let all = self.d.inbox_unread();
                let all = all.into_iter().filter_map(|c| Some((c, self.d.channels.get(&c)?.last_message_id)));
                let all = all.collect();
                self.ack_many(all);
            }
        }
    }

    fn fetch_mentions(&mut self, more: bool) {
        let off = self.cfg.inbox_off;
        let here = self.guild_of(self.chan);
        let Some(i) = self.inbox() else { return };
        if more && (i.want.is_some() || !i.more) {
            return;
        }
        let on = |bit| off & bit == 0;
        let mut path = format!(
            "/users/@me/mentions?limit={PAGE}&everyone={}&roles={}&guilds={}",
            on(EVERYONE),
            on(ROLES),
            on(SERVERS)
        );
        if !on(SERVERS) && here != 0 {
            path += &format!("&guild_id={here}");
        }
        match i.hits.last().filter(|_| more) {
            Some(m) => path += &format!("&before={}", m.id),
            None => {
                i.hits.clear();
                i.texts.clear();
                (i.scroll, i.more) = (0.0, false);
            }
        }
        i.want = Some(path.clone());
        i.error = None;
        self.net.side(move |h| Some(Ev::Mentions { res: h.get(&path), path }));
        self.all();
    }

    pub fn mentions_came(&mut self, path: String, res: Result<Vec<Message>, String>) {
        if self.inbox().is_none_or(|i| i.want.as_ref() != Some(&path)) {
            return;
        }
        let (mut hits, mut full, mut error) = (Vec::new(), None, None);
        match res {
            Ok(v) => {
                full = Some(v.len() >= PAGE);
                for mut m in v {
                    if !self.d.blocked(m.author.id) && self.d.gate(m.channel_id).is_none() {
                        self.meet_mention(&mut m);
                        hits.push(m);
                    }
                }
            }
            Err(e) => error = Some(e),
        }
        if let Some(i) = self.inbox() {
            i.want = None;
            i.more = full.unwrap_or(i.more);
            i.error = error;
            i.hits.extend(hits);
        }
        self.all();
    }

    fn meet_mention(&mut self, m: &mut Message) {
        if m.guild_id == 0 {
            m.guild_id = self.guild_of(m.channel_id);
        }
        m.thread = None;
        self.learn(m);
        if m.webhook_id == 0 {
            self.want_member(m.guild_id, m.author.id);
        }
    }

    /// A message that names you came in while the inbox is open.
    pub fn mention_came(&mut self, m: &Message) {
        let off = self.cfg.inbox_off;
        let here = self.guild_of(self.chan);
        let elsewhere = off & SERVERS != 0 && m.guild_id != here;
        // The server has the last word on what counts, at the next fetch.
        let named = m.mentions.iter().any(|u| u.id == self.d.me.id)
            || off & EVERYONE == 0 && (m.mention_everyone || m.mention_here)
            || off & ROLES == 0 && !m.mention_roles.is_empty();
        if elsewhere
            || !named
            || self.d.blocked(m.author.id)
            || self.d.gate(m.channel_id).is_some()
            || self.inbox().is_none()
        {
            return;
        }
        let mut m = m.clone();
        self.meet_mention(&mut m);
        if let Some(i) = self.inbox() {
            i.hits.retain(|x| x.id != m.id);
            i.hits.insert(0, m);
        }
    }

    /// Takes one mention off the list: removed here or elsewhere, or deleted.
    pub fn unmention(&mut self, id: Id) {
        if let Some(i) = self.inbox() {
            i.hits.retain(|m| m.id != id);
            i.texts.remove(&id);
            self.all();
        }
    }

    fn read_mentions(&mut self) {
        let Some(i) = self.inbox() else { return };
        let hits = std::mem::take(&mut i.hits);
        i.texts.clear();
        let more = i.more;
        let mut last: HashMap<Id, Id> = HashMap::new();
        for m in &hits {
            let e = last.entry(m.channel_id).or_default();
            *e = (*e).max(m.id);
        }
        // Never back: a channel may have been read further than its mention.
        last.retain(|c, m| *m > self.d.read_to(*c));
        self.ack_many(last.into_iter().collect());
        let ids: Vec<String> = hits.iter().map(|m| m.id.to_string()).collect();
        for part in ids.chunks(100) {
            self.net.fire("POST", "/users/@me/mentions/read".into(), Some(json!({"message_ids": part})));
        }
        if more {
            self.fetch_mentions(false);
        }
        self.all();
    }

    /// Marks several channels read, each up to a message.
    pub(crate) fn ack_many(&mut self, all: Vec<(Id, Id)>) {
        for part in all.chunks(100) {
            let v: Vec<Value> = part
                .iter()
                .map(|(c, m)| json!({"channel_id": c.to_string(), "message_id": m.to_string(), "mention_count": 0}))
                .collect();
            self.net.fire("POST", "/read-states/ack".into(), Some(json!({"read_states": v})));
        }
        self.d.reads.extend(all.into_iter().map(|(c, m)| (c, (m, 0))));
        self.all();
    }

    fn unread_lines(&self) -> Listing {
        let rows: Vec<Line> = self
            .d
            .inbox_unread()
            .into_iter()
            .filter_map(|id| self.d.channels.get(&id))
            .map(|c| {
                let mut sub: Vec<String> = self.d.guild(c.guild_id).map(|g| g.name.clone()).into_iter().collect();
                match self.d.mentions(c.id) {
                    0 => {}
                    1 => sub.push("1 mention".into()),
                    n => sub.push(format!("{n} mentions")),
                }
                Line {
                    text: format!("{}{}", c.mark(), self.d.chan_name(c.id)),
                    sub: sub.join(", "),
                    main: Some(Act::Inbox(Do::Visit(c.id, 0))),
                    acts: vec![("Mark read", Act::MarkRead(c.id))],
                    ..Default::default()
                }
            })
            .collect();
        let (note, top) = if rows.is_empty() {
            ("Nothing new to read.".into(), vec![])
        } else {
            (String::new(), vec![("Mark all read", Act::Inbox(Do::AskReadAll))])
        };
        (note, top, rows)
    }

    pub fn inbox_view(&mut self, cv: &mut Canvas, i: &mut Inbox) {
        let saved = i.bookmarks.is_some();
        let tabs = vec![
            ("Mentions", Act::Inbox(Do::Tab(true)), !saved && i.mentions),
            ("Unread", Act::Inbox(Do::Tab(false)), !saved && !i.mentions),
            ("Bookmarks", Act::Bookmark(crate::bookmarks::Action::Open), saved),
        ];
        let area = self.shell(cv, "Inbox", tabs);
        if let Some(b) = &mut i.bookmarks {
            self.bookmark_view(cv, area, b, &mut i.scroll);
        } else if i.mentions {
            self.mentions_view(cv, area, i);
        } else {
            let list = self.unread_lines();
            i.scroll = self.rows_view(cv, area, list, i.scroll);
        }
    }

    fn mentions_view(&mut self, cv: &mut Canvas, area: Rect, i: &mut Inbox) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (pad, gap) = (self.px(12.0), self.px(8.0));
        let rad = self.px(t.shape.radius as f32);
        let (bh, sw) = (self.px(30.0), self.px(16.0));
        // What to count as a mention.
        // The light reaches out to the left, so that the boxes stay in line.
        let (mut x, mut y) = (area.x - gap, area.y);
        let filters = [("@everyone", EVERYONE), ("Roles", ROLES), ("All servers", SERVERS)];
        let filters = filters.map(|(label, bit)| (label, bit, sw + self.tw(label, Face::Ui) + 3 * gap));
        let compact = filters.iter().map(|f| f.2).sum::<i32>() + gap > area.w;
        if compact {
            let mut menu = Vec::new();
            for (label, bit, _) in filters {
                let mark = if self.cfg.inbox_off & bit == 0 { "[x]" } else { "[ ]" };
                menu.push((format!("{mark} {label}"), Act::Inbox(Do::Filter(bit))));
            }
            if !i.hits.is_empty() {
                menu.push(crate::admin::gap());
                menu.push(("Mark all read".into(), Act::Inbox(Do::ReadMentions)));
            }
            let w = (self.tw("Options", Face::Ui) + 2 * gap).min(area.w);
            self.button(cv, Rect::new(x, y, w, bh), "Options", Act::More(menu), false);
        }
        for (label, bit, w) in filters.into_iter().filter(|_| !compact) {
            let r = Rect::new(x, y, w, bh);
            if self.hot(&r) {
                cv.rrect(r, rad, c.hover);
            }
            let b = Rect::new(x + gap, y + (bh - sw) / 2, sw, sw);
            cv.boxed(b, rad.min(self.px(4.0)), self.px(1.0), c.accent, c.bg);
            if self.cfg.inbox_off & bit == 0 {
                cv.rrect(b.inset(self.px(4.0)), 0, c.accent);
            }
            self.txt(cv, label, b.right() + gap, y + bh / 2, w, Face::Ui, c.text);
            self.on(r, Act::Inbox(Do::Filter(bit)));
            x += w + gap;
        }
        if !compact && !i.hits.is_empty() {
            let w = self.tw("Mark all read", Face::Ui) + self.px(24.0);
            // Narrow windows give it a line of its own.
            if area.right() - w < x {
                y += bh + gap / 2;
            }
            let r = Rect::new(area.right() - w, y, w, bh);
            self.button(cv, r, "Mark all read", Act::Inbox(Do::ReadMentions), false);
        }
        y += bh + gap;
        let view = Rect::new(area.x, y, area.w, area.bottom() - y);
        if i.hits.is_empty() {
            let (s, col) = match &i.error {
                Some(e) => (e.clone(), c.danger),
                None if i.want.is_some() => ("Loading".into(), c.muted),
                None => ("Mentions of you show up here for 7 days.".into(), c.muted),
            };
            self.txt(cv, &s, view.x, view.y + self.px(16.0), view.w, Face::Ui, col);
            return;
        }
        let w = view.w;
        let size = t.fonts.size * self.scale * self.cfg.size(Sz::Text);
        if i.made != (w, size.to_bits()) {
            i.texts.clear();
            i.made = (w, size.to_bits());
        }
        for m in &i.hits {
            if i.texts.contains_key(&m.id) {
                continue;
            }
            let guild = m.guild_id;
            let mut body = text::plain(&self.cfg.display, &self.veil(m.displayed()), &|s| self.d.mention(s, guild).0);
            if body.is_empty() {
                body = m.attachments.first().map_or("Preview".into(), |a| a.filename.clone());
            }
            let body: String = body.chars().take(300).collect();
            let runs = [Run { text: body, st: 0, span: None }];
            let b = self.rich(&runs, t.fonts.size, c.text, w - 2 * pad, guild, false);
            i.texts.insert(m.id, b);
        }
        let head = self.px(26.0);
        let most = (size * 1.45).round() as i32 * 3;
        let hs: Vec<i32> = i.hits.iter().map(|m| head + i.texts[&m.id].h.min(most) + 2 * gap).collect();
        let foot = if i.more || i.error.is_some() { self.px(42.0) } else { 0 };
        let all = hs.iter().sum::<i32>() + gap * hs.len() as i32 + foot;
        i.scroll = i.scroll.min((all - view.h).max(0) as f32);
        let mut y = view.y - i.scroll as i32;
        let old = cv.push_clip(view);
        for (m, h) in i.hits.iter().zip(hs) {
            let r = Rect::new(view.x, y, w, h);
            y += h + gap;
            let seen = r.intersect(&view);
            if seen.empty() {
                continue;
            }
            let edge = if self.hot(&seen) { c.accent } else { c.border };
            cv.boxed(r, rad, self.px(1.0), edge, c.raised);
            self.on(seen, Act::Inbox(Do::Visit(m.channel_id, m.id)));
            let cy = r.y + gap + self.px(8.0);
            let s = self.px(20.0);
            let av = Rect::new(r.x + pad, cy - s / 2, s, s);
            self.avatar(cv, av, &m.author.clone(), m.guild_id);
            let guild = self.d.guild(m.guild_id);
            let col = guild.and_then(|g| g.color_of(m.author.id)).map_or(c.bright, |col| t.readable(col));
            let server = guild.map(|g| g.name.clone());
            let name =
                if m.webhook_id == 0 { self.d.user_name(m.author.id, m.guild_id) } else { m.author.display().into() };
            let chan = self.d.channels.get(&m.channel_id);
            let place = match (server, chan) {
                (Some(g), Some(ch)) => format!("{}{}, {g}", ch.mark(), self.d.chan_name(ch.id)),
                (_, Some(ch)) if ch.kind == 3 => self.d.chan_name(ch.id),
                (_, Some(_)) => "direct message".into(),
                (_, None) => "a thread".into(),
            };
            let x = av.right() + gap;
            let nw = self.txt(cv, &name, x, cy, w / 3, Face::Name, col);
            let k = self.px(24.0);
            let cross = Rect::new(r.right() - k - gap / 2, r.y + gap / 2, k, k);
            let px = x + nw + gap;
            let note = format!("{place}  {}", self.cfg.display.when(unix_secs(m.id)));
            self.txt(cv, &note, px, cy, (cross.x - px - gap).max(0), Face::Small, c.muted);
            let body = Rect::new(r.x + pad, r.y + head + gap, w - 2 * pad, h - head - 2 * gap);
            let inner = cv.push_clip(body);
            if let Some(b) = i.texts.get(&m.id) {
                self.fonts.draw(cv, &b.buf, body.x, body.y, c.text, &|_| true);
            }
            cv.clip = inner;
            self.cross(cv, cross, Act::Inbox(Do::Remove(m.id)));
            if let Some(h) = self.hits.last_mut() {
                h.r = h.r.intersect(&view);
            }
        }
        let more = Rect::new(view.x, y, w, self.px(34.0));
        if let Some(e) = &i.error {
            self.txt(cv, e, more.x, more.y + more.h / 2, more.w, Face::Small, c.danger);
        } else if i.more && i.want.is_some() {
            self.centre(cv, "Loading", more, Face::Ui, c.muted);
        } else if i.more {
            self.button(cv, more, "Show more", Act::Inbox(Do::More), false);
        }
        cv.clip = old;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_channels_follow_mutes_and_badges() {
        let mut d = Data::default();
        for id in 1..=4 {
            let c = Channel { id, guild_id: 9, last_message_id: 100 + id, ..Default::default() };
            d.channels.insert(id, c);
            d.reads.insert(id, (50, 0));
        }
        assert_eq!(d.inbox_unread(), [4, 3, 2, 1]);
        let mut s = GuildSettings { guild_id: 9, ..Default::default() };
        let over = |muted, unread_badges| Override { muted, unread_badges, ..Default::default() };
        s.channel_overrides.insert("2".into(), over(true, None));
        s.channel_overrides.insert("3".into(), over(false, Some(1)));
        s.channel_overrides.insert("4".into(), over(false, Some(2)));
        d.gset.insert(9, s);
        assert_eq!(d.inbox_unread(), [1]);
        assert!(d.lit(1) && !d.lit(3) && !d.lit(4));
        // A mention gets through a mute and "only mentions", not through "nothing".
        for id in 2..=4 {
            d.reads.insert(id, (50, 1));
        }
        assert_eq!(d.inbox_unread(), [3, 2, 1]);
        assert!(d.lit(3) && !d.lit(4));
        assert_eq!((d.badge_mentions(3), d.badge_mentions(4)), (1, 0));
        d.gset.get_mut(&9).unwrap().unread_badges = Some(2);
        assert_eq!(d.inbox_unread(), [3]);
        assert!(!d.lit(1) && d.lit(3));
        d.channels.get_mut(&1).unwrap().parent_id = 3;
        assert!(!d.lit(1) && !d.inbox_unread().contains(&1));
        d.reads.insert(1, (50, 1));
        assert!(d.lit(1) && d.inbox_unread().contains(&1));
    }
}
