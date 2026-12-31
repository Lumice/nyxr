//! The cursor and the selection in fields of one line, such as those that search. What a
//! field says stays with its window. Only one takes keys at a time, so all share this.
use crate::app::*;
use crate::canvas::{with_alpha, Canvas, Rect};
use crate::view::Face;

#[derive(Default)]
pub struct Line {
    /// What the field said when this was last looked at.
    was: String,
    /// The cursor, and where the selection began. Without one they are the same.
    at: usize,
    from: usize,
    /// How far text that is wider than the field is scrolled.
    shift: i32,
    /// Where the field is, or nothing without one.
    pub r: Rect,
    /// The mouse is selecting.
    drag: bool,
    /// What it said before, with the cursor and the start of the selection.
    past: crate::undo::Past<(usize, usize)>,
}

fn space(c: char) -> bool {
    c.is_whitespace()
}

impl Line {
    /// Text that came from elsewhere has the cursor at its end.
    fn sync(&mut self, q: &str) {
        if self.was != q {
            self.was = q.into();
            (self.at, self.from) = (q.len(), q.len());
            self.past = Default::default();
        }
    }

    /// Changes all of the text for the person, who can take that back.
    pub fn set(&mut self, q: &mut String, to: String) {
        self.sync(q);
        self.past.before(None, q, (self.at, self.from));
        (self.at, self.from) = (to.len(), to.len());
        self.was.clone_from(&to);
        *q = to;
    }

    pub fn forget(&mut self) {
        self.past = Default::default();
    }

    pub fn picked(&self) -> bool {
        self.at != self.from
    }

    pub fn filled(&self) -> bool {
        !self.was.is_empty()
    }

    pub fn place(&mut self, at: usize) {
        self.go(at, false);
    }

    pub fn can(&self, redo: bool) -> bool {
        self.past.can(redo, &self.was)
    }

    fn span(&self) -> (usize, usize) {
        (self.at.min(self.from), self.at.max(self.from))
    }

    fn chosen(&self) -> &str {
        let (a, b) = self.span();
        &self.was[a..b]
    }

    /// Writes at the cursor, in place of what is selected.
    pub fn put(&mut self, q: &mut String, s: &str) {
        self.write(q, s, None);
    }

    /// `kind` is the key it is from, for steps that belong together.
    fn write(&mut self, q: &mut String, s: &str, kind: Option<K>) {
        self.sync(q);
        let (a, b) = self.span();
        if a == b && s.is_empty() {
            return;
        }
        self.past.before(kind, q, (self.at, self.from));
        q.replace_range(a..b, s);
        self.was.clone_from(q);
        (self.at, self.from) = (a + s.len(), a + s.len());
        self.past.after((self.at, self.from));
    }

    /// Where the cursor goes to the left or right, by a letter or a word.
    fn step(&self, right: bool, word: bool) -> usize {
        let (left, rest) = self.was.split_at(self.at);
        match (right, word) {
            (false, false) => left.char_indices().next_back().map_or(0, |c| c.0),
            (true, false) => self.at + rest.chars().next().map_or(0, char::len_utf8),
            (false, true) => {
                let s = left.trim_end_matches(space);
                s.trim_end_matches(|c| !space(c)).len()
            }
            (true, true) => {
                let s = rest.trim_start_matches(space);
                self.was.len() - s.trim_start_matches(|c| !space(c)).len()
            }
        }
    }

    /// Changes the text. Says whether the key was for that.
    pub fn edit(&mut self, q: &mut String, e: &KeyIn) -> bool {
        self.sync(q);
        if let Some(redo) = crate::undo::asked(e) {
            let Some((text, (at, from))) = self.past.turn(redo, q, (self.at, self.from)) else { return false };
            self.was.clone_from(&text);
            *q = text;
            (self.at, self.from) = (at, from);
            return true;
        }
        match e.k {
            K::Char if !e.ctrl && !e.alt => {
                let kind = (self.at == self.from).then_some(K::Char);
                self.write(q, &e.text, kind);
            }
            K::Back | K::Del => {
                // Where it is before the letter that goes is selected.
                let (at, one) = ((self.at, self.from), self.at == self.from);
                if one {
                    self.from = match e.k {
                        // To the start of the line, unless it is only for a word.
                        K::Back if e.ctrl && !e.alt => 0,
                        k => self.step(k == K::Del, e.ctrl),
                    };
                }
                self.erase(q, (one && !e.ctrl).then_some(e.k), at);
            }
            _ => return false,
        }
        true
    }

    /// Takes out what is selected. `at` is what the step before says about the cursor.
    fn erase(&mut self, q: &mut String, kind: Option<K>, at: (usize, usize)) {
        let (a, b) = self.span();
        if a < b {
            self.past.before(kind, q, at);
            q.replace_range(a..b, "");
            self.was.clone_from(q);
            (self.at, self.from) = (a, a);
            self.past.after((a, a));
        }
    }

    fn go(&mut self, to: usize, extend: bool) {
        self.at = to;
        if !extend {
            self.from = to;
        }
    }
}

impl App {
    /// Whether keys go to a field of one line.
    pub(crate) fn lined(&self) -> bool {
        !self.line.r.empty()
            && !matches!(self.popup, Some(Popup::Verify(_)))
            && !self.text_menu()
            && !(self.cfg.streamer && self.popup.as_ref().is_some_and(Popup::private_form))
    }

    /// Keys that move in such a field, select or copy. The arrows stay with whatever else
    /// is chosen, and with the results once there is nothing further to go to.
    pub fn line_key(&mut self, e: &KeyIn) -> bool {
        if !self.lined() || self.line.was.is_empty() {
            return false;
        }
        let l = &self.line;
        if e.k == K::Char && e.ctrl && !e.alt {
            match e.text.to_lowercase().as_str() {
                "a" => (self.line.from, self.line.at) = (0, l.was.len()),
                "c" | "x" if l.at != l.from => {
                    self.copy(l.chosen());
                    if !e.text.eq_ignore_ascii_case("c") {
                        self.plain_key(KeyIn {
                            k: K::Back,
                            text: String::new(),
                            ctrl: false,
                            shift: false,
                            alt: false,
                        });
                    }
                }
                _ => return false,
            }
            self.dirty = self.dirty.union(&self.line.r);
            return true;
        }
        if e.alt || !matches!(e.k, K::Left | K::Right | K::Home | K::End) || self.keyboard_hit().is_some() {
            return false;
        }
        let (a, b) = l.span();
        let to = match e.k {
            K::Home => 0,
            K::End => l.was.len(),
            // Without shift the selection is left at the side the key points to.
            K::Left if a < b && !e.shift && !e.ctrl => a,
            K::Right if a < b && !e.shift && !e.ctrl => b,
            k => l.step(k == K::Right, e.ctrl),
        };
        if to == l.at && (a == b || e.shift) {
            return e.shift;
        }
        self.line.go(to, e.shift);
        self.dirty = self.dirty.union(&self.line.r);
        true
    }

    /// The place in the text that is nearest to the pointer.
    pub(crate) fn line_spot(&mut self) -> usize {
        let q = std::mem::take(&mut self.line.was);
        let x = self.mouse.0 - self.line.r.x - self.px(10.0) + self.line.shift;
        let ends: Vec<usize> = q.char_indices().map(|c| c.0).chain([q.len()]).collect();
        let n = ends.partition_point(|i| self.tw(&q[..*i], Face::Ui) <= x);
        let (a, b) = (ends[n.saturating_sub(1)], ends[n.min(ends.len() - 1)]);
        let near = x - self.tw(&q[..a], Face::Ui) <= self.tw(&q[..b], Face::Ui) - x;
        self.line.was = q;
        if near {
            a
        } else {
            b
        }
    }

    /// A press in the field places the cursor or selects, as in the message box.
    pub fn line_down(&mut self) -> bool {
        if !self.lined() || !self.line.r.contains(self.mouse.0, self.mouse.1) {
            return false;
        }
        let at = self.line_spot();
        match self.presses() {
            2 => (self.line.from, self.line.at) = word_at(&self.line.was, at),
            3 => (self.line.from, self.line.at) = (0, self.line.was.len()),
            n => {
                self.line.go(at, n == 0);
                self.line.drag = true;
            }
        }
        self.dirty = self.dirty.union(&self.line.r);
        true
    }

    pub fn line_pull(&mut self) -> bool {
        if self.line.drag && self.lined() {
            let at = self.line_spot();
            if at != self.line.at {
                self.line.go(at, true);
                self.dirty = self.dirty.union(&self.line.r);
            }
        }
        self.line.drag
    }

    pub fn line_up(&mut self) -> bool {
        std::mem::take(&mut self.line.drag)
    }

    /// Before the window is drawn again: a field that is gone keeps nothing.
    pub fn line_anew(&mut self) {
        if self.line.r.empty() {
            self.line = Line::default();
        }
        self.line.r = Rect::default();
    }

    /// A field with the cursor. One below a window has it at the end.
    pub fn field(&mut self, cv: &mut Canvas, r: Rect, q: &str, hint: &str) {
        let t = self.theme.clone();
        let c = &t.colors;
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.accent, c.input);
        // The menu of the field is about what is selected there.
        let covered = self.popup.is_some() && !self.text_menu();
        let mut l = if covered { Line::default() } else { std::mem::take(&mut self.line) };
        l.sync(q);
        l.r = r;
        let (x, cy) = (r.x + self.px(10.0), r.y + r.h / 2);
        let room = (r.w - self.px(24.0)).max(0);
        let thick = self.px(2.0);
        let mut cx = x;
        if q.is_empty() {
            l.shift = 0;
            // Beside the cursor, not under it.
            let gap = self.px(4.0);
            self.txt(cv, hint, x + gap, cy, room, Face::Ui, c.faint);
        } else {
            let all = self.tw(q, Face::Ui);
            let [at, from] = [l.at, l.from].map(|i| if i == q.len() { all } else { self.tw(&q[..i], Face::Ui) });
            l.shift = l.shift.clamp(at - room, at).clamp(0, (all - room).max(0));
            let start = x - l.shift;
            let old = cv.push_clip(Rect::new(x, r.y, room + 1 + thick, r.h));
            if at != from {
                let (a, b) = (at.min(from), at.max(from));
                cv.fill(Rect::new(start + a, r.y + r.h / 5, b - a, r.h - 2 * (r.h / 5)), with_alpha(c.accent, 90));
            }
            // As wide as it was measured, or its end would become dots.
            self.txt(cv, q, start, cy, 4000, Face::Ui, c.bright);
            cv.clip = old;
            cx = start + at + 1;
        }
        let cursor = Rect::new(cx, r.y + r.h / 4, thick, r.h / 2);
        #[cfg(any(windows, target_os = "macos", test))]
        if covered || self.ime.caret.is_none() {
            self.ime.caret = Some(cursor);
        }
        cv.fill(cursor, c.accent);
        if !covered {
            self.line = l;
        }
    }

    /// What the field says, with the cursor and the start of the selection.
    pub fn line_written(&self) -> Option<(String, usize, usize)> {
        self.lined().then(|| (self.line.was.clone(), self.line.at, self.line.from))
    }

    /// The field and what is selected in it, in words, for the tests.
    pub fn line_words(&self) -> String {
        let l = &self.line;
        if l.r.empty() {
            return "no field".into();
        }
        format!("{:?} at {}, selected {:?}", l.was, l.at, l.chosen())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: K, text: &str, ctrl: bool, shift: bool) -> KeyIn {
        KeyIn { k, text: text.into(), ctrl, shift, alt: false }
    }

    #[test]
    fn typing_goes_where_the_cursor_is() {
        let (mut l, mut q) = (Line::default(), "cat memes".to_string());
        assert!(l.edit(&mut q, &key(K::Back, "", false, false)));
        assert_eq!((q.as_str(), l.at), ("cat meme", 8));
        l.go(3, false);
        l.edit(&mut q, &key(K::Char, "é", false, false));
        assert_eq!((q.as_str(), l.at), ("caté meme", 5));
        l.edit(&mut q, &key(K::Back, "", false, false));
        l.edit(&mut q, &key(K::Del, "", false, false));
        assert_eq!((q.as_str(), l.at), ("catmeme", 3));
        // What is selected is replaced, whichever way that went.
        l.go(0, true);
        assert_eq!(l.chosen(), "cat");
        l.put(&mut q, "dog ");
        assert_eq!((q.as_str(), l.at, l.from), ("dog meme", 4, 4));
        l.edit(&mut q, &key(K::Back, "", true, false));
        assert_eq!((q.as_str(), l.at), ("meme", 0));
        assert!(l.edit(&mut q, &key(K::Back, "", false, false)) && q == "meme");
        // Step by step back to the start, and forward again.
        let z = |shift| key(K::Char, "z", true, shift);
        for was in ["dog meme", "catmeme", "caté meme", "cat meme"] {
            while q != was {
                assert!(l.edit(&mut q, &z(false)), "{q:?} on the way to {was:?}");
            }
        }
        assert!(l.edit(&mut q, &z(false)) && q == "cat memes" && !l.edit(&mut q, &z(false)));
        while l.edit(&mut q, &key(K::Char, "y", true, false)) {}
        assert_eq!(q, "meme");
        // Another field, or one that was filled in.
        q = "Ж".into();
        l.edit(&mut q, &key(K::Char, "a", false, false));
        assert_eq!((q.as_str(), l.at), ("Жa", 3));
        assert!(l.edit(&mut q, &z(false)) && q == "Ж" && !l.edit(&mut q, &z(false)));
        assert!(!l.edit(&mut q, &key(K::Left, "", false, false)));
    }

    #[test]
    fn steps_by_letters_and_words() {
        let mut l = Line { was: "two  é words".into(), ..Default::default() };
        for (at, right, word, to) in [
            (0, false, false, 0),
            (0, true, true, 3),
            (3, true, true, 7),
            (5, true, false, 7),
            (7, false, false, 5),
            (7, false, true, 5),
            (5, false, true, 0),
            (13, true, false, 13),
        ] {
            l.at = at;
            assert_eq!(l.step(right, word), to, "{at} {right} {word}");
        }
    }
}
