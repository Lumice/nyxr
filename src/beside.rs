//! The accounts that are signed in here but not in use. Each keeps a connection of its own
//! that only counts what is unread and notifies: no lists of people, no history, no
//! pictures. What it doesn't need is never sent, or let go of before it gets here.
use crate::accounts::Key;
use crate::app::*;
use crate::calls::Ringing;
use crate::canvas::{Canvas, Rect};
use crate::model::*;
use crate::net::{Ev, Http, Line};
use crate::notify::Notice;
use crate::prefs::Prefs;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Events that neither count nor notify, so Fluxer doesn't have to send them.
pub const UNUSED: [&str; 34] = [
    "TYPING_START",
    "PRESENCE_UPDATE",
    "MESSAGE_UPDATE",
    "MESSAGE_DELETE",
    "MESSAGE_DELETE_BULK",
    "MESSAGE_REACTION_ADD",
    "MESSAGE_REACTION_ADD_MANY",
    "MESSAGE_REACTION_REMOVE",
    "MESSAGE_REACTION_REMOVE_ALL",
    "MESSAGE_REACTION_REMOVE_EMOJI",
    "MESSAGE_POLL_VOTE_ADD",
    "MESSAGE_POLL_VOTE_REMOVE",
    "RECENT_MENTION_DELETE",
    "VOICE_STATE_UPDATE",
    "VOICE_SERVER_UPDATE",
    "VOICE_JOIN_QUEUED",
    "STAGE_INSTANCE_CREATE",
    "STAGE_INSTANCE_UPDATE",
    "STAGE_INSTANCE_DELETE",
    "STAGE_COUNTS_UPDATE",
    "STAGE_AUDIENCE_LIST_UPDATE",
    "STAGE_VOICE_STATES_SYNC",
    "GUILD_MEMBER_LIST_UPDATE",
    "GUILD_COUNTS_UPDATE",
    "GUILD_EMOJIS_UPDATE",
    "GUILD_STICKERS_UPDATE",
    "THREAD_MEMBER_LIST_UPDATE",
    "USER_NOTE_UPDATE",
    "USER_PINNED_DMS_UPDATE",
    "FAVORITE_ITEM_CREATE",
    "FAVORITE_ITEM_UPDATE",
    "FAVORITE_ITEMS_UPDATE",
    "FAVORITE_ITEM_DELETE",
    "CHANNEL_MEMBER_COUNTS_UPDATE",
];

#[derive(Default)]
pub struct Beside {
    list: Vec<One>,
    /// How many there were, so that a late event of a former one finds nobody.
    made: u64,
    /// What a test without a desktop would have been shown.
    pub shown: Vec<String>,
}

struct One {
    no: u64,
    key: Key,
    line: Option<Line>,
    http: Option<Arc<Http>>,
    d: Data,
    unread: u32,
    /// The call that was told about, by its message.
    rang: Option<(Id, Id)>,
}

/// Leaves what the settings, the names and the permissions need.
fn lighten(g: &mut GuildIn, me: Id) {
    (g.emojis, g.stickers) = Default::default();
    (g.stage_instances, g.stage_counts, g.voice_states) = Default::default();
    g.members.retain(|m| m.user.id == me);
    g.members.shrink_to_fit();
    for c in g.channels.iter_mut().chain(g.threads.iter_mut().flatten()) {
        lighten_channel(c);
    }
}

fn lighten_channel(c: &mut Channel) {
    (c.topic, c.url, c.icon) = Default::default();
}

/// What gets through from the connection's thread to the window.
fn picker() -> impl FnMut(Ev) -> Option<Ev> + Send {
    let mut me = 0;
    move |mut ev| {
        match &mut ev {
            Ev::Ready(r) => {
                me = r.user.id;
                (r.presences, r.users, r.notes) = Default::default();
                r.relationships.retain(|b| b.kind == crate::friends::BLOCKED || !b.nickname.is_empty());
                r.guilds.iter_mut().for_each(|g| lighten(g, me));
            }
            Ev::GuildUp(g) => lighten(g, me),
            Ev::ChannelUp(c) => lighten_channel(c),
            Ev::ThreadSync(t) => t.threads.iter_mut().for_each(lighten_channel),
            Ev::Members { members, .. } => {
                members.retain(|m| m.user.id == me);
                if members.is_empty() {
                    return None;
                }
            }
            Ev::UserUp(u) if u.id != me => return None,
            Ev::Discovered(..)
            | Ev::LoggedOut
            | Ev::Create(_)
            | Ev::Ack(_)
            | Ev::Passive { .. }
            | Ev::ChannelDel(_)
            | Ev::GuildProps { .. }
            | Ev::GuildDel(_)
            | Ev::RoleUp { .. }
            | Ev::RoleDel { .. }
            | Ev::Bond(..)
            | Ev::Settings(_)
            | Ev::GuildSettings(_)
            | Ev::Joined(..)
            | Ev::Call(..)
            | Ev::UserUp(_) => {}
            _ => return None,
        }
        Some(ev)
    }
}

impl Beside {
    /// What waits for all of them together.
    pub fn unread(&self) -> u32 {
        self.list.iter().fold(0, |n, o| n.saturating_add(o.unread))
    }

    pub fn unread_of(&self, k: &Key) -> u32 {
        self.list.iter().find(|o| o.key == *k).map_or(0, |o| o.unread)
    }

    /// Brings what was kept of an account up to what its connection here has heard.
    pub fn freshen(&self, k: &Key, d: &mut Data) {
        let Some(one) = self.list.iter().find(|o| o.key == *k && o.d.me.id == k.user) else { return };
        for (id, c) in &one.d.channels {
            if let Some(mine) = d.channels.get_mut(id) {
                mine.last_message_id = mine.last_message_id.max(c.last_message_id);
            }
        }
        d.reads.clone_from(&one.d.reads);
    }

    fn whose(&self, n: &Notice) -> Option<&One> {
        self.list.iter().find(|o| o.key.user == n.account && crate::instance::mark(&o.key.instance) == n.server)
    }

    pub fn data(&self, n: &Notice) -> Option<&Data> {
        self.whose(n).map(|o| &o.d)
    }

    /// For tours: the newest message that waits.
    pub fn newest(&self) -> Option<Notice> {
        let one = self.list.iter().find(|o| o.unread > 0)?;
        let c = one.d.channels.values().filter(|c| one.d.attention(c) > 0).max_by_key(|c| c.last_message_id)?;
        let (server, account) = (crate::instance::mark(&one.key.instance), one.key.user);
        Some(Notice { server, account, chan: c.id, message: c.last_message_id, ..Default::default() })
    }

    /// For tours: the accounts that are connected, with what waits there.
    pub fn log(&self) -> Vec<(u64, u32, usize)> {
        let ready = self.list.iter().filter(|o| o.d.me.id != 0);
        ready.map(|o| (o.d.me.id, o.unread, o.d.channels.len())).collect()
    }
}

impl One {
    fn count(&mut self) {
        let d = &self.d;
        self.unread = d.channels.values().fold(0, |n, c| n.saturating_add(d.attention(c)));
    }

    /// Other people see what this connection says, not the setting. Nobody looks at this
    /// account here, so a phone still gets its notifications.
    fn appear(&self) {
        let s = &self.d.set;
        if let Some(l) = self.line.as_ref().filter(|_| !s.status.is_empty()) {
            let doing = s.custom_status.wire();
            l.send(3, json!({"status": s.status, "afk": true, "mobile": false, "custom_status": doing}));
        }
    }

    fn set(&mut self, s: Settings) {
        if let Some(p) = Prefs::parse(&s.synced_preferences) {
            self.d.prefs = Prefs { agreed: p.agreed, ..Default::default() };
        }
        let new = Settings { status: s.status, custom_status: s.custom_status, ..Default::default() };
        let same = (&new.status, &new.custom_status) == (&self.d.set.status, &self.d.set.custom_status);
        self.d.set = new;
        if !same {
            self.appear();
        }
    }

    fn put(&mut self, mut c: Channel) {
        if let Some(old) = self.d.channels.get(&c.id) {
            c.last_message_id = c.last_message_id.max(old.last_message_id);
            c.member = c.member.or(old.member);
        }
        if c.is_thread() {
            // Nothing else says that a forum has a new post.
            if let Some(f) = self.d.channels.get_mut(&c.parent_id).filter(|f| f.is_forum()) {
                f.last_message_id = f.last_message_id.max(c.id);
            }
        }
        self.d.channels.insert(c.id, c);
    }

    fn put_guild(&mut self, g: GuildIn) {
        if g.unavailable {
            return;
        }
        let d = &mut self.d;
        let (id, threads, large) = (g.id, g.threads.is_some(), g.properties.large());
        let old = d.guilds.iter().position(|o| o.id == id).map(|i| d.guilds.swap_remove(i)).unwrap_or_default();
        let new: HashSet<Id> = g.channels.iter().map(|c| c.id).collect();
        d.channels.retain(|_, c| c.guild_id != id || threads && c.is_thread() && new.contains(&c.parent_id));
        for mut c in g.channels.into_iter().chain(g.threads.into_iter().flatten()) {
            c.guild_id = id;
            d.channels.insert(c.id, c);
        }
        let mut members: HashMap<Id, Mem> = old.members;
        members.extend(g.members.into_iter().map(|m| (m.user.id, m.into())));
        let joined = match iso_secs(&g.joined_at) {
            Some(t) => first_id(t),
            None if old.id != 0 => old.joined,
            None => Id::MAX,
        };
        d.guilds.push(Guild {
            id,
            owner: g.properties.owner_id,
            nsfw: g.properties.nsfw.unwrap_or_default(),
            name: g.properties.name,
            roles: g.roles.into_iter().map(|r| (r.id, r)).collect(),
            members,
            threads,
            joined,
            level: g.properties.default_message_notifications.unwrap_or(old.level),
            large: old.large || g.member_count > 250 || large,
            ..Default::default()
        });
    }

    fn ready(&mut self, r: Ready) {
        let limit = |h: &Arc<Http>| crate::attach::limit(&h.limits, &r.traits, "max_message_length", 2000);
        self.d = Data {
            me: r.user,
            max_message: self.http.as_ref().map_or(2000, limit),
            dms_disabled: self.http.as_ref().is_some_and(|h| h.dms_disabled),
            ..Default::default()
        };
        for g in r.guilds {
            self.put_guild(g);
        }
        self.d.channels.extend(r.private_channels.into_iter().map(|c| (c.id, c)));
        self.d.friends = r.relationships.into_iter().map(|r| (r.id, r)).collect();
        self.d.reads = r.read_states.into_iter().map(|r| (r.id, (r.last_message_id, r.mention_count))).collect();
        self.d.gset = r.user_guild_settings.into_iter().map(|s| (s.guild_id, s)).collect();
        self.set(r.user_settings);
    }

    /// Counts a message. Gives what to show about it, if it is worth that.
    fn said(&mut self, m: &Message, show: bool, how: &crate::view::display::Display) -> Option<(String, String)> {
        let d = &mut self.d;
        let (id, chan, mine) = (m.id, m.channel_id, m.author.id == d.me.id);
        let blocked = d.blocked(m.author.id);
        let ping = !mine && !blocked && d.pings_me(m);
        let caught_up = d.channels.get(&chan)?.last_message_id <= d.read_to(chan);
        let c = d.channels.get_mut(&chan)?;
        c.last_message_id = c.last_message_id.max(id);
        let direct = c.is_dm();
        let pings = d.tally(id, chan, mine, ping || direct && !blocked);
        if blocked && caught_up && pings == 0 {
            // As good as read. Fluxer hears that from the app once the account is in use.
            d.reads.insert(chan, (id, 0));
        }
        if !d.calls_for(m, &d.channels[&chan], ping) {
            return None;
        }
        // People are only known for as long as it takes to name them.
        d.users.extend(m.mentions.iter().chain([&m.author]).map(|u| (u.id, u.clone())));
        let nick = m.member.as_ref().map(|m| m.nick.clone()).filter(|n| !n.is_empty());
        if let (Some(nick), Some(g)) = (nick, d.guilds.iter_mut().find(|g| g.id == m.guild_id)) {
            g.members.insert(m.author.id, Mem { nick, ..Default::default() });
        }
        let told = (crate::notify::heading(d, m, &d.channels[&chan]), crate::notify::preview(d, m, show, how));
        d.users = Default::default();
        if let Some(g) = d.guilds.iter_mut().find(|g| g.id == m.guild_id) {
            g.members.remove(&m.author.id);
        }
        Some(told)
    }

    /// The name of who calls, the first time a call rings.
    fn rings(&mut self, c: &Ringing, over: bool) -> Option<String> {
        let chan = c.channel_id;
        if over || !c.ringing.contains(&self.d.me.id) {
            self.rang = self.rang.filter(|r| r.0 != chan);
            return None;
        }
        let now = Some((chan, c.message_id));
        if self.rang == now || self.d.set.status == "dnd" {
            return None;
        }
        self.rang = now;
        Some(self.d.chan_name(chan))
    }

    /// Everything that changes no more than what is known.
    fn take(&mut self, ev: Ev) {
        let d = &mut self.d;
        match ev {
            Ev::Ack(r) => {
                if r.manual || r.last_message_id >= d.reads.get(&r.id).map_or(0, |o| o.0) {
                    d.reads.insert(r.id, (r.last_message_id, r.mention_count));
                }
            }
            Ev::Passive { channels } => {
                for (c, last) in channels {
                    if let Some(c) = d.channels.get_mut(&c) {
                        c.last_message_id = c.last_message_id.max(last);
                    }
                }
            }
            Ev::ChannelUp(c) => self.put(*c),
            Ev::ChannelDel(id) => {
                d.channels.remove(&id);
                d.channels.retain(|_, c| !c.is_thread() || c.parent_id != id);
            }
            Ev::GuildUp(g) => self.put_guild(*g),
            Ev::GuildProps { id, props } => {
                let large = props.large();
                if let Some(g) = d.guilds.iter_mut().find(|g| g.id == id) {
                    g.name = props.name;
                    g.owner = if props.owner_id == 0 { g.owner } else { props.owner_id };
                    g.level = props.default_message_notifications.unwrap_or(g.level);
                    g.nsfw = props.nsfw.unwrap_or(g.nsfw);
                    g.large |= large;
                }
            }
            Ev::GuildDel(id) => {
                d.guilds.retain(|g| g.id != id);
                d.channels.retain(|_, c| c.guild_id != id);
            }
            Ev::RoleUp { guild, role } => {
                if let Some(g) = d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.roles.insert(role.id, role);
                }
            }
            Ev::RoleDel { guild, role } => {
                if let Some(g) = d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.roles.remove(&role);
                    g.members.values_mut().for_each(|m| m.roles.retain(|r| *r != role));
                }
            }
            Ev::Members { guild, members, .. } => {
                if let Some(g) = d.guilds.iter_mut().find(|g| g.id == guild) {
                    for m in members {
                        g.meet(m.user.id, m);
                    }
                }
            }
            Ev::Bond(id, Some(r)) => drop(d.friends.insert(id, Relationship { user: None, ..r })),
            Ev::Bond(id, None) => drop(d.friends.remove(&id)),
            Ev::Settings(s) => self.set(*s),
            Ev::GuildSettings(s) => drop(d.gset.insert(s.guild_id, *s)),
            Ev::Joined(id, m) => {
                if let Some(c) = d.channels.get_mut(&id) {
                    c.member = m;
                }
            }
            Ev::ThreadSync(t) => {
                let joined: HashMap<Id, ThreadMember> = t.members.iter().map(|m| (m.id, m.member)).collect();
                for mut c in t.threads {
                    (c.guild_id, c.member) = (t.guild_id, joined.get(&c.id).copied());
                    self.put(c);
                }
            }
            Ev::UserUp(u) => d.me = *u,
            _ => {}
        }
    }
}

impl App {
    /// Connects the accounts that should be and aren't, and lets go of the others.
    pub fn beside_sync(&mut self) {
        let a = &self.cfg.accounts;
        let wanted = |k: &Key| {
            self.cfg.background
                && self.screen != Screen::Leaving
                && a.active.as_ref() != Some(k)
                && a.list.iter().any(|l| l.key == *k && !l.ended)
        };
        let before = self.beside.unread();
        self.parked.only(&a.list);
        self.beside.list.retain(|o| wanted(&o.key));
        // The account in use goes first, unless its server doesn't answer.
        if self.screen != Screen::Connecting || self.offline.is_some() {
            let new = a.list.iter().map(|l| &l.key).filter(|k| wanted(k));
            let new: Vec<Key> = new.filter(|k| self.beside.list.iter().all(|o| o.key != **k)).cloned().collect();
            for key in new {
                self.beside.made += 1;
                let no = self.beside.made;
                // Without a session it is in the list all the same, so nobody looks again.
                let line = a
                    .token_of(&key)
                    .and_then(|token| Line::open(no, key.instance.clone(), token, self.net.desktop.clone(), picker()));
                self.beside.list.push(One { no, key, line, http: None, d: Data::default(), unread: 0, rang: None });
            }
        }
        if self.beside.unread() != before {
            self.all();
        }
    }

    pub fn beside_ev(&mut self, no: u64, ev: Ev) {
        let Some(i) = self.beside.list.iter().position(|o| o.no == no) else { return };
        let before = self.beside.unread();
        let key = self.beside.list[i].key.clone();
        let one = &mut self.beside.list[i];
        match ev {
            Ev::LoggedOut => {
                self.beside.list.remove(i);
                self.cfg.accounts.lapsed(&key);
                return self.all();
            }
            Ev::Discovered(_, res) => {
                one.http = res.ok().map(Arc::from);
                return;
            }
            Ev::Failed(e) => return self.tell("Reply not sent", &e),
            Ev::Ready(r) => {
                one.ready(*r);
                one.count();
                let media = one.http.as_ref().map(|h| h.media.clone()).unwrap_or_default();
                self.cfg.accounts.looks(&key, &one.d.me, &media);
                // Reading all of it took much more than what is kept.
                crate::give_back_memory();
            }
            Ev::Create(m) => {
                let told = one.said(&m, self.cfg.preview, &self.cfg.display);
                one.count();
                if let Some((title, body)) = told {
                    let sound = self.notice_sounds();
                    self.beside_notice(&key, title, &body, m.channel_id, Some(&m), sound);
                }
            }
            Ev::Call(c, over) => {
                #[cfg(target_os = "android")]
                if over || !c.ringing.contains(&key.user) {
                    crate::os::end_ring(crate::instance::mark(&key.instance), key.user, c.channel_id);
                }
                if let Some(who) = one.rings(&c, over) {
                    let sound = self.notice_sounds();
                    self.beside_notice(&key, format!("{who} is calling"), "", c.channel_id, None, sound);
                }
            }
            ev => {
                one.take(ev);
                one.count();
            }
        }
        if self.beside.unread() != before || matches!(self.popup, Some(Popup::Accounts { .. })) {
            self.all();
        }
    }

    /// Says which account it is for. A click changes to that one.
    fn beside_notice(&mut self, key: &Key, title: String, body: &str, chan: Id, msg: Option<&Message>, sound: bool) {
        let message = msg.map_or(0, |m| m.id);
        let a = &self.cfg.accounts;
        let Some(label) = a.list.iter().position(|l| l.key == *key).map(|i| a.label(i)) else { return };
        let Some(one) = self.beside.list.iter().find(|o| o.key == *key) else { return };
        let title = format!("{title} · for {label}");
        if self.headless && self.cfg.notify && !self.cfg.streamer {
            self.beside.shown.push(format!("{title}: {body}"));
            return;
        }
        let notice = Notice {
            server: crate::instance::mark(&key.instance),
            account: key.user,
            chan,
            message,
            read: false,
            can_reply: message != 0 && one.http.is_some() && one.d.can_answer(chan),
        };
        let Some(alive) = one.line.as_ref().map(Line::lifetime) else { return };
        self.show_notice(
            title,
            body,
            notice,
            sound,
            alive,
            #[cfg(target_os = "android")]
            msg.filter(|m| !m.author.avatar.is_empty()).and_then(|m| {
                let h = one.http.as_ref()?;
                Some((
                    h.origin.clone(),
                    format!("{}/avatars/{}/{}.webp?size=128&animated=false", h.media, m.author.id, m.author.avatar),
                ))
            }),
        );
    }

    #[cfg(target_os = "android")]
    pub fn beside_call(&self, n: &Notice, decline: bool) -> bool {
        let Some(o) = self.beside.whose(n) else { return false };
        if !o.rang.is_some_and(|r| r.0 == n.chan) {
            return false;
        }
        if decline {
            let Some(h) = o.http.clone() else { return false };
            let path = format!("/channels/{}/call/stop-ringing", n.chan);
            crate::net::spawn("decline", move || {
                let _ = h.call("POST", &path, Some(json!({})));
            });
        }
        true
    }

    /// Answers from a notification, as the account it was for. Says whether it could.
    pub fn beside_reply(&mut self, n: &Notice, text: &str) -> bool {
        let Some(o) = self.beside.whose(n) else { return false };
        let Some(h) = o.http.clone() else { return false };
        let long = text.encode_utf16().count() as u64 > o.d.max_message;
        if n.message == 0 || !n.can_reply || long || !o.d.can_answer(n.chan) {
            return false;
        }
        self.nonce += 1;
        let body = json!({"content": text, "nonce": self.nonce.to_string(),
            "message_reference": {"message_id": n.message.to_string()},
            "allowed_mentions": {"parse": [], "replied_user": false}});
        let (no, path, tx) = (o.no, format!("/channels/{}/messages", n.chan), self.net.desktop.clone());
        crate::net::spawn("reply", move || {
            if let Err(e) = h.call("POST", &path, Some(body)) {
                tx(Ev::Beside(no, Box::new(Ev::Failed(e))));
            }
        })
    }

    /// "Mark as read" on a notification.
    pub fn beside_read(&mut self, n: &Notice) {
        let Some(o) = self.beside.whose(n) else { return };
        // An older notification must not clear newer messages.
        let newest = o.d.channels.get(&n.chan).is_some_and(|c| c.last_message_id == n.message);
        let Some(h) = o.http.clone().filter(|_| newest && o.d.read_to(n.chan) < n.message) else { return };
        let path = format!("/channels/{}/messages/{}/ack", n.chan, n.message);
        // Fluxer tells this connection as well, and then it counts as read here.
        crate::net::spawn("read", move || {
            let _: Result<Vec<u8>, String> = h.call("POST", &path, Some(json!({"mention_count": 0})));
        });
    }

    /// How much waits for the other accounts, on one's own picture. Tabs say it themselves.
    pub fn beside_badge(&mut self, cv: &mut Canvas, av: Rect) {
        let n = self.beside.unread();
        if n == 0 || self.band.h > 0 {
            return;
        }
        let (right, cy) = (av.right() + self.px(6.0), av.y + self.px(3.0));
        self.badge(cv, right, cy, n);
        let r = Rect::new(right - self.px(22.0), cy - self.px(9.0), self.px(22.0), self.px(18.0));
        self.on(r, Act::Accounts(crate::accounts::Do::List));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{Accounts, Do};
    use crate::net::Net;
    use serde_json::Value;
    use std::path::PathBuf;
    use std::sync::{mpsc, Mutex};

    const FIRST: &str = "http://127.0.0.1:1";
    const OTHER: &str = "http://127.0.0.1:2";

    struct Desk {
        a: App,
        _rx: mpsc::Receiver<Ev>,
        dir: PathBuf,
    }
    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn from<T: serde::de::DeserializeOwned>(v: Value) -> T {
        serde_json::from_value(v).unwrap()
    }

    fn ready(name: &str) -> Ev {
        Ev::Ready(Box::new(from(json!({
            "session_id": "s", "user": {"id": "1", "username": name},
            "users": [{"id": "2", "username": "mira"}],
            "presences": [{"user": {"id": "2"}, "status": "online"}],
            "relationships": [{"id": "9", "type": 2}],
            "guilds": [
                {"id": "10", "properties": {"name": "Tea"}, "joined_at": "2020-01-01T00:00:00Z",
                 "emojis": [{"id": "77", "name": "wave"}],
                 "members": [{"user": {"id": "1"}, "roles": ["70"]}, {"user": {"id": "2"}, "nick": "Em"}],
                 "channels": [{"id": "100", "name": "general", "topic": "long words", "last_message_id": "1000"},
                              {"id": "101", "name": "random", "last_message_id": "1000"}]},
            ],
            "private_channels": [{"id": "300", "type": 1, "recipients": [{"id": "2", "username": "mira"}],
                                  "last_message_id": "1000"}],
            "read_states": [{"id": "100", "last_message_id": "1000"}, {"id": "101", "last_message_id": "1000"},
                            {"id": "300", "last_message_id": "1000"}],
            "user_settings": {"status": "online"},
            "user_guild_settings": [{"guild_id": "10", "message_notifications": 1,
                "channel_overrides": {"101": {"muted": true}}}],
        }))))
    }

    /// Two accounts with the same ID on two servers. The second isn't in use.
    fn desk(name: &str) -> Desk {
        let dir = std::env::temp_dir().join(format!("nyxr-beside-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut all = Accounts::load(dir.clone());
        let user = |name: &str| User { id: 1, username: name.into(), ..Default::default() };
        all.arrived(OTHER, &user("dice"), "two").unwrap();
        all.active = None;
        all.arrived(FIRST, &user("me"), "one").unwrap();
        let mut cfg = Config::load_in(&dir);
        cfg.notify = true;
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let mut a = App::new(Net::opening(Arc::new(move |e| drop(tx.lock().unwrap().send(e)))), cfg, 1.0);
        a.headless = true;
        a.resize(1100, 740, 1.0);
        a.on_ev(ready("me"));
        // As `beside_sync` makes it, without a connection.
        let key = Key { instance: OTHER.into(), user: 1 };
        a.beside.made = 1;
        let one = One { no: 1, key, line: None, http: None, d: Data::default(), unread: 0, rang: None };
        a.beside.list.push(one);
        let mut d = Desk { a, _rx: rx, dir };
        d.on(ready("dice"));
        d
    }

    impl Desk {
        /// Comes in on the connection of the other account.
        fn on(&mut self, ev: Ev) {
            let mut pick = picker();
            pick(ready("dice"));
            if let Some(ev) = pick(ev) {
                self.a.on_ev(Ev::Beside(1, Box::new(ev)));
            }
        }
        fn say(&mut self, id: Id, chan: Id, author: Id, more: Value) {
            let mut v = json!({"id": id.to_string(), "channel_id": chan.to_string(), "content": "hello",
                "author": {"id": author.to_string(), "username": "mira"}});
            if chan < 300 {
                v["guild_id"] = "10".into();
                v["member"] = json!({"nick": "Em"});
            }
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            self.on(Ev::Create(Box::new(from(v))));
        }
        fn d(&self) -> &Data {
            &self.a.beside.list[0].d
        }
    }

    #[test]
    fn going_back_to_an_account_shows_at_once_what_was_there() {
        let mut d = desk("back");
        d.a.open(100);
        let m: Message = from(json!({"id": "1000", "channel_id": "100", "guild_id": "10", "content": "tea is ready",
            "author": {"id": "2", "username": "mira"}}));
        let log = d.a.log();
        (log.msgs, log.loaded, log.loading) = (vec![m], true, false);
        d.a.set_editor("not sent yet");

        d.a.accounts_act(Do::Use(0));
        assert!(d.a.change_over());
        // Nothing of it shows in the other one, which was never open before.
        assert!(d.a.screen == Screen::Connecting && d.a.d.guilds.is_empty() && d.a.logs.is_empty());
        assert!(d.a.ed_string().is_empty());
        d.a.on_ev(ready("dice"));

        // What the other connection hears meanwhile counts.
        d.a.beside.list.clear();
        let key = Key { instance: FIRST.into(), user: 1 };
        d.a.beside.list.push(One { no: 1, key, line: None, http: None, d: Data::default(), unread: 0, rang: None });
        d.on(ready("me"));
        d.say(1005, 300, 2, json!({}));
        assert!(!d.a.d.unread(300));

        d.a.accounts_act(Do::Use(1));
        assert!(d.a.change_over());
        let a = &mut d.a;
        assert!(a.screen == Screen::Main);
        assert_eq!((a.cfg.instance.as_str(), a.d.me.username.as_str(), a.chan), (FIRST, "me", 100));
        assert_eq!((a.d.guilds.len(), a.ed_string().as_str()), (1, "not sent yet"));
        assert!(a.d.unread(300) && a.d.attention(&a.d.channels[&300]) == 1);
        assert_eq!(a.log().msgs.iter().map(|m| m.id).collect::<Vec<_>>(), [1000]);
        // It asks for what may have been missed, and the draft outlives the new session.
        assert!(a.log().loading);
        a.on_ev(ready("me"));
        assert_eq!((a.chan, a.ed_string().as_str(), a.log().msgs.len()), (100, "not sent yet", 1));
    }

    #[test]
    fn nothing_stays_of_an_account_that_is_gone() {
        let mut d = desk("gone");
        let key = Key { instance: FIRST.into(), user: 1 };
        d.a.accounts_act(Do::Use(0));
        assert!(d.a.change_over());
        d.a.cfg.background = false;
        d.a.beside_sync();
        d.a.cfg.accounts.lapsed(&key);
        d.a.beside_sync();
        assert!(d.a.parked.take(&key).is_none());
        // After signing out, neither.
        let mut d = desk("left");
        d.a.screen = Screen::Leaving;
        d.a.park();
        assert!(d.a.parked.take(&key).is_none());
    }

    #[test]
    fn another_account_counts_and_notifies_by_its_own_settings() {
        let mut d = desk("counts");
        let ping = || json!({"mentions": [{"id": "1", "username": "dice"}]});
        // Only mentions in this server, nothing from the muted channel, and never one's own.
        d.say(1001, 100, 2, json!({}));
        d.say(1002, 101, 2, ping());
        d.say(1003, 100, 1, json!({}));
        assert!(d.a.beside.shown.is_empty());
        assert_eq!(d.a.beside.unread(), 0);
        d.say(1004, 100, 2, ping());
        assert_eq!(d.a.beside.shown, ["Em in #general (Tea) · for dice on 127.0.0.1:2: hello"]);
        d.say(1005, 300, 2, json!({}));
        assert_eq!(d.a.beside.shown[1], "mira · for dice on 127.0.0.1:2: hello");
        assert_eq!(d.a.beside.unread(), 2);
        assert!(d.a.title().0.starts_with("(2)") && d.a.title().1 == 2);
        // A blocked person, a silent message, and Do not disturb.
        d.say(1006, 300, 9, json!({}));
        d.say(1007, 300, 2, json!({"flags": 1 << 12}));
        d.on(Ev::Settings(Box::new(from(json!({"status": "dnd"})))));
        d.say(1008, 300, 2, json!({}));
        assert_eq!(d.a.beside.shown.len(), 2);
        // Read elsewhere.
        d.on(Ev::Ack(from(json!({"channel_id": "300", "message_id": "1008", "mention_count": 0}))));
        assert_eq!(d.a.beside.unread(), 1);
        // Nothing of this went to the account in use, which has the same IDs.
        assert!(!d.a.d.unread(100) && d.a.d.set.status == "online");
    }

    #[test]
    fn only_what_counts_is_kept_of_another_account() {
        let mut d = desk("light");
        d.say(1001, 300, 2, json!({}));
        let k = d.d();
        let g = &k.guilds[0];
        assert!(g.emojis.is_empty() && g.members.len() == 1 && g.members.contains_key(&1));
        assert!(k.users.is_empty() && k.here.is_empty() && k.channels[&100].topic.is_empty());
        assert_eq!((k.channels.len(), k.friends.len()), (3, 1));
        let mut pick = picker();
        assert!(pick(Ev::Offline(None)).is_none() && pick(Ev::Resumed).is_none());
        assert!(crate::beside::UNUSED.len() + 12 <= 256 && !UNUSED.contains(&"MESSAGE_CREATE"));
    }

    #[test]
    fn a_click_changes_to_the_account_and_opens_the_message_there() {
        let mut d = desk("click");
        d.say(1001, 300, 2, json!({}));
        let n = |read| Notice {
            server: crate::instance::mark(OTHER),
            account: 1,
            chan: 300,
            message: 1001,
            read,
            can_reply: false,
        };
        // Marking as read changes nothing here.
        d.a.on_ev(Ev::Notice(n(true)));
        assert!(d.a.next.is_none() && d.a.bound.is_none());
        d.a.on_ev(Ev::Notice(n(false)));
        assert!(d.a.change_over());
        assert_eq!(d.a.cfg.instance, OTHER);
        // It is in use now, so its other connection goes.
        d.a.beside_sync();
        assert!(d.a.beside.list.is_empty());
        d.a.on_ev(ready("dice"));
        assert_eq!((d.a.chan, d.a.bound), (300, None));
        // A later choice of another account forgets where a click led.
        d.a.bound = Some(n(false));
        d.a.accounts_act(Do::List);
        assert!(d.a.bound.is_none());
    }

    #[test]
    fn an_ended_session_of_another_account_leaves_the_one_in_use_alone() {
        let mut d = desk("ended");
        d.on(Ev::LoggedOut);
        let a = &d.a.cfg.accounts;
        assert_eq!(a.list.iter().map(|k| k.ended).collect::<Vec<_>>(), [true, false]);
        assert_eq!((a.token(FIRST).as_deref(), a.token_of(&a.list[0].key)), (Some("one"), None));
        assert!(d.a.screen == Screen::Main && d.a.beside.list.is_empty());
        // It isn't connected again, and late events reach nobody.
        d.a.beside_sync();
        d.a.on_ev(Ev::Beside(1, Box::new(ready("dice"))));
        assert!(d.a.beside.list.is_empty());
    }

    #[test]
    fn a_call_for_another_account_is_told_once() {
        let mut d = desk("call");
        let call =
            |ringing: Value| Ev::Call(from(json!({"channel_id": "300", "message_id": "5", "ringing": ringing})), false);
        d.on(call(json!(["1"])));
        d.on(call(json!(["1"])));
        assert_eq!(d.a.beside.shown, ["mira is calling · for dice on 127.0.0.1:2: "]);
        d.on(call(json!([])));
        d.on(call(json!(["1"])));
        assert_eq!(d.a.beside.shown.len(), 2);
    }

    #[test]
    fn turned_off_nothing_stays_connected() {
        let mut d = desk("off");
        d.say(1001, 300, 2, json!({}));
        d.a.cfg.background = false;
        d.a.beside_sync();
        assert!(d.a.beside.list.is_empty() && d.a.beside.unread() == 0);
    }

    #[test]
    fn the_picker_goes_through_the_accounts() {
        let mut d = desk("picker");
        d.say(1001, 300, 2, json!({}));
        let (w, h) = d.a.size;
        let mut px = vec![0; (w * h) as usize];
        d.a.act(Act::Accounts(Do::List));
        // It begins with the one to change to.
        assert!(matches!(d.a.popup, Some(Popup::Accounts { sel: 0 })));
        d.a.paint(&mut Canvas { buf: &mut px, w, clip: Rect::new(0, 0, w, h) });
        let has = |a: &App, act: &str| a.hits.iter().any(|h| format!("{:?}", h.act) == act);
        assert!(has(&d.a, "Accounts(Use(0))") && has(&d.a, "Accounts(Add(true))") && !has(&d.a, "Accounts(Use(1))"));
        d.a.act(Act::Accounts(Do::List));
        assert!(matches!(d.a.popup, Some(Popup::Accounts { sel: 1 })));
        let press = |a: &mut App, k| a.key(KeyIn { k, text: String::new(), ctrl: false, shift: false, alt: false });
        press(&mut d.a, K::Left);
        press(&mut d.a, K::Enter);
        assert!(d.a.change_over() && d.a.cfg.instance == OTHER);
    }
}
