//! One movie in the chat. The worker owns the reader, decoder and speakers.
//! Only the most recent picture crosses to the window.
use crate::app::App;
use crate::canvas::{Canvas, Rect};
use crate::net::{spawn, Ev, Http, Tx};
use crate::os::{Movie, Sample};
use crate::voice::{Picture, Ports, Speakers};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

pub struct Source {
    bytes: Vec<u8>,
    pos: usize,
}
impl Source {
    fn fetch(http: &Http, url: &str) -> Result<Self, ()> {
        let bytes = http.media_bytes(url).map_err(|_| ())?;
        Ok(Self { bytes, pos: 0 })
    }
    #[cfg(test)]
    pub fn test(bytes: &[u8]) -> Self {
        Self { bytes: bytes.to_vec(), pos: 0 }
    }
    pub fn exact(&mut self, mut b: &mut [u8]) -> Result<(), ()> {
        while !b.is_empty() {
            let n = self.read(b)?;
            if n == 0 {
                return Err(());
            }
            b = &mut b[n..];
        }
        Ok(())
    }
    pub fn read(&mut self, b: &mut [u8]) -> Result<usize, ()> {
        let n = b.len().min(self.bytes.len() - self.pos);
        b[..n].copy_from_slice(&self.bytes[self.pos..][..n]);
        self.pos += n;
        Ok(n)
    }
    pub fn seek(&mut self, n: i64, how: i32) -> Result<i64, ()> {
        let len = self.bytes.len() as i64;
        let base = match how {
            0 => 0,
            1 => self.pos as i64,
            2 => len,
            65536 => return Ok(len),
            _ => return Err(()),
        };
        let pos = base.checked_add(n).ok_or(())?;
        if !(0..=len).contains(&pos) {
            return Err(());
        }
        self.pos = pos as usize;
        Ok(pos)
    }
}

#[derive(Default)]
struct State {
    picture: Picture,
    aspect: f32,
    fresh: bool,
    done: Option<bool>,
    stop: bool,
    paused: bool,
    seek: Option<i64>,
    ms: i64,
    duration: i64,
}
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}
pub struct Film {
    url: String,
    original: String,
    shared: Arc<Shared>,
    pub area: Rect,
}
impl Drop for Film {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().stop = true;
        self.shared.wake.notify_one();
    }
}

#[derive(Default)]
struct Clock {
    ms: i64,
    samples: VecDeque<f32>,
}
impl Clock {
    fn seek(&mut self, ms: i64) {
        self.ms = ms;
        self.samples.clear();
    }
    fn late(&self, pts: i64) -> bool {
        pts + 50 < self.ms
    }
    fn step(&mut self) {
        self.ms += 10;
    }
    fn append(&mut self, pts: i64, data: &[f32]) {
        // Fill holes and trim samples before a seek. Keep rounding errors
        // smaller than a millisecond out of the sound.
        let delta = (pts - self.ms) * 96 - self.samples.len() as i64;
        let skip = if delta < -192 { (-delta) as usize } else { 0 };
        if delta > 192 {
            self.samples.resize((self.samples.len() + delta as usize).min(192000), 0.);
        }
        self.samples.extend(data.iter().skip(skip));
    }
}

fn run(mut movie: Movie, ports: Ports, shared: &Shared, tx: &Tx) -> Result<(), ()> {
    let mut clock = Clock::default();
    let mut out = None;
    let (mut pic, mut samples) = (Picture::default(), vec![]);
    let mut shown = false;
    let mut target = Some(0);
    shared.state.lock().unwrap().duration = movie.duration;
    'decode: loop {
        let mut s = shared.state.lock().unwrap();
        while s.paused && !s.stop && s.seek.is_none() && target.is_none() {
            out = None;
            s = shared.wake.wait(s).unwrap();
        }
        if s.stop {
            return Ok(());
        }
        if let Some(ms) = s.seek.take() {
            drop(s);
            movie.seek(ms)?;
            clock.seek(ms);
            target = Some(ms);
            out = None;
        } else {
            drop(s)
        }
        let sample = movie.next(&mut pic, &mut samples)?;
        let until = match sample {
            Sample::Sound(ms) => {
                clock.append(ms, &samples);
                if clock.samples.len() < 96000 {
                    continue;
                }
                clock.ms + 100
            }
            Sample::Video(ms, _) if clock.late(ms) => continue,
            Sample::Video(ms, _) => ms,
            Sample::End if !shown => return Err(()),
            Sample::End => clock.ms + clock.samples.len() as i64 / 96 + 10 * crate::voice::TAIL as i64,
        };
        if until > clock.ms + 5000 {
            return Err(());
        }
        while clock.ms + 5 < until {
            let s = shared.state.lock().unwrap();
            if s.stop || s.seek.is_some() || s.paused && target.is_none() {
                continue 'decode;
            }
            drop(s);
            if out.is_none() {
                out = Some(Speakers::open(&ports).map_err(|_| ())?);
            }
            let mut chunk = [0.; 960];
            for v in &mut chunk {
                *v = clock.samples.pop_front().unwrap_or_default().clamp(-1., 1.);
            }
            out.as_mut().unwrap().write(&chunk).map_err(|_| ())?;
            clock.step();
        }
        if let Sample::Video(_, aspect) = sample {
            let mut s = shared.state.lock().unwrap();
            std::mem::swap(&mut pic, &mut s.picture);
            s.aspect = aspect;
            s.ms = clock.ms;
            shown = true;
            target = None;
            if !std::mem::replace(&mut s.fresh, true) {
                drop(s);
                tx(Ev::Film);
            }
        } else if matches!(sample, Sample::End) {
            return Ok(());
        }
    }
}

impl App {
    pub fn start_film(&mut self, url: String, original: String) {
        if let Some(p) = self.film.as_ref().filter(|p| p.url == url) {
            let mut s = p.shared.state.lock().unwrap();
            s.paused = !s.paused;
            p.shared.wake.notify_one();
            self.dirty = self.dirty.union(&p.area);
            return;
        }
        if self.recorder.is_some() {
            return self.say("Stop recording before playing video.");
        }
        self.stop_audio();
        let shared = Arc::new(Shared::default());
        let ports = self.choice(0).ports;
        let (http, tx) = (self.net.http.clone(), self.net.tx.clone());
        self.film = Some(Box::new(Film { url: url.clone(), original, shared: shared.clone(), area: Rect::default() }));
        spawn("film", move || {
            let result =
                Source::fetch(&http, &url).and_then(Movie::open).and_then(|movie| run(movie, ports, &shared, &tx));
            shared.state.lock().unwrap().done = Some(result.is_ok());
            tx(Ev::Film);
            crate::give_back_memory();
        });
        self.all();
    }

    pub fn film_event(&mut self) {
        let Some(p) = &self.film else { return };
        let done = p.shared.state.lock().unwrap().done;
        self.dirty = self.dirty.union(&p.area);
        if let Some(ok) = done {
            let p = self.film.take().unwrap();
            if !ok {
                self.act(self.original(&p.original, &p.url, true));
            }
            self.all();
        }
    }

    pub fn film_seen(&mut self) {
        if let Some(p) = &self.film {
            if p.area.empty() {
                p.shared.state.lock().unwrap().paused = true;
            }
        }
    }

    pub fn film_view(&mut self, cv: &mut Canvas, r: Rect, area: Rect, url: &str) -> bool {
        let Some(p) = self.film.as_mut().filter(|p| p.url == url) else { return false };
        p.area = p.area.union(&r.intersect(&area));
        let mut s = p.shared.state.lock().unwrap();
        s.fresh = false;
        if s.picture.w == 0 {
            return false;
        }
        let ratio = s.aspect.clamp(0.01, 100.);
        let w = r.w.min((r.h as f32 * ratio).round() as i32).max(1);
        let h = r.h.min((r.w as f32 / ratio).round() as i32).max(1);
        let dst = Rect::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w, h);
        cv.fill(r, self.theme.colors.bg);
        cv.video(dst, &s.picture);
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clock_follows_samples_and_skips_late_frames() {
        let mut clock = Clock::default();
        for _ in 0..100 {
            clock.step();
        }
        assert_eq!(clock.ms, 1000);
        assert!(clock.late(890));
        assert!(!clock.late(995));
        clock.seek(520);
        assert_eq!(clock.ms, 520);
    }
}
