//! A whole message of the form +:name: is a reaction.

use crate::app::{Act, App};
use crate::model::{Emoji, Id};
use crate::text;
use cosmic_text::Edit;

impl App {
    fn reaction_name(&self, token: &str) -> Option<Emoji> {
        if let Some((name, _)) = text::shortcode(token).filter(|(_, n)| *n == token.len()) {
            return Some(Emoji { name: self.d.prefs.toned(name).into(), ..Default::default() });
        }
        let name = token.strip_prefix(':')?.strip_suffix(':')?;
        if name.len() < 2 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_+~-".contains(&b)) {
            return None;
        }
        // Unicode takes the plain name. Custom ones with the same name are
        // numbered from ~1, starting with the current server.
        let (base, index) = match name.rsplit_once('~') {
            Some((base, suffix)) => {
                let n = suffix.parse::<usize>().ok()?;
                if n == 0 || suffix.starts_with('0') {
                    return None;
                }
                (base, n.checked_sub(usize::from(text::emoji_named(base).is_some()))?)
            }
            None => (name, 0),
        };
        let here = self.guild_of(self.chan);
        let others = self.d.guilds.iter().filter(|g| g.id != here);
        self.d
            .guild(here)
            .into_iter()
            .chain(others)
            .flat_map(|g| g.emojis.iter().map(move |e| (g.id, e)))
            .filter(|(_, e)| e.name.eq_ignore_ascii_case(base))
            .nth(index)
            .filter(|(guild, _)| self.d.may_use_emoji(self.chan, *guild))
            .map(|(_, e)| e.clone())
    }

    fn reaction_target(&self) -> Option<Id> {
        if self.editing.is_some() || !self.files.is_empty() || self.in_forum() {
            return None;
        }
        self.reply.map(|r| r.id()).or_else(|| Some(self.logs.get(&self.chan)?.msgs.last()?.id))
    }

    pub fn shorthand(&mut self, typed: &str) -> bool {
        let Some(token) = typed.trim().strip_prefix('+').filter(|s| s.starts_with(':')) else { return false };
        let Some(id) = self.reaction_target() else { return false };
        let Some(e) = self.reaction_name(token) else { return false };
        self.add_reaction(id, e);
        true
    }

    pub fn complete_reaction(&mut self, ins: &str, custom: Option<&Emoji>) -> bool {
        let Some(word) = self.ed_text.trim().strip_prefix("+:") else { return false };
        let caret = self.ed.cursor();
        if caret.line != 0
            || caret.index != self.ed_text.len()
            || !word.bytes().all(|b| b.is_ascii_alphanumeric() || b"_+~-".contains(&b))
        {
            return false;
        }
        let Some(id) = self.reaction_target() else { return false };
        let e = match custom {
            Some(e) => e.clone(),
            None => Emoji { name: ins.trim().into(), ..Default::default() },
        };
        self.add_reaction(id, e);
        true
    }

    fn add_reaction(&mut self, id: Id, e: Emoji) {
        let message = self.logs.get(&self.chan).and_then(|l| l.msgs.iter().find(|m| m.id == id));
        let existing = message.and_then(|m| m.reactions.iter().find(|r| r.emoji == e));
        if existing.is_none() && !self.d.can_react(self.chan) {
            return self.say("You can't add reactions here.");
        }
        // The shorthand only adds. Clicking a reaction a second time removes it.
        if !existing.is_some_and(|r| r.me) {
            self.act(Act::React(id, e));
        }
        self.reply = None;
        self.sent_text();
        self.all();
    }
}
