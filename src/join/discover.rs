//! Search controls for public servers. Tags and languages come from listings.

use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default)]
pub enum Sort {
    #[default]
    Members,
    Online,
    Match,
}

impl Sort {
    fn choice(self) -> (&'static str, &'static str) {
        match self {
            Self::Members => ("Most members", "member_count"),
            Self::Online => ("Most online", "online_count"),
            Self::Match => ("Best match", "relevance"),
        }
    }
}

#[derive(Default)]
pub(super) struct Filter {
    pub sort: Sort,
    pub language: String,
    pub tag: String,
}

impl Filter {
    pub(super) fn query(&self) -> String {
        let mut query = format!("&sort_by={}", self.sort.choice().1);
        for (key, value) in [("language", &self.language), ("tag", &self.tag)] {
            if !value.is_empty() {
                query += &format!("&{key}={}", enc(value));
            }
        }
        query
    }
}

impl App {
    pub(super) fn discover_menu(&mut self, field: Field) {
        let Some(p) = self.panel_mut() else { return };
        let items = match field {
            Field::Sort => [Sort::Members, Sort::Online, Sort::Match]
                .map(|s| (s.choice().0.to_string(), Act::Servers(Do::Sort(s))))
                .to_vec(),
            Field::Tag | Field::Language => {
                let tag = matches!(field, Field::Tag);
                let mut values = BTreeSet::new();
                for g in &p.listed {
                    if tag {
                        values.extend(g.custom_tags.iter().filter(|s| !s.is_empty()).cloned());
                    } else if !g.primary_language.is_empty() {
                        values.insert(g.primary_language.clone());
                    }
                }
                let choose = |s| Act::Servers(if tag { Do::Tag(s) } else { Do::Language(s) });
                let label = if tag { "All tags" } else { "All languages" };
                let mut items = vec![(label.into(), choose(String::new()))];
                items.extend(values.into_iter().map(|s| (s.clone(), choose(s))));
                items
            }
        };
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub(super) fn discover_bar(&mut self, cv: &mut Canvas, r: &mut Rect, p: &Panel) {
        let f = &p.filter;
        let label = |s: &str, empty: &str| if s.is_empty() { empty.to_string() } else { s.to_string() };
        let h = self.px(32.0);
        let w = (r.w / 3).min(self.px(166.0));
        for (i, (field, name)) in [
            (Field::Sort, f.sort.choice().0.to_string()),
            (Field::Language, label(&f.language, "All languages")),
            (Field::Tag, label(&f.tag, "All tags")),
        ]
        .into_iter()
        .enumerate()
        {
            let at = Rect::new(r.x + i as i32 * w, r.y, w, h);
            self.button(cv, at, &name, Act::Servers(Do::Filter(field)), false);
        }
        if r.w - 3 * w > self.px(110.0) && p.total > 0 {
            self.txt(
                cv,
                &format!("{} of {}", p.listed.len(), p.total),
                r.x + 3 * w + self.px(12.0),
                r.y + h / 2,
                r.w - 3 * w - self.px(12.0),
                Face::Small,
                self.theme.colors.muted,
            );
        }
        r.y += h + self.px(6.0);
        r.h -= h + self.px(6.0);
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Field {
    Sort,
    Language,
    Tag,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_keeps_sort_and_encodes_tags() {
        let f = Filter { sort: Sort::Online, tag: "art & games".into(), language: "et".into() };
        assert_eq!(f.query(), "&sort_by=online_count&language=et&tag=art%20%26%20games");
        assert_eq!(Filter::default().query(), "&sort_by=member_count");
    }
}
