//! The optional mention travels with a reply, including drafts and retries.

use crate::app::{Act, App, Popup};
use crate::model::{Id, Snow};
use serde::{Deserialize, Deserializer, Serialize};

pub fn flags<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    Ok(Option::<Snow>::deserialize(d)?.and_then(|n| n.0.try_into().ok()))
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reply {
    /// Also reads drafts from before the switch existed.
    Plain(Id),
    Mention {
        id: Id,
        on: bool,
        warn: Option<bool>,
    },
}

impl Reply {
    pub fn id(self) -> Id {
        match self {
            Self::Plain(id) | Self::Mention { id, .. } => id,
        }
    }

    pub fn mentions(self) -> bool {
        matches!(self, Self::Mention { on: true, .. })
    }
}

impl App {
    pub fn reply_to(&self, id: Id) -> Reply {
        let guild = self.guild_of(self.chan);
        let Some(m) = self.logs.get(&self.chan).and_then(|l| l.msgs.iter().find(|m| m.id == id)) else {
            return Reply::Plain(id);
        };
        let user = m.author.id;
        if guild == 0 || user == self.d.me.id || m.webhook_id != 0 {
            return Reply::Plain(id);
        }
        let member = self.d.guild(guild).and_then(|g| g.members.get(&user));
        let local = member.map(|m| m.reply_flags).or_else(|| m.member.as_ref().map(|m| m.reply_flags()));
        let author = self.d.users.get(&user).unwrap_or(&m.author);
        let flags = local.filter(|&n| n != 0).or(author.mention_reply_flags).or(author.mention_flags);
        let (on, warn) = match flags {
            Some(1) => (true, Some(true)),
            Some(2) => (false, Some(false)),
            Some(5) => (true, None),
            Some(6) => (false, None),
            _ => (!self.shift, None),
        };
        Reply::Mention { id, on, warn }
    }

    pub fn toggle_mention(&mut self, confirmed: bool) {
        let Some(Reply::Mention { on, warn, .. }) = &mut self.reply else { return };
        if !confirmed && *warn == Some(*on) {
            let what = if *on { "Skip their requested mention" } else { "Mention despite their preference" };
            let items = vec![(what.into(), Act::ReplyMention(true)), ("Cancel".into(), Act::Close)];
            let (x, y) = self.mouse;
            self.over(Popup::Menu { x, y, items });
        } else {
            *on = !*on;
        }
    }
}
