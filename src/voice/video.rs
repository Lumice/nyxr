//! Pictures of a call. The system codecs and, on Windows, macOS and Android, built-in VP8.
//! Each job has a thread of its own while sharing or watching.

#[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
pub mod encode;
#[cfg(any(windows, target_os = "macos", target_os = "android", test))]
pub mod pack;
#[cfg(any(windows, target_os = "macos", target_os = "android"))]
pub use pack as encode;
mod meter;
mod pace;
#[cfg(any(windows, target_os = "macos", target_os = "android", test))]
mod unpack;
#[cfg(any(windows, target_os = "macos", target_os = "android"))]
use unpack::Decoder;

use super::crypto::Secret;
#[cfg(not(any(windows, target_os = "macos")))]
use crate::os::find;
use meter::Meter;
use pace::Pace;
use std::collections::VecDeque;
use std::ffi::c_int;
#[cfg(not(any(windows, target_os = "macos")))]
use std::ffi::{c_char, c_void};
#[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering::Relaxed};
#[cfg(not(any(target_os = "macos", target_os = "android")))]
use std::sync::OnceLock;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

type Res<T> = Result<T, String>;

/// The largest picture that is shown, in pixels.
const MOST: usize = 4096 * 2304;
/// A computer that is too slow for a stream still shows something this often.
const SOMETHING: Duration = Duration::from_millis(100);
/// How much earlier than it is due a picture may be unpacked.
const AHEAD: Duration = Duration::from_millis(20);
/// A stream that takes more than this part of the time to unpack soon falls behind.
const HARD: f32 = 0.8;
/// How often to note how a stream does, for reports about problems.
const NOTED: Duration = Duration::from_secs(5);
/// The window has not drawn for this long: nobody sees it.
const UNSEEN: Duration = Duration::from_secs(3);
/// More bytes than this waiting means that this computer is too slow. Each frame
/// counts as `LEAST` at least, so that this is also a limit of two seconds.
const BEHIND: usize = 60 * LEAST;
const LEAST: usize = 1 << 17;
/// Between two requests for a whole picture, at first. If those are of no use, longer:
/// they cost whoever shares the screen, and everyone who watches it.
const ASK: Duration = Duration::from_millis(500);
/// Nobody shares a screen as small as this, but the server ends one with such a picture.
const TINY: c_int = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Codec {
    H264,
    Vp8,
    Av1,
    H265,
    Vp9,
}

impl Codec {
    #[cfg(any(test, not(any(windows, target_os = "macos", target_os = "android"))))]
    pub const ALL: [Codec; 5] = [Codec::H264, Codec::Vp8, Codec::Av1, Codec::H265, Codec::Vp9];
    /// What Fluxer calls it.
    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::Vp8 => "vp8",
            Codec::Av1 => "av1",
            Codec::H265 => "h265",
            Codec::Vp9 => "vp9",
        }
    }
    /// What libavcodec calls what unpacks it, the best first. Its own "av1" needs a graphics card.
    #[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
    fn decoders(self) -> &'static [&'static std::ffi::CStr] {
        match self {
            Codec::H264 => &[c"h264"],
            Codec::Vp8 => &[c"vp8"],
            Codec::Av1 => &[c"libdav1d", c"libaom-av1"],
            Codec::H265 => &[c"hevc"],
            Codec::Vp9 => &[c"vp9"],
        }
    }
    /// Whether every client of Fluxer can show it, so that there is always something to go back to.
    pub fn common(self) -> bool {
        matches!(self, Codec::H264 | Codec::Vp8)
    }
    pub fn of_mime(s: &str) -> Option<Codec> {
        let s = s.to_ascii_lowercase();
        formats().iter().copied().find(|c| s.strip_prefix("video/") == Some(c.name()))
    }
}

#[cfg(windows)]
pub fn formats() -> &'static [Codec] {
    static H264: OnceLock<bool> = OnceLock::new();
    if *H264.get_or_init(crate::os::has_h264) {
        &[Codec::H264, Codec::Vp8]
    } else {
        &[Codec::Vp8]
    }
}

#[cfg(any(target_os = "macos", target_os = "android"))]
pub fn formats() -> &'static [Codec] {
    &[Codec::H264, Codec::Vp8]
}

#[cfg(any(windows, target_os = "macos", target_os = "android"))]
pub fn look() -> Vec<Codec> {
    formats().to_vec()
}

/// What this computer can unpack. Loading the library to find out would keep a few
/// megabytes for the rest of the time, so a short run of nyxr itself looks.
#[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
pub fn formats() -> &'static [Codec] {
    static FOUND: OnceLock<Vec<Codec>> = OnceLock::new();
    FOUND.get_or_init(|| {
        if cfg!(test) {
            return look();
        }
        // The file may have been replaced since this program started.
        let own = std::path::PathBuf::from("/proc/self/exe");
        let own = if own.exists() { Ok(own) } else { std::env::current_exe() };
        let out = own.and_then(|own| std::process::Command::new(own).arg("--formats").output());
        let out = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        Codec::ALL.into_iter().filter(|c| out.split_whitespace().any(|w| w == c.name())).collect()
    })
}

/// The same, by loading the library.
#[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
pub fn look() -> Vec<Codec> {
    let Ok(av) = Av::load() else { return vec![] };
    // The newer ones look better, but are more work. Whoever shares has the others too.
    let strong = std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4);
    let known = Codec::ALL.into_iter().filter(|c| strong || c.common());
    known.filter(|c| Decoder::new(av, *c).is_ok()).collect()
}

// ---- libavcodec ----

/// What the players of one call know about this computer. The next call tries everything anew.
#[derive(Default)]
pub struct Able {
    /// The formats that turned out to be of no use, a bit for each.
    refused: AtomicU8,
    /// How much of the time it takes to unpack all streams and cameras, in thousandths.
    load: AtomicU32,
}

impl Able {
    pub fn refused(&self) -> u8 {
        self.refused.load(Relaxed)
    }
}

/// What to tell others that we can show.
pub fn offered(refused: u8) -> Vec<Codec> {
    formats().iter().copied().filter(|c| refused >> *c as u8 & 1 == 0).collect()
}

#[cfg(not(any(windows, target_os = "macos")))]
type Free = unsafe extern "C" fn(*mut *mut c_void);

#[cfg(not(any(windows, target_os = "macos")))]
/// The first fields of the library's own, which are all that is used here.
#[repr(C)]
pub(crate) struct Packet {
    pub(crate) buf: *mut c_void,
    pub(crate) pts: i64,
    pub(crate) dts: i64,
    pub(crate) data: *mut u8,
    pub(crate) size: c_int,
    pub(crate) stream: c_int,
}

#[cfg(not(any(windows, target_os = "macos")))]
#[repr(C)]
pub(crate) struct Frame {
    pub(crate) data: [*mut u8; 8],
    pub(crate) line: [c_int; 8],
    pub(crate) extended: *mut c_void,
    pub(crate) w: c_int,
    pub(crate) h: c_int,
    pub(crate) samples: c_int,
    pub(crate) format: c_int,
}

#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Clone, Copy)]
pub(crate) struct Av {
    pub(crate) version: u32,
    pub(crate) find: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    pub(crate) new: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    pub(crate) open: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int,
    pub(crate) free: Free,
    pub(crate) set: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_int) -> c_int,
    pub(crate) get: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut i64) -> c_int,
    pub(crate) packet: unsafe extern "C" fn() -> *mut Packet,
    pub(crate) packet_room: unsafe extern "C" fn(*mut Packet, c_int) -> c_int,
    pub(crate) packet_empty: unsafe extern "C" fn(*mut Packet),
    pub(crate) packet_free: Free,
    pub(crate) frame: unsafe extern "C" fn() -> *mut Frame,
    pub(crate) frame_free: Free,
    pub(crate) send: unsafe extern "C" fn(*mut c_void, *const Packet) -> c_int,
    pub(crate) receive: unsafe extern "C" fn(*mut c_void, *mut Frame) -> c_int,
}

#[cfg(not(any(windows, target_os = "macos")))]
impl Av {
    pub(crate) fn load() -> Res<Av> {
        // The fields above are where these versions have them. A newer one has to be
        // looked at first.
        let mut why = String::new();
        for v in [63, 62, 61] {
            // SAFETY: the types are those in the headers of libavcodec and libavutil.
            match unsafe { Av::version(v) } {
                Ok(av) => return Ok(av),
                Err(e) if why.is_empty() => why = e,
                Err(_) => {}
            }
        }
        Err(why)
    }

    pub(crate) unsafe fn version(v: u32) -> Res<Av> {
        let what = "libavcodec";
        let l = crate::os::library(&[&format!("libavcodec.so.{v}")], what)?;
        let u = crate::os::library(&[&format!("libavutil.so.{}", v - 2)], what)?;
        let version: unsafe extern "C" fn() -> u32 = find(l, "avcodec_version")?;
        if version() >> 16 != v {
            return Err("libavcodec is of another version than it says".into());
        }
        let quiet: unsafe extern "C" fn(c_int) = find(u, "av_log_set_level")?;
        quiet(-8);
        Ok(Av {
            version: v,
            find: find(l, "avcodec_find_decoder_by_name")?,
            new: find(l, "avcodec_alloc_context3")?,
            open: find(l, "avcodec_open2")?,
            free: find(l, "avcodec_free_context")?,
            set: find(u, "av_opt_set")?,
            get: find(u, "av_opt_get_int")?,
            packet: find(l, "av_packet_alloc")?,
            packet_room: find(l, "av_new_packet")?,
            packet_empty: find(l, "av_packet_unref")?,
            packet_free: find(l, "av_packet_free")?,
            frame: find(u, "av_frame_alloc")?,
            frame_free: find(u, "av_frame_free")?,
            send: find(l, "avcodec_send_packet")?,
            receive: find(l, "avcodec_receive_frame")?,
        })
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
struct Decoder {
    av: Av,
    codec: Option<Codec>,
    ctx: *mut c_void,
    packet: *mut Packet,
    /// The latest picture, and room for the next: asking for one clears what was there.
    frame: *mut Frame,
    next: *mut Frame,
}

#[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
impl Decoder {
    fn new(av: Av, codec: Codec) -> Res<Decoder> {
        Self::named(av, Some(codec))
    }

    fn named(av: Av, codec: Option<Codec>) -> Res<Decoder> {
        let names = codec.map_or(&[c"mjpeg"][..], Codec::decoders);
        // SAFETY: each pointer comes from the library and is checked before it is used.
        // What was made is freed by Drop, which takes null.
        unsafe {
            let mut found = names.iter().map(|name| (av.find)(name.as_ptr()));
            let Some(c) = found.find(|c| !c.is_null()) else {
                return Err(format!("libavcodec has no {}", codec.map_or("mjpeg", Codec::name)));
            };
            let (frame, next) = ((av.frame)(), (av.frame)());
            let d = Decoder { av, codec, ctx: (av.new)(c), packet: (av.packet)(), frame, next };
            if d.ctx.is_null() || d.packet.is_null() || frame.is_null() || next.is_null() {
                return Err("no memory".into());
            }
            // Threads that share one picture give each at once. Those that take one each would hold some back.
            let most = std::ffi::CString::new(MOST.to_string()).map_err(|e| e.to_string())?;
            let hands = std::ffi::CString::new(crate::os::hands().to_string()).map_err(|e| e.to_string())?;
            let hands = if codec.is_some() { &*hands } else { c"1" };
            for (k, v) in
                [(c"threads", hands), (c"thread_type", c"slice"), (c"flags", c"+low_delay"), (c"max_pixels", &*most)]
            {
                (av.set)(d.ctx, k.as_ptr(), v.as_ptr(), 0);
            }
            match (av.open)(d.ctx, c, null_mut()) {
                0 => Ok(d),
                e => Err(format!("libavcodec refused to start ({e})")),
            }
        }
    }

    /// Takes a frame in. Says whether there is a new picture.
    fn decode(&mut self, data: &[u8]) -> Res<bool> {
        let n = c_int::try_from(data.len()).map_err(|e| e.to_string())?;
        // SAFETY: av_new_packet makes room for n bytes and the padding that decoders want.
        unsafe {
            if (self.av.packet_room)(self.packet, n) != 0 {
                return Err("no memory".into());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), (*self.packet).data, data.len());
            let sent = (self.av.send)(self.ctx, self.packet);
            (self.av.packet_empty)(self.packet);
            if sent != 0 {
                return Err(format!("this is no {} ({sent})", self.codec.map_or("mjpeg", Codec::name)));
            }
            let mut any = false;
            // The latest is all that counts.
            while (self.av.receive)(self.ctx, self.next) == 0 {
                if (*self.next).w > TINY && (*self.next).h > TINY {
                    std::mem::swap(&mut self.frame, &mut self.next);
                    any = true;
                }
            }
            Ok(any)
        }
    }

    /// Copies the picture out.
    fn give(&self, p: &mut Picture) -> Res<()> {
        // SAFETY: a frame that `receive` filled holds three planes of these sizes for
        // the two formats accepted, and nothing else touches it until the next one.
        unsafe {
            let f = &*self.frame;
            let (w, h) = (f.w.max(0) as usize, f.h.max(0) as usize);
            // YUV with half the colour each way, in the narrow and in the full range.
            if !matches!(f.format, 0 | 12) || w == 0 || h == 0 || w * h > MOST {
                return Err(format!("pictures of kind {} can't be shown", f.format));
            }
            // The window keeps the previous picture until a whole new one is ready.
            for (i, width) in [w, w.div_ceil(2), w.div_ceil(2)].into_iter().enumerate() {
                if f.data[i].is_null() || (f.line[i].unsigned_abs() as usize) < width {
                    return Err("a broken picture".into());
                }
            }
            // Some decoders say these only here. 1 is BT.709 and 2 the full range.
            let says = |what: &std::ffi::CStr| {
                let mut v = 0;
                (self.av.get)(self.ctx, what.as_ptr(), 0, &mut v);
                v
            };
            let full = f.format == 12 || says(c"color_range") == 2;
            (p.w, p.h, p.full, p.hd) = (w, h, full, says(c"colorspace") == 1);
            for (i, to) in p.planes.iter_mut().enumerate() {
                let (w, h) = if i == 0 { (w, h) } else { (w.div_ceil(2), h.div_ceil(2)) };
                let line = f.line[i] as isize;
                to.clear();
                to.reserve_exact(w * h);
                for y in 0..h as isize {
                    to.extend_from_slice(std::slice::from_raw_parts(f.data[i].offset(y * line), w));
                }
            }
        }
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: each was made by the library, is freed once, and may be null.
        unsafe {
            (self.av.frame_free)((&raw mut self.frame).cast());
            (self.av.frame_free)((&raw mut self.next).cast());
            (self.av.packet_free)((&raw mut self.packet).cast());
            (self.av.free)(&mut self.ctx);
        }
    }
}

// ---- watching ----

/// A picture: brightness, and two of colour with half the width and height.
#[derive(Default, Clone)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub planes: [Vec<u8>; 3],
    /// Whether black is 0 and white 255, instead of 16 and 235.
    pub full: bool,
    /// Whether its colours are those of BT.709, instead of BT.601.
    pub hd: bool,
}

impl Picture {
    /// Becomes a small copy of planes `w` and `h` large, each with the length of its
    /// rows. Every pixel is the average of a square, so that text doesn't flicker.
    fn shrink(&mut self, (w, h): (usize, usize), from: [(&[u8], usize); 3]) {
        let k = w.div_ceil(480).max(h.div_ceil(270)).min(w / 2).min(h / 2).max(1);
        (self.w, self.h, self.full, self.hd) = ((w / k) & !1, (h / k) & !1, false, false);
        let (w, h) = (self.w, self.h);
        for (i, (to, (data, stride))) in self.planes.iter_mut().zip(from).enumerate() {
            let (w, h) = if i == 0 { (w, h) } else { (w / 2, h / 2) };
            to.clear();
            for y in 0..h {
                let rows = &data[y * k * stride..];
                to.extend((0..w).map(|x| {
                    let row = |j| rows[j * stride + x * k..][..k].iter().map(|&v| v as usize).sum::<usize>();
                    ((0..k).map(row).sum::<usize>() / (k * k)) as u8
                }));
            }
        }
    }
}

/// What we share ourselves, small, for the window.
pub struct Own {
    to: Arc<Screen>,
    next: Arc<Picture>,
    /// There is something that it doesn't show yet.
    pub stale: bool,
    last: Option<Instant>,
}

impl Own {
    pub fn new(to: Arc<Screen>) -> Own {
        Own { to, next: Arc::default(), stale: false, last: None }
    }

    /// Ten times a second is enough to see what is shared. Says whether there is news.
    pub fn show(&mut self, copy: impl FnOnce(&mut Picture)) -> bool {
        let early = self.last.is_some_and(|t| t.elapsed() < Duration::from_millis(100));
        if !self.stale || early || self.to.asleep.load(Relaxed) || self.to.fresh() {
            return false;
        }
        (self.stale, self.last) = (false, Some(Instant::now()));
        copy(Arc::make_mut(&mut self.next));
        let mut pic = self.to.pic.lock().unwrap();
        // On a screen that shows this window, each preview would lead to another.
        if (pic.w, pic.h) == (self.next.w, self.next.h) && pic.planes == self.next.planes {
            return false;
        }
        std::mem::swap(&mut *pic, &mut self.next);
        drop(pic);
        self.to.set(State::Playing);
        !self.to.fresh.swap(true, Relaxed)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Nothing has come yet.
    Waiting,
    Playing,
    /// It comes in a format that can't be shown here. Fluxer may change that.
    Foreign,
    /// It can't be unlocked or unpacked.
    Broken,
}

/// Someone's screen, as far as it has come. The window and the call share it.
pub struct Screen {
    /// Fluxer's name for the connection that shares it, and whose that is.
    pub conn: String,
    pub camera: bool,
    pub portrait: bool,
    /// Stands for a stream that nobody asked to see yet, or for our own.
    pub offer: bool,
    pub local: bool,
    pub user: u64,
    pub pic: Mutex<Arc<Picture>>,
    #[cfg(windows)]
    pub problem: Mutex<String>,
    state: AtomicU8,
    /// There is a picture that the window has not drawn yet.
    fresh: AtomicBool,
    /// The window doesn't draw, so nothing needs to be sent.
    pub asleep: AtomicBool,
    /// A whole picture is needed to go on.
    pub lost: AtomicBool,
    /// How many pictures a second are shown, or 0 while that isn't known.
    rate: AtomicU32,
    /// The window hasn't drawn that number yet.
    rated: AtomicBool,
}

impl Screen {
    pub fn new(conn: &str, user: u64) -> Screen {
        Screen {
            conn: conn.into(),
            camera: false,
            portrait: false,
            offer: false,
            local: false,
            user,
            pic: Mutex::default(),
            #[cfg(windows)]
            problem: Mutex::default(),
            state: AtomicU8::new(0),
            fresh: AtomicBool::new(false),
            asleep: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            rate: AtomicU32::new(0),
            rated: AtomicBool::new(false),
        }
    }
    pub fn local(user: u64) -> Arc<Self> {
        Arc::new(Self { camera: true, local: true, ..Self::new("", user) })
    }
    pub fn portrait(conn: &str, user: u64) -> Arc<Self> {
        Arc::new(Self { camera: true, portrait: true, ..Self::new(conn, user) })
    }
    /// Like a portrait it needs no decoder.
    pub fn offer(conn: &str, user: u64) -> Arc<Self> {
        Arc::new(Self { camera: true, portrait: true, offer: true, ..Self::new(conn, user) })
    }
    pub fn camera(conn: &str, user: u64) -> Arc<Self> {
        Arc::new(Self { camera: true, ..Self::new(conn, user) })
    }
    pub fn state(&self) -> State {
        [State::Waiting, State::Playing, State::Foreign, State::Broken][self.state.load(Relaxed) as usize]
    }
    /// Says whether that is new.
    pub fn set(&self, s: State) -> bool {
        self.state.swap(s as u8, Relaxed) != s as u8
    }
    /// The window draws it. Says whether it had been given up as unseen.
    pub fn drawn(&self) -> bool {
        self.fresh.store(false, Relaxed);
        self.asleep.swap(false, Relaxed)
    }
    /// Keeps the picture, but wants no other until it is drawn again.
    pub fn pause(&self) {
        self.asleep.store(true, Relaxed);
    }
    pub fn hide(&self) {
        self.asleep.store(true, Relaxed);
        self.clear(State::Waiting);
    }
    pub fn frame(&self) -> Arc<Picture> {
        self.pic.lock().unwrap().clone()
    }
    pub(super) fn clear(&self, state: State) -> bool {
        let mut pic = self.pic.lock().unwrap();
        *pic = Arc::default();
        self.fresh.store(false, Relaxed);
        self.rate.store(0, Relaxed);
        self.set(state)
    }
    /// Says whether that is new.
    pub fn set_rate(&self, rate: u32) -> bool {
        let new = self.rate.swap(rate, Relaxed) != rate;
        if new {
            self.rated.store(true, Relaxed);
        }
        new
    }
    /// Whether the size or the rate has to be drawn again. Says so once.
    pub fn rated(&self) -> bool {
        self.rated.swap(false, Relaxed)
    }
    /// How large the pictures of a stream are and how many a second are shown, both as they
    /// are now: "1080p 60 FPS". A screen on which nothing moves has only a size.
    pub fn quality(&self) -> Option<String> {
        if self.camera || self.state() != State::Playing {
            return None;
        }
        let size = match self.pic.lock().unwrap().h {
            0 => return None,
            2160 => "4K".to_string(),
            h => format!("{h}p"),
        };
        Some(match self.rate.load(Relaxed) {
            0 => size,
            n => format!("{size} {n} FPS"),
        })
    }
    pub fn fresh(&self) -> bool {
        self.fresh.load(Relaxed)
    }
    #[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "android"))]
    pub fn preview(&self) -> bool {
        self.set(State::Playing);
        !self.fresh.swap(true, Relaxed)
    }
    /// For tests: a picture without a call.
    pub fn show(&self, p: Picture) {
        *self.pic.lock().unwrap() = Arc::new(p);
        self.set(State::Playing);
    }
}

/// One frame as it came.
pub struct Piece {
    pub codec: Codec,
    pub data: Arc<[u8]>,
    /// When it came, and when it was made by the clock of whoever sends it, in microseconds.
    pub at: Instant,
    pub time: i64,
    pub key: bool,
    /// Something before it is missing.
    pub gap: bool,
}

impl Piece {
    fn cost(&self) -> usize {
        self.data.len().max(LEAST)
    }
}

/// The thread that unpacks what is watched. It ends when this is dropped.
pub struct Reel {
    tx: mpsc::Sender<Piece>,
    waiting: Arc<AtomicUsize>,
    skipped: bool,
    stop: Arc<AtomicBool>,
}

impl Reel {
    pub fn start(
        screen: Arc<Screen>,
        secret: Option<Arc<Secret>>,
        able: Arc<Able>,
        tell: impl Fn() + Send + 'static,
        nudge: impl Fn() + Send + 'static,
    ) -> Reel {
        let (tx, rx) = mpsc::channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = waiting.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        crate::net::spawn("screen", move || {
            let mut p = Player {
                screen,
                secret,
                able,
                tell,
                nudge,
                dec: None,
                queue: VecDeque::new(),
                pace: Pace::default(),
                need: true,
                asked: None,
                bad: 0,
                unfit: 0,
                last: None,
                load: 0,
                told: None,
                meter: Meter::default(),
                next: Arc::default(),
                hard: 0,
                work: Duration::ZERO,
                tally: Tally::default(),
            };
            p.run(&rx, &left, &done);
            p.able.load.fetch_sub(p.load, Relaxed);
            if p.screen.set_rate(0) {
                (p.tell)();
            }
            // What it took goes back to the system.
            drop(p);
            crate::give_back_memory();
        });
        Reel { tx, waiting, skipped: false, stop }
    }

    /// What comes next doesn't follow what came last.
    pub fn cut(&mut self) {
        self.skipped = true;
    }
    pub fn push(&mut self, mut p: Piece) {
        if self.waiting.load(Relaxed) > BEHIND {
            return self.cut();
        }
        p.gap |= std::mem::take(&mut self.skipped);
        self.waiting.fetch_add(p.cost(), Relaxed);
        let _ = self.tx.send(p);
    }
}

impl Drop for Reel {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// How a stream did since the last note.
#[derive(Default)]
struct Tally {
    since: Option<Instant>,
    came: u32,
    bytes: usize,
    shown: u32,
    holes: u32,
    asked: u32,
    work: Duration,
}

/// Whether the format is to blame for how long it takes, in thousandths of the time. Beside
/// others that take long too, it is slow because there are so many, and another wouldn't help.
fn too_hard(own: u32, others: u32) -> bool {
    own as f32 > HARD * 1000. && others < own / 4
}

struct Player<T, N> {
    screen: Arc<Screen>,
    secret: Option<Arc<Secret>>,
    able: Arc<Able>,
    tell: T,
    nudge: N,
    dec: Option<Decoder>,
    /// What came, and when to show it.
    queue: VecDeque<(Piece, Instant)>,
    pace: Pace,
    /// What comes is of no use before the next whole picture.
    need: bool,
    asked: Option<Instant>,
    /// Whole pictures in a row that were of no use.
    bad: u32,
    /// The same, of those that were unlocked: the format is to blame.
    unfit: u32,
    /// The format of what came last.
    last: Option<Codec>,
    /// Its part of `Able::load`.
    load: u32,
    /// When the window was told of a picture that it hasn't drawn.
    told: Option<Instant>,
    meter: Meter,
    /// Room for the next one, so that the window never waits while it is copied.
    next: Arc<Picture>,
    /// How often in a row this computer was almost too slow.
    hard: u32,
    /// How long it takes to unpack one.
    work: Duration,
    tally: Tally,
}

impl<T: Fn(), N: Fn()> Player<T, N> {
    fn run(&mut self, rx: &mpsc::Receiver<Piece>, waiting: &AtomicUsize, stop: &AtomicBool) {
        let mut held = false;
        let mut last = Instant::now();
        loop {
            if stop.load(Relaxed) {
                return;
            }
            let still = self.meter.left(Instant::now());
            let wait = match self.queue.front() {
                Some((_, due)) => (*due - self.work.min(AHEAD)).saturating_duration_since(Instant::now()),
                // A screen on which nothing moves sends nothing, and requests get lost.
                None if self.need => self.patience().min(still),
                None => still,
            };
            match rx.recv_timeout(wait) {
                Ok(p) => {
                    let cost = p.cost();
                    if !self.admit(p) {
                        waiting.fetch_sub(cost, Relaxed);
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            let Some((p, due)) = self.queue.pop_front() else {
                if self.meter.stops(Instant::now()) && self.screen.set_rate(0) {
                    (self.tell)();
                }
                if self.need {
                    self.ask();
                }
                continue;
            };
            waiting.fetch_sub(p.cost(), Relaxed);
            let began = Instant::now();
            let (new, cost) = self.unpack(&p);
            held |= new;
            waiting.fetch_sub(cost, Relaxed);
            let now = Instant::now();
            // Longer at once, shorter bit by bit, so that few are late.
            self.work = (now - began).max(self.work.mul_f32(0.98));
            self.tally.work += now - began;
            // Of several that are due, only the last is worth showing.
            let behind = self.queue.front().is_some_and(|(_, due)| *due <= now) && now < last + SOMETHING;
            if held && !behind {
                held = false;
                if self.ready(p.codec) {
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    last = Instant::now();
                    self.publish(stop);
                }
            }
            self.note(p.codec);
        }
    }

    /// Says whether there is a new picture, and how much left the line because it is of no use.
    fn unpack(&mut self, p: &Piece) -> (bool, usize) {
        let open = match &self.secret {
            Some(s) => s.open_picture(p.codec, &p.data),
            None => Some(p.data.to_vec()),
        };
        let Some(open) = open else { return (false, self.failed("it is locked with another key", p.key)) };
        if self.last.replace(p.codec) != Some(p.codec) {
            // What was wrong with another format says nothing about this one.
            (self.unfit, self.hard) = (0, 0);
        }
        match self.decode(p.codec, &open) {
            Ok(new) => (new, 0),
            Err(e) => {
                if p.key {
                    self.unfit += 1;
                    self.refuse_unfit(p.codec);
                }
                (false, self.failed(&e, p.key))
            }
        }
    }

    /// Drops what builds on a frame that was of no use, up to the next whole picture.
    fn failed(&mut self, why: &str, key: bool) -> usize {
        // Something later is missing as well, and what comes now builds on that.
        let need = self.need;
        self.stuck(why, key);
        let useless = self.queue.iter().position(|(p, _)| p.key).unwrap_or(self.queue.len());
        let cost = self.queue.drain(..useless).map(|(p, _)| p.cost()).sum();
        self.need = need || self.queue.is_empty();
        cost
    }

    /// Puts a piece in line. Says whether it is of any use.
    fn admit(&mut self, p: Piece) -> bool {
        self.tally.came += 1;
        self.tally.bytes += p.data.len();
        self.tally.holes += p.gap as u32;
        let due = self.pace.due(p.at, p.time);
        // Known here already, so that a whole picture is asked for without delay.
        self.need |= p.gap;
        if self.need && !p.key {
            self.ask();
            return false;
        }
        self.need = false;
        self.queue.push_back((p, due));
        true
    }

    /// For reports about problems: how well the stream comes and is shown.
    fn note(&mut self, codec: Codec) {
        let since = *self.tally.since.get_or_insert_with(Instant::now);
        let secs = since.elapsed().as_secs_f32();
        if secs < NOTED.as_secs_f32() {
            return;
        }
        let t = std::mem::replace(&mut self.tally, Tally { since: Some(Instant::now()), ..Tally::default() });
        let wait = self.pace.wait().as_millis();
        let load = (t.work.as_secs_f32() / secs * 1000.) as u32;
        self.able.load.fetch_add(load, Relaxed);
        let all = self.able.load.fetch_sub(self.load, Relaxed) - self.load;
        self.load = load;
        self.hard = if too_hard(load, all - load) { self.hard + 1 } else { 0 };
        if self.hard > 1 {
            self.refuse(codec);
        }
        let text = || {
            let (w, h) = self.screen.pic.lock().map_or((0, 0), |p| (p.w, p.h));
            format!(
                "stream: {} {w}x{h}, {:.1} Mbit/s, {:.0} pictures a second, {:.0} shown, {} holes, asked {} times for a whole one, {:.1} ms to unpack each, {wait} ms of waiting",
                codec.name(),
                t.bytes as f32 * 8e-6 / secs,
                t.came as f32 / secs,
                t.shown as f32 / secs,
                t.holes,
                t.asked,
                t.work.as_secs_f32() * 1000. / t.came.max(1) as f32,
            )
        };
        if cfg!(test) {
            println!("{}", text());
        }
        crate::trace::note(text);
    }

    fn decode(&mut self, codec: Codec, data: &[u8]) -> Res<bool> {
        #[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
        let same = self.dec.as_ref().is_some_and(|d| d.codec == Some(codec));
        #[cfg(any(windows, target_os = "macos", target_os = "android"))]
        let same = self.dec.as_ref().is_some_and(|d| d.codec == codec);
        if !same {
            self.dec = None;
            #[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
            let d = Decoder::new(Av::load()?, codec)?;
            #[cfg(any(windows, target_os = "macos", target_os = "android"))]
            let d = Decoder::new(codec)?;
            self.dec = Some(d);
        }
        let result = self.dec.as_mut().map_or(Ok(false), |d| d.decode(data));
        // A failed MediaCodec can still own the input slot. Start over at the next keyframe.
        #[cfg(target_os = "android")]
        if result.is_err() && codec == Codec::H264 {
            self.dec = None;
        }
        result
    }

    fn refuse_unfit(&self, codec: Codec) {
        if self.unfit > 2 {
            self.refuse(codec);
        }
    }

    /// Asks for something else than this, if every client has something else.
    fn refuse(&self, codec: Codec) {
        let bit = 1 << codec as u8;
        if !codec.common() && self.able.refused.fetch_or(bit, Relaxed) & bit == 0 {
            crate::trace::note(|| format!("stream: no more {} on this computer", codec.name()));
            (self.nudge)();
        }
    }

    /// Copies the picture out of the decoder.
    fn ready(&mut self, codec: Codec) -> bool {
        let Some(d) = &mut self.dec else { return false };
        let given = d.give(Arc::make_mut(&mut self.next));
        if let Err(e) = &given {
            // More colour or finer steps than can be shown here. That is up to whoever shares it.
            self.unfit += 1;
            self.refuse_unfit(codec);
            self.stuck(e, true);
        }
        given.is_ok()
    }

    fn publish(&mut self, stop: &AtomicBool) {
        let given = {
            let mut p = self.screen.pic.lock().unwrap();
            if stop.load(Relaxed) || self.screen.asleep.load(Relaxed) {
                drop(p);
                self.next = Arc::default();
                return;
            }
            std::mem::swap(&mut *p, &mut self.next);
            self.screen.set(State::Playing);
            !self.screen.fresh.swap(true, Relaxed)
        };
        (self.bad, self.unfit) = (0, 0);
        self.tally.shown += 1;
        let new = self.meter.seen(Instant::now()).is_some_and(|n| self.screen.set_rate(n));
        // One word about it is enough until it has been drawn.
        if given {
            self.told = Some(Instant::now());
        }
        if given || new {
            (self.tell)();
        } else if self.told.is_some_and(|t| t.elapsed() > UNSEEN) && !self.screen.asleep.swap(true, Relaxed) {
            self.next = Arc::default();
            (self.nudge)();
        }
    }

    fn patience(&self) -> Duration {
        ASK * (1 << self.bad.min(4))
    }

    /// Asks for a whole picture, but not all the time.
    fn ask(&mut self) {
        if self.asked.is_none_or(|t| t.elapsed() >= self.patience()) {
            self.asked = Some(Instant::now());
            self.tally.asked += 1;
            self.screen.lost.store(true, Relaxed);
            (self.nudge)();
        }
    }

    fn stuck(&mut self, why: &str, key: bool) {
        if cfg!(test) {
            println!("a frame of no use: {why}");
        }
        self.need = true;
        self.bad += key as u32;
        #[cfg(windows)]
        if self.bad > 2 {
            *self.screen.problem.lock().unwrap() = why.to_owned();
        }
        if self.bad > 2 && self.screen.set(State::Broken) {
            (self.tell)();
        }
        self.ask();
    }
}

#[cfg(all(test, not(any(windows, target_os = "macos", target_os = "android"))))]
mod tests {
    use super::super::crypto::tests::{frames, noise};
    use super::*;

    /// The library, or nothing where it is missing.
    fn av() -> Option<Av> {
        Av::load().map_err(|e| eprintln!("skipped: {e}")).ok()
    }

    /// Every picture that comes of these frames.
    fn unpack<'a>(d: &mut Decoder, frames: impl IntoIterator<Item = &'a [u8]>) -> Vec<Picture> {
        let mut out = vec![];
        for f in frames {
            if let Ok(true) = d.decode(f) {
                let mut p = Picture::default();
                d.give(&mut p).unwrap();
                out.push(p);
            }
        }
        out
    }

    fn sound(p: &Picture) {
        assert!(p.w * p.h <= MOST);
        let half = p.w.div_ceil(2) * p.h.div_ceil(2);
        assert_eq!(p.planes.each_ref().map(Vec::len), [p.w * p.h, half, half]);
    }

    #[test]
    fn a_small_copy_keeps_the_shape_and_the_average() {
        for ((w, h), small) in [
            ((1920, 1080), (480, 270)),
            ((606, 1080), (150, 270)),
            ((300, 200), (300, 200)),
            ((2, 1080), (2, 1080)),
            ((1920, 2), (1920, 2)),
        ] {
            // Stripes of 60 and 100, and rows that are longer than what is seen of them.
            let line = w + 32;
            let y: Vec<u8> =
                (0..line * h).map(|i| if i % line >= w { 0 } else { 60 + (i % line % 2 * 40) as u8 }).collect();
            let c: Vec<u8> = (0..line * h / 2).map(|i| if i % line >= w / 2 { 0 } else { 90 }).collect();
            let mut p = Picture::default();
            p.shrink((w, h), [(&y, line), (&c, line), (&c, line)]);
            assert_eq!((p.w, p.h), small);
            assert_eq!(p.planes.each_ref().map(Vec::len), [p.w * p.h, p.w * p.h / 4, p.w * p.h / 4]);
            assert!(p.planes[1..].iter().flatten().all(|v| *v == 90));
            if w > small.0 {
                assert!(p.planes[0].iter().all(|v| *v == 80), "{w}x{h}");
            }
        }
    }

    #[test]
    fn our_own_screen_is_copied_only_when_it_is_seen_and_new() {
        let to = Arc::new(Screen::new("", 1));
        let mut own = Own::new(to.clone());
        let mut copies = 0;
        let mut show = |own: &mut Own, light: u8| {
            // Not too early.
            own.last = None;
            own.show(|p| {
                copies += 1;
                *p = Picture { w: 2, h: 2, planes: [vec![light; 4], vec![128], vec![128]], ..Picture::default() };
            })
        };
        assert!(!show(&mut own, 10), "nothing has come");
        own.stale = true;
        assert!(show(&mut own, 10));
        own.stale = true;
        assert!(!show(&mut own, 20), "the last one wasn't drawn");
        to.drawn();
        assert!(show(&mut own, 20));
        to.drawn();
        own.stale = true;
        assert!(!show(&mut own, 20), "the same again would never end");
        to.pause();
        own.stale = true;
        assert!(!show(&mut own, 30));
        to.drawn();
        assert!(show(&mut own, 30), "it goes on where it was");
        assert_eq!((copies, to.pic.lock().unwrap().planes[0][0]), (4, 30));
        to.drawn();
        own.stale = true;
        assert!(!own.show(|_| panic!("too early")));
    }

    #[test]
    fn pictures_come_out_at_any_size_and_may_change_it() {
        let Some(av) = av() else { return };
        for codec in Codec::ALL {
            let Ok(mut d) = Decoder::new(av, codec) else { continue };
            let all: Vec<_> = frames().into_iter().filter(|f| f.0 == codec).collect();
            // Both H.264 ones in turn: the size changes in the middle, and back.
            let twice = all.iter().chain(&all).map(|f| &f.2[..]);
            let got = unpack(&mut d, twice);
            assert_eq!(got.len(), 2 * all.len(), "one picture for each frame, at once");
            let sizes: Vec<_> = got.iter().map(|p| (p.w, p.h)).collect();
            let of = |i: usize| match codec {
                Codec::Vp8 => (67, 51),
                Codec::H264 => [(66, 50), (98, 34)][i / 5 % 2],
                _ => (66, 50),
            };
            for (i, p) in got.iter().enumerate() {
                sound(p);
                assert_eq!(sizes[i], of(i));
                // A flat colour with something white near the top. This is the colour.
                let low = [(p.h - 3) * p.w + 5, (p.h / 2 - 2) * p.w.div_ceil(2) + 3];
                let got = [p.planes[0][low[0]], p.planes[1][low[1]], p.planes[2][low[1]]];
                let want = match codec {
                    Codec::Vp8 => [123, 96, 75],
                    Codec::H264 => [[76, 192, 109], [92, 104, 198]][i / 5 % 2],
                    _ => [120, 100, 140],
                };
                assert!(
                    got.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 12),
                    "{codec:?} {i}: {got:?} is not {want:?}"
                );
            }
        }
    }

    /// Pictures of one colour that are said to be BT.709 in the full range.
    #[test]
    fn a_stream_says_how_its_colours_are_meant() {
        let Some(av) = av() else { return };
        for (codec, data) in [
            (Codec::H264, "AAAAAWdkAAqssgpPERGAtwEBAUAAAAMAQAAADyPEiZIAAAABaOvDyyLAAAABZYiEBL/+6Mn8yxAp9QgOhTPOaccwj0dMOngKTrM2yJk2NV+65IoMwQ=="),
            (Codec::Av1, "EgAKDQAAAAMsHEavkQEBAYQyFhAAi8AIIEEAAAgAKNW/eAnykAEmc0A="),
            (Codec::H265, "AAAAAUABDAH//wFgAAADAJAAAAMAAAMAHpKAkAAAAAFCAQEBYAAAAwCQAAADAAADAB6gJIOckmWSrkyvAW4CAgIIAAADAAgAAAMA8EAAAAABRAHBc9GJAAABKAGvdFhA9wQD/xj//ohFKUpIShnckoCouW2x7SqTjA7C0g=="),
            (Codec::Vp9, "gkmDQlAEEAMWADgkHBhKAAAwYAAAeTv/QE////pwP//88HP0uiSA"),
        ] {
            let Ok(mut d) = Decoder::new(av, codec) else { continue };
            let data = crate::prefs::unbase64(data).unwrap();
            let got = unpack(&mut d, [&data[..]]);
            assert_eq!(got.iter().map(|p| (p.full, p.hd)).collect::<Vec<_>>(), [(true, true)], "{codec:?}");
            let plain = frames().into_iter().find(|f| f.0 == codec).unwrap().2;
            let got = unpack(&mut Decoder::new(av, codec).unwrap(), [&plain[..]]);
            assert_eq!(got.iter().map(|p| (p.full, p.hd)).collect::<Vec<_>>(), [(false, false)], "{codec:?}");
        }
    }

    fn piece(codec: Codec, data: &[u8], key: bool, gap: bool) -> Piece {
        Piece { codec, data: data.into(), at: Instant::now(), time: 0, key, gap }
    }

    /// What is refused after four times this, as a whole picture each.
    fn refused_after(codec: Codec, data: &[u8], key: Option<&str>) -> Vec<Codec> {
        let able = Arc::default();
        // Far enough apart that each is shown.
        let nth = |i: u64| {
            let p = piece(codec, data, true, false);
            Piece { at: p.at + Duration::from_millis(i * 40), time: i as i64 * 40_000, ..p }
        };
        play_with(&able, (0..4).map(nth).collect(), key);
        let left = offered(able.refused());
        formats().iter().copied().filter(|c| !left.contains(c)).collect()
    }

    #[test]
    fn only_a_format_that_is_of_no_use_is_refused() {
        if av().is_none() || !formats().contains(&Codec::Vp9) {
            return;
        }
        assert_eq!(refused_after(Codec::H264, &[0; 99], None), [], "there is always something that everyone can show");
        assert_eq!(refused_after(Codec::Vp9, &[0; 99], None), [Codec::Vp9]);
        // It has as much colour as brightness, which is unpacked but can't be shown.
        let rich = crate::prefs::unbase64("okmDQgAAggBiwAcEg4MJQAAGYAAAZz//HS/////kmF////85MOomoAA=").unwrap();
        assert_eq!(refused_after(Codec::Vp9, &rich, None), [Codec::Vp9]);
        // Another key says nothing about the format.
        let sealed = frames().into_iter().find(|f| f.0 == Codec::Vp9).unwrap().3;
        assert_eq!(refused_after(Codec::Vp9, &sealed, Some("another")), []);
        assert_eq!(refused_after(Codec::Vp9, &sealed, Some("the key")), []);
    }

    #[test]
    fn only_a_stream_that_is_slow_by_itself_is_too_hard() {
        assert!(too_hard(950, 0) && !too_hard(700, 0));
        assert!(too_hard(950, 60), "a small camera beside it changes nothing");
        assert!(!too_hard(950, 900) && !too_hard(850, 9 * 850));
    }

    #[test]
    fn a_format_is_not_blamed_for_the_one_before_it() {
        if av().is_none() || !formats().contains(&Codec::Vp9) || !formats().contains(&Codec::Av1) {
            return;
        }
        let able = Arc::default();
        let bad = |codec| piece(codec, &[0; 99], true, false);
        let mut all: Vec<_> = (0..3).map(|_| bad(Codec::Vp9)).collect();
        all.push(bad(Codec::Av1));
        play_with(&able, all, None);
        let left = offered(able.refused());
        assert!(!left.contains(&Codec::Vp9) && left.contains(&Codec::Av1));
    }

    #[test]
    fn the_rate_is_known_while_pictures_come_and_gone_when_they_stop() {
        if av().is_none() {
            return;
        }
        let vp8 = frames().into_iter().find(|f| f.0 == Codec::Vp8).unwrap().2;
        let screen = Arc::new(Screen::new("a", 77));
        let mut reel = Reel::start(screen.clone(), None, Arc::default(), || {}, || {});
        let began = Instant::now();
        while screen.rate.load(Relaxed) == 0 {
            assert!(began.elapsed() < Duration::from_secs(5));
            reel.push(Piece { time: began.elapsed().as_micros() as i64, ..piece(Codec::Vp8, &vp8, true, false) });
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(screen.quality().is_some_and(|q| q.ends_with(" FPS")));
        let stopped = Instant::now();
        while screen.rate.load(Relaxed) != 0 {
            assert!(stopped.elapsed() < Duration::from_secs(5), "a still screen has no rate");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(screen.rated() && screen.quality().is_some_and(|q| q.ends_with('p')));
    }

    #[test]
    fn a_later_hole_is_remembered_when_something_before_it_fails() {
        if av().is_none() {
            return;
        }
        let mut p = Player {
            screen: Arc::new(Screen::new("a", 77)),
            secret: None,
            able: Arc::default(),
            tell: || {},
            nudge: || {},
            dec: None,
            queue: VecDeque::new(),
            pace: Pace::default(),
            need: false,
            asked: None,
            bad: 0,
            unfit: 0,
            last: None,
            load: 0,
            told: None,
            meter: Meter::default(),
            next: Arc::default(),
            hard: 0,
            work: Duration::ZERO,
            tally: Tally::default(),
        };
        let vp8: Vec<_> = frames().into_iter().filter(|f| f.0 == Codec::Vp8).map(|f| f.2).collect();
        let next = |i: usize, key, gap| piece(Codec::Vp8, &vp8[i], key, gap);
        // The first is broken, a whole one and what follows it are in line, and then one is missing.
        let broken = piece(Codec::Vp8, &[0; 99], false, false);
        assert!(p.admit(next(0, true, false)) && p.admit(next(1, false, false)));
        assert!(!p.admit(next(3, false, true)));
        p.unpack(&broken);
        assert_eq!(p.queue.len(), 2, "the whole one stays");
        assert!(!p.admit(next(4, false, false)), "this builds on the one that is missing");
        assert!(p.admit(next(0, true, false)));
        // Without a hole, what follows the whole one is of use.
        p.unpack(&broken);
        assert!(p.admit(next(1, false, false)));
    }

    #[test]
    fn a_bad_colour_plane_leaves_the_previous_picture_intact() {
        let Some(av) = av() else { return };
        let Ok(mut d) = Decoder::new(av, Codec::Vp8) else { return };
        let f = frames().into_iter().find(|f| f.0 == Codec::Vp8).unwrap().2;
        assert!(d.decode(&f).unwrap());
        let mut p = Picture::sample(67, 51);
        let before = p.planes.clone();
        // SAFETY: this test owns the decoded frame. Only shorten the last stride.
        unsafe { (*d.frame).line[2] = 1 };
        assert!(d.give(&mut p).is_err());
        assert_eq!((p.w, p.h), (67, 51));
        assert!(p.planes == before);
    }

    #[test]
    fn asking_for_the_next_one_keeps_the_last() {
        let Some(av) = av() else { return };
        let Ok(mut d) = Decoder::new(av, Codec::Vp8) else { return };
        let f = frames().into_iter().find(|f| f.0 == Codec::Vp8).unwrap().2;
        assert!(d.decode(&f).unwrap());
        assert!(d.decode(&[]).is_err());
        assert!(!d.decode(&f[..4]).unwrap_or(false));
        d.give(&mut Picture::default()).unwrap();
    }

    #[test]
    fn broken_frames_do_no_harm() {
        let Some(av) = av() else { return };
        for codec in Codec::ALL {
            let Ok(mut d) = Decoder::new(av, codec) else { continue };
            assert!(d.give(&mut Picture::default()).is_err(), "nothing has come yet");
            let all: Vec<_> = frames().into_iter().filter(|f| f.0 == codec).collect();
            for n in 0..1500u32 {
                let mut f = all[n as usize % all.len()].2.clone();
                let r = noise(n, 8);
                match n % 3 {
                    0 => f.truncate(r[0] as usize * f.len() / 256),
                    // In the first bytes is how large it is.
                    1 => (0..4).for_each(|i| {
                        let at = (r[i] as usize + n as usize) % f.len().min(if n % 2 == 0 { 40 } else { 9999 });
                        f[at] = r[i + 4] ^ n as u8;
                    }),
                    _ => f = noise(n, n as usize % 500),
                }
                unpack(&mut d, [&f[..]]).iter().for_each(sound);
            }
            // And it still works.
            assert!(!unpack(&mut d, all.iter().map(|f| &f.2[..])).is_empty());
        }
    }

    #[test]
    fn a_huge_picture_is_refused() {
        let Some(av) = av() else { return };
        let Ok(mut d) = Decoder::new(av, Codec::Vp8) else { return };
        let mut f = frames().into_iter().find(|f| f.0 == Codec::Vp8).unwrap().2;
        // Its width and height, 14 bits each.
        f[6..10].copy_from_slice(&[0xff, 0x3f, 0xff, 0x3f]);
        assert!(d.decode(&f).is_err());
    }

    /// Sends frames through the thread, and says how the screen ends up.
    fn play(pieces: Vec<Piece>, key: Option<&str>) -> (State, usize, bool) {
        play_with(&Arc::default(), pieces, key)
    }

    fn play_with(able: &Arc<Able>, pieces: Vec<Piece>, key: Option<&str>) -> (State, usize, bool) {
        let screen = Arc::new(Screen::new("a", 77));
        let (over, done) = mpsc::channel();
        let over = Mutex::new(over);
        let tell = move || over.lock().unwrap().send(()).unwrap_or_default();
        let mut r = Reel::start(screen.clone(), key.map(|k| Arc::new(Secret::new(k))), able.clone(), tell, || {});
        pieces.into_iter().for_each(|p| r.push(p));
        // The thread is done when it has let go of the other end.
        let until = Instant::now() + Duration::from_secs(5);
        while r.waiting.load(Relaxed) > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(50));
        drop(r);
        while done.recv_timeout(Duration::from_secs(5)).is_ok() {}
        let w = screen.pic.lock().unwrap().w;
        (screen.state(), w, screen.lost.load(Relaxed))
    }

    #[test]
    fn a_hole_is_shown_only_when_it_is_over() {
        if av().is_none() || look().len() < 2 {
            return;
        }
        let all = || frames().into_iter().filter(|f| f.0 == Codec::H264);
        let (at, time) = (Instant::now(), 0);
        let sealed =
            |f: (Codec, bool, _, Vec<u8>)| Piece { codec: f.0, data: f.3.into(), at, time, key: f.1, gap: false };
        assert_eq!(play(all().map(sealed).collect(), Some("the key")), (State::Playing, 98, false));
        // Without the first frame there is nothing to begin with, up to the next whole one.
        assert_eq!(play(all().skip(1).take(4).map(sealed).collect(), Some("the key")), (State::Waiting, 0, true));
        assert_eq!(play(all().skip(1).map(sealed).collect(), Some("the key")).1, 98);
        // The second whole one is missing: the picture stays at the first.
        let gap = |mut p: Vec<Piece>| {
            p[5].gap = true;
            p
        };
        assert_eq!(play(gap(all().filter(|f| f.2.len() != 848).map(sealed).collect()), Some("the key")).1, 66);
        // The wrong key, and no key where there is one.
        let whole = || (0..4).flat_map(|_| all().filter(|f| f.1)).map(sealed).collect();
        assert_eq!(play(whole(), Some("another")), (State::Broken, 0, true));
        assert_ne!(play(whole(), None).0, State::Waiting);
    }
}

#[cfg(test)]
mod queue {
    use super::*;
    #[test]
    fn what_waits_has_a_limit() {
        let (tx, rx) = mpsc::channel();
        let mut r = Reel { tx, waiting: Arc::default(), skipped: false, stop: Arc::default() };
        let (at, time) = (Instant::now(), 0);
        let piece = |n: usize| Piece { codec: Codec::Vp8, data: vec![0; n].into(), at, time, key: true, gap: false };
        (0..200).for_each(|_| r.push(piece(10)));
        assert_eq!(rx.try_iter().count(), BEHIND / LEAST + 1);
        r.waiting.store(0, Relaxed);
        (0..200).for_each(|_| r.push(piece(3 << 20)));
        let got: Vec<Piece> = rx.try_iter().collect();
        assert!(got[0].gap && !got[1].gap, "what was left out is known");
        assert!(got.iter().map(Piece::cost).sum::<usize>() <= BEHIND + (3 << 20));
    }

    #[test]
    fn screen_frame_is_never_mutated_while_drawn_and_reuses_buffers_when_released() {
        let screen = Screen::new("s", 1);
        let mut buf: Arc<Picture> = Arc::default();
        let publish = |buf: &mut Arc<Picture>, fill: u8| {
            let p = Arc::make_mut(buf);
            *p = Picture::sample(64, 36);
            p.planes[0].fill(fill);
            std::mem::swap(&mut *screen.pic.lock().unwrap(), buf);
        };
        publish(&mut buf, 10);
        // Reader holds frame 10 while frame 20 and frame 30 are published.
        let held = screen.frame();
        assert!(held.planes[0].iter().all(|&v| v == 10));
        publish(&mut buf, 20);
        publish(&mut buf, 30);
        assert!(held.planes[0].iter().all(|&v| v == 10));
        assert!(screen.frame().planes[0].iter().all(|&v| v == 30));
        drop(held);
        // Once dropped, both slots have unique ownership so swap reuses them without extra copies.
        publish(&mut buf, 40);
        let ptr_before = Arc::as_ptr(&buf);
        let live_before = Arc::as_ptr(&*screen.pic.lock().unwrap());
        publish(&mut buf, 50);
        assert_eq!(Arc::as_ptr(&*screen.pic.lock().unwrap()), ptr_before);
        assert_eq!(Arc::as_ptr(&buf), live_before);
    }
}
