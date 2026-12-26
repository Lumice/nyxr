//! Undo belongs to one open draft. Nothing is written to disk.
use crate::app::{edit_key, App, Edited, KeyIn, K};
use crate::model::Id;
use cosmic_text::{Cursor, Edit, Selection};
use std::time::{Duration, Instant};

struct Step {
    text: String,
    cursor: Cursor,
    selection: Selection,
    picked: Vec<(String, Id)>,
}

impl Step {
    fn size(&self) -> usize {
        self.text.len() + self.picked.iter().map(|(s, _)| s.len() + 32).sum::<usize>()
    }
}

#[derive(Default)]
pub struct History {
    back: Vec<Step>,
    forward: Vec<Step>,
    run: Option<(K, Cursor, Instant)>,
}

fn push(stack: &mut Vec<Step>, step: Step) {
    stack.push(step);
    let mut bytes = 0;
    let keep = stack
        .iter()
        .rev()
        .take(50)
        .take_while(|s| {
            bytes += s.size();
            bytes <= 256 * 1024
        })
        .count();
    stack.drain(..stack.len() - keep);
}

impl App {
    fn snapshot(&self) -> Step {
        Step {
            text: self.ed_text.clone(),
            cursor: self.ed.cursor(),
            selection: self.ed.selection(),
            picked: self.picked.clone(),
        }
    }

    pub(crate) fn checkpoint(&mut self) {
        self.history.forward.clear();
        self.history.run = None;
        let step = self.snapshot();
        push(&mut self.history.back, step);
    }

    /// Keep adjacent keystrokes together, but give a replacement or a cut its own step.
    fn before_key(&mut self, e: &KeyIn) {
        let selected = self.ed.selection_bounds().is_some_and(|(a, b)| a != b);
        let cursor = self.ed.cursor();
        match e.k {
            K::Char if e.ctrl => {
                if selected && e.text.eq_ignore_ascii_case("x") {
                    self.checkpoint();
                }
                return;
            }
            K::Char if !e.alt && !e.text.is_empty() => {}
            K::Back if selected || cursor.line != 0 || cursor.index != 0 => {}
            K::Del
                if selected
                    || self.ed.with_buffer(|b| {
                        cursor.line + 1 < b.lines.len() || cursor.index < b.lines[cursor.line].text().len()
                    }) => {}
            K::Enter => return self.checkpoint(),
            _ => {
                self.history.run = None;
                return;
            }
        }
        let join = !selected
            && !e.ctrl
            && self
                .history
                .run
                .is_some_and(|(k, at, time)| k == e.k && at == cursor && time.elapsed() < Duration::from_secs(1));
        if !join {
            self.checkpoint();
        }
        if !e.ctrl && !selected {
            self.history.run = Some((e.k, cursor, Instant::now()));
        }
    }

    pub(crate) fn composer_key(&mut self, e: &KeyIn) -> Edited {
        self.before_key(e);
        if e.k == K::Enter && self.continue_line() {
            return Edited::Changed(None);
        }
        let change = edit_key(&mut self.ed, &mut self.fonts, e, true);
        if let Some((_, cursor, _)) = &mut self.history.run {
            *cursor = self.ed.cursor();
        }
        change
    }

    pub(crate) fn undo_text(&mut self, redo: bool) {
        let h = &mut self.history;
        let Some(step) = (if redo { h.forward.pop() } else { h.back.pop() }) else { return };
        let current = self.snapshot();
        let h = &mut self.history;
        push(if redo { &mut h.back } else { &mut h.forward }, current);
        h.run = None;
        self.picked = step.picked;
        self.replace_editor(&step.text);
        self.ed.set_selection(step.selection);
        self.ed.set_cursor(step.cursor);
        self.all();
    }
}
