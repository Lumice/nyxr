//! What a right click on text that is being written offers, in the message box and in
//! fields of one line.

use crate::app::*;
use cosmic_text::Edit as _;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    All,
}

impl Do {
    /// The keys for the same.
    pub fn keys(self) -> &'static str {
        match self {
            Do::Undo => "Ctrl+Z",
            Do::Redo => "Ctrl+Shift+Z",
            Do::Cut => "Ctrl+X",
            Do::Copy => "Ctrl+C",
            Do::Paste => "Ctrl+V",
            Do::All => "Ctrl+A",
        }
    }
}

impl App {
    pub(crate) fn text_menu(&self) -> bool {
        matches!(&self.popup, Some(Popup::Menu { items, .. }) if matches!(items.first(), Some((_, Act::Text(..)))))
    }

    /// Whether the pointer is on a field of one line that can have the menu.
    pub(crate) fn on_line(&self) -> bool {
        let (x, y) = self.mouse;
        // A window that doesn't stay below a menu would be gone with its field.
        self.lined() && self.line.r.contains(x, y) && self.popup.as_ref().is_none_or(Popup::stays)
    }

    /// Opens it. The selection stays; without one the cursor goes where the click was.
    pub(crate) fn open_text_menu(&mut self) {
        self.same_field();
        let line = self.on_line();
        let (undo, redo, chosen, any) = if line {
            if !self.line.picked() {
                let at = self.line_spot();
                self.line.place(at);
            }
            (self.line.can(false), self.line.can(true), self.line.picked(), self.line.filled())
        } else {
            if self.recorder.is_some() || self.d.silenced(self.chan).is_some() {
                return;
            }
            let picked = |a: &App| a.ed.selection_bounds().is_some_and(|(a, b)| a != b);
            if !picked(self) {
                let ((x, y), r) = (self.mouse, self.area_ed);
                press_text(&mut self.ed, &mut self.fonts.fs, (x - r.x, y - r.y), if self.touch.on { 2 } else { 1 });
                self.snap(None);
            }
            if let Some(s) = &mut self.search {
                s.focus = false;
            }
            if let Some(f) = &mut self.forum {
                f.in_title = false;
            }
            (self.history.can(false), self.history.can(true), picked(self), !self.ed_text.is_empty())
        };
        let entry = |s: &str, what, on| (s.to_string(), Act::Text(what, on));
        let items = vec![
            entry("Undo", Do::Undo, undo),
            entry("Redo", Do::Redo, redo),
            crate::admin::gap(),
            entry("Cut", Do::Cut, chosen),
            entry("Copy", Do::Copy, chosen),
            entry("Paste", Do::Paste, true),
            entry("Select all", Do::All, any),
        ];
        let items = items.into_iter().filter(|(_, a)| !self.touch.on || !matches!(a, Act::Text(_, false))).collect();
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
        self.all();
    }

    /// Does what the key for it does, once the menu is gone.
    pub(crate) fn text_do(&mut self, what: Do) {
        self.popup = self.under.take().map(|p| *p);
        if what == Do::Paste {
            return self.paste();
        }
        let (text, shift) = match what {
            Do::Undo => ("z", false),
            Do::Redo => ("z", true),
            Do::Cut => ("x", false),
            Do::Copy => ("c", false),
            Do::Paste => ("v", false),
            Do::All => ("a", false),
        };
        self.plain_key(KeyIn { k: K::Char, text: text.into(), ctrl: true, shift, alt: false });
    }
}
