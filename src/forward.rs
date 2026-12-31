//! Forwarding a message to other channels and people. Fluxer copies what the
//! message holds. An optional comment follows as a separate message.

use crate::app::{Act, App, Data, KeyIn, Popup, K};
use crate::canvas::{Canvas, Rect};
use crate::model::Id;
use crate::net::Ev;
use crate::view::Face;
use cosmic_text::{Edit, Editor, Metrics};
use serde_json::json;
use std::cmp::Reverse;

/// Fluxer's client lets one message go to this many places at once.
const MOST: usize = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dest {
    Channel(Id),
    /// A friend there is no conversation with yet.
    Person(Id),
}

pub struct Forward {
    msg: Id,
    from: Id,
    q: String,
    sel: usize,
    comment: Editor<'static>,
    pub(crate) writing: bool,
    at: Rect,
    picked: Vec<Dest>,
}

impl Forward {
    pub fn paste(&mut self, line: &mut crate::line::Line, pages: &mut crate::undo::Pages, text: &str) {
        if self.writing {
            pages.put(&mut self.comment, text);
        } else {
            line.put(&mut self.q, &text.replace('\n', " "));
            self.sel = 0;
        }
    }

    fn text(&self) -> String {
        self.comment.with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"))
    }
}

impl Data {
    fn forward_to(&self, dest: Dest) -> bool {
        match dest {
            Dest::Person(u) => {
                !self.dms_disabled && u != 0 && u != self.me.id && self.friends.get(&u).is_some_and(|r| r.kind == 1)
            }
            Dest::Channel(id) => self.channels.get(&id).is_some_and(|c| {
                c.has_text()
                    && self.sees(id)
                    && self.gate(id).is_none()
                    && self.silenced(id).is_none()
                    && (c.kind != 1 || matches!(c.recipients.as_slice(), [u] if u.id != 0 && !self.blocked(u.id)))
            }),
        }
    }
}

impl App {
    pub fn start_forward(&mut self, msg: Id) {
        let f = Forward {
            msg,
            from: self.chan,
            q: String::new(),
            sel: 0,
            picked: Vec::new(),
            comment: self.text_editor(),
            writing: false,
            at: Rect::default(),
        };
        self.popup = Some(Popup::Forward(Box::new(f)));
        self.all();
    }

    fn dest_name(&self, d: Dest) -> String {
        match d {
            Dest::Channel(c) => {
                format!("{}{}", self.d.channels.get(&c).map_or("", |c| c.mark()), self.d.chan_name(c))
            }
            Dest::Person(u) => format!("@{}", self.d.user_name(u, 0)),
        }
    }

    /// Places that can be written to and match what was typed; chosen ones first.
    fn places(&self, q: &str, picked: &[Dest]) -> Vec<Dest> {
        let q = q.trim().trim_start_matches(['#', '@']).to_lowercase();
        let matches = |name: &str, more: &str| q.split_whitespace().all(|w| name.contains(w) || more.contains(w));
        let mut found: Vec<(bool, Reverse<Id>, Dest)> = Vec::new();
        let allowed = |d| self.d.forward_to(d);
        for c in self.d.channels.values().filter(|c| allowed(Dest::Channel(c.id))) {
            let name = self.d.chan_name(c.id).to_lowercase();
            let guild = self.d.guild(c.guild_id).map(|g| g.name.to_lowercase()).unwrap_or_default();
            if matches(&name, &guild) {
                found.push((!name.starts_with(&q), Reverse(c.last_message_id), Dest::Channel(c.id)));
            }
        }
        let talking =
            |u: Id| self.d.channels.values().any(|c| c.kind == 1 && c.recipients.first().is_some_and(|r| r.id == u));
        for u in self.d.friends.keys().filter(|u| allowed(Dest::Person(**u)) && !talking(**u)) {
            let name = self.d.user_name(*u, 0).to_lowercase();
            if matches(&name, "") {
                found.push((!name.starts_with(&q), Reverse(0), Dest::Person(*u)));
            }
        }
        found.sort_by_key(|f| (f.0, f.1, self.dest_name(f.2)));
        let rest = found.into_iter().map(|f| f.2).filter(|d| !picked.contains(d));
        picked.iter().copied().chain(rest).take(10).collect()
    }

    pub fn forward_pick(&mut self, d: Dest) {
        let Some(Popup::Forward(f)) = &mut self.popup else { return };
        if let Some(i) = f.picked.iter().position(|p| *p == d) {
            f.picked.remove(i);
        } else if f.picked.len() < MOST {
            f.picked.push(d);
            (f.q, f.sel) = (String::new(), 0);
        } else {
            self.say("At most 5 places at once.");
        }
        self.all();
    }

    pub fn forward_focus(&mut self, comment: bool) {
        let n = self.presses();
        let Some(Popup::Forward(f)) = &mut self.popup else { return };
        f.writing = comment;
        if comment {
            let at = (self.mouse.0 - f.at.x, self.mouse.1 - f.at.y);
            crate::app::press_text(&mut f.comment, &mut self.fonts.fs, at, n);
        }
        self.all();
    }

    fn slow_target(&self, f: &Forward) -> bool {
        f.picked.iter().any(|d| {
            let Dest::Channel(c) = *d else { return false };
            self.d.channels.get(&c).is_some_and(|c| (1..=21600).contains(&c.rate_limit_per_user))
                && !self.d.can_in(c, crate::admin::HURRY)
        })
    }

    pub fn forward_key(&mut self, e: KeyIn) {
        let Some(Popup::Forward(f)) = &self.popup else { return };
        if e.k == K::Enter && e.ctrl {
            return self.forward_send();
        }
        let slow = self.slow_target(f);
        let places = if f.writing { vec![] } else { self.places(&f.q, &f.picked) };
        let Some(Popup::Forward(f)) = &mut self.popup else { return };
        match e.k {
            K::Tab => f.writing = !f.writing && !slow,
            _ if f.writing => {
                use crate::app::Edited;
                match crate::app::edit_key(&mut f.comment, &mut self.fonts, &e, true) {
                    Edited::Copied(t) | Edited::Changed(Some(t)) => self.copy(&t),
                    _ => {}
                }
            }
            K::Up => f.sel = f.sel.saturating_sub(1),
            K::Down => f.sel = (f.sel + 1).min(places.len().saturating_sub(1)),
            K::Enter => {
                if let Some(&d) = places.get(f.sel) {
                    self.forward_pick(d);
                }
            }
            _ => {
                if self.line.edit(&mut f.q, &e) {
                    f.sel = 0;
                }
            }
        }
        self.all();
    }

    pub fn forward_send(&mut self) {
        let Some(Popup::Forward(f)) = &self.popup else { return };
        if f.picked.is_empty() {
            return;
        }
        if let Some(d) = f.picked.iter().find(|d| !self.d.forward_to(**d)) {
            return self.say(format!("Remove {} before forwarding. It is no longer available.", self.dest_name(*d)));
        }
        if f.picked.iter().any(|d| matches!(d, Dest::Channel(c) if self.slow_left(*c) > 0)) {
            return self.say("Wait for slow mode to end before forwarding.");
        }
        let text = if self.slow_target(f) { String::new() } else { f.text() };
        if text.encode_utf16().count() as u64 > self.d.max_message {
            return self.say("Shorten the comment before forwarding.");
        }
        let mut text = text.trim();
        let mut flags = 0;
        if let Some(rest) = text.strip_prefix("@silent").filter(|s| s.is_empty() || s.starts_with(char::is_whitespace))
        {
            flags = 1 << 12;
            text = rest.trim_start();
        }
        let Some(Popup::Forward(f)) = self.popup.take() else { return };
        let guild = self.guild_of(f.from);
        for d in f.picked {
            self.nonce += 1;
            let mut reference = json!({"message_id": f.msg.to_string(), "channel_id": f.from.to_string(), "type": 1});
            if guild != 0 {
                reference["guild_id"] = guild.to_string().into();
            }
            let body = json!({"message_reference": reference, "nonce": self.nonce.to_string(), "flags": flags});
            let comment = (!text.is_empty()).then(|| {
                self.nonce += 1;
                json!({"content": text, "nonce": self.nonce.to_string(), "flags": flags})
            });
            let name = self.dest_name(d);
            self.net.job(move |h| {
                let channel = match d {
                    Dest::Channel(c) => Ok(c),
                    Dest::Person(u) => h.open_direct(u).map(|c| c.id),
                };
                let sent = channel.and_then(|c| {
                    let path = format!("/channels/{c}/messages");
                    h.call("POST", &path, Some(body))?;
                    Ok(path)
                });
                let path = match sent {
                    Ok(path) => path,
                    Err(e) => return Some(Ev::Failed(format!("Not forwarded to {name}: {e}"))),
                };
                if let Some(comment) = comment {
                    if let Err(e) = h.call("POST", &path, Some(comment)) {
                        return Some(Ev::Failed(format!("Forwarded to {name}, but the comment failed: {e}")));
                    }
                }
                Some(Ev::Failed(format!("Forwarded to {name}")))
            });
        }
        self.all();
    }

    pub fn forward_view(&mut self, cv: &mut Canvas, f: &mut Forward) {
        let t = self.theme.clone();
        let c = &t.colors;
        let places = self.places(&f.q, &f.picked);
        let (rh, p, field) = (self.px(32.0), self.px(12.0), self.px(36.0));
        let slow = self.slow_target(f);
        if slow {
            f.writing = false;
        }
        let size = t.fonts.size * self.scale;
        let lh = (size * 1.45).round() as i32;
        let height = if slow { field } else { lh * 2 + p };
        let (r, rows) = self.result_panel(places.len(), f.sel, 2 * field + 5 * p + height, rh);
        let w = r.w;
        self.panel(cv, r);
        let search = Rect::new(r.x + p, r.y + p, w - 2 * p, field);
        self.line_field(cv, search, &f.q, "Forward to a channel or person", !f.writing);
        self.on(search, Act::ForwardFocus(false));
        let mut y = r.y + 2 * p + field;
        if places.is_empty() {
            self.txt(cv, "Nothing matches.", r.x + 2 * p, y + rh / 2, w, Face::Ui, c.muted);
            y += rh;
        }
        for i in rows {
            let d = places[i];
            let row = Rect::new(r.x + p, y, w - 2 * p, rh);
            let (picked, on) = (f.picked.contains(&d), i == f.sel && !f.writing);
            if on || self.hot(&row) {
                cv.rrect(row, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
            }
            let col = if on { c.selected_text } else { c.text };
            let side = self.px(16.0);
            let tick = Rect::new(row.x + p, row.y + (rh - side) / 2, side, side);
            // Told apart from the highlighted row's own colour.
            let fill = match (picked, on) {
                (true, true) => c.selected_text,
                (true, false) => c.accent,
                _ => c.raised,
            };
            cv.boxed(tick, self.px(t.shape.radius as f32).min(side / 4), self.px(1.0), c.border, fill);
            let guild = match d {
                Dest::Channel(id) => self.d.channels.get(&id).map_or(0, |c| c.guild_id),
                Dest::Person(_) => 0,
            };
            let guild = self.d.guild(guild).map(|g| g.name.clone()).unwrap_or_default();
            let gw = self.tw(&guild, Face::Small).min(w / 3);
            let name = self.dest_name(d);
            let x = tick.right() + p;
            self.txt(cv, &name, x, row.y + rh / 2, row.right() - x - gw - 2 * p, Face::Name, col);
            let dim = if on { col } else { c.muted };
            self.txt(cv, &guild, row.right() - gw - p, row.y + rh / 2, gw, Face::Small, dim);
            self.on(row, Act::ForwardPick(d));
            y += rh;
        }
        y += p;
        let area = Rect::new(search.x, y, search.w, height);
        if slow {
            self.txt(
                cv,
                "Forward without a comment due to slow mode.",
                area.x,
                y + height / 2,
                area.w,
                Face::Ui,
                c.muted,
            );
        } else {
            let border = if f.writing { c.accent } else { c.border };
            cv.boxed(area, self.px(t.shape.radius as f32), self.px(1.0), border, c.input);
            f.at = area.inset(p / 2);
            f.comment.with_buffer_mut(|b| {
                b.set_metrics(Metrics::new(size, lh as f32));
                b.set_size(Some(f.at.w as f32), Some(f.at.h as f32));
            });
            crate::text::color_emoji(&mut f.comment);
            f.comment.shape_as_needed(&mut self.fonts.fs, false);
            let used = f.text().encode_utf16().count() as u64;
            if used == 0 {
                self.txt(
                    cv,
                    "Add a comment (optional)",
                    f.at.x + self.px(4.0),
                    f.at.y + lh / 2,
                    f.at.w,
                    Face::Ui,
                    c.faint,
                );
            }
            let old = cv.push_clip(f.at);
            self.draw_editor(cv, &f.comment, (f.at.x, f.at.y), f.writing && self.focused);
            cv.clip = old;
            self.on(area, Act::ForwardFocus(true));
            let (hint, col) = if used > self.d.max_message.saturating_mul(4) / 5 {
                (format!("{used}/{}", self.d.max_message), if used > self.d.max_message { c.danger } else { c.muted })
            } else {
                (if self.touch.on { String::new() } else { "Ctrl+Enter to forward".into() }, c.muted)
            };
            self.txt(cv, &hint, area.x, area.bottom() + p + field / 2, area.w / 2, Face::Small, col);
        }
        y = area.bottom() + p;
        let label = match f.picked.len() {
            0 => "Choose where to".into(),
            1 => "Forward".to_string(),
            n => format!("Forward to {n}"),
        };
        let bw = (self.tw(&label, Face::Ui) + self.px(32.0)).min(w - 2 * p);
        let button = Rect::new(r.right() - p - bw, y, bw, field);
        if f.picked.is_empty() {
            self.centre(cv, &label, button, Face::Ui, c.faint);
        } else {
            self.button(cv, button, &label, Act::ForwardSend, true);
        }
    }
}

#[test]
fn forwarding_only_opens_new_direct_chats_when_allowed() {
    let mut d = Data::default();
    d.friends.insert(2, serde_json::from_value(json!({"id":2,"type":1})).unwrap());
    assert!(d.forward_to(Dest::Person(2)));
    d.dms_disabled = true;
    assert!(!d.forward_to(Dest::Person(2)));
    let dm = serde_json::from_value(json!({"id":4,"type":1,"recipients":[{"id":2}]})).unwrap();
    d.channels.insert(4, dm);
    assert!(!d.forward_to(Dest::Channel(4)));
    d.channels.get_mut(&4).unwrap().kind = 3;
    assert!(!d.forward_to(Dest::Channel(4)));
    d.channels.get_mut(&4).unwrap().kind = 999;
    assert!(d.forward_to(Dest::Channel(4)));
    d.channels.get_mut(&4).unwrap().kind = 1;
    d.dms_disabled = false;
    assert!(d.forward_to(Dest::Channel(4)));
    d.friends.get_mut(&2).unwrap().kind = 2;
    assert!(!d.forward_to(Dest::Channel(4)));
}
