//! Friends, friend requests and blocked people.

use crate::admin::{ask, req, sure, Line, Listing};
use crate::app::*;
use crate::canvas::Canvas;
use crate::model::*;
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Circle {
    Friends,
    Requests,
    Blocked,
}

// The kinds of `Relationship`.
const FRIEND: u8 = 1;
const BLOCKED: u8 = 2;
const ASKED_ME: u8 = 3;
const ASKED: u8 = 4;

impl Data {
    fn bond(&self, u: Id) -> u8 {
        self.friends.get(&u).map_or(0, |r| r.kind)
    }

    pub fn blocked(&self, u: Id) -> bool {
        self.bond(u) == BLOCKED
    }

    /// How many people wait for an answer to their friend request.
    pub fn requests(&self) -> u32 {
        self.friends.values().filter(|r| r.kind == ASKED_ME).count() as u32
    }
}

/// `name#1234` as Fluxer wants it. The digits are optional on some instances.
pub fn handle(s: &str) -> Value {
    let s = s.trim().trim_start_matches('@');
    match s.rsplit_once('#') {
        Some((n, d)) if d.len() == 4 && d.bytes().all(|b| b.is_ascii_digit()) => {
            json!({"username": n, "discriminator": d})
        }
        _ => json!({"username": s}),
    }
}

impl App {
    /// What can be done about someone, for their menu.
    pub fn bond_items(&self, u: Id) -> Vec<(String, Act)> {
        if u == self.d.me.id {
            return vec![];
        }
        let path = format!("/users/@me/relationships/{u}");
        let name = self.d.user_name(u, 0);
        let act = |method, b: Value, done| Act::Do(Box::new(req(method, path.clone(), b, done)));
        let bot = self.d.users.get(&u).is_some_and(|x| x.bot);
        let mut v: Vec<(String, Act)> = match self.d.bond(u) {
            FRIEND => {
                let nick = self.d.friends.get(&u).map(|r| r.nickname.clone()).unwrap_or_default();
                let r = req("PATCH", path.clone(), json!({}), "");
                let gone = req("DELETE", path.clone(), Value::Null, "");
                vec![
                    (
                        "Friend nickname".into(),
                        ask(format!("What you call {name}"), &nick, "Empty for none", "nickname", r),
                    ),
                    ("Remove friend".into(), sure(format!("Remove {name} from your friends"), gone)),
                ]
            }
            BLOCKED => return vec![("Unblock".into(), act("DELETE", Value::Null, "Unblocked."))],
            ASKED_ME => vec![
                ("Accept friend request".into(), act("PUT", json!({"type": FRIEND}), "")),
                ("Ignore friend request".into(), act("DELETE", Value::Null, "")),
            ],
            ASKED => vec![("Cancel friend request".into(), act("DELETE", Value::Null, ""))],
            _ if bot => vec![],
            _ => vec![("Add friend".into(), act("POST", json!({}), "Friend request sent."))],
        };
        v.push(("Block".into(), self.block_person(u)));
        v
    }

    pub(crate) fn block_person(&self, u: Id) -> Act {
        let path = format!("/users/@me/relationships/{u}");
        let r = req("PUT", path, json!({"type": BLOCKED}), "Blocked.");
        sure(format!("Block {}", self.d.user_name(u, 0)), r)
    }

    pub fn open_friends(&mut self, circle: Circle) {
        self.under = None;
        self.popup = Some(Popup::Friends { circle, scroll: 0.0 });
    }

    /// A relationship began, changed or ended.
    pub fn bonded(&mut self, id: Id, r: Option<Relationship>) {
        match r {
            Some(mut r) => {
                if let Some(u) = r.user.take() {
                    if r.kind == ASKED_ME && self.d.bond(id) != ASKED_ME {
                        self.tell(u.display(), "Wants to be your friend");
                    }
                    self.d.users.insert(id, *u);
                }
                self.d.friends.insert(id, r);
            }
            None => drop(self.d.friends.remove(&id)),
        }
        // What blocked people wrote is laid out differently.
        self.lay.clear();
        self.all();
    }

    fn friend_lines(&self, circle: Circle) -> Listing {
        let kinds: &[u8] = match circle {
            Circle::Friends => &[FRIEND],
            Circle::Requests => &[ASKED_ME, ASKED],
            Circle::Blocked => &[BLOCKED],
        };
        let status = |u: Id| self.d.here.get(&u).map_or("", |p| p.status.as_str());
        let away = |u: Id| matches!(status(u), "" | "offline" | "invisible");
        let mut v: Vec<&Relationship> = self.d.friends.values().filter(|r| kinds.contains(&r.kind)).collect();
        v.sort_by_cached_key(|r| {
            (r.kind, circle == Circle::Friends && away(r.id), self.d.user_name(r.id, 0).to_lowercase())
        });
        let rows: Vec<Line> = v
            .into_iter()
            .map(|r| {
                let mut sub = match r.kind {
                    ASKED_ME => "wants to be your friend".to_string(),
                    ASKED => "has not answered yet".into(),
                    FRIEND if away(r.id) => String::new(),
                    FRIEND => match status(r.id) {
                        "dnd" => "do not disturb",
                        s => s,
                    }
                    .into(),
                    _ => String::new(),
                };
                if let Some(t) = self.d.here.get(&r.id).and_then(|p| p.custom_status.as_ref()) {
                    if r.kind == FRIEND && !t.text.is_empty() {
                        sub += &format!(", {}", t.text);
                    }
                }
                let mut acts = Vec::new();
                for (label, act) in self.bond_items(r.id) {
                    match label.as_str() {
                        "Friend nickname" => acts.push(("Nickname", act)),
                        "Remove friend" => acts.push(("Remove", act)),
                        "Accept friend request" => acts.push(("Accept", act)),
                        "Ignore friend request" => acts.push(("Ignore", act)),
                        "Cancel friend request" => acts.push(("Cancel", act)),
                        "Unblock" => acts.push(("Unblock", act)),
                        _ => {}
                    }
                }
                if r.kind == FRIEND {
                    acts.insert(0, ("Message", Act::Message(r.id)));
                }
                let col = (r.kind == FRIEND && away(r.id)).then_some(self.theme.colors.muted);
                let main = Some(Act::FullProfile(r.id));
                Line { text: self.d.user_name(r.id, 0), sub, col, main, acts, ..Default::default() }
            })
            .collect();
        let note = match (rows.is_empty(), circle) {
            (false, _) => "",
            (_, Circle::Friends) => "Ask a friend for their name and tag, like mira#0042.",
            (_, Circle::Requests) => "No open requests.",
            _ => "Nobody is blocked.",
        };
        let new = req("POST", "/users/@me/relationships".into(), json!({}), "Friend request sent.");
        let top = vec![("Add a friend", ask("Add a friend".into(), "", "Their name, like mira#0042", "handle", new))];
        (note.into(), top, rows)
    }

    pub fn friends_view(&mut self, cv: &mut Canvas, circle: Circle, scroll: f32) -> f32 {
        let n = self.d.requests();
        let asks = if n > 0 { format!("Requests ({n})") } else { "Requests".into() };
        let tabs = [("Friends", Circle::Friends), (&asks, Circle::Requests), ("Blocked", Circle::Blocked)]
            .map(|(s, c)| (s, Act::Friends(c), c == circle))
            .to_vec();
        let area = self.shell(cv, "Friends", tabs);
        self.rows_view(cv, area, self.friend_lines(circle), scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_and_without_digits() {
        assert_eq!(handle(" mira#0042 "), json!({"username": "mira", "discriminator": "0042"}));
        assert_eq!(handle("@mira"), json!({"username": "mira"}));
        assert_eq!(handle("a#b"), json!({"username": "a#b"}));
    }
}
