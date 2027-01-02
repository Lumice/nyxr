use super::geometry::{dims, swaps, turn, unturn, Crop};
use super::Kind;
use crate::canvas::Img;
use crate::images;
use crate::upload::Source as Input;
use image::codecs::{gif, jpeg, png, webp};
use image::metadata::{LoopCount, Orientation};
use image::{
    imageops, AnimationDecoder, Delay, DynamicImage, ExtendedColorType, Frame, Frames, GenericImageView, ImageDecoder,
    ImageEncoder, ImageFormat, Rgba, RgbaImage,
};
use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const BAD: &str = "Couldn't read this picture. It may be damaged or too large to open.";
const WRITE: &str = "Couldn't save this crop.";

pub struct Source {
    input: Input,
    kind: ImageFormat,
    pub dims: (u32, u32),
    pub moving: bool,
}

pub type Picked = (String, Input);

pub(crate) fn open(path: &Path) -> Result<Picked, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let read = || {
        let meta = path.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("Choose an ordinary file.".into());
        }
        if meta.len() > crate::attach::HUGE {
            return Err("The file is over 100 MB.".into());
        }
        let file = File::open(path).map_err(|e| e.to_string())?;
        Ok(Input::Disk(Arc::new(file), meta.len(), meta.modified().ok()))
    };
    read().map(|input| (name.clone(), input)).map_err(|e: String| format!("{name}: {e}"))
}

fn read(input: &Input) -> Result<Cow<'_, [u8]>, &'static str> {
    match input {
        Input::Memory(bytes) => Ok(Cow::Borrowed(bytes.as_slice())),
        Input::Disk(file, len, _) => {
            let changed = "The file changed. Choose it again.";
            input.check().map_err(|_| changed)?;
            let mut file = &**file;
            file.rewind().map_err(|_| BAD)?;
            let mut bytes = Vec::new();
            if file.take(*len + 1).read_to_end(&mut bytes).map_err(|_| BAD)? as u64 != *len {
                return Err(changed);
            }
            input.check().map_err(|_| changed)?;
            Ok(Cow::Owned(bytes))
        }
    }
}

pub struct Prepared {
    pub source: Arc<Source>,
    pub image: Img,
}

pub struct Saved {
    pub url: String,
    pub preview: Option<(Img, u32, u32)>,
}

#[derive(Debug)]
pub enum Problem {
    Still(&'static str),
    Error(&'static str),
}

struct Motion<'a> {
    frames: Frames<'a>,
    repeat: Option<gif::Repeat>,
    orientation: Orientation,
}

fn motion(bytes: &[u8], kind: ImageFormat) -> Result<Option<Motion<'_>>, &'static str> {
    let bad = |_| BAD;
    let budget = images::limits(images::MOST);
    let check = |(w, h): (u32, u32), copies: u64| {
        let area = u64::from(w) * u64::from(h);
        if area == 0 || area > images::MOST / copies || budget.check_dimensions(w, h).is_err() {
            Err(BAD)
        } else {
            Ok(area)
        }
    };
    let cursor = Cursor::new(bytes);
    let (frames, repeat, orientation) = match kind {
        ImageFormat::Gif => {
            let Some(repeat) = gif_motion(bytes) else { return Ok(None) };
            let mut d = gif::GifDecoder::new(cursor).map_err(bad)?;
            check(d.dimensions(), 16)?;
            d.set_limits(budget).map_err(bad)?;
            (d.into_frames(), repeat, Orientation::NoTransforms)
        }
        ImageFormat::WebP => {
            let mut d = webp::WebPDecoder::new(cursor).map_err(bad)?;
            if !d.has_animation() {
                return Ok(None);
            }
            let area = check(d.dimensions(), 16)?;
            if !images::honest(bytes, area) {
                return Err(BAD);
            }
            let orientation = d.orientation().unwrap_or(Orientation::NoTransforms);
            let repeat = repeat_plays(d.loop_count());
            (d.into_frames(), repeat, orientation)
        }
        ImageFormat::Png => {
            let mut d = png::PngDecoder::with_limits(cursor, budget.clone()).map_err(bad)?;
            if !d.is_apng().map_err(bad)? {
                return Ok(None);
            }
            check(d.dimensions(), 24)?;
            let orientation = d.orientation().unwrap_or(Orientation::NoTransforms);
            let d = d.apng().map_err(bad)?;
            let repeat = repeat_plays(d.loop_count());
            (d.into_frames(), repeat, orientation)
        }
        _ => return Ok(None),
    };
    Ok(Some(Motion { frames, repeat, orientation }))
}

fn repeat_plays(plays: LoopCount) -> Option<gif::Repeat> {
    match plays {
        LoopCount::Infinite => Some(gif::Repeat::Infinite),
        LoopCount::Finite(n) if n.get() > 1 => Some(gif::Repeat::Finite((n.get() - 1).min(u16::MAX as u32) as u16)),
        _ => None,
    }
}

/// Finds a second image and the GIF repeat extension. A missing extension plays once.
fn gif_motion(bytes: &[u8]) -> Option<Option<gif::Repeat>> {
    fn blocks(bytes: &[u8], at: &mut usize) -> Option<()> {
        loop {
            let n = usize::from(*bytes.get(*at)?);
            *at += n + 1;
            if n == 0 {
                return Some(());
            }
        }
    }
    let table = |flag: u8| if flag & 128 != 0 { 3 << (usize::from(flag & 7) + 1) } else { 0 };
    let mut at = 13 + table(*bytes.get(10)?);
    let mut repeat = None;
    let mut images = 0;
    while let Some(&block) = bytes.get(at) {
        match block {
            0x21 => {
                if bytes.get(at + 1..at + 15).is_some_and(|s| {
                    s.starts_with(b"\xff\x0bNETSCAPE2.0\x03") || s.starts_with(b"\xff\x0bANIMEXTS1.0\x03")
                }) {
                    if let Some(&[1, lo, hi]) = bytes.get(at + 15..at + 18) {
                        let n = u16::from_le_bytes([lo, hi]);
                        repeat = Some(if n == 0 { gif::Repeat::Infinite } else { gif::Repeat::Finite(n) });
                    }
                }
                at += 2;
                blocks(bytes, &mut at)?;
            }
            0x2c => {
                images += 1;
                // The rest of the animation is read by the decoder.
                if images == 2 {
                    return Some(repeat);
                }
                at += 11 + table(*bytes.get(at + 9)?);
                blocks(bytes, &mut at)?;
            }
            _ => break,
        }
    }
    None
}

pub fn prepare(name: &str, input: Input, (w, h): (u32, u32), stop: &AtomicBool) -> Result<Prepared, String> {
    if stopped(stop) {
        return Err(String::new());
    }
    let bytes = read(&input)?;
    let kind = image::guess_format(&bytes)
        .ok()
        .filter(|kind| matches!(kind, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP))
        .ok_or_else(|| format!("{name}: choose a PNG, JPEG, GIF or WebP picture."))?;
    let make = |im: DynamicImage, orientation| {
        let dims = dims(im.dimensions(), orientation);
        let (w, h) = if swaps(orientation) { (h, w) } else { (w, h) };
        let mut small = if im.width() > w || im.height() > h { im.thumbnail(w, h) } else { im };
        small.apply_orientation(orientation);
        (dims, images::premul(&small.into_rgba8()))
    };
    let animated = {
        let _one = images::lock_large();
        if stopped(stop) {
            return Err(String::new());
        }
        motion(&bytes, kind)?
            .map(|mut m| {
                let first = m.frames.next().ok_or(BAD)?.map_err(|_| BAD)?;
                Ok::<_, &str>(make(DynamicImage::ImageRgba8(first.into_buffer()), m.orientation))
            })
            .transpose()?
    };
    let moving = animated.is_some();
    let (dims, image) = match animated {
        Some(found) => found,
        None => images::read_still(&bytes, kind, false, u64::MAX, true, |im, o| Some(make(im, o))).ok_or(BAD)?,
    };
    drop(bytes);
    Ok(Prepared { source: Arc::new(Source { input, kind, dims, moving }), image })
}

fn stopped(stop: &AtomicBool) -> bool {
    stop.load(Ordering::Relaxed)
}

fn crop_image(im: &DynamicImage, orientation: Orientation, crop: Crop, ratio: f64, (w, h): (u32, u32)) -> RgbaImage {
    let upright = dims(im.dimensions(), orientation);
    let rotated = unturn(crop.sample(upright, ratio), upright, turn(crop.turn));
    let (x, y, cw, ch) = unturn(rotated, im.dimensions(), orientation);
    let (w, h) = dims(dims((w, h), turn(crop.turn)), orientation);
    let view = imageops::crop_imm(im, x, y, cw, ch);
    let mut out = DynamicImage::ImageRgba8(if (cw, ch) == (w, h) { view.to_image() } else { scale(&*view, w, h) });
    out.apply_orientation(orientation);
    out.apply_orientation(turn(crop.turn));
    out.into_rgba8()
}

/// Averages translucent pixels without pulling in the colours behind their alpha.
fn scale(im: &impl GenericImageView<Pixel = Rgba<u8>>, w: u32, h: u32) -> RgbaImage {
    struct Premultiplied<'a, I>(&'a I);
    impl<I: GenericImageView<Pixel = Rgba<u8>>> GenericImageView for Premultiplied<'_, I> {
        type Pixel = Rgba<u8>;

        fn dimensions(&self) -> (u32, u32) {
            self.0.dimensions()
        }

        fn get_pixel(&self, x: u32, y: u32) -> Rgba<u8> {
            let Rgba([r, g, b, a]) = self.0.get_pixel(x, y);
            let premul = |v| ((u32::from(v) * u32::from(a) + 127) / 255) as u8;
            Rgba([premul(r), premul(g), premul(b), a])
        }
    }
    let mut small = imageops::thumbnail(&Premultiplied(im), w, h);
    for p in small.pixels_mut() {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p.0[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    small
}

struct Capped {
    bytes: Vec<u8>,
    max: usize,
    full: bool,
}

impl Capped {
    fn new(max: usize) -> Self {
        Self { bytes: Vec::new(), max, full: false }
    }
}

impl Write for Capped {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > self.max - self.bytes.len() {
            self.full = true;
            return Err(io::Error::other("picture is too large"));
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn still_bytes(im: &RgbaImage, out: &mut Capped) -> image::ImageResult<()> {
    let (w, h) = im.dimensions();
    if im.pixels().any(|p| p[3] < 255) {
        png::PngEncoder::new(out).write_image(im.as_raw(), w, h, ExtendedColorType::Rgba8)
    } else {
        let rgb: Vec<_> = im.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
        jpeg::JpegEncoder::new_with_quality(out, 90).encode(&rgb, w, h, ExtendedColorType::Rgb8)
    }
}

/// GIF measures delays in hundredths of a second. Round the running time so
/// successive WebP frames don't all lose the same fraction.
fn gif_frames(
    m: Motion<'_>,
    crop: Crop,
    ratio: f64,
    size: (u32, u32),
    out: &mut Capped,
    stop: &AtomicBool,
) -> Result<(), &'static str> {
    let mut writer = gif::GifEncoder::new_with_speed(out, 10);
    if let Some(repeat) = m.repeat {
        writer.set_repeat(repeat).map_err(|_| WRITE)?;
    }
    let (mut time, mut before) = (0.0, 0u64);
    for f in m.frames {
        if stopped(stop) {
            return Err(WRITE);
        }
        let f = f.map_err(|_| BAD)?;
        let (num, den) = f.delay().numer_denom_ms();
        time += f64::from(num) / f64::from(den) / 10.0;
        let ticks = time.round() as u64;
        let mut delay = ticks - before;
        before = ticks;
        let im = DynamicImage::ImageRgba8(f.into_buffer());
        let mut frame = crop_image(&im, m.orientation, crop, ratio, size);
        // GIF has one transparent palette entry.
        for p in frame.pixels_mut() {
            if p[3] < 128 {
                *p = Rgba([0, 0, 0, 0]);
            } else {
                p[3] = 255;
            }
        }
        while delay > u64::from(u16::MAX) {
            writer
                .encode_frame(Frame::from_parts(frame.clone(), 0, 0, Delay::from_numer_denom_ms(655350, 1)))
                .map_err(|_| WRITE)?;
            delay -= u64::from(u16::MAX);
        }
        let delay = Delay::from_numer_denom_ms(delay as u32 * 10, 1);
        writer.encode_frame(Frame::from_parts(frame, 0, 0, delay)).map_err(|_| WRITE)?;
    }
    Ok(())
}

pub fn export(
    source: &Source,
    kind: Kind,
    crop: Crop,
    still: bool,
    max: usize,
    preview: bool,
    stop: &AtomicBool,
) -> Result<Saved, Problem> {
    let ratio = kind.ratio();
    let size = kind.output(crop.size(source.dims, ratio));
    let moving = source.moving && !still;
    if moving && !kind.moves() {
        return Err(Problem::Still("This picture can't be animated here."));
    }
    if stopped(stop) {
        return Err(Problem::Error(WRITE));
    }
    let bytes = read(&source.input).map_err(Problem::Error)?;
    // A WebP or APNG can carry an orientation even when it moves.
    if moving && crop == Crop::default() && kind.fits(source.dims) && bytes.len() <= max {
        let _one = images::lock_large();
        let m = motion(&bytes, source.kind).map_err(Problem::Error)?.ok_or(Problem::Error(BAD))?;
        if m.orientation == Orientation::NoTransforms {
            return result(&bytes, preview.then_some(source.dims), stop);
        }
    }

    if moving {
        let mut size = size;
        loop {
            if stopped(stop) {
                return Err(Problem::Error(WRITE));
            }
            let mut out = Capped::new(max);
            let encoded = {
                let _one = images::lock_large();
                let m = motion(&bytes, source.kind).map_err(Problem::Error)?.ok_or(Problem::Error(BAD))?;
                gif_frames(m, crop, ratio, size, &mut out, stop)
            };
            if !out.full {
                encoded.map_err(Problem::Error)?;
                return result(&out.bytes, preview.then_some(size), stop);
            }
            let next = smaller(size, ratio, kind.minimum());
            if size == next {
                return Err(Problem::Still("The animation is too large to upload."));
            }
            size = next;
        }
    }

    let save = |im, o| {
        let mut size = size;
        loop {
            if stopped(stop) {
                return Err(Problem::Error(WRITE));
            }
            let cropped = crop_image(&im, o, crop, ratio, size);
            let mut out = Capped::new(max);
            let encoded = still_bytes(&cropped, &mut out);
            if !out.full {
                encoded.map_err(|_| Problem::Error(WRITE))?;
                return result(&out.bytes, preview.then_some(size), stop);
            }
            let next = smaller(size, ratio, kind.minimum());
            if size == next {
                return Err(Problem::Error("The picture is too large to upload."));
            }
            size = next;
        }
    };
    if source.moving {
        let _one = images::lock_large();
        let mut m = motion(&bytes, source.kind).map_err(Problem::Error)?.ok_or(Problem::Error(BAD))?;
        let frame = m.frames.next().ok_or(Problem::Error(BAD))?.map_err(|_| Problem::Error(BAD))?;
        drop(m.frames);
        return save(DynamicImage::ImageRgba8(frame.into_buffer()), m.orientation);
    }
    images::read_still(&bytes, source.kind, false, u64::MAX, true, |im, o| Some(save(im, o)))
        .ok_or(Problem::Error(BAD))?
}

fn smaller((w, h): (u32, u32), ratio: f64, min: u32) -> (u32, u32) {
    if h <= min {
        return (w, h);
    }
    let h = (h * 3 / 4).max(min);
    ((f64::from(h) * ratio).round() as u32, h)
}

fn result(data: &[u8], preview: Option<(u32, u32)>, stop: &AtomicBool) -> Result<Saved, Problem> {
    if stopped(stop) {
        return Err(Problem::Error(WRITE));
    }
    let url = crate::admin::data_url("Crop", data).map_err(|_| Problem::Error(WRITE))?;
    let preview = preview.and_then(|(w, h)| {
        let (im, ..) = crate::attach::shrink(data, 256, 256)?;
        Some((im, w, h))
    });
    Ok(Saved { url, preview })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(bytes: Vec<u8>) -> Input {
        Input::Memory(Arc::new(bytes))
    }

    fn from_url(saved: Saved) -> Vec<u8> {
        crate::prefs::unbase64(saved.url.split_once(',').unwrap().1).unwrap()
    }

    #[test]
    fn exif_is_applied_in_the_preview_and_export() {
        let mut bytes = Vec::new();
        {
            let mut jpeg = jpeg::JpegEncoder::new_with_quality(&mut bytes, 95);
            jpeg.set_exif_metadata(b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec())
                .unwrap();
            let photo = image::RgbImage::from_fn(24, 16, |x, _| {
                if x < 12 {
                    image::Rgb([255, 0, 0])
                } else {
                    image::Rgb([0, 0, 255])
                }
            });
            jpeg.encode(photo.as_raw(), 24, 16, ExtendedColorType::Rgb8).unwrap();
        }
        let stop = AtomicBool::new(false);
        let p = prepare("photo.jpg", memory(bytes), (24, 24), &stop).unwrap();
        assert_eq!(p.source.dims, (16, 24));
        assert_eq!((p.image.w, p.image.h), (16, 24));
        assert!(p.image.px[0] & 0x00ff0000 > 0x00e00000);
        let cropped = export(&p.source, Kind::Avatar, Crop::default(), false, 1 << 20, false, &stop).unwrap();
        assert!(cropped.url.starts_with("data:image/jpeg;"));
        let pixels = image::load_from_memory(&from_url(cropped)).unwrap().into_rgb8();
        assert_eq!(pixels.dimensions(), (16, 16));
        assert!(pixels.get_pixel(7, 0)[0] > 220);
        assert!(pixels.get_pixel(7, 15)[2] > 220);
    }

    #[test]
    fn transparent_pixels_survive_and_the_byte_cap_is_checked() {
        let original = RgbaImage::from_fn(42, 30, |x, y| Rgba([200, x as u8, y as u8, if x < 21 { 0 } else { 190 }]));
        let mut png = Vec::new();
        png::PngEncoder::new(&mut png).write_image(original.as_raw(), 42, 30, ExtendedColorType::Rgba8).unwrap();
        let stop = AtomicBool::new(false);
        let p = prepare("clear.png", memory(png), (24, 24), &stop).unwrap();
        let saved = export(&p.source, Kind::Icon, Crop::default(), false, 1 << 20, false, &stop).unwrap();
        assert!(saved.url.starts_with("data:image/png;"));
        let im = image::load_from_memory(&from_url(saved)).unwrap().into_rgba8();
        assert_eq!(im.dimensions(), (30, 30));
        assert_eq!((im.get_pixel(0, 12)[3], im.get_pixel(29, 12)[3]), (0, 190));
        assert!(matches!(
            export(&p.source, Kind::Icon, Crop::default(), false, 12, false, &stop),
            Err(Problem::Error(_))
        ));
    }

    fn animation(repeat: Option<gif::Repeat>) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut gif = gif::GifEncoder::new(&mut bytes);
            if let Some(repeat) = repeat {
                gif.set_repeat(repeat).unwrap();
            }
            for (shade, delay) in [(0, 70), (255, 110)] {
                let im = RgbaImage::from_pixel(16, 16, Rgba([shade, 0, 255 - shade, 255]));
                gif.encode_frame(Frame::from_parts(im, 0, 0, Delay::from_numer_denom_ms(delay, 1))).unwrap();
            }
        }
        bytes
    }

    #[test]
    fn gif_keeps_each_frame_and_its_delay_and_repeat() {
        let stop = AtomicBool::new(false);
        for repeat in [None, Some(gif::Repeat::Finite(3)), Some(gif::Repeat::Infinite)] {
            let bytes = animation(repeat);
            let p = prepare("moving.gif", memory(bytes.clone()), (12, 12), &stop).unwrap();
            assert!(p.source.moving);
            let original = export(&p.source, Kind::Icon, Crop::default(), false, 1 << 20, false, &stop).unwrap();
            assert_eq!(from_url(original), bytes);
            let c = Crop { zoom: 2.0, ..Crop::default() };
            let gif = export(&p.source, Kind::Icon, c, false, 1 << 20, false, &stop).unwrap();
            let gif = from_url(gif);
            match repeat {
                None => assert!(matches!(gif_motion(&gif), Some(None))),
                Some(gif::Repeat::Finite(3)) => assert!(matches!(gif_motion(&gif), Some(Some(gif::Repeat::Finite(3))))),
                _ => assert!(matches!(gif_motion(&gif), Some(Some(gif::Repeat::Infinite)))),
            }
            let decoder = gif::GifDecoder::new(Cursor::new(&gif)).unwrap();
            assert_eq!(decoder.dimensions(), (8, 8));
            let frames = decoder.into_frames().collect_frames().unwrap();
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0].delay().numer_denom_ms(), (70, 1));
            assert_eq!(frames[1].delay().numer_denom_ms(), (110, 1));
            assert_ne!(frames[0].buffer(), frames[1].buffer());
            assert!(matches!(export(&p.source, Kind::Icon, c, false, 32, false, &stop), Err(Problem::Still(_))));
            let still = export(&p.source, Kind::Icon, c, true, 1 << 20, false, &stop).unwrap();
            assert!(still.url.starts_with("data:image/jpeg;"));
        }
    }

    #[test]
    fn webp_exports_to_gif_with_rounded_delays_and_the_same_number_of_plays() {
        fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], bytes: &[u8]) {
            out.extend(tag);
            out.extend((bytes.len() as u32).to_le_bytes());
            out.extend(bytes);
            if !bytes.len().is_multiple_of(2) {
                out.push(0);
            }
        }
        let mut webp = b"RIFF\0\0\0\0WEBP".to_vec();
        chunk(&mut webp, b"VP8X", &[2, 0, 0, 0, 15, 0, 0, 11, 0, 0]);
        chunk(&mut webp, b"ANIM", &[0, 0, 0, 0, 3, 0]);
        for (shade, time) in [(32, 47), (192, 47)] {
            let mut still = Vec::new();
            webp::WebPEncoder::new_lossless(&mut still)
                .write_image(&[shade; 16 * 12 * 3], 16, 12, ExtendedColorType::Rgb8)
                .unwrap();
            let mut frame = vec![0, 0, 0, 0, 0, 0, 15, 0, 0, 11, 0, 0, time, 0, 0, 2];
            frame.extend(&still[12..]);
            chunk(&mut webp, b"ANMF", &frame);
        }
        let len = (webp.len() - 8) as u32;
        webp[4..8].copy_from_slice(&len.to_le_bytes());
        let stop = AtomicBool::new(false);
        let p = prepare("moving.webp", memory(webp), (16, 16), &stop).unwrap();
        assert!(p.source.moving);
        let saved = export(&p.source, Kind::Avatar, Crop::default(), false, 1 << 20, false, &stop).unwrap();
        let gif = from_url(saved);
        assert!(matches!(gif_motion(&gif), Some(Some(gif::Repeat::Finite(2)))));
        let frames = gif::GifDecoder::new(Cursor::new(&gif)).unwrap().into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].delay().numer_denom_ms(), (50, 1));
        assert_eq!(frames[1].delay().numer_denom_ms(), (40, 1));
    }

    #[test]
    fn a_cancelled_worker_does_not_encode() {
        let stop = AtomicBool::new(false);
        let p = prepare("moving.gif", memory(animation(None)), (16, 16), &stop).unwrap();
        stop.store(true, Ordering::Relaxed);
        assert!(export(&p.source, Kind::Avatar, Crop::default(), false, 1 << 20, false, &stop).is_err());
    }
}
