//! Searches stay on this computer, grouped by server or direct conversation.
//! Read them only while the search field is open.

use crate::app::App;
use crate::model::Id;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;

#[derive(Default, Deserialize, Serialize)]
pub struct History {
    account: Id,
    by_place: HashMap<Id, Vec<String>>,
}

fn path() -> std::path::PathBuf {
    crate::config_dir().join("searches")
}

pub fn forget() {
    let _ = std::fs::remove_file(path());
}

impl History {
    fn load(account: Id) -> Self {
        std::fs::read(path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .filter(|h| h.account == account)
            .unwrap_or_else(|| Self { account, ..Default::default() })
    }

    fn save(&self) -> std::io::Result<()> {
        crate::os::own_dir(&crate::config_dir())?;
        let tmp = path().with_extension("tmp");
        let _ = std::fs::remove_file(&tmp);
        crate::os::private_file(&tmp)?.write_all(&serde_json::to_vec(self)?)?;
        std::fs::rename(tmp, path())
    }

    fn remember(&mut self, place: Id, q: &str) {
        if q.is_empty() {
            self.by_place.remove(&place);
            return;
        }
        let v = self.by_place.entry(place).or_default();
        v.retain(|s| s != q);
        v.insert(0, q.to_string());
        v.truncate(10);
    }

    pub fn matches(&self, place: Id, q: &str) -> Vec<String> {
        let q = q.trim().to_lowercase();
        self.by_place
            .get(&place)
            .into_iter()
            .flatten()
            .filter(|s| s.to_lowercase().contains(&q))
            .take(5)
            .cloned()
            .collect()
    }
}

pub fn scope(guild: Id, channel: Id) -> Id {
    if guild == 0 {
        channel
    } else {
        guild
    }
}

impl App {
    pub fn history(&mut self) -> Option<&mut History> {
        if self.cfg.streamer {
            return None;
        }
        let account = self.d.me.id;
        let s = self.search.as_mut()?;
        if s.history.as_ref().is_none_or(|h| h.account != account) {
            s.history = Some(Box::new(History::load(account)));
        }
        s.history.as_deref_mut()
    }

    pub fn remember_search(&mut self, q: &str) {
        let place = scope(self.guild_of(self.chan), self.chan);
        if let Some(h) = self.history() {
            h.remember(place, q);
            if h.save().is_err() {
                self.say("Couldn't save recent searches. Check the settings folder.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_searches_are_distinct_and_local_to_their_place() {
        let mut h = History::default();
        for n in 0..12 {
            h.remember(scope(10, 11), &format!("Tea {n}"));
        }
        h.remember(10, "Tea 2");
        assert_eq!(h.matches(scope(10, 12), "tea"), ["Tea 2", "Tea 11", "Tea 10", "Tea 9", "Tea 8"]);
        assert!(h.matches(scope(0, 12), "").is_empty());
        assert_eq!(h.by_place[&10].len(), 10);
        h.remember(10, "");
        assert!(h.matches(10, "").is_empty());
    }
}
