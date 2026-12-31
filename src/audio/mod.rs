//! A single player for the chat. The worker owns the download and the device.
//! Dropping the handle stops both, even if the request hasn't returned yet.
pub mod decode;
mod positions;
mod record;
mod tempo;

pub use record::{Record, Recorder};

use crate::app::{Act, App, Hit};
use crate::canvas::{Canvas, Rect};
use crate::denoise::STEP;
use crate::icons::Sign;
use crate::model::{Attachment, Id};
use crate::net::{spawn, Http};
use crate::view::Face;
use crate::voice::{self, Ports, Speakers};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const VOICE_MESSAGE: u32 = 1 << 13;
const LIMIT: usize = 128 << 20;
const BEGIN: usize = usize::MAX;
const TICK: Duration = Duration::from_millis(100);

pub struct Clip {
    inline: bool,
    url: String,
    original: String,
    name: String,
    wave: Vec<u8>,
    duration: u64,
}

impl Clip {
    pub fn from_file(a: &Attachment, flags: u32) -> Option<Box<Self>> {
        let kind = a.media.content_type.split(';').next()?;
        let voice = flags & VOICE_MESSAGE != 0;
        let inline = matches!(
            kind,
            "audio/wav"
                | "audio/wave"
                | "audio/x-wav"
                | "audio/vnd.wave"
                | "audio/opus"
                | "audio/ogg"
                | "application/ogg"
        ) && a.size <= LIMIT as u64
            && crate::web(&a.media.proxy_url);
        if !(inline || voice && kind.starts_with("audio/")) {
            return None;
        }
        let wave = if voice && a.waveform.len() <= 4096 {
            crate::prefs::unbase64(&a.waveform).unwrap_or_default()
        } else {
            vec![]
        };
        Some(Box::new(Self {
            inline,
            url: a.media.proxy_url.clone(),
            original: if a.media.url.is_empty() { a.media.proxy_url.clone() } else { a.media.url.clone() },
            name: a.filename.clone(),
            wave,
            duration: a.duration,
        }))
    }
}

#[derive(Default)]
struct Control {
    speed: AtomicUsize,
    stop: AtomicBool,
    seek: AtomicUsize,
    pos: AtomicUsize,
    len: AtomicUsize,
}

/// Session settings and positions, independent of the decoder and file bytes.
#[derive(Default)]
pub struct Listening {
    speed: usize,
    positions: positions::Positions,
}

pub struct Player {
    url: String,
    ctl: Arc<Control>,
    done: mpsc::Receiver<Result<(), String>>,
    pub wake: Instant,
    pub area: Rect,
    pos: usize,
    len: usize,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.ctl.stop.store(true, Relaxed);
    }
}

fn fetch(http: &Http, url: &str, ctl: &Control) -> Result<Vec<u8>, String> {
    use std::io::Read;
    if let Some(b) = crate::images::sound(&http.origin, url) {
        return Ok(b);
    }
    let mut body = http.media(url)?;
    let mut reader = body.as_reader();
    let mut bytes = vec![];
    let mut buf = [0; 16384];
    while !ctl.stop.load(Relaxed) {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            crate::images::keep_sound(&http.origin, url, &bytes);
            break;
        }
        if n + bytes.len() > LIMIT {
            return Err("File too large. Open it by its name.".into());
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    Ok(bytes)
}

fn play(bytes: &[u8], ports: &Ports, ctl: &Control) -> Result<(), String> {
    if ctl.stop.load(Relaxed) {
        return Ok(());
    }
    let mut track = decode::Track::open(bytes)?;
    let len = track.len();
    ctl.len.store(len, Relaxed);
    if ctl.stop.load(Relaxed) {
        return Ok(());
    }
    let mut out = Speakers::open(ports)?;
    let mut pos = 0;
    let mut tail = 0;
    let mut tempo = tempo::Tempo::default();
    while !ctl.stop.load(Relaxed) {
        let seek = ctl.seek.swap(BEGIN, Relaxed);
        if seek != BEGIN {
            pos = len * seek / 10000;
            tail = 0;
            tempo.reset();
        }
        let mut mix = [0.0; STEP * 2];
        if pos < len {
            pos = tempo.next(&mut track, pos, ctl.speed.load(Relaxed), &mut mix)?;
            mix.iter_mut().for_each(|s| *s = voice::soft(*s));
        } else if tail < voice::TAIL {
            tail += 1;
        } else {
            break;
        }
        out.write(&mix)?;
        ctl.pos.store(pos, Relaxed);
    }
    Ok(())
}

/// Fluxer rounds to whole seconds and gives a short clip at least one.
fn duration(samples: usize) -> u64 {
    ((samples as u64 + 24000) / 48000).max(1)
}

fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl App {
    pub fn stop_audio(&mut self) {
        self.stop_film();
        self.stop_sound(false);
        self.recorder = None;
    }

    pub fn audio_speed(&mut self) {
        self.listening.speed = (self.listening.speed + 1) % tempo::LABELS.len();
        if let Some(p) = self.player.as_ref().filter(|p| !p.url.is_empty()) {
            p.ctl.speed.store(self.listening.speed, Relaxed);
        }
        self.all();
    }

    fn paused_audio(&self, url: &str) -> Option<(usize, usize)> {
        self.listening.position(url).map(|(pos, len)| ((pos * 48) as usize, (len * 48) as usize))
    }

    pub fn audio_click(&mut self, url: String, bar: Option<(i32, i32)>) {
        self.stop_film();
        let take = self.recorder.as_ref().and_then(|r| r.preview());
        if self.recorder.is_some() && take.is_none() {
            return self.say("Stop recording before playing audio.");
        }
        let take = take.filter(|_| url.is_empty());
        let resume = self.paused_audio(&url).map_or(0, |(pos, len)| pos * 10000 / len.max(1));
        let seek = bar.map_or(resume, |(x, w)| ((self.mouse.0 - x).clamp(0, w) * 10000 / w) as usize);
        if let Some(p) = self.player.as_ref().filter(|p| p.url == url) {
            if bar.is_some() {
                p.ctl.seek.store(seek, Relaxed);
            } else {
                self.stop_sound(true);
            }
        } else {
            self.stop_sound(false);
            let (tx, done) = mpsc::channel();
            let ports = self.choice(0).ports;
            let http = self.net.http.clone();
            let ctl = Arc::new(Control::default());
            if !url.is_empty() {
                ctl.speed.store(self.listening.speed, Relaxed);
            }
            ctl.seek.store(seek, Relaxed);
            self.player = Some(Box::new(Player {
                url: url.clone(),
                ctl: ctl.clone(),
                done,
                wake: Instant::now() + TICK,
                area: Rect::default(),
                pos: 0,
                len: 0,
            }));
            spawn("player", move || {
                let result = if url.is_empty() {
                    take.ok_or_else(|| "Recording discarded.".to_string()).and_then(|b| play(&b, &ports, &ctl))
                } else {
                    #[cfg(target_os = "android")]
                    if crate::web(&url) {
                        let result = crate::os::sound_message(
                            &http,
                            &url,
                            || ctl.stop.load(Relaxed),
                            |pos, len| {
                                ctl.pos.store(pos, Relaxed);
                                ctl.len.store(len, Relaxed);
                                let seek = ctl.seek.swap(BEGIN, Relaxed);
                                (ctl.speed.load(Relaxed), (seek != BEGIN).then_some(seek))
                            },
                        );
                        let _ = tx.send(result);
                        return;
                    }
                    fetch(&http, &url, &ctl).and_then(|b| play(&b, &ports, &ctl))
                };
                let _ = tx.send(result);
                crate::give_back_memory();
            });
        }
        self.all();
    }

    pub fn audio_tick(&mut self, now: Instant) {
        let Some(p) = self.player.as_mut().filter(|p| p.wake <= now) else { return };
        p.wake = now + TICK;
        let area = p.area;
        match p.done.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                let pos = p.ctl.pos.load(Relaxed);
                let len = p.ctl.len.load(Relaxed);
                if (pos, len) == (p.pos, p.len) {
                    return;
                }
                (p.pos, p.len) = (pos, len);
            }
            result => {
                if matches!(result, Ok(Ok(()))) {
                    self.listening.finished(&p.url);
                }
                self.player = None;
                if let Err(e) = result.unwrap_or_else(|_| Err("Try playing it again.".into())) {
                    self.say(format!("Couldn't play the audio. {e}"));
                }
            }
        }
        self.dirty = self.dirty.union(&area);
    }

    pub fn audio_view(&mut self, cv: &mut Canvas, r: Rect, area: Rect, clip: &Clip, msg: Id) {
        let c = self.theme.colors.clone();
        let pad = self.px(8.0);
        let side = self.px(32.0);
        let rad = self.px(self.theme.shape.radius as f32);
        cv.boxed(r, rad, self.px(1.0), c.border, c.raised);
        let play = Rect::new(r.x + pad, r.y + (r.h - side) / 2, side, side);
        let inline = clip.inline;
        let paused = self.paused_audio(&clip.url).unwrap_or_default();
        let active = self.player.as_mut().filter(|p| inline && p.url == clip.url);
        let (pos, len) = active.as_ref().map_or(paused, |p| (p.pos, p.len));
        let loading = active.is_some() && len == 0;
        let sign = match (active.is_some(), clip.url.is_empty() || loading) {
            (false, _) => Sign::PlayAudio,
            (true, true) => Sign::StopAudio,
            (true, false) => Sign::Pause,
        };
        if let Some(p) = active {
            p.area = p.area.union(&r.intersect(&area));
        }
        cv.rrect(play, rad.min(side / 2), if self.hot(&play) { c.selected } else { c.accent });
        self.sign(cv, sign, play, Face::Small, if self.hot(&play) { c.selected_text } else { c.on_accent });
        let alt = self.menu_of(msg);
        let act = if inline { Act::Audio(clip.url.clone(), None) } else { Act::Play(clip.original.clone()) };
        self.hits.push(Hit { r: play.intersect(&area), act, alt: alt.clone() });
        let left = play.right() + pad;
        let seconds = if len > 0 { duration(len) } else { clip.duration };
        let stamp = if loading {
            "Loading".into()
        } else if len > 0 && r.w > self.px(260.0) {
            format!("{} / {}", clock(pos as u64 / 48000), clock(seconds))
        } else if seconds == 0 {
            String::new()
        } else {
            clock(seconds)
        };
        let mut end = r.right() - pad;
        if inline && !clip.url.is_empty() && r.w >= self.px(204.) {
            let w = self.tw("0.75x", Face::Small) + pad;
            let rate = Rect::new(end - w, r.y + pad, w, r.h - 2 * pad);
            if self.hot(&rate) {
                cv.rrect(rate, rad, c.hover);
            }
            self.centre(cv, tempo::LABELS[self.listening.speed], rate, Face::Small, c.accent);
            self.hits.push(Hit { r: rate.intersect(&area), act: Act::AudioSpeed, alt: alt.clone() });
            end = rate.x - pad;
        }
        let time = self.tw(&stamp, Face::Small);
        let y = r.y + self.px(14.0);
        self.txt(cv, &stamp, end - time, y, time, Face::Small, c.muted);
        let name = Rect::new(left, r.y, (end - left - time - pad).max(0), self.px(25.0));
        let external = !clip.original.is_empty();
        self.txt(cv, &clip.name, left, y, name.w, Face::Small, if external { c.link } else { c.text });
        if external {
            self.hits.push(Hit { r: name.intersect(&area), act: Act::Play(clip.original.clone()), alt: alt.clone() });
        }
        let bar = Rect::new(left, name.bottom(), end - left, r.bottom() - name.bottom() - self.px(4.0));
        if bar.w <= 0 {
            return;
        }
        let front = (pos * bar.w as usize / len.max(1)) as i32;
        let cy = bar.y + bar.h / 2;
        if clip.wave.is_empty() {
            let h = self.px(3.0);
            cv.fill(Rect::new(left, cy - h / 2, bar.w, h), c.faint);
            cv.fill(Rect::new(left, cy - h / 2, front, h), c.accent);
        } else {
            let count = (bar.w / self.px(4.0).max(1)).max(1) as usize;
            for i in 0..count {
                let x = (i * bar.w as usize / count) as i32;
                let start = i * clip.wave.len() / count;
                let to = ((i + 1) * clip.wave.len() / count).max(start + 1);
                let peak = clip.wave[start..to].iter().max().copied().unwrap_or(0);
                let h = (i32::from(peak) * bar.h / 255).max(self.px(2.0));
                cv.fill(Rect::new(left + x, cy - h / 2, self.px(2.0), h), if x < front { c.accent } else { c.muted });
            }
        }
        if inline {
            self.hits.push(Hit {
                r: bar.intersect(&area),
                act: Act::Audio(clip.url.clone(), Some((left, bar.w))),
                alt,
            });
        }
    }

    pub fn audio_status(&self) -> String {
        match &self.player {
            Some(p) => format!("{} / {}", p.pos / 48000, p.len / 48000),
            None => "idle".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn playback_keeps_the_duration_shown_before_starting() {
        assert_eq!(duration(1200 * 48), 1);
        assert_eq!(duration(1500 * 48), 2);
        assert_eq!(duration(100 * 48), 1);
    }

    #[test]
    fn only_voice_messages_keep_a_waveform_when_the_codec_needs_another_player() {
        let a: Attachment = serde_json::from_value(json!({
            "id": "42", "content_type": "audio/mp4", "filename": "voice.m4a",
            "duration": "13", "waveform": "Af8=", "proxy_url": "https://media.example/voice.m4a"
        }))
        .unwrap();
        assert!(Clip::from_file(&a, 0).is_none());
        let clip = Clip::from_file(&a, VOICE_MESSAGE).unwrap();
        assert!(!clip.inline);
        assert_eq!(clip.wave, [1, 255]);
        assert_eq!(clip.duration, 13);
    }
}
