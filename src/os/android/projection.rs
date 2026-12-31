//! A single reusable screenshot. The encoder never holds a buffer from the display.
use super::{ask, Ask};
use crate::os::Desktop;
use crate::voice::Quality;
use jni::objects::{JByteBuffer, JClass};
use jni::EnvUnowned;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

struct Frame {
    size: (i32, i32),
    stride: i32,
    data: Vec<u8>,
}
struct Feed {
    id: i32,
    tx: mpsc::Sender<Result<Option<Frame>, String>>,
    spare: Option<Vec<u8>>,
    due: Instant,
}

static FEED: Mutex<Option<Feed>> = Mutex::new(None);
static NEXT: AtomicI32 = AtomicI32::new(1);

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Projection_ended(_: EnvUnowned, _: JClass, id: i32, failed: bool) {
    if let Some(feed) = FEED.lock().unwrap().take_if(|f| f.id == id) {
        let _ = feed.tx.send(if failed { Err("Can't share the screen.".into()) } else { Ok(None) });
    }
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Projection_frame<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    id: i32,
    bytes: JByteBuffer<'a>,
    w: i32,
    h: i32,
    stride: i32,
) {
    if !(2..=1280).contains(&w) || !(2..=720).contains(&h) || !(4 * w..=16384).contains(&stride) {
        return;
    }
    let mut slot = FEED.lock().unwrap();
    let Some(feed) = slot.as_mut().filter(|f| f.id == id && f.due <= Instant::now()) else { return };
    let Some(mut data) = feed.spare.take() else { return };
    let len = ((h - 1) * stride + 4 * w) as usize;
    data.clear();
    let _ = env
        .with_env(|env| -> jni::errors::Result<()> {
            let ptr = env.get_direct_buffer_address(&bytes)?;
            if env.get_direct_buffer_capacity(&bytes)? >= len {
                // SAFETY: the Java callback holds the image open until this copy is done.
                data.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
            }
            Ok(())
        })
        .into_outcome();
    if data.is_empty() {
        *slot = None;
        return;
    }
    let _ = feed.tx.send(Ok(Some(Frame { size: (w, h), stride, data })));
}

struct Share(i32);
impl Drop for Share {
    fn drop(&mut self) {
        FEED.lock().unwrap().take_if(|f| f.id == self.0);
        ask(Ask::Project, &[], self.0, 0, 0);
    }
}

pub fn capture(
    stop: &AtomicBool,
    quality: &Mutex<Quality>,
    mut take: impl FnMut(Option<Desktop>) -> Result<(), String>,
) -> Result<(), String> {
    let id = NEXT.fetch_add(1, Relaxed);
    let (tx, rx) = mpsc::channel();
    *FEED.lock().unwrap() = Some(Feed { id, tx, spare: Some(vec![]), due: Instant::now() });
    let _share = Share(id);
    ask(Ask::Project, &[], id, 1, 0);
    while !stop.load(Relaxed) {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(msg) => {
                let Some(frame) = msg? else {
                    break;
                };
                if stop.load(Relaxed) {
                    break;
                }
                let due = Instant::now() + quality.lock().unwrap().interval();
                take(Some(Desktop {
                    source: (frame.size.0, frame.size.1, false),
                    stride: frame.stride,
                    data: &frame.data,
                }))?;
                if let Some(feed) = FEED.lock().unwrap().as_mut().filter(|f| f.id == id) {
                    feed.due = due;
                    feed.spare = Some(frame.data);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => take(None)?,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}
