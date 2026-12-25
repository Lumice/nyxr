//! Takes the sound of the speakers out of the microphone, so that the others in a
//! call don't hear themselves.
//!
//! Every 10 ms this does three things. It looks for what was played in what the
//! microphone hears, up to 600 ms later. From there on, a filter learns the way from
//! the speakers through the room to the microphone, and what it predicts is taken
//! away. This is a Kalman filter in the frequency domain, which knows how sure it is
//! of each number and so doesn't forget the room while you talk yourself. What is
//! left over, because no speaker is perfect, is turned down band by band.

use crate::denoise::{mul, Fft, Spec, STEP};
use std::collections::VecDeque;
use std::f32::consts::PI;
use std::time::{Duration, Instant};

const BINS: usize = STEP + 1;
/// How long a room answers, in steps.
const TAIL: usize = 16;
/// How late the sound can come back, in steps.
const LATEST: usize = 60;
/// The bins that are compared to find out how late: 200 Hz to 8 kHz.
const FROM: usize = 4;
const TO: usize = 160;

/// How many samples on each side are looked at to find what lies between two.
const REACH: usize = 8;

/// What was played and not yet compared with the microphone.
///
/// Speakers and microphone are often two devices, each with a clock of its own. One is
/// then a little faster, and the echo would move away from what was played, by as much
/// as a step each half minute. So this is stretched to the clock of the microphone.
pub struct Played {
    /// Begins `REACH - 1` samples early, for `between`.
    queue: VecDeque<f32>,
    /// How far the next sample lies between two of the queue.
    part: f64,
    /// How much has to wait here so that uneven timing leaves no holes.
    spare: usize,
    flows: bool,
    /// When something was last pushed.
    came: Option<Instant>,
    drift: Drift,
}

impl Default for Played {
    fn default() -> Played {
        Played {
            queue: VecDeque::new(),
            part: 0.0,
            spare: 4 * STEP,
            flows: false,
            came: None,
            drift: Drift {
                faster: 0.0,
                sure: [0.0, 0.0, Drift::USUAL * Drift::USUAL],
                level: 0.0,
                goal: 0.0,
                off: 0.0,
                seen: 0,
            },
        }
    }
}

impl Played {
    /// For tests: comes out this many steps later.
    pub fn later(steps: usize) -> Played {
        Played { spare: steps * STEP, ..Played::default() }
    }

    /// Left and right in turn.
    pub fn push(&mut self, sound: &[f32]) {
        self.push_at(sound, Instant::now());
    }

    /// The next step, or silence while there is none.
    pub fn take(&mut self) -> [f32; STEP] {
        self.take_at(Instant::now())
    }

    fn waits(&self) -> usize {
        self.queue.len().saturating_sub(REACH - 1)
    }

    /// Leaves only the newest.
    fn keep(&mut self, n: usize) {
        self.queue.drain(..self.waits().saturating_sub(n));
        self.part = 0.0;
        self.drift.seen = 0;
    }

    fn push_at(&mut self, sound: &[f32], now: Instant) {
        if self.queue.is_empty() {
            self.queue.resize(REACH - 1, 0.0);
        }
        self.queue.extend(sound.as_chunks::<2>().0.iter().map(|s| (s[0] + s[1]) / 2.0));
        self.came = Some(now);
        // The microphone doesn't listen at the moment.
        if self.waits() > self.spare + 30 * STEP {
            self.keep(self.spare);
        }
    }

    fn take_at(&mut self, now: Instant) -> [f32; STEP] {
        if !self.flows && self.waits() >= self.spare {
            self.keep(self.spare);
            self.flows = true;
        } else if self.flows && self.waits() < STEP + REACH + 2 {
            self.flows = false;
            self.spare = (self.spare + STEP).min(8 * STEP);
        }
        if !self.flows {
            return [0.0; STEP];
        }
        // The speakers go on between two pushes.
        let since =
            self.came.map_or(Duration::ZERO, |t| now.saturating_duration_since(t)).min(Duration::from_millis(40));
        let faster = self.drift.learn(self.waits() as f64 - self.part + since.as_secs_f64() * 48000.0);
        if self.drift.jumped() {
            let extra = (self.drift.level - self.drift.goal) as usize;
            self.queue.drain(..extra.min(self.waits() - STEP - REACH - 2));
            self.drift.level = self.drift.goal;
        }
        let go = STEP as f64 * (1.0 + faster);
        let (from, to) = (between(self.part), between(self.part + go - STEP as f64));
        let q = self.queue.make_contiguous();
        let out = std::array::from_fn(|i| {
            let t = i as f32 / STEP as f32;
            let near = q[i..i + 2 * REACH].iter().zip(from.iter().zip(&to));
            near.map(|(s, (a, b))| s * (a + (b - a) * t)).sum()
        });
        let end = self.part + go;
        self.queue.drain(..end as usize);
        self.part = end.fract();
        out
    }
}

/// How much each sample around counts for a place between the two in the middle.
fn between(part: f64) -> [f32; 2 * REACH] {
    let w: [f64; 2 * REACH] = std::array::from_fn(|i| {
        let x = std::f64::consts::PI * (i as f64 - (REACH - 1) as f64 - part);
        let near = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
        near * (x / (2.0 * REACH as f64 + 1.0)).cos().max(0.0).powi(2)
    });
    let all: f64 = w.iter().sum();
    w.map(|v| (v / all) as f32)
}

/// Finds out how much faster the speakers are from how much waits, which goes up and
/// down by much more than that. A Kalman filter again: the longer it has watched, the
/// less each look counts.
struct Drift {
    faster: f64,
    /// How wrong the level and `faster` may be, and how that goes together.
    sure: [f64; 3],
    level: f64,
    /// Where the level was when it was first known. It stays there.
    goal: f64,
    /// How far the level has been from what was expected of late.
    off: f64,
    /// Steps since the sound began to flow.
    seen: u32,
}

impl Drift {
    /// How uneven the timing is, in samples: about 3 ms.
    const UNEVEN: f64 = 144.0;
    /// How much two clocks may well differ.
    const USUAL: f64 = 1.5e-4;

    /// Takes the level before a step, and says how much more than a step to take.
    fn learn(&mut self, level: f64) -> f64 {
        let step = STEP as f64;
        if self.seen == 0 {
            (self.level, self.goal, self.off) = (level, level, 0.0);
            (self.sure[0], self.sure[1]) = (Self::UNEVEN * Self::UNEVEN, 0.0);
        }
        self.seen = self.seen.saturating_add(1);
        let [a, b, c] = self.sure;
        // Clocks change a little as they get warm.
        let (a, b, c) = (a + 2.0 * step * b + step * step * c, b + step * c, c + 2e-16);
        let miss = level - self.level;
        self.off += (miss - self.off) * 0.02;
        let miss = miss.clamp(-(step), step);
        let all = a + Self::UNEVEN * Self::UNEVEN;
        self.level += miss * a / all;
        self.faster = (self.faster + miss * b / all).clamp(-1e-3, 1e-3);
        self.sure = [a - a * a / all, b - a * b / all, c - b * b / all];
        if self.seen < 100 {
            self.goal = self.level;
        }
        // Back to where it was within minutes, too slowly to disturb the filter.
        let back = ((self.level - self.goal) / (step * 20000.0)).clamp(-5e-6, 5e-6);
        self.level -= step * back;
        self.faster + back
    }

    /// Whether the level has changed at once and stayed there. Then it has nothing to do
    /// with the clocks, or there is a new device with another one.
    fn jumped(&mut self) -> bool {
        if self.off.abs() < 240.0 || self.seen < 100 {
            return false;
        }
        self.level += self.off;
        self.off = 0.0;
        self.sure[2] = Self::USUAL * Self::USUAL;
        if self.level < self.goal + STEP as f64 / 2.0 {
            self.goal = self.level;
            return false;
        }
        true
    }
}

fn power(v: [f32; 2]) -> f32 {
    v[0] * v[0] + v[1] * v[1]
}

pub struct Echo {
    fft: Fft,
    window: Vec<f32>,
    /// The last step of what was played, heard, predicted and left.
    far: [f32; STEP],
    near: [f32; STEP],
    echo: [f32; STEP],
    left: [f32; STEP],
    rest: [f32; STEP],
    /// What was played, as spectra, newest first.
    played: VecDeque<Spec>,
    /// How alike the microphone and what was played `n` steps before are.
    alike: Vec<Spec>,
    late: Option<usize>,
    room: Vec<Spec>,
    /// How wrong each number of `room` may be.
    doubt: Vec<Vec<f32>>,
    other: Vec<f32>,
    turn: usize,
    /// Steps since something was played.
    quiet: usize,
    /// The power before and after taking the echo away, on average.
    was: f32,
    is: f32,
    /// Where the bands begin and end.
    edges: Vec<usize>,
    bands: Vec<Band>,
    bins: Vec<Bin>,
}

impl Echo {
    pub fn new() -> Echo {
        let mut edges = vec![1];
        while *edges.last().unwrap() < BINS {
            let e = *edges.last().unwrap();
            edges.push((e + 4.max(e / 5)).min(BINS));
        }
        let zero = || vec![[0.0; 2]; BINS];
        Echo {
            fft: Fft::new(),
            window: (0..2 * STEP).map(|i| (PI * (i as f32 + 0.5) / 960.0).sin()).collect(),
            far: [0.0; STEP],
            near: [0.0; STEP],
            echo: [0.0; STEP],
            left: [0.0; STEP],
            rest: [0.0; STEP],
            played: (0..LATEST + TAIL).map(|_| zero()).collect(),
            alike: vec![vec![[0.0; 2]; TO - FROM]; LATEST],
            late: None,
            room: (0..TAIL).map(|_| zero()).collect(),
            doubt: vec![vec![1.0; BINS]; TAIL],
            other: vec![0.0; BINS],
            turn: 0,
            quiet: usize::MAX / 2,
            was: 0.0,
            is: 0.0,
            bands: vec![Band { least: 1.0, recent: 0.0, left: 0.0, echo: 0.0, both: 0.0, own: 0.0 }; edges.len() - 1],
            edges,
            bins: vec![Bin { noise: 1e-3, ..Bin::default() }; BINS],
        }
    }

    /// How late the echo is, in steps, once that is known.
    #[cfg(test)]
    pub fn late(&self) -> Option<usize> {
        self.late
    }

    fn both(&self, a: &[f32], b: &[f32]) -> Spec {
        self.fft.forth(&[a, b].concat())
    }

    /// Finds out how late the echo is. Each lag gets a score: how steady the phase
    /// between the two sounds is, over all bins where something was played.
    fn find(&mut self, near: &Spec) {
        let loud = self.played[0][FROM..TO].iter().map(|v| power(*v)).sum::<f32>() > 1e-3;
        if !loud && self.quiet > LATEST {
            return;
        }
        let mut best = (0.0, 0);
        let mut now = 0.0;
        for (lag, a) in self.alike.iter_mut().enumerate() {
            let mut sum = 0.0;
            for ((a, x), y) in a.iter_mut().zip(&self.played[lag][FROM..TO]).zip(&near[FROM..TO]) {
                let c = mul([x[0], -x[1]], *y);
                let size = (power(c) + 1e-9).sqrt();
                a[0] += (c[0] / size - a[0]) * 0.015;
                a[1] += (c[1] / size - a[1]) * 0.015;
                sum += power(*a);
            }
            let score = sum / (TO - FROM) as f32;
            if score > best.0 {
                best = (score, lag);
            }
            if self.late.is_some_and(|l| (l..l + 3).contains(&lag)) {
                now = score.max(now);
            }
        }
        let (score, lag) = best;
        // One step early, for what comes before the main sound.
        let lag = lag.saturating_sub(1);
        if score < 0.03 || self.late == Some(lag) || score < now * 1.5 {
            return;
        }
        match self.late {
            // The timing slipped: the room is the same, only later or earlier.
            Some(old) => {
                let by = lag as isize - old as isize;
                let zero = || vec![[0.0; 2]; BINS];
                let from = |i: usize| i.checked_add_signed(by).filter(|i| *i < TAIL);
                self.room = (0..TAIL).map(|i| from(i).map_or_else(zero, |j| self.room[j].clone())).collect();
                self.doubt.iter_mut().flatten().for_each(|p| *p = p.max(0.1));
            }
            None => self.doubt.iter_mut().flatten().for_each(|p| *p = 1.0),
        }
        self.late = Some(lag);
    }

    /// Replaces a step from the microphone with the one before it, without echo.
    pub fn run(&mut self, far: &[f32; STEP], near: &mut [f32; STEP]) {
        self.quiet = if far.iter().all(|v| v.abs() < 1e-5) { self.quiet.saturating_add(1) } else { 0 };
        if self.quiet > LATEST + TAIL {
            // Nothing can come back.
            let out = self.left;
            self.left = *near;
            self.near = *near;
            self.echo.fill(0.0);
            for ((rest, x), w) in self.rest.iter_mut().zip(near.iter()).zip(&self.window[STEP..]) {
                *rest = x * w * w;
            }
            *near = out;
            return;
        }
        let x = self.both(&self.far, far);
        self.far = *far;
        self.played.pop_back();
        self.played.push_front(x);
        let y = self.both(&self.near, near);
        self.near = *near;
        self.find(&y);

        let mut echo = [0.0; STEP];
        if let Some(late) = self.late {
            let mut sum = vec![[0.0; 2]; BINS];
            for (w, x) in self.room.iter().zip(self.played.range(late..)) {
                for ((s, w), x) in sum.iter_mut().zip(w).zip(x) {
                    let v = mul(*w, *x);
                    *s = [s[0] + v[0], s[1] + v[1]];
                }
            }
            echo.copy_from_slice(&self.fft.back(&sum)[STEP..]);
            let left: [f32; STEP] = std::array::from_fn(|i| near[i] - echo[i]);
            self.learn(late, &left);
            // If the guess makes it worse for a while, start over.
            let sum = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>();
            let (was, is) = (sum(near), sum(&left));
            self.was += (was - self.was) * 0.02;
            self.is += (is - self.is) * 0.02;
            if self.is > self.was * 1.5 + 1e-4 {
                (self.was, self.is) = (0.0, 0.0);
                self.room.iter_mut().flatten().for_each(|w| *w = [0.0; 2]);
                self.doubt.iter_mut().flatten().for_each(|p| *p = 1.0);
            }
        }
        let left: [f32; STEP] = std::array::from_fn(|i| near[i] - echo[i]);
        self.soften(&left, &echo, near);
    }

    fn learn(&mut self, late: usize, left: &[f32; STEP]) {
        let e = self.both(&[0.0; STEP], left);
        let mut sure = vec![0.0; BINS];
        for (p, x) in self.doubt.iter().zip(self.played.range(late..)) {
            for ((s, p), x) in sure.iter_mut().zip(p).zip(x) {
                *s += p * power(*x);
            }
        }
        for ((o, e), s) in self.other.iter_mut().zip(&e).zip(&mut sure) {
            *o += (power(*e) - *o) * 0.2;
            *s = 1.0 / (0.5 * *s + *o + 1e-6);
        }
        // Rooms change: people move, and so do laptops.
        const KEEP: f32 = 0.996;
        // The clocks never fit to the sample, so the echo creeps over the edge of a step
        // now and then. Where it goes next must not count as known to be silent.
        const BESIDE: f32 = 0.1;
        let mut before = [0.0f32; BINS];
        for i in 0..TAIL {
            let (w, next) = self.room[i..].split_first_mut().expect("there are TAIL");
            let (p, x) = (&mut self.doubt[i], &self.played[late + i]);
            for k in 0..BINS {
                let own = power(w[k]);
                let beside = before[k].max(next.first().map_or(0.0, |n| power(n[k])));
                before[k] = own;
                let m = p[k] * sure[k];
                let v = mul([x[k][0], -x[k][1]], e[k]);
                w[k] = [w[k][0] + m * v[0], w[k][1] + m * v[1]];
                p[k] *= 1.0 - 0.5 * m * power(x[k]);
                p[k] = KEEP * p[k] + (1.0 - KEEP) * power(w[k]).max(BESIDE * beside) + 1e-9;
            }
        }
        // A step of the room must stay a step long. Two take their turn each time.
        for _ in 0..2 {
            self.turn = (self.turn + 1) % TAIL;
            let mut t = self.fft.back(&self.room[self.turn]);
            t[STEP..].fill(0.0);
            self.room[self.turn] = self.fft.forth(&t);
        }
    }

    /// Turns down what is mostly echo, and puts out the step before.
    fn soften(&mut self, left: &[f32; STEP], echo: &[f32; STEP], out: &mut [f32; STEP]) {
        let cut =
            |a: &[f32], b: &[f32]| -> Vec<f32> { a.iter().chain(b).zip(&self.window).map(|(v, w)| v * w).collect() };
        let mut e = self.fft.forth(&cut(&self.left, left));
        let y = self.fft.forth(&cut(&self.echo, echo));
        self.left = *left;
        self.echo = *echo;
        if self.late.is_some() {
            for (b, band) in self.bands.iter_mut().zip(self.edges.windows(2)) {
                let band = band[0]..band[1];
                let sum = |s: &Spec| s[band.clone()].iter().map(|v| power(*v)).sum::<f32>();
                let leak = b.leak(sum(&e), sum(&y));
                for ((bin, e), y) in self.bins[band.clone()].iter_mut().zip(&mut e[band.clone()]).zip(&y[band]) {
                    let g = bin.gain(power(*e), power(*y), leak);
                    *e = [e[0] * g, e[1] * g];
                }
            }
        }
        let t = self.fft.back(&e);
        for i in 0..STEP {
            out[i] = t[i] * self.window[i] + self.rest[i];
            self.rest[i] = t[STEP + i] * self.window[STEP + i];
        }
    }
}

/// Learns what part of the predicted echo is still there after it was taken away.
#[derive(Clone)]
struct Band {
    /// The smallest ratio of late between what is left and what was predicted.
    least: f32,
    recent: f32,
    // How the two go up and down together: averages, and how they vary.
    left: f32,
    echo: f32,
    both: f32,
    own: f32,
}

impl Band {
    fn leak(&mut self, left: f32, echo: f32) -> f32 {
        self.recent = echo.max(self.recent * TRAIL);
        if self.recent > 1e-6 {
            let now = left / self.recent;
            let to =
                if now < self.least { self.least + (now - self.least) * 0.2 } else { (self.least * 1.01).min(now) };
            self.least = to.clamp(1e-5, 4.0);
        }
        if echo > 1e-6 {
            const K: f32 = 0.03;
            self.left += (left - self.left) * K;
            self.echo += (echo - self.echo) * K;
            let (l, e) = (left - self.left, echo - self.echo);
            self.both += (l * e - self.both) * K;
            self.own += (e * e - self.own) * K;
        }
        // Your own voice doesn't follow the echo, so it doesn't count as a leak.
        let follows = (self.both / (self.own + 1e-12)).clamp(0.0, 1.0);
        // Better a little too much than an echo that can be heard.
        (2.0 * self.least).max(5.0 * follows)
    }
}

/// How much the echo of a step before still counts: the room goes on for a while.
const TRAIL: f32 = 0.8;

#[derive(Clone, Default)]
struct Bin {
    echo: f32,
    /// The power that got through in the last step.
    voice: f32,
    /// The noise in the room. Echo is turned down to this and no further, because
    /// holes in the noise are as easy to hear as the echo.
    noise: f32,
    slow: f32,
}

impl Bin {
    fn gain(&mut self, left: f32, echo: f32, leak: f32) -> f32 {
        self.echo = echo.max(self.echo * TRAIL);
        self.slow += (left - self.slow) * 0.1;
        let noise =
            if self.slow < self.noise { self.noise + (self.slow - self.noise) * 0.3 } else { self.noise * 1.003 };
        self.noise = noise.max(1e-9);
        let echo = self.echo * leak + 1e-10;
        // Voice over echo, mostly from the last step, so that the gain is steady.
        let over = 0.95 * self.voice / echo + 0.05 * (left / echo - 1.0).max(0.0);
        let g = over / (1.0 + over);
        self.voice = g * g * left;
        g.max((self.noise / (left + 1e-9)).sqrt().min(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noise in syllables, the same for the same seed.
    fn talk(mut seed: u32, n: usize) -> Vec<f32> {
        let mut low = 0.0;
        let one = |i: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            low += (seed as f32 / u32::MAX as f32 - 0.5 - low) * 0.3;
            low * (i as f32 / 48000.0 * PI * 3.0).sin().powi(2)
        };
        (0..n).map(one).collect()
    }

    fn power(x: &[f32]) -> f32 {
        x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32
    }

    /// What a microphone hears of `far`: late, twice, and not quite clean.
    fn room(far: &[f32], late: usize) -> Vec<f32> {
        let at = |i: usize, by: usize| i.checked_sub(by).map_or(0.0, |i| (far[i] * 1.5).tanh());
        (0..far.len()).map(|i| 0.5 * at(i, late) - 0.2 * at(i, late + 1700)).collect()
    }

    fn run(far: &[f32], mic: &[f32]) -> (Vec<f32>, Option<usize>) {
        let mut e = Echo::new();
        let mut out = vec![];
        for (f, m) in far.as_chunks::<STEP>().0.iter().zip(mic.as_chunks::<STEP>().0) {
            let mut m = *m;
            e.run(f, &mut m);
            out.extend(m);
        }
        (out, e.late())
    }

    #[test]
    fn the_echo_goes_and_your_voice_stays() {
        let n = 4 * 48000;
        let (far, near) = (talk(1, n), talk(2, n));
        let echo = room(&far, 6000);
        let (out, late) = run(&far, &echo);
        assert!(late.is_some_and(|l| (10..=13).contains(&l)), "{late:?}");
        let after = |s: usize| power(&out[s * 48000..]) / power(&echo[s * 48000..]);
        assert!(after(1) < 0.01, "after a second {}", after(1));
        assert!(after(3) < 0.001, "in the end {}", after(3));

        // Both talk after two seconds.
        let mic: Vec<f32> = (0..n).map(|i| echo[i] + if i > n / 2 { near[i] } else { 0.0 }).collect();
        let (out, _) = run(&far, &mic);
        let (a, b) = (&near[n / 2 + 4800..n - STEP], &out[n / 2 + 4800 + STEP..]);
        let same = a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() / (power(a) * power(b)).sqrt() / a.len() as f32;
        assert!(same > 0.9, "like the voice alone: {same}");
    }

    #[test]
    fn without_an_echo_nothing_changes() {
        let n = 2 * 48000;
        let near = talk(2, n);
        // Headphones, and then nobody else in the call.
        for far in [talk(1, n), vec![0.0; n]] {
            let (out, late) = run(&far, &near);
            assert_eq!(late, None);
            assert!(out[STEP..].iter().zip(&near).all(|(a, b)| (a - b).abs() < 1e-4));
        }
    }

    #[test]
    fn it_finds_the_echo_again_when_the_timing_slips() {
        let n = 5 * 48000;
        let far = talk(1, n);
        let (a, b) = (room(&far, 6000), room(&far, 9500));
        let mic: Vec<f32> = (0..n).map(|i| if i < n * 2 / 5 { a[i] } else { b[i] }).collect();
        let (out, late) = run(&far, &mic);
        assert!(late.is_some_and(|l| (17..=20).contains(&l)), "{late:?}");
        assert!(power(&out[n - 48000..]) < power(&mic[n - 48000..]) * 0.01);
    }

    /// The sound `REACH - 1` samples after `t`, which may lie between two samples.
    fn at(far: &[f32], t: f64) -> f32 {
        let i = t as usize % (far.len() - 2 * REACH);
        far[i..].iter().zip(between(t.fract())).map(|(s, w)| s * w).sum()
    }

    #[test]
    fn two_clocks_that_differ_leave_no_echo() {
        // Four minutes of the speakers and the microphone, each a little early or late
        // every time. The filter only listens to the last ten seconds.
        let call = |ppm: f64| {
            let far = talk(1, 5 * 48000);
            let rate = 1.0 + ppm / 1e6;
            let mut seed = 77u32;
            let mut uneven = || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                f64::from(seed) / f64::from(u32::MAX) * 0.006
            };
            let (mut p, mut e, began) = (Played::default(), Echo::new(), Instant::now());
            let time = |s: f64| began + Duration::from_secs_f64(s);
            let (mut pushed, mut next) = (0, 0.0);
            let (mut heard, mut left, mut places) = (0.0, 0.0, vec![]);
            const ALL: usize = 24000;
            for i in 0..ALL {
                let now = i as f64 * 0.01 + 0.01 + uneven();
                while next <= now {
                    let one = |k| [far[(pushed * STEP + k) % (far.len() - 2 * REACH)]; 2];
                    p.push_at(&(0..STEP).flat_map(one).collect::<Vec<f32>>(), time(next));
                    pushed += 1;
                    next = pushed as f64 * 0.01 / rate + uneven();
                }
                let far_now = p.take_at(time(now));
                // How much earlier than the microphone, in samples.
                let place = (pushed * STEP) as f64 - p.waits() as f64 + p.part - (i * STEP) as f64 * rate;
                if i > 6000 {
                    places.push(place);
                }
                if i < ALL - 1000 {
                    continue;
                }
                let mut mic: [f32; STEP] = std::array::from_fn(|k| {
                    let t = ((i * STEP + k) as f64 - 3840.0) * rate;
                    0.5 * at(&far, t) - 0.2 * at(&far, t - 1700.0)
                });
                heard += if i < ALL - 300 { 0.0 } else { power(&mic) };
                e.run(&far_now, &mut mic);
                left += if i < ALL - 300 { 0.0 } else { power(&mic) };
            }
            let least = places.iter().copied().fold(f64::MAX, f64::min);
            let most = places.iter().copied().fold(f64::MIN, f64::max);
            let step = places.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
            (left / heard, most - least, step)
        };
        std::thread::scope(|s| {
            for ppm in [20.0, 100.0, -300.0, 300.0] {
                s.spawn(move || {
                    let (left, moved, step) = call(ppm);
                    assert!(left < 0.003, "{ppm} ppm: {left} of the echo is left");
                    // A millisecond in three minutes, and never enough at once to be heard.
                    assert!(moved < 48.0 && step < 0.1, "{ppm} ppm: moved by {moved}, {step} at once");
                });
            }
        });
    }

    #[test]
    fn an_echo_that_creeps_over_the_edge_of_a_step_stays_away() {
        // From just above four steps to just below, as clocks do within minutes.
        let far = talk(1, 18 * 48000);
        let (mut e, mut worst) = (Echo::new(), 0.0f32);
        let (mut heard, mut left) = (0.0, 0.0);
        for (i, f) in far.as_chunks::<STEP>().0.iter().enumerate() {
            let mut mic: [f32; STEP] = std::array::from_fn(|k| {
                let t = (i * STEP + k) as f64;
                let t = t - 1930.0 + 0.4 * t / 48000.0;
                let one = |t: f64| if t < 0.0 { 0.0 } else { at(&far, t) };
                0.5 * one(t) - 0.2 * one(t - 1700.0)
            });
            heard += power(&mic);
            e.run(f, &mut mic);
            left += power(&mic);
            if i % 200 == 199 {
                worst = if i > 600 { worst.max(left / heard) } else { 0.0 };
                (heard, left) = (0.0, 0.0);
            }
        }
        assert!(worst < 0.002, "{worst} of the echo came back");
    }

    #[test]
    fn what_was_played_too_much_goes_again() {
        // The microphone missed 60 ms. If they stayed here, the echo would come first.
        let (mut p, now) = (Played::default(), Instant::now());
        for i in 0..1500 {
            let now = now + Duration::from_millis(i * 10);
            (0..if i == 500 { 7 } else { 1 }).for_each(|_| p.push_at(&[0.5; 2 * STEP], now));
            p.take_at(now);
        }
        assert!(p.waits() < 5 * STEP, "{} samples wait", p.waits());
    }

    #[test]
    fn what_was_played_waits_for_the_microphone() {
        let mut p = Played::default();
        let two = |v: f32| [v; 4 * STEP];
        assert_eq!(p.take(), [0.0; STEP]);
        for i in 0..2 {
            p.push(&two(i as f32 + 1.0));
        }
        assert_eq!(p.take()[0], 1.0);
        // It ran out: silence until enough waits again.
        (0..3).for_each(|_| assert_eq!(p.take().len(), STEP));
        assert_eq!(p.take(), [0.0; STEP]);
        p.push(&two(3.0));
        assert_eq!(p.take(), [0.0; STEP]);
        // Nobody took anything for long: only the newest is kept.
        (0..100).for_each(|_| p.push(&two(4.0)));
        assert!(p.queue.len() < 40 * STEP);
        assert_eq!(p.take()[0], 4.0);
    }
}
