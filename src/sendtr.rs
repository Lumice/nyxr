//! Translates what is being written before it is sent.
//!
//! The language is the one picked for the channel, or else the language of the
//! message being answered, or else that of the latest messages in the channel.
//! The translation replaces the draft, and undo brings the original back.
use crate::app::{Act, App, Popup};
use crate::model::Id;
use crate::net::Ev;
use crate::translate::{english, fetch, language, same_language, LANGS};
use std::collections::HashMap;

/// How many recent messages of others tell the language of a channel.
const CONTEXT: usize = 8;

#[derive(Default)]
pub struct SendTr {
    /// The language picked per channel. Without one, it is worked out each time.
    chosen: HashMap<Id, String>,
}

impl App {
    /// The menu of languages to write in, from right-clicking the button.
    pub fn draft_language_menu(&mut self) {
        let now = self.sendtr.chosen.get(&self.chan).cloned();
        let mark = |on: bool, s: &str| if on { format!("✓ {s}") } else { s.to_string() };
        let mut items = vec![(mark(now.is_none(), "Auto: like the reply, or the channel"), Act::DraftLang(None))];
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
        self.popup = None;
        match lang {
            Some(l) => drop(self.sendtr.chosen.insert(self.chan, l)),
            None => drop(self.sendtr.chosen.remove(&self.chan)),
        }
        if !self.ed_text.trim().is_empty() {
            self.translate_draft();
        }
    }

    /// What tells the language to write in: the message answered, or else what others wrote
    /// last. Only what can be read here is asked about, and plain English only when there is
    /// nothing else.
    pub(crate) fn draft_hint(&self) -> String {
        let Some(log) = self.logs.get(&self.chan) else { return String::new() };
        let answered = self.reply.map(|r| r.id()).and_then(|id| log.msgs.iter().find(|m| m.id == id));
        if let Some(s) = answered.and_then(|m| self.translatable(m)) {
            return s;
        }
        let others = log.msgs.iter().rev().filter(|m| m.author.id != self.d.me.id);
        let said: Vec<String> = others.filter_map(|m| self.translatable(m)).take(CONTEXT).collect();
        let foreign: Vec<&str> = said.iter().map(String::as_str).filter(|s| !english(s)).collect();
        if foreign.is_empty() {
            said.join("\n")
        } else {
            foreign.join("\n")
        }
    }

    /// The button: translates the draft into the language of the channel.
    pub fn translate_draft(&mut self) {
        if !self.cfg.display.translate {
            return;
        }
        let text = self.ed_text.clone();
        if text.trim().is_empty() {
            return self.say("Write something first, then translate it.");
        }
        let chan = self.chan;
        let chosen = self.sendtr.chosen.get(&chan).cloned();
        let hint = if chosen.is_none() { self.draft_hint() } else { String::new() };
        self.say("Translating what you wrote…");
        self.net.side(move |_| {
            let to = match chosen {
                Some(l) => Ok(l),
                None if hint.trim().is_empty() => {
                    Err("There's nothing here to tell the language. Right-click to pick one.".to_string())
                }
                None if english(&hint) => Ok("en".to_string()),
                None => fetch(&hint, "en").map(|(_, from)| from),
            };
            let res = to.and_then(|to| {
                let (t, from) = fetch(&text, &to)?;
                if same_language(&from, &to) {
                    return Err(format!(
                        "What you wrote is already in {}. Right-click to pick another language.",
                        language(&to)
                    ));
                }
                Ok((t, to))
            });
            Some(Ev::DraftTranslated(chan, text, res))
        });
    }

    pub fn draft_translated(&mut self, chan: Id, original: String, res: Result<(String, String), String>) {
        if !self.cfg.display.translate {
            return;
        }
        if self.chan != chan || self.ed_text != original {
            return self.say("What you wrote changed meanwhile, so the translation wasn't put in.");
        }
        match res {
            Ok((text, to)) => {
                self.checkpoint();
                let chips = self.picked.clone();
                self.replace_editor(&text);
                self.keep_chips(chips);
                self.edited();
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
