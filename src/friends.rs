//! Friends, friend requests and blocked people.

use crate::admin::{ask, req, sure, Line, Listing};
use crate::app::*;
use crate::canvas::{Canvas, Rect};
use crate::model::*;
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Circle {
    Friends,
    Online,
    Requests,
    Blocked,
}

// The kinds of `Relationship`.
const FRIEND: u8 = 1;
pub const BLOCKED: u8 = 2;
const ASKED_ME: u8 = 3;
const ASKED: u8 = 4;

impl Data {
    fn bond(&self, u: Id) -> u8 {
        self.friends.get(&u).map_or(0, |r| r.kind)
    }

    pub fn is_friend(&self, u: Id) -> bool {
        self.bond(u) == FRIEND
    }

    pub(crate) fn friend_nick(&self, user: Id) -> Option<&str> {
        let r = self.friends.get(&user)?;
        (!self.streamer && r.kind == FRIEND && !r.nickname.is_empty()).then_some(r.nickname.as_str())
    }

    pub(crate) fn direct_name<'a>(&'a self, user: &'a User) -> &'a str {
        self.friend_nick(user.id).unwrap_or_else(|| user.display())
    }

    pub fn blocked(&self, u: Id) -> bool {
        self.bond(u) == BLOCKED
    }

    fn offline(&self, user: Id) -> bool {
        matches!(self.here.get(&user).map(|p| p.status.as_str()), None | Some("" | "offline" | "invisible"))
    }

    pub fn friend_status(&self, id: Id) -> Option<String> {
        if self.streamer || self.bond(id) != FRIEND || self.offline(id) {
            return None;
        }
        let status = self.here.get(&id)?.custom_status.as_ref()?;
        if status.expires_at.as_deref().and_then(iso_secs).is_some_and(|t| t <= crate::now()) {
            return None;
        }
        Some(status.label()).filter(|s| !s.is_empty())
    }

    pub fn in_circle(&self, circle: Circle, query: &str) -> Vec<&Relationship> {
        let q = query.trim().trim_start_matches('@').to_lowercase();
        let id = q.parse::<Id>().ok();
        let mut rows: Vec<_> = self
            .friends
            .values()
            .filter(|r| match circle {
                Circle::Friends => r.kind == FRIEND,
                Circle::Online => r.kind == FRIEND && !self.offline(r.id),
                Circle::Requests => matches!(r.kind, ASKED_ME | ASKED),
                Circle::Blocked => r.kind == BLOCKED,
            })
            .filter(|r| {
                q.is_empty()
                    || !self.streamer && r.nickname.to_lowercase().contains(&q)
                    || Some(r.id) == id
                    || self.users.get(&r.id).is_some_and(|u| {
                        u.display().to_lowercase().contains(&q) || u.handle().to_lowercase().contains(&q)
                    })
            })
            .collect();
        rows.sort_by_cached_key(|r| {
            (r.kind, circle == Circle::Friends && self.offline(r.id), self.user_name(r.id, 0).to_lowercase())
        });
        rows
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
                let mut items = Vec::new();
                if !self.cfg.streamer {
                    let nick = self.d.friend_nick(u).unwrap_or_default();
                    let r = req("PATCH", path.clone(), json!({}), "");
                    items.push((
                        "Friend nickname".into(),
                        ask(format!("What you call {name}"), nick, "Empty for none", "nickname", r),
                    ));
                }
                let gone = req("DELETE", path.clone(), Value::Null, "");
                items.push(("Remove friend".into(), sure(format!("Remove {name} from your friends"), gone)));
                items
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
        self.popup = Some(Popup::Friends { circle, q: String::new(), scroll: 0.0 });
    }

    /// A relationship began, changed or ended.
    pub fn bonded(&mut self, id: Id, r: Option<Relationship>) {
        self.shelf.forget_profile(id);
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
        if let Some(log) = self.logs.get(&self.chan) {
            for m in log.msgs.iter().filter(|m| m.author.id == id) {
                self.translations.forget(m.id);
            }
        }
        self.lay.clear();
        self.all();
    }

    fn friend_lines(&self, circle: Circle, q: &str) -> Listing {
        let rows: Vec<Line> = self
            .d
            .in_circle(circle, q)
            .into_iter()
            .map(|r| {
                let handle = || self.d.users.get(&r.id).map(|u| self.handle_of(u)).unwrap_or_default();
                let sub = match r.kind {
                    ASKED_ME => format!("Received from {}", handle()),
                    ASKED => format!("Sent to {}", handle()),
                    FRIEND => self.d.friend_status(r.id).map(|s| self.veil(&s).into_owned()).unwrap_or_else(handle),
                    _ => handle(),
                };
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
                if r.kind == FRIEND && self.can_message(r.id) {
                    acts.insert(0, ("Message", Act::Message(r.id)));
                }
                let col = (r.kind == FRIEND && self.d.offline(r.id)).then_some(self.theme.colors.muted);
                let main = Some(Act::FullProfile(r.id));
                Line { text: self.d.user_name(r.id, 0), sub, col, main, acts, friend: Some(r.id), ..Default::default() }
            })
            .collect();
        let note = match (rows.is_empty(), circle) {
            (false, _) => "",
            _ if !q.trim().is_empty() => "Nobody matches.",
            (_, Circle::Friends) => "Use a name and tag like mira#0042.",
            (_, Circle::Online) => "No friends online.",
            (_, Circle::Requests) => "No open requests.",
            _ => "Nobody is blocked.",
        };
        let new = req("POST", "/users/@me/relationships".into(), json!({}), "Friend request sent.");
        let top = vec![("Add a friend", ask("Add a friend".into(), "", "Their name, like mira#0042", "handle", new))];
        (note.into(), top, rows)
    }

    pub fn friends_view(&mut self, cv: &mut Canvas, circle: Circle, q: &str, scroll: f32) -> f32 {
        let n = self.d.requests();
        let asks = if n > 0 { format!("Requests ({n})") } else { "Requests".into() };
        let friends = self.d.friends.values().filter(|r| r.kind == FRIEND);
        let all = format!("Friends ({})", friends.clone().count());
        let online = format!("Online ({})", friends.filter(|r| !self.d.offline(r.id)).count());
        let tabs = [
            (all.as_str(), Circle::Friends),
            (online.as_str(), Circle::Online),
            (&asks, Circle::Requests),
            ("Blocked", Circle::Blocked),
        ]
        .map(|(s, c)| (s, Act::Friends(c), c == circle))
        .to_vec();
        let area = self.shell(cv, "Friends", tabs);
        let h = self.px(36.0);
        self.field(cv, Rect::new(area.x, area.y, area.w, h), q, "Name, nickname or ID");
        let top = h + self.px(8.0);
        let rows = Rect::new(area.x, area.y + top, area.w, area.h - top);
        self.rows_view(cv, rows, self.friend_lines(circle, q), scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_keeps_requests_and_blocks_out_of_online_friends() {
        let mut d = Data::default();
        for (id, kind, status) in
            [(1, FRIEND, "idle"), (2, FRIEND, "invisible"), (3, ASKED_ME, "online"), (4, BLOCKED, "online")]
        {
            d.friends.insert(id, Relationship { id, kind, ..Default::default() });
            d.here.insert(id, Presence { status: status.into(), ..Default::default() });
        }
        d.users.insert(1, User { username: "tea".into(), global_name: "Mira".into(), tag: 42, ..Default::default() });
        d.friends.get_mut(&1).unwrap().nickname = "Mimi".into();
        assert_eq!(d.in_circle(Circle::Online, "").len(), 1);
        for q in [" @Tea#0042 ", "MIRA", "mim", "1"] {
            assert_eq!(d.in_circle(Circle::Friends, q)[0].id, 1);
        }
        assert_eq!(d.in_circle(Circle::Online, "")[0].id, 1);
        assert_eq!(d.in_circle(Circle::Requests, "3")[0].id, 3);
        assert_eq!(d.in_circle(Circle::Blocked, "4")[0].id, 4);
    }

    #[test]
    fn friend_status_hides_blocks_offline_and_expired_text() {
        let mut d = Data::default();
        d.friends.insert(1, Relationship { id: 1, kind: FRIEND, ..Default::default() });
        let status = CustomStatus { text: "Reading".into(), ..Default::default() };
        d.here.insert(1, Presence { status: "idle".into(), custom_status: Some(status) });
        assert_eq!(d.friend_status(1).as_deref(), Some("Reading"));
        d.friends.get_mut(&1).unwrap().kind = BLOCKED;
        assert!(d.friend_status(1).is_none());
        d.friends.get_mut(&1).unwrap().kind = FRIEND;
        d.here.get_mut(&1).unwrap().status = "offline".into();
        assert!(d.friend_status(1).is_none());
        let p = d.here.get_mut(&1).unwrap();
        p.status = "online".into();
        p.custom_status.as_mut().unwrap().expires_at = Some("2023-01-01T10:00:00Z".into());
        assert!(d.friend_status(1).is_none());
    }

    #[test]
    fn names_with_and_without_digits() {
        assert_eq!(handle(" mira#0042 "), json!({"username": "mira", "discriminator": "0042"}));
        assert_eq!(handle("@mira"), json!({"username": "mira"}));
        assert_eq!(handle("a#b"), json!({"username": "a#b"}));
    }
}
