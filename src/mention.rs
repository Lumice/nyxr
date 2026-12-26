//! What the composer completes besides people and emoji: everyone, here, roles
//! and channels, as far as the account may use them.

use crate::app::{App, Data};
use crate::model::{Emoji, Id};

/// The permission to mention everyone, here and any role.
const EVERYONE: u8 = 17;
const VIEW: u8 = 10;
const EXTERNAL_EMOJI: u8 = 18;

/// A line of the list: what it shows, what it puts in, and who or what it is.
pub type Item = (String, String, Option<Emoji>);

/// Exact names first, then prefixes, starts of words and other matches.
pub(crate) fn rank(name: &str, query: &str) -> u8 {
    if name == query {
        0
    } else if name.starts_with(query) {
        1
    } else if name.split(|c: char| !c.is_alphanumeric()).any(|part| part.starts_with(query)) {
        2
    } else if name.contains(query) {
        3
    } else {
        4
    }
}

fn item(label: String, id: Id) -> Item {
    let put = format!("{label} ");
    // Without an ID there is nothing to remember: the words mean it by themselves.
    (label, put, (id != 0).then(|| Emoji { id, ..Default::default() }))
}

impl Data {
    /// Whether an emoji of the server `from` can be written in a channel.
    pub fn may_use_emoji(&self, chan: Id, from: Id) -> bool {
        let here = self.channels.get(&chan).map_or(0, |c| c.guild_id);
        from == here || self.global_emoji && (here == 0 || self.can_in(chan, EXTERNAL_EMOJI))
    }

    /// The emoji meant by `:name:`, this server's first.
    pub fn emoji_for(&self, name: &str, chan: Id) -> Option<&Emoji> {
        let guild = self.channels.get(&chan).map_or(0, |c| c.guild_id);
        let others = self.guilds.iter().filter(|g| g.id != guild && self.may_use_emoji(chan, g.id));
        self.guild(guild).into_iter().chain(others).flat_map(|g| &g.emojis).find(|e| e.name == name)
    }

    /// Everyone, here and the roles that fit what was typed after "@".
    pub fn group_mentions(&self, chan: Id, word: &str) -> Vec<Item> {
        let guild = self.channels.get(&chan).map_or(0, |c| c.guild_id);
        let may = guild == 0 || self.can_in(chan, EVERYONE);
        let mut out: Vec<Item> = ["everyone", "here"]
            .into_iter()
            .filter(|w| may && w.contains(word))
            .map(|w| item(format!("@{w}"), 0))
            .collect();
        if let Some(g) = self.guild(guild) {
            let mut roles: Vec<_> = g
                .roles
                .values()
                .filter(|r| r.id != g.id && (may || r.mentionable) && r.name.to_lowercase().contains(word))
                .collect();
            roles.sort_by_key(|r| (rank(&r.name.to_lowercase(), word), std::cmp::Reverse(r.position), r.id));
            out.extend(roles.into_iter().map(|r| item(format!("@{}", r.name), r.id)));
        }
        out
    }

    /// The channels and threads of the server that fit what was typed after "#".
    pub fn channel_mentions(&self, chan: Id, word: &str) -> Vec<Item> {
        let guild = self.channels.get(&chan).map_or(0, |c| c.guild_id);
        if guild == 0 {
            return Vec::new();
        }
        let mut found: Vec<_> = self
            .channels
            .values()
            // Categories are not places to go.
            .filter(|c| c.guild_id == guild && c.kind != 4 && c.name.to_lowercase().contains(word))
            .filter(|c| c.is_thread() || self.can_in(c.id, VIEW))
            .collect();
        found.sort_by_key(|c| (rank(&c.name.to_lowercase(), word), c.is_thread(), c.position, c.id));
        found.into_iter().take(8).map(|c| item(format!("#{}", c.name), c.id)).collect()
    }
}

impl App {
    /// Use recent speakers to break ties. A nickname must not hide a username.
    pub(crate) fn mentions(&mut self, guild: Id, word: &str) -> Vec<Item> {
        let recent: Vec<_> = self
            .logs
            .get(&self.chan)
            .into_iter()
            .flat_map(|l| l.msgs.iter().rev())
            .take(50)
            .map(|m| m.author.id)
            .collect();
        let mut people = Vec::new();
        let mut consider = |id| {
            let name = self.d.user_name(id, guild);
            let mut score = rank(&name.to_lowercase(), word);
            if let Some(user) = self.d.users.get(&id).filter(|_| !word.is_empty()) {
                score = score
                    .min(rank(&user.username.to_lowercase(), word))
                    .min(rank(&user.global_name.to_lowercase(), word));
            }
            if score < 4 {
                let last = recent.iter().position(|&n| n == id).unwrap_or(usize::MAX);
                people.push((score, last, id, name));
            }
        };
        if let Some(g) = self.d.guild(guild) {
            for id in g.members.keys() {
                consider(*id);
            }
        } else if let Some(c) = self.d.channels.get(&self.chan) {
            for u in &c.recipients {
                consider(u.id);
            }
        }
        if people.iter().filter(|p| p.0 <= 1).count() < 8 {
            self.ask_for_names(guild, word);
        }
        let groups = self.d.group_mentions(self.chan, word);
        people.sort_unstable_by_key(|p| (p.0, p.1, p.2));
        let mut matches: Vec<_> = people
            .into_iter()
            .take(8 - groups.len().min(4))
            .map(|(score, _, id, name)| (score, item(format!("@{name}"), id)))
            .collect();
        matches.extend(groups.into_iter().map(|g| (rank(&g.0[1..].to_lowercase(), word), g)));
        matches.sort_by_key(|m| m.0);
        matches.into_iter().take(8).map(|m| m.1).collect()
    }

    /// What Fluxer is sent for a name that was picked from the list.
    pub fn mention_token(&self, label: &str, id: Id) -> String {
        let guild = self.guild_of(self.chan);
        if label.starts_with('#') {
            format!("<#{id}>")
        } else if self.d.guild(guild).is_some_and(|g| g.roles.contains_key(&id)) {
            format!("<@&{id}>")
        } else {
            format!("<@{id}>")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Channel, Guild, Mem, Role, User};

    /// A server where everyone holds `perms`, with one mentionable role.
    fn data(perms: u64) -> Data {
        let mut d = Data { me: User { id: 1, ..Default::default() }, ..Default::default() };
        let role = |id, name: &str, permissions, mentionable| {
            (id, Role { id, name: name.into(), permissions, mentionable, ..Default::default() })
        };
        let me = Mem::default();
        d.guilds.push(Guild {
            id: 9,
            owner: 2,
            name: "g".into(),
            icon: String::new(),
            roles: [role(9, "@everyone", perms, false), role(20, "Helpers", 0, true), role(21, "Hosts", 0, false)]
                .into(),
            emojis: vec![],
            stickers: vec![],
            members: [(1, me)].into(),
            threads: true,
            joined: 0,
            ..Default::default()
        });
        d.channels.insert(5, Channel { id: 5, guild_id: 9, name: "den".into(), ..Default::default() });
        d
    }

    #[test]
    fn only_what_may_be_mentioned_is_offered() {
        let names = |d: &Data, word| d.group_mentions(5, word).into_iter().map(|i| i.0).collect::<Vec<_>>();
        let view = 1 << VIEW;
        assert_eq!(names(&data(view), ""), ["@Helpers"]);
        assert_eq!(names(&data(view | 1 << EVERYONE), "h"), ["@here", "@Helpers", "@Hosts"]);
        assert_eq!(data(view).channel_mentions(5, "de").len(), 1);
        assert_eq!(data(0).channel_mentions(5, "de").len(), 0);

        // Another server's emoji takes both the account limit and the permission.
        let mut d = data(1 << EXTERNAL_EMOJI);
        assert!(d.may_use_emoji(5, 9) && !d.may_use_emoji(5, 8));
        d.global_emoji = true;
        assert!(d.may_use_emoji(5, 8));
        let mut d = data(0);
        d.global_emoji = true;
        assert!(!d.may_use_emoji(5, 8));
    }
}
