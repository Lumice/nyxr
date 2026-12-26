//! Change the speed without moving the pitch. Every ten milliseconds, find
//! the best join near the new position and crossfade the overlapping samples.
//! Keep the lookahead so even an Opus decoder only needs to read forwards.
use super::{decode::Track, STEP};

pub const LABELS: [&str; 4] = ["1x", "1.5x", "2x", "0.75x"];
const ADVANCE: [usize; 4] = [STEP, STEP * 3 / 2, STEP * 2, STEP * 3 / 4];
const JOIN: usize = STEP / 2;
const WINDOW: usize = STEP + 3 * JOIN;

#[derive(Default)]
pub struct Tempo {
    samples: Vec<f32>,
    tail: Vec<f32>,
    start: usize,
}

impl Tempo {
    pub fn reset(&mut self) {
        self.samples.clear();
        self.tail.clear();
    }

    pub fn next(
        &mut self,
        track: &mut Track,
        pos: usize,
        speed: usize,
        out: &mut [f32; STEP * 2],
    ) -> Result<usize, String> {
        let left = track.len() - pos;
        if speed == 0 {
            self.reset();
            let n = left.min(STEP);
            track.fill(pos, &mut out[..2 * n])?;
            return Ok(pos + n);
        }
        let start = pos.saturating_sub(JOIN);
        let discard = (start.saturating_sub(self.start) * 2).min(self.samples.len());
        self.samples.drain(..discard);
        self.start = start;
        let n = self.samples.len();
        let end = WINDOW.min(track.len() - start) * 2;
        self.samples.resize(WINDOW * 2, 0.);
        if n < end {
            track.fill(start + n / 2, &mut self.samples[n..end])?;
        }
        let at = if self.tail.is_empty() { pos - start } else { self.closest(pos - start) };
        let from = &self.samples[at * 2..];
        out.copy_from_slice(&from[..STEP * 2]);
        for (i, &old) in self.tail.iter().enumerate() {
            let fade = (i / 2) as f32 / JOIN as f32;
            out[i] = old + (out[i] - old) * fade;
        }
        self.tail.clear();
        self.tail.extend_from_slice(&from[STEP * 2..(STEP + JOIN) * 2]);
        Ok(pos + left.min(ADVANCE[speed]))
    }

    fn closest(&self, middle: usize) -> usize {
        let mut best = middle;

        // A coarse comparison over both channels, then refine at full resolution.
        for stride in [4, 1] {
            let (lo, hi) = if stride == 4 { (0, 2 * JOIN) } else { (best.saturating_sub(3), (best + 3).min(2 * JOIN)) };
            let mut error = f32::INFINITY;
            for at in (lo..=hi).step_by(stride) {
                let mut cost = at.abs_diff(middle) as f32 * 1e-10;
                for i in (0..JOIN).step_by(stride) {
                    let k = (at + i) * 2;
                    let a = self.samples[k] - self.tail[i * 2];
                    let b = self.samples[k + 1] - self.tail[i * 2 + 1];
                    cost += a * a + b * b;
                    if cost >= error {
                        break;
                    }
                }
                if cost < error {
                    best = at;
                    error = cost;
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_change_duration_but_keep_the_frequency_and_stereo_alignment() {
        let mut bytes = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
        bytes.extend(48000u32.to_le_bytes());
        bytes.extend(192000u32.to_le_bytes());
        bytes.extend(b"\x04\0\x10\0data");
        bytes.extend(192000u32.to_le_bytes());
        for i in 0..48000 {
            let v = ((i as f32 * std::f32::consts::TAU / 200.).sin() * 10000.) as i16;
            bytes.extend(v.to_le_bytes());
            bytes.extend((-v).to_le_bytes());
        }
        let mut track = Track::open(&bytes).unwrap();
        let mut tempo = Tempo::default();
        for (speed, steps) in [100, 67, 50, 134].into_iter().enumerate() {
            tempo.reset();
            let (mut pos, mut count, mut cycles, mut last) = (0, 0, 0, 0.);
            while pos < track.len() {
                let mut out = [0.; STEP * 2];
                pos = tempo.next(&mut track, pos, speed, &mut out).unwrap();
                count += 1;
                for pair in out.as_chunks::<2>().0 {
                    assert_eq!(pair[0], -pair[1]);
                    if last <= 0. && pair[0] > 0. {
                        cycles += 1;
                    }
                    last = pair[0];
                }
            }
            assert_eq!(pos, 48000);
            assert_eq!(count, steps);
            assert!((cycles as f32 - steps as f32 * 2.4).abs() < 4.);
        }
    }
}
