//! The box that says who reacted, shown while the pointer rests on a reaction.

use crate::app::{Act, App, Sz};
use crate::canvas::{Canvas, Rect};
use crate::model::{Emoji, Id, User};
use crate::net::{enc, Ev};
use crate::text::{Look, Run};
use crate::view::Face;
use std::time::{Duration, Instant};

/// Most names written out before "and 5 others".
const NAMES: usize = 12;

pub struct Tip {
    msg: Id,
    emoji: Emoji,
    /// When to ask who it was. None once asked.
    pub at: Option<Instant>,
    /// Who reacted, as far as asked for. None until known.
    who: Option<Vec<Id>>,
    failed: bool,
}

/// "Mimi, Theo and 3 others". `more` counts the people without a name here.
fn listed(names: &[String], more: u32) -> String {
    let rest = match more {
        0 => None,
        1 => Some("1 other".to_string()),
        n => Some(format!("{n} others")),
    };
    let mut v: Vec<&str> = names.iter().map(String::as_str).chain(rest.as_deref()).collect();
    match v.pop() {
        Some(last) if !v.is_empty() => format!("{} and {last}", v.join(", ")),
        Some(last) => last.into(),
        None => String::new(),
    }
}

/// What an emoji is called, such as `:wave:`.
pub fn called(e: &Emoji) -> String {
    if e.id != 0 {
        return format!(":{}:", e.name);
    }
    emojis::get(&e.name).map_or(String::new(), |e| e.shortcode().map_or(e.name().into(), |s| format!(":{s}:")))
}

/// How an emoji is sent in a request path.
pub fn code(e: &Emoji) -> String {
    enc(&if e.id != 0 { format!("{}:{}", e.name, e.id) } else { e.name.clone() })
}

impl App {
    /// Follows the pointer: starts, keeps or drops the box.
    pub fn tip_follow(&mut self) {
        let over = match self.hit(self.mouse.0, self.mouse.1).map(|h| &h.act) {
            Some(Act::React(m, e)) if self.popup.is_none() => Some((*m, e.clone())),
            _ => None,
        };
        if over.as_ref().map(|o| (o.0, &o.1)) == self.tip.as_ref().map(|t| (t.msg, &t.emoji)) {
            return;
        }
        if self.tip.take().is_some_and(|t| t.at.is_none()) {
            self.dirty = self.dirty.union(&self.area_msgs);
        }
        self.tip = over.map(|(msg, emoji)| Tip {
            msg,
            emoji,
            at: Some(Instant::now() + Duration::from_millis(250)),
            who: None,
            failed: false,
        });
    }

    pub fn tip_ask(&mut self) {
        let chan = self.chan;
        let Some(t) = &mut self.tip else { return };
        t.at = None;
        let (message, emoji) = (t.msg, t.emoji.clone());
        let path = format!("/channels/{chan}/messages/{message}/reactions/{}?limit={NAMES}", code(&emoji));
        self.net.side(move |h| Some(Ev::Reactors { message, emoji, users: h.get::<Vec<User>>(&path).ok() }));
    }

    pub fn tip_known(&mut self, message: Id, emoji: Emoji, users: Option<Vec<User>>) {
        let ids = users.as_ref().map(|v| v.iter().map(|u| u.id).collect());
        for u in users.into_iter().flatten() {
            self.d.users.entry(u.id).or_insert(u);
        }
        if let Some(t) = self.tip.as_mut().filter(|t| t.msg == message && t.emoji == emoji) {
            t.failed = ids.is_none();
            t.who = ids;
            self.dirty = self.dirty.union(&self.area_msgs);
        }
    }

    /// Keeps the names right when someone reacts while the box is open.
    pub fn tip_changed(&mut self, message: Id, emoji: &Emoji, user: Id, add: bool) {
        let Some(t) = self.tip.as_mut().filter(|t| t.msg == message && t.emoji == *emoji) else { return };
        if let Some(w) = &mut t.who {
            w.retain(|u| *u != user);
            if add {
                w.push(user);
            }
        }
    }

    pub fn tip_view(&mut self, cv: &mut Canvas) {
        let Some(t) = self.tip.as_ref().filter(|t| t.who.is_some() || t.failed) else { return };
        // The message may have moved away from under the pointer.
        let chip = match self.hit(self.mouse.0, self.mouse.1) {
            Some(h) if matches!(&h.act, Act::React(m, e) if *m == t.msg && *e == t.emoji) => h.r,
            _ => return,
        };
        let (msg, emoji, failed) = (t.msg, t.emoji.clone(), t.failed);
        let who = t.who.clone().unwrap_or_default();
        let Some((count, mine)) = self
            .log()
            .msgs
            .iter()
            .find(|m| m.id == msg)
            .and_then(|m| m.reactions.iter().find(|r| r.emoji == emoji))
            .map(|r| (r.count, r.me))
        else {
            return;
        };
        let (me, guild) = (self.d.me.id, self.guild_of(self.chan));
        let mut names: Vec<String> = Vec::new();
        if mine {
            names.push("You".into());
        }
        let others = who.iter().filter(|u| **u != me);
        names.extend(others.take(NAMES - names.len()).map(|u| self.d.user_name(*u, guild)));
        let more = count.saturating_sub(names.len() as u32);
        let called = called(&emoji);
        let s = if failed {
            format!("{called}\nCould not load who reacted.")
        } else {
            format!("{called}\n{}", listed(&names, more))
        };

        let th = self.theme.clone();
        let c = &th.colors;
        let size = th.fonts.size * 0.92 * self.scale * self.cfg.size(Sz::Text);
        let look = Look {
            family: &th.fonts.ui,
            code: &th.fonts.code,
            size,
            line: (size * 1.4).round(),
            color: c.text,
            link: c.text,
            mention: c.text,
            code_color: c.text,
            tint: [c.text; 4],
            emoji: size,
            uni: 1.0,
        };
        let (p, es) = (self.px(10.0), self.px(36.0));
        let area = self.area_msgs;
        let room = self.px(260.0).min(area.w - es - 5 * p);
        if room < self.px(60.0) {
            return;
        }
        let tb = self.fonts.layout(&[Run { text: s, st: 0, span: None }], &look, room, &|_| (String::new(), None));
        let (w, h) = (es + tb.w + 3 * p, tb.h.max(es) + 2 * p);
        let gap = self.px(6.0);
        let x = (chip.x + (chip.w - w) / 2).min(area.right() - w - gap).max(area.x + gap);
        // Above the reaction, or below where that has no room.
        let above = chip.y - gap - h;
        let y = if above >= area.y { above } else { chip.bottom() + gap };
        let r = Rect::new(x, y, w, h);
        let old = cv.push_clip(area);
        cv.boxed(r, self.px(th.shape.radius as f32), self.px(1.0), c.border, c.raised);
        let er = Rect::new(x + p, y + (h - es) / 2, es, es);
        if emoji.id != 0 {
            let req = self.emoji_req(&emoji, es);
            self.pic(cv, er, &req, 0);
        } else {
            self.centre(cv, &emoji.name, er, Face::Emoji, c.text);
        }
        self.fonts.draw(cv, &tb.buf, er.right() + p, y + (h - tb.h) / 2, c.text, &|_| true);
        cv.clip = old;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_like_a_sentence() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(listed(&n(&["You"]), 0), "You");
        assert_eq!(listed(&n(&["You", "Mimi"]), 0), "You and Mimi");
        assert_eq!(listed(&n(&["You", "Mimi", "Theo"]), 1), "You, Mimi, Theo and 1 other");
        assert_eq!(listed(&n(&["Mimi"]), 4), "Mimi and 4 others");
        assert_eq!(listed(&[], 2), "2 others");
    }
}
