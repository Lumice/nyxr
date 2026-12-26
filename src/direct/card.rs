//! A short message from a profile. Its editor never shares the channel draft.
use crate::app::{edit_key, press_text, Act, App, Edited, KeyIn, Popup, Sheet, K};
use crate::canvas::{Canvas, Rect};
use crate::model::{Channel, Id, Message};
use crate::net::{Ev, Http};
use crate::view::Face;
use cosmic_text::{Attrs, Buffer, Edit, Editor, Family, Metrics, Shaping, Wrap};
use serde_json::json;

pub struct Quick {
    ed: Editor<'static>,
    at: (i32, i32),
    sending: Option<u64>,
    sent: bool,
}

impl Quick {
    fn new(a: &mut App) -> Self {
        let mut b = Buffer::new(&mut a.fonts.fs, Metrics::new(14.0, 20.0));
        b.set_wrap(Wrap::WordOrGlyph);
        let attrs = Attrs::new().family(Family::Name(&a.theme.fonts.ui));
        b.set_text("", &attrs, Shaping::Advanced, None);
        Self { ed: Editor::new(b), at: (0, 0), sending: None, sent: false }
    }

    fn text(&self) -> String {
        self.ed.with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"))
    }

    pub fn paste(&mut self, text: &str) {
        if self.sending.is_none() {
            self.ed.insert_string(text, None);
            self.sent = false;
        }
    }
}

pub struct Reply {
    user: Id,
    nonce: u64,
    result: Result<(Option<Box<Channel>>, Box<Message>), String>,
}

impl Http {
    pub fn open_direct(&self, user: Id) -> Result<Box<Channel>, String> {
        let b = self.call("POST", "/users/@me/channels", Some(json!({"recipient_id": user.to_string()})))?;
        serde_json::from_slice::<Box<Channel>>(&b)
            .ok()
            .filter(|c| c.kind == 1 && c.id != 0 && matches!(c.recipients.as_slice(), [u] if u.id == user))
            .ok_or_else(|| "Couldn't verify the recipient. Open the chat and try again.".into())
    }
}

impl App {
    pub fn can_write_card(&self, user: Id) -> bool {
        user != 0 && user != self.d.me.id && !self.d.blocked(user) && !self.net.http.dms_disabled
    }

    pub fn card_field(&mut self, cv: &mut Canvas, s: &mut Sheet, r: Rect) {
        let q = s.quick.get_or_insert_with(|| Box::new(Quick::new(self)));
        let t = self.theme.clone();
        let c = &t.colors;
        let size = t.fonts.size * self.scale;
        let pad = self.px(8.0);
        let label = if q.sending.is_some() {
            "Sending"
        } else if q.sent {
            "Sent"
        } else {
            "Send"
        };
        let w = self.tw(label, Face::Ui) + 2 * pad;
        let field = Rect { w: r.w - w - pad, ..r };
        let button = Rect::new(r.right() - w, r.y + pad, w, r.h - 2 * pad);
        let ready = q.sending.is_none();
        let empty = q.ed.with_buffer(|b| b.lines.len() == 1 && b.lines[0].text().is_empty());
        cv.boxed(field, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.input);
        let inner = field.inset(pad);
        q.at = (inner.x, inner.y);
        q.ed.with_buffer_mut(|b| {
            b.set_metrics(Metrics::new(size, size * 1.25));
            b.set_size(Some(inner.w as f32), Some(inner.h as f32));
        });
        q.ed.shape_as_needed(&mut self.fonts.fs, false);
        if empty {
            self.txt(
                cv,
                "Direct message",
                inner.x + pad / 2,
                inner.y + inner.h / 2,
                inner.w - pad / 2,
                Face::Ui,
                c.faint,
            );
        } else {
            let old = cv.push_clip(inner);
            self.draw_editor(cv, &q.ed, q.at, self.focused && ready);
            cv.clip = old;
        }
        if ready {
            self.on(field, Act::CardField);
        }
        if ready && !empty {
            self.button(cv, button, label, Act::CardSend, true);
        } else {
            self.centre(cv, label, button, Face::Ui, if q.sent { c.accent } else { c.muted });
        }
    }

    pub fn card_click(&mut self) {
        let n = self.presses();
        let Some(Popup::Profile(Sheet { quick: Some(q), .. })) = &mut self.popup else { return };
        let at = (self.mouse.0 - q.at.0, self.mouse.1 - q.at.1);
        press_text(&mut q.ed, &mut self.fonts.fs, at, n);
    }

    pub fn card_key(&mut self, e: &KeyIn) {
        if e.k == K::Enter && !e.shift {
            return self.card_send();
        }
        let Some(Popup::Profile(Sheet { quick: Some(q), .. })) = &mut self.popup else { return };
        if q.sending.is_none() {
            let edit = edit_key(&mut q.ed, &mut self.fonts, e, true);
            if matches!(edit, Edited::Changed(_)) {
                q.sent = false;
            }
            if let Edited::Copied(t) | Edited::Changed(Some(t)) = edit {
                self.copy(&t);
            }
            self.all();
        }
    }

    pub fn card_send(&mut self) {
        let Some(Popup::Profile(Sheet { user, quick: Some(q), .. })) = &self.popup else { return };
        let user = *user;
        if !self.can_write_card(user) || q.sending.is_some() {
            return;
        }
        let text = q.text();
        let text = text.trim().to_string();
        if text.is_empty() || self.too_long(&text) {
            return;
        }
        if self
            .toast
            .as_ref()
            .is_some_and(|(s, _)| s.starts_with(&format!("Not sent to {}:", self.d.user_name(user, 0))))
        {
            self.toast = None;
        }
        let me = self.d.me.id;
        let dm =
            self.d.channels.values().find(|c| c.kind == 1 && matches!(c.recipients.as_slice(), [u] if u.id == user));
        let known = dm.map(|c| c.id);
        self.nonce += 1;
        let nonce = self.nonce;
        if let Some(Popup::Profile(Sheet { quick: Some(q), .. })) = &mut self.popup {
            q.sending = Some(nonce);
        }
        self.net.post(move |h| {
            let send = || {
                let (id, fresh) = match known {
                    Some(id) => (id, None),
                    None => {
                        let c = h.open_direct(user)?;
                        (c.id, Some(c))
                    }
                };
                let body = json!({"content": text, "nonce": nonce.to_string(), "flags": 0});
                let data = h.call("POST", &format!("/channels/{id}/messages"), Some(body))?;
                let m = crate::compose::receipt(data)?;
                if m.channel_id != id || m.author.id != me {
                    return Err("Unexpected reply. Check the chat before retrying.".into());
                }
                Ok((fresh, m))
            };
            Some(Ev::CardReply(Reply { user, nonce, result: send() }))
        });
        self.all();
    }

    pub fn card_reply(&mut self, reply: Reply) {
        let top = self.popup.as_mut().filter(|p| matches!(p, Popup::Profile(_)));
        if let Some(Popup::Profile(Sheet { quick: Some(q), .. })) = top.or(self.under.as_deref_mut()) {
            if q.sending == Some(reply.nonce) {
                q.sending = None;
                if reply.result.is_ok() {
                    let attrs = Attrs::new().family(Family::Name(&self.theme.fonts.ui));
                    q.ed.with_buffer_mut(|b| b.set_text("", &attrs, Shaping::Advanced, None));
                    q.ed.set_cursor(cosmic_text::Cursor::new(0, 0));
                    q.ed.set_selection(cosmic_text::Selection::None);
                    q.sent = true;
                }
            }
        }
        match reply.result {
            Ok((c, m)) => {
                if let Some(c) = c.filter(|c| !self.d.channels.contains_key(&c.id)) {
                    self.on_ev(Ev::ChannelUp(c));
                }
                self.on_ev(Ev::Create(m));
                self.all();
            }
            Err(e) => self.say(format!("Not sent to {}: {e}", self.d.user_name(reply.user, 0))),
        }
    }
}
