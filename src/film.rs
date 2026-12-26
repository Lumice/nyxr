//! One movie in the chat. The worker owns the reader, decoder and speakers.
//! Only the most recent picture crosses to the window.
use crate::app::{Act, App, Hit, Popup};
use crate::canvas::{with_alpha, Canvas, Rect};
use crate::icons::Sign;
use crate::net::{spawn, Ev, Tx};
use crate::os::{Movie, Sample};
use crate::view::Face;
use crate::voice::{Picture, Ports, Speakers};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

#[derive(Clone, Copy, Debug)]
pub enum Control {
    Toggle,
    Large,
    Float,
    Stop,
    By(i64),
    Mute,
    Seek(Rect),
    Volume(Rect),
}
mod float;
pub use float::Placement;
mod source;
pub use source::Source;

#[derive(Default)]
struct State {
    picture: Picture,
    aspect: f32,
    fresh: bool,
    done: Option<bool>,
    stop: bool,
    paused: bool,
    volume: i32,
    mute: bool,
    seek: Option<i64>,
    ms: i64,
    duration: i64,
}
impl State {
    fn jump(&mut self, ms: i64) {
        self.seek = Some(ms.clamp(0, (self.duration - 80).max(0)));
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}
pub struct Film {
    url: String,
    original: String,
    channel: crate::model::Id,
    floating: bool,
    grab: Option<float::Grab>,
    pub bottom: i32,
    shared: Arc<Shared>,
    pub area: Rect,
    pub drag: Option<Control>,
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
    let mut preview = true;
    shared.state.lock().unwrap().duration = movie.duration;
    'decode: loop {
        let mut s = shared.state.lock().unwrap();
        while s.paused && !s.stop && s.seek.is_none() && !preview {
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
            preview = true;
            out = None;
        } else {
            drop(s)
        }
        let sample = movie.next(&mut pic, &mut samples)?;
        if let Sample::Video(ms, _) | Sample::Sound(ms) = sample {
            if !(-86_400_000..=86_400_000).contains(&ms) {
                return Err(());
            }
        }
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
            if s.stop || s.seek.is_some() || s.paused && !preview {
                continue 'decode;
            }
            // Seeking while paused only asks for a still picture.
            if s.paused {
                let take = clock.samples.len().min(((until - clock.ms) * 96) as usize);
                clock.samples.drain(..take);
                clock.ms = until;
                break;
            }
            let gain = if s.mute { 0. } else { s.volume as f32 / 100. };
            drop(s);
            if out.is_none() {
                out = Some(Speakers::open(&ports).map_err(|_| ())?);
            }
            let mut chunk = [0.; 960];
            for v in &mut chunk {
                *v = gain * clock.samples.pop_front().unwrap_or_default().clamp(-1., 1.);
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
            preview = false;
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
        if let Some(p) = self.film.as_mut().filter(|p| p.url == url) {
            if p.floating {
                p.floating = false;
                p.channel = self.chan;
                return self.all();
            }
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
        shared.state.lock().unwrap().volume = self.cfg.movie_volume;
        let resume = self.listening.position(&url);
        let ports = self.choice(0).ports;
        let (http, tx) = (self.net.http.clone(), self.net.tx.clone());
        self.film = Some(Box::new(Film {
            drag: None,
            floating: false,
            grab: None,
            bottom: self.size.1,
            channel: self.chan,
            url: url.clone(),
            original,
            shared: shared.clone(),
            area: Rect::default(),
        }));
        spawn("film", move || {
            let result = Source::fetch(http, url, shared.clone()).and_then(Movie::open).and_then(|movie| {
                if let Some((ms, len)) = resume.filter(|(_, len)| *len == movie.duration as u64) {
                    let mut s = shared.state.lock().unwrap();
                    s.duration = len as i64;
                    s.jump(ms as i64);
                }
                run(movie, ports, &shared, &tx)
            });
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
            self.listening.finished(&p.url);
            if matches!(self.popup, Some(Popup::Movie)) {
                self.act(Act::Close);
            }
            if !ok {
                self.act(self.original(&p.original, &p.url, true));
            }
            self.all();
        }
    }

    pub fn stop_film(&mut self) {
        if let Some(p) = self.film.take() {
            let s = p.shared.state.lock().unwrap();
            let ms = s.seek.unwrap_or(s.ms);
            if ms > 0 && s.duration > 0 {
                self.listening.remember(&p.url, ms as u64, s.duration as u64, false);
            }
        }
    }

    pub fn leave_media(&mut self) {
        if self.film.as_ref().is_some_and(|p| p.floating) {
            self.player = None;
            self.recorder = None;
        } else {
            self.stop_audio();
        }
    }

    pub fn film_seen(&mut self) {
        if let Some(p) = &self.film {
            if p.area.empty() {
                p.shared.state.lock().unwrap().paused = true;
            }
        }
    }

    pub fn control_film(&mut self, control: Control) {
        if matches!(control, Control::Stop) {
            self.stop_film();
            if matches!(self.popup, Some(Popup::Movie)) {
                self.act(Act::Close);
            }
            return self.all();
        }
        if matches!(control, Control::Float) {
            if let Some(p) = &mut self.film {
                p.floating = !p.floating;
            }
            if matches!(self.popup, Some(Popup::Movie)) {
                self.act(Act::Close);
            }
            return self.all();
        }
        if matches!(control, Control::Large) {
            if matches!(self.popup, Some(Popup::Movie)) {
                return self.act(Act::Close);
            }
            self.over(Popup::Movie);
            return self.all();
        }
        let Some(p) = &mut self.film else { return };
        let mut s = p.shared.state.lock().unwrap();
        let x = self.mouse.0;
        let fraction = |r: Rect, total: i64| i64::from((x - r.x).clamp(0, r.w)) * total / i64::from(r.w.max(1));
        match control {
            Control::Large | Control::Float | Control::Stop => return,
            Control::By(delta) => {
                let ms = s.seek.unwrap_or(s.ms);
                s.jump(ms + delta);
            }
            Control::Toggle => s.paused = !s.paused,
            Control::Mute => {
                if s.volume == 0 {
                    s.volume = 100;
                } else {
                    s.mute = !s.mute;
                }
            }
            Control::Volume(r) => {
                s.volume = fraction(r, 100) as i32;
                s.mute = false;
            }
            Control::Seek(r) => {
                let len = s.duration;
                s.jump(fraction(r, len));
            }
        }
        let volume = s.volume;
        drop(s);
        if matches!(control, Control::Volume(_) | Control::Mute) && self.cfg.movie_volume != volume {
            self.cfg.movie_volume = volume;
            if p.drag.is_none() {
                self.cfg.save();
            }
        }
        p.shared.wake.notify_one();
        self.dirty = self.dirty.union(&p.area);
    }

    /// The floating player uses the same decoder, frame and clock as the inline one.
    pub fn movie_over(&mut self, cv: &mut Canvas) {
        let Some(p) = self.film.as_ref().filter(|p| p.floating) else { return };
        if !self.d.sees(p.channel) {
            return self.control_film(Control::Stop);
        }
        if matches!(self.popup, Some(Popup::Movie)) {
            return;
        }
        let r = self.floating_rect();
        if r.empty() {
            return;
        }
        cv.fill(r.inset(-self.px(1.)), self.theme.colors.border);
        self.on(r, Act::Block);
        self.film_view(cv, r, r, None, None);
        self.movie_grip(cv, r);
        let side = self.px(28.);
        let stop = Rect::new(r.right() - side, r.y, side, side);
        cv.fill(stop, self.theme.colors.bg);
        self.cross(cv, stop, Act::Movie(Control::Stop));
    }

    pub fn movie_large(&mut self, cv: &mut Canvas) {
        if self.film.is_none() {
            return;
        }

        let (w, h) = self.size;
        let area = Rect::new(0, 0, w, h);
        let pad = self.px(18.);
        cv.fill(area, with_alpha(self.theme.colors.bg, 235));
        self.film_view(cv, Rect::new(pad, 2 * pad, w - 2 * pad, h - 3 * pad), area, None, None);
        self.cross(cv, Rect::new(w - 2 * pad, 0, 2 * pad, 2 * pad), Act::Close);
    }

    pub fn film_view(&mut self, cv: &mut Canvas, r: Rect, area: Rect, url: Option<&str>, alt: Option<Act>) -> bool {
        let Some(p) = self.film.as_mut().filter(|p| url.is_none_or(|u| p.url == u)) else { return false };
        let large = matches!(self.popup, Some(Popup::Movie));
        if url.is_some() && (p.floating || large) {
            return false;
        }
        let can_float = !p.floating || p.channel == self.chan;
        let floating = p.floating;
        let visible = r.intersect(&area);
        p.area = p.area.union(&visible);
        let mut s = p.shared.state.lock().unwrap();
        s.fresh = false;
        if s.picture.w == 0 {
            drop(s);
            let c = self.theme.colors.clone();
            cv.fill(r, c.raised);
            self.centre(cv, "Loading video", r, Face::Small, c.muted);
            self.hits.push(Hit { r: visible, act: Act::Movie(Control::Stop), alt });
            return true;
        }
        let ratio = s.aspect.clamp(0.01, 100.);
        let w = r.w.min((r.h as f32 * ratio).round() as i32).max(1);
        let h = r.h.min((r.w as f32 / ratio).round() as i32).max(1);
        let dst = Rect::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w, h);
        let c = self.theme.colors.clone();
        cv.fill(r, c.bg);
        cv.video(dst, &s.picture);
        let (paused, ms, len, volume) =
            (s.paused, s.seek.unwrap_or(s.ms), s.duration, if s.mute { 0 } else { s.volume });
        drop(s);
        let drag = p.drag.is_some();
        let hit = |r: Rect, act| Hit { r: r.intersect(&visible), act: Act::Movie(act), alt: alt.clone() };
        self.hits.push(hit(r, Control::Toggle));
        if !self.hot(&visible) && !paused && !drag {
            return true;
        }
        let old = cv.push_clip(r);
        let pad = self.px(8.);
        let side = self.px(32.).min(r.w / 3);
        let bottom = r.bottom() - side;
        let panel = Rect::new(r.x, bottom - pad * 2, r.w, side + pad * 2);
        cv.fill(panel, with_alpha(c.bg, 235));
        let button = |x| Rect::new(x, bottom, side, side);
        let play = button(r.x);
        let expand = if large { Sign::Smaller } else { Sign::Larger };
        let large = button(r.right() - side);
        let mut last = large.x;
        if can_float && r.w >= self.px(172.) {
            let b = button(last - side);
            let sign = if floating { Sign::Dock } else { Sign::Float };
            if self.hot(&b) {
                cv.rrect(b, self.px(5.), c.hover);
            }
            self.sign(cv, sign, b, Face::Small, c.bright);
            self.hits.push(hit(b, Control::Float));
            last = b.x;
        }
        let mute = button(last - side);
        for (b, sign, act) in [
            (large, expand, Control::Large),
            (play, if paused { Sign::PlayAudio } else { Sign::Pause }, Control::Toggle),
            (mute, if volume > 0 { Sign::Sound } else { Sign::Silent }, Control::Mute),
        ] {
            if self.hot(&b) {
                cv.rrect(b, self.px(5.), c.hover);
            }
            self.sign(cv, sign, b, Face::Small, c.bright);
            self.hits.push(hit(b, act));
        }
        let track = |cv: &mut Canvas, r: Rect, n: i64, total: i64| {
            let y = r.y + r.h / 2;
            let h = (pad / 2).max(2);
            let fill = (n.clamp(0, total) * i64::from(r.w) / total.max(1)) as i32;
            cv.rrect(Rect::new(r.x, y - h / 2, r.w, h), h / 2, c.faint);
            cv.rrect(Rect::new(r.x, y - h / 2, fill, h), h / 2, c.accent);
            cv.rrect(Rect::new(r.x + fill - h, y - h, 2 * h, 2 * h), h, c.bright);
        };
        let seek = Rect::new(r.x + pad, panel.y, (r.w - 2 * pad).max(1), 2 * pad);
        if len > 0 {
            track(cv, seek, ms, len);
            self.hits.push(hit(seek, Control::Seek(seek)));
        }
        let time = |v: i64| format!("{}:{:02}", v / 60000, v / 1000 % 60);
        let mut stamp = format!("{} / {}", time(ms), time(len));
        let mut end = mute.x;
        if r.w > self.px(270.) {
            let width = self.px(68.).min(r.w / 5);
            let v = Rect::new(end - width - pad, bottom, width, side);
            track(cv, v, volume as i64, 100);
            self.hits.push(hit(v, Control::Volume(v)));
            end = v.x - pad;
        }
        if len == 0 || self.tw(&stamp, Face::Small) > end - play.right() {
            stamp = time(ms);
        }
        self.txt(cv, &stamp, play.right(), bottom + side / 2, (end - play.right()).max(0), Face::Small, c.bright);
        cv.clip = old;
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seek_discards_old_samples_and_trims_the_first_block() {
        let mut clock = Clock::default();
        clock.append(0, &[1.; 960]);
        clock.seek(520);
        assert!(clock.samples.is_empty());
        clock.append(515, &[0.5; 960]);
        assert_eq!(clock.samples.len(), 480);
        assert!(clock.samples.iter().all(|v| *v == 0.5));
        let mut s = State { duration: 10_000, ..State::default() };
        s.jump(-5000);
        assert_eq!(s.seek, Some(0));
        s.jump(15000);
        assert_eq!(s.seek, Some(9920));
    }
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
