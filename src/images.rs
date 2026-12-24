//! Pictures are asked for at the size they are drawn, and only drawn ones stay
//! in memory. Animations keep the compressed file and a single decoded frame.

use crate::canvas::Img;
use crate::net::Http;
use image::{codecs, imageops, AnimationDecoder, Frames, ImageDecoder, RgbaImage};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Hash)]
pub struct ImgReq {
    pub url: String,
    pub w: u32,
    pub h: u32,
    pub animate: bool,
}

/// Signature parameters change on every fetch of a message, so they are left
/// out of the identity of a picture.
fn stable(url: &str) -> String {
    let Some((base, q)) = url.split_once('?') else { return url.into() };
    let keep: Vec<&str> =
        q.split('&').filter(|p| !["ex=", "is=", "hm=", "mt="].iter().any(|s| p.starts_with(s))).collect();
    format!("{base}?{}", keep.join("&"))
}

fn hash(t: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

impl ImgReq {
    pub fn key(&self) -> u64 {
        hash((stable(&self.url), self.w, self.h, self.animate))
    }
}

pub enum Decoded {
    Still(Img),
    Anim(Arc<[u8]>),
}

const DISK_CAP: u64 = 64 << 20;

fn cache_dir() -> std::path::PathBuf {
    crate::cache_dir().join("img")
}

/// Drops the least recently written files once the folder is over its cap.
pub fn prune_disk() {
    let Ok(rd) = std::fs::read_dir(cache_dir()) else { return };
    let mut files: Vec<(SystemTime, u64, std::path::PathBuf)> = rd
        .flatten()
        .filter_map(|e| e.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len(), e.path()))))
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= DISK_CAP {
            break;
        }
        let _ = std::fs::remove_file(path);
        total -= len;
    }
}

pub fn fetch(h: &Http, r: &ImgReq) -> Option<Decoded> {
    let path = cache_dir().join(format!("{:016x}", hash(stable(&r.url))));
    if let Some(d) = std::fs::read(&path).ok().and_then(|b| decode(b, r)) {
        return Some(d);
    }
    let bytes = h.media_bytes(&r.url).ok()?;
    let _ = std::fs::create_dir_all(cache_dir());
    let tmp = path.with_extension(format!("{:?}", std::thread::current().id()).replace(['(', ')'], ""));
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
    decode(bytes, r)
}

fn limits() -> image::Limits {
    let mut l = image::Limits::default();
    l.max_image_width = Some(8192);
    l.max_image_height = Some(8192);
    l.max_alloc = Some(96 << 20);
    l
}

fn decode(bytes: Vec<u8>, r: &ImgReq) -> Option<Decoded> {
    if r.animate && is_animated(&bytes) {
        return Some(Decoded::Anim(bytes.into()));
    }
    let mut rd = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format().ok()?;
    rd.limits(limits());
    Some(Decoded::Still(fit(rd.decode().ok()?.into_rgba8(), r.w, r.h)))
}

fn is_animated(b: &[u8]) -> bool {
    if b.starts_with(b"GIF8") {
        return true;
    }
    codecs::webp::WebPDecoder::new(Cursor::new(b)).is_ok_and(|d| d.has_animation())
}

/// Scales to exactly w by h, cropping the longer side, and premultiplies.
fn fit(im: RgbaImage, w: u32, h: u32) -> Img {
    let (iw, ih) = im.dimensions();
    let (w, h) = (w.max(1), h.max(1));
    if (iw, ih) == (w, h) {
        return premul(&im);
    }
    let (cw, ch) = if iw as u64 * h as u64 > ih as u64 * w as u64 {
        (((ih as u64 * w as u64) / h as u64).max(1) as u32, ih)
    } else {
        (iw, ((iw as u64 * h as u64) / w as u64).clamp(1, ih as u64) as u32)
    };
    let view = imageops::crop_imm(&im, (iw - cw) / 2, (ih - ch) / 2, cw, ch).to_image();
    drop(im);
    if w < cw {
        premul(&imageops::thumbnail(&view, w, h))
    } else {
        premul(&imageops::resize(&view, w, h, imageops::FilterType::Triangle))
    }
}

fn premul(im: &RgbaImage) -> Img {
    let px = im
        .pixels()
        .map(|p| {
            let [r, g, b, a] = p.0.map(|v| v as u32);
            (a << 24) | ((r * a / 255) << 16) | ((g * a / 255) << 8) | (b * a / 255)
        })
        .collect();
    Img { w: im.width(), h: im.height(), px }
}

pub struct Anim {
    bytes: Arc<[u8]>,
    frames: Option<Frames<'static>>,
    pub cur: Img,
    pub next: Instant,
    w: u32,
    h: u32,
}

fn frames(b: &Arc<[u8]>) -> Option<Frames<'static>> {
    let c = Cursor::new(b.clone());
    if b.starts_with(b"GIF8") {
        let mut d = codecs::gif::GifDecoder::new(c).ok()?;
        d.set_limits(limits()).ok()?;
        Some(d.into_frames())
    } else {
        let mut d = codecs::webp::WebPDecoder::new(c).ok()?;
        d.set_limits(limits()).ok()?;
        Some(d.into_frames())
    }
}

impl Anim {
    fn new(bytes: Arc<[u8]>, w: u32, h: u32) -> Option<Anim> {
        let frames = frames(&bytes);
        let mut a = Anim { bytes, frames, cur: Img { w: 0, h: 0, px: vec![] }, next: Instant::now(), w, h };
        a.step(Instant::now());
        (a.cur.w > 0).then_some(a)
    }

    /// Decodes the following frame, starting over at the end.
    pub fn step(&mut self, now: Instant) {
        for _ in 0..2 {
            if let Some(Ok(f)) = self.frames.as_mut().and_then(|f| f.next()) {
                let (n, d) = f.delay().numer_denom_ms();
                let ms = (n / d.max(1)) as u64;
                // Browsers treat very short delays as 100 ms.
                self.next = now + Duration::from_millis(if ms <= 10 { 100 } else { ms });
                self.cur = fit(f.into_buffer(), self.w, self.h);
                return;
            }
            self.frames = frames(&self.bytes);
        }
        self.next = now + Duration::from_secs(3600);
    }

    /// Frees the decoder while nothing is looking at the animation.
    pub fn rest(&mut self) {
        self.frames = None;
    }
}

pub enum Pic {
    Loading,
    Failed(Instant),
    Still(Img),
    Anim(Box<Anim>),
}

struct Entry {
    pic: Pic,
    used: u64,
    size: (u32, u32),
}

/// Decoded pictures, dropped oldest first once they pass the budget.
#[derive(Default)]
pub struct Store {
    map: HashMap<u64, Entry>,
    pub frame: u64,
}

const BUDGET: usize = 20 << 20;

impl Store {
    pub fn insert(&mut self, key: u64, d: Option<Decoded>) {
        let Some(e) = self.map.get_mut(&key) else { return };
        e.pic = match d {
            Some(Decoded::Still(i)) => Pic::Still(i),
            Some(Decoded::Anim(b)) => {
                Anim::new(b, e.size.0, e.size.1).map_or(Pic::Failed(Instant::now()), |a| Pic::Anim(Box::new(a)))
            }
            None => Pic::Failed(Instant::now()),
        };
    }

    /// The picture for a request, plus whether it still has to be fetched.
    pub fn get(&mut self, r: &ImgReq) -> (u64, &Pic, bool) {
        let key = r.key();
        let frame = self.frame;
        let mut fresh = false;
        let e = self.map.entry(key).or_insert_with(|| {
            fresh = true;
            Entry { pic: Pic::Loading, used: 0, size: (r.w, r.h) }
        });
        if matches!(e.pic, Pic::Failed(t) if t.elapsed() > Duration::from_secs(60)) {
            e.pic = Pic::Loading;
            fresh = true;
        }
        e.used = frame;
        (key, &e.pic, fresh)
    }

    pub fn anim(&mut self, key: u64) -> Option<&mut Anim> {
        match &mut self.map.get_mut(&key)?.pic {
            Pic::Anim(a) => Some(a),
            _ => None,
        }
    }

    pub fn evict(&mut self) {
        let size = |p: &Pic| match p {
            Pic::Still(i) => i.px.len() * 4,
            // The decoder holds about two more canvases while it runs.
            Pic::Anim(a) => a.bytes.len() + a.cur.px.len() * if a.frames.is_some() { 12 } else { 4 },
            _ => 0,
        };
        let frame = self.frame;
        for e in self.map.values_mut() {
            if let (Pic::Anim(a), true) = (&mut e.pic, e.used + 60 < frame) {
                a.rest();
            }
        }
        let mut total: usize = self.map.values().map(|e| size(&e.pic)).sum();
        if total <= BUDGET {
            return;
        }
        let mut old: Vec<(u64, u64)> = self
            .map
            .iter()
            .filter(|(_, e)| e.used < frame && !matches!(e.pic, Pic::Loading))
            .map(|(k, e)| (e.used, *k))
            .collect();
        old.sort_unstable();
        for (_, k) in old {
            if total <= BUDGET {
                break;
            }
            total -= self.map.remove(&k).map_or(0, |e| size(&e.pic));
        }
    }

    pub fn clear(&mut self) {
        self.map.retain(|_, e| matches!(e.pic, Pic::Loading));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif(frames: usize) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = codecs::gif::GifEncoder::new(&mut out);
            for i in 0..frames {
                let im = RgbaImage::from_pixel(8, 4, image::Rgba([i as u8 * 90, 0, 0, 255]));
                e.encode_frame(image::Frame::from_parts(im, 0, 0, image::Delay::from_numer_denom_ms(50, 1))).unwrap();
            }
        }
        out
    }

    #[test]
    fn animation_loops_with_one_frame_in_memory() {
        let mut a = Anim::new(gif(3).into(), 4, 2).unwrap();
        let first = a.cur.px[0];
        let now = Instant::now();
        a.step(now);
        assert_ne!(a.cur.px[0], first);
        assert_eq!(a.next, now + Duration::from_millis(50));
        a.step(now);
        a.step(now);
        assert_eq!((a.cur.px[0], a.cur.w, a.cur.h), (first, 4, 2));
    }

    #[test]
    fn a_new_signature_is_the_same_picture() {
        let r = |q: &str| ImgReq { url: format!("https://m/a.png?{q}width=5"), w: 5, h: 5, animate: false }.key();
        assert_eq!(r("ex=1&hm=2&"), r("ex=9&hm=8&"));
        assert_ne!(r("x=1&"), r(""));
    }

    #[test]
    fn eviction_spares_what_was_just_drawn() {
        let mut s = Store::default();
        for i in 0..40u32 {
            s.frame = i as u64;
            let r = ImgReq { url: format!("u{i}"), w: 512, h: 512, animate: false };
            let k = s.get(&r).0;
            s.insert(k, Some(Decoded::Still(Img { w: 512, h: 512, px: vec![0; 512 * 512] })));
        }
        s.evict();
        assert_eq!(s.map.len(), 20);
        assert!(s.map.values().any(|e| e.used == 39));
    }

    #[test]
    fn broken_files_do_not_panic() {
        let r = ImgReq { url: String::new(), w: 5, h: 5, animate: true };
        assert!(decode(b"GIF89a".to_vec(), &r).is_some_and(|d| match d {
            Decoded::Anim(b) => Anim::new(b, 5, 5).is_none(),
            _ => false,
        }));
        assert!(decode(b"nope".to_vec(), &r).is_none());
    }
}
