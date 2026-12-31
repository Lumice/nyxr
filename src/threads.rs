//! Threads, and the forums whose posts are threads. A thread is a channel like
//! any other here; it only takes its permissions from the one it is in.

use crate::admin::{ask, req, sure, Line, Listing, Mark, Req, PRIVATE, PUBLIC, THREADS};
use crate::app::*;
use crate::canvas::{Canvas, Rect};
use crate::images::ImgReq;
use crate::model::*;
use crate::net::{enc, Ev};
use crate::upload::{Cancel, Destination, Source};
use crate::view::{fit, sized, Face};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

const NEEDS_TAG: u32 = 1 << 4;
const MOST_TAGS: usize = 5;

/// What a page of threads was asked for.
pub enum List {
    /// The archived ones of a channel, public or private.
    Old(Id, bool),
    /// Posts of a forum. The number tells answers to older questions apart.
    Forum(Id, u32),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Active,
    Old,
    Private,
    ArchiveAfter,
    Slow,
    /// The tags of one post.
    Post,
    /// The tags a forum has.
    Forum,
}

/// The window with the threads of a channel, or the tags of a post or forum.
pub struct Threads {
    pub chan: Id,
    pub tab: Tab,
    pub scroll: f32,
    old: Vec<Id>,
    more: bool,
    busy: bool,
    error: Option<String>,
}

/// What the list shows of a post's first message.
struct Post {
    /// The account that wrote it, or 0.
    author: Id,
    /// Set when no account wrote it.
    name: Option<String>,
    text: String,
    pic: Option<Media>,
    reactions: u32,
}

/// Stays with the draft when the user leaves the forum during an upload.
pub struct Sending {
    cancel: Option<Arc<Cancel>>,
    pct: u8,
    title: String,
    tags: Vec<Id>,
    text: String,
    files: Vec<(u64, String, bool, String)>,
}

impl Drop for Sending {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.stop();
        }
    }
}

/// How many stay that were open before.
const KEPT: usize = 5;

/// The open forum.
#[derive(Default)]
pub struct Forum {
    pub id: Id,
    pub q: String,
    /// When what was typed is searched for.
    pub at: Option<Instant>,
    /// The search shown instead of all posts.
    done: Option<String>,
    tags: Vec<Id>,
    by_age: bool,
    gallery: bool,
    /// Posts not known otherwise: archived ones, or what was found.
    ids: Vec<Id>,
    asked_old: bool,
    more: bool,
    busy: bool,
    error: Option<String>,
    round: u32,
    posts: HashMap<Id, Option<Post>>,
    /// Those known from an earlier visit, which are asked for again when they are seen.
    again: HashSet<Id>,
    pub scroll: f32,
    /// The newest post there was at the last visit.
    pub mark: Id,
    /// Whether a new post is being written, and its title and tags.
    pub writing: bool,
    pub in_title: bool,
    title: String,
    picked: Vec<Id>,
    pub area: Rect,
}

impl Forum {
    /// What stays of it while others are open: the posts, but not what was typed.
    fn away(mut self) -> Forum {
        self.posts.retain(|_, p| p.is_some());
        let again = self.posts.keys().copied().collect();
        let listed = self.done.is_none() && self.asked_old && !self.busy;
        let ids = if listed { self.ids } else { Vec::new() };
        Forum {
            id: self.id,
            by_age: self.by_age,
            gallery: self.gallery,
            more: self.more && listed,
            asked_old: listed,
            // Answers that are still on their way were for the last visit.
            round: self.round + 1,
            posts: self.posts,
            ids,
            again,
            ..Default::default()
        }
    }
}

impl Data {
    pub(crate) fn parent(&self, c: &Channel) -> Option<&Channel> {
        self.channels.get(&c.parent_id)
    }

    /// Whether this account may close, rename and delete other people's threads.
    pub fn runs_threads(&self, chan: Id) -> bool {
        self.quiet_until(chan) == 0 && self.can_in(chan, THREADS)
    }

    fn can_set_time(&self, c: &Channel, slow: bool) -> bool {
        c.is_thread()
            && !c.archived()
            && self.quiet_until(c.id) == 0
            && (self.runs_threads(c.id) || !slow && c.owner_id == self.me.id && !c.locked())
    }

    pub(crate) fn has_threads(&self, c: &Channel) -> bool {
        matches!(c.kind, 0 | 5) && self.guild(c.guild_id).is_some_and(|g| g.threads)
    }

    /// The threads listed under a channel: joined ones, and the open one.
    pub fn followed(&self, guild: Id, open: Id) -> Vec<&Channel> {
        let all = self.channels.values().filter(|c| c.is_thread() && c.guild_id == guild);
        let mut v: Vec<&Channel> =
            all.filter(|c| c.id == open || !c.archived() && (c.member.is_some() || self.mentions(c.id) > 0)).collect();
        v.sort_by_key(|c| c.id);
        v
    }

    fn active(&self, parent: Id) -> Vec<&Channel> {
        let all = self.channels.values().filter(|c| c.is_thread() && c.parent_id == parent && !c.archived());
        let mut v: Vec<&Channel> = all.collect();
        v.sort_by_key(|c| std::cmp::Reverse(c.latest()));
        v
    }

    fn tag_ok(&self, forum: Id, t: &Tag) -> bool {
        !t.moderated || self.runs_threads(forum)
    }
}

fn thread_page(r: Result<Vec<u8>, String>) -> Result<Box<ThreadPage>, String> {
    let p: ThreadPage = serde_json::from_slice(&r?).map_err(|e| e.to_string())?;
    if p.code == "SEARCH_INDEX_NOT_READY" {
        return Err("Fluxer is still indexing these posts. Try again in a minute.".into());
    }
    Ok(Box::new(p))
}

fn count(n: u32) -> String {
    if n == 1 {
        "1 message".into()
    } else {
        format!("{n} messages")
    }
}

impl App {
    /// The open channel, if it is a forum.
    pub fn in_forum(&self) -> bool {
        self.d.channels.get(&self.chan).is_some_and(|c| c.is_forum())
    }

    fn patch(&self, id: Id, b: Value) -> Act {
        Act::Do(Box::new(req("PATCH", format!("/channels/{id}"), b, "")))
    }

    /// Takes in a channel or thread, keeping what the new copy doesn't say.
    pub fn put_channel(&mut self, mut c: Channel) {
        if let Some(old) = self.d.channels.get(&c.id) {
            c.last_message_id = c.last_message_id.max(old.last_message_id);
            c.member = c.member.or(old.member);
        }
        if c.is_thread() {
            if !self.d.guild(c.guild_id).is_some_and(|g| g.threads) {
                return;
            }
            self.lay.forget(c.id);
            // Nothing else says that a forum has a new post.
            let read = !self.d.fresh(c.parent_id);
            if let Some(f) = self.d.channels.get_mut(&c.parent_id).filter(|f| f.is_forum()) {
                f.last_message_id = f.last_message_id.max(c.id);
                if read && c.owner_id == self.d.me.id {
                    let r = self.d.reads.entry(c.parent_id).or_default();
                    r.0 = r.0.max(c.id);
                }
            }
        }
        self.d.channels.insert(c.id, c);
    }

    /// Moves the threads that came along with messages to the channels.
    pub fn take_threads<'a>(&mut self, chan: Id, v: impl Iterator<Item = &'a mut Message>) {
        let guild = self.guild_of(chan);
        for mut t in v.filter_map(|m| m.thread.take()) {
            t.guild_id = if t.guild_id == 0 { guild } else { t.guild_id };
            self.put_channel(*t);
        }
    }

    pub fn sync_threads(&mut self, t: ThreadSync) {
        let joined: HashMap<Id, ThreadMember> = t.members.iter().map(|m| (m.id, m.member)).collect();
        let listed: HashSet<Id> = t.threads.iter().map(|c| c.id).collect();
        let parents: Option<Vec<Id>> = t.channel_ids.map(|v| v.iter().map(|s| s.0).collect());
        let open = self.chan;
        self.d.channels.retain(|id, c| {
            let covered = c.is_thread()
                && c.guild_id == t.guild_id
                && !c.archived()
                && parents.as_ref().is_none_or(|p| p.contains(&c.parent_id));
            if covered {
                c.member = joined.get(id).copied();
            }
            !covered || listed.contains(id) || *id == open
        });
        for mut c in t.threads {
            c.guild_id = t.guild_id;
            c.member = joined.get(&c.id).copied();
            self.put_channel(c);
        }
        self.all();
    }

    pub fn joined(&mut self, id: Id, m: Option<ThreadMember>) {
        if m.is_none() {
            self.shelf.forget_link(id);
        }
        let Some(c) = self.d.channels.get_mut(&id) else { return };
        c.member = m;
        self.lay.forget(id);
        // A private thread is gone once it is left.
        if m.is_none() && c.kind == 12 && !self.d.runs_threads(id) {
            return self.on_ev(Ev::ChannelDel(id));
        }
        self.all();
    }

    /// Finds a thread this client hasn't heard of, and opens it.
    pub fn fetch_thread(&mut self, id: Id, msg: Id, quiet: bool) {
        let from = self.chan;
        self.net.side(move |h| match h.get::<Channel>(&format!("/channels/{id}")) {
            Ok(c) if c.is_thread() => Some(Ev::Fetched(Box::new(c), msg, from)),
            _ if quiet => None,
            _ => Some(Ev::Failed("That conversation isn't there, or you can't see it.".into())),
        });
    }

    pub fn fetched(&mut self, c: Channel, msg: Id, from: Id) {
        // Whoever went elsewhere meanwhile stays there.
        if self.chan != from {
            return;
        }
        let id = c.id;
        self.put_channel(c);
        if !self.d.channels.contains_key(&id) {
            return self.say("That conversation isn't there, or you can't see it.");
        }
        if msg != 0 {
            self.act(Act::Goto(id, msg));
        } else {
            self.open(id);
        }
    }

    // ---- menus ----

    /// What starts a thread from a message.
    pub fn start_items(&self, m: &Message) -> Vec<(String, Act)> {
        if self.d.channels.get(&m.id).is_some_and(|c| c.is_thread() && c.id != m.channel_id) {
            return vec![("Open thread".into(), Act::Open(m.id))];
        }
        let Some(c) = self.d.channels.get(&m.channel_id) else { return vec![] };
        let may = self.d.has_threads(c) && matches!(m.kind, 0 | 19) && self.d.can_in(c.id, PUBLIC);
        if !may || self.d.quiet_until(c.id) != 0 {
            return vec![];
        }
        let r = req("POST", format!("/channels/{}/messages/{}/threads", c.id, m.id), json!({}), "").opening();
        vec![("Create thread".into(), ask("Create thread".into(), "", "What it is about", "name", r))]
    }

    pub fn thread_items(&self, id: Id) -> Vec<(String, Act)> {
        let Some(c) = self.d.channels.get(&id).filter(|c| c.is_thread()) else { return vec![] };
        let post = self.d.parent(c).is_some_and(|p| p.is_forum());
        let what = if post { "post" } else { "thread" };
        let (boss, quiet) = (self.d.runs_threads(id), self.d.quiet_until(id) != 0);
        let mine = c.owner_id == self.d.me.id;
        let (old, locked) = (c.archived(), c.locked());
        let mut v: Vec<(String, Act)> = Vec::new();
        let me = format!("/channels/{id}/thread-members/@me");
        if !old {
            match c.member {
                Some(_) => {
                    v.push((format!("Leave {what}"), Act::Do(Box::new(req("DELETE", me.clone(), Value::Null, "")))))
                }
                None if boss || !locked => v.push((format!("Follow {what}"), self.follow(id))),
                None => {}
            }
        }
        if let Some(m) = c.member {
            let set = |b: Value| Act::Do(Box::new(req("PATCH", format!("{me}/settings"), b, "")));
            let l = if m.muted { "Unmute" } else { "Mute" };
            v.push((format!("{l} {what}"), set(json!({"muted": !m.muted, "mute_config": null}))));
            for (bit, name) in [(2, "all messages"), (4, "mentions only"), (8, "nothing")] {
                if m.flags & bit == 0 {
                    v.push((format!("Notify for {name}"), set(json!({"flags": bit}))));
                }
            }
        }
        // Whoever started it may tidy it, until it is locked.
        if !quiet && (boss || mine && !locked) {
            if !old {
                let edit = req("PATCH", format!("/channels/{id}"), json!({}), "");
                v.push(("Rename".into(), ask(format!("Rename {}", c.name), &c.name, "Name", "name", edit)));
                v.push(("Close after inactivity".into(), Act::Threads(id, Tab::ArchiveAfter)));
                if post && self.d.parent(c).is_some_and(|p| !p.available_tags.is_empty()) {
                    v.push(("Tags".into(), Act::Threads(id, Tab::Post)));
                }
                if post && boss {
                    let (l, flags) = if c.pinned() { ("Unpin", c.flags & !2) } else { ("Pin", c.flags | 2) };
                    v.push((format!("{l} post"), self.patch(id, json!({"flags": flags}))));
                }
                v.push((format!("Close {what}"), self.patch(id, json!({"archived": true}))));
                if !locked {
                    v.push((format!("Lock {what}"), self.patch(id, json!({"locked": true}))));
                }
            }
            if locked && boss {
                // An archived thread can only be changed together with that.
                let mut b = json!({"locked": false});
                if old {
                    b["archived"] = json!(false);
                }
                v.push((format!("Unlock {what}"), self.patch(id, b)));
            }
        }
        if old && !quiet && (boss || !locked && (mine || c.member.is_some())) {
            v.push((format!("Open {what} again"), self.patch(id, json!({"archived": false}))));
        }

        if boss {
            let del = req("DELETE", format!("/channels/{id}"), Value::Null, "");
            v.push((format!("Delete {what}"), sure(format!("Delete {} for everyone", c.name), del)));
        }
        v
    }

    pub fn unfollow(&self, id: Id) -> Act {
        Act::Do(Box::new(req("DELETE", format!("/channels/{id}/thread-members/@me"), Value::Null, "")))
    }

    pub fn follow(&self, id: Id) -> Act {
        Act::Do(Box::new(req("PUT", format!("/channels/{id}/thread-members/@me"), Value::Null, "")))
    }

    /// Whether following the open thread is worth offering.
    pub fn can_follow(&self, c: &Channel) -> bool {
        c.is_thread() && c.member.is_none() && !c.archived() && (!c.locked() || self.d.runs_threads(c.id))
    }

    // ---- the window ----

    pub fn open_threads(&mut self, chan: Id, tab: Tab) {
        self.under = None;
        let t = Threads { chan, tab, scroll: 0.0, old: vec![], more: false, busy: false, error: None };
        self.popup = Some(Popup::Threads(t));
        if matches!(tab, Tab::Old | Tab::Private) {
            self.more_threads();
        }
    }

    pub fn more_threads(&mut self) {
        let Some(Popup::Threads(t)) = &mut self.popup else { return };
        if t.busy {
            return;
        }
        (t.busy, t.error) = (true, None);
        let (chan, private, append) = (t.chan, t.tab == Tab::Private, !t.old.is_empty());
        let last = t.old.last().copied();
        let own = private && !self.d.runs_threads(chan);
        let mut path = format!("/channels/{chan}/");
        path += match (private, own) {
            (false, _) => "threads/archived/public",
            (_, false) => "threads/archived/private",
            _ => "users/@me/threads/archived/private",
        };
        path += "?limit=50";
        if let Some(id) = last {
            let c = self.d.channels.get(&id);
            let ended = c.and_then(|c| c.thread_metadata.as_ref()).map(|m| m.archive_timestamp.clone());
            let before = if own { id.to_string() } else { ended.unwrap_or_default() };
            path += &format!("&before={}", enc(&before));
        }
        self.net.side(move |h| {
            Some(Ev::Threads { to: List::Old(chan, private), append, res: thread_page(h.call("GET", &path, None)) })
        });
    }

    /// Keeps the threads of a page and says which they are.
    fn take_page(&mut self, guild: Id, p: ThreadPage) -> Vec<Id> {
        let joined: HashMap<Id, ThreadMember> = p.members.iter().map(|m| (m.id, m.member)).collect();
        let mut ids = Vec::new();
        for mut c in p.threads {
            c.guild_id = guild;
            c.member = joined.get(&c.id).copied();
            ids.push(c.id);
            self.put_channel(c);
        }
        self.took_posts(p.first_messages);
        ids
    }

    pub fn threads_came(&mut self, to: List, append: bool, res: Result<Box<ThreadPage>, String>) {
        let (chan, private) = match to {
            List::Forum(id, round) => return self.forum_came(id, round, append, res),
            List::Old(c, p) => (c, p),
        };
        let guild = self.guild_of(chan);
        let more = res.as_ref().is_ok_and(|p| p.has_more);
        let res = res.map(|p| self.take_page(guild, *p));
        let top = self.popup.as_mut().filter(|p| p.stays());
        let Some(Popup::Threads(t)) = top.or(self.under.as_deref_mut()) else { return };
        if t.chan != chan || t.tab != (if private { Tab::Private } else { Tab::Old }) {
            return;
        }
        t.busy = false;
        t.more = more;
        match res {
            Ok(v) => {
                if !append {
                    t.old.clear();
                }
                let known: HashSet<Id> = t.old.iter().copied().collect();
                t.old.extend(v.into_iter().filter(|i| !known.contains(i)));
            }
            Err(e) => t.error = Some(e),
        }
        self.all();
    }

    fn thread_line(&self, id: Id) -> Option<Line> {
        let c = self.d.channels.get(&id)?;
        let mut sub = count(c.message_count);
        if self.d.users.contains_key(&c.owner_id) {
            sub += &format!(", by {}", self.d.user_name(c.owner_id, c.guild_id));
        }
        sub += &format!(", {}", self.cfg.display.when(unix_secs(c.latest())));
        if c.kind == 12 {
            sub += ", private";
        }
        if c.archived() {
            sub += ", closed";
        }
        if c.locked() {
            sub += ", locked";
        }
        let mut acts = Vec::new();
        if self.can_follow(c) {
            acts.push(("Follow", self.follow(id)));
        }
        let col = self.d.lit(id).then_some(self.theme.colors.bright);
        Some(Line { text: c.name.clone(), sub, col, main: Some(Act::Open(id)), acts, ..Default::default() })
    }

    fn threads_list(&self, t: &Threads) -> Listing {
        let Some(c) = self.d.channels.get(&t.chan) else { return ("This channel is gone.".into(), vec![], vec![]) };
        let quiet = self.d.quiet_until(c.id) != 0;
        match t.tab {
            Tab::Active | Tab::Old | Tab::Private => {
                let mut top = Vec::new();
                let make = |kind: u8| req("POST", format!("/channels/{}/threads", c.id), json!({"type": kind}), "");
                if !quiet && self.d.can_in(c.id, PUBLIC) {
                    let r = make(if c.kind == 5 { 10 } else { 11 }).opening();
                    top.push(("New thread", ask("New thread".into(), "", "What it is about", "name", r)));
                }
                if !quiet && c.kind == 0 && self.d.can_in(c.id, PRIVATE) {
                    let r = make(12).opening();
                    let hint = "Only people you mention there can see it";
                    top.push(("New private thread", ask("New private thread".into(), "", hint, "name", r)));
                }
                let ids = match t.tab {
                    Tab::Active => self.d.active(c.id).iter().map(|c| c.id).collect(),
                    _ => t.old.clone(),
                };
                let mut rows: Vec<Line> = ids.iter().filter_map(|i| self.thread_line(*i)).collect();
                if t.more && !t.busy {
                    rows.push(Line { text: "Show more".into(), main: Some(Act::MoreThreads), ..Default::default() });
                }
                let note = match (&t.error, t.busy, rows.is_empty()) {
                    (Some(e), ..) => e.clone(),
                    (_, true, _) => "Loading".into(),
                    (_, _, false) => String::new(),
                    _ if t.tab == Tab::Active => "No active threads.".into(),
                    _ => "No closed threads.".into(),
                };
                (note, top, rows)
            }
            Tab::ArchiveAfter | Tab::Slow => {
                if !self.d.can_set_time(c, t.tab == Tab::Slow) {
                    return ("You can no longer change this setting.".into(), vec![], vec![]);
                }
                let row = |text, on, body| Line {
                    text,
                    on: Some(on),
                    mark: Mark::One,
                    main: (!on).then(|| self.patch(c.id, body)),
                    ..Default::default()
                };
                if t.tab == Tab::Slow {
                    let seconds = [0, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 21600];
                    let rows = seconds.into_iter().map(|n| {
                        let label = if n == 0 { "Off".into() } else { crate::view::span(n) };
                        row(label, n == c.rate_limit_per_user, json!({"rate_limit_per_user": n}))
                    });
                    return ("Time between messages from the same person.".into(), vec![], rows.collect());
                }
                let after = c.thread_metadata.as_ref().map_or(0, |m| m.auto_archive_duration);
                let choices = [(60, "1 hour"), (1440, "1 day"), (4320, "3 days"), (10080, "1 week")];
                let rows = choices
                    .into_iter()
                    .map(|(n, label)| row(label.into(), n == after, json!({"auto_archive_duration":n})));
                ("Close after this long without a message.".into(), vec![], rows.collect())
            }
            Tab::Post => {
                let tags = self.d.parent(c).map(|p| p.available_tags.as_slice()).unwrap_or_default();
                let has: Vec<Id> = c.applied_tags.iter().copied().filter(|i| tags.iter().any(|t| t.id == *i)).collect();
                let rows = tags.iter().map(|tag| {
                    let on = has.contains(&tag.id);
                    let mut to: Vec<String> = has.iter().filter(|i| **i != tag.id).map(|i| i.to_string()).collect();
                    if !on {
                        to.push(tag.id.to_string());
                    }
                    let ok = self.d.tag_ok(c.parent_id, tag) && to.len() <= MOST_TAGS;
                    let main = ok.then(|| self.patch(c.id, json!({"applied_tags": to})));
                    Line { text: tag.name.clone(), on: Some(on), mark: Mark::Many, main, ..Default::default() }
                });
                (format!("Up to {MOST_TAGS} tags."), vec![], rows.collect())
            }
            Tab::Forum => {
                let path = format!("/channels/{}/tags", c.id);
                let new = req("POST", path.clone(), json!({}), "");
                let top = vec![("New tag", ask("New tag".into(), "", "Tag name", "name", new))];
                let rows = c.available_tags.iter().map(|t| {
                    let path = format!("{path}/{}", t.id);
                    // Whatever is left out would be reset.
                    let whole = |moderated: bool| {
                        let e = (t.emoji_id != 0).then(|| t.emoji_id.to_string());
                        let n = (t.emoji_id == 0 && !t.emoji_name.is_empty()).then_some(&t.emoji_name);
                        json!({"name": t.name, "moderated": moderated, "emoji_id": e, "emoji_name": n})
                    };
                    let name = req("PUT", path.clone(), whole(t.moderated), "");
                    let del = req("DELETE", path.clone(), Value::Null, "");
                    Line {
                        text: t.name.clone(),
                        on: Some(t.moderated),
                        mark: Mark::Many,
                        main: Some(Act::Do(Box::new(req("PUT", path.clone(), whole(!t.moderated), "")))),
                        acts: vec![
                            ("Rename", ask(format!("Rename {}", t.name), &t.name, "Tag name", "name", name)),
                            ("Delete", sure(format!("Delete the tag {}", t.name), del)),
                        ],
                        ..Default::default()
                    }
                });
                ("Ticked tags are for moderators only.".into(), top, rows.collect())
            }
        }
    }

    pub fn threads_view(&mut self, cv: &mut Canvas, t: &mut Threads) {
        let Some(c) = self.d.channels.get(&t.chan) else { return };
        let (kind, name) = (c.kind, c.name.clone());
        let title = match t.tab {
            Tab::ArchiveAfter | Tab::Slow => name.clone(),
            Tab::Post | Tab::Forum => format!("Tags of {name}"),
            _ => format!("Threads in #{name}"),
        };
        let mut tabs = Vec::new();
        if matches!(t.tab, Tab::ArchiveAfter | Tab::Slow) {
            tabs.push(("Close by itself", Tab::ArchiveAfter));
            if self.d.can_set_time(c, true) {
                tabs.push(("Slow mode", Tab::Slow));
            }
        }
        if matches!(t.tab, Tab::Active | Tab::Old | Tab::Private) {
            tabs.extend([("Active", Tab::Active), ("Closed", Tab::Old)]);
            if kind == 0 {
                tabs.push(("Closed private", Tab::Private));
            }
        }
        let tabs = tabs.into_iter().map(|(s, tab)| (s, Act::Threads(t.chan, tab), tab == t.tab)).collect();
        let area = self.shell(cv, &title, tabs);
        let list = self.threads_list(t);
        t.scroll = self.rows_view(cv, area, list, t.scroll);
    }

    // ---- forums ----

    pub fn enter_forum(&mut self, id: Id, mark: Id) {
        self.leave_forum(id);
        let known = self.forums.iter().position(|f| f.id == id).filter(|_| self.forum.is_none());
        if let Some(mut f) = known.map(|i| self.forums.remove(i)) {
            f.mark = mark;
            if let Some(sent) = self.posting.get(&id) {
                f.writing = true;
                f.title.clone_from(&sent.title);
                f.picked.clone_from(&sent.tags);
            }
            // Threads that nobody follows are forgotten along with their server.
            if !f.ids.iter().all(|i| self.d.channels.contains_key(i)) {
                f.ids.clear();
                f.asked_old = false;
            }
            let look = f.asked_old;
            self.forum = Some(f);
            if look {
                self.list_posts(false);
            }
            return;
        }
        match &mut self.forum {
            Some(f) if f.id == id => f.mark = mark,
            f => {
                let by_age = self.d.channels.get(&id).is_some_and(|c| c.default_sort_order == 1);
                let gallery = self.d.channels.get(&id).is_some_and(|c| c.kind == 16 || c.default_forum_layout == 2);
                let mut forum = Forum { id, by_age, gallery, mark, ..Default::default() };
                if let Some(sent) = self.posting.get(&id) {
                    forum.writing = true;
                    forum.title.clone_from(&sent.title);
                    forum.picked.clone_from(&sent.tags);
                }
                *f = Some(forum);
            }
        }
    }

    /// Puts the open forum away, unless it is this one.
    pub fn leave_forum(&mut self, but: Id) {
        let Some(old) = self.forum.take_if(|f| f.id != but) else { return };
        self.forums.retain(|f| f.id != old.id);
        if self.forums.len() >= KEPT {
            self.forums.remove(0);
        }
        self.forums.push(old.away());
    }

    /// In a new session, what the forum listed isn't known any more.
    pub fn forum_anew(&mut self) {
        let Some(f) = &mut self.forum else { return };
        f.ids.clear();
        (f.asked_old, f.more, f.busy, f.error, f.done) = (false, false, false, None, None);
        f.round += 1;
        f.at = (!f.q.trim().is_empty()).then(Instant::now);
    }

    /// Asks again for what failed to load.
    pub fn forum_heal(&mut self) {
        if let Some(f) = &mut self.forum {
            f.posts.retain(|_, p| p.is_some());
            if f.error.is_some() {
                self.forum_anew();
            }
        }
    }

    fn forum_came(&mut self, id: Id, round: u32, append: bool, res: Result<Box<ThreadPage>, String>) {
        let guild = self.guild_of(id);
        if !self.forum.as_ref().is_some_and(|f| f.id == id && f.round == round) {
            return;
        }
        let more = res.as_ref().is_ok_and(|p| p.has_more);
        let res = res.map(|p| self.take_page(guild, *p));
        let Some(f) = &mut self.forum else { return };
        (f.busy, f.more) = (false, more);
        match res {
            Ok(v) => {
                if !append {
                    f.ids.clear();
                }
                let known: HashSet<Id> = f.ids.iter().copied().collect();
                f.ids.extend(v.into_iter().filter(|i| !known.contains(i)));
            }
            Err(e) => f.error = Some(e),
        }
        self.all();
    }

    /// Asks for archived posts, or for more of what is searched for.
    pub fn fetch_posts(&mut self, append: bool) {
        if let Some(f) = self.forum.as_mut().filter(|_| !append) {
            f.ids.clear();
        }
        self.list_posts(append);
    }

    /// The same, with the posts that are listed staying until the answer is here.
    fn list_posts(&mut self, append: bool) {
        let Some(f) = &mut self.forum else { return };
        f.round += 1;
        (f.busy, f.error) = (true, None);
        f.asked_old |= f.done.is_none();
        let (id, round) = (f.id, f.round);
        let path = match &f.done {
            Some(q) => {
                let mut p = format!("/channels/{id}/threads/search?name={}", enc(q));
                f.tags.iter().for_each(|t| p += &format!("&tag={t}"));
                p + &format!("&sort_by=relevance&sort_order=desc&limit=25&offset={}", f.ids.len())
            }
            None => {
                let mut p = format!("/channels/{id}/threads/archived/public?limit=25");
                let last = f
                    .ids
                    .last()
                    .filter(|_| append)
                    .and_then(|i| self.d.channels.get(i))
                    .and_then(|c| c.thread_metadata.as_ref());
                if let Some(m) = last {
                    p += &format!("&before={}", enc(&m.archive_timestamp));
                }
                p
            }
        };
        self.net.side(move |h| {
            Some(Ev::Threads { to: List::Forum(id, round), append, res: thread_page(h.call("GET", &path, None)) })
        });
    }

    /// Searches for what was typed, or shows all posts again.
    pub fn search_posts(&mut self) {
        let Some(f) = &mut self.forum else { return };
        f.at = None;
        let q = f.q.trim().to_string();
        let want = (!q.is_empty()).then_some(q);
        if f.done == want {
            return;
        }
        (f.done, f.scroll) = (want, 0.0);
        f.ids.clear();
        self.fetch_posts(false);
        self.all();
    }

    pub fn toggle_tag(&mut self, t: Id, new: bool) {
        let Some(f) = &mut self.forum else { return };
        let v = if new { &mut f.picked } else { &mut f.tags };
        if let Some(i) = v.iter().position(|x| *x == t) {
            v.remove(i);
        } else if !new || v.len() < MOST_TAGS {
            v.push(t);
        }
        f.scroll = 0.0;
        if !new && f.done.is_some() {
            self.fetch_posts(false);
        }
    }

    pub fn post_layout(&mut self) {
        if let Some(f) = &mut self.forum {
            (f.gallery, f.scroll) = (!f.gallery, 0.0);
        }
    }

    pub fn sort_posts(&mut self) {
        if let Some(f) = &mut self.forum {
            (f.by_age, f.scroll) = (!f.by_age, 0.0);
        }
    }

    pub fn write_post(&mut self, on: bool) {
        if let Some(f) = &mut self.forum {
            (f.writing, f.in_title) = (on, on);
        }
    }

    /// Text for the forum's own fields. False when it belongs to the composer.
    pub fn forum_text(&mut self, s: &str) -> bool {
        let Some(f) = self.forum.as_mut().filter(|f| f.id == self.chan) else { return false };
        if f.writing && !f.in_title {
            return false;
        }
        if f.writing {
            self.line.put(&mut f.title, s);
        } else {
            self.line.put(&mut f.q, s);
            f.at = Some(Instant::now() + Duration::from_millis(350));
        }
        self.all();
        true
    }

    /// Keys in a forum. False when the composer should have them.
    pub fn forum_key(&mut self, e: &KeyIn) -> bool {
        let page = self.area_forum().h as f32 * 0.85;
        let mods = self.mod_open();
        let Some(f) = self.forum.as_mut().filter(|f| f.id == self.chan) else { return false };
        match (f.writing, e.k) {
            (true, K::Esc) => (f.writing, f.in_title) = (false, false),
            (true, K::Enter | K::Tab | K::Down) if f.in_title => f.in_title = false,
            (true, K::Tab) if e.shift => f.in_title = true,
            (true, _) if !f.in_title => return false,
            (false, K::Esc) if mods && f.q.is_empty() => return self.mod_escape(),
            (false, K::Esc) => {
                f.q.clear();
                self.search_posts();
            }
            (false, K::Enter) => self.search_posts(),
            (_, K::PgUp) => f.scroll = (f.scroll - page).max(0.0),
            (_, K::PgDn) => f.scroll += page,
            (_, K::Char) if e.ctrl => {
                if e.text.eq_ignore_ascii_case("v") {
                    self.paste();
                }
            }
            (writing, _) => {
                let field = if writing { &mut f.title } else { &mut f.q };
                if self.line.edit(field, e) && !writing {
                    f.at = Some(Instant::now() + Duration::from_millis(350));
                }
            }
        }
        self.all();
        true
    }

    fn area_forum(&self) -> Rect {
        self.forum.as_ref().map_or(Rect::default(), |f| f.area)
    }

    /// Sends the post being written.
    pub fn submit_post(&mut self) {
        let text = self.ed_string();
        let content = self.encode(&text);
        if self.too_long(&content) {
            return;
        }
        let need = self.d.channels.get(&self.chan).is_some_and(|c| c.flags & NEEDS_TAG != 0);
        if let Some(why) = self.why_silenced(self.chan) {
            return self.say(why);
        }
        let empty = content.is_empty() && self.files.is_empty();
        let Some(f) = self.forum.as_mut().filter(|f| f.writing && !self.posting.contains_key(&f.id)) else { return };
        let title = f.title.trim().to_string();
        let problem = if title.is_empty() {
            f.in_title = true;
            "Give the post a title first."
        } else if title.chars().count() > 100 {
            f.in_title = true;
            "The title can have 100 letters at most."
        } else if empty {
            f.in_title = false;
            "Write something in the post first."
        } else if need && f.picked.is_empty() {
            "Posts here need at least one tag."
        } else {
            ""
        };
        if !problem.is_empty() {
            return self.say(problem);
        }
        let id = f.id;
        let mut b = json!({"name": title, "message": {"content": content}});
        if !f.picked.is_empty() {
            b["applied_tags"] = f.picked.iter().map(|t| t.to_string()).collect::<Vec<_>>().into();
        }
        // Kept until it worked, so a refused post can be sent again.
        let files: Vec<_> = self.files.iter().map(|f| (f.name.clone(), f.data.clone())).collect();
        let list: Vec<Value> = crate::attach::listed(&self.files);
        let cancel = (self.net.http.presigned && files.iter().any(|f| matches!(f.1, Source::Disk(..))))
            .then(|| Arc::new(Cancel::default()));
        self.posting.insert(
            id,
            Sending {
                cancel: cancel.clone(),
                pct: 0,
                title: f.title.clone(),
                tags: f.picked.clone(),
                text,
                files: self.files.iter().map(|f| (f.id, f.name.clone(), f.spoiler, f.about.clone())).collect(),
            },
        );
        let tx = self.net.tx.clone();
        self.net.side(move |h| {
            let path = format!("/channels/{id}/threads");
            let r = if files.is_empty() {
                h.call("POST", &path, Some(b))
            } else {
                b["message"]["attachments"] = list.into();
                let tell = |pct| tx(Ev::PostProgress(id, pct));
                match cancel {
                    Some(c) => crate::upload::send(h, Destination::Forum(id), b, &files, &c, &tell),
                    None => h.upload(&path, b, &files, &tell),
                }
            };
            Some(Ev::Posted(id, r.and_then(|b| serde_json::from_slice(&b).map(Box::new).map_err(|e| e.to_string()))))
        });
        self.all();
    }

    pub fn post_progress(&mut self, forum: Id, pct: u8) {
        if let Some(p) = self.posting.get_mut(&forum) {
            p.pct = pct;
            if self.chan == forum {
                self.all();
            }
        }
    }

    pub fn cancel_post(&self) {
        if let Some(c) = self.posting.get(&self.chan).and_then(|p| p.cancel.as_ref()) {
            c.stop();
        }
    }

    pub fn posted(&mut self, forum: Id, r: Result<Box<Channel>, String>) {
        let Some(sent) = self.posting.remove(&forum) else { return };
        match r {
            Ok(c) => {
                // Don't erase new writing or attachments added while the upload ran.
                let same = |text: &str, files: &[crate::attach::Waiting]| {
                    text == sent.text
                        && files.len() == sent.files.len()
                        && files.iter().zip(&sent.files).all(|(f, (id, name, spoiler, about))| {
                            f.id == *id && f.name == *name && f.spoiler == *spoiler && f.about == *about
                        })
                };
                let unchanged = if self.chan == forum {
                    same(&self.ed_string(), &self.files)
                } else {
                    self.drafts.get(&forum).is_none_or(|d| same(&d.text, &d.files))
                };
                let f = self.forum.as_mut().filter(|f| f.id == forum);
                if !unchanged || f.as_ref().is_some_and(|f| f.title != sent.title || f.picked != sent.tags) {
                    self.put_channel(*c);
                    self.say("Posted. Your changes are still in the draft.");
                    return self.all();
                }
                if let Some(f) = f {
                    (f.writing, f.in_title) = (false, false);
                    f.title.clear();
                    f.picked.clear();
                }
                if self.chan == forum {
                    self.files.clear();
                    self.clear_editor();
                    self.fetched(*c, 0, self.chan);
                } else {
                    self.drop_draft(forum);
                    self.put_channel(*c);
                }
            }
            Err(e) => {
                self.say(format!("Not posted: {e}"));
            }
        }
        self.all();
    }

    /// Whether the list has something to show of a post's first message.
    #[cfg(test)]
    pub fn shows_post(&self, id: Id) -> bool {
        let post = self.forum.as_ref().and_then(|f| f.posts.get(&id)?.as_ref());
        post.is_some_and(|p| !self.d.blocked(p.author))
    }

    /// The first message of a post has the same ID. Without it there is nothing to show.
    pub fn post_gone(&mut self, chan: Id, ids: &[Id]) {
        if ids.contains(&chan) {
            for f in self.forum.iter_mut().chain(&mut self.forums) {
                if let Some(p) = f.posts.get_mut(&chan) {
                    *p = None;
                }
                f.again.remove(&chan);
            }
        }
    }

    pub fn took_posts(&mut self, v: Vec<Message>) {
        for m in v {
            self.learn(&m);
            let guild = self.guild_of(self.chan);
            let text = crate::text::plain(&self.cfg.display, &self.veil(&m.content), &|s| self.d.mention(s, guild).0);
            let mut text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(220).collect();
            if m.webhook_id == 0 && self.d.blocked(m.author.id) {
                continue;
            }
            let seen = |k: &Media| {
                k.content_type.starts_with("image/")
                    && !k.proxy_url.is_empty()
                    && k.width > 0
                    && k.height > 0
                    && u64::from(k.flags) & crate::attach::SPOILER == 0
            };
            let pic = m.attachments.iter().map(|a| &a.media).find(|k| seen(k)).cloned();
            let pic = pic.or_else(|| {
                if m.previews_hidden() {
                    return None;
                }
                let e = m.embeds.iter().find_map(|e| e.thumbnail.as_ref().or(e.image.as_ref()));
                e.filter(|k| !k.proxy_url.is_empty() && k.width > 0 && k.height > 0).cloned()
            });
            if text.is_empty() {
                text = m
                    .attachments
                    .iter()
                    .find(|a| u64::from(a.media.flags) & crate::attach::SPOILER == 0)
                    .map(|a| a.filename.clone())
                    .unwrap_or_default();
            }
            let name = (m.webhook_id != 0).then(|| m.author.display().to_string());
            let reactions = m.reactions.iter().map(|r| r.count).sum();
            if let Some(f) = &mut self.forum {
                let author = if m.webhook_id == 0 { m.author.id } else { 0 };
                f.posts.insert(m.channel_id, Some(Post { author, name, text, pic, reactions }));
            }
        }
    }

    fn forum_ids(&self, f: &Forum) -> Vec<Id> {
        let Some(forum) = self.d.channels.get(&f.id) else { return vec![] };
        let fits = |c: &&Channel| {
            let mut t = f.tags.iter();
            match forum.default_tag_setting.as_str() {
                _ if f.tags.is_empty() => true,
                "match_all" => t.all(|t| c.applied_tags.contains(t)),
                _ => t.any(|t| c.applied_tags.contains(t)),
            }
        };
        let extra = f.ids.iter().filter_map(|i| self.d.channels.get(i)).filter(fits);
        if f.done.is_some() {
            return extra.map(|c| c.id).collect();
        }
        let mut v: Vec<&Channel> = self.d.active(f.id).into_iter().filter(fits).collect();
        v.sort_by_key(|c| (!c.pinned(), std::cmp::Reverse(if f.by_age { c.id } else { c.latest() })));
        v.into_iter().chain(extra.filter(|c| c.archived())).map(|c| c.id).collect()
    }

    /// Fetches the first messages of posts that have come into view.
    fn ask_posts(&self, f: &mut Forum, seen: Vec<Id>) {
        let again = &mut f.again;
        let want: Vec<Id> = seen.into_iter().filter(|i| again.remove(i) || !f.posts.contains_key(i)).collect();
        if want.is_empty() {
            return;
        }
        for i in &want {
            f.posts.entry(*i).or_insert(None);
        }
        let forum = f.id;
        self.net.side(move |h| {
            #[derive(serde::Deserialize)]
            struct Answer {
                #[serde(default)]
                threads: HashMap<String, First>,
            }
            #[derive(serde::Deserialize)]
            struct First {
                first_message: Option<Message>,
            }
            let ids: Vec<String> = want.iter().map(|i| i.to_string()).collect();
            let r = h.call("POST", &format!("/channels/{forum}/post-data"), Some(json!({"thread_ids": ids})));
            let r = r.and_then(|b| serde_json::from_slice::<Answer>(&b).map_err(|e| e.to_string()));
            let res = r.map(|a| a.threads.into_values().filter_map(|f| f.first_message).collect());
            Some(Ev::Posts { forum, res })
        });
    }

    /// Tags that can be switched on and off. Returns the y below them.
    fn tags_view(&mut self, cv: &mut Canvas, area: Rect, tags: &[(Tag, bool, bool)], new: bool) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let (h, gap) = (self.target_height(24.0), self.px(5.0));
        let rad = self.px(t.shape.radius as f32).min(h / 2);
        let (mut x, mut y) = (area.x, area.y);
        for (tag, on, ok) in tags {
            let label = tag_label(tag);
            let pic = if tag.emoji_id != 0 { self.px(20.0) } else { 0 };
            let w = (self.tw(&label, Face::Small) + self.px(16.0) + pic).min(area.w);
            if x + w > area.right() && x > area.x {
                (x, y) = (area.x, y + h + gap);
            }
            let r = Rect::new(x, y, w, h);
            let hot = *ok && self.hot(&r);
            let (edge, fill) = match (on, hot) {
                (true, _) => (c.accent, c.selected),
                (_, true) => (c.border, c.hover),
                _ => (c.border, c.bg),
            };
            cv.boxed(r, rad, self.px(1.0), edge, fill);
            if tag.emoji_id != 0 {
                let e = Emoji { id: tag.emoji_id, ..Default::default() };
                let s = self.px(16.0);
                let q = self.emoji_req(&e, s);
                self.pic(cv, Rect::new(x + self.px(6.0), y + (h - s) / 2, s, s), &q, 0);
            }
            let col = match (on, ok) {
                (true, _) => c.selected_text,
                (_, true) => c.text,
                _ => c.faint,
            };
            self.txt(cv, &label, x + self.px(8.0) + pic, y + h / 2, w - pic - self.px(10.0), Face::Small, col);
            if *ok {
                self.on(r, Act::Tag(tag.id, new));
            }
            x += w + gap;
        }
        if tags.is_empty() {
            y
        } else {
            y + h + gap
        }
    }

    /// The title and tags of a new post, on top of the composer.
    pub fn post_head(&mut self, cv: &mut Canvas, area: Rect, bottom: i32) -> i32 {
        let Some(mut f) = self.forum.take() else { return bottom };
        let t = self.theme.clone();
        let c = &t.colors;
        let pad = self.px(crate::view::EDGE);
        let forum = self.d.channels.get(&f.id).cloned().unwrap_or_default();
        let ok = |tag: &Tag| self.d.tag_ok(f.id, tag) && (f.picked.len() < MOST_TAGS || f.picked.contains(&tag.id));
        let tags: Vec<_> = forum.available_tags.iter().map(|t| (t.clone(), f.picked.contains(&t.id), ok(t))).collect();
        // Measured without drawing first, because it grows upwards.
        let inner = Rect::new(area.x + pad, 0, area.w - 2 * pad, 0);
        let none = Rect::default();
        let n = self.hits.len();
        let old = std::mem::replace(&mut cv.clip, none);
        let th = self.tags_view(cv, inner, &tags, true);
        cv.clip = old;
        self.hits.truncate(n);
        let fh = self.px(36.0);
        let head = self.px(28.0);
        let top = bottom - th - fh - head - self.px(10.0);
        cv.fill(Rect::new(area.x, top, area.w, area.bottom() - top), c.bg);
        self.rule(cv, area.x, top, area.w);
        let sending = self.posting.get(&f.id);
        let cancel = sending.and_then(|p| p.cancel.as_ref()).is_some_and(|c| c.available());
        let what = match sending {
            Some(p) if !p.files.is_empty() && p.pct < 100 => format!("Uploading {}%", p.pct),
            Some(_) => "Posting".into(),
            None => "New post".into(),
        };
        let row = Rect::new(inner.x, top + self.px(4.0), inner.w, head);
        self.txt(cv, &what, row.x, row.y + head / 2, row.w, Face::Small, c.muted);
        if cancel {
            let w = self.tw("Cancel", Face::Small) + self.px(24.);
            self.button(cv, Rect::new(row.right() - w, row.y, w, head), "Cancel", Act::CancelPost, false);
        }
        let k = self.px(24.0);
        let x = Rect::new(inner.right() - k, top + self.px(4.0) + (head - k) / 2, k, k);
        if !cancel {
            self.cross(cv, x, Act::WritePost(false));
        }
        let r = Rect::new(inner.x, top + head + self.px(4.0), inner.w, fh);
        f.in_title &= f.writing;
        self.line_field(cv, r, &f.title, "Title", f.in_title);
        self.on(r, Act::PostTitle);
        self.tags_view(cv, Rect { y: r.bottom() + self.px(6.0), ..inner }, &tags, true);
        self.forum = Some(f);
        top
    }

    /// A one-line field that may or may not have the cursor.
    pub fn line_field(&mut self, cv: &mut Canvas, r: Rect, q: &str, hint: &str, on: bool) {
        if on {
            return self.field(cv, r, q, hint);
        }
        let t = self.theme.clone();
        let c = &t.colors;
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.input);
        let (s, col, gap) = if q.is_empty() { (hint, c.faint, self.px(4.0)) } else { (q, c.text, 0) };
        self.txt(cv, s, r.x + self.px(10.0) + gap, r.y + r.h / 2, r.w - self.px(24.0), Face::Ui, col);
    }

    pub fn forum_view(&mut self, cv: &mut Canvas, area: Rect) {
        let Some(mut f) = self.forum.take() else { return };
        let t = self.theme.clone();
        let c = &t.colors;
        let forum = self.d.channels.get(&f.id).cloned().unwrap_or_default();
        let (pad, fh, gap) = (self.px(crate::view::EDGE), self.target_height(36.0), self.px(8.0));
        let old = cv.push_clip(area);
        let mut right = area.right() - pad;
        let y = area.y + self.px(12.0);
        if self.d.silenced(f.id).is_none() && !f.writing {
            let w = self.tw("New post", Face::Ui) + self.px(24.0);
            right -= w;
            self.button(cv, Rect::new(right, y, w, fh), "New post", Act::WritePost(true), true);
            right -= gap;
        }
        let s = if f.by_age { "newest first" } else { "active first" };
        let w = self.tw("newest first", Face::Ui) + self.px(16.0);
        right -= w;
        self.button(cv, Rect::new(right, y, w, fh), s, Act::SortPosts, false);
        let left = area.x + pad;
        if forum.kind != 16 {
            let w = self.tw("Gallery", Face::Ui) + self.px(20.);
            right -= w + gap;
            self.button(
                cv,
                Rect::new(right, y, w, fh),
                if f.gallery { "List" } else { "Gallery" },
                Act::PostLayout,
                false,
            );
        }
        let (y, right) =
            if right - left < self.px(110.) { (y + fh + gap, area.right() - pad + gap) } else { (y, right) };
        let field = Rect::new(left, y, (right - gap - left).max(0), fh);
        let typing = !f.writing && self.popup.is_none() && !self.search.as_ref().is_some_and(|s| s.focus);
        self.line_field(cv, field, &f.q, "Find a post", typing);
        self.on(field, Act::WritePost(false));
        let tags: Vec<_> = forum.available_tags.iter().map(|t| (t.clone(), f.tags.contains(&t.id), true)).collect();
        let y = self.tags_view(cv, Rect::new(field.x, y + fh + gap, area.w - 2 * pad, 0), &tags, false);
        let y = y + self.px(4.0);
        let view = Rect::new(area.x, y, area.w, (area.bottom() - y).max(0));
        f.area = view;

        let ids = self.forum_ids(&f);
        let width = area.w - 2 * pad;
        let columns = if f.gallery { ((width + gap) / (self.px(240.) + gap)).max(1) } else { 1 };
        let rows = (ids.len() as i32 + columns - 1) / columns;
        let ch = self.px(if f.gallery { 224. } else { 82. });
        let line = self.px(34.0);
        let tail = if f.more || f.busy || f.error.is_some() || ids.is_empty() { line + gap } else { 0 };
        let total = rows * (ch + gap) + tail + gap;
        f.scroll = f.scroll.min((total - view.h).max(0) as f32);
        cv.push_clip(view);
        let top = view.y - f.scroll as i32;
        let mut seen = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let (row, col) = (i as i32 / columns, i as i32 % columns);
            let edge = |col| left + (width + gap) * col / columns;
            let r = Rect::new(edge(col), top + row * (ch + gap), edge(col + 1) - edge(col) - gap, ch);
            let hit = r.intersect(&view);
            if !hit.empty() {
                seen.push(*id);
                self.card(cv, &f, &forum, *id, r, hit);
            }
        }
        let end = Rect::new(area.x + pad, top + rows * (ch + gap), area.w - 2 * pad, line);
        if !end.intersect(&view).empty() {
            if let Some(e) = f.error.clone() {
                self.txt(cv, &e, end.x, end.y + line / 2, end.w, Face::Small, c.danger);
            } else if f.busy {
                self.centre(cv, "Loading", end, Face::Ui, c.muted);
            } else if f.more {
                self.button(cv, end.intersect(&view), "Show older posts", Act::MorePosts, false);
            } else if ids.is_empty() {
                let s = if f.done.is_some() || !f.tags.is_empty() { "No posts match." } else { "No posts yet." };
                self.centre(cv, s, end, Face::Ui, c.muted);
            }
        }
        cv.clip = old;
        self.bar_beside(cv, crate::bars::Pane::Posts, view, total, f.scroll);
        self.ask_posts(&mut f, seen);
        // The first archived posts come by themselves, the rest when asked for.
        let first = !f.asked_old && !f.busy && f.done.is_none() && total - f.scroll as i32 <= view.h + ch;
        self.forum = Some(f);
        if first {
            self.fetch_posts(false);
        }
    }

    fn post_preview(&mut self, cv: &mut Canvas, r: Rect, post: &Post, rad: i32) {
        if !cv.visible(&r) {
            return;
        }
        if let Some(m) = &post.pic {
            let (w, h) = fit(m.width, m.height, r.w, r.h, self.scale);
            let pr = Rect::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w, h);
            let req = ImgReq { url: sized(&m.proxy_url, w as u32, false), w: w as u32, h: h as u32, animate: false };
            if self.pic(cv, pr, &req, rad) {
                return;
            }
        }
        let old = cv.push_clip(r);
        let col = self.theme.colors.text;
        let run = crate::text::Run { text: post.text.clone(), st: 0, span: None };
        let b = self.rich(&[run], self.theme.fonts.size, col, r.w, 0, false);
        self.fonts.draw(cv, &b.buf, r.x, r.y, col, &|_| true);
        cv.clip = old;
    }

    fn card(&mut self, cv: &mut Canvas, f: &Forum, forum: &Channel, id: Id, r: Rect, hit: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        let Some(p) = self.d.channels.get(&id).cloned() else { return };
        let hot = self.hot(&hit) && self.popup.is_none();
        let rad = self.px(t.shape.radius as f32);
        cv.boxed(r, rad, self.px(1.0), if hot { c.accent } else { c.border }, c.raised);
        // New since the last visit, or going on since it was last read.
        let mine = p.owner_id == self.d.me.id;
        let new = !mine && id > f.mark && !self.d.reads.contains_key(&id);
        let news = new || (p.member.is_some() || self.d.reads.contains_key(&id)) && self.d.fresh(id);
        if news {
            cv.fill(Rect::new(r.x, r.y, self.px(3.0), r.h), c.accent);
        }
        let first = f.posts.get(&id).and_then(|p| p.as_ref()).filter(|p| !self.d.blocked(p.author));
        let (x, mut right) = (r.x + self.px(12.0), r.right() - self.px(12.0));
        if f.gallery {
            let preview = Rect::new(x, r.y + self.px(34.), right - x, self.px(114.));
            if let Some(post) = first {
                self.post_preview(cv, preview, post, rad);
            }
        } else if let Some(m) = first.and_then(|p| p.pic.as_ref()) {
            let (w, h) = fit(m.width, m.height, self.px(104.0), r.h - self.px(16.0), self.scale);
            let pr = Rect::new(right - w, r.y + (r.h - h) / 2, w, h);
            let req = ImgReq { url: sized(&m.proxy_url, w as u32, false), w: w as u32, h: h as u32, animate: false };
            self.pic(cv, pr, &req, rad);
            right = pr.x - self.px(12.0);
        }
        let lines = if f.gallery { [17., 164., 186.] } else { [17., 41., 65.] };
        let mid = lines.map(|v| r.y + self.px(v));
        let state: Vec<&str> = [(p.pinned(), "pinned"), (p.locked(), "locked"), (p.archived(), "closed")]
            .into_iter()
            .filter_map(|(on, s)| on.then_some(s))
            .collect();
        let state = state.join(", ");
        let sw = self.tw(&state, Face::Small).min(((right - x) / 2).max(0));
        self.txt(cv, &state, right - sw, mid[0], sw + 1, Face::Small, c.accent);
        let col = if news { c.bright } else { c.text };
        self.txt(cv, &p.name, x, mid[0], right - x - sw - self.px(10.0), Face::Name, col);

        let who = first.and_then(|p| p.name.clone()).unwrap_or_else(|| self.d.user_name(p.owner_id, p.guild_id));
        let text_only = f.gallery && first.is_some_and(|p| p.pic.is_none());
        let room = if text_only { right - x } else { (right - x) / 3 };
        let nw = self.txt(cv, &who, x, mid[1], room, Face::Small, c.muted) + self.px(8.0);
        let text = first.map_or("", |p| p.text.as_str());
        if !text_only {
            self.txt(cv, text, x + nw, mid[1], right - x - nw, Face::Small, c.text);
        }

        let mut foot = format!("{}, {}", count(p.message_count), self.cfg.display.when(unix_secs(p.latest())));
        if let Some(n) = first.map(|p| p.reactions).filter(|n| *n > 0) {
            foot += &if n == 1 { ", 1 reaction".to_string() } else { format!(", {n} reactions") };
        }
        let fw = self.tw(&foot, Face::Small);
        self.txt(cv, &foot, x, mid[2], right - x, Face::Small, c.muted);
        let (mut tx, ty) = if f.gallery { (x, r.bottom() - self.px(16.)) } else { (x + fw + self.px(12.0), mid[2]) };
        let h = self.px(18.0);
        for tag in forum.available_tags.iter().filter(|t| p.applied_tags.contains(&t.id)) {
            let s = tag_label(tag);
            let w = self.tw(&s, Face::Small) + self.px(12.0);
            if tx + w > right {
                break;
            }
            let b = Rect::new(tx, ty - h / 2, w, h);
            cv.boxed(b, rad.min(h / 2), self.px(1.0), c.border, c.bg);
            self.centre(cv, &s, b, Face::Small, c.muted);
            tx += w + self.px(5.0);
        }
        self.hits.push(Hit { r: hit, act: Act::Open(id), alt: Some(Act::ChanMenu(id)) });
    }
}

/// A custom emoji is drawn as a picture beside it.
fn tag_label(t: &Tag) -> String {
    if t.emoji_id == 0 && !t.emoji_name.is_empty() {
        format!("{} {}", t.emoji_name, t.name)
    } else {
        t.name.clone()
    }
}

impl Req {
    /// Opens the thread that comes back.
    fn opening(mut self) -> Req {
        self.open = true;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEND: u64 = 1 << 11;
    const IN_THREADS: u64 = 1 << 38;

    /// Server 9 with channel 5 and forum 6. Everyone has the given permissions.
    fn data(perms: u64) -> Data {
        let mut d = Data { me: User { id: 1, ..Default::default() }, ..Default::default() };
        let mem = Mem::default();
        d.guilds.push(Guild {
            id: 9,
            owner: 2,
            name: "g".into(),
            icon: String::new(),
            roles: [(9, Role { id: 9, permissions: perms, ..Default::default() })].into(),
            emojis: vec![],
            stickers: vec![],
            members: [(1, mem)].into(),
            threads: true,
            ..Default::default()
        });
        for (id, kind) in [(5, 0), (6, 15)] {
            d.channels.insert(id, Channel { id, kind, guild_id: 9, ..Default::default() });
        }
        d
    }

    fn thread(id: Id, parent_id: Id) -> Channel {
        Channel { id, kind: 11, guild_id: 9, parent_id, last_message_id: id + 1, ..Default::default() }
    }

    fn state(archived: bool, locked: bool) -> Option<Box<ThreadMeta>> {
        Some(Box::new(ThreadMeta { archived, locked, ..Default::default() }))
    }

    #[test]
    fn only_moderators_set_slow_mode_and_archived_threads_keep_their_settings() {
        let mut d = data(IN_THREADS);
        d.channels.insert(20, Channel { owner_id: 1, ..thread(20, 5) });
        let c = &d.channels[&20];
        assert!(d.can_set_time(c, false));
        assert!(!d.can_set_time(c, true));
        let mut m = data(IN_THREADS | 1 << THREADS);
        let mut c = thread(20, 5);
        m.channels.insert(20, c.clone());
        assert!(m.can_set_time(&c, true));
        c.thread_metadata = state(true, false);
        assert!(!m.can_set_time(&c, true));
        assert!(!m.can_set_time(&c, false));
    }

    #[test]
    fn writing_in_threads_is_a_permission_of_its_own() {
        for (perms, channel, inside) in
            [(SEND, true, false), (IN_THREADS, false, true), (SEND | IN_THREADS, true, true), (0, false, false)]
        {
            let mut d = data(perms);
            d.channels.insert(20, thread(20, 5));
            assert_eq!((d.silenced(5).is_none(), d.silenced(20).is_none()), (channel, inside), "{perms:x}");
        }
        // What the channel denies, its threads deny too.
        let mut d = data(SEND | IN_THREADS);
        d.channels.insert(20, thread(20, 5));
        let deny = Overwrite { id: 9, allow: 0, deny: IN_THREADS };
        d.channels.get_mut(&5).unwrap().permission_overwrites = vec![deny];
        assert!(d.silenced(20).is_some() && d.silenced(5).is_none());
    }

    #[test]
    fn locked_threads_are_for_moderators_and_archived_ones_can_be_woken() {
        for (perms, archived, locked, open) in [
            (IN_THREADS, true, false, true),
            (IN_THREADS, false, true, false),
            (IN_THREADS | 1 << THREADS, false, true, true),
        ] {
            let mut d = data(perms | 1 << 6);
            d.channels.insert(20, Channel { thread_metadata: state(archived, locked), ..thread(20, 5) });
            assert_eq!(d.silenced(20).is_none(), open);
            assert!(!archived || !d.can_react(20));
        }
    }

    #[test]
    fn a_channel_never_opened_is_unread_since_joining() {
        let mut d = data(SEND);
        d.guilds[0].joined = 100;
        let mut last = |id| {
            d.channels.get_mut(&5).unwrap().last_message_id = id;
            d.unread(5)
        };
        assert!(!last(90) && last(101));
        d.reads.insert(5, (101, 0));
        assert!(!d.unread(5));
        // A server that is only being looked at has nothing unread.
        d.reads.clear();
        d.guilds[0].joined = Id::MAX;
        assert!(!d.unread(5));
        // Neither does a mute that ran out hide anything.
        let end = |s: &str| crate::model::Muting { end_time: s.into(), ..Default::default() };
        assert!(end("2020-01-01T00:00:00Z").over() && !end("2199-01-01T00:00:00Z").over() && !end("").over());
    }

    #[test]
    fn only_followed_threads_are_unread() {
        let mut d = data(SEND);
        d.channels.insert(20, thread(20, 5));
        assert!(d.fresh(20) && !d.unread(20));
        assert!(d.followed(9, 0).is_empty() && d.followed(9, 20).len() == 1);
        d.channels.get_mut(&20).unwrap().member = Some(ThreadMember::default());
        assert!(d.unread(20) && d.followed(9, 0).len() == 1);
        d.reads.insert(20, (21, 0));
        assert!(!d.unread(20));
        // An archived one leaves the list, a muted one stays quiet.
        let c = d.channels.get_mut(&20).unwrap();
        c.member = Some(ThreadMember { muted: true, flags: 0 });
        assert!(d.muted(20));
        d.channels.get_mut(&20).unwrap().thread_metadata = state(true, false);
        assert!(d.followed(9, 0).is_empty());
    }
}
