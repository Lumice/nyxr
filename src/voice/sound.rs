//! The two threads that never wait for the network: one listens to the microphone,
//! takes out the echo and the noise, evens it out and packs it, the other mixes
//! everyone and plays that.

use super::cues::{Cues, Turn, TAIL};
use super::lib::Opus;
use super::line::Line;
use crate::denoise::{Denoiser, STEP};
use crate::echo::{Echo, Played};
use crate::os::Sound;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Above this a step counts as talking: -45 dB.
const TALKING: f32 = 0.0056;
/// How long someone still counts as talking after the last sound.
const HOLD: Duration = Duration::from_millis(300);
/// How long we are still heard after the key is let go, so that no word is cut short.
const LINGER: Duration = Duration::from_millis(200);

/// Together with a user, this stands for the sound of the screen they share.
pub const SCREEN: u64 = 1 << 62;

/// What the threads of a call share.
#[derive(Default)]
pub struct Shared {
    pub over: AtomicBool,
    #[cfg(target_os = "android")]
    pub opening: Mutex<Option<std::net::TcpStream>>,
    pub muted: AtomicBool,
    pub deaf: AtomicBool,
    /// Whether the server lets us speak. Until then the microphone stays closed.
    pub speak: AtomicBool,
    /// Whether a key has to be held to be heard, and whether it is.
    pub push: AtomicBool,
    pub held: AtomicBool,
    /// How loud our own voice is sent, in percent.
    pub gain: AtomicI32,
    pub output: AtomicI32,
    pub lift: AtomicBool,
    /// How much of the noise is taken out, in percent.
    pub clean: AtomicI32,
    pub echo: AtomicBool,
    /// What the speakers got, for the microphone to leave out.
    pub played: Mutex<Played>,
    /// For tests: the way from the speakers to the microphone.
    pub air: Mutex<Option<Played>>,
    pub bits: AtomicI32,
    pub ports: Mutex<Ports>,
    pub quality: Arc<Mutex<super::Quality>>,
    /// How much we have recorded, in samples. It goes on when the microphone changes.
    pub clock: AtomicU64,
    /// Counts up when `ports` changes.
    pub turn: AtomicU32,
    /// The same as `Voice::peak` for our own voice, as the bits of a float.
    pub own_peak: AtomicU32,
    /// Everyone's sound, by the name of the track.
    pub lines: Mutex<HashMap<String, Voice>>,
    pub cues: Arc<Cues>,
}

pub struct Voice {
    pub user: u64,
    pub line: Line,
    pub heard: Option<Instant>,
    /// The loudest step since someone asked, see `Shared::levels`.
    pub peak: f32,
}

/// 20 ms of our own voice.
pub struct Frame {
    /// When it was said, in samples.
    pub time: u64,
    pub data: Vec<u8>,
    /// In dB below the loudest there is.
    pub db: i8,
    pub talking: bool,
}

/// Where sound comes from and goes to.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Ports {
    pub mic: String,
    pub out: String,
    /// For tests: a tone of this pitch instead of a microphone, and nothing is played.
    pub tone: Option<u32>,
    /// For tests: a file for what would be played.
    pub file: String,
    /// For tests: the microphone hears the speakers.
    pub echo: bool,
    /// For tests: how long the microphone takes for each answer.
    pub hangs: Duration,
}

impl Ports {
    /// No real sound at all. NYXR_TONE can hold a pitch, a file for what is heard,
    /// and "echo".
    pub fn test() -> Ports {
        let v = std::env::var("NYXR_TONE").unwrap_or_default();
        let (pitch, file) = v.split_once(' ').unwrap_or((&v, ""));
        let (file, echo) = file.strip_suffix(" echo").map_or((file, false), |f| (f, true));
        Ports { tone: Some(pitch.parse().unwrap_or(440)), file: file.into(), echo, ..Ports::default() }
    }
}

/// Keeps pace for a stream that isn't real.
struct Pace(Instant);

impl Pace {
    fn step(&mut self) {
        self.0 += Duration::from_millis(10);
        std::thread::sleep(self.0.saturating_duration_since(Instant::now()));
    }
}

/// Brings a voice to an even loudness: slowly up when it is quiet, quickly down
/// when it is loud, and not at all while nobody talks.
struct Even(f32);

impl Even {
    fn run(&mut self, x: &mut [f32], rms: f32) {
        let from = self.0;
        if rms > TALKING {
            let want = (0.1 / rms).clamp(0.5, 6.0);
            self.0 += (want - self.0) * if want < self.0 { 0.05 } else { 0.004 };
        }
        let n = x.len() as f32;
        for (i, s) in x.iter_mut().enumerate() {
            *s = soft(*s * (from + (self.0 - from) * i as f32 / n));
        }
    }
}

/// Bends what is too loud instead of cutting it off.
pub fn soft(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.8 {
        x
    } else {
        (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh()).copysign(x)
    }
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|s| s * s).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

/// Takes the noise out, evens the voice out and gives it the loudness that was chosen.
fn polish(step: &mut [f32; STEP], clean: &mut Option<Denoiser>, even: &mut Even, sh: &Shared) {
    let strength = sh.clean.load(Relaxed);
    if strength > 0 {
        clean.get_or_insert_with(Denoiser::new).run(step, strength);
    } else {
        *clean = None;
    }
    let loud = rms(step);
    even.run(step, loud);
    let gain = sh.gain.load(Relaxed) as f32 / 100.0;
    if gain != 1.0 {
        step.iter_mut().for_each(|s| *s = soft(*s * gain));
    }
}

/// Reads the microphone until the call is over or another is chosen. Returns why it
/// stopped, if that was a problem.
pub fn listen(opus: Opus, sh: &Shared, turn: u32, mut send: impl FnMut(Frame)) -> Result<(), String> {
    // A phone can join before the microphone permission has been granted.
    let ready =
        || sh.speak.load(Relaxed) && crate::os::has_focus() && !(crate::os::CLOSE_MUTED_MIC && sh.muted.load(Relaxed));
    while !ready() {
        if !sh.wants(turn) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let ports = sh.ports.lock().unwrap().clone();
    let mut mic = if ports.tone.is_none() { Some(Sound::open(true, &ports.mic)?) } else { None };
    let mut pace = Pace(Instant::now());
    let mut bits = sh.bits.load(Relaxed);
    let mut enc = opus.encoder(bits)?;
    let mut clean: Option<Denoiser> = None;
    let mut echo: Option<Echo> = None;
    *sh.air.lock().unwrap() = ports.echo.then(|| Played::later(9));
    let mut even = Even(1.0);
    let mut step = [0.0; STEP];
    let mut frame = Vec::with_capacity(2 * STEP);
    let (mut phase, mut quiet) = (0.0f32, 0);
    let mut held: Option<Instant> = None;
    let mut tail = 0;
    // Another device has another clock.
    *sh.played.lock().unwrap() = Played::default();
    while sh.wants(turn) && ready() {
        match &mut mic {
            Some(m) => {
                if !m.read(&mut step) {
                    return Err("the microphone stopped".into());
                }
            }
            None => {
                std::thread::sleep(ports.hangs);
                pace.step();
                tone(&mut step, &mut phase, ports.tone);
                if let Some(air) = &mut *sh.air.lock().unwrap() {
                    step.iter_mut().zip(air.take()).for_each(|(s, e)| *s += e * 0.7);
                }
            }
        }
        // It may have hung for long, and another has its place.
        if !sh.wants(turn) {
            break;
        }
        let time = sh.clock.fetch_add(STEP as u64, Relaxed);
        if sh.echo.load(Relaxed) {
            // Also while muted: that is a good time to learn how the room sounds.
            let far = sh.played.lock().unwrap().take();
            echo.get_or_insert_with(Echo::new).run(&far, &mut step);
        } else {
            echo = None;
        }
        if sh.held.load(Relaxed) {
            held = Some(Instant::now());
        }
        let shut = sh.push.load(Relaxed) && held.is_none_or(|t| t.elapsed() > LINGER);
        if !crate::os::has_focus() || sh.muted.load(Relaxed) || (shut && tail == 0) {
            tail = 0;
            if clean.is_some() || !frame.is_empty() || quiet == 0 {
                quiet = 1;
                send(Frame { time, data: vec![], db: -127, talking: false });
            }
            // Forget what the network remembers, and its memory with it.
            clean = None;
            frame.clear();
            continue;
        }
        if shut {
            // An empty frame stays local. End push-to-talk with three quiet
            // packets instead, so the receiver won't conceal a loss with the
            // last syllable. No microphone samples enter these packets.
            clean = None;
            step.fill(0.);
            frame.fill(0.);
        } else {
            polish(&mut step, &mut clean, &mut even, sh);
            tail = 3;
        }
        frame.extend(step);
        if frame.len() < 2 * STEP {
            continue;
        }
        if shut {
            tail -= 1;
        }
        // The timestamp belongs to the first of the two 10 ms steps.
        let time = time - STEP as u64;
        let want = sh.bits.load(Relaxed);
        if want != bits {
            bits = want;
            enc.bitrate(bits);
        }
        let loud = rms(&frame);
        sh.own_peak.fetch_max(loud.to_bits(), Relaxed);
        let data = enc.encode(&frame);
        frame.clear();
        let talking = loud > TALKING;
        // Opus gives one or two bytes when there is nothing worth sending.
        let Some(data) = data.filter(|d| d.len() > 2) else {
            quiet += 1;
            if quiet == 1 {
                send(Frame { time, data: vec![], db: -127, talking });
            }
            continue;
        };
        quiet = 0;
        let db = (20.0 * loud.max(1e-7).log10()).clamp(-127.0, 0.0) as i8;
        send(Frame { time, data, db, talking });
    }
    Ok(())
}

/// Calls and message playback use the same device, or a paced sink in scripts.
pub struct Speakers {
    device: Option<Sound>,
    file: Option<std::fs::File>,
    pace: Pace,
}

impl Speakers {
    pub fn open(ports: &Ports) -> Result<Self, String> {
        let device = if ports.tone.is_none() { Some(Sound::open(false, &ports.out)?) } else { None };
        let file = match ports.file.as_str() {
            "" => None,
            f => std::fs::File::create(f).ok(),
        };
        Ok(Self { device, file, pace: Pace(Instant::now()) })
    }

    /// One 10 ms step of stereo sound.
    pub fn write(&mut self, mix: &[f32; 2 * STEP]) -> Result<(), String> {
        if let Some(o) = &mut self.device {
            if !o.write(mix) {
                return Err("the speakers stopped".into());
            }
        } else {
            self.pace.step();
            if let Some(f) = &mut self.file {
                use std::io::Write;
                let _ = f.write_all(&mix.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>());
            }
        }
        Ok(())
    }
}

/// Plays everyone until the call is over or other speakers are chosen.
pub fn play(sh: &Shared, turn: u32) -> Result<(), String> {
    let ports = sh.ports.lock().unwrap().clone();
    let mut out = Speakers::open(&ports)?;
    let mut mix = [0.0; 2 * STEP];
    let mut cues: Option<Turn> = None;
    // Steps since the last sound of our own.
    let mut quiet = TAIL;
    loop {
        let over = sh.over.load(Relaxed);
        mix.fill(0.0);
        let now = Instant::now();
        let output = sh.output.load(Relaxed) as f32 / 100.;
        let lift = sh.lift.load(Relaxed);
        let mut lines = sh.lines.lock().unwrap();
        // A replaced speaker thread must never drain another block or feed
        // stale audio to the new microphone's echo canceller.
        if sh.turn.load(Relaxed) != turn {
            return Ok(());
        }
        for v in lines.values_mut() {
            v.line.play(&mut mix, now, output, lift && v.user & SCREEN == 0);
            if v.line.level > TALKING {
                v.heard = Some(now);
            }
            v.peak = v.peak.max(v.line.level);
        }
        drop(lines);
        if over || sh.deaf.load(Relaxed) {
            mix.fill(0.0);
        }
        // After the others, so that we hear them while deafened, and before what
        // echo removal is told.
        cues = cues.or_else(|| sh.cues.take());
        let sounds = cues.as_ref().is_some_and(|c| c.mix(&mut mix));
        quiet = if sounds { 0 } else { quiet.saturating_add(1) };
        // What sounds at the end is played out.
        if over && quiet > TAIL && cues.as_mut().is_none_or(Turn::over) {
            return Ok(());
        }
        for s in &mut mix {
            *s = soft(*s);
        }
        if sh.echo.load(Relaxed) {
            sh.played.lock().unwrap().push(&mix);
        }
        if let Some(air) = &mut *sh.air.lock().unwrap() {
            air.push(&mix);
        }
        if !crate::os::has_focus() {
            mix.fill(0.);
        }
        out.write(&mix)?;
    }
}

impl Shared {
    /// Whether the call goes on with the devices of this turn.
    fn wants(&self, turn: u32) -> bool {
        !self.over.load(Relaxed) && self.turn.load(Relaxed) == turn
    }

    /// Who can be heard right now.
    pub fn talking(&self) -> Vec<u64> {
        let now = Instant::now();
        let lines = self.lines.lock().unwrap();
        let mut v: Vec<u64> = lines
            .values()
            .filter(|v| v.user & SCREEN == 0 && v.heard.is_some_and(|t| now < t + HOLD))
            .map(|v| v.user)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// How loud everyone was since the last time this was asked, with 0 for ourselves.
    pub fn levels(&self) -> Vec<(u64, f32)> {
        let mut all = vec![(0, f32::from_bits(self.own_peak.swap(0, Relaxed)))];
        let mut lines = self.lines.lock().unwrap();
        all.extend(lines.values_mut().filter(|v| v.user & SCREEN == 0).map(|v| (v.user, std::mem::take(&mut v.peak))));
        all
    }
}

/// A microphone outside a call, for checking levels or recording a message.
pub struct Microphone {
    device: Option<Sound>,
    pitch: Option<u32>,
    pace: Pace,
    phase: f32,
    noise: Option<Denoiser>,
    even: Even,
    settings: Arc<Shared>,
}

impl Microphone {
    pub fn open(choice: &super::Choice) -> Result<Self, String> {
        let settings = Arc::new(Shared::default());
        settings.clean.store(choice.clean, Relaxed);
        settings.gain.store(choice.gain, Relaxed);
        Self::new(&choice.ports, settings)
    }

    fn new(ports: &Ports, settings: Arc<Shared>) -> Result<Self, String> {
        let device = if ports.tone.is_some() { None } else { Some(Sound::open(true, &ports.mic)?) };
        Ok(Self {
            device,
            pitch: ports.tone,
            pace: Pace(Instant::now()),
            phase: 0.0,
            noise: None,
            even: Even(1.0),
            settings,
        })
    }

    pub fn read(&mut self, step: &mut [f32; STEP]) -> Result<(), String> {
        if let Some(m) = &mut self.device {
            if !m.read(step) {
                return Err("the microphone stopped".into());
            }
        } else {
            self.pace.step();
            tone(step, &mut self.phase, self.pitch);
        }
        polish(step, &mut self.noise, &mut self.even, &self.settings);
        Ok(())
    }
}

/// A look at how loud the microphone is, without sending or playing it.
pub struct Check(Arc<Shared>);

impl Check {
    /// Says ten times a second how loud others would hear us, from 0 to 1.
    pub fn start(ports: Ports, clean: i32, gain: i32, tell: impl Fn(Result<f32, String>) + Send + 'static) -> Check {
        let sh = Arc::new(Shared::default());
        sh.clean.store(clean, Relaxed);
        sh.gain.store(gain, Relaxed);
        let s = sh.clone();
        crate::net::spawn("microphone", move || {
            let mut mic = match Microphone::new(&ports, s.clone()) {
                Ok(m) => m,
                Err(e) => return tell(Err(e)),
            };
            let (mut top, mut n) = (0.0f32, 0);
            let mut step = [0.0; STEP];
            while !s.over.load(Relaxed) {
                if let Err(e) = mic.read(&mut step) {
                    return tell(Err(e));
                }
                top = top.max(rms(&step));
                n += 1;
                if n == 10 {
                    tell(Ok(meter(top)));
                    (top, n) = (0.0, 0);
                }
            }
        });
        Check(sh)
    }
    pub fn gain(&self, percent: i32) {
        self.0.gain.store(percent, Relaxed);
    }
    pub fn clean(&self, percent: i32) {
        self.0.clean.store(percent, Relaxed);
    }
}

impl Drop for Check {
    fn drop(&mut self) {
        self.0.over.store(true, Relaxed);
    }
}

/// Loudness as the length of a bar: nothing at -60 dB, full at -6.
fn meter(rms: f32) -> f32 {
    ((20.0 * rms.max(1e-6).log10() + 60.0) / 54.0).clamp(0.0, 1.0)
}

/// For tests: the next step of a tone.
fn tone(step: &mut [f32; STEP], phase: &mut f32, pitch: Option<u32>) {
    for s in step {
        *phase = (*phase + pitch.unwrap_or(0) as f32 / 48000.0).fract();
        *s = (*phase * std::f32::consts::TAU).sin() * 0.3;
    }
}

/// Starts a thread for one of the two and passes on what goes wrong. A stream can
/// hang when a device disappears, so nobody waits for these threads, and when other
/// devices are chosen there are new ones.
pub fn start(
    name: &str,
    sh: Arc<Shared>,
    trouble: impl Fn(String) + Send + 'static,
    f: impl Fn(u32) -> Result<(), String> + Send + 'static,
) {
    let turn = sh.turn.load(Relaxed);
    crate::net::spawn(name, move || {
        while sh.wants(turn) {
            if let Err(e) = f(turn) {
                if !sh.wants(turn) {
                    return;
                }
                trouble(e);
                // The device may come back, or another take its place.
                std::thread::sleep(Duration::from_secs(3));
            }
        }
    });
}

/// The sound of a call that rings, until it is dropped.
pub struct Chime(Arc<AtomicBool>);

impl Chime {
    pub fn ring(device: &str, volume: i32, fluxer: bool) -> Option<Chime> {
        let over = Arc::new(AtomicBool::new(false));
        let (stop, device) = (over.clone(), device.to_string());
        crate::net::spawn("ring", move || {
            let Ok(mut out) = Sound::open(false, &device) else { return };
            let clip = fluxer.then(super::cues::incoming).flatten();
            let loud = volume as f32 / 100.0;
            // Two soft notes, then a rest.
            for i in 0u64.. {
                if stop.load(Relaxed) {
                    return;
                }
                let part = match &clip {
                    Some(c) => {
                        let at = i as usize * 2 * STEP % c.len();
                        std::array::from_fn(|n| soft(c[at + n] * loud))
                    }
                    None => note(i % 300, volume),
                };
                if !out.write(&part) {
                    return;
                }
            }
        });
        Some(Chime(over))
    }
}

/// 10 ms of the ringing sound, `step` steps after it began.
fn note(step: u64, volume: i32) -> [f32; 2 * STEP] {
    let mut out = [0.0; 2 * STEP];
    let gain = 0.12 * (volume as f32 / 100.);
    for (at, pitch) in [(0, 523.25), (18, 783.99), (60, 523.25), (78, 783.99)] {
        if step < at {
            continue;
        }
        for (i, f) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let t = ((step - at) as usize * STEP + i) as f32 / 48000.0;
            let x = (t * pitch * std::f32::consts::TAU).sin() * (t * 200.0).min(1.0) * (-t * 5.0).exp() * gain;
            f[0] += x;
            f[1] += x;
        }
    }
    out
}

impl Drop for Chime {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incoming_ringing_follows_the_sound_volume() {
        let normal = note(3, 100);
        assert!(rms(&normal) > 0.01);
        assert_eq!(note(3, 25), normal.map(|s| s * 0.25));
        assert_eq!(note(3, 200), normal.map(|s| s * 2.));
    }

    #[test]
    fn push_to_talk_ends_with_silence_on_the_wire() {
        let Ok(opus) = Opus::load() else { return };
        let sh = Shared::default();
        sh.ports.lock().unwrap().tone = Some(440);
        sh.speak.store(true, Relaxed);
        sh.push.store(true, Relaxed);
        sh.held.store(true, Relaxed);
        sh.gain.store(100, Relaxed);
        sh.bits.store(64000, Relaxed);
        let mut decoder = opus.decoder().unwrap();
        let mut last = vec![];
        let mut quiet = 0;
        listen(opus, &sh, 0, |f| {
            sh.held.store(false, Relaxed);
            if f.data.is_empty() || f.time > 48000 {
                sh.over.store(true, Relaxed);
                return;
            }
            last.clear();
            decoder.decode(&f.data, &mut last);
            if !f.talking {
                quiet += 1;
                assert_eq!(f.db, -127);
            }
        })
        .unwrap();
        assert_eq!(quiet, 3);
        assert!(rms(&last) < 0.001);
        let mut after = vec![];
        decoder.conceal(None, 960, &mut after);
        assert!(rms(&after) < 0.001);
    }

    #[test]
    fn replaced_speakers_do_not_consume_the_next_block() {
        let Ok(opus) = Opus::load() else { return };
        let sh = Shared::default();
        sh.ports.lock().unwrap().tone = Some(440);
        sh.turn.store(2, Relaxed);
        let mut line = Line::new(opus, 1.).unwrap();
        line.level = 0.25;
        sh.lines.lock().unwrap().insert("test".into(), Voice { user: 7, line, heard: None, peak: 0. });
        play(&sh, 1).unwrap();
        assert_eq!(sh.lines.lock().unwrap()["test"].line.level, 0.25);
    }

    #[test]
    fn a_quiet_voice_gets_louder_and_a_loud_one_never_clips() {
        let tone = |a: f32| (0..480).map(|i| (i as f32 * 0.0576).sin() * a).collect::<Vec<f32>>();
        let level = |a: f32| {
            let mut e = Even(1.0);
            let mut last = vec![];
            for _ in 0..2000 {
                last = tone(a);
                let r = rms(&last);
                e.run(&mut last, r);
            }
            assert!(last.iter().all(|s| s.abs() <= 1.0));
            rms(&last)
        };
        assert!((0.09..0.11).contains(&level(0.03)), "{}", level(0.03));
        assert!(level(1.0) < 0.4);
        // Nothing but a hum: left alone.
        assert!(level(0.002) < 0.002);
    }
}
