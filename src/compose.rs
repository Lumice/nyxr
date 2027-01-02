//! What is being written. Each channel keeps its own unsent text, reply and
//! files, also over a restart (Fluxer keeps the text so). A message that did not
//! go out stays under the others until it is sent again or removed.

mod chips;
mod emoji;
mod history;
mod length;
mod lines;
mod silent;
pub use chips::{Chip, Means};
pub use history::History;
pub use silent::{silent_content, SUPPRESS_NOTIFICATIONS};

use crate::app::{Act, App};
use crate::attach::Waiting;
use crate::canvas::{Canvas, Rect};
use crate::model::{Id, Message, MessagePatch};
use crate::net::Ev;
use crate::reply::Reply;
use crate::upload::{Cancel, Destination, Source};
use crate::view::Face;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Everything the composer holds for one channel.
#[derive(Default)]
pub struct Draft {
    pub text: String,
    /// Its mentions and emoji.
    pub picked: Vec<Chip>,
    pub reply: Option<Reply>,
    pub editing: Option<Id>,
    pub files: Vec<Waiting>,
    /// The new message that editing an old one interrupted.
    pub aside: Option<Aside>,
}

#[derive(Default, Clone)]
pub struct Aside {
    pub text: String,
    pub picked: Vec<Chip>,
    pub reply: Option<Reply>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
            && self.reply.is_none()
            && self.editing.is_none()
            && self.files.is_empty()
            && self.aside.is_none()
    }

    /// The part that is not sent yet, whether or not an edit is in the way.
    fn unsent(&self) -> (&str, &[Chip], Option<Reply>) {
        match (&self.aside, self.editing) {
            (Some(a), Some(_)) => (&a.text, &a.picked, a.reply),
            (_, Some(_)) => ("", &[], None),
            _ => (&self.text, &self.picked, self.reply),
        }
    }
}

/// What is written to disk. Files and edits stay in memory only.
#[derive(Serialize, Deserialize, Default)]
struct Saved {
    user: Id,
    drafts: HashMap<Id, SavedDraft>,
}

#[derive(Serialize, Deserialize)]
struct SavedDraft {
    text: String,
    /// Names and IDs, as versions without the places of chips read them.
    #[serde(default)]
    picked: Vec<(String, Id)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    chips: Vec<Chip>,
    #[serde(default)]
    reply: Option<Reply>,
}

pub type Files = Arc<Vec<(String, Source)>>;

/// Time left under slow mode, as short as it can be said. Empty for none.
pub fn wait_text(secs: u64) -> String {
    match secs {
        0 => String::new(),
        1..=60 => format!("{secs} s"),
        61..=3600 => format!("{} min", secs.div_ceil(60)),
        _ => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
    }
}

/// A message or edit on its way out, or one that did not get there.
pub struct Pending {
    pub nonce: String,
    pub channel: Id,
    /// As it was typed.
    pub text: String,
    pub picked: Vec<Chip>,
    pub reply: Option<Reply>,
    /// The message this changes, when it is an edit.
    pub edit: Option<Id>,
    pub body: Value,
    pub files: Files,
    pub cancel: Option<Arc<Cancel>>,
    /// Percent of the files that has gone out.
    pub gone: u8,
    pub error: Option<String>,
}

/// Both POST and PATCH return the saved message. A broken response proves
/// nothing about delivery. Keep the nonce in case the person tries again.
pub(crate) fn receipt(data: Vec<u8>) -> Result<Box<Message>, String> {
    serde_json::from_slice::<Box<Message>>(&data)
        .ok()
        .filter(|m| m.id != 0 && m.channel_id != 0 && m.author.id != 0)
        .ok_or_else(|| "No confirmation. Check the chat before retrying.".into())
}

impl App {
    /// The open channel keeps its draft in the editor, all others in the map.
    pub(crate) fn has_draft(&self, id: Id) -> bool {
        if id == self.chan {
            !self.ed_text.trim().is_empty() || self.reply.is_some() || self.editing.is_some() || !self.files.is_empty()
        } else {
            self.drafts.get(&id).is_some_and(|d| !d.is_empty())
        }
    }

    /// Puts what the composer holds away under `chan` and empties it.
    pub fn stash(&mut self, chan: Id) {
        self.leave_translations();
        let d = Draft {
            text: self.ed_string(),
            picked: std::mem::take(&mut self.picked),
            reply: self.reply.take(),
            editing: self.editing.take(),
            files: std::mem::take(&mut self.files),
            aside: self.aside.take(),
        };
        self.set_editor("");
        if chan == 0 {
            return;
        }
        if d.is_empty() {
            self.drafts.remove(&chan);
        } else {
            self.drafts.insert(chan, d);
        }
    }

    /// Takes out what was put away for `chan`. It is the composer's from here on,
    /// so that a sent message can't come back.
    pub fn unstash(&mut self, chan: Id) {
        let d = self.drafts.remove(&chan).unwrap_or_default();
        (self.picked, self.reply, self.editing) = (d.picked, d.reply, d.editing);
        self.set_editor(&d.text);
        (self.files, self.aside) = (d.files, d.aside);
    }

    /// Starts changing an old message, keeping the new one being written.
    pub fn begin_edit(&mut self, id: Id, text: &str, picked: Vec<Chip>) {
        if self.editing.is_none() {
            let (t, p) = (self.ed_string(), std::mem::take(&mut self.picked));
            self.aside = Some(Aside { text: t, picked: p, reply: self.reply });
        }
        (self.editing, self.reply, self.picked) = (Some(id), None, picked);
        self.set_editor(text);
    }

    /// Stops an edit and brings back what was being written before it.
    pub fn end_edit(&mut self) {
        if self.editing.take().is_none() {
            return;
        }
        let a = self.aside.take().unwrap_or_default();
        (self.picked, self.reply) = (a.picked, a.reply);
        self.set_editor(&a.text);
    }

    /// Reads the drafts of an earlier run, once, and only this account's.
    pub fn load_drafts(&mut self) {
        if std::mem::replace(&mut self.drafts_read, true) {
            return;
        }
        let Ok(text) = std::fs::read_to_string(self.cfg.accounts.home().join("drafts")) else { return };
        let saved: Saved = serde_json::from_str(&text).unwrap_or_default();
        if saved.user != self.d.me.id {
            return;
        }
        for (chan, s) in saved.drafts {
            let picked = if s.chips.is_empty() { self.chips_of(&s.text, chan, &s.picked) } else { s.chips };
            let d = Draft { text: s.text, picked, reply: s.reply, ..Default::default() };
            self.drafts.entry(chan).or_insert(d);
        }
    }

    /// Writes the unsent texts, when they changed since the last time.
    pub fn save_drafts(&mut self) -> bool {
        if !self.drafts_read {
            return true;
        }
        let keep = |text: &str, picked: &[Chip], reply: Option<Reply>| {
            let named = |c: &Chip| match c.means {
                Means::User(id) | Means::Role(id) | Means::Channel(id) => Some((c.text.clone(), id)),
                _ => None,
            };
            (!text.trim().is_empty() || reply.is_some()).then(|| SavedDraft {
                text: text.into(),
                picked: picked.iter().filter_map(named).collect(),
                chips: picked.to_vec(),
                reply,
            })
        };
        let mut drafts: HashMap<Id, SavedDraft> = self
            .drafts
            .iter()
            .filter_map(|(c, d)| {
                let (t, p, r) = d.unsent();
                Some((*c, keep(t, p, r)?))
            })
            .collect();
        let here = match (&self.aside, self.editing) {
            (Some(a), Some(_)) => keep(&a.text, &a.picked, a.reply),
            (_, Some(_)) => None,
            _ => keep(&self.ed_string(), &self.picked, self.reply),
        };
        if let Some(d) = here.filter(|_| self.chan != 0) {
            drafts.insert(self.chan, d);
        }
        // Sorted, so that the same drafts always give the same text.
        let ordered: std::collections::BTreeMap<_, _> = drafts.into_iter().collect();
        let text = json!({"user": self.d.me.id, "drafts": ordered}).to_string();
        if text != self.drafts_written {
            if crate::instance::write(&self.cfg.accounts.home().join("drafts"), text.as_bytes()).is_err() {
                return false;
            }
            self.drafts_written = text;
        }
        true
    }

    // ---- slow mode ----

    /// Whether there is more text than the message box shows at once.
    pub fn box_scrolls(&self) -> bool {
        self.area_ed.h > self.area_box.h
    }

    /// Seconds until this person may write there again.
    pub fn slow_left(&self, chan: Id) -> u64 {
        let Some(until) = self.cool.get(&chan) else { return 0 };
        if self.d.can_in(chan, crate::admin::HURRY) {
            return 0;
        }
        until.saturating_duration_since(Instant::now()).as_millis().div_ceil(1000) as u64
    }

    /// What slow mode means for this person in a channel where it is on, and whether they
    /// have to wait right now.
    pub fn slow_words(&self, chan: Id) -> Option<(String, bool)> {
        let every = self.d.channels.get(&chan).map(|c| c.rate_limit_per_user).filter(|s| *s > 0)?;
        let left = wait_text(self.slow_left(chan));
        if !left.is_empty() {
            return Some((format!("slow mode, wait {left}"), true));
        }
        let s = format!("slow mode, one message every {}", crate::view::span(every));
        let immune = self.d.can_in(chan, crate::admin::HURRY);
        Some((if immune { s + " (you're immune)" } else { s }, false))
    }

    /// Starts the wait that follows a message of ours sent `ago` seconds back.
    pub fn cool_from(&mut self, chan: Id, ago: i64) {
        let rate = self.d.channels.get(&chan).map_or(0, |c| i64::from(c.rate_limit_per_user));
        let left = rate - ago.max(0);
        if left > 0 {
            let until = Instant::now() + Duration::from_secs(left as u64);
            self.cool.entry(chan).and_modify(|t| *t = (*t).max(until)).or_insert(until);
        }
    }

    /// When the time left that is on screen next reads differently.
    pub fn slow_wake(&self) -> Option<Instant> {
        let left = self.slow_left(self.chan);
        if left == 0 {
            return None;
        }
        // Minutes are shown until the last one.
        let step = if left > 60 { (left - 1) % 60 + 1 } else { 1 };
        Some(*self.cool.get(&self.chan)? - Duration::from_secs(left - step))
    }

    pub fn slow_tick(&mut self) {
        let left = wait_text(self.slow_left(self.chan));
        if left != self.slow_shown {
            self.slow_shown = left;
            self.dirty = self.dirty.union(&self.slow_at);
        }
    }

    // ---- going out ----

    /// Sends what `p` holds, and keeps it until Fluxer has taken it.
    pub fn queue(&mut self, p: Pending) {
        // Counted at once, so that a second one can't slip out behind it.
        if p.edit.is_none() {
            self.cool_from(p.channel, 0);
        }
        let nonce = p.nonce.clone();
        self.pending.push(p);
        self.dispatch(&nonce);
    }

    fn dispatch(&mut self, nonce: &str) {
        let Some(p) = self.pending.iter_mut().find(|p| p.nonce == nonce) else { return };
        let messages = format!("/channels/{}/messages", p.channel);
        let (method, path) = match p.edit {
            Some(id) => ("PATCH", format!("{messages}/{id}")),
            None => ("POST", messages),
        };
        let (body, files, nonce) = (p.body.clone(), p.files.clone(), p.nonce.clone());
        if files.is_empty() {
            self.net.post(move |h| Some(Ev::Sent { nonce, res: h.call(method, &path, Some(body)).and_then(receipt) }));
        } else {
            // An upload takes a while and must not hold up anything else.
            let tx = self.net.tx.clone();
            let channel = p.channel;
            p.gone = 0;
            p.cancel = (self.net.http.presigned && files.iter().any(|f| matches!(f.1, Source::Disk(..))))
                .then(|| Arc::new(Cancel::default()));
            let cancel = p.cancel.clone();
            self.net.side(move |h| {
                let tell = |pct| tx(Ev::Progress { nonce: nonce.clone(), pct });
                let res = match cancel {
                    Some(c) => crate::upload::send(h, Destination::Chat(channel), body, &files, &c, &tell),
                    None => h.upload(&path, body, &files, &tell),
                }
                .and_then(receipt);
                Some(Ev::Sent { nonce, res })
            });
        }
    }

    pub fn progress(&mut self, nonce: &str, gone: u8) {
        if let Some(p) = self.pending.iter_mut().find(|p| p.nonce == nonce) {
            p.gone = gone;
            self.all();
        }
    }

    /// The session ended, and no answer to what it asked arrives any more.
    pub fn give_up(&mut self) {
        for p in self.pending.iter_mut().filter(|p| p.error.is_none()) {
            if let Some(c) = &p.cancel {
                c.stop();
            }
            p.error = Some("The session ended. Check the chat before retrying.".into());
        }
        (self.voice.ring, self.talk.check) = (None, None);
        self.grid_busy = false;
        if let Some(s) = &mut self.search {
            s.busy = false;
        }
        self.polls.give_up();
    }

    pub fn sent(&mut self, nonce: &str, res: Result<Box<Message>, String>) {
        let Some(i) = self.pending.iter().position(|p| p.nonce == nonce) else { return };
        let p = &self.pending[i];
        let res = res.and_then(|m| {
            if m.channel_id != p.channel || m.author.id != self.d.me.id || p.edit.is_some_and(|id| id != m.id) {
                return Err("Unexpected reply. Check the chat before retrying.".into());
            }
            Ok(m)
        });
        match res {
            Ok(m) => {
                // HTTP can succeed long before the gateway comes back.
                if self.pending.remove(i).edit.is_some() {
                    self.on_ev(Ev::Update(Box::new(MessagePatch {
                        id: m.id,
                        channel_id: m.channel_id,
                        content: Some(m.content),
                        edited_timestamp: m.edited_timestamp,
                        embeds: Some(m.embeds),
                        mentions: Some(m.mentions),
                        ..Default::default()
                    })));
                } else {
                    self.on_ev(Ev::Create(m));
                }
            }
            Err(e) => {
                let chan = self.pending[i].channel;
                self.pending[i].error = Some(e.clone());
                if self.pending[i].edit.is_none() {
                    self.cool.remove(&chan);
                }
                // Said out loud only when the message itself is out of sight.
                if chan != self.chan || self.log().scroll > 0.0 {
                    self.say(format!("Not sent to {}: {e}", self.d.chan_name(chan)));
                }
            }
        }
        self.all();
    }

    pub fn cancel_upload(&mut self, nonce: &str) {
        if let Some(c) = self.pending.iter().find(|p| p.nonce == nonce).and_then(|p| p.cancel.as_ref()) {
            c.stop();
        }
    }

    pub fn retry(&mut self, nonce: &str) {
        if let Some(p) = self.pending.iter_mut().find(|p| p.nonce == nonce && p.error.is_some()) {
            p.error = None;
            p.gone = 0;
            self.dispatch(nonce);
        }
        self.all();
    }

    pub fn unsend(&mut self, nonce: &str) {
        self.pending.retain(|p| p.nonce != nonce);
        self.all();
    }

    /// Puts a message that did not go out back into the composer.
    pub fn rework(&mut self, nonce: &str) {
        let Some(i) = self.pending.iter().position(|p| p.nonce == nonce && p.channel == self.chan) else { return };
        let p = self.pending.remove(i);
        if let Some(id) = p.edit {
            self.end_edit();
            return self.begin_edit(id, &p.text, p.picked);
        }
        self.end_edit();
        // In front of what is there now, so that neither is lost.
        let now = self.ed_string();
        let text = match (p.text.is_empty(), now.trim().is_empty()) {
            (true, _) => now,
            (_, true) => {
                self.picked = p.picked;
                p.text
            }
            _ => {
                let below = p.text.len() + 1;
                let mut picked = p.picked;
                picked.extend(self.picked.drain(..).map(|c| Chip { at: c.at + below, ..c }));
                self.picked = picked;
                format!("{}\n{now}", p.text)
            }
        };
        self.set_editor(&text);
        self.reply = p.reply.or(self.reply);
        let after = std::mem::take(&mut self.files);
        for (name, data) in Arc::unwrap_or_clone(p.files) {
            self.add_file(name, data);
        }
        self.restore_listed(&p.body["attachments"]);
        self.files.extend(after);
        self.all();
    }

    pub fn pending_height(&self, chan: Id) -> i32 {
        let rows = self.pending.iter().filter(|p| p.channel == chan);
        let h: i32 = rows.map(|p| self.row_height(p)).sum();
        if h > 0 {
            h + self.px(6.0)
        } else {
            0
        }
    }

    fn row_height(&self, p: &Pending) -> i32 {
        match (&p.error, p.edit) {
            (Some(_), _) => self.px(48.0),
            // An edit on its way is already shown by the message it changes.
            (None, Some(_)) => 0,
            (None, None) => self.px(22.0),
        }
    }

    pub fn pending_view(&mut self, cv: &mut Canvas, chan: Id, x: i32, mut y: i32, w: i32) {
        let c = self.theme.colors.clone();
        let list: Vec<usize> = (0..self.pending.len()).filter(|i| self.pending[*i].channel == chan).collect();
        for i in list {
            let p = &self.pending[i];
            let h = self.row_height(p);
            if h == 0 {
                continue;
            }
            let mut text = p.text.replace('\n', " ");
            if !p.files.is_empty() {
                let names: Vec<&str> = p.files.iter().map(|f| f.0.as_str()).collect();
                text = format!("{text}  [{}]", names.join(", ")).trim_start().into();
            }
            if text.is_empty() {
                text = if p.edit.is_some() { "An edit" } else { "A sticker" }.into();
            }
            let (error, nonce, again) = (p.error.clone(), p.nonce.clone(), !p.text.is_empty() || !p.files.is_empty());
            if error.is_none() && !p.files.is_empty() {
                text = format!("Sending {}%  {text}", p.gone);
            }
            let col = if error.is_some() { c.text } else { c.faint };
            let mut room = w;
            if error.is_none() && p.cancel.as_ref().is_some_and(|c| c.available()) {
                let bw = self.px(70.0);
                room -= bw;
                self.button(cv, Rect::new(x + room, y, bw, h), "Cancel", Act::CancelUpload(nonce.clone()), false);
            }
            self.txt(cv, &text, x, y + self.px(11.0), room, Face::Ui, col);
            if let Some(e) = error {
                let what = if self.pending[i].edit.is_some() { "Edit not saved" } else { "Not sent" };
                let line = y + self.px(34.0);
                let mut bx = x;
                let why = format!("{what}: {e}");
                let buttons = [
                    ("retry", Some(Act::Resend(nonce.clone()))),
                    ("edit", again.then(|| Act::Rework(nonce.clone()))),
                    ("remove", Some(Act::Unsend(nonce))),
                ];
                let room = w - self.px(210.0).min(w / 2);
                let used = self.tw(&why, Face::Small).min(room);
                self.txt(cv, &why, bx, line, room, Face::Small, c.danger);
                bx += used + self.px(10.0);
                for (label, act) in buttons {
                    let Some(act) = act else { continue };
                    let bw = self.tw(label, Face::Small) + self.px(14.0);
                    let r = Rect::new(bx, line - self.px(11.0), bw, self.px(22.0));
                    self.button(cv, r, label, act, false);
                    bx += bw + self.px(4.0);
                }
            }
            y += h;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{receipt, wait_text};

    #[test]
    fn a_success_status_alone_does_not_confirm_a_send() {
        for bad in ["", "false", "{}", r#"{"id":"4","channel_id":"3"}"#] {
            assert!(receipt(bad.into()).is_err());
        }
    }

    #[test]
    fn a_wait_is_said_shortly() {
        let said = [0, 1, 60, 61, 120, 3600, 3900].map(wait_text);
        assert_eq!(said, ["", "1 s", "60 s", "2 min", "2 min", "60 min", "1 h 5 min"]);
    }
}
