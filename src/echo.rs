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

const BINS: usize = STEP + 1;
/// How long a room answers, in steps.
const TAIL: usize = 16;
/// How late the sound can come back, in steps.
const LATEST: usize = 60;
/// The bins that are compared to find out how late: 200 Hz to 8 kHz.
const FROM: usize = 4;
const TO: usize = 160;

/// What was played and not yet compared with the microphone.
pub struct Played {
    queue: VecDeque<f32>,
    /// How much has to wait here so that uneven timing leaves no holes.
    spare: usize,
    flows: bool,
}

impl Default for Played {
    fn default() -> Played {
        Played { queue: VecDeque::new(), spare: 4 * STEP, flows: false }
    }
}

impl Played {
    /// For tests: comes out this many steps later.
    pub fn later(steps: usize) -> Played {
        Played { spare: steps * STEP, ..Played::default() }
    }

    /// Left and right in turn.
    pub fn push(&mut self, sound: &[f32]) {
        self.queue.extend(sound.as_chunks::<2>().0.iter().map(|s| (s[0] + s[1]) / 2.0));
        // The microphone doesn't listen at the moment.
        if self.queue.len() > self.spare + 30 * STEP {
            self.queue.drain(..self.queue.len() - self.spare);
        }
    }

    /// The next step, or silence while there is none.
    pub fn take(&mut self) -> [f32; STEP] {
        if !self.flows && self.queue.len() >= self.spare {
            self.queue.drain(..self.queue.len() - self.spare);
            self.flows = true;
        } else if self.flows && self.queue.len() < STEP {
            self.flows = false;
            self.spare = (self.spare + STEP).min(8 * STEP);
        }
        let mut out = [0.0; STEP];
        if self.flows {
            out.iter_mut().zip(self.queue.drain(..STEP)).for_each(|(o, s)| *o = s);
        }
        out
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
            for (i, rest) in self.rest.iter_mut().enumerate() {
                *rest = near[i] * self.window[STEP + i] * self.window[STEP + i];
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
        for ((w, p), x) in self.room.iter_mut().zip(&mut self.doubt).zip(self.played.range(late..)) {
            for k in 0..BINS {
                let m = p[k] * sure[k];
                let v = mul([x[k][0], -x[k][1]], e[k]);
                w[k] = [w[k][0] + m * v[0], w[k][1] + m * v[1]];
                p[k] *= 1.0 - 0.5 * m * power(x[k]);
                p[k] = KEEP * p[k] + (1.0 - KEEP) * power(w[k]) + 1e-9;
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
