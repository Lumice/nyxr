//! Reactions on the message bar, in account order.

use crate::app::{Act, App};
use crate::canvas::{Canvas, Rect};
use crate::model::{Emoji, Id};
use crate::view::Face;

impl App {
    pub fn quick_reactions(&self, count: usize) -> Vec<Emoji> {
        let prefs = &self.d.prefs;
        let keys = prefs.emoji.iter().chain(&prefs.frequent).map(String::as_str);
        let defaults = ["unicode:thumbsup", "unicode:ok_hand", "unicode:tada"];
        let mut out = Vec::with_capacity(count);
        for key in keys.chain(defaults) {
            let e = if let Some(name) = key.strip_prefix("unicode:") {
                let found = emojis::get_by_shortcode(name)
                    .or_else(|| emojis::get(name))
                    .or_else(|| crate::text::emoji_named(name).and_then(emojis::get));
                let Some(e) = found else { continue };
                Emoji { name: prefs.toned(e.as_str()).into(), ..Default::default() }
            } else {
                let Some(id) = crate::prefs::last_id(key) else { continue };
                let allowed = self.d.guilds.iter().filter(|g| self.d.may_use_emoji(self.chan, g.id));
                let Some(e) = allowed.flat_map(|g| &g.emojis).find(|e| e.id == id) else { continue };
                e.clone()
            };
            if !out.contains(&e) {
                out.push(e);
                if out.len() == count {
                    break;
                }
            }
        }
        out
    }

    // Unlike a reaction count, this button must never ask who reacted on hover.
    pub fn quick_button(&mut self, cv: &mut Canvas, r: Rect, msg: Id, e: Emoji) {
        if self.hot(&r) {
            cv.rrect(r, self.px(self.theme.shape.radius as f32), self.theme.colors.hover);
        }
        if e.id == 0 {
            self.centre(cv, &e.name, r, Face::Emoji, self.theme.colors.text);
        } else {
            let size = self.px(20.0);
            let at = Rect::new(r.x + (r.w - size) / 2, r.y + (r.h - size) / 2, size, size);
            self.pic(cv, at, &self.emoji_req(&e, size), 0);
        }
        self.on(r, Act::Quick(msg, e));
    }
}
