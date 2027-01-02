//! Translates what is being written before it is sent.
//!
//! The language is the one picked for the channel, or else the language of the
//! message being answered, or else that of the latest messages in the channel.
//! The translation replaces the draft, and undo brings the original back.
use crate::app::{Act, App, Popup};
use crate::model::Id;
use crate::translate::{english, language, same_language, Words, LANGS};
use std::collections::HashMap;
use std::sync::Arc;

/// How many recent messages of others tell the language of a channel.
const CONTEXT: usize = 8;

#[derive(Default)]
pub struct SendTr {
    /// The language picked per channel. Without one, it is worked out each time.
    chosen: HashMap<Id, String>,
    pending: Option<(Arc<()>, Id, String, String)>,
}

impl SendTr {
    pub(crate) fn cancel(&mut self) {
        self.pending = None;
    }
}

impl App {
    /// The menu of languages to write in, from right-clicking the button.
    pub fn draft_language_menu(&mut self) {
        if !self.cfg.display.translate {
            return;
        }
        let now = self.sendtr.chosen.get(&self.chan).cloned();
        let mark = |on: bool, s: &str| if on { format!("✓ {s}") } else { s.to_string() };
        let mut items = vec![(mark(now.is_none(), "Auto: use a known language"), Act::DraftLang(None))];
        items.extend(
            LANGS
                .iter()
                .map(|(name, code)| (mark(now.as_deref() == Some(code), name), Act::DraftLang(Some(code.to_string())))),
        );
        self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
        self.all();
    }

    /// Picks the language for this channel, or goes back to working it out, and translates.
    pub fn set_draft_language(&mut self, lang: Option<String>) {
        if !self.cfg.display.translate {
            return;
        }
        self.sendtr.cancel();
        self.popup = None;
        match lang {
            Some(l) => drop(self.sendtr.chosen.insert(self.chan, l)),
            None => drop(self.sendtr.chosen.remove(&self.chan)),
        }
        if !self.ed_text.trim().is_empty() {
            self.translate_draft();
        }
    }

    /// Use a language already known here. Never send other messages to find it.
    pub(crate) fn draft_hint(&self) -> Option<String> {
        let log = self.logs.get(&self.chan)?;
        let known = |m: &crate::model::Message| {
            let text = self.translatable(m)?;
            self.translations.detected(m.id).map(str::to_owned).or_else(|| english(&text.query).then(|| "en".into()))
        };
        if let Some(reply) = self.reply {
            return log.msgs.iter().find(|m| m.id == reply.id()).and_then(known);
        }
        let mut fallback = None;
        for m in log.msgs.iter().rev().filter(|m| m.author.id != self.d.me.id).take(CONTEXT) {
            if let Some(lang) = known(m) {
                if !same_language(&lang, "en") {
                    return Some(lang);
                }
                fallback = Some(lang);
            }
        }
        fallback
    }

    pub fn translate_draft(&mut self) {
        if !self.cfg.display.translate || self.chan == 0 {
            return;
        }
        if self.ed_text.trim().is_empty() {
            return self.say("Write something first, then translate it.");
        }
        let Some(to) = self.sendtr.chosen.get(&self.chan).cloned().or_else(|| self.draft_hint()) else {
            return self.draft_language_menu();
        };
        if self.ed_text.chars().count() > crate::translate::LIMIT {
            return self.say("This draft is too long to translate.");
        }
        let Some(words) = Words::draft(self) else {
            return self.say("There's no text to translate.");
        };
        let ticket = Arc::new(());
        let reply = Arc::downgrade(&ticket);
        self.sendtr.pending = Some((ticket, self.chan, self.ed_text.clone(), to.clone()));
        self.say("Translating what you wrote…");
        self.queue_translation(None, reply, words.query, to, false);
    }

    #[cfg(test)]
    pub(crate) fn draft_ticket(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.sendtr.pending.as_ref().unwrap().0)
    }

    pub(crate) fn draft_translated(&mut self, res: Result<(String, String), String>) {
        let Some((_, chan, original, to)) = self.sendtr.pending.take() else { return };
        if self.chan != chan || self.ed_text != original {
            return;
        }
        match res {
            Ok((_, from)) if same_language(&from, &to) => {
                self.say(format!("What you wrote is already in {}.", language(&to)));
            }
            Ok((text, _)) => {
                let Some((text, chips)) = Words::draft(self).and_then(|w| w.restore(&text)) else {
                    return self.say("The translation lost part of the draft. Kept the original.");
                };
                self.checkpoint();
                self.picked = chips;
                self.replace_editor(&text);
                self.say(format!("Translated to {}. Check it, then send. Undo brings yours back.", language(&to)));
            }
            // Nothing tries a draft again by itself.
            Err(e) if e == crate::translate::REFUSED => {
                self.say("Google is refusing to translate for now. Try again in a few minutes.")
            }
            Err(e) => self.say(e),
        }
        self.all();
    }
}
