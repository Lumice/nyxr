//! Theme files are read once when Look opens, never on a pointer move.

use super::*;
use crate::admin::{ask, req, Line, Listing};
use crate::me::Page;
use serde_json::Value;

pub struct Gallery {
    built: Vec<Rc<Theme>>,
    own: Vec<(String, Option<Rc<Theme>>)>,
}

pub enum Sample {
    Own(Rc<Theme>),
    Row(usize, usize),
}

impl App {
    pub fn look_list(&mut self, width: i32, list: Listing) -> Listing {
        if self.gallery.is_none() {
            let load = |name: &str| theme::load(name).ok().map(|t| Rc::new(self.dress(t)));
            let built = theme::builtin().iter().filter_map(|n| load(n)).collect();
            let own = theme::own().into_iter().map(|n| (n.clone(), load(&n))).collect();
            self.gallery = Some(Box::new(Gallery { built, own }));
        }
        let gallery = self.gallery.as_ref().unwrap();
        let name = &self.theme.name;
        let copy = ("Copy", Act::Make(Do::Copy(name.clone())));
        let follow = self.cfg.follow_system;
        let (note, mut top) = if self.trial.is_some() && follow {
            let (light, dark) =
                if width >= self.px(500.0) { ("Use for light", "Use for dark") } else { ("Light", "Dark") };
            (
                format!("Trying {name}"),
                vec![
                    ("Undo", Act::Make(Do::Undo)),
                    (light, Act::Make(Do::UseFor(false))),
                    (dark, Act::Make(Do::UseFor(true))),
                ],
            )
        } else if self.trial.is_some() {
            (format!("Trying {name}"), vec![("Undo", Act::Make(Do::Undo)), ("Keep", Act::Make(Do::Keep))])
        } else {
            (format!("Theme   {name}"), vec![("Make", Act::Make(Do::New)), ("Paste", Act::Make(Do::Paste))])
        };
        if width >= self.px(if follow { 610.0 } else { 370.0 }) {
            top.insert(0, copy);
        }
        let [light, dark] = &self.cfg.themes;
        let mut rows = vec![Line {
            text: "Follow system".into(),
            sub: if follow { format!("Light   {light}      Dark   {dark}") } else { String::new() },
            on: Some(follow),
            main: Some(Act::Make(Do::Follow)),
            ..Default::default()
        }];
        for (n, t) in &gallery.own {
            let mut acts = Vec::new();
            if t.is_some() {
                acts.push(("Edit", Act::Make(Do::Edit(n.clone()))));
                acts.push(("Copy", Act::Make(Do::Copy(n.clone()))));
            }
            let r = req("", n.clone(), Value::Null, "");
            acts.push(("Rename", ask(format!("Rename {n}"), n, "Name", "theme", r)));
            acts.push(("Delete", Act::Make(Do::Delete(n.clone(), false))));
            rows.push(Line {
                on: Some(n == name),
                main: Some(Act::Theme(n.clone())),
                sub: if t.is_none() { "has a mistake".into() } else { String::new() },
                sample: t.clone().map(Sample::Own),
                text: n.clone(),
                acts,
                ..Default::default()
            });
        }
        let columns = (width / self.px(158.0)).clamp(1, 4) as usize;
        for start in (0..gallery.built.len()).step_by(columns) {
            rows.push(Line { sample: Some(Sample::Row(start, columns)), ..Default::default() });
        }
        rows.push(Line {
            text: "Theme files".into(),
            sub: theme::dir().display().to_string(),
            col: Some(self.theme.colors.muted),
            ..Default::default()
        });
        rows.extend(list.2);
        (note, top, rows)
    }

    pub fn theme_row(&mut self, cv: &mut Canvas, row: Rect, view: Rect, start: usize, columns: usize) {
        let w = row.w / columns as i32;
        let gap = self.px(4.0);
        for i in 0..columns {
            let Some(t) = self.gallery.as_ref().and_then(|g| g.built.get(start + i)).cloned() else { break };
            let r = Rect::new(row.x + i as i32 * w, row.y, w, row.h).inset(gap);
            let hit = r.intersect(&view);
            if hit.empty() {
                continue;
            }
            let on = self.theme.name == t.name;
            let hot = self.hot(&hit);
            let c = &self.theme.colors;
            let edge = if on {
                c.accent
            } else if hot {
                c.bright
            } else {
                c.border
            };
            let line = self.px(if on {
                3.0
            } else if hot {
                2.0
            } else {
                1.0
            });
            let rad = self.px(t.shape.radius as f32);
            cv.rrect(r, rad, edge);
            self.mini_chat(cv, r.inset(line), &t, on);
            self.hits.push(Hit {
                r: hit,
                act: Act::Theme(t.name.clone()),
                alt: Some(Act::Make(Do::Copy(t.name.clone()))),
            });
        }
    }

    fn mini_chat(&mut self, cv: &mut Canvas, r: Rect, t: &Theme, on: bool) {
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32).min(r.h / 4);
        let one = self.px(1.0);
        let gap = self.px(5.0);
        let side = self.px(34.0);
        let d = self.px(14.0);
        cv.rrect(r, rad, c.sidebar);
        let x = r.x + side;
        cv.rrect(Rect::new(x, r.y, r.w - side, r.h), rad, c.bg);
        cv.fill(Rect::new(x, r.y, rad, r.h), c.bg);
        cv.fill(Rect::new(x, r.y, one, r.h), c.border);
        let mid = r.y + r.h / 2;
        for (i, col) in [c.bright, c.selected_text, c.muted].into_iter().enumerate() {
            let y = mid + (i as i32 - 1) * d;
            if i == 1 {
                cv.rrect(Rect::new(r.x + gap / 2, y - d / 2, side - gap, d), rad / 2, c.selected);
            }
            cv.fill(Rect::new(r.x + gap, y - one, side - 2 * gap - i as i32 * one * 3, 2 * one), col);
        }
        let a = Rect::new(x + gap, mid - d - one, d, d);
        cv.rrect(a, d * t.shape.avatar_radius / 100, c.avatars[0]);
        let x = a.right() + gap;
        let right = r.right() - gap;
        let size = t.fonts.name_size.min(15.0) * self.scale;
        let bold = t.shape.bold_names;
        let low = self.fonts.cap(&t.fonts.names, size, bold) / 2;
        self.fonts.text(cv, &t.name, x, mid - d / 2, low, right - x, &t.fonts.names, size, bold, c.bright, false);
        let y = mid + gap;
        cv.fill(Rect::new(x, y, (right - x) * 2 / 3, 3 * one), c.text);
        cv.fill(Rect::new(x, y + gap + one, (right - x) / 3, 3 * one), c.muted);
        let b = Rect::new(right - d, y - one, d, 2 * gap);
        cv.rrect(b, rad / 2, c.accent);
        if on {
            cv.fill(b.inset(3 * one), c.on_accent);
        }
    }

    pub fn preview_theme(&mut self, name: &str) {
        if !self.cfg.follow_system && name == self.cfg.theme {
            return self.undo_theme();
        }
        match theme::load(name) {
            Ok(t) => {
                self.trial.get_or_insert_with(|| self.theme.clone());
                self.theme = Rc::new(self.dress(t));
                self.restyle();
            }
            Err(e) => self.say(format!("Theme {name}: {e}")),
        }
    }

    pub fn undo_theme(&mut self) {
        if let Some(t) = self.trial.take() {
            self.theme = t;
            self.restyle();
            self.apply_scheme();
        }
    }

    pub fn leave_gallery(&mut self) {
        let look = |p: &Popup| matches!(p, Popup::Settings { page: Page::Look, .. });
        if !self.popup.as_ref().is_some_and(look) && !self.under.as_deref().is_some_and(look) {
            if self.gallery.take().is_some() && self.trial.is_none() {
                self.fonts.trim();
            }
            self.undo_theme();
        }
    }
}

impl App {
    pub(super) fn follow_system(&mut self) {
        self.cfg.follow_system = !self.cfg.follow_system;
        self.system_dark = None;
        self.undo_theme();
        self.cfg.save();
    }

    pub fn system_scheme(&mut self, dark: Option<bool>) {
        if self.cfg.follow_system {
            self.system_dark = dark;
            self.apply_scheme();
        }
    }

    pub(super) fn apply_scheme(&mut self) {
        if self.trying || self.trial.is_some() || !self.cfg.follow_system {
            return;
        }
        if let Some(dark) = self.system_dark {
            let name = &self.cfg.themes[dark as usize];
            if name != &self.cfg.theme {
                self.set_theme(&name.clone());
            }
        }
    }

    pub(super) fn use_for(&mut self, dark: bool) {
        let name = self.theme.name.clone();
        self.cfg.themes[dark as usize] = name.clone();
        self.cfg.save();
        if self.system_dark.is_none() {
            self.set_theme(&name);
        } else {
            self.undo_theme();
        }
    }

    pub(super) fn use_new_theme(&mut self, name: &str) {
        if let Some(dark) = self.system_dark.filter(|_| self.cfg.follow_system) {
            self.cfg.themes[dark as usize] = name.into();
        }
        self.set_theme(name);
    }

    pub(super) fn relink_theme(&mut self, old: &str, new: Option<&str>) {
        for (name, fallback) in self.cfg.themes.iter_mut().zip(["page", "wired"]) {
            if name == old {
                *name = new.unwrap_or(fallback).into();
            }
        }
        self.cfg.save();
    }
}
