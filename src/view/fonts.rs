//! Family names live only as long as the picker. Check glyphs on first sight.
use super::display::Font;
use super::*;

pub struct FontList {
    kind: Font,
    names: Vec<(String, Option<bool>)>,
    rows: Vec<usize>,
    pub q: String,
    pub scroll: f32,
    sel: usize,
    reveal: bool,
}

impl FontList {
    pub fn filter(&mut self) {
        let q = self.q.trim().to_lowercase();
        self.rows.clear();
        for (i, (name, _)) in self.names.iter().enumerate() {
            if q.is_empty() || name.to_lowercase().contains(&q) {
                self.rows.push(i);
            }
        }
        self.sel = 0;
        self.scroll = 0.;
        self.reveal = true;
    }

    pub fn step(&mut self, down: bool) {
        self.sel =
            if down { (self.sel + 1).min(self.rows.len().saturating_sub(1)) } else { self.sel.saturating_sub(1) };
        self.reveal = true;
    }

    pub fn selected(&self) -> Option<Act> {
        Some(Act::Font(self.kind, self.names[*self.rows.get(self.sel)?].0.clone()))
    }
}

impl App {
    pub fn choose_font(&mut self, kind: Font) {
        let mut families: Vec<_> =
            self.fonts.families(kind == Font::Code).filter(|s| !s.is_empty() && *s != text::EMOJI_FONT).collect();
        families.sort_by_cached_key(|s| s.to_lowercase());
        families.dedup();
        let names = std::iter::once((String::new(), Some(false)))
            .chain(families.into_iter().map(|name| (name.to_owned(), None)))
            .collect();
        let mut list = FontList { kind, names, rows: Vec::new(), q: String::new(), scroll: 0., sel: 0, reveal: true };
        list.filter();
        let current = &self.cfg.display.fonts[kind as usize];
        list.sel = list.names.iter().position(|(name, _)| name == current).unwrap_or(0);
        self.over(Popup::Fonts(list));
    }

    pub(super) fn font_list(&mut self, cv: &mut Canvas, list: &mut FontList) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (p, fh, rh) = (
            self.px(12.),
            self.px(if self.touch.on { 44. } else { 36. }),
            self.px(if self.touch.on { 48. } else { 34. }),
        );
        let (r, _) = self.result_panel(list.names.len().min(12), 0, fh + 3 * p, rh);
        self.panel(cv, r);
        let field = Rect::new(r.x + p, r.y + p, r.w - 2 * p, fh);
        self.field(cv, field, &list.q, if list.kind == Font::Code { "Find a monospace font" } else { "Find a font" });
        let view = Rect::new(field.x, field.bottom() + p, field.w, r.h - fh - 3 * p);
        let total = list.rows.len() as i32 * rh;
        if total == 0 {
            self.centre(cv, "No matches", Rect { h: rh, ..view }, Face::Ui, c.muted);
            return;
        }
        if std::mem::take(&mut list.reveal) {
            let at = list.sel as i32 * rh;
            list.scroll = list.scroll.clamp((at + rh - view.h) as f32, at as f32);
        }
        list.scroll = list.scroll.clamp(0., (total - view.h).max(0) as f32);
        let scroll = list.scroll as i32;
        let first = (scroll / rh) as usize;
        let end = (((scroll + view.h + rh - 1) / rh) as usize).min(list.rows.len());
        list.sel = list.sel.clamp(first, end - 1);
        let old = cv.push_clip(view);
        for i in first..end {
            let row = Rect::new(view.x, view.y + i as i32 * rh - scroll, view.w, rh);
            let hit = row.intersect(&view);
            let (name, readable) = &mut list.names[list.rows[i]];
            self.on(hit, Act::Font(list.kind, name.clone()));
            let hot = self.hot(&hit);
            if !cv.visible(&row) {
                continue;
            }
            let on = i == list.sel;
            if on || hot {
                cv.rrect(row, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
            }
            let cy = row.y + rh / 2;
            let col = if on { c.selected_text } else { c.text };
            if *name == self.cfg.display.fonts[list.kind as usize] {
                cv.rrect(Rect::new(row.x + p / 2, cy - p / 2, self.px(3.), p), 1, col);
            }
            let x = row.x + p + p / 2;
            let w = row.right() - p - x;
            if *readable.get_or_insert_with(|| self.fonts.can_label(name)) {
                let size = t.fonts.size * self.scale;
                let low = self.fonts.cap(name, size, false) / 2;
                let clip = cv.push_clip(row);
                self.fonts.text(cv, name, x, cy, low, w, name, size, false, col, false);
                cv.clip = clip;
            } else {
                let label = if name.is_empty() { "From the theme" } else { name.as_str() };
                self.txt(cv, label, x, cy, w, Face::Ui, col);
            }
        }
        cv.clip = old;
        if total > view.h {
            let thumb = (view.h * view.h / total).max(p);
            let y = view.y + scroll * (view.h - thumb) / (total - view.h);
            cv.fill(Rect::new(view.right() + p / 3, y, self.px(2.), thumb), c.muted);
        }
    }
}
