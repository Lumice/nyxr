//! The microphone and the speakers on Linux: PulseAudio's simple interface, which
//! PipeWire speaks too. It is loaded when a call starts.

use super::unix::{library, symbol};
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr::{null, null_mut};

type Res<T> = Result<T, String>;
type Free = unsafe extern "C" fn(*mut c_void);

/// SAFETY: `T` must be the function pointer type of `name` in the library.
unsafe fn find<T: Copy>(lib: *mut c_void, name: &str) -> Res<T> {
    let p = symbol(lib, name);
    if p.is_null() {
        return Err(format!("{name} is missing"));
    }
    Ok(std::mem::transmute_copy(&p))
}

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
pub struct Sound {
    p: *mut c_void,
    read: unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut c_int) -> c_int,
    write: unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int,
    free: Free,
}

impl Sound {
    /// An empty `device` is the one the system would pick.
    pub fn open(mic: bool, device: &str) -> Res<Sound> {
        let l = library(&["libpulse-simple.so.0", "libpulse-simple.so"], "PulseAudio's library")?;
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
            Ok(Sound { p, read, write, free })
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

impl Drop for Sound {
    fn drop(&mut self) {
        // SAFETY: made by pa_simple_new, freed once.
        unsafe { (self.free)(self.p) };
    }
}
