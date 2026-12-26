//! Markdown that depends on where a line starts.

use super::{inline, Block, Display, Kind, Run, Span, BOLD};

pub(super) fn heading(line: &str) -> Option<(Kind, &str)> {
    let line = line.trim_start();
    if let Some(s) = line.strip_prefix("-# ").filter(|s| !s.starts_with(' ')) {
        return Some((Kind::Small, s));
    }
    let (marks, body) = line.strip_prefix('#')?.split_once(' ')?;
    if marks.len() > 3 || !marks.bytes().all(|c| c == b'#') || body.trim().is_empty() {
        return None;
    }
    Some((Kind::Head(marks.len() as u8 + 1), body))
}

pub(super) fn item(display: &Display, line: &str) -> Option<Block> {
    let s = line.trim_start_matches(' ');
    let indent = ((line.len() - s.len()) / 2).min(8) as u8;
    let (mark, body) = s.split_once(' ')?;
    let mark = match mark {
        "-" | "*" => "•",
        _ => {
            let digits = mark.strip_suffix('.')?;
            if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            mark
        }
    };
    let mut runs = vec![Run { text: format!("{mark} "), st: 0, span: None }];
    let mut words = Vec::new();
    inline(display, body, 0, None, 0, &mut words);
    runs.extend(words);
    Some(Block { kind: Kind::Item(indent), runs })
}

/// The first line of a quoted alert gives its name. Unknown labels stay as written.
pub(super) fn alert(display: &Display, body: &str) -> Option<Block> {
    let (label, text) = body.strip_prefix("[!")?.split_once(']')?;
    let name =
        ["Note", "Tip", "Important", "Warning", "Caution"].into_iter().find(|s| s.eq_ignore_ascii_case(label))?;
    let mut runs = vec![Run { text: name.into(), st: BOLD, span: None }];
    if !text.trim().is_empty() {
        runs.push(Run { text: "\n".into(), st: 0, span: None });
        inline(display, text.trim_start(), 0, None, 0, &mut runs);
    }
    Some(Block { kind: Kind::Alert(matches!(name, "Warning" | "Caution")), runs })
}

fn cells(line: &str, limit: usize) -> Vec<&str> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = if line.ends_with("\\|") { line } else { line.strip_suffix('|').unwrap_or(line) };
    let mut cells = Vec::new();
    let mut start = 0;
    for (i, _) in line.match_indices('|') {
        if cells.len() + 1 == limit {
            break;
        }
        if !line[..i].ends_with('\\') {
            cells.push(line[start..i].trim());
            start = i + 1;
        }
    }
    cells.push(line[start..].trim());
    cells
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Return the rows and number of bytes consumed. Bound how much a short,
/// ragged table can expand when empty cells are filled in.
pub(super) fn table(display: &Display, src: &str) -> Option<(Vec<Block>, usize)> {
    let mut lines = src.split_inclusive('\n');
    let head = lines.next()?;
    let rule = lines.next()?;
    if !rule.contains('|') || !rule.contains('-') || !rule.trim().bytes().all(|b| b" |:-\t".contains(&b)) {
        return None;
    }
    let titles = cells(head, 25);
    let marks = cells(rule, 25);
    if titles.len() != marks.len() || titles.len() > 24 || titles.iter().all(|s| s.is_empty()) {
        return None;
    }
    let mut align = Vec::new();
    for m in marks {
        if !m.contains('-') {
            return None;
        }
        align.push(match (m.starts_with(':'), m.ends_with(':')) {
            (true, true) => Align::Center,
            (_, true) => Align::Right,
            _ => Align::Left,
        });
    }
    let row = |values: Vec<&str>, header| {
        let mut runs = Vec::new();
        for (i, a) in align.iter().enumerate() {
            let sep = if i == 0 { "" } else { "\t" };
            runs.push(Run { text: sep.into(), st: 0, span: Some(Span::Cell(*a)) });
            if let Some(value) = values.get(i) {
                inline(display, value, if header { BOLD } else { 0 }, None, 0, &mut runs);
            }
        }
        Block { kind: Kind::Table(header), runs }
    };
    let mut used = head.len() + rule.len();
    let mut rows = vec![row(titles, true)];
    for line in lines {
        if !line.contains('|') || line.trim_start().starts_with(['#', '>', '-', '*']) {
            break;
        }
        if rows.len() * align.len() > 512 {
            return None;
        }
        let values = cells(line, align.len());
        rows.push(row(values, false));
        used += line.len();
    }
    (rows.len() > 1).then_some((rows, used))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{parse, readable};

    #[test]
    fn tables_keep_links_escaped_pipes_and_empty_cells() {
        let s = "| A | B | C |\n| :- | :-: | -: |\n| a\\|b | **two** | [go](https://a.b) |\nend";
        let b = parse(s);
        assert_eq!(b[0].kind, Kind::Table(true));
        assert_eq!(b[1].kind, Kind::Table(false));
        assert_eq!(b[2].kind, Kind::Para);
        assert!(b[1].runs.iter().any(|r| r.span == Some(Span::Cell(Align::Center))));
        assert!(b[1].runs.iter().any(|r| r.span == Some(Span::Cell(Align::Right))));
        assert_eq!(readable(&Display::default(), s, false, &|_| String::new()), "A\tB\tC\na|b\ttwo\tgo\nend");
        assert_eq!(parse("a|b\n-|-\n|x|")[1].runs.len(), 3);
        assert_eq!(parse("a|b\n-|-")[0].kind, Kind::Para);
    }

    #[test]
    fn headings_quotes_alerts_and_nested_lists() {
        let b = parse(" #### Minor\n-# fine\n7. first\n  - next\n> [!WARNING] Wait\n> please");
        let kinds: Vec<_> = b.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [Kind::Head(4), Kind::Small, Kind::Item(0), Kind::Item(1), Kind::Alert(true)]);
        assert_eq!(b[4].runs[0].text, "Warning");
        assert_eq!(parse("> [!unknown]")[0].kind, Kind::Quote);
        assert_eq!(parse(">>> first\nsecond")[0].runs[0].text, "first\nsecond");
        assert_eq!(parse("-#  two spaces")[0].kind, Kind::Para);
    }
}
