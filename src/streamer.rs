//! Streamer mode: one switch on this computer that keeps personal details and
//! invite links off the screen, and keeps nyxr quiet. Private notes, connected
//! accounts and where devices are signed in are left out where they are shown.

use crate::app::App;
use crate::model::User;
use std::borrow::Cow;

const HIDDEN: &str = "(invite hidden)";

/// The text with every invite link taken out. `bases` are what such a link
/// starts with, after the scheme.
fn hide_codes<'a>(text: &'a str, bases: &[String], replacement: &str) -> Cow<'a, str> {
    let code = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let mut out = String::new();
    let (mut done, mut from) = (0, 0);
    loop {
        let found = bases.iter().filter_map(|b| text[from..].find(b.as_str()).map(|i| (from + i, b.len()))).min();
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

/// What invite links start with, going by the instance's two addresses. An
/// instance that doesn't give one must not have every slash taken for it.
fn bases(invite: &str, web: &str) -> Vec<String> {
    let of = |u: &str, path: &str| {
        let host = u.split_once("://").map_or(u, |u| u.1);
        (!host.is_empty()).then(|| format!("{host}{path}"))
    };
    [of(invite, "/"), of(web, "/invite/")].into_iter().flatten().collect()
}

impl App {
    /// What may be shown of a text that others wrote.
    pub fn veil<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if !self.cfg.streamer {
            return text.into();
        }
        let http = &self.net.http;
        let text = hide_codes(text, &bases(&http.invite, &http.web), HIDDEN);
        if !text.contains('/') || http.gift.is_empty() {
            return text;
        }
        let mut gifts = crate::gift::bases(&http.gift, &http.web);
        for base in &mut gifts {
            base.push('/');
        }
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
        let bases = bases("https://fluxer.gg", "https://web.fluxer.app");
        assert_eq!(bases, ["fluxer.gg/", "web.fluxer.app/invite/"]);
        assert!(super::bases("", "").is_empty());
        let hide = |s| hide_codes(s, &bases, HIDDEN).into_owned();
        assert_eq!(hide("join https://fluxer.gg/abc-1 now"), "join (invite hidden) now");
        assert_eq!(hide("fluxer.gg/x, http://web.fluxer.app/invite/Y_2)"), "(invite hidden), (invite hidden))");
        for plain in ["no links", "https://fluxer.gg/", "https://fluxer.gg", "https://example.org/fluxer.gg"] {
            assert_eq!(hide(plain), plain);
        }
        assert_eq!(hide("é fluxer.gg/abcé"), "é (invite hidden)é");
    }
}
