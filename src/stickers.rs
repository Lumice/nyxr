//! Sticker search in the composer.

use crate::app::{App, Complete};
use crate::model::{nul, Emoji, Id};
use serde::Deserialize;

const EXTERNAL_STICKERS: u8 = 37;

/// A sticker in a server's catalogue also has searchable words. A sticker
/// already sent in a message only needs the image.
#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct GuildSticker {
    #[serde(flatten)]
    pub image: Emoji,
    #[serde(deserialize_with = "nul")]
    description: String,
    #[serde(deserialize_with = "nul")]
    tags: Vec<String>,
}

impl GuildSticker {
    pub fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.image.name.to_lowercase().contains(query)
            || self.description.to_lowercase().contains(query)
            || self.tags.iter().any(|tag| tag.to_lowercase().contains(query))
    }
}

impl App {
    pub(crate) fn may_send_sticker(&self, guild: Id) -> bool {
        let here = self.guild_of(self.chan);
        guild == here || self.d.global_emoji && (here == 0 || self.d.can_in(self.chan, EXTERNAL_STICKERS))
    }

    pub fn suggest_stickers(&self, query: &str) -> Option<Complete> {
        if self.editing.is_some() || !self.files.is_empty() || self.in_forum() || query.contains('\n') {
            return None;
        }
        let query = query.trim().to_lowercase();
        let here = self.guild_of(self.chan);
        let mut choices = Vec::new();
        for g in &self.d.guilds {
            if self.may_send_sticker(g.id) {
                for s in g.stickers.iter().filter(|s| s.matches(&query)) {
                    let fav = self.d.prefs.stickers.contains(&s.image.id);
                    let rank = crate::mention::rank(&s.image.name.to_lowercase(), &query);
                    choices.push(((rank, !fav, g.id != here), &s.image, &g.name));
                }
            }
        }
        choices.sort_by_key(|s| s.0);
        let items: Vec<_> = choices
            .into_iter()
            .take(8)
            .map(|(_, s, guild)| (format!("{}  ·  {guild}", s.name), String::new(), Some(s.clone())))
            .collect();
        (!items.is_empty()).then_some(Complete { start: 0, items, sel: 0, stickers: true })
    }

    pub fn pick_suggestion(&mut self, sticker: Id) {
        if self.editing.is_some() || !self.files.is_empty() || self.in_forum() {
            return;
        }
        if !self
            .d
            .guilds
            .iter()
            .any(|g| g.stickers.iter().any(|s| s.image.id == sticker) && self.may_send_sticker(g.id))
        {
            return self.say("That sticker is no longer available here.");
        }
        if self.slow_left(self.chan) > 0 || self.d.silenced(self.chan).is_some() {
            return self.say("Wait until you can send messages here.");
        }
        self.act(crate::app::Act::Sticker(sticker));
        self.sent_text();
    }
}
