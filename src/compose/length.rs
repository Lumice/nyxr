//! Count the text Fluxer receives, including the IDs behind mentions.
use crate::app::{Act, App};
use crate::canvas::{Canvas, Rect};
use crate::upload::Source;
use crate::view::Face;

impl App {
    pub(crate) fn message_count(&self) -> Option<u64> {
        let near = self.d.max_message.saturating_mul(4) / 5;
        let s = &self.ed_text;
        // Even a two-character mention grows by less than sixteen times on the wire.
        if (s.len() as u64) < near / 16
            || s.is_empty()
            || (s.len() as u64) < near && self.picked.is_empty() && !s.contains(':')
        {
            return None;
        }
        let encoded = self.encode(s);
        let text = if self.editing.is_none() && !self.in_forum() {
            super::silent_content(&encoded).unwrap_or(&encoded)
        } else {
            &encoded
        };
        let used = text.encode_utf16().count() as u64;
        (used >= near).then_some(used)
    }

    pub(crate) fn too_long(&mut self, text: &str) -> bool {
        let limit = self.d.max_message;
        if text.encode_utf16().count() as u64 <= limit {
            return false;
        }
        self.say(format!("Shorten the message to {limit} characters."));
        true
    }

    fn can_convert(&self) -> bool {
        // A private command's arguments must never become a channel attachment.
        let text = self.ed_text.trim_start();
        let body = super::silent_content(text).unwrap_or(text);
        self.editing.is_none()
            && (self.in_forum() || !body.starts_with('/'))
            && self.ed_count.is_some_and(|used| used > self.d.max_message)
    }

    pub(crate) fn attach_text(&mut self) {
        if !self.can_convert() {
            return;
        }
        if let Some(why) = self.no_files() {
            return self.say(why);
        }
        let before = self.files.len();
        let silent = !self.in_forum() && super::silent_content(&self.encode(&self.ed_text)).is_some();
        let text = if silent { super::silent_content(&self.ed_text).unwrap_or(&self.ed_text) } else { &self.ed_text };
        self.add_file("message.txt".into(), Source::Memory(text.as_bytes().to_vec().into()));
        // A full queue or a file size limit must leave the entire draft in place.
        if self.files.len() > before {
            self.clear_editor();
            if silent {
                self.set_editor("@silent ");
            }
            self.save_drafts();
        }
    }

    /// The right edge left for slow mode and the names of people typing.
    pub(crate) fn count_view(&mut self, cv: &mut Canvas, area: Rect) -> i32 {
        let Some(used) = self.ed_count else { return area.right() };
        let limit = self.d.max_message;
        let c = self.theme.colors.clone();
        let over = used > limit;
        let text = format!("{used}/{limit}");
        let gap = self.px(8.0);
        let w = self.tw(&text, Face::Small).min(area.w);
        let x = area.right() - w;
        self.txt(cv, &text, x, area.y + area.h / 2, w, Face::Small, if over { c.danger } else { c.muted });
        if self.can_convert() && self.d.can_attach(self.chan) {
            let name = "Attach text";
            let w = self.tw(name, Face::Small).min((x - gap - area.x).max(0));
            let r = Rect::new(x - gap - w, area.y, w, area.h);
            self.txt(cv, name, r.x, r.y + r.h / 2, w, Face::Small, c.accent);
            self.on(r, Act::AttachText);
            return r.x - gap;
        }
        x - gap
    }
}
