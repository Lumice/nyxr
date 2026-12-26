//! Clickable versions of the same filters as the ones typed into the field.
use super::{filter, words};
use crate::app::{Act, App, Search};
use crate::canvas::{Canvas, Rect};
use crate::view::Face;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sort {
    #[default]
    Newest,
    Oldest,
    Best,
}

impl Sort {
    pub fn from_body(b: &serde_json::Value) -> Self {
        match (b["sort_by"].as_str(), b["sort_order"].as_str()) {
            (Some("relevance"), _) => Self::Best,
            (_, Some("asc")) => Self::Oldest,
            _ => Self::Newest,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest first",
            Self::Oldest => "Oldest first",
            Self::Best => "Best match",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Tool {
    Filters,
    Order,
    Sort(Sort),
    Add(&'static str),
    Toggle(&'static str),
}

const QUICK: [(&str, &str); 7] = [
    ("From me", "from:@me"),
    ("Mentions me", "mentions:@me"),
    ("Images", "has:image"),
    ("Files", "has:file"),
    ("Links", "has:link"),
    ("Videos", "has:video"),
    ("Pinned", "pinned:true"),
];

fn sorting(word: &str) -> bool {
    filter(word).is_some_and(|(_, f, v)| match f.0 {
        "sort" => matches!(v.to_lowercase().as_str(), "timestamp" | "relevance"),
        "order" => matches!(v.to_lowercase().as_str(), "asc" | "desc" | "oldest" | "newest"),
        _ => false,
    })
}

fn change(q: &str, action: Tool) -> String {
    let mut parts = words(q);
    parts.retain(|w| !w.is_empty());
    match action {
        Tool::Sort(sort) => {
            parts.retain(|w| !sorting(w));
            parts.push(match sort {
                Sort::Newest => "sort:timestamp order:newest",
                Sort::Oldest => "sort:timestamp order:oldest",
                Sort::Best => "sort:relevance order:newest",
            });
        }
        Tool::Toggle(token) => {
            let n = parts.len();
            parts.retain(|w| !w.eq_ignore_ascii_case(token));
            if parts.len() == n {
                if token == "pinned:true" {
                    parts.retain(|w| !w.to_ascii_lowercase().starts_with("pinned:"));
                }
                parts.push(token);
            } else if parts.iter().all(|w| sorting(w)) {
                parts.clear();
            }
        }
        Tool::Add(prefix) => parts.push(prefix),
        _ => {}
    }
    parts.join(" ")
}

impl App {
    pub fn search_tool(&mut self, action: Tool) {
        let guild = self.guild_of(self.chan);
        let Some(s) = &mut self.search else { return };
        match action {
            Tool::Filters => {
                s.offers.clear();
                s.pick = None;
                let mut menu = Vec::new();
                let parts = words(&s.q);
                for (name, token) in QUICK {
                    let mark = if parts.iter().any(|w| w.eq_ignore_ascii_case(token)) { "[x]" } else { "[ ]" };
                    menu.push((format!("{mark} {name}"), Act::SearchTool(Tool::Toggle(token))));
                }
                menu.push(crate::admin::gap());
                for (name, key) in [
                    ("From", "from:"),
                    ("In channel", "in:"),
                    ("Has", "has:"),
                    ("Mentions", "mentions:"),
                    ("Date", "during:"),
                ] {
                    if guild != 0 || key != "in:" {
                        menu.push((format!("{name} ..."), Act::SearchTool(Tool::Add(key))));
                    }
                }
                self.act(Act::More(menu));
            }
            Tool::Order => {
                let options = [Sort::Newest, Sort::Oldest, Sort::Best];
                let items = options.into_iter().map(|o| (o.label().into(), Act::SearchTool(Tool::Sort(o)))).collect();
                self.act(Act::More(items));
            }
            _ => {
                if s.q.matches('"').count() & 1 != 0 {
                    return self.say("Close the quote first.");
                }
                s.focus = true;
                s.q = change(&s.q, action);
                if s.q.is_empty() {
                    *s = Search { focus: true, history: s.history.take(), ..Default::default() };
                    self.lay.forget_found();
                }
                if s.q.is_empty() || matches!(action, Tool::Add(_)) {
                    self.offer();
                } else {
                    self.find(false);
                }
            }
        }
    }

    pub fn search_tools_view(&mut self, cv: &mut Canvas, s: &Search, area: Rect) {
        let w = (self.tw("Filters", Face::Ui) + self.px(18.0)).min(area.w);
        self.button(cv, Rect { w, ..area }, "Filters", Act::SearchTool(Tool::Filters), false);
        if !s.busy && !s.hits.is_empty() && s.done.as_deref() == Some(s.q.trim()) {
            let label = s.order.label();
            let width = (self.tw(label, Face::Ui) + self.px(18.0)).min(area.w - w);
            if width > self.px(42.0) {
                let r = Rect { x: area.right() - width, w: width, ..area };
                self.button(cv, r, label, Act::SearchTool(Tool::Order), false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Data;

    #[test]
    fn search_tools_keep_phrases_and_replace_order() {
        let text = r#""order:oldest tea" sort:other has:file"#;
        let old = change(text, Tool::Sort(Sort::Oldest));
        for mode in [Sort::Newest, Sort::Oldest, Sort::Best] {
            let q = change(&old, Tool::Sort(mode));
            let b = super::super::body(&Data::default(), &q, 2, 1).unwrap();
            assert_eq!(Sort::from_body(&b), mode);
            assert_eq!(b["exact_phrases"][0], "order:oldest tea");
            assert_eq!(b["content"], "sort:other");
            assert_eq!(b["has"][0], "file");
        }
        assert_eq!(change("has:file order:oldest", Tool::Toggle("has:file")), "");
        assert_eq!(change("pinned:false tea", Tool::Toggle("pinned:true")), "tea pinned:true");
        assert_eq!(change("tea", Tool::Add("from:")), "tea from:");
    }
}
