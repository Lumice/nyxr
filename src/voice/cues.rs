//! The short sounds of the program itself: muting, joining, someone coming, a new
//! message. They are made here, note by note. In a call they go into the call's own
//! output after everyone's voice, so they are heard while deafened, echo removal knows
//! them, and nobody else gets them. Outside a call the speakers are opened for the
//! sound alone and closed right after it.

use super::sound::soft;
use crate::denoise::STEP;
use crate::os::Sound;
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cue {
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    /// We joined a call, or left it.
    Join,
    Leave,
    /// Someone else did.
    Came,
    Went,
    /// The call broke off.
    Lost,
    Ring,
    Message,
}

/// How long the last note rings, in ms.
const RING: u32 = 200;
/// Steps of silence after a sound, so that closing the speakers cuts nothing off.
pub const TAIL: u32 = 15;
/// More than this at once is only noise.
const MOST: usize = 3;
/// What could not be played for this long is old news.
const STALE: Duration = Duration::from_secs(1);

impl Cue {
    /// When each note begins, in ms, and its pitch. Opposites are each other backwards.
    fn notes(self) -> &'static [(u32, f32)] {
        match self {
            Cue::Mute => &[(0, 587.33), (70, 392.0)],
            Cue::Unmute => &[(0, 392.0), (70, 587.33)],
            Cue::Deafen => &[(0, 587.33), (60, 392.0), (120, 293.66)],
            Cue::Undeafen => &[(0, 293.66), (60, 392.0), (120, 587.33)],
            Cue::Join => &[(0, 392.0), (80, 523.25), (160, 659.26)],
            Cue::Leave => &[(0, 659.26), (80, 523.25), (160, 392.0)],
            Cue::Came => &[(0, 587.33), (80, 880.0)],
            Cue::Went => &[(0, 880.0), (80, 587.33)],
            Cue::Lost => &[(0, 440.0), (120, 440.0), (240, 329.63)],
            Cue::Ring => &[(0, 523.25), (150, 523.25)],
            Cue::Message => &[(0, 1046.5), (90, 1318.51)],
        }
    }

    fn steps(self) -> u32 {
        self.notes().last().map_or(0, |n| n.0 + RING) / 10
    }

    /// Adds 10 ms of it to `out`, `step` steps after it began: left and right in turn.
    fn add(self, step: u32, volume: f32, out: &mut [f32]) {
        for &(at, pitch) in self.notes() {
            // The ear hears low notes less well.
            let loud = 0.13 * (1.0 + (440.0 / pitch).powi(2)).sqrt();
            for (i, f) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let n = (step as usize * STEP + i) as i32 - (at * 48) as i32;
                let left = (RING * 48) as i32 - n;
                if n < 0 || left <= 0 {
                    continue;
                }
                let t = n as f32 / 48000.0;
                let turn = t * pitch * std::f32::consts::TAU;
                let tone = turn.sin() + 0.2 * (2.0 * turn).sin() * (-t * 30.0).exp();
                // Soft at both ends: 6 ms to rise, and nothing left to click at the end.
                let shape = (t / 0.006).min(1.0) * (-t * 20.0).exp() * (left as f32 / 1920.0).min(1.0);
                let x = tone * shape * loud * volume;
                f[0] += x;
                f[1] += x;
            }
        }
    }
}

/// The sounds that are playing, for whoever has the speakers open.
#[derive(Default)]
pub struct Cues {
    now: Mutex<Now>,
    /// In percent.
    pub volume: AtomicI32,
}

#[derive(Default)]
struct Now {
    /// Each with the step it is at and when it was asked for.
    list: Vec<(Cue, u32, Instant)>,
    /// Whether someone plays them. Only one may, or each would get half.
    taken: bool,
}

/// The right to play the sounds, until it is dropped.
pub struct Turn {
    cues: Arc<Cues>,
    held: bool,
}

impl Cues {
    pub fn add(&self, c: Cue) {
        let list = &mut self.now.lock().unwrap().list;
        if list.len() < MOST {
            list.push((c, 0, Instant::now()));
        }
    }

    pub fn take(self: &Arc<Cues>) -> Option<Turn> {
        let was = std::mem::replace(&mut self.now.lock().unwrap().taken, true);
        (!was).then(|| Turn { cues: self.clone(), held: true })
    }

    /// Plays what was added on speakers of its own, unless someone plays it already.
    pub fn alone(self: &Arc<Cues>, device: &str) {
        let Some(mut turn) = self.take() else { return };
        let device = device.to_string();
        crate::net::spawn("sound", move || {
            let Ok(mut out) = Sound::open(false, &device) else {
                return turn.cues.now.lock().unwrap().list.clear();
            };
            let mut quiet = 0;
            while !(quiet > TAIL && turn.over()) {
                let mut mix = [0.0; 2 * STEP];
                quiet = if turn.mix(&mut mix) { 0 } else { quiet + 1 };
                mix.iter_mut().for_each(|s| *s = soft(*s));
                if !out.write(&mix) {
                    return;
                }
            }
            drop(out);
            crate::give_back_memory();
        });
    }
}

impl Turn {
    /// Adds the next 10 ms to `out`. Says whether there was anything.
    pub fn mix(&self, out: &mut [f32]) -> bool {
        let volume = self.cues.volume.load(Relaxed) as f32 / 100.0;
        let list = &mut self.cues.now.lock().unwrap().list;
        list.retain(|(_, step, asked)| *step > 0 || asked.elapsed() < STALE);
        for (c, step, _) in list.iter_mut() {
            c.add(*step, volume, out);
            *step += 1;
        }
        let any = !list.is_empty();
        list.retain(|(c, step, _)| *step < c.steps());
        any
    }

    /// Ends the turn if nothing was added in the meantime.
    pub fn over(&mut self) -> bool {
        let mut now = self.cues.now.lock().unwrap();
        self.held = !now.list.is_empty();
        now.taken = self.held;
        !self.held
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if self.held {
            self.cues.now.lock().unwrap().taken = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Cue; 11] = [
        Cue::Mute,
        Cue::Unmute,
        Cue::Deafen,
        Cue::Undeafen,
        Cue::Join,
        Cue::Leave,
        Cue::Came,
        Cue::Went,
        Cue::Lost,
        Cue::Ring,
        Cue::Message,
    ];

    /// One side of a whole sound, played the way a call does.
    fn whole(c: Cue, volume: i32) -> Vec<f32> {
        let cues = Arc::new(Cues::default());
        cues.volume.store(volume, Relaxed);
        cues.add(c);
        let turn = cues.take().unwrap();
        let mut all = vec![];
        loop {
            let mut mix = [0.0; 2 * STEP];
            if !turn.mix(&mut mix) {
                return all;
            }
            assert!(mix.as_chunks::<2>().0.iter().all(|f| f[0] == f[1]));
            all.extend(mix.iter().step_by(2));
        }
    }

    /// The loudest 100 ms, in dB, with low notes counting less, as they do to the ear.
    fn loudness(x: &[f32]) -> f32 {
        let k = 1.0 / (1.0 + std::f32::consts::TAU * 500.0 / 48000.0);
        let (mut last, mut y) = (0.0, 0.0);
        let heard: Vec<f32> = x
            .iter()
            .map(|&s| {
                y = k * (y + s - last);
                last = s;
                y
            })
            .collect();
        let power = |w: &[f32]| w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32;
        10.0 * heard.windows(4800).step_by(480).map(power).fold(0.0, f32::max).log10()
    }

    #[test]
    fn sounds_are_short_and_soft_and_alike() {
        let all: Vec<f32> = ALL.iter().map(|c| loudness(&whole(*c, 100))).collect();
        println!("{all:.1?}");
        for (c, l) in ALL.iter().zip(&all) {
            let x = whole(*c, 100);
            let peak = x.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!((200..=450).contains(&(x.len() / 48)), "{c:?} is {} ms long", x.len() / 48);
            assert!((0.08..0.35).contains(&peak), "{c:?} peaks at {peak}");
            assert!((l + 27.0).abs() < 2.0, "{c:?} is at {l} dB");
            // No click at either end, nor in between.
            assert!(x[0].abs() < 1e-3 && x[x.len() - 1].abs() < 1e-3, "{c:?} is cut off");
            assert!(x.windows(2).all(|w| (w[0] - w[1]).abs() < 0.06), "{c:?} clicks");
        }
    }

    #[test]
    fn nothing_clips_at_the_loudest_setting() {
        let cues = Arc::new(Cues::default());
        cues.volume.store(200, Relaxed);
        (0..20).for_each(|_| cues.add(Cue::Lost));
        let turn = cues.take().unwrap();
        let mut n = 0;
        loop {
            // Someone shouts at the same time.
            let mut mix = [0.7; 2 * STEP];
            if !turn.mix(&mut mix) {
                break;
            }
            n += 1;
            assert!(mix.iter().all(|s| soft(*s).abs() <= 1.0));
        }
        assert_eq!(n, Cue::Lost.steps(), "many at once do not queue up");
        assert!(whole(Cue::Message, 0).iter().all(|s| *s == 0.0));
    }

    #[test]
    fn only_one_plays_them_and_old_ones_are_dropped() {
        let cues = Arc::new(Cues::default());
        let mut turn = cues.take().unwrap();
        assert!(cues.take().is_none());
        assert!(turn.over());
        let mut next = cues.take().unwrap();
        // Letting go of a turn that is over takes nothing from the next one.
        drop(turn);
        assert!(cues.take().is_none());
        cues.add(Cue::Came);
        assert!(!next.over() && cues.take().is_none());
        cues.now.lock().unwrap().list[0].2 -= STALE;
        assert!(!next.mix(&mut [0.0; 2 * STEP]));
        drop(next);
        assert!(cues.take().is_some());
    }
}
