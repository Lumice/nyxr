//! What the composer completes besides people and emoji: everyone, here, roles
//! and channels, as far as the account may use them.

use crate::app::{Act, App, Complete, Data};
use crate::canvas::{Canvas, Rect};
use crate::compose::Means;
use crate::mark::Standing;
use crate::model::{Emoji, Id};
use crate::view::Face;

/// The permission to mention everyone, here and any role.
const EVERYONE: u8 = 17;
const VIEW: u8 = 10;
const EXTERNAL_EMOJI: u8 = 18;

/// The most people, and the most of everyone, here and roles, that are offered.
const PEOPLE: usize = 10;
const GROUPS: usize = 10;

/// A line of the list.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Item {
    pub label: String,
    /// What stands at its right end.
    pub about: String,
    /// What it puts in.
    pub put: String,
    /// The picture in front of it: a custom emoji or a sticker.
    pub emoji: Option<Emoji>,
    /// Who or what it is, if that becomes a chip.
    pub means: Option<Means>,
}

impl Item {
    pub fn plain(label: impl Into<String>, put: impl Into<String>) -> Self {
        Item { label: label.into(), put: put.into(), ..Default::default() }
    }

    /// An ordinary emoji and its name.
    pub fn glyph(emoji: &str, name: &str) -> Self {
        Item { means: Some(Means::Itself), ..Self::plain(format!("{emoji} {name}"), format!("{emoji} ")) }
    }

    fn mention(label: String, means: Means) -> Self {
        Item { put: format!("{label} "), label, means: Some(means), ..Default::default() }
    }
}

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
            .map(|w| {
                let who = if w == "here" { "everyone online" } else { "everyone" };
                let about = format!("Notify {who} who has permission to view this channel.");
                Item { about, ..Item::mention(format!("@{w}"), Means::Itself) }
            })
            .collect();
        if let Some(g) = self.guild(guild) {
            let mut roles: Vec<_> = g
                .roles
                .values()
                .filter(|r| r.id != g.id && (may || r.mentionable) && r.name.to_lowercase().contains(word))
                .collect();
            roles.sort_by_key(|r| (rank(&r.name.to_lowercase(), word), std::cmp::Reverse(r.position), r.id));
            out.extend(roles.into_iter().map(|r| Item {
                about: "Notify users with this role who have permission to view this channel.".into(),
                ..Item::mention(format!("@{}", r.name), Means::Role(r.id))
            }));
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
        found.into_iter().take(8).map(|c| Item::mention(format!("#{}", c.name), Means::Channel(c.id))).collect()
    }
}

impl App {
    /// People come before everyone, here and roles, unless one of those fits better. Who
    /// spoke last breaks ties. A nickname must not hide a username.
    pub(crate) fn mentions(&mut self, guild: Id, word: &str) -> Vec<Item> {
        let recent = self.talkers();
        let me = self.d.me.id;
        let mut people = Vec::new();
        let mut consider = |id| {
            let name = self.d.user_name(id, guild);
            let mut score = rank(&name.to_lowercase(), word);
            if let Some(user) = self.d.users.get(&id).filter(|_| !word.is_empty()) {
                score = score
                    .min(rank(&user.username.to_lowercase(), word))
                    .min(rank(&user.global_name.to_lowercase(), word));
                if word.contains('#') || word.parse() == Ok(id) {
                    score = score.min(rank(&user.handle().to_lowercase(), word)).min(4 * u8::from(word.contains('#')));
                }
            }
            // Hardly anyone means themselves.
            if score < 4 && !(word.is_empty() && id == me) {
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
        if people.iter().filter(|p| p.0 <= 1).count() < PEOPLE {
            self.ask_for_names(guild, word.split('#').next().unwrap_or_default());
        }
        people.sort_unstable_by_key(|p| (p.0, p.1, p.2));
        people.truncate(PEOPLE);
        let best = people.first().map_or(4, |p| p.0);
        let line = |(_, _, id, name): (u8, usize, Id, String)| Item {
            about: self.d.users.get(&id).map(|u| u.handle()).unwrap_or_default(),
            ..Item::mention(format!("@{name}"), Means::User(id))
        };
        let mut people: Vec<_> = people.into_iter().map(line).collect();
        let mut groups = self.d.group_mentions(self.chan, word);
        groups.truncate(GROUPS);
        let better = groups.iter().any(|g| rank(&g.label[1..].to_lowercase(), word) < best);
        let (first, then) = if better { (&mut groups, &mut people) } else { (&mut people, &mut groups) };
        first.append(then);
        std::mem::take(first)
    }

    /// Whether someone is here, as far as that is known without asking.
    fn seen(&self, user: Id) -> Standing {
        if self.offline.is_some() {
            return Standing::Unknown;
        }
        if user == self.d.me.id || self.d.is_friend(user) {
            return Standing::Is(self.d.mark(user));
        }
        let listed = || self.people.as_ref().and_then(|p| p.mark(user));
        self.told.marks.get(&user).copied().or_else(listed).map_or(Standing::Unknown, Standing::Is)
    }

    /// The list of people and roles, as wide as the message box.
    pub(crate) fn names_view(&mut self, cv: &mut Canvas, area: Rect, bottom: i32) {
        let Some(comp) = self.comp.take() else { return };
        let t = self.theme.clone();
        let c = &t.colors;
        let (rh, p, gap) = (self.px(if self.touch.on { 48. } else { 40. }), self.px(4.0), self.px(8.0));
        let (head, rule) = (self.px(30.0), self.px(9.0));
        let person = |i: &Item| matches!(i.means, Some(Means::User(_)));
        // Where each line is, below a title for the people and a rule between both kinds.
        let (mut y, mut tops, mut title, mut line) = (0, Vec::new(), None, None);
        for (n, i) in comp.items.iter().enumerate() {
            if n > 0 && person(i) != person(&comp.items[n - 1]) {
                line = Some(y);
                y += rule;
            }
            if person(i) && title.is_none() {
                title = Some(y);
                y += head;
            }
            tops.push(y);
            y += rh;
        }
        let room = (bottom - area.y - self.px(self.metrics().header) - 2 * p).max(rh + 2 * p);
        let h = (y + 2 * p).min(room);
        let r = Rect::new(self.area_box.x, bottom - h, self.area_box.w, h);
        let view = r.inset(p);
        let mut scroll = comp.scroll;
        if comp.seen != Some(comp.sel) {
            let top = if comp.sel == 0 { 0 } else { tops[comp.sel] };
            scroll = scroll.clamp((tops[comp.sel] + rh - view.h) as f32, top.max(0) as f32);
        }
        scroll = scroll.clamp(0.0, (y - view.h).max(0) as f32);
        self.panel(cv, r);
        let from = view.y - scroll as i32;
        let guild = self.guild_of(self.chan);
        let old = cv.push_clip(view);
        if let Some(y) = title {
            self.txt(cv, "Members", view.x + gap, from + y + head / 2, view.w - 2 * gap, Face::Small, c.muted);
        }
        if let Some(y) = line {
            cv.fill(Rect::new(view.x, from + y + rule / 2, view.w, self.px(1.0)), c.border);
        }
        for (n, i) in comp.items.iter().enumerate() {
            let row = Rect::new(view.x, from + tops[n], view.w, rh);
            let seen = row.intersect(&view);
            if seen.empty() {
                continue;
            }
            let on = n == comp.sel;
            let under = match on {
                true => c.selected,
                false if self.hot(&seen) => c.hover,
                false => c.raised,
            };
            if under != c.raised {
                cv.rrect(row, self.px(t.shape.radius as f32), under);
            }
            let (mut x, mid) = (row.x + gap, row.y + rh / 2);
            let mut col = if on { c.selected_text } else { c.text };
            let mut name = i.label.as_str();
            match i.means {
                Some(Means::User(u)) => {
                    let s = self.px(24.0);
                    let face = Rect::new(x, mid - s / 2, s, s);
                    if let Some(user) = self.d.users.get(&u).cloned() {
                        self.avatar_in(cv, &seen, face, &user, guild);
                    }
                    let standing = self.seen(u);
                    self.standing_view(cv, face, standing, under);
                    x += s + gap;
                    name = &i.label[1..];
                }
                // A role is written in its colour, which tells it from a person.
                Some(Means::Role(id)) if !on => {
                    let role = self.d.guild(guild).and_then(|g| g.roles.get(&id)).filter(|r| r.color != 0);
                    col = role.map_or(col, |r| t.readable(0xff00_0000 | r.color));
                }
                _ => {}
            }
            let end = row.right() - gap;
            let about = self.tw(&i.about, Face::Small).min((end - x) * 3 / 5);
            let w = self.txt(cv, name, x, mid, (end - x - about - 2 * gap).max(rh), Face::Ui, col);
            if end - about > x + w + gap {
                self.txt(
                    cv,
                    &i.about,
                    end - about,
                    mid,
                    about,
                    Face::Small,
                    if on { c.selected_text } else { c.muted },
                );
            }
            self.on(seen, Act::Complete(n));
        }
        cv.clip = old;
        self.comp = Some(Complete { scroll, seen: Some(comp.sel), area: r, ..comp });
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
        let names = |d: &Data, word| d.group_mentions(5, word).into_iter().map(|i| i.label).collect::<Vec<_>>();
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
