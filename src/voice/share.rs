//! Sending a screen or camera. Capture and encoding run together, away from sound.
//! The call takes one packed frame at a time. While it has one waiting we
//! skip new pictures before encoding, so no reference frame goes missing.

use super::{fastrand, video::encode::Encoder, wire, Codec, MediaTime, News, Run, Session, Wake};
use crate::os::{capture, Desktop};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

/// So many spoilt pictures in a row, about two seconds, and the camera is of no use.
#[cfg(any(windows, target_os = "linux"))]
const SPOILT: u32 = 60;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Feed {
    Screen,
    Camera,
}
impl Feed {
    pub fn name(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Camera => "camera",
        }
    }
    pub fn news(self, no: u64, on: bool) -> News {
        match self {
            Self::Screen => News::Sharing(no, on),
            Self::Camera => News::Camera(no, on),
        }
    }
}
pub(super) struct Request {
    pub camera: Option<(String, Arc<super::Screen>)>,
    pub no: u64,
    #[cfg(windows)]
    pub picker: Result<Option<crate::os::Picker>, String>,
}

#[derive(Default)]
struct Slot {
    stop: Arc<AtomicBool>,
    whole: AtomicBool,
    frame: Mutex<Option<Frame>>,
    ended: Mutex<Option<String>>,
}

struct Frame {
    size: (i32, i32),
    time: MediaTime,
    data: Vec<u8>,
}

pub(super) struct Share {
    pub feed: Feed,
    pub mid: Option<super::Mid>,
    no: u64,
    slot: Arc<Slot>,
    pub cid: String,
    pub sid: String,
    asked: Option<Instant>,
    live: bool,
    tell: Arc<dyn Fn(News) + Send + Sync>,
}

impl Drop for Share {
    fn drop(&mut self) {
        self.slot.stop.store(true, Relaxed);
        (self.tell)(self.feed.news(self.no, false));
    }
}

impl Slot {
    #[cfg(any(windows, target_os = "linux"))]
    fn camera(
        &self,
        wake: &Wake,
        device: &str,
        preview: Arc<super::Screen>,
        tell: &dyn Fn(News),
    ) -> Result<(), String> {
        let began = Instant::now();
        let mut refresh = began;
        let mut encoder = None;
        let mut bad = 0;
        let take = |pic: crate::os::CameraFrame| {
            if self.stop.load(Relaxed) || self.frame.lock().unwrap().is_some() {
                return Ok(());
            }
            if encoder.is_none() {
                encoder = Some(Encoder::camera(pic.size)?);
            }
            let e = encoder.as_mut().unwrap();
            // Many cameras begin with half a picture, or lose part of one now and then.
            if let Err(why) = e.convert(pic) {
                bad += 1;
                return if bad < SPOILT { Ok(()) } else { Err(why) };
            }
            bad = 0;
            if !preview.asleep.load(Relaxed) && !preview.fresh() {
                e.mirror(&mut preview.pic.lock().unwrap());
                if preview.preview() {
                    tell(News::Picture);
                }
            }
            let now = Instant::now();
            let whole = self.whole.swap(false, Relaxed) || now >= refresh;
            if whole {
                refresh = now + Duration::from_secs(2);
            }
            let data = e.pack(whole)?;
            if !data.is_empty() {
                let time = MediaTime::from_90khz((now.duration_since(began).as_micros() * 9 / 100) as u64);
                *self.frame.lock().unwrap() = Some(Frame { size: e.size, time, data });
                wake.ring();
            }
            Ok(())
        };
        #[cfg(test)]
        if cfg!(test) {
            return generated_camera(&self.stop, take);
        }
        crate::os::camera(device, &self.stop, take)
    }

    fn run(&self, wake: &Wake, request: Request, tell: &dyn Fn(News)) -> Result<(), String> {
        if let Some((device, preview)) = request.camera {
            #[cfg(any(windows, target_os = "linux"))]
            return self.camera(wake, &device, preview, tell);
            #[cfg(not(any(windows, target_os = "linux")))]
            {
                let _ = (device, preview, tell);
                return Err(crate::os::NO_CAMERA.into());
            }
        }
        let began = Instant::now();
        let mut encoder: Option<Encoder> = None;
        let mut last: Option<Instant> = None;
        let mut refresh = began;
        let take = |pic: Option<Desktop>| {
            if self.stop.load(Relaxed) || self.frame.lock().unwrap().is_some() {
                return Ok(());
            }
            let now = Instant::now();
            // A new viewer may miss the first picture and its request for
            // another. Bound the wait even on a still desktop.
            let whole = now >= refresh || self.whole.load(Relaxed);
            if let Some(pic) = pic {
                if encoder.as_ref().is_none_or(|e| e.source != pic.source) {
                    drop(encoder.take());
                    encoder = Some(Encoder::new(pic.source)?);
                }
                encoder.as_mut().unwrap().picture(pic.data, pic.stride)?;
            } else if !whole && last.is_none_or(|t| now - t < Duration::from_secs(1)) {
                // A still screen needs the occasional packet, and a fresh whole
                // picture when somebody starts watching.
                return Ok(());
            }
            let Some(e) = &mut encoder else { return Ok(()) };
            if whole {
                self.whole.store(false, Relaxed);
                refresh = now + Duration::from_secs(2);
            }
            let data = e.pack(whole)?;
            if self.stop.load(Relaxed) || data.is_empty() {
                return Ok(());
            }
            let time = MediaTime::from_90khz((now.duration_since(began).as_micros() * 9 / 100) as u64);
            *self.frame.lock().unwrap() = Some(Frame { size: e.size, time, data });
            last = Some(now);
            wake.ring();
            Ok(())
        };
        #[cfg(test)]
        if cfg!(test) {
            return generated(&self.stop, take);
        }
        #[cfg(windows)]
        return capture(request.picker?.ok_or("Choose a screen first.")?, &self.stop, take);
        #[cfg(not(windows))]
        capture(&self.stop, take)
    }
}

impl Run {
    pub(super) fn share(&self, s: &mut Session, feed: Feed, request: Option<Request>) -> Result<(), String> {
        if let Some(old) = s.shares[feed as usize].take() {
            if !old.sid.is_empty() {
                s.out.push(wire::mute(&old.sid, true));
            }
            let mid = old.mid;
            drop(old);
            if let Some(mid) = mid {
                s.retired.push(mid);
                s.greet(Duration::ZERO);
                self.offer(s)?;
            }
        }
        let Some(request) = request else { return Ok(()) };
        let no = request.no;
        if !s.live || !s.allowed[feed as usize] {
            (self.tell)(feed.news(no, false));
            (self.tell)(News::Trouble(format!("You can't share a {} in this call.", feed.name())));
            return Ok(());
        }
        let slot = Arc::new(Slot::default());
        let worker = slot.clone();
        let wake = self.nudge.again();
        let tell = self.tell.clone();
        let start = wake.and_then(|wake| {
            std::thread::Builder::new().name("sharing".into()).stack_size(crate::os::STACK).spawn(move || {
                let result = worker.run(&wake, request, &*tell);
                *worker.ended.lock().unwrap() = Some(result.err().unwrap_or_default());
                wake.ring();
                crate::give_back_memory();
            })
        });
        if let Err(e) = start {
            (self.tell)(feed.news(no, false));
            (self.tell)(News::Trouble(format!("Can't start the {}: {e}", feed.name())));
            return Ok(());
        }
        s.shares[feed as usize] = Some(Share {
            feed,
            mid: None,
            no,
            slot,
            tell: self.tell.clone(),
            cid: format!("{}-{:016x}", feed.name(), fastrand()),
            sid: String::new(),
            asked: None,
            live: false,
        });
        Ok(())
    }

    pub(super) fn publish(&self, s: &mut Session, feed: Feed) -> Result<(), String> {
        let Some(share) = &mut s.shares[feed as usize] else { return Ok(()) };
        let ended = share.slot.ended.lock().unwrap().take();
        let late = !share.live && share.asked.is_some_and(|t| t.elapsed() > super::PATIENCE);
        if !s.allowed[feed as usize] || late || ended.is_some() || share.slot.stop.load(Relaxed) {
            let why = if !s.allowed[feed as usize] {
                format!("You can no longer share a {} here.", feed.name())
            } else if late {
                format!("The voice server didn't accept the {}.", feed.name())
            } else {
                ended.unwrap_or_default()
            };
            if !why.is_empty() {
                (self.tell)(News::Trouble(why));
            }
            return self.share(s, feed, None);
        }
        if share.asked.is_none() {
            if let Some(f) = share.slot.frame.lock().unwrap().as_ref() {
                s.out.push(wire::add_video(feed == Feed::Camera, &share.cid, f.size, s.secret.is_some()));
                share.asked = Some(Instant::now());
            }
            return Ok(());
        }
        let Some(mid) = share.mid.filter(|_| s.up.up && s.pending.is_none() && !share.sid.is_empty()) else {
            return Ok(());
        };
        let Some(frame) = share.slot.frame.lock().unwrap().take() else { return Ok(()) };
        let Some(writer) = s.up.rtc.writer(mid) else { return Ok(()) };
        let Some(pt) = writer.payload_params().find(|p| p.spec().codec == Codec::Vp8).map(|p| p.pt()) else {
            (self.tell)(News::Trouble("The voice server doesn't accept VP8.".into()));
            return self.share(s, feed, None);
        };
        let data = match &s.secret {
            None => frame.data,
            Some(k) => k.seal_vp8(&frame.data).ok_or("could not encrypt video")?,
        };
        if writer.write(pt, Instant::now(), frame.time, data).is_err() {
            (self.tell)(News::Trouble(format!("Could not send the {}.", feed.name())));
            return self.share(s, feed, None);
        }
        s.up.pump()?;
        if !share.live {
            share.live = true;
            (self.tell)(feed.news(share.no, true));
            s.greet(Duration::ZERO);
        }
        Ok(())
    }
}

impl Share {
    pub fn whole(&self) {
        self.slot.whole.store(true, Relaxed);
    }
}

/// A moving white bar on a red desktop. Unit test builds never open the picker.
#[cfg(test)]
fn generated(stop: &AtomicBool, mut take: impl FnMut(Option<Desktop>) -> Result<(), String>) -> Result<(), String> {
    let mut pixels = [40, 40, 200, 255].repeat(1920 * 1080);
    let mut x = 0;
    while !stop.load(Relaxed) {
        let now = Instant::now();
        for row in pixels.as_chunks_mut::<7680>().0.iter_mut().skip(320).take(100) {
            for pixel in row[x..x + 256].as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(&[40, 40, 200, 255]);
            }
            let next = (x + 48) % (1856 * 4);
            row[next..next + 256].fill(255);
        }
        x = (x + 48) % (1856 * 4);
        take(Some(Desktop { source: (1920, 1080, true), stride: 1920 * 4, data: &pixels }))?;
        std::thread::sleep(Duration::from_secs_f64(1.0 / 30.0).saturating_sub(now.elapsed()));
    }
    Ok(())
}

#[cfg(all(test, any(windows, target_os = "linux")))]
fn generated_camera(
    stop: &AtomicBool,
    mut take: impl FnMut(crate::os::CameraFrame) -> Result<(), String>,
) -> Result<(), String> {
    use crate::os::{CameraFrame, Pixels};
    let mut data = [100, 90, 100, 200].repeat(640 * 720);
    let mut x = 0;
    while !stop.load(Relaxed) {
        let now = Instant::now();
        for row in data.as_chunks_mut::<2560>().0.iter_mut().skip(320).take(100) {
            for pixel in row[x..x + 128].as_chunks_mut::<2>().0 {
                pixel[0] = 100;
            }
            for pixel in row[x + 16..x + 144].as_chunks_mut::<2>().0 {
                pixel[0] = 235;
            }
        }
        x = (x + 16) % 2304;
        if x % 256 == 16 {
            // As cameras do, also with the very first.
            take(CameraFrame { size: (1280, 720), stride: 2560, pixels: Pixels::Yuyv, data: &data[..999] })?;
        }
        take(CameraFrame { size: (1280, 720), stride: 2560, pixels: Pixels::Yuyv, data: &data })?;
        std::thread::sleep(Duration::from_secs_f64(1.0 / 30.0).saturating_sub(now.elapsed()));
    }
    Ok(())
}
