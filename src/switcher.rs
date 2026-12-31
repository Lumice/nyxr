//! Ctrl+K. Keep only the best few matches, and only while the window is open.

use crate::app::{Act, Data};
use crate::keys::{self, Cmd};
use crate::me::{Page, PAGES};
use crate::model::Id;
use std::cmp::Reverse;
use std::collections::HashMap;

const LIMIT: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    Channel(Id),
    Settings(&'static str, Page),
    Command(Cmd),
}

impl Choice {
    pub fn act(self) -> Act {
        match self {
            Self::Channel(id) => Act::Open(id),
            Self::Settings(_, page) => Act::Settings(page),
            Self::Command(cmd) => Act::Command(cmd),
        }
    }
}

pub(crate) fn keywords(page: Page) -> &'static str {
    match page {
        Page::Profile => "avatar picture banner bio name pronouns time zone local",
        Page::Here(_) => "nickname here server profile",
        Page::ProfileBadges => "earned hidden badges",
        Page::Status => "away busy invisible online custom",
        Page::Look => "theme colours colors appearance layout light dark",
        Page::Interface => "zoom size text icons tabs animation motion gif emoji reactions pictures avatars appearance",
        Page::Find => "",
        Page::Chat => {
            "display compact comfortable messages spacing time clock seconds font role colours colors dots links previews media"
        }
        Page::Alerts => "sounds volume calls messages alerts",
        Page::Desktop => "tray window close start login",
        Page::Voice => "audio microphone mic speakers input output push to talk noise echo",
        Page::Keys => "keyboard shortcuts keybinds hotkeys",
        Page::Privacy => "streamer mode friend requests direct messages groups blocked people",
        Page::Account => "devices sessions sign out logout switch server instance",
        Page::Apps => "authorized apps access",
        Page::Connections => "connections linked accounts",
        Page::About => "version updates something's wrong report problem bug",
    }
}

// Order by quality of match, then recent visits and activity. The final ID
// keeps equal matches in a stable order even if the channel map changes.
type Rank = (u8, Reverse<usize>, Reverse<Id>, Id);

pub fn choices(d: &Data, trail: impl IntoIterator<Item = Id>, here: Id, q: &str) -> Vec<Choice> {
    ranked(d, trail, here, q, LIMIT, |_| true)
}

/// Filter before keeping the best matches. A read-only channel must not
/// displace a conversation someone can actually share to.
pub(crate) fn ranked(
    d: &Data,
    trail: impl IntoIterator<Item = Id>,
    here: Id,
    q: &str,
    limit: usize,
    accept: impl Fn(Choice) -> bool,
) -> Vec<Choice> {
    if limit == 0 {
        return vec![];
    }
    let q = q.trim().to_lowercase();
    let prefix = q.chars().next();
    let q = q.trim_start_matches(['#', '@', '>']).trim();
    let words: Vec<_> = q.split_whitespace().collect();
    let id = crate::find::an_id(q);
    let mut best: Vec<(Rank, Choice)> = Vec::with_capacity(limit + 1);
    let mut add = |rank, choice| {
        if best.len() == limit && best[limit - 1].0 <= rank || !accept(choice) {
            return;
        }
        if let Choice::Channel(id) = choice {
            if !d.sees(id) {
                return;
            }
        }
        let at = best.partition_point(|v| v.0 <= rank);
        best.insert(at, (rank, choice));
        best.truncate(limit);
    };

    if prefix != Some('>') {
        let mut usage = HashMap::new();
        // Reuse the bounded back/forward trail. No extra history on disk.
        for (i, id) in trail.into_iter().enumerate() {
            let count = usage.entry(id).or_insert((0, 0));
            count.0 += 1;
            count.1 = i + 1;
        }
        let guilds: HashMap<_, _> =
            d.guilds.iter().filter(|_| !q.is_empty()).map(|g| (g.id, g.name.to_lowercase())).collect();
        for c in d.channels.values() {
            if !(c.has_text() || c.is_forum()) || prefix == Some('@') && !c.is_dm() || prefix == Some('#') && c.is_dm()
            {
                continue;
            }
            if q.is_empty() && c.id != here && d.hidden_by_mute(c.id) {
                continue;
            }
            let (visits, last) = usage.get(&c.id).copied().unwrap_or_default();
            let (quality, score) = if q.is_empty() {
                (u8::from(c.id == here), last)
            } else {
                let name = if c.name.is_empty() || c.kind == 1 {
                    d.chan_name(c.id).to_lowercase()
                } else {
                    c.name.to_lowercase()
                };
                let guild = guilds.get(&c.guild_id);
                let found = |w: &&str| {
                    name.contains(*w)
                        || guild.is_some_and(|g| g.contains(*w))
                        || c.is_dm()
                            && c.recipients.iter().any(|u| {
                                u.username.to_lowercase().contains(*w)
                                    || d.friend_nick(u.id).is_some_and(|n| n.to_lowercase().contains(*w))
                            })
                };
                // By its own ID, or that of whoever it is with.
                let same = id.is_some_and(|i| i == c.id || c.kind == 1 && c.recipients.iter().any(|u| u.id == i));
                if !same && !words.iter().all(found) {
                    continue;
                }
                let quality = if same || name == q {
                    0
                } else if name.starts_with(q) {
                    1
                } else {
                    3
                };
                (quality, visits * 16 + last)
            };
            add((quality, Reverse(score), Reverse(c.last_message_id), c.id), Choice::Channel(c.id));
        }
    }
    if prefix == Some('>') || !q.is_empty() && !matches!(prefix, Some('#' | '@')) {
        let mut tool = |name: &str, extra: &str, choice| {
            let name = name.to_lowercase();
            let settings = matches!(choice, Choice::Settings(..));
            let in_title = |s: &str| name.contains(s) || settings && "settings".contains(s);
            if words.iter().all(|w| in_title(w) || extra.contains(w)) {
                let quality = if name == q {
                    0
                } else if name.starts_with(q) {
                    2
                } else {
                    4
                };
                add((quality, Reverse(0), Reverse(0), 0), choice);
            }
        };
        for cmd in [
            Cmd::Inbox,
            Cmd::Search,
            Cmd::NextUnread,
            Cmd::PrevUnread,
            Cmd::FirstUnread,
            Cmd::Saved,
            Cmd::Gifs,
            Cmd::Emoji,
            Cmd::Back,
            Cmd::Forward,
            Cmd::Accounts,
        ] {
            let extra = if cmd == Cmd::Inbox { "mentions bookmarks" } else { "" };
            tool(keys::label(cmd), extra, Choice::Command(cmd));
        }
        for (name, page) in PAGES {
            tool(name, keywords(page), Choice::Settings(name, page));
        }
        if q != "settings" {
            let mut page = |name, p| tool(name, keywords(p), Choice::Settings(name, p));
            page("Authorized apps", Page::Apps);
            if d.me.claimed != Some(false) {
                page("Linked accounts", Page::Connections);
                page("Profile badges", Page::ProfileBadges);
            }
            if let Some(g) = d.channels.get(&here).map(|c| c.guild_id).filter(|g| *g != 0) {
                page("Server profile", Page::Here(g));
            }
        }
    }
    best.into_iter().map(|(_, choice)| choice).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Channel, Guild, User};

    #[test]
    fn visits_break_ties_but_never_beat_an_exact_match() {
        let mut d = Data::default();
        for (id, name) in [(1, "garden"), (2, "gardening"), (3, "garden")] {
            d.channels
                .insert(id, Channel { id, guild_id: 9, name: name.into(), last_message_id: id, ..Default::default() });
        }
        d.guilds.push(Guild { id: 9, name: "Night".into(), ..Default::default() });
        let chat = Channel {
            id: 4,
            kind: 1,
            recipients: vec![User { id: 5, username: "garden".into(), ..Default::default() }],
            ..Default::default()
        };
        d.channels.insert(4, chat);
        let pick = |q| choices(&d, [1, 2, 1, 2, 3], 3, q);
        use Choice::Channel as C;
        assert_eq!(pick("")[..2], [C(2), C(1)]);
        let writable = ranked(&d, [1, 2, 1, 2, 3], 3, "#garden", 1, |c| c != C(1));
        assert_eq!(writable, [C(3)]);
        assert_eq!(pick("#garden")[..3], [C(1), C(3), C(2)]);
        assert_eq!(pick("gar night"), [C(2), C(1), C(3)]);
        assert_eq!(pick("@gard"), [C(4)]);
        assert_eq!(pick(">inbox"), [Choice::Command(Cmd::Inbox)]);
        assert_eq!(pick("settings noise"), [Choice::Settings("Voice", Page::Voice)]);
        assert_eq!(pick("settings").len(), PAGES.len());
        assert!(pick(">quit").is_empty());
        for (name, page) in PAGES.into_iter().chain([
            ("Authorized apps", Page::Apps),
            ("Linked accounts", Page::Connections),
            ("Profile badges", Page::ProfileBadges),
            ("Server profile", Page::Here(9)),
        ]) {
            assert_eq!(choices(&d, [], 3, &format!(">{name}"))[0], Choice::Settings(name, page));
        }
    }
}
