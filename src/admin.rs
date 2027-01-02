//! Running a server: the settings window and the moderation menus. Every
//! change is one request; what it did comes back over the gateway.

use crate::app::*;
use crate::canvas::{Canvas, Color, Rect};
use crate::haul::{Load, Spot};
use crate::maker::Sample;
use crate::model::*;
use crate::net::Ev;
use crate::view::{Face, EDGE};
use serde::Deserialize;
use serde_json::{json, Value};

pub(crate) mod access;
mod changes;
pub(crate) use changes::Change;
mod channel;
pub mod desk;
mod expressions;
pub mod invite;
pub mod kit;
pub mod make;
mod overview;
pub mod perms;
mod roles;

pub const INVITE: u8 = 0;
pub const KICK: u8 = 1;
pub const BAN: u8 = 2;
pub const ADMIN: u8 = 3;
pub const CHANNELS: u8 = 4;
pub const GUILD: u8 = 5;
pub const REACT: u8 = 6;
pub const AUDIT: u8 = 7;
pub const SEND: u8 = 11;
pub const MESSAGES: u8 = 13;
pub const ATTACH: u8 = 15;
pub const OWN_NICK: u8 = 26;
pub const NICKS: u8 = 27;
pub const ROLES: u8 = 28;
pub const EXPRESSIONS: u8 = 30;
pub const THREADS: u8 = 34;
pub const PUBLIC: u8 = 35;
pub const PRIVATE: u8 = 36;
pub const IN_THREADS: u8 = 38;
pub const TIMEOUT: u8 = 40;
/// Whoever has it needn't wait between messages.
pub const HURRY: u8 = 52;
pub const PINS: u8 = 51;

pub const PEOPLE: u8 = 54;
/// No permission at all: anyone may look.
const VIEW_ANY: u8 = 63;

/// One change to ask Fluxer for.
#[derive(Clone, Debug)]
pub struct Req {
    pub method: &'static str,
    pub path: String,
    pub body: Value,
    /// Shown when it worked. Empty when the result is plain to see.
    pub done: &'static str,
    /// The reason, for the audit log.
    pub why: String,
    /// Whether the thread that comes back is opened.
    pub open: bool,
    pub(crate) change: Option<Box<Change>>,
}

/// The server, person and role of a request that gives a role or takes it away.
fn role_given(path: &str) -> Option<(Id, Id, Id)> {
    let (guild, rest) = path.strip_prefix("/guilds/")?.split_once("/members/")?;
    let (user, role) = rest.split_once("/roles/")?;
    Some((guild.parse().ok()?, user.parse().ok()?, role.parse().ok()?))
}

pub fn req(method: &'static str, path: String, body: Value, done: &'static str) -> Req {
    Req { method, path, body, done, why: String::new(), open: false, change: None }
}

/// A question with a one-line answer that completes a request.
#[derive(Clone, Debug)]
pub struct Ask {
    pub title: String,
    pub q: String,
    pub hint: &'static str,
    field: &'static str,
    pub(crate) req: Req,
    pub(crate) pending_favorite: Option<std::sync::Arc<()>>,
}

impl Ask {
    pub(crate) fn is_favorite_edit(&self) -> bool {
        matches!(self.field, "favorite_name" | "favorite_tags")
    }

    pub(crate) fn private(&self) -> bool {
        self.field == "nickname"
    }

    pub fn jump_to_date() -> (String, Act) {
        let title = "Jump to date";
        let action = ask(
            title.into(),
            "",
            "YYYY-MM-DD, today or yesterday",
            "jump_date",
            req("", String::new(), Value::Null, ""),
        );
        (title.into(), action)
    }

    /// For the description of a file that waits to be sent. Nothing is
    /// asked of Fluxer: `path` holds which file it is.
    pub fn describe(title: String, q: String, file: u64) -> Ask {
        let req = req("", file.to_string(), Value::Null, "");
        Ask { title, q, hint: "What it shows", field: "describe", req, pending_favorite: None }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Roles,
    Role(Id),
    AsRole(Id),
    CopyAccess(Id, Id),
    /// The roles of one person.
    Person(Id),
    Channels,
    /// The settings of one channel or category.
    Channel(Id),
    ChanInvites(Id),
    /// What one role or person can do in a channel, or everyone (0).
    Access(Id, Id),
    /// Choosing whom else a channel says something about.
    AddRule(Id),
    Invites,
    Bans,
    Members,
    Emoji,
    /// Only entries of one kind, or by one person, unless 0.
    Log(u32, Id),
    /// Webhooks of one channel, or of the whole server (0).
    Webhooks(Id),
    /// Where to make a webhook (0) or move one, and the page to go back to.
    HookTo(Id, Id),
    Info,
    Choices,
    Sections,
    Follow(Id),
    Overview,
    Moderation,
    /// The server's own invite link.
    Vanity,
    /// Choosing who gets the server.
    Owner,
    Stickers,
}

pub struct Admin {
    pub guild: Id,
    pub page: Page,
    pub scroll: f32,
    /// Invites, bans or the log, which only exist on the server.
    pub rows: Option<Result<Rows, String>>,
    /// Identifies the file picker opened on this page.
    pub picking: u64,
    /// What is looked for among members or bans.
    pub q: String,
    /// Members selected for moderation and the current search filters.
    pub marked: Vec<Id>,
    pub members: crate::judge::Filters,
    /// What was changed and isn't saved yet.
    pub desk: Box<desk::Desk>,
}

impl Page {
    /// Whether it has a field to search in.
    pub fn searches(self) -> bool {
        matches!(self, Page::Members | Page::Bans)
    }

    /// The channel it is about.
    pub fn channel(self) -> Option<Id> {
        match self {
            Page::Channel(c)
            | Page::ChanInvites(c)
            | Page::Access(c, _)
            | Page::AddRule(c)
            | Page::CopyAccess(c, _)
            | Page::Follow(c) => Some(c),
            Page::Webhooks(c) | Page::HookTo(_, c) if c != 0 => Some(c),
            _ => None,
        }
    }
}

pub enum Rows {
    Invites(Vec<Invite>),
    OwnEmoji(Vec<Id>),
    Bans(Vec<Ban>),
    Log(crate::log::Log),
    People(crate::judge::People),
    Hooks(Vec<crate::webhooks::Webhook>),
    Overview(Box<crate::server::Overview>),
    Stickers(Vec<crate::server::Sticker>),
    /// A channel as Fluxer describes it.
    Channel(Box<Value>),
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Invite {
    code: String,
    inviter: Option<User>,
    channel: Channel,
    uses: u32,
    max_uses: u32,
    #[serde(deserialize_with = "nul")]
    expires_at: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Ban {
    pub user: User,
    #[serde(deserialize_with = "nul")]
    pub reason: String,
    #[serde(deserialize_with = "oid")]
    pub moderator_id: Id,
    #[serde(deserialize_with = "nul")]
    pub banned_at: String,
    #[serde(deserialize_with = "nul")]
    pub expires_at: String,
}

impl Ban {
    pub fn at(&self) -> Option<i64> {
        iso_secs(&self.banned_at)
    }
    pub fn matches(&self, q: &str) -> bool {
        let u = &self.user;
        [&u.username, &u.global_name, &self.reason].iter().any(|s| s.to_lowercase().contains(q))
            || u.id.to_string() == q
    }
}

/// What a row that is on or off looks like.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Mark {
    /// Independent of the other rows.
    #[default]
    Switch,
    /// Only one row of the list is on.
    One,
    /// Any number of rows of the list are on.
    Many,
}

/// One row of a page.
#[derive(Default)]
pub struct Line {
    pub text: String,
    /// More about it, after the text.
    pub sub: String,
    /// Explains the text, below it.
    pub hint: String,
    /// How it is now, beside what changes it.
    pub now: String,
    /// A heading over the rows that follow.
    pub head: bool,
    pub col: Option<Color>,
    /// The colour of a role, before its name.
    pub dot: Option<Color>,
    pub swatch: Vec<Color>,
    /// Shows what a theme looks like.
    pub sample: Option<Sample>,
    pub emoji: Option<Emoji>,
    /// Whose picture leads the row.
    pub face: Option<User>,
    /// Look up the picture and presence only when the row is visible.
    pub friend: Option<Id>,
    /// The picture is a sticker's.
    pub sticker: bool,
    /// Present for what is on or off, and drawn as `mark` says.
    pub on: Option<bool>,
    pub mark: Mark,
    /// Whose loudness can be set here, see `App::volume`.
    pub slide: Option<Id>,
    /// How far a bar is filled, from 0 to 1.
    pub level: Option<f32>,
    pub main: Option<Act>,
    pub acts: Vec<(&'static str, Act)>,
    /// Which of `acts` is how it is now, where they are choices.
    pub chosen: Option<usize>,
    /// How many of `acts` before and after the choices are not among them.
    pub apart: (usize, usize),
    /// Colours to choose from, and whether one is what it is now.
    pub dots: Vec<(Color, Act, bool)>,
    /// What a right click does.
    pub alt: Option<Act>,
    /// What moves when the row is dragged.
    pub load: Option<Load>,
}

/// A heading over the rows that follow.
pub fn heading(s: &str) -> Line {
    Line { text: s.into(), head: true, ..Default::default() }
}

impl Line {
    /// People, emoji and such. Their names may be cut to keep the buttons beside them.
    fn listed(&self) -> bool {
        self.face.is_some() || self.friend.is_some() || self.emoji.is_some() || self.sample.is_some()
    }
}

/// The colours of controls on a panel.
#[derive(Clone, Copy)]
pub struct Ink {
    /// Around buttons and choices.
    edge: Color,
    /// Between two rows.
    line: Color,
    /// Behind the one chosen, and behind a choice to leave it open.
    pub chosen: Color,
    pub quiet: Color,
}

/// How a row uses its room.
struct Fit {
    h: i32,
    /// The controls stand below the text.
    below: bool,
    /// Where the controls begin, and how wide they and one slider are.
    x: i32,
    wide: i32,
    bar: i32,
}

/// A page: what it says first, its buttons, its rows.
pub type Listing = (String, Vec<(&'static str, Act)>, Vec<Line>);

pub fn sure(what: String, r: Req) -> Act {
    Act::Sure(what, Box::new(r))
}

pub fn ask(title: String, q: &str, hint: &'static str, field: &'static str, req: Req) -> Act {
    Act::Ask(Box::new(Ask { title, q: q.into(), hint, field, req, pending_favorite: None }))
}

/// At equal positions the older (smaller) role ID ranks higher.
pub(crate) type Rank = (i32, std::cmp::Reverse<Id>);

impl Role {
    pub(crate) fn rank(&self) -> Rank {
        (self.position, std::cmp::Reverse(self.id))
    }
}

impl Guild {
    pub(crate) fn highest(&self, roles: &[Id]) -> Rank {
        roles.iter().filter_map(|r| self.roles.get(r)).map(Role::rank).max().unwrap_or((-1, std::cmp::Reverse(0)))
    }
}

#[derive(Debug, PartialEq)]
pub enum Silence {
    Dms,
    Locked,
    Denied,
    Timeout(i64),
}

impl Data {
    /// What this account may do in a whole server, as bits.
    pub(crate) fn powers(&self, guild: Id) -> u64 {
        let Some(g) = self.guild(guild) else { return 0 };
        if g.owner == self.me.id {
            return u64::MAX;
        }
        let mine = g.members.get(&self.me.id).map(|m| m.roles.as_slice()).unwrap_or_default();
        g.role_powers(mine)
    }

    pub fn can(&self, guild: Id, bit: u8) -> bool {
        self.powers(guild) & (1 << bit) != 0
    }

    /// What this account may do in one channel, which can differ from the rest
    /// of its server. None where that isn't known, or in a direct message.
    pub(crate) fn powers_in(&self, chan: Id) -> Option<u64> {
        let c = self.channels.get(&chan).filter(|c| c.guild_id != 0)?;
        if c.is_thread() {
            // Threads go by their channel, with a permission of their own for writing.
            let p = self.powers_in(c.parent_id)?;
            return Some(if p & (1 << IN_THREADS) != 0 { p | 1 << SEND } else { p & !(1 << SEND) });
        }
        let g = self.guild(c.guild_id)?;
        let all = self.powers(g.id);
        if all == u64::MAX {
            return Some(all);
        }
        let mine = &g.members.get(&self.me.id)?.roles;
        Some(g.resolve(all, mine, Some(self.me.id), c.permission_overwrites.iter()))
    }

    pub fn can_in(&self, chan: Id, bit: u8) -> bool {
        self.powers_in(chan).is_none_or(|p| p & (1 << bit) != 0)
    }

    pub fn can_react(&self, chan: Id) -> bool {
        let shut = |c: &Channel| c.archived() || c.locked() && !self.runs_threads(chan);
        self.quiet_until(chan) == 0 && self.can_in(chan, REACT) && !self.channels.get(&chan).is_some_and(shut)
    }

    pub fn can_attach(&self, chan: Id) -> bool {
        self.can_in(chan, ATTACH)
    }

    /// When a timeout in this channel's server ends, or 0.
    pub fn quiet_until(&self, chan: Id) -> i64 {
        let g = self.channels.get(&chan).and_then(|c| self.guild(c.guild_id));
        let t = g.and_then(|g| g.members.get(&self.me.id)).map_or(0, |m| m.quiet);
        if t > crate::now() {
            t
        } else {
            0
        }
    }

    /// Why nothing can be written in a channel, if that is so.
    pub fn silenced(&self, chan: Id) -> Option<Silence> {
        if self.dms_disabled && self.channels.get(&chan).is_some_and(|c| matches!(c.kind, 1 | 3)) {
            return Some(Silence::Dms);
        }
        match self.quiet_until(chan) {
            0 if self.channels.get(&chan).is_some_and(|c| c.locked()) && !self.runs_threads(chan) => {
                Some(Silence::Locked)
            }
            0 => (!self.can_in(chan, SEND)).then_some(Silence::Denied),
            t => Some(Silence::Timeout(t)),
        }
    }

    /// The highest role position of someone. The owner is above every role.
    pub(crate) fn rank(&self, guild: Id, user: Id) -> Rank {
        let Some(g) = self.guild(guild) else { return (-1, std::cmp::Reverse(0)) };
        if g.owner == user {
            return (i32::MAX, std::cmp::Reverse(0));
        }
        let roles = g.members.get(&user).map(|m| m.roles.as_slice()).unwrap_or_default();
        g.highest(roles)
    }

    pub fn outranks(&self, guild: Id, user: Id) -> bool {
        user != self.me.id && self.rank(guild, self.me.id) > self.rank(guild, user)
    }

    /// The settings pages this account can use.
    fn pages(&self, g: Id) -> Vec<(&'static str, Page)> {
        let own = self.guild(g).is_some_and(|g| g.features.iter().any(|f| f == "VANITY_URL"));
        [
            ("Overview", Page::Overview, GUILD),
            ("Roles", Page::Roles, ROLES),
            ("Channels", Page::Channels, CHANNELS),
            ("Moderation", Page::Moderation, GUILD),
            ("Activity log", Page::Log(0, 0), AUDIT),
            ("Emoji", Page::Emoji, EXPRESSIONS),
            ("Stickers", Page::Stickers, EXPRESSIONS),
            ("Webhooks", Page::Webhooks(0), crate::webhooks::WEBHOOKS),
            ("Members", Page::Members, KICK),
            ("Invites", Page::Invites, GUILD),
            ("Invite link", Page::Vanity, GUILD),
            ("Bans", Page::Bans, BAN),
        ]
        .into_iter()
        // Creators may edit their own emoji and stickers.
        .filter(|p| {
            self.can(g, p.2) && (own || p.1 != Page::Vanity)
                || p.1 == Page::Members && self.judges(g)
                || matches!(p.1, Page::Emoji | Page::Stickers) && self.can(g, crate::server::CREATE_EXPRESSIONS)
        })
        .map(|p| (p.0, p.1))
        .collect()
    }
}

/// A line between the groups of a menu.
pub fn gap() -> (String, Act) {
    (String::new(), Act::Block)
}

/// `#rrggbb` as a number; nothing means no colour.
pub fn colour(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    match s.len() {
        0 => Some(0),
        6 => u32::from_str_radix(s, 16).ok(),
        _ => None,
    }
}

/// A picture in the form Fluxer takes it.
pub fn data_url(file: &str, data: &[u8]) -> Result<String, String> {
    let kind = image::guess_format(data).map_err(|_| format!("{file} is not a picture nyxr knows."))?;
    Ok(format!("data:{};base64,{}", kind.to_mime_type(), crate::prefs::base64(data)))
}

impl App {
    pub fn why_silenced(&self, chan: Id) -> Option<String> {
        Some(match self.d.silenced(chan)? {
            Silence::Dms => "Direct messages are disabled here.".into(),
            Silence::Locked => "This thread is locked.".into(),
            Silence::Denied => "You can't write in this channel.".into(),
            Silence::Timeout(t) => format!("You are timed out here until {}.", self.cfg.display.full_time(t)),
        })
    }

    pub fn guild_items(&self, g: Id) -> Vec<(String, Act)> {
        let mut v = vec![("Server info and privacy".into(), Act::Admin(g, Page::Info))];
        if self.d.guild(g).is_some_and(|guild| guild.features.iter().any(|f| f == "SELF_ASSIGNABLE_ROLES_ENABLED")) {
            v.push(("Choose your roles".into(), Act::Admin(g, Page::Choices)));
        }
        if let Some(p) = self.d.pages(g).first() {
            v.push(("Server settings".into(), Act::Admin(g, p.1)));
        }
        let name = self.d.guild(g).map(|g| g.name.clone()).unwrap_or_default();
        v.extend(self.make_items(g, 0));
        v.extend(self.here_items(g));
        if self.d.can(g, OWN_NICK) {
            let nick = self.d.guild(g).and_then(|x| x.members.get(&self.d.me.id)).map(|m| m.nick.clone());
            let r = req("PATCH", format!("/guilds/{g}/members/@me"), json!({}), "Nickname changed.");
            let a = ask("My nickname here".into(), &nick.unwrap_or_default(), "Empty for none", "nick", r);
            v.push(("Change my nickname".into(), a));
        }
        if self.d.guild(g).is_some_and(|x| x.owner != self.d.me.id) {
            v.push(gap());
            let r = req("DELETE", format!("/users/@me/guilds/{g}"), json!({}), "You left the server.");
            v.push(("Leave server".into(), sure(format!("Leave {name}"), r)));
            v.push(crate::report::Target::Guild(g).item());
        }
        v
    }

    pub fn channel_items(&self, id: Id) -> Vec<(String, Act)> {
        let Some(c) = self.d.channels.get(&id) else { return vec![] };
        if c.is_thread() || c.guild_id == 0 || self.d.powers_in(id).is_none_or(|p| p & (1 << CHANNELS) == 0) {
            return self.d.age_items(c);
        }
        let mut v: Vec<(String, Act)> = Vec::new();
        if c.kind == 4 {
            v.extend(self.make_items(c.guild_id, id));
        }
        let what = if c.kind == 4 { "Category settings" } else { "Channel settings" };
        v.push((what.into(), Act::Admin(c.guild_id, Page::Channel(id))));
        if self.d.edits_access(id) {
            v.push(("Permissions".into(), Act::Admin(c.guild_id, Page::Access(id, 0))));
        }
        if c.is_forum() {
            v.push(("Tags".into(), Act::Threads(id, crate::threads::Tab::Forum)));
        }
        if c.kind != 4 && self.d.can(c.guild_id, CHANNELS) {
            v.push(("Duplicate channel".into(), Act::CopyChannel(id)));
        }
        v.extend(self.d.age_items(c));
        v.extend(self.calm_items(c));
        let r = req("DELETE", format!("/channels/{id}"), json!({}), "");
        v.push((
            if c.kind == 4 { "Delete category" } else { "Delete channel" }.into(),
            sure(format!("Delete {} for everyone", c.name), r),
        ));
        v
    }

    pub fn system_dm(&self, chan: Id) -> bool {
        self.d.channels.get(&chan).is_some_and(|c| c.kind == 1 && c.recipients.iter().any(|u| u.id == 0))
    }

    pub fn may_delete(&self, m: &Message) -> bool {
        matches!(m.kind, 0 | 6 | 7 | 12 | 18 | 19 | 27..=31 | 46)
            && !self.system_dm(m.channel_id)
            && (m.author.id == self.d.me.id
                || self.guild_of(m.channel_id) != 0 && self.d.can_in(m.channel_id, MESSAGES))
    }

    pub fn may_react(&self, m: &Message) -> bool {
        !matches!(m.kind, 21 | 99)
            && !self.system_dm(m.channel_id)
            && !self.d.blocked(m.author.id)
            && self.d.can_react(m.channel_id)
    }

    pub fn message_items(&self, m: &Message) -> Vec<(String, Act)> {
        let mut v = Vec::new();
        if matches!(m.kind, 0 | 19) && self.may_delete(m) && (m.previews_hidden() || !m.embeds.is_empty()) {
            let label = if m.previews_hidden() { "Show link previews" } else { "Hide link previews" };
            let path = format!("/channels/{}/messages/{}", m.channel_id, m.id);
            let body = json!({"flags": m.flags ^ SUPPRESS_EMBEDS});
            v.push((label.into(), Act::Do(Box::new(req("PATCH", path, body, "")))));
        }
        if !self.system_dm(m.channel_id) && self.d.can_in(m.channel_id, PINS) {
            let path = format!("/channels/{}/pins/{}", m.channel_id, m.id);
            v.push(if m.pinned {
                ("Unpin message".into(), Act::Do(Box::new(req("DELETE", path, Value::Null, "Unpinned."))))
            } else {
                ("Pin message".into(), Act::Do(Box::new(req("PUT", path, Value::Null, "Pinned."))))
            });
        }
        v
    }

    /// What can be done with someone in one server, which need not be that of the open chat.
    pub fn person_items(&self, u: Id, g: Id) -> Vec<(String, Act)> {
        let me = u == self.d.me.id;
        let here = g == self.guild_of(self.chan);
        let mut v: Vec<(String, Act)> = vec![("View profile".into(), Act::FullProfile(u))];
        if self.can_message(u) {
            v.push(("Message".into(), Act::Message(u)));
        }
        if !me {
            v.push(("Edit note".into(), Act::EditNote(u)));
        }
        let (nick, bond): (Vec<_>, Vec<_>) = self.bond_items(u).into_iter().partition(|(s, _)| s == "Friend nickname");
        v.extend(nick);
        v.push(gap());
        if here || self.voice.call.as_ref().is_some_and(|c| c.guild == g) {
            v.extend(self.voice_items(u));
        }
        v.push(gap());
        v.extend(bond);
        if here {
            v.extend(self.d.group_person_items(self.chan, u));
        }
        let name = self.d.user_name(u, g);
        let above = g != 0 && self.d.outranks(g, u);
        v.push(gap());
        // The mod view is about the open server.
        if here && self.d.moderates(g) {
            v.push(("Open in the mod view".into(), Act::Mod(crate::modview::Do::Show(u, 0))));
            v.extend(self.mod_items(u));
        }
        v.push(gap());
        if above && self.d.can(g, NICKS) {
            let path = format!("/guilds/{g}/members/{u}");
            let place = self.d.guild(g).map_or("", |g| &g.name);
            let nick = self.d.guild(g).and_then(|x| x.members.get(&u)).map(|m| m.nick.clone()).unwrap_or_default();
            let r = req("PATCH", path, json!({}), "Nickname changed.");
            v.push((
                "Change nickname".into(),
                ask(format!("Nickname of {name} in {place}"), &nick, "Empty for none", "nick", r),
            ));
        }
        // Only the role has to be below ours, not the person who has it.
        if g != 0 && self.d.can(g, ROLES) {
            v.push(("Roles".into(), Act::Admin(g, Page::Person(u))));
        }
        v.extend(self.deed_items(g, u));
        v.push(gap());
        if !me {
            v.push(crate::report::Target::User(u, g).item());
        }
        v.push(gap());
        if let Some(known) = self.d.users.get(&u) {
            v.push(("Copy username".into(), Act::CopyText(self.handle_of(known))));
        }
        v.push(("Copy user ID".into(), Act::CopyText(u.to_string())));
        crate::view::menu::arranged(v)
    }

    /// A confirmation can cover the page whose target just disappeared.
    pub(crate) fn dismiss_missing_targets(&mut self) {
        let known: std::collections::HashSet<Id> = match self.window_ref() {
            Some(a) => a.desk.channels().filter(|c| self.d.channels.contains_key(c)).collect(),
            None => Default::default(),
        };
        if let Some(a) = self.window() {
            for c in a.desk.channels().filter(|c| !known.contains(c)).collect::<Vec<_>>() {
                a.desk.forget(desk::Of::Channel(c));
            }
        }
        // What else waits to be saved stays.
        let lost = |a: &&Admin| {
            a.desk.dirty()
                && self.d.guild(a.guild).is_some()
                && a.page.channel().is_some_and(|c| !self.d.channels.contains_key(&c))
        };
        if let Some(guild) = self.window_ref().filter(lost).map(|a| a.guild) {
            return self.admin(guild, Page::Channels);
        }
        let gone = |p: &Popup| match p {
            Popup::Admin(a) => {
                self.d.guild(a.guild).is_none() || a.page.channel().is_some_and(|c| !self.d.channels.contains_key(&c))
            }
            Popup::Make(m) => self.d.guild(m.guild).is_none(),
            Popup::Gate(c, ..) => !self.d.channels.contains_key(c),
            Popup::Invite(f) => !self.d.channels.contains_key(&f.channel),
            Popup::Case(c) => self.d.guild(c.guild).is_none(),
            _ => false,
        };
        if self.under.as_deref().is_some_and(gone) {
            (self.popup, self.under) = (None, None);
        } else if self.popup.as_ref().is_some_and(gone) {
            self.popup = self.under.take().map(|p| *p);
        }
    }

    /// Opens a settings page, fetching what only the server knows.
    pub fn admin(&mut self, guild: Id, page: Page) {
        let same = matches!(&self.popup, Some(Popup::Admin(a)) if a.guild == guild && a.page == page);
        if same && matches!(&self.popup, Some(Popup::Admin(a)) if a.editing_section()) {
            return;
        }
        if !same {
            // What waits to be saved stays, also when a menu led here.
            let old = self.popup.take().filter(Popup::stays).or(self.under.take().map(|p| *p));
            let mut desk = match old {
                Some(Popup::Admin(a)) if a.guild == guild => {
                    let mut desk = a.desk;
                    desk.turn(a.page, page);
                    desk
                }
                _ => Default::default(),
            };
            desk.warned = false;
            self.under = None;
            self.popup = Some(Popup::Admin(Admin {
                guild,
                page,
                scroll: 0.0,
                rows: None,
                picking: 0,
                q: String::new(),
                marked: vec![],
                members: Default::default(),
                desk,
            }));
        }
        self.desk_load(guild, page);
        let bans = match page {
            Page::Bans => true,
            Page::Invites | Page::ChanInvites(_) => false,
            Page::Log(..) => return self.fetch_log(guild, false),
            Page::Members => return self.fetch_people(guild, false),
            Page::Webhooks(c) => return self.fetch_hooks(guild, c, page),
            Page::Info | Page::Choices | Page::Sections | Page::Overview | Page::Moderation | Page::Vanity => {
                return self.fetch_overview(guild, page)
            }
            Page::Emoji => return self.own_emoji(guild),
            Page::Stickers => return self.fetch_stickers(guild, page),
            Page::Person(u) => return self.ask_member(guild, u),
            _ => return,
        };
        self.net.side(move |h| {
            let rows = match page {
                _ if bans => h.get(&format!("/guilds/{guild}/bans")).map(Rows::Bans),
                Page::ChanInvites(c) => h.get(&format!("/channels/{c}/invites")).map(Rows::Invites),
                _ => h.get(&format!("/guilds/{guild}/invites")).map(Rows::Invites),
            };
            Some(Ev::AdminRows { guild, page, rows })
        });
    }

    /// Puts a question on top of what is open.
    pub fn over(&mut self, p: Popup) {
        let old = self.popup.take();
        if old.as_ref().is_some_and(Popup::stays) {
            self.under = old.map(Box::new);
        }
        self.popup = Some(p);
    }

    pub(crate) fn admin_page(&self) -> Option<(Id, Page)> {
        // A menu closes before its action runs. Its page is still underneath.
        match self.popup.as_ref().or(self.under.as_deref()) {
            Some(Popup::Admin(a)) => Some((a.guild, a.page)),
            _ => None,
        }
    }

    pub fn request(&mut self, mut r: Req) {
        // Questions are answered now; a settings page stays.
        if !self.popup.as_ref().is_some_and(Popup::stays) {
            self.popup = self.under.take().map(|p| *p);
        }
        let page = self.admin_page();
        let (from, tx) = (self.chan, self.net.tx.clone());
        if let Some(change) = r.change.take() {
            let Change::Channel { chan, who, .. } = *change;
            let guild = self.guild_of(chan);
            return self.net.job(move |h| {
                let res = change.send(r, h);
                if res.is_ok() {
                    tx(Ev::Desk(guild, Box::new(desk::News::Ruled(chan, who))));
                }
                Some(Ev::Done(page, res))
            });
        }
        self.net.side(move |h| {
            let body = (!r.body.is_null()).then_some(r.body);
            let res = h.call(r.method, &r.path, body);
            if let (Ok(_), Some((guild, user, role))) = (&res, role_given(&r.path)) {
                let on = r.method == "PUT";
                tx(Ev::Desk(guild, Box::new(desk::News::Gave(role, user, on))));
            }
            if let (true, Ok(c)) = (r.open, res.as_ref().map(|b| serde_json::from_slice(b).unwrap_or_default())) {
                return Some(Ev::Fetched(Box::new(c), 0, from));
            }
            Some(Ev::Done(page, res.map(|_| r.done)))
        });
    }

    pub fn done(&mut self, page: Option<(Id, Page)>, r: Result<&'static str, String>) {
        match r {
            Ok(s) if !s.is_empty() => self.say(s),
            Ok(_) => {}
            Err(e) => self.say(e),
        }
        if let Some((g, mut p)) = page.filter(|p| Some(*p) == self.admin_page()) {
            // A channel has been chosen: back to the list it was chosen for.
            if let Page::HookTo(_, back) = p {
                p = Page::Webhooks(back);
            } else if let Page::CopyAccess(c, role) = p {
                p = Page::Access(c, role);
            }
            self.admin(g, p);
        }
        self.all();
    }

    pub fn answer(&mut self) {
        let Some(Popup::Ask(a)) = &self.popup else { return };
        let q = a.q.trim();
        let mut r = a.req.clone();
        if a.is_favorite_edit() {
            return self.favorite_answer(a.field, r, a.q.clone());
        }
        if a.field.starts_with("section_") {
            return self.section_answer(a.field, r.path.parse().unwrap_or_default(), q.to_string());
        }
        if a.field == "jump_date" {
            const FORMAT: &str = "Write a date as 2026-12-31, today or yesterday.";
            const EMPTY: &str = "No messages on that date.";
            let Some((start, end)) = crate::find::day(&q.to_lowercase()) else {
                return self.say(FORMAT);
            };
            if start > crate::now() || first_id(end) == 0 {
                return self.say(EMPTY);
            }
            if self.toast.as_ref().is_some_and(|(s, _)| matches!(s.as_str(), FORMAT | EMPTY)) {
                self.toast = None;
            }
            self.popup = None;
            self.load(crate::net::At::Day(first_id(start), first_id(end)));
            return self.all();
        }
        if a.field == "filename" {
            return self.rename_file(r.path.parse().unwrap_or(0), q.to_string());
        }
        if let Err(e) = expressions::check_name(a.field, q) {
            return self.say(e);
        }
        if a.field == "describe" {
            let (file, text) = (r.path.parse().unwrap_or(0), q.to_string());
            self.popup = None;
            self.describe(file, &text);
            return self.all();
        }
        if a.field == "folder" {
            let (k, name) = (r.path.parse().unwrap_or(0), q.to_string());
            self.popup = None;
            self.rename_folder(k, name);
            return self.all();
        }
        if a.field == "ban" {
            let (g, q) = (r.path.parse().unwrap_or(0), q.to_string());
            return self.ban_by_id(g, &q);
        }
        if a.field == "handle" && !q.is_empty() {
            r.body = crate::friends::handle(q);
            self.request(r);
            return self.all();
        }
        if a.field == "theme" {
            let new = q.to_string();
            return self.rename_theme(&r.path, &new);
        }
        let v = match a.field {
            "nick" | "nickname" | "topic" | "note" | "description" if q.is_empty() => Value::Null,
            "tags" => json!(crate::server::tags(q)),
            "custom_status" => CustomStatus { text: q.into(), ..self.d.set.custom_status.clone() }.patch(),
            _ if q.is_empty() => return,
            _ => json!(q),
        };
        let field = match a.field {
            "emoji_name" | "sticker_name" => "name",
            key => key,
        };
        if r.method == "PATCH" && r.path.contains("/stickers/") {
            if field == "description" && q.encode_utf16().count() > 500 {
                return self.say("Shorten the description to 500 characters.");
            }
            return self.edit_sticker(r, field, v);
        }
        r.body[field] = v;
        self.request(r);
        self.all();
    }

    // ---- drawing ----

    fn lines(&self, a: &Admin) -> Listing {
        let g = a.guild;
        let Some(guild) = self.d.guild(g) else { return (String::new(), vec![], vec![]) };
        let allowed = match a.page {
            Page::Person(_) => self.d.can(g, ROLES),
            Page::Invites => self.d.can(g, GUILD),
            Page::Members => self.d.judges(g),
            Page::Log(..) => self.d.can(g, AUDIT),
            Page::Bans => self.d.can(g, BAN),
            _ => true,
        };
        if !allowed {
            return ("You no longer have access to this page.".into(), vec![], vec![]);
        }
        let rank = self.d.rank(g, self.d.me.id);
        let mut roles: Vec<&Role> = guild.roles.values().collect();
        roles.sort_by_key(|r| (r.id == g, -r.position, r.id));
        let tint = |r: &Role| (r.color != 0).then(|| self.theme.readable(r.color));
        match a.page {
            Page::Person(u) => {
                let Some(has) = guild.members.get(&u).map(|m| m.roles.as_slice()) else {
                    return (format!("Finding the roles of {}...", self.d.user_name(u, g)), vec![], vec![]);
                };
                let rows = roles.iter().filter(|r| r.id != g).map(|r| {
                    let on = has.contains(&r.id);
                    let path = format!("/guilds/{g}/members/{u}/roles/{}", r.id);
                    let act = if on {
                        let what = format!("Remove {} from {}?", r.name, self.d.user_name(u, g));
                        sure(what, req("DELETE", path, Value::Null, ""))
                    } else {
                        Act::Do(Box::new(req("PUT", path, Value::Null, "")))
                    };
                    Line {
                        text: r.name.clone(),
                        col: tint(r),
                        on: Some(on),
                        mark: Mark::Many,
                        main: (r.rank() < rank && !r.managed).then_some(act),
                        ..Default::default()
                    }
                });
                (format!("Roles of {}", self.d.user_name(u, g)), vec![], rows.collect())
            }
            Page::AsRole(id) => self.as_role(guild, id),
            Page::CopyAccess(chan, who) => self.copy_access(guild, chan, who),
            Page::Webhooks(chan) => self.hook_lines(a, chan),
            Page::HookTo(hook, back) => self.hook_targets(g, hook, back),
            Page::Info => self.server_info(a),
            Page::Choices => self.choice_lines(a, guild),
            Page::Sections => self.section_lines(a, guild),
            Page::Follow(id) => self.follow_lines(id),
            Page::ChanInvites(c) => self.channel_invites(a, c),
            Page::Stickers => self.sticker_lines(a),
            Page::Log(kind, by) => self.log_page(a, kind, by),
            Page::Emoji => self.emoji_lines(a, guild),
            Page::Members => self.people_lines(a),
            Page::Bans => self.ban_lines(a),
            Page::Invites => {
                let mut top = Vec::new();
                if let Some(c) = self.invite_channel(g) {
                    top.push(("New invite", Act::Invite(c)));
                }
                let rows: Vec<Line> = match &a.rows {
                    None => return ("Loading".into(), top, vec![]),
                    Some(Err(e)) => return (e.clone(), top, vec![]),
                    Some(Ok(Rows::Invites(v))) => v.iter().map(|i| self.invite_line(i)).collect(),
                    Some(Ok(_)) => vec![],
                };
                let note = if rows.is_empty() { "There are no invites.".into() } else { String::new() };
                let mut all = vec![self.feature_line(
                    a,
                    "INVITES_DISABLED",
                    "Pause invites",
                    "Nobody can join through a link until this is off again.",
                )];
                all.extend(rows);
                (note, top, all)
            }
            // The others are made of more than rows.
            _ => (String::new(), vec![], vec![]),
        }
    }

    /// A switch over a list, for something the server has or hasn't.
    pub(crate) fn feature_line(&self, a: &Admin, feature: &str, text: &str, hint: &str) -> Line {
        let key = format!("feature:{feature}");
        let on = self.flag_value(a, desk::Of::Server, &key);
        Line {
            text: text.into(),
            hint: hint.into(),
            on: Some(on),
            main: self.d.can(a.guild, GUILD).then(|| Act::Desk(desk::Do::Set(desk::Of::Server, key, json!(!on)))),
            ..Default::default()
        }
    }

    pub(crate) fn invite_line(&self, i: &Invite) -> Line {
        let mut sub = if i.channel.kind == 3 {
            format!("Used {}", i.uses)
        } else {
            format!("#{}, used {}", i.channel.name, i.uses)
        };
        if i.max_uses > 0 {
            sub += &format!(" of {}", i.max_uses);
        }
        if let Some(u) = &i.inviter {
            sub += &format!(", by {}", if i.channel.kind == 3 { self.d.direct_name(u) } else { u.display() });
        }
        if let Some(t) = iso_secs(&i.expires_at) {
            sub += &format!(", until {}", self.cfg.display.full_time(t));
        }
        let link = format!("{}/{}", self.net.http.invite, i.code);
        let hide = self.cfg.streamer;
        let code = if hide { "Hidden invite" } else { &i.code };
        let del = sure(format!("Revoke {code}"), req("DELETE", format!("/invites/{}", i.code), Value::Null, ""));
        let mut acts = vec![("Revoke", del)];
        if !hide {
            acts.insert(0, ("Copy", Act::CopyText(link)));
        }
        Line { text: code.into(), sub, acts, ..Default::default() }
    }

    /// A settings window: a title, tabs, and the space for what they show. Many
    /// tabs stand below each other on the left, where there is room for that. A
    /// tab that does nothing is a heading over those that follow.
    pub fn shell(&mut self, cv: &mut Canvas, title: &str, tabs: Vec<(&str, Act, bool)>) -> Rect {
        let t = self.theme.clone();
        let c = &t.colors;
        let pad = self.px(EDGE);
        self.strip = Rect::default();
        let caption = |act: &Act| matches!(act, Act::Block);
        let caps = tabs.iter().filter(|t| caption(&t.1)).count() as i32;
        let pages = tabs.len() as i32 - caps;
        let many = pages > 5 && self.size.0 >= self.px(660.0);
        let most = if many { (1000.0, 800.0) } else { (820.0, 680.0) };
        let (w, h) = (self.px(most.0).min(self.size.0 - 2 * pad), self.px(most.1).min(self.size.1 - 2 * pad));
        if self.touch.on && (!many || h < self.px(610.)) {
            return self.phone_shell(cv, title, tabs);
        }
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 2, w, h);
        self.panel(cv, r);
        let close = Rect::new(r.right() - pad - self.px(28.0), r.y + self.px(12.0), self.px(28.0), self.px(28.0));
        let (top, th) = (self.px(48.0), self.px(30.0));
        // A lower window moves them closer, then leaves the headings out.
        let step = [(36.0, 34.0), (32.0, 28.0), (32.0, 0.0)]
            .map(|(row, cap)| (self.px(row), self.px(cap)))
            .into_iter()
            .find(|(row, cap)| top + pages * row + caps * cap <= h - pad / 2);
        if let Some((row, cap)) = step.filter(|_| many) {
            let side = self.px(188.0);
            let line = self.px(t.shape.border.max(1) as f32);
            cv.fill(Rect::new(r.x + side, r.y + line, self.px(1.0), r.h - 2 * line), c.border);
            self.txt(cv, title, r.x + pad, r.y + self.px(26.0), side - pad - self.px(8.0), Face::Name, c.bright);
            let gap = self.px(8.0);
            let mut y = r.y + top;
            for (s, act, on) in tabs {
                if caption(&act) {
                    if cap > 0 {
                        self.txt(cv, s, r.x + pad, y + cap - self.px(12.0), side - 2 * pad, Face::Small, c.muted);
                    }
                    y += cap;
                    continue;
                }
                let b = Rect::new(r.x + gap, y + (row - th) / 2, side - 2 * gap, th);
                y += row;
                let hot = self.hot(&b);
                if on || hot {
                    cv.rrect(b, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
                }
                let col = match (on, hot) {
                    (true, _) => c.selected_text,
                    (_, true) => c.bright,
                    _ => c.text,
                };
                self.txt(cv, s, b.x + gap, b.y + th / 2, b.w - self.px(12.0), Face::Ui, col);
                self.on(b, act);
            }
            self.cross(cv, close, Act::Close);
            let inner = self.px(24.0);
            let (x, y) = (r.x + side + inner, r.y + self.px(50.0));
            // Beside the cross there is room for a search field or a few buttons.
            self.strip = Rect::new(x, r.y + self.px(9.0), close.x - inner / 2 - x, self.px(34.0));
            return Rect::new(x, y, r.right() - inner - x, r.bottom() - y - pad / 2);
        }
        self.cross(cv, close, Act::Close);
        let mut room = close.x - pad - r.x - pad;
        let bare = tabs.is_empty();
        let mut x = r.x + pad;
        let mut y = r.y + self.px(48.0);
        // A short settings window needs space for the page itself.
        let mut places = Vec::new();
        for &(s, _, _) in tabs.iter().filter(|t| !caption(&t.1)) {
            let tw = (self.tw(s, Face::Ui) + self.px(24.0)).min(w - 2 * pad);
            if x + tw > r.right() - pad && x > r.x + pad {
                x = r.x + pad;
                y += self.px(34.0);
            }
            places.push(Rect::new(x, y, tw, self.px(30.0)));
            x += tw + self.px(4.0);
        }
        let settings = tabs.iter().any(|t| matches!(t.1, Act::Settings(_) | Act::Admin(..)));
        let menu = settings && (y > r.y + self.px(48.0) || y > r.bottom() - self.px(144.0));
        if menu {
            // In the row of the title, so that the page starts right below it.
            y = r.y + self.px(48.0);
            let name = tabs.iter().find(|t| t.2).map_or("Pages", |t| t.0).to_string();
            let menu = tabs.into_iter().map(|(s, a, _)| if caption(&a) { gap() } else { (s.to_string(), a) }).collect();
            let act = Act::More(menu);
            let tw = self.framed_width(&name, &act).min(room);
            let long = (self.tw(title, Face::Name) + pad).min(room - tw);
            let ink = self.ink();
            self.framed(cv, Rect::new(r.x + pad + long, r.y + self.px(11.0), tw, self.px(30.0)), None, &name, act, ink);
            room = long - pad / 2;
        } else {
            let tabs = tabs.into_iter().filter(|t| !caption(&t.1));
            for ((s, act, on), b) in tabs.zip(places) {
                self.tab(cv, b, s, act, on);
            }
        }
        self.txt(cv, title, r.x + pad, r.y + self.px(26.0), room, Face::Name, c.bright);
        if !bare && !menu {
            y += self.px(38.0);
        }
        self.rule(cv, r.x + pad, y, w - 2 * pad);
        y += self.px(8.0);
        Rect::new(r.x + pad, y, w - 2 * pad, r.bottom() - y - pad / 2)
    }

    /// The same on a small screen: the way back, the title, and the pages in one menu.
    fn phone_shell(&mut self, cv: &mut Canvas, title: &str, tabs: Vec<(&str, Act, bool)>) -> Rect {
        let r = self.full_panel(cv);
        let (pad, side, hh) = (self.px(EDGE), self.px(44.0), self.px(56.0));
        let back = Rect::new(self.px(4.0), (hh - side) / 2, side, side);
        self.sign_button(cv, back, crate::icons::Sign::Back, Act::Close);
        let x = back.right() + self.px(4.0);
        let mut right = r.right() - pad;
        let mut y = hh;
        let few = tabs.len() <= 3;
        if !tabs.is_empty() && !few {
            let name = tabs.iter().find(|t| t.2).map_or("Pages", |t| t.0).to_string();
            let menu = |(s, a, _): (&str, Act, bool)| match a {
                Act::Block => gap(),
                a => (s.to_string(), a),
            };
            let act = Act::More(tabs.iter().cloned().map(menu).collect());
            let w = self.framed_width(&name, &act).min((right - x) * 2 / 3);
            let (h, ink) = (self.target_height(38.0), self.ink());
            right -= w;
            self.framed(cv, Rect::new(right, (hh - h) / 2, w, h), None, &name, act, ink);
            right -= self.px(8.0);
        }
        self.txt(cv, title, x, hh / 2, right - x, Face::Name, self.theme.colors.bright);
        if few && !tabs.is_empty() {
            let (w, h) = ((r.w - 2 * pad) / tabs.len() as i32, self.target_height(40.0));
            for (i, (s, act, on)) in tabs.into_iter().enumerate() {
                self.tab(cv, Rect::new(pad + i as i32 * w, y, w, h), s, act, on);
            }
            y += h + self.px(8.0);
        }
        self.rule(cv, 0, y, r.w);
        y += self.px(8.0);
        Rect::new(pad, y, r.w - 2 * pad, r.bottom() - y - pad / 2)
    }

    pub fn tab(&mut self, cv: &mut Canvas, r: Rect, s: &str, act: Act, on: bool) {
        let t = self.theme.clone();
        if on {
            cv.rrect(r, self.px(t.shape.radius as f32), t.colors.selected);
            self.centre(cv, s, r, Face::Ui, t.colors.selected_text);
            self.on(r, act);
        } else {
            self.button(cv, r, s, act, false);
        }
    }

    /// Where a page has its search field. Without room beside the cross it takes some of the page.
    pub fn field_place(&mut self, area: &mut Rect) -> Rect {
        let strip = std::mem::take(&mut self.strip);
        if !strip.empty() {
            return strip;
        }
        let r = Rect { h: self.target_height(36.0), ..*area };
        let used = r.h + self.px(8.0);
        area.y += used;
        area.h -= used;
        r
    }

    pub fn ink(&self) -> Ink {
        use crate::tint::{mix, over, readable};
        let t = &self.theme;
        let c = &t.colors;
        let bg = if t.shape.rule == crate::theme::Rule::Double { c.bg } else { c.raised };
        let edge = readable(over(bg, c.border), &[bg], 1.6);
        // Like a switch that is on. What a theme marks its lists with is often too faint for this.
        let strong = |col| readable(over(bg, col), &[bg], 3.0);
        Ink { edge, line: mix(bg, edge, 0.45), chosen: strong(c.accent), quiet: strong(edge) }
    }

    /// Whether a button opens a list to choose from. Questions about what is lost are not that.
    fn opens_menu(act: &Act) -> bool {
        use crate::{judge, maker, me::connections, order};
        match act {
            Act::More(_) | Act::PersonMenu(..) | Act::ServerAlerts(_) | Act::Silence(..) | Act::StatusTime(_) => true,
            Act::Order(d) => matches!(d, order::Do::Channel(_) | order::Do::Role(..)),
            Act::Judge(d) => matches!(d, judge::Do::Roles | judge::Do::Kinds(..) | judge::Do::Slow(_)),
            Act::Make(d) => matches!(d, maker::Do::ChoosePair(_)),
            Act::LinkAccount(d) => matches!(d, connections::Action::Who(_)),
            _ => false,
        }
    }

    /// How wide an outlined button is. One that opens a menu has an arrow.
    pub fn framed_width(&mut self, s: &str, act: &Act) -> i32 {
        let arrow = if Self::opens_menu(act) { 14.0 } else { 0.0 };
        self.tw(s, Face::Ui) + self.px(24.0 + arrow)
    }

    /// An outlined button. Only what lies in `view` can be clicked.
    pub fn framed(&mut self, cv: &mut Canvas, r: Rect, view: Option<&Rect>, s: &str, act: Act, ink: Ink) {
        let t = self.theme.clone();
        let c = &t.colors;
        let seen = view.map_or(r, |v| r.intersect(v));
        let hot = self.hot(&seen);
        let rad = self.px(t.shape.radius as f32).min(r.h / 2);
        if hot {
            cv.rrect(r, rad, c.hover);
        }
        cv.outline(r, rad, self.px(1.0), ink.edge);
        let danger = matches!(act, Act::Sure(..) | Act::GiveServer(..) | Act::Make(crate::maker::Do::Delete(..)));
        let col = match (danger, hot) {
            (true, _) => c.danger,
            (_, true) => c.bright,
            _ => c.text,
        };
        let mut text = r;
        if Self::opens_menu(&act) {
            text.w -= self.px(14.0);
            self.arrow(cv, r.right() - self.px(16.0), r.y + r.h / 2, true, col);
        }
        self.centre(cv, s, text, Face::Ui, col);
        self.on(seen, act);
    }

    /// A small arrow with its middle at `x`, `y`: a menu opens below, or another page follows.
    fn arrow(&mut self, cv: &mut Canvas, x: i32, y: i32, down: bool, col: Color) {
        let n = self.px(4.0);
        for i in 0..n {
            let long = 2 * (n - i) - 1;
            let r = if down {
                Rect::new(x - long / 2, y - n / 2 + i, long, 1)
            } else {
                Rect::new(x - n / 2 + i, y - long / 2, 1, long)
            };
            cv.fill(r, col);
        }
    }

    /// A switch, or the mark of one row in a list.
    fn mark_box(&mut self, cv: &mut Canvas, r: Rect, mark: Mark, on: bool, live: bool, ink: Ink) {
        let t = self.theme.clone();
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32);
        let one = self.px(1.0);
        let full = if live { c.accent } else { c.faint };
        if mark == Mark::Switch {
            let rad = rad.min(r.h / 2);
            let gap = self.px(3.0);
            let side = r.h - 2 * gap;
            if on {
                cv.rrect(r, rad, full);
            } else {
                cv.boxed(r, rad, one, if live { c.faint } else { ink.edge }, c.bg);
            }
            let x = if on { r.right() - gap - side } else { r.x + gap };
            let knob = match (on, live) {
                (true, true) => c.on_accent,
                (true, false) => c.raised,
                (false, true) => c.muted,
                _ => c.faint,
            };
            cv.rrect(Rect::new(x, r.y + gap, side, side), (rad - gap).max(0), knob);
            return;
        }
        let rad = if mark == Mark::One { r.h / 2 } else { rad.min(self.px(4.0)) };
        let edge = match (on, live) {
            (true, _) => full,
            (_, true) => c.faint,
            _ => ink.edge,
        };
        cv.boxed(r, rad, one, edge, c.bg);
        if on {
            let dot = r.inset(self.px(4.0));
            cv.rrect(dot, if mark == Mark::One { dot.h / 2 } else { (rad - self.px(2.0)).max(0) }, full);
        }
    }

    /// How a row uses the width it has. Choices that need more than that become a menu, and
    /// buttons go into one.
    fn fit(&mut self, l: &mut Line, area: Rect) -> Fit {
        let (gap, pad) = (self.px(6.0), self.px(EDGE));
        let mut h = self.px(if self.touch.on { 48.0 } else { 38.0 });
        if l.head {
            return Fit { h: self.px(48.0), below: false, x: area.x, wide: 0, bar: 0 };
        }
        if matches!(l.sample, Some(Sample::Row(..))) {
            return Fit { h: self.px(68.0), below: false, x: area.x, wide: 0, bar: 0 };
        }
        if !l.hint.is_empty() {
            h += self.px(16.0);
        }
        // What stands before the text.
        let mut lead = 0;
        if l.on.is_some() && l.mark != Mark::Switch {
            lead += self.px(28.0);
        }
        if l.emoji.is_some() || l.face.is_some() || l.friend.is_some() {
            lead += self.px(34.0);
        }
        if l.dot.is_some() {
            lead += self.px(22.0);
        }
        if matches!(l.sample, Some(Sample::Own(_))) {
            lead += self.px(104.0);
        }
        let room = area.w - lead;
        let mut wide = 0;
        if l.on.is_some() && l.mark == Mark::Switch {
            wide += self.px(34.0) + gap;
        }
        if !l.swatch.is_empty() {
            wide += l.swatch.len() as i32 * self.px(16.0) + gap;
        }
        wide += l.dots.len() as i32 * self.px(24.0);
        let mut bar = 0;
        if l.slide.is_some() || l.level.is_some() {
            bar = self.px(220.0);
            wide += bar + if l.acts.is_empty() { gap } else { 2 * gap };
        }
        wide += self.fold(l, room - wide);
        if !l.now.is_empty() {
            wide += (self.tw(&l.now, Face::Ui) + pad).min((room - wide).max(self.px(60.0)));
        }
        let mut short = false;
        if bar > 0 {
            // A slider yields to its name, or gets the whole width below it.
            let others = wide - bar;
            let free = room - others - pad - self.tw(&l.text, Face::Ui);
            short = free < self.px(170.0);
            bar = if short { (room - others + gap).max(self.px(90.0)) } else { bar.min(free) };
            wide = others + bar;
        }
        let free = room - wide - pad;
        // Measuring every name of a long list would push out what else was measured.
        let most = if l.listed() { self.px(130.0) } else { room * 7 / 10 };
        let below = if matches!(l.acts.last(), Some((_, Act::Rebind(_)))) {
            free < self.tw(&l.text, Face::Ui) + pad + self.tw(&l.sub, Face::Ui)
        } else {
            short || wide > 0 && free < most && free < self.tw(&l.text, Face::Ui)
        };
        if below {
            h += self.px(if self.touch.on { 48. } else { 34. });
        }
        if self.touch.on {
            let width = room - if below { 0 } else { wide } - pad;
            h += (self.para_h(&l.text, width, Face::Ui) - self.para_h("M", width, Face::Ui)).max(0);
            h += (self.para_h(&l.hint, width, Face::Small) - self.para_h("M", width, Face::Small)).max(0);
        }
        Fit { h, below, x: area.x + lead, wide, bar }
    }

    /// Makes `acts` fit into some width, and returns how much of it they use.
    fn fold(&mut self, l: &mut Line, room: i32) -> i32 {
        if l.acts.is_empty() {
            return 0;
        }
        let gap = self.px(6.0);
        let mut wide = self.acts_width(l);
        if wide > room {
            if let Some(i) = l.chosen.take() {
                let (first, end) = (l.apart.0, l.acts.len() - l.apart.1);
                let name = l.acts.get(i).filter(|_| (first..end).contains(&i)).map_or("Choose", |a| a.0);
                let menu = l.acts.drain(first..end).map(|(s, a)| (s.to_string(), a)).collect();
                l.acts.insert(first, (name, Act::More(menu)));
                l.apart = (0, 0);
                wide = self.acts_width(l);
            }
        }
        if wide > room && l.acts.len() > 1 {
            let mut left = room - self.framed_width("More", &Act::More(vec![])) - gap;
            let mut keep = 0;
            while keep < l.acts.len() {
                left -= self.framed_width(l.acts[keep].0, &l.acts[keep].1) + gap;
                if left < 0 {
                    break;
                }
                keep += 1;
            }
            let menu = l.acts.drain(keep..).map(|(s, a)| (s.to_string(), a)).collect();
            l.acts.push(("More", Act::More(menu)));
            wide = self.acts_width(l);
        }
        wide
    }

    fn cell_width(&mut self, s: &str) -> i32 {
        let w = self.tw(s, Face::Ui) + self.px(20.);
        if self.touch.on {
            w.max(self.px(44.))
        } else {
            w
        }
    }

    fn acts_width(&mut self, l: &Line) -> i32 {
        let gap = self.px(6.0);
        let cells = l.apart.0..l.acts.len() - l.apart.1;
        let mut wide = 0;
        for (i, (s, act)) in l.acts.iter().enumerate() {
            wide += if l.chosen.is_some() && cells.contains(&i) {
                self.cell_width(s) + if i + 1 == cells.end { gap } else { 0 }
            } else {
                self.framed_width(s, act) + gap
            };
        }
        wide
    }

    /// The note and the buttons over the rows. Returns how much of the area they take.
    pub fn top_view(
        &mut self,
        cv: &mut Canvas,
        area: Rect,
        note: &str,
        top: Vec<(&'static str, Act)>,
        ink: Ink,
    ) -> i32 {
        let strip = std::mem::take(&mut self.strip);
        if note.is_empty() && top.is_empty() {
            return 0;
        }
        let (gap, pad, h) = (self.px(6.0), self.px(EDGE), self.target_height(30.0));
        let undo = |a: &Act| matches!(a, Act::Make(crate::maker::Do::Undo));
        let mut l = Line::default();
        // The way back from a broken theme is never put away.
        let (back, acts): (Vec<_>, Vec<_>) = top.into_iter().partition(|a| undo(&a.1));
        l.acts = acts;
        let fixed = if back.is_empty() { 0 } else { self.px(72.0) + gap };
        let place = if strip.empty() { area } else { strip };
        let wide = self.fold(&mut l, place.w - fixed) + fixed;
        let words = if note.is_empty() { 0 } else { self.tw(note, Face::Ui) + pad };
        // A long note has a line of its own.
        let apart = wide > 0 && words + wide > place.w;
        let first = if strip.empty() { Rect { h, ..area } } else { strip };
        let below = Rect { h, y: area.y + if strip.empty() { h } else { 0 }, ..area };
        let line = if apart { below } else { first };
        let mut x = line.right();
        let y = line.y + (line.h - h) / 2;
        if !back.is_empty() {
            let w = self.px(72.0).min(line.w);
            x -= w;
            self.undo_button(cv, Rect::new(x, y, w, h));
            x -= gap;
        }
        let mut places = Vec::new();
        for (s, act) in l.acts.iter().rev() {
            let w = self.framed_width(s, act);
            x -= w;
            places.push(Rect::new(x, y, w, h));
            x -= gap;
        }
        let end = if apart { first.right() } else { x };
        self.txt(cv, note, first.x, first.y + first.h / 2, end - first.x, Face::Ui, self.theme.colors.muted);
        for ((s, act), r) in l.acts.into_iter().zip(places.into_iter().rev()) {
            self.framed(cv, r, None, s, act, ink);
        }
        match (strip.empty(), apart) {
            (true, true) if self.touch.on => h * 2 + self.px(8.),
            (true, true) => self.px(68.0),
            (false, false) => 0,
            _ if self.touch.on => h + self.px(8.),
            _ => self.px(38.0),
        }
    }

    /// Draws a note, buttons, and the rows below, and returns how far they are scrolled.
    pub fn rows_view(&mut self, cv: &mut Canvas, area: Rect, list: Listing, scroll: f32) -> f32 {
        let t = self.theme.clone();
        let ink = self.ink();
        let pad = self.px(EDGE);
        let rad = self.px(t.shape.radius as f32);
        let (note, top, mut rows) = list;
        // Where nothing else stands beside the cross, the heading of what is on top does.
        let first = note.is_empty() && top.is_empty() && rows.first().is_some_and(|l| l.head);
        let strip = if first { std::mem::take(&mut self.strip) } else { Rect::default() };
        let mut title = String::new();
        let mut y = area.y + self.top_view(cv, area, &note, top, ink);
        let view = Rect::new(area.x - pad / 2, y, area.w + pad, area.bottom() - y);
        let mut fits: Vec<Fit> = rows.iter_mut().map(|l| self.fit(l, area)).collect();
        // Nothing stands above the first heading.
        if let (Some(f), true) = (fits.first_mut(), rows.first().is_some_and(|l| l.head)) {
            f.h = if strip.empty() { self.px(34.0) } else { 0 };
        }
        // Sliders below each other start on one line.
        let bars = || rows.iter().map(|l| l.slide.is_some() && l.acts.is_empty());
        let bar = fits.iter().zip(bars()).filter(|(f, s)| *s && !f.below).map(|(f, _)| f.bar).min();
        for (f, _) in fits.iter_mut().zip(bars()).filter(|(f, s)| *s && !f.below) {
            f.bar = bar.unwrap_or(f.bar);
        }
        let total: i32 = fits.iter().map(|f| f.h).sum();
        let scroll = scroll.min((total - view.h).max(0) as f32);
        let inner = cv.push_clip(view);
        self.haul.page = view;
        self.haul.spots.clear();
        y -= scroll as i32;
        let mut after = false;
        for (l, fit) in rows.into_iter().zip(fits) {
            let row = Rect::new(view.x, y, view.w, fit.h);
            y += row.h;
            // A line parts it from the row before, but not from a heading or pictures.
            let plain = !l.head && !matches!(l.sample, Some(Sample::Row(..)));
            let parted = std::mem::replace(&mut after, plain) && plain;
            if l.head && row.bottom() <= view.y {
                title = l.text;
                continue;
            }
            if row.intersect(&view).empty() {
                continue;
            }
            if let Some(Sample::Row(start, columns)) = l.sample {
                let out = self.px(4.0);
                let row = Rect::new(area.x - out, row.y, area.w + 2 * out, row.h);
                self.theme_row(cv, row, view, start, columns);
                continue;
            }
            if l.head {
                let cy = row.bottom() - self.px(15.0);
                self.head_view(cv, &l.text, area.x, area.right(), cy);
                continue;
            }
            if parted {
                cv.fill(Rect::new(area.x, row.y, area.w, self.px(1.0)), ink.line);
            }
            self.row_view(cv, area, view, row, l, fit, ink, rad);
        }
        cv.clip = inner;
        self.bar_beside(cv, crate::bars::Pane::Page, view, total, scroll);
        if !strip.empty() {
            self.head_view(cv, &title, strip.x, strip.right(), strip.y + strip.h / 2);
        }
        scroll
    }

    /// A heading, and a line in what is left of its row.
    fn head_view(&mut self, cv: &mut Canvas, s: &str, x: i32, right: i32, cy: i32) {
        let pad = self.px(EDGE);
        let x2 = x + self.txt(cv, s, x, cy, right - x, Face::Name, self.theme.colors.accent) + pad;
        if right - x2 >= pad {
            self.rule(cv, x2, cy, right - x2);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn row_view(&mut self, cv: &mut Canvas, area: Rect, view: Rect, row: Rect, l: Line, fit: Fit, ink: Ink, rad: i32) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (pad, gap) = (self.px(EDGE), self.px(6.0));
        let seen = row.intersect(&view);
        let hot = self.hot(&seen);
        if hot && l.main.is_some() {
            let one = self.px(1.0);
            cv.rrect(Rect::new(row.x, row.y + one, row.w, row.h - one), rad, c.hover);
        }
        if l.main.is_some() || l.alt.is_some() {
            let act = l.main.clone().unwrap_or(Act::Block);
            self.hits.push(Hit { r: seen, act, alt: l.alt.clone() });
        }
        let hint = !l.hint.is_empty();
        // The middle of the text, and that of the controls.
        let mid = row.y + if hint || fit.below { self.px(18.0) } else { row.h / 2 };
        let level =
            if fit.below { row.bottom() - self.px(if self.touch.on { 24. } else { 20. }) } else { row.y + row.h / 2 };
        if l.load.is_some() && hot {
            // Dots to hold it by.
            let d = self.px(2.0);
            for n in 0..6 {
                let at = (row.x + self.px(1.0) + (n % 2) * self.px(3.0), mid - self.px(5.0) + (n / 2) * self.px(4.0));
                cv.fill(Rect::new(at.0, at.1, d, d), c.faint);
            }
        }
        let live = l.main.is_some();
        let mut x = area.x;
        if let Some(on) = l.on.filter(|_| l.mark != Mark::Switch) {
            let s = self.px(18.0);
            self.mark_box(cv, Rect::new(x, mid - s / 2, s, s), l.mark, on, live, ink);
            x += self.px(28.0);
        }
        if let Some(dot) = l.dot {
            let s = self.px(12.0);
            cv.rrect(Rect::new(x, mid - s / 2, s, s), s / 2, dot);
        }
        if let Some(e) = &l.emoji {
            let s = self.px(24.0);
            let q = if l.sticker { self.sticker_req(e, s) } else { self.emoji_req(e, s) };
            self.pic(cv, Rect::new(x, mid - s / 2, s, s), &q, 0);
        }
        if let Some(Sample::Own(s)) = &l.sample {
            let h = self.px(28.0);
            self.sample(cv, Rect::new(x, mid - h / 2, self.px(92.0), h), s);
        }
        let friend = l.friend.and_then(|id| self.d.users.get(&id)).cloned();
        if let Some(u) = l.face.as_ref().or(friend.as_ref()) {
            let s = self.px(24.0);
            let av = Rect::new(x, mid - s / 2, s, s);
            self.avatar(cv, av, u, 0);
            if friend.is_some() && self.d.friends.get(&u.id).is_some_and(|r| r.kind == 1) {
                self.mark_view(cv, av, self.d.mark(u.id), if hot { c.hover } else { c.raised });
            }
        }
        x = fit.x;

        // The controls, from right to left.
        let mut right = if fit.below { (x + fit.wide - gap).min(area.right()) } else { area.right() };
        if l.main.is_some() && l.acts.is_empty() && matches!(l.main, Some(Act::Admin(..) | Act::Settings(_))) {
            self.arrow(cv, right - self.px(4.0), level, false, c.muted);
            right -= self.px(14.0);
        }
        for col in l.swatch.iter().rev() {
            let s = self.px(14.0);
            right -= s;
            cv.boxed(Rect::new(right, level - s / 2, s, s), 0, 1, c.border, *col);
            right -= self.px(2.0);
        }
        if let Some(on) = l.on.filter(|_| l.mark == Mark::Switch) {
            let (w, h) = (self.px(34.0), self.px(18.0));
            right -= w;
            self.mark_box(cv, Rect::new(right, level - h / 2, w, h), l.mark, on, live, ink);
            right -= gap;
        }
        let h = self.target_height(30.0);
        let cells = if l.chosen.is_some() { l.apart.0..l.acts.len() - l.apart.1 } else { 0..0 };
        let shortcut = matches!(l.acts.last(), Some((_, Act::Rebind(_))));
        let mut widths = Vec::with_capacity(l.acts.len());
        for (i, (s, act)) in l.acts.iter().enumerate() {
            let w = if cells.contains(&i) { self.cell_width(s) } else { self.framed_width(s, act) };
            widths.push(w);
        }
        if !cells.is_empty() {
            // One frame around all of the choices.
            let behind: i32 = widths[cells.end..].iter().map(|w| w + gap).sum();
            let w = widths[cells.clone()].iter().sum();
            let r = Rect::new(right - behind - w, level - h / 2, w, h);
            cv.outline(r, rad.min(h / 2), self.px(1.0), ink.edge);
        }
        for (i, (s, act)) in l.acts.into_iter().enumerate().rev() {
            let w = widths[i];
            right -= w;
            let b = Rect::new(right, level - h / 2, w, h);
            if cells.contains(&i) {
                self.cell(
                    cv,
                    b,
                    &view,
                    s,
                    act,
                    l.chosen == Some(i),
                    l.chosen == i.checked_sub(1) || i == cells.start,
                    ink,
                );
                if i == cells.start {
                    right -= gap;
                }
            } else {
                self.framed(cv, b, Some(&view), s, act, ink);
                right -= gap;
            }
        }
        for (col, act, on) in l.dots.into_iter().rev() {
            let s = self.px(20.0);
            right -= s;
            let b = Rect::new(right, level - s / 2, s, s);
            let edge = if on || self.hot(&b.intersect(&view)) { c.bright } else { ink.line };
            cv.boxed(b, rad.min(s / 2), self.px(if on { 3.0 } else { 1.0 }), edge, col);
            self.on(b.intersect(&view), act);
            right -= self.px(4.0);
        }
        if let Some(load) = l.load {
            let seen = Rect { w: right - seen.x, ..seen };
            self.haul.spots.push(Spot { r: row, seen, load, own: true });
        }
        if fit.bar > 0 && right < area.right() && !fit.below {
            right -= gap;
        }
        let bar = Rect::new(if fit.below { x } else { right - fit.bar }, level - self.px(17.0), fit.bar, self.px(34.0));
        if let Some(u) = l.slide {
            self.slider(cv, bar, &view, u, fit.below);
            right = bar.x - gap;
        }
        if let Some(f) = l.level {
            self.meter(cv, bar, f, fit.below);
            right = bar.x - gap;
        }
        if !l.now.is_empty() {
            let left = if fit.below { x } else { x + pad };
            let w = self.tw(&l.now, Face::Ui).min((right - left).max(0));
            right = if fit.below { x } else { right - w };
            self.txt(cv, &l.now, right, level, w, Face::Ui, c.muted);
            right -= pad;
        }

        // And the text in what is left.
        let end = if fit.below { area.right() } else { right };
        let dim = l.on.is_some() && l.main.is_none();
        let col = l.col.unwrap_or(if dim { c.muted } else { c.text });
        let activity = l
            .friend
            .filter(|id| {
                !self.cfg.streamer
                    && matches!(l.main, Some(Act::FullProfile(_)))
                    && self.d.friends.get(id).is_some_and(|r| r.kind == 1)
            })
            .and_then(|id| self.d.activity(id, 0))
            .map(|v| self.d.activity_label(v));
        let sub = activity.as_deref().unwrap_or(&l.sub);
        // The keys form a column. A long command yields to its shortcut.
        let room = end - x - pad / 2;
        let size = if shortcut { Face::Ui } else { Face::Small };
        let left = room - pad - self.tw(sub, size);
        let name = match shortcut {
            true if fit.below => left.max(room / 3),
            true => left.min(area.w / 2).max(room / 3),
            _ => room,
        };
        let face = if matches!(l.main, Some(Act::Device(_))) { Face::Device } else { Face::Ui };
        if self.touch.on && (hint || self.tw(&l.text, face) > name) {
            let y = row.y + self.px(10.);
            let y = self.para(cv, &l.text, x, y, name, face, col);
            self.para(cv, &l.hint, x, y, name, Face::Small, c.muted);
            return;
        }
        let tw = self.txt(cv, &l.text, x, mid, name, face, col);
        let sx = x + if shortcut && !fit.below { name } else { tw } + pad;
        let space = end - sx - pad / 2;
        // A few letters of it would say nothing.
        if !sub.is_empty() && space > 0 && (space > self.px(90.0) || space >= self.tw(sub, size)) {
            self.txt(cv, sub, sx, mid, space, size, c.muted);
        }
        if hint {
            self.txt(cv, &l.hint, x, mid + self.px(18.0), room, Face::Small, c.muted);
        }
    }

    /// One of several choices in a frame. `first` has no line before it.
    #[allow(clippy::too_many_arguments)]
    fn cell(&mut self, cv: &mut Canvas, r: Rect, view: &Rect, s: &str, act: Act, on: bool, first: bool, ink: Ink) {
        let t = self.theme.clone();
        let c = &t.colors;
        let one = self.px(1.0);
        let seen = r.intersect(view);
        let hot = self.hot(&seen) && !matches!(act, Act::Block);
        let rad = (self.px(t.shape.radius as f32).min(r.h / 2) - 2 * one).max(0);
        let inside = r.inset(2 * one);
        let (back, text) = match s {
            "Deny" => (c.danger, c.on_danger),
            // Nothing is decided here, so what is allowed or denied stands out in a long list.
            "Default" => (ink.quiet, c.text),
            _ => (ink.chosen, c.on_accent),
        };
        if on {
            cv.rrect(inside, rad, back);
        } else {
            if !first {
                cv.fill(Rect::new(r.x, r.y + self.px(8.0), one, r.h - 2 * self.px(8.0)), ink.edge);
            }
            if hot {
                cv.rrect(inside, rad, c.hover);
            }
        }
        let col = match (on, hot) {
            (true, _) => crate::tint::readable(text, &[back], 4.5),
            (_, true) => c.bright,
            _ => c.text,
        };
        self.centre(cv, s, r, Face::Ui, col);
        self.on(seen, act);
    }

    /// What the list on the left has.
    fn desk_side(&self, a: &Admin, g: &Guild) -> Vec<kit::Entry> {
        use crate::icons::{Glyph, Sign};
        match a.page {
            Page::Role(id) => return self.role_side(a, g, id),
            Page::Access(c, who) | Page::CopyAccess(c, who) => {
                return self.rule_side(a, g, c, if who == 0 { g.id } else { who })
            }
            Page::AddRule(c) => return self.rule_side(a, g, c, 0),
            _ => {}
        }
        if let Some(c) = a.page.channel() {
            return self.channel_side(a, c);
        }
        let mut v = Vec::new();
        let mut last = "";
        for (text, page) in self.d.pages(g.id) {
            let (group, sign) = match page {
                Page::Overview => ("", Sign::Settings),
                Page::Roles => ("", Sign::Menu(Glyph::Shield)),
                Page::Channels => ("", Sign::TextChannel),
                Page::Moderation => ("", Sign::Menu(Glyph::Gavel)),
                Page::Log(..) => ("", Sign::Menu(Glyph::Clock)),
                Page::Emoji => ("Expressions", Sign::React),
                Page::Stickers => ("Expressions", Sign::Menu(Glyph::Sticker)),
                Page::Webhooks(_) => ("Integrations", Sign::Menu(Glyph::Hook)),
                Page::Members => ("People", Sign::People),
                Page::Invites => ("People", Sign::Menu(Glyph::PersonAdd)),
                Page::Vanity => ("People", Sign::Link),
                _ => ("People", Sign::Menu(Glyph::Block)),
            };
            if std::mem::replace(&mut last, group) != group {
                v.push(kit::Entry::Head(group.into()));
            }
            let on = page == a.page
                || page == Page::Roles && matches!(a.page, Page::AsRole(_))
                || page == Page::Overview && matches!(a.page, Page::Owner | Page::Sections)
                || page == Page::Members && matches!(a.page, Page::Person(_))
                || matches!((page, a.page), (Page::Log(..), Page::Log(..)))
                || page == Page::Webhooks(0) && matches!(a.page, Page::HookTo(..));
            v.push(kit::Entry::Page {
                sign: Some(sign),
                text: text.into(),
                act: Act::Admin(g.id, page),
                on,
                danger: false,
            });
        }
        if g.owner == self.d.me.id {
            v.push(kit::Entry::Gap);
            v.push(kit::Entry::Page {
                sign: Some(Sign::Delete),
                text: "Delete server".into(),
                act: Act::EraseServer(g.id),
                on: false,
                danger: true,
            });
        }
        v
    }

    /// What a page is called, what it is for, and what it shows.
    fn desk_sheet(&self, a: &Admin, g: &Guild) -> kit::Sheet {
        use kit::Body;
        let chan = |id: Id| self.d.channels.get(&id).map(Self::chan_title).unwrap_or_default();
        let role = |id: Id| self.drafted_role(a, id);
        let who = |id: Id| match g.roles.get(&id) {
            Some(r) => r.name.clone(),
            None if id == 0 => "@everyone".into(),
            None => self.name_in(Some(a), g.id, id),
        };
        let mut dot = None;
        let need = match a.page {
            Page::Roles | Page::Role(_) => ROLES,
            Page::Overview | Page::Moderation | Page::Vanity | Page::Owner => GUILD,
            Page::Channels => CHANNELS,
            _ => VIEW_ANY,
        };
        let shut = need != VIEW_ANY && !self.d.can(g.id, need)
            || matches!(a.page, Page::Channel(c) if !self.d.can_in(c, CHANNELS));
        let (title, about) = match a.page {
            Page::Overview => {
                ("Overview".into(), "What the server is called, what it looks like and how it greets people.")
            }
            Page::Roles => ("Roles".into(), "Roles group members, give them a colour and say what they may do."),
            Page::Role(id) if id == g.id => ("Default permissions".into(), "What everyone may do, before any role."),
            Page::Role(id) => {
                let r = role(id).unwrap_or_default();
                dot = Some(if r.color == 0 { self.theme.colors.faint } else { 0xff00_0000 | r.color });
                (r.name, "")
            }
            Page::AsRole(_) => ("View as role".into(), "What someone with only this role can see and do."),
            Page::Person(_) => ("Roles of a member".into(), ""),
            Page::Channels if self.touch.on => ("Channels".into(), "Tap a channel to change it."),
            Page::Channels => ("Channels".into(), "Click a channel to change it. Drag it to move it."),
            Page::Channel(id) => (chan(id), self.d.channels.get(&id).map_or("", Self::kind_name)),
            Page::ChanInvites(id) => {
                (format!("Invites to {}", chan(id)), "Links that lead people straight to this channel.")
            }
            Page::Access(id, u) => (
                format!("{} in {}", who(u), chan(id)),
                "A cross denies, a tick allows. A dash leaves it to the category, the roles and the server.",
            ),
            Page::AddRule(id) => {
                (format!("Add to {}", chan(id)), "Choose who gets permissions of their own in this channel.")
            }
            Page::CopyAccess(id, u) => {
                (format!("{} in {}", who(u), chan(id)), "Copy the permissions from another channel.")
            }
            Page::Invites => ("Invites".into(), "Links that bring people here."),
            Page::Vanity => {
                ("Invite link".into(), "A link of the server's own that is easy to remember and never ends.")
            }
            Page::Bans => ("Bans".into(), "Who can't come back."),
            Page::Members => ("Members".into(), ""),
            Page::Emoji => ("Emoji".into(), "Everyone here can use them."),
            Page::Stickers => ("Stickers".into(), "Everyone here can send them."),
            Page::Log(..) => ("Activity log".into(), "Who changed what."),
            Page::Webhooks(0) | Page::HookTo(_, 0) => ("Webhooks".into(), "Addresses that let programs post here."),
            Page::Webhooks(c) | Page::HookTo(_, c) => {
                (format!("Webhooks in {}", chan(c)), "Addresses that let programs post here.")
            }
            Page::Moderation => ("Moderation".into(), "Who may write, and what is looked through."),
            Page::Owner => ("Transfer ownership".into(), ""),
            Page::Info => ("Server info and privacy".into(), ""),
            Page::Follow(_) => ("Follow announcements".into(), ""),
            Page::Choices | Page::Sections => (g.name.clone(), ""),
        };
        let body = match a.page {
            _ if shut => Body::Items(vec![
                kit::Item::Gap(8.0),
                kit::Item::Text("You no longer have access to this page.".into()),
            ]),
            Page::Overview => Body::Items(self.server_items(a, g)),
            Page::Moderation => Body::Items(self.moderation_items(a, g)),
            Page::Vanity => Body::Items(self.vanity_items(a)),
            Page::Owner => Body::Items(self.owner_items(a, g)),
            Page::Roles => Body::Items(self.roles_items(a, g)),
            Page::Role(id) => Body::Items(self.role_items(a, g, id)),
            Page::Channels => Body::Items(self.channels_items(a, g)),
            Page::Channel(id) => Body::Items(self.channel_page(a, g, id)),
            Page::Access(c, who) => Body::Items(self.rule_items(a, g, c, who)),
            Page::AddRule(c) => Body::Items(self.add_rule_items(a, g, c)),
            _ => Body::List(self.lines(a)),
        };
        kit::Sheet { title, dot, about: about.into(), body }
    }

    pub fn admin_view(&mut self, cv: &mut Canvas, a: &mut Admin) {
        // These are for every member, so they have no list of settings.
        let alone = match a.page {
            Page::Info => Some("Server info and privacy".to_string()),
            Page::Follow(_) => Some("Follow announcements".into()),
            Page::Choices => Some(self.d.guild(a.guild).map(|g| g.name.clone()).unwrap_or_default()),
            _ => None,
        };
        if let Some(title) = alone {
            let mut area = self.shell(cv, &title, vec![]);
            if a.page == Page::Info {
                self.info_header(cv, a, &mut area);
            }
            let list = self.lines(a);
            a.scroll = self.rows_view(cv, area, list, a.scroll);
            return;
        }
        let Some(g) = self.d.guild(a.guild) else { return };
        let (side, mut sheet) = (self.desk_side(a, g), self.desk_sheet(a, g));
        let title = g.name.clone();
        let mut area = self.desk_shell(cv, &title, side, &mut a.desk, &sheet);
        match std::mem::replace(&mut sheet.body, kit::Body::Items(vec![])) {
            kit::Body::Items(items) => a.scroll = self.items_view(cv, area, items, a.scroll, Some(&mut *a.desk)),
            kit::Body::List(list) => {
                if a.page.searches() {
                    let hint = if a.page == Page::Bans { "Name, reason or ID" } else { "Find someone" };
                    let r = self.field_place(&mut area);
                    self.field(cv, r, &a.q, hint);
                }
                a.scroll = self.rows_view(cv, area, list, a.scroll);
            }
        }
    }

    pub fn ask_view(&mut self, cv: &mut Canvas, a: &Ask) {
        let c = self.theme.colors.clone();
        let p = self.px(EDGE);
        let w = self.px(420.0).min(self.size.0 - 2 * p);
        let h = self.px(144.0);
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 3, w, h);
        self.panel(cv, r);
        self.txt(cv, &a.title, r.x + p, r.y + self.px(24.0), w - 2 * p, Face::Name, c.bright);
        self.field(cv, Rect::new(r.x + p, r.y + self.px(44.0), w - 2 * p, self.px(38.0)), &a.q, a.hint);
        let bw = self.px(90.0);
        let y = r.y + self.px(96.0);
        let label = if a.pending_favorite.is_some() {
            "Saving…"
        } else if a.field == "jump_date" {
            "Jump"
        } else {
            "Save"
        };
        self.button(cv, Rect::new(r.right() - p - bw, y, bw, self.px(32.0)), label, Act::Answer, true);
        self.button(
            cv,
            Rect::new(r.right() - p - 2 * bw - self.px(8.0), y, bw, self.px(32.0)),
            "Cancel",
            Act::Close,
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(roles: &[Id]) -> Data {
        let mut d = Data { me: User { id: 1, ..Default::default() }, ..Default::default() };
        let role = |id, permissions, position| (id, Role { id, permissions, position, ..Default::default() });
        let member = |r: &[Id]| Mem {
            nick: String::new(),
            roles: r.to_vec(),
            avatar: String::new(),
            no_avatar: false,
            reply_flags: 0,
            quiet: 0,
        };
        d.guilds.push(Guild {
            id: 9,
            owner: 2,
            name: "g".into(),
            icon: String::new(),
            roles: [role(9, 1 << 11, 0), role(20, 1 << KICK, 1), role(21, 1 << ADMIN, 2)].into(),
            emojis: vec![],
            stickers: vec![],
            members: [(1, member(roles)), (3, member(&[20]))].into(),
            threads: true,
            ..Default::default()
        });
        d
    }

    #[test]
    fn powers_follow_roles_and_ownership() {
        let d = data(&[]);
        assert!(d.can(9, 11) && !d.can(9, KICK) && d.pages(9).is_empty());
        let d = data(&[20]);
        assert!(d.can(9, KICK) && !d.can(9, BAN));
        assert!(!d.outranks(9, 3) && !d.outranks(9, 2) && !d.outranks(9, 1));
        let mut d = data(&[21]);
        assert!(d.can(9, BAN) && d.outranks(9, 3) && !d.outranks(9, 2));
        d.guilds[0].owner = 1;
        d.guilds[0].members.clear();
        assert!(d.can(9, GUILD) && d.outranks(9, 3));
        assert!(!d.can(8, GUILD));
    }

    #[test]
    fn equal_positions_are_broken_by_the_lowest_role_id() {
        let mut d = data(&[20]);
        d.guilds[0].roles.get_mut(&21).unwrap().position = 1;
        d.guilds[0].members.get_mut(&3).unwrap().roles = vec![21];
        assert!(d.outranks(9, 3));
        assert!(d.guilds[0].roles[&21].rank() < d.rank(9, d.me.id));
        d.guilds[0].members.get_mut(&3).unwrap().roles.push(20);
        assert!(!d.outranks(9, 3));
    }

    #[test]
    fn channels_can_differ_from_their_server() {
        let mut d = data(&[20]);
        let over = |v: &[(Id, u64, u64)]| {
            let v = v.iter().map(|&(id, allow, deny)| Overwrite { id, allow, deny }).collect();
            Channel { id: 5, guild_id: 9, permission_overwrites: v, ..Default::default() }
        };
        let send = 1 << SEND;
        d.channels.insert(5, over(&[]));
        assert_eq!(d.silenced(5), None);
        d.channels.insert(5, over(&[(9, 0, send)]));
        assert!(d.silenced(5).is_some());
        // A role lets them back in; other roles don't; the person comes last.
        d.channels.insert(5, over(&[(20, send, 0), (9, 0, send)]));
        assert_eq!(d.silenced(5), None);
        d.channels.insert(5, over(&[(21, send, 0), (9, 0, send)]));
        assert!(d.silenced(5).is_some());
        d.channels.insert(5, over(&[(1, 0, send), (20, send, 0)]));
        assert!(d.silenced(5).is_some());
        // Unknown membership must not lock anyone out, and owners pass.
        d.guilds[0].members.remove(&1);
        assert_eq!(d.silenced(5), None);
        d.guilds[0].owner = 1;
        assert_eq!(d.silenced(5), None);
        assert_eq!(d.silenced(77), None);
        d.guilds[0].owner = 2;
        d.guilds[0].members.insert(
            1,
            Mem {
                nick: String::new(),
                roles: vec![],
                avatar: String::new(),
                no_avatar: false,
                reply_flags: 0,
                quiet: crate::now() + 60,
            },
        );
        d.channels.insert(5, over(&[]));
        assert!(matches!(d.silenced(5), Some(Silence::Timeout(_))));
    }

    #[test]
    fn colours() {
        assert_eq!(colour("#9cbfae"), Some(0x9cbfae));
        assert_eq!(colour(""), Some(0));
        assert_eq!(colour("red"), None);
        assert_eq!(colour("#zzzzzz"), None);
    }
}
