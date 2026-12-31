//! Muting and notification levels, for a server, a category or a channel.

use crate::app::*;
use crate::model::*;
use crate::net::Ev;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Map, Value};

/// Some gateways send settings as decimal strings.
fn number<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(v.as_i64().or_else(|| v.as_str()?.parse().ok()))
}

pub fn level<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i32>, D::Error> {
    Ok(number(d)?.filter(|n| (0..=3).contains(n)).map(|n| n as i32))
}

pub fn inherit() -> i32 {
    3
}

pub fn guild_level<'de, D: Deserializer<'de>>(d: D) -> Result<i32, D::Error> {
    Ok(level(d)?.unwrap_or_else(inherit))
}

pub fn duration<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(number(d)?.unwrap_or_default())
}

/// Keep spoilers out of previews, including names of hidden files.
/// Who wrote, and where.
pub fn heading(d: &Data, m: &Message, c: &Channel) -> String {
    let who = d.user_name(m.author.id, m.guild_id);
    match d.guild(c.guild_id) {
        Some(g) => format!("{who} in #{} ({})", c.name, g.name),
        None if c.kind == 3 => format!("{who} in {}", d.chan_name(c.id)),
        None => who,
    }
}

pub fn preview(d: &Data, m: &Message, show: bool, display: &crate::view::display::Display) -> String {
    if !show {
        return "Sent a message".into();
    }
    let plain = |s: &str| crate::text::plain(display, s, &|span| d.mention(span, m.guild_id).0);
    if let Some(poll) = crate::polls::brief(m) {
        return plain(&poll);
    }
    if crate::system::is(m.kind) {
        return crate::system::line(m, d, m.guild_id).into_iter().map(|r| r.text).collect();
    }
    let content = |text: &str, stickers: &[Emoji], files: &[Attachment], embeds: &[Embed]| {
        let body = plain(text);
        if !body.is_empty() {
            return Some(body);
        }
        if !stickers.is_empty() {
            let names: Vec<_> = stickers.iter().map(|s| s.name.trim()).filter(|s| !s.is_empty()).collect();
            return Some(if names.is_empty() {
                "Sent a sticker".into()
            } else {
                format!("Sticker: {}", names.join(", "))
            });
        }
        if let Some(file) = files.first() {
            if u64::from(file.media.flags) & crate::attach::SPOILER != 0 || file.filename.starts_with("SPOILER_") {
                return Some("Sent an attachment".into());
            }
            return Some(format!("Attachment: {}", file.filename));
        }
        let embed = embeds.first()?;
        let parts = [embed.title.trim(), embed.description.trim()];
        let body = parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(": ");
        (!body.is_empty()).then(|| plain(&body))
    };
    if let Some(body) = content(m.displayed(), &m.stickers, &m.attachments, &m.embeds) {
        return body;
    }
    if let Some(s) = m.message_snapshots.first() {
        return content(&s.content, &s.stickers, &s.attachments, &s.embeds)
            .unwrap_or_else(|| "Forwarded a message".into());
    }
    "Sent a message".into()
}

/// A desktop click can arrive after signing out or even after a restart.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Notice {
    pub server: u128,
    pub account: Id,
    pub chan: Id,
    /// Zero for a call.
    pub message: Id,
    pub read: bool,
    pub can_reply: bool,
}

#[cfg(any(target_os = "android", test))]
impl Notice {
    pub fn key(self) -> String {
        format!("{}/{}/{}/{}", self.server, self.account, self.chan, self.message)
    }

    pub fn parse(key: &str) -> Option<Self> {
        let mut parts = key.split('/');
        let n = Notice {
            server: parts.next()?.parse().ok()?,
            account: parts.next()?.parse().ok()?,
            chan: parts.next()?.parse().ok()?,
            message: parts.next()?.parse().ok()?,
            ..Default::default()
        };
        parts.next().is_none().then_some(n)
    }

    pub fn same_chat(self, other: Self) -> bool {
        self.server == other.server
            && self.account == other.account
            && self.chan == other.chan
            && (self.message == 0) == (other.message == 0)
    }
}

#[test]
fn android_notices_keep_accounts_and_calls_apart() {
    let n = Notice { server: u128::MAX, account: 1, chan: 2, message: u64::MAX, ..Default::default() };
    assert_eq!(Notice::parse(&n.key()), Some(n));
    assert_eq!(Notice::parse("1/2/3/4/5"), None);
    assert_eq!(Notice::parse("1/2/-3/4"), None);
    assert!(n.same_chat(Notice { message: 5, ..n }));
    assert!(!n.same_chat(Notice { message: 0, ..n }));
    assert!(!n.same_chat(Notice { account: 2, ..n }));
    assert!(!n.same_chat(Notice { server: 2, ..n }));
}

impl Data {
    /// Whether an answer can be written in a chat, apart from slow mode.
    pub fn can_answer(&self, chan: Id) -> bool {
        self.sees(chan)
            && self.channels.get(&chan).is_some_and(|c| {
                c.has_text() && !c.archived() && !(c.kind == 1 && c.recipients.iter().any(|u| self.blocked(u.id)))
            })
            && self.gate(chan).is_none()
            && self.silenced(chan).is_none()
    }
}

impl App {
    pub fn notice_server(&self) -> u128 {
        crate::instance::mark(&self.cfg.instance)
    }

    /// Whether it is for the account in use. IDs mean nothing outside their server.
    pub(crate) fn ours(&self, n: &Notice) -> bool {
        n.server == self.notice_server() && n.account == self.d.me.id
    }

    /// The desktop may have taken a moment to answer.
    pub fn message_cue(&mut self, n: Notice) {
        let here = self.screen == Screen::Main && self.ours(&n);
        let d = if here { Some(&self.d) } else { self.beside.data(&n) };
        let due = d.is_some_and(|d| {
            d.set.status != "dnd"
                && d.sees(n.chan)
                && d.gate(n.chan).is_none()
                && !d.muted(n.chan)
                && d.read_to(n.chan) < n.message
        });
        if due && self.cfg.notify && !self.cfg.streamer && !(here && self.focused && self.chan == n.chan) {
            self.cue(crate::voice::Cue::Message);
        }
    }

    pub fn can_reply_from_notice(&self, chan: Id) -> bool {
        self.d.can_answer(chan) && self.slow_left(chan) == 0
    }

    /// The composer may belong to a different chat. Queue a plain reply
    /// directly, without running commands or borrowing its files or mentions.
    pub fn reply_notice(&mut self, n: Notice, text: String) {
        if self.screen == Screen::Main && !self.ours(&n) && !text.trim().is_empty() {
            if let Some(i) = self.cfg.accounts.whose(&n).filter(|_| !self.beside_reply(&n, &text)) {
                let who = self.cfg.accounts.label(i);
                self.tell("Reply not sent", &format!("Switch to {who} first."));
            }
        }
        if self.screen != Screen::Main || !self.ours(&n) || n.message == 0 || !n.can_reply || text.trim().is_empty() {
            return;
        }
        if !self.can_reply_from_notice(n.chan) || text.encode_utf16().count() as u64 > self.d.max_message {
            self.tell("Reply not sent", "Open the conversation to reply.");
            return;
        }
        self.nonce += 1;
        let nonce = self.nonce.to_string();
        let body = json!({"content":text, "nonce":nonce, "message_reference":{"message_id":n.message.to_string()},
            "allowed_mentions":{"parse":[],"replied_user":false}});
        self.queue(crate::compose::Pending {
            nonce,
            channel: n.chan,
            text,
            body,
            picked: vec![],
            reply: Some(crate::reply::Reply::Plain(n.message)),
            edit: None,
            files: Default::default(),
            cancel: None,
            gone: 0,
            error: None,
        });
        self.all();
    }

    /// On a phone the selected conversation can be behind a different page.
    pub(crate) fn reading_chat(&self) -> bool {
        self.focused
            && (!self.touch.on
                || self.popup.is_none() && (!self.paged() || self.touch.page == crate::touch::Page::Chat))
    }

    pub fn clicked_notice(&mut self, n: Notice) {
        if self.screen == Screen::Main && !self.ours(&n) {
            if n.read {
                self.beside_read(&n);
            } else if let Some(i) = self.cfg.accounts.whose(&n) {
                // It opens once that account is there.
                self.accounts_act(crate::accounts::Do::Use(i));
                self.bound = Some(n);
            }
        }
        if self.screen != Screen::Main || !self.ours(&n) || !self.d.sees(n.chan) {
            return;
        }
        if !n.read && self.touch.on {
            self.touch.typing = false;
            if self.popup.is_some() {
                self.close();
            }
        }
        if n.read {
            // An older notification must not clear newer messages.
            if self.d.channels[&n.chan].last_message_id == n.message && self.d.read_to(n.chan) < n.message {
                self.ack(n.chan);
            }
        } else if n.message == 0 {
            self.open(n.chan);
        } else {
            self.act(Act::Goto(n.chan, n.message));
        }
        if !n.read && self.touch.on && self.chan == n.chan {
            self.turn_to(crate::touch::Page::Chat);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Change {
    /// For so many seconds, or until it is undone.
    Mute(Option<i64>),
    Unmute,
    /// 0 all messages, 1 only mentions, 2 nothing, 3 as whatever it is in.
    Level(i32),
    Badges(Option<i32>),
}

const TIMES: [(&str, Option<i64>); 9] = [
    ("For 15 minutes", Some(15 * 60)),
    ("For 30 minutes", Some(30 * 60)),
    ("For an hour", Some(3600)),
    ("For 3 hours", Some(3 * 3600)),
    ("For 4 hours", Some(4 * 3600)),
    ("For 8 hours", Some(8 * 3600)),
    ("For a day", Some(86400)),
    ("For 3 days", Some(3 * 86400)),
    ("Until I turn it back on", None),
];

const LEVELS: [(i32, &str); 3] = [(0, "All messages"), (1, "Only mentions"), (2, "Nothing")];

/// The mute as Fluxer writes it.
fn config(m: &Muting) -> Value {
    if m.end_time.is_empty() {
        return Value::Null;
    }
    json!({"end_time": m.end_time, "selected_time_window": m.selected_time_window})
}

/// One channel's settings in full: what nyxr doesn't know of goes back as it came.
fn wire(o: &Override) -> Value {
    let mut v = o.rest.clone();
    if let Some(n) = o.unread_badges {
        v.insert("unread_badges".into(), n.into());
    }
    v.entry("collapsed").or_insert(json!(false));
    v.insert("muted".into(), o.muted.into());
    v.insert("mute_config".into(), config(&o.mute_config));
    v.insert("message_notifications".into(), o.message_notifications.unwrap_or(3).into());
    Value::Object(v)
}

/// Applies a change to what is known, and returns what to tell Fluxer.
fn apply(set: &mut GuildSettings, chan: Id, change: Change) -> Value {
    let mute = |secs: Option<i64>| match secs {
        // Fluxer keeps the chosen length in milliseconds.
        Some(s) => Muting { end_time: iso(crate::now() + s), selected_time_window: s * 1000 },
        None => Muting::default(),
    };
    if chan == 0 {
        return match change {
            Change::Badges(level) => {
                set.unread_badges = level;
                json!({"unread_badges": level})
            }
            Change::Level(n) => {
                set.message_notifications = n;
                json!({"message_notifications": n})
            }
            Change::Mute(secs) => {
                (set.muted, set.mute_config) = (true, mute(secs));
                json!({"muted": true, "mute_config": config(&set.mute_config)})
            }
            Change::Unmute => {
                (set.muted, set.mute_config) = (false, Muting::default());
                json!({"muted": false, "mute_config": null})
            }
        };
    }
    let new = || Override { message_notifications: Some(3), ..Default::default() };
    let o = set.channel_overrides.entry(chan.to_string()).or_insert_with(new);
    match change {
        Change::Badges(level) => o.unread_badges = level,
        Change::Level(n) => o.message_notifications = Some(n),
        Change::Mute(secs) => (o.muted, o.mute_config) = (true, mute(secs)),
        Change::Unmute => (o.muted, o.mute_config) = (false, Muting::default()),
    }
    // Fluxer replaces all of them at once, so all of them are sent.
    let all: Map<String, Value> = set.channel_overrides.iter().map(|(c, o)| (c.clone(), wire(o))).collect();
    json!({"channel_overrides": all})
}

impl Data {
    /// The level shown in Settings and inherited by channels.
    pub fn server_level(&self, guild: Id) -> i32 {
        match self.gset.get(&guild).map(|s| s.message_notifications) {
            Some(n @ 0..=2) => n,
            _ => i32::from(self.guild(guild).is_some_and(|g| g.large || g.level == 1)),
        }
    }
}

impl App {
    pub fn server_alerts(&mut self, guild: Id) {
        let set = self.d.gset.get(&guild);
        let options = [
            ("@everyone and @here", "suppress_everyone", set.is_some_and(|s| s.suppress_everyone)),
            ("role mentions", "suppress_roles", set.is_some_and(|s| s.suppress_roles)),
        ];
        let toggle = |label: String, key: &str, value: bool| {
            let path = format!("/users/@me/guilds/{guild}/settings");
            let r = crate::admin::req("PATCH", path, json!({key: value}), "");
            (label, Act::Do(Box::new(r)))
        };
        let mut items: Vec<_> = options
            .into_iter()
            .map(|(what, key, off)| {
                let action = if off { "Allow" } else { "Suppress" };
                toggle(format!("{action} {what}"), key, !off)
            })
            .collect();
        let push = set.and_then(|s| s.mobile_push).unwrap_or(true);
        let action = if push { "Turn off" } else { "Turn on" };
        items.push(toggle(format!("{action} mobile notifications"), "mobile_push", !push));
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub fn notify_change(&mut self, guild: Id, chan: Id, change: Change) {
        let new = || GuildSettings { guild_id: guild, message_notifications: 3, ..Default::default() };
        let body = apply(self.d.gset.entry(guild).or_insert_with(new), chan, change);
        let server = if guild == 0 { "@me".to_string() } else { guild.to_string() };
        self.net.job(move |h| {
            let r = h.call("PATCH", &format!("/users/@me/guilds/{server}/settings"), Some(body));
            Some(match r.and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
                Ok(s) => Ev::GuildSettings(Box::new(s)),
                Err(e) => Ev::Failed(e),
            })
        });
        self.all();
    }

    /// Whether this is muted right now, and until when if that is known.
    fn muting(&self, guild: Id, chan: Id) -> (bool, Option<i64>) {
        let set = self.d.gset.get(&guild);
        let found = if chan == 0 {
            set.map(|s| (s.muted, &s.mute_config))
        } else {
            set.and_then(|s| s.channel_overrides.get(&chan.to_string())).map(|o| (o.muted, &o.mute_config))
        };
        match found {
            Some((true, m)) if !m.over() => (true, iso_secs(&m.end_time)),
            _ => (false, None),
        }
    }

    /// A running mute can be extended without unmuting first.
    pub fn mute_items(&self, guild: Id, chan: Id, what: &str) -> Vec<(String, Act)> {
        let choose = Act::Silence(guild, chan);
        match self.muting(guild, chan) {
            (false, _) => vec![(format!("Mute {what}"), choose)],
            (true, end) => {
                // The day only matters when it isn't today.
                let when = |t| {
                    if crate::local(t).0 == crate::local(crate::now()).0 {
                        self.cfg.display.clock(t)
                    } else {
                        crate::date(t)
                    }
                };
                let until = end.map(|t| format!(" (until {})", when(t))).unwrap_or_default();
                vec![
                    (format!("Unmute {what}{until}"), Act::Notify(guild, chan, Change::Unmute)),
                    ("Change mute duration".into(), choose),
                ]
            }
        }
    }

    /// What a channel's or category's menu offers. Threads have their own.
    pub fn quiet_items(&self, chan: Id) -> Vec<(String, Act)> {
        let Some(c) = self.d.channels.get(&chan).filter(|c| !c.is_thread()) else { return vec![] };
        let what = match c.kind {
            1 | 3 => "chat",
            4 => "category",
            999 => return vec![],
            _ => "channel",
        };
        let mut v = self.mute_items(c.guild_id, chan, what);
        // In a direct chat there is nothing but all messages or a mute.
        if c.guild_id != 0 {
            v.push(("Notifications".into(), Act::Levels(chan)));
            v.push(("Unread badges".into(), Act::BadgeMenu(c.guild_id, chan)));
        }
        v
    }

    pub fn badge_menu(&mut self, guild: Id, chan: Id) {
        let set = self.d.gset.get(&guild);
        let (now, label) = if chan == 0 {
            (set.and_then(|s| s.unread_badges), "Default")
        } else {
            let current = set.and_then(|s| s.channel_overrides.get(&chan.to_string())).and_then(|o| o.unread_badges);
            let inside = self.d.channels.get(&chan).is_some_and(|c| c.parent_id != 0);
            (current, if inside { "Same as the category" } else { "Same as the server" })
        };
        let now = now.filter(|n| (0..=2).contains(n));
        let mut items = Vec::new();
        for (n, name) in [(None, label)].into_iter().chain(LEVELS.map(|(i, s)| (Some(i), s))) {
            let text = if now == n { format!("{name} (current)") } else { name.into() };
            items.push((text, Act::Notify(guild, chan, Change::Badges(n))));
        }
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    /// How long to mute for.
    pub fn silence_menu(&mut self, guild: Id, chan: Id) {
        let items = TIMES.map(|(s, t)| (s.to_string(), Act::Notify(guild, chan, Change::Mute(t))));
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items: items.to_vec() });
    }

    /// Which messages of a channel or category notify.
    pub fn level_menu(&mut self, chan: Id) {
        let Some(c) = self.d.channels.get(&chan) else { return };
        let guild = c.guild_id;
        let now = self.d.gset.get(&guild).and_then(|s| s.channel_overrides.get(&chan.to_string()));
        let now = now.and_then(|o| o.message_notifications).filter(|n| (0..=2).contains(n)).unwrap_or(3);
        let parent = self.d.channels.get(&c.parent_id);
        let inside = if parent.is_some() { "Category" } else { "Server" };
        let level = parent.map_or_else(|| self.d.server_level(guild), |p| self.d.level(p));
        let same = format!("{inside} · {}", LEVELS[level as usize].1);
        let items = LEVELS
            .into_iter()
            .chain([(3, same.as_str())])
            .map(|(n, name)| {
                let text = if now == n { format!("{name} (current)") } else { name.into() };
                (text, Act::Notify(guild, chan, Change::Level(n)))
            })
            .collect();
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_previews_use_the_same_clock_as_chat() {
        let mut display = crate::view::display::Display::default();
        display.change(crate::view::display::Change::Twelve(true));
        display.change(crate::view::display::Change::Seconds);
        let m = Message { content: "Meet <t:1700000003:t>".into(), ..Default::default() };
        assert_eq!(preview(&Data::default(), &m, true, &display), format!("Meet {}", display.clock(1700000003)));
    }

    #[test]
    fn notice_previews_respect_spoilers_and_the_preview_switch() {
        let display = Default::default();
        let d = Data::default();
        let mut m = Message::default();
        m.attachments.push(Attachment { filename: "trail.jpg".into(), ..Default::default() });
        assert_eq!(preview(&d, &m, true, &display), "Attachment: trail.jpg");
        assert_eq!(preview(&d, &m, false, &display), "Sent a message");
        m.attachments[0].media.flags = crate::attach::SPOILER as u32;
        assert_eq!(preview(&d, &m, true, &display), "Sent an attachment");
        m.attachments.clear();
        m.message_snapshots.push(Snapshot { content: "Tea ||secret||".into(), ..Default::default() });
        let body = preview(&d, &m, true, &display);
        assert!(body.starts_with("Tea") && !body.contains("secret"));
        m.embeds.push(Embed { title: "Meet".into(), description: "At noon".into(), ..Default::default() });
        assert_eq!(preview(&d, &m, true, &display), "Meet: At noon");
        m.stickers.push(Emoji { name: "Wave".into(), ..Default::default() });
        assert_eq!(preview(&d, &m, true, &display), "Sticker: Wave");
    }

    #[test]
    fn settings_can_be_null_or_written_as_text() {
        let mut set: GuildSettings = serde_json::from_value(json!({
            "guild_id": "9", "message_notifications": null, "unread_badges": "2",
            "channel_overrides": {"5": {"message_notifications": "1", "muted": true,
                "mute_config": {"end_time":"2199-01-01T00:00:00Z", "selected_time_window":"900000"}}}
        }))
        .unwrap();
        assert_eq!(set.message_notifications, 3);
        assert_eq!(set.unread_badges, Some(2));
        let b = apply(&mut set, 6, Change::Level(0));
        assert_eq!(b["channel_overrides"]["5"]["message_notifications"], 1);
        assert_eq!(b["channel_overrides"]["5"]["mute_config"]["selected_time_window"], 900000);
        assert_eq!(apply(&mut set, 0, Change::Level(3)), json!({"message_notifications":3}));
    }

    #[test]
    fn inherited_levels_follow_the_server() {
        let mut d = Data::default();
        d.guilds.push(Guild { id: 9, ..Default::default() });
        d.gset.insert(9, GuildSettings { message_notifications: 3, ..Default::default() });
        assert_eq!(d.server_level(9), 0);
        d.guilds[0].large = true;
        assert_eq!(d.server_level(9), 1);
        d.gset.get_mut(&9).unwrap().message_notifications = 2;
        assert_eq!(d.server_level(9), 2);
    }

    #[test]
    fn badges_are_independent_of_notifications_and_inherit_again() {
        let mut s = GuildSettings { message_notifications: 1, ..Default::default() };
        assert_eq!(apply(&mut s, 0, Change::Badges(Some(2))), json!({"unread_badges": 2}));
        assert_eq!(apply(&mut s, 0, Change::Badges(None)), json!({"unread_badges": null}));
        assert_eq!(s.message_notifications, 1);
        apply(&mut s, 7, Change::Level(2));
        let b = apply(&mut s, 7, Change::Badges(Some(0)));
        assert_eq!(b["channel_overrides"]["7"]["unread_badges"], 0);
        let b = apply(&mut s, 7, Change::Badges(None));
        assert!(b["channel_overrides"]["7"]["unread_badges"].is_null());
        assert_eq!(b["channel_overrides"]["7"]["message_notifications"], 2);
    }

    #[test]
    fn every_channel_goes_back_with_a_change() {
        let mut set: GuildSettings = serde_json::from_str(
            r#"{"guild_id":"9","channel_overrides":{"5":{"collapsed":true,"muted":true,"message_notifications":1,
                "mute_config":{"end_time":"2199-01-01T00:00:00Z","selected_time_window":900000},
                "unread_badges":2,"flags":8192}}}"#,
        )
        .unwrap();
        let b = apply(&mut set, 6, Change::Level(0));
        let all = &b["channel_overrides"];
        let kept = json!({"collapsed": true, "muted": true, "message_notifications": 1, "unread_badges": 2, "flags": 8192,
            "mute_config": {"end_time": "2199-01-01T00:00:00Z", "selected_time_window": 900000}});
        assert_eq!(all["5"], kept);
        let new = json!({"collapsed": false, "muted": false, "mute_config": null, "message_notifications": 0});
        assert_eq!(all["6"], new);
        let b = apply(&mut set, 5, Change::Unmute);
        assert_eq!(b["channel_overrides"]["5"]["mute_config"], Value::Null);
        assert_eq!(b["channel_overrides"]["5"]["flags"], 8192);
        let b = apply(&mut set, 0, Change::Mute(Some(900)));
        assert_eq!(b["mute_config"]["selected_time_window"], 900_000);
        assert!(set.muted && !set.mute_config.over() && b.get("channel_overrides").is_none());
    }
}
