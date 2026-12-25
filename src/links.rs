//! Links that lead out of Fluxer. When the text of one doesn't say where it goes,
//! nyxr says so and asks first. The same goes for videos on other sites, which see the
//! address of whoever plays them.

use crate::admin::req;
use crate::app::{Act, App};
use crate::canvas::{Canvas, Rect};
use crate::text::{self, Run};
use crate::view::Face;
use serde_json::json;

/// What waits for an answer.
#[derive(Clone, Debug)]
pub struct Way {
    pub url: String,
    pub play: bool,
}

/// The part of a web address that names the server, as browsers find it.
fn authority(u: &str) -> Option<&str> {
    let rest = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://"))?.trim_start_matches(['/', '\\']);
    Some(&rest[..rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len())])
}

/// The server a web address leads to. A name may stand before it, up to an `@`.
pub fn host(u: &str) -> Option<String> {
    let at = authority(u)?.rsplit('@').next()?;
    let name = if at.starts_with('[') { &at[..=at.find(']')?] } else { at.split(':').next()? };
    let name = name.trim_end_matches('.').to_lowercase();
    (!name.is_empty()).then_some(name)
}

/// Whether the text of a link is its address, and one that can't be misread.
pub fn plain(shown: &str, u: &str) -> bool {
    let bare = |s: &str| s.trim_end_matches('/').to_string();
    let short = u.split_once("://").map_or(u, |x| x.1);
    let clear = |a: &str| !a.is_empty() && a.is_ascii() && !a.contains(['@', '%']);
    let odd = u.split_once("://").is_some_and(|x| x.1.starts_with(['/', '\\'])) || u.contains('\\');
    !odd && authority(u).is_some_and(clear) && [bare(u), bare(short)].contains(&bare(shown))
}

/// Whether one of Fluxer's patterns covers a server: a name, `*.name` or `*`.
fn covers(pattern: &str, host: &str) -> bool {
    let p = pattern.trim().trim_end_matches('.').to_lowercase();
    match p.strip_prefix("*.") {
        Some(base) => host == base || host.strip_suffix(base).is_some_and(|h| h.ends_with('.')),
        None => p == "*" || p == host,
    }
}

impl App {
    /// Whether this address belongs to Fluxer or to a site the person always opens.
    fn trusted(&self, u: &str) -> bool {
        let Some(h) = host(u) else { return false };
        let own = &self.net.http;
        [&own.web, &own.api, &own.media, &own.invite].iter().any(|o| host(o).as_deref() == Some(&*h))
            || self.d.set.trusted_domains.iter().any(|p| covers(p, &h))
    }

    /// What a click on a link does. `plain` says whether its text is its address.
    pub fn leads(&self, plain: bool, u: &str) -> Act {
        if plain || self.trusted(u) || self.own_link(u) {
            Act::Url(u.into())
        } else {
            Act::Out(Way { url: u.into(), play: false })
        }
    }

    /// What opens something that a picture stands for. `proxy` is where Fluxer has it.
    pub fn original(&self, u: &str, proxy: &str, play: bool) -> Act {
        match self.trusted(u) || host(u).is_some() && host(u) == host(proxy) {
            true if play => Act::Play(u.into()),
            true => Act::Url(u.into()),
            false => Act::Out(Way { url: u.into(), play }),
        }
    }

    /// Goes there, now that the person has said so.
    pub fn go(&mut self, w: Way, always: bool) {
        let list = &self.d.set.trusted_domains;
        match host(&w.url) {
            Some(h) if always && !list.iter().any(|p| covers(p, &h)) => {
                let list: Vec<&String> = list.iter().chain([&h]).collect();
                let body = json!({"trusted_domains": list});
                self.request(req("PATCH", "/users/@me/settings".into(), body, ""));
            }
            _ => self.act(Act::Close),
        }
        self.act(if w.play { Act::Play(w.url) } else { Act::Url(w.url) });
    }

    pub fn way_view(&mut self, cv: &mut Canvas, way: &Way) {
        let t = self.theme.clone();
        let c = &t.colors;
        let p = self.px(16.0);
        let w = self.px(460.0).min(self.size.0 - 2 * p);
        let iw = w - 2 * p;
        let name = host(&way.url).unwrap_or_default();
        let line = |a: &mut App, s: &str, size: f32, col, bold: bool| {
            let runs = [Run { text: s.into(), st: if bold { text::BOLD } else { 0 }, span: None }];
            (a.rich(&runs, t.fonts.size * size, col, iw, 0, false), col)
        };
        let mut texts = vec![
            line(self, if way.play { "This video plays from" } else { "This link leads to" }, 1.0, c.muted, false),
            line(self, &name, 1.25, c.bright, true),
            line(self, &way.url, 0.9, c.text, false),
        ];
        if !name.is_ascii() {
            texts.push(line(self, "This name has letters that can look like others.", 1.0, c.danger, false));
        }
        if way.play {
            texts.push(line(self, "The people behind it will see your IP address.", 1.0, c.muted, false));
        }
        // The server's name is always there in full. An endless address is cut off.
        let gap = self.px(8.0);
        let most = self.px(150.0);
        let tall = |i: usize, h: i32| if i == 2 { h.min(most) } else { h };
        let h = texts.iter().enumerate().map(|(i, (b, _))| tall(i, b.h) + gap).sum::<i32>() + 2 * p + self.px(40.0);
        let r = Rect::new((self.size.0 - w) / 2, ((self.size.1 - h) / 3).max(0), w, h);
        self.panel(cv, r);
        let mut y = r.y + p;
        for (i, (b, col)) in texts.iter().enumerate() {
            let part = Rect::new(r.x + p, y, iw, tall(i, b.h));
            let clip = cv.clip;
            cv.clip = part.intersect(&clip);
            self.fonts.draw(cv, &b.buf, part.x, part.y, *col, &|_| true);
            cv.clip = clip;
            y += part.h + gap;
        }
        let (y, h) = (y + self.px(6.0), self.px(32.0));
        let mut x = r.right() - p;
        let what = if way.play { ("Play", "Always play from here") } else { ("Open", "Always open this site") };
        for (s, act, strong) in [
            (what.0, Act::Go(way.clone(), false), true),
            (what.1, Act::Go(way.clone(), true), false),
            ("Cancel", Act::Close, false),
        ] {
            let bw = self.tw(s, Face::Ui) + self.px(28.0);
            x -= bw;
            self.button(cv, Rect::new(x, y, bw, h), s, act, strong);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_that_hides_its_address_is_noticed() {
        let shown = |s: &str| -> bool {
            let b = &text::parse(s)[0];
            let links: Vec<_> = b.runs.iter().filter(|r| matches!(r.span, Some(text::Span::Link(_)))).collect();
            assert!(!links.is_empty(), "{s}");
            links.iter().all(|r| matches!(&r.span, Some(text::Span::Link(u)) if plain(&text::clean(&r.text), u)))
        };
        for s in [
            "https://a.b/c?d=e#f",
            "<https://a.b/c>",
            "[https://a.b](https://a.b/)",
            "[a.b/c](https://a.b/c)",
            "http://a.b:80",
            "https://a.b/ü",
        ] {
            assert!(shown(s), "{s}");
        }
        for s in [
            "[https://bank.com/login](https://evil.example/x)",
            "[bank.com](https://evil.example)",
            "[here](https://evil.example)",
            "[http**s**://bank.com](https://evil.example)",
            "[https://a.b](http://a.b)",
            "https://bank.com@evil.example/",
            "https://bank.com%2f@evil.example/",
            "https:///evil.example",
            "https://evil.example\\\\@bank.com",
            "https://b\u{430}nk.com/",
            "https://evil.example/\u{202e}nigol/moc.knab//:sptth",
        ] {
            assert!(!shown(s), "{s}");
        }
    }

    #[test]
    fn the_server_is_the_one_a_browser_goes_to() {
        for (u, h) in [
            ("https://Bank.com./x", "bank.com"),
            ("https://bank.com@evil.example/x", "evil.example"),
            ("https://bank.com:443@evil.example:8443", "evil.example"),
            ("https://evil.example\\@bank.com", "evil.example"),
            ("https://evil.example?@bank.com", "evil.example"),
            ("https:///\\evil.example/", "evil.example"),
            ("http://[::1]:80/", "[::1]"),
        ] {
            assert_eq!(host(u).as_deref(), Some(h), "{u}");
        }
        assert_eq!(host("https://"), None);
        assert_eq!(host("file:///etc"), None);
    }

    #[test]
    fn trust_covers_only_what_it_names() {
        assert!(covers("*", "a.b") && covers("a.b", "a.b") && covers("*.a.b", "x.a.b") && covers("*.A.b", "a.b"));
        assert!(!covers("a.b", "x.a.b") && !covers("*.a.b", "xa.b") && !covers("", "a.b"));
    }
}
