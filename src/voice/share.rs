//! Sending a screen, its sound or a camera. Each has its own capture and encoder.
//! The call takes one packed frame at a time. While it has one waiting we
//! skip new pictures before encoding, so no reference frame goes missing.

use super::{fastrand, video::encode::Encoder, video::Own, wire, Codec, MediaTime, News, Run, Session, Wake};
use crate::os::{capture, Desktop};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

/// So many spoilt pictures in a row, about two seconds, and the camera is of no use.
#[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "android"))]
const SPOILT: u32 = 60;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Feed {
    Screen,
    Camera,
    Sound,
}
impl Feed {
    pub fn name(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Camera => "camera",
            Self::Sound => "screen sound",
        }
    }
    pub fn news(self, no: u64, on: bool) -> News {
        match self {
            Self::Screen => News::Sharing(no, on),
            Self::Camera => News::Camera(no, on),
            Self::Sound => News::ScreenSound(no, on),
        }
    }
}
pub(super) struct Request {
    pub camera: Option<(String, Arc<super::Screen>)>,
    /// Where the window shows the screen that is shared.
    pub own: Option<Arc<super::Screen>>,
    pub no: u64,
    pub with_sound: bool,
    #[cfg(windows)]
    pub picker: Result<Option<crate::os::Picker>, String>,
}

#[derive(Default)]
struct Slot {
    // Both outputs belong to the same picker selection. Never reuse it across calls.
    #[cfg(target_os = "macos")]
    audio: Option<Arc<crate::os::ScreenAudio>>,
    stop: Arc<AtomicBool>,
    #[cfg(target_os = "linux")]
    camera_stop: Option<Wake>,
    whole: AtomicBool,
    quality: Arc<Mutex<super::Quality>>,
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
    with_sound: bool,
    tell: Arc<dyn Fn(News) + Send + Sync>,
}

impl Drop for Share {
    fn drop(&mut self) {
        self.stop();
        (self.tell)(self.feed.news(self.no, false));
    }
}

impl Slot {
    fn sound(&self, wake: &Wake, opus: super::Opus) -> Result<(), String> {
        let mut encoder = opus.stereo()?;
        let mut samples = 0;
        let take = |pcm: &[f32; 1920]| {
            let time = MediaTime::new(samples, str0m::media::Frequency::FORTY_EIGHT_KHZ);
            samples += 960;
            let data = encoder.encode(pcm).ok_or("Could not encode the screen sound.")?;
            *self.frame.lock().unwrap() = Some(Frame { size: (0, 0), time, data });
            wake.ring();
            Ok(())
        };
        #[cfg(test)]
        if cfg!(test) {
            return tones(&self.stop, take);
        }
        #[cfg(target_os = "macos")]
        return self.audio.as_ref().ok_or("Share a screen first.")?.run(&self.stop, take);
        #[cfg(not(target_os = "macos"))]
        crate::os::screen_sound(&self.stop, take)
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "android"))]
    fn camera(
        &self,
        wake: &Wake,
        device: &str,
        preview: Arc<super::Screen>,
        tell: &dyn Fn(News),
        #[cfg(target_os = "linux")] end: Option<&Wake>,
    ) -> Result<(), String> {
        let began = Instant::now();
        let mut refresh = began;
        let mut encoder = None;
        let mut bad = 0;
        let mut preview_buf = Arc::default();
        let take = |pic: crate::os::CameraFrame| {
            if self.stop.load(Relaxed) || self.frame.lock().unwrap().is_some() {
                return Ok(());
            }
            #[cfg(target_os = "android")]
            if encoder.as_ref().is_some_and(|e: &Encoder| e.size != pic.size) {
                encoder = None;
                refresh = Instant::now();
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
                e.mirror(Arc::make_mut(&mut preview_buf));
                std::mem::swap(&mut *preview.pic.lock().unwrap(), &mut preview_buf);
                if preview.preview() {
                    tell(News::Picture);
                }
            } else if preview.asleep.load(Relaxed) {
                preview_buf = Arc::default();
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
        #[cfg(target_os = "linux")]
        if let Some(end) = end {
            return crate::os::portal_camera(device, &self.stop, end, take);
        }
        crate::os::camera(device, &self.stop, take)
    }

    fn run(
        &self,
        wake: &Wake,
        request: Request,
        tell: &dyn Fn(News),
        #[cfg(target_os = "linux")] end: Option<&Wake>,
    ) -> Result<(), String> {
        if let Some((device, preview)) = request.camera {
            #[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "android"))]
            return self.camera(
                wake,
                &device,
                preview,
                tell,
                #[cfg(target_os = "linux")]
                end,
            );
            #[cfg(not(any(windows, target_os = "linux", target_os = "macos", target_os = "android")))]
            {
                let _ = (device, preview, tell);
                return Err(crate::os::NO_CAMERA.into());
            }
        }
        let began = Instant::now();
        let mut encoder: Option<Encoder> = None;
        let mut last: Option<Instant> = None;
        let mut refresh = began;
        let mut own = request.own.map(Own::new);
        let mut active = None;
        let take = |pic: Option<Desktop>| {
            if self.stop.load(Relaxed) || self.frame.lock().unwrap().is_some() {
                return Ok(());
            }
            let now = Instant::now();
            // A new viewer may miss the first picture and its request for
            // another. Bound the wait even on a still desktop.
            let whole = now >= refresh || self.whole.load(Relaxed);
            let still = pic.is_none();
            if let Some(pic) = pic {
                let quality = *self.quality.lock().unwrap();
                if active != Some(quality) || encoder.as_ref().is_none_or(|e| e.source != pic.source) {
                    drop(encoder.take());
                    encoder = Some(Encoder::new(pic.source, quality)?);
                    active = Some(quality);
                }
                encoder.as_mut().unwrap().picture(pic.data, pic.stride)?;
            }
            let Some(e) = &mut encoder else { return Ok(()) };
            if let Some(own) = &mut own {
                own.stale |= !still;
                if own.show(|p| e.small(p)) {
                    tell(News::Preview);
                }
            }
            if still && !whole && last.is_none_or(|t| now - t < Duration::from_secs(1)) {
                // A still screen needs the occasional packet, and a fresh whole
                // picture when somebody starts watching.
                return Ok(());
            }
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
            return generated(&self.stop, &self.quality, take);
        }
        #[cfg(windows)]
        return capture(request.picker?.ok_or("Choose a screen first.")?, &self.stop, &self.quality, take);
        #[cfg(target_os = "macos")]
        return capture(&self.stop, &self.quality, self.audio.clone(), take);
        #[cfg(not(any(windows, target_os = "macos")))]
        capture(&self.stop, &self.quality, take)
    }
}

impl Session {
    fn retire(&mut self, feed: Feed) {
        if let Some(old) = self.shares[feed as usize].take() {
            if !old.sid.is_empty() {
                self.out.push(wire::mute(&old.sid, true));
            }
            if let Some(mid) = old.mid {
                self.retired.push(mid);
                self.greet(Duration::ZERO);
            }
        }
    }
}

impl Run {
    pub(super) fn share(&self, s: &mut Session, feed: Feed, request: Option<Request>) -> Result<(), String> {
        if feed == Feed::Sound {
            if let Some(screen) = &mut s.shares[Feed::Screen as usize] {
                screen.with_sound = false;
            }
        }
        // Retire both tracks in the same offer, including on picker close or permission loss.
        if feed == Feed::Screen {
            s.retire(Feed::Sound);
        }
        s.retire(feed);
        if !s.retired.is_empty() {
            self.offer(s)?;
        }
        let Some(request) = request else { return Ok(()) };
        let no = request.no;
        let with_sound = request.with_sound;
        let opus = self.opus;
        if !s.live || !s.allowed[feed as usize] {
            (self.tell)(feed.news(no, false));
            let why = if feed == Feed::Sound {
                "You can't share sound in this call.".into()
            } else {
                format!("You can't share a {} in this call.", feed.name())
            };
            (self.tell)(News::Trouble(why));
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        let (camera_stop, end) = if feed == Feed::Camera && !cfg!(test) && crate::os::flatpak() {
            match Wake::pair() {
                Ok((stop, end)) => (Some(stop), Some(end)),
                Err(e) => {
                    (self.tell)(feed.news(no, false));
                    (self.tell)(News::Trouble(format!("Can't start the camera: {e}")));
                    return Ok(());
                }
            }
        } else {
            (None, None)
        };
        let slot = Arc::new(Slot {
            #[cfg(target_os = "linux")]
            camera_stop,
            #[cfg(target_os = "macos")]
            audio: match feed {
                Feed::Screen if with_sound => Some(Arc::default()),
                Feed::Sound => s.shares[Feed::Screen as usize].as_ref().and_then(|v| v.slot.audio.clone()),
                _ => None,
            },
            quality: self.shared.quality.clone(),
            ..Slot::default()
        });
        let worker = slot.clone();
        let wake = self.nudge.again();
        let tell = self.tell.clone();
        let start = wake.and_then(|wake| {
            std::thread::Builder::new().name("sharing".into()).stack_size(crate::os::STACK).spawn(move || {
                let result = if feed == Feed::Sound {
                    worker.sound(&wake, opus)
                } else {
                    worker.run(
                        &wake,
                        request,
                        &*tell,
                        #[cfg(target_os = "linux")]
                        end.as_ref(),
                    )
                };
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
            cid: format!("{}-{:016x}", if feed == Feed::Sound { "audio" } else { feed.name() }, fastrand()),
            sid: String::new(),
            asked: None,
            live: false,
            with_sound,
        });
        Ok(())
    }

    pub(super) fn publish(&self, s: &mut Session, feed: Feed) -> Result<(), String> {
        let Some(share) = &mut s.shares[feed as usize] else { return Ok(()) };
        let ended = share.slot.ended.lock().unwrap().take();
        let late = !share.live && share.asked.is_some_and(|t| t.elapsed() > super::PATIENCE);
        if !s.allowed[feed as usize] || late || ended.is_some() || share.slot.stop.load(Relaxed) {
            let why = if !s.allowed[feed as usize] {
                format!("You can no longer share your {} here.", feed.name())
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
                s.out.push(if feed == Feed::Sound {
                    wire::add_screen_sound(&share.cid, s.secret.is_some())
                } else {
                    wire::add_video(feed == Feed::Camera, &share.cid, f.size, s.secret.is_some())
                });
                share.asked = Some(Instant::now());
            }
            return Ok(());
        }
        let Some(mid) = share.mid.filter(|_| s.up.up && s.pending.is_none() && !share.sid.is_empty()) else {
            return Ok(());
        };
        let Some(frame) = share.slot.frame.lock().unwrap().take() else { return Ok(()) };
        let Some(writer) = s.up.rtc.writer(mid) else { return Ok(()) };
        let codec = if feed == Feed::Sound { Codec::Opus } else { Codec::Vp8 };
        let Some(pt) = writer.payload_params().find(|p| p.spec().codec == codec).map(|p| p.pt()) else {
            (self.tell)(News::Trouble(format!("The voice server doesn't accept {codec:?}.")));
            return self.share(s, feed, None);
        };
        let data = match &s.secret {
            None => frame.data,
            Some(k) if feed == Feed::Sound => k.seal(&frame.data).ok_or("could not encrypt sound")?,
            Some(k) => k.seal_vp8(&frame.data).ok_or("could not encrypt video")?,
        };
        if writer.write(pt, Instant::now(), frame.time, data).is_err() {
            (self.tell)(News::Trouble(format!("Could not send the {}.", feed.name())));
            return self.share(s, feed, None);
        }
        s.up.pump()?;
        if !share.live {
            share.live = true;
            let no = share.no;
            let with_sound = share.with_sound;
            (self.tell)(feed.news(no, true));
            s.greet(Duration::ZERO);
            if feed == Feed::Screen && with_sound {
                let request = Request {
                    no,
                    camera: None,
                    own: None,
                    with_sound: false,
                    #[cfg(windows)]
                    picker: Ok(None),
                };
                self.share(s, Feed::Sound, Some(request))?;
            }
        }
        Ok(())
    }
}

impl Share {
    pub fn stop(&self) {
        self.slot.stop.store(true, Relaxed);
        #[cfg(target_os = "linux")]
        if let Some(wake) = &self.slot.camera_stop {
            wake.ring();
        }
    }

    pub fn whole(&self) {
        self.slot.whole.store(true, Relaxed);
    }
}

/// A moving white bar on a red desktop. Unit test builds never open the picker.
#[cfg(test)]
fn generated(
    stop: &AtomicBool,
    quality: &Mutex<super::Quality>,
    mut take: impl FnMut(Option<Desktop>) -> Result<(), String>,
) -> Result<(), String> {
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
        let interval = quality.lock().unwrap().interval();
        std::thread::sleep(interval.saturating_sub(now.elapsed()));
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
fn generated_camera(
    stop: &AtomicBool,
    mut take: impl FnMut(crate::os::CameraFrame) -> Result<(), String>,
) -> Result<(), String> {
    let mut data = [98, 98, 98, 255].repeat(1280 * 720);
    let mut x = 0;
    while !stop.load(Relaxed) {
        let now = Instant::now();
        for row in data.as_chunks_mut::<5120>().0.iter_mut().skip(320).take(100) {
            row.fill(98);
            row[x..x + 256].fill(255);
        }
        x = (x + 32) % 4608;
        take(crate::os::CameraFrame { size: (1280, 720), stride: 5120, data: &data })?;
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

#[cfg(test)]
fn tones(stop: &AtomicBool, mut take: impl FnMut(&[f32; 1920]) -> Result<(), String>) -> Result<(), String> {
    let pcm = std::array::from_fn(|i| {
        let hz = if i % 2 == 0 { 900.0 } else { 1300.0 };
        0.25 * (std::f32::consts::TAU * hz * (i / 2) as f32 / 48000.0).sin()
    });
    let mut due = Instant::now();
    while !stop.load(Relaxed) {
        take(&pcm)?;
        due += Duration::from_millis(20);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    Ok(())
}
