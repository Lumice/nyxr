//! One picture may be in flight. Drop intervening frames without copying them.
use super::{ask, tell, Ask, Told};
use jni::objects::{JByteBuffer, JClass};
use jni::EnvUnowned;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

pub struct CameraFrame<'a> {
    pub size: (i32, i32),
    pub front: bool,
    pub data: &'a mut Vec<u8>,
}

struct Frame {
    size: (i32, i32),
    front: bool,
    data: Vec<u8>,
}

struct Feed {
    id: i32,
    tx: mpsc::Sender<Frame>,
    spare: Option<Vec<u8>>,
}

static FEED: Mutex<Option<Feed>> = Mutex::new(None);
static NEXT: AtomicI32 = AtomicI32::new(1);

pub fn cameras() -> Result<Vec<(String, String)>, String> {
    let data = ask(Ask::Cameras, &[], 0, 0, 0).ok_or("Can't list cameras.")?;
    let list: Vec<_> = String::from_utf8_lossy(&data)
        .lines()
        .filter_map(|line| {
            let (id, name) = line.split_once(' ')?;
            Some((id.into(), name.into()))
        })
        .collect();
    if list.is_empty() {
        return Err("No camera available.".into());
    }
    Ok(list)
}

pub fn camera_allowed() -> bool {
    ask(Ask::CameraPermission, &[], 0, 0, 0).is_some()
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Cameras_allowed(_: EnvUnowned, _: JClass, yes: bool) {
    tell(Told::Camera(yes));
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Cameras_lost(_: EnvUnowned, _: JClass, id: i32) {
    FEED.lock().unwrap().take_if(|f| f.id == id);
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Cameras_image<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    id: i32,
    w: i32,
    h: i32,
    turn: i32,
    front: bool,
    y: JByteBuffer<'a>,
    yp: i32,
    u: JByteBuffer<'a>,
    up: i32,
    v: JByteBuffer<'a>,
    vp: i32,
    step: i32,
) {
    if !(32..=720).contains(&w) || !(32..=720).contains(&h) || (w | h) & 1 != 0 || yp <= 0 || up <= 0 || vp <= 0 {
        return;
    }
    let mut slot = FEED.lock().unwrap();
    let Some(feed) = slot.as_mut().filter(|f| f.id == id) else { return };
    let Some(mut data) = feed.spare.take() else { return };
    let size = if matches!(turn, 90 | 270) { (h, w) } else { (w, h) };
    let (w, h) = (w as usize, h as usize);
    data.resize(w * h * 3 / 2, 0);
    let mut good = false;
    let _ = env
        .with_env(|env| -> jni::errors::Result<()> {
            let mut rest = data.as_mut_slice();
            for (b, pitch, pixel, scale) in [(&y, yp, 1, 1), (&u, up, step, 2), (&v, vp, step, 2)] {
                let ptr = env.get_direct_buffer_address(b)?;
                let len = env.get_direct_buffer_capacity(b)?;
                // SAFETY: ImageReader keeps these direct slices open and read-only until we return.
                let src = unsafe { std::slice::from_raw_parts(ptr, len) };
                let (w, h) = (w / scale, h / scale);
                let (plane, tail) = rest.split_at_mut(w * h);
                if !crate::os::turn::plane(plane, src, (w, h), pitch as usize, pixel as usize, turn) {
                    return Ok(());
                }
                rest = tail;
            }
            good = true;
            Ok(())
        })
        .into_outcome();
    if good {
        let _ = feed.tx.send(Frame { size, front, data });
    } else {
        *slot = None;
    }
}

struct Camera(i32);
impl Drop for Camera {
    fn drop(&mut self) {
        FEED.lock().unwrap().take_if(|f| f.id == self.0);
        ask(Ask::Camera, &[], self.0, 0, 0);
    }
}

pub fn camera(
    device: &str,
    stop: &AtomicBool,
    mut take: impl FnMut(CameraFrame) -> Result<(), String>,
) -> Result<(), String> {
    let id = NEXT.fetch_add(1, Relaxed);
    let (tx, rx) = mpsc::channel();
    *FEED.lock().unwrap() = Some(Feed { id, tx, spare: Some(Vec::new()) });
    let _camera = Camera(id);
    ask(Ask::Camera, device.as_bytes(), id, 1, 0);
    let mut since = Instant::now();
    while !stop.load(Relaxed) {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(mut frame) => {
                if stop.load(Relaxed) {
                    break;
                }
                take(CameraFrame { size: frame.size, front: frame.front, data: &mut frame.data })?;
                if let Some(feed) = FEED.lock().unwrap().as_mut().filter(|f| f.id == id) {
                    feed.spare = Some(frame.data);
                }
                since = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) if since.elapsed() < Duration::from_secs(8) => {}
            _ => return Err("The camera stopped.".into()),
        }
    }
    Ok(())
}
