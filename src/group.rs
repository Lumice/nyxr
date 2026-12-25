//! Group direct messages: starting one, who is in it, its name and picture.

use crate::admin::{ask, req, sure, Line, Listing};
use crate::app::{Act, App, Data, Popup};
use crate::canvas::Canvas;
use crate::model::*;
use crate::net::Ev;
use serde::Deserialize;
use serde_json::{json, Value};

/// A group holds this many people, this account included.
const MOST: usize = 100;

#[derive(Clone, Debug)]
pub enum Do {
    /// Choose people for a new group (0) or for one there is.
    Pick(Id),
    Toggle(Id),
    Go,
    Picture(Id),
}

/// The friends to choose from.
#[derive(Default)]
pub struct Pick {
    chan: Id,
    chosen: Vec<Id>,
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
}

impl App {
    pub fn group_act(&mut self, d: Do) {
        match d {
            Do::Pick(chan) => self.over(Popup::Group(Pick { chan, ..Default::default() })),
            Do::Toggle(u) => {
                let Some(Popup::Group(p)) = &mut self.popup else { return };
                match p.chosen.iter().position(|c| *c == u) {
                    Some(i) => drop(p.chosen.remove(i)),
                    None => p.chosen.push(u),
                }
            }
            Do::Go => return self.group_go(),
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
        if c.recipients.len() + 1 < MOST {
            v.push(("Add people".into(), Act::Group(Do::Pick(chan))));
        }
        let rename = req("PATCH", path.clone(), json!({"type": 3}), "");
        let ask = ask(format!("Rename {name}"), &c.name, "Group name", "name", rename);
        v.push(("Rename group".into(), ask));
        v.push(("Change picture".into(), Act::Group(Do::Picture(chan))));
        if !c.icon.is_empty() {
            let r = req("PATCH", path.clone(), json!({"type": 3, "icon": null}), "");
            v.push(("Remove picture".into(), Act::Do(Box::new(r))));
        }
        let leave = req("DELETE", path, Value::Null, "");
        v.push(("Leave group".into(), sure(format!("Leave {name}"), leave)));
        v
    }

    fn group_listing(&self, p: &Pick) -> Listing {
        let there = self.d.channels.get(&p.chan).map(|c| c.recipients.as_slice()).unwrap_or_default();
        let mut friends: Vec<&User> = (self.d.friends.values())
            .filter(|r| r.kind == 1 && !there.iter().any(|u| u.id == r.id))
            .filter_map(|r| self.d.users.get(&r.id))
            .collect();
        friends.sort_by_cached_key(|u| (self.d.user_name(u.id, 0).to_lowercase(), u.id));
        let lines: Vec<Line> = friends
            .iter()
            .map(|u| Line {
                text: self.d.user_name(u.id, 0),
                sub: u.handle(),
                on: Some(p.chosen.contains(&u.id)),
                main: Some(Act::Group(Do::Toggle(u.id))),
                ..Default::default()
            })
            .collect();
        let note = if lines.is_empty() { "Only friends can be added, and there is nobody left." } else { "" };
        let label = if p.chan == 0 { "Create group" } else { "Add" };
        let top = if lines.is_empty() { vec![] } else { vec![(label, Act::Group(Do::Go))] };
        (note.into(), top, lines)
    }

    pub fn group_view(&mut self, cv: &mut Canvas, p: &mut Pick) {
        let title = if p.chan == 0 { "New group" } else { "Add people" };
        let area = self.shell(cv, title, vec![]);
        let listing = self.group_listing(p);
        p.scroll = self.rows_view(cv, area, listing, p.scroll);
    }
}

impl Data {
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
