//! Keeping conversations at the top of Direct messages.

pub mod card;
pub mod send;

use crate::admin::{req, sure};
use crate::app::{Act, Data};
use crate::model::{ids, Id};
use serde::Deserialize;
use serde_json::Value;
use std::cmp::Reverse;

/// READY and USER_PINNED_DMS_UPDATE give the whole list in display order.
#[derive(Deserialize, Default)]
pub struct Pins(#[serde(deserialize_with = "ids")] Vec<Id>);

impl Data {
    pub fn set_pins(&mut self, pins: Pins) {
        self.pinned_dms = pins.0.into_iter().enumerate().map(|(i, id)| (id, i)).collect();
    }

    /// Pinned chats first, then the rest by last message.
    pub fn dms(&self) -> Vec<Id> {
        let mut v: Vec<_> = self.channels.values().filter(|c| c.is_dm()).collect();
        v.sort_unstable_by_key(|c| {
            let rank = self.pinned_dms.get(&c.id).copied().unwrap_or(usize::MAX);
            (rank, Reverse((c.last_message_id.max(1), c.id)))
        });
        v.into_iter().map(|c| c.id).collect()
    }

    pub fn direct_items(&self, id: Id) -> Vec<(String, Act)> {
        let Some(c) = self.channels.get(&id).filter(|c| matches!(c.kind, 1 | 3)) else { return vec![] };
        let (label, method) =
            if self.pinned_dms.contains_key(&id) { ("Unpin chat", "DELETE") } else { ("Pin chat", "PUT") };
        let pin = req(method, format!("/users/@me/channels/{id}/pin"), Value::Null, "");
        let mut items = vec![(label.into(), Act::Do(Box::new(pin)))];
        if c.kind == 1 {
            let close = req("DELETE", format!("/channels/{id}"), Value::Null, "");
            items.push(("Close chat".into(), sure(format!("Close the chat with {}", self.chan_name(id)), close)));
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Channel, Ready};
    use serde_json::json;

    #[test]
    fn friend_aliases_do_not_rename_servers_or_named_groups() {
        let mut d = Data::default();
        let user = crate::model::User { id: 8, username: "Theo".into(), ..Default::default() };
        d.users.insert(8, user.clone());
        d.friends.insert(8, serde_json::from_value(json!({"id":8, "type":1, "nickname":"Teddy"})).unwrap());
        for (id, kind, name) in [(1, 1, "Theo"), (2, 3, ""), (3, 3, "Workshop")] {
            d.channels.insert(
                id,
                Channel { id, kind, name: name.into(), recipients: vec![user.clone()], ..Default::default() },
            );
        }
        assert_eq!(d.chan_name(1), "Teddy");
        assert_eq!(d.chan_name(2), "Teddy");
        assert_eq!(d.chan_name(3), "Workshop");
        assert_eq!(d.user_name(8, 42), "Theo");
        d.friends.get_mut(&8).unwrap().nickname.clear();
        assert_eq!(d.chan_name(1), "Theo");
    }

    #[test]
    fn pins_follow_the_account_order_even_after_a_new_message() {
        let mut d = Data::default();
        for (id, kind) in [(1, 1), (2, 3), (3, 1), (4, 1), (5, 0), (6, 999)] {
            d.channels.insert(id, Channel { id, kind, last_message_id: id, ..Default::default() });
        }
        let r: Ready = serde_json::from_value(json!({"pinned_dms": ["1", 2, "50"]})).unwrap();
        d.set_pins(r.pinned_dms);
        d.channels.get_mut(&3).unwrap().last_message_id = 42;
        assert_eq!(d.dms(), [1, 2, 3, 6, 4]);
        assert_eq!(d.direct_items(1).len(), 2);
        assert_eq!(d.direct_items(2).len(), 1);
        assert!(d.direct_items(5).is_empty() && d.direct_items(6).is_empty());
        d.set_pins(serde_json::from_value(json!(null)).unwrap());
        assert_eq!(d.dms(), [3, 6, 4, 2, 1]);
    }
}
