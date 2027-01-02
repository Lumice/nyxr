//! Keep mentions, code and other things that must come back unchanged here.
use crate::app::App;
use crate::compose::Chip;
use crate::model::Message;
use crate::text::{self, Kind, Span};
use std::ops::Range;

// One private-use character per part. Reject missing or repeated ones.
const FIRST: u32 = 0xe000;
const LAST: u32 = 0xf8ff;

#[derive(Default)]
pub(crate) struct Words {
    pub query: String,
    kept: Vec<(String, Vec<Chip>)>,
}

impl Words {
    fn keep(&mut self, text: String, chips: Vec<Chip>) -> Option<()> {
        let n = FIRST + self.kept.len() as u32;
        if n > LAST {
            return None;
        }
        self.query.push(char::from_u32(n)?);
        self.kept.push((text, chips));
        Some(())
    }

    fn plain(&mut self, text: &str) -> Option<()> {
        if text.chars().any(|c| (FIRST..=LAST).contains(&(c as u32))) {
            return None;
        }
        for (part, emoji) in text::split_emoji(text) {
            if emoji {
                self.keep(part.into(), vec![])?;
            } else {
                self.query.push_str(part);
            }
        }
        Some(())
    }

    pub fn for_browser(&self) -> String {
        self.query.replace(|c: char| (FIRST..=LAST).contains(&(c as u32)), " ")
    }

    pub fn restore(self, reply: &str) -> Option<(String, Vec<Chip>)> {
        let mut text = String::new();
        let mut picked = Vec::new();
        let mut kept: Vec<_> = self.kept.into_iter().map(Some).collect();
        for c in reply.chars() {
            if (FIRST..=LAST).contains(&(c as u32)) {
                let (part, chips) = kept.get_mut((c as u32 - FIRST) as usize)?.take()?;
                picked.extend(chips.into_iter().map(|chip| Chip { at: text.len() + chip.at, ..chip }));
                text.push_str(&part);
            } else {
                text.push(c);
            }
        }
        kept.iter().all(Option::is_none).then_some((text, picked))
    }

    pub fn message(a: &App, m: &Message) -> Option<Self> {
        let mut words = Self::default();
        let shown = a.revealed.contains(&m.id);
        let mut left = super::LIMIT;
        // Each forward is drawn separately. Markup cannot run into the next one.
        for src in std::iter::once(&m.content).chain(m.message_snapshots.iter().map(|s| &s.content)) {
            left = left.checked_sub(src.chars().count())?;
            for b in text::parse_with(&a.cfg.display, &a.veil(src)) {
                if !words.query.is_empty() {
                    words.query.push('\n');
                }
                if b.kind == Kind::Code {
                    let hidden = !shown
                        && b.runs.iter().any(|r| r.span.as_ref().is_some_and(|s| s.visible(false) == &Span::Spoiler));
                    let code: String = b.runs.into_iter().map(|r| r.text).collect();
                    words.keep(if hidden { "▒▒▒".into() } else { format!("```\n{code}\n```") }, vec![])?;
                    continue;
                }
                for r in b.runs {
                    let span = r.span.as_ref().map(|s| s.visible(shown));
                    let keep = match span {
                        Some(Span::Spoiler) if !shown => "▒▒▒".into(),
                        Some(Span::User(id)) => format!("<@{id}>"),
                        Some(Span::Channel(id)) => format!("<#{id}>"),
                        Some(Span::Role(id)) => format!("<@&{id}>"),
                        Some(Span::Emoji(e)) => crate::app::emoji_token(e),
                        Some(Span::Link(_) | Span::Everyone | Span::Time(..)) => r.text,
                        _ if r.st & text::CODE != 0 => format!("`{}`", r.text),
                        _ => {
                            words.plain(&r.text)?;
                            continue;
                        }
                    };
                    words.keep(keep, vec![])?;
                }
            }
        }
        words.query.chars().any(char::is_alphabetic).then_some(words)
    }

    /// Keep the exact spelling and chip positions of protected parts of a draft.
    pub fn draft(a: &App) -> Option<Self> {
        let text = &a.ed_text;
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for chip in &a.picked {
            let range = chip.at..chip.at.checked_add(chip.text.len())?;
            if text.get(range.clone())? != chip.text {
                return None;
            }
            ranges.push(range);
        }
        // A spoiler can start in a link or run over several lines.
        let mut bars = text.match_indices("||").map(|(i, _)| i);
        if let Some(first) = bars.next() {
            let mut end = text.len();
            let mut closed = false;
            for at in bars {
                closed = !closed;
                end = at + 2;
            }
            ranges.push(first..if closed { end } else { text.len() });
        }
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            let n = if rest.starts_with('`') {
                let n = rest.len() - rest.trim_start_matches('`').len();
                rest[n..].find(&rest[..n]).map_or(rest.len(), |i| i + 2 * n)
            } else if rest.starts_with('<') {
                text::angle(&a.cfg.display, rest).map_or(0, |t| t.0)
            } else if rest.starts_with(':') {
                text::shortcode(rest).map_or(0, |(_, n)| n)
            } else if rest.starts_with(['@', '#'])
                || ["https://", "http://", "fluxer:/"].iter().any(|s| rest.starts_with(s))
            {
                rest.find(char::is_whitespace).unwrap_or(rest.len())
            } else {
                0
            };
            if n == 0 {
                at += rest.chars().next()?.len_utf8();
            } else {
                ranges.push(at..at + n);
                at += n;
            }
        }
        ranges.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for r in ranges {
            if let Some(last) = merged.last_mut().filter(|l| l.end > r.start) {
                last.end = last.end.max(r.end);
            } else {
                merged.push(r);
            }
        }
        let mut words = Self::default();
        let mut at = 0;
        for r in merged {
            words.plain(&text[at..r.start])?;
            let chips = a
                .picked
                .iter()
                .filter(|c| r.contains(&c.at))
                .map(|c| Chip { at: c.at - r.start, ..c.clone() })
                .collect();
            at = r.end;
            words.keep(text[r].into(), chips)?;
        }
        words.plain(&text[at..])?;
        words.query.chars().any(char::is_alphabetic).then_some(words)
    }
}
