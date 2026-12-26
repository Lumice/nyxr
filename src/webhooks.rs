//! Webhooks of a server or of one channel. An address lets anyone post, so it
//! is put together only when it is copied, and never printed.

use crate::admin::*;
use crate::app::*;
use crate::model::*;
use crate::net::Ev;
use serde::Deserialize;
use serde_json::{json, Value};

mod follow;

pub const WEBHOOKS: u8 = 29;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Webhook {
    #[serde(rename = "type", deserialize_with = "oid")]
    kind: u64,
    #[serde(deserialize_with = "oid")]
    id: Id,
    #[serde(deserialize_with = "oid")]
    channel_id: Id,
    #[serde(deserialize_with = "nul")]
    name: String,
    #[serde(deserialize_with = "nul")]
    avatar: String,
    /// Missing where the webhook follows another channel.
    #[serde(deserialize_with = "nul")]
    token: String,
    user: Option<User>,
}

/// Whether a channel of this kind can have a webhook.
fn takes(kind: u16) -> bool {
    matches!(kind, 0 | 2 | 5 | 15 | 16)
}

impl App {
    /// The entry in a channel's menu.
    pub fn hook_items(&self, chan: Id) -> Vec<(String, Act)> {
        let c = self.d.channels.get(&chan).filter(|c| c.guild_id != 0 && takes(c.kind));
        let c = c.filter(|_| self.d.can_in(chan, WEBHOOKS));
        c.map(|c| ("Webhooks".into(), Act::Admin(c.guild_id, Page::Webhooks(chan)))).into_iter().collect()
    }

    pub fn fetch_hooks(&self, guild: Id, chan: Id, page: Page) {
        let path = if chan == 0 { format!("/guilds/{guild}/webhooks") } else { format!("/channels/{chan}/webhooks") };
        self.net.side(move |h| Some(Ev::AdminRows { guild, page, rows: h.get(&path).map(Rows::Hooks) }));
    }

    /// The webhooks shown, or none.
    fn hooks(&self) -> &[Webhook] {
        let top = self.popup.as_ref().filter(|p| p.stays()).or(self.under.as_deref());
        match top {
            Some(Popup::Admin(Admin { rows: Some(Ok(Rows::Hooks(v))), .. })) => v,
            _ => &[],
        }
    }

    /// The address is a secret: it goes to the clipboard and nowhere else.
    pub fn hook_copy(&mut self, id: Id) {
        let Some(w) = self.hooks().iter().find(|w| w.id == id && !w.token.is_empty()) else { return };
        let at = format!("{}/webhooks/{id}/{}", self.net.http.api, w.token);
        if self.headless {
            println!("copied {:?}", at.replace(&w.token, "***"));
        } else {
            crate::copy(&at);
        }
        self.say("Copied the address. Anyone who has it can post here.");
    }

    /// Asks which picture to use, or offers to drop the one there is.
    pub fn hook_picture(&mut self, id: Id, choose: bool) {
        let Some(hook) = self.hooks().iter().find(|w| w.id == id) else { return };
        if !hook.avatar.is_empty() && !choose {
            let drop = req("PATCH", format!("/webhooks/{id}"), json!({"avatar": null}), "");
            let items = vec![
                ("Choose a picture".into(), Act::HookPicture(id, true)),
                ("Remove the picture".into(), sure(format!("Remove the picture from {}?", hook.name), drop)),
            ];
            return self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
        }
        if choose {
            self.popup = self.under.take().map(|p| *p);
        }
        let Some(Popup::Admin(a)) = &mut self.popup else { return };
        self.nonce += 1;
        let pick = self.nonce;
        a.picking = pick;
        self.pick(false, move |n, d| Ev::HookPicture(pick, id, n, d));
    }

    pub fn hook_picked(&mut self, pick: u64, id: Id, file: &str, data: &[u8]) {
        let Some(Popup::Admin(a)) = self.popup.as_ref().filter(|p| p.stays()).or(self.under.as_deref()) else { return };
        if pick != a.picking || !self.hooks().iter().any(|w| w.id == id) {
            return;
        }
        match data_url(file, data) {
            Ok(i) => self.request(req("PATCH", format!("/webhooks/{id}"), json!({"avatar": i}), "Picture changed.")),
            Err(e) => self.say(e),
        }
    }

    pub fn hook_lines(&self, a: &Admin, chan: Id) -> Listing {
        let g = a.guild;
        let named = |c: Id| self.d.channels.get(&c).map(|c| format!("{}{}", c.mark(), c.name)).unwrap_or_default();
        let mut top = Vec::new();
        if chan == 0 {
            top.push(("New webhook", Act::Admin(g, Page::HookTo(0, 0))));
        } else {
            if self.d.can(g, WEBHOOKS) {
                top.push(("All webhooks", Act::Admin(g, Page::Webhooks(0))));
            }
            top.push(("New webhook", new_hook(chan, &named(chan))));
        }
        let head = if chan == 0 { String::new() } else { format!("Webhooks of {}", named(chan)) };
        let hooks = match &a.rows {
            None => return ("Loading".into(), top, vec![]),
            Some(Err(e)) => return (e.clone(), top, vec![]),
            Some(Ok(Rows::Hooks(v))) => v,
            Some(Ok(_)) => return (head, top, vec![]),
        };
        let rows: Vec<Line> = hooks
            .iter()
            .map(|w| {
                let path = format!("/webhooks/{}", w.id);
                let mut sub = if chan == 0 { named(w.channel_id) } else { String::new() };
                if let Some(u) = &w.user {
                    sub += if sub.is_empty() { "by " } else { ", by " };
                    sub += u.display();
                }
                let mut acts = Vec::new();
                if w.kind != 2 && !w.token.is_empty() {
                    acts.push(("Copy address", Act::HookCopy(w.id)));
                }
                if w.kind == 2 && self.d.can_in(w.channel_id, WEBHOOKS) {
                    let del = req("DELETE", path, Value::Null, "No longer following announcements.");
                    acts.push(("Unfollow", sure(format!("Stop following {}", w.name), del)));
                } else if self.d.can_in(w.channel_id, WEBHOOKS) {
                    let rename = req("PATCH", path.clone(), json!({}), "");
                    let title = format!("Rename {}", w.name);
                    let del = req("DELETE", path, Value::Null, "");
                    acts.push(("Rename", ask(title, &w.name, "Webhook name", "name", rename)));
                    acts.push(("Picture", Act::HookPicture(w.id, false)));
                    acts.push(("Move", Act::Admin(g, Page::HookTo(w.id, chan))));
                    acts.push(("Delete", sure(format!("Delete the webhook {}", w.name), del)));
                }
                let face = User { id: w.id, username: w.name.clone(), avatar: w.avatar.clone(), ..Default::default() };
                Line { text: w.name.clone(), sub, face: Some(face), acts, ..Default::default() }
            })
            .collect();
        let note = if rows.is_empty() { "There are no webhooks.".into() } else { head };
        (note, top, rows)
    }

    /// The channels a webhook can be made in (`hook` 0) or moved to.
    pub fn hook_targets(&self, g: Id, hook: Id, back: Id) -> Listing {
        let all = crate::view::guild_rows(&self.d, g, &Default::default(), 0);
        let fits = |id: &Id| {
            let c = &self.d.channels[id];
            takes(c.kind) && self.d.can_in(*id, WEBHOOKS)
        };
        let rows = all.into_iter().filter(fits).map(|id| {
            let c = &self.d.channels[&id];
            let text = format!("{}{}", c.mark(), c.name);
            let main = if hook == 0 {
                new_hook(id, &text)
            } else {
                let body = json!({"channel_id": id.to_string()});
                Act::Do(Box::new(req("PATCH", format!("/webhooks/{hook}"), body, "Moved.")))
            };
            Line { text, main: Some(main), ..Default::default() }
        });
        let note = if hook == 0 { "Where should it post?" } else { "Where should it post from now on?" };
        (note.into(), vec![("Back", Act::Admin(g, Page::Webhooks(back)))], rows.collect())
    }
}

fn new_hook(chan: Id, name: &str) -> Act {
    let r = req("POST", format!("/channels/{chan}/webhooks"), json!({}), "Webhook added.");
    ask(format!("New webhook in {name}"), "", "Webhook name", "name", r)
}
