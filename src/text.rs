//! Message markup and text layout.

use crate::canvas::{Canvas, Color, Rect};
use crate::model::{Emoji, Id};
use crate::view::display::Display;
use cosmic_text::{
    fontdb, Attrs, AttrsList, Buffer, Color as CtColor, Edit, Editor, Ellipsize, EllipsizeHeightLimit, Fallback,
    Family, FontSystem, Metrics, PlatformFallback, Shaping, Style, SwashCache, SwashContent, Weight, Wrap,
};
use std::collections::{HashMap, HashSet};
use unicode_script::Script;

mod blocks;
pub mod stamp;
pub use blocks::Align;

pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
pub const STRIKE: u8 = 4;
pub const UNDER: u8 = 8;
pub const CODE: u8 = 16;

#[derive(Clone, PartialEq)]
pub enum Span {
    Link(String),
    /// A link in release notes always asks first.
    External(String),
    /// A link to a place in Fluxer, shown by its name. Made by the layout.
    Jump(String),
    User(Id),
    Role(Id),
    Channel(Id),
    Everyone,
    Emoji(Emoji),
    Spoiler,
    Hidden(Box<Span>),
    Code,
    /// Unix seconds and when the label changes next (zero for a fixed time).
    Time(i64, i64),
    /// A moment that nyxr wrote itself, not someone in a message.
    When(i64),
    Edited(i64),
    Cell(Align),
    /// A word of a code block in its own colour.
    Tint(crate::syntax::Tint),
    /// A word of a system line that opens something.
    Tap(crate::system::Tap),
}

impl Span {
    fn covered(self, parent: Option<&Span>) -> Self {
        if matches!(parent, Some(Self::Spoiler | Self::Hidden(_))) {
            Self::Hidden(Box::new(self))
        } else {
            self
        }
    }

    pub fn visible(&self, shown: bool) -> &Self {
        match self {
            Self::Hidden(inner) if shown => inner,
            Self::Hidden(_) => &Self::Spoiler,
            _ => self,
        }
    }
}

#[derive(Clone)]
pub struct Run {
    pub text: String,
    pub st: u8,
    pub span: Option<Span>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Para,
    Head(u8),
    Quote,
    Alert(bool),
    Item(u8),
    Table(bool),
    Code,
    Small,
}

pub struct Block {
    pub kind: Kind,
    /// Empty lines before it.
    pub gap: u8,
    pub runs: Vec<Run>,
}

fn push(out: &mut Vec<Run>, text: &str, st: u8, span: Option<Span>) {
    if text.is_empty() {
        return;
    }
    if let Some(l) = out.last_mut() {
        if l.st == st && l.span == span && !matches!(span, Some(Span::Emoji(_))) {
            l.text.push_str(text);
            return;
        }
    }
    out.push(Run { text: text.into(), st, span });
}

/// `<...>` tokens: mentions, custom emoji, timestamps and bare links.
pub(crate) fn angle(display: &Display, s: &str) -> Option<(usize, String, Span)> {
    let end = s.find('>')?;
    let t = &s[1..end];
    let n = end + 1;
    if let Some(r) = t.strip_prefix("@&") {
        return Some((n, String::new(), Span::Role(r.parse().ok()?)));
    }
    if let Some(r) = t.strip_prefix('@') {
        return Some((n, String::new(), Span::User(r.trim_start_matches('!').parse().ok()?)));
    }
    if let Some(r) = t.strip_prefix('#') {
        return Some((n, String::new(), Span::Channel(r.parse().ok()?)));
    }
    if ["http://", "https://", "fluxer:/"].iter().any(|s| t.starts_with(s)) {
        return (!t.contains(char::is_whitespace)).then(|| (n, t.to_string(), Span::Link(t.to_string())));
    }
    if let Some(r) = t.strip_prefix("t:") {
        let (label, span) = stamp::parse(display, r)?;
        return Some((n, label, span));
    }
    let (animated, r) = match t.strip_prefix("a:") {
        Some(r) => (true, r),
        None => (false, t.strip_prefix(':')?),
    };
    let (name, id) = r.split_once(':')?;
    let ok = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    ok.then_some(())?;
    Some((n, String::new(), Span::Emoji(Emoji { id: id.parse().ok()?, name: name.into(), animated })))
}

fn link_len(s: &str) -> usize {
    let mut n = s.find(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"').unwrap_or(s.len());
    while n > 0 {
        let t = &s[..n];
        let last = t.chars().next_back().unwrap();
        let unbalanced = last == ')' && t.matches(')').count() > t.matches('(').count();
        if ".,;:!?'*_~|]".contains(last) || unbalanced {
            n -= last.len_utf8();
        } else {
            break;
        }
    }
    n
}

fn inline(display: &Display, s: &str, st: u8, span: Option<&Span>, depth: u8, out: &mut Vec<Run>) {
    let mut i = 0;
    let mut plain = 0;
    let mut prev = ' ';
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.chars().next().unwrap();
        // How much of `rest` the token covers, once it has been emitted.
        let mut used = 0;
        let flush = |out: &mut Vec<Run>| push(out, &s[plain..i], st, span.cloned());
        match c {
            '\\' => {
                if let Some(n) = rest[1..].chars().next().filter(|c| c.is_ascii_punctuation()) {
                    flush(out);
                    push(out, n.encode_utf8(&mut [0; 4]), st, span.cloned());
                    used = 2;
                }
            }
            '`' => {
                let n = rest.len() - rest.trim_start_matches('`').len();
                let tick = &rest[..n];
                if let Some(e) = rest[n..].find(tick) {
                    flush(out);
                    let body = &rest[n..n + e];
                    let t = body.trim();
                    push(
                        out,
                        if t.is_empty() { body } else { t },
                        st | CODE,
                        Some(span.cloned().unwrap_or(Span::Code)),
                    );
                    used = n * 2 + e;
                }
            }
            '<' => {
                if let Some((n, text, sp)) = angle(display, rest) {
                    flush(out);
                    out.push(Run { text, st, span: Some(sp.covered(span)) });
                    used = n;
                }
            }
            '*' | '_' | '~' | '|' if depth < 8 => {
                let marks: &[(&str, u8)] =
                    &[("**", BOLD), ("__", UNDER), ("~~", STRIKE), ("||", 0), ("*", ITALIC), ("_", ITALIC)];
                for &(m, bit) in marks {
                    let Some(body) = rest.strip_prefix(m) else { continue };
                    // snake_case names are not emphasis.
                    if m == "_" && prev.is_alphanumeric() {
                        break;
                    }
                    let mut from = 0;
                    let end = loop {
                        let Some(e) = body[from..].find(m).map(|e| e + from) else { break None };
                        if m == "*" && body[e..].starts_with("**") {
                            from = e + 2;
                            continue;
                        }
                        let after = body[e + m.len()..].chars().next();
                        if m == "_" && after.is_some_and(|c| c.is_alphanumeric()) {
                            from = e + 1;
                            continue;
                        }
                        break Some(e);
                    };
                    if let Some(e) = end.filter(|&e| e > 0) {
                        let e = if m.len() == 2 && body[e + 2..].starts_with(&m[..1]) { e + 1 } else { e };
                        flush(out);
                        let sp = if m == "||" { Some(&Span::Spoiler) } else { span };
                        inline(display, &body[..e], st | bit, sp, depth + 1, out);
                        used = e + 2 * m.len();
                        break;
                    }
                }
            }
            '[' if depth < 8 => {
                if let Some((label, tail)) = rest[1..].split_once("](") {
                    // Parentheses inside an angle-delimited address belong to the URL.
                    let end = if tail.starts_with('<') { tail.find(">)").map(|i| i + 1) } else { tail.find(')') };
                    if let Some(end) = end {
                        let url = &tail[..end];
                        let u = url.trim_matches(['<', '>']);
                        let web = ["https://", "http://", "fluxer:/"].iter().any(|s| u.starts_with(s));
                        if web && !label.is_empty() && !label.contains('\n') && !u.contains(char::is_whitespace) {
                            flush(out);
                            inline(display, label, st, Some(&Span::Link(u.into()).covered(span)), depth + 8, out);
                            used = 1 + label.len() + 2 + url.len() + 1;
                        }
                    }
                }
            }
            'h' | 'f'
                if !prev.is_alphanumeric()
                    && ["https://", "http://", "fluxer:/"].iter().any(|s| rest.starts_with(s)) =>
            {
                let n = link_len(rest);
                if n > 8 {
                    flush(out);
                    push(out, &rest[..n], st, Some(span.cloned().unwrap_or(Span::Link(rest[..n].into()))));
                    used = n;
                }
            }
            ':' => {
                if let Some((e, n)) = shortcode(rest) {
                    flush(out);
                    push(out, e, st, span.cloned());
                    used = n;
                }
            }
            '@' => {
                for w in ["@everyone", "@here"] {
                    if rest.starts_with(w) {
                        flush(out);
                        push(out, w, st, Some(Span::Everyone.covered(span)));
                        used = w.len();
                    }
                }
            }
            _ => {}
        }
        if used > 0 {
            i += used;
            plain = i;
            prev = ' ';
        } else {
            i += c.len_utf8();
            prev = c;
        }
    }
    push(out, &s[plain..], st, span.cloned());
}

/// A code block as runs, the parts to colour on their own.
pub(crate) fn tinted(lang: &str, code: &str) -> Vec<Run> {
    let run = |text: &str, span| Run { text: text.into(), st: CODE, span };
    if crate::syntax::canon(lang) == Some("markdown") {
        // Only titles stand out. The rest reads as it was written.
        let (mut out, mut fence) = (Vec::new(), false);
        for l in code.split_inclusive('\n') {
            fence ^= l.trim_start().starts_with("```");
            let marks = l.bytes().take_while(|b| *b == b'#').count();
            if fence || !(1..=6).contains(&marks) || !l[marks..].starts_with(' ') {
                out.push(run(l, None));
                continue;
            }
            out.push(run(&l[..=marks], None));
            let title = Span::Tint(crate::syntax::Tint::Keyword);
            out.push(Run { text: l[marks + 1..].into(), st: CODE | BOLD, span: Some(title) });
        }
        return out;
    }
    let mut out = Vec::new();
    let mut done = 0;
    for (r, tint) in crate::syntax::tint(lang, code) {
        if r.start > done {
            out.push(run(&code[done..r.start], None));
        }
        out.push(run(&code[r.clone()], Some(Span::Tint(tint))));
        done = r.end;
    }
    if done < code.len() || out.is_empty() {
        out.push(run(&code[done..], None));
    }
    out
}

/// For callers that only inspect the structure, such as link extraction.
pub fn parse(src: &str) -> Vec<Block> {
    parse_with(&Display::default(), src)
}

pub fn parse_with(display: &Display, src: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut rest = src.trim_end();
    let mut para = String::new();
    // How many empty lines come before a block that is still to be found.
    let gaps = std::cell::RefCell::new(Vec::<(usize, usize)>::new());
    let flush = |p: &mut String, out: &mut Vec<Block>| {
        if p.is_empty() {
            return;
        }
        let body = p.trim_start_matches('\n');
        let before = p.len() - body.len();
        let text = body.trim_end_matches('\n');
        if before > 0 {
            gaps.borrow_mut().push((out.len(), before));
        }
        if !text.is_empty() {
            let mut runs = Vec::new();
            inline(display, text, 0, None, 0, &mut runs);
            out.push(Block { kind: Kind::Para, gap: 0, runs });
            let after = body.len() - text.len();
            if after > 1 {
                gaps.borrow_mut().push((out.len(), after - 1));
            }
        }
        p.clear();
    };
    while !rest.is_empty() {
        // A spoiler at the start of a line can contain whole blocks. Its
        // first closing pair ends it, so the inner parse cannot nest these.
        if let Some((inside, after)) = rest.trim_start_matches(' ').strip_prefix("||").and_then(|s| s.split_once("||"))
        {
            if inside.contains('\n') && !inside.trim().is_empty() {
                flush(&mut para, &mut out);
                for mut block in parse_with(display, inside.trim_matches('\n')) {
                    for run in &mut block.runs {
                        run.span = Some(match run.span.take() {
                            Some(s) => Span::Hidden(Box::new(s)),
                            None => Span::Spoiler,
                        });
                    }
                    out.push(block);
                }
                rest = after.strip_prefix('\n').unwrap_or(after);
                continue;
            }
        }
        if let Some(body) = rest.strip_prefix("```") {
            if let Some(e) = body.find("```") {
                flush(&mut para, &mut out);
                let (mut code, mut name) = (&body[..e], "");
                if let Some((lang, tail)) = code.split_once('\n') {
                    if !lang.contains(char::is_whitespace) && !tail.trim().is_empty() {
                        (code, name) = (tail, lang);
                    }
                }
                out.push(Block { kind: Kind::Code, gap: 0, runs: tinted(name, code.trim_matches('\n')) });
                rest = &body[e + 3..];
                rest = rest.strip_prefix('\n').unwrap_or(rest);
                continue;
            }
        }
        // A code fence can start in the middle of a line.
        let eol = rest.find('\n').map_or(rest.len(), |n| n + 1);
        let one = rest.chars().next().map_or(1, char::len_utf8);
        let cut = rest[one..].find("```").map(|n| n + one).filter(|&n| n < eol && rest[n + 3..].contains("```"));
        let n = cut.unwrap_or(eol);
        let line = &rest[..n];
        let t = line.trim_end_matches('\n');
        if t.contains('|') {
            if let Some((rows, used)) = blocks::table(display, rest) {
                flush(&mut para, &mut out);
                out.extend(rows);
                rest = &rest[used..];
                continue;
            }
        }
        if let Some(body) = rest.trim_start_matches(' ').strip_prefix(">>> ") {
            flush(&mut para, &mut out);
            let mut runs = Vec::new();
            inline(display, body, 0, None, 0, &mut runs);
            out.push(Block { kind: Kind::Quote, gap: 0, runs });
            break;
        }
        if let Some((kind, body)) = blocks::heading(t) {
            flush(&mut para, &mut out);
            let mut runs = Vec::new();
            inline(display, body, if kind == Kind::Small { 0 } else { BOLD }, None, 0, &mut runs);
            out.push(Block { kind, gap: 0, runs });
        } else if let Some(body) = t.trim_start().strip_prefix("> ") {
            flush(&mut para, &mut out);
            if let Some(alert) = blocks::alert(display, body) {
                out.push(alert);
            } else {
                let mut runs = Vec::new();
                inline(display, body, 0, None, 0, &mut runs);
                let apart = gaps.borrow().last().is_some_and(|g| g.0 == out.len());
                match out.last_mut() {
                    Some(l) if !apart && matches!(l.kind, Kind::Quote | Kind::Alert(_)) => {
                        l.runs.push(Run { text: "\n".into(), st: 0, span: None });
                        l.runs.extend(runs);
                    }
                    _ => out.push(Block { kind: Kind::Quote, gap: 0, runs }),
                }
            }
        } else if let Some(item) = blocks::item(display, t) {
            flush(&mut para, &mut out);
            out.push(item);
        } else {
            para.push_str(line);
        }
        rest = &rest[n..];
    }
    flush(&mut para, &mut out);
    let head = |b: &Block| matches!(b.kind, Kind::Head(_));
    for (i, n) in gaps.into_inner() {
        // Headings have room of their own, and nothing starts with empty lines.
        if i > 0 && i < out.len() && !head(&out[i]) && !head(&out[i - 1]) {
            out[i].gap = n.min(200) as u8;
        }
    }
    out
}

/// One line of plain text for previews and notifications.
pub fn plain(display: &Display, src: &str, name: &dyn Fn(&Span) -> String) -> String {
    readable(display, src, false, name).replace('\n', " ").trim().into()
}

/// All of it on one line, with its bold words, links and emoji.
pub fn one_line(display: &Display, src: &str) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for b in parse_with(display, src) {
        if !out.is_empty() {
            push(&mut out, "  ", 0, None);
        }
        let st = if matches!(b.kind, Kind::Head(_)) { BOLD } else { 0 };
        for r in b.runs {
            let text = r.text.replace(['\n', '\t'], " ");
            if text.is_empty() {
                // Mentions and emoji get their words later.
                out.push(Run { text, st: r.st | st, span: r.span });
            } else {
                push(&mut out, &text, r.st | st, r.span);
            }
        }
    }
    out
}

/// Keep paragraph breaks and code indentation when copying a message.
pub fn readable(display: &Display, src: &str, shown: bool, name: &dyn Fn(&Span) -> String) -> String {
    let mut s = String::new();
    for (i, b) in parse_with(display, src).into_iter().enumerate() {
        if i > 0 {
            s.extend(std::iter::repeat_n('\n', 1 + b.gap as usize));
        }
        let mut hidden = false;
        for r in b.runs {
            let span = r.span.as_ref().map(|sp| sp.visible(shown));
            if !shown && span == Some(&Span::Spoiler) {
                if !hidden {
                    s += "▒▒▒";
                }
                hidden = true;
                continue;
            }
            hidden = false;
            match span {
                Some(Span::Emoji(e)) => s += &format!(":{}:", e.name),
                Some(sp @ Span::Link(u)) if r.text == *u => {
                    let n = name(sp);
                    s += if n.is_empty() { u } else { &n };
                }
                Some(sp) if r.text.is_empty() => s += &name(sp),
                _ => s += &r.text,
            }
        }
    }
    s
}

/// True when a message is only a few emoji, which are then drawn large.
pub fn only_emoji(blocks: &[Block]) -> bool {
    let mut n = 0;
    for b in blocks {
        if b.kind != Kind::Para {
            return false;
        }
        for r in &b.runs {
            match r.span {
                Some(Span::Emoji(_)) => n += 1,
                None => {
                    for (t, emoji) in split_emoji(&r.text) {
                        if emoji {
                            n += t.chars().filter(|c| *c >= '\u{2000}' && *c != '\u{fe0f}').count().div_ceil(2).max(1);
                        } else if !t.trim().is_empty() {
                            return false;
                        }
                    }
                }
                _ => return false,
            }
        }
    }
    (1..=20).contains(&n)
}

/// Names that Fluxer has for emoji and the library doesn't, or has for another one.
/// Each line is a name and its emoji. Fluxer's main name of an emoji comes first.
const NAMES: &str = include_str!("../assets/emoji-names.txt");

pub fn emoji_names() -> impl Iterator<Item = (&'static str, &'static str)> {
    NAMES.lines().filter_map(|l| l.split_once(' '))
}

/// Whether our font has it. What came after Unicode 17 isn't in Fluxer either, and would be a box.
pub fn has_picture(e: &emojis::Emoji) -> bool {
    e.unicode_version() <= emojis::UnicodeVersion::new(17, 0)
}

/// Fluxer's main name of an emoji, without the colons.
pub fn emoji_name(e: &str) -> Option<&'static str> {
    let known = emojis::get(e)?;
    let own = emoji_names().find(|n| n.1 == known.as_str()).map(|n| n.0);
    own.or_else(|| known.shortcode())
}

/// The emoji of a name as Fluxer knows it, without the colons.
pub fn emoji_named(name: &str) -> Option<&'static str> {
    let own = emoji_names().find(|n| n.0 == name).map(|n| n.1);
    own.or_else(|| emojis::get_by_shortcode(name).map(|e| e.as_str()))
}

/// Reads `:name:` at the start of some text, and a skin tone after it. Gives the emoji
/// and how much of the text it takes.
pub(crate) fn shortcode(s: &str) -> Option<(&'static str, usize)> {
    let name = s.strip_prefix(':')?.split_once(':')?.0;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_+-".contains(&b)) {
        return None;
    }
    let (e, n) = (emoji_named(name)?, name.len() + 2);
    let tone = s[n..].strip_prefix(":skin-tone-").filter(|t| t.as_bytes().get(1) == Some(&b':'));
    let tone = tone.and_then(|t| {
        use emojis::SkinTone::*;
        let i = t.as_bytes()[0].checked_sub(b'1')?;
        [Light, MediumLight, Medium, MediumDark, Dark].get(i as usize).copied()
    });
    let toned = tone.and_then(|t| emojis::get(e)?.with_skin_tone(t));
    Some(toned.map_or((e, n), |t| (t.as_str(), n + 13)))
}

fn emojiish(c: char, next: Option<char>, after: Option<char>) -> bool {
    let v = c as u32;
    match v {
        0x1F000..=0x1FAFF | 0xE0020..=0xE007F | 0x200D | 0xFE0F | 0x20E3 => true,
        // Digits, # and * only as a whole key.
        0x00..=0x7F => next == Some('\u{20e3}') || next == Some('\u{fe0f}') && after == Some('\u{20e3}'),
        0x80..=0x2FF => next == Some('\u{fe0f}'),
        // A skin tone makes an emoji of a hand that is a letter by itself.
        0x2000..=0x32FF => matches!(next, Some('\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}')) || is_pictograph(c),
        _ => false,
    }
}

fn is_pictograph(c: char) -> bool {
    let mut b = [0; 4];
    // Characters that are emoji by default, not text symbols like arrows.
    matches!(c as u32, 0x231A..=0x231B | 0x23E9..=0x23F3 | 0x25FD..=0x25FE | 0x2614..=0x2615 | 0x2648..=0x2653
        | 0x267F | 0x2693 | 0x26A1 | 0x26AA..=0x26AB | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA
        | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA | 0x26FD | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E
        | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55)
        && emojis::get(c.encode_utf8(&mut b)).is_some()
}

pub fn split_emoji(s: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let (mut start, mut cur) = (0, false);
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        let mut rest = it.clone().map(|n| n.1);
        let e = emojiish(c, rest.next(), rest.next());
        if e != cur {
            if i > start {
                out.push((&s[start..i], cur));
            }
            (start, cur) = (i, e);
        }
    }
    if start < s.len() {
        out.push((&s[start..], cur));
    }
    out
}

/// How emoji look in text that looks like this. Our font is neither bold nor italic. Asked
/// for bold ones, the library prefers bold letters that have some in black and white.
fn emoji_look(a: Attrs) -> Attrs {
    a.family(Family::Name(EMOJI_FONT)).weight(Weight::NORMAL).style(Style::Normal)
}

/// Shows the emoji in what is being written in colour. Text typed after one would go on in
/// its font, and other fonts have them in black and white.
pub fn color_emoji(ed: &mut Editor<'static>) {
    dress(ed, &[]);
}

/// How a part of a line being written looks.
pub enum Mark {
    Colour(Color),
    /// So wide a gap for a picture, in pixels, instead of the letters.
    Room(f32),
}

pub struct Dress {
    pub line: usize,
    pub part: std::ops::Range<usize>,
    /// By which its letters are found again. Others have 0.
    pub tag: usize,
    pub look: Mark,
}

/// The same, with some parts that look different from the rest.
pub fn dress(ed: &mut Editor<'static>, marks: &[Dress]) {
    // So small that letters take no room, but large enough to be told apart from none.
    const SPECK: f32 = 0.01;
    ed.with_buffer_mut(|b| {
        let tall = b.metrics().line_height;
        for (n, line) in b.lines.iter_mut().enumerate() {
            let marks = || marks.iter().filter(|m| m.line == n);
            let plain = line.attrs_list().spans_iter().next().is_none();
            let parts = split_emoji(line.text());
            if plain && parts.iter().all(|p| !p.1) && marks().next().is_none() {
                continue;
            }
            let base = line.attrs_list().defaults();
            let mut attrs = AttrsList::new(&base);
            let color = emoji_look(base.clone());
            let mut at = 0;
            for (part, emoji) in parts {
                if emoji {
                    attrs.add_span(at..at + part.len(), &color);
                }
                at += part.len();
            }
            for m in marks() {
                let Some(text) = line.text().get(m.part.clone()) else { continue };
                let (own, mut at) = (base.clone().metadata(m.tag), m.part.start);
                match m.look {
                    Mark::Colour(c) => {
                        for (part, emoji) in split_emoji(text) {
                            let a = own.clone().color(ct(c));
                            let a = if emoji { emoji_look(a) } else { a };
                            attrs.add_span(at..at + part.len(), &a);
                            at += part.len();
                        }
                    }
                    Mark::Room(w) => {
                        let own = own.metrics(Metrics::new(SPECK, tall));
                        let first = at + text.chars().next().map_or(0, char::len_utf8);
                        attrs.add_span(at..first, &own.clone().letter_spacing(w / SPECK));
                        attrs.add_span(first..m.part.end, &own);
                    }
                }
            }
            line.set_attrs_list(attrs);
        }
    });
}

/// Text without the marks that turn the direction of what comes after them. With those,
/// an address or the name of a file reads as another one.
pub fn clean(s: &str) -> std::borrow::Cow<'_, str> {
    let turns = |c: char| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    if s.contains(turns) {
        s.replace(turns, "").into()
    } else {
        s.into()
    }
}

/// The same for names, which also have to stay on one line.
pub fn line(s: &str) -> std::borrow::Cow<'_, str> {
    let ends = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    match clean(s) {
        s if s.contains(ends) => s.replace(ends, " ").into(),
        s => s,
    }
}

/// The emoji that Fluxer shows too, on every system. tools/emoji_font.py makes the file.
pub const EMOJI_FONT: &str = "nyxr Twemoji";
static EMOJI: &[u8] = include_bytes!("../assets/twemoji.ttf");

/// Puts our emoji in the place of those of the system, also where a letter font has none
/// and the library looks for another font by its name.
fn own_emoji(db: &mut fontdb::Database) {
    const OTHERS: [&str; 10] = [
        EMOJI_FONT,
        "Noto Color Emoji",
        "Segoe UI Emoji",
        "Apple Color Emoji",
        "Twemoji",
        "Twitter Color Emoji",
        "Twemoji Mozilla",
        "Blobmoji",
        "JoyPixels",
        "OpenMoji Color",
    ];
    let theirs = db.faces().filter(|f| f.families.iter().any(|x| OTHERS.contains(&x.0.as_str())));
    for id in theirs.map(|f| f.id).collect::<Vec<_>>() {
        db.remove_face(id);
    }
    // It stays in the program file, which the system reads only where it is needed.
    for id in db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(EMOJI))) {
        let Some(mut face) = db.face(id).cloned() else { continue };
        let names = PlatformFallback.common_fallback().iter().filter(|n| OTHERS.contains(n));
        face.families.extend(names.map(|n| (n.to_string(), fontdb::Language::English_UnitedStates)));
        db.remove_face(id);
        db.push_face_info(face);
    }
}

pub struct TextBlock {
    pub buf: Buffer,
    pub spans: Vec<Span>,
    /// The links among them whose text is not their address.
    pub veiled: Vec<usize>,
    pub w: i32,
    pub h: i32,
}

pub struct Look<'a> {
    pub family: &'a str,
    pub code: &'a str,
    pub size: f32,
    pub line: f32,
    pub color: Color,
    pub link: Color,
    pub mention: Color,
    pub code_color: Color,
    /// Keywords, strings, numbers and comments in code.
    pub tint: [Color; 4],
    pub emoji: f32,
    /// Size of unicode emoji relative to the text.
    pub uni: f32,
}

/// The library's fallback list plus whichever CJK fonts are really installed, and
/// those a search found. Without a match it would open every font on the system.
struct Installed {
    common: Vec<&'static str>,
    han: &'static [&'static str],
    kana: &'static [&'static str],
    hangul: &'static [&'static str],
}

impl Installed {
    /// `han` is the font for Chinese characters when none of these are there.
    fn find(db: &fontdb::Database, locale: &str, han: Option<&'static str>, met: &[&'static str]) -> Installed {
        let regions: [&str; 5] = match locale {
            l if l.starts_with("ja") => ["JP", "SC", "TC", "HK", "KR"],
            l if l.starts_with("ko") => ["KR", "SC", "TC", "HK", "JP"],
            "zh-TW" | "zh-HK" => ["TC", "HK", "SC", "JP", "KR"],
            _ => ["SC", "TC", "HK", "JP", "KR"],
        };
        let list = |regions: &[&str]| -> &'static [&'static str] {
            let mut v: Vec<&'static str> = Vec::new();
            for r in regions {
                for name in crate::os::cjk(r) {
                    if db.faces().any(|x| x.families.iter().any(|(n, _)| *n == name)) {
                        // Built once per run, so leaking a few names is fine.
                        v.push(name.leak());
                    }
                }
            }
            v.leak()
        };
        let han = [list(&regions), han.map_or(&[], |h| vec![h].leak())].concat().leak();
        let common = [PlatformFallback.common_fallback(), met].concat();
        Installed { common, han, kana: list(&["JP", "SC", "TC"]), hangul: list(&["KR"]) }
    }
}

impl Fallback for Installed {
    fn common_fallback(&self) -> &[&'static str] {
        &self.common
    }
    fn forbidden_fallback(&self) -> &'static [&'static str] {
        PlatformFallback.forbidden_fallback()
    }
    fn script_fallback(&self, script: Script, locale: &str) -> &'static [&'static str] {
        let own = match script {
            Script::Han | Script::Bopomofo => self.han,
            Script::Hiragana | Script::Katakana => self.kana,
            Script::Hangul => self.hangul,
            _ => &[],
        };
        if own.is_empty() {
            PlatformFallback.script_fallback(script, locale)
        } else {
            own
        }
    }
}

/// Characters no font has share a key, so one failed search covers them all.
fn gap_key(c: char) -> u32 {
    match c as u32 {
        0xac00..=0xd7a3 | 0x1100..=0x11ff | 0x3130..=0x318f => 0xac00,
        n => n,
    }
}

/// Whether a character belongs to the large scripts, whose letters can only be drawn
/// as they are. Searching for one that no font has takes milliseconds, and there are
/// tens of thousands.
fn rare(c: char) -> bool {
    matches!(c as u32, 0x3400..=0xa4cf | 0x12000..=0x1b2ff | 0x20000..=0x2f7ff | 0x30000..=0x3ffff)
        && c.is_alphanumeric()
}

/// The characters that at least one font has, a bit for each.
fn drawable(db: &fontdb::Database) -> (Vec<u64>, Option<&'static str>) {
    use cosmic_text::skrifa::{FontRef, MetadataProvider};
    let mut all = vec![0; 0x40000 / 64];
    let mut most = (0, None);
    for face in db.faces() {
        let mut han = 0;
        db.with_face_data(face.id, |data, i| {
            let Ok(font) = FontRef::from_index(data, i) else { return };
            // Fallback fonts have to come in the normal weight.
            let fits = face.weight == Weight::NORMAL || !font.axes().is_empty();
            for (c, _) in font.charmap().mappings() {
                if let Some(w) = all.get_mut(c as usize / 64) {
                    *w |= 1 << (c % 64);
                }
                han += u32::from(fits && (0x4e00..0xa000).contains(&c));
            }
        });
        if han > most.0 {
            most = (han, face.families.first().map(|f| f.0.clone()));
        }
    }
    // Built once per run, so leaking a name is fine.
    (all, most.1.map(|n| &*n.leak()))
}

/// Labels are never edited or selected. Keep just the positions needed to draw
/// them again, without the text, shaping buffers and line layout.
struct Label {
    glyphs: Box<[cosmic_text::PhysicalGlyph]>,
    w: i32,
    h: i32,
    line: i32,
}

impl Label {
    fn new(t: TextBlock) -> Self {
        let line = t.buf.layout_runs().next().map_or(0, |r| r.line_y.round() as i32);
        let glyphs = t.buf.layout_runs().flat_map(|run| {
            let at = (0.0, run.line_y.round());
            run.glyphs.iter().map(move |g| g.physical(at, 1.0))
        });
        Self { glyphs: glyphs.collect(), w: t.w, h: t.h, line }
    }

    fn draw(&self, fs: &mut FontSystem, cache: &mut SwashCache, cv: &mut Canvas, x: i32, y: i32, c: Color) {
        for p in &self.glyphs {
            glyph(fs, cache, cv, p, x, y, c);
        }
    }
}

/// Fast hasher to look up keys that are compared in full. Too weak to stand in for a text.
#[derive(Default)]
struct FastHasher(u64);

impl std::hash::Hasher for FastHasher {
    fn finish(&self) -> u64 {
        // SplitMix64 finalizer so 64-bit keys in `labels` avalanche well.
        let mut z = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let mut h = self.0;
        let (chunks, tail) = bytes.as_chunks::<8>();
        for &c in chunks {
            h = (h.rotate_left(5) ^ u64::from_ne_bytes(c)).wrapping_mul(K);
        }
        for &b in tail {
            h = (h.rotate_left(5) ^ b as u64).wrapping_mul(K);
        }
        self.0 = h;
    }
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

type FastMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<FastHasher>>;

pub struct Fonts {
    pub fs: FontSystem,
    /// The font list before any font was opened, to start over from.
    pristine: fontdb::Database,
    previewing: bool,
    locale: String,
    gaps: HashSet<u32>,
    /// See `drawable`. Empty until it is needed.
    drawable: Vec<u64>,
    /// The font with the most Chinese characters.
    han: Option<&'static str>,
    /// Families that a search through all fonts found, and the faces and weights it was for.
    met: Vec<&'static str>,
    sought: HashSet<(fontdb::ID, Weight)>,
    cache: SwashCache,
    labels: FastMap<(u64, u32, u32), Label>,
    /// How tall capitals are, for a font and size.
    caps: FastMap<(u64, u32), i32>,
    advance: HashMap<String, f32>,
    /// What was typed before in fields that are editors. It goes wherever their fonts go.
    pub pages: crate::undo::Pages,
}

fn ct(c: Color) -> CtColor {
    CtColor(c)
}

impl Fonts {
    pub fn new() -> Fonts {
        let (locale, mut pristine) = FontSystem::new().into_locale_and_db();
        crate::os::stand_ins(&mut pristine);
        own_emoji(&mut pristine);
        Fonts {
            fs: Self::system(&locale, &pristine, None, &[]),
            pristine,
            previewing: false,
            locale,
            gaps: HashSet::new(),
            drawable: vec![],
            han: None,
            met: vec![],
            sought: HashSet::new(),
            cache: SwashCache::new(),
            labels: FastMap::default(),
            caps: FastMap::default(),
            advance: HashMap::new(),
            pages: Default::default(),
        }
    }

    fn system(locale: &str, db: &fontdb::Database, han: Option<&'static str>, met: &[&'static str]) -> FontSystem {
        let found = Installed::find(db, locale, han, met);
        FontSystem::new_with_locale_and_db_and_fallback(locale.into(), db.clone(), found)
    }

    /// Closes the fonts that are open. They open again when they are needed.
    fn close(&mut self) {
        self.fs = Self::system(&self.locale, &self.pristine, self.han, &self.met);
    }

    /// How many font files are open. One can hold many fonts.
    fn opened(&self) -> usize {
        let files = self.fs.db().faces().filter_map(|x| match &x.source {
            fontdb::Source::SharedFile(path, _) => Some(path),
            _ => None,
        });
        files.collect::<HashSet<_>>().len()
    }

    /// Family names from the original database, without the fallback aliases we add.
    pub fn families(&self, mono: bool) -> impl Iterator<Item = &str> {
        self.pristine
            .faces()
            .filter(move |f| !mono || f.monospaced)
            .filter_map(|f| f.families.first().map(|(name, _)| name.as_str()))
            .filter(|s| !self.met.contains(s))
    }

    /// Keep a long scroll through previews from holding the whole collection open.
    pub fn previews(&mut self, open: bool) {
        if self.previewing && (!open || self.opened() > self.few() + 16) {
            self.trim();
        }
        self.previewing = open;
    }

    /// A symbol face may have no letters, or draw pictures at Latin code points.
    pub fn can_label(&self, name: &str) -> bool {
        use cosmic_text::skrifa::{FontRef, MetadataProvider};
        let lower = name.to_lowercase();
        if ["symbol", "dingbat", "wingding", "webding", "icon", "awesome", "emoji"].iter().any(|s| lower.contains(s)) {
            return false;
        }
        let query = fontdb::Query { families: &[fontdb::Family::Name(name)], ..Default::default() };
        let Some(id) = self.pristine.query(&query) else { return false };
        self.pristine
            .with_face_data(id, |data, i| {
                let Ok(font) = FontRef::from_index(data, i) else { return false };
                let map = font.charmap();
                name.chars().all(|c| map.map(c).is_some())
            })
            .unwrap_or(false)
    }

    /// The first installed font of a list such as "Inter, Noto Sans". Without
    /// any, a common one of the same kind, so typewriter text stays that.
    pub fn pick(&self, list: &str) -> String {
        let find = |n: &str| {
            let all = self.pristine.faces().flat_map(|f| &f.families);
            all.map(|f| &f.0).find(|f| f.eq_ignore_ascii_case(n)).cloned()
        };
        let wanted: Vec<&str> = list.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        if let Some(f) = wanted.iter().find_map(|n| find(n)) {
            return f;
        }
        let low = list.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
        let like: &[&str] = if has(&["mono", "code", "courier", "console", "terminal", "vga", "bios"]) {
            &[
                "DejaVu Sans Mono",
                "Liberation Mono",
                "Noto Sans Mono",
                "Adwaita Mono",
                "Hack",
                "Ubuntu Mono",
                "FreeMono",
            ]
        } else if has(&["serif"]) && !has(&["sans"]) {
            &["Noto Serif", "DejaVu Serif", "Liberation Serif", "FreeSerif"]
        } else {
            &["Noto Sans", "DejaVu Sans", "Adwaita Sans", "Cantarell", "Liberation Sans", "Ubuntu", "FreeSans"]
        };
        // With none of these either, text shaping looks for one by itself.
        like.iter().find_map(|n| find(n)).unwrap_or_else(|| wanted.first().map_or(String::new(), |s| s.to_string()))
    }

    /// Looks before a long text is drawn, not only after a search found nothing.
    fn expect(&mut self, text: impl Iterator<Item = char>) {
        if self.drawable.is_empty() && text.filter(|c| rare(*c)).nth(40).is_some() {
            self.look();
        }
    }

    /// Looks into every font for what it can draw, once.
    fn look(&mut self) {
        if self.drawable.is_empty() {
            (self.drawable, self.han) = drawable(&self.pristine);
            self.close();
        }
    }

    fn gap(&self, c: char) -> bool {
        let seen = |c: usize| self.drawable.is_empty() || self.drawable[c / 64] >> (c % 64) & 1 == 1;
        self.gaps.contains(&gap_key(c)) || rare(c) && !seen(c as usize)
    }

    /// Replaces characters that no installed font can draw.
    fn known<'a>(&mut self, s: &'a str) -> std::borrow::Cow<'a, str> {
        if s.is_ascii() {
            return s.into();
        }
        self.expect(s.chars());
        if !s.chars().any(|c| self.gap(c)) {
            return s.into();
        }
        s.chars().map(|c| if self.gap(c) { '\u{25a1}' } else { c }).collect::<String>().into()
    }

    /// Remembers what a search through all fonts found or didn't, so the next one is
    /// short, and closes the fonts it opened.
    pub fn learn(&mut self, b: &Buffer) {
        let (mut missing, mut more) = (false, false);
        let mut drew = HashSet::new();
        for r in b.layout_runs() {
            for g in r.glyphs {
                let Some(c) = r.text[g.start..g.end].chars().next().filter(|c| !c.is_ascii()) else { continue };
                if g.glyph_id != 0 {
                    drew.insert((g.font_id, g.font_weight));
                // Joiners and the like inside a cluster are not gaps.
                } else if !c.is_control() {
                    missing = true;
                    more |= self.gaps.insert(gap_key(c)) && rare(c);
                }
            }
        }
        drew.retain(|d| !self.sought.contains(d));
        let searched = (missing || !drew.is_empty()) && self.opened() > self.few();
        if searched {
            drew.into_iter().for_each(|(id, weight)| self.meet(id, weight));
        }
        if more && self.drawable.is_empty() {
            self.look();
        } else if searched {
            self.close();
        }
    }

    /// Has a font tried before all others are searched, also for text of this weight.
    fn meet(&mut self, id: fontdb::ID, weight: Weight) {
        let Some(face) = self.pristine.face(id).cloned() else { return };
        // Of a family only the first font with the weight is tried, which may be another
        // one than this, or none. So it is listed again, in a family of its own.
        let name = format!("{} {id}", face.post_script_name);
        let families = face.families.iter().take(1).map(|f| (name.clone(), f.1)).collect();
        let own = self.pristine.push_face_info(fontdb::FaceInfo { families, weight, ..face });
        self.sought.extend([(id, weight), (own, weight)]);
        // There are only as many as fonts, so leaking the names is fine.
        self.met.push(name.leak());
    }

    /// More open files than this are from a search, not because of the text itself.
    fn few(&self) -> usize {
        16 + self.met.len()
    }

    /// Forgets shaped labels, rasterised glyphs and opened fonts. They come
    /// back on demand, and font IDs stay the same.
    pub fn trim(&mut self) {
        self.previewing = false;
        self.close();
        self.labels = FastMap::default();
        self.caps = FastMap::default();
        self.cache = SwashCache::new();
    }

    /// Width of the placeholder letter, in ems.
    fn em(&mut self, family: &str) -> f32 {
        if let Some(&a) = self.advance.get(family) {
            return a;
        }
        let mut b = Buffer::new(&mut self.fs, Metrics::new(100.0, 100.0));
        b.set_text("M", &Attrs::new().family(Family::Name(family)), Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fs, false);
        let a = b.layout_runs().next().map_or(0.6, |r| r.line_w / 100.0);
        self.advance.insert(family.into(), a);
        a
    }

    pub fn layout(
        &mut self,
        runs: &[Run],
        look: &Look,
        width: i32,
        name: &dyn Fn(&Span) -> (String, Option<Color>),
    ) -> TextBlock {
        self.expect(runs.iter().flat_map(|r| r.text.chars()));
        let em = self.em(look.family);
        let mut spans: Vec<Span> = Vec::new();
        let mut veiled = Vec::new();
        let base = Attrs::new().family(Family::Name(look.family)).color(ct(look.color));
        let mut parts: Vec<(String, Attrs)> = Vec::new();
        for r in runs {
            let mention;
            let mut shown = clean(&r.text);
            let mut a = base.clone();
            // A bare link to somewhere in Fluxer shows where it leads.
            let jump = match &r.span {
                Some(s @ Span::Link(u)) if r.text == *u => Some((u, name(s).0)).filter(|j| !j.1.is_empty()),
                _ => None,
            };
            if r.st & BOLD != 0 {
                a = a.weight(Weight::BOLD);
            }
            if r.st & ITALIC != 0 {
                a = a.style(Style::Italic);
            }
            if r.st & STRIKE != 0 {
                a = a.strikethrough();
            }
            if r.st & UNDER != 0 {
                a = a.underline(cosmic_text::UnderlineStyle::Single);
            }
            if r.st & CODE != 0 {
                a = a.family(Family::Name(look.code)).color(ct(look.code_color));
            }
            if let Some((u, label)) = jump {
                spans.push(Span::Jump(u.clone()));
                shown = label.into();
                a = a.color(ct(look.mention)).metadata(spans.len());
            } else if let Some(s) = &r.span {
                spans.push(s.clone());
                a = a.metadata(spans.len());
                match s.visible(true) {
                    Span::Emoji(_) => {
                        let a = a.letter_spacing(look.emoji / look.size - em);
                        parts.push(("M".into(), a));
                        continue;
                    }
                    Span::External(_) => a = a.color(ct(look.link)),
                    Span::Link(u) => {
                        if !crate::links::plain(&shown, u) {
                            veiled.push(spans.len() - 1);
                        }
                        a = a.color(ct(look.link))
                    }
                    Span::User(_) | Span::Role(_) | Span::Channel(_) | Span::Everyone => {
                        let (t, c) = if r.text.is_empty() {
                            mention = name(s.visible(true));
                            (&mention.0, mention.1)
                        } else {
                            (&r.text, None)
                        };
                        shown = line(t);
                        a = a.color(ct(c.unwrap_or(look.mention)));
                    }
                    Span::Tint(t) => a = a.color(ct(look.tint[*t as usize])),
                    // Names stay as the line, the rest looks like a link.
                    Span::Tap(crate::system::Tap::Person(_)) => {}
                    Span::Tap(_) => a = a.color(ct(look.link)),
                    Span::Edited(_) => {
                        let size = look.size * 0.82;
                        a = a.metrics(Metrics::new(size, look.line));
                        if let Some(col) = name(s).1 {
                            a = a.color(ct(col));
                        }
                    }
                    Span::Cell(_)
                    | Span::Time(..)
                    | Span::When(_)
                    | Span::Jump(_)
                    | Span::Spoiler
                    | Span::Hidden(_)
                    | Span::Code => {}
                }
            }
            for (t, emoji) in split_emoji(&shown) {
                let mut a = a.clone();
                if emoji && r.st & CODE == 0 {
                    a = emoji_look(a);
                    if look.uni != 1.0 {
                        let s = look.size * look.uni;
                        a = a.metrics(Metrics::new(s, look.line.max((s * 1.25).round())));
                    }
                }
                parts.push((self.known(t).into_owned(), a));
            }
        }
        let mut buf = Buffer::new(&mut self.fs, Metrics::new(look.size, look.line));
        if width == i32::MAX {
            buf.set_wrap(Wrap::None);
            buf.set_size(None, None);
        } else {
            buf.set_wrap(Wrap::WordOrGlyph);
            buf.set_size(Some(width.max(1) as f32), None);
        }
        buf.set_rich_text(parts.iter().map(|(t, a)| (t.as_str(), a.clone())), &base, Shaping::Advanced, None);
        TextBlock { spans, veiled, ..self.finish(buf) }
    }

    fn finish(&mut self, mut buf: Buffer) -> TextBlock {
        buf.shape_until_scroll(&mut self.fs, false);
        let (mut w, mut h) = (0f32, 0f32);
        for r in buf.layout_runs() {
            w = w.max(r.line_w);
            h = h.max(r.line_top + r.line_height);
        }
        self.learn(&buf);
        TextBlock { buf, spans: vec![], veiled: vec![], w: w.ceil() as i32, h: h.ceil() as i32 }
    }

    fn label_key(s: &str, family: &str, size: f32, bold: bool, max_w: i32, middle: bool) -> (u64, u32, u32) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        // Nothing compares the text itself, so this one has to tell all of them apart.
        let mut h = DefaultHasher::new();
        (s, family, bold, middle).hash(&mut h);
        (h.finish(), size.to_bits(), max_w.max(1) as u32)
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_label(
        &mut self,
        key: (u64, u32, u32),
        s: &str,
        family: &str,
        size: f32,
        bold: bool,
        max_w: i32,
        middle: bool,
    ) {
        if self.labels.len() > 500 {
            self.labels.clear();
        }
        let t = Label::new(self.shape_label(s, family, size, bold, max_w, middle));
        self.labels.insert(key, t);
    }

    fn label(&mut self, s: &str, family: &str, size: f32, bold: bool, max_w: i32, middle: bool) -> (u64, u32, u32) {
        let key = Self::label_key(s, family, size, bold, max_w, middle);
        if !self.labels.contains_key(&key) {
            self.insert_label(key, s, family, size, bold, max_w, middle);
        }
        key
    }

    fn shape_label(&mut self, s: &str, family: &str, size: f32, bold: bool, max_w: i32, middle: bool) -> TextBlock {
        let mut a = Attrs::new().family(Family::Name(family));
        if bold {
            a = a.weight(Weight::BOLD);
        }
        let mut buf = Buffer::new(&mut self.fs, Metrics::new(size, (size * 1.35).round()));
        buf.set_wrap(Wrap::None);
        let line_limit = EllipsizeHeightLimit::Lines(1);
        buf.set_ellipsize(if middle { Ellipsize::Middle(line_limit) } else { Ellipsize::End(line_limit) });
        buf.set_size(Some(max_w.max(1) as f32), None);
        let one = self.known(&line(s)).into_owned();
        let parts = split_emoji(&one).into_iter().map(|(t, e)| (t, if e { emoji_look(a.clone()) } else { a.clone() }));
        // The next label starts at x + the measured width, in either writing direction.
        buf.set_rich_text(parts, &a, Shaping::Advanced, Some(cosmic_text::Align::Left));
        self.finish(buf)
    }

    pub fn width(&mut self, s: &str, family: &str, size: f32, bold: bool) -> i32 {
        let k = Self::label_key(s, family, size, bold, 4000, false);
        if let Some(t) = self.labels.get(&k) {
            return t.w;
        }
        self.insert_label(k, s, family, size, bold, 4000, false);
        self.labels[&k].w
    }

    /// Pixels that a label covers, from where its box starts.
    fn ink(&mut self, k: &(u64, u32, u32)) -> Rect {
        let mut all = Rect::default();
        for p in &self.labels[k].glyphs {
            let Some(im) = self.cache.get_image(&mut self.fs, p.cache_key) else { continue };
            let (x, y) = (p.x + im.placement.left, p.y - im.placement.top);
            all = all.union(&Rect::new(x, y, im.placement.width as i32, im.placement.height as i32));
        }
        all
    }

    /// How tall its capitals are.
    pub fn cap(&mut self, family: &str, size: f32, bold: bool) -> i32 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        (family, bold).hash(&mut h);
        let key = (h.finish(), size.to_bits());
        if let Some(n) = self.caps.get(&key) {
            return *n;
        }
        if self.caps.len() > 60 {
            self.caps.clear();
        }
        let k = self.label("H", family, size, bold, 4000, false);
        let n = self.ink(&k).h;
        self.caps.insert(key, n);
        n
    }

    /// Draws a sign such as # with its middle in the middle of `r`, wherever
    /// the font has it.
    #[allow(clippy::too_many_arguments)]
    pub fn mark(&mut self, cv: &mut Canvas, s: &str, r: Rect, family: &str, size: f32, bold: bool, c: Color) {
        let k = self.label(s, family, size, bold, 4000, false);
        let ink = self.ink(&k);
        let (x, y) = (r.x + (r.w - ink.w) / 2 - ink.x, r.y + (r.h - ink.h) / 2 - ink.y);
        self.labels[&k].draw(&mut self.fs, &mut self.cache, cv, x, y, c);
    }

    /// Draws one line, cut with an ellipsis, standing `low` below `cy`: half the
    /// height of its capitals puts their middle there. Fonts differ in the room
    /// above and below their letters, so their boxes can't be used for that.
    /// Emoji have no capitals and are centred. Returns its width.
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        cv: &mut Canvas,
        s: &str,
        x: i32,
        cy: i32,
        low: i32,
        max_w: i32,
        family: &str,
        size: f32,
        bold: bool,
        c: Color,
        middle: bool,
    ) -> i32 {
        let k = Self::label_key(s, family, size, bold, max_w, middle);
        let t = match self.labels.get(&k) {
            Some(t) => t,
            None => {
                self.insert_label(k, s, family, size, bold, max_w, middle);
                &self.labels[&k]
            }
        };
        let (w, h) = (t.w, t.h);
        let y = if family == EMOJI_FONT { cy - h / 2 } else { cy + low - t.line };
        if cv.visible(&Rect::new(x, y, w.max(1), h)) {
            t.draw(&mut self.fs, &mut self.cache, cv, x, y, c);
        }
        w
    }

    /// One emoji as large as fits in a square, whatever the font makes of its size.
    pub fn emoji_in(&mut self, cv: &mut Canvas, s: &str, r: Rect, c: Color) {
        let mut size = r.h as f32;
        let mut k = self.label(s, EMOJI_FONT, size, false, i32::MAX, false);
        let w = self.labels[&k].w;
        if w > r.w {
            size *= r.w as f32 / w as f32;
            k = self.label(s, EMOJI_FONT, size, false, i32::MAX, false);
        }
        let t = &self.labels[&k];
        let (x, y) = (r.x + (r.w - t.w) / 2, r.y + (r.h - t.h) / 2);
        if cv.visible(&r) {
            t.draw(&mut self.fs, &mut self.cache, cv, x, y, c);
        }
    }

    pub fn draw(&mut self, cv: &mut Canvas, b: &Buffer, x: i32, y: i32, c: Color, show: &dyn Fn(usize) -> bool) {
        glyphs(&mut self.fs, &mut self.cache, cv, b, x, y, c, show);
        strikes(cv, b, x, y, c, show);
        if self.cache.image_cache.len() > 2500 {
            self.cache = SwashCache::new();
        }
    }
}

fn glyph(
    fs: &mut FontSystem,
    cache: &mut SwashCache,
    cv: &mut Canvas,
    p: &cosmic_text::PhysicalGlyph,
    x: i32,
    y: i32,
    c: Color,
) {
    let Some(im) = cache.get_image(fs, p.cache_key) else { return };
    let (gx, gy) = (x + p.x + im.placement.left, y + p.y - im.placement.top);
    let (gw, gh) = (im.placement.width as i32, im.placement.height as i32);
    match im.content {
        SwashContent::Mask => cv.mask(gx, gy, gw, gh, &im.data, c),
        // Emoji made of layers come with their colours multiplied already, pictures don't.
        SwashContent::Color if matches!(im.source, swash::scale::Source::ColorOutline(_)) => {
            cv.layers(gx, gy, gw, gh, &im.data)
        }
        SwashContent::Color => cv.rgba(gx, gy, gw, gh, &im.data),
        SwashContent::SubpixelMask => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn glyphs(
    fs: &mut FontSystem,
    cache: &mut SwashCache,
    cv: &mut Canvas,
    b: &Buffer,
    x: i32,
    y: i32,
    c: Color,
    show: &dyn Fn(usize) -> bool,
) {
    for run in b.layout_runs() {
        let top = y + run.line_top as i32;
        if top >= cv.clip.bottom() {
            break;
        }
        if top + (run.line_height as i32) < cv.clip.y {
            continue;
        }
        let base = y as f32 + run.line_y;
        for g in run.glyphs {
            if !show(g.metadata) {
                continue;
            }
            let p = g.physical((x as f32, base.round()), 1.0);
            glyph(fs, cache, cv, &p, 0, 0, g.color_opt.map_or(c, |c| c.0));
        }
        let t = (b.metrics().font_size / 14.0).round().max(1.0) as i32;
        let under = |d: &cosmic_text::TextDecoration| d.underline != cosmic_text::UnderlineStyle::None;
        for (from, to, col) in stretches(b, &run, c, show, true, under) {
            cv.fill(Rect::new(x + from as i32, base as i32 + 2 * t, (to - from) as i32, t), col);
        }
    }
}

/// The stretches of a line that `marked` is true for, as left and right edge and colour.
/// The spans that come with the line can't be used: one goes on from the first such word to
/// the last, over plain ones between them. A change of colour ends a stretch if `split`.
fn stretches(
    b: &Buffer,
    run: &cosmic_text::LayoutRun,
    c: Color,
    show: &dyn Fn(usize) -> bool,
    split: bool,
    marked: fn(&cosmic_text::TextDecoration) -> bool,
) -> Vec<(f32, f32, Color)> {
    let mut out: Vec<(f32, f32, Color)> = Vec::new();
    if !run.decorations.iter().any(|d| marked(&d.data.text_decoration)) {
        return out;
    }
    let attrs = b.lines[run.line_i].attrs_list();
    let mut on = false;
    for g in run.glyphs {
        let was = on;
        on = show(g.metadata) && marked(&attrs.get_span(g.start).text_decoration);
        if !on {
            continue;
        }
        let col = g.color_opt.map_or(c, |c| c.0);
        match out.last_mut().filter(|l| was && !(split && l.2 != col)) {
            Some(l) => (l.0, l.1) = (l.0.min(g.x), l.1.max(g.x + g.w)),
            None => out.push((g.x, g.x + g.w, col)),
        }
    }
    out
}

/// Crosses out what is to be. Names, emoji and words next to each other share one thin line,
/// in the colour of the first of them and halfway up its small letters.
pub fn strikes(cv: &mut Canvas, b: &Buffer, x: i32, y: i32, c: Color, show: &dyn Fn(usize) -> bool) {
    let size = b.metrics().font_size;
    let thick = (size / 18.0).round().max(1.0);
    for run in b.layout_runs() {
        let at = (y as f32 + run.line_y - size * 0.27 - thick / 2.0).round() as i32;
        for (from, to, col) in stretches(b, &run, c, show, false, |d| d.strikethrough) {
            let from = x + from.round() as i32;
            cv.fill(Rect::new(from, at, x + to.round() as i32 - from, thick as i32), col);
        }
    }
}

/// The text between two places, with emoji pictures written as `:name:`.
pub fn slice(t: &TextBlock, from: cosmic_text::Cursor, to: cosmic_text::Cursor, shown: bool) -> String {
    let mut out = String::new();
    for (n, line) in t.buf.lines.iter().enumerate().take(to.line + 1).skip(from.line) {
        if n > from.line {
            out.push('\n');
        }
        let a = if n == from.line { from.index } else { 0 };
        let b = if n == to.line { to.index } else { usize::MAX };
        let mut hidden = false;
        for (i, c) in line.text().char_indices().filter(|(i, _)| (a..b).contains(i)) {
            match line
                .attrs_list()
                .get_span(i)
                .metadata
                .checked_sub(1)
                .and_then(|m| t.spans.get(m))
                .map(|s| s.visible(shown))
            {
                Some(Span::Spoiler) if !shown => {
                    if !hidden {
                        out.push_str("▒▒▒");
                    }
                    hidden = true;
                    continue;
                }
                Some(Span::Emoji(e)) => out.push_str(&format!(":{}:", e.name)),
                _ => out.push(c),
            }
            hidden = false;
        }
    }
    out
}

/// The parts of a line on screen between two places, as left edge and width.
pub fn marked(run: &cosmic_text::LayoutRun, from: cosmic_text::Cursor, to: cosmic_text::Cursor) -> Vec<(f32, f32)> {
    // `highlight` takes every other paragraph for selected.
    if (from.line..=to.line).contains(&run.line_i) {
        run.highlight(from, to).collect()
    } else {
        vec![]
    }
}

/// Where each marked span landed, as one rectangle per line it covers.
pub fn span_rects(t: &TextBlock, x: i32, y: i32) -> Vec<(usize, Rect)> {
    let mut out: Vec<(usize, Rect)> = Vec::new();
    if t.spans.is_empty() {
        return out;
    }
    for run in t.buf.layout_runs() {
        let first = out.len();
        for g in run.glyphs.iter().filter(|g| g.metadata > 0) {
            let r = Rect::new(x + g.x as i32, y + run.line_top as i32, g.w.ceil() as i32, run.line_height as i32);
            match out[first..].iter_mut().find(|o| o.0 == g.metadata - 1) {
                Some(o) => o.1 = o.1.union(&r),
                None => out.push((g.metadata - 1, r)),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_crosses_out_only_what_it_should() {
        let mut f = Fonts::new();
        let run = |s: &str, st| Run { text: s.into(), st, span: None };
        let runs = [run("one ", STRIKE), run("two", STRIKE | BOLD), run(" keep ", 0), run("three", STRIKE)];
        let look = Look {
            family: "",
            code: "",
            size: 16.0,
            line: 22.0,
            color: 0xffff_ffff,
            link: 0,
            mention: 0,
            code_color: 0,
            tint: [0; 4],
            emoji: 20.0,
            uni: 1.0,
        };
        let t = f.layout(&runs, &look, 900, &|_| (String::new(), None));
        let line = t.buf.layout_runs().next().unwrap();
        let found = stretches(&t.buf, &line, 1, &|_| true, false, |d| d.strikethrough);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].0 == 0.0 && found[0].1 < found[1].0);
    }

    #[test]
    fn leaving_the_font_picker_releases_preview_labels_and_files() {
        let mut fonts = Fonts::new();
        let initial = fonts.opened();
        let names: Vec<_> = fonts.families(false).take(4).map(str::to_owned).collect();
        fonts.previews(true);
        for name in names {
            fonts.width(&name, &name, 16., false);
        }
        fonts.previews(false);
        assert!(!fonts.previewing && fonts.labels.is_empty() && fonts.caps.is_empty());
        assert_eq!(fonts.opened(), initial);
        assert!(!fonts.can_label("Wingdings"));
    }

    fn show(s: &str) -> String {
        parse(s)
            .iter()
            .map(|b| {
                let runs: Vec<String> = b
                    .runs
                    .iter()
                    .map(|r| {
                        let sp = match &r.span {
                            None => String::new(),
                            Some(Span::Link(u)) => format!("@{u}"),
                            Some(Span::User(i)) => format!("@u{i}"),
                            Some(Span::Emoji(e)) => format!("@e{}", e.name),
                            Some(Span::Spoiler) => "@spoiler".into(),
                            Some(Span::Code) => "@code".into(),
                            Some(Span::Time(at, _)) => format!("@t{at}"),
                            Some(_) => "@other".into(),
                        };
                        format!("{}{}{sp}", r.text, if r.st > 0 { format!("/{}", r.st) } else { String::new() })
                    })
                    .collect();
                format!("{:?}[{}]", b.kind, runs.join("|"))
            })
            .collect()
    }

    #[test]
    fn capitals_stand_in_the_middle_in_every_font() {
        let mut f = Fonts::new();
        for theme in ["wired", "dusk", "page"] {
            let t = crate::theme::parse("x", &format!("base = \"{theme}\"")).unwrap();
            for (family, size, bold) in
                [(&t.fonts.ui, t.fonts.size, false), (&t.fonts.names, t.fonts.name_size, t.shape.bold_names)]
            {
                let (w, h) = (40, 40);
                let mut buf = vec![0; (w * h) as usize];
                let low = f.cap(family, size, bold) / 2;
                let mut cv = Canvas { buf: &mut buf, w, clip: Rect::new(0, 0, w, h) };
                f.text(&mut cv, "H", 10, 20, low, 30, family, size, bold, 0xffff_ffff, false);
                let lit: Vec<i32> = (0..h).filter(|y| (0..w).any(|x| buf[(y * w + x) as usize] & 0xff > 100)).collect();
                let (top, bottom) = (lit[0], lit[lit.len() - 1] + 1);
                assert!((top + bottom - 40).abs() <= 2, "{theme}, {family}: from {top} to {bottom}");
            }
        }
    }

    #[test]
    fn styles_nest_and_stay_literal_when_unclosed() {
        assert_eq!(show("a **b *c* d** e"), "Para[a |b /1|c/3| d/1| e]");
        assert_eq!(show("***x***"), "Para[x/3]");
        assert_eq!(show("2 * 3 ** 4"), "Para[2 * 3 ** 4]");
        assert_eq!(show("some_snake_case and _it_"), "Para[some_snake_case and |it/2]");
        assert_eq!(show(r"\*no\*"), "Para[*no*]");
        assert_eq!(show("||boo|| ~~x~~"), "Para[boo@spoiler| |x/4]");
    }

    #[test]
    fn spoilers_cover_links_mentions_and_pictures() {
        let s = "||<@12> <@&21> <#4> @everyone <:hi:9> [secret](https://a.b) <https://a.b>||";
        assert!(plain(&Display::default(), s, &|_| "name".into()).chars().all(|c| c == '▒'));
        let blocks = "||\n# Secret\n```rust\nlet answer = 42;\n```\n||";
        assert!(!plain(&Display::default(), blocks, &|_| String::new()).contains("42"));
        assert_eq!(parse(blocks)[1].kind, Kind::Code);
        let b = &parse(s)[0];
        let spans = || b.runs.iter().map(|r| r.span.as_ref().unwrap());
        assert!(spans().all(|s| s.visible(false) == &Span::Spoiler));
        assert!(spans().any(|s| matches!(s.visible(true), Span::User(12))));
        assert!(spans().any(|s| matches!(s.visible(true), Span::Emoji(_))));
        assert_eq!(spans().filter(|s| matches!(s.visible(true), Span::Link(_))).count(), 2);
    }

    #[test]
    fn copied_text_keeps_breaks_and_names_without_markers() {
        let s = "# A\n**Hi** <@12> <:nod:9> [here](https://a.b) ||secret||\n```py\nx\n  y\n```";
        let names = |_: &Span| "@Ada".to_string();
        assert_eq!(readable(&Display::default(), s, false, &names), "A\nHi @Ada :nod: here ▒▒▒\nx\n  y");
        assert_eq!(readable(&Display::default(), s, true, &names), "A\nHi @Ada :nod: here secret\nx\n  y");
        assert_eq!(plain(&Display::default(), s, &names), "A Hi @Ada :nod: here ▒▒▒ x   y");
    }

    #[test]
    fn tokens() {
        assert_eq!(show("<@12> <:hi:9> <a:yo:8>"), "Para[@u12| |@ehi| |@eyo]");
        assert_eq!(show("a < b > c <@x>"), "Para[a < b > c <@x>]");
        assert_eq!(show("(https://a.b/c_(d)), ok"), "Para[(|https://a.b/c_(d)@https://a.b/c_(d)|), ok]");
        assert_eq!(show("[t](<https://a.b/(c)>)!"), "Para[t@https://a.b/(c)|!]");
        assert_eq!(show("[t](https://a.b)"), "Para[t@https://a.b]");
        assert_eq!(show("[t](javascript:x)"), "Para[[t](javascript:x)]");
        assert_eq!(show("`a **b**` c"), "Para[a **b**/16@code| c]");
    }

    #[test]
    fn blocks() {
        assert_eq!(show("# T\nx\n> q1\n> q2"), "Head(1)[T/1]Para[x]Quote[q1|\n|q2]");
        assert_eq!(show("a```rust\nfn x\n```b"), "Para[a]Code[fn/16@other| x/16]Para[b]");
        assert_eq!(show("- a\n- b"), "Item(0)[• |a]Item(0)[• |b]");
        assert_eq!(show("```open"), "Para[```open]");
    }

    #[test]
    fn letters_that_no_font_has_are_not_searched_for() {
        let mut f = Fonts::new();
        let look = Look {
            family: "IBM Plex Mono",
            code: "IBM Plex Mono",
            size: 16.0,
            line: 22.0,
            color: 0,
            link: 0,
            mention: 0,
            code_color: 0,
            emoji: 1.4,
            uni: 1.2,
            tint: Default::default(),
        };
        let draw = |f: &mut Fonts, from: u32, to: u32| {
            let s: String = (from..to).filter_map(char::from_u32).collect();
            f.layout(&parse(&s)[0].runs, &look, 600, &|_| (String::new(), None));
        };
        // A few are searched for. What the fonts say about themselves fits with that.
        draw(&mut f, 0x5000, 0x5020);
        let found = f.gaps.clone();
        f.look();
        for c in 0x5000..0x5020 {
            assert_eq!(f.drawable[c as usize / 64] >> (c % 64) & 1 == 0, found.contains(&c), "{c:x}");
        }
        // Of these many are missing in most fonts, and that is known before.
        let mut f = Fonts::new();
        draw(&mut f, 0x5000, 0x5400);
        draw(&mut f, 0x17000, 0x17400);
        assert!(f.gaps.is_empty(), "{} were searched for", f.gaps.len());
    }

    #[test]
    fn hostile_input_neither_panics_nor_loops() {
        for s in [
            "",
            "`",
            "```",
            "``````",
            "é```",
            "<",
            "<@",
            "[](",
            "**",
            "****",
            "\\",
            "é*é_é~é|é",
            "> ",
            "#",
            "||||",
            "http://",
            "https://é",
        ] {
            parse(s);
            parse(&s.repeat(200));
        }
        parse(&"*a_".repeat(1300));
    }

    #[test]
    fn names_of_emoji_in_messages() {
        let say = |s: &str| plain(&Display::default(), s, &|_| String::new());
        assert_eq!(say("I :heart: it, :slight_smile:"), "I ❤\u{fe0f} it, 🙂");
        assert_eq!(
            say("a:heart:b `:heart:` \\:heart: :nope: 12:30:45 ::"),
            "a❤\u{fe0f}b :heart: :heart: :nope: 12:30:45 ::"
        );
        assert_eq!(say(":wave::skin-tone-3: :heart::skin-tone-9:"), "👋🏽 ❤\u{fe0f}:skin-tone-9:");
        assert_eq!(say("https://a.example/:heart:/b"), "https://a.example/:heart:/b");
        assert!(only_emoji(&parse(":heart: :+1:")));
        assert!(emoji_names().all(|(n, e)| split_emoji(e).iter().all(|p| p.1) && emoji_named(n) == Some(e)));
    }

    #[test]
    fn emoji_detection() {
        assert!(only_emoji(&parse("😀 ❤️ <:a:1>")));
        assert!(!only_emoji(&parse("ok 😀")));
        assert!(!only_emoji(&parse("12")));
        assert_eq!(split_emoji("a😀b→"), [("a", false), ("😀", true), ("b→", false)]);
        assert_eq!(split_emoji("1️⃣ 1"), [("1️⃣", true), (" 1", false)]);
    }
}
#[cfg(test)]
mod font_tests {
    use super::*;

    #[test]
    fn missing_fonts_have_a_stand_in() {
        let f = Fonts::new();
        let any = f.pristine.faces().next().expect("a font").families[0].0.clone();
        assert_eq!(f.pick(&format!("No Such Font, {any}")), any);
        assert_eq!(f.pick(&any.to_uppercase()), any);
        let has = |n: &str| f.pristine.faces().any(|x| x.families.iter().any(|y| y.0 == n));
        if has("DejaVu Sans Mono") {
            assert_eq!(f.pick("No Such Mono"), "DejaVu Sans Mono");
        }
        assert_eq!(f.pick(""), f.pick("No Such Font"));
    }

    #[test]
    fn a_character_without_a_font_is_searched_for_once() {
        let mut f = Fonts::new();
        f.width("\u{10fffd}", "IBM Plex Mono", 14.0, false);
        assert!(f.gaps.contains(&0x10fffd));
        f.trim();
        assert_eq!(f.opened(), 0);
        f.width("a \u{10fffd}", "IBM Plex Mono", 14.0, false);
        assert!(f.opened() < 12, "opened {}", f.opened());
    }

    #[test]
    fn a_rare_symbol_leaves_few_fonts_open() {
        let mut f = Fonts::new();
        for s in ["➤ staff", "・news", "⚙ setup", "᭡", "𝕬", "⛧", "⟡ x", "ꕤ", "𓆩♡𓆪", "\u{10fffd}"]
        {
            for bold in [false, true] {
                let draw = |f: &mut Fonts| {
                    let t = f.shape_label(s, "IBM Plex Mono", 14.0, bold, 300, false);
                    let g = t.buf.layout_runs().next().unwrap().glyphs[0].clone();
                    let name = f.fs.db().face(g.font_id).unwrap().post_script_name.clone();
                    (name, g.glyph_id, g.w)
                };
                let first = draw(&mut f);
                assert!(f.opened() <= f.few(), "{s} {bold} left {} open", f.opened());
                f.trim();
                let again = draw(&mut f);
                assert!(f.opened() <= f.few(), "{s} {bold} opened {}", f.opened());
                // What no font has is a box from then on.
                assert!(first == again || first.1 == 0, "{s} {bold}: {first:?} {again:?}");
            }
        }
        assert!(f.met.len() <= 20, "each is remembered once: {:?}", f.met);
    }

    #[test]
    fn cjk_uses_an_installed_font() {
        let mut f = Fonts::new();
        if f.fs.db().faces().any(|x| x.families.iter().any(|(n, _)| n.starts_with("Noto Sans JP"))) {
            f.width("日本語も中文", "IBM Plex Mono", 14.0, false);
            assert!(f.opened() < 12, "opened {}", f.opened());
        }
    }

    fn block(f: &mut Fonts, s: &str) -> TextBlock {
        let color = Color::default();
        let look = Look {
            family: "IBM Plex Mono",
            code: "IBM Plex Mono",
            size: 14.0,
            line: 20.0,
            color,
            link: color,
            mention: color,
            code_color: color,
            emoji: 20.0,
            uni: 1.0,
            tint: [color; 4],
        };
        f.layout(&[Run { text: s.into(), st: 0, span: None }], &look, 300, &|_| Default::default())
    }

    #[test]
    fn a_name_is_one_line_and_reads_from_its_beginning() {
        let mut f = Fonts::new();
        for s in ["Mira x", "Mira\u{2029}x", "Mira\u{2028}x", "Mira\u{85}x", "Mira\rx", "Mira\nx", "Mira\u{b}x"] {
            let t = f.shape_label(s, "IBM Plex Mono", 15.0, false, 300, false);
            assert_eq!((t.buf.lines.len(), t.h), (1, 20), "{s:?}");
        }
        let t = f.shape_label("photo\u{202e}gnp.exe", "IBM Plex Mono", 15.0, false, 300, false);
        assert_eq!(t.buf.lines[0].text(), "photognp.exe");
        let b = block(&mut f, "\u{202e}https://evil.example/moc.knab//:sptth");
        let run = b.buf.layout_runs().next().unwrap();
        assert!(run.glyphs.windows(2).all(|g| g[0].x < g[1].x && g[0].start < g[1].start));
    }

    #[test]
    fn cached_labels_draw_the_same_pixels_as_their_layout() {
        let mut f = Fonts::new();
        for s in ["Mira", "مرحبا", "long channel name to shorten", "A mixed label 123"] {
            let t = f.shape_label(s, "Noto Sans", 15.0, false, 90, false);
            let mut pixels = [0; 120 * 40];
            let mut cv = Canvas { buf: &mut pixels, w: 120, clip: Rect::new(0, 0, 120, 40) };
            f.draw(&mut cv, &t.buf, 13, 7, 0xffffffff, &|_| true);
            let expected = cv.buf.to_vec();
            cv.buf.fill(0);
            let k = f.label(s, "Noto Sans", 15.0, false, 90, false);
            f.labels[&k].draw(&mut f.fs, &mut f.cache, &mut cv, 13, 7, 0xffffffff);
            assert!(cv.buf == expected, "{s}");
        }
    }

    #[test]
    fn right_to_left_names_stay_in_their_measured_space() {
        let mut f = Fonts::new();
        let b = f.shape_label("مرحبا", "Noto Sans", 16.0, false, 300, false);
        let run = b.buf.layout_runs().next().unwrap();
        assert!(run.rtl);
        assert!(run.glyphs.iter().all(|g| g.x + g.w <= b.w as f32 + 1.0));
    }

    #[test]
    fn selecting_in_one_paragraph_leaves_the_others_alone() {
        use cosmic_text::Cursor;
        let long = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen";
        let b = block(&mut Fonts::new(), &[long; 5].join("\n"));
        let lines = |from, to| {
            let mut v: Vec<usize> =
                b.buf.layout_runs().filter(|r| !marked(r, from, to).is_empty()).map(|r| r.line_i).collect();
            v.dedup();
            v
        };
        assert!(b.buf.layout_runs().filter(|r| r.line_i == 2).count() > 1, "it has to wrap");
        assert_eq!(lines(Cursor::new(2, 4), Cursor::new(2, 9)), [2]);
        assert_eq!(lines(Cursor::new(1, 4), Cursor::new(3, 9)), [1, 2, 3]);
        assert!(lines(Cursor::new(1, 4), Cursor::new(1, 4)).is_empty());
    }

    #[test]
    fn moving_right_never_jumps_in_a_long_text() {
        let long = "Wind is picking up, so I tied the mast down twice; it holds. ".repeat(12);
        let b = block(&mut Fonts::new(), &format!("{long}\n{long}"));
        for r in b.buf.layout_runs() {
            let (first, last) = (r.glyphs.first().map_or(0, |g| g.start), r.glyphs.last().map_or(0, |g| g.end));
            let mut was = first;
            for x in -20..330 {
                let c = b.buf.hit(x as f32, r.line_top + 5.0).expect("a place");
                assert_eq!(c.line, r.line_i);
                assert!(
                    (first..=last).contains(&c.index) && (was..=was + 2).contains(&c.index) || x > 290,
                    "{x}: {was} to {c:?}"
                );
                was = c.index;
            }
        }
    }

    #[test]
    fn an_emoji_is_drawn_in_colour() {
        let mut f = Fonts::new();
        let clip = Rect::new(0, 0, 60, 60);
        let mut buf = vec![0xff00_0000; 60 * 60];
        f.text(
            &mut Canvas { buf: &mut buf, w: 60, clip },
            "🎉",
            4,
            30,
            0,
            50,
            "Noto Sans",
            32.0,
            false,
            0xffff_ffff,
            false,
        );
        let coloured = buf.iter().filter(|p| (*p >> 16 & 255).abs_diff(*p & 255) > 40).count();
        assert!(coloured > 50, "{coloured} pixels");
    }

    #[test]
    fn the_emoji_font_stays_in_the_program_even_if_installed_too() {
        let mut db = fontdb::Database::new();
        db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(EMOJI)));
        own_emoji(&mut db);
        assert_eq!(db.faces().count(), 1);
        let id = db.faces().next().unwrap().id;
        let mut fs = Fonts::system("en", &db, None, &[]);
        let font = fs.get_font(id, Weight::NORMAL).unwrap();
        assert!(std::ptr::eq(font.data(), EMOJI));
    }

    #[test]
    fn every_emoji_is_one_picture_of_our_own_font() {
        let mut f = Fonts::new();
        let ours = f.fs.db().faces().find(|x| x.families[0].0 == EMOJI_FONT).expect("it is in the program").id;
        let all =
            emojis::iter().filter(|e| has_picture(e)).flat_map(|e| e.skin_tones().map_or(vec![e], Iterator::collect));
        let mut bad = vec![];
        // Bold ones too: letter fonts in that weight often have some in black and white.
        for (e, bold) in all.flat_map(|e| [(e, false), (e, true)]) {
            let t = f.shape_label(e.as_str(), "Noto Sans", 20.0, bold, 4000, false);
            let glyphs: Vec<_> = t.buf.layout_runs().flat_map(|r| r.glyphs.iter()).filter(|g| g.w > 0.0).collect();
            if glyphs.len() != 1 || glyphs[0].font_id != ours || glyphs[0].glyph_id == 0 {
                bad.push(format!("{} {}", e.as_str(), e.name()));
            }
        }
        assert!(bad.is_empty(), "{} are not: {bad:?}", bad.len());
    }

    #[test]
    fn emoji_in_bold_and_italic_text_look_like_the_others() {
        let mut f = Fonts::new();
        let mut key = |st, span| {
            let c = Color::default();
            let look = Look {
                family: "Noto Sans",
                code: "Noto Sans",
                size: 14.0,
                line: 20.0,
                color: c,
                link: c,
                mention: c,
                code_color: c,
                emoji: 20.0,
                uni: 1.0,
                tint: [c; 4],
            };
            let text = match &span {
                Some(Span::User(_)) => String::new(),
                Some(Span::Link(url)) => url.clone(),
                _ => "😂".into(),
            };
            let t = f.layout(&[Run { text, st, span }], &look, 300, &|_| ("😂".into(), None));
            let run = t.buf.layout_runs().next().unwrap();
            run.glyphs[0].physical((0.0, 0.0), 1.0).cache_key
        };
        let plain = key(0, None);
        assert_eq!([BOLD, ITALIC, BOLD | ITALIC].map(|st| key(st, None)), [plain; 3]);
        assert_eq!(key(BOLD, Some(Span::User(1))), plain);
        assert_eq!(key(ITALIC, Some(Span::Link("https://example.org".into()))), plain);
    }

    #[test]
    fn a_digit_is_only_an_emoji_as_a_whole_key() {
        assert_eq!(split_emoji("1\u{fe0f}\u{20e3}2\u{20e3}"), [("1\u{fe0f}\u{20e3}2\u{20e3}", true)]);
        // An empty picture would stand for a digit without its key.
        let stray = split_emoji("Step 1\u{fe0f} of #\u{fe0f}");
        assert!(stray.iter().all(|(t, e)| !e || *t == "\u{fe0f}"), "{stray:?}");
        assert_eq!(split_emoji("©\u{fe0f}"), [("©\u{fe0f}", true)]);
    }

    #[test]
    fn the_edge_of_an_emoji_is_not_dark_on_white() {
        let mut f = Fonts::new();
        let mut buf = vec![0xffff_ffff; 60 * 60];
        let mut cv = Canvas { buf: &mut buf, w: 60, clip: Rect::new(0, 0, 60, 60) };
        // It is yellow all over, so nothing may be darker than that in red.
        f.text(&mut cv, "⭐", 4, 30, 0, 50, "Noto Sans", 32.0, false, 0, false);
        let darkest = buf.iter().map(|p| *p >> 16 & 255).min().unwrap();
        assert!(buf.iter().any(|p| *p & 255 < 90), "it is there");
        assert!(darkest > 240, "{darkest}");
    }

    #[test]
    fn names_that_are_almost_alike_keep_their_own_label() {
        let mut seen = HashSet::new();
        for a in 'a'..='z' {
            for b in 'a'..='z' {
                let s = format!("general{a}{b}chat");
                assert!(seen.insert(Fonts::label_key(&s, "Inter", 14., false, 200, false)), "{s}");
            }
        }
    }
}
