//! Shift+Enter in a list or quote. An empty item ends the list.
use crate::app::App;
use cosmic_text::{Cursor, Edit, Selection};

/// How much of the line to keep before the new text.
fn continuation(line: &str, at: usize) -> Option<(usize, String)> {
    let left = line.get(..at)?;
    let mut body = left.trim_start_matches([' ', '\t']);
    let mut quote = None;
    while let Some(rest) = body.strip_prefix("> ") {
        quote = Some(left.len() - body.len());
        body = rest.trim_start_matches([' ', '\t']);
    }
    let indent = left.len() - body.len();
    let (start, end, next) = if ["- ", "* ", "+ "].iter().any(|&p| body.starts_with(p)) {
        (indent, indent + 2, left[..indent + 2].to_owned())
    } else if let Some((n, _)) =
        body.split_once(". ").filter(|(n, _)| !n.is_empty() && n.len() <= 9 && n.bytes().all(|c| c.is_ascii_digit()))
    {
        let number = n.parse::<u32>().ok()? + 1;
        (indent, indent + n.len() + 2, format!("{}{number}. ", &left[..indent]))
    } else {
        (quote?, indent, left[..indent].to_owned())
    };
    if line[end..].trim().is_empty() && at == line.len() {
        let keep = if left[..start].trim().is_empty() { 0 } else { start };
        Some((keep, String::new()))
    } else {
        Some((at, format!("\n{next}")))
    }
}

impl App {
    pub(super) fn continue_line(&mut self) -> bool {
        if self.ed.selection() != Selection::None {
            return false;
        }
        let c = self.ed.cursor();
        let change = self.ed.with_buffer(|b| {
            let line = b.lines[c.line].text();
            let change = continuation(line, c.index)?;
            let previous = b.lines[..c.line].iter().map(|l| l.text().matches("```").count()).sum::<usize>();
            (previous % 2 == 0).then_some(change)
        });
        let Some((start, insert)) = change else { return false };
        if start < c.index {
            let from = Cursor::new(c.line, start);
            self.ed.delete_range(from, c);
            self.ed.set_cursor(from);
        } else {
            self.ed.insert_string(&insert, None);
        }
        true
    }
}
