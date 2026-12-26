//! Running a server: the settings window and the moderation menus. Every
//! change is one request; what it did comes back over the gateway.

use crate::app::*;
use crate::canvas::{Canvas, Color, Rect};
use crate::haul::{Load, Spot};
use crate::maker::Sample;
use crate::model::*;
use crate::net::Ev;
use crate::order::Do;
use crate::view::{Face, EDGE};
use serde::Deserialize;
use serde_json::{json, Value};

pub(crate) mod access;
mod changes;
pub(crate) use changes::Change;
mod expressions;
pub mod invite;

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

/// The permissions a role page lists, by bit.
pub const PEOPLE: u8 = 54;
pub const PERMS: [(&str, &[(u8, &str)]); 5] = [
    (
        "Everyday",
        &[
            (10, "See channels"),
            (PEOPLE, "See the member list"),
            (INVITE, "Create invites"),
            (OWN_NICK, "Change their own nickname"),
            (43, "Add emoji and stickers"),
        ],
    ),
    (
        "Writing",
        &[
            (SEND, "Send messages"),
            (16, "Read older messages"),
            (14, "Show link previews"),
            (ATTACH, "Attach files"),
            (REACT, "Add reactions"),
            (18, "Use emoji from other servers"),
            (37, "Use stickers from other servers"),
            (49, "Create polls"),
            (PUBLIC, "Start threads"),
            (PRIVATE, "Start private threads"),
            (IN_THREADS, "Write in threads"),
            (17, "Mention everyone"),
            (HURRY, "Ignore slow mode"),
        ],
    ),
    (
        "Voice",
        &[
            (20, "Join voice channels"),
            (21, "Speak"),
            (9, "Share video"),
            (32, "Ask to speak on a stage"),
            (22, "Mute people in voice"),
            (24, "Move people in voice"),
            (55, "Run stages"),
        ],
    ),
    (
        "Moderation",
        &[
            (MESSAGES, "Delete messages of others"),
            (PINS, "Pin messages"),
            (THREADS, "Manage threads and posts"),
            (NICKS, "Change nicknames of others"),
            (TIMEOUT, "Time people out"),
            (KICK, "Kick people"),
            (BAN, "Ban people"),
            (AUDIT, "See the audit log"),
        ],
    ),
    (
        "Running the server",
        &[
            (CHANNELS, "Manage channels"),
            (ROLES, "Manage roles"),
            (EXPRESSIONS, "Manage emoji and stickers"),
            (29, "Manage webhooks"),
            (GUILD, "Manage the server"),
            (ADMIN, "Administrator: may do everything"),
        ],
    ),
];

/// Colours to choose from for a role, besides any other.
const COLOURS: [u32; 10] =
    [0xe06c75, 0xe8915b, 0xe5c07b, 0x98c379, 0x4fc1a6, 0x56b6c2, 0x61afef, 0x8f8ff0, 0xc678dd, 0xe88fbf];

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
    req: Req,
}

impl Ask {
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
        Ask { title, q, hint: "What it shows", field: "describe", req }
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
    /// Who can use a channel, or what one role or person can do there.
    Access(Id, Id),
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
    Advanced,
    Appearance,
    Follow(Id),
    Overview,
    /// Choosing where joins are announced.
    SystemChannel,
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
}

impl Page {
    /// Whether it has a field to search in.
    pub fn searches(self) -> bool {
        matches!(self, Page::Members | Page::Bans)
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

/// One row of a page.
#[derive(Default)]
pub struct Line {
    pub text: String,
    pub sub: String,
    /// A heading over the rows that follow.
    pub head: bool,
    pub col: Option<Color>,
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
    /// Present for a switch.
    pub on: Option<bool>,
    /// Whose loudness can be set here, see `App::volume`.
    pub slide: Option<Id>,
    /// How far a bar is filled, from 0 to 1.
    pub level: Option<f32>,
    pub main: Option<Act>,
    pub acts: Vec<(&'static str, Act)>,
    /// Which of `acts` is how it is now, where they are choices.
    pub chosen: Option<usize>,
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

/// A page: what it says first, its buttons, its rows.
pub type Listing = (String, Vec<(&'static str, Act)>, Vec<Line>);

pub fn sure(what: String, r: Req) -> Act {
    Act::Sure(what, Box::new(r))
}

pub fn ask(title: String, q: &str, hint: &'static str, field: &'static str, req: Req) -> Act {
    Act::Ask(Box::new(Ask { title, q: q.into(), hint, field, req }))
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
    fn powers(&self, guild: Id) -> u64 {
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
        [
            ("Overview", Page::Overview, GUILD),
            ("Channels", Page::Channels, CHANNELS),
            ("Roles", Page::Roles, ROLES),
            ("Emoji", Page::Emoji, EXPRESSIONS),
            ("Stickers", Page::Stickers, EXPRESSIONS),
            ("Webhooks", Page::Webhooks(0), crate::webhooks::WEBHOOKS),
            ("Invites", Page::Invites, GUILD),
            ("Members", Page::Members, KICK),
            ("Bans", Page::Bans, BAN),
            ("Log", Page::Log(0, 0), AUDIT),
        ]
        .into_iter()
        // Creators may edit their own emoji and stickers.
        .filter(|p| {
            self.can(g, p.2)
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
        if self.d.can(g, GUILD) {
            let r = req("PATCH", format!("/guilds/{g}"), json!({}), "");
            v.push(("Rename server".into(), ask("Rename server".into(), &name, "Server name", "name", r)));
        }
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
        let edit = || req("PATCH", format!("/channels/{id}"), json!({}), "");
        let mut v: Vec<(String, Act)> = Vec::new();
        if c.kind == 4 {
            let r = req(
                "POST",
                format!("/guilds/{}/channels", c.guild_id),
                json!({"type": 0, "parent_id": id.to_string()}),
                "",
            );
            v.push((
                "New channel here".into(),
                ask(format!("New channel in {}", c.name), "", "Channel name", "name", r),
            ));
        }
        v.push(("Rename".into(), ask(format!("Rename {}", c.name), &c.name, "Channel name", "name", edit())));
        if c.is_forum() {
            v.push(("Tags".into(), Act::Threads(id, crate::threads::Tab::Forum)));
        }
        if matches!(c.kind, 0 | 5 | 15 | 16) {
            v.push((
                "Change topic".into(),
                ask(format!("Topic of {}", c.name), &c.topic, "Empty for none", "topic", edit()),
            ));
        }
        if self.d.edits_access(id) {
            v.push(("Who can use it".into(), Act::Admin(c.guild_id, Page::Access(id, 0))));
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
                ("Unpin".into(), Act::Do(Box::new(req("DELETE", path, Value::Null, "Unpinned."))))
            } else {
                ("Pin".into(), Act::Do(Box::new(req("PUT", path, Value::Null, "Pinned."))))
            });
        }
        v.extend(self.judge_message_items(m));
        if m.author.id != self.d.me.id && self.may_delete(m) {
            v.push(("Delete".into(), Act::AskDelete(m.id)));
        }
        v
    }

    pub fn person_items(&self, u: Id) -> Vec<(String, Act)> {
        // The settings can belong to a different server than the open chat.
        let g = match &self.popup {
            Some(Popup::Admin(a)) => a.guild,
            _ => self.guild_of(self.chan),
        };
        let me = u == self.d.me.id;
        let mut v: Vec<(String, Act)> = vec![("View profile".into(), Act::FullProfile(u))];
        if self.can_message(u) {
            v.push(("Message".into(), Act::Message(u)));
        }
        let here = g == self.guild_of(self.chan);
        if here {
            v.extend(self.voice_items(u));
        }
        v.extend(self.bond_items(u));
        if here {
            v.extend(self.d.group_person_items(self.chan, u));
        }
        let name = self.d.user_name(u, g);
        let above = g != 0 && self.d.outranks(g, u);
        v.push(gap());
        if above && self.d.can(g, NICKS) {
            let path = format!("/guilds/{g}/members/{u}");
            let nick = self.d.guild(g).and_then(|x| x.members.get(&u)).map(|m| m.nick.clone()).unwrap_or_default();
            let r = req("PATCH", path, json!({}), "Nickname changed.");
            v.push(("Change nickname".into(), ask(format!("Nickname of {name}"), &nick, "Empty for none", "nick", r)));
        }
        if g != 0 && (above || me) && self.d.can(g, ROLES) {
            v.push(("Roles".into(), Act::Admin(g, Page::Person(u))));
        }
        v.push(gap());
        v.extend(self.deed_items(g, u));
        v.push(gap());
        v.push(("Copy user ID".into(), Act::CopyText(u.to_string())));
        if !me {
            v.push(crate::report::Target::User(u, g).item());
        }
        v
    }

    /// A confirmation can cover the page whose target just disappeared.
    pub(crate) fn dismiss_missing_targets(&mut self) {
        let gone = |p: &Popup| match p {
            Popup::Admin(a) => {
                self.d.guild(a.guild).is_none()
                    || match a.page {
                        Page::Access(c, _) | Page::CopyAccess(c, _) | Page::Follow(c) => {
                            !self.d.channels.contains_key(&c)
                        }
                        Page::Webhooks(c) | Page::HookTo(_, c) => c != 0 && !self.d.channels.contains_key(&c),
                        _ => false,
                    }
            }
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
            }));
        }
        let bans = match page {
            Page::Bans => true,
            Page::Invites => false,
            Page::Log(..) => return self.fetch_log(guild, false),
            Page::Members => return self.fetch_people(guild, false),
            Page::Webhooks(c) => return self.fetch_hooks(guild, c, page),
            Page::Info | Page::Choices | Page::Sections | Page::Advanced | Page::Appearance | Page::Overview => {
                return self.fetch_overview(guild, page)
            }
            Page::Emoji => return self.own_emoji(guild),
            Page::Stickers => return self.fetch_stickers(guild, page),
            Page::Person(u) => return self.ask_member(guild, u),
            _ => return,
        };
        self.net.side(move |h| {
            let rows = if bans {
                h.get(&format!("/guilds/{guild}/bans")).map(Rows::Bans)
            } else {
                h.get(&format!("/guilds/{guild}/invites")).map(Rows::Invites)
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
        if let Some(change) = r.change.take() {
            return self.net.job(move |h| Some(Ev::Done(page, change.send(r, h))));
        }
        let from = self.chan;
        self.net.side(move |h| {
            let body = (!r.body.is_null()).then_some(r.body);
            let res = h.call(r.method, &r.path, body);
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
            } else if p == Page::SystemChannel {
                p = Page::Overview;
            }
            self.admin(g, p);
        }
        self.all();
    }

    pub fn answer(&mut self) {
        let Some(Popup::Ask(a)) = &self.popup else { return };
        let q = a.q.trim();
        let mut r = a.req.clone();
        if a.field == "message_history_cutoff" {
            return self.share_history(r, q.to_string());
        }
        if a.field == "content_warning_text" && q.encode_utf16().count() > 200 {
            return self.say("Shorten the warning to 200 characters.");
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
            "color" => match colour(q) {
                Some(c) => json!(c),
                None => return self.say("Write a colour like #9cbfae."),
            },
            "nick" | "nickname" | "topic" | "note" | "description" | "content_warning_text" if q.is_empty() => {
                Value::Null
            }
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
            Page::Roles | Page::Role(_) | Page::Person(_) => self.d.can(g, ROLES),
            Page::Overview | Page::SystemChannel | Page::Invites => self.d.can(g, GUILD),
            Page::Channels => self.d.can(g, CHANNELS),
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
            Page::Roles => {
                let mine = self.my_roles(g);
                let new = req("POST", format!("/guilds/{g}/roles"), json!({}), "");
                let rows = roles.iter().map(|r| Line {
                    text: r.name.clone(),
                    sub: if r.id == g { "what everyone may do".into() } else { String::new() },
                    col: tint(r),
                    main: Some(Act::Admin(g, Page::Role(r.id))),
                    alt: Some(Act::Order(Do::Role(g, r.id))),
                    load: mine.contains(&r.id).then_some(Load::Role(r.id)),
                    ..Default::default()
                });
                let top = vec![("New role", ask("New role".into(), "", "Role name", "name", new))];
                let note = if mine.len() > 1 { "Drag to reorder. Highest first." } else { "" };
                (note.into(), top, rows.collect())
            }
            Page::Role(id) => {
                let Some(r) = guild.roles.get(&id) else { return ("This role is gone.".into(), vec![], vec![]) };
                let edit = |b: Value| req("PATCH", format!("/guilds/{g}/roles/{id}"), b, "");
                let mine = r.rank() < rank;
                let toggle = |b: Value| mine.then(|| Act::Do(Box::new(edit(b))));
                let mut v = Vec::new();
                let mut top =
                    vec![("Back", Act::Admin(g, Page::Roles)), ("View as role", Act::Admin(g, Page::AsRole(id)))];
                if id != g {
                    if mine {
                        top.push((
                            "Rename",
                            ask(format!("Rename {}", r.name), &r.name, "Role name", "name", edit(json!({}))),
                        ));
                        let hex = if r.color == 0 { String::new() } else { format!("#{:06x}", r.color) };
                        let other =
                            ask(format!("Colour of {}", r.name), &hex, "#rrggbb, or empty", "color", edit(json!({})));
                        let set = |c: u32| Act::Do(Box::new(edit(json!({"color": c}))));
                        let dot = |c: u32| (0xff00_0000 | c, set(c), r.color == c);
                        let mut acts = vec![("Other", other)];
                        if r.color != 0 {
                            acts.insert(0, ("None", set(0)));
                        }
                        v.push(Line {
                            text: "Colour".into(),
                            col: tint(r),
                            dots: COLOURS.map(dot).into(),
                            acts,
                            ..Default::default()
                        });
                        if !r.managed {
                            let del = req("DELETE", format!("/guilds/{g}/roles/{id}"), Value::Null, "");
                            top.push(("Delete", sure(format!("Delete the role {}", r.name), del)));
                        }
                    }
                    v.push(Line {
                        text: "Show separately in the member list".into(),
                        on: Some(r.hoist),
                        main: toggle(json!({"hoist": !r.hoist})),
                        ..Default::default()
                    });
                    v.push(Line {
                        text: "Anyone can mention it".into(),
                        on: Some(r.mentionable),
                        main: toggle(json!({"mentionable": !r.mentionable})),
                        ..Default::default()
                    });
                }
                for (title, all) in PERMS {
                    v.push(heading(title));
                    v.extend(all.iter().map(|&(bit, name)| Line {
                        text: name.into(),
                        on: Some(r.permissions & (1 << bit) != 0),
                        main: (mine && self.d.can(g, bit)).then(|| {
                            let next = r.permissions ^ (1 << bit);
                            let change = Change::Role { guild: g, role: id, bit, on: next & (1 << bit) != 0 };
                            Act::Do(Box::new(edit(json!({"permissions":next.to_string()})).changing(change)))
                        }),
                        ..Default::default()
                    }));
                }
                (if mine { r.name.clone() } else { format!("{} is above your own role.", r.name) }, top, v)
            }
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
                        main: (r.rank() < rank && !r.managed).then_some(act),
                        ..Default::default()
                    }
                });
                (format!("Roles of {}", self.d.user_name(u, g)), vec![], rows.collect())
            }
            Page::Channels => {
                let all = crate::view::guild_rows(&self.d, g, &Default::default(), 0);
                let rows = all.into_iter().filter(|id| !self.d.channels[id].is_thread()).map(|id| {
                    let c = &self.d.channels[&id];
                    let mark = if c.kind == 4 { String::new() } else { format!("  {} ", c.mark()) };
                    let menu = Act::Order(Do::Channel(id));
                    let mut acts = Vec::new();
                    if c.kind == 4 {
                        acts.extend(self.channel_items(id).into_iter().next().map(|a| ("Add channel", a.1)));
                    }
                    acts.push(("Edit", menu.clone()));
                    Line {
                        text: format!("{mark}{}", c.name),
                        sub: crate::text::plain(&self.cfg.display, &self.veil(&c.topic), &|s| self.d.mention(s, g).0),
                        acts,
                        main: Some(menu.clone()),
                        alt: Some(menu),
                        load: Some(Load::Channel(id)),
                        ..Default::default()
                    }
                });
                ("Drag to change the order.".into(), vec![("New", Act::Order(Do::New(g)))], rows.collect())
            }
            Page::AsRole(id) => self.as_role(guild, id),
            Page::CopyAccess(chan, who) => self.copy_access(guild, chan, who),
            Page::Access(chan, who) => self.access_lines(a, chan, who),
            Page::Webhooks(chan) => self.hook_lines(a, chan),
            Page::HookTo(hook, back) => self.hook_targets(g, hook, back),
            Page::Info => self.server_info(a),
            Page::Choices => self.choice_lines(a, guild),
            Page::Sections => self.section_lines(a, guild),
            Page::Advanced => self.advanced_lines(a, guild),
            Page::Appearance => self.art_lines(a, guild),
            Page::Follow(id) => self.follow_lines(id),
            Page::Overview => self.overview_lines(a),
            Page::SystemChannel => self.system_channels(g),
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
                (note, top, rows)
            }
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
    /// tabs stand below each other on the left, where there is room for that.
    pub fn shell(&mut self, cv: &mut Canvas, title: &str, tabs: Vec<(&str, Act, bool)>) -> Rect {
        let t = self.theme.clone();
        let c = &t.colors;
        let pad = self.px(EDGE);
        let many = tabs.len() > 5 && self.size.0 >= self.px(660.0);
        let most = if many { (900.0, 640.0) } else { (780.0, 600.0) };
        let (w, h) = (self.px(most.0).min(self.size.0 - 2 * pad), self.px(most.1).min(self.size.1 - 2 * pad));
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 2, w, h);
        self.panel(cv, r);
        let close = Rect::new(r.right() - pad - self.px(28.0), r.y + self.px(12.0), self.px(28.0), self.px(28.0));
        let side_h = self.px(48.0) + tabs.len() as i32 * (self.px(32.0) + self.px(2.0));
        if many && side_h <= h - pad / 2 {
            let side = self.px(156.0);
            let line = self.px(t.shape.border.max(1) as f32);
            cv.fill(Rect::new(r.x + side, r.y + line, self.px(1.0), r.h - 2 * line), c.border);
            self.txt(cv, title, r.x + pad, r.y + self.px(26.0), side - pad - self.px(8.0), Face::Name, c.bright);
            let (gap, th) = (self.px(8.0), self.px(32.0));
            for (i, (s, act, on)) in tabs.into_iter().enumerate() {
                let b = Rect::new(r.x + gap, r.y + self.px(48.0) + i as i32 * (th + self.px(2.0)), side - 2 * gap, th);
                let hot = self.hot(&b);
                if on || hot {
                    cv.rrect(b, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
                }
                let col = match (on, hot) {
                    (true, _) => c.selected_text,
                    (_, true) => c.bright,
                    _ => c.muted,
                };
                self.txt(cv, s, b.x + self.px(8.0), b.y + th / 2, b.w - self.px(12.0), Face::Ui, col);
                self.on(b, act);
            }
            self.cross(cv, close, Act::Close);
            let (x, y) = (r.x + side + pad, r.y + self.px(48.0));
            return Rect::new(x, y, r.right() - pad - x, r.bottom() - y - pad / 2);
        }
        self.txt(cv, title, r.x + pad, r.y + self.px(26.0), w - 2 * pad - close.w, Face::Name, c.bright);
        self.cross(cv, close, Act::Close);
        let bare = tabs.is_empty();
        let mut x = r.x + pad;
        let mut y = r.y + self.px(48.0);
        // A short settings window needs space for the page itself.
        let mut places = Vec::new();
        for &(s, _, _) in &tabs {
            let tw = (self.tw(s, Face::Ui) + self.px(24.0)).min(w - 2 * pad);
            if x + tw > r.right() - pad && x > r.x + pad {
                x = r.x + pad;
                y += self.px(34.0);
            }
            places.push(Rect::new(x, y, tw, self.px(30.0)));
            x += tw + self.px(4.0);
        }
        let settings = matches!(tabs.first(), Some((_, Act::Settings(_) | Act::Admin(..), _)));
        if settings && y > r.bottom() - self.px(144.0) {
            y = r.y + self.px(48.0);
            let name = tabs.iter().find(|t| t.2).map_or("Pages", |t| t.0);
            let label = format!("{name} ...");
            let menu = tabs.into_iter().map(|(s, a, _)| (s.to_string(), a)).collect();
            let tw = (self.tw(&label, Face::Ui) + self.px(24.0)).min(w - 2 * pad);
            self.tab(cv, Rect::new(r.x + pad, y, tw, self.px(30.0)), &label, Act::More(menu), true);
        } else {
            for ((s, act, on), b) in tabs.into_iter().zip(places) {
                self.tab(cv, b, s, act, on);
            }
        }
        if !bare {
            y += self.px(38.0);
        }
        self.rule(cv, r.x + pad, y, w - 2 * pad);
        y += self.px(8.0);
        Rect::new(r.x + pad, y, w - 2 * pad, r.bottom() - y - pad / 2)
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

    /// Draws a note, buttons, and the rows below, and returns how far they are scrolled.
    pub fn rows_view(&mut self, cv: &mut Canvas, area: Rect, list: Listing, scroll: f32) -> f32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let (pad, rh) = (self.px(EDGE), self.px(34.0));
        let rad = self.px(t.shape.radius as f32);
        let (note, top, rows) = list;
        let mut y = area.y;
        // The words end where those of the rows below do.
        let mut x = area.right() + self.px(4.0);
        if !note.is_empty() || !top.is_empty() {
            for (s, act) in top.into_iter().rev() {
                let tw = self.tw(s, Face::Ui) + self.px(24.0);
                x -= tw;
                self.button(cv, Rect::new(x, y, tw, self.px(30.0)), s, act, false);
            }
            self.txt(cv, &note, area.x, y + self.px(15.0), x - area.x - pad, Face::Ui, c.muted);
            y += self.px(38.0);
        }
        let view = Rect::new(area.x - pad / 2, y, area.w + pad, area.bottom() - y);
        let height = |l: &Line| if matches!(l.sample, Some(Sample::Row(..))) { 2 * rh } else { rh };
        let total: i32 = rows.iter().map(height).sum();
        let scroll = scroll.min((total - view.h).max(0) as f32);
        let inner = cv.push_clip(view);
        self.haul.page = view;
        self.haul.spots.clear();
        y -= scroll as i32;
        for l in rows {
            let row = Rect::new(view.x, y, view.w, height(&l));
            y += row.h;
            let seen = row.intersect(&view);
            if seen.empty() {
                continue;
            }
            if let Some(Sample::Row(start, columns)) = l.sample {
                self.theme_row(cv, row, view, start, columns);
                continue;
            }
            let load = l.load;
            let hot = self.hot(&seen);
            if hot && (l.main.is_some() || !l.acts.is_empty()) {
                cv.rrect(row, rad, c.hover);
            }
            if l.main.is_some() || l.alt.is_some() {
                let act = l.main.clone().unwrap_or(Act::Block);
                self.hits.push(Hit { r: seen, act, alt: l.alt.clone() });
            }
            if load.is_some() && hot {
                // Dots to hold it by.
                let d = self.px(2.0);
                for n in 0..6 {
                    let at = (
                        row.x + self.px(1.0) + (n % 2) * self.px(3.0),
                        row.y + rh / 2 - self.px(5.0) + (n / 2) * self.px(4.0),
                    );
                    cv.fill(Rect::new(at.0, at.1, d, d), c.faint);
                }
            }
            let mid = row.y + rh / 2;
            if l.head {
                let cy = mid + self.px(4.0);
                let width = self.txt(cv, &l.text, area.x, cy, area.w, Face::Name, c.accent);
                let x = area.x + width + pad;
                if area.right() - x >= pad {
                    self.rule(cv, x, cy, area.right() - x);
                }
                continue;
            }
            let mut x = row.x + pad / 2;
            if let Some(e) = &l.emoji {
                let s = self.px(24.0);
                let q = if l.sticker { self.sticker_req(e, s) } else { self.emoji_req(e, s) };
                self.pic(cv, Rect::new(x, mid - s / 2, s, s), &q, 0);
                x += s + self.px(10.0);
            }
            if let Some(Sample::Own(s)) = &l.sample {
                let r = Rect::new(x, row.y + self.px(4.0), self.px(92.0), rh - self.px(8.0));
                self.sample(cv, r, s);
                x = r.right() + self.px(12.0);
            }
            let friend = l.friend.and_then(|id| self.d.users.get(&id)).cloned();
            if let Some(u) = l.face.as_ref().or(friend.as_ref()) {
                let s = self.px(24.0);
                let av = Rect::new(x, mid - s / 2, s, s);
                self.avatar(cv, av, u, 0);
                if friend.is_some() && self.d.friends.get(&u.id).is_some_and(|r| r.kind == 1) {
                    self.mark_view(cv, av, self.d.mark(u.id), if hot { c.hover } else { c.raised });
                }
                x += s + self.px(10.0);
            }
            let mut right = row.right() - pad / 2;
            for col in l.swatch.iter().rev() {
                let s = self.px(14.0);
                right -= s;
                cv.boxed(Rect::new(right, mid - s / 2, s, s), 0, 1, c.border, *col);
                right -= self.px(2.0);
            }
            if let Some(on) = l.on {
                let s = self.px(16.0);
                right -= s;
                let b = Rect::new(right, mid - s / 2, s, s);
                let edge = if l.main.is_some() { c.accent } else { c.faint };
                cv.boxed(b, rad.min(self.px(4.0)), self.px(1.0), edge, c.bg);
                if on {
                    cv.rrect(b.inset(self.px(4.0)), 0, edge);
                }
                right -= self.px(10.0);
            }
            let n = l.acts.len();
            let shortcut = matches!(l.acts.last(), Some((_, Act::Rebind(_))));
            for (i, (s, act)) in l.acts.into_iter().rev().enumerate() {
                let on = l.chosen == Some(n - 1 - i);
                let tw = self.tw(s, Face::Small) + self.px(16.0);
                right -= tw;
                let h = self.px(30.0);
                let b = Rect::new(right, row.y + (rh - h) / 2, tw, h);
                let still = l.chosen.is_some() && matches!(act, Act::Block);
                let over = self.hot(&b.intersect(&view)) && !still;
                if on || over {
                    cv.rrect(b, rad, c.hover);
                }
                let danger = matches!(act, Act::Sure(..) | Act::Make(crate::maker::Do::Delete(..)));
                let col = if on {
                    match s {
                        "Deny" => c.danger,
                        "Allow" => c.accent,
                        _ => c.text,
                    }
                } else if danger {
                    c.danger
                } else if over {
                    c.bright
                } else {
                    c.muted
                };
                self.centre(cv, s, b, Face::Small, col);
                self.on(b.intersect(&view), act);
            }
            for (col, act, on) in l.dots.into_iter().rev() {
                let s = self.px(20.0);
                right -= s + self.px(4.0);
                let b = Rect::new(right, mid - s / 2, s, s);
                let edge = if on || self.hot(&b.intersect(&view)) { c.bright } else { c.bg };
                cv.boxed(b, rad.min(s / 2), self.px(2.0), edge, col);
                self.on(b.intersect(&view), act);
            }
            if let Some(load) = load {
                let seen = Rect { w: right - seen.x, ..seen };
                self.haul.spots.push(Spot { r: row, seen, load, own: true });
            }
            let bar = self.px(if view.w > self.px(420.0) { 220.0 } else { 110.0 });
            if let Some(u) = l.slide {
                right -= bar;
                self.slider(cv, Rect::new(right, row.y, bar, rh), &view, u);
            }
            if let Some(f) = l.level {
                right -= bar;
                self.meter(cv, Rect::new(right, row.y, bar, rh), f);
            }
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
            let room = right - x - pad / 2;
            let name =
                if shortcut { (area.w / 2).min(room - pad - self.tw(sub, Face::Small)).max(room / 3) } else { room };
            let face = if matches!(l.main, Some(Act::Device(_))) { Face::Device } else { Face::Ui };
            let tw = self.txt(cv, &l.text, x, mid, name, face, col);
            let sx = x + if shortcut { name } else { tw } + pad;
            if !sub.is_empty() && right - sx > self.px(40.0) {
                self.txt(cv, sub, sx, mid, right - sx - pad / 2, Face::Small, c.muted);
            }
        }
        cv.clip = inner;
        scroll
    }

    pub fn admin_view(&mut self, cv: &mut Canvas, a: &mut Admin) {
        let name = self.d.guild(a.guild).map(|g| g.name.clone()).unwrap_or_default();
        let tabs = self.d.pages(a.guild).into_iter().map(|(s, page)| {
            let on = page == a.page
                || page == Page::Roles && matches!(a.page, Page::Role(_) | Page::AsRole(_))
                || page == Page::Channels && matches!(a.page, Page::Access(..) | Page::CopyAccess(..))
                || page == Page::Overview && matches!(a.page, Page::SystemChannel | Page::Advanced | Page::Appearance)
                || matches!((page, a.page), (Page::Log(..), Page::Log(..)))
                || page == Page::Webhooks(0) && matches!(a.page, Page::Webhooks(_) | Page::HookTo(..));
            (s, Act::Admin(a.guild, page), on)
        });
        let mut area = if matches!(a.page, Page::Follow(_)) {
            self.shell(cv, "Follow announcements", vec![])
        } else if matches!(a.page, Page::Choices | Page::Sections) {
            self.shell(cv, &name, vec![])
        } else if a.page == Page::Info {
            let mut r = self.shell(cv, "Server info and privacy", vec![]);
            self.info_header(cv, a, &mut r);
            r
        } else {
            self.shell(cv, &name, tabs.collect())
        };
        if a.page == Page::Appearance {
            self.art_header(cv, a, &mut area);
        }
        if a.page.searches() {
            let h = self.px(36.0);
            let hint = if a.page == Page::Bans { "Name, reason or ID" } else { "Find someone" };
            self.field(cv, Rect::new(area.x, area.y, area.w, h), &a.q, hint);
            area = Rect::new(area.x, area.y + h + self.px(8.0), area.w, area.h - h - self.px(8.0));
        }
        let list = self.lines(a);
        a.scroll = self.rows_view(cv, area, list, a.scroll);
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
        let label = if a.field == "jump_date" { "Jump" } else { "Save" };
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
