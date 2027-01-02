//! Theme files are read once when Look opens, never on a pointer move.

use super::*;
use crate::admin::{ask, heading, req, Line, Listing, Mark};
use crate::me::Page;
use crate::view::Layout;
use serde_json::Value;

pub struct Gallery {
    safe_font: String,
    built: Vec<Rc<Theme>>,
    own: Vec<(String, Option<Rc<Theme>>)>,
}

pub enum Sample {
    Own(Rc<Theme>),
    Row(usize, usize),
}

pub struct FirstLook {
    picked_theme: bool,
    themes: Vec<(&'static str, Option<Rc<Theme>>)>,
}

impl Default for FirstLook {
    fn default() -> Self {
        const FIRST: [&str; 4] = ["wired", "page", "familiar-dark", "familiar-light"];
        let themes = FIRST
            .into_iter()
            .chain(theme::builtin_names().filter(|n| !FIRST.contains(n)))
            .map(|name| (name, None))
            .collect();
        Self { picked_theme: false, themes }
    }
}

impl FirstLook {
    pub(crate) fn clear_previews(&mut self) {
        for (_, theme) in &mut self.themes {
            *theme = None;
        }
    }

    pub(crate) fn theme_count(&self) -> usize {
        self.themes.len()
    }

    fn suggestion(&self, layout: Layout, dark: Option<bool>) -> Option<&'static str> {
        (!self.picked_theme).then_some(match (layout, dark) {
            (Layout::Nyxr, _) => "wired",
            (Layout::Fluxer, Some(false)) => "familiar-light",
            (Layout::Fluxer, _) => "familiar-dark",
        })
    }
}

impl App {
    fn load_gallery(&mut self) {
        if self.gallery.is_some() {
            return;
        }
        let load = |name: &str| theme::load(name).ok().map(|t| Rc::new(self.dress(t)));
        let built = theme::builtin().iter().filter_map(|n| load(n)).collect();
        let own = theme::own().into_iter().map(|n| (n.clone(), load(&n))).collect();
        let safe_font = self.fonts.pick("Segoe UI, Helvetica Neue, Noto Sans, DejaVu Sans, Liberation Sans");
        self.gallery = Some(Box::new(Gallery { built, own, safe_font }));
    }

    /// What stands before the themes.
    pub fn look_lines(&self) -> Vec<Line> {
        let mut rows = vec![Line {
            text: "Layout".into(),
            acts: vec![("nyxr", Act::Layout(Layout::Nyxr)), ("Fluxer", Act::Layout(Layout::Fluxer))],
            chosen: Some(self.cfg.layout as usize),
            ..Default::default()
        }];
        if self.fluxer() {
            rows.push(Line {
                text: "Themes made for this layout".into(),
                acts: vec![
                    ("Dark", Act::Theme("familiar-dark".into())),
                    ("Light", Act::Theme("familiar-light".into())),
                ],
                ..Default::default()
            });
        }
        let follow = self.cfg.follow_system;
        rows.push(Line {
            text: "Switch theme with the system".into(),
            hint: "One theme for light, another for dark.".into(),
            on: Some(follow),
            main: Some(Act::Make(Do::Follow)),
            ..Default::default()
        });
        if follow {
            for (text, dark) in [("While it is light", false), ("While it is dark", true)] {
                rows.push(Line {
                    text: text.into(),
                    now: self.cfg.themes[dark as usize].clone(),
                    acts: vec![("Choose", Act::Make(Do::ChoosePair(dark)))],
                    ..Default::default()
                });
            }
        }
        rows
    }

    pub fn look_list(&mut self, width: i32, list: Listing) -> Listing {
        self.load_gallery();
        let gallery = self.gallery.as_ref().unwrap();
        let name = &self.theme.name;
        let mut top = vec![
            ("New theme", Act::Make(Do::New)),
            ("Paste theme", Act::Make(Do::Paste)),
            ("Copy theme", Act::Make(Do::Copy(name.clone()))),
        ];
        if self.can_undo_theme() {
            top.push(("Undo", Act::Make(Do::Undo)));
        }
        let mut rows = list.2;
        if !gallery.own.is_empty() {
            rows.push(heading("Your themes"));
        }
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
                mark: Mark::One,
                main: Some(Act::Theme(n.clone())),
                sub: if t.is_none() { "Has a mistake".into() } else { String::new() },
                sample: t.clone().map(Sample::Own),
                text: n.clone(),
                acts,
                ..Default::default()
            });
        }
        rows.push(heading("Themes"));
        let columns = (width / self.px(158.0)).clamp(1, 4) as usize;
        for start in (0..gallery.built.len()).step_by(columns) {
            rows.push(Line { sample: Some(Sample::Row(start, columns)), ..Default::default() });
        }
        if !self.touch.on {
            rows.push(Line {
                text: "Folder with your themes".into(),
                now: theme::dir().display().to_string(),
                ..Default::default()
            });
        }
        (name.clone(), top, rows)
    }

    /// A broken local theme must not hide the way back.
    pub(crate) fn undo_button(&mut self, cv: &mut Canvas, r: Rect) {
        let Some(g) = &self.gallery else { return };
        let bg = if self.hot(&r) { 0xffdd_e4ed } else { 0xffff_ffff };
        cv.boxed(r, self.px(4.), self.px(1.), 0xff00_0000, bg);
        let size = 14. * self.scale;
        let w = self.fonts.width("Undo", &g.safe_font, size, true);
        let low = self.fonts.cap(&g.safe_font, size, true) / 2;
        self.fonts.text(
            cv,
            "Undo",
            r.x + (r.w - w).max(0) / 2,
            r.y + r.h / 2,
            low,
            r.w,
            &g.safe_font,
            size,
            true,
            0xff00_0000,
            false,
        );
        self.on(r, Act::Make(Do::Undo));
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
            self.mini_chat(cv, r.inset(line), &t, on, Some(&t.name));
            self.hits.push(Hit {
                r: hit,
                act: Act::Theme(t.name.clone()),
                alt: Some(Act::Make(Do::Copy(t.name.clone()))),
            });
        }
    }

    pub(crate) fn suggest_first_theme(&mut self) {
        let name = self.first_look.as_ref().and_then(|look| look.suggestion(self.cfg.layout, self.system_dark));
        if let Some(name) = name.filter(|n| *n != self.cfg.theme) {
            self.use_new_theme(name);
        }
    }

    pub(crate) fn pick_first_theme(&mut self, name: &str) {
        if let Some(look) = &mut self.first_look {
            look.picked_theme = true;
            if name != self.cfg.theme {
                self.use_new_theme(name);
            }
        }
    }

    pub(crate) fn end_first_look(&mut self) {
        if self.first_look.take().is_some() {
            self.fonts.trim();
        }
    }

    pub(crate) fn first_layout_card(&mut self, cv: &mut Canvas, r: Rect, layout: Layout) {
        let label = match layout {
            Layout::Nyxr => "nyxr",
            Layout::Fluxer => "Fluxer",
        };
        self.first_card(cv, r, &self.theme.clone(), label, layout, Act::FirstLook(layout));
    }

    pub(crate) fn first_theme_card(&mut self, cv: &mut Canvas, r: Rect, i: usize) {
        let (name, preview) = &self.first_look.as_ref().unwrap().themes[i];
        let (name, preview) = (*name, preview.clone());
        let act = Act::FirstTheme(name);
        if r.intersect(&self.login.view).empty() {
            self.login_hit(r, act);
            return;
        }
        let preview = preview.or_else(|| {
            let t = Rc::new(self.dress(theme::load(name).ok()?));
            self.first_look.as_mut().unwrap().themes[i].1 = Some(t.clone());
            Some(t)
        });
        if let Some(t) = preview {
            self.first_card(cv, r, &t, name, self.cfg.layout, act);
        }
    }

    fn first_card(&mut self, cv: &mut Canvas, r: Rect, t: &Theme, label: &str, layout: Layout, act: Act) {
        let on = if matches!(act, Act::FirstLook(_)) { self.cfg.layout == layout } else { self.theme.name == label };
        let hit = self.login_hit(r, act);
        if hit.empty() {
            return;
        }
        let hot = self.hot(&hit);
        if !cv.visible(&hit) {
            return;
        }
        let tints = self.theme.clone();
        let colors = &tints.colors;
        let edge = if on {
            colors.accent
        } else if hot {
            colors.bright
        } else {
            colors.border
        };
        let rad = self.px(self.theme.shape.radius as f32);
        let one = self.px(1.).max(1);
        let inset = self.px(3.).max(one);
        let label_h = self.px(24.);
        let background = if hot { colors.hover } else { colors.raised };
        cv.boxed(r, rad, if on { 2 * one } else { one }, edge, background);
        let inner = r.inset(inset);
        let sample = Rect { h: inner.h - label_h, ..inner };
        let clip = cv.push_clip(sample);
        self.mini_layout(cv, sample, t, layout);
        cv.clip = clip;

        let size = self.px(12.);
        let marker = Rect::new(inner.x + inset, sample.bottom() + (label_h - size) / 2, size, size);
        cv.outline(marker, size / 2, one, if on { colors.accent } else { colors.faint });
        if on {
            cv.rrect(marker.inset(3 * one), size / 2 - 3 * one, colors.accent);
        }
        let x = marker.right() + inset;
        let label_r = Rect::new(x, sample.bottom(), inner.right() - x - inset, label_h);
        self.login_text(cv, label, label_r, Face::Small, colors.bright, false);
    }

    /// Where a layout puts things: the servers, the channels, the own name and the chat.
    fn mini_layout(&self, cv: &mut Canvas, r: Rect, t: &Theme, layout: Layout) {
        let (c, m) = (&t.colors, layout.metrics());
        let flux = layout == Layout::Fluxer;
        let wide = |v: f32| (v * r.w as f32 / 900.) as i32;
        let (one, gap) = (self.px(1.), self.px(4.));
        let rad = self.px(t.shape.radius as f32).min(gap);
        cv.fill(r, c.sidebar);
        let list = Rect { x: r.x + wide(m.rail), w: wide(m.lists[0] as f32), ..r };
        let chat = Rect::new(list.right(), r.y, r.right() - list.right(), r.h);
        cv.fill(chat, c.bg);
        cv.fill(Rect { w: one, ..chat }, c.border);
        // Fluxer has the own name on a card below both lists, nyxr below the channels only.
        let user_h = self.px(if flux { 11. } else { 9. });
        let bottom = r.bottom() - user_h - if flux { 3 * one } else { 0 };
        let user = if flux {
            Rect::new(r.x + 2 * one, bottom, list.right() - r.x - 4 * one, user_h)
        } else {
            Rect::new(list.x, bottom, list.w, user_h)
        };
        let d = (wide(m.server)).max(2 * one);
        let mut y = r.y + gap;
        let end = if flux { bottom } else { r.bottom() };
        for i in 0..8 {
            if y + d > end {
                break;
            }
            let col = if i == 0 { c.accent } else { c.avatars[i % c.avatars.len()] };
            cv.rrect(Rect::new(r.x + (list.x - r.x - d) / 2, y, d, d), d * t.shape.avatar_radius / 100, col);
            y += d + self.px(3.);
        }
        let step = self.px(m.channel / 4.);
        let mut y = r.y + gap;
        for i in 0..8 {
            if y + step > bottom {
                break;
            }
            let row = Rect::new(list.x + gap / 2, y, list.w - gap, step);
            if i == 1 {
                cv.rrect(row, rad / 2, c.selected);
            }
            let col = if i == 1 { c.selected_text } else { c.muted };
            let w = (row.w - gap) * [5, 7, 4, 6][i % 4] / 8;
            cv.fill(Rect::new(row.x + gap / 2, y + step / 2 - one, w, 2 * one), col);
            y += step;
        }
        if flux {
            cv.boxed(user, rad, one, c.border, c.raised);
        } else {
            cv.fill(Rect { h: one, ..user }, c.border);
        }
        let d = user_h - 4 * one;
        cv.rrect(Rect::new(user.x + gap / 2, user.y + 2 * one, d, d), d * t.shape.avatar_radius / 100, c.avatars[0]);
        cv.fill(Rect::new(user.x + gap + d, user.y + user_h / 2 - one, user.w / 3, 2 * one), c.bright);
        let box_h = self.px(m.composer / 5.);
        let write = Rect::new(chat.x + gap, r.bottom() - box_h - gap / 2, chat.w - 2 * gap, box_h);
        cv.rrect(write, rad, c.input);
        let d = self.px(m.picture / 3.);
        let mut y = r.y + gap;
        for i in 0..4 {
            if y + d > write.y {
                break;
            }
            cv.rrect(Rect::new(chat.x + gap, y, d, d), d * t.shape.avatar_radius / 100, c.avatars[i % c.avatars.len()]);
            let (x, w) = (chat.x + 2 * gap + d, chat.w - 3 * gap - d);
            cv.fill(Rect::new(x, y + one, w / 4, 2 * one), c.bright);
            cv.fill(Rect::new(x, y + d / 2 + one, w * [3, 2][i % 2] / 4, 2 * one), c.text);
            y += d + gap;
        }
    }

    fn mini_chat(&mut self, cv: &mut Canvas, r: Rect, t: &Theme, on: bool, label: Option<&str>) {
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32).min(r.h / 4);
        let one = self.px(1.0);
        let gap = self.px(5.0);
        let side = self.px(34.);
        let d = self.px(14.);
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
        if let Some(label) = label {
            let size = t.fonts.name_size.min(15.0) * self.scale;
            let bold = t.shape.bold_names;
            let low = self.fonts.cap(&t.fonts.names, size, bold) / 2;
            self.fonts.text(cv, label, x, mid - d / 2, low, right - x, &t.fonts.names, size, bold, c.bright, false);
        } else {
            cv.fill(Rect::new(x, mid - d / 2 - one, (right - x) / 3, 2 * one), c.bright);
        }
        let y = mid + gap;
        cv.fill(Rect::new(x, y, (right - x) * 2 / 3, 3 * one), c.text);
        cv.fill(Rect::new(x, y + gap + one, (right - x) / 3, 3 * one), c.muted);
        let b = Rect::new(right - d, y - one, d, 2 * gap);
        cv.rrect(b, rad / 2, c.accent);
        if on {
            cv.fill(b.inset(3 * one), c.on_accent);
        }
    }

    pub fn remember_theme(&mut self) {
        self.before_theme.get_or_insert_with(|| {
            Box::new(Before {
                name: self.cfg.theme.clone(),
                pair: self.cfg.themes.clone(),
                follow: self.cfg.follow_system,
            })
        });
    }

    pub fn can_undo_theme(&self) -> bool {
        self.before_theme.as_ref().is_some_and(|b| {
            b.follow != self.cfg.follow_system
                || b.pair != self.cfg.themes
                || (!b.follow || self.system_dark.is_none()) && b.name != self.cfg.theme
        })
    }

    pub fn undo_theme(&mut self) {
        let Some(before) = &self.before_theme else { return };
        self.cfg.themes.clone_from(&before.pair);
        self.cfg.follow_system = before.follow;
        let name = self
            .system_dark
            .filter(|_| before.follow)
            .map_or_else(|| before.name.clone(), |dark| before.pair[dark as usize].clone());
        self.set_theme(&name);
    }

    pub fn leave_gallery(&mut self) {
        let mut panels = self.popup.iter().chain(self.under.as_deref());
        if !panels.clone().any(|p| matches!(p, Popup::Settings { page: Page::Look, .. }))
            && self.gallery.take().is_some()
        {
            self.fonts.trim();
        }
        if !panels.any(|p| matches!(p, Popup::Settings { .. } | Popup::Maker(_))) {
            self.before_theme = None;
        }
    }

    pub(super) fn follow_system(&mut self) {
        self.cfg.follow_system = !self.cfg.follow_system;
        self.system_dark = None;
        self.cfg.save();
    }

    pub fn system_scheme(&mut self, dark: Option<bool>) {
        self.system_dark = dark;
        if self.cfg.follow_system {
            self.apply_scheme();
        } else {
            self.suggest_first_theme();
        }
    }

    pub(super) fn apply_scheme(&mut self) {
        if self.trying || !self.cfg.follow_system {
            return;
        }
        if let Some(dark) = self.system_dark {
            let name = &self.cfg.themes[dark as usize];
            if name != &self.cfg.theme {
                self.set_theme(&name.clone());
            }
        }
    }

    pub(super) fn choose_pair(&mut self, dark: bool) {
        self.load_gallery();
        let Some(g) = &self.gallery else { return };
        let items = g
            .built
            .iter()
            .chain(g.own.iter().filter_map(|(_, t)| t.as_ref()))
            .map(|t| (t.name.clone(), Act::Make(Do::Pair(dark, t.name.clone()))))
            .collect();
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub(super) fn assign_theme(&mut self, dark: bool, name: String) {
        if self.system_dark == Some(!dark) {
            self.cfg.themes[dark as usize] = name;
            self.cfg.save();
        } else {
            self.use_theme(&name, Some(dark));
        }
    }

    pub fn use_new_theme(&mut self, name: &str) {
        let slot = self.cfg.follow_system.then(|| self.system_dark.unwrap_or_else(|| self.theme.dark()));
        self.use_theme(name, slot);
    }

    fn use_theme(&mut self, name: &str, slot: Option<bool>) {
        match theme::load(name) {
            Ok(t) => {
                if let Some(dark) = slot {
                    self.cfg.themes[dark as usize] = name.into();
                }
                self.install_theme(t);
            }
            Err(e) => self.say(format!("Theme {name}: {e}")),
        }
    }

    pub(super) fn relink_theme(&mut self, old: &str, new: Option<&str>) {
        let update = |pair: &mut [String; 2]| {
            for (name, fallback) in pair.iter_mut().zip(["page", "wired"]) {
                if name == old {
                    *name = new.unwrap_or(fallback).into();
                }
            }
        };
        update(&mut self.cfg.themes);
        if let Some(b) = &mut self.before_theme {
            update(&mut b.pair);
            if b.name == old {
                b.name = new.unwrap_or("wired").into();
            }
        }
        self.cfg.save();
    }
}

pub struct Before {
    name: String,
    pair: [String; 2],
    follow: bool,
}
