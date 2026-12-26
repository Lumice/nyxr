//! An 18+ channel needs both account access and consent for the scope
//! setting the restriction. Threads use their parent channel.
use crate::admin::{req, CHANNELS};
use crate::app::{Act, App, Data, Popup};
use crate::canvas::{Canvas, Rect};
use crate::model::*;
use crate::view::Face;
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Gate {
    Closed,
    Channel(Id),
    Category(Id),
    Guild(Id),
}

impl Data {
    pub fn gate(&self, id: Id) -> Option<Gate> {
        let c = self.channels.get(&id)?;
        if c.guild_id == 0 {
            return None;
        }
        let allowed = self.me.nsfw_allowed == Some(true);
        let guild = self.guild(c.guild_id).is_some_and(|g| g.nsfw);
        if guild && !allowed {
            return Some(Gate::Closed);
        }
        let c = if c.is_thread() {
            let Some(parent) = self.channels.get(&c.parent_id) else { return Some(Gate::Closed) };
            parent
        } else {
            c
        };
        let category = self.channels.get(&c.parent_id).filter(|p| p.kind == 4);
        let scope = match (c.nsfw_override, category.and_then(|p| p.nsfw_override)) {
            (Some(false), _) | (None, Some(false)) => return None,
            (Some(true), _) if c.kind == 4 => Gate::Category(c.id),
            (Some(true), _) => Gate::Channel(c.id),
            (None, Some(true)) => Gate::Category(c.parent_id),
            _ if guild => Gate::Guild(c.guild_id),
            _ => return None,
        };
        if !allowed {
            Some(Gate::Closed)
        } else if self.prefs.agreed.contains(&scope) || self.accepted.contains(&scope) {
            None
        } else {
            Some(scope)
        }
    }

    pub fn age_items(&self, c: &Channel) -> Vec<(String, Act)> {
        if c.guild_id == 0 || c.is_thread() || self.powers_in(c.id).is_none_or(|p| p & (1 << CHANNELS) == 0) {
            return vec![];
        }
        let current = match c.nsfw_override {
            Some(true) => "18+",
            Some(false) => "Not 18+",
            None => "Inherited",
        };
        vec![(format!("Age restriction ({current})"), Act::AgeMenu(c.id))]
    }
}

impl App {
    pub fn age_menu(&mut self, id: Id) {
        let Some(c) = self.d.channels.get(&id) else { return };
        if self.d.age_items(c).is_empty() {
            return;
        }
        let inherit = if c.parent_id == 0 { "Follow server" } else { "Follow category" };
        let items = [(inherit, None), ("18+", Some(true)), ("Not 18+", Some(false))]
            .into_iter()
            .filter(|(_, choice)| *choice != c.nsfw_override)
            .map(|(name, choice)| {
                let r = req("PATCH", format!("/channels/{id}"), json!({"nsfw_override": choice}), "");
                (name.into(), Act::Do(Box::new(r)))
            })
            .collect();
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub fn ask_entry(&mut self, id: Id, next: Act) -> bool {
        let Some(reason) = self.d.gate(id) else { return false };
        self.over(Popup::Gate(id, reason, Box::new(next)));
        self.all();
        true
    }

    pub fn accept_entry(&mut self) {
        let Some(Popup::Gate(id, scope, next)) = self.popup.take() else { return };
        if scope == Gate::Closed || !self.d.sees(id) {
            return;
        }
        if self.d.gate(id) == Some(scope) {
            self.d.accepted.push(scope);
            // Fluxer keeps forum consent local to the device.
            let local = matches!(scope, Gate::Channel(c) if self.d.channels.get(&c).is_some_and(Channel::is_forum));
            if !local {
                self.change_prefs(move |b| crate::prefs::agree(b, scope));
            }
        }
        self.under = None;
        self.act(*next);
    }

    pub fn check_entry(&mut self) {
        if let Some(Popup::Gate(id, scope, _)) = &mut self.popup {
            match self.d.gate(*id) {
                Some(current) if current == *scope => {}
                current => {
                    if let Some(current) = current {
                        *scope = current;
                    } else {
                        self.popup = self.under.take().map(|p| *p);
                    }
                    self.all();
                }
            }
        }
        if self.voice.call.as_ref().is_some_and(|v| self.d.gate(v.chan).is_some()) {
            self.leave();
        }
        let id = self.chan;
        if self.d.gate(id).is_some() {
            self.stash(id);
            self.chan = 0;
            self.search = None;
            self.forum = None;
            self.sel = None;
            self.picks = None;
            self.logs.remove(&id);
            self.lay.clear();
            self.popup = None;
            self.under = None;
            self.ask_entry(id, Act::Open(id));
        }
    }

    pub fn gate_view(&mut self, cv: &mut Canvas, id: Id, scope: Gate) {
        let t = self.theme.clone();
        let c = &t.colors;
        let p = self.px(18.0);
        let w = self.px(444.0).min(self.size.0 - 2 * p);
        let iw = w - 2 * p;
        let message = match scope {
            Gate::Closed => "Your account cannot open this 18+ content. Check your age settings in Fluxer.",
            Gate::Channel(_) => "This channel contains content for adults. Continue only if you are 18 or older.",
            Gate::Category(_) => "This category contains content for adults. Continue only if you are 18 or older.",
            Gate::Guild(_) => "This server contains content for adults. Continue only if you are 18 or older.",
        };
        let run = crate::text::Run { text: message.into(), st: 0, span: None };
        let b = self.rich(&[run], t.fonts.size, c.text, iw, 0, false);
        let h = b.h + self.px(120.0);
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 2, w, h);
        self.panel(cv, r);
        let x = r.x + p;
        let title = format!("18+   {}", self.d.chan_name(id));
        self.txt(cv, &title, x, r.y + self.px(26.0), iw, Face::Name, c.bright);
        self.fonts.draw(cv, &b.buf, x, r.y + self.px(50.0), c.text, &|_| true);
        let (by, bw, bh) = (r.bottom() - self.px(50.0), self.px(108.0), self.px(32.0));
        let btn = |x| Rect::new(x, by, bw, bh);
        self.button(cv, btn(x), "Go back", Act::Close, false);
        if scope != Gate::Closed {
            self.button(cv, btn(r.right() - p - self.px(108.0)), "Continue", Act::AcceptEntry, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_access_comes_before_consent_and_threads_follow_their_parent() {
        let mut d = Data::default();
        d.guilds.push(Guild { id: 8, ..Default::default() });
        for (id, kind, parent_id, nsfw_override) in [(1, 4, 0, Some(true)), (2, 0, 1, None), (3, 11, 2, Some(false))] {
            d.channels.insert(id, Channel { id, kind, parent_id, guild_id: 8, nsfw_override, ..Default::default() });
        }
        assert_eq!(d.gate(3), Some(Gate::Closed));
        d.me.nsfw_allowed = Some(true);
        assert_eq!(d.gate(3), Some(Gate::Category(1)));
        d.accepted.push(Gate::Category(1));
        assert_eq!(d.gate(2), None);
        d.channels.get_mut(&2).unwrap().nsfw_override = Some(true);
        assert_eq!(d.gate(3), Some(Gate::Channel(2)));
        d.prefs.agreed.push(Gate::Channel(2));
        assert_eq!(d.gate(3), None);
        d.me.nsfw_allowed = Some(false);
        assert_eq!(d.gate(2), Some(Gate::Closed));
        d.channels.get_mut(&2).unwrap().nsfw_override = Some(false);
        assert_eq!(d.gate(3), None);
        d.guilds[0].nsfw = true;
        assert_eq!(d.gate(3), Some(Gate::Closed));
        d.me.nsfw_allowed = Some(true);
        assert_eq!(d.gate(3), None);
    }
}
