//! Saving pictures, GIFs and files to the favourites of the account, and
//! knowing which of those on screen are saved already.

use crate::app::App;
use crate::model::{Embed, Favorite, Id};
use crate::net::{enc, Ev};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

/// Something that can be saved.
#[derive(Clone, Debug)]
pub struct Keep {
    /// What the server is told about it.
    source: Value,
    /// What it can be recognised by. The same GIF has many messages.
    keys: Vec<u64>,
}

/// What is saved. Only asked for once a star shows, and only the keys stay.
#[derive(Default)]
pub struct Kept {
    /// The item for each key, 0 while the server has not answered yet.
    ids: HashMap<u64, Id>,
    /// When the list was asked for.
    asked: Option<Instant>,
    known: bool,
}

fn key(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn url_keys(url: &str) -> Vec<u64> {
    if url.is_empty() {
        return vec![];
    }
    let mut u = url.split('#').next().unwrap_or(url);
    // Links to uploaded files are signed anew each time.
    if u.contains("/attachments/") {
        u = u.split('?').next().unwrap_or(u);
    }
    let mut v = vec![key(&format!("u:{u}"))];
    let path = u.split('?').next().unwrap_or(u).trim_start_matches("https://").trim_start_matches("www.");
    let mut parts = path.trim_end_matches('/').split('/');
    let host = parts.next().unwrap_or("");
    let provider = match host {
        "klipy.com" => "klipy",
        "tenor.com" => "tenor",
        _ => return v,
    };
    let kind = parts.find(|p| matches!(*p, "gif" | "gifs" | "clip" | "clips" | "view"));
    if let (Some(_), Some(slug)) = (kind, parts.next()) {
        v.push(provider_key(provider, slug));
    }
    v
}

fn provider_key(provider: &str, slug: &str) -> u64 {
    key(&format!("p:{}:{}", provider.to_lowercase(), slug.trim_start_matches("view/")))
}

impl Keep {
    pub fn file(chan: Id, msg: Id, file: Id, url: &str) -> Keep {
        let source = json!({"type": "attachment", "channel_id": chan.to_string(), "message_id": msg.to_string(),
            "attachment_id": file.to_string()});
        let mut keys = vec![key(&format!("a:{file}"))];
        keys.extend(url_keys(url));
        Keep { source, keys }
    }

    pub fn embed(chan: Id, msg: Id, n: usize, e: &Embed) -> Keep {
        let source = json!({"type": "embed", "channel_id": chan.to_string(), "message_id": msg.to_string(),
            "embed_index": n});
        let mut keys = vec![key(&format!("e:{chan}:{msg}:{n}"))];
        // The address of an article is not that of its picture.
        if matches!(e.kind.as_str(), "gifv" | "image" | "video") {
            keys.extend(url_keys(&e.url));
        }
        for m in [&e.image, &e.video, &e.thumbnail].into_iter().flatten() {
            keys.extend(url_keys(&m.url));
        }
        Keep { source, keys }
    }

    pub fn gif(provider: &str, slug: &str, url: &str) -> Keep {
        let mut keys = vec![provider_key(provider, slug)];
        keys.extend(url_keys(url));
        Keep { source: json!({"type": "provider", "provider": provider, "slug": slug, "url": url}), keys }
    }

    /// For what was forwarded, whose message may be out of reach.
    pub fn url(url: &str) -> Keep {
        Keep { source: json!({"type": "url", "url": url}), keys: url_keys(url) }
    }
}

fn keys_of(f: &Favorite) -> Vec<u64> {
    let s = &f.source;
    let mut keys = url_keys(&s.url);
    keys.extend(url_keys(&f.url));
    if s.attachment_id != 0 {
        keys.push(key(&format!("a:{}", s.attachment_id)));
    }
    if let (true, Some(n)) = (s.message_id != 0, s.embed_index) {
        keys.push(key(&format!("e:{}:{}:{n}", s.channel_id, s.message_id)));
    }
    if !s.provider.is_empty() && !s.slug.is_empty() {
        keys.push(provider_key(&s.provider, &s.slug));
    }
    keys
}

impl Kept {
    /// The saved item this is, if it is one.
    pub fn find(&self, k: &Keep) -> Option<Id> {
        k.keys.iter().find_map(|k| self.ids.get(k)).copied()
    }
    pub fn add(&mut self, f: &Favorite) {
        for k in keys_of(f) {
            self.ids.insert(k, f.id);
        }
    }
    pub fn drop(&mut self, gone: &[Id]) {
        self.ids.retain(|_, id| !gone.contains(id));
    }
    fn mark(&mut self, k: &Keep, id: Id) {
        self.ids.extend(k.keys.iter().map(|k| (*k, id)));
    }
    /// The server refused to save it.
    fn unmark(&mut self, k: &Keep) {
        self.ids.retain(|key, id| *id != 0 || !k.keys.contains(key));
    }
}

impl App {
    /// Asks what is saved, the first time that somebody could see it.
    pub fn kept_ask(&mut self) {
        if self.stars.known || self.stars.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
            return;
        }
        self.stars.asked = Some(Instant::now());
        self.net.side(|h| {
            #[derive(serde::Deserialize)]
            struct Page {
                items: Vec<Favorite>,
                #[serde(default)]
                next_cursor: Value,
            }
            let mut all = Kept { known: true, ..Default::default() };
            let mut path = "/users/@me/favorites?limit=500".to_string();
            // Far more than anybody has, in case the pages never end.
            for _ in 0..40 {
                let p = h.get::<Page>(&path).ok()?;
                p.items.iter().for_each(|f| all.add(f));
                let next = p.next_cursor.as_str().map(str::to_string);
                match next.or(p.next_cursor.as_u64().map(|n| n.to_string())) {
                    Some(c) => path = format!("/users/@me/favorites?limit=500&cursor={}", enc(&c)),
                    None => break,
                }
            }
            Some(Ev::KeptAll(Box::new(all)))
        });
    }

    pub fn kept_all(&mut self, mut all: Kept) {
        // What was saved while the list was on its way counts too.
        all.ids.extend(std::mem::take(&mut self.stars.ids));
        self.stars = all;
        self.all();
    }

    /// Saves something, or removes it when it is saved. The star shows the
    /// result; from a menu it needs to be `said`.
    pub fn keep(&mut self, k: Keep, said: bool) {
        match self.stars.find(&k) {
            // Still being saved.
            Some(0) => {}
            Some(id) => {
                self.unkeep(id);
                if said {
                    self.say("Removed from favourites");
                }
            }
            None => {
                self.stars.mark(&k, 0);
                self.net.job(move |h| {
                    let res = h
                        .call("POST", "/users/@me/favorites", Some(json!({"source": k.source})))
                        .and_then(|v| serde_json::from_slice::<Favorite>(&v).map_err(|e| e.to_string()));
                    Some(Ev::KeptOne { keep: Box::new(k), res: res.map(Box::new), said })
                });
            }
        }
        self.all();
    }

    pub fn kept_one(&mut self, k: &Keep, res: Result<Box<Favorite>, String>, said: bool) {
        match res {
            Ok(f) => {
                self.stars.mark(k, f.id);
                self.stars.add(&f);
                if said {
                    self.say("Added to favourites");
                }
            }
            Err(e) => {
                self.stars.unmark(k);
                self.say(e);
            }
        }
        self.all();
    }

    pub fn unkeep(&mut self, id: Id) {
        self.favs.retain(|f| f.id != id);
        self.stars.drop(&[id]);
        self.net.job(move |h| h.call("DELETE", &format!("/users/@me/favorites/{id}"), None).err().map(Ev::KeptLost));
        self.all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(source: Value, url: &str) -> Favorite {
        serde_json::from_value(json!({"id": "77", "kind": "gif", "url": url, "source": source})).unwrap()
    }

    #[test]
    fn the_same_thing_is_known_wherever_it_was_saved() {
        let gifv = |url: &str| Embed { kind: "gifv".into(), url: url.into(), ..Default::default() };
        let mut kept = Kept::default();
        kept.add(&saved(
            json!({"type": "provider", "provider": "klipy", "slug": "spin-x1", "url": null}),
            "https://a.b/c.webp",
        ));
        // Another message, the same GIF, also as it stands in the picker.
        for url in ["https://klipy.com/gifs/spin-x1", "https://www.klipy.com/gif/spin-x1?a=b"] {
            assert_eq!(kept.find(&Keep::embed(1, 2, 0, &gifv(url))), Some(77), "{url}");
        }
        assert_eq!(kept.find(&Keep::gif("klipy", "spin-x1", "")), Some(77));
        assert_eq!(kept.find(&Keep::embed(1, 2, 0, &gifv("https://klipy.com/gifs/other"))), None);
        assert_eq!(kept.find(&Keep::embed(1, 2, 0, &gifv("https://tenor.com/view/spin-x1"))), None);
        kept.drop(&[77]);
        assert!(kept.ids.is_empty());

        let file = json!({"type": "attachment", "channel_id": "1", "message_id": "2", "attachment_id": "3"});
        kept.add(&saved(file, "https://f.x/attachments/1/3/a.gif?ex=1&hm=2"));
        assert_eq!(kept.find(&Keep::file(1, 2, 3, "")), Some(77));
        assert_eq!(kept.find(&Keep::url("https://f.x/attachments/1/3/a.gif?ex=9&hm=8")), Some(77));
        assert_eq!(kept.find(&Keep::file(1, 2, 4, "https://f.x/attachments/1/4/a.gif")), None);

        let embed = json!({"type": "embed", "channel_id": "5", "message_id": "6", "embed_index": 0, "slug": null});
        kept.add(&saved(embed, ""));
        assert_eq!(kept.find(&Keep::embed(5, 6, 0, &Embed::default())), Some(77));
        assert_eq!(kept.find(&Keep::embed(5, 6, 1, &Embed::default())), None);
    }

    #[test]
    fn a_refused_save_leaves_no_star() {
        let (k, other) = (Keep::url("https://a.b/c.gif"), Keep::url("https://a.b/d.gif"));
        let mut kept = Kept::default();
        kept.mark(&other, 5);
        kept.mark(&k, 0);
        assert_eq!(kept.find(&k), Some(0));
        kept.unmark(&k);
        assert_eq!((kept.find(&k), kept.find(&other)), (None, Some(5)));
    }
}
