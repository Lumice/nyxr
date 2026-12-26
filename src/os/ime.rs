//! Unconfirmed text belongs to the input method, never to the draft.
use crate::app::App;
use crate::canvas::{Canvas, Rect};
use crate::view::Face;
use winit::event::Ime;

#[derive(Default)]
pub struct Composition {
    pub caret: Option<Rect>,
    text: String,
    selection: Option<(usize, usize)>,
    #[cfg(any(windows, target_os = "macos"))]
    sent: Option<Rect>,
}

#[cfg(any(windows, target_os = "macos"))]
impl Composition {
    pub fn position(&mut self, win: &winit::window::Window) {
        use winit::dpi::{PhysicalPosition, PhysicalSize};
        if self.sent != self.caret {
            if let Some(r) = self.caret {
                win.set_ime_cursor_area(PhysicalPosition::new(r.x, r.y), PhysicalSize::new(r.w as u32, r.h as u32));
            }
            self.sent = self.caret;
        }
    }
}

impl App {
    pub fn compose_input(&mut self, event: Ime) {
        let had_text = !self.ime.text.is_empty();
        // Nothing of a password may show while it is being composed, or stay in memory.
        let private = matches!(self.popup, Some(crate::app::Popup::Verify(_)));
        match event {
            Ime::Preedit(s, _) if private => {
                drop(zeroize::Zeroizing::new(s));
                self.ime = Composition::default();
            }
            Ime::Preedit(s, selection) => {
                self.ime.text = s;
                self.ime.selection = selection;
            }
            Ime::Enabled | Ime::Disabled | Ime::Commit(_) => {
                self.ime = Composition::default();
                if let Ime::Commit(s) = event {
                    self.typed(&zeroize::Zeroizing::new(s));
                }
            }
        }
        if had_text || !self.ime.text.is_empty() {
            self.all();
        }
    }

    pub fn draw_composition(&mut self, cv: &mut Canvas) {
        let Some(at) = self.ime.caret.filter(|_| self.focused && !self.ime.text.is_empty()) else { return };
        let text = std::mem::take(&mut self.ime.text);
        let pad = self.px(4.);
        let width = (self.tw(&text, Face::Ui) + 2 * pad).min(self.size.0);
        let height = at.h.max(self.px(22.));
        let x = (at.x - pad).clamp(0, self.size.0 - width);
        let y = (at.y + (at.h - height) / 2).clamp(0, (self.size.1 - height).max(0));
        let c = self.theme.colors.clone();
        cv.fill(Rect::new(x, y, width, height), c.input);
        self.txt(cv, &text, x + pad, y + height / 2, width - 2 * pad, Face::Ui, c.bright);
        let line = self.px(1.);
        cv.fill(Rect::new(x, y + height - line, width, line), c.accent);
        if let Some((a, b)) = self.ime.selection {
            // winit gives UTF-8 byte offsets. Some system IMEs count UTF-16 units.
            if let (Some(left), Some(right)) = (text.get(..a.min(b)), text.get(..a.max(b))) {
                let start = x + pad + self.tw(left, Face::Ui);
                let end = x + pad + self.tw(right, Face::Ui);
                if start == end {
                    cv.fill(Rect::new(start, y, line, height), c.accent);
                } else {
                    cv.fill(Rect::new(start, y + height - 3 * line, end - start, 3 * line), c.accent);
                }
            }
        }
        self.ime.text = text;
    }
}
