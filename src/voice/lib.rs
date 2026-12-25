//! The sound pieces of a call: Opus packs sound, PulseAudio's simple interface
//! (which PipeWire speaks too) reaches it on Linux, and CoreAudio does on a Mac.
//! They are used when a call starts, so nyxr runs without them and has nothing
//! of them in memory outside a call.

#[cfg(not(target_os = "macos"))]
use std::ffi::c_char;
use std::ffi::{c_int, c_void, CString};
use std::ptr::null;
#[cfg(not(target_os = "macos"))]
use std::ptr::null_mut;

type Res<T> = Result<T, String>;

/// Looks a library up, and its functions. It is never closed again: dlopen counts,
/// and a second call finds it where it was.
fn open(names: &[&str], what: &str) -> Res<*mut c_void> {
    for n in names {
        let n = CString::new(*n).map_err(|e| e.to_string())?;
        // SAFETY: a C string; loading these well-known libraries has no side effects we depend on.
        let h = unsafe { libc::dlopen(n.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if !h.is_null() {
            return Ok(h);
        }
    }
    let show = names.iter().find(|n| !n.starts_with('@')).unwrap_or(&names[0]);
    Err(format!("{what} is not installed ({show})"))
}

/// SAFETY: `T` must be the function pointer type of `name` in the library.
unsafe fn find<T: Copy>(lib: *mut c_void, name: &str) -> Res<T> {
    let c = CString::new(name).map_err(|e| e.to_string())?;
    let p = libc::dlsym(lib, c.as_ptr());
    if p.is_null() {
        return Err(format!("{name} is missing"));
    }
    Ok(std::mem::transmute_copy(&p))
}

// ---- Opus ----

type Create = unsafe extern "C" fn(i32, c_int, *mut c_int) -> *mut c_void;
type CreateEnc = unsafe extern "C" fn(i32, c_int, c_int, *mut c_int) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);

/// The functions of libopus.
#[derive(Clone, Copy)]
pub struct Opus {
    enc_new: CreateEnc,
    enc_ctl: unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int,
    enc: unsafe extern "C" fn(*mut c_void, *const f32, c_int, *mut u8, i32) -> i32,
    enc_free: Destroy,
    dec_new: Create,
    dec: unsafe extern "C" fn(*mut c_void, *const u8, i32, *mut f32, c_int, c_int) -> c_int,
    dec_free: Destroy,
    samples: unsafe extern "C" fn(*const u8, i32, i32) -> c_int,
}

/// Samples per channel in the longest packet there is, 120 ms.
const LONGEST: usize = 5760;

impl Opus {
    pub fn load() -> Res<Opus> {
        #[cfg(target_os = "macos")]
        let names = [
            "@loader_path/../Frameworks/libopus.0.dylib",
            "libopus.0.dylib",
            "libopus.dylib",
            "/opt/homebrew/lib/libopus.0.dylib",
            "/opt/homebrew/lib/libopus.dylib",
            "/usr/local/lib/libopus.0.dylib",
            "/usr/local/lib/libopus.dylib",
        ];
        #[cfg(not(target_os = "macos"))]
        let names = ["libopus.so.0", "libopus.so"];
        let l = open(&names, "Opus, which packs the sound of a call,")?;
        // SAFETY: the types are those in opus.h.
        unsafe {
            Ok(Opus {
                enc_new: find(l, "opus_encoder_create")?,
                enc_ctl: find(l, "opus_encoder_ctl")?,
                enc: find(l, "opus_encode_float")?,
                enc_free: find(l, "opus_encoder_destroy")?,
                dec_new: find(l, "opus_decoder_create")?,
                dec: find(l, "opus_decode_float")?,
                dec_free: find(l, "opus_decoder_destroy")?,
                samples: find(l, "opus_packet_get_nb_samples")?,
            })
        }
    }

    /// An encoder for one voice.
    pub fn encoder(self, bits: i32) -> Res<Encoder> {
        const VOIP: c_int = 2048;
        let mut err = 0;
        // SAFETY: plain values and a valid place for the error.
        let p = unsafe { (self.enc_new)(48000, 1, VOIP, &mut err) };
        if p.is_null() || err != 0 {
            return Err(format!("Opus refused to start ({err})"));
        }
        // Bitrate; sound that helps after a lost packet; the loss to expect; nothing
        // sent in silence; that this is a voice.
        for (what, v) in [(4002, bits), (4012, 1), (4014, 10), (4016, 1), (4024, 3001)] {
            // SAFETY: these requests take one int each.
            unsafe { (self.enc_ctl)(p, what, v as c_int) };
        }
        Ok(Encoder { opus: self, p })
    }

    /// A decoder for one person, in stereo.
    pub fn decoder(self) -> Res<Decoder> {
        let mut err = 0;
        // SAFETY: as above.
        let p = unsafe { (self.dec_new)(48000, 2, &mut err) };
        if p.is_null() || err != 0 {
            return Err(format!("Opus refused to start ({err})"));
        }
        Ok(Decoder { opus: self, p })
    }

    /// How long a packet is, in samples, or None if it is not Opus.
    pub fn length(&self, packet: &[u8]) -> Option<usize> {
        // SAFETY: a valid pointer and its length.
        let n = unsafe { (self.samples)(packet.as_ptr(), packet.len() as i32, 48000) };
        (1..=LONGEST as c_int).contains(&n).then_some(n as usize)
    }
}

pub struct Encoder {
    opus: Opus,
    p: *mut c_void,
}

// SAFETY: an encoder may move between threads; it is only used through &mut.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn bitrate(&mut self, bits: i32) {
        // SAFETY: OPUS_SET_BITRATE takes one int.
        unsafe { (self.opus.enc_ctl)(self.p, 4002, bits as c_int) };
    }
    pub fn encode(&mut self, sound: &[f32]) -> Option<Vec<u8>> {
        let mut out = vec![0; 1275];
        // SAFETY: both buffers are valid for the lengths given.
        let n = unsafe {
            (self.opus.enc)(self.p, sound.as_ptr(), sound.len() as c_int, out.as_mut_ptr(), out.len() as i32)
        };
        out.truncate(usize::try_from(n).ok()?);
        Some(out)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: made by enc_new, freed once.
        unsafe { (self.opus.enc_free)(self.p) };
    }
}

pub struct Decoder {
    opus: Opus,
    p: *mut c_void,
}

// SAFETY: as for the encoder.
unsafe impl Send for Decoder {}

impl Decoder {
    /// Adds the sound of a packet to `out`: left and right in turn.
    pub fn decode(&mut self, packet: &[u8], out: &mut Vec<f32>) {
        self.run(packet.as_ptr(), packet.len(), LONGEST, false, out);
    }
    /// Fills in for `len` missing samples, from the packet after them if that is here.
    pub fn conceal(&mut self, after: Option<&[u8]>, len: usize, out: &mut Vec<f32>) {
        match after {
            Some(p) => self.run(p.as_ptr(), p.len(), len, true, out),
            None => self.run(null(), 0, len, false, out),
        }
    }
    fn run(&mut self, p: *const u8, n: usize, len: usize, fec: bool, out: &mut Vec<f32>) {
        let at = out.len();
        out.resize(at + 2 * len, 0.0);
        // SAFETY: the packet is valid or null for "lost", and there is room for `len` stereo samples.
        let got = unsafe { (self.opus.dec)(self.p, p, n as i32, out[at..].as_mut_ptr(), len as c_int, fec as c_int) };
        out.truncate(at + 2 * got.max(0) as usize);
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: made by dec_new, freed once.
        unsafe { (self.opus.dec_free)(self.p) };
    }
}

// ---- PulseAudio ----

#[cfg(not(target_os = "macos"))]
#[repr(C)]
struct Spec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[cfg(not(target_os = "macos"))]
#[repr(C)]
struct Buffer {
    max: u32,
    target: u32,
    prebuf: u32,
    minreq: u32,
    fragment: u32,
}

#[cfg(not(target_os = "macos"))]
type New = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_int,
    *const c_char,
    *const c_char,
    *const Spec,
    *const c_void,
    *const Buffer,
    *mut c_int,
) -> *mut c_void;

/// A stream from the microphone or to the speakers.
#[cfg(not(target_os = "macos"))]
pub struct Pulse {
    p: *mut c_void,
    read: unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut c_int) -> c_int,
    write: unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int,
    free: Destroy,
}

#[cfg(not(target_os = "macos"))]
impl Pulse {
    /// An empty `device` is the one the system would pick.
    pub fn open(mic: bool, device: &str) -> Res<Pulse> {
        let l = open(&["libpulse-simple.so.0", "libpulse-simple.so"], "PulseAudio's library")?;
        let c = |s: &str| CString::new(s).map_err(|e| e.to_string());
        let (app, dev) = (c("nyxr")?, c(device)?);
        let name = c(if mic { "Microphone" } else { "Voice call" })?;
        let channels = if mic { 1 } else { 2 };
        // 5: 32-bit floats, little end first.
        let spec = Spec { format: 5, rate: 48000, channels };
        let ms = |n: u32| n * 48 * 4 * u32::from(channels);
        let any = u32::MAX;
        let buf = Buffer { max: any, target: ms(40), prebuf: any, minreq: any, fragment: ms(10) };
        // SAFETY: the types are those in pulse/simple.h, and everything passed outlives the call.
        unsafe {
            let new: New = find(l, "pa_simple_new")?;
            let (read, write, free) =
                (find(l, "pa_simple_read")?, find(l, "pa_simple_write")?, find(l, "pa_simple_free")?);
            let mut err = 0;
            let p = new(
                null(),
                app.as_ptr(),
                if mic { 2 } else { 1 },
                if device.is_empty() { null() } else { dev.as_ptr() },
                name.as_ptr(),
                &spec,
                null(),
                &buf,
                &mut err,
            );
            if p.is_null() {
                let what = if mic { "microphone" } else { "speakers" };
                // 5: there is no such thing.
                let why = if err == 5 { "not found".into() } else { format!("error {err}") };
                return Err(format!("could not open the {what}: {why}"));
            }
            Ok(Pulse { p, read, write, free })
        }
    }

    /// Waits until `out` is full.
    pub fn read(&mut self, out: &mut [f32]) -> bool {
        // SAFETY: the buffer is valid for its size in bytes.
        unsafe { (self.read)(self.p, out.as_mut_ptr().cast(), size_of_val(out), null_mut()) == 0 }
    }
    /// Waits until there is room for `sound`.
    pub fn write(&mut self, sound: &[f32]) -> bool {
        // SAFETY: as above.
        unsafe { (self.write)(self.p, sound.as_ptr().cast(), size_of_val(sound), null_mut()) == 0 }
    }
}

#[cfg(not(target_os = "macos"))]
impl Drop for Pulse {
    fn drop(&mut self) {
        // SAFETY: made by pa_simple_new, freed once.
        unsafe { (self.free)(self.p) };
    }
}

// ---- CoreAudio ----

#[cfg(target_os = "macos")]
mod core {
    use super::Res;
    use coreaudio::audio_unit::audio_format::LinearPcmFlags;
    use coreaudio::audio_unit::macos_helpers::{
        audio_unit_from_device_id_uninitialized, get_audio_device_ids, get_default_device_id,
    };
    use coreaudio::audio_unit::render_callback::{self, data};
    use coreaudio::audio_unit::{AudioUnit, Element, SampleFormat, Scope, StreamFormat};
    use std::cell::UnsafeCell;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    /// One producer and one consumer trading samples without a lock in CoreAudio's thread.
    struct Ring {
        data: Box<[UnsafeCell<f32>]>,
        read: AtomicUsize,
        write: AtomicUsize,
    }

    // SAFETY: one thread only writes and one only reads, and atomics keep their slots apart.
    unsafe impl Send for Ring {}
    unsafe impl Sync for Ring {}

    impl Ring {
        fn new(capacity: usize) -> Ring {
            Ring {
                data: (0..capacity).map(|_| UnsafeCell::new(0.0)).collect(),
                read: AtomicUsize::new(0),
                write: AtomicUsize::new(0),
            }
        }

        fn capacity(&self) -> usize {
            self.data.len()
        }

        /// Copies as much as there is room for. Returns how much that was.
        fn write(&self, input: &[f32]) -> usize {
            let mut written = 0;
            let mut w = self.write.load(Ordering::Relaxed);
            let r = self.read.load(Ordering::Acquire);
            while written < input.len() && w - r < self.capacity() {
                // SAFETY: the only writer owns this position until `write` is published.
                unsafe { *self.data[w % self.capacity()].get() = input[written] };
                w += 1;
                written += 1;
            }
            if written != 0 {
                self.write.store(w, Ordering::Release);
            }
            written
        }

        /// Copies as much as there is. Returns how much that was.
        fn read(&self, out: &mut [f32]) -> usize {
            let mut taken = 0;
            let w = self.write.load(Ordering::Acquire);
            let mut r = self.read.load(Ordering::Relaxed);
            while taken < out.len() && r < w {
                // SAFETY: publishing `write` happened before this read, and the only reader owns the position now.
                out[taken] = unsafe { *self.data[r % self.capacity()].get() };
                r += 1;
                taken += 1;
            }
            if taken != 0 {
                self.read.store(r, Ordering::Release);
            }
            taken
        }
    }

    /// A stream from the microphone or to the speakers, behind Pulse's blocking shape.
    pub struct Pulse {
        ring: Arc<Ring>,
        _unit: AudioUnit,
    }

    impl Pulse {
        /// An empty `device` is the one the system would pick.
        pub fn open(mic: bool, device: &str) -> Res<Pulse> {
            let id = if device.is_empty() {
                get_default_device_id(mic)
            } else {
                get_audio_device_ids()
                    .ok()
                    .and_then(|ids| ids.into_iter().find(|&id| crate::mac::device_uid(id).as_deref() == Some(device)))
            };
            let Some(id) = id.filter(|id| *id != 0) else {
                let what = if mic { "microphone" } else { "speakers" };
                return Err(format!("could not open the {what}: not found"));
            };
            let why = |e: coreaudio::Error| {
                let what = if mic { "microphone" } else { "speakers" };
                format!("could not open the {what}: {e}")
            };
            let mut unit = audio_unit_from_device_id_uninitialized(id, mic).map_err(why)?;
            let channels = if mic { 1 } else { 2 };
            let format = StreamFormat {
                sample_rate: 48000.0,
                sample_format: SampleFormat::F32,
                flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
                channels,
            };
            let (scope, element) = if mic { (Scope::Output, Element::Input) } else { (Scope::Input, Element::Output) };
            unit.set_stream_format(format, scope, element).map_err(why)?;

            // Playback adds no more latency than PulseAudio's 40 ms target. Capture can
            // breathe longer because the reader throws nothing away unless it is behind.
            let ms = if mic { 200 } else { 40 };
            let ring = Arc::new(Ring::new(48 * ms * channels as usize));
            let shared = ring.clone();
            let wake = thread::current();
            type Args = render_callback::Args<data::Interleaved<f32>>;
            if mic {
                unit.set_input_callback(move |args: Args| {
                    if shared.write(args.data.buffer) != 0 {
                        wake.unpark();
                    }
                    Ok(())
                })
                .map_err(why)?;
            } else {
                unit.set_render_callback(move |args: Args| {
                    let got = shared.read(args.data.buffer);
                    args.data.buffer[got..].fill(0.0);
                    if got != 0 {
                        wake.unpark();
                    }
                    Ok(())
                })
                .map_err(why)?;
            }
            unit.initialize().map_err(why)?;
            unit.start().map_err(why)?;
            Ok(Pulse { ring, _unit: unit })
        }

        /// Waits until `out` is full.
        pub fn read(&mut self, out: &mut [f32]) -> bool {
            let deadline = Instant::now() + Duration::from_secs(1);
            let mut at = 0;
            while at < out.len() {
                at += self.ring.read(&mut out[at..]);
                if at < out.len() {
                    // A disconnected device may never call us again. Let the worker retry.
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else { return false };
                    thread::park_timeout(left);
                }
            }
            true
        }

        /// Waits until there is room for `sound`.
        pub fn write(&mut self, sound: &[f32]) -> bool {
            let deadline = Instant::now() + Duration::from_secs(1);
            let mut at = 0;
            while at < sound.len() {
                at += self.ring.write(&sound[at..]);
                if at < sound.len() {
                    // A disconnected device may never call us again. Let the worker retry.
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else { return false };
                    thread::park_timeout(left);
                }
            }
            true
        }
    }
}

#[cfg(target_os = "macos")]
pub use core::Pulse;
