//! How many people a server has, under its name.

use crate::app::{App, Place, Screen};
use crate::canvas::Rect;
use crate::model::{id, Id};
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, Instant};

/// The gateway only answers when asked, so ask again now and then.
const EVERY: Duration = Duration::from_secs(60);

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Count {
    #[serde(deserialize_with = "id")]
    pub guild_id: Id,
    pub member_count: u32,
    pub online_count: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Counts {
    pub counts: Vec<Count>,
}

pub fn label(online: u32, members: u32) -> String {
    format!("{online} online, {} offline", members.saturating_sub(online))
}

impl App {
    /// The server on screen, and when to ask about it.
    fn count_due(&self) -> Option<(Id, Option<Instant>)> {
        let Place::Guild(g) = self.place else { return None };
        if self.screen != Screen::Main || !self.focused || self.voice.hidden || self.offline.is_some() {
            return None;
        }
        Some((g, self.counted.filter(|c| c.0 == g).map(|c| c.1 + EVERY)))
    }

    pub fn count_wake(&self) -> Option<Instant> {
        self.count_due().map(|(_, at)| at.unwrap_or_else(Instant::now))
    }

    pub fn count_people(&mut self, now: Instant) {
        let Some((g, at)) = self.count_due() else { return };
        if at.is_none_or(|t| t <= now) {
            self.counted = Some((g, now));
            self.net.gateway(15, json!({"guild_ids": [g.to_string()]}));
        }
    }

    pub fn people_counted(&mut self, counts: Vec<Count>) {
        for c in counts {
            let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == c.guild_id) else { continue };
            let new = Some((c.online_count, c.member_count));
            if g.count != new {
                g.count = new;
                if self.place == Place::Guild(g.id) {
                    let top = Rect::new(self.area_side.x, 0, self.area_side.w, self.area_side.y);
                    self.dirty = self.dirty.union(&top);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_for_the_open_server_once_a_minute_while_it_is_in_view() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.offline = None;
        a.focused = true;
        a.place = Place::Guild(7);
        assert!(a.count_wake().is_none());
        a.screen = crate::app::Screen::Main;
        a.place = Place::Dms;
        assert!(a.count_wake().is_none());
        a.place = Place::Guild(7);
        let now = Instant::now();
        a.count_people(now);
        assert_eq!(a.counted, Some((7, now)));
        a.count_people(now + EVERY / 2);
        assert_eq!(a.counted, Some((7, now)));
        assert_eq!(a.count_wake(), Some(now + EVERY));
        a.focused = false;
        assert!(a.count_wake().is_none());
        a.focused = true;
        a.place = Place::Guild(8);
        a.count_people(now + EVERY / 2);
        assert_eq!(a.counted, Some((8, now + EVERY / 2)));
        assert_eq!(label(3, 10), "3 online, 7 offline");
        assert_eq!(label(3, 2), "3 online, 0 offline");
    }
}
