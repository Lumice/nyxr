//! Sending a screen. Capture and encoding run together, away from sound.
//! The call takes one packed frame at a time. While it has one waiting we
//! skip new pictures before encoding, so no reference frame goes missing.

use super::{fastrand, video::encode::Encoder, wire, Codec, MediaTime, News, Run, Session, Wake};
use crate::os::{capture, Desktop};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

pub(super) struct Request {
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
        (self.tell)(News::Sharing(self.no, false));
    }
}

impl Slot {
    fn run(&self, wake: &Wake, _request: Request) -> Result<(), String> {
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
        return capture(_request.picker?.ok_or("Choose a screen first.")?, &self.stop, take);
        #[cfg(not(windows))]
        capture(&self.stop, take)
    }
}

impl Run {
    pub(super) fn share(&self, s: &mut Session, request: Option<Request>) -> Result<(), String> {
        if let Some(old) = s.share.take() {
            if !old.sid.is_empty() {
                s.out.push(wire::mute(&old.sid, true));
            }
            drop(old);
            if let Some(mid) = s.video.take() {
                s.retired = Some(mid);
                s.greet(Duration::ZERO);
                self.offer(s)?;
            }
        }
        let Some(request) = request else { return Ok(()) };
        let no = request.no;
        if !s.live || !s.can_share {
            (self.tell)(News::Sharing(no, false));
            (self.tell)(News::Trouble("You can't share a screen in this call.".into()));
            return Ok(());
        }
        let slot = Arc::new(Slot::default());
        let worker = slot.clone();
        let wake = self.nudge.again();
        let start = wake.and_then(|wake| {
            std::thread::Builder::new().name("sharing".into()).stack_size(crate::os::STACK).spawn(move || {
                let result = worker.run(&wake, request);
                *worker.ended.lock().unwrap() = Some(result.err().unwrap_or_default());
                wake.ring();
                crate::give_back_memory();
            })
        });
        if let Err(e) = start {
            (self.tell)(News::Sharing(no, false));
            (self.tell)(News::Trouble(format!("Can't start screen sharing: {e}")));
            return Ok(());
        }
        s.share = Some(Share {
            no,
            slot,
            tell: self.tell.clone(),
            cid: format!("screen-{:016x}", fastrand()),
            sid: String::new(),
            asked: None,
            live: false,
        });
        Ok(())
    }

    pub(super) fn publish(&self, s: &mut Session) -> Result<(), String> {
        let Some(share) = &mut s.share else { return Ok(()) };
        let ended = share.slot.ended.lock().unwrap().take();
        let late = !share.live && share.asked.is_some_and(|t| t.elapsed() > super::PATIENCE);
        if !s.can_share || late || ended.is_some() || share.slot.stop.load(Relaxed) {
            let why = if !s.can_share {
                "You can no longer share a screen here.".into()
            } else if late {
                "The voice server didn't accept the screen.".into()
            } else {
                ended.unwrap_or_default()
            };
            if !why.is_empty() {
                (self.tell)(News::Trouble(why));
            }
            return self.share(s, None);
        }
        if share.asked.is_none() {
            if let Some(f) = share.slot.frame.lock().unwrap().as_ref() {
                s.out.push(wire::add_screen(&share.cid, f.size, s.secret.is_some()));
                share.asked = Some(Instant::now());
            }
            return Ok(());
        }
        let Some(mid) = s.video.filter(|_| s.up.up && s.pending.is_none() && !share.sid.is_empty()) else {
            return Ok(());
        };
        let Some(frame) = share.slot.frame.lock().unwrap().take() else { return Ok(()) };
        let Some(writer) = s.up.rtc.writer(mid) else { return Ok(()) };
        let Some(pt) = writer.payload_params().find(|p| p.spec().codec == Codec::Vp8).map(|p| p.pt()) else {
            (self.tell)(News::Trouble("The voice server doesn't accept VP8.".into()));
            return self.share(s, None);
        };
        let data = match &s.secret {
            None => frame.data,
            Some(k) => k.seal_vp8(&frame.data).ok_or("could not encrypt the screen")?,
        };
        if writer.write(pt, Instant::now(), frame.time, data).is_err() {
            (self.tell)(News::Trouble("Could not send the screen.".into()));
            return self.share(s, None);
        }
        s.up.pump()?;
        if !share.live {
            share.live = true;
            (self.tell)(News::Sharing(share.no, true));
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
