//! Group direct messages: starting one, who is in it, its name and picture.

use crate::admin::{ask, req, sure, Line, Listing};
use crate::app::{Act, App, Data, Popup};
use crate::canvas::{Canvas, Rect};
use crate::friends::Circle;
use crate::model::*;
use crate::net::Ev;
use serde::Deserialize;
use serde_json::{json, Value};

/// A group holds this many people, this account included.
pub const MOST: u64 = 100;

#[derive(Clone, Debug)]
pub enum Do {
    /// Choose people for a new group (0) or for one there is.
    Pick(Id),
    Toggle(Id),
    Go,
    Picture(Id),
    Link(Id),
    Invites(Id),
    /// Group, omit the notice, remove my messages.
    Leave(Id, bool, bool),
}

/// The friends to choose from.
#[derive(Default)]
pub struct Pick {
    chan: Id,
    chosen: Vec<Id>,
    pub q: String,
    pub links: Option<Result<Vec<crate::admin::Invite>, String>>,
    pub scroll: f32,
}

/// Someone came into a group or left it.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Change {
    #[serde(deserialize_with = "id")]
    channel_id: Id,
    user: User,
}

pub enum Reply {
    Joined(Box<Change>),
    Left(Box<Change>),
    Picture(String, Vec<u8>),
    Invites(Id, Result<Vec<crate::admin::Invite>, String>),
}

impl App {
    pub fn group_act(&mut self, d: Do) {
        match d {
            Do::Pick(chan) => self.over(Popup::Group(Pick { chan, ..Default::default() })),
            Do::Toggle(u) => {
                let Some(Popup::Group(p)) = &mut self.popup else { return };
                match p.chosen.iter().position(|c| *c == u) {
                    Some(i) => drop(p.chosen.remove(i)),
                    None if p.chosen.len() >= self.d.group_room(p.chan) => {
                        return self.say("No room left. Deselect someone first.");
                    }
                    None => p.chosen.push(u),
                }
            }
            Do::Go => return self.group_go(),
            Do::Leave(chan, quiet, erase) => self.group_leave(chan, quiet, erase),
            Do::Link(chan) => {
                if self.d.group_room(chan) == 0 || self.cfg.streamer {
                    return;
                }
                self.net.side(move |h| {
                    let result = h.invite_link(chan, json!({"max_age": 86400}));
                    Some(result.map_or_else(Ev::Failed, Ev::Invited))
                });
            }
            Do::Invites(chan) => {
                if !self.d.owns_group(chan) {
                    return;
                }
                self.over(Popup::Group(Pick { chan, links: Some(Err("Loading".into())), ..Default::default() }));
                self.net.side(move |h| {
                    let links = h.get(&format!("/channels/{chan}/invites"));
                    Some(Ev::Groups(Reply::Invites(chan, links)))
                });
            }
            Do::Picture(chan) => {
                self.picture_for = chan;
                return self.pick(false, |n, d| Ev::Groups(Reply::Picture(n, d)));
            }
        }
        self.all();
    }

    fn group_go(&mut self) {
        let Some(Popup::Group(p)) = &self.popup else { return };
        let (chan, chosen) = (p.chan, p.chosen.clone());
        if chosen.is_empty() {
            return self.say("Choose someone first.");
        }
        if chosen.len() > self.d.group_room(chan) {
            return self.say("There is less room now. Choose fewer people.");
        }
        self.popup = None;
        self.under = None;
        self.net.side(move |h| {
            if chan == 0 {
                let ids: Vec<String> = chosen.iter().map(Id::to_string).collect();
                let r = h.call("POST", "/users/@me/channels", Some(json!({"recipients": ids})));
                return Some(match r.and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
                    Ok(c) => Ev::Direct(Box::new(c)),
                    Err(e) => Ev::Failed(e),
                });
            }
            let add = |u| h.call("PUT", &format!("/channels/{chan}/recipients/{u}"), None);
            chosen.into_iter().find_map(|u| add(u).err()).map(Ev::Failed)
        });
        self.all();
    }

    pub fn group_reply(&mut self, r: Reply) {
        match r {
            Reply::Joined(x) => {
                self.d.users.entry(x.user.id).or_insert_with(|| x.user.clone());
                let me = self.d.me.id;
                if let Some(c) = self.d.channels.get_mut(&x.channel_id) {
                    if x.user.id != me && !c.recipients.iter().any(|u| u.id == x.user.id) {
                        c.recipients.push(x.user);
                    }
                }
            }
            Reply::Left(x) => {
                if let Some(c) = self.d.channels.get_mut(&x.channel_id) {
                    c.recipients.retain(|u| u.id != x.user.id);
                }
            }
            Reply::Invites(chan, links) => {
                if let Some(Popup::Group(p)) = &mut self.popup {
                    if p.chan == chan && p.links.is_some() {
                        p.links = Some(links);
                    }
                }
            }
            Reply::Picture(file, data) => {
                let chan = self.picture_for;
                match crate::admin::data_url(&file, &data) {
                    Ok(icon) => {
                        self.request(req("PATCH", format!("/channels/{chan}"), json!({"type": 3, "icon": icon}), ""))
                    }
                    Err(e) => self.say(e),
                }
            }
        }
        self.all();
    }

    pub fn group_picture(&self, c: &Channel) -> Option<String> {
        (c.kind == 3 && !c.icon.is_empty())
            .then(|| format!("{}/icons/{}/{}.webp?size=128&animated=false", self.net.http.media, c.id, c.icon))
    }

    /// Menu entries of a group.
    pub fn group_items(&self, chan: Id) -> Vec<(String, Act)> {
        let Some(c) = self.d.channels.get(&chan).filter(|c| c.kind == 3) else { return vec![] };
        let path = format!("/channels/{chan}");
        let name = self.d.chan_name(chan);
        let mut v = Vec::new();
        if self.d.group_room(chan) > 0 {
            v.push(("Add people".into(), Act::Group(Do::Pick(chan))));
            if !self.cfg.streamer {
                v.push(("Copy one-day invite".into(), Act::Group(Do::Link(chan))));
            }
        }
        if self.d.owns_group(chan) {
            v.push(("Manage invites".into(), Act::Group(Do::Invites(chan))));
        }
        let rename = req("PATCH", path.clone(), json!({"type": 3}), "");
        let ask = ask(format!("Rename {name}"), &c.name, "Group name", "name", rename);
        v.push(("Rename group".into(), ask));
        v.push(("Change picture".into(), Act::Group(Do::Picture(chan))));
        if !c.icon.is_empty() {
            let r = req("PATCH", path.clone(), json!({"type": 3, "icon": null}), "");
            v.push(("Remove picture".into(), Act::Do(Box::new(r))));
        }
        v.push(("Leave group".into(), Act::Group(Do::Leave(chan, false, false))));
        v
    }

    fn group_leave(&mut self, chan: Id, quiet: bool, erase: bool) {
        if !self.d.channels.get(&chan).is_some_and(|c| c.kind == 3) {
            return;
        }
        let query = match (quiet, erase) {
            (false, false) => "",
            (true, false) => "?silent=true",
            (false, true) => "?delete_messages=true",
            (true, true) => "?silent=true&delete_messages=true",
        };
        let leave = req("DELETE", format!("/channels/{chan}{query}"), Value::Null, "");
        let confirm = if erase {
            sure("Permanently delete all my messages and leave".into(), leave)
        } else {
            Act::Do(Box::new(leave))
        };
        let state = |on| if on { "on" } else { "off" };
        let items = vec![
            (format!("Leave silently ({})", state(quiet)), Act::Group(Do::Leave(chan, !quiet, erase))),
            (format!("Delete my messages ({})", state(erase)), Act::Group(Do::Leave(chan, quiet, !erase))),
            crate::admin::gap(),
            (format!("Leave {}", self.d.chan_name(chan)), confirm),
            ("Cancel".into(), Act::Close),
        ];
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    fn group_listing(&self, p: &Pick) -> Listing {
        let there = self.d.channels.get(&p.chan).map(|c| c.recipients.as_slice()).unwrap_or_default();
        let lines: Vec<Line> = self
            .d
            .in_circle(Circle::Friends, &p.q)
            .into_iter()
            .filter(|r| !there.iter().any(|u| u.id == r.id))
            .filter_map(|r| self.d.users.get(&r.id))
            .map(|u| Line {
                text: self.d.user_name(u.id, 0),
                sub: self.handle_of(u),
                friend: Some(u.id),
                on: Some(p.chosen.contains(&u.id)),
                main: Some(Act::Group(Do::Toggle(u.id))),
                ..Default::default()
            })
            .collect();
        let note = if lines.is_empty() && !p.q.trim().is_empty() {
            "Nobody matches.".into()
        } else if lines.is_empty() {
            "No friends to add.".into()
        } else {
            let places = self.d.group_room(p.chan).saturating_sub(p.chosen.len());
            let room = if places == 1 { "1 place left".into() } else { format!("{places} places left") };
            format!("{} selected, {room}", p.chosen.len())
        };
        let label = if p.chan == 0 { "Create group" } else { "Add" };
        let top = if p.chosen.is_empty() { vec![] } else { vec![(label, Act::Group(Do::Go))] };
        (note, top, lines)
    }

    pub fn group_view(&mut self, cv: &mut Canvas, p: &mut Pick) {
        if let Some(links) = &p.links {
            let area = self.shell(cv, "Group invites", vec![]);
            let (note, rows) = match links {
                _ if !self.d.owns_group(p.chan) => ("Only the owner can manage invites.", vec![]),
                Err(e) => (e.as_str(), vec![]),
                Ok(v) if v.is_empty() => ("There are no invites.", vec![]),
                Ok(v) => ("", v.iter().map(|i| self.invite_line(i)).collect()),
            };
            p.scroll = self.rows_view(cv, area, (note.into(), vec![], rows), p.scroll);
            return;
        }
        let title = if p.chan == 0 { "New group" } else { "Add people" };
        let area = self.shell(cv, title, vec![]);
        let h = self.px(36.0);
        self.field(cv, Rect::new(area.x, area.y, area.w, h), &p.q, "Name, nickname or ID");
        let top = h + self.px(8.0);
        let area = Rect::new(area.x, area.y + top, area.w, area.h - top);
        let there = self.d.channels.get(&p.chan).map(|c| c.recipients.as_slice()).unwrap_or_default();
        p.chosen.retain(|id| self.d.friends.get(id).is_some_and(|r| r.kind == 1) && !there.iter().any(|u| u.id == *id));
        let listing = self.group_listing(p);
        p.scroll = self.rows_view(cv, area, listing, p.scroll);
    }
}

impl Data {
    fn owns_group(&self, chan: Id) -> bool {
        self.channels.get(&chan).is_some_and(|c| c.kind == 3 && c.owner_id == self.me.id)
    }

    fn group_room(&self, chan: Id) -> usize {
        let others = if chan == 0 {
            0
        } else if let Some(c) = self.channels.get(&chan).filter(|c| c.kind == 3) {
            c.recipients.len()
        } else {
            return 0;
        };
        self.max_group.saturating_sub(others + 1)
    }

    /// Owners may remove another member or hand the group to a person.
    pub fn group_person_items(&self, chan: Id, u: Id) -> Vec<(String, Act)> {
        let me = self.me.id;
        let Some(c) = self.channels.get(&chan).filter(|c| c.kind == 3 && c.owner_id == me && me != u) else {
            return vec![];
        };
        let Some(member) = c.recipients.iter().find(|r| r.id == u) else { return vec![] };
        let name = self.user_name(u, 0);
        let mut items = Vec::new();
        if !member.bot && !self.users.get(&u).is_some_and(|x| x.bot) {
            let body = json!({"type": 3, "owner_id": u.to_string()});
            let r = req("PATCH", format!("/channels/{chan}"), body, "Group owner changed.");
            items.push(("Make group owner".into(), sure(format!("Give ownership to {name}"), r)));
        }
        let r = req("DELETE", format!("/channels/{chan}/recipients/{u}"), Value::Null, "");
        items.push(("Remove from group".into(), sure(format!("Remove {name} from the group"), r)));
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_limit_includes_me_and_existing_members() {
        let mut d = Data { max_group: 4, ..Default::default() };
        assert_eq!(d.group_room(0), 3);
        assert_eq!(d.group_room(9), 0);
        let c = serde_json::from_value(json!({"id": 9, "type": 3, "recipients": [{"id": "2"}, {"id": "3"}]})).unwrap();
        d.channels.insert(9, c);
        assert_eq!(d.group_room(9), 1);
        d.max_group = 2;
        assert_eq!(d.group_room(9), 0);
    }

    #[test]
    fn only_the_owner_can_hand_a_group_to_a_human_member() {
        let mut d = Data::default();
        d.me.id = 1;
        let c = serde_json::from_value(json!({"id": 9, "type": 3, "owner_id": "1",
            "recipients": [{"id": "2"}, {"id": "3", "bot": true}]}))
        .unwrap();
        d.channels.insert(9, c);
        let offer = |u| {
            d.group_person_items(9, u).into_iter().find_map(|(_, a)| match a {
                Act::Sure(_, r) if r.method == "PATCH" => Some(r.body),
                _ => None,
            })
        };
        assert_eq!(offer(2), Some(json!({"type": 3, "owner_id": "2"})));
        assert!(offer(1).is_none() && offer(3).is_none() && offer(4).is_none());
        d.channels.get_mut(&9).unwrap().owner_id = 2;
        assert!(d.group_person_items(9, 2).is_empty());
    }
}
