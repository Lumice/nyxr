//! Camera nodes are visible only on the remote from the Camera portal.
use super::*;
use crate::os::CameraFrame;
use std::cell::RefCell;
use std::ffi::CString;

const MISSING: &str = "No camera found. Connect a camera and try again.";
const LOST: &str = "The camera was disconnected. Reconnect it and try again.";
const REMOTE: &str = "Couldn't connect to the camera through PipeWire.";
const FORMAT: &str = "The camera couldn't send MJPEG, YUY2 or NV12 video in shared memory.";
const STALLED: &str = "The camera stopped sending pictures. Reconnect it and try again.";

pub(crate) fn present() -> Res<()> {
    if !portal::camera_present()? {
        return Err(MISSING.into());
    }
    Ok(())
}

pub(crate) fn discover(end: &Wake) -> Res<Vec<(String, String)>> {
    if !portal::allow_camera(end)? || end.drain() {
        return Ok(vec![]);
    }
    with_cameras(end, MISSING, |_, _, nodes| {
        let mut list: Vec<_> = nodes.cameras.borrow().iter().map(|n| (n.serial.to_string(), n.name.clone())).collect();
        list.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
        let mut start = 0;
        while start < list.len() {
            let count = list[start..].partition_point(|(_, name)| name == &list[start].1);
            if count > 1 {
                for (id, name) in &mut list[start..start + count] {
                    *name = format!("{name} ({id})");
                }
            }
            start += count;
        }
        Ok(list)
    })
    .map(Option::unwrap_or_default)
}

pub(crate) fn camera(
    serial: &str,
    stop: &AtomicBool,
    end: &Wake,
    mut take: impl FnMut(CameraFrame) -> Res<()>,
) -> Res<()> {
    let (mut hook, mut scratch) = ([0usize; 8], vec![]);
    if stop.load(Relaxed) {
        return Ok(());
    }
    let selected = Selected {
        // SAFETY: pw_stream_update_params has this signature in stream.h.
        buffers: Some(unsafe { find(pipewire()?, "pw_stream_update_params")? }),
        ..Default::default()
    };
    with_cameras(end, LOST, |pipe, fd, nodes| {
        let number = serial.parse::<u64>().map_err(|_| LOST)?;
        let id = nodes.cameras.borrow().iter().find(|n| n.serial == number).map(|n| n.id).ok_or(LOST)?;
        let serial = CString::new(serial).map_err(|_| LOST)?;
        let formats = [None, Some(23), Some(4)].map(offer_camera);
        let params = formats.each_ref().map(|p| p.0.as_ptr());
        if stop.load(Relaxed) {
            return Ok(());
        }
        // SAFETY: the hook and selected live past the end of with_cameras.
        unsafe { pipe.start(c"nyxr camera", Target::Serial(&serial), &params, &mut hook, &selected, FORMAT)? };
        let mut deadline = Instant::now() + Duration::from_secs(10);
        let mut seen = false;
        while !stop.load(Relaxed) {
            pipe.next(0).map_err(|_| LOST)?;
            if nodes.broken.get() || !nodes.cameras.borrow().iter().any(|n| n.id == id) {
                return Err(LOST.into());
            }
            if !pipe.running() {
                return Err(if seen { STALLED } else { FORMAT }.into());
            }
            if !stop.load(Relaxed) && pipe.picture(|b| picture(b, selected.format.get(), &mut scratch, &mut take))? {
                deadline = Instant::now() + Duration::from_secs(5);
                seen = true;
            }
            match wait(fd, end, Some(deadline)) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                    return Err(if seen { STALLED } else { FORMAT }.into());
                }
                Err(_) => return Err(LOST.into()),
            }
        }
        Ok(())
    })?;
    Ok(())
}

fn offer_camera(raw: Option<u32>) -> Pod<50> {
    let mut pod = Pod([0; 50]);
    let subtype = if raw.is_some() { 1 } else { 0x20002 };
    let p = &mut pod.0;
    p[..16].copy_from_slice(&[0, 15, 0x40003, 3, 1, 0, 4, 3, 2, 0, 2, 0, 4, 3, subtype, 0]);
    let mut at = 16;
    if let Some(raw) = raw {
        p[at..at + 6].copy_from_slice(&[0x20001, 0, 4, 3, raw, 0]);
        at += 6;
    }
    // Size and frame rate: Range of Rectangle and Fraction.
    p[at..at + 14].copy_from_slice(&[0x20003, 0, 40, 19, 1, 0, 8, 10, 1280, 720, 32, 32, 3840, 2160]);
    p[at + 14..at + 28].copy_from_slice(&[0x20004, 0, 40, 19, 1, 0, 8, 11, 30, 1, 1, 1, 60, 1]);
    p[0] = ((at + 28 - 2) * 4) as u32;
    pod
}

fn picture(
    buffer: Option<&Buffer>,
    format: Option<Format>,
    scratch: &mut Vec<u8>,
    take: &mut impl FnMut(CameraFrame) -> Res<()>,
) -> Res<bool> {
    let Some(buffer) = buffer else { return Ok(false) };
    let Some(Format { size: (w, h), pixel: Pixel::Camera(pixels) }) = format else { return Err(FORMAT.into()) };
    if !(32..=3840).contains(&w) || !(32..=2160).contains(&h) || (w | h) & 1 != 0 {
        return Err(FORMAT.into());
    }
    let Some((data, stride)) = buffer.plane(0).ok_or(FORMAT)?.bytes(FORMAT)? else { return Ok(false) };
    let (data, stride) = if pixels == Pixels::Nv12 && buffer.count > 1 {
        let Some((uv, uv_stride)) = buffer.plane(1).ok_or(FORMAT)?.bytes(FORMAT)? else { return Ok(false) };
        if !join_nv12(scratch, (w as usize, h as usize), (data, stride), (uv, uv_stride)) {
            return Ok(false);
        }
        (&scratch[..], w)
    } else {
        (data, stride)
    };
    take(CameraFrame { size: (w, h), stride, pixels, data })?;
    Ok(true)
}

// The encoder accepts one packed allocation. Some sources send Y and UV in
// separate blocks, with different padding in each.
fn join_nv12(out: &mut Vec<u8>, (w, h): (usize, usize), y: (&[u8], i32), uv: (&[u8], i32)) -> bool {
    out.clear();
    for ((data, stride), rows) in [(y, h), (uv, h / 2)] {
        if stride < w as i32 || (rows - 1) as u64 * stride as u64 + w as u64 > data.len() as u64 {
            return false;
        }
        for row in data.chunks(stride as usize).take(rows) {
            out.extend_from_slice(&row[..w]);
        }
    }
    true
}

struct Camera {
    id: u32,
    serial: u64,
    name: String,
}

#[derive(Default)]
struct Nodes {
    cameras: RefCell<Vec<Camera>>,
    done: Cell<Option<i32>>,
    broken: Cell<bool>,
}

#[repr(C)]
struct CoreEvents {
    version: u32,
    info: usize,
    done: unsafe extern "C" fn(Ptr, u32, i32),
    ping: usize,
    error: unsafe extern "C" fn(Ptr, u32, i32, i32, *const c_char),
    rest: [usize; 5],
}

#[repr(C)]
struct RegistryEvents {
    version: u32,
    global: unsafe extern "C" fn(Ptr, u32, u32, *const c_char, u32, *const Dict),
    removed: unsafe extern "C" fn(Ptr, u32),
}

#[repr(C)]
struct Dict {
    flags: u32,
    count: u32,
    items: *const Item,
}

#[repr(C)]
struct Item {
    key: *const c_char,
    value: *const c_char,
}

static CORE: CoreEvents = CoreEvents { version: 0, info: 0, done, ping: 0, error, rest: [0; 5] };
static REGISTRY: RegistryEvents = RegistryEvents { version: 0, global, removed };

unsafe extern "C" fn done(data: Ptr, id: u32, seq: i32) {
    // SAFETY: the listener and Nodes live until the Pipe drops on this thread.
    if id == 0 {
        (&*data.cast::<Nodes>()).done.set(Some(seq));
    }
}

unsafe extern "C" fn error(data: Ptr, id: u32, _: i32, _: i32, _: *const c_char) {
    // SAFETY: same listener as done. Only a core error ends the connection.
    if id == 0 {
        (&*data.cast::<Nodes>()).broken.set(true);
    }
}

unsafe extern "C" fn global(data: Ptr, id: u32, _: u32, kind: *const c_char, _: u32, props: *const Dict) {
    // SAFETY: PipeWire lends the property's dictionary and strings for this
    // callback. The listener's Nodes lives on the thread that runs the loop.
    if kind.is_null() || CStr::from_ptr(kind) != c"PipeWire:Interface:Node" {
        return;
    }
    let Some(props) = props.as_ref().filter(|p| p.count > 0 && !p.items.is_null()) else { return };
    let items = std::slice::from_raw_parts(props.items, props.count as usize);
    let get = |key| {
        items
            .iter()
            .find(|i| !i.key.is_null() && CStr::from_ptr(i.key) == key)
            .filter(|i| !i.value.is_null())
            .map(|i| CStr::from_ptr(i.value))
    };
    if get(c"media.class") != Some(c"Video/Source") || get(c"media.role").is_some_and(|role| role != c"Camera") {
        return;
    }
    let Some(serial) = get(c"object.serial").and_then(|s| s.to_str().ok()).and_then(|s| s.parse().ok()) else { return };
    let name = get(c"node.description")
        .or_else(|| get(c"node.nick"))
        .or_else(|| get(c"node.name"))
        .unwrap_or(c"Camera")
        .to_string_lossy()
        .into_owned();
    (&*data.cast::<Nodes>()).cameras.borrow_mut().push(Camera { id, serial, name });
}

unsafe extern "C" fn removed(data: Ptr, id: u32) {
    // SAFETY: same listener as global.
    (&*data.cast::<Nodes>()).cameras.borrow_mut().retain(|n| n.id != id);
}

struct Proxy(Ptr, unsafe extern "C" fn(Ptr));
impl Drop for Proxy {
    fn drop(&mut self) {
        // SAFETY: this proxy belongs to the still connected core.
        unsafe { (self.1)(self.0) };
    }
}

fn with_cameras<T>(end: &Wake, empty: &str, run: impl FnOnce(&mut Pipe, i32, &Nodes) -> Res<T>) -> Res<Option<T>> {
    let (nodes, mut core_hook, mut registry_hook) = (Nodes::default(), [0usize; 8], [0usize; 8]);
    let mut pipe = Pipe::open(portal::camera_remote()?, REMOTE)?;
    let l = pipewire()?;
    // SAFETY: signatures from PipeWire headers. The hooks and callback data
    // outlive the proxy and core, which are released before the loop.
    let (fd, seq, _proxy) = unsafe {
        let loop_fd: unsafe extern "C" fn(Ptr) -> i32 = find(l, "pw_loop_get_fd")?;
        let sync: unsafe extern "C" fn(Ptr, u32, i32) -> i32 = find(l, "pw_core_sync")?;
        let registry: unsafe extern "C" fn(Ptr, u32, usize) -> Ptr = find(l, "pw_core_get_registry")?;
        let add_core: unsafe extern "C" fn(Ptr, Ptr, *const CoreEvents, Ptr) -> i32 = find(l, "pw_core_add_listener")?;
        let add_registry: unsafe extern "C" fn(Ptr, Ptr, *const RegistryEvents, Ptr) -> i32 =
            find(l, "pw_registry_add_listener")?;
        let destroy = find(l, "pw_proxy_destroy")?;
        let fd = loop_fd(pipe.main);
        let data = (&raw const nodes).cast_mut().cast();
        if fd < 0 || add_core(pipe.core, core_hook.as_mut_ptr().cast(), &CORE, data) < 0 {
            return Err(REMOTE.into());
        }
        let registry = registry(pipe.core, 3, 0);
        if registry.is_null() {
            return Err(REMOTE.into());
        }
        let proxy = Proxy(registry, destroy);
        if add_registry(registry, registry_hook.as_mut_ptr().cast(), &REGISTRY, data) < 0 {
            return Err(REMOTE.into());
        }
        let seq = sync(pipe.core, 0, 0);
        if seq < 0 {
            return Err(REMOTE.into());
        }
        (fd, seq, proxy)
    };

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        pipe.next(0).map_err(|_| REMOTE)?;
        if nodes.broken.get() {
            return Err(REMOTE.into());
        }
        let synced = nodes.done.get() == Some(seq);
        if synced && !nodes.cameras.borrow().is_empty() {
            break;
        }
        match wait(fd, end, Some(deadline)) {
            Ok(true) => {}
            Ok(false) => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut && synced => return Err(empty.into()),
            Err(_) => return Err(REMOTE.into()),
        }
    }
    run(&mut pipe, fd, &nodes).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_format_offers_and_agreed_formats() {
        for (raw, pixels) in [(None, Pixels::Mjpeg), (Some(23), Pixels::Nv12), (Some(4), Pixels::Yuyv)] {
            let p = offer_camera(raw);
            let end = (p.0[0] / 4) as usize + 2;
            let size = if raw.is_some() { 22 } else { 16 };
            assert_eq!(end, size + 28);
            assert_eq!(p.0[size + 8..size + 14], [1280, 720, 32, 32, 3840, 2160]);
            assert_eq!(p.0[end - 6..end], [30, 1, 1, 1, 60, 1]);
            let mut answer = p.0[..size].to_vec();
            answer.extend([0x20003, 0, 8, 10, 640, 480]);
            assert_eq!(format_of(&answer), Some(Format { size: (640, 480), pixel: Pixel::Camera(pixels) }));
        }
    }

    #[test]
    fn nv12_planes_can_have_different_padding() {
        let mut out = vec![];
        assert!(join_nv12(&mut out, (2, 2), (&[1, 2, 0, 3, 4], 3), (&[5, 6], 4)));
        assert_eq!(out, [1, 2, 3, 4, 5, 6]);
        assert!(!join_nv12(&mut out, (2, 2), (&[1, 2, 0, 3, 4], 3), (&[5], 4)));
    }
}
