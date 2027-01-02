use super::{decode, hash, keep, media_key, place, reel, stored, Decoded, ImgReq, DISK_CAP, ENTRIES, NEW, RETRY};
use crate::model::GifFormat;
use crate::net::Http;
use crate::view::sized;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone)]
pub(crate) struct PreviewSource {
    url: String,
    film: bool,
}

impl PreviewSource {
    pub fn into_url(self) -> String {
        self.url
    }

    pub fn formats(http: &Http, formats: &HashMap<String, GifFormat>, width: u32) -> Vec<Self> {
        let mut ordered: Vec<_> = formats
            .iter()
            .flat_map(|(name, f)| {
                [(f.proxy_src.as_str(), ""), ("", f.src.as_str())].into_iter().filter_map(move |(proxy, src)| {
                    let url = http.preview_source(proxy, src)?;
                    let size = match f.width {
                        0 => (2, 0),
                        w if w >= width => (0, w),
                        w => (1, width - w),
                    };
                    let priority = match name.as_str() {
                        n if n.ends_with("webp") || n.ends_with("webm") => 0,
                        _ => 1,
                    };
                    let film = Self::is_film(name, &url);
                    Some(((size, priority, name, proxy.is_empty()), Self { url, film }))
                })
            })
            .collect();
        ordered.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut sources = Vec::new();
        for (_, source) in ordered {
            Self::add(&mut sources, source);
        }
        sources
    }

    pub fn fallback(sources: &mut Vec<Self>, http: &Http, proxy: &str, src: &str, content_type: &str) {
        for (proxy, src) in [(proxy, ""), ("", src)] {
            if let Some(url) = http.preview_source(proxy, src) {
                let film = content_type.starts_with("video/") || Self::is_film("", &url);
                Self::add(sources, Self { url, film });
            }
        }
    }

    fn add(sources: &mut Vec<Self>, source: Self) {
        if !sources.iter().any(|s| s.url == source.url) {
            sources.push(source);
        }
    }

    fn is_film(name: &str, url: &str) -> bool {
        let path = url.split('?').next().unwrap_or_default().to_ascii_lowercase();
        ["mp4", "webm", "mov", "m4v"]
            .iter()
            .any(|&ext| name.ends_with(ext) || path.strip_suffix(ext).is_some_and(|p| p.ends_with('.')))
    }
}

#[derive(Clone)]
pub(crate) struct PreviewReq {
    pub sources: Vec<PreviewSource>,
    pub w: u32,
    pub h: u32,
    pub animate: bool,
}

impl PreviewReq {
    pub fn key(&self) -> u64 {
        let mut key = hash(("preview", self.w, self.h, self.animate));
        for s in &self.sources {
            key = hash((key, media_key(&s.url), s.film));
        }
        key
    }

    pub fn fetch(&self, http: &Http, failed: &PreviewFailures, wanted: impl Fn() -> bool) -> Option<Decoded> {
        self.fetch_in(http, failed, wanted, |url| place(&http.origin, url))
    }

    pub(super) fn fetch_in(
        &self,
        http: &Http,
        failed: &PreviewFailures,
        wanted: impl Fn() -> bool,
        path: impl Fn(&str) -> std::path::PathBuf,
    ) -> Option<Decoded> {
        let (w, h) = (self.w, self.h);
        let image = |url, animate| ImgReq { url, w, h, animate };
        let load = |r: &ImgReq| {
            let url = r.film_url().unwrap_or(&r.url);
            wanted().then(|| failed.load(http, r, url, &path(url))).flatten()
        };
        let mut first_still = None;
        if self.animate {
            let mut try_moving = |r: ImgReq| match load(&r) {
                d @ Some(Decoded::Anim(_)) => d,
                Some(Decoded::Still(_)) => {
                    first_still.get_or_insert(r);
                    None
                }
                None => None,
            };
            for s in self.sources.iter().filter(|s| !s.film) {
                if let Some(d) =
                    try_moving(image(sized(&s.url, w, true), true)).or_else(|| try_moving(image(s.url.clone(), true)))
                {
                    return Some(d);
                }
            }
            for s in self.sources.iter().filter(|s| s.film) {
                if let Some(d) = try_moving(ImgReq::film(&s.url, w, h)) {
                    return Some(d);
                }
            }
        }
        if let Some(d) = first_still.as_ref().and_then(&load) {
            return Some(d);
        }
        for s in &self.sources {
            if let Some(d) = load(&image(sized(&s.url, w, false), false))
                .or_else(|| (!s.film).then(|| load(&image(s.url.clone(), false))).flatten())
            {
                return Some(d);
            }
        }
        // A server may have no still from a film.
        self.sources.iter().filter(|s| s.film).find_map(|s| {
            load(&ImgReq::film(&s.url, w, h)).map(|d| match d {
                Decoded::Anim(m) => Decoded::Still(m.first),
                d => d,
            })
        })
    }
}

#[derive(Default)]
pub(crate) struct PreviewFailures(Mutex<HashMap<u64, Instant>>);

impl PreviewFailures {
    fn recent(&self, key: u64) -> bool {
        self.0.lock().unwrap().get(&key).is_some_and(|t| t.elapsed() < RETRY)
    }

    fn note(&self, key: u64) {
        let mut failed = self.0.lock().unwrap();
        if failed.len() >= ENTRIES {
            failed.retain(|_, t| t.elapsed() < RETRY);
        }
        if failed.len() < ENTRIES {
            failed.insert(key, Instant::now());
        }
    }

    fn load(&self, http: &Http, r: &ImgReq, url: &str, path: &Path) -> Option<Decoded> {
        let key = r.key();
        if self.recent(key) {
            return None;
        }
        let most = if r.film_url().is_some() { reel::FILE } else { 24 << 20 };
        if path.metadata().is_ok_and(|m| m.len() <= most) {
            if let Some(d) = stored(path).and_then(|b| decode(b, r, path)) {
                return Some(d);
            }
        }
        let address = hash(("preview address", media_key(url)));
        if self.recent(address) {
            return None;
        }
        let Ok(bytes) = http.preview_bytes(url, most) else {
            self.note(address);
            return None;
        };
        keep(path, &bytes, DISK_CAP, &NEW);
        let d = decode(bytes, r, path);
        if d.is_none() {
            self.note(key);
        }
        d
    }
}
