//! A message sent without opening the conversation.
use crate::app::{App, Data};
use crate::model::{Channel, Id, Message};
use crate::net::{Ev, Http};
use serde_json::json;

pub struct Delivery {
    fresh: Option<Box<Channel>>,
    message: Box<Message>,
}

pub struct Reply {
    pub user: Id,
    pub nonce: u64,
    pub result: Result<Delivery, String>,
}

impl Data {
    pub fn dm_with(&self, user: Id) -> Option<Id> {
        self.channels
            .values()
            .find(|c| c.kind == 1 && matches!(c.recipients.as_slice(), [u] if u.id == user))
            .map(|c| c.id)
    }
}

impl Http {
    pub(crate) fn open_direct(&self, user: Id) -> Result<Box<Channel>, String> {
        let b = self.call("POST", "/users/@me/channels", Some(json!({"recipient_id": user.to_string()})))?;
        serde_json::from_slice::<Box<Channel>>(&b)
            .ok()
            .filter(|c| c.kind == 1 && c.id != 0 && matches!(c.recipients.as_slice(), [u] if u.id == user))
            .ok_or_else(|| "Couldn't verify the recipient. Open the chat and try again.".into())
    }
    pub fn send_dm(&self, user: Id, known: Option<Id>, me: Id, nonce: u64, text: String) -> Result<Delivery, String> {
        let (id, fresh) = match known {
            Some(id) => (id, None),
            None => {
                let c = self.open_direct(user)?;
                (c.id, Some(c))
            }
        };
        let body = json!({"content": text, "nonce": nonce.to_string(), "flags": 0});
        let data = self.call("POST", &format!("/channels/{id}/messages"), Some(body))?;
        let m = crate::compose::receipt(data)?;
        if m.channel_id != id || m.author.id != me {
            return Err("Unexpected reply. Check the chat before retrying.".into());
        }
        Ok(Delivery { fresh, message: m })
    }
}

impl App {
    pub fn delivered(&mut self, reply: Reply) {
        match reply.result {
            Ok(Delivery { fresh: c, message: m }) => {
                if let Some(c) = c.filter(|c| !self.d.channels.contains_key(&c.id)) {
                    self.on_ev(Ev::ChannelUp(c));
                }
                self.on_ev(Ev::Create(m));
                self.all();
            }
            Err(e) => self.say(format!("Not sent to {}: {e}", self.d.user_name(reply.user, 0))),
        }
    }
}
