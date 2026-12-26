//! Streamer mode: one switch on this computer that keeps personal details and
//! invite links off the screen, and keeps nyxr quiet. Private notes, connected
//! accounts and where devices are signed in are left out where they are shown.

use crate::app::App;
use crate::model::User;
use std::borrow::Cow;

const HIDDEN: &str = "(invite hidden)";

/// Match the same aliases and hash routes as invite and gift cards.
fn hide_codes<'a>(text: &'a str, bases: &[String], replacement: &str) -> Cow<'a, str> {
    let code = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let lower = text.to_ascii_lowercase();
    let mut out = String::new();
    let (mut done, mut from) = (0, 0);
    loop {
        // The longer base wins at the same offset, e.g. fluxer.gift/gift/code.
        let found = bases
            .iter()
            .filter_map(|b| lower[from..].find(b.as_str()).map(|i| (from + i, b.len())))
            .min_by_key(|&(at, len)| (at, std::cmp::Reverse(len)));
        let Some((at, len)) = found else { break };
        let end = at + len + text[at + len..].find(|c| !code(c)).unwrap_or(text.len() - at - len);
        from = at + len;
        if end == from {
            continue;
        }
        let before = &text[done..at];
        out += before.strip_suffix("https://").or_else(|| before.strip_suffix("http://")).unwrap_or(before);
        out += replacement;
        (done, from) = (end, end);
    }
    if done == 0 {
        return text.into();
    }
    out += &text[done..];
    out.into()
}

fn routes(mut bases: Vec<String>, text: &str) -> Vec<String> {
    for base in &mut bases {
        base.push('/');
    }
    if text.contains("/#/") {
        for i in 0..bases.len() {
            bases.push(bases[i].replacen('/', "/#/", 1));
        }
    }
    bases
}

impl App {
    /// What may be shown of a text that others wrote.
    pub fn veil<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if !self.cfg.streamer || !text.contains('/') {
            return text.into();
        }
        let http = &self.net.http;
        let invites = routes(crate::join::bases(&http.invite, &http.web), text);
        let text = hide_codes(text, &invites, HIDDEN);
        if !text.contains('/') || http.gift.is_empty() {
            return text;
        }
        let gifts = routes(crate::gift::bases(&http.gift, &http.web), &text);
        match hide_codes(&text, &gifts, "(gift hidden)") {
            Cow::Borrowed(_) => text,
            Cow::Owned(s) => Cow::Owned(s),
        }
    }

    /// The name to add someone by, cut short while streaming.
    pub fn handle_of(&self, u: &User) -> String {
        match u.username.chars().next() {
            Some(c) if self.cfg.streamer => format!("{c}..."),
            _ => u.handle(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_links_are_taken_out() {
        let bases = routes(crate::join::bases("https://fluxer.gg", "https://web.fluxer.app"), "/#/");
        assert!(routes(crate::join::bases("", ""), "").is_empty());
        let hide = |s| hide_codes(s, &bases, HIDDEN).into_owned();
        assert_eq!(hide("join https://fluxer.gg/abc-1 now"), "join (invite hidden) now");
        assert_eq!(hide("fluxer.gg/x, http://web.fluxer.app/invite/Y_2)"), "(invite hidden), (invite hidden))");
        for plain in ["no links", "https://fluxer.gg/", "https://fluxer.gg", "https://example.org/fluxer.gg"] {
            assert_eq!(hide(plain), plain);
        }
        assert_eq!(hide("é fluxer.gg/abcé"), "é (invite hidden)é");
        for url in ["https://fluxer.gg/invite/abc", "https://Fluxer.com/#/invite/abc", "fluxer.gg/#/abc"] {
            assert_eq!(hide(url), HIDDEN);
        }
        let gifts = routes(crate::gift::bases("https://fluxer.gift", ""), "");
        assert_eq!(hide_codes("fluxer.gift/gift/abc", &gifts, "(gift hidden)"), "(gift hidden)");
    }
}
