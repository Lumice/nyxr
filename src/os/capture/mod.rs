//! PipeWire on the private socket handed out by the ScreenCast portal.
//! No default connection, and no search for other sources.

mod portal;
pub use portal::{reduced_motion, watch_scheme};

use super::{find, library, Desktop};
use std::cell::Cell;
use std::ffi::{c_char, c_void};
use std::os::fd::IntoRawFd;
use std::ptr::null_mut;
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Once,
};
use std::time::{Duration, Instant};

type Ptr = *mut c_void;
type Res<T> = Result<T, String>;
const FAILED: &str = "PipeWire couldn't read the selected screen. Try another screen or window.";

// The prefixes used here, from pipewire/stream.h and spa/buffer/buffer.h.
#[repr(C)]
struct Buffer {
    metas: u32,
    count: u32,
    meta: Ptr,
    data: *const Data,
}
#[repr(C)]
struct Data {
    kind: u32,
    flags: u32,
    fd: i64,
    offset: u32,
    capacity: u32,
    data: *const u8,
    chunk: *const Chunk,
}
#[repr(C)]
struct Chunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: u32,
}

#[repr(C)]
struct Events {
    version: u32,
    unused: [usize; 4],
    parameter: unsafe extern "C" fn(Ptr, u32, *const u32),
    buffers: [usize; 2],
    process: extern "C" fn(Ptr),
    rest: [usize; 3],
}

type Format = (i32, i32, bool);
type Selected = Cell<Option<Format>>;

unsafe extern "C" fn parameter(user: Ptr, id: u32, pod: *const u32) {
    // SPA_PARAM_Format
    if id != 4 {
        return;
    }
    // SAFETY: user and the listener live through stream destruction. The pod
    // begins with its own byte count, excluding the two words of its header.
    let selected = &*user.cast::<Selected>();
    selected.set(if pod.is_null() || *pod > 65536 {
        None
    } else {
        format_of(std::slice::from_raw_parts(pod, 2 + *pod as usize / 4))
    });
}

fn format_of(pod: &[u32]) -> Option<Format> {
    let mut fields = pod.get(4..)?;
    let (mut size, mut bgr) = (None, None);
    while let [key, _, bytes, kind, values @ ..] = fields {
        // PipeWire can wrap even a single agreed value in SPA_CHOICE_None.
        let (kind, body) = match (*kind, values.get(..*bytes as usize / 4)?) {
            (19, [0, _, _, child, body @ ..]) => (*child, body),
            pair => pair,
        };
        match (*key, kind, body) {
            (0x20001, 3, [8 | 12, ..]) => bgr = Some(true),
            (0x20001, 3, [7 | 11, ..]) => bgr = Some(false),
            (0x20003, 10, [w, h, ..]) => size = Some((*w as i32, *h as i32)),
            _ => {}
        }
        // Each property is padded to eight bytes.
        fields = values.get((*bytes as usize).div_ceil(8) * 2..)?;
    }
    let (w, h) = size?;
    Some((w, h, bgr?))
}

/// A SPA Format object with three Id properties. No DMA modifier means
/// ordinary mapped memory, so the encoder needn't open a graphics device.
#[repr(C, align(8))]
struct Pod([u32; 22]);

fn offer(pixel: u32) -> Pod {
    Pod([
        80, 15, 0x40003, 3, // Object, Format, EnumFormat
        1, 0, 4, 3, 2, 0, // video
        2, 0, 4, 3, 1, 0, // raw
        0x20001, 0, 4, 3, pixel, 0,
    ])
}

// The process event wakes iterate. We drain after it returns, on this same
// thread, so slow encoding never blocks sound or queues up pictures.
extern "C" fn ready(_: Ptr) {}
static EVENTS: Events = Events { version: 0, unused: [0; 4], parameter, buffers: [0; 2], process: ready, rest: [0; 3] };

struct Pipe {
    main: Ptr,
    context: Ptr,
    core: Ptr,
    stream: Ptr,
    destroy: unsafe extern "C" fn(Ptr),
    disconnect: unsafe extern "C" fn(Ptr) -> i32,
    free: unsafe extern "C" fn(Ptr),
    leave: unsafe extern "C" fn(Ptr),
    close: unsafe extern "C" fn(Ptr),
    iterate: unsafe extern "C" fn(Ptr, i32) -> i32,
    state: unsafe extern "C" fn(Ptr, *mut *const c_char) -> i32,
    dequeue: unsafe extern "C" fn(Ptr) -> *mut *const Buffer,
    queue: unsafe extern "C" fn(Ptr, *mut *const Buffer) -> i32,
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // SAFETY: only what was made, in reverse order.
        unsafe {
            if !self.stream.is_null() {
                (self.destroy)(self.stream);
            }
            if !self.core.is_null() {
                (self.disconnect)(self.core);
            }
            if !self.context.is_null() {
                (self.free)(self.context);
            }
            if !self.main.is_null() {
                (self.leave)(self.main);
                (self.close)(self.main);
            }
        }
    }
}

impl Pipe {
    fn picture(&self, source: Option<Format>, take: &mut impl FnMut(Option<Desktop>) -> Res<()>) -> Res<bool> {
        // SAFETY: the stream owns each buffer until dequeue and gets it back
        // exactly once. No reference into its mapping escapes take.
        unsafe {
            let mut last = (self.dequeue)(self.stream);
            if last.is_null() {
                take(None)?;
                return Ok(false);
            }
            loop {
                let next = (self.dequeue)(self.stream);
                if next.is_null() {
                    break;
                }
                (self.queue)(self.stream, last);
                last = next;
            }
            let result = (|| {
                let b = (*last).as_ref().filter(|b| b.count > 0).ok_or(FAILED)?;
                let plane = b.data.as_ref().ok_or(FAILED)?;
                let chunk = plane.chunk.as_ref().ok_or(FAILED)?;
                if chunk.size == 0 || chunk.flags & 3 != 0 {
                    take(None)?;
                    return Ok(false);
                }
                if plane.data.is_null() || !matches!(plane.kind, 1 | 2) || plane.capacity == 0 {
                    return Err("PipeWire didn't provide a screen in shared memory.".into());
                }
                let offset = chunk.offset % plane.capacity;
                let len = chunk.size.min(plane.capacity - offset) as usize;
                if len > isize::MAX as usize {
                    return Err(FAILED.into());
                }
                let data = std::slice::from_raw_parts(plane.data.add(offset as usize), len);
                take(Some(Desktop { source: source.ok_or(FAILED)?, stride: chunk.stride, data }))?;
                Ok(true)
            })();
            (self.queue)(self.stream, last);
            result
        }
    }
}

pub fn capture(
    stop: &AtomicBool,
    quality: &std::sync::Mutex<crate::voice::Quality>,
    mut take: impl FnMut(Option<Desktop>) -> Res<()>,
) -> Res<()> {
    let l = library(&["libpipewire-0.3.so.0"], "PipeWire")?;
    let (selected, mut hook) = (Selected::new(None), [0usize; 8]);
    // SAFETY: signatures from PipeWire's headers. The hook (six pointers)
    // and callback data outlive pipe, including on early returns.
    unsafe {
        let init: unsafe extern "C" fn(*mut i32, *mut *mut *mut c_char) = find(l, "pw_init")?;
        let new: unsafe extern "C" fn(Ptr) -> Ptr = find(l, "pw_loop_new")?;
        let enter: unsafe extern "C" fn(Ptr) = find(l, "pw_loop_enter")?;
        let context: unsafe extern "C" fn(Ptr, Ptr, usize) -> Ptr = find(l, "pw_context_new")?;
        let connect: unsafe extern "C" fn(Ptr, i32, Ptr, usize) -> Ptr = find(l, "pw_context_connect_fd")?;
        let stream: unsafe extern "C" fn(Ptr, *const c_char, Ptr) -> Ptr = find(l, "pw_stream_new")?;
        let listen: unsafe extern "C" fn(Ptr, Ptr, *const Events, Ptr) = find(l, "pw_stream_add_listener")?;
        let start: unsafe extern "C" fn(Ptr, i32, u32, u32, *const *const Pod, u32) -> i32 =
            find(l, "pw_stream_connect")?;
        let mut portal = portal::Portal::open()?;
        let mut pipe = Pipe {
            main: null_mut(),
            context: null_mut(),
            core: null_mut(),
            stream: null_mut(),
            destroy: find(l, "pw_stream_destroy")?,
            disconnect: find(l, "pw_core_disconnect")?,
            free: find(l, "pw_context_destroy")?,
            leave: find(l, "pw_loop_leave")?,
            close: find(l, "pw_loop_destroy")?,
            iterate: find(l, "pw_loop_iterate")?,
            state: find(l, "pw_stream_get_state")?,
            dequeue: find(l, "pw_stream_dequeue_buffer")?,
            queue: find(l, "pw_stream_queue_buffer")?,
        };
        let (fd, node) = portal.choose(stop)?;
        if stop.load(Relaxed) {
            return Ok(());
        }
        static INIT: Once = Once::new();
        INIT.call_once(|| init(null_mut(), null_mut()));
        pipe.main = new(null_mut());
        if pipe.main.is_null() {
            return Err(FAILED.into());
        }
        enter(pipe.main);
        pipe.context = context(pipe.main, null_mut(), 0);
        if pipe.context.is_null() {
            return Err(FAILED.into());
        }
        pipe.core = connect(pipe.context, fd.into_raw_fd(), null_mut(), 0);
        if pipe.core.is_null() {
            return Err(FAILED.into());
        }
        pipe.stream = stream(pipe.core, c"nyxr screen".as_ptr(), null_mut());
        if pipe.stream.is_null() {
            return Err(FAILED.into());
        }
        listen(pipe.stream, hook.as_mut_ptr().cast(), &EVENTS, (&raw const selected).cast_mut().cast());
        let formats = [8, 12, 7, 11].map(offer);
        let params = formats.each_ref().map(std::ptr::from_ref);
        // Input, autoconnect, map buffers, never switch to another source.
        if start(pipe.stream, 0, node, 1 | 4 | 128, params.as_ptr(), params.len() as u32) < 0 {
            return Err(FAILED.into());
        }
        let began = Instant::now();
        let mut seen = false;
        let mut due = began;
        while !stop.load(Relaxed) {
            // If a picture arrived a little early, don't wait for another one.
            let wait = due.saturating_duration_since(Instant::now());
            let timeout = if wait.is_zero() { 40 } else { wait.as_micros().div_ceil(1000) as i32 };
            let n = (pipe.iterate)(pipe.main, timeout);
            if portal.closed()? || stop.load(Relaxed) {
                break;
            }
            if n < 0 && n != -libc::EINTR || (pipe.state)(pipe.stream, null_mut()) <= 0 {
                return Err(FAILED.into());
            }
            let now = Instant::now();
            if now >= due && pipe.picture(selected.get(), &mut take)? {
                seen = true;
                due = now + quality.lock().unwrap().interval();
            }
            if !seen && began.elapsed() > Duration::from_secs(10) {
                return Err(FAILED.into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_and_colour_from_pipewire() {
        let mut p = offer(8).0.to_vec();
        p.extend([0x20003, 0, 8, 10, 1920, 1080]);
        for i in 0..p.len() {
            assert_eq!(format_of(&p[..i]), None)
        }
        assert_eq!(format_of(&p), Some((1920, 1080, true)));
        p[20] = 11;
        assert_eq!(format_of(&p), Some((1920, 1080, false)));
        p.splice(18..20, [20, 19, 0, 0, 4, 3]);
        assert_eq!(format_of(&p), Some((1920, 1080, false)));
    }
}
