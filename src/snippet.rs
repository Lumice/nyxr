//! Small text attachments, fetched only when their card is visible. The file
//! is always literal text. Links, mentions and markup aren't chat actions.
use crate::app::{Act, App};
use crate::canvas::Rect;
use crate::model::{Attachment, Id};
use crate::net::{Ev, Http};
use crate::view::{Face, Part, Pk};
use std::collections::HashMap;
use std::io::Read;

const LIMIT: u64 = 128 << 10;
const LINES: usize = 6;
const EXPANDED: usize = 100;
const CACHE: usize = 48;

pub struct Preview {
    text: String,
    expanded: bool,
    clipped: bool,
}

enum State {
    Loading,
    Failed,
    Ready(Preview),
}

#[derive(Default)]
pub struct Files(HashMap<(Id, Id), State>);

fn extension(file: &Attachment) -> &str {
    file.filename.rsplit('.').next().unwrap_or("")
}

fn eligible(file: &Attachment, http: &Http) -> bool {
    let url = &file.media.proxy_url;
    let here = |root: &str| {
        !root.is_empty() && url.strip_prefix(root.trim_end_matches('/')).is_some_and(|s| s.starts_with('/'))
    };
    if file.id == 0 || file.size == 0 || file.size > LIMIT || !(here(&http.media) || here(&http.api)) {
        return false;
    }
    let mime = file.media.content_type.split(';').next().unwrap_or("");
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/ld+json"
                | "application/xml"
                | "application/javascript"
                | "application/x-sh"
                | "application/x-shellscript"
                | "application/x-bash"
                | "application/sql"
                | "application/x-yaml"
        )
        || matches!(
            extension(file).to_ascii_lowercase().as_str(),
            "txt"
                | "md"
                | "markdown"
                | "log"
                | "json"
                | "js"
                | "jsx"
                | "ts"
                | "tsx"
                | "py"
                | "java"
                | "c"
                | "cc"
                | "cpp"
                | "h"
                | "hpp"
                | "cs"
                | "css"
                | "scss"
                | "html"
                | "htm"
                | "xml"
                | "yml"
                | "yaml"
                | "sh"
                | "bash"
                | "ps1"
                | "go"
                | "rb"
                | "php"
                | "rust"
                | "rs"
                | "sql"
                | "ini"
                | "cfg"
                | "conf"
                | "csv"
                | "toml"
                | "dockerfile"
        )
}

fn read(input: impl Read, size: Option<u64>) -> Option<Preview> {
    if size.is_some_and(|n| n > LIMIT) {
        return None;
    }
    let mut bytes = Vec::new();
    input.take(LIMIT).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.contains(&0) || bytes.len() == LIMIT as usize && size != Some(LIMIT) {
        return None;
    }
    let s = std::str::from_utf8(&bytes).ok()?.trim_start_matches('\u{feff}');
    // Bound shaping as well as network traffic, even for one minified line.
    let mut text = String::new();
    let mut clipped = false;
    for (i, line) in s.lines().enumerate() {
        if i >= EXPANDED || text.len() >= 16 << 10 {
            clipped = true;
            break;
        }
        if i != 0 {
            text.push('\n');
        }
        let mut chars = line.chars();
        text.extend(chars.by_ref().take(240));
        if chars.next().is_some() {
            text.push_str("...");
            clipped = true;
        }
    }
    Some(Preview { text, expanded: false, clipped })
}

impl App {
    pub fn fetch_text(&mut self, msg: Id, id: Id, url: &str) {
        let map = &mut self.file_text.0;
        if map.contains_key(&(msg, id))
            || map.len() >= CACHE
            || map.values().filter(|v| matches!(v, State::Loading)).count() >= 2
        {
            return;
        }
        map.insert((msg, id), State::Loading);
        let url = url.to_owned();
        self.net.side(move |h| {
            let got = h.media_request(&url, None).ok().and_then(|mut response| {
                let size = response.headers().get("content-length").and_then(|s| s.to_str().ok()?.parse().ok());
                read(response.body_mut().as_reader(), size)
            });
            Some(Ev::FileText(msg, id, got))
        });
    }

    pub fn received_text(&mut self, msg: Id, id: Id, got: Option<Preview>) {
        if let Some(slot) = self.file_text.0.get_mut(&(msg, id)) {
            *slot = got.map_or(State::Failed, State::Ready);
            self.lay.forget(msg);
            self.all();
        }
    }

    pub fn expand_text(&mut self, msg: Id, id: Id) {
        if let Some(State::Ready(p)) = self.file_text.0.get_mut(&(msg, id)) {
            p.expanded = !p.expanded;
            self.lay.forget(msg);
            self.all();
        }
    }

    pub(crate) fn file_preview(&mut self, out: &mut Vec<Part>, file: &Attachment, msg: Id, r: Rect) -> i32 {
        if !eligible(file, &self.net.http) {
            return r.bottom();
        }
        let t = self.theme.clone();
        let c = &t.colors;
        let pad = self.px(8.);
        let y = r.bottom();
        let button = |y| Rect::new(r.x, y, r.w, self.px(28.));
        let p = match self.file_text.0.get(&(msg, file.id)) {
            Some(State::Ready(p)) => p,
            Some(State::Failed) => {
                let r = button(y);
                out.push(Part { r, k: Pk::Centre("Preview unavailable".into(), Face::Small, c.muted), act: None });
                return r.bottom();
            }
            _ => {
                if self.file_text.0.len() < CACHE {
                    out.push(Part { r, k: Pk::LoadText(file.id, file.media.proxy_url.clone()), act: None });
                }
                return y;
            }
        };
        let expanded = p.expanded;
        let clipped = p.clipped;
        let more = p.text.lines().nth(LINES).is_some();
        let limit = if expanded { EXPANDED } else { LINES };
        let sample = p.text.lines().take(limit).collect::<Vec<_>>().join("\n");
        let runs = crate::text::tinted(extension(file), &self.veil(&sample));
        let block = self.rich(&runs, t.fonts.size * 0.9, c.code_text, (r.w - 2 * pad).max(1), 0, false);
        let area = Rect::new(r.x, y, r.w, block.h + 2 * pad);
        out.push(Part { r: area, k: Pk::Box(c.border, c.code_bg, self.px(t.shape.radius as f32)), act: None });
        out.push(Part { r: area.inset(pad), k: Pk::Text(block, c.code_text), act: None });
        let mut y = area.bottom();
        if more || clipped {
            let r = Rect::new(r.x, y, r.w, self.px(28.));
            let (k, act) = if more {
                let label = match (expanded, clipped) {
                    (false, _) => "Show more",
                    (true, true) => "Partial preview   Show less",
                    (true, false) => "Show less",
                };
                (Pk::Button(label.into(), false), Some(Act::ExpandText(msg, file.id)))
            } else {
                (Pk::Centre("Partial preview".into(), Face::Small, c.muted), None)
            };
            out.push(Part { r, k, act });
            y = r.bottom();
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_file_previews_follow_streamer_mode() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.0);
        a.headless = true;
        let mut file = Attachment { id: 2, size: 23, filename: "sample.txt".into(), ..Default::default() };
        file.media.proxy_url = format!("{}/sample.txt", a.net.http.api);
        let sample = "fluxer.example/abc";
        a.file_text.0.insert((1, 2), State::Ready(read(sample.as_bytes(), None).unwrap()));
        for (streamer, expected) in [(false, sample), (true, "(invite hidden)")] {
            a.cfg.streamer = streamer;
            let mut parts = vec![];
            a.file_preview(&mut parts, &file, 1, Rect::new(0, 0, 480, 40));
            let Pk::Text(text, _) = &parts[1].k else { panic!() };
            assert_eq!(text.buf.lines[0].text(), expected);
        }
    }

    #[test]
    fn unknown_and_wrong_sizes_cannot_read_past_the_preview_limit() {
        let bytes = vec![b'x'; LIMIT as usize + 100];
        for size in [None, Some(12), Some(LIMIT + 1)] {
            let mut input = bytes.as_slice();
            assert!(read(&mut input, size).is_none());
            assert!(input.len() >= 100);
            if size == Some(LIMIT + 1) {
                assert_eq!(input.len(), bytes.len());
            }
        }
        assert!(read(&b"abc\0binary"[..], None).is_none());
        let p = read(&b"\xef\xbb\xbfhello\r\nworld"[..], None).unwrap();
        assert_eq!(p.text, "hello\nworld");
        let p = read("line\n".repeat(200).as_bytes(), None).unwrap();
        assert_eq!(p.text.lines().count(), 100);
        assert!(p.clipped);
    }
}
