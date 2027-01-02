//! PipeWire on the private sockets handed out by the desktop portals.

mod camera;
mod portal;
pub(crate) use camera::{camera as portal_camera, discover as discover_cameras, present as camera_present};
pub(crate) use portal::{background, Background};
pub use portal::{reduced_motion, watch_scheme};

use super::{find, library, watch, Desktop, Pixels, Wake};
use std::cell::Cell;
use std::ffi::{c_char, c_void, CStr};
use std::os::fd::{IntoRawFd, OwnedFd};
use std::ptr::null_mut;
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Once, OnceLock,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pixel {
    Screen(bool),
    Camera(Pixels),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Format {
    size: (i32, i32),
    pixel: Pixel,
}

type Update = unsafe extern "C" fn(Ptr, *const *const u32, u32) -> i32;

#[derive(Default)]
struct Selected {
    format: Cell<Option<Format>>,
    buffers: Option<Update>,
    stream: Cell<Ptr>,
}

unsafe extern "C" fn parameter(user: Ptr, id: u32, pod: *const u32) {
    // SPA_PARAM_Format
    if id != 4 {
        return;
    }
    // SAFETY: user and the listener live through stream destruction. The pod
    // begins with its own byte count, excluding the two words of its header.
    let selected = &*user.cast::<Selected>();
    let format = if pod.is_null() || *pod > 65536 {
        None
    } else {
        format_of(std::slice::from_raw_parts(pod, 2 + *pod as usize / 4))
    };
    selected.format.set(format);
    if let (Some(update), Some(Format { pixel: Pixel::Camera(_), .. })) = (selected.buffers, format) {
        let buffers = Pod([
            48, 15, 0x40004, 5, // Object, ParamBuffers, Buffers
            6, 0, 20, 19, 4, 0, 4, 4, 6, 0, // dataType, Flags of Int: MemPtr | MemFd
        ]);
        update(selected.stream.get(), [buffers.0.as_ptr()].as_ptr(), 1);
    }
}

fn format_of(pod: &[u32]) -> Option<Format> {
    let mut fields = pod.get(4..)?;
    let (mut size, mut subtype, mut raw) = (None, None, None);
    while let [key, _, bytes, kind, values @ ..] = fields {
        // PipeWire can wrap even a single agreed value in SPA_CHOICE_None.
        let (kind, body) = match (*kind, values.get(..*bytes as usize / 4)?) {
            (19, [0, _, _, child, body @ ..]) => (*child, body),
            pair => pair,
        };
        match (*key, kind, body) {
            (2, 3, [v, ..]) => subtype = Some(*v),
            (0x20001, 3, [v, ..]) => raw = Some(*v),
            (0x20003, 10, [w, h, ..]) => size = Some((*w as i32, *h as i32)),
            _ => {}
        }
        // Each property is padded to eight bytes.
        fields = values.get((*bytes as usize).div_ceil(8) * 2..)?;
    }
    let size = size?;
    let pixel = match (subtype?, raw) {
        (1, Some(8 | 12)) => Pixel::Screen(true),
        (1, Some(7 | 11)) => Pixel::Screen(false),
        (1, Some(4)) => Pixel::Camera(Pixels::Yuyv),
        (1, Some(23)) => Pixel::Camera(Pixels::Nv12),
        (0x20002, _) => Pixel::Camera(Pixels::Mjpeg),
        _ => return None,
    };
    Some(Format { size, pixel })
}

#[repr(C, align(8))]
struct Pod<const N: usize>([u32; N]);

fn offer(pixel: u32) -> Pod<22> {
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

fn pipewire() -> Res<Ptr> {
    static LIB: OnceLock<Res<usize>> = OnceLock::new();
    let l = LIB.get_or_init(|| library(&["libpipewire-0.3.so.0"], "PipeWire").map(|l| l.expose_provenance()));
    Ok(std::ptr::with_exposed_provenance_mut(l.clone()?))
}

impl Pipe {
    fn open(fd: OwnedFd, failed: &str) -> Res<Self> {
        let l = pipewire()?;
        // SAFETY: signatures from PipeWire's headers. connect takes ownership
        // of the descriptor, including on failure.
        unsafe {
            let init: unsafe extern "C" fn(*mut i32, *mut *mut *mut c_char) = find(l, "pw_init")?;
            let new: unsafe extern "C" fn(Ptr) -> Ptr = find(l, "pw_loop_new")?;
            let enter: unsafe extern "C" fn(Ptr) = find(l, "pw_loop_enter")?;
            let context: unsafe extern "C" fn(Ptr, Ptr, usize) -> Ptr = find(l, "pw_context_new")?;
            let connect: unsafe extern "C" fn(Ptr, i32, Ptr, usize) -> Ptr = find(l, "pw_context_connect_fd")?;
            let mut pipe = Self {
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
            static INIT: Once = Once::new();
            INIT.call_once(|| init(null_mut(), null_mut()));
            pipe.main = new(null_mut());
            if pipe.main.is_null() {
                return Err(failed.into());
            }
            enter(pipe.main);
            pipe.context = context(pipe.main, null_mut(), 0);
            if pipe.context.is_null() {
                return Err(failed.into());
            }
            pipe.core = connect(pipe.context, fd.into_raw_fd(), null_mut(), 0);
            if pipe.core.is_null() {
                return Err(failed.into());
            }
            Ok(pipe)
        }
    }

    /// SAFETY: hook and selected must stay in place until the pipe is dropped.
    unsafe fn start(
        &mut self,
        name: &CStr,
        target: Target<'_>,
        formats: &[*const u32],
        hook: &mut [usize; 8],
        selected: &Selected,
        failed: &str,
    ) -> Res<()> {
        let l = pipewire()?;
        let stream: unsafe extern "C" fn(Ptr, *const c_char, Ptr) -> Ptr = find(l, "pw_stream_new")?;
        let listen: unsafe extern "C" fn(Ptr, Ptr, *const Events, Ptr) = find(l, "pw_stream_add_listener")?;
        let start: unsafe extern "C" fn(Ptr, i32, u32, u32, *const *const u32, u32) -> i32 =
            find(l, "pw_stream_connect")?;
        let (id, properties) = match target {
            Target::Node(id) => (id, null_mut()),
            Target::Serial(serial) => {
                let properties: unsafe extern "C" fn(*const c_char, ...) -> Ptr = find(l, "pw_properties_new")?;
                let props = properties(
                    c"target.object".as_ptr(),
                    serial.as_ptr(),
                    c"node.dont-fallback".as_ptr(),
                    c"true".as_ptr(),
                    c"node.dont-move".as_ptr(),
                    c"true".as_ptr(),
                    c"media.type".as_ptr(),
                    c"Video".as_ptr(),
                    c"media.category".as_ptr(),
                    c"Capture".as_ptr(),
                    c"media.role".as_ptr(),
                    c"Camera".as_ptr(),
                    std::ptr::null::<c_char>(),
                );
                if props.is_null() {
                    return Err(failed.into());
                }
                (u32::MAX, props)
            }
        };
        self.stream = stream(self.core, name.as_ptr(), properties);
        if self.stream.is_null() {
            return Err(failed.into());
        }
        selected.stream.set(self.stream);
        listen(self.stream, hook.as_mut_ptr().cast(), &EVENTS, (selected as *const Selected).cast_mut().cast());
        // Input, autoconnect, map buffers, never switch to another source.
        if start(self.stream, 0, id, 1 | 4 | 128, formats.as_ptr(), formats.len() as u32) < 0 {
            return Err(failed.into());
        }
        Ok(())
    }

    fn next(&self, ms: i32) -> Res<()> {
        // SAFETY: open entered the loop on this thread.
        let n = unsafe { (self.iterate)(self.main, ms) };
        if n < 0 && n != -libc::EINTR {
            return Err(std::io::Error::from_raw_os_error(-n).to_string());
        }
        Ok(())
    }

    fn running(&self) -> bool {
        // SAFETY: only called after start. No need to borrow the error text.
        unsafe { (self.state)(self.stream, null_mut()) > 0 }
    }

    fn picture<T>(&self, take: impl FnOnce(Option<&Buffer>) -> Res<T>) -> Res<T> {
        // SAFETY: dequeue borrows each buffer from the stream. Return each one
        // once, including if reading or encoding the picture fails.
        unsafe {
            let mut last = (self.dequeue)(self.stream);
            if last.is_null() {
                return take(None);
            }
            loop {
                let next = (self.dequeue)(self.stream);
                if next.is_null() {
                    break;
                }
                (self.queue)(self.stream, last);
                last = next;
            }
            let result = take((*last).as_ref());
            (self.queue)(self.stream, last);
            result
        }
    }
}

enum Target<'a> {
    Node(u32),
    Serial(&'a CStr),
}

impl Buffer {
    fn plane(&self, n: u32) -> Option<&Data> {
        if n >= self.count || self.data.is_null() {
            return None;
        }
        // SAFETY: the dequeued buffer owns count spa_data entries.
        Some(unsafe { &*self.data.add(n as usize) })
    }
}

impl Data {
    fn bytes(&self, failed: &str) -> Res<Option<(&[u8], i32)>> {
        // SAFETY: the dequeued buffer owns its chunk and mapping. The slice
        // stays within the mapping and is borrowed only until requeue.
        unsafe {
            let chunk = self.chunk.as_ref().ok_or(failed)?;
            if chunk.size == 0 || chunk.flags & 3 != 0 {
                return Ok(None);
            }
            if self.data.is_null()
                || !matches!(self.kind, 1 | 2)
                || self.capacity == 0
                || self.capacity as usize > isize::MAX as usize
            {
                return Err(failed.into());
            }
            let offset = chunk.offset % self.capacity;
            let len = chunk.size.min(self.capacity - offset) as usize;
            Ok(Some((std::slice::from_raw_parts(self.data.add(offset as usize), len), chunk.stride)))
        }
    }
}

fn wait(fd: i32, end: &Wake, deadline: Option<Instant>) -> std::io::Result<bool> {
    let mut fds = [watch(fd, false), end.watch()];
    loop {
        let ms = if let Some(deadline) = deadline {
            let time = deadline.saturating_duration_since(Instant::now());
            if time.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            time.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32
        } else {
            -1
        };
        // SAFETY: both descriptors and the poll array live through this call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if fds[1].revents != 0 {
            return Ok(false);
        }
        if n == 0 {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        if fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        return Ok(true);
    }
}

pub fn capture(
    stop: &AtomicBool,
    quality: &std::sync::Mutex<crate::voice::Quality>,
    mut take: impl FnMut(Option<Desktop>) -> Res<()>,
) -> Res<()> {
    pipewire()?;
    let (selected, mut hook) = (Selected::default(), [0usize; 8]);
    let mut portal = portal::Portal::open()?;
    let (fd, node) = portal.choose(stop)?;
    if stop.load(Relaxed) {
        return Ok(());
    }
    let mut pipe = Pipe::open(fd, FAILED)?;
    let formats = [8, 12, 7, 11].map(offer);
    let params = formats.each_ref().map(|p| p.0.as_ptr());
    // SAFETY: the hook and callback data outlive the stream.
    unsafe { pipe.start(c"nyxr screen", Target::Node(node), &params, &mut hook, &selected, FAILED)? };
    let began = Instant::now();
    let mut seen = false;
    let mut due = began;
    while !stop.load(Relaxed) {
        // If a picture arrived a little early, don't wait for another one.
        let wait = due.saturating_duration_since(Instant::now());
        let timeout = if wait.is_zero() { 40 } else { wait.as_micros().div_ceil(1000) as i32 };
        let iterated = pipe.next(timeout);
        if portal.closed()? || stop.load(Relaxed) {
            break;
        }
        if iterated.is_err() || !pipe.running() {
            return Err(FAILED.into());
        }
        let now = Instant::now();
        if now >= due && pipe.picture(|buffer| screen_picture(buffer, selected.format.get(), &mut take))? {
            seen = true;
            due = now + quality.lock().unwrap().interval();
        }
        if !seen && began.elapsed() > Duration::from_secs(10) {
            return Err(FAILED.into());
        }
    }
    Ok(())
}

fn screen_picture(
    buffer: Option<&Buffer>,
    format: Option<Format>,
    take: &mut impl FnMut(Option<Desktop>) -> Res<()>,
) -> Res<bool> {
    if let Some(buffer) = buffer {
        let plane = buffer.plane(0).ok_or(FAILED)?;
        if let Some((data, stride)) = plane.bytes("PipeWire didn't provide a screen in shared memory.")? {
            let Some(Format { size: (w, h), pixel: Pixel::Screen(bgr) }) = format else { return Err(FAILED.into()) };
            take(Some(Desktop { source: (w, h, bgr), stride, data }))?;
            return Ok(true);
        }
    }
    take(None)?;
    Ok(false)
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
        assert_eq!(format_of(&p), Some(Format { size: (1920, 1080), pixel: Pixel::Screen(true) }));
        p[20] = 11;
        assert_eq!(format_of(&p), Some(Format { size: (1920, 1080), pixel: Pixel::Screen(false) }));
        p.splice(18..20, [20, 19, 0, 0, 4, 3]);
        assert_eq!(format_of(&p), Some(Format { size: (1920, 1080), pixel: Pixel::Screen(false) }));
    }
}
