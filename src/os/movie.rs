//! A demuxer with one caller-owned input. Never pass a filename or URL to FFmpeg.
use super::{find, library, Sample};
use crate::film::Source;
use crate::voice::{
    video::{Av, Frame, Packet},
    Picture,
};
use std::ffi::{c_char, c_void, CStr};
use std::ptr::null_mut as nil;
use std::sync::OnceLock;

type P = *mut c_void;
type Result<T> = std::result::Result<T, ()>;
type Read = unsafe extern "C" fn(P, *mut u8, i32) -> i32;
type Seek = unsafe extern "C" fn(P, i64, i32) -> i64;
type Free = unsafe extern "C" fn(*mut P);
const EOF: i32 = -541478725;

#[derive(Clone, Copy)]
struct Api {
    av: Av,
    alloc: unsafe extern "C" fn(usize) -> P,
    free: unsafe extern "C" fn(P),
    io: unsafe extern "C" fn(P, i32, i32, P, Read, P, Seek) -> P,
    free_io: Free,
    format: unsafe extern "C" fn() -> P,
    input: unsafe extern "C" fn(*const c_char) -> P,
    open: unsafe extern "C" fn(*mut P, *const c_char, P, P) -> i32,
    close: Free,
    read: unsafe extern "C" fn(P, *mut Packet) -> i32,
    seek: unsafe extern "C" fn(P, i32, i64, i32) -> i32,
    flush: unsafe extern "C" fn(P),
    name: unsafe extern "C" fn(i32) -> *const c_char,
    decoder: unsafe extern "C" fn(i32) -> P,
    params: unsafe extern "C" fn(P, P) -> i32,
    angle: unsafe extern "C" fn(*const i32) -> f64,
    stereo: unsafe extern "C" fn(P, i32),
    setup: unsafe extern "C" fn(*mut P, P, i32, i32, P, i32, i32, i32, P) -> i32,
    init: unsafe extern "C" fn(P) -> i32,
    convert: unsafe extern "C" fn(P, *mut *mut u8, i32, P, i32) -> i32,
    free_swr: Free,
}

impl Api {
    unsafe fn load(v: u32) -> std::result::Result<Self, String> {
        let av = Av::version(v)?;
        let lib = |name: &str, n| library(&[&format!("lib{name}.so.{n}")], name);
        let (u, c, f, s) = (lib("avutil", v - 2)?, lib("avcodec", v)?, lib("avformat", v)?, lib("swresample", v - 56)?);
        Ok(Self {
            av,
            alloc: find(u, "av_malloc")?,
            free: find(u, "av_free")?,
            io: find(f, "avio_alloc_context")?,
            free_io: find(f, "avio_context_free")?,
            format: find(f, "avformat_alloc_context")?,
            input: find(f, "av_find_input_format")?,
            open: find(f, "avformat_open_input")?,
            close: find(f, "avformat_close_input")?,
            read: find(f, "av_read_frame")?,
            seek: find(f, "av_seek_frame")?,
            flush: find(c, "avcodec_flush_buffers")?,
            name: find(c, "avcodec_get_name")?,
            decoder: find(c, "avcodec_find_decoder")?,
            params: find(c, "avcodec_parameters_to_context")?,
            angle: find(u, "av_display_rotation_get")?,
            stereo: find(u, "av_channel_layout_default")?,
            setup: find(s, "swr_alloc_set_opts2")?,
            init: find(s, "swr_init")?,
            convert: find(s, "swr_convert")?,
            free_swr: find(s, "swr_free")?,
        })
    }
}

// Byte offsets in the 64-bit public headers, checked with offsetof for 7.1,
// 8.1 and 9.1. Only AVFrame differs here (libavutil 59 still had key_frame).
unsafe fn field<T: Copy>(p: P, at: usize) -> T {
    p.byte_add(at).cast::<T>().read()
}
unsafe extern "C" fn deny(_: P, _: P, _: P, _: i32, _: P) -> i32 {
    -1
}
unsafe extern "C" fn read(p: P, b: *mut u8, n: i32) -> i32 {
    if n <= 0 {
        return -1;
    }
    match (*p.cast::<Source>()).read(std::slice::from_raw_parts_mut(b, n as usize)) {
        Ok(0) => EOF,
        Ok(n) => n as i32,
        Err(_) => -1,
    }
}
unsafe extern "C" fn seek(p: P, n: i64, how: i32) -> i64 {
    (*p.cast::<Source>()).seek(n, how & !0x20000).unwrap_or(-1)
}

fn check(ok: bool) -> Result<()> {
    ok.then_some(()).ok_or(())
}
fn size(w: i32, h: i32) -> bool {
    (1..=1920).contains(&w) && (1..=1920).contains(&h) && w * h <= 1920 * 1080
}

struct Track {
    index: i32,
    ctx: P,
    ms: f64,
}
impl Default for Track {
    fn default() -> Self {
        Self { index: -1, ctx: nil(), ms: 0. }
    }
}

pub struct Movie {
    api: Api,
    source: Box<Source>,
    io: P,
    format: P,
    tracks: [Track; 2],
    packet: *mut Packet,
    frame: *mut Frame,
    receiving: Option<usize>,
    draining: usize,
    start: i64,
    pub duration: i64,
    turn: i32,
    swr: P,
    audio: (i32, i32, i32),
}

impl Drop for Movie {
    fn drop(&mut self) {
        // All pointers are owned, including the possibly replaced AVIO buffer.
        unsafe {
            let a = self.api;
            (a.free_swr)(&mut self.swr);
            for t in &mut self.tracks {
                (a.av.free)(&mut t.ctx);
            }
            (a.av.frame_free)((&raw mut self.frame).cast());
            (a.av.packet_free)((&raw mut self.packet).cast());
            (a.close)(&mut self.format);
            if !self.io.is_null() {
                (a.free)(field(self.io, 8));
                (a.free_io)(&mut self.io);
            }
        }
    }
}

impl Movie {
    pub fn open(source: Source) -> Result<Self> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        let api = API.get_or_init(|| [63, 62, 61].into_iter().find_map(|v| unsafe { Api::load(v).ok() }));
        Self::start(api.ok_or(())?, source)
    }

    fn start(a: Api, mut source: Source) -> Result<Self> {
        check(usize::BITS == 64)?;
        let mut header = [0; 8];
        source.exact(&mut header)?;
        source.seek(0, 0)?;
        let kind = if header[..4] == [0x1a, 0x45, 0xdf, 0xa3] {
            c"matroska"
        } else if matches!(&header[4..], b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free") {
            c"mov"
        } else {
            return Err(());
        };
        // SAFETY: the source stays boxed until both the demuxer and AVIO are gone.
        unsafe {
            let mut m = Movie {
                api: a,
                source: Box::new(source),
                io: nil(),
                format: nil(),
                tracks: Default::default(),
                packet: (a.av.packet)(),
                frame: (a.av.frame)(),
                receiving: None,
                draining: 0,
                start: 0,
                duration: 0,
                turn: 0,
                swr: nil(),
                audio: (0, 0, 0),
            };
            let fmt = (a.input)(kind.as_ptr());
            check(!fmt.is_null() && !m.frame.is_null() && !m.packet.is_null())?;
            let buffer = (a.alloc)(32768);
            check(!buffer.is_null())?;
            m.io = (a.io)(buffer, 32768, 0, (&raw mut *m.source).cast(), read, nil(), seek);
            if m.io.is_null() {
                (a.free)(buffer);
                return Err(());
            }
            m.format = (a.format)();
            let f = m.format;
            check(!f.is_null())?;
            for (key, value) in [(c"max_streams", c"8"), (c"indexmem", c"1048576"), (c"protocol_whitelist", c"none")] {
                check((a.av.set)(f, key.as_ptr(), value.as_ptr(), 0) >= 0)?;
            }
            f.byte_add(448).cast::<P>().write(deny as *const () as P);
            f.byte_add(32).cast::<P>().write(m.io);
            check((a.open)(&mut m.format, std::ptr::null(), fmt, nil()) >= 0)?;
            let n = field::<u32>(f, 44);
            check((1..=8).contains(&n))?;
            let streams = field::<*const P>(f, 48);
            for i in 0..n {
                m.track(*streams.add(i as usize), i as i32)?;
            }
            check(m.tracks[0].index >= 0)?;
            let start = field::<i64>(f, 96);
            if start != i64::MIN {
                m.start = start / 1000;
            }
            m.duration = (field::<i64>(f, 104) / 1000).max(m.duration);
            check(m.duration <= 86_400_000)?;
            Ok(m)
        }
    }

    unsafe fn track(&mut self, s: P, index: i32) -> Result<()> {
        let a = self.api;
        let par = field::<P>(s, 16);
        let k = field::<i32>(par, 0) as usize;
        if k > 1 {
            return Ok(());
        }
        let id = field::<i32>(par, 4);
        let name = CStr::from_ptr((a.name)(id)).to_bytes();
        check(if k == 0 {
            matches!(name, b"h264" | b"hevc" | b"vp8" | b"vp9" | b"av1")
        } else {
            matches!(name, b"aac" | b"mp3" | b"opus" | b"vorbis")
        })?;
        let t = &mut self.tracks[k];
        if t.index >= 0 {
            return Ok(());
        }
        if k == 0 {
            check(size(field(par, 72), field(par, 76)))?;
            let side = field::<P>(par, 32);
            for j in 0..field::<i32>(par, 40).min(64) {
                let d = side.byte_add(j as usize * 24);
                if field::<i32>(d, 16) == 5 && field::<usize>(d, 8) >= 36 {
                    self.turn = ((-(a.angle)(field(d, 0)) / 90.).round() as i32).rem_euclid(4);
                }
            }
        }
        let [num, den] = field::<[i32; 2]>(s, 32);
        check(num > 0 && den > 0)?;
        t.ms = 1000. * num as f64 / den as f64;
        if k == 0 {
            self.duration = (field::<i64>(s, 48).max(0) as f64 * t.ms).round() as i64;
        }
        t.index = index;
        let dec = (a.decoder)(id);
        check(!dec.is_null())?;
        t.ctx = (a.av.new)(dec);
        check(!t.ctx.is_null() && (a.params)(t.ctx, par) >= 0)?;
        for (key, val) in [(c"threads", c"1"), (c"max_pixels", c"2228224"), (c"max_samples", c"65536")] {
            check((a.av.set)(t.ctx, key.as_ptr(), val.as_ptr(), 0) >= 0)?;
        }
        check((a.av.open)(t.ctx, dec, nil()) >= 0)
    }

    pub fn seek(&mut self, ms: i64) -> Result<()> {
        unsafe {
            let t = &self.tracks[0];
            let pts = ((ms + self.start) as f64 / t.ms) as i64;
            check((self.api.seek)(self.format, t.index, pts, 1) >= 0)?;
            for t in &self.tracks {
                if t.index >= 0 {
                    (self.api.flush)(t.ctx);
                }
            }
            (self.api.free_swr)(&mut self.swr);
            self.receiving = None;
            self.draining = 0;
        }
        Ok(())
    }

    pub fn next(&mut self, pic: &mut Picture, sound: &mut Vec<f32>) -> Result<Sample> {
        let a = self.api;
        // Drain each packet fully before reading another. Send EOF once per track.
        unsafe {
            for _ in 0..4096 {
                if let Some(k) = self.receiving {
                    let t = &self.tracks[k];
                    match (a.av.receive)(t.ctx, self.frame) {
                        0 => {
                            let pts = field::<i64>(self.frame.cast(), 136);
                            check(pts != i64::MIN)?;
                            let ms = ((pts as f64 * t.ms) as i64).saturating_sub(self.start);
                            check((-86_400_000..=86_400_000).contains(&ms))?;
                            if k == 0 {
                                return Ok(Sample::Video(ms, self.picture(pic)?));
                            }
                            self.sound(sound)?;
                            return Ok(Sample::Sound(ms));
                        }
                        -11 | EOF => self.receiving = None,
                        _ => return Err(()),
                    }
                }
                let mut packet = self.packet;
                let status = if self.draining == 0 { (a.read)(self.format, packet) } else { EOF };
                check(status >= 0 || status == EOF)?;
                let k = if status >= 0 {
                    check((0..=8 << 20).contains(&(*packet).size))?;
                    let Some(k) = self.tracks.iter().position(|t| t.index == (*packet).stream) else {
                        (a.av.packet_empty)(packet);
                        continue;
                    };
                    k
                } else {
                    let k = self.draining;
                    if k >= 2 || self.tracks[k].index < 0 {
                        return Ok(Sample::End);
                    }
                    self.draining += 1;
                    packet = nil();
                    k
                };
                let ret = (a.av.send)(self.tracks[k].ctx, packet);
                (a.av.packet_empty)(self.packet);
                check(ret >= 0)?;
                self.receiving = Some(k);
            }
        }
        Err(())
    }

    unsafe fn sound(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let f = &*self.frame;
        let a = self.api;
        let old = a.av.version == 61;
        let rate = field::<i32>(self.frame.cast(), if old { 192 } else { 180 });
        let layout = self.frame.cast::<u8>().add(if old { 408 } else { 384 }).cast();
        let channels = field::<i32>(layout, 4);
        check((8000..=192000).contains(&rate) && (1..=8).contains(&channels) && (1..=16384).contains(&f.samples))?;
        let key = (rate, channels, f.format);
        if self.swr.is_null() || self.audio != key {
            (a.free_swr)(&mut self.swr);
            let mut stereo = [0u64; 3];
            let to = stereo.as_mut_ptr().cast();
            (a.stereo)(to, 2);
            check((a.setup)(&mut self.swr, to, 3, 48000, layout, f.format, rate, 0, nil()) >= 0)?;
            check((a.init)(self.swr) >= 0)?;
            self.audio = key;
        }
        let cap = f.samples * 48000 / rate + 512;
        out.resize(cap as usize * 2, 0.);
        let n = (a.convert)(self.swr, &mut out.as_mut_ptr().cast(), cap, f.extended, f.samples);
        check(n >= 0)?;
        out.truncate(n as usize * 2);
        Ok(())
    }

    unsafe fn picture(&self, p: &mut Picture) -> Result<f32> {
        let f = &*self.frame;
        check(size(f.w, f.h) && matches!(f.format, 0 | 12 | 62))?;
        let old = self.api.av.version == 61;
        let [num, den] = field::<[i32; 2]>(self.frame.cast(), if old { 128 } else { 124 });
        let sar = if num > 0 && den > 0 { num as f32 / den as f32 } else { 1. };
        let ratio = f.w as f32 * sar / f.h as f32;
        let (w, h) = (f.w as usize, f.h as usize);
        let swap = self.turn % 2 == 1;
        (p.w, p.h) = if swap { (h, w) } else { (w, h) };
        p.full = f.format == 12 || field::<i32>(self.frame.cast(), if old { 296 } else { 280 }) == 2;
        for (i, out) in p.planes.iter_mut().enumerate() {
            let (w, h) = if i == 0 { (w, h) } else { (w.div_ceil(2), h.div_ceil(2)) };
            let bytes = if f.format == 62 { 2 * w } else { w };
            check(!f.data[i].is_null() && f.line[i].unsigned_abs() as usize >= bytes)?;
            out.resize(w * h, 0);
            for y in 0..h {
                let row = std::slice::from_raw_parts(f.data[i].offset(y as isize * f.line[i] as isize), bytes);
                if self.turn == 0 && bytes == w {
                    out[y * w..][..w].copy_from_slice(row);
                    continue;
                }
                for x in 0..w {
                    let j = match self.turn {
                        1 => x * h + h - 1 - y,
                        2 => w * h - 1 - y * w - x,
                        3 => (w - 1 - x) * h + y,
                        _ => y * w + x,
                    };
                    out[j] =
                        if bytes == w { row[x] } else { (u16::from_le_bytes([row[2 * x], row[2 * x + 1]]) >> 2) as u8 };
                }
            }
        }
        Ok(if swap { ratio.recip() } else { ratio })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const CLIP: &[u8] = include_bytes!("../../tests/film.mp4");
    #[test]
    fn pictures_sound_seek_and_damage() {
        for v in [61, 62, 63] {
            let Ok(api) = (unsafe { Api::load(v) }) else { continue };
            let open = |bytes: &[u8]| Movie::start(api, Source::test(bytes));
            for bad in [&b"#EXTM3U"[..], &CLIP[..128], &CLIP[..8]] {
                assert!(open(bad).is_err());
            }
            let mut movie = open(CLIP).unwrap();
            assert_eq!(movie.duration, 3000);
            let (mut pic, mut sound) = (Picture::default(), vec![]);
            let (mut frames, mut samples) = (0, 0);
            loop {
                match movie.next(&mut pic, &mut sound).unwrap() {
                    Sample::Video(..) => {
                        frames += 1;
                        assert_eq!((pic.w, pic.h), (160, 90));
                    }
                    Sample::Sound(_) => {
                        samples += sound.len();
                        assert!(sound.iter().any(|x| x.abs() > 0.001));
                    }
                    Sample::End => break,
                }
            }
            assert_eq!(frames, 45);
            assert!((280000..295000).contains(&samples), "{samples}");
            movie.seek(2100).unwrap();
            // Sound may start before the keyframe to cover reordered pictures.
            loop {
                match movie.next(&mut pic, &mut sound).unwrap() {
                    Sample::Sound(_) => continue,
                    Sample::Video(ms, _) => {
                        assert_eq!(ms, 2000, "libavcodec {v}");
                        break;
                    }
                    Sample::End => panic!("no picture after seek"),
                }
            }
        }
    }
    // FFmpeg testsrc2, four frames. The MP4 has 10-bit samples, twice-wide
    // pixels and a 90 degree display matrix. The WebM has VP9 and Opus.
    #[test]
    fn phone_rotation_and_webm() {
        for v in [61, 62, 63] {
            let Ok(api) = (unsafe { Api::load(v) }) else { continue };
            for (file, turned) in [
                (include_bytes!("../../tests/turned.mp4").as_slice(), true),
                (include_bytes!("../../tests/film.webm").as_slice(), false),
            ] {
                let mut m = Movie::start(api, Source::test(file)).unwrap();
                let (mut p, mut a) = (Picture::default(), vec![]);
                let mut frames = 0;
                loop {
                    match m.next(&mut p, &mut a).unwrap() {
                        Sample::Video(_, aspect) => {
                            frames += 1;
                            assert_eq!((p.w, p.h), if turned { (64, 96) } else { (96, 64) });
                            assert!((aspect - if turned { 1. / 3. } else { 1.5 }).abs() < 0.001, "{aspect}");
                            assert!(p.planes[0].iter().any(|&v| v > 160));
                        }
                        Sample::Sound(_) => assert!(!turned),
                        Sample::End => break,
                    }
                }
                assert_eq!(frames, 4);
                assert_eq!(a.is_empty(), turned);
            }
        }
    }

    #[test]
    fn limits() {
        assert!(!size(0, 720));
        assert!(!size(3840, 2160));
        assert!(!size(i32::MAX, i32::MAX));
        assert!(size(1080, 1920));
    }
}
