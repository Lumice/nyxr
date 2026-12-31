//! Moderating: timing people out, kicking and banning them, deleting many messages at
//! once, looking through the members, and keeping a channel calm.

use crate::admin::{self, req, sure, Admin, Line, Listing, Page, Req, Rows};
use crate::app::*;
use crate::canvas::{Canvas, Rect};
use crate::log::Record;
use crate::model::*;
use crate::net::{Ev, Http};
use crate::view::{Face, EDGE};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// How long someone can be timed out for.
const QUIET: [i64; 6] = [5 * MINUTE, 10 * MINUTE, HOUR, DAY, 7 * DAY, 28 * DAY];
/// How long a ban can last. 0 is for ever.
const BANS: [i64; 5] = [0, DAY, 7 * DAY, 30 * DAY, 365 * DAY];
/// From how far back messages are deleted with a ban.
pub const WIPE: [i64; 7] = [0, HOUR, 6 * HOUR, 12 * HOUR, DAY, 3 * DAY, 7 * DAY];
const SLOW: [i64; 9] = [0, 5, 10, 30, MINUTE, 5 * MINUTE, 15 * MINUTE, HOUR, 6 * HOUR];
/// Offered until there are reasons of one's own.
const REASONS: [&str; 3] = ["Spam", "Harassment", "Advertising"];
/// Fluxer takes no longer reasons, and deletes no more messages at once.
const LONGEST: usize = 512;
const MANY: usize = 100;
const PAGE: usize = 50;
/// How long a notice stays that something can be taken back from.
const REGRET: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Deed {
    Quiet,
    Kick,
    Ban,
}
const DEEDS: [(Deed, &str, u8); 3] =
    [(Deed::Quiet, "Time out", admin::TIMEOUT), (Deed::Kick, "Kick", admin::KICK), (Deed::Ban, "Ban", admin::BAN)];

#[derive(Clone, Debug)]
pub enum Do {
    /// Opens the window about these people of a server.
    Open(Id, Vec<Id>, Deed),
    /// Its choices.
    Deed(Deed),
    For(i64),
    Wipe(i64),
    Why(String),
    Go,
    /// Takes back what was done last.
    Undo,
    /// Selects a message or lets go of it. The first one starts it.
    Pick(Id),
    /// Selects all messages here of whoever wrote the selected ones.
    PickAll,
    /// Selects everything someone wrote here, and asks whether to delete it.
    PickOf(Id),
    Unpick,
    AskErase,
    Erase,
    /// Asks how long people wait between messages in a channel.
    Slow(Id),
    /// Stops everyone from writing in a channel, or lets them write again.
    Shut(Id),
    Reopen(Id),
    /// Marks a member in the list.
    Mark(Id),
    MarkAll,
    Unmark,
    /// Only shows accounts that are new to Fluxer.
    Young,
    Oldest,
    Roles,
    Role(Id),
    MorePeople,
    /// Asks which entries of the log are shown.
    Kinds(Id, Id),
}

/// The window about one person or more.
pub struct Case {
    pub guild: Id,
    pub who: Vec<Id>,
    deed: Deed,
    /// What can be done to them.
    can: Vec<Deed>,
    quiet: i64,
    ban: i64,
    wipe: i64,
    pub why: String,
    /// When they joined, and None in it if they are not in the server.
    joined: Option<Option<i64>>,
    /// What was done to them before.
    past: Option<Record>,
}

/// The messages that are selected.
pub struct Picks {
    pub ids: BTreeSet<Id>,
    last: Id,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Filters {
    young: bool,
    oldest: bool,
    pub(crate) role: Id,
}

#[derive(Default)]
pub struct People {
    asked: (String, Filters),
    list: Vec<Found>,
    total: usize,
    indexing: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Page1 {
    members: Vec<Found>,
    total_result_count: usize,
    indexing: bool,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct Found {
    #[serde(deserialize_with = "id")]
    user_id: Id,
    #[serde(deserialize_with = "nul")]
    username: String,
    #[serde(deserialize_with = "nul")]
    global_name: String,
    #[serde(deserialize_with = "nul")]
    nickname: String,
    #[serde(deserialize_with = "ids")]
    role_ids: Vec<Id>,
    #[serde(deserialize_with = "nul")]
    joined_at: i64,
    is_bot: bool,
}

/// Which members to ask for: those a text fits, or else the ones who joined last. Fluxer
/// refuses a text that is empty.
pub(crate) fn wanted(text: &str, skip: usize) -> Value {
    if text.is_empty() {
        json!({"limit": PAGE, "offset": skip, "sort_by": "joinedAt", "sort_order": "desc"})
    } else {
        json!({"query": text, "limit": PAGE, "offset": skip})
    }
}

/// Asks who joined a server last, newest first, after the first `skip` of them. Also
/// gives how many members there are, and whether Fluxer is still counting them.
pub fn joined(h: &Http, guild: Id, skip: usize) -> Result<Joined, String> {
    let b = h.call("POST", &format!("/guilds/{guild}/members-search"), Some(wanted("", skip)))?;
    let p = serde_json::from_slice::<Page1>(&b).map_err(|e| e.to_string())?;
    let one = |m: Found| {
        let global_name = if m.nickname.is_empty() { m.global_name } else { m.nickname };
        (User { id: m.user_id, username: m.username, global_name, bot: m.is_bot, ..Default::default() }, m.joined_at)
    };
    Ok(Joined { list: p.members.into_iter().map(one).collect(), total: p.total_result_count, indexing: p.indexing })
}

pub struct Joined {
    pub list: Vec<(User, i64)>,
    pub total: usize,
    pub indexing: bool,
}

/// What everyone may and may not do in a channel, as bits.
type Everyone = (u64, u64);
/// Writing, in the channel and in its threads.
const WRITE: u64 = 1 << admin::SEND | 1 << admin::IN_THREADS;

fn shut(now: Everyone) -> Everyone {
    (now.0 & !WRITE, now.1 | WRITE)
}

/// What to go back to: what was set for writing before, if that is known. All else stays
/// as it is now, since someone may have changed it while the channel was closed.
fn reopened(now: Everyone, before: Option<Everyone>) -> Everyone {
    let (allow, deny) = before.unwrap_or((now.0, 0));
    (now.0 & !WRITE | allow & WRITE, now.1 & !WRITE | deny & WRITE)
}

/// A length of time in words.
pub(crate) fn long(secs: i64) -> String {
    let (n, unit) = match secs {
        s if s < MINUTE => (s, "second"),
        s if s < HOUR => (s / MINUTE, "minute"),
        s if s < DAY => (s / HOUR, "hour"),
        s if s < 7 * DAY || s % (7 * DAY) != 0 && s < 30 * DAY => (s / DAY, "day"),
        s if s < 30 * DAY => (s / (7 * DAY), "week"),
        s if s < 365 * DAY => (s / (30 * DAY), "month"),
        s => (s / (365 * DAY), "year"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// How far a moment is from now, before or after it.
pub(crate) fn away(t: i64) -> String {
    let left = t.saturating_sub(crate::now());
    match left {
        10.. => format!("in {}", long(left)),
        // A clock that is a little off doesn't put a new message into the future.
        -59..=9 => "just now".into(),
        _ => format!("{} ago", long(left.saturating_neg())),
    }
}

pub(crate) fn ago(t: i64) -> String {
    let past = crate::now() - t;
    if past < MINUTE {
        "just now".into()
    } else {
        format!("{} ago", long(past))
    }
}

pub(crate) fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// All messages between two of them, in the order they are shown.
fn between(all: &[Id], a: Id, b: Id) -> Vec<Id> {
    let at = |id| all.iter().position(|i| *i == id);
    match (at(a), at(b)) {
        (Some(a), Some(b)) => all[a.min(b)..=a.max(b)].to_vec(),
        _ => vec![b],
    }
}

/// The last few reasons, with the newest first.
fn remember(all: &mut Vec<String>, new: &str) {
    if new.is_empty() {
        return;
    }
    all.retain(|r| !r.eq_ignore_ascii_case(new));
    all.insert(0, new.into());
    all.truncate(4);
}

fn act(d: Do) -> Act {
    Act::Judge(d)
}

/// What everyone may and may not do in a channel, apart from the rest of the server.
fn everyone(c: &Channel) -> Everyone {
    c.permission_overwrites.iter().find(|o| o.id == c.guild_id).map_or((0, 0), |o| (o.allow, o.deny))
}

impl Data {
    /// What this account may do to someone.
    pub fn deeds(&self, g: Id, u: Id) -> Vec<Deed> {
        let Some(guild) = self.guild(g).filter(|_| self.outranks(g, u)) else { return vec![] };
        let roles = guild.members.get(&u).map(|m| m.roles.as_slice()).unwrap_or_default();
        // Fluxer doesn't let anyone time out an administrator.
        let boss = roles.iter().filter_map(|r| guild.roles.get(r)).any(|r| r.permissions & (1 << admin::ADMIN) != 0);
        let ok = |d: &&(Deed, &str, u8)| self.can(g, d.2) && !(boss && d.0 == Deed::Quiet);
        DEEDS.iter().filter(ok).map(|d| d.0).collect()
    }

    pub fn judges(&self, g: Id) -> bool {
        DEEDS.iter().any(|d| self.can(g, d.2))
    }

    /// Whether messages can be selected in a channel, to delete them.
    pub(crate) fn may_pick(&self, chan: Id) -> bool {
        self.guild_of(chan) != 0 && self.can_in(chan, admin::MESSAGES)
    }

    fn guild_of(&self, chan: Id) -> Id {
        self.channels.get(&chan).map_or(0, |c| c.guild_id)
    }
}

impl App {
    /// What can be done to someone, for the menu about them.
    pub fn deed_items(&self, g: Id, u: Id) -> Vec<(String, Act)> {
        let can = self.d.deeds(g, u);
        let mut v = Vec::new();
        let quiet = self.d.guild(g).and_then(|x| x.members.get(&u)).map_or(0, |m| m.quiet);
        if can.contains(&Deed::Quiet) && quiet > crate::now() {
            let r = req("PATCH", format!("/guilds/{g}/members/{u}"), json!({"communication_disabled_until": null}), "");
            v.push(("End timeout".into(), Act::Do(Box::new(Req { done: "The timeout is over.", ..r }))));
        }
        v.extend(DEEDS.iter().filter(|d| can.contains(&d.0)).map(|d| (d.1.into(), act(Do::Open(g, vec![u], d.0)))));
        v
    }

    /// What a moderator can do from a message of someone else.
    pub fn judge_message_items(&self, m: &Message) -> Vec<(String, Act)> {
        let g = self.guild_of(m.channel_id);
        let mut v = Vec::new();
        if self.d.may_pick(m.channel_id) {
            v.push(("Select messages".into(), act(Do::Pick(m.id))));
        }
        if m.webhook_id == 0 {
            if let Some(d) = self.d.deeds(g, m.author.id).first() {
                let words = match d {
                    Deed::Quiet => "Time out, kick or ban",
                    Deed::Kick => "Kick or ban",
                    Deed::Ban => "Ban",
                };
                v.push((words.into(), act(Do::Open(g, vec![m.author.id], *d))));
            }
        }
        v
    }

    /// Slow mode and closing a channel.
    pub fn calm_items(&self, c: &Channel) -> Vec<(String, Act)> {
        let mut v = Vec::new();
        if matches!(c.kind, 0 | 2 | 13 | 15 | 16) {
            v.push(("Slow mode".into(), act(Do::Slow(c.id))));
        }
        if matches!(c.kind, 0 | 5 | 15 | 16) && self.d.can_in(c.id, admin::ROLES) {
            v.push(if everyone(c).1 & 1 << admin::SEND != 0 {
                ("Unlock channel".into(), act(Do::Reopen(c.id)))
            } else {
                let q = format!("Lock {}{}, so members can only read", c.mark(), c.name);
                let items = vec![(q, act(Do::Shut(c.id))), ("Cancel".into(), Act::Close)];
                ("Lock channel".into(), Act::More(items))
            });
        }
        v
    }

    /// Closes a channel for writing, or undoes that.
    fn shut(&mut self, id: Id, on: bool) {
        let Some(c) = self.d.channels.get(&id) else { return };
        let (g, now) = (c.guild_id, everyone(c));
        let ((allow, deny), done) = if on {
            // Kept in the settings, since a channel can stay closed for days.
            self.cfg.closed.insert(id, now);
            self.cfg.save();
            (shut(now), "Only roles that are allowed to can write now.")
        } else {
            (reopened(now, self.cfg.closed.get(&id).copied()), "Everyone can write again.")
        };
        let b = json!({"type": 0, "allow": allow.to_string(), "deny": deny.to_string()});
        let r = req("PUT", format!("/channels/{id}/permissions/{g}"), b, done).overwrite(c, g);
        self.request(r);
    }

    /// Forgets how a channel was before it was closed, once it is open or gone. Whoever
    /// closes it next may have found it otherwise.
    pub fn unshut(&mut self, id: Id) {
        let open = !self.d.channels.get(&id).is_some_and(|c| everyone(c).1 & WRITE == WRITE);
        if open && self.cfg.closed.remove(&id).is_some() {
            self.cfg.save();
        }
    }

    pub fn judge(&mut self, d: Do) {
        match d {
            Do::Open(g, who, deed) => return self.open_case(g, who, deed),
            Do::Go => return self.sentence(),
            Do::Undo => return self.undo_deed(),
            Do::Pick(id) => self.pick_message(id),
            Do::Unpick => self.picks = None,
            Do::Shut(id) => return self.shut(id, true),
            Do::Reopen(id) => return self.shut(id, false),
            Do::PickOf(u) => {
                if !self.d.may_pick(self.chan) {
                    return self.say("You can't delete messages in this channel.");
                }
                let theirs = |m: &&Message| m.author.id == u && m.webhook_id == 0;
                let ids: BTreeSet<Id> = self.log().msgs.iter().filter(theirs).map(|m| m.id).collect();
                if ids.is_empty() {
                    return self.say("Nothing they wrote is loaded in this channel.");
                }
                self.sel = None;
                self.picks = Some(Picks { ids, last: 0 });
                return self.judge(Do::AskErase);
            }
            Do::PickAll => {
                let chan = self.chan;
                let (Some(p), Some(log)) = (&mut self.picks, self.logs.get(&chan)) else { return };
                let who: Vec<Id> = log.msgs.iter().filter(|m| p.ids.contains(&m.id)).map(|m| m.author.id).collect();
                p.ids.extend(log.msgs.iter().filter(|m| who.contains(&m.author.id)).map(|m| m.id));
            }
            Do::AskErase => {
                let Some(n) = self.picks.as_ref().map(|p| p.ids.len()).filter(|n| *n > 0) else { return };
                let items =
                    vec![(format!("Delete {}", count(n, "message")), act(Do::Erase)), ("Keep them".into(), Act::Close)];
                self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Do::Erase => {
                self.popup = None;
                return self.erase();
            }
            Do::Slow(id) => {
                let now = self.d.channels.get(&id).map_or(0, |c| i64::from(c.rate_limit_per_user));
                let items = SLOW.iter().map(|s| {
                    let name = if *s == 0 { "Off".into() } else { long(*s) };
                    let r = req("PATCH", format!("/channels/{id}"), json!({"rate_limit_per_user": s}), "");
                    let done = if *s == 0 { "Slow mode is off." } else { "Slow mode is on." };
                    let mark = if *s == now { "  (now)" } else { "" };
                    (format!("{name}{mark}"), Act::Do(Box::new(Req { done, ..r })))
                });
                let (x, y) = self.mouse;
                let items = items.collect();
                self.over(Popup::Menu { x, y, items });
            }
            Do::Kinds(g, by) => {
                let items = crate::log::kinds(g, by);
                let (x, y) = self.mouse;
                self.over(Popup::Menu { x, y, items });
            }
            Do::Mark(_)
            | Do::MarkAll
            | Do::Unmark
            | Do::Young
            | Do::Oldest
            | Do::Roles
            | Do::Role(_)
            | Do::MorePeople => return self.people_act(d),
            Do::Deed(_) | Do::For(_) | Do::Wipe(_) | Do::Why(_) => {
                let Some(Popup::Case(c)) = &mut self.popup else { return };
                match d {
                    Do::Deed(d) => c.deed = d,
                    Do::For(s) if c.deed == Deed::Ban => c.ban = s,
                    Do::For(s) => c.quiet = s,
                    Do::Wipe(s) => c.wipe = s,
                    // A second click takes it away again.
                    Do::Why(s) => c.why = if c.why == s { String::new() } else { s },
                    _ => {}
                }
            }
        }
        self.all();
    }

    // ---- the window ----

    fn open_case(&mut self, guild: Id, who: Vec<Id>, deed: Deed) {
        // A changed selection must never silently turn a timeout into a kick or a ban.
        let can: Vec<Deed> =
            DEEDS.iter().map(|d| d.0).filter(|d| who.iter().all(|u| self.d.deeds(guild, *u).contains(d))).collect();
        if who.is_empty() || !can.contains(&deed) {
            return self.say("You can't do that to everyone selected. Check their roles.");
        }
        for u in &who {
            self.ask_member(guild, *u);
        }
        if let [u] = who[..] {
            let log = self.d.can(guild, admin::AUDIT);
            self.net.side(move |h| {
                let member = match h.ask::<Member>(&format!("/guilds/{guild}/members/{u}")) {
                    Ok(m) => iso_secs(&m.joined_at).map(Some),
                    Err((code, _)) => (code == "UNKNOWN_MEMBER").then_some(None),
                };
                let past = if log { Record::new().read(h, guild, u) } else { None };
                Some(Ev::Case { guild, user: u, joined: member, past })
            });
        }
        let c =
            Case { guild, who, deed, can, quiet: HOUR, ban: 0, wipe: 0, why: String::new(), joined: None, past: None };
        self.over(Popup::Case(Box::new(c)));
        self.all();
    }

    pub fn case_came(&mut self, guild: Id, user: Id, joined: Option<Option<i64>>, past: Option<Record>) {
        let Some(Popup::Case(c)) = &mut self.popup else { return };
        if c.guild != guild || c.who != [user] {
            return;
        }
        (c.joined, c.past) = (joined, past);
        // Whoever isn't here can only be kept out.
        if joined == Some(None) {
            if c.deed != Deed::Ban {
                self.popup = self.under.take().map(|p| *p);
                return self.say("They are no longer in this server.");
            }
            c.can = vec![Deed::Ban];
        }
        self.all();
    }

    pub fn case_key(&mut self, e: &KeyIn) {
        let Some(Popup::Case(c)) = &mut self.popup else { return };
        match e.k {
            // Enter alone is pressed too easily.
            K::Enter if e.ctrl => return self.sentence(),
            K::Enter => return,
            K::Tab => {
                let n = c.can.len();
                let i = c.can.iter().position(|d| *d == c.deed).unwrap_or(0);
                c.deed = c.can[(i + if e.shift { n - 1 } else { 1 }) % n];
            }
            _ => {
                self.line.edit(&mut c.why, e);
                c.why = c.why.chars().take(LONGEST).collect();
            }
        }
        self.all();
    }

    pub fn case_paste(&mut self, s: &str) {
        if let Some(Popup::Case(c)) = &mut self.popup {
            self.line.put(&mut c.why, s);
            c.why = c.why.chars().take(LONGEST).collect();
        }
    }

    /// The people a window is about, in few words.
    fn case_name(&self, c: &Case) -> String {
        match c.who[..] {
            [u] if !self.d.users.contains_key(&u) => format!("User {u}"),
            [u] => self.d.user_name(u, c.guild),
            _ => count(c.who.len(), "person").replace("persons", "people"),
        }
    }

    /// Does what the window says.
    fn sentence(&mut self) {
        let Some(Popup::Case(c)) = &self.popup else { return };
        if c.who.iter().any(|u| !self.d.deeds(c.guild, *u).contains(&c.deed)) {
            return self.say("Permissions changed. Close this window and check the selection.");
        }
        let Some(Popup::Case(c)) = self.popup.take() else { return };
        self.popup = self.under.take().map(|p| *p);
        let (g, why) = (c.guild, c.why.trim().to_string());
        remember(&mut self.cfg.reasons, &why);
        self.cfg.save();
        let name = self.case_name(&c);
        let text = match c.deed {
            Deed::Quiet => format!("Timed out {name} for {}", long(c.quiet)),
            Deed::Kick => format!("Kicked {name}"),
            Deed::Ban if c.ban == 0 => format!("Banned {name}"),
            Deed::Ban => format!("Banned {name} for {}", long(c.ban)),
        };
        let now = crate::now();
        let jobs = c.who.iter().map(|u| {
            let (member, ban) = (format!("/guilds/{g}/members/{u}"), format!("/guilds/{g}/bans/{u}"));
            let quiet =
                |t: Option<i64>| req("PATCH", member.clone(), json!({"communication_disabled_until": t.map(iso)}), "");
            let (r, back) = match c.deed {
                Deed::Quiet => {
                    let was = self.d.guild(g).and_then(|x| x.members.get(u)).map(|m| m.quiet).filter(|t| *t > now);
                    (quiet(Some(now + c.quiet)), Some(quiet(was)))
                }
                Deed::Kick => (req("DELETE", member, Value::Null, ""), None),
                Deed::Ban => {
                    let mut b = json!({"delete_message_seconds": c.wipe, "ban_duration_seconds": c.ban});
                    if !why.is_empty() {
                        b["reason"] = json!(why);
                    }
                    (req("PUT", ban.clone(), b, ""), Some(req("DELETE", ban, Value::Null, "")))
                }
            };
            (Req { why: why.clone(), ..r }, back)
        });
        let jobs: Vec<_> = jobs.collect();
        self.do_all(text, jobs);
        if let Some(Popup::Admin(a)) = &mut self.popup {
            a.marked.clear();
        }
        self.all();
    }

    /// Sends one request after the other, and says how it went.
    fn do_all(&mut self, text: String, jobs: Vec<(Req, Option<Req>)>) {
        self.net.side(move |h| {
            let (all, mut undo, mut bad, mut first) = (jobs.len(), Vec::new(), 0, String::new());
            for (r, back) in jobs {
                match h.because(r.method, &r.path, (!r.body.is_null()).then_some(r.body), &r.why) {
                    Ok(_) => undo.extend(back),
                    Err(e) => {
                        bad += 1;
                        if first.is_empty() {
                            first = e;
                        }
                    }
                }
            }
            let text = match bad {
                0 => format!("{text}."),
                _ if bad == all => first,
                _ => format!("That worked for {} of {all}. {first}", all - bad),
            };
            Some(Ev::Judged { text, undo })
        });
    }

    pub fn judged(&mut self, text: String, undo: Vec<Req>) {
        self.done(self.admin_page().filter(|(_, p)| matches!(p, Page::Members | Page::Bans)), Ok(""));
        self.mod_judged();
        self.say(text);
        if !undo.is_empty() {
            self.undo = undo;
            self.toast_for = REGRET;
            if let Some(t) = &mut self.toast {
                t.1 = Instant::now() + REGRET;
            }
        }
    }

    fn undo_deed(&mut self) {
        let undo = std::mem::take(&mut self.undo);
        let Some(r) = undo.first() else { return };
        let ban = r.method == "DELETE";
        self.toast = None;
        let text =
            if ban { "The ban is lifted. They need an invite to come back" } else { "The timeout is taken back" };
        self.do_all(text.into(), undo.into_iter().map(|r| (r, None)).collect());
        self.all();
    }

    pub fn case_view(&mut self, cv: &mut Canvas, c: &Case) {
        let t = self.theme.clone();
        let col = &t.colors;
        let p = self.px(EDGE);
        let w = self.px(500.0).min(self.size.0 - self.px(16.0));
        let (gap, label, chip) = (self.px(12.0), self.px(24.0), self.px(30.0));
        let inner = w - 2 * p;
        let one = if let [u] = c.who[..] { Some(u) } else { None };

        // Everything that can be chosen, with its heading.
        let times = |all: &[i64], now: i64, zero: &str, to: fn(i64) -> Do| {
            let name = |s: i64| {
                if s == 0 {
                    zero.to_string()
                } else {
                    long(s).replace("minute", "min").replace("mins", "min")
                }
            };
            all.iter().map(|s| (name(*s), act(to(*s)), *s == now)).collect::<Vec<_>>()
        };
        let groups_of = |d: Deed| match d {
            Deed::Quiet => vec![("How long", times(&QUIET, c.quiet, "", Do::For))],
            Deed::Kick => vec![],
            Deed::Ban => vec![
                ("How long", times(&BANS, c.ban, "Forever", Do::For)),
                ("Delete what they wrote in the last", times(&WIPE, c.wipe, "Nothing", Do::Wipe)),
            ],
        };
        let groups = groups_of(c.deed);
        let own = &self.cfg.reasons;
        let more = REASONS.iter().map(|s| s.to_string()).filter(|s| !own.iter().any(|o| o.eq_ignore_ascii_case(s)));
        let reasons: Vec<String> = own.iter().cloned().chain(more).take(4).collect();
        let reasons: Vec<_> = reasons.into_iter().map(|s| (s.clone(), act(Do::Why(s.clone())), c.why == s)).collect();

        let mut h = 2 * p + self.px(48.0) + gap + self.px(34.0) + gap;
        // The top stays where it is when something else is to be done.
        let (mut own, mut most) = (0, 0);
        for d in &c.can {
            let v = groups_of(*d);
            let high = v.iter().map(|(_, v)| label + self.choices(None, 0, 0, inner, v) + gap).sum::<i32>();
            most = most.max(high);
            own = if *d == c.deed { high } else { own };
        }
        h += own;
        h += label
            + self.px(38.0)
            + self.px(8.0)
            + self.choices(None, 0, 0, inner, &reasons)
            + gap
            + self.px(6.0)
            + self.px(34.0);
        let r = Rect::new((self.size.0 - w) / 2, ((self.size.1 - h - most + own) / 2).max(0), w, h);
        self.panel(cv, r);
        let x = r.x + p;
        let mut y = r.y + p;

        // Who it is about.
        let face = self.px(44.0);
        let mut tx = x;
        for u in c.who.iter().take(if one.is_some() { 1 } else { 4 }) {
            let user = self.d.users.get(u).cloned().unwrap_or(User { id: *u, ..Default::default() });
            self.avatar(cv, Rect::new(tx, y, face, face), &user, c.guild);
            tx += if one.is_some() { face + self.px(12.0) } else { face * 2 / 3 };
        }
        if one.is_none() {
            tx += face / 3 + self.px(12.0);
        }
        let tw = r.right() - p - tx;
        self.txt(cv, &self.case_name(c), tx, y + self.px(9.0), tw, Face::Name, col.bright);
        // It need not be the server that is open.
        let mut line = self.d.guild(c.guild).map_or_else(String::new, |g| format!("In {}. ", g.name));
        let mut before = String::new();
        match one {
            Some(u) => {
                line += &format!("Account made {}", ago(unix_secs(u)));
                match c.joined {
                    Some(Some(t)) => line += &format!(", joined {}", ago(t)),
                    Some(None) => line += ", not in this server",
                    None => {}
                }
                if let Some(r) = &c.past {
                    let v = &r.past;
                    before = match v.first() {
                        None if r.more() => "Nothing in the newest part of the log about them.".into(),
                        None => "Nothing in the log about them.".into(),
                        Some(e) => {
                            let what = match v.len() {
                                1 => String::new(),
                                n if r.more() => format!("At least {n} times before, last "),
                                n => format!("{n} times before, last "),
                            };
                            format!(
                                "{what}{} {}{}",
                                e.what,
                                ago(e.at),
                                if e.why.is_empty() { String::new() } else { format!(": {}", e.why) }
                            )
                        }
                    };
                }
            }
            None => {
                let names: Vec<String> = c.who.iter().take(6).map(|u| self.d.user_name(*u, c.guild)).collect();
                line += &names.join(", ");
                if c.who.len() > 6 {
                    line += &format!(" and {} more", c.who.len() - 6);
                }
            }
        }
        self.txt(cv, &line, tx, y + self.px(27.0), tw, Face::Small, col.muted);
        let had = c.past.as_ref().is_some_and(|r| !r.past.is_empty());
        self.txt(cv, &before, tx, y + self.px(42.0), tw, Face::Small, if had { col.accent } else { col.muted });
        y += self.px(48.0) + gap;

        // What to do.
        let n = c.can.len() as i32;
        let each = inner / n.max(1);
        for (i, d) in DEEDS.iter().filter(|d| c.can.contains(&d.0)).enumerate() {
            let b = Rect::new(x + i as i32 * each, y, each, self.px(34.0));
            self.tab(cv, b.inset(self.px(1.0)), d.1, act(Do::Deed(d.0)), d.0 == c.deed);
        }
        y += self.px(34.0) + gap;
        for (s, v) in &groups {
            self.txt(cv, s, x, y + label / 2 - self.px(2.0), inner, Face::Small, col.muted);
            y += label;
            y += self.choices(Some(cv), x, y, inner, v) + gap;
        }
        self.txt(cv, "Reason", x, y + label / 2 - self.px(2.0), inner, Face::Small, col.muted);
        y += label;
        self.field(cv, Rect::new(x, y, inner, self.px(38.0)), &c.why, "Shown in the audit log");
        y += self.px(38.0) + self.px(8.0);
        y += self.choices(Some(cv), x, y, inner, &reasons) + gap + self.px(6.0);
        debug_assert!(chip > 0);

        let words = match c.deed {
            Deed::Quiet => format!("Time out for {}", long(c.quiet)),
            Deed::Kick => "Kick".into(),
            Deed::Ban if c.ban == 0 => "Ban".into(),
            Deed::Ban => format!("Ban for {}", long(c.ban)),
        };
        let bw = (self.tw(&words, Face::Ui) + self.px(36.0)).max(self.px(110.0));
        let b = Rect::new(r.right() - p - bw, y, bw, self.px(34.0));
        self.danger_button(cv, b, &words, act(Do::Go));
        let cw = self.px(90.0);
        let cancel = Rect::new(b.x - cw - self.px(8.0), y, cw, b.h);
        self.button(cv, cancel, "Cancel", Act::Close, false);
        if !self.touch.on {
            self.txt(cv, "Ctrl+Enter does it", x, y + b.h / 2, cancel.x - x, Face::Small, col.faint);
        }
    }

    /// Rows of choices, which wrap. Without a canvas it only measures. Gives the height.
    fn choices(&mut self, mut cv: Option<&mut Canvas>, x: i32, y: i32, w: i32, all: &[(String, Act, bool)]) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let (h, gap) = (self.px(30.0), self.px(6.0));
        let (mut cx, mut cy) = (0, 0);
        for (s, a, on) in all {
            let cw = (self.tw(s, Face::Ui) + self.px(22.0)).min(w);
            if cx > 0 && cx + cw > w {
                (cx, cy) = (0, cy + h + gap);
            }
            if let Some(cv) = &mut cv {
                let r = Rect::new(x + cx, y + cy, cw, h);
                let hot = self.hot(&r);
                let (back, text) = match (on, hot) {
                    (true, _) => (c.selected, c.selected_text),
                    (_, true) => (c.hover, c.bright),
                    _ => (c.raised, c.text),
                };
                cv.boxed(
                    r,
                    self.px(t.shape.radius as f32),
                    self.px(1.0),
                    if *on { c.selected } else { c.border },
                    back,
                );
                self.centre(cv, s, r, Face::Ui, text);
                self.on(r, a.clone());
            }
            cx += cw + gap;
        }
        cy + h
    }

    /// A button for what can't simply be taken back.
    pub(crate) fn danger_button(&mut self, cv: &mut Canvas, r: Rect, s: &str, a: Act) {
        let t = self.theme.clone();
        let c = &t.colors;
        let hot = self.hot(&r);
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), if hot { c.bright } else { c.danger }, c.danger);
        self.centre(cv, s, r, Face::Ui, c.on_danger);
        self.on(r, a);
    }

    // ---- many messages ----

    pub fn picking(&self) -> bool {
        self.picks.is_some()
    }

    pub fn picked(&self, id: Id) -> bool {
        self.picks.as_ref().is_some_and(|p| p.ids.contains(&id))
    }

    fn pick_message(&mut self, id: Id) {
        if !self.d.may_pick(self.chan) {
            return;
        }
        // This also comes from a menu.
        self.popup = None;
        self.sel = None;
        let shift = self.shift;
        let all: Vec<Id> = self.log().msgs.iter().map(|m| m.id).collect();
        let p = self.picks.get_or_insert(Picks { ids: BTreeSet::new(), last: 0 });
        if shift && p.last != 0 {
            p.ids.extend(between(&all, p.last, id));
        } else if !p.ids.remove(&id) {
            p.ids.insert(id);
        }
        p.last = id;
    }

    /// Forgets messages that are gone.
    pub fn unpick(&mut self, gone: &[Id]) {
        if let Some(p) = &mut self.picks {
            p.ids.retain(|i| !gone.contains(i));
        }
    }

    /// Says whether a key was for the selected messages.
    pub fn pick_key(&mut self, e: &KeyIn) -> bool {
        if !self.picking() {
            return false;
        }
        match e.k {
            K::Esc => self.picks = None,
            K::Del | K::Back => self.judge(Do::AskErase),
            // Scrolling goes on.
            K::PgUp | K::PgDn => return false,
            _ => return true,
        }
        self.all();
        true
    }

    fn erase(&mut self) {
        let Some(p) = self.picks.take() else { return };
        let chan = self.chan;
        let ids: Vec<Id> = p.ids.into_iter().collect();
        let done = format!("Deleted {}", count(ids.len(), "message"));
        let jobs = ids.chunks(MANY).map(|v| {
            let r = match v {
                [id] => req("DELETE", format!("/channels/{chan}/messages/{id}"), Value::Null, ""),
                _ => {
                    let v: Vec<String> = v.iter().map(|i| i.to_string()).collect();
                    req("POST", format!("/channels/{chan}/messages/bulk-delete"), json!({"message_ids": v}), "")
                }
            };
            (r, None)
        });
        let jobs = jobs.collect();
        self.do_all(done, jobs);
        self.all();
    }

    /// Stands in for the composer while messages are selected.
    pub fn pick_bar(&mut self, cv: &mut Canvas, r: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(t.shape.border as f32), c.accent, c.input);
        let Some(p) = &self.picks else { return };
        let n = p.ids.len();
        let mut who: Vec<Id> = self
            .logs
            .get(&self.chan)
            .map_or(vec![], |l| l.msgs.iter().filter(|m| p.ids.contains(&m.id)).map(|m| m.author.id).collect());
        who.sort_unstable();
        who.dedup();
        let (h, gap) = (r.h - self.px(8.0), self.px(6.0));
        let y = r.y + self.px(4.0);
        let mut x = r.right() - self.px(4.0);
        if n > 0 {
            let s = format!("Delete {n}");
            let w = self.tw(&s, Face::Ui) + self.px(28.0);
            x -= w;
            self.danger_button(cv, Rect::new(x, y, w, h), &s, act(Do::AskErase));
            x -= gap;
        }
        let name = match who[..] {
            [u] => self.d.user_name(u, self.guild_of(self.chan)),
            _ => "these people".into(),
        };
        let mut rest = vec![("Cancel".to_string(), act(Do::Unpick))];
        if n > 0 {
            rest.push((format!("All by {name}"), act(Do::PickAll)));
        }
        let left = r.x + self.px(110.0);
        for (s, a) in rest {
            let w = self.tw(&s, Face::Ui) + self.px(24.0);
            if x - w < left {
                break;
            }
            x -= w;
            self.button(cv, Rect::new(x, y, w, h), &s, a, false);
            x -= gap;
        }
        let s = if n == 0 && self.touch.on {
            "Tap messages to select".into()
        } else if n == 0 {
            "Click the messages to select".into()
        } else {
            format!("{n} selected")
        };
        self.txt(cv, &s, r.x + self.px(12.0), r.y + r.h / 2, x - r.x - self.px(12.0), Face::Ui, c.bright);
    }

    /// Marks a message as selected or not, and makes all of it something to click.
    pub fn pick_view(&mut self, cv: &mut Canvas, id: Id, r: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        let on = self.picked(id);
        if on {
            cv.fill(Rect::new(r.x, r.y, self.px(3.0), r.h), c.accent);
        }
        let s = self.px(18.0);
        let b = Rect::new(r.right() - s - self.px(EDGE), r.y + self.px(8.0), s, s);
        cv.boxed(b, self.px(t.shape.radius as f32).min(self.px(4.0)), self.px(1.0), c.accent, c.bg);
        if on {
            cv.rrect(b.inset(self.px(4.0)), 0, c.accent);
        }
        let seen = r.intersect(&self.area_msgs);
        self.on(seen, act(Do::Pick(id)));
    }

    // ---- members ----

    /// Asks for members, or for those after the ones that are shown.
    pub fn fetch_people(&mut self, guild: Id, more: bool) {
        let Some(Popup::Admin(a)) = &mut self.popup else { return };
        if a.guild != guild || a.page != Page::Members {
            return;
        }
        self.search_at = None;
        let asked = (a.q.trim().to_string(), a.members);
        if asked.0.encode_utf16().count() > 100 {
            a.rows = Some(Err("Shorten the search to 100 characters.".into()));
            return self.all();
        }
        let have = match &a.rows {
            Some(Ok(Rows::People(p))) if more && p.asked == asked => p.list.len(),
            _ => 0,
        };
        let mut b = wanted(&asked.0, have);
        b["sort_by"] = json!("joinedAt");
        b["sort_order"] = json!(if a.members.oldest { "asc" } else { "desc" });
        if a.members.role != 0 {
            b["role_ids"] = json!([a.members.role.to_string()]);
        }
        if a.members.young {
            b["user_created_at_gte"] = json!(crate::now() - 30 * DAY);
        }
        self.net.side(move |h| {
            let r = h.call("POST", &format!("/guilds/{guild}/members-search"), Some(b));
            let r = r.and_then(|b| serde_json::from_slice::<Page1>(&b).map_err(|e| e.to_string()));
            let rows = r.map(|p| {
                Rows::People(People { asked, list: p.members, total: p.total_result_count, indexing: p.indexing })
            });
            Some(Ev::People { guild, have, rows })
        });
    }

    pub(crate) fn member_left(&mut self, guild: Id, user: Id) {
        let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) else { return };
        let known = g.members.remove(&user).is_some();
        let case = matches!(&self.popup, Some(Popup::Case(c)) if c.guild == guild && c.who.contains(&user));
        if case {
            self.popup = self.under.take().map(|p| *p);
            self.say("A selected member left. Check the selection.");
        }
        let page = self.popup.as_mut().filter(|p| p.stays()).or(self.under.as_deref_mut());
        if let Some(Popup::Admin(a)) = page.filter(|p| matches!(p, Popup::Admin(a) if a.guild == guild)) {
            a.marked.retain(|id| *id != user);
            if a.page == Page::Person(user) {
                self.admin(guild, Page::Roles);
            } else if let Some(Ok(Rows::People(p))) = &mut a.rows {
                let old = p.list.len();
                p.list.retain(|m| m.user_id != user);
                p.total = p.total.saturating_sub(old - p.list.len());
            }
            self.all();
        }
        if known {
            self.lay.clear();
            self.all();
        }
    }

    pub fn members_came(&mut self, guild: Id, have: usize, rows: Result<Rows, String>) {
        let top = self.popup.as_mut().filter(|p| p.stays());
        let Some(Popup::Admin(a)) = top.or(self.under.as_deref_mut()) else { return };
        if (a.guild, a.page) != (guild, Page::Members) {
            return;
        }
        let mut unknown = Vec::new();
        match rows {
            Ok(Rows::People(new)) => {
                // An answer to what is no longer asked.
                if new.asked != (a.q.trim().to_string(), a.members) {
                    return;
                }
                unknown.extend(new.list.iter().map(|m| m.user_id));
                match &mut a.rows {
                    Some(Ok(Rows::People(old))) if have > 0 && old.asked == new.asked => {
                        // Someone who joined meanwhile moves the others down.
                        let known: Vec<Id> = old.list.iter().map(|m| m.user_id).collect();
                        old.total = new.total.min(if new.list.is_empty() { known.len() } else { usize::MAX });
                        old.list.extend(new.list.into_iter().filter(|m| !known.contains(&m.user_id)));
                    }
                    rows => *rows = Some(Ok(Rows::People(new))),
                }
            }
            rows => a.rows = Some(rows),
        }
        for u in unknown {
            self.want_member(guild, u);
        }
        self.all();
    }

    fn people_act(&mut self, d: Do) {
        if matches!(d, Do::Role(_)) && self.popup.is_none() {
            self.popup = self.under.take().map(|p| *p);
        }
        let Some(Popup::Admin(a)) = &mut self.popup else { return };
        let guild = a.guild;
        match d {
            Do::Mark(u) => match a.marked.iter().position(|m| *m == u) {
                Some(i) => drop(a.marked.remove(i)),
                None => a.marked.push(u),
            },
            Do::Unmark => a.marked.clear(),
            Do::MarkAll => {
                let Some(Ok(Rows::People(p))) = &a.rows else { return };
                let all: Vec<Id> = p.list.iter().filter(|m| self.d.above(guild, m)).map(|m| m.user_id).collect();
                a.marked = all;
            }
            Do::Roles => {
                let Some(g) = self.d.guild(guild) else { return };
                let mut roles: Vec<_> = g.roles.values().filter(|r| r.id != guild).collect();
                roles.sort_by_key(|r| (std::cmp::Reverse(r.position), r.id));
                let mut items = vec![("All roles".into(), act(Do::Role(0)))];
                items.extend(roles.into_iter().map(|r| (r.name.clone(), act(Do::Role(r.id)))));
                if self.search_at.is_some() {
                    self.fetch_people(guild, false);
                }
                self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Do::Young | Do::Oldest | Do::Role(_) => {
                match d {
                    Do::Young => a.members.young = !a.members.young,
                    Do::Oldest => a.members.oldest = !a.members.oldest,
                    Do::Role(id) => a.members.role = id,
                    _ => unreachable!(),
                }
                (a.rows, a.scroll) = (None, 0.0);
                a.marked.clear();
                self.fetch_people(guild, false);
            }
            _ => self.fetch_people(guild, true),
        }
        self.all();
    }

    /// Something was typed into the search field of a settings page.
    pub fn admin_key(&mut self, e: &KeyIn) {
        let Some(Popup::Admin(a)) = &mut self.popup else { return };
        if !a.page.searches() {
            self.desk_key(e);
            return;
        }
        if self.line.edit(&mut a.q, e) {
            self.admin_typed();
        }
    }

    pub fn admin_typed(&mut self) {
        let Some(Popup::Admin(a)) = &mut self.popup else { return };
        a.scroll = 0.0;
        if a.page == Page::Members {
            // Never carry a selection into a different search, even during the delay.
            a.marked.clear();
            a.rows = None;
            self.search_at = Some(Instant::now() + Duration::from_millis(250));
        }
        self.all();
    }

    pub fn people_lines(&self, a: &Admin) -> Listing {
        let g = a.guild;
        let young = if a.members.young { "All accounts" } else { "New accounts" };
        let order = if a.members.oldest { "Oldest first" } else { "Newest first" };
        let mut top = vec![(order, act(Do::Oldest)), ("Role", act(Do::Roles)), (young, act(Do::Young))];
        let p = match &a.rows {
            None => return ("Loading".into(), top, vec![]),
            Some(Err(e)) => return (e.clone(), top, vec![]),
            Some(Ok(Rows::People(p))) => p,
            _ => return (String::new(), top, vec![]),
        };
        let note = match (a.marked.len(), p.total) {
            (0, 0) if p.indexing => "Fluxer is still going through the members. Try again in a minute.".into(),
            (0, 0) => "Nobody matches.".into(),
            (0, n) if a.members.young => format!("{} under 30 days old", count(n, "account")),
            (0, n) => count(n, "member"),
            (n, _) => format!("{n} selected"),
        };
        if a.marked.is_empty() {
            if a.members.young && p.list.iter().any(|m| self.d.above(g, m)) {
                top.push(("Select all", act(Do::MarkAll)));
            }
        } else {
            top = DEEDS
                .iter()
                .filter(|d| self.d.can(g, d.2))
                .map(|d| (d.1, act(Do::Open(g, a.marked.clone(), d.0))))
                .collect();
            top.push(("Cancel", act(Do::Unmark)));
        }
        let guild = self.d.guild(g);
        let mut rows: Vec<Line> = p.list.iter().map(|m| self.person_line(g, guild, m, a)).collect();
        if let Some(role) = guild.and_then(|g| g.roles.get(&a.members.role)) {
            rows.insert(
                0,
                Line {
                    text: format!("With role {}", role.name),
                    acts: vec![("Clear", act(Do::Role(0)))],
                    ..Default::default()
                },
            );
        }
        if p.list.len() < p.total {
            rows.push(Line { text: "Show more".into(), main: Some(act(Do::MorePeople)), ..Default::default() });
        }
        (note, top, rows)
    }

    fn person_line(&self, g: Id, guild: Option<&Guild>, m: &Found, a: &Admin) -> Line {
        let u = m.user_id;
        let first = [&m.nickname, &m.global_name, &m.username].into_iter().find(|s| !s.is_empty());
        let quiet = guild.and_then(|x| x.members.get(&u)).map_or(0, |x| x.quiet);
        let mut sub = format!("joined {}", ago(m.joined_at));
        let age = crate::now() - unix_secs(u);
        if m.is_bot {
            sub = format!("bot, {sub}");
        } else if age < 30 * DAY {
            sub += &format!(", account made {}", ago(unix_secs(u)));
        }
        if quiet > crate::now() {
            sub = format!("timed out until {}, {sub}", self.cfg.display.when(quiet));
        }
        let made = User { id: u, username: m.username.clone(), bot: m.is_bot, ..Default::default() };
        let over = self.d.above(g, m);
        let role = guild.and_then(|x| {
            let r = m.role_ids.iter().filter_map(|r| x.roles.get(r)).filter(|r| r.color != 0);
            r.max_by_key(|r| r.position).map(|r| r.color)
        });
        let mut acts = Vec::new();
        if over {
            let boss = guild.is_some_and(|g| {
                m.role_ids.iter().filter_map(|r| g.roles.get(r)).any(|r| r.permissions & (1 << admin::ADMIN) != 0)
            });
            let can = |d: &&(Deed, &str, u8)| d.0 != Deed::Kick && !(boss && d.0 == Deed::Quiet) && self.d.can(g, d.2);
            acts.extend(DEEDS.iter().filter(can).map(|d| (d.1, act(Do::Open(g, vec![u], d.0)))));
        }
        acts.push(("More", Act::PersonMenu(u, g)));
        Line {
            text: first.cloned().unwrap_or_else(|| u.to_string()),
            sub,
            col: role.map(|r| self.theme.readable(r)),
            face: Some(self.d.users.get(&u).cloned().unwrap_or(made)),
            on: over.then(|| a.marked.contains(&u)),
            mark: admin::Mark::Many,
            main: over.then(|| act(Do::Mark(u))),
            acts,
            ..Default::default()
        }
    }

    // ---- bans ----

    pub fn ban_lines(&self, a: &Admin) -> Listing {
        let g = a.guild;
        let r = req("", g.to_string(), Value::Null, "");
        let top = vec![("Ban by ID", admin::ask("Ban someone who isn't here".into(), "", "User ID", "ban", r))];
        let all = match &a.rows {
            None => return ("Loading".into(), top, vec![]),
            Some(Err(e)) => return (e.clone(), top, vec![]),
            Some(Ok(Rows::Bans(v))) => v,
            _ => return (String::new(), top, vec![]),
        };
        let q = a.q.trim().to_lowercase();
        let mut found: Vec<_> = all.iter().filter(|b| b.matches(&q)).collect();
        found.sort_by_key(|b| std::cmp::Reverse(b.at()));
        let note = match (all.len(), found.len()) {
            (0, _) => "Nobody is banned.".into(),
            (_, 0) => "Nobody matches.".into(),
            (_, n) => count(n, "ban"),
        };
        let rows = found.into_iter().map(|b| {
            let mut sub = vec![];
            if !b.reason.is_empty() {
                sub.push(b.reason.clone());
            }
            let by = if b.moderator_id == 0 {
                String::new()
            } else {
                format!(" by {}", self.d.user_name(b.moderator_id, g))
            };
            if let Some(t) = b.at() {
                sub.push(format!("{}{by}", self.cfg.display.when(t)));
            }
            if let Some(t) = iso_secs(&b.expires_at) {
                sub.push(format!("until {}", self.cfg.display.full_time(t)));
            }
            let r = req("DELETE", format!("/guilds/{g}/bans/{}", b.user.id), Value::Null, "Unbanned.");
            Line {
                text: b.user.display().into(),
                sub: sub.join(", "),
                face: Some(b.user.clone()),
                acts: vec![("Unban", sure(format!("Unban {}", b.user.display()), r))],
                ..Default::default()
            }
        });
        (note, top, rows.collect())
    }

    /// Opens the window for someone who is only known by their ID.
    pub fn ban_by_id(&mut self, guild: Id, q: &str) {
        let q = q.trim().trim_start_matches("<@").trim_start_matches('!').trim_end_matches('>');
        match q.parse::<Id>().ok().filter(|i| *i > 1 << 40 || *i > 0 && self.d.users.contains_key(i)) {
            Some(u) => {
                self.popup = self.under.take().map(|p| *p);
                self.open_case(guild, vec![u], Deed::Ban);
            }
            None => self.say("That isn't a user ID. It is a long number, from \"Copy user ID\"."),
        }
    }
}

impl Data {
    /// Whether someone the server found can be moderated. Their roles come with the answer.
    fn above(&self, g: Id, m: &Found) -> bool {
        let Some(guild) = self.guild(g) else { return false };
        let rank = guild.highest(&m.role_ids);
        let mine = self.rank(g, self.me.id);
        m.user_id != self.me.id && m.user_id != guild.owner && mine > rank && self.judges(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reopened_channel_is_what_it_was() {
        let (send, threads, other) = (1 << admin::SEND, 1 << admin::IN_THREADS, 1 << admin::ATTACH);
        // Allowed for everyone, not said at all, and only threads forbidden.
        for was in [(send | threads | other, 0), (0, 0), (send, threads | other), (other, 0)] {
            let closed = shut(was);
            assert_eq!((closed.0 & WRITE, closed.1 & WRITE), (0, WRITE));
            assert_eq!(reopened(closed, Some(was)), was);
        }
        // What someone else changed since stays, and writing is as it was.
        let now = (other, WRITE);
        assert_eq!(reopened(now, Some((send, 0))), (other | send, 0));
        assert_eq!(reopened(now, Some((0, threads | other))), (other, threads));
        // Closed elsewhere: writing is just no longer forbidden.
        assert_eq!(reopened(now, None), (other, 0));
    }

    #[test]
    fn moments_before_and_after_now() {
        let now = crate::now();
        for (off, words) in [
            (-3 * DAY, "3 days ago"),
            (-90, "1 minute ago"),
            (-20, "just now"),
            (3, "just now"),
            (40 * MINUTE + 5, "in 40 minutes"),
            (23 * HOUR + 5, "in 23 hours"),
        ] {
            assert_eq!(away(now + off), words);
        }
        assert!(away(i64::MAX).starts_with("in ") && away(i64::MIN).ends_with(" ago"));
        // 25 December 2026 is a Friday. Zones are at most 14 hours apart from UTC.
        let s = crate::view::display::Display::default().exact_time(1_798_200_007);
        assert!(["Thursday, 24 ", "Friday, 25 ", "Saturday, 26 "].iter().any(|d| s.starts_with(d)), "{s}");
        assert!(s.ends_with(":07") && s.contains(" December 2026, "), "{s}");
    }

    #[test]
    fn times_in_words() {
        let all = [5, MINUTE, 10 * MINUTE, HOUR, DAY, 3 * DAY, 7 * DAY, 14 * DAY, 28 * DAY, 30 * DAY, 365 * DAY];
        let want = [
            "5 seconds",
            "1 minute",
            "10 minutes",
            "1 hour",
            "1 day",
            "3 days",
            "1 week",
            "2 weeks",
            "4 weeks",
            "1 month",
            "1 year",
        ];
        assert_eq!(all.map(long), want);
        assert_eq!(long(9 * DAY), "9 days");
        assert_eq!(long(200 * DAY), "6 months");
    }

    #[test]
    fn a_range_goes_both_ways_and_survives_what_is_gone() {
        let all = [3, 5, 8, 9];
        assert_eq!(between(&all, 5, 9), [5, 8, 9]);
        assert_eq!(between(&all, 8, 3), [3, 5, 8]);
        assert_eq!(between(&all, 4, 8), [8]);
    }

    #[test]
    fn reasons_are_kept_once_and_the_newest_first() {
        let mut v = vec!["Spam".to_string(), "Rude".into(), "c".into(), "d".into()];
        remember(&mut v, "rude");
        assert_eq!(v, ["rude", "Spam", "c", "d"]);
        remember(&mut v, "new");
        remember(&mut v, "");
        assert_eq!(v, ["new", "rude", "Spam", "c"]);
    }
}
