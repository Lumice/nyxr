//! Single-plane V4L2 streaming. Read names from sysfs without opening any
//! devices. Only the chosen node is opened, on the encoding thread.
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

const MISSING: &str = "No camera found. Connect a camera and try again.";
const LOST: &str = "The camera was unplugged. Reconnect it and try again.";
const FORMAT: &str = "Choose a camera that supports YUYV, NV12 or MJPEG up to 2160p.";
const IDLE: &str = "This virtual camera is off. Start it in its app first, such as OBS.";
const CAPTURE: u32 = 1;
const MMAP: u32 = 1;

pub fn cameras() -> Result<Vec<(String, String)>, String> {
    let sandboxed = super::flatpak();
    let mut list = vec![];
    if let Ok(entries) = fs::read_dir("/sys/class/video4linux") {
        for entry in entries.flatten() {
            let path = entry.path();
            let id = entry.file_name().to_string_lossy().into_owned();
            // UVC exposes an extra node for metadata.
            if !id.starts_with("video") || fs::read_to_string(path.join("index")).is_ok_and(|s| s.trim() != "0") {
                continue;
            }
            if sandboxed && !Path::new("/dev").join(&id).exists() {
                continue;
            }
            let name = fs::read_to_string(path.join("name")).unwrap_or_default();
            list.push((id.clone(), format!("{} ({id})", name.trim())));
        }
    }
    list.sort();
    if list.is_empty() {
        Err(if sandboxed { "The Flatpak can't see a camera." } else { MISSING }.into())
    } else {
        Ok(list)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Pixels {
    Mjpeg = u32::from_le_bytes(*b"MJPG"),
    Yuyv = u32::from_le_bytes(*b"YUYV"),
    Nv12 = u32::from_le_bytes(*b"NV12"),
}
pub struct CameraFrame<'a> {
    pub size: (i32, i32),
    pub stride: i32,
    pub pixels: Pixels,
    pub data: &'a [u8],
}

#[derive(Clone, Copy)]
struct Mode {
    pixels: Pixels,
    w: u32,
    h: u32,
    fps: u32,
}
impl Mode {
    // Smooth motion first. Many USB cameras only reach 720p30 with JPEG.
    // Anything above 720p is made smaller, so it only counts where nothing else is on offer:
    // virtual cameras have a single size.
    fn score(&self) -> (bool, i64, u32, bool, bool) {
        let area = i64::from(self.w * self.h);
        let area = if self.w <= 1280 && self.h <= 720 { area } else { -area };
        (self.fps >= 20, area, self.fps.min(30), self.pixels != Pixels::Mjpeg, self.pixels == Pixels::Nv12)
    }
}

fn explain(e: io::Error) -> String {
    match e.raw_os_error() {
        Some(libc::EBUSY) => "The camera is busy. Close other apps using it and try again.".into(),
        Some(libc::EACCES | libc::EPERM) => "Camera access was denied. Allow access in your system settings.".into(),
        Some(libc::ENOENT) => MISSING.into(),
        Some(libc::ENODEV | libc::ENXIO | libc::EIO) => LOST.into(),
        _ => format!("Could not use the camera ({e})."),
    }
}

// linux/videodev2.h. These requests contain only u32s except for the
// native alignment of v4l2_format and the timeval and union in v4l2_buffer.
#[repr(C)]
#[derive(Default)]
struct Buffer {
    index: u32,
    kind: u32,
    used: u32,
    flags: u32,
    field: u32,
    timestamp: [libc::c_long; 2],
    timecode: [u32; 4],
    sequence: u32,
    memory: u32,
    offset: usize,
    length: u32,
    reserved: u32,
    request: i32,
}
#[repr(C)]
struct Format {
    kind: u32,
    align: [usize; 0],
    fields: [u32; 50],
}

impl Format {
    fn stride(&self, mode: Mode) -> Result<i32, String> {
        let least = match mode.pixels {
            Pixels::Mjpeg => 0,
            Pixels::Nv12 => mode.w,
            Pixels::Yuyv => mode.w * 2,
        };
        if self.kind != CAPTURE
            || self.fields[..3] != [mode.w, mode.h, mode.pixels as u32]
            || !(least..=i32::MAX as u32).contains(&self.fields[4])
        {
            return Err(FORMAT.into());
        }
        Ok(self.fields[4] as i32)
    }
}

struct Device(File);
impl Device {
    // SAFETY: private to this module. Each call below pairs the request
    // number with its kernel layout. The driver never retains this pointer.
    fn request<T>(&self, n: u32, value: &mut T) -> io::Result<()> {
        let dir = match n {
            0 => 2,
            18 | 19 => 1,
            _ => 3,
        };
        let code = dir << 30 | (size_of::<T>() as u32) << 16 | 0x5600 | n;
        loop {
            if unsafe { libc::ioctl(self.0.as_raw_fd(), code as _, value as *mut T) } >= 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    fn modes(&self) -> Result<Mode, String> {
        let mut modes = vec![];
        for pixels in [Pixels::Nv12, Pixels::Yuyv, Pixels::Mjpeg] {
            for (w, h) in [(1280, 720), (960, 720), (640, 480), (640, 360), (320, 240)] {
                let mut fmt = Format { kind: CAPTURE, align: [], fields: [0; 50] };
                fmt.fields[..3].copy_from_slice(&[w, h, pixels as u32]);
                match self.request(64, &mut fmt) {
                    Err(e) if e.raw_os_error() == Some(libc::EINVAL) => continue,
                    Err(e) => return Err(explain(e)),
                    _ => {}
                }
                let [w, h, kind, ..] = fmt.fields;
                if kind != pixels as u32 || !(32..=3840).contains(&w) || !(32..=2160).contains(&h) || (w | h) & 1 != 0 {
                    continue;
                }
                // Discrete frame intervals need not be fastest first.
                let mut fps = 0;
                for i in 0..64 {
                    let mut rate = [0u32; 13];
                    rate[..4].copy_from_slice(&[i, kind, w, h]);
                    if self.request(75, &mut rate).is_err() {
                        break;
                    }
                    fps = fps.max(rate[6] / rate[5].max(1));
                    if fps >= 30 || rate[4] != 1 {
                        break;
                    }
                }
                if fps == 0 {
                    fps = 30;
                }
                modes.push(Mode { pixels, w, h, fps });
            }
        }
        modes.into_iter().max_by_key(Mode::score).ok_or_else(|| FORMAT.into())
    }

    fn map(&self, index: u32) -> Result<Mapping, String> {
        let mut b = Buffer { index, kind: CAPTURE, memory: MMAP, ..Buffer::default() };
        self.request(9, &mut b).map_err(explain)?;
        let len = b.length as usize;
        if !(1..=16 * 1024 * 1024).contains(&len) {
            return Err(FORMAT.into());
        }
        // SAFETY: QUERYBUF supplied this length and offset for this fd.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                self.0.as_raw_fd(),
                b.offset as _,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(explain(io::Error::last_os_error()));
        }
        let mapping = Mapping { ptr, len };
        self.request(15, &mut b).map_err(explain)?;
        Ok(mapping)
    }
}

struct Mapping {
    ptr: *mut libc::c_void,
    len: usize,
}
impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: we own exactly one successful mapping.
        unsafe {
            libc::munmap(self.ptr, self.len);
        }
    }
}

pub fn camera(
    id: &str,
    stop: &AtomicBool,
    mut take: impl FnMut(CameraFrame) -> Result<(), String>,
) -> Result<(), String> {
    if stop.load(Relaxed) {
        return Ok(());
    }
    if !id.strip_prefix("video").is_some_and(|s| s.parse::<u32>().is_ok()) {
        return Err(MISSING.into());
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(format!("/dev/{id}"))
        .map_err(explain)?;
    let dev = Device(file);
    let mut caps = [0u32; 26];
    dev.request(0, &mut caps).map_err(explain)?;
    // QUERYCAP reports the whole device and, on newer drivers, this node.
    let flags = if caps[21] & 0x80000000 != 0 { caps[22] } else { caps[21] };
    // A loopback device only takes pictures (VIDEO_OUTPUT) until something sends some.
    if flags & 3 == 2 {
        return Err(IDLE.into());
    }
    // VIDEO_CAPTURE and STREAMING.
    if flags & 0x04000001 != 0x04000001 {
        return Err(FORMAT.into());
    }
    let mode @ Mode { w, h, pixels, .. } = dev.modes()?;
    let mut fmt = Format { kind: CAPTURE, align: [], fields: [0; 50] };
    fmt.fields[..3].copy_from_slice(&[w, h, pixels as u32]);
    dev.request(5, &mut fmt).map_err(explain)?;
    let stride = fmt.stride(mode)?;
    let mut rate = [0u32; 51];
    rate[0] = CAPTURE;
    rate[3..5].copy_from_slice(&[1, 30]);
    // Some drivers support only one rate. Also limit by time below.
    let _ = dev.request(22, &mut rate);
    let mut req = [3, CAPTURE, MMAP, 0, 0];
    dev.request(8, &mut req).map_err(explain)?;
    if !(1..=8).contains(&req[0]) {
        return Err(FORMAT.into());
    }
    let maps = (0..req[0]).map(|i| dev.map(i)).collect::<Result<Vec<_>, _>>()?;
    if stop.load(Relaxed) {
        return Ok(());
    }
    dev.request(18, &mut 1u32).map_err(explain)?;
    let mut last = Instant::now();
    let mut next = last;
    let mut fd = libc::pollfd { fd: dev.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    while !stop.load(Relaxed) {
        if last.elapsed() > Duration::from_secs(5) {
            return Err("The camera stopped responding. Reconnect it and try again.".into());
        }
        // SAFETY: one live fd, one pollfd. A short wait bounds the time to stop.
        match unsafe { libc::poll(&mut fd, 1, 30) } {
            -1 => {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(explain(e));
            }
            0 => continue,
            _ if fd.revents & libc::POLLIN == 0 => return Err(LOST.into()),
            _ => {}
        }
        let mut b = Buffer { kind: CAPTURE, memory: MMAP, ..Buffer::default() };
        if let Err(e) = dev.request(17, &mut b) {
            if e.kind() == io::ErrorKind::WouldBlock {
                continue;
            }
            return Err(explain(e));
        }
        let map = maps.get(b.index as usize).filter(|m| b.used as usize <= m.len).ok_or(FORMAT)?;
        let now = Instant::now();
        if b.flags & 0x40 == 0 && b.used > 0 && now >= next {
            // SAFETY: DQBUF transferred the buffer to us. The slice cannot
            // escape take, and QBUF returns it only after the call.
            let data = unsafe { std::slice::from_raw_parts(map.ptr.cast(), b.used as usize) };
            take(CameraFrame { size: (w as i32, h as i32), stride, pixels, data })?;
            last = now;
            next = (next + Duration::from_secs_f64(1.0 / 30.0)).max(now);
        }
        dev.request(15, &mut b).map_err(explain)?;
    }
    let _ = dev.request(19, &mut 1u32);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v4l2_layouts() {
        if usize::BITS == 64 {
            assert_eq!(size_of::<Buffer>(), 88);
            assert_eq!(std::mem::offset_of!(Buffer, offset), 64);
            assert_eq!(size_of::<Format>(), 208);
        }
    }
    #[test]
    fn only_accept_the_negotiated_single_plane_format() {
        let mode = Mode { pixels: Pixels::Yuyv, w: 640, h: 480, fps: 30 };
        let mut fmt = Format { kind: CAPTURE, align: [], fields: [0; 50] };
        fmt.fields[..5].copy_from_slice(&[640, 480, Pixels::Yuyv as u32, 1, 1281]);
        assert_eq!(fmt.stride(mode).unwrap(), 1281);
        assert!(fmt.stride(Mode { w: 320, ..mode }).is_err());
        assert!(fmt.stride(Mode { pixels: Pixels::Nv12, ..mode }).is_err());
        fmt.kind = 9; // VIDEO_CAPTURE_MPLANE has a different layout.
        assert!(fmt.stride(mode).is_err());
        fmt.kind = CAPTURE;
        fmt.fields[4] = 1279;
        assert!(fmt.stride(mode).is_err());
        fmt.fields[2] = Pixels::Mjpeg as u32;
        fmt.fields[4] = 0;
        assert_eq!(fmt.stride(Mode { pixels: Pixels::Mjpeg, ..mode }).unwrap(), 0);
    }

    #[test]
    fn prefer_smooth_raw_video_when_possible() {
        let mode = |pixels, fps| Mode { pixels, w: 1280, h: 720, fps }.score();
        assert!(mode(Pixels::Mjpeg, 30) > mode(Pixels::Yuyv, 5));
        assert!(mode(Pixels::Nv12, 30) > mode(Pixels::Yuyv, 30));
        assert!(mode(Pixels::Yuyv, 30) > mode(Pixels::Mjpeg, 30));
        let sized = |w, h| Mode { pixels: Pixels::Yuyv, w, h, fps: 30 }.score();
        assert!(sized(640, 480) > sized(1920, 1080));
        assert!(sized(1920, 1080) > sized(2560, 1440));
    }
}
