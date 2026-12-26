//! Saved messages have their own snapshots and cursor, separate from saved media.

use crate::app::{Act, App, Popup, Sz};
use crate::canvas::{Canvas, Rect};
use crate::inbox::Do;
use crate::model::*;
use crate::net::{enc, Ev};
use crate::text::{self, Run, TextBlock};
use crate::view::Face;
use serde::Deserialize;
use serde_json::json;
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Open,
    More,
    Check(Id, Id),
    Save(Id, Id, bool),
    Remove(Id),
    Reopen(Id, Id, Id),
}

#[derive(Deserialize)]
pub struct Item {
    #[serde(deserialize_with = "id")]
    id: Id,
    kind: String,
    name: Option<String>,
    source: Source,
    origin: Option<Origin>,
    available: bool,
    #[serde(default, deserialize_with = "nul")]
    content_hidden: bool,
    message: Option<SnapshotText>,
    #[serde(skip)]
    layout: Option<TextBlock>,
}

#[derive(Deserialize)]
struct Origin {
    kind: String,
    #[serde(default, deserialize_with = "nul")]
    recipients: Vec<User>,
}

#[derive(Deserialize)]
struct Source {
    #[serde(deserialize_with = "id")]
    channel_id: Id,
    #[serde(deserialize_with = "id")]
    message_id: Id,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SnapshotText {
    author: User,
    #[serde(deserialize_with = "nul")]
    content: String,
    attachments: Vec<Attachment>,
    poll_question: Option<String>,
}

#[derive(Deserialize)]
pub struct Page {
    items: Vec<Item>,
    next_cursor: Option<String>,
}

#[derive(Default)]
pub struct Bookmarks {
    items: Vec<Item>,
    next: Option<String>,
    loading: Option<Instant>,
    /// A page in flight can still have copies just removed elsewhere.
    removed: Vec<Id>,
    failed: bool,
    made: (i32, u32, u32),
}

pub enum News {
    Page(Instant, Result<Page, String>),
    Checked(Id, Id, Result<Option<bool>, String>),
    Changed(Action, Result<(), String>),
    Added(Box<Item>),
    Gone(Vec<Id>, Vec<Id>, bool),
}

pub fn event(name: &str, data: &str) -> Option<Ev> {
    #[derive(Deserialize)]
    struct Added {
        item: Box<Item>,
    }
    #[derive(Deserialize)]
    struct Gone {
        kind: String,
        #[serde(deserialize_with = "ids")]
        item_ids: Vec<Id>,
        #[serde(deserialize_with = "ids")]
        message_ids: Vec<Id>,
        resync: bool,
    }
    let news = if name == "FAVORITE_ITEM_DELETE" {
        let v: Gone = serde_json::from_str(data).ok()?;
        (v.kind == "message").then_some(News::Gone(v.item_ids, v.message_ids, v.resync))?
    } else {
        let v: Added = serde_json::from_str(data).ok()?;
        (v.item.kind == "message").then_some(News::Added(v.item))?
    };
    Some(Ev::Bookmarks(news))
}

fn entry(c: Id, id: Id, saved: Option<bool>) -> (String, Act) {
    let (label, action) = match saved {
        None => ("Check bookmark", Action::Check(c, id)),
        Some(true) => ("Remove bookmark", Action::Save(c, id, false)),
        Some(false) => ("Bookmark message", Action::Save(c, id, true)),
    };
    (label.into(), Act::Bookmark(action))
}

impl App {
    pub fn bookmark_entry(&self, m: &Message) -> (String, Act) {
        if m.saved.is_none() {
            self.check_bookmark(m.channel_id, m.id);
        }
        entry(m.channel_id, m.id, m.saved)
    }

    fn check_bookmark(&self, c: Id, id: Id) {
        self.net.side(move |h| {
            let path = format!("/channels/{c}/messages/{id}?with_saved=true");
            let r = h.get::<Message>(&path).map(|m| m.saved);
            Some(Ev::Bookmarks(News::Checked(c, id, r)))
        });
    }

    fn saved_state(&mut self, id: Id, saved: Option<bool>) {
        for log in self.logs.values_mut() {
            if let Some(m) = log.msgs.iter_mut().find(|m| m.id == id) {
                m.saved = saved;
                break;
            }
        }
        if let Some(Popup::Menu { items, .. }) = &mut self.popup {
            for item in items {
                if let Act::Bookmark(Action::Check(c, m) | Action::Save(c, m, _)) = item.1 {
                    if m == id {
                        *item = entry(c, id, saved);
                    }
                }
            }
        }
    }

    fn bookmarks(&mut self) -> Option<&mut Bookmarks> {
        self.inbox()?.bookmarks.as_deref_mut()
    }

    pub fn bookmark_act(&mut self, a: Action) {
        match a {
            Action::Open | Action::More => {
                let Some(i) = self.inbox() else { return };
                if matches!(a, Action::Open) {
                    i.scroll = 0.0;
                    i.bookmarks = Some(Box::default());
                }
                let Some(b) = i.bookmarks.as_mut() else { return };
                if b.loading.is_some() {
                    return;
                }
                let now = Instant::now();
                b.loading = Some(now);
                b.removed.clear();
                b.failed = false;
                let mut path = "/users/@me/favorites?kind=message&limit=50".to_owned();
                if let Some(cursor) = &b.next {
                    path += &format!("&cursor={}", enc(cursor));
                }
                self.net.side(move |h| Some(Ev::Bookmarks(News::Page(now, h.get(&path)))));
            }
            Action::Check(c, id) => self.check_bookmark(c, id),
            Action::Reopen(user, chan, msg) => {
                let from = self.chan;
                self.net.job(move |h| {
                    let body = json!({"recipient_id":user.to_string()});
                    let r = h
                        .call("POST", "/users/@me/channels", Some(body))
                        .and_then(|b| serde_json::from_slice::<Channel>(&b).map_err(|e| e.to_string()));
                    Some(match r {
                        Ok(c) if c.kind == 1 && c.id == chan => Ev::Fetched(Box::new(c), msg, from),
                        _ => Ev::Failed("Couldn't reopen the conversation. Try again.".into()),
                    })
                });
            }
            _ => self.net.post(move |h| {
                let r = match a {
                    Action::Save(c, id, true) => {
                        let body = json!({"channel_id": c.to_string(), "message_id": id.to_string()});
                        h.call("POST", "/users/@me/saved-messages", Some(body))
                    }
                    Action::Save(_, id, false) => h.call("DELETE", &format!("/users/@me/saved-messages/{id}"), None),
                    Action::Remove(id) => h.call("DELETE", &format!("/users/@me/favorites/{id}"), None),
                    _ => unreachable!(),
                };
                Some(Ev::Bookmarks(News::Changed(a, r.map(drop))))
            }),
        }
    }

    pub fn bookmark_news(&mut self, news: News) {
        match news {
            News::Checked(c, id, result) => {
                let Some(m) = self.logs.get(&c).and_then(|l| l.msgs.iter().find(|m| m.id == id)) else { return };
                if m.saved.is_none() {
                    match result {
                        Ok(Some(saved)) => self.saved_state(id, Some(saved)),
                        _ => self.say("Couldn't check the bookmark. Open the message menu to try again."),
                    }
                }
            }
            News::Changed(_, Err(e)) => self.say(format!("Couldn't change the bookmark. Try again. {e}")),
            News::Changed(Action::Save(_, id, saved), _) => {
                self.saved_state(id, Some(saved));
                self.say(if saved { "Saved in Inbox under Bookmarks" } else { "Bookmark removed" });
            }
            News::Changed(Action::Remove(id), _) => {
                if let Some(b) = self.bookmarks() {
                    let msg = b.items.iter().find(|i| i.id == id).map(|i| i.source.message_id);
                    b.items.retain(|i| i.id != id);
                    // An older copy of this message may still be saved.
                    if let Some(msg) = msg {
                        self.saved_state(msg, None);
                    }
                }
            }
            News::Changed(_, _) => {}
            News::Page(now, res) => {
                let Some(b) = self.bookmarks().filter(|b| b.loading == Some(now)) else { return };
                b.loading = None;
                match res {
                    Ok(page) => {
                        b.next = page.next_cursor;
                        for item in page.items {
                            if item.kind == "message"
                                && !b.removed.contains(&item.id)
                                && !b.items.iter().any(|i| i.id == item.id)
                            {
                                b.items.push(item);
                            }
                        }
                    }
                    Err(_) => b.failed = true,
                }
            }
            News::Added(item) => {
                self.saved_state(item.source.message_id, Some(true));
                if let Some(b) = self.bookmarks() {
                    if let Some(old) = b.items.iter_mut().find(|i| i.id == item.id) {
                        *old = *item;
                    } else {
                        b.items.insert(0, *item);
                    }
                }
            }
            News::Gone(_, _, true) => self.refresh_bookmarks(),
            News::Gone(items, messages, false) => {
                for id in messages {
                    self.saved_state(id, Some(false));
                }
                if let Some(b) = self.bookmarks() {
                    b.items.retain(|i| !items.contains(&i.id));
                    if b.loading.is_some() {
                        b.removed.extend(items);
                    }
                }
            }
        }
        self.all();
    }

    pub fn bookmark_deleted(&mut self, ids: &[Id]) {
        if let Some(b) = self.bookmarks() {
            for item in &mut b.items {
                if ids.contains(&item.source.message_id) {
                    item.available = false;
                }
            }
            self.all();
        }
    }

    pub fn refresh_bookmarks(&mut self) {
        for l in self.logs.values_mut() {
            for m in &mut l.msgs {
                m.saved = None;
            }
        }
        if self.bookmarks().is_some() {
            self.bookmark_act(Action::Open);
        }
    }

    pub fn bookmark_view(&mut self, cv: &mut Canvas, area: Rect, b: &mut Bookmarks, scroll: &mut f32) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (pad, gap, head) = (self.px(12.0), self.px(8.0), self.px(30.0));
        let size = t.fonts.size * self.scale * self.cfg.size(Sz::Text);
        let made = (area.w, size.to_bits(), c.text);
        let foot_h = self.px(34.0);
        let mut height = if b.next.is_some() || b.failed || b.loading.is_some() { foot_h } else { 0 };
        let w = area.w - 2 * pad;
        for item in &mut b.items {
            let guild = self.guild_of(item.source.channel_id);
            let snapshot = item.message.as_ref().filter(|_| !item.content_hidden);
            if item.layout.is_none() || b.made != made {
                let body = match snapshot {
                    None if item.content_hidden => "Content hidden".into(),
                    None => "No saved copy".into(),
                    Some(m) if self.d.blocked(m.author.id) => "Blocked message".into(),
                    Some(m) if !m.content.is_empty() => {
                        text::plain(&self.cfg.display, &self.veil(&m.content), &|s| self.d.mention(s, guild).0)
                    }
                    Some(m) => m
                        .poll_question
                        .clone()
                        .or_else(|| m.attachments.first().map(|a| a.filename.clone()))
                        .unwrap_or_else(|| "Preview".into()),
                };
                let runs = [Run { text: body, st: 0, span: None }];
                item.layout = Some(self.rich(&runs, t.fonts.size, c.text, w, guild, false));
            }
            height += head + item.layout.as_ref().unwrap().h + 3 * gap;
        }
        b.made = made;
        *scroll = scroll.min((height - area.h).max(0) as f32);
        let mut y = area.y - *scroll as i32;
        let old = cv.push_clip(area);
        for item in &b.items {
            let (chan, msg) = (item.source.channel_id, item.source.message_id);
            let snapshot = item.message.as_ref().filter(|_| !item.content_hidden);
            let body = item.layout.as_ref().unwrap();
            let r = Rect::new(area.x, y, area.w, head + body.h + 2 * gap);
            y = r.bottom() + gap;
            let seen = r.intersect(&area);
            if seen.empty() {
                continue;
            }
            let mut edge = c.border;
            let closed = item
                .origin
                .as_ref()
                .filter(|o| o.kind == "dm" && !self.d.channels.contains_key(&chan))
                .and_then(|o| o.recipients.first());
            if item.available && !item.content_hidden {
                let action = match closed {
                    Some(user) => Act::Bookmark(Action::Reopen(user.id, chan, msg)),
                    None => Act::Inbox(Do::Visit(chan, msg)),
                };
                self.on(seen, action);
                if self.hot(&seen) {
                    edge = c.accent;
                }
            }
            cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), edge, c.raised);
            let x = r.x + pad;
            let cy = r.y + gap + head / 2;
            let direct = closed.is_some() || self.d.channels.get(&chan).is_some_and(Channel::is_dm);
            let nick = snapshot.filter(|_| direct).and_then(|m| self.d.friend_nick(m.author.id)).map(str::to_owned);
            let name = item
                .name
                .as_deref()
                .or(nick.as_deref())
                .or_else(|| snapshot.map(|m| m.author.display()))
                .unwrap_or("Bookmark");
            let nw = self.txt(cv, name, x, cy, w / 3, Face::Name, c.bright);
            let place = if !item.available {
                "Original unavailable".into()
            } else if let Some(user) = closed {
                self.d.direct_name(user).into()
            } else {
                self.d.chan_name(chan)
            };
            let note = format!("{place}  {}", self.cfg.display.when(unix_secs(msg)));
            let button = Rect::new(r.right() - pad - self.px(72.0), cy - head / 2, self.px(72.0), head);
            self.txt(cv, &note, x + nw + gap, cy, (button.x - x - nw - gap).max(0), Face::Small, c.muted);
            self.button(cv, button, "Remove", Act::Bookmark(Action::Remove(item.id)), false);
            if let Some(h) = self.hits.last_mut() {
                h.r = h.r.intersect(&area);
            }
            self.fonts.draw(cv, &body.buf, x, r.y + head + gap, c.text, &|_| true);
        }
        let foot = Rect::new(area.x, y, area.w, foot_h);
        if b.loading.is_some() {
            self.centre(cv, "Loading", foot, Face::Ui, c.muted);
        } else if b.failed || b.next.is_some() {
            let label = if b.failed { "Couldn't load bookmarks. Try again" } else { "Show more" };
            if !foot.intersect(&area).empty() {
                self.button(cv, foot, label, Act::Bookmark(Action::More), false);
                if let Some(h) = self.hits.last_mut() {
                    h.r = h.r.intersect(&area);
                }
            }
        } else if b.items.is_empty() {
            self.txt(cv, "Bookmark a message from its menu.", area.x, area.y + head / 2, area.w, Face::Ui, c.muted);
        }
        cv.clip = old;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_events_are_separate_from_media_events() {
        let saved = json!({"item": {"kind":"message","id":"17", "name":null,
            "source":{"type":"message","channel_id":5,"message_id":"6"},
            "available":false,"message":null}});
        assert!(
            matches!(event("FAVORITE_ITEM_CREATE", &saved.to_string()), Some(Ev::Bookmarks(News::Added(i))) if i.source.message_id == 6)
        );
        let gone = json!({"kind":"message","item_ids":["17"],"message_ids":[6],"resync":false});
        assert!(
            matches!(event("FAVORITE_ITEM_DELETE", &gone.to_string()), Some(Ev::Bookmarks(News::Gone(i,m,false))) if i == [17] && m == [6])
        );
        assert!(event("FAVORITE_ITEM_CREATE", r#"{"item":{"id":"3","kind":"image"}}"#).is_none());
    }
}
