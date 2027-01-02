//! Pictures are asked for at the size they are drawn, and only drawn ones stay
//! in memory. Animations keep the compressed file and a single decoded frame.
//!
//! Anyone can send a file, so what decoding it takes is worked out before it starts.

mod browse;
mod clipboard;

use crate::canvas::{Img, Rect};
use crate::net::{Http, Tx};
use image::{
    codecs, imageops, AnimationDecoder, DynamicImage, Frames, GenericImageView, ImageDecoder, ImageFormat, Rgba,
};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Cursor, Seek};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};

mod playback;
mod previews;
mod reel;
pub use playback::Ready;
use playback::{Request, Worker};
pub(crate) use previews::{PreviewFailures, PreviewReq, PreviewSource};
use reel::Reel;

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

pub(crate) fn media_key(url: &str) -> u64 {
    hash(stable(url))
}

/// Ends the address of a film that plays like a GIF.
const FILM: &str = "#film";
const GIF: &str = "#gif-preview";

impl ImgReq {
    /// A film without sound that plays over and over, like a GIF.
    pub fn film(url: &str, w: u32, h: u32) -> Self {
        Self { url: format!("{url}{FILM}"), w, h, animate: true }
    }

    fn film_url(&self) -> Option<&str> {
        self.url.strip_suffix(FILM)
    }

    pub fn gif(url: &str, w: u32, h: u32) -> Self {
        Self { url: format!("{url}{GIF}"), w, h, animate: true }
    }

    pub(crate) fn is_gif(&self) -> bool {
        self.url.ends_with(GIF)
    }

    pub(crate) fn gif_preview(&self, http: &Http) -> Option<PreviewReq> {
        let url = self.url.strip_suffix(GIF)?;
        let mut sources = Vec::new();
        PreviewSource::fallback(&mut sources, http, url, "", "");
        Some(PreviewReq { sources, w: self.w, h: self.h, animate: self.animate })
    }

    /// The same picture when it doesn't move.
    pub fn still(&self) -> Self {
        let url = match self.film_url() {
            Some(url) => crate::view::sized(url, self.w, false),
            None if self.url.ends_with(GIF) => self.url.clone(),
            None => self.url.replace("animated=true", "animated=false"),
        };
        Self { url, animate: false, ..*self }
    }

    pub fn key(&self) -> u64 {
        if let Some(url) = self.url.strip_suffix(GIF) {
            return hash((GIF, stable(url), self.w, self.h, self.animate));
        }
        hash((stable(&self.url), self.w, self.h, self.animate))
    }
}

pub enum Decoded {
    Still(Img),
    Anim(Moving),
}

/// An animation before it moves: its file and its first frame.
pub struct Moving {
    file: Source,
    first: Img,
    wait: Duration,
    canvas: usize,
    step: usize,
}

/// A large file stays on the disk, or a few long GIFs would fill the memory.
#[derive(Clone)]
enum Source {
    Memory(Arc<[u8]>),
    Disk(Arc<File>),
}

trait Input: BufRead + Seek + Send {}
impl<T: BufRead + Seek + Send> Input for T {}

impl Source {
    fn new(b: Vec<u8>, path: &Path) -> Source {
        let whole = |f: &File| b.len() > 256 << 10 && f.metadata().is_ok_and(|m| m.len() == b.len() as u64);
        match File::open(path).ok().filter(whole) {
            Some(f) => Source::Disk(Arc::new(f)),
            None => Source::Memory(b.into()),
        }
    }

    fn open(&self) -> Box<dyn Input> {
        match self {
            Source::Memory(b) => Box::new(Cursor::new(b.clone())),
            Source::Disk(f) => {
                let mut f = BufReader::new(f.clone());
                let _ = f.rewind();
                Box::new(f)
            }
        }
    }
}

const DISK_CAP: u64 = 256 << 20;
/// Files above this may take half of it together, so that they don't drive out the many
/// small ones.
const BIG: u64 = 1 << 20;
/// How long ago it may be that a file was last used before that is noted again.
const NOTED: Duration = Duration::from_secs(3600);
/// Sound up to this size stays there as well.
const SOUND: usize = 8 << 20;

/// Look after just the selected server's pictures.
pub fn prune_disk(origin: &str) {
    crate::os::close_dir(&crate::cache_dir());
    prune(&crate::instance::pictures(origin), DISK_CAP);
}

pub fn forget(origin: &str) {
    let _ = std::fs::remove_dir_all(crate::instance::pictures(origin));
}

/// Puts a file into the folder, and makes room now and then.
fn keep(path: &Path, bytes: &[u8], cap: u64, new: &AtomicU64) {
    let Some(dir) = path.parent() else { return };
    let _ = crate::os::own_dir(dir);
    let tmp = path.with_extension(format!("{:?}", std::thread::current().id()).replace(['(', ')'], ""));
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
    if new.fetch_add(bytes.len() as u64, Relaxed) > cap / 8 {
        new.store(0, Relaxed);
        prune(dir, cap);
    }
}

/// Drops the least recently used files once the folder is over its cap.
fn prune(dir: &Path, cap: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, std::path::PathBuf)> = rd
        .flatten()
        .filter_map(|e| e.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len(), e.path()))))
        .collect();
    files.sort();
    let mut drop_to = |cap: u64, least: u64| {
        let mut total: u64 = files.iter().filter(|f| f.1 > least).map(|f| f.1).sum();
        files.retain(|(_, len, path)| {
            let stays = total <= cap || *len <= least;
            if !stays {
                let _ = std::fs::remove_file(path);
                total -= len;
            }
            stays
        });
    };
    drop_to(cap / 2, BIG);
    drop_to(cap, 0);
}

fn place(origin: &str, url: &str) -> std::path::PathBuf {
    crate::instance::pictures(origin).join(format!("{:016x}", hash(stable(url))))
}

/// Reads a file from the folder, and notes that it is still of use.
fn stored(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    let old = |t: SystemTime| t.elapsed().is_ok_and(|d| d > NOTED);
    if path.metadata().and_then(|m| m.modified()).is_ok_and(old) {
        let _ = File::options().write(true).open(path).and_then(|f| f.set_modified(SystemTime::now()));
    }
    Some(bytes)
}

static NEW: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "android")]
pub fn cached(origin: &str, url: &str) -> Option<Vec<u8>> {
    let path = place(origin, url);
    (path.metadata().ok()?.len() <= 512 * 1024).then(|| stored(&path))?
}

/// Sound that was played before.
pub fn sound(origin: &str, url: &str) -> Option<Vec<u8>> {
    stored(&place(origin, url))
}

pub fn keep_sound(origin: &str, url: &str, bytes: &[u8]) {
    if !bytes.is_empty() && bytes.len() <= SOUND {
        keep(&place(origin, url), bytes, DISK_CAP, &NEW);
    }
}

pub fn fetch(h: &Http, r: &ImgReq) -> Option<Decoded> {
    // Where a film can't be played, it is a picture like that of any other.
    match r.film_url() {
        Some(url) => load(h, url, reel::FILE, r).or_else(|| fetch(h, &r.still())),
        None => load(h, &r.url, 24 << 20, r),
    }
}

fn load(h: &Http, url: &str, most: u64, r: &ImgReq) -> Option<Decoded> {
    let path = place(&h.origin, url);
    if let Some(d) = stored(&path).and_then(|b| decode(b, r, &path)) {
        return Some(d);
    }
    let bytes = h.media_within(url, most).ok()?;
    keep(&path, &bytes, DISK_CAP, &NEW);
    decode(bytes, r, &path)
}

/// What decoding a still picture may take for a moment. A photo of 40 megapixels fits.
pub(crate) const MOST: u64 = 128 << 20;
/// Pictures that take more than this are decoded one after the other.
const SMALL: u64 = 4 << 20;
static LARGE: Mutex<()> = Mutex::new(());

pub(crate) fn limits(alloc: u64) -> image::Limits {
    let mut l = image::Limits::default();
    l.max_image_width = Some(8192);
    l.max_image_height = Some(8192);
    l.max_alloc = Some(alloc);
    l
}

/// Decodes a file that is also at `path`, if it is in the cache.
fn decode(bytes: Vec<u8>, r: &ImgReq, path: &Path) -> Option<Decoded> {
    if reel::is_film(&bytes) {
        return film(bytes, r, path);
    }
    let kind = image::guess_format(&bytes).ok()?;
    let (dims, moves) = match kind {
        ImageFormat::Gif => (codecs::gif::GifDecoder::new(Cursor::new(&bytes)).ok()?.dimensions(), true),
        ImageFormat::WebP => {
            let d = codecs::webp::WebPDecoder::new(Cursor::new(&bytes)).ok()?;
            (d.dimensions(), d.has_animation())
        }
        _ => ((1, 1), false),
    };
    let area = dims.0 as u64 * dims.1 as u64;
    if area == 0 || r.w as u64 * r.h as u64 > 16 << 20 || kind == ImageFormat::WebP && !honest(&bytes, area) {
        return None;
    }
    // One canvas stays between two frames. The rest is only there during a step: the new
    // frame, how it looks on the canvas, and with WebP what it was unpacked from.
    let canvas = area * 4;
    let step = canvas * if kind == ImageFormat::Gif { 2 } else { 3 };
    if r.animate && moves && canvas <= RUNNING as u64 && step <= STEP as u64 {
        let _one = (canvas + step > SMALL).then(|| LARGE.lock());
        let file = Source::new(bytes, path);
        let mut all = frames(&file)?;
        // A broken file can give the same error without an end.
        let (first, wait) =
            all.by_ref().take(9).find_map(|f| f.ok()).map(|f| (fit_rgba(f.buffer(), r.w, r.h), delay(&f)))?;
        // Many a GIF is only a picture.
        if all.next().is_none() {
            return Some(Decoded::Still(first));
        }
        return Some(Decoded::Anim(Moving { file, first, wait, canvas: canvas as usize, step: step as usize }));
    }
    still(&bytes, kind, moves, u64::MAX, |im| Some(Decoded::Still(fit_dyn(&im, r.w, r.h))))
}

fn film(bytes: Vec<u8>, r: &ImgReq, path: &Path) -> Option<Decoded> {
    let small = area(r) * 4;
    if !r.animate || bytes.len() as u64 > reel::FILE || small * 2 > STEP as u64 {
        return None;
    }
    let _one = LARGE.lock();
    let len = bytes.len();
    let file = Source::new(bytes, path);
    let mut reel = Reel::open(&file, (r.w, r.h))?;
    let Reel::Film(film) = &reel else { return None };
    // A picture as it comes out of the decoder stays, and the file if it isn't on the disk.
    // A step adds two scaled ones. What the system's decoder holds comes on top.
    let held = if matches!(file, Source::Memory(_)) { len } else { 0 };
    let canvas = held + film.area() as usize * 3 / 2;
    let step = small as usize * 2;
    let (first, wait) = reel.next((r.w, r.h))?;
    if canvas > RUNNING || reel.next((r.w, r.h)).is_none() {
        return Some(Decoded::Still(first));
    }
    Some(Decoded::Anim(Moving { file, first, wait, canvas, step }))
}

fn area(r: &ImgReq) -> u64 {
    r.w as u64 * r.h as u64
}

/// The size to ask for so that an animation of `w` by `h` still moves. Each step of a
/// larger one would take more than its share of memory, so that is enlarged instead.
pub fn lively(w: u32, h: u32) -> (u32, u32) {
    let most = (STEP / 12) as f32 * 0.98;
    let k = (most / (w as f32 * h as f32).max(1.0)).sqrt().min(1.0);
    if k == 1.0 {
        return (w, h);
    }
    (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1))
}

fn still<R>(
    bytes: &[u8],
    kind: ImageFormat,
    moves: bool,
    max_pixels: u64,
    read: impl FnOnce(DynamicImage) -> Option<R>,
) -> Option<R> {
    read_still(bytes, kind, moves, max_pixels, false, |im, _| read(im))
}

pub(crate) fn read_still<R>(
    bytes: &[u8],
    kind: ImageFormat,
    moves: bool,
    max_pixels: u64,
    orient: bool,
    read: impl FnOnce(DynamicImage, image::metadata::Orientation) -> Option<R>,
) -> Option<R> {
    let mut rd = image::ImageReader::with_format(Cursor::new(bytes), kind);
    rd.limits(limits(MOST));
    let mut d = rd.into_decoder().ok()?;
    let (w, h) = d.dimensions();
    let extra = match kind {
        ImageFormat::Gif => 4,
        ImageFormat::WebP if moves => 12,
        ImageFormat::WebP => 5,
        ImageFormat::Jpeg if progressive(bytes) => 2 * d.color_type().channel_count() as u64,
        _ => 0,
    };
    let need = d.total_bytes() + w as u64 * h as u64 * extra;
    let area = u64::from(w) * u64::from(h);
    if area == 0 || need > MOST || area > max_pixels || kind == ImageFormat::WebP && !honest(bytes, area) {
        return None;
    }
    let _one = (need > SMALL).then(|| LARGE.lock());
    let turn = if orient { d.orientation().ok() } else { None };
    read(DynamicImage::from_decoder(d).ok()?, turn.unwrap_or(image::metadata::Orientation::NoTransforms))
}

/// Whether no frame of a WebP is larger than the picture claims to be. The library
/// unpacks a frame before it compares the two.
pub(crate) fn honest(b: &[u8], area: u64) -> bool {
    let word = |at: usize| b.get(at..at + 4).map_or(0, |v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]));
    let len = |at: usize| word(at + 4) as usize;
    let fine = |at: usize| {
        let size = word(at + 14);
        !b[at..].starts_with(b"VP8 ") || (size & 0x3fff) as u64 * (size >> 16 & 0x3fff) as u64 <= area
    };
    let mut at = 12;
    while at + 8 < b.len() {
        let next = at + 8 + len(at).next_multiple_of(2);
        if b[at..].starts_with(b"ANMF") {
            let mut inner = at + 24;
            if b.get(inner..).is_some_and(|b| b.starts_with(b"ALPH")) {
                inner += 8 + len(inner).next_multiple_of(2);
            }
            if inner < b.len() && !fine(inner) {
                return false;
            }
        }
        if !fine(at) {
            return false;
        }
        at = next;
    }
    true
}

pub(crate) fn lock_large() -> std::sync::MutexGuard<'static, ()> {
    LARGE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a JPEG comes in several passes, which are all kept until the last one.
fn progressive(b: &[u8]) -> bool {
    let mut at = 2;
    while let Some(&[0xff, kind, hi, lo]) = b.get(at..at + 4) {
        match kind {
            0xff => at += 1,
            0xc2 => return true,
            0xc0 | 0xc1 | 0xda => return false,
            _ => at += 2 + u16::from_be_bytes([hi, lo]) as usize,
        }
    }
    true
}

/// Scales to exactly w by h, cropping the longer side, and premultiplies.
fn crop_box(iw: u32, ih: u32, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let (cw, ch) = if iw as u64 * h as u64 > ih as u64 * w as u64 {
        (((ih as u64 * w as u64) / h as u64).max(1) as u32, ih)
    } else {
        (iw, ((iw as u64 * h as u64) / w as u64).clamp(1, ih as u64) as u32)
    };
    ((iw - cw) / 2, (ih - ch) / 2, cw, ch)
}

#[inline]
fn pack_rgba(r: u32, g: u32, b: u32, a: u32, opaque: &mut bool) -> u32 {
    if a == 255 {
        0xff00_0000 | (r << 16) | (g << 8) | b
    } else if a == 0 {
        *opaque = false;
        0
    } else {
        *opaque = false;
        (a << 24) | ((r * a / 255) << 16) | ((g * a / 255) << 8) | (b * a / 255)
    }
}

/// Crops an RGBA8 slice and premultiplies without intermediate buffers.
fn premul_rgba_crop(raw: &[u8], iw: u32, x0: u32, y0: u32, cw: u32, ch: u32) -> Img {
    let stride = iw as usize * 4;
    let x_off = x0 as usize * 4;
    let row_bytes = cw as usize * 4;
    let mut px = Vec::with_capacity(cw as usize * ch as usize);
    let mut opaque = true;
    for y in y0 as usize..(y0 + ch) as usize {
        let row = &raw[y * stride + x_off..][..row_bytes];
        for p in row.as_chunks::<4>().0 {
            px.push(pack_rgba(p[0] as u32, p[1] as u32, p[2] as u32, p[3] as u32, &mut opaque));
        }
    }
    Img { w: cw, h: ch, px, opaque }
}

/// Crops an RGB8 slice into an opaque premultiplied Img.
fn premul_rgb_crop(raw: &[u8], iw: u32, x0: u32, y0: u32, cw: u32, ch: u32) -> Img {
    let stride = iw as usize * 3;
    let x_off = x0 as usize * 3;
    let row_bytes = cw as usize * 3;
    let mut px = Vec::with_capacity(cw as usize * ch as usize);
    for y in y0 as usize..(y0 + ch) as usize {
        let row = &raw[y * stride + x_off..][..row_bytes];
        for p in row.as_chunks::<3>().0 {
            px.push(0xff00_0000 | ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | p[2] as u32);
        }
    }
    Img { w: cw, h: ch, px, opaque: true }
}

/// Exact box bounds matching `image::imageops::thumbnail` (`ceil`-aligned windows).
fn thumbnail_bounds(src: u32, dst: u32) -> Option<Vec<(usize, usize)>> {
    let ratio = src as f32 / dst as f32;
    let mut out = Vec::with_capacity(dst as usize);
    for o in 0..dst {
        let lo_f = o as f32 * ratio;
        let hi_f = lo_f + ratio;
        let lo = (lo_f.ceil() as u32).clamp(0, src - 1);
        let hi = (hi_f.ceil() as u32).clamp(lo, src);
        if lo == hi {
            return None;
        }
        out.push((lo as usize, hi as usize));
    }
    Some(out)
}

/// Single-pass box downscale + premultiply directly from RGBA8 rows, bit-exact with `thumbnail`.
fn shrink_rgba(
    raw: &[u8],
    iw: u32,
    (x0, y0, cw, _ch): (u32, u32, u32, u32),
    xs: &[(usize, usize)],
    ys: &[(usize, usize)],
) -> Img {
    let stride = iw as usize * 4;
    let x_off = x0 as usize * 4;
    let cw_u = cw as usize;
    let mut col_sum = vec![[0u32; 4]; cw_u];
    let mut px = Vec::with_capacity(xs.len() * ys.len());
    let mut opaque = true;
    for &(y_lo_rel, y_hi_rel) in ys {
        let (y_lo, y_hi) = (y0 as usize + y_lo_rel, y0 as usize + y_hi_rel);
        let rows = (y_hi - y_lo) as u64;
        for (slot, p) in col_sum.iter_mut().zip(raw[y_lo * stride + x_off..][..cw_u * 4].as_chunks::<4>().0) {
            *slot = [p[0] as u32, p[1] as u32, p[2] as u32, p[3] as u32];
        }
        for y in y_lo + 1..y_hi {
            for (slot, p) in col_sum.iter_mut().zip(raw[y * stride + x_off..][..cw_u * 4].as_chunks::<4>().0) {
                slot[0] += p[0] as u32;
                slot[1] += p[1] as u32;
                slot[2] += p[2] as u32;
                slot[3] += p[3] as u32;
            }
        }
        for &(lo, hi) in xs {
            let (mut r, mut g, mut b, mut a) = (0u64, 0u64, 0u64, 0u64);
            for s in &col_sum[lo..hi] {
                r += s[0] as u64;
                g += s[1] as u64;
                b += s[2] as u64;
                a += s[3] as u64;
            }
            let n = rows * (hi - lo) as u64;
            let half = n / 2;
            px.push(pack_rgba(
                ((r + half) / n) as u32,
                ((g + half) / n) as u32,
                ((b + half) / n) as u32,
                ((a + half) / n) as u32,
                &mut opaque,
            ));
        }
    }
    Img { w: xs.len() as u32, h: ys.len() as u32, px, opaque }
}

/// Single-pass box downscale directly from RGB8 rows into an opaque Img, bit-exact with `thumbnail`.
fn shrink_rgb(
    raw: &[u8],
    iw: u32,
    (x0, y0, cw, _ch): (u32, u32, u32, u32),
    xs: &[(usize, usize)],
    ys: &[(usize, usize)],
) -> Img {
    let stride = iw as usize * 3;
    let x_off = x0 as usize * 3;
    let cw_u = cw as usize;
    let mut col_sum = vec![[0u32; 3]; cw_u];
    let mut px = Vec::with_capacity(xs.len() * ys.len());
    for &(y_lo_rel, y_hi_rel) in ys {
        let (y_lo, y_hi) = (y0 as usize + y_lo_rel, y0 as usize + y_hi_rel);
        let rows = (y_hi - y_lo) as u64;
        for (slot, p) in col_sum.iter_mut().zip(raw[y_lo * stride + x_off..][..cw_u * 3].as_chunks::<3>().0) {
            *slot = [p[0] as u32, p[1] as u32, p[2] as u32];
        }
        for y in y_lo + 1..y_hi {
            for (slot, p) in col_sum.iter_mut().zip(raw[y * stride + x_off..][..cw_u * 3].as_chunks::<3>().0) {
                slot[0] += p[0] as u32;
                slot[1] += p[1] as u32;
                slot[2] += p[2] as u32;
            }
        }
        for &(lo, hi) in xs {
            let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
            for s in &col_sum[lo..hi] {
                r += s[0] as u64;
                g += s[1] as u64;
                b += s[2] as u64;
            }
            let n = rows * (hi - lo) as u64;
            let half = n / 2;
            px.push(
                0xff00_0000
                    | ((((r + half) / n) as u32) << 16)
                    | ((((g + half) / n) as u32) << 8)
                    | ((b + half) / n) as u32,
            );
        }
    }
    Img { w: xs.len() as u32, h: ys.len() as u32, px, opaque: true }
}

pub(super) fn fit_rgba(im: &image::RgbaImage, w: u32, h: u32) -> Img {
    let (iw, ih) = im.dimensions();
    let (w, h) = (w.max(1), h.max(1));
    let crop @ (x0, y0, cw, ch) = crop_box(iw, ih, w, h);
    if (cw, ch) == (w, h) {
        premul_rgba_crop(im.as_raw(), iw, x0, y0, cw, ch)
    } else if w < cw {
        if let (Some(xs), Some(ys)) = (thumbnail_bounds(cw, w), thumbnail_bounds(ch, h)) {
            shrink_rgba(im.as_raw(), iw, crop, &xs, &ys)
        } else {
            let view = imageops::crop_imm(im, x0, y0, cw, ch);
            premul(&imageops::thumbnail(&*view, w, h))
        }
    } else if w as u64 * h as u64 > 1 << 20 {
        // Enlarging it well takes four times the memory. Drawing it does that too.
        premul_rgba_crop(im.as_raw(), iw, x0, y0, cw, ch)
    } else {
        let view = imageops::crop_imm(im, x0, y0, cw, ch);
        premul(&imageops::resize(&*view, w, h, imageops::FilterType::Triangle))
    }
}

fn premul_view(v: &impl GenericImageView<Pixel = Rgba<u8>>) -> Img {
    let mut px = Vec::with_capacity(v.width() as usize * v.height() as usize);
    let mut opaque = true;
    px.extend(v.pixels().map(|(_, _, p)| {
        let [r, g, b, a] = p.0.map(|v| v as u32);
        pack_rgba(r, g, b, a, &mut opaque)
    }));
    Img { w: v.width(), h: v.height(), px, opaque }
}

fn fit_generic(im: &impl GenericImageView<Pixel = Rgba<u8>>, w: u32, h: u32) -> Img {
    let (iw, ih) = im.dimensions();
    let (x0, y0, cw, ch) = crop_box(iw, ih, w, h);
    let view = imageops::crop_imm(im, x0, y0, cw, ch);
    if (cw, ch) == (w, h) {
        premul_view(&*view)
    } else if w < cw {
        premul(&imageops::thumbnail(&*view, w, h))
    } else if w as u64 * h as u64 > 1 << 20 {
        premul_view(&*view)
    } else {
        premul(&imageops::resize(&*view, w, h, imageops::FilterType::Triangle))
    }
}

fn fit_dyn(im: &DynamicImage, w: u32, h: u32) -> Img {
    let (w, h) = (w.max(1), h.max(1));
    match im {
        DynamicImage::ImageRgba8(buf) => fit_rgba(buf, w, h),
        DynamicImage::ImageRgb8(buf) => {
            let (iw, ih) = buf.dimensions();
            let crop @ (x0, y0, cw, ch) = crop_box(iw, ih, w, h);
            if (cw, ch) == (w, h) {
                premul_rgb_crop(buf.as_raw(), iw, x0, y0, cw, ch)
            } else if w < cw {
                if let (Some(xs), Some(ys)) = (thumbnail_bounds(cw, w), thumbnail_bounds(ch, h)) {
                    shrink_rgb(buf.as_raw(), iw, crop, &xs, &ys)
                } else {
                    let view = imageops::crop_imm(buf, x0, y0, cw, ch);
                    let resized = imageops::thumbnail(&*view, w, h);
                    premul_rgb_crop(resized.as_raw(), w, 0, 0, w, h)
                }
            } else if w as u64 * h as u64 > 1 << 20 {
                premul_rgb_crop(buf.as_raw(), iw, x0, y0, cw, ch)
            } else {
                let view = imageops::crop_imm(buf, x0, y0, cw, ch);
                let resized = imageops::resize(&*view, w, h, imageops::FilterType::Triangle);
                premul_rgb_crop(resized.as_raw(), w, 0, 0, w, h)
            }
        }
        _ => fit_generic(im, w, h),
    }
}

pub(crate) fn premul(im: &image::RgbaImage) -> Img {
    premul_rgba_crop(im.as_raw(), im.width(), 0, 0, im.width(), im.height())
}

pub struct Anim {
    file: Source,
    /// The decoder holds a weak reference only while this picture is visible.
    visible: Option<Arc<()>>,
    /// The bytes that stay while it runs, and those that a step needs on top.
    canvas: usize,
    step: usize,
    pub cur: Img,
    pub next: Instant,
    w: u32,
    h: u32,
}

fn frames(file: &Source) -> Option<Frames<'static>> {
    let mut c = file.open();
    if c.fill_buf().ok()?.starts_with(b"GIF8") {
        let mut d = codecs::gif::GifDecoder::new(c).ok()?;
        // A frame can be larger than the canvas.
        d.set_limits(limits((RUNNING + STEP) as u64)).ok()?;
        Some(d.into_frames())
    } else {
        Some(codecs::webp::WebPDecoder::new(c).ok()?.into_frames())
    }
}

fn delay(f: &image::Frame) -> Duration {
    let (n, d) = f.delay().numer_denom_ms();
    let ms = (n / d.max(1)) as u64;
    // Browsers treat very short delays as 100 ms.
    Duration::from_millis(if ms <= 10 { 100 } else { ms })
}

impl Anim {
    fn new(m: Moving, w: u32, h: u32) -> Anim {
        let next = Instant::now() + m.wait;
        Anim { file: m.file, visible: None, canvas: m.canvas, step: m.step, cur: m.first, next, w, h }
    }

    fn held(&self) -> usize {
        let file = if let Source::Memory(b) = &self.file { b.len() } else { 0 };
        file + self.cur.px.len() * 4 + self.running()
    }

    fn running(&self) -> usize {
        self.visible.as_ref().map_or(0, |_| self.canvas)
    }
}

pub enum Pic {
    Loading,
    Failed(Instant),
    Still(Img),
    Anim(Box<Anim>),
}

enum Retry {
    At(Instant),
    Fetching,
}

struct Entry {
    pic: Pic,
    used: u64,
    area: Rect,
    size: (u32, u32),
    retry: Option<Retry>,
}

/// Decoded pictures, dropped oldest first once they pass the budget.
#[derive(Default)]
pub struct Store {
    map: HashMap<u64, Entry>,
    previews: HashMap<u64, (bool, Arc<PreviewReq>)>,
    retrying: HashSet<u64>,
    worker: Option<Box<Worker>>,
    pub frame: u64,
}

const BUDGET: usize = 20 << 20;
/// What the pictures of an account that isn't in use may take.
const STILLS: usize = 4 << 20;
/// Tiny pictures and failed requests cost little or nothing against the pixel budget.
const ENTRIES: usize = 2048;
const RETRY: Duration = Duration::from_secs(60);
/// The part of it that one step of an animation may take for a moment, and the part for
/// the canvases of all that run. The others stand still.
const STEP: usize = 12 << 20;
/// By how much a frame may be late without moving the ones after it.
const LATE: Duration = Duration::from_millis(30);
const RUNNING: usize = BUDGET - STEP;

impl Store {
    /// A scroll repaints the conversation, leaving pictures beside it in use.
    pub fn begin(&mut self, clip: Rect, whole: bool) {
        self.frame += 1;
        if !whole {
            for e in self.map.values_mut().filter(|e| e.used + 1 == self.frame) {
                if e.area.intersect(&clip) != e.area {
                    e.used = self.frame;
                }
            }
        }
    }

    /// Returns where the picture was waiting, if still in view.
    pub fn insert(&mut self, key: u64, d: Option<Decoded>) -> Rect {
        self.received(key, d, false)
    }

    pub(crate) fn insert_retry(&mut self, key: u64, d: Option<Decoded>) -> Rect {
        self.received(key, d, true)
    }

    fn received(&mut self, key: u64, d: Option<Decoded>, retry: bool) -> Rect {
        let Some(e) = self.map.get_mut(&key) else { return Rect::default() };
        let now = Instant::now();
        match d {
            Some(Decoded::Still(i)) => e.pic = Pic::Still(i),
            Some(Decoded::Anim(m)) => e.pic = Pic::Anim(Box::new(Anim::new(m, e.size.0, e.size.1))),
            None if retry && matches!(e.pic, Pic::Still(_)) => {}
            None => e.pic = Pic::Failed(now),
        }
        e.retry = retry.then_some(Retry::At(now + RETRY));
        if retry {
            self.retrying.insert(key);
        } else {
            self.retrying.remove(&key);
        }
        if e.used == self.frame {
            e.area
        } else {
            // No paint will follow to enforce the budget.
            self.evict();
            Rect::default()
        }
    }

    pub(crate) fn retry_at(&self) -> Option<Instant> {
        self.retrying
            .iter()
            .filter_map(|k| {
                let e = self.map.get(k)?;
                match e.retry {
                    Some(Retry::At(at)) if e.used == self.frame && !e.area.empty() => Some(at),
                    _ => None,
                }
            })
            .min()
    }

    pub(crate) fn retry_area(&mut self, now: Instant) -> Rect {
        let mut area = Rect::default();
        self.retrying.retain(|k| {
            let Some(e) = self.map.get(k) else { return false };
            if e.used == self.frame && !e.area.empty() && matches!(e.retry, Some(Retry::At(at)) if at <= now) {
                area = area.union(&e.area);
                return false;
            }
            true
        });
        area
    }

    #[cfg(test)]
    fn get(&mut self, r: &ImgReq) -> (u64, &Pic, bool) {
        self.at(r, Rect::default())
    }

    /// The picture for a request, plus whether it still has to be fetched.
    pub fn at(&mut self, r: &ImgReq, area: Rect) -> (u64, &Pic, bool) {
        let key = r.key();
        let (pic, fresh) = self.at_key(key, (r.w, r.h), area);
        (key, pic, fresh)
    }

    pub fn at_key(&mut self, key: u64, size: (u32, u32), area: Rect) -> (&Pic, bool) {
        let frame = self.frame;
        let mut fresh = false;
        let e = self.map.entry(key).or_insert_with(|| {
            fresh = true;
            Entry { pic: Pic::Loading, used: 0, area: Rect::default(), size, retry: None }
        });
        if matches!(e.retry, Some(Retry::At(at)) if at <= Instant::now()) {
            e.retry = Some(Retry::Fetching);
            self.retrying.remove(&key);
            fresh = true;
        }
        if matches!(e.pic, Pic::Failed(t) if fresh || t.elapsed() > RETRY) {
            e.pic = Pic::Loading;
            fresh = true;
        }
        e.area = if e.used == frame { e.area.union(&area) } else { area };
        e.used = frame;
        (&e.pic, fresh)
    }

    pub fn begin_previews(&mut self) {
        for (seen, _) in self.previews.values_mut() {
            *seen = false;
        }
    }

    pub fn see_preview(&mut self, key: u64) {
        if let Some((seen, _)) = self.previews.get_mut(&key) {
            *seen = true;
        }
    }

    pub fn ask_preview(&mut self, key: u64, req: PreviewReq) -> Weak<PreviewReq> {
        let req = Arc::new(req);
        let weak = Arc::downgrade(&req);
        self.previews.insert(key, (true, req));
        weak
    }

    pub fn end_previews(&mut self) {
        self.previews.retain(|key, (seen, _)| {
            if !*seen {
                self.map.remove(key);
            }
            *seen
        });
    }

    pub fn insert_preview(&mut self, key: u64, req: Weak<PreviewReq>, d: Option<Decoded>) -> Rect {
        if !self.previews.get(&key).is_some_and(|(_, asked)| req.ptr_eq(&Arc::downgrade(asked))) {
            return Rect::default();
        }
        self.previews.remove(&key);
        self.insert(key, d)
    }

    #[cfg(test)]
    pub fn knows(&self, key: u64) -> bool {
        self.map.contains_key(&key)
    }

    pub fn forget(&mut self, key: u64) {
        self.discard(key);
        self.previews.remove(&key);
    }

    /// Takes over pictures that were on show, so that they don't blink.
    pub fn carry(&mut self, from: &mut Store, keys: &[u64]) {
        for key in keys {
            if let Some(e) = from.map.remove(key).filter(|e| e.retry.is_none() && matches!(e.pic, Pic::Still(_))) {
                self.map.insert(*key, Entry { used: self.frame, area: Rect::default(), ..e });
            }
        }
    }

    /// Takes out the pictures of the last frame that don't move, as far as they are small
    /// together, but not the ones in `except`.
    pub fn stills(&mut self, except: &[u64]) -> Store {
        let (mut left, mut out) = (STILLS, Store::default());
        let frame = self.frame;
        for (k, e) in self.map.extract_if(|k, e| e.used == frame && e.retry.is_none() && !except.contains(k)) {
            if let Pic::Still(i) = &e.pic {
                let size = i.px.len() * 4;
                if size <= left {
                    left -= size;
                    out.map.insert(k, e);
                }
            }
        }
        out
    }

    /// Puts pictures back that `stills` took out.
    pub fn adopt(&mut self, from: Store) {
        for (k, e) in from.map {
            self.map.entry(k).or_insert(Entry { used: self.frame, area: Rect::default(), ..e });
        }
    }

    /// Another place to draw again when the picture arrives.
    pub fn also(&mut self, r: &ImgReq, area: Rect) {
        if let Some(e) = self.map.get_mut(&r.key()) {
            e.area = e.area.union(&area);
        }
    }

    /// Use the smaller picture until the large one arrives.
    pub fn preview(&mut self, key: u64, area: Rect) -> Option<&Img> {
        let e = self.map.get_mut(&key)?;
        if e.used != self.frame {
            return None;
        }
        match &e.pic {
            Pic::Still(i) => Some(i),
            Pic::Anim(a) => Some(&a.cur),
            _ => {
                e.area = e.area.union(&area);
                None
            }
        }
    }

    pub fn anim(&mut self, key: u64) -> Option<&mut Anim> {
        match &mut self.map.get_mut(&key)?.pic {
            Pic::Anim(a) => Some(a),
            _ => None,
        }
    }

    fn running(&self) -> impl Iterator<Item = &Anim> {
        self.map.values().filter_map(|e| match &e.pic {
            Pic::Anim(a) if a.visible.is_some() => Some(&**a),
            _ => None,
        })
    }

    /// Stops all animations but these, which are on the screen. One that was scrolled
    /// away would still take room and time from them.
    pub fn only(&mut self, shown: &[(u64, Rect)]) {
        let mut removed = false;
        for (k, e) in &mut self.map {
            if let Pic::Anim(a) = &mut e.pic {
                if a.visible.is_some() && !shown.iter().any(|s| s.0 == *k) {
                    a.visible = None;
                    removed = true;
                }
            }
        }
        if removed {
            self.release();
        }
    }

    fn release(&mut self) {
        let Some(worker) = &self.worker else { return };
        if !worker.busy() && self.running().next().is_none() {
            // Dropping the sender ends the thread. No idle timer.
            self.worker = None;
        } else {
            worker.prune();
        }
    }

    /// The oldest deadline first. While decoding, the answer wakes the window.
    pub fn next_frame(&mut self, shown: &[(u64, Rect)]) -> Option<(Instant, u64)> {
        if self.worker.as_ref().is_some_and(|w| w.busy()) {
            return None;
        }
        shown.iter().filter_map(|&(k, _)| Some((self.anim(k)?.next, k))).min()
    }

    fn request(&mut self, key: u64, now: Instant) -> Option<Request> {
        let own = self.anim(key).map(|a| a.canvas - a.running())?;
        let (used, n) = self.running().fold((0, 0), |(bytes, n), a| (bytes + a.canvas, n + 1));
        let a = self.anim(key)?;
        if used + own > RUNNING {
            a.next = now + Duration::from_secs(5);
            return None;
        }
        Some(Request::new(key, a, now, n + u32::from(own != 0)))
    }

    pub fn step(&mut self, key: u64, now: Instant, tx: &Tx) {
        if self.worker.as_ref().is_some_and(|w| w.busy()) {
            return;
        }
        let Some(job) = self.request(key, now) else { return };
        let worker = self.worker.get_or_insert_with(|| Box::new(Worker::start(tx.clone())));
        if !worker.request(job) {
            // A full queue or a thread that couldn't start must never block the window.
            if let Some(a) = self.anim(key) {
                a.visible = None;
                a.next = now + Duration::from_millis(100);
            }
            self.release();
        }
    }

    pub fn ready(&mut self, r: Ready) -> Option<u64> {
        if !self.worker.as_mut()?.accept(&r) {
            return None;
        }
        let key = r.key;
        if self.anim(key).is_some_and(|a| r.show(a)) {
            return Some(key);
        }
        self.release();
        None
    }

    pub fn evict(&mut self) {
        let size = |p: &Pic| match p {
            Pic::Still(i) => i.px.len() * 4,
            Pic::Anim(a) => a.held(),
            _ => 0,
        };
        let frame = self.frame;
        let step = self.running().map(|a| a.step).max().unwrap_or(0);
        let mut total: usize = step + self.map.values().map(|e| size(&e.pic)).sum::<usize>();
        if total <= BUDGET && self.map.len() <= ENTRIES {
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
            if total <= BUDGET && self.map.len() <= ENTRIES {
                break;
            }
            total -= self.map.remove(&k).map_or(0, |e| size(&e.pic));
            self.retrying.remove(&k);
        }
    }

    pub(crate) fn discard(&mut self, key: u64) {
        self.map.remove(&key);
        self.retrying.remove(&key);
    }

    pub fn clear(&mut self) {
        self.only(&[]);
        self.map.retain(|key, e| matches!(e.pic, Pic::Loading) && !self.previews.contains_key(key));
        self.previews.clear();
        self.retrying.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ExtendedColorType, ImageEncoder, RgbaImage};
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    /// Counts what each thread holds, and the most it held.
    struct Count;
    thread_local! {
        static HELD: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
    }
    fn count(by: isize) {
        let _ = HELD.try_with(|h| {
            let now = h.get().0 + by;
            h.set((now, h.get().1.max(now)));
        });
    }
    // SAFETY: passes everything on to the system.
    unsafe impl GlobalAlloc for Count {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            count(l.size() as isize);
            System.alloc(l)
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            count(l.size() as isize);
            System.alloc_zeroed(l)
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            count(-(l.size() as isize));
            System.dealloc(p, l)
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            count(n as isize - l.size() as isize);
            System.realloc(p, l, n)
        }
    }
    #[global_allocator]
    static COUNT: Count = Count;

    /// Runs something and says how many MB it held at most, and in the end.
    fn weigh<T>(f: impl FnOnce() -> T) -> (T, isize, isize) {
        let start = HELD.get().0;
        HELD.set((start, start));
        let t = f();
        let (now, most) = HELD.get();
        (t, (most - start) >> 20, (now - start) >> 20)
    }

    fn req(w: u32, h: u32, animate: bool) -> ImgReq {
        ImgReq { url: String::new(), w, h, animate }
    }

    fn open(b: &[u8], r: &ImgReq) -> Option<Decoded> {
        decode(b.to_vec(), r, Path::new(""))
    }

    fn gif_of(w: u32, h: u32, frames: usize) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = codecs::gif::GifEncoder::new_with_speed(&mut out, 30);
            for i in 0..frames {
                let im = RgbaImage::from_pixel(w, h, image::Rgba([i as u8 * 90, 0, 0, 255]));
                e.encode_frame(image::Frame::from_parts(im, 0, 0, image::Delay::from_numer_denom_ms(50, 1))).unwrap();
            }
        }
        out
    }

    fn gif(frames: usize) -> Vec<u8> {
        gif_of(8, 4, frames)
    }

    fn chunk(id: &[u8; 4], d: &[u8]) -> Vec<u8> {
        let mut out = [&id[..], &(d.len() as u32).to_le_bytes(), d].concat();
        out.resize(out.len().next_multiple_of(2), 0);
        out
    }

    /// An animated WebP. The first frame paints all of it, the others one point.
    fn webp(w: u32, h: u32, frames: usize) -> Vec<u8> {
        let b24 = |v: u32| v.to_le_bytes()[..3].to_vec();
        let frame = |w: u32, h: u32| {
            let mut one = Vec::new();
            let e = codecs::webp::WebPEncoder::new_lossless(&mut one);
            e.write_image(&vec![200; (w * h * 4) as usize], w, h, ExtendedColorType::Rgba8).unwrap();
            let at = one.windows(4).position(|x| x == b"VP8L").unwrap();
            chunk(b"ANMF", &[b24(0), b24(0), b24(w - 1), b24(h - 1), b24(20), vec![2], one[at..].to_vec()].concat())
        };
        let head = chunk(b"VP8X", &[vec![0b1_0010, 0, 0, 0], b24(w - 1), b24(h - 1)].concat());
        let mut body = [b"WEBP".to_vec(), head, chunk(b"ANIM", &[0; 6]), frame(w, h)].concat();
        body.extend(frame(1, 1).repeat(frames - 1));
        chunk(b"RIFF", &body)
    }

    // Run the same decoder here to count its allocations on this test thread.
    fn advance(d: &mut playback::Decoders, s: &mut Store, key: u64, now: Instant) {
        if let Some(job) = s.request(key, now) {
            assert!(d.step(job).show(s.anim(key).unwrap()));
        }
    }

    #[test]
    fn films_play_over_and_over_like_gifs() {
        for (file, needed) in [
            (include_bytes!("../tests/film.mp4").as_slice(), !cfg!(target_os = "linux")),
            // Not every system can read this kind.
            (include_bytes!("../tests/film.webm").as_slice(), false),
        ] {
            let r = req(80, 45, true);
            let Some(d) = open(file, &r) else {
                assert!(!needed);
                continue;
            };
            assert!(matches!(d, Decoded::Anim(_)));
            let mut s = Store::default();
            let key = s.get(&r).0;
            s.insert(key, Some(d));
            let mut decoders = playback::Decoders::default();
            let (mut seen, mut now) = (vec![s.anim(key).unwrap().cur.px.clone()], Instant::now());
            // More steps than either has pictures.
            for _ in 0..50 {
                advance(&mut decoders, &mut s, key, now);
                let a = s.anim(key).unwrap();
                assert!(a.next > now && a.next < now + Duration::from_secs(5));
                now = a.next;
                assert_eq!((a.cur.w, a.cur.h), (80, 45));
                assert!(a.cur.px.iter().all(|p| p >> 24 == 255));
                seen.push(a.cur.px.clone());
            }
            assert!(seen[1..].contains(&seen[0]), "it starts over");
            assert!(seen.iter().any(|p| *p != seen[0]), "it moves");
            assert!(open(file, &req(80, 45, false)).is_none());
            assert!(open(&file[..128], &r).is_none());
        }
    }

    #[test]
    fn a_large_film_plays_from_the_disk() {
        let mut file = include_bytes!("../tests/film.mp4").to_vec();
        let r = req(80, 45, true);
        // Only where the system can read this kind.
        if open(&file, &r).is_none() {
            return;
        }
        let rest = 12 << 20;
        file.extend((rest as u32).to_be_bytes());
        file.extend(b"free");
        file.resize(file.len() + rest - 8, 0);
        assert!(matches!(open(&file, &r), Some(Decoded::Still(_))), "too much to keep in memory");
        let path = std::env::temp_dir().join(format!("nyxr-film-{}", std::process::id()));
        std::fs::write(&path, &file).unwrap();
        let d = decode(file, &r, &path);
        let Some(Decoded::Anim(m)) = d else { panic!("it moves") };
        assert!(m.canvas < 1 << 20);
        drop(m);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_film_has_a_still() {
        let still = ImgReq::film("https://m/a.webm?ex=1", 420, 200).still();
        assert_eq!((still.url.as_str(), still.animate), ("https://m/a.webm?ex=1&format=webp&width=420", false));
        let mut gif = req(1, 1, true);
        gif.url = crate::view::sized("https://m/a.gif", 420, true);
        assert_eq!(gif.still().url, "https://m/a.gif?format=webp&width=420&animated=false");
    }

    fn preview_server(
        replies: Vec<(&'static str, &'static str, Vec<u8>)>,
    ) -> (Http, std::path::PathBuf, std::thread::JoinHandle<()>) {
        use std::io::Write;
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        let dir = std::env::temp_dir().join(format!("nyxr-previews-{}-{}", std::process::id(), addr.port()));
        let http = Http::for_media_test(&format!("http://{addr}"));
        let join = std::thread::spawn(move || {
            for (at, status, body) in replies {
                let (mut client, _) = server.accept().unwrap();
                client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut reader = BufReader::new(&client);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.trim_end(), format!("GET {at} HTTP/1.1"));
                for line in reader.lines() {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                write!(client, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())
                    .unwrap();
                client.write_all(&body).unwrap();
            }
        });
        (http, dir, join)
    }

    #[test]
    fn a_gif_preview_tries_the_original_and_other_formats() {
        let (http, dir, server) = preview_server(vec![
            ("/broken.webp?format=webp&width=80&animated=true", "404 Not Found", vec![]),
            ("/broken.webp", "404 Not Found", vec![]),
            ("/good.gif?format=webp&width=80&animated=true", "200 OK", b"not a picture".to_vec()),
            ("/good.gif", "200 OK", gif(3)),
        ]);
        let g: crate::model::Gif = serde_json::from_value(serde_json::json!({"media": {
            "nanowebp": {"proxy_src": "", "width": 80},
            "tinywebp": {"proxy_src": "/broken.webp", "width": 80},
            "tinygif": {"src": "good.gif", "width": 100}
        }}))
        .unwrap();
        let req = PreviewReq { sources: PreviewSource::formats(&http, &g.media, 80), w: 80, h: 45, animate: true };
        let failed = PreviewFailures::default();
        let fetch = || {
            req.fetch_in(
                &http,
                &failed,
                Some(Duration::from_secs(5)),
                || true,
                |url| dir.join(format!("{:x}", media_key(url))),
            )
            .0
        };
        assert!(matches!(fetch(), Some(Decoded::Anim(_))));
        server.join().unwrap();
        // The rejected variants can be skipped even if the tile has left the store.
        assert!(matches!(fetch(), Some(Decoded::Anim(_))));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_gif_preview_can_be_only_a_film() {
        let file = include_bytes!("../tests/film.mp4");
        let native = open(file, &req(80, 45, true));
        let playable = matches!(&native, Some(Decoded::Anim(_)));
        let mut replies = vec![("/short", "200 OK", file.to_vec())];
        if native.is_none() {
            replies.push(("/short?format=webp&width=80", "200 OK", gif(1)));
        }
        let (http, dir, server) = preview_server(replies);
        let g: crate::model::Gif = serde_json::from_value(serde_json::json!({"media": {
            "loopedmp4": {"proxy_src": "/short", "width": null, "height": null}
        }}))
        .unwrap();
        let req = PreviewReq { sources: PreviewSource::formats(&http, &g.media, 80), w: 80, h: 45, animate: true };
        let d = req
            .fetch_in(
                &http,
                &PreviewFailures::default(),
                Some(Duration::from_secs(5)),
                || true,
                |url| dir.join(format!("{:x}", media_key(url))),
            )
            .0;
        assert!(d.is_some());
        assert_eq!(matches!(d, Some(Decoded::Anim(_))), playable);
        server.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_message_gif_retries_after_showing_a_still() {
        let (http, dir, server) = preview_server(vec![
            ("/loop.gif?format=webp&width=80&animated=true", "503 Service Unavailable", vec![]),
            ("/loop.gif", "200 OK", gif(1)),
        ]);
        let img = ImgReq::gif("/loop.gif", 80, 45);
        let req = img.gif_preview(&http).unwrap();
        let (d, retry) = req.fetch_in(
            &http,
            &PreviewFailures::default(),
            None,
            || true,
            |url| dir.join(format!("{:x}", media_key(url))),
        );
        server.join().unwrap();
        assert!(matches!(d, Some(Decoded::Still(_))) && retry);

        let mut store = Store::default();
        let area = Rect::new(1, 2, 80, 45);
        let (key, _, _) = store.at(&img, area);
        store.insert_retry(key, d);
        assert!(matches!(store.at(&img, area), (_, Pic::Still(_), false)));
        let due = Instant::now();
        store.map.get_mut(&key).unwrap().retry = Some(Retry::At(due));
        assert_eq!(store.retry_at(), Some(due));
        assert_eq!(store.retry_area(due), area);
        assert_eq!(store.retry_at(), None);
        assert!(matches!(store.at(&img, area), (_, Pic::Still(_), true)));
        assert!(matches!(store.at(&img, area), (_, Pic::Still(_), false)));
        store.insert(key, open(&gif(3), &img));
        assert!(matches!(store.at(&img, area), (_, Pic::Anim(_), false)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_preview_leaving_the_grid_is_no_longer_wanted() {
        let mut store = Store::default();
        let req = PreviewReq { sources: vec![], w: 80, h: 45, animate: true };
        let key = req.key();
        assert!(store.at_key(key, (80, 45), Rect::default()).1);
        let old = store.ask_preview(key, req.clone());
        store.begin_previews();
        store.end_previews();
        assert_eq!(old.strong_count(), 0);
        assert!(store.at_key(key, (80, 45), Rect::default()).1);
        let current = store.ask_preview(key, req);
        store.insert_preview(key, old, None);
        assert_eq!(current.strong_count(), 1);
        assert!(matches!(store.at_key(key, (80, 45), Rect::default()).0, Pic::Loading));
    }

    #[test]
    fn large_animations_move_too() {
        assert_eq!(lively(640, 480), (640, 480));
        for (w, h) in [(1920, 1080), (1080, 1920), (3000, 600)] {
            assert!(matches!(open(&webp(w, h, 2), &req(w, h, true)), Some(Decoded::Still(_))));
            let (w, h) = lively(w, h);
            assert!(matches!(open(&webp(w, h, 2), &req(w, h, true)), Some(Decoded::Anim(_))));
        }
    }

    #[test]
    fn one_worker_waits_for_the_window_and_discards_hidden_frames() {
        let (send, receive) = std::sync::mpsc::channel();
        let tx: Tx = Arc::new(move |e| send.send((std::thread::current().id(), e)).unwrap());
        let mut s = Store::default();
        let r = req(8, 4, true);
        let key = s.get(&r).0;
        s.insert(key, open(&gif(3), &r));
        let shown = [(key, Rect::default())];
        let first = s.anim(key).unwrap().cur.px[0];
        let mut worker = None;
        for i in 0..2 {
            let (due, _) = s.next_frame(&shown).unwrap();
            s.step(key, due, &tx);
            s.step(key, due, &tx);
            assert!(s.next_frame(&shown).is_none());
            let (thread, crate::net::Ev::Frame(frame)) = receive.recv_timeout(Duration::from_secs(5)).unwrap() else {
                panic!("expected a frame");
            };
            assert_ne!(thread, std::thread::current().id());
            assert_eq!(thread, *worker.get_or_insert(thread));
            assert!(s.next_frame(&shown).is_none());
            if i == 0 {
                assert_eq!(s.ready(frame), Some(key));
                assert_ne!(s.anim(key).unwrap().cur.px[0], first);
            } else {
                let last = s.anim(key).unwrap().cur.px[0];
                s.only(&[]);
                assert!(s.ready(frame).is_none());
                assert_eq!(s.anim(key).unwrap().cur.px[0], last);
            }
        }
        assert!(s.worker.is_none());
        drop(tx);
        assert!(matches!(
            receive.recv_timeout(Duration::from_secs(5)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn animation_loops_with_one_frame_in_memory() {
        let Some(Decoded::Anim(m)) = open(&gif(3), &req(4, 2, true)) else { panic!("it moves") };
        let mut a = Anim::new(m, 4, 2);
        let first = a.cur.px[0];
        let due = a.next;
        let mut d = playback::Decoders::default();
        let r = Request::new(0, &mut a, due + Duration::from_millis(8), 1);
        assert!(d.step(r).show(&mut a));
        assert_ne!(a.cur.px[0], first);
        assert_eq!(a.next, due + Duration::from_millis(50));
        let at = a.next;
        assert!(d.step(Request::new(0, &mut a, at, 1)).show(&mut a));
        assert_ne!(a.cur.px[0], first);
        let at = a.next;
        assert!(d.step(Request::new(0, &mut a, at, 1)).show(&mut a));
        assert_eq!((a.cur.px[0], a.cur.w, a.cur.h), (first, 4, 2));
    }

    #[test]
    fn only_what_is_shown_keeps_running() {
        let (mut s, now) = (Store::default(), Instant::now());
        let mut decoders = playback::Decoders::default();
        let keys = ["a", "b"].map(|u| {
            let r = ImgReq { url: u.into(), ..req(4, 2, true) };
            let key = s.get(&r).0;
            s.insert(key, open(&gif(3), &r));
            advance(&mut decoders, &mut s, key, now);
            key
        });
        assert_eq!(s.running().count(), 2);
        s.only(&[(keys[1], Rect::default())]);
        assert_eq!(s.running().count(), 1);
        assert!(s.anim(keys[1]).unwrap().visible.is_some());
    }

    #[test]
    fn small_and_failed_pictures_do_not_accumulate() {
        let (s, _, held) = weigh(|| {
            let mut s = Store::default();
            for frame in 1..=128 {
                s.frame = frame;
                for i in 0..256 {
                    let r = ImgReq { url: format!("{frame}/{i}"), ..req(8, 8, false) };
                    let key = s.get(&r).0;
                    s.insert(
                        key,
                        (i % 2 == 0).then(|| Decoded::Still(Img { w: 8, h: 8, px: vec![0; 64], opaque: false })),
                    );
                }
                s.evict();
            }
            s
        });
        assert_eq!(s.map.values().filter(|e| e.used == s.frame).count(), 256);
        assert_eq!(s.map.len(), ENTRIES);
        assert!(held < 2, "{held} MiB");
    }

    #[test]
    fn a_hidden_animation_neither_wakes_nor_draws() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = crate::app::App::new(net, crate::app::Config::load(), 1.);
        a.focused = true;
        let r = req(8, 4, true);
        let key = a.imgs.get(&r).0;
        a.imgs.insert(key, open(&gif(3), &r));
        a.anims.push((key, Rect::new(0, 0, 8, 4)));
        let due = Instant::now() - Duration::from_secs(1);
        advance(&mut playback::Decoders::default(), &mut a.imgs, key, due);
        a.imgs.anim(key).unwrap().next = due;
        assert_eq!(a.next_wake(), Some(due));
        a.video_hidden(true);
        a.dirty = Rect::default();
        assert_ne!(a.next_wake(), Some(due));
        a.tick();
        assert!(a.dirty.empty());
        assert_eq!(a.imgs.running().count(), 0);
        a.video_hidden(false);
        assert_eq!(a.next_wake(), Some(due));
        a.tick();
        assert_eq!(a.imgs.running().count(), 1);
    }

    #[test]
    fn the_folder_stays_small_and_private() {
        let dir = std::env::temp_dir().join(format!("nyxr-test-{}", std::process::id())).join("img");
        let new = AtomicU64::new(0);
        for i in 0..40 {
            keep(&dir.join(i.to_string()), &[0; 100], 1000, &new);
        }
        #[cfg(unix)]
        let mode = std::os::unix::fs::PermissionsExt::mode(&dir.metadata().unwrap().permissions()) & 0o777;
        let left = std::fs::read_dir(&dir).unwrap().count();
        let last = dir.join("39").exists();
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
        assert!((10..=13).contains(&left) && last, "{left} files are left");
        #[cfg(unix)]
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn what_is_used_stays_and_large_files_leave_room() {
        let dir = std::env::temp_dir().join(format!("nyxr-test-used-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, len: u64, hours: u64| {
            let f = File::create(dir.join(name)).unwrap();
            f.set_len(len).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(hours * 3600)).unwrap();
        };
        let left = |name: &str| dir.join(name).exists();
        put("seen daily", 400, 9);
        put("seen once", 400, 8);
        assert_eq!(stored(&dir.join("seen daily")).unwrap().len(), 400);
        prune(&dir, 500);
        assert!(left("seen daily") && !left("seen once"));
        // Two large ones are over their half, although all would fit.
        put("small", 400, 7);
        put("film", BIG + 1, 6);
        put("newer film", BIG + 1, 5);
        prune(&dir, 3 * BIG);
        let seen = ["small", "film", "newer film", "seen daily"].map(left);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(seen, [true, false, true, true]);
    }

    #[test]
    fn a_large_animation_is_read_from_the_disk() {
        let file = gif_of(300, 300, 3);
        let path = std::env::temp_dir().join(format!("nyxr-test-{}.gif", std::process::id()));
        // What follows the last frame doesn't matter.
        let long = [&file[..], &vec![0; 1 << 20]].concat();
        std::fs::write(&path, &long).unwrap();
        let d = decode(long, &req(30, 30, true), &path);
        let _ = std::fs::remove_file(&path);
        let Some(Decoded::Anim(m)) = d else { panic!("it moves") };
        let mut a = Anim::new(m, 30, 30);
        let now = Instant::now();
        let mut d = playback::Decoders::default();
        let seen: Vec<u32> = std::iter::repeat_with(|| {
            assert!(d.step(Request::new(0, &mut a, now, 1)).show(&mut a));
            a.cur.px[0]
        })
        .take(6)
        .collect();
        assert_eq!(seen[..3], seen[3..]);
        assert_ne!(seen[0], seen[1]);
        assert!(a.held() < 1 << 20);
    }

    #[test]
    fn a_new_signature_is_the_same_picture() {
        let r = |q: &str| ImgReq { url: format!("https://m/a.png?{q}width=5"), w: 5, h: 5, animate: false }.key();
        assert_eq!(r("ex=1&hm=2&"), r("ex=9&hm=8&"));
        assert_ne!(r("x=1&"), r(""));
    }

    #[test]
    fn pictures_arriving_after_a_scroll_only_repaint_where_needed() {
        let mut s = Store::default();
        let sidebar = Rect::new(0, 0, 30, 30);
        let chat = Rect::new(30, 0, 640, 480);
        let (one, two) = (req(30, 30, false), req(40, 40, false));
        s.begin(sidebar.union(&chat), true);
        let a = s.at(&one, sidebar).0;
        let b = s.at(&two, chat).0;
        s.begin(chat, false);
        assert!(s.insert(b, None).empty());
        let again = Rect::new(60, 120, 30, 30);
        assert!(!s.at(&one, again).2);
        assert_eq!(s.insert(a, None), sidebar.union(&again));
    }

    #[test]
    fn eviction_spares_what_was_just_drawn() {
        let mut s = Store::default();
        for i in 0..40u32 {
            s.frame = i as u64;
            let r = ImgReq { url: format!("u{i}"), w: 512, h: 512, animate: false };
            let k = s.get(&r).0;
            s.insert(k, Some(Decoded::Still(Img { w: 512, h: 512, px: vec![0; 512 * 512], opaque: false })));
        }
        s.evict();
        assert_eq!(s.map.len(), 20);
        assert!(s.map.values().any(|e| e.used == 39));
    }

    #[test]
    fn broken_files_do_not_panic() {
        for animate in [true, false] {
            assert!(open(b"GIF89a", &req(5, 5, animate)).is_none());
            assert!(open(b"nope", &req(5, 5, animate)).is_none());
            // A GIF without a size, but with a frame of one point in it.
            for (w, h) in [(0, 0), (0, 5), (5, 0), (1, 1)] {
                let mut b = b"GIF89a".to_vec();
                b.extend([w, 0, h, 0, 0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
                b.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0, 0x3b]);
                assert_eq!(open(&b, &req(64, 64, animate)).is_some(), w * h > 0, "{w}x{h}");
            }
        }
    }

    /// Puts copies of an animation on the screen and lets them run. Says how many MB
    /// that took at most, and how many of them moved.
    fn show(file: &[u8], n: usize) -> (isize, usize) {
        let mut s = Store { frame: 1, ..Store::default() };
        let (moved, most, _) = weigh(|| {
            let keys: Vec<u64> = (0..n)
                .map(|i| {
                    let r = ImgReq { url: format!("u{i}"), ..req(64, 64, true) };
                    let k = s.get(&r).0;
                    s.insert(k, open(file, &r));
                    k
                })
                .collect();
            let mut decoders = playback::Decoders::default();
            for i in 1..3 {
                for k in &keys {
                    advance(&mut decoders, &mut s, *k, Instant::now() + Duration::from_secs(i * 10));
                    s.evict();
                }
            }
            s.running().count()
        });
        assert_eq!(s.map.values().filter(|e| matches!(e.pic, Pic::Anim(_))).count(), n, "all have a picture");
        (most, moved)
    }

    #[test]
    fn animations_keep_to_the_budget_while_they_run() {
        // As they come from Fluxer, and as they come when it sends the original.
        for (file, all, many) in [
            (gif_of(420, 236, 3), 10, 24),
            (webp(420, 420, 4), 10, 16),
            (gif_of(1280, 720, 3), 2, 4),
            (webp(1000, 1000, 4), 2, 4),
        ] {
            let (most, moved) = show(&file, many);
            assert!(most <= 20, "{most} MB");
            assert!((all..many).contains(&moved), "{moved} move");
        }
    }

    /// A GIF of eight by four points that says it is larger.
    fn stretched(w: u16, h: u16, frames: usize) -> Vec<u8> {
        let mut b = gif(frames);
        b[6..8].copy_from_slice(&w.to_le_bytes());
        b[8..10].copy_from_slice(&h.to_le_bytes());
        b
    }

    #[test]
    fn too_large_an_animation_stands_still() {
        let still = |b: &[u8]| weigh(|| matches!(open(b, &req(64, 64, true)), Some(Decoded::Still(_))));
        assert!(still(&stretched(1920, 1080, 2)).0);
        // Nor is one with a single frame an animation.
        assert!(still(&gif(1)).0);
        for w in [3340u32, 8192] {
            let mut b = webp(8, 8, 9);
            let at = b.windows(4).position(|x| x == b"VP8X").unwrap() + 12;
            let size = (w - 1).to_le_bytes();
            b[at..at + 6].copy_from_slice(&[size[0], size[1], size[2], size[0], size[1], size[2]]);
            let (ok, most, _) = still(&b);
            assert!(!ok && most < 2, "{w}: {most} MB");
        }
    }

    #[test]
    fn a_frame_larger_than_its_picture_is_refused() {
        // Ten bytes say how large a VP8 frame is.
        let vp8 = |w: u16| {
            let head = [&[0x10, 2, 0, 0x9d, 1, 0x2a][..], &w.to_le_bytes(), &w.to_le_bytes()].concat();
            chunk(b"VP8 ", &[head, vec![0; 200]].concat())
        };
        let file = |w: u16, flags: u8| {
            let mut body = [b"WEBP".to_vec(), chunk(b"VP8X", &[flags, 0, 0, 0, 7, 0, 0, 7, 0, 0])].concat();
            body.extend(match flags {
                0 => vp8(w),
                _ => {
                    let frame = [vec![0, 0, 0, 0, 0, 0, 7, 0, 0, 7, 0, 0, 20, 0, 0, 0], vp8(w)].concat();
                    [chunk(b"ANIM", &[0; 6]), chunk(b"ANMF", &frame)].concat()
                }
            });
            chunk(b"RIFF", &body)
        };
        for flags in [0, 2] {
            assert!(honest(&file(8, flags), 64));
            let (d, most, _) = weigh(|| open(&file(16383, flags), &req(8, 8, true)));
            assert!(d.is_none() && most < 2, "{most} MB");
        }
        // An odd-sized first ANMF chunk is padded to an even offset in RIFF;
        // the frame after it must still be checked.
        let odd_vp8 = {
            let head = [&[0x10, 2, 0, 0x9d, 1, 0x2a][..], &8u16.to_le_bytes(), &8u16.to_le_bytes()].concat();
            let data = [head, vec![0; 199]].concat();
            [&b"VP8 "[..], &(data.len() as u32).to_le_bytes(), &data].concat()
        };
        let first = [vec![0, 0, 0, 0, 0, 0, 7, 0, 0, 7, 0, 0, 20, 0, 0, 0], odd_vp8].concat();
        let second = [vec![0, 0, 0, 0, 0, 0, 7, 0, 0, 7, 0, 0, 20, 0, 0, 0], vp8(16383)].concat();
        let body = [
            b"WEBP".to_vec(),
            chunk(b"VP8X", &[2, 0, 0, 0, 7, 0, 0, 7, 0, 0]),
            chunk(b"ANIM", &[0; 6]),
            chunk(b"ANMF", &first),
            chunk(b"ANMF", &second),
        ]
        .concat();
        assert!(!honest(&chunk(b"RIFF", &body), 64));
    }

    #[test]
    fn large_photos_open_and_take_little_more_than_themselves() {
        let mut photo = Vec::new();
        let row: Vec<u8> = (0..6000 * 3).map(|i| (i / 71) as u8).collect();
        let e = codecs::jpeg::JpegEncoder::new(&mut photo);
        e.write_image(&row.repeat(4000), 6000, 4000, ExtendedColorType::Rgb8).unwrap();
        // A narrow part of it, because scaling is slow in tests.
        let (d, most, _) = weigh(|| open(&photo, &req(10, 4000, false)));
        assert!(matches!(d, Some(Decoded::Still(i)) if (i.w, i.h) == (10, 4000)));
        assert!(most < 90, "{most} MB");

        let mut grey = Vec::new();
        let e = codecs::png::PngEncoder::new(&mut grey);
        e.write_image(&vec![128; 1 << 22], 2048, 2048, ExtendedColorType::L8).unwrap();
        let (d, most, _) = weigh(|| open(&grey, &req(420, 420, false)));
        assert!(matches!(d, Some(Decoded::Still(i)) if i.px[0] == 0xff80_8080));
        assert!(most < 8, "{most} MB");

        let (d, most, _) = weigh(|| open(&stretched(8000, 8000, 1), &req(420, 420, false)));
        assert!(d.is_none() && most < 2, "{most} MB");
    }

    #[test]
    fn fast_downscale_and_premul_match_reference_bit_for_bit() {
        for ((iw, ih), (w, h)) in
            [((40, 20), (16, 8)), ((128, 128), (40, 40)), ((100, 73), (37, 27)), ((96, 54), (42, 24))]
        {
            let rgba = RgbaImage::from_fn(iw, ih, |x, y| {
                Rgba([
                    ((x * 17 + y * 31) % 256) as u8,
                    ((x * 53 + y * 7) % 256) as u8,
                    ((x * 11 + y * 43) % 256) as u8,
                    ((x * 29 + y * 13) % 256) as u8,
                ])
            });
            let fast = fit_rgba(&rgba, w, h);
            let ref_img = fit_generic(&DynamicImage::ImageRgba8(rgba), w, h);
            assert_eq!((fast.w, fast.h, fast.opaque), (ref_img.w, ref_img.h, ref_img.opaque));
            assert_eq!(fast.px, ref_img.px, "mismatch at ({iw}x{ih} -> {w}x{h})");

            let rgb = image::RgbImage::from_fn(iw, ih, |x, y| {
                image::Rgb([
                    ((x * 19 + y * 23) % 256) as u8,
                    ((x * 41 + y * 5) % 256) as u8,
                    ((x + y * 37) % 256) as u8,
                ])
            });
            let dyn_rgb = DynamicImage::ImageRgb8(rgb);
            let fast_rgb = fit_dyn(&dyn_rgb, w, h);
            let ref_rgb = fit_generic(&dyn_rgb, w, h);
            assert_eq!((fast_rgb.w, fast_rgb.h, fast_rgb.opaque), (ref_rgb.w, ref_rgb.h, ref_rgb.opaque));
            assert_eq!(fast_rgb.px, ref_rgb.px, "rgb mismatch at ({iw}x{ih} -> {w}x{h})");
        }
    }
}
