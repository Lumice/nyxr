//! Markdown in the message editor.

use crate::app::App;
use cosmic_text::{Cursor, Edit, Editor, Selection};

fn web(s: &str) -> bool {
    s.encode_utf16().count() <= 2048
        && !s.contains(['<', '>'])
        && !s.contains(char::is_whitespace)
        && crate::links::host(s).is_some()
        && s.parse::<ureq::http::Uri>().is_ok()
}

pub fn masked_link(ed: &Editor<'_>, pasted: &str) -> Option<String> {
    let label = ed.copy_selection()?;
    let url = pasted.trim();
    if label.trim().is_empty() || label.contains(['[', ']', '\r', '\n']) || label.encode_utf16().count() > 1024 {
        return None;
    }
    (web(url) && !web(label.trim())).then(|| format!("[{label}](<{url}>)"))
}

fn cursor(s: &str, at: usize) -> Cursor {
    let before = &s[..at];
    Cursor::new(before.matches('\n').count(), before.rsplit('\n').next().unwrap().len())
}

// Two stars mean bold alone, three mean both bold and italic.
fn marked(left: &str, right: &str, mark: &str) -> bool {
    if mark == "*" {
        return left.bytes().rev().take_while(|b| *b == b'*').count() % 2 == 1
            && right.bytes().take_while(|b| *b == b'*').count() % 2 == 1;
    }
    left.ends_with(mark) && right.starts_with(mark)
}

impl App {
    pub fn wrap_text(&mut self, mark: &str) {
        if self.chan == 0
            || self.popup.is_some()
            || self.picking()
            || self.watch_fills()
            || self.search.as_ref().is_some_and(|s| s.focus)
            || self.forum.as_ref().is_some_and(|f| f.id == self.chan && (!f.writing || f.in_title))
            || self.d.silenced(self.chan).is_some()
        {
            return;
        }
        self.keyboard_end();
        let caret = self.ed.cursor();
        let (start, end) = self.ed.selection_bounds().unwrap_or((caret, caret));
        let offset = |c: Cursor| {
            self.ed.with_buffer(|b| c.index + b.lines[..c.line].iter().map(|l| l.text().len() + 1).sum::<usize>())
        };
        let (mut a, mut b) = (offset(start), offset(end));
        let text = self.ed_string();
        let s = text.as_str();
        let selected = &s[a..b];
        let (open, close) = if mark == "`" && selected.contains('\n') { ("```\n", "\n```") } else { (mark, mark) };
        let around = |left: &str, right: &str| {
            if open == close {
                marked(left, right, mark)
            } else {
                left.ends_with(open) && right.starts_with(close)
            }
        };
        let inside = if open == close {
            marked(selected, selected, mark)
        } else {
            selected.starts_with(open) && selected.ends_with(close)
        };
        // The marks may be part of the selection or just outside it.
        let (replacement, inset) = if selected.len() >= open.len() + close.len() && inside {
            (selected[open.len()..selected.len() - close.len()].to_owned(), 0)
        } else if around(&s[..a], &s[b..]) {
            a -= open.len();
            b += close.len();
            (selected.to_owned(), 0)
        } else {
            (format!("{open}{selected}{close}"), open.len())
        };
        self.checkpoint();
        self.ed.set_selection(Selection::Normal(cursor(s, a)));
        self.ed.set_cursor(cursor(s, b));
        self.ed.insert_string(&replacement, None);
        let mut first = cursor(s, a);
        let mut last = self.ed.cursor();
        if inset > 0 && open.contains('\n') {
            first = Cursor::new(first.line + 1, 0);
            last = Cursor::new(last.line - 1, selected.rsplit('\n').next().unwrap().len());
        } else {
            first.index += inset;
            last.index -= inset;
        }
        let (anchor, focus) = if caret == start { (last, first) } else { (first, last) };
        self.ed.set_selection(if anchor == focus { Selection::None } else { Selection::Normal(anchor) });
        self.ed.set_cursor(focus);
        self.edited();
        self.all();
    }
}
