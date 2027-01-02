//! Mentions and emoji in the message box. Each looks as it will in the chat and counts as
//! one letter. The text holds what is seen, such as "@Mira", and a chip says what it means
//! to Fluxer and what was typed for it, which Backspace brings back.

use crate::app::{App, Data, Edited, KeyIn, K};
use crate::canvas::{Canvas, Rect};
use crate::format::cursor;
use crate::images::ImgReq;
use crate::model::{Emoji, Id};
use crate::text::{self, Dress, Span};
use cosmic_text::{Cursor, Edit, Selection};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Means {
    User(Id),
    Role(Id),
    Channel(Id),
    /// The ID, and whether it moves. Its name is what is seen.
    Emoji(Id, bool),
    /// Fluxer understands it as it is seen: everyone, here and ordinary emoji.
    Itself,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chip {
    /// Where it begins in the text.
    pub at: usize,
    pub text: String,
    pub means: Means,
    /// What was typed for it. Nothing for one that was clicked, which goes at once.
    #[serde(default)]
    pub was: String,
}

/// Something that was typed and can become a chip.
#[derive(Debug, PartialEq)]
struct Find {
    range: Range<usize>,
    text: String,
    means: Means,
}

impl Chip {
    pub fn new(at: usize, text: impl Into<String>, means: Means) -> Self {
        Self { at, text: text.into(), means, was: String::new() }
    }

    fn end(&self) -> usize {
        self.at + self.text.len()
    }

    /// What Fluxer is sent for it.
    fn token(&self) -> String {
        match &self.means {
            Means::User(id) => format!("<@{id}>"),
            Means::Role(id) => format!("<@&{id}>"),
            Means::Channel(id) => format!("<#{id}>"),
            Means::Emoji(id, moves) => {
                format!("<{}{}{id}>", if *moves { "a" } else { "" }, self.text)
            }
            Means::Itself => self.text.clone(),
        }
    }

    fn mention(&self) -> bool {
        !self.text.starts_with(':') && (self.means != Means::Itself || self.text.starts_with('@'))
    }

    fn fits(&self, text: &str) -> bool {
        text.get(self.at..self.end()) == Some(&self.text)
    }
}

/// The text between two places, with what each chip there means.
fn spelled(text: &str, chips: &[Chip], part: Range<usize>, picture: bool) -> String {
    let (mut out, mut at) = (String::new(), part.start);
    for c in chips.iter().filter(|c| c.fits(text) && c.at >= part.start && c.end() <= part.end) {
        // A copied `:name:` is understood anywhere, its ID isn't.
        if c.at >= at && (picture || !matches!(c.means, Means::Emoji(..))) {
            out += &text[at..c.at];
            out += &c.token();
            at = c.end();
        }
    }
    out + &text[at..part.end]
}

/// Moves the chips along after an edit that left the cursor at `cursor`, and leaves out
/// those it changed. Gives the part of the new text that wasn't there before.
fn follow(chips: &mut Vec<Chip>, old: &str, new: &str, cursor: usize) -> Range<usize> {
    let same = |a: &str, b: &str| {
        a.chars().rev().zip(b.chars().rev()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum::<usize>()
    };
    let tail = new.get(cursor..).filter(|t| old.ends_with(t)).map_or_else(|| same(old, new), str::len);
    let (a, b) = (&old[..old.len() - tail], &new[..new.len() - tail]);
    let head: usize = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let mut from = head;
    chips.retain_mut(|c| {
        if c.end() <= head {
            return true;
        }
        if c.at >= a.len() {
            c.at = c.at - a.len() + b.len();
            return true;
        }
        // Still there after something was put around it, such as stars.
        let Some(i) = b.get(from..).and_then(|s| s.find(&c.text)) else { return false };
        c.at = from + i;
        from = c.end();
        true
    });
    head..b.len()
}

impl Data {
    /// What someone's full username, or a username only one person here has, stands for.
    fn person_here(&self, chan: Id, name: &str, recent: &[Id]) -> Option<Id> {
        let guild = self.channels.get(&chan).map_or(0, |c| c.guild_id);
        let (name, tag) = name.split_once('#').map_or((name, None), |(n, t)| (n, t.parse::<Id>().ok()));
        let fits = |id: &Id| {
            self.users.get(id).is_some_and(|u| u.username.eq_ignore_ascii_case(name) && tag.is_none_or(|t| t == u.tag))
        };
        let here: Vec<Id> = match self.guild(guild) {
            Some(g) => g.members.keys().copied().filter(fits).collect(),
            None => self.channels.get(&chan)?.recipients.iter().map(|u| u.id).filter(fits).collect(),
        };
        match here[..] {
            [] => None,
            [one] => Some(one),
            // Whoever is in the conversation is meant.
            _ => recent.iter().copied().find(|u| here.contains(u)),
        }
    }

    fn sign(&self, span: &Span, guild: Id) -> Option<(String, Means)> {
        let means = match span {
            Span::User(u) if self.users.contains_key(u) => Means::User(*u),
            Span::Role(r) if self.guild(guild)?.roles.contains_key(r) => Means::Role(*r),
            Span::Channel(c) if self.channels.contains_key(c) => Means::Channel(*c),
            Span::Emoji(e) => return Some((format!(":{}:", e.name), Means::Emoji(e.id, e.animated))),
            _ => return None,
        };
        Some((self.mention(span, guild).0, means))
    }
}

/// How long a name after "@" can be, with its digits.
fn name_len(s: &str) -> usize {
    let n = s.find(|c: char| !(c.is_alphanumeric() || "_.-".contains(c))).unwrap_or(s.len());
    let digits = s[n..].strip_prefix('#').map_or(0, |t| t.bytes().take_while(u8::is_ascii_digit).count());
    if digits > 0 {
        n + 1 + digits
    } else {
        n
    }
}

impl App {
    /// Where the cursor or another place is, counted from the start of the text.
    pub(crate) fn offset(&self, c: Cursor) -> usize {
        self.ed.with_buffer(|b| c.index + b.lines.iter().take(c.line).map(|l| l.text().len() + 1).sum::<usize>())
    }

    /// Who wrote or was answered here last, the latest first.
    pub(crate) fn talkers(&self) -> Vec<Id> {
        let mut out = Vec::new();
        for m in self.logs.get(&self.chan).into_iter().flat_map(|l| l.msgs.iter().rev()).take(100) {
            if m.webhook_id == 0 && !out.contains(&m.author.id) {
                out.push(m.author.id);
            }
        }
        out
    }

    /// What can become a chip in `text`, where that touches `part`. With `only`, just
    /// what is in that list. What it might be once more is known goes into `wait`.
    fn finds(&self, text: &str, part: Range<usize>, only: Option<&[String]>, wait: &mut Vec<String>) -> Vec<Find> {
        let guild = self.guild_of(self.chan);
        let start = text.trim_start();
        // A reaction and a command have rules of their own for what follows.
        let (reaction, command) = (start.starts_with("+:"), start.starts_with('/'));
        let mut recent = None;
        let (mut out, mut i, mut prev, mut code) = (Vec::new(), 0, ' ', false);
        while let Some(c) = text[i..].chars().next() {
            if let Some(chip) = self.picked.iter().find(|p| p.at == i && p.fits(text)) {
                (i, prev) = (chip.end(), ' ');
                continue;
            }
            code ^= c == '`';
            let rest = &text[i..];
            let mut n = 0;
            let touches = |n: usize| i + n > part.start && i < part.end;
            let wanted = |s: &str| only.is_none_or(|o| o.iter().any(|w| w == s));
            match c {
                '<' if !code => {
                    if let Some((len, _, span)) = text::angle(&Default::default(), rest) {
                        n = len;
                        let raw = &rest[..n];
                        if touches(n) && wanted(raw) {
                            if let Some((text, means)) = self.d.sign(&span, guild) {
                                out.push(Find { range: i..i + n, text, means });
                            } else if matches!(span, Span::User(_)) {
                                wait.push(raw.into());
                            }
                        }
                    }
                }
                ':' if !code && !reaction && !prev.is_alphanumeric() && prev != '/' => {
                    let name = rest[1..].split(':').next().unwrap_or("");
                    let ok = name.len() > 1 && rest[1 + name.len()..].starts_with(':');
                    if ok && name.chars().all(|c| c.is_alphanumeric() || "_+-".contains(c)) {
                        let found = match self.d.emoji_for(name, self.chan) {
                            Some(e) => Some((format!(":{}:", e.name), Means::Emoji(e.id, e.animated))),
                            None => text::emoji_named(name).map(|e| (self.d.prefs.toned(e).into(), Means::Itself)),
                        };
                        if let Some((text, means)) = found {
                            n = name.len() + 2;
                            if touches(n) && wanted(&rest[..n]) {
                                out.push(Find { range: i..i + n, text, means });
                            }
                        }
                    }
                }
                '@' if !code && !command && !prev.is_alphanumeric() && !matches!(prev, '<' | '/') => {
                    let len = name_len(&rest[1..]);
                    // Only once the name is finished, or "@ann" could never become "@anna".
                    let after = rest[1 + len..].chars().next();
                    let done = after.is_some_and(|c| c.is_whitespace() || ",!?;:)".contains(c));
                    let end = i + 1 + len;
                    if len > 0 && done && (only.is_some() || end < part.end && end >= part.start) {
                        let name = rest[1..=len].trim_end_matches(['.', '-']);
                        let raw = &rest[..=name.len()];
                        n = raw.len();
                        if wanted(raw) && !self.spurned.iter().any(|s| s == raw) {
                            let recent = recent.get_or_insert_with(|| self.talkers());
                            if let Some((text, means)) = self.called(name, recent) {
                                out.push(Find { range: i..i + n, text, means });
                            } else if guild != 0 && raw != "@silent" {
                                wait.push(raw.into());
                            }
                        }
                    }
                }
                _ => {}
            }
            if n > 0 {
                (i, prev) = (i + n, ' ');
            } else {
                (i, prev) = (i + c.len_utf8(), c);
            }
        }
        out
    }

    /// Whom or what a name after "@" stands for.
    fn called(&self, name: &str, recent: &[Id]) -> Option<(String, Means)> {
        let guild = self.guild_of(self.chan);
        let groups = self.d.group_mentions(self.chan, &name.to_lowercase());
        if matches!(name, "everyone" | "here") {
            return groups.iter().any(|g| g.label[1..] == *name).then(|| (format!("@{name}"), Means::Itself));
        }
        if let Some(id) = self.d.person_here(self.chan, name, recent) {
            return self.d.sign(&Span::User(id), guild);
        }
        let role = groups.into_iter().find(|g| g.label[1..].eq_ignore_ascii_case(name))?;
        Some((role.label, role.means?))
    }

    /// Puts `text` in place of a part of what is written. The cursor stays where it was.
    fn swap(&mut self, part: Range<usize>, text: &str) {
        let old = self.ed_string();
        let moved = |at: usize| match at {
            _ if at <= part.start => at,
            _ if at >= part.end => at - part.len() + text.len(),
            _ => part.start + text.len(),
        };
        let at = moved(self.offset(self.ed.cursor()));
        let from = match self.ed.selection() {
            Selection::Normal(c) => Some(moved(self.offset(c))),
            _ => None,
        };
        let (a, b) = (cursor(&old, part.start), cursor(&old, part.end));
        self.ed.set_selection(Selection::None);
        self.ed.delete_range(a, b);
        self.ed.set_cursor(a);
        self.ed.insert_string(text, None);
        let new = self.ed_string();
        self.ed.set_cursor(cursor(&new, at));
        self.ed.set_selection(from.map_or(Selection::None, |f| Selection::Normal(cursor(&new, f))));
        self.picked.retain_mut(|c| {
            let gone = c.at < part.end && c.end() > part.start;
            if c.at >= part.end {
                c.at = c.at - part.len() + text.len();
            }
            !gone
        });
        self.ed_text = new;
    }

    /// Turns what was found into chips.
    fn adopt(&mut self, finds: Vec<Find>) -> bool {
        let any = !finds.is_empty();
        // From the end, so that the places of the others stay right.
        for f in finds.into_iter().rev() {
            let was = self.ed_text[f.range.clone()].to_string();
            let at = f.range.start;
            self.swap(f.range, &f.text);
            self.picked.push(Chip { at, text: f.text, means: f.means, was });
        }
        self.picked.sort_by_key(|c| c.at);
        any
    }

    /// After every edit: the chips move along, and what was just finished becomes one.
    pub(crate) fn chips_edited(&mut self) {
        let new = self.ed_string();
        let old = std::mem::replace(&mut self.ed_text, new);
        let at = self.offset(self.ed.cursor());
        let part = follow(&mut self.picked, &old, &self.ed_text, at);
        let text = std::mem::take(&mut self.ed_text);
        self.spurned.retain(|s| text.contains(s));
        let mut wait = Vec::new();
        let finds = if std::mem::take(&mut self.plainly) { vec![] } else { self.finds(&text, part, None, &mut wait) };
        self.ed_text = text;
        if !finds.is_empty() {
            // Undo brings back what was typed.
            self.checkpoint();
        }
        self.adopt(finds);
        self.await_names(wait);
    }

    pub(crate) fn await_names(&mut self, wait: Vec<String>) {
        let guild = self.guild_of(self.chan);
        for w in wait {
            match crate::named::named(&w).next() {
                Some(id) => {
                    self.ask.want(guild, id);
                    self.look_up([id]);
                }
                None => self.ask_for_names(guild, &w[1..].split('#').next().unwrap_or_default().to_lowercase()),
            }
            if !self.awaited.contains(&w) {
                self.awaited.push(w);
            }
        }
    }

    /// Somebody became known, who may be the one that was typed.
    pub(crate) fn settle(&mut self) {
        if self.awaited.is_empty() {
            return;
        }
        let awaited = std::mem::take(&mut self.awaited);
        let text = self.ed_text.clone();
        let mut wait = Vec::new();
        let finds = self.finds(&text, 0..text.len(), Some(&awaited), &mut wait);
        self.awaited = wait;
        let nobody = |w: &String| crate::named::named(w).next().is_some_and(|u| self.d.nobody.contains(&u));
        let gone: Vec<bool> = self.awaited.iter().map(nobody).collect();
        let mut gone = gone.into_iter();
        self.awaited.retain(|_| !gone.next().unwrap_or(false));
        if self.adopt(finds) {
            self.dress_chips();
            self.ed_count = self.message_count();
            if self.comp.is_some() {
                self.complete();
            }
            self.all();
        }
    }

    /// An old message as it is edited: names and emoji in place of their IDs.
    pub(crate) fn chipped(&mut self, raw: &str) -> (String, Vec<Chip>, Vec<String>) {
        let (aside, mut wait) = (std::mem::take(&mut self.picked), Vec::new());
        // Its names stay as they are written: they were no mentions when it was sent.
        let tokens: Vec<String> =
            raw.match_indices('<').filter_map(|(i, _)| Some(raw[i..=i + raw[i..].find('>')?].to_string())).collect();
        let finds = self.finds(raw, 0..raw.len(), Some(&tokens), &mut wait);
        self.picked = aside;
        let (mut text, mut chips, mut at) = (String::new(), Vec::new(), 0);
        for f in finds {
            text += &raw[at..f.range.start];
            chips.push(Chip::new(text.len(), f.text.clone(), f.means));
            text += &f.text;
            at = f.range.end;
        }
        (text + &raw[at..], chips, wait)
    }

    /// Chips from before their places were kept: every place with that name is one.
    pub(super) fn chips_of(&self, text: &str, chan: Id, picked: &[(String, Id)]) -> Vec<Chip> {
        let roles = self.d.guild(self.guild_of(chan)).map(|g| &g.roles);
        let mut out: Vec<Chip> = Vec::new();
        for (name, id) in picked.iter().filter(|p| !p.0.is_empty()) {
            let means = match () {
                _ if name.starts_with('#') => Means::Channel(*id),
                _ if roles.is_some_and(|r| r.contains_key(id)) => Means::Role(*id),
                _ => Means::User(*id),
            };
            for (at, _) in text.match_indices(name.as_str()) {
                if !out.iter().any(|c| c.at < at + name.len() && at < c.end()) {
                    out.push(Chip::new(at, name.clone(), means.clone()));
                }
            }
        }
        out.sort_by_key(|c| c.at);
        out
    }

    /// Writes a chip at the cursor, in place of `typed` bytes before it.
    pub(crate) fn put_chip(&mut self, typed: usize, text: &str, means: Means) {
        self.checkpoint();
        self.ed.delete_selection();
        self.sync_chips();
        let end = self.offset(self.ed.cursor());
        let at = end - typed.min(end);
        let was = self.ed_text[at..end].to_string();
        self.swap(at..end, &format!("{text} "));
        let after = at + text.len() + 1;
        self.ed.set_cursor(cursor(&self.ed_text, after));
        self.picked.push(Chip { at, text: text.into(), means, was });
        self.picked.sort_by_key(|c| c.at);
        self.edited();
    }

    /// Finds what was mentioned again in a text that says the same in other words.
    pub(crate) fn keep_chips(&mut self, chips: Vec<Chip>) {
        self.picked.clear();
        for c in chips {
            let taken = |at: usize, p: &[Chip]| p.iter().any(|o| at < o.end() && o.at < at + c.text.len());
            let at = self.ed_text.match_indices(&c.text).map(|f| f.0).find(|at| !taken(*at, &self.picked));
            if let Some(at) = at {
                self.picked.push(Chip { at, ..c });
            }
        }
        self.picked.sort_by_key(|c| c.at);
        self.dress_chips();
    }

    fn sync_chips(&mut self) {
        let new = self.ed_string();
        let old = std::mem::replace(&mut self.ed_text, new);
        let at = self.offset(self.ed.cursor());
        follow(&mut self.picked, &old, &self.ed_text, at);
    }

    /// Backspace after a chip, or Delete before one, takes all of it. What was typed for
    /// it comes back.
    fn chip_key(&mut self, e: &KeyIn) -> bool {
        if self.ed.selection_bounds().is_some_and(|(a, b)| a != b) {
            return false;
        }
        let at = self.offset(self.ed.cursor());
        let chip = self.picked.iter().position(|c| match e.k {
            K::Back => c.end() == at,
            K::Del => c.at == at,
            _ => false,
        });
        let Some(chip) = chip.filter(|i| self.picked[*i].fits(&self.ed_text)) else { return false };
        self.checkpoint();
        let c = self.picked.remove(chip);
        let was = if e.k == K::Back && !e.ctrl { c.was.as_str() } else { "" };
        self.swap(c.at..c.end(), was);
        self.ed.set_cursor(cursor(&self.ed_text, c.at + was.len()));
        self.ed.set_selection(Selection::None);
        if was.starts_with('@') {
            self.spurned.push(was.into());
        }
        self.plainly = true;
        true
    }

    /// A key in the message box, where chips are concerned.
    pub(super) fn chips_key(&mut self, e: &KeyIn, other: impl FnOnce(&mut Self) -> Edited) -> Edited {
        if matches!(e.k, K::Back | K::Del) && self.chip_key(e) {
            return Edited::Changed(None);
        }
        let copied = self.ed.selection_bounds().filter(|_| e.ctrl && e.k == K::Char).map(|(a, b)| {
            let part = self.offset(a)..self.offset(b);
            spelled(&self.ed_text, &self.picked, part, false)
        });
        match (other(self), copied) {
            (Edited::Moved, _) => {
                let right = match e.k {
                    K::Left => Some(false),
                    K::Right => Some(true),
                    _ => None,
                };
                self.snap(right);
                Edited::Moved
            }
            (Edited::Copied(_), Some(t)) => Edited::Copied(t),
            (Edited::Changed(Some(_)), Some(t)) => Edited::Changed(Some(t)),
            (e, _) => e,
        }
    }

    /// Moves the cursor and the start of the selection out of chips, on in the direction
    /// they went or to the nearer end.
    pub(crate) fn snap(&mut self, right: Option<bool>) {
        let out = |app: &Self, c: Cursor, right: Option<bool>| {
            let at = app.offset(c);
            let chip = app.picked.iter().find(|p| p.at < at && at < p.end() && p.fits(&app.ed_text))?;
            // All of an emoji but its first sign is at its right edge.
            let near = !chip.mention() || 2 * at >= chip.at + chip.end();
            Some(cursor(&app.ed_text, if right.unwrap_or(near) { chip.end() } else { chip.at }))
        };
        if let Some(c) = out(self, self.ed.cursor(), right) {
            self.ed.set_cursor(c);
        }
        if let Selection::Normal(from) = self.ed.selection() {
            let before = self.offset(from) < self.offset(self.ed.cursor());
            if let Some(c) = out(self, from, Some(!before)) {
                self.ed.set_selection(Selection::Normal(c));
            }
        }
    }

    /// Turns what was typed into what Fluxer expects.
    pub fn encode(&self, s: &str) -> String {
        let chips: &[Chip] = if s == self.ed_text { &self.picked } else { &[] };
        let s = spelled(s, chips, 0..s.len(), true);
        crate::app::shortcodes(s.trim(), &|n| {
            if let Some(e) = self.d.emoji_for(n, self.chan) {
                return Some(crate::app::emoji_token(e));
            }
            text::emoji_named(n).map(str::to_string)
        })
    }

    // ---- looks ----

    /// Colours the names, and leaves room for the pictures of emoji.
    pub(crate) fn dress_chips(&mut self) {
        let t = self.theme.clone();
        let guild = self.guild_of(self.chan);
        let side = self.ed.with_buffer(|b| b.metrics().line_height.round());
        let mut marks = Vec::new();
        for (i, c) in self.picked.iter().enumerate().filter(|(_, c)| c.fits(&self.ed_text)) {
            let at = cursor(&self.ed_text, c.at);
            let look = match &c.means {
                Means::Emoji(..) => text::Mark::Room(side + 2.0),
                _ if !c.mention() => continue,
                Means::Role(r) => {
                    let col = self.d.mention(&Span::Role(*r), guild).1;
                    text::Mark::Colour(col.map_or(t.colors.mention, |c| t.readable(c)))
                }
                _ => text::Mark::Colour(t.colors.mention),
            };
            marks.push(Dress { line: at.line, part: at.index..at.index + c.text.len(), tag: i + 1, look });
        }
        text::dress(&mut self.ed, &marks);
        self.ed.shape_as_needed(&mut self.fonts.fs, false);
        self.ed.with_buffer(|b| self.fonts.learn(b));
    }

    /// Where each chip is on screen, a part for every line it is on.
    fn chip_rects(&self, at: (i32, i32)) -> Vec<(usize, Rect)> {
        let mut out: Vec<(usize, Rect)> = Vec::new();
        self.ed.with_buffer(|b| {
            for run in b.layout_runs() {
                let first = out.len();
                for g in run.glyphs.iter().filter(|g| g.metadata > 0) {
                    let (x, w) = (at.0 + g.x as i32, g.w.ceil() as i32);
                    let r = Rect::new(x, at.1 + run.line_top as i32, w, run.line_height as i32);
                    match out[first..].iter_mut().find(|o| o.0 == g.metadata - 1) {
                        Some(o) => o.1 = o.1.union(&r),
                        None => out.push((g.metadata - 1, r)),
                    }
                }
            }
        });
        out
    }

    /// What is written, its chips, the selection and the cursor.
    pub(crate) fn draft_view(&mut self, cv: &mut Canvas, at: (i32, i32), caret: bool) {
        let rects = self.chip_rects(at);
        for (i, r) in &rects {
            if self.picked.get(*i).is_some_and(Chip::mention) {
                cv.fill(*r, self.theme.colors.mention_bg);
            }
        }
        let hidden: Vec<usize> = (0..self.picked.len())
            .filter(|i| matches!(self.picked[*i].means, Means::Emoji(..)))
            .map(|i| i + 1)
            .collect();
        let ed = std::mem::replace(&mut self.ed, crate::app::no_editor());
        self.draw_part(cv, &ed, at, caret, &|tag| !hidden.contains(&tag));
        self.ed = ed;
        for (i, r) in rects {
            let Some(Chip { text, means: Means::Emoji(id, animated), .. }) = self.picked.get(i) else { continue };
            let e = Emoji { id: *id, name: text.trim_matches(':').into(), animated: *animated };
            let s = r.w.min(r.h).max(8);
            let to = Rect::new(r.x + (r.w - s) / 2, r.y + (r.h - s) / 2, s, s);
            let req: ImgReq = self.emoji_req(&e, s);
            self.pic(cv, to, &req, 0);
        }
    }

    /// The people among them, for clicking.
    pub(crate) fn chip_hits(&mut self, at: (i32, i32), seen: Rect) {
        use crate::app::{Act, Hit};
        let guild = self.guild_of(self.chan);
        for (i, r) in self.chip_rects(at) {
            if let Some(Chip { means: Means::User(u), .. }) = self.picked.get(i) {
                let (act, alt) = (Act::Profile(*u), Some(Act::PersonMenu(*u, guild)));
                let r = r.intersect(&seen);
                if !r.empty() {
                    self.hits.push(Hit { r, act, alt });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(old: &str, new: &str, cursor: usize) -> (Vec<usize>, Range<usize>) {
        let mut chips = vec![Chip::new(old.find("@Mira").unwrap(), "@Mira", Means::User(5))];
        let part = follow(&mut chips, old, new, cursor);
        assert!(chips.iter().all(|c| c.fits(new)));
        (chips.iter().map(|c| c.at).collect(), part)
    }

    #[test]
    fn chips_follow_the_text_around_them() {
        assert_eq!(after("a @Mira b", "ax @Mira b", 2), (vec![3], 1..2));
        assert_eq!(after("a @Mira b", "a @Mira bc", 10), (vec![2], 9..10));
        // The same sign as the one it begins with.
        assert_eq!(after("@Mira", "@@Mira", 1), (vec![1], 0..1));
        assert_eq!(after("@Mira", "@Miraa", 6), (vec![0], 5..6));
        assert_eq!(after("a @Mira b", "a b", 2), (vec![], 2..2));
        // Bold, with the cursor still in the middle.
        assert_eq!(after("a @Mira b", "a **@Mira** b", 9).0, [4]);
        assert_eq!(after("é @Mira", "éé @Mira", 4), (vec![5], 2..4));
    }

    #[test]
    fn copies_spell_out_who_is_meant() {
        let chips = [Chip::new(3, "@Mira", Means::User(5)), Chip::new(9, ":nod:", Means::Emoji(7, true))];
        let s = "hi @Mira :nod:!";
        assert_eq!(spelled(s, &chips, 0..s.len(), true), "hi <@5> <a:nod:7>!");
        assert_eq!(spelled(s, &chips, 3..s.len(), false), "<@5> :nod:!");
        assert_eq!(spelled(s, &chips, 0..2, true), "hi");
    }

    #[test]
    fn names_end_where_they_should() {
        for (s, n) in [("mira ", 4), ("mira#0042, hi", 9), ("mira#", 4), ("a.b-c!", 5), (" x", 0)] {
            assert_eq!(name_len(s), n, "{s}");
        }
    }
}
