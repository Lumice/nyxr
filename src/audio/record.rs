//! Keep only compressed voice and ten milliseconds' worth of energy per point.
use super::{clock, Clip, TICK};
use crate::app::{Act, App};
use crate::canvas::{Canvas, Rect};
use crate::denoise::STEP;
use crate::net::spawn;
use crate::upload::Source;
use crate::view::Face;
use crate::voice::{self, Opus};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::time::Instant;

const NAME: &str = "voice-message.ogg";
const FRAME: usize = 2 * STEP;
const RATE: usize = 48000;

#[derive(Debug, Clone, Copy)]
pub enum Record {
    Start,
    Stop,
    Discard,
    Send,
}

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    frames: AtomicUsize,
}

struct Take {
    bytes: Arc<Vec<u8>>,
    wave: Vec<u8>,
    duration: u64,
}

pub struct Recorder {
    ctl: Arc<Control>,
    done: mpsc::Receiver<Result<Take, String>>,
    pub wake: Option<Instant>,
    take: Option<Take>,
    frames: usize,
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.ctl.stop.store(true, Relaxed);
    }
}

impl Recorder {
    pub fn preview(&self) -> Option<Arc<Vec<u8>>> {
        self.take.as_ref().map(|t| t.bytes.clone())
    }
}

/// One packet to a page. Even a silent packet belongs in the file to keep time.
fn page(out: &mut Vec<u8>, flags: u8, end: usize, seq: usize, packet: &[u8]) {
    let at = out.len();
    out.extend(b"OggS\0");
    out.push(flags);
    out.extend((end as u64).to_le_bytes());
    out.extend(b"nyxr");
    out.extend((seq as u32).to_le_bytes());
    out.extend([0; 4]);
    out.push((1 + packet.len() / 255) as u8);
    out.extend(std::iter::repeat_n(255, packet.len() / 255));
    out.push((packet.len() % 255) as u8);
    out.extend(packet);
    // Ogg's CRC uses the high bit first and no final complement.
    let mut crc = 0u32;
    for &byte in &out[at..] {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc >> 31 == 1 { 0x04c11db7 } else { 0 };
        }
    }
    out[at + 22..at + 26].copy_from_slice(&crc.to_le_bytes());
}

/// Fluxer uses the square root of the relative RMS, ten bars a second up to 256.
fn waveform(power: &[f32]) -> Vec<u8> {
    let n = power.len().div_ceil(10).min(256);
    let mut bars = Vec::with_capacity(n);
    for i in 0..n {
        let group = &power[i * power.len() / n..(i + 1) * power.len() / n];
        bars.push((group.iter().sum::<f32>() / group.len() as f32).sqrt());
    }
    let peak = bars.iter().copied().fold(f32::EPSILON, f32::max);
    bars.iter().map(|v| ((v / peak).sqrt() * 255.).round() as u8).collect()
}

fn record(choice: voice::Choice, ctl: &Control, seconds: u64, limit: u64) -> Result<Take, String> {
    let mut encoder = Opus::load()?.encoder(32000)?;
    let skip = encoder.delay()?;
    let mut bytes = vec![];
    let mut head = b"OpusHead\x01\x01".to_vec();
    head.extend(skip.to_le_bytes());
    head.extend((RATE as u32).to_le_bytes());
    head.extend([0; 3]);
    page(&mut bytes, 2, 0, 0, &head);
    page(&mut bytes, 0, 0, 1, b"OpusTags\x04\0\0\0nyxr\0\0\0\0");
    let mut power = vec![];
    let mut frames = 0;
    let mut step = [0.; STEP];
    let mut frame = [0.; FRAME];
    if ctl.stop.load(Relaxed) {
        return Err("Recording cancelled.".into());
    }
    let mut input = voice::Microphone::open(&choice)?;
    let fail = "Couldn't encode the recording. Try again.";
    // Keep room for the packet that flushes the encoder delay.
    while !ctl.stop.load(Relaxed) && frames < seconds as usize * 50 && bytes.len() as u64 + 2700 <= limit {
        for half in frame.chunks_mut(STEP) {
            input.read(&mut step)?;
            power.push(step.iter().map(|x| x * x).sum::<f32>());
            half.copy_from_slice(&step);
        }
        let packet = encoder.encode(&frame).ok_or(fail)?;
        frames += 1;
        page(&mut bytes, 0, frames * FRAME, frames + 1, &packet);
        ctl.frames.store(frames, Relaxed);
    }
    drop(input);
    if frames < 25 {
        return Err("Record at least half a second.".into());
    }
    let last = encoder.encode(&[0.; FRAME]).ok_or(fail)?;
    page(&mut bytes, 4, frames * FRAME + usize::from(skip), frames + 2, &last);
    Ok(Take { bytes: Arc::new(bytes), wave: waveform(&power), duration: super::duration(frames * FRAME) })
}

impl App {
    pub fn can_record(&self) -> bool {
        self.max_recording > 0 && !self.in_forum() && self.no_files().is_none()
    }

    pub fn record_click(&mut self, action: Record) {
        match action {
            Record::Start => {
                // From the menu of a button beside it.
                if matches!(self.popup, Some(crate::app::Popup::Picker { .. })) {
                    self.close();
                }
                if self.recorder.is_some()
                    || !self.can_record()
                    || self.editing.is_some()
                    || !self.files.is_empty()
                    || !self.ed_text.is_empty()
                {
                    return;
                }
                if !crate::os::microphone(0) {
                    return;
                }
                self.stop_audio();
                let choice = self.choice(0);
                let seconds = self.max_recording.min(1200);
                let limit = if self.d.max_file == 0 { u64::MAX } else { self.d.max_file };
                let (tx, done) = mpsc::channel();
                let ctl = Arc::new(Control::default());
                self.recorder = Some(Box::new(Recorder {
                    ctl: ctl.clone(),
                    done,
                    wake: Some(Instant::now() + TICK),
                    take: None,
                    frames: 0,
                }));
                spawn("record", move || {
                    let _ = tx.send(record(choice, &ctl, seconds, limit));
                });
            }
            Record::Stop => {
                if let Some(r) = &self.recorder {
                    r.ctl.stop.store(true, Relaxed);
                }
            }
            Record::Discard => {
                self.recorder = None;
                if self.player.as_ref().is_some_and(|p| p.url.is_empty()) {
                    self.player = None;
                }
            }
            Record::Send => {
                if !self.can_record() {
                    return self.say("You can't send a voice message here.");
                }
                let wait = self.slow_left(self.chan);
                if wait > 0 {
                    return self.say(format!("Slow mode: wait {}.", crate::compose::wait_text(wait)));
                }
                let Some(t) = self.recorder.as_ref().and_then(|r| r.take.as_ref()) else { return };
                let file = json!({"id": 0, "filename": NAME, "duration": t.duration,
                    "waveform": crate::prefs::base64(&t.wave)});
                let body = json!({"flags": super::VOICE_MESSAGE, "attachments": [file]});
                let files = vec![(NAME.into(), Source::Memory(t.bytes.clone()))];
                self.stop_audio();
                self.post(body, files, String::new());
                self.save_drafts();
            }
        }
        self.all();
    }

    pub fn record_tick(&mut self, now: Instant) {
        if self.recorder.is_none() {
            return;
        }
        if !self.can_record() {
            return self.record_click(Record::Discard);
        }
        let Some(r) = self.recorder.as_mut().filter(|r| r.wake.is_some_and(|w| w <= now)) else { return };
        let before = r.frames / 50;
        r.frames = r.ctl.frames.load(Relaxed);
        match r.done.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                r.wake = Some(now + TICK);
                if before == r.frames / 50 {
                    return;
                }
            }
            Ok(Ok(t)) => {
                r.wake = None;
                r.take = Some(t);
            }
            other => {
                self.recorder = None;
                let why = other.ok().and_then(Result::err).unwrap_or_else(|| "Try recording again.".into());
                self.say(format!("Couldn't record. {why}"));
            }
        }
        self.all();
    }

    pub fn record_view(&mut self, cv: &mut Canvas, r: Rect) {
        let gap = self.px(6.0);
        let width = self.px(74.0);
        let button = |n| Rect::new(r.right() - width - n * (width + gap), r.y + gap, width, r.h - 2 * gap);
        self.button(cv, button(1), "Discard", Act::Record(Record::Discard), false);
        let end = button(1).x - gap;
        let Some(rec) = &self.recorder else { return };
        if let Some(t) = &rec.take {
            let clip = Clip {
                inline: true,
                url: String::new(),
                original: String::new(),
                name: "Voice message".into(),
                wave: t.wave.clone(),
                duration: t.duration,
            };
            self.audio_view(cv, Rect::new(r.x, r.y, end - r.x, r.h), r, &clip, 0);
            self.button(cv, button(0), "Send", Act::Record(Record::Send), true);
        } else {
            let time = format!("Recording  {}", clock(rec.frames as u64 / 50));
            self.txt(cv, &time, r.x + gap, r.y + r.h / 2, end - r.x - gap, Face::Ui, self.theme.colors.danger);
            self.button(cv, button(0), "Stop", Act::Record(Record::Stop), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::decode::Track;

    #[test]
    fn waveform_has_fluxer_scale_and_limits() {
        let p = [[0.0; 10], [1.0; 10], [16.0; 10]].concat();
        assert_eq!(waveform(&p), [0, 128, 255]);
        assert_eq!(waveform(&[0.0; 21]), [0, 0, 0]);
        assert_eq!(waveform(&[1.0; 3000]), vec![255; 256]);
    }

    #[test]
    fn a_generated_second_round_trips_as_a_voice_message() {
        let Ok(_) = Opus::load() else { return };
        let choice = voice::Choice {
            ports: voice::Ports { tone: Some(440), ..Default::default() },
            gain: 100,
            ..Default::default()
        };
        let take = record(choice, &Control::default(), 1, 1 << 20).unwrap();
        assert_eq!(take.duration, 1);
        assert_eq!(take.wave.len(), 10);
        assert!(take.wave.contains(&255));
        assert!(take.bytes.len() < 10000);
        let mut track = Track::open(&take.bytes).unwrap();
        assert_eq!(track.len(), RATE);
        let mut mix = [0.; STEP * 2];
        for i in 0..100 {
            track.fill(i * STEP, &mut mix).unwrap();
            assert!(mix.iter().any(|s| s.abs() > 0.02));
        }
    }
}
