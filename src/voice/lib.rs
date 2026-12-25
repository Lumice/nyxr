//! Opus, which packs the sound of a call. On Linux it is loaded when a call starts,
//! so nyxr runs without it, builds without it, and has nothing of it in memory
//! outside a call. On Windows it is part of the program.

use crate::os::library;
use std::ffi::{c_int, c_void};
use std::ptr::null;

type Res<T> = Result<T, String>;

/// SAFETY: `T` must be the function pointer type of `name` in the library.
pub unsafe fn find<T: Copy>(lib: *mut c_void, name: &str) -> Res<T> {
    let p = crate::os::symbol(lib, name);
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
        let l = library(&["libopus.so.0", "libopus.so"], "Opus, which packs the sound of a call,")?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_comes_out_of_opus_again() {
        let opus = match Opus::load() {
            Ok(o) => o,
            // On Linux it is optional.
            Err(e) if cfg!(unix) => return eprintln!("skipped: {e}"),
            Err(e) => panic!("{e}"),
        };
        let (mut enc, mut dec) = (opus.encoder(64000).unwrap(), opus.decoder().unwrap());
        let mut out = vec![];
        for n in 0..50 {
            let tone: Vec<f32> = (0..960).map(|i| ((n * 960 + i) as f32 * 0.0576).sin() * 0.3).collect();
            let packet = enc.encode(&tone).unwrap();
            assert_eq!(opus.length(&packet), Some(960));
            match n {
                // One is lost.
                30 => dec.conceal(None, 960, &mut out),
                _ => dec.decode(&packet, &mut out),
            }
        }
        assert_eq!(out.len(), 50 * 960 * 2);
        let late = &out[40 * 960 * 2..];
        let rms = (late.iter().map(|s| s * s).sum::<f32>() / late.len() as f32).sqrt();
        assert!((0.17..0.25).contains(&rms), "{rms}");
        assert_eq!(opus.length(&[]), None);
    }
}
