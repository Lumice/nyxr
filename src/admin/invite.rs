//! Create a link only when someone copies or sends it.
use super::*;

const AGES: [(&str, u32); 7] = [
    ("Never", 0),
    ("30 min", 1800),
    ("1 h", 3600),
    ("6 h", 21600),
    ("12 h", 43200),
    ("1 day", 86400),
    ("7 days", 604800),
];
const USES: [(&str, u32); 7] = [("Unlimited", 0), ("1", 1), ("5", 5), ("10", 10), ("25", 25), ("50", 50), ("100", 100)];

#[derive(Clone, Copy, Debug)]
pub enum Do {
    Age(usize),
    Uses(usize),
    Temporary,
    Copy,
    Send(Id),
}

pub struct Form {
    pub(super) channel: Id,
    age: usize,
    uses: usize,
    temporary: bool,
    pub scroll: f32,
    /// An outstanding request number, or None once delivered.
    sent: std::collections::HashMap<Id, Option<u64>>,
}

impl Data {
    fn invites_allowed(&self, id: Id) -> bool {
        self.channels.get(&id).is_some_and(|c| matches!(c.kind, 0 | 2 | 5 | 13 | 15 | 16))
            && self.gate(id).is_none()
            && self.powers_in(id).is_some_and(|p| p & (1 << INVITE) != 0 && p & (1 << 10) != 0)
            && self.quiet_until(id) == 0
    }

    fn invite_friend(&self, guild: Id, user: Id) -> bool {
        self.friends.get(&user).is_some_and(|r| r.kind == 1)
            && self.guild(guild).is_some_and(|g| !g.members.contains_key(&user))
    }
}

impl crate::net::Http {
    pub(crate) fn invite_link(&self, chan: Id, body: Value) -> Result<String, String> {
        let data = self.call("POST", &format!("/channels/{chan}/invites"), Some(body))?;
        let i: Invite = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        if i.code.is_empty() {
            return Err("The server returned no invite code.".into());
        }
        Ok(format!("{}/{}", self.invite, i.code))
    }
}

impl App {
    pub fn invite_channel(&self, guild: Id) -> Option<Id> {
        let rows = self.d.sidebar_rows(guild, &Default::default(), self.chan, 0);
        rows.into_iter()
            .filter(|&id| self.d.invites_allowed(id))
            .min_by_key(|&id| (id != self.chan, self.d.channels[&id].is_voice()))
    }

    pub fn invite_items(&self, chan: Id) -> Vec<(String, Act)> {
        self.d.invites_allowed(chan).then(|| ("Create invite".into(), Act::Invite(chan))).into_iter().collect()
    }

    pub fn create_invite(&mut self, channel: Id) {
        if self.d.invites_allowed(channel) {
            let guild = self.guild_of(channel);
            for &u in self.d.friends.keys().filter(|&&u| self.d.invite_friend(guild, u)) {
                self.ask.want(guild, u);
            }
            self.over(Popup::Invite(Form {
                channel,
                age: 6,
                uses: 0,
                temporary: false,
                scroll: 0.0,
                sent: Default::default(),
            }));
        }
    }

    pub fn invite_view(&mut self, cv: &mut Canvas, f: &mut Form) {
        let area = self.shell(cv, "Create invite", vec![]);
        if !self.d.invites_allowed(f.channel) {
            self.txt(
                cv,
                "You can't create invites here.",
                area.x,
                area.y + self.px(16.0),
                area.w,
                Face::Ui,
                self.theme.colors.muted,
            );
            return;
        }
        let mut lines = vec![
            Line {
                text: "Expires".into(),
                acts: AGES.iter().enumerate().map(|(i, a)| (a.0, Act::Invitation(Do::Age(i)))).collect(),
                chosen: Some(f.age),
                ..Default::default()
            },
            Line {
                text: "Uses".into(),
                acts: USES.iter().enumerate().map(|(i, a)| (a.0, Act::Invitation(Do::Uses(i)))).collect(),
                chosen: Some(f.uses),
                ..Default::default()
            },
            Line {
                text: "Temporary membership".into(),
                sub: "Ends on disconnect unless given a role".into(),
                on: Some(f.temporary),
                main: Some(Act::Invitation(Do::Temporary)),
                ..Default::default()
            },
        ];
        let guild = self.guild_of(f.channel);
        let mut friends: Vec<_> = self.d.friends.keys().copied().filter(|&u| self.d.invite_friend(guild, u)).collect();
        friends.sort_by_cached_key(|&u| self.d.user_name(u, 0).to_lowercase());
        if !friends.is_empty() && !self.net.http.dms_disabled {
            lines.push(heading("Send in a direct message"));
            for u in friends {
                let (state, acts) = match f.sent.get(&u) {
                    None => ("", vec![("Send invite", Act::Invitation(Do::Send(u)))]),
                    Some(Some(_)) => ("Sending", vec![]),
                    Some(None) => ("Sent", vec![("Open chat", Act::Message(u))]),
                };
                lines.push(Line {
                    text: self.d.user_name(u, 0),
                    friend: Some(u),
                    sub: state.into(),
                    acts,
                    ..Default::default()
                });
            }
        }
        let target = format!("#{}", self.d.chan_name(f.channel));
        let top = vec![("Copy link", Act::Invitation(Do::Copy))];
        f.scroll = self.rows_view(cv, area, (target, top, lines), f.scroll);
    }

    pub fn invitation(&mut self, action: Do) {
        let Some(Popup::Invite(f)) = &mut self.popup else { return };
        let user = match action {
            Do::Age(i) => return f.age = i,
            Do::Uses(i) => return f.uses = i,
            Do::Temporary => return f.temporary = !f.temporary,
            Do::Copy => None,
            Do::Send(u) => Some(u),
        };
        let chan = f.channel;
        let body = json!({"max_age": AGES[f.age].1, "max_uses": USES[f.uses].1, "temporary": f.temporary});
        let guild = self.d.channels.get(&chan).map_or(0, |c| c.guild_id);
        if !self.d.invites_allowed(chan) || user.is_some_and(|u| !self.d.invite_friend(guild, u)) {
            return self.say("That invite is no longer available.");
        }
        let me = self.d.me.id;
        self.nonce += 1;
        let nonce = self.nonce;
        if let Some(u) = user {
            if self.net.http.dms_disabled || f.sent.contains_key(&u) {
                return;
            }
            f.sent.insert(u, Some(nonce));
        } else {
            self.act(Act::Close);
        }
        let known = user.and_then(|u| self.d.dm_with(u));
        self.net.job(move |h| {
            let create = || h.invite_link(chan, body);
            let Some(user) = user else { return Some(create().map_or_else(Ev::Failed, Ev::Invited)) };
            let result = create().and_then(|link| h.send_dm(user, known, me, nonce, link));
            Some(Ev::InviteReply(crate::direct::send::Reply { user, nonce, result }))
        });
    }

    pub fn invite_reply(&mut self, reply: crate::direct::send::Reply) {
        if let Some(Popup::Invite(f)) = &mut self.popup {
            if f.sent.get(&reply.user) == Some(&Some(reply.nonce)) {
                if reply.result.is_ok() {
                    f.sent.insert(reply.user, None);
                } else {
                    f.sent.remove(&reply.user);
                }
            }
        }
        self.delivered(reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_visible_channel_with_invite_permission_can_be_used() {
        let mut d = Data::default();
        d.me.id = 1;
        let mut g = Guild { id: 2, owner: 9, ..Default::default() };
        g.members.insert(1, Mem::default());
        d.guilds.push(g);
        let mut c = Channel { id: 3, guild_id: 2, ..Default::default() };
        c.permission_overwrites.push(Overwrite { id: 1, allow: 1024, ..Default::default() });
        d.channels.insert(3, c);
        assert!(!d.invites_allowed(3));
        d.channels.get_mut(&3).unwrap().permission_overwrites[0].allow |= 1;
        assert!(d.invites_allowed(3));
        d.channels.get_mut(&3).unwrap().nsfw_override = Some(true);
        assert!(!d.invites_allowed(3));
        d.channels.get_mut(&3).unwrap().nsfw_override = None;
        d.channels.get_mut(&3).unwrap().kind = 4;
        assert!(!d.invites_allowed(3));
    }
}
