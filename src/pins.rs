//! Pin pages are ordered by the time of pinning, not by message ID.

use crate::app::{App, Popup, Search};
use crate::model::{Id, Pins};
use crate::net::{enc, Ev};
use std::collections::HashSet;
use std::time::Instant;

impl Search {
    pub fn has_more(&self) -> bool {
        self.before.is_some() || self.hits.len() < self.total as usize
    }

    fn append_pins(&mut self, p: Pins) {
        let next = p.items.last().and_then(|pin| pin.pinned_at.clone());
        self.before = next.filter(|v| p.has_more && !v.is_empty() && Some(v) != self.before.as_ref());
        let mut have: HashSet<Id> = self.hits.iter().map(|m| m.id).collect();
        self.hits.extend(p.items.into_iter().map(|i| i.message).filter(|m| have.insert(m.id)));
        self.total = self.hits.len() as u32;
    }
}

impl App {
    pub fn pins(&mut self, more: bool) {
        let chan = self.chan;
        if !more {
            self.lay.forget_found();
            self.under = None;
            self.popup = Some(Popup::Pins(Search { done: Some(format!("pins {chan}")), ..Default::default() }));
        }
        let Some(Popup::Pins(s)) = self.popup.as_mut() else { return };
        if s.busy || more && s.before.is_none() {
            return;
        }
        let mut path = format!("/channels/{chan}/messages/pins?limit=25&with_saved=true");
        if let Some(before) = &s.before {
            path += &format!("&before={}", enc(before));
        }
        let now = Instant::now();
        s.busy = true;
        s.pin_request = Some(now);
        s.error = None;
        self.net.side(move |h| Some(Ev::Pins(now, h.get(&path))));
    }

    pub fn pins_came(&mut self, now: Instant, result: Result<Pins, String>) {
        let Some(Popup::Pins(s)) = &mut self.popup else { return };
        if s.pin_request != Some(now) {
            return;
        }
        s.busy = false;
        s.pin_request = None;
        match result {
            Ok(p) => {
                let guild = self.d.channels.get(&self.chan).map_or(0, |c| c.guild_id);
                for i in &p.items {
                    if i.message.webhook_id == 0 {
                        self.ask.want(guild, i.message.author.id);
                    }
                }
                s.append_pins(p);
            }
            Err(e) => s.error = Some(e),
        }
        self.all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn pin_time_survives_unpinning_and_a_repeated_message() {
        let mut s = Search::default();
        let page = |id, time, more| {
            serde_json::from_value(json!({"items":[{"message":{"id":id},"pinned_at":time}],"has_more":more})).unwrap()
        };
        s.append_pins(page(5, "new", true));
        assert_eq!(s.before.as_deref(), Some("new"));
        s.append_pins(page(5, "older", true));
        assert_eq!(s.hits.len(), 1);
        assert!(s.has_more());
        s.append_pins(page(9, "last", false));
        assert_eq!(s.hits.len(), 2);
        assert!(!s.has_more());
    }
}
