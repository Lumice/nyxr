//! Forwarding a message to other channels and people. Fluxer copies what the
//! message holds, so only its address is sent.

use crate::app::{Act, App, KeyIn, Popup, K};
use crate::canvas::{Canvas, Rect};
use crate::model::Id;
use crate::net::Ev;
use crate::view::Face;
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
    pub q: String,
    pub sel: usize,
    picked: Vec<Dest>,
}

impl App {
    pub fn start_forward(&mut self, msg: Id) {
        let f = Forward { msg, from: self.chan, q: String::new(), sel: 0, picked: Vec::new() };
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
        for c in self.d.channels.values().filter(|c| c.has_text() && self.d.silenced(c.id).is_none()) {
            let name = self.d.chan_name(c.id).to_lowercase();
            let guild = self.d.guild(c.guild_id).map(|g| g.name.to_lowercase()).unwrap_or_default();
            if matches(&name, &guild) {
                found.push((!name.starts_with(&q), Reverse(c.last_message_id), Dest::Channel(c.id)));
            }
        }
        let talking =
            |u: Id| self.d.channels.values().any(|c| c.kind == 1 && c.recipients.first().is_some_and(|r| r.id == u));
        for (u, _) in self.d.friends.iter().filter(|(u, r)| r.kind == 1 && !talking(**u)) {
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

    pub fn forward_key(&mut self, e: KeyIn) {
        let Some(Popup::Forward(f)) = &self.popup else { return };
        let places = self.places(&f.q, &f.picked);
        let chosen = places.get(f.sel).copied();
        let Some(Popup::Forward(f)) = &mut self.popup else { return };
        match e.k {
            K::Up => f.sel = f.sel.saturating_sub(1),
            K::Down => f.sel = (f.sel + 1).min(places.len().saturating_sub(1)),
            K::Enter if e.ctrl => return self.forward_send(),
            K::Enter => {
                if let Some(d) = chosen {
                    self.forward_pick(d);
                }
            }
            K::Back => {
                f.q.pop();
                f.sel = 0;
            }
            K::Char if !e.ctrl && !e.alt => {
                f.q += &e.text;
                f.sel = 0;
            }
            _ => {}
        }
        self.all();
    }

    pub fn forward_send(&mut self) {
        if !matches!(&self.popup, Some(Popup::Forward(f)) if !f.picked.is_empty()) {
            return;
        }
        let Some(Popup::Forward(f)) = self.popup.take() else { return };
        let guild = self.guild_of(f.from);
        for d in f.picked {
            self.nonce += 1;
            let mut reference = json!({"message_id": f.msg.to_string(), "channel_id": f.from.to_string(), "type": 1});
            if guild != 0 {
                reference["guild_id"] = guild.to_string().into();
            }
            let body = json!({"message_reference": reference, "nonce": self.nonce.to_string()});
            let name = self.dest_name(d);
            self.net.job(move |h| {
                let channel = match d {
                    Dest::Channel(c) => Ok(c),
                    Dest::Person(u) => h
                        .call("POST", "/users/@me/channels", Some(json!({"recipient_id": u.to_string()})))
                        .and_then(|b| serde_json::from_slice::<crate::model::Channel>(&b).map_err(|e| e.to_string()))
                        .map(|c| c.id),
                };
                let sent = channel.and_then(|c| h.call("POST", &format!("/channels/{c}/messages"), Some(body)));
                Some(Ev::Failed(match sent {
                    Ok(_) => format!("Forwarded to {name}"),
                    Err(e) => format!("Not forwarded to {name}: {e}"),
                }))
            });
        }
        self.all();
    }

    pub fn forward_view(&mut self, cv: &mut Canvas, f: &Forward) {
        let t = self.theme.clone();
        let c = &t.colors;
        let places = self.places(&f.q, &f.picked);
        let (rh, p, field) = (self.px(32.0), self.px(10.0), self.px(38.0));
        let w = self.px(460.0).min(self.size.0 - 2 * p);
        let h = 2 * field + 4 * p + places.len().max(1) as i32 * rh;
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 / 6).min(self.size.1 - h).max(0), w, h);
        self.panel(cv, r);
        self.field(cv, Rect::new(r.x + p, r.y + p, w - 2 * p, field), &f.q, "Forward to a channel or person");
        let mut y = r.y + 2 * p + field;
        if places.is_empty() {
            self.txt(cv, "Nothing matches.", r.x + 2 * p, y + rh / 2, w, Face::Ui, c.muted);
            y += rh;
        }
        for (i, d) in places.into_iter().enumerate() {
            let row = Rect::new(r.x + p, y, w - 2 * p, rh);
            let (picked, on) = (f.picked.contains(&d), i == f.sel);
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
