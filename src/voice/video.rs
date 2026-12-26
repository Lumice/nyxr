//! Pictures of a call. The system codecs and, on Windows and macOS, built-in VP8.
//! Each job has a thread of its own while sharing or watching.

#[cfg(not(any(windows, target_os = "macos")))]
pub mod encode;
#[cfg(any(windows, target_os = "macos", test))]
pub mod pack;
#[cfg(any(windows, target_os = "macos"))]
pub use pack as encode;
#[cfg(any(windows, target_os = "macos", test))]
mod unpack;
#[cfg(any(windows, target_os = "macos"))]
use unpack::Decoder;

use super::crypto::Secret;
#[cfg(not(any(windows, target_os = "macos")))]
use crate::os::find;
use std::ffi::c_int;
#[cfg(not(any(windows, target_os = "macos")))]
use std::ffi::{c_char, c_void};
#[cfg(not(any(windows, target_os = "macos")))]
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::Relaxed};
#[cfg(not(target_os = "macos"))]
use std::sync::OnceLock;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

type Res<T> = Result<T, String>;

/// The largest picture that is shown, in pixels.
const MOST: usize = 4096 * 2304;
/// The least time between two pictures. More than 30 a second would only cost.
const APART: Duration = Duration::from_millis(24);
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
}

impl Codec {
    pub const ALL: [Codec; 2] = [Codec::H264, Codec::Vp8];
    /// What libavcodec calls it, and what Fluxer does.
    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::Vp8 => "vp8",
        }
    }
    pub fn of_mime(s: &str) -> Option<Codec> {
        let s = s.to_ascii_lowercase();
        Codec::ALL.into_iter().find(|c| s.strip_prefix("video/") == Some(c.name()))
    }
}

#[cfg(windows)]
pub fn formats() -> &'static [Codec] {
    static H264: OnceLock<bool> = OnceLock::new();
    if *H264.get_or_init(crate::os::has_h264) {
        &Codec::ALL
    } else {
        &[Codec::Vp8]
    }
}

#[cfg(target_os = "macos")]
pub fn formats() -> &'static [Codec] {
    &Codec::ALL
}

#[cfg(any(windows, target_os = "macos"))]
pub fn look() -> Vec<Codec> {
    formats().to_vec()
}

/// What this computer can unpack. Loading the library to find out would keep a few
/// megabytes for the rest of the time, so a short run of nyxr itself looks.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn formats() -> &'static [Codec] {
    static FOUND: OnceLock<Vec<Codec>> = OnceLock::new();
    FOUND.get_or_init(|| {
        if cfg!(not(target_os = "linux")) {
            return vec![];
        }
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
#[cfg(not(any(windows, target_os = "macos")))]
pub fn look() -> Vec<Codec> {
    let Ok(av) = Av::load() else { return vec![] };
    Codec::ALL.into_iter().filter(|c| Decoder::new(av, *c).is_ok()).collect()
}

// ---- libavcodec ----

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

#[cfg(not(any(windows, target_os = "macos")))]
struct Decoder {
    av: Av,
    codec: Option<Codec>,
    ctx: *mut c_void,
    packet: *mut Packet,
    /// The latest picture, and room for the next: asking for one clears what was there.
    frame: *mut Frame,
    next: *mut Frame,
}

#[cfg(not(any(windows, target_os = "macos")))]
impl Decoder {
    fn new(av: Av, codec: Codec) -> Res<Decoder> {
        Self::named(av, Some(codec))
    }

    fn named(av: Av, codec: Option<Codec>) -> Res<Decoder> {
        let name = std::ffi::CString::new(codec.map_or("mjpeg", Codec::name)).unwrap();
        // SAFETY: each pointer comes from the library and is checked before it is used.
        // What was made is freed by Drop, which takes null.
        unsafe {
            let c = (av.find)(name.as_ptr());
            if c.is_null() {
                return Err(format!("libavcodec has no {}", name.to_string_lossy()));
            }
            let (frame, next) = ((av.frame)(), (av.frame)());
            let d = Decoder { av, codec, ctx: (av.new)(c), packet: (av.packet)(), frame, next };
            if d.ctx.is_null() || d.packet.is_null() || frame.is_null() || next.is_null() {
                return Err("no memory".into());
            }
            // One thread gives every picture at once; more would hold some back.
            let most = std::ffi::CString::new(MOST.to_string()).map_err(|e| e.to_string())?;
            for (k, v) in [(c"threads", c"1"), (c"flags", c"+low_delay"), (c"max_pixels", &*most)] {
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
            (p.w, p.h, p.full) = (w, h, f.format == 12);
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

#[cfg(not(any(windows, target_os = "macos")))]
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
#[derive(Default)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub planes: [Vec<u8>; 3],
    /// Whether black is 0 and white 255, instead of 16 and 235.
    pub full: bool,
}

impl Picture {
    /// Becomes a small copy of planes `w` and `h` large, each with the length of its
    /// rows. Every pixel is the average of a square, so that text doesn't flicker.
    fn shrink(&mut self, (w, h): (usize, usize), from: [(&[u8], usize); 3]) {
        let k = w.div_ceil(480).max(h.div_ceil(270)).min(w / 2).min(h / 2).max(1);
        (self.w, self.h, self.full) = ((w / k) & !1, (h / k) & !1, false);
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
    next: Picture,
    /// There is something that it doesn't show yet.
    pub stale: bool,
    last: Option<Instant>,
}

impl Own {
    pub fn new(to: Arc<Screen>) -> Own {
        Own { to, next: Picture::default(), stale: false, last: None }
    }

    /// Ten times a second is enough to see what is shared. Says whether there is news.
    pub fn show(&mut self, copy: impl FnOnce(&mut Picture)) -> bool {
        let early = self.last.is_some_and(|t| t.elapsed() < Duration::from_millis(100));
        if !self.stale || early || self.to.asleep.load(Relaxed) || self.to.fresh() {
            return false;
        }
        (self.stale, self.last) = (false, Some(Instant::now()));
        copy(&mut self.next);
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
    pub local: bool,
    pub user: u64,
    pub pic: Mutex<Picture>,
    #[cfg(windows)]
    pub problem: Mutex<String>,
    state: AtomicU8,
    /// There is a picture that the window has not drawn yet.
    fresh: AtomicBool,
    /// The window doesn't draw, so nothing needs to be sent.
    pub asleep: AtomicBool,
    /// A whole picture is needed to go on.
    pub lost: AtomicBool,
}

impl Screen {
    pub fn new(conn: &str, user: u64) -> Screen {
        Screen {
            conn: conn.into(),
            camera: false,
            portrait: false,
            local: false,
            user,
            pic: Mutex::default(),
            #[cfg(windows)]
            problem: Mutex::default(),
            state: AtomicU8::new(0),
            fresh: AtomicBool::new(false),
            asleep: AtomicBool::new(false),
            lost: AtomicBool::new(false),
        }
    }
    pub fn local(user: u64) -> Arc<Self> {
        Arc::new(Self { camera: true, local: true, ..Self::new("", user) })
    }
    pub fn portrait(conn: &str, user: u64) -> Arc<Self> {
        Arc::new(Self { camera: true, portrait: true, ..Self::new(conn, user) })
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
    pub(super) fn clear(&self, state: State) -> bool {
        let mut pic = self.pic.lock().unwrap();
        *pic = Picture::default();
        self.fresh.store(false, Relaxed);
        self.set(state)
    }
    pub fn fresh(&self) -> bool {
        self.fresh.load(Relaxed)
    }
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    pub fn preview(&self) -> bool {
        self.set(State::Playing);
        !self.fresh.swap(true, Relaxed)
    }
    /// For tests: a picture without a call.
    pub fn show(&self, p: Picture) {
        *self.pic.lock().unwrap() = p;
        self.set(State::Playing);
    }
}

/// One frame as it came.
pub struct Piece {
    pub codec: Codec,
    pub data: Arc<[u8]>,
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
        tell: impl Fn() + Send + 'static,
        nudge: impl Fn() + Send + 'static,
    ) -> Reel {
        let (tx, rx) = mpsc::channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = waiting.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        crate::net::spawn("screen", move || {
            let mut p = Player { screen, secret, tell, nudge, dec: None, need: true, asked: None, bad: 0, told: None };
            p.run(&rx, &left, &done);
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

struct Player<T, N> {
    screen: Arc<Screen>,
    secret: Option<Arc<Secret>>,
    tell: T,
    nudge: N,
    dec: Option<Decoder>,
    /// Nothing can be shown before the next whole picture.
    need: bool,
    asked: Option<Instant>,
    /// Whole pictures in a row that were of no use.
    bad: u32,
    /// When the window was told of a picture that it hasn't drawn.
    told: Option<Instant>,
}

impl<T: Fn(), N: Fn()> Player<T, N> {
    fn run(&mut self, rx: &mpsc::Receiver<Piece>, waiting: &AtomicUsize, stop: &AtomicBool) {
        let mut held = false;
        let mut last = Instant::now() - APART;
        loop {
            if stop.load(Relaxed) {
                return;
            }
            let due = last + APART;
            let wait = match (held, self.need) {
                (true, _) => due.saturating_duration_since(Instant::now()),
                // A screen on which nothing moves sends nothing, and requests get lost.
                (_, true) => self.patience(),
                _ => Duration::MAX,
            };
            match rx.recv_timeout(wait) {
                Ok(p) => {
                    waiting.fetch_sub(p.cost(), Relaxed);
                    match self.take(&p) {
                        Ok(new) => held |= new,
                        Err(e) => self.stuck(&e, p.key),
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) if !held => self.ask(),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            if held && Instant::now() >= due {
                (held, last) = (false, Instant::now());
                self.publish(stop);
            }
        }
    }

    fn take(&mut self, p: &Piece) -> Res<bool> {
        self.need |= p.gap;
        if self.need && !p.key {
            self.ask();
            return Ok(false);
        }
        let open = match &self.secret {
            Some(s) => s.open_picture(p.codec, &p.data).ok_or("it is locked with another key")?,
            None => p.data.to_vec(),
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let codec = Some(p.codec);
        #[cfg(any(windows, target_os = "macos"))]
        let codec = p.codec;
        if self.dec.as_ref().is_none_or(|d| d.codec != codec) {
            self.dec = None;
            #[cfg(not(any(windows, target_os = "macos")))]
            let d = Decoder::new(Av::load()?, p.codec)?;
            #[cfg(any(windows, target_os = "macos"))]
            let d = Decoder::new(p.codec)?;
            self.dec = Some(d);
        }
        let new = self.dec.as_mut().map_or(Ok(false), |d| d.decode(&open))?;
        self.need = false;
        Ok(new)
    }

    fn publish(&mut self, stop: &AtomicBool) {
        let Some(d) = &mut self.dec else { return };
        let given = {
            let mut p = self.screen.pic.lock().unwrap();
            if stop.load(Relaxed) || self.screen.asleep.load(Relaxed) {
                return;
            }
            if let Err(e) = d.give(&mut p) {
                drop(p);
                return self.stuck(&e, true);
            }
            self.screen.set(State::Playing);
            !self.screen.fresh.swap(true, Relaxed)
        };
        self.bad = 0;
        // One word about it is enough until it has been drawn.
        if given {
            self.told = Some(Instant::now());
            (self.tell)();
        } else if self.told.is_some_and(|t| t.elapsed() > UNSEEN) && !self.screen.asleep.swap(true, Relaxed) {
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

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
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
                *p = Picture { w: 2, h: 2, planes: [vec![light; 4], vec![128], vec![128]], full: false };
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
            let of = |i: usize| if codec == Codec::Vp8 { (67, 51) } else { [(66, 50), (98, 34)][i / 5 % 2] };
            for (i, p) in got.iter().enumerate() {
                sound(p);
                assert_eq!(sizes[i], of(i));
                // A flat colour with something white near the top. This is the colour.
                let low = [(p.h - 3) * p.w + 5, (p.h / 2 - 2) * p.w.div_ceil(2) + 3];
                let got = [p.planes[0][low[0]], p.planes[1][low[1]], p.planes[2][low[1]]];
                let want =
                    [[76, 192, 109], [92, 104, 198], [123, 96, 75]][if codec == Codec::Vp8 { 2 } else { i / 5 % 2 }];
                assert!(
                    got.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 12),
                    "{codec:?} {i}: {got:?} is not {want:?}"
                );
            }
        }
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
        let screen = Arc::new(Screen::new("a", 77));
        let (over, done) = mpsc::channel();
        let over = Mutex::new(over);
        let tell = move || over.lock().unwrap().send(()).unwrap_or_default();
        let mut r = Reel::start(screen.clone(), key.map(|k| Arc::new(Secret::new(k))), tell, || {});
        pieces.into_iter().for_each(|p| r.push(p));
        // The thread is done when it has let go of the other end.
        let until = Instant::now() + Duration::from_secs(5);
        while r.waiting.load(Relaxed) > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(2 * APART);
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
        let sealed = |f: (Codec, bool, _, Vec<u8>)| Piece { codec: f.0, data: f.3.into(), key: f.1, gap: false };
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
        let piece = |n: usize| Piece { codec: Codec::Vp8, data: vec![0; n].into(), key: true, gap: false };
        (0..200).for_each(|_| r.push(piece(10)));
        assert_eq!(rx.try_iter().count(), BEHIND / LEAST + 1);
        r.waiting.store(0, Relaxed);
        (0..200).for_each(|_| r.push(piece(3 << 20)));
        let got: Vec<Piece> = rx.try_iter().collect();
        assert!(got[0].gap && !got[1].gap, "what was left out is known");
        assert!(got.iter().map(Piece::cost).sum::<usize>() <= BEHIND + (3 << 20));
    }
}
