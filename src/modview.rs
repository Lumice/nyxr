//! The mod view: what happens in a server while it happens, and what a moderator needs
//! to know about one person. It takes the place of the member list. While it is closed
//! nothing is asked for it, and Fluxer is told not to send what only it would show.

use crate::admin;
use crate::app::*;
use crate::canvas::{Canvas, Color, Rect};
use crate::judge::{self, ago, count, Deed, Joined};
use crate::log::{Entry, Log, Record};
use crate::model::*;
use crate::net::Ev;
use crate::text::Run;
use crate::view::{found::Style, Face};
use serde::Deserialize;
use serde_json::json;
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Beyond this many members Fluxer only tells bots who joins.
const CROWD: u32 = 250;
/// How often it is looked up there instead, while this is on screen.
const EVERY: Duration = Duration::from_secs(30);
/// When nobody joined a large server for this long, the list Fluxer keeps may be behind.
const QUIET: i64 = 3600;
/// For how many of the latest messages it is remembered who wrote them.
const WROTE: usize = 2000;
/// The most entries of the log that are kept, and the most comings and goings.
const MOST: usize = 1000;
/// Whoever is kicked or banned also leaves. Within this many seconds that is one thing.
const SAME: i64 = 10;
/// Until an account is this old, its age is pointed out.
const YOUNG: i64 = 30 * 86400;
/// How wide it is.
pub const WIDE: i32 = 340;
/// The least and the most it can be dragged to.
pub const WIDTHS: (i32, i32) = (280, 900);

#[derive(Clone, Debug)]
pub enum Do {
    /// Opens or closes it.
    Toggle,
    /// The key for it: opens it, takes the keyboard there, and closes it from there.
    Key,
    /// Goes back to what happens.
    Feed,
    /// Shows someone. The second number tells lines about one person apart.
    Show(Id, Id),
    /// Shows all about one line: whom it is about, and what tells it apart from others.
    What(Id, Id),
    /// Asks for what happened before that, or for everything once more.
    Older,
    Again,
    /// Looks further back in the log for what was done to someone.
    Past,
    /// Asks for a page of what they wrote.
    Said(u32),
    /// Asks whose actions to show.
    Filter,
    /// Shows only what one person does, or leaves that out until this is done again.
    Only(Id),
    Hide(Id),
    /// Takes the filter off.
    All,
}

/// Something that just happened.
pub enum News {
    Came(Id, Box<Member>),
    /// Fluxer wrote into a channel that someone joined, and when.
    Greeted(Id, User, i64),
    Went(Id, Id),
    /// A ban, or the end of one.
    Ban(Id, Id, bool),
    Logged(Id, Box<Entry>),
}

/// Answers to what was asked.
pub enum Got {
    Feed {
        guild: Id,
        only: Option<Id>,
        older: bool,
        log: Option<Result<Log, String>>,
        joins: Option<Result<Joined, String>>,
    },
    /// Who joined last, and who those are that left.
    Joins {
        guild: Id,
        joins: Result<Joined, String>,
    },
    Names {
        guild: Id,
        users: Vec<User>,
    },
    Person {
        guild: Id,
        user: Id,
        member: Option<Option<Member>>,
        record: Option<Record>,
    },
    Past {
        guild: Id,
        user: Id,
        record: Option<Record>,
    },
    Said {
        guild: Id,
        user: Id,
        page: u32,
        res: Result<Box<Found>, String>,
    },
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Came,
    Went,
    Banned,
    Unbanned,
}

/// Something that isn't in the log, or that this account can't read there.
struct Move {
    who: User,
    at: i64,
    what: What,
}

enum Row<'a> {
    Day(i64),
    Entry(&'a Entry),
    Move(&'a Move),
}

impl Row<'_> {
    /// Tells it apart from the others. A day is nothing to open.
    fn id(&self) -> Id {
        match self {
            Row::Day(_) => 0,
            Row::Entry(e) => e.id,
            Row::Move(m) => m.who.id ^ (m.at as u64) << 3 ^ m.what as u64,
        }
    }

    fn high(&self, scale: f32) -> i32 {
        (scale * if matches!(self, Row::Day(_)) { 30.0 } else { 46.0 }).round() as i32
    }
}

#[derive(Default)]
pub struct ModView {
    guild: Id,
    log: Option<Log>,
    /// The newest first.
    moves: Vec<Move>,
    /// How many of those who joined were asked for, and whether there are more.
    read: usize,
    more: bool,
    indexing: bool,
    busy: bool,
    /// Something may have been missed.
    stale: bool,
    /// A new session has been asked for, once, and hasn't begun.
    renewed: bool,
    waits: bool,
    /// So much happened that the oldest was forgotten.
    cut: bool,
    error: Option<String>,
    /// Who was just kicked or banned, and when that was heard.
    out: Vec<(Id, i64)>,
    /// Whose actions alone are shown, and whose aren't.
    only: Option<Id>,
    hidden: Vec<Id>,
    /// Where much is hidden, more is read until there are this many lines. Not forever.
    goal: usize,
    hops: u8,
    /// When it was last looked up who joined, whether that goes on, and how often it failed.
    asked: Option<Instant>,
    looking: bool,
    failed: u32,
    /// Why that didn't work, whether it ever did, and who came last as far as it says.
    trouble: Option<String>,
    listed: bool,
    newest: Option<i64>,
    /// Messages and who wrote them, since the log doesn't say whose was deleted.
    wrote: VecDeque<(Id, Id)>,
    /// Who is on show without a name, and whose name was asked for.
    nameless: Vec<Id>,
    named: HashSet<Id>,
    scroll: f32,
    person: Option<Box<Person>>,
    /// The line that is shown in full, below the person if there is one too.
    what: Option<Line>,
}

/// A line of the list that was opened.
struct Line {
    id: Id,
    /// Whom it is about.
    user: Id,
    scroll: f32,
}

#[derive(Default)]
struct Person {
    user: Id,
    /// When they joined, and None in it if they are not in the server.
    joined: Option<Option<i64>>,
    record: Option<Record>,
    /// Whether they are being looked up.
    looking: bool,
    /// Whether the log is being read, and whether that went wrong.
    reading: bool,
    lost: bool,
    said: Vec<Message>,
    total: u32,
    /// The page on show, 0 before the first, and the one that was asked for last.
    page: u32,
    next: u32,
    /// How far down the card its messages begin.
    said_at: f32,
    asking: bool,
    error: Option<String>,
    scroll: f32,
}

/// Where the next thing on a person's card goes.
struct Pen {
    x: i32,
    y: i32,
    w: i32,
    view: Rect,
}

fn act(d: Do) -> Act {
    Act::Mod(d)
}

impl Do {
    /// What tells it apart from others for the keyboard.
    pub fn mark(&self) -> Id {
        match self {
            Do::Toggle | Do::Key => 1,
            Do::Feed => 2,
            Do::Older => 3,
            Do::Past => 4,
            Do::Said(n) => 5 | (*n as Id) << 4,
            Do::Again => 6,
            Do::Filter => 7,
            Do::All => 8,
            Do::Show(_, i) | Do::What(_, i) => *i,
            Do::Only(u) => u ^ 1,
            Do::Hide(u) => u ^ 2,
        }
    }
}

impl News {
    /// Reads an event. One without a server says nothing here.
    pub fn event(name: &str, d: &str) -> Result<Option<News>, serde_json::Error> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct About {
            #[serde(deserialize_with = "oid")]
            guild_id: Id,
            user: User,
        }
        let About { guild_id: guild, user } = serde_json::from_str(d)?;
        if guild == 0 {
            return Ok(None);
        }
        Ok(match name {
            "GUILD_AUDIT_LOG_ENTRY_CREATE" => Some(News::Logged(guild, serde_json::from_str(d)?)),
            "GUILD_MEMBER_ADD" => Some(News::Came(guild, serde_json::from_str(d)?)),
            "GUILD_MEMBER_REMOVE" => Some(News::Went(guild, user.id)),
            "GUILD_BAN_ADD" => Some(News::Ban(guild, user.id, true)),
            "GUILD_BAN_REMOVE" => Some(News::Ban(guild, user.id, false)),
            _ => None,
        })
    }
}

impl ModView {
    fn new(guild: Id) -> ModView {
        ModView { guild, stale: true, ..Default::default() }
    }

    /// How far down the part that is on show is.
    pub fn scrolled(&mut self) -> &mut f32 {
        match (&mut self.person, &mut self.what) {
            (Some(p), _) => &mut p.scroll,
            (_, Some(l)) => &mut l.scroll,
            _ => &mut self.scroll,
        }
    }

    fn add(&mut self, m: Move) {
        let at = self.moves.partition_point(|o| o.at > m.at);
        self.moves.insert(at, m);
    }

    /// Takes in that someone came, unless that is known: Fluxer can say it in three ways.
    fn came(&mut self, who: User, at: i64) -> bool {
        let same = |m: &&mut Move| m.what == What::Came && m.who.id == who.id && (m.at - at).abs() <= SAME;
        if let Some(m) = self.moves.iter_mut().find(same) {
            if m.who.username.is_empty() {
                m.who = who;
            }
            return false;
        }
        self.add(Move { who, at, what: What::Came });
        true
    }

    /// Keeps what a look at who joined says about itself. Says whether that is news.
    fn heed(&mut self, joins: &Result<Joined, String>) -> bool {
        let old = (self.trouble.take(), self.listed, self.indexing, self.newest);
        match joins {
            Ok(j) => {
                (self.listed, self.indexing) = (true, j.indexing);
                self.newest = self.newest.max(j.list.first().map(|l| l.1));
            }
            Err(e) => self.trouble = Some(e.clone()),
        }
        old != (self.trouble.clone(), self.listed, self.indexing, self.newest)
    }

    /// Whose message was deleted, if it was seen before that.
    fn author(&self, e: &Entry) -> Option<Id> {
        let id = e.message()?;
        self.wrote.iter().rev().find(|w| w.0 == id).map(|w| w.1)
    }

    /// What the person on show wrote, as far as it is known.
    pub fn said(&self) -> &[Message] {
        self.person.as_ref().map_or(&[], |p| &p.said)
    }

    pub fn said_mut(&mut self) -> &mut [Message] {
        self.person.as_mut().map_or(&mut [], |p| &mut p.said)
    }

    fn remember(&mut self, message: Id, author: Id) {
        if self.wrote.len() == WROTE {
            self.wrote.pop_front();
        }
        self.wrote.push_back((message, author));
    }

    /// Takes in those who joined, without saying anything twice.
    fn take(&mut self, j: Joined, older: bool) {
        self.read = if older { self.read } else { 0 } + j.list.len();
        if !older {
            // How it goes on after the first page is asked for again.
            let last = j.list.last().map_or(0, |l| l.1);
            self.moves.retain(|m| m.what != What::Came || m.at >= last);
        }
        self.more = !j.list.is_empty() && self.read < j.total;
        for (who, at) in j.list {
            self.came(who, at);
        }
    }

    /// Takes in who joined last where that isn't told. Says whether that is news.
    fn fresh(&mut self, j: Joined) -> bool {
        let known = |v: &ModView, id: Id, at: i64| {
            v.moves.iter().any(|m| m.what == What::Came && m.who.id == id && (m.at - at).abs() <= SAME)
        };
        // More joined since then than fit on a page.
        if j.list.len() < j.total && !j.list.iter().any(|(u, at)| known(self, u.id, *at)) {
            self.take(j, false);
            return true;
        }
        let mut news = false;
        for (who, at) in j.list {
            if self.came(who, at) {
                self.read += 1;
                news = true;
            }
        }
        news
    }

    /// Whether what someone does is shown.
    fn shows(&self, who: Id) -> bool {
        match self.only {
            Some(u) => u == who,
            None => !self.hidden.contains(&who),
        }
    }

    fn shows_row(&self, r: &Row) -> bool {
        match r {
            Row::Day(_) => true,
            Row::Entry(e) => self.shows(e.user_id),
            Row::Move(m) if matches!(m.what, What::Came | What::Went) => self.shows(m.who.id),
            // Nobody knows who did it.
            Row::Move(_) => self.only.is_none(),
        }
    }

    /// The last entry that was read, if there are older ones, and the same for joins.
    fn ends(&self) -> (Option<i64>, Option<i64>) {
        let log = self.log.as_ref().filter(|l| l.more()).and_then(|l| l.entries().last());
        let join = self.moves.iter().rfind(|m| m.what == What::Came).filter(|_| self.more && self.only.is_none());
        (log.map(|e| unix_secs(e.id)), join.map(|m| m.at))
    }

    /// Everything in order, with the days. It ends where one of the two lists hasn't been
    /// read any further, since nobody would see that something is missing there.
    fn rows(&self) -> Vec<Row<'_>> {
        let (a, b) = self.ends();
        let from = a.max(b).unwrap_or(i64::MIN);
        let mut log = self.log.as_ref().map_or(&[][..], |l| l.entries()).iter().peekable();
        let mut moves = self.moves.iter().peekable();
        let (mut out, mut day) = (Vec::new(), None);
        loop {
            let (e, m) = (log.peek().map(|e| unix_secs(e.id)), moves.peek().map(|m| m.at));
            let Some(at) = e.max(m).filter(|t| *t >= from) else { break };
            let next = if e >= m { log.next().map(Row::Entry) } else { moves.next().map(Row::Move) };
            let Some(row) = next.filter(|r| self.shows_row(r)) else { continue };
            let d = crate::local(at).0;
            if day.replace(d) != Some(d) {
                out.push(Row::Day(at));
            }
            out.push(row);
        }
        out
    }

    fn high(&self, scale: f32) -> i32 {
        self.rows().iter().map(|r| r.high(scale)).sum()
    }

    /// Takes in what happened. Says whether that shows. `now` is when it was heard, and
    /// `logged` whether this account can read the log, where every ban is.
    fn hear(&mut self, n: News, logged: bool, now: i64) -> bool {
        self.out.retain(|o| now - o.1 <= SAME);
        let went = |v: &mut Vec<Move>, u: Id| {
            v.retain(|m| m.what != What::Went || m.who.id != u || now - m.at > SAME);
        };
        match n {
            News::Came(_, m) => {
                let at = iso_secs(&m.joined_at).unwrap_or(now);
                if let Some(p) = self.person.as_mut().filter(|p| p.user == m.user.id) {
                    p.joined = Some(Some(at));
                }
                if !self.came(m.user, at) {
                    return self.person.is_some();
                }
                self.read += 1;
            }
            News::Greeted(_, who, at) => {
                if !self.came(who, at) {
                    return false;
                }
                self.read += 1;
            }
            News::Went(_, u) => {
                if let Some(p) = self.person.as_mut().filter(|p| p.user == u) {
                    p.joined = Some(None);
                }
                if self.out.iter().any(|o| o.0 == u) {
                    return self.person.is_some();
                }
                // Those who joined before them move up a place.
                if self.moves.iter().any(|m| m.who.id == u && m.what == What::Came) {
                    self.read = self.read.saturating_sub(1);
                }
                let who = self.moves.iter().find(|m| m.who.id == u && !m.who.username.is_empty());
                let who = who.map_or(User { id: u, ..Default::default() }, |m| m.who.clone());
                self.add(Move { who, at: now, what: What::Went });
            }
            News::Ban(..) if logged => return false,
            News::Ban(_, u, on) => {
                if on {
                    self.out.push((u, now));
                    went(&mut self.moves, u);
                }
                let what = if on { What::Banned } else { What::Unbanned };
                self.add(Move { who: User { id: u, ..Default::default() }, at: now, what });
            }
            News::Logged(_, e) => {
                if let Some(u) = e.about().filter(|_| e.out()) {
                    self.out.push((u, now));
                    went(&mut self.moves, u);
                }
                if let Some(p) = &mut self.person {
                    if let (Some(r), Some(past)) = (&mut p.record, e.past(p.user)) {
                        r.add(past);
                    }
                }
                if self.only.is_some_and(|u| u != e.user_id) {
                    return self.person.is_some();
                }
                if !self.log.get_or_insert_with(Log::default).happened(*e) {
                    return false;
                }
            }
        }
        let long = self.moves.len() > MOST;
        self.moves.truncate(MOST);
        self.cut |= self.log.as_mut().is_some_and(|l| l.cut(MOST)) || long;
        true
    }
}

impl Data {
    /// Whether this account has any use for the mod view in a server.
    pub fn moderates(&self, g: Id) -> bool {
        g != 0 && self.guild(g).is_some() && (self.judges(g) || self.can(g, admin::AUDIT))
    }

    /// Whether this account may look up who joined.
    fn lists(&self, g: Id) -> bool {
        self.judges(g) || [admin::GUILD, admin::ROLES, admin::NICKS].iter().any(|p| self.can(g, *p))
    }

    /// Whether so many are in a server that Fluxer doesn't say who joins.
    fn crowded(&self, g: Id) -> bool {
        self.guild(g).is_some_and(|g| g.count.map_or(g.large, |c| c.1 > CROWD))
    }
}

impl App {
    /// Whether the open conversation shows it in place of its members, where there is room.
    pub fn mod_open(&self) -> bool {
        self.cfg.mod_view && self.search.is_none() && self.d.moderates(self.guild_of(self.chan))
    }

    pub fn mod_wide(&self) -> i32 {
        self.px(self.cfg.mod_width as f32)
    }

    pub fn moderate(&mut self, d: Do) {
        match d {
            Do::Key if self.mod_open() && (self.popup.is_some() || !self.mod_keyed) => {
                if self.popup.is_none() && !self.area_right.empty() {
                    self.mod_focus();
                }
            }
            Do::Toggle | Do::Key if self.mod_open() => self.mod_close(),
            Do::Toggle | Do::Key => {
                if self.mod_start() {
                    if matches!(d, Do::Key) {
                        self.mod_focus();
                    }
                    if !self.touch.on
                        && self.size.0
                            < self.px(self.metrics().rail + self.cfg.lists[0] as f32 + 340.0) + self.px(WIDTHS.0 as f32)
                    {
                        self.say("The mod view needs a wider window.");
                    }
                }
            }
            Do::Show(u, _) => {
                if u == 0 || !self.mod_start() {
                    return;
                }
                (self.popup, self.under) = (None, None);
                let g = self.guild_of(self.chan);
                let v = self.modview.get_or_insert_with(|| ModView::new(g));
                if v.guild != g {
                    *v = ModView::new(g);
                }
                if v.person.is_some() || self.popup.is_some() {
                    // It came from elsewhere than the line.
                    v.what = None;
                }
                v.person = Some(Box::new(Person { user: u, ..Default::default() }));
                self.lay.forget_found();
                self.mod_person();
                self.mod_keyed = true;
                if self.keyboard.is_some() {
                    self.mod_focus();
                }
            }
            Do::What(user, id) => {
                (self.popup, self.under) = (None, None);
                let Some(v) = &mut self.modview else { return };
                (v.person, v.what) = (None, Some(Line { id, user, scroll: 0.0 }));
                self.mod_keyed = true;
                if self.keyboard.is_some() {
                    self.mod_focus();
                }
            }
            Do::Feed => {
                if let Some(v) = &mut self.modview {
                    // From a person back to what led there.
                    if v.person.take().is_none() {
                        v.what = None;
                    }
                }
                if self.keyboard.is_some() {
                    self.mod_focus();
                }
            }
            Do::Older => {
                self.mod_goal();
                self.mod_fetch(true);
            }
            Do::Filter => self.mod_filter(),
            Do::Only(u) => self.mod_only(Some(u)),
            Do::All if self.modview.as_ref().is_some_and(|v| v.only.is_some()) => self.mod_only(None),
            Do::Hide(_) | Do::All => {
                (self.popup, self.under) = (None, None);
                let Some(g) = self.modview.as_ref().map(|v| v.guild) else { return };
                let hidden = self.cfg.mod_hidden.entry(g).or_default();
                match d {
                    Do::Hide(u) if hidden.contains(&u) => hidden.retain(|h| *h != u),
                    Do::Hide(u) => hidden.push(u),
                    _ => hidden.clear(),
                }
                let new = hidden.clone();
                self.cfg.mod_hidden.retain(|_, v| !v.is_empty());
                self.cfg.save();
                if let Some(v) = &mut self.modview {
                    (v.hidden, v.scroll) = (new, 0.0);
                    if matches!(d, Do::Hide(u) if v.only == Some(u)) {
                        self.mod_only(None);
                    }
                }
                self.mod_goal();
                self.mod_fill();
            }
            Do::Again => self.mod_fetch(false),
            Do::Past => self.mod_past(),
            Do::Said(n) => self.mod_said(n),
        }
        self.all();
    }

    /// Makes sure that it is open. Says whether it can be.
    fn mod_start(&mut self) -> bool {
        if !self.d.moderates(self.guild_of(self.chan)) {
            self.say("The mod view is for servers where you can moderate.");
            return false;
        }
        self.search = None;
        self.lay.forget_found();
        if !self.cfg.mod_view {
            self.cfg.mod_view = true;
            self.cfg.save();
        }
        self.net.want_live(true);
        true
    }

    pub fn mod_close(&mut self) {
        self.cfg.mod_view = false;
        self.cfg.save();
        (self.modview, self.mod_keyed) = (None, false);
        self.net.want_live(false);
    }

    /// Puts the keyboard on its first button.
    fn mod_focus(&mut self) {
        self.mod_keyed = true;
        let back = self.modview.as_ref().is_some_and(|v| v.person.is_some() || v.what.is_some());
        self.keyboard_at(&act(if back { Do::Feed } else { Do::Toggle }));
    }

    /// Something may have been missed: a new session began, or another server was open.
    pub fn mod_stale(&mut self) {
        if let Some(v) = &mut self.modview {
            (v.stale, v.waits) = (true, false);
        }
    }

    /// Something was done here. Where that isn't told by itself, it is looked up.
    pub fn mod_judged(&mut self) {
        if self.net.deaf() {
            self.mod_stale();
        }
    }

    /// Asks for what it is about to show, if that hasn't been done.
    fn mod_follow(&mut self) {
        let g = self.guild_of(self.chan);
        let v = self.modview.get_or_insert_with(|| ModView::new(g));
        if v.guild != g {
            *v = ModView::new(g);
        }
        // Only a new session tells who comes and goes. A call wouldn't survive that unheard.
        if self.offline.is_none() && !v.renewed && self.voice.call.is_none() && self.net.deaf() {
            (v.renewed, v.waits) = (true, true);
            self.net.renew();
        }
        if v.hidden.is_empty() {
            v.hidden = self.cfg.mod_hidden.get(&g).cloned().unwrap_or_default();
        }
        if v.stale && !v.waits {
            v.stale = false;
            let someone = v.person.is_some();
            self.mod_goal();
            self.mod_fetch(false);
            if someone {
                self.mod_person();
            }
        }
    }

    fn mod_fetch(&mut self, older: bool) {
        let Some(v) = self.modview.as_mut().filter(|v| !(older && v.busy)) else { return };
        let guild = v.guild;
        let (a, b) = v.ends();
        // Only what ends first has to go on.
        let log = self.d.can(guild, admin::AUDIT) && (!older || a.is_some() && a >= b);
        let only = v.only;
        let joins = only.is_none() && self.d.lists(guild) && (!older || b.is_some() && b >= a);
        let before = v.log.as_ref().filter(|_| older).and_then(|l| l.entries().last()).map(|e| e.id);
        let skip = if older { v.read } else { 0 };
        (v.busy, v.error) = (true, None);
        if !older {
            v.asked = Some(Instant::now());
        }
        self.net.side(move |h| {
            let log = log.then(|| Log::page(h, guild, before, only));
            let joins = joins.then(|| judge::joined(h, guild, skip));
            Some(Ev::Mods(Box::new(Got::Feed { guild, only, older, log, joins })))
        });
        self.all();
    }

    /// How many lines to look for, where someone's are left out.
    fn mod_goal(&mut self) {
        if let Some(v) = &mut self.modview {
            (v.goal, v.hops) = (if v.hidden.is_empty() { 0 } else { v.rows().len() + 10 }, 0);
        }
    }

    /// Reads on while almost nothing of what came is shown.
    fn mod_fill(&mut self) {
        let Some(v) = &mut self.modview else { return };
        let (a, b) = v.ends();
        let thin = v.only.is_none() && v.rows().len() < v.goal && (a, b) != (None, None);
        // Not when it is up to the joins, and those can't be read.
        let stuck = v.trouble.is_some() && b.is_some() && b >= a;
        if thin && !stuck && v.hops < 5 && !v.busy && !v.cut && v.error.is_none() {
            v.hops += 1;
            self.mod_fetch(true);
        }
    }

    /// When to look up who joined, in a server where Fluxer doesn't say so.
    pub fn mod_wake(&self) -> Option<Instant> {
        let v = self.modview.as_ref()?;
        let seen = self.screen == Screen::Main && !self.voice.hidden && self.offline.is_none() && self.mod_open();
        let wanted = seen && v.guild == self.guild_of(self.chan) && v.only.is_none() && !v.busy && !v.looking;
        // What Fluxer is still making, or didn't answer, is worth another look anywhere.
        let again = v.indexing || v.trouble.is_some();
        if !wanted || !(self.d.crowded(v.guild) || again) || !self.d.lists(v.guild) {
            return None;
        }
        Some(v.asked? + EVERY * 2u32.pow(v.failed.min(4)))
    }

    pub fn mod_tick(&mut self, now: Instant) {
        if self.mod_wake().is_none_or(|t| t > now) {
            return;
        }
        let Some(v) = &mut self.modview else { return };
        let guild = v.guild;
        (v.asked, v.looking) = (Some(now), true);
        self.net.side(move |h| {
            let joins = judge::joined(h, guild, 0);
            Some(Ev::Mods(Box::new(Got::Joins { guild, joins })))
        });
    }

    /// Lets the tests not wait for that.
    pub fn mod_hurry(&mut self) {
        if let Some(v) = &mut self.modview {
            v.asked = v.asked.and_then(|t| t.checked_sub(EVERY));
        }
    }

    /// Whoever left can't be asked for as a member any more, but still has a name.
    fn mod_names(&mut self) {
        let Some(v) = &mut self.modview else { return };
        let guild = v.guild;
        let mut who = std::mem::take(&mut v.nameless);
        who.retain(|u| *u != 0 && v.named.insert(*u));
        if !who.is_empty() {
            self.net.side(move |h| {
                let users = who.iter().filter_map(|u| h.get::<User>(&format!("/users/{u}")).ok()).collect();
                Some(Ev::Mods(Box::new(Got::Names { guild, users })))
            });
        }
    }

    /// Shows what one person did, or everyone again. Fluxer looks for that itself, so it
    /// goes back as far as the log does.
    fn mod_only(&mut self, only: Option<Id>) {
        (self.popup, self.under) = (None, None);
        let Some(v) = &mut self.modview else { return };
        (v.only, v.log, v.person, v.what, v.scroll) = (only, None, None, None, 0.0);
        (v.stale, v.error, v.cut) = (true, None, v.moves.len() >= MOST);
    }

    /// Offers everyone who did something, the busiest first.
    fn mod_filter(&mut self) {
        let Some(v) = &self.modview else { return };
        let mut who: Vec<(usize, Id)> = v.hidden.iter().map(|u| (0, *u)).collect();
        for e in v.log.iter().flat_map(|l| l.entries()).filter(|e| e.user_id != 0) {
            match who.iter_mut().find(|w| w.1 == e.user_id) {
                Some(w) => w.0 += 1,
                None => who.push((1, e.user_id)),
            }
        }
        who.sort_by_key(|w| std::cmp::Reverse(w.0));
        // Whoever is left out has to be there to be let in again.
        let (off, mut on): (Vec<_>, Vec<_>) = who.into_iter().partition(|w| v.hidden.contains(&w.1));
        on.truncate(12);
        let mut items = Vec::new();
        if v.only.is_some() || !v.hidden.is_empty() {
            items.extend([("Show everyone".to_string(), act(Do::All)), admin::gap()]);
        }
        for (_, u) in on.into_iter().chain(off) {
            let name = self.mod_name(v, u);
            let out = v.hidden.contains(&u);
            let line = if out { format!("{name} (hidden)") } else { name.clone() };
            let hide = format!("{} what {name} does", if out { "Show" } else { "Hide" });
            let both = vec![(format!("Only what {name} does"), act(Do::Only(u))), (hide, act(Do::Hide(u)))];
            items.push((line, Act::More(both)));
        }
        if items.is_empty() {
            return self.say("Nobody has done anything here yet.");
        }
        let (x, y) = self.mouse;
        self.over(Popup::Menu { x, y, items });
    }

    /// What the filter offers for someone, while this is open.
    pub fn mod_items(&self, u: Id) -> Vec<(String, Act)> {
        let Some(v) = self.modview.as_ref().filter(|_| self.mod_open()) else { return vec![] };
        let hide = if v.hidden.contains(&u) { "Show what they do" } else { "Hide what they do" };
        vec![("Only what they do".into(), act(Do::Only(u))), (hide.into(), act(Do::Hide(u)))]
    }

    /// Asks for everything about the person that is shown.
    fn mod_person(&mut self) {
        let Some(v) = &mut self.modview else { return };
        let guild = v.guild;
        let Some(p) = &mut v.person else { return };
        let (user, log) = (p.user, self.d.can(guild, admin::AUDIT));
        (p.looking, p.reading, p.lost, p.page) = (true, log, false, 0);
        self.net.side(move |h| {
            let member = match h.ask::<Member>(&format!("/guilds/{guild}/members/{user}")) {
                Ok(m) => Some(Some(m)),
                Err((code, _)) => (code == "UNKNOWN_MEMBER").then_some(None),
            };
            let record = if log { Record::new().read(h, guild, user) } else { None };
            Some(Ev::Mods(Box::new(Got::Person { guild, user, member, record })))
        });
        self.mod_said(1);
    }

    fn mod_past(&mut self) {
        let Some(v) = &mut self.modview else { return };
        let guild = v.guild;
        let Some(p) = v.person.as_mut().filter(|p| !p.reading) else { return };
        let (user, record) = (p.user, p.record.clone().unwrap_or_else(Record::new));
        (p.reading, p.lost) = (true, false);
        self.net.side(move |h| {
            let record = record.read(h, guild, user);
            Some(Ev::Mods(Box::new(Got::Past { guild, user, record })))
        });
    }

    /// Asks for a page of what they wrote.
    fn mod_said(&mut self, page: u32) {
        let chan = self.chan;
        let Some(v) = &mut self.modview else { return };
        let guild = v.guild;
        let Some(p) = v.person.as_mut() else { return };
        let user = p.user;
        (p.asking, p.error, p.next) = (true, None, page);
        let b = json!({
            "hits_per_page": 25, "page": page, "scope": "current", "context_channel_id": chan.to_string(),
            "context_guild_id": guild.to_string(), "author_id": [user.to_string()],
            "sort_by": "timestamp", "sort_order": "desc",
        });
        self.net.side(move |h| {
            let r = h.call("POST", "/search/messages", Some(b));
            let res = r.and_then(|b| serde_json::from_slice(&b).map(Box::new).map_err(|e| e.to_string()));
            Some(Ev::Mods(Box::new(Got::Said { guild, user, page, res })))
        });
    }

    pub fn mod_got(&mut self, g: Got) {
        let Some(v) = &mut self.modview else { return };
        let mut unknown: Vec<Id> = Vec::new();
        let mut met: Vec<Message> = Vec::new();
        match g {
            Got::Joins { guild, joins } => {
                if v.guild != guild {
                    return;
                }
                v.looking = false;
                if v.heed(&joins) {
                    self.dirty = self.dirty.union(&self.area_right);
                }
                let Ok(j) = joins else {
                    v.failed += 1;
                    return;
                };
                v.failed = 0;
                let new: Vec<Id> = j.list.iter().map(|u| u.0.id).collect();
                let (size, old) = (self.scale, v.high(self.scale));
                if !v.fresh(j) {
                    return;
                }
                if v.scroll > 0.0 {
                    v.scroll += (v.high(size) - old).max(0) as f32;
                }
                unknown.extend(new);
            }
            Got::Names { guild, users } => {
                if v.guild != guild {
                    return;
                }
                for u in users.into_iter().filter(|u| !u.username.is_empty()) {
                    for m in v.moves.iter_mut().filter(|m| m.who.id == u.id && m.who.username.is_empty()) {
                        m.who = u.clone();
                    }
                    v.log.get_or_insert_with(Log::default).meet(u);
                }
            }
            Got::Feed { guild, only, older, log, joins } => {
                // The filter was changed while this was on its way.
                if v.guild != guild || v.only != only {
                    return;
                }
                v.busy = false;
                let mut bad = None;
                match log {
                    Some(Ok(l)) => {
                        let named = |u: &Id| *u != 0 && !l.users().iter().any(|x| x.id == *u);
                        let who = l.entries().iter().flat_map(|e| [Some(e.user_id), e.about()]).flatten();
                        unknown.extend(who.filter(named));
                        match v.log.take() {
                            Some(old) if older => v.log = Some(old.join(l)),
                            Some(mut old) => {
                                old.renew(l);
                                v.log = Some(old);
                            }
                            None => v.log = Some(l),
                        }
                    }
                    Some(Err(e)) => bad = Some(e),
                    None => {}
                }
                if let Some(j) = &joins {
                    v.heed(j);
                }
                // Without them the log is still worth reading.
                if let Some(Ok(j)) = joins {
                    unknown.extend(j.list.iter().map(|u| u.0.id));
                    v.take(j, older);
                }
                v.error = bad;
            }
            Got::Person { guild, user, member, record } => {
                let Some(p) = v.person.as_mut().filter(|p| v.guild == guild && p.user == user) else { return };
                (p.looking, p.reading) = (false, false);
                p.lost = record.is_none();
                p.record = record.or(p.record.take());
                if let Some(m) = member {
                    p.joined = m.as_ref().map(|m| iso_secs(&m.joined_at)).map_or(Some(None), |t| t.map(Some));
                    if let Some(m) = m {
                        self.meet(guild, m);
                    }
                }
            }
            Got::Past { guild, user, record } => {
                let Some(p) = v.person.as_mut().filter(|p| v.guild == guild && p.user == user) else { return };
                p.reading = false;
                p.lost = record.is_none();
                p.record = record.or(p.record.take());
            }
            Got::Said { guild, user, page, res } => {
                let Some(p) = v.person.as_mut().filter(|p| v.guild == guild && p.user == user && p.next == page) else {
                    return;
                };
                p.asking = false;
                match res {
                    Ok(f) if f.indexing => p.error = Some("Fluxer is still indexing older messages.".into()),
                    Ok(f) => {
                        p.said.clear();
                        // Another page is read from its top.
                        if p.page != 0 && p.scroll > p.said_at {
                            p.scroll = p.said_at;
                            self.motion.stop_wheel();
                        }
                        (p.page, p.total) = (page, f.total);
                        let new = f.messages.into_iter().filter(|m| m.author.id == user && m.webhook_id == 0);
                        for m in new {
                            met.push(m.clone());
                            if !p.said.iter().any(|o| o.id == m.id) {
                                p.said.push(m);
                            }
                        }
                    }
                    Err(e) => p.error = Some(e),
                }
            }
        }
        // They name others.
        for m in met {
            self.learn(&m);
        }
        for u in unknown {
            if !self.d.users.contains_key(&u) {
                self.want_member(self.modview.as_ref().map_or(0, |v| v.guild), u);
            }
        }
        self.mod_fill();
        self.dirty = self.dirty.union(&self.area_right);
    }

    /// Takes in what Fluxer says is happening.
    pub fn mod_news(&mut self, n: News) {
        let Some(v) = &mut self.modview else { return };
        let (News::Came(guild, _)
        | News::Greeted(guild, ..)
        | News::Went(guild, _)
        | News::Ban(guild, ..)
        | News::Logged(guild, _)) = &n;
        let guild = *guild;
        if guild != v.guild {
            return;
        }
        let mut unknown = vec![];
        let mut new = None;
        match &n {
            News::Came(_, m) => new = Some(m.as_ref().clone()),
            News::Greeted(..) | News::Went(..) => {}
            News::Ban(_, u, _) => unknown.push(*u),
            News::Logged(_, e) => unknown.extend([Some(e.user_id), e.about()].into_iter().flatten()),
        }
        let (size, old) = (self.scale, v.high(self.scale));
        if !v.hear(n, self.d.can(guild, admin::AUDIT), crate::now()) {
            return;
        }
        // Nothing moves for someone who reads further down.
        if v.scroll > 0.0 {
            v.scroll += (v.high(size) - old).max(0) as f32;
        }
        if let Some(m) = new {
            self.meet(guild, m);
        }
        for u in unknown {
            if u != 0 && !self.d.users.contains_key(&u) {
                self.want_member(guild, u);
            }
        }
        self.dirty = self.dirty.union(&self.area_right);
    }

    /// A message came. If its author is on show, it is the latest of theirs.
    pub fn mod_wrote(&mut self, m: &Message) {
        let guild = self.guild_of(m.channel_id);
        let Some(v) = self.modview.as_mut().filter(|v| v.guild == guild && m.webhook_id == 0) else { return };
        v.remember(m.id, m.author.id);
        // Where Fluxer greets everyone, that is the first anyone hears of them.
        if m.kind == 7 {
            return self.mod_news(News::Greeted(guild, m.author.clone(), unix_secs(m.id)));
        }
        let Some(p) = v.person.as_mut().filter(|p| p.user == m.author.id) else { return };
        if p.page > 0 && !p.said.iter().any(|o| o.id == m.id) {
            if p.page == 1 {
                p.said.insert(0, m.clone());
            }
            p.total += 1;
            self.dirty = self.dirty.union(&self.area_right);
        }
    }

    /// Messages were deleted.
    pub fn mod_gone(&mut self, chan: Id, ids: &[Id]) {
        let guild = self.guild_of(chan);
        let Some(v) = self.modview.as_mut().filter(|v| v.guild == guild) else { return };
        // The log is about to say that they were deleted, but not whose they were.
        for m in self.logs.get(&chan).iter().flat_map(|l| &l.msgs).filter(|m| m.webhook_id == 0 && ids.contains(&m.id))
        {
            if !v.wrote.iter().any(|w| w.0 == m.id) {
                v.remember(m.id, m.author.id);
            }
        }
        let Some(p) = &mut v.person else { return };
        let n = p.said.len();
        p.said.retain(|m| !ids.contains(&m.id));
        p.total = p.total.saturating_sub((n - p.said.len()) as u32);
        self.dirty = self.dirty.union(&self.area_right);
    }

    /// Gives it the keys, or gives them back to the message box.
    pub fn mod_keys(&mut self, on: bool) {
        if self.mod_keyed != on {
            self.mod_keyed = on;
            self.all();
        }
    }

    /// Something was clicked. What stands above everything doesn't change where keys go.
    pub fn mod_point(&mut self) {
        if self.popup.is_none() {
            let (x, y) = self.mouse;
            self.mod_keys(self.area_right.contains(x, y) && self.mod_open());
        }
    }

    /// Whether keys go there right now.
    pub fn mod_held(&self) -> bool {
        self.mod_keyed && self.popup.is_none() && !self.area_right.empty() && self.mod_open()
    }

    /// Closes it for Esc, where nothing else is left to close. Says whether it was there.
    pub fn mod_escape(&mut self) -> bool {
        let there = self.mod_open() && !self.area_right.empty();
        if there {
            self.mod_close();
            self.all();
        }
        there
    }

    /// Who its letters are for, if they go there.
    pub fn mod_aim(&self) -> Option<Id> {
        if !self.mod_held() {
            return None;
        }
        let row = match self.keyboard_hit().map(|h| &h.act) {
            Some(Act::Mod(Do::Show(u, _) | Do::What(u, _))) => Some(*u),
            _ => None,
        };
        let card = || {
            let v = self.modview.as_ref()?;
            v.person.as_ref().map(|p| p.user).or(v.what.as_ref().map(|l| l.user))
        };
        row.or_else(card).filter(|u| *u != 0)
    }

    /// While the keys go to the mod view, single letters act on the person there. Each
    /// still opens the window or the question that a click would. Any other letter is the
    /// start of a message.
    pub fn mod_key(&mut self, e: &KeyIn) -> bool {
        if self.popup.is_none() && !self.mod_open() {
            // Something else is there now, and they don't come back with it.
            self.mod_keyed = false;
        }
        if !self.mod_held() {
            return false;
        }
        match e.k {
            K::Esc if self.picking() || self.comp.is_some() || self.watch_fills() => return false,
            K::Esc => {
                self.keyboard_end();
                return self.mod_escape();
            }
            // From where the pointer was left there is no way to go. It begins at the top.
            K::Tab | K::Up | K::Down | K::Left | K::Right if self.keyboard_in(&self.area_right).is_none() => {
                self.mod_focus();
                return true;
            }
            K::Tab | K::Up | K::Down | K::Left | K::Right | K::PgUp | K::PgDn => return false,
            K::Enter if self.keyboard_in(&self.area_right).is_some() => return false,
            _ => {}
        }
        let used = !e.ctrl && !e.alt && self.mod_letter(e);
        if !used {
            self.mod_keys(false);
        }
        used
    }

    fn mod_letter(&mut self, e: &KeyIn) -> bool {
        let Some(v) = &self.modview else { return false };
        let (guild, card) = (v.guild, v.person.is_some() || v.what.is_some());
        if e.k == K::Back && card {
            self.act(act(Do::Feed));
            return true;
        }
        let Some(user) = self.mod_aim().filter(|_| e.k == K::Char) else { return false };
        let head = Rect::new(self.area_right.x + self.px(12.0), self.area_right.y, 0, self.px(48.0));
        let r = self.keyboard_in(&self.area_right).unwrap_or(head);
        let deed = match e.text.to_lowercase().as_str() {
            "t" => Some((Deed::Quiet, "time out")),
            "k" => Some((Deed::Kick, "kick")),
            "b" => Some((Deed::Ban, "ban")),
            "d" => None,
            _ => return false,
        };
        // What opens does so beside the button, not where the pointer was left.
        let mouse = std::mem::replace(&mut self.mouse, (r.x, r.bottom()));
        match deed {
            Some((d, word)) if !self.d.deeds(guild, user).contains(&d) => {
                let name = self.d.user_name(user, guild);
                self.say(format!("You can't {word} {name}."));
            }
            Some((d, _)) => self.act(Act::Judge(judge::Do::Open(guild, vec![user], d))),
            None => self.act(Act::Judge(judge::Do::PickOf(user))),
        }
        self.mouse = mouse;
        true
    }

    /// Where keys go, in words, for the tests.
    pub fn mod_keys_words(&self) -> String {
        let to = match (self.mod_held(), self.mod_aim()) {
            _ if self.popup.is_some() => "a window".into(),
            (true, Some(u)) => self.d.user_name(u, self.guild_of(self.chan)),
            (true, None) => "nobody".into(),
            _ => "the text".into(),
        };
        format!("for {to}, wrote {:?}", self.ed_string())
    }

    /// What it shows, in words, for the tests.
    pub fn mod_words(&self) -> String {
        let Some(v) = &self.modview else { return "closed".into() };
        if let Some(p) = &v.person {
            let past = p.record.as_ref().map_or(0, |r| r.past.len());
            return format!("{} was judged {past} times, wrote {}", self.mod_name(v, p.user), p.said.len());
        }
        if let Some(l) = &v.what {
            let row = v.rows().into_iter().find(|r| r.id() == l.id);
            let text = match row {
                Some(Row::Entry(e)) => v.log.as_ref().map(|l| self.log_words(v.guild, l, e).0),
                Some(Row::Move(m)) => Some(self.move_words(v, m)),
                _ => None,
            };
            return format!("in full: {}", text.unwrap_or_else(|| "gone".into()));
        }
        let words = v.rows().into_iter().filter_map(|r| match r {
            Row::Day(_) => None,
            Row::Entry(e) => {
                let whose = v.author(e).map(|u| format!(" by {}", self.mod_name(v, u)));
                Some(self.log_words(v.guild, v.log.as_ref()?, e).0 + &whose.unwrap_or_default())
            }
            Row::Move(m) => Some(self.move_words(v, m)),
        });
        self.mod_note(v).into_iter().chain(words).collect::<Vec<_>>().join("; ")
    }

    // ---- drawing ----

    fn mod_user(&self, v: &ModView, u: Id) -> User {
        let known = self.d.users.get(&u).filter(|u| !u.username.is_empty());
        let seen = v.log.iter().flat_map(|l| l.users()).chain(v.moves.iter().map(|m| &m.who));
        let read = v.person.iter().filter_map(|p| p.record.as_ref()).flat_map(|r| &r.users);
        let any = || seen.chain(read).find(|x| x.id == u && !x.username.is_empty());
        known.or_else(any).cloned().unwrap_or(User { id: u, ..Default::default() })
    }

    fn mod_name(&self, v: &ModView, u: Id) -> String {
        if self.d.users.contains_key(&u) {
            return self.d.user_name(u, v.guild);
        }
        match self.mod_user(v, u).display() {
            "" => "Someone".into(),
            s => s.into(),
        }
    }

    fn move_words(&self, v: &ModView, m: &Move) -> String {
        let what = match m.what {
            What::Came => "joined",
            What::Went => "left",
            What::Banned => "was banned",
            What::Unbanned => "was unbanned",
        };
        format!("{} {what}", self.mod_name(v, m.who.id))
    }

    pub fn mod_view(&mut self, cv: &mut Canvas, area: Rect) {
        self.mod_follow();
        let Some(mut v) = self.modview.take() else { return };
        let c = self.theme.colors.clone();
        let (pad, top, k) = (self.px(12.0), self.px(48.0), self.px(28.0));
        let mut x = area.x + pad;
        if v.person.is_some() || v.what.is_some() {
            let w = self.tw("Back", Face::Ui) + self.px(20.0);
            self.button(cv, Rect::new(x - self.px(8.0), (top - k) / 2, w, k), "Back", act(Do::Feed), false);
            x += w;
        }
        let close = Rect::new(area.right() - k - self.px(8.0), (top - k) / 2, k, k);
        self.txt(cv, "Mod view", x, top / 2, close.x - x, Face::Name, c.bright);
        self.cross(cv, close, act(Do::Toggle));
        self.rule(cv, area.x, top, area.w);
        let mut view = Rect::new(area.x, top + self.px(3.0), area.w, area.h - top - self.px(3.0));
        if self.net.deaf() && !v.waits {
            let s = "This goes on live once your call is over.";
            let h = self.px(28.0);
            self.txt(cv, s, area.x + pad, view.y + h / 2, view.w - 2 * pad, Face::Small, c.muted);
            (view.y, view.h) = (view.y + h, view.h - h);
        }
        let old = cv.push_clip(view);
        if let Some(mut p) = v.person.take() {
            // Where it ends is only known once it is drawn. After scrolling past that, once more.
            let hits = self.hits.len();
            for _ in 0..2 {
                let (high, said_at) = self.person_card(cv, view, &v, &p);
                p.said_at = said_at as f32;
                let most = (high - view.h).max(0) as f32;
                if p.scroll <= most {
                    break;
                }
                p.scroll = most;
                self.hits.truncate(hits);
                cv.fill(view, c.sidebar);
            }
            v.person = Some(p);
        } else if let Some(mut l) = v.what.take() {
            let hits = self.hits.len();
            for _ in 0..2 {
                let most = (self.line_card(cv, view, &v, &l) - view.h).max(0) as f32;
                if l.scroll <= most {
                    break;
                }
                l.scroll = most;
                self.hits.truncate(hits);
                cv.fill(view, c.sidebar);
            }
            v.what = Some(l);
        } else {
            let h = self.filter_view(cv, view, &v);
            let view = Rect::new(view.x, view.y + h, view.w, view.h - h);
            cv.clip = view.intersect(&old);
            self.feed_view(cv, view, &mut v);
        }
        cv.clip = old;
        self.modview = Some(v);
        self.mod_names();
    }

    /// Says what is left out, above the list. Gives how high that is.
    fn filter_view(&mut self, cv: &mut Canvas, view: Rect, v: &ModView) -> i32 {
        let c = self.theme.colors.clone();
        let (h, k, pad) = (self.px(40.0), self.px(26.0), self.px(12.0));
        let mut right = view.right() - pad;
        let on = v.only.is_some() || !v.hidden.is_empty();
        let more = if on { Some(("Show all", Do::All)) } else { None };
        for (s, d) in [Some(("Filter", Do::Filter)), more].into_iter().flatten() {
            let w = self.tw(s, Face::Ui) + self.px(18.0);
            right -= w;
            self.button(cv, Rect::new(right, view.y + (h - k) / 2, w, k), s, act(d), false);
            right -= self.px(6.0);
        }
        let s = match (v.only, &v.hidden[..]) {
            (Some(u), _) => format!("Only {}", self.mod_name(v, u)),
            (None, [u]) => format!("Without {}", self.mod_name(v, *u)),
            (None, [u, rest @ ..]) => format!("Without {} and {} more", self.mod_name(v, *u), rest.len()),
            (None, []) if self.d.crowded(v.guild) && self.d.lists(v.guild) => {
                format!("Joins are looked up every {} s", EVERY.as_secs())
            }
            (None, []) => "Everyone".into(),
        };
        let x = view.x + pad;
        let col = if on { c.accent } else { c.muted };
        self.txt(cv, &self.veil(&s), x, view.y + h / 2, right - x, Face::Small, col);
        let Some(note) = self.mod_note(v) else { return h };
        self.txt(cv, &note, x, view.y + h + self.px(4.0), view.w - 2 * pad, Face::Small, c.muted);
        h + self.px(18.0)
    }

    /// Why nobody seems to join, as far as anyone can tell.
    fn mod_note(&self, v: &ModView) -> Option<String> {
        if v.only.is_some() || v.stale || v.busy && !v.listed {
            return None;
        }
        let crowded = self.d.crowded(v.guild);
        if !self.d.lists(v.guild) {
            return crowded.then(|| "Your roles don't let you look up who joins.".into());
        }
        if let Some(e) = &v.trouble {
            return Some(format!("Can't look up who joined: {e}"));
        }
        if v.indexing {
            return Some("Fluxer is still going through the members.".into());
        }
        let heard = v.moves.iter().find(|m| m.what == What::Came).map(|m| m.at);
        match v.newest.max(heard) {
            _ if !crowded => None,
            None => Some("Fluxer lists nobody who joined.".into()),
            Some(t) if crate::now() - t < QUIET => None,
            Some(t) => {
                let day = crate::day_name(t);
                let near = matches!(day.as_str(), "today" | "yesterday");
                Some(format!(
                    "Last join Fluxer lists: {}",
                    if near { format!("{day}, {}", self.cfg.display.clock(t)) } else { day }
                ))
            }
        }
    }

    fn feed_view(&mut self, cv: &mut Canvas, view: Rect, v: &mut ModView) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (size, pad) = (self.scale, self.px(12.0));
        let older = v.ends() != (None, None);
        // What stands below the last line, and whether that is a button.
        let foot = match &v.error {
            Some(e) => (e.clone(), Some("Try again")),
            None if v.busy || v.stale => ("Loading".into(), None),
            None if v.cut => ("The rest is in the server settings, under Log.".into(), None),
            None if older => (String::new(), Some("Show older")),
            None if v.only.is_some() && v.rows().is_empty() => ("Nothing of theirs is in the log.".into(), None),
            None if self.d.can(v.guild, admin::AUDIT) => ("Fluxer keeps 45 days of the log.".into(), None),
            None => ("You can't see the log here, only who joins and leaves.".into(), None),
        };
        let rows = v.rows();
        let all = rows.iter().map(|r| r.high(size)).sum::<i32>() + self.px(64.0);
        let scroll = v.scroll.min((all - view.h).max(0) as f32);
        let mut y = view.y - scroll as i32;
        let mut nameless = Vec::new();
        for row in &rows {
            let h = row.high(size);
            let r = Rect::new(view.x + self.px(6.0), y, view.w - self.px(12.0), h);
            y += h;
            let seen = r.intersect(&view);
            if seen.empty() {
                continue;
            }
            // Who to show, whose picture it is, what happened, and since when that is news.
            let (user, face, text, sub, col, id) = match row {
                Row::Day(at) => {
                    let mut s = crate::day_name(*at);
                    s[..1].make_ascii_uppercase();
                    self.txt(cv, &s, view.x + pad, r.y + h * 3 / 5, r.w, Face::Small, c.muted);
                    continue;
                }
                Row::Entry(e) => {
                    let Some(l) = &v.log else { continue };
                    let (text, mut sub) = self.log_words(v.guild, l, e);
                    let author = v.author(e);
                    if let Some(u) = author {
                        sub += &format!(", written by {}", self.mod_name(v, u));
                    }
                    let col = if e.out() { c.danger } else { c.muted };
                    nameless.extend(e.about().filter(|u| e.gone() && self.mod_user(v, *u).username.is_empty()));
                    (e.about().or(author).unwrap_or(e.user_id), e.user_id, text, sub, col, e.id)
                }
                Row::Move(m) => {
                    let (mut sub, mut col) = (self.cfg.display.clock(m.at), c.muted);
                    let made = unix_secs(m.who.id);
                    if self.mod_user(v, m.who.id).username.is_empty() {
                        nameless.push(m.who.id);
                    }
                    if m.what == What::Came && crate::now() - made < YOUNG {
                        sub += &format!(", account made {}", ago(made));
                        col = c.accent;
                    }
                    (m.who.id, m.who.id, self.move_words(v, m), sub, col, row.id())
                }
            };
            if self.hot(&seen) && self.popup.is_none() {
                cv.rrect(r, self.px(t.shape.radius as f32), c.hover);
            }
            let s = self.px(28.0);
            let ar = Rect::new(view.x + pad, r.y + (h - s) / 2, s, s);
            let who = self.mod_user(v, face);
            self.avatar_in(cv, &seen, ar, &who, v.guild);
            let x = ar.right() + self.px(10.0);
            let w = r.right() - x - self.px(6.0);
            let (mid, off) = (r.y + h / 2, self.px(9.0));
            self.txt(cv, &self.veil(&text), x, mid - off, w, Face::Ui, c.text);
            self.txt(cv, &self.veil(&sub), x, mid + off, w, Face::Small, col);
            self.hits.push(Hit { r: seen, act: act(Do::What(user, id)), alt: Some(Act::PersonMenu(user, v.guild)) });
        }
        let (note, button) = foot;
        let r = Rect::new(view.x + pad, y, view.w - 2 * pad, self.px(26.0));
        self.txt(cv, &note, r.x, r.y + r.h / 2, r.w, Face::Small, if v.error.is_some() { c.danger } else { c.muted });
        if let Some(s) = button {
            let up = if note.is_empty() { self.px(4.0) } else { r.h };
            let b = Rect::new(r.x, y + up, r.w, self.px(32.0));
            self.pen_button(cv, b, view, s, act(if older { Do::Older } else { Do::Again }));
        }
        (v.scroll, v.nameless) = (scroll, nameless);
    }

    /// A button that is cut off at the edge of a list.
    fn pen_button(&mut self, cv: &mut Canvas, r: Rect, view: Rect, s: &str, a: Act) {
        self.button(cv, r, s, a, false);
        if let Some(h) = self.hits.last_mut() {
            h.r = h.r.intersect(&view);
        }
    }

    fn pen_head(&mut self, cv: &mut Canvas, pen: &mut Pen, s: &str) {
        let c = self.theme.colors.clone();
        pen.y += self.px(10.0);
        cv.fill(Rect::new(pen.x, pen.y, pen.w, self.px(1.0)), c.border);
        let h = self.px(30.0);
        self.txt(cv, s, pen.x, pen.y + h * 3 / 5, pen.w, Face::Name, c.bright);
        pen.y += h;
    }

    fn pen_text(&mut self, cv: &mut Canvas, pen: &mut Pen, s: &str, col: Color) {
        let h = self.px(20.0);
        self.txt(cv, s, pen.x, pen.y + h / 2, pen.w, Face::Small, col);
        pen.y += h;
    }

    /// Text that goes on in the next line where it has to.
    fn pen_wrap(&mut self, cv: &mut Canvas, pen: &mut Pen, s: &str, guild: Id, a: Act) {
        let t = self.theme.clone();
        let runs = [Run { text: s.into(), st: 0, span: None }];
        let b = self.rich(&runs, t.fonts.size, t.colors.text, pen.w, guild, false);
        let r = Rect::new(pen.x, pen.y, pen.w, b.h);
        let seen = r.intersect(&pen.view);
        if !seen.empty() {
            self.fonts.draw(cv, &b.buf, r.x, r.y, t.colors.text, &|_| true);
            self.on(seen, a);
        }
        pen.y += b.h + self.px(4.0);
    }

    /// Two lines that belong together.
    fn pen_row(&mut self, cv: &mut Canvas, pen: &mut Pen, a: (&str, Color), b: (&str, Color), to: Option<(Act, Act)>) {
        let t = self.theme.clone();
        let (h, out) = (self.px(40.0), self.px(6.0));
        let r = Rect::new(pen.x - out, pen.y, pen.w + 2 * out, h);
        pen.y += h;
        let seen = r.intersect(&pen.view);
        if seen.empty() {
            return;
        }
        if to.is_some() && self.hot(&seen) && self.popup.is_none() {
            cv.rrect(r, self.px(t.shape.radius as f32), t.colors.hover);
        }
        let (mid, off) = (r.y + h / 2, self.px(8.0));
        self.txt(cv, a.0, pen.x, mid - off, pen.w, Face::Small, a.1);
        self.txt(cv, b.0, pen.x, mid + off, pen.w, Face::Ui, b.1);
        if let Some((act, alt)) = to {
            self.hits.push(Hit { r: seen, act, alt: Some(alt) });
        }
    }

    /// Small boxes one after the other, as many in a line as fit. Those with an action are buttons.
    fn pen_boxes(&mut self, cv: &mut Canvas, pen: &mut Pen, all: Vec<(String, Color, Option<Act>)>) {
        let t = self.theme.clone();
        let c = &t.colors;
        let gap = self.px(6.0);
        let (mut x, mut h) = (0, 0);
        for (s, col, a) in all {
            let (face, room) = if a.is_some() { (Face::Ui, 20.0) } else { (Face::Small, 14.0) };
            let w = (self.tw(&s, face) + self.px(room)).min(pen.w);
            if x > 0 && x + w > pen.w {
                pen.y += h + gap;
                x = 0;
            }
            h = self.px(if a.is_some() { 30.0 } else { 22.0 });
            let r = Rect::new(pen.x + x, pen.y, w, h);
            x += w + gap;
            let seen = r.intersect(&pen.view);
            if seen.empty() {
                continue;
            }
            let back = match &a {
                Some(_) if self.hot(&seen) => c.hover,
                Some(_) => c.raised,
                None => c.sidebar,
            };
            cv.boxed(r, self.px(t.shape.radius as f32).min(h / 2), self.px(1.0), c.border, back);
            self.centre(cv, &s, r, face, col);
            if let Some(a) = a {
                self.on(seen, a);
            }
        }
        pen.y += h + gap;
    }

    /// Someone who took part, and what they were in it. Leads to all that is known of them.
    fn pen_who(&mut self, cv: &mut Canvas, pen: &mut Pen, v: &ModView, part: &str, u: Id) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (h, out, s) = (self.px(52.0), self.px(6.0), self.px(36.0));
        let r = Rect::new(pen.x - out, pen.y, pen.w + 2 * out, h);
        pen.y += h;
        let seen = r.intersect(&pen.view);
        if seen.empty() {
            return;
        }
        if self.hot(&seen) && self.popup.is_none() {
            cv.rrect(r, self.px(t.shape.radius as f32), c.hover);
        }
        let who = self.mod_user(v, u);
        self.avatar_in(cv, &seen, Rect::new(pen.x, r.y + (h - s) / 2, s, s), &who, v.guild);
        let x = pen.x + s + self.px(10.0);
        let w = pen.x + pen.w - x;
        let (mid, off) = (r.y + h / 2, self.px(9.0));
        let col = self.d.guild(v.guild).and_then(|g| g.color_of(u)).map_or(c.bright, |r| t.readable(r));
        self.txt(cv, part, x, mid - off, w, Face::Small, c.muted);
        self.txt(cv, &self.mod_name(v, u), x, mid + off, w, Face::Name, col);
        self.hits.push(Hit { r: seen, act: act(Do::Show(u, 0)), alt: Some(Act::PersonMenu(u, v.guild)) });
    }

    /// Everything about one line of the list. Gives how high that is.
    fn line_card(&mut self, cv: &mut Canvas, view: Rect, v: &ModView, l: &Line) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let (g, pad) = (v.guild, self.px(12.0));
        let start = view.y - l.scroll as i32;
        let mut pen = Pen { x: view.x + pad, y: start + pad, w: view.w - 2 * pad, view };
        let Some(row) = v.rows().into_iter().find(|r| r.id() == l.id && l.id != 0) else {
            self.pen_text(cv, &mut pen, "This is no longer in the list.", c.muted);
            return pen.y + pad - start;
        };
        let (text, at) = match (&row, &v.log) {
            (Row::Entry(e), Some(log)) => (self.log_words(g, log, e).0, unix_secs(e.id)),
            (Row::Move(m), _) => (self.move_words(v, m), m.at),
            _ => return 0,
        };
        let runs = [Run { text: self.veil(&text).into(), st: 0, span: None }];
        let b = self.rich(&runs, t.fonts.name_size, c.bright, pen.w, g, false);
        self.fonts.draw(cv, &b.buf, pen.x, pen.y, c.bright, &|_| true);
        pen.y += b.h + self.px(2.0);
        let when = format!("{}, {}", self.cfg.display.full_time(at), ago(at));
        self.pen_text(cv, &mut pen, &when, c.muted);

        // Who did it, and to whom.
        let mut acts: Vec<(String, Color, Option<Act>)> = Vec::new();
        self.pen_head(cv, &mut pen, "Who");
        match &row {
            Row::Entry(e) => {
                let to = e.about().filter(|u| *u != e.user_id);
                if e.user_id != 0 {
                    self.pen_who(cv, &mut pen, v, "Done by", e.user_id);
                }
                if let Some(u) = to {
                    self.pen_who(cv, &mut pen, v, "Done to", u);
                }
                if let Some(u) = v.author(e) {
                    self.pen_who(cv, &mut pen, v, "Written by", u);
                }
                let whole = v.log.as_ref().map(|l| self.log_whole(g, l, e)).unwrap_or_default();
                self.pen_head(cv, &mut pen, "Reason");
                match e.why() {
                    "" => self.pen_text(cv, &mut pen, "No reason given.", c.muted),
                    s => self.pen_wrap(cv, &mut pen, s, g, Act::Block),
                }
                if !whole.facts.is_empty() || !whole.changes.is_empty() {
                    self.pen_head(cv, &mut pen, "Details");
                }
                for (label, s) in &whole.facts {
                    self.pen_text(cv, &mut pen, label, c.muted);
                    self.pen_wrap(cv, &mut pen, &self.veil(s), g, Act::Block);
                }
                for (key, old, new) in &whole.changes {
                    self.pen_text(cv, &mut pen, key, c.muted);
                    let s = match (old, new) {
                        (Some(a), Some(b)) => format!("{a}  →  {b}"),
                        (Some(a), None) => format!("{a}  →  nothing"),
                        (None, Some(b)) => b.clone(),
                        _ => continue,
                    };
                    self.pen_wrap(cv, &mut pen, &self.veil(&s), g, Act::Block);
                }
                match whole.place {
                    Some((ch, Some(m))) => acts.push(("Go to message".into(), c.text, Some(Act::Goto(ch, m)))),
                    Some((ch, None)) => acts.push(("Go to channel".into(), c.text, Some(Act::Open(ch)))),
                    None => {}
                }
                if e.user_id != 0 {
                    let s = format!("Only what {} does", self.mod_name(v, e.user_id));
                    acts.push((s, c.text, Some(act(Do::Only(e.user_id)))));
                }
                acts.push(("Copy entry ID".into(), c.text, Some(Act::CopyText(e.id.to_string()))));
            }
            Row::Move(m) => {
                self.pen_who(cv, &mut pen, v, "Who it is about", m.who.id);
                let made = unix_secs(m.who.id);
                let col = if at - made < YOUNG { c.accent } else { c.text };
                self.pen_text(cv, &mut pen, &format!("Account made {}, on {}", ago(made), crate::date(made)), col);
                if matches!(m.what, What::Banned | What::Unbanned) {
                    self.pen_text(cv, &mut pen, "You can't see the log here, so not who did it.", c.muted);
                }
            }
            Row::Day(_) => {}
        }
        if !acts.is_empty() {
            pen.y += self.px(10.0);
            self.pen_boxes(cv, &mut pen, acts);
        }
        pen.y + pad - start
    }

    /// Everything about one person. Gives how high that is, and where their messages begin.
    fn person_card(&mut self, cv: &mut Canvas, view: Rect, v: &ModView, p: &Person) -> (i32, i32) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (g, u, pad) = (v.guild, p.user, self.px(12.0));
        let start = view.y - p.scroll as i32;
        let mut pen = Pen { x: view.x + pad, y: start + pad, w: view.w - 2 * pad, view };
        let now = crate::now();

        // Who it is.
        let who = self.mod_user(v, u);
        let s = self.px(44.0);
        self.avatar(cv, Rect::new(pen.x, pen.y, s, s), &who, g);
        let x = pen.x + s + self.px(12.0);
        let w = pen.x + pen.w - x;
        let col = self.d.guild(g).and_then(|g| g.color_of(u)).map_or(c.bright, |r| t.readable(r));
        self.txt(cv, &self.mod_name(v, u), x, pen.y + self.px(13.0), w, Face::Name, col);
        let handle = if who.username.is_empty() { u.to_string() } else { who.handle() };
        self.txt(cv, &handle, x, pen.y + self.px(32.0), w, Face::Small, c.muted);
        pen.y += s + self.px(8.0);

        let made = unix_secs(u);
        let young = now - made < YOUNG;
        let line = format!("Account made {}, on {}", ago(made), crate::date(made));
        self.pen_text(cv, &mut pen, &line, if young { c.accent } else { c.text });
        let (line, col) = match p.joined {
            Some(Some(t)) => (format!("Joined {}, on {}", ago(t), crate::date(t)), c.text),
            Some(None) => ("Not in this server".into(), c.accent),
            None if p.looking => ("Looking up when they joined".into(), c.muted),
            None => ("When they joined isn't known".into(), c.muted),
        };
        self.pen_text(cv, &mut pen, &line, col);
        let member = self.d.guild(g).and_then(|x| x.members.get(&u)).filter(|_| p.joined != Some(None));
        let quiet = member.map_or(0, |m| m.quiet);
        let mut roles: Vec<(i32, String, u32)> = member.map_or(vec![], |m| {
            let all = self.d.guild(g).into_iter().flat_map(|x| m.roles.iter().filter_map(|r| x.roles.get(r)));
            all.map(|r| (-r.position, r.name.clone(), r.color)).collect()
        });
        roles.sort();
        if quiet > now {
            self.pen_text(cv, &mut pen, &format!("Timed out until {}", self.cfg.display.full_time(quiet)), c.danger);
        }
        if !roles.is_empty() {
            pen.y += self.px(6.0);
            let boxes = roles.into_iter().map(|(_, s, r)| (s, if r == 0 { c.text } else { t.readable(r) }, None));
            self.pen_boxes(cv, &mut pen, boxes.collect());
        }

        // What can be done.
        let keys = self.mod_keyed;
        let mut acts: Vec<(String, Color, Option<Act>)> = Vec::new();
        for (s, a) in self.deed_items(g, u) {
            // Whoever isn't here can only be kept out.
            let ban = matches!(&a, Act::Judge(judge::Do::Open(_, _, Deed::Ban)));
            if p.joined == Some(None) && !ban {
                continue;
            }
            let (key, col) = match &a {
                Act::Judge(judge::Do::Open(_, _, Deed::Quiet)) => (" (T)", c.text),
                Act::Judge(judge::Do::Open(_, _, Deed::Kick)) => (" (K)", c.danger),
                Act::Judge(judge::Do::Open(_, _, Deed::Ban)) => (" (B)", c.danger),
                _ => ("", c.text),
            };
            acts.push((s + if keys { key } else { "" }, col, Some(a)));
        }
        if self.d.may_pick(self.chan) {
            let theirs = |l: &crate::app::Log| l.msgs.iter().filter(|m| m.author.id == u && m.webhook_id == 0).count();
            let n = self.logs.get(&self.chan).map_or(0, theirs);
            if n > 0 {
                let s = format!("Delete {} here{}", count(n, "message"), if keys { " (D)" } else { "" });
                acts.push((s, c.danger, Some(Act::Judge(judge::Do::PickOf(u)))));
            }
        }
        acts.push(("Profile".into(), c.text, Some(Act::FullProfile(u))));
        acts.push(("More".into(), c.text, Some(Act::PersonMenu(u, g))));
        pen.y += self.px(6.0);
        self.pen_boxes(cv, &mut pen, acts);

        // What was done to them.
        self.pen_head(cv, &mut pen, "Past actions");
        if !self.d.can(g, admin::AUDIT) {
            self.pen_text(cv, &mut pen, "You can't see the log of this server.", c.muted);
        } else {
            self.past_view(cv, &mut pen, v, p);
        }

        if !self.cfg.streamer {
            self.pen_head(cv, &mut pen, "Your note");
            match self.d.notes.get(&u).cloned().filter(|s| !s.trim().is_empty()) {
                Some(s) => self.pen_wrap(cv, &mut pen, &s, g, Act::EditNote(u)),
                None => {
                    let r = Rect::new(pen.x, pen.y, self.tw("Add a note", Face::Ui) + self.px(20.0), self.px(30.0));
                    self.pen_button(cv, r, view, "Add a note", Act::EditNote(u));
                    pen.y += r.h;
                }
            }
        }

        let said_at = pen.y - start;
        let title = if p.page == 0 { "Message History".into() } else { format!("Message History ({})", p.total) };
        self.pen_head(cv, &mut pen, &title);
        if p.asking {
            let w = self.tw("Loading", Face::Small);
            let y = pen.y - self.px(12.0);
            self.txt(cv, "Loading", pen.x + pen.w - w, y, w, Face::Small, c.muted);
        }
        if let Some(e) = &p.error {
            self.pen_text(cv, &mut pen, e, c.danger);
            let r = Rect::new(pen.x, pen.y + self.px(4.0), pen.w, self.px(32.0));
            self.pen_button(cv, r, view, "Try again", act(Do::Said(p.next.max(1))));
            pen.y += r.h + self.px(4.0);
        } else if p.said.is_empty() && !p.asking {
            self.pen_text(cv, &mut pen, "Nothing that you can see.", c.muted);
        }
        let pages = crate::view::found::pages(p.total).max(p.next);
        let pager = |a: &mut App, cv: &mut Canvas, pen: &mut Pen| {
            if pages > 1 {
                let r = Rect::new(pen.x, pen.y, pen.w, a.px(36.0));
                a.pager_view(cv, r, view, (p.next.max(1), pages), &|n| act(Do::Said(n)));
                pen.y += r.h;
            }
        };
        pager(self, cv, &mut pen);
        // Someone you blocked is no secret here: this is about them.
        let style = Style { places: true, hides: false, inbox: false };
        let hs = self.cards(&p.said, pen.w, style);
        self.cards_view(cv, &p.said, &hs, Rect::new(pen.x, pen.y, pen.w, 0), view, style);
        pen.y += self.cards_high(&hs);
        pager(self, cv, &mut pen);
        (pen.y + pad - start, said_at)
    }

    fn past_view(&mut self, cv: &mut Canvas, pen: &mut Pen, v: &ModView, p: &Person) {
        let c = self.theme.colors.clone();
        let none = Record::new();
        let r = p.record.as_ref().unwrap_or(&none);
        for e in &r.past {
            let mut what = e.what.to_string();
            what[..1].make_ascii_uppercase();
            let by = r.users.iter().find(|x| x.id == e.by && !self.d.users.contains_key(&e.by));
            let by = by.map_or_else(|| self.mod_name(v, e.by), |x| x.display().into());
            let line = format!("{what} {} by {by}", ago(e.at));
            let why = if e.why.is_empty() { "No reason given" } else { &e.why };
            self.pen_row(cv, pen, (&line, c.muted), (why, if e.why.is_empty() { c.faint } else { c.text }), None);
        }
        let read = p.record.is_some();
        let note = match r.since() {
            _ if p.reading => "Reading the log".into(),
            _ if p.lost => "The log couldn't be read.".into(),
            Some(t) if r.past.is_empty() => format!("Nothing since {}.", crate::date(t)),
            Some(t) => format!("Complete since {}.", crate::date(t)),
            None if r.past.is_empty() => "Nothing in the log. It goes back 45 days.".into(),
            None => "Nothing older. The log goes back 45 days.".into(),
        };
        self.pen_text(cv, pen, &note, if p.lost { c.danger } else { c.muted });
        if !p.reading && (p.lost || read && r.more()) {
            let s = if p.lost { "Try again" } else { "Look further back" };
            let b = Rect::new(pen.x, pen.y + self.px(4.0), pen.w, self.px(32.0));
            self.pen_button(cv, b, pen.view, s, act(Do::Past));
            pen.y += b.h + self.px(4.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_790_000_000;

    fn entry(at: i64, kind: u32, target: Id) -> Entry {
        let v = json!({"id": (first_id(at) + 1).to_string(), "action_type": kind, "target_id": target.to_string()});
        serde_json::from_value(v).unwrap()
    }

    fn log(all: Vec<Entry>) -> Log {
        let mut l = Log::default();
        for e in all {
            l.happened(e);
        }
        l
    }

    fn joins(all: &[(Id, i64)], total: usize) -> Joined {
        let one = |(id, at): &(Id, i64)| (User { id: *id, ..Default::default() }, *at);
        Joined { list: all.iter().map(one).collect(), total, indexing: false }
    }

    /// What is on show, without the days: a kind of entry, or what someone did.
    fn shown(v: &ModView) -> Vec<String> {
        let one = |r: Row| match r {
            Row::Day(_) => None,
            Row::Entry(e) => Some(e.kind.to_string()),
            Row::Move(m) => Some(format!("{} {:?}", m.who.id, m.what)),
        };
        v.rows().into_iter().filter_map(one).collect()
    }

    fn came(u: Id, at: i64) -> News {
        let m = json!({"user": {"id": u.to_string(), "username": "x"}, "joined_at": iso(at)});
        News::Came(9, Box::new(serde_json::from_value(m).unwrap()))
    }

    #[test]
    fn events_are_read() {
        let read = |name: &str, d: &str| News::event(name, d).unwrap();
        let d = r#"{"guild_id": "9", "user": {"id": "5", "username": "robin"}, "joined_at": "2026-01-01T00:00:00Z"}"#;
        assert!(matches!(read("GUILD_MEMBER_ADD", d), Some(News::Came(9, m)) if m.user.username == "robin"));
        // Only the ID comes with these.
        let d = r#"{"guild_id": "9", "user": {"id": "5"}}"#;
        assert!(matches!(read("GUILD_MEMBER_REMOVE", d), Some(News::Went(9, 5))));
        assert!(matches!(read("GUILD_BAN_ADD", d), Some(News::Ban(9, 5, true))));
        assert!(matches!(read("GUILD_BAN_REMOVE", d), Some(News::Ban(9, 5, false))));
        // What is empty is left out.
        let d = r#"{"guild_id": "9", "id": "7", "action_type": 22, "user_id": "1", "target_id": "5"}"#;
        assert!(matches!(read("GUILD_AUDIT_LOG_ENTRY_CREATE", d), Some(News::Logged(9, e)) if e.about() == Some(5)));
        assert!(read("GUILD_BAN_ADD", r#"{"user": {"id": "5"}}"#).is_none());
        assert!(News::event("GUILD_BAN_ADD", "[").is_err());
    }

    #[test]
    fn a_ban_is_said_once() {
        let logged = || News::Logged(9, Box::new(entry(NOW, 22, 5)));
        let (went, ban) = (|| News::Went(9, 5), || News::Ban(9, 5, true));
        for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
            let (mut v, mut w) = (ModView::new(9), ModView::new(9));
            for i in order {
                let n = || [went(), ban(), logged()].into_iter().nth(i).unwrap();
                v.hear(n(), true, NOW);
                // Someone who can't read the log isn't told of it.
                if i != 2 {
                    w.hear(n(), false, NOW);
                }
            }
            assert_eq!(shown(&v), ["22"], "{order:?}");
            assert_eq!(shown(&w), ["5 Banned"], "{order:?}");
        }
        // Leaving much later, and someone else, are news.
        let mut v = ModView::new(9);
        v.hear(logged(), true, NOW);
        v.hear(News::Went(9, 6), true, NOW + 1);
        v.hear(went(), true, NOW + 60);
        assert_eq!(shown(&v), ["5 Went", "6 Went", "22"]);
    }

    #[test]
    fn what_is_missing_is_not_passed_over() {
        let mut v = ModView::new(9);
        v.take(joins(&[(3, NOW - 10), (2, NOW - 500), (1, NOW - 9000)], 80), false);
        v.log = Some(log(vec![entry(NOW - 5, 20, 7), entry(NOW - 600, 22, 7)]));
        // There is an older join that isn't known, but all of the log.
        assert_eq!(shown(&v), ["20", "3 Came", "2 Came", "22", "1 Came"]);
        v.moves.pop();
        assert_eq!(shown(&v), ["20", "3 Came", "2 Came"]);
        assert_eq!(v.ends(), (None, Some(NOW - 500)));
        // The next page has one of them again, and ends it.
        v.take(joins(&[(2, NOW - 500), (1, NOW - 9000)], 5), true);
        assert_eq!(shown(&v), ["20", "3 Came", "2 Came", "22", "1 Came"]);
        assert_eq!(v.ends(), (None, None));
        // Asked for anew: what came since, and who left, stay.
        v.hear(News::Went(9, 3), true, NOW);
        v.take(joins(&[(4, NOW - 1), (3, NOW - 10)], 6), false);
        assert_eq!(shown(&v), ["3 Went", "4 Came", "20", "3 Came"]);
    }

    #[test]
    fn it_does_not_grow_without_end() {
        let mut v = ModView::new(9);
        for i in 0..MOST as i64 + 5 {
            v.hear(came(100 + i as Id, NOW + i), true, NOW + i);
        }
        assert_eq!(v.moves.len(), MOST);
        assert!(v.cut);
        assert_eq!(shown(&v)[0], format!("{} Came", 100 + MOST + 4));
    }

    #[test]
    fn a_card_follows_what_happens() {
        let mut v = ModView::new(9);
        v.person = Some(Box::new(Person { user: 5, record: Some(Record::new()), ..Default::default() }));
        let joined = |v: &ModView| v.person.as_ref().unwrap().joined;
        v.hear(came(5, NOW), true, NOW);
        v.hear(came(6, NOW), true, NOW);
        assert_eq!(joined(&v), Some(Some(NOW)));
        v.hear(News::Logged(9, Box::new(entry(NOW + 1, 22, 5))), true, NOW + 1);
        // That they left isn't a line of its own, but the card says it.
        assert!(v.hear(News::Went(9, 5), true, NOW + 1));
        assert_eq!(joined(&v), Some(None));
        assert_eq!(v.person.as_ref().unwrap().record.as_ref().unwrap().past[0].what, "banned");
    }

    fn by(who: Id, mut e: Entry) -> Entry {
        e.user_id = who;
        e
    }

    #[test]
    fn who_joined_is_looked_up_without_forgetting_the_rest() {
        let mut v = ModView::new(9);
        v.take(joins(&[(3, NOW - 10), (2, NOW - 500)], 900), false);
        v.take(joins(&[(1, NOW - 9000)], 900), true);
        // The same once more isn't news.
        assert!(!v.fresh(joins(&[(3, NOW - 10), (2, NOW - 500)], 900)));
        assert!(v.fresh(joins(&[(4, NOW), (3, NOW - 10)], 901)));
        assert_eq!(shown(&v), ["4 Came", "3 Came", "2 Came", "1 Came"]);
        assert_eq!(v.read, 4);
        // Whoever left isn't found any more, so the next page begins one earlier.
        v.hear(News::Went(9, 2), true, NOW + 1);
        assert_eq!(v.read, 3);
        // More came than fit on a page. What is between isn't known, so that is where it ends.
        assert!(v.fresh(joins(&[(8, NOW + 90), (7, NOW + 80)], 960)));
        assert_eq!((shown(&v), v.read), (vec!["8 Came".into(), "7 Came".into()], 2));
    }

    #[test]
    fn a_filter_goes_by_who_did_it() {
        let mut v = ModView::new(9);
        v.log = Some(log(vec![by(1, entry(NOW, 22, 5)), by(2, entry(NOW - 1, 20, 1)), by(1, entry(NOW - 2, 20, 6))]));
        v.take(joins(&[(3, NOW - 3), (2, NOW - 4)], 900), false);
        v.hear(News::Ban(9, 7, true), false, NOW + 1);
        assert_eq!(shown(&v), ["7 Banned", "22", "20", "20", "3 Came", "2 Came"]);
        v.hidden = vec![1];
        assert_eq!(shown(&v), ["7 Banned", "20", "3 Came", "2 Came"]);
        assert!(matches!(v.rows()[0], Row::Day(_)));
        // One person alone is shown even if they are left out otherwise.
        v.only = Some(1);
        assert_eq!(shown(&v), ["22", "20"]);
        v.only = Some(2);
        assert_eq!(shown(&v), ["20", "2 Came"]);
        // Older joins of others don't hold it up, and what others do isn't kept.
        assert_eq!(v.ends(), (None, None));
        v.hear(News::Logged(9, Box::new(by(1, entry(NOW + 5, 22, 8)))), true, NOW + 5);
        v.hear(News::Logged(9, Box::new(by(2, entry(NOW + 6, 22, 8)))), true, NOW + 6);
        assert_eq!(v.log.as_ref().unwrap().entries().len(), 4);
        assert_eq!(shown(&v)[0], "22");
    }

    #[test]
    fn someone_who_joins_is_said_once_however_it_is_heard() {
        let mut v = ModView::new(9);
        let greeted = |u: Id, at: i64| News::Greeted(9, User { id: u, username: "x".into(), ..Default::default() }, at);
        assert!(v.hear(greeted(3, NOW), true, NOW));
        assert!(!v.hear(greeted(3, NOW + 1), true, NOW + 1));
        v.hear(came(3, NOW - 1), true, NOW + 1);
        v.take(joins(&[(3, NOW - 2)], 1), false);
        assert!(!v.fresh(joins(&[(3, NOW - 2)], 1)));
        assert_eq!(shown(&v), ["3 Came"]);
        // Whoever comes back later did join twice.
        assert!(v.hear(greeted(3, NOW + 60), true, NOW + 60));
        assert_eq!(shown(&v), ["3 Came", "3 Came"]);
    }

    #[test]
    fn it_says_why_nobody_seems_to_join() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, Config::load(), 1.0);
        a.d.me.id = 1;
        a.d.guilds.push(Guild { id: 9, owner: 1, count: Some((3, CROWD + 1)), ..Default::default() });
        let mut v = ModView { stale: false, ..ModView::new(9) };
        let said = |a: &App, v: &ModView| a.mod_note(v).unwrap_or_default();
        v.busy = true;
        assert_eq!(said(&a, &v), "");
        v.busy = false;
        assert!(v.heed(&Err("no".into())));
        assert!(!v.heed(&Err("no".into())));
        assert_eq!(said(&a, &v), "Can't look up who joined: no");
        assert!(v.heed(&Ok(Joined { list: vec![], total: 0, indexing: true })));
        assert_eq!(said(&a, &v), "Fluxer is still going through the members.");
        assert!(v.heed(&Ok(joins(&[], 0))));
        assert_eq!(said(&a, &v), "Fluxer lists nobody who joined.");
        let now = crate::now();
        v.heed(&Ok(joins(&[(3, now - 5 * 86400)], 1)));
        assert_eq!(said(&a, &v), format!("Last join Fluxer lists: {}", crate::date(now - 5 * 86400)));
        // Nothing is wrong once someone comes, in a small server, or with a filter.
        v.hear(came(4, now), true, now);
        assert_eq!(said(&a, &v), "");
        v.moves.clear();
        v.only = Some(4);
        assert_eq!(said(&a, &v), "");
        v.only = None;
        a.d.guilds[0].count = Some((3, CROWD));
        assert_eq!(said(&a, &v), "");
        // Without the permission nobody can tell.
        (a.d.guilds[0].count, a.d.guilds[0].owner) = (Some((3, CROWD + 1)), 2);
        assert_eq!(said(&a, &v), "Your roles don't let you look up who joins.");
    }

    #[test]
    fn joins_are_looked_up_only_where_and_while_that_is_needed() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, Config::load(), 1.0);
        (a.offline, a.focused, a.screen) = (None, true, Screen::Main);
        a.d.me.id = 1;
        a.d.guilds.push(Guild { id: 9, owner: 1, ..Default::default() });
        a.d.channels.insert(5, Channel { id: 5, guild_id: 9, ..Default::default() });
        (a.chan, a.cfg.mod_view) = (5, true);
        let now = Instant::now();
        assert!(a.mod_wake().is_none());
        a.modview = Some(ModView { asked: Some(now), ..ModView::new(9) });
        // Fluxer tells it in a small one.
        a.d.guilds[0].count = Some((3, CROWD));
        assert!(a.mod_wake().is_none());
        a.d.guilds[0].count = Some((3, CROWD + 1));
        assert_eq!(a.mod_wake(), Some(now + EVERY));
        a.voice.hidden = true;
        assert!(a.mod_wake().is_none());
        a.voice.hidden = false;
        a.mod_tick(now + EVERY / 2);
        assert_eq!(a.mod_wake(), Some(now + EVERY));
        // One at a time, and less often while it fails.
        a.mod_tick(now + EVERY);
        assert!(a.mod_wake().is_none());
        a.mod_got(Got::Joins { guild: 9, joins: Err("no".into()) });
        assert_eq!(a.mod_wake(), Some(now + EVERY * 3));
        a.mod_got(Got::Joins { guild: 9, joins: Ok(joins(&[(3, NOW)], 1)) });
        assert_eq!(a.mod_wake(), Some(now + EVERY * 2));
        a.modview.as_mut().unwrap().only = Some(3);
        assert!(a.mod_wake().is_none());
        a.modview = None;
        assert!(a.mod_wake().is_none());
    }
}
