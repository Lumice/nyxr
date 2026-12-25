//! Private notes about people, which only this account sees. Fluxer keeps them,
//! so every client of the account shows the same.

use crate::admin::req;
use crate::app::*;
use crate::canvas::{Canvas, Rect};
use crate::model::*;
use crate::view::Face;
use cosmic_text::{Action, Attrs, Buffer, Edit, Editor, Family, Metrics, Motion, Shaping, Wrap};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Note {
    #[serde(deserialize_with = "oid")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    note: String,
}

impl App {
    /// A note was written or removed, here or on another device.
    pub fn note_came(&mut self, n: Note) {
        if n.note.is_empty() {
            self.d.notes.remove(&n.id);
        } else {
            self.d.notes.insert(n.id, n.note);
        }
        self.all();
    }

    pub fn edit_note(&mut self, user: Id) {
        if self.cfg.streamer {
            return;
        }
        let text = self.d.notes.get(&user).map_or("", String::as_str);
        let mut b = Buffer::new(&mut self.fonts.fs, Metrics::new(14.0, 20.0));
        b.set_wrap(Wrap::WordOrGlyph);
        let attrs = Attrs::new().family(Family::Name(&self.theme.fonts.ui));
        b.set_text(text, &attrs, Shaping::Advanced, None);
        let mut ed = Editor::new(b);
        ed.action(&mut self.fonts.fs, Action::Motion(Motion::BufferEnd));
        self.over(Popup::Note(Box::new(Form { user, ed, at: (0, 0) })));
    }

    pub fn note_key(&mut self, e: &KeyIn) {
        if e.k == K::Enter && !e.shift {
            return self.save_note();
        }
        let Some(Popup::Note(f)) = &mut self.popup else { return };
        match edit_key(&mut f.ed, &mut self.fonts, e, true) {
            Edited::Copied(t) | Edited::Changed(Some(t)) => self.copy(&t),
            _ => {}
        }
        self.all();
    }

    pub fn save_note(&mut self) {
        let Some(Popup::Note(f)) = &self.popup else { return };
        let text = f.ed.with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"));
        let body = json!({"note": (!text.trim().is_empty()).then_some(text)});
        self.request(req("PUT", format!("/users/@me/notes/{}", f.user), body, ""));
    }

    pub fn note_click(&mut self) {
        let n = self.presses();
        if let Some(Popup::Note(f)) = &mut self.popup {
            let at = (self.mouse.0 - f.at.0, self.mouse.1 - f.at.1);
            press_text(&mut f.ed, &mut self.fonts.fs, at, n);
        }
    }

    pub fn note_view(&mut self, cv: &mut Canvas, f: &mut Form) {
        let t = self.theme.clone();
        let c = &t.colors;
        let p = self.px(16.0);
        let (sw, sh) = self.size;
        let w = self.px(460.0).min(sw - 2 * p);
        let h = self.px(268.0).min(sh - 2 * p);
        let r = Rect::new((sw - w) / 2, (sh - h) / 2, w, h);
        self.panel(cv, r);
        let title = format!("Note about {}", self.d.user_name(f.user, 0));
        self.txt(cv, &title, r.x + p, r.y + p * 3 / 2, w - 2 * p, Face::Name, c.bright);
        let field = Rect::new(r.x + p, r.y + 3 * p, w - 2 * p, h - 7 * p);
        cv.boxed(field, self.px(t.shape.radius as f32), self.px(1.0), c.accent, c.input);
        let text = field.inset(self.px(9.0));
        let size = t.fonts.size * self.scale;
        f.ed.with_buffer_mut(|b| {
            b.set_metrics(Metrics::new(size, size * 1.4));
            b.set_size(Some(text.w as f32), Some(text.h as f32));
        });
        f.ed.shape_as_needed(&mut self.fonts.fs, false);
        f.at = (text.x, text.y);
        let old = cv.push_clip(text);
        self.draw_editor(cv, &f.ed, f.at, self.focused);
        cv.clip = old;
        self.on(field, Act::NoteClick);
        let y = field.bottom() + p;
        let bw = self.px(80.0);
        self.button(cv, Rect::new(field.right() - bw, y, bw, 2 * p), "Save", Act::SaveNote, true);
        self.button(cv, Rect::new(field.right() - 2 * bw - p, y, bw, 2 * p), "Cancel", Act::Close, false);
        self.txt(cv, "Shift+Enter for a new line", field.x, y + p, field.w - 2 * bw - 2 * p, Face::Small, c.muted);
    }
}

pub struct Form {
    user: Id,
    ed: Editor<'static>,
    at: (i32, i32),
}

impl Form {
    pub fn paste(&mut self, text: &str) {
        self.ed.insert_string(text, None);
    }
}
