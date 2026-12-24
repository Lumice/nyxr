//! The two system libraries of a call: Opus packs sound, and PulseAudio's simple
//! interface (which PipeWire speaks too) reaches the microphone and the speakers.
//! They are loaded when a call starts, so nyxr runs without them, builds without
//! them, and has nothing of them in memory outside a call.

use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr::{null, null_mut};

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
    Err(format!("{what} is not installed ({})", names[0]))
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
        let l = open(&["libopus.so.0", "libopus.so"], "Opus, which packs the sound of a call,")?;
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

#[repr(C)]
struct Spec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct Buffer {
    max: u32,
    target: u32,
    prebuf: u32,
    minreq: u32,
    fragment: u32,
}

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
pub struct Pulse {
    p: *mut c_void,
    read: unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut c_int) -> c_int,
    write: unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int,
    free: Destroy,
}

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

impl Drop for Pulse {
    fn drop(&mut self) {
        // SAFETY: made by pa_simple_new, freed once.
        unsafe { (self.free)(self.p) };
    }
}
