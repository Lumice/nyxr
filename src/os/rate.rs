//! Turns sound of any sample rate into the 48 kHz a call uses. CoreAudio hands over
//! what the microphone records at the microphone's own rate and nothing else.

/// Kernel points for each input sample. Between two of them we draw a line.
const FINE: usize = 256;

/// A windowed sinc that slides over the input. It keeps what it needs between
/// calls, so the pieces may have any length.
pub struct Rate {
    /// Input samples for each output sample.
    step: f64,
    /// Where the next output sample lies in `old`.
    at: f64,
    /// How far the kernel reaches to either side, in input samples.
    reach: usize,
    kernel: Vec<f32>,
    old: Vec<f32>,
}

impl Rate {
    pub fn new(from: f64) -> Rate {
        let step = from / 48000.0;
        // Coming from a higher rate, what 48 kHz can't hold has to go.
        let reach = (24.0 * step.max(1.0)).ceil() as usize;
        let cut = 0.94 * (1.0 / step).min(1.0);
        let kernel = (0..=reach * FINE + 1).map(|i| {
            let x = i as f64 / FINE as f64;
            let y = std::f64::consts::PI * x * cut;
            let sinc = if i == 0 { 1.0 } else { y.sin() / y };
            // Blackman.
            let w = std::f64::consts::PI * (x / reach as f64).min(1.0);
            (cut * sinc * (0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos())) as f32
        });
        Rate { step, at: reach as f64, reach, kernel: kernel.collect(), old: vec![0.0; reach] }
    }

    /// Adds what became of `x` to `out`.
    pub fn run(&mut self, x: &[f32], out: &mut Vec<f32>) {
        self.old.extend_from_slice(x);
        while self.at as usize + self.reach < self.old.len() {
            let i = self.at as usize;
            let from = i + 1 - self.reach;
            let near = self.old[from..=i + self.reach].iter().enumerate();
            out.push(near.map(|(k, s)| s * self.weight(((from + k) as f64 - self.at).abs())).sum());
            self.at += self.step;
        }
        let done = (self.at as usize + 1 - self.reach).min(self.old.len());
        self.old.drain(..done);
        self.at -= done as f64;
    }

    fn weight(&self, x: f64) -> f32 {
        let p = x * FINE as f64;
        let i = p as usize;
        let (a, b) = (self.kernel[i], self.kernel[i + 1]);
        a + (b - a) * (p - i as f64) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One second of a tone, in pieces of the odd lengths a device may hand over.
    fn through(rate: f64, pitch: f64) -> Vec<f32> {
        let tone = |i: usize| (i as f64 / rate * pitch * std::f64::consts::TAU).sin() as f32;
        let x: Vec<f32> = (0..rate as usize).map(tone).collect();
        let (mut r, mut out, mut at) = (Rate::new(rate), vec![], 0);
        for n in [1, 471, 512, 7, 1024].into_iter().cycle() {
            let end = (at + n).min(x.len());
            r.run(&x[at..end], &mut out);
            at = end;
            if at == x.len() {
                return out;
            }
        }
        unreachable!()
    }

    #[test]
    fn a_tone_keeps_its_pitch_and_time_at_every_rate() {
        for rate in [8000.0, 16000.0, 24000.0, 44100.0, 88200.0, 96000.0, 192000.0] {
            let out = through(rate, 1000.0);
            // Only what the kernel still waits for is missing.
            assert!((47800..=48000).contains(&out.len()), "{rate}: {}", out.len());
            for (i, s) in out.iter().enumerate().skip(400) {
                let want = (i as f64 / 48.0 * std::f64::consts::TAU).sin() as f32;
                assert!((s - want).abs() < 0.003, "{rate} at {i}: {s} for {want}");
            }
        }
    }

    #[test]
    fn what_48_khz_cannot_hold_does_not_fold_back() {
        let out = through(96000.0, 30000.0);
        assert!(out[400..].iter().all(|s| s.abs() < 0.003));
    }
}
