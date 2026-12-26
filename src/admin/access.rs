//! Channel permissions for one role, or for a member with several roles.

use super::*;

const VIEW: u8 = 10;

impl Guild {
    pub(super) fn role_powers(&self, roles: &[Id]) -> u64 {
        let bits = roles.iter().chain([&self.id]).filter_map(|r| self.roles.get(r)).fold(0, |a, r| a | r.permissions);
        if bits & (1 << ADMIN) != 0 {
            u64::MAX
        } else {
            bits
        }
    }

    /// The order on the wire doesn't matter. An allow on any role beats
    /// denies on other roles, then a personal exception wins over both.
    pub(super) fn resolve<'a>(
        &self,
        base: u64,
        roles: &[Id],
        user: Option<Id>,
        rules: impl Iterator<Item = &'a Overwrite>,
    ) -> u64 {
        if base == u64::MAX {
            return base;
        }
        let mut steps = [(0, 0); 3];
        for rule in rules {
            let at = if rule.id == self.id {
                0
            } else if Some(rule.id) == user {
                2
            } else if roles.contains(&rule.id) {
                1
            } else {
                continue;
            };
            steps[at].0 |= rule.allow;
            steps[at].1 |= rule.deny;
        }
        steps.into_iter().fold(base, |p, (allow, deny)| (p & !deny) | allow)
    }

    pub(crate) fn outcome(&self, c: &Channel, who: Id) -> Option<u64> {
        if who == self.owner && who != 0 {
            return Some(u64::MAX);
        }
        let single = [who];
        let (roles, user) = if self.roles.contains_key(&who) {
            (single.as_slice(), None)
        } else {
            (self.members.get(&who)?.roles.as_slice(), Some(who))
        };
        Some(self.resolve(self.role_powers(roles), roles, user, c.permission_overwrites.iter()))
    }
}

impl Data {
    pub(crate) fn edits_access(&self, chan: Id) -> bool {
        let need = (1 << CHANNELS) | (1 << ROLES);
        self.powers_in(chan).is_some_and(|p| p & need == need)
    }

    /// Block a change that would take away the editor's own access or
    /// grant something they lack, including by removing a deny.
    pub(crate) fn may_replace(&self, c: &Channel, next: &Overwrite) -> bool {
        let Some(g) = self.guild(c.guild_id) else { return false };
        if g.owner == self.me.id {
            return true;
        }
        let Some(member) = g.members.get(&self.me.id) else { return false };
        let Some(mine) = self.powers_in(c.id) else { return false };
        let old = c.permission_overwrites.iter().find(|r| r.id == next.id);
        let (allow, deny) = old.map_or((0, 0), |r| (r.allow, r.deny));
        let grants = (next.allow & !allow) | (deny & !next.deny);
        if grants & !mine != 0 {
            return false;
        }
        let rules = c.permission_overwrites.iter().filter(|r| r.id != next.id).chain([next]);
        let after = g.resolve(self.powers(g.id), &member.roles, Some(self.me.id), rules);
        mine & !after == 0
    }
}

pub(crate) fn result(bits: u64, bit: u8) -> &'static str {
    if bits == u64::MAX {
        "Administrator"
    } else if bit != VIEW && bits & (1 << VIEW) == 0 {
        "Channel hidden"
    } else if bits & (1 << bit) == 0 {
        "No"
    } else {
        "Yes"
    }
}

impl App {
    /// Don't reinterpret an open role overwrite as a personal exception.
    pub(crate) fn role_gone(&mut self, guild: Id, role: Id) {
        let page = self.popup.as_ref().filter(|p| p.stays()).or(self.under.as_deref());
        let Some(Popup::Admin(a)) = page else { return };
        if a.guild != guild {
            return;
        }
        let back = match a.page {
            Page::Role(id) | Page::AsRole(id) if id == role => Page::Roles,
            Page::CopyAccess(c, id) | Page::Access(c, id) if id == role => Page::Access(c, 0),
            Page::Members if a.members.role == role => {
                if !matches!(self.popup, Some(Popup::Admin(_))) {
                    self.popup = self.under.take().map(|p| *p);
                }
                if let Some(Popup::Admin(a)) = &mut self.popup {
                    a.members.role = 0;
                    a.marked.clear();
                    a.rows = None;
                    a.scroll = 0.0;
                }
                Page::Members
            }
            _ => return,
        };
        self.admin(guild, back);
        self.say("This role was deleted.");
    }

    /// A read-only view, separate from the account's own channel list.
    pub(super) fn as_role(&self, g: &Guild, id: Id) -> Listing {
        let top = vec![("Back", Act::Admin(g.id, Page::Role(id)))];
        let Some(role) = g.roles.get(&id) else { return ("This role is gone.".into(), top, vec![]) };
        if !self.d.can(g.id, ROLES) {
            return ("You can no longer manage roles.".into(), vec![], vec![]);
        }
        let all = crate::view::guild_rows(&self.d, g.id, &Default::default(), 0);
        let rows = all
            .into_iter()
            .filter_map(|id| {
                let c = self.d.channels.get(&id)?;
                if c.is_thread() || !self.d.sees(id) {
                    return None;
                }
                let p = g.outcome(c, role.id)?;
                let sub = if p & (1 << VIEW) == 0 {
                    "Hidden"
                } else if c.kind == 4 {
                    "Visible"
                } else if c.is_voice() {
                    if p & (1 << 20) != 0 {
                        "Can join"
                    } else {
                        "Cannot join"
                    }
                } else if p & (1 << SEND) != 0 {
                    "Can write"
                } else {
                    "Read only"
                };
                let acts = if self.d.edits_access(id) {
                    vec![("Permissions", Act::Admin(g.id, Page::Access(id, role.id)))]
                } else {
                    vec![]
                };
                Some(Line { text: format!("{}{}", c.mark(), c.name), sub: sub.into(), acts, ..Default::default() })
            })
            .collect();
        let label = if id == g.id { role.name.clone() } else { format!("@everyone and {} only", role.name) };
        (label, top, rows)
    }

    /// Copy only this role's overrides. Personal exceptions and the rest of
    /// the destination channel stay as they are.
    pub(super) fn copy_access(&self, g: &Guild, target: Id, who: Id) -> Listing {
        let top = vec![("Back", Act::Admin(g.id, Page::Access(target, who)))];
        let Some(c) = self.d.channels.get(&target).filter(|c| c.guild_id == g.id && self.d.edits_access(target)) else {
            return ("You can't edit this channel.".into(), top, vec![]);
        };
        let Some(role) = g.roles.get(&who) else { return ("This role is gone.".into(), top, vec![]) };
        let current = c.permission_overwrites.iter().find(|o| o.id == who);
        let all = crate::view::guild_rows(&self.d, g.id, &Default::default(), 0);
        let rows: Vec<_> = all
            .into_iter()
            .filter_map(|id| {
                let from = self.d.channels.get(&id)?;
                if from.kind != c.kind || id == target || !self.d.edits_access(id) || !self.d.sees(id) {
                    return None;
                }
                let rule = from.permission_overwrites.iter().find(|o| o.id == who)?;
                if rule.allow | rule.deny == 0
                    || current.is_some_and(|old| (old.allow, old.deny) == (rule.allow, rule.deny))
                    || !self.d.may_replace(c, rule)
                {
                    return None;
                }
                let path = format!("/channels/{target}/permissions/{who}");
                let body = json!({"type":0, "allow":rule.allow.to_string(), "deny":rule.deny.to_string()});
                let what = format!(
                    "Replace {} permissions in {}{} with those from {}{}?",
                    role.name,
                    c.mark(),
                    c.name,
                    from.mark(),
                    from.name
                );
                let main = Some(sure(what, req("PUT", path, body, "Permissions copied.").overwrite(c, who)));
                let sub = format!("{} allowed, {} denied", rule.allow.count_ones(), rule.deny.count_ones());
                Some(Line { text: format!("{}{}", from.mark(), from.name), sub, main, ..Default::default() })
            })
            .collect();
        let note = if rows.is_empty() {
            "No other channels with different overrides you can copy.".into()
        } else {
            format!("Copy overrides for {} into {}{}", role.name, c.mark(), c.name)
        };
        (note, top, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_combines_everyone_and_one_role_without_the_editors_access() {
        let mut g = Guild { id: 9, owner: 1, ..Default::default() };
        for (id, permissions) in [(9, 1 << VIEW), (20, 1 << SEND), (21, 1 << ADMIN)] {
            g.roles.insert(id, Role { id, permissions, ..Default::default() });
        }
        let mut c = Channel { id: 5, guild_id: 9, ..Default::default() };
        c.permission_overwrites.push(Overwrite { id: 9, allow: 0, deny: 1 << SEND });
        assert_eq!(result(g.outcome(&c, 20).unwrap(), SEND), "No");
        c.permission_overwrites.push(Overwrite { id: 20, allow: 1 << SEND, deny: 0 });
        assert_eq!(result(g.outcome(&c, 20).unwrap(), SEND), "Yes");
        assert_eq!(result(g.outcome(&c, 9).unwrap(), SEND), "No");
        assert_eq!(g.outcome(&c, 21), Some(u64::MAX));
        assert_eq!(g.outcome(&c, 22), None);
        c.permission_overwrites[0].deny |= 1 << VIEW;
        assert_eq!(result(g.outcome(&c, 20).unwrap(), SEND), "Channel hidden");
        let mut d = Data::default();
        d.me.id = 2;
        g.members.insert(2, Member::default().into());
        d.guilds.push(g);
        d.channels.insert(5, c.clone());
        assert!(!d.may_replace(&c, &Overwrite { id: 9, allow: 0, deny: 0 }));
    }
}
