use super::{decode, hash, keep, media_key, place, reel, stored, Decoded, ImgReq, DISK_CAP, ENTRIES, NEW, RETRY};
use crate::model::GifFormat;
use crate::net::Http;
use crate::view::sized;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PICKER_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct PreviewSource {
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
pub struct PreviewReq {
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
        self.fetch_in(http, failed, Some(PICKER_TIMEOUT), wanted, |url| place(&http.origin, url)).0
    }

    pub(crate) fn fetch_message(
        &self,
        http: &Http,
        failed: &PreviewFailures,
        wanted: impl Fn() -> bool,
    ) -> (Option<Decoded>, bool) {
        self.fetch_in(http, failed, None, wanted, |url| place(&http.origin, url))
    }

    pub(super) fn fetch_in(
        &self,
        http: &Http,
        failed: &PreviewFailures,
        limit: Option<Duration>,
        wanted: impl Fn() -> bool,
        path: impl Fn(&str) -> std::path::PathBuf,
    ) -> (Option<Decoded>, bool) {
        let (w, h) = (self.w, self.h);
        let image = |url, animate| ImgReq { url, w, h, animate };
        let load = |r: &ImgReq| {
            let url = r.film_url().unwrap_or(&r.url);
            if !wanted() {
                return Err(Failure::Bad);
            }
            failed.load(http, r, url, &path(url), limit)
        };
        let mut first_still = None;
        let mut retry = false;
        if self.animate {
            let mut try_moving = |r: ImgReq| match load(&r) {
                Ok(d @ Decoded::Anim(_)) => Some(d),
                Ok(d @ Decoded::Still(_)) => {
                    first_still.get_or_insert(d);
                    None
                }
                Err(failure) => {
                    retry |= failure == Failure::Transit;
                    None
                }
            };
            for s in self.sources.iter().filter(|s| !s.film) {
                if let Some(d) =
                    try_moving(image(sized(&s.url, w, true), true)).or_else(|| try_moving(image(s.url.clone(), true)))
                {
                    return (Some(d), false);
                }
            }
            for s in self.sources.iter().filter(|s| s.film) {
                if let Some(d) = try_moving(ImgReq::film(&s.url, w, h)) {
                    return (Some(d), false);
                }
            }
        }
        if first_still.is_some() {
            return (first_still, retry);
        }
        for s in &self.sources {
            if let Some(d) = load(&image(sized(&s.url, w, false), false))
                .ok()
                .or_else(|| (!s.film).then(|| load(&image(s.url.clone(), false)).ok()).flatten())
            {
                return (Some(d), retry);
            }
        }
        // A server may have no still from a film.
        let still = self.sources.iter().filter(|s| s.film).find_map(|s| {
            load(&ImgReq::film(&s.url, w, h)).ok().map(|d| match d {
                Decoded::Anim(m) => Decoded::Still(m.first),
                d => d,
            })
        });
        (still, retry)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure {
    Transit,
    Bad,
}

#[derive(Default)]
pub struct PreviewFailures(Mutex<HashMap<u64, (Instant, Failure)>>);

impl PreviewFailures {
    fn recent(&self, key: u64) -> Option<Failure> {
        self.0.lock().unwrap().get(&key).filter(|(t, _)| t.elapsed() < RETRY).map(|(_, f)| *f)
    }

    fn note(&self, key: u64, failure: Failure) -> Failure {
        let mut failed = self.0.lock().unwrap();
        if failed.len() >= ENTRIES {
            failed.retain(|_, (t, _)| t.elapsed() < RETRY);
        }
        if failed.len() < ENTRIES {
            failed.insert(key, (Instant::now(), failure));
        }
        failure
    }

    fn load(
        &self,
        http: &Http,
        r: &ImgReq,
        url: &str,
        path: &Path,
        limit: Option<Duration>,
    ) -> Result<Decoded, Failure> {
        let key = r.key();
        if let Some(failure) = self.recent(key) {
            return Err(failure);
        }
        let most = if r.film_url().is_some() { reel::FILE } else { 24 << 20 };
        if path.metadata().is_ok_and(|m| m.len() <= most) {
            if let Some(d) = stored(path).and_then(|b| decode(b, r, path)) {
                return Ok(d);
            }
        }
        let address = hash(("preview address", media_key(url)));
        if let Some(failure) = self.recent(address) {
            return Err(failure);
        }
        let bytes = http
            .preview_bytes(url, most, limit)
            .map_err(|why| self.note(address, if why.retryable() { Failure::Transit } else { Failure::Bad }))?;
        keep(path, &bytes, DISK_CAP, &NEW);
        decode(bytes, r, path).ok_or_else(|| self.note(key, Failure::Bad))
    }
}
