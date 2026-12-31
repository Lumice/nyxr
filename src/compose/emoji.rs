//! The account's default skin tone. Keep the unmodified emoji for favourites.
use crate::app::{Act, App};
use crate::canvas::{Canvas, Rect};
use crate::prefs::Prefs;
use crate::view::Face;

impl Prefs {
    pub(crate) fn toned<'a>(&self, glyph: &'a str) -> &'a str {
        use emojis::SkinTone::*;
        let tones = [Light, MediumLight, Medium, MediumDark, Dark];
        let Some(tone) = self.tone.checked_sub(1).and_then(|i| tones.get(i)) else { return glyph };
        emojis::get(glyph)
            .filter(|e| e.skin_tone() == Some(Default))
            .and_then(|e| e.with_skin_tone(*tone))
            .map_or(glyph, |e| e.as_str())
    }
}

impl App {
    pub(crate) fn tones(&mut self, cv: &mut Canvas, area: Rect, note: &mut String) -> i32 {
        let c = self.theme.colors.clone();
        let names = ["Default", "Light", "Medium light", "Medium", "Medium dark", "Dark"];
        let cell = self.px(if self.touch.on { 44. } else { 32. }).min(area.w / 6);
        let x = area.right() - 6 * cell;
        let mut show = self.d.prefs.tone;
        for (i, mark) in crate::prefs::TONES.iter().enumerate() {
            let r = Rect::new(x + cell * i as i32, area.y, cell, area.h);
            let chosen = self.d.prefs.tone == i;
            if self.hot(&r) {
                show = i;
                note.clear();
            }
            if chosen || self.hot(&r) {
                let colour = if chosen { c.selected } else { c.hover };
                cv.rrect(r, self.px(self.theme.shape.radius as f32), colour);
            }
            let hand = format!("\u{1f44b}{mark}");
            self.centre(cv, &hand, r, Face::Emoji, if chosen { c.selected_text } else { c.text });
            self.on(r, Act::SkinTone(i));
        }
        if note.is_empty() {
            *note = format!("{} skin tone", names[show]);
        }
        x - area.x - self.px(6.0)
    }
}

impl crate::app::Data {
    /// Keep a small, per-account list of emoji in confirmed messages. Never retain message text.
    pub(crate) fn sent_emoji(&mut self, text: &str) {
        use crate::text::{parse, split_emoji, Kind, Span};
        if text.is_ascii() && !text.contains("<:") && !text.contains("<a:") {
            return;
        }
        let mut remember = |key: String| {
            self.recent_emoji.retain(|k| k != &key);
            self.recent_emoji.insert(0, key);
            self.recent_emoji.truncate(12);
        };
        for run in parse(text).into_iter().filter(|b| b.kind != Kind::Code).flat_map(|b| b.runs) {
            match run.span {
                Some(Span::Emoji(e)) => remember(e.id.to_string()),
                None if !run.text.is_ascii() => {
                    for (mut rest, _) in split_emoji(&run.text).into_iter().filter(|p| p.1) {
                        // Several emoji can be next to one another. Prefer the longest sequence.
                        while !rest.is_empty() {
                            let ends = rest.char_indices().skip(1).map(|p| p.0).chain([rest.len()]);
                            let mut found = None;
                            for end in ends.take(16) {
                                if let Some(e) = emojis::get(&rest[..end]) {
                                    found = Some((end, e));
                                }
                            }
                            if let Some((end, e)) = found {
                                let base = e.with_skin_tone(emojis::SkinTone::Default).unwrap_or(e);
                                remember(format!("unicode:{}", base.as_str()));
                                rest = &rest[end..];
                            } else {
                                rest = &rest[rest.chars().next().unwrap().len_utf8()..];
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
