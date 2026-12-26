//! A tab is just a channel ID. All visits use the same back and forward
//! history and the same bounded message cache as opening a channel normally.

use crate::app::{Act, App, KeyIn, K};
use crate::canvas::{Canvas, Rect};
use crate::model::Id;
use crate::view::Face;

const LIMIT: usize = 9;

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Add(Id),
    Select(Id),
    Close(Id),
    List,
}

pub struct Tabs {
    owner: Id,
    ids: Vec<Id>,
    drag: Option<(Id, i32, bool)>,
}

impl Tabs {
    pub fn load(t: &toml::Table) -> Option<Box<Self>> {
        let owner = t.get("tab_account")?.as_str()?.parse().ok()?;
        let mut ids = Vec::new();
        for v in t.get("channel_tabs")?.as_array()?.iter().take(LIMIT) {
            if let Some(id) = v.as_str().and_then(|v| v.parse().ok()).filter(|id| *id != 0 && !ids.contains(id)) {
                ids.push(id);
            }
        }
        (ids.len() > 1).then(|| Box::new(Self { owner, ids, drag: None }))
    }

    pub fn save(&self, t: &mut toml::Table) {
        let ids: Vec<_> = self.ids.iter().map(Id::to_string).collect();
        t.insert("tab_account".into(), self.owner.to_string().into());
        t.insert("channel_tabs".into(), ids.into());
    }

    fn index(&self, id: Id) -> Option<usize> {
        self.ids.iter().position(|&i| i == id)
    }

    fn move_to(&mut self, from: Id, to: Id) {
        if let (Some(i), Some(j)) = (self.index(from), self.index(to)) {
            self.ids.remove(i);
            self.ids.insert(j, from);
        }
    }

    /// Ordinary navigation replaces the selected tab, unless the destination
    /// already has one. Back and forward follow that rule too.
    pub fn visit(&mut self, old: Id, id: Id) -> bool {
        if self.ids.contains(&id) {
            return true;
        }
        let i = self.index(old).unwrap_or_default();
        self.ids[i] = id;
        false
    }
}

impl App {
    fn tab_title(&self, id: Id) -> String {
        if !self.d.sees(id) {
            return "Unavailable".into();
        }
        let name = self.d.chan_name(id);
        let c = &self.d.channels[&id];
        let same = self.cfg.tabs.as_ref().is_some_and(|t| {
            t.ids.iter().any(|&i| i != id && self.d.channels.get(&i).is_some_and(|other| other.name == c.name))
        });
        if let Some(g) = self.d.guild(c.guild_id).filter(|_| same) {
            return format!("{name} · {}", g.name);
        }
        format!("{}{name}", c.mark())
    }

    pub fn check_tabs(&mut self) {
        let Some(t) = &mut self.cfg.tabs else { return };
        let old = t.ids.len();
        t.drag = None;
        if self.d.me.id != t.owner {
            t.ids.clear();
            self.cfg.last = 0;
        }
        t.ids.retain(|&id| self.d.sees(id) && self.d.channels.get(&id).is_some_and(|c| c.has_text() || c.is_forum()));
        if t.ids.len() == old {
            return;
        }
        if !t.ids.contains(&self.cfg.last) {
            self.cfg.last = t.ids.first().copied().unwrap_or_default();
        }
        if t.ids.len() < 2 {
            self.cfg.tabs = None;
        }
        self.cfg.save();
    }

    pub fn tab_action(&mut self, action: Action) {
        match action {
            Action::List => {
                let Some(t) = &self.cfg.tabs else { return };
                let rows = t.ids.iter().map(|&id| (self.tab_title(id), Act::Tab(Action::Select(id)))).collect();
                self.act(Act::More(rows));
            }
            Action::Add(id) | Action::Select(id) => {
                if !self.d.sees(id) || !self.d.channels.get(&id).is_some_and(|c| c.has_text() || c.is_forum()) {
                    return self.say("That channel is no longer available.");
                }
                if id == self.chan || self.ask_entry(id, Act::Tab(action)) {
                    return;
                }
                if matches!(action, Action::Add(_)) && self.chan != 0 {
                    let t = self.cfg.tabs.get_or_insert_with(|| {
                        Box::new(Tabs { owner: self.d.me.id, ids: vec![self.chan], drag: None })
                    });
                    if !t.ids.contains(&id) {
                        if t.ids.len() >= LIMIT {
                            return self.say("Close a tab first. Nine can be open at a time.");
                        }
                        t.ids.push(id);
                    }
                }
                self.open(id);
            }
            Action::Close(id) => {
                let Some(t) = &self.cfg.tabs else { return };
                let Some(i) = t.index(id) else { return };
                let other = t.ids.get(i + 1).copied().unwrap_or(t.ids[i.saturating_sub(1)]);
                if id == self.chan && !self.d.sees(other) {
                    self.check_tabs();
                    return self.say("That tab is no longer available.");
                }
                if id == self.chan && self.ask_entry(other, Act::Tab(action)) {
                    return;
                }
                let t = self.cfg.tabs.as_mut().unwrap();
                t.ids.remove(i);
                if t.ids.len() < 2 {
                    self.cfg.tabs = None;
                }
                if id == self.chan {
                    self.open(other);
                } else {
                    self.cfg.save();
                }
            }
        }
    }

    pub fn tab_key(&mut self, e: &KeyIn) -> bool {
        if !e.ctrl || e.alt || e.k != K::Tab || self.popup.is_some() {
            return false;
        }
        let Some(t) = &self.cfg.tabs else { return false };
        let i = t.index(self.chan).unwrap_or_default();
        let n = t.ids.len();
        let j = if e.shift { i + n - 1 } else { i + 1 };
        self.act(Act::Tab(Action::Select(t.ids[j % n])));
        true
    }

    pub fn tab_mouse(&mut self, middle: bool) -> bool {
        if self.popup.is_some() {
            return false;
        }
        let (x, y) = self.mouse;
        let action = match self.hit(x, y).map(|h| &h.act) {
            Some(Act::Open(id) | Act::Voice(id)) if self.area_side.contains(x, y) || self.area_rail.contains(x, y) => {
                Action::Add(*id)
            }
            Some(Act::Tab(Action::Select(id) | Action::Close(id))) if middle => Action::Close(*id),
            _ => return false,
        };
        self.keyboard_end();
        self.act(Act::Tab(action));
        true
    }

    pub fn tab_interrupt(&mut self) -> bool {
        let Some((_, _, moved)) = self.cfg.tabs.as_mut().and_then(|t| t.drag.take()) else { return false };
        if moved {
            self.cfg.save();
        }
        true
    }

    pub fn tab_down(&mut self) -> bool {
        let (x, y) = self.mouse;
        let Some(Act::Tab(Action::Select(id))) = self.hit(x, y).map(|h| &h.act) else { return false };
        let id = *id;
        if self.popup.is_some() {
            return false;
        }
        if let Some(t) = &mut self.cfg.tabs {
            t.drag = Some((id, x, false));
        }
        true
    }

    pub fn tab_pull(&mut self) -> bool {
        let Some((id, start, moved)) = self.cfg.tabs.as_ref().and_then(|t| t.drag) else { return false };
        let (x, y) = self.mouse;
        if !moved && (x - start).abs() < self.px(5.0) {
            return true;
        }
        if let Some(Act::Tab(Action::Select(to) | Action::Close(to))) = self.hit(x, y).map(|h| &h.act) {
            let to = *to;
            if to != id {
                let t = self.cfg.tabs.as_mut().unwrap();
                t.move_to(id, to);
                t.drag = Some((id, start, true));
                self.all();
            }
        }
        true
    }

    pub fn tab_up(&mut self) -> bool {
        let Some((id, _, moved)) = self.cfg.tabs.as_mut().and_then(|t| t.drag.take()) else { return false };
        if moved {
            self.cfg.save();
            self.all();
        } else if self.popup.is_none() {
            self.act(Act::Tab(Action::Select(id)));
        }
        true
    }

    pub fn tabs_view(&mut self, cv: &mut Canvas, area: Rect) -> i32 {
        if self.cfg.tabs.is_none() && !self.cfg.tab_bar {
            return 0;
        }
        let gap = self.px(4.0);
        let h = self.px(30.0);
        if area.h < 4 * h || area.w < 3 * h {
            return 0;
        }
        let mut ids = [self.chan; LIMIT];
        let n = if let Some(tabs) = &self.cfg.tabs {
            let n = tabs.ids.len();
            ids[..n].copy_from_slice(&tabs.ids);
            n
        } else {
            1
        };
        let ids = &ids[..n];
        let t = self.theme.clone();
        let c = &t.colors;
        let width = area.w - 2 * gap;
        let more = width < n as i32 * self.px(106.0) && n > 1;
        let room = if more { width - h - gap } else { width };
        let cap = ((room / self.px(106.0)).max(1) as usize).min(n);
        let i = ids.iter().position(|id| *id == self.chan).unwrap_or_default();
        let first = i.saturating_sub(cap / 2).min(n - cap);
        let w = (room / cap as i32).min(self.px(210.0));
        let y = area.y + gap;
        let rad = self.px(t.shape.radius as f32);
        for (i, &id) in ids.iter().skip(first).take(cap).enumerate() {
            let r = Rect::new(area.x + gap + i as i32 * w, y, w - gap, h);
            let on = id == self.chan;
            let bg = if on {
                c.selected
            } else if self.hot(&r) {
                c.hover
            } else {
                c.raised
            };
            let fg = if on {
                c.selected_text
            } else if self.d.lit(id) {
                c.bright
            } else {
                c.muted
            };
            cv.rrect(r, rad, bg);
            self.on(r, Act::Tab(Action::Select(id)));
            let pad = 2 * gap;
            let x = r.x + pad;
            let text = self.tab_title(id);
            let mut end = r.right() - pad;
            if n > 1 && r.w > 2 * h {
                let button = Rect::new(r.right() - h + gap, y + gap, h - 2 * gap, h - 2 * gap);
                let close = Act::Tab(Action::Close(id));
                if on {
                    if self.hot(&button) {
                        self.glow(cv, button, rad, fg);
                    }
                    self.cross_mark(cv, button, fg);
                    self.on(button, close);
                } else {
                    self.cross(cv, button, close);
                }
                end = button.x - gap;
            }
            if let Some(count) = self.d.channels.get(&id).map(|c| self.d.attention(c)).filter(|n| *n > 0) {
                self.badge(cv, end, y + h / 2, count);
                end -= self.px(34.0);
            }
            self.txt(cv, &text, x, y + h / 2, end - x, Face::Ui, fg);
        }
        if more {
            self.button(cv, Rect::new(area.right() - h - gap, y, h, h), "...", Act::Tab(Action::List), false);
        }
        h + 2 * gap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_round_trip_and_follow_existing_places() {
        let mut tabs = Tabs { owner: 11, ids: vec![1, 2, 3], drag: None };
        tabs.move_to(3, 1);
        assert_eq!(tabs.ids, [3, 1, 2]);
        assert!(tabs.visit(1, 2));
        assert!(!tabs.visit(2, 5));
        assert_eq!(tabs.ids, [3, 1, 5]);
        let mut t = toml::Table::new();
        tabs.save(&mut t);
        let saved = Tabs::load(&t).unwrap();
        assert_eq!(saved.ids, tabs.ids);
        assert_eq!(saved.owner, 11);
    }
}
