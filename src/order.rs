//! Where channels and roles stand, and who may use a channel.

use crate::admin::{req, Admin, Line, Listing, Page, PERMS};
use crate::app::*;
use crate::model::*;
use serde_json::{json, Value};

/// The groups a category keeps apart: writing, talking, and categories themselves.
fn rank(c: &Channel) -> u8 {
    match c.kind {
        2 | 13 => 1,
        4 => 2,
        _ => 0,
    }
}

impl Data {
    /// The channels in a category, or outside of any, the way Fluxer orders them.
    fn siblings(&self, guild: Id, parent: Id) -> Vec<&Channel> {
        let cat = |id: Id| self.channels.get(&id).is_some_and(|c| c.kind == 4);
        let home = |c: &Channel| if cat(c.parent_id) { c.parent_id } else { 0 };
        let mut v: Vec<&Channel> =
            self.channels.values().filter(|c| c.guild_id == guild && !c.is_thread() && home(c) == parent).collect();
        v.sort_by_key(|c| (if parent == 0 { 0 } else { rank(c) }, c.position, c.id));
        v
    }

    /// Where a channel goes when it is moved by one place: its category, and the
    /// channel before it there. None if it is already at the end.
    fn moved(&self, id: Id, up: bool) -> Option<(Id, Id)> {
        let c = self.channels.get(&id)?;
        let home = if self.channels.get(&c.parent_id).is_some_and(|p| p.kind == 4) { c.parent_id } else { 0 };
        let all = self.siblings(c.guild_id, home);
        let same: Vec<Id> = all.iter().filter(|x| rank(x) == rank(c)).map(|x| x.id).collect();
        let i = same.iter().position(|x| *x == id)?;
        let rest: Vec<Id> = all.iter().map(|x| x.id).filter(|x| *x != id).collect();
        if !up && i + 1 < same.len() {
            return Some((home, same[i + 1]));
        }
        if up && i > 0 {
            let at = rest.iter().position(|x| *x == same[i - 1])?;
            return Some((home, if at == 0 { 0 } else { rest[at - 1] }));
        }
        if c.kind == 4 {
            return None;
        }
        // On to the next category.
        let mut homes = vec![0];
        homes.extend(self.siblings(c.guild_id, 0).iter().filter(|x| x.kind == 4).map(|x| x.id));
        let h = homes.iter().position(|x| *x == home)?;
        let to = *homes.get(if up { h.checked_sub(1)? } else { h + 1 })?;
        let there = self.siblings(c.guild_id, to);
        let last = |most: u8| there.iter().rfind(|x| rank(x) <= most).map_or(0, |x| x.id);
        let before = match (up, rank(c)) {
            (true, r) => last(r),
            (false, 0) => 0,
            (false, r) => last(r - 1),
        };
        Some((to, before))
    }
}

/// What an overwrite says about one permission.
fn says(o: Option<&Overwrite>, bit: u8) -> Option<bool> {
    let o = o?;
    if o.allow & (1 << bit) != 0 {
        Some(true)
    } else {
        (o.deny & (1 << bit) != 0).then_some(false)
    }
}

impl App {
    /// Buttons that move a channel by one place.
    pub fn move_acts(&self, id: Id) -> Vec<(&'static str, Act)> {
        let Some(c) = self.d.channels.get(&id) else { return vec![] };
        let word = |id: Id| if id == 0 { Value::Null } else { json!(id.to_string()) };
        let step = |name, up| {
            let (parent, before) = self.d.moved(id, up)?;
            // Permissions stay as they are, so a move never opens a channel up.
            let b = json!([{"id": id.to_string(), "parent_id": word(parent), "preceding_sibling_id": word(before),
                            "lock_permissions": false}]);
            Some((name, Act::Do(Box::new(req("PATCH", format!("/guilds/{}/channels", c.guild_id), b, "")))))
        };
        [step("Up", true), step("Down", false)].into_iter().flatten().collect()
    }

    /// Buttons that move a role by one place. `roles` is highest first, and only
    /// those this account may move.
    pub fn role_moves(&self, g: Id, roles: &[Id], id: Id) -> Vec<(&'static str, Act)> {
        let Some(i) = roles.iter().position(|r| *r == id) else { return vec![] };
        let step = |name, a: usize, b: usize| {
            let mut v = roles.to_vec();
            v.swap(a, b);
            let n = v.len();
            let v: Vec<Value> =
                v.iter().enumerate().map(|(i, r)| json!({"id": r.to_string(), "position": n - i})).collect();
            (name, Act::Do(Box::new(req("PATCH", format!("/guilds/{g}/roles"), json!(v), ""))))
        };
        let mut v = Vec::new();
        if i > 0 {
            v.push(step("Up", i, i - 1));
        }
        if i + 1 < roles.len() {
            v.push(step("Down", i, i + 1));
        }
        v
    }

    /// Whom a channel treats differently from the rest of the server.
    pub fn access_lines(&self, a: &Admin, chan: Id, who: Id) -> Listing {
        let gone = || ("This channel is gone.".into(), vec![], vec![]);
        let (Some(c), Some(guild)) = (self.d.channels.get(&chan), self.d.guild(a.guild)) else { return gone() };
        let g = guild.id;
        let over = |id: Id| c.permission_overwrites.iter().find(|o| o.id == id);
        if who == 0 {
            let mut roles: Vec<&Role> = guild.roles.values().collect();
            roles.sort_by_key(|r| (r.id != g, -r.position, r.id));
            let line = |id: Id, text: String, color: u32| {
                let n = over(id).map_or(0, |o| (o.allow | o.deny).count_ones());
                let sub = match n {
                    0 => String::new(),
                    1 => "1 permission differs".into(),
                    n => format!("{n} permissions differ"),
                };
                let col = (color != 0).then(|| self.theme.readable(color));
                Line { text, sub, col, main: Some(Act::Admin(g, Page::Access(chan, id))), ..Default::default() }
            };
            let mut rows: Vec<Line> = roles.iter().map(|r| line(r.id, r.name.clone(), r.color)).collect();
            let people = c.permission_overwrites.iter().filter(|o| !guild.roles.contains_key(&o.id));
            rows.extend(people.map(|o| line(o.id, self.d.user_name(o.id, g), 0)));
            return (
                format!("Who can use {}{}", c.mark(), c.name),
                vec![("Back", Act::Admin(g, Page::Channels))],
                rows,
            );
        }
        let role = guild.roles.get(&who);
        let name = role.map_or_else(|| self.d.user_name(who, g), |r| r.name.clone());
        let path = format!("/channels/{chan}/permissions/{who}");
        let mut top = vec![("Back", Act::Admin(g, Page::Access(chan, 0)))];
        let now = over(who);
        if now.is_some() {
            top.push(("Reset", Act::Do(Box::new(req("DELETE", path.clone(), Value::Null, "")))));
        }
        let (allow, deny) = now.map_or((0, 0), |o| (o.allow, o.deny));
        let put = |allow: u64, deny: u64| {
            let kind = u8::from(role.is_none());
            let b = json!({"type": kind, "allow": allow.to_string(), "deny": deny.to_string()});
            Act::Do(Box::new(req("PUT", path.clone(), b, "")))
        };
        let col = &self.theme.colors;
        let rows = PERMS.iter().filter(|p| applies(c, p.0)).map(|&(bit, text)| {
            let b = 1u64 << bit;
            let is = says(now, bit);
            let mut acts = Vec::new();
            // Nobody can hand out what they don't have themselves.
            if self.d.can_in(chan, bit) {
                for (label, want, act) in [
                    ("Allow", Some(true), put(allow | b, deny & !b)),
                    ("Deny", Some(false), put(allow & !b, deny | b)),
                    ("As usual", None, put(allow & !b, deny & !b)),
                ] {
                    if is != want {
                        acts.push((label, act));
                    }
                }
            }
            let (sub, tint) = match is {
                Some(true) => ("allowed here", Some(col.accent)),
                Some(false) => ("denied here", Some(col.danger)),
                None => ("", None),
            };
            Line { text: text.into(), sub: sub.into(), col: tint, acts, ..Default::default() }
        });
        (format!("{name} in {}{}", c.mark(), c.name), top, rows.collect())
    }
}

/// Whether a permission means anything in one channel.
fn applies(c: &Channel, bit: u8) -> bool {
    use crate::admin::*;
    let server = matches!(bit, ADMIN | KICK | BAN | GUILD | AUDIT | NICKS | OWN_NICK | TIMEOUT | EXPRESSIONS);
    let voice = matches!(bit, 8 | 9 | 20..=25);
    let stage = matches!(bit, 32 | 55);
    !server
        && match c.kind {
            2 => !stage,
            4 => true,
            // Whether someone may speak there is not a permission.
            13 => !matches!(bit, 8 | 21 | 23 | 25),
            _ => !voice && !stage,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loose text 1 and 2, category 10 with text 11, 12 and voice 13, empty
    /// category 20, category 30 with voice 31.
    fn data() -> Data {
        let mut d = Data::default();
        for (id, kind, position, parent_id) in [
            (1, 0, 0, 0),
            (2, 0, 1, 0),
            (10, 4, 2, 0),
            (11, 0, 3, 10),
            (12, 15, 4, 10),
            (13, 2, 5, 10),
            (20, 4, 6, 0),
            (30, 4, 7, 0),
            (31, 2, 8, 30),
        ] {
            d.channels.insert(id, Channel { id, kind, position, parent_id, guild_id: 9, ..Default::default() });
        }
        d
    }

    #[test]
    fn channels_move_within_and_between_categories() {
        let d = data();
        for (id, up, to) in [
            (2, true, Some((0, 0))),
            (1, true, None),
            (1, false, Some((0, 2))),
            // Out of the list above, to the top of the first category.
            (2, false, Some((10, 0))),
            (11, true, Some((0, 2))),
            (12, true, Some((10, 0))),
            (12, false, Some((20, 0))),
            // Voice stays below writing.
            (13, true, Some((0, 2))),
            (31, true, Some((20, 0))),
            (13, false, Some((20, 0))),
            (31, false, None),
            // Categories move past each other, not into each other.
            (20, true, Some((0, 2))),
            (10, true, None),
            (10, false, Some((0, 20))),
            (30, false, None),
        ] {
            assert_eq!(d.moved(id, up), to, "channel {id}, up {up}");
        }
    }
}
