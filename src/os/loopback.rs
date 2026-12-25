//! WASAPI can stop delivering packets while no application plays sound.
//! The Opus clock still advances by 960 stereo frames every 20 ms.

use std::time::{Duration, Instant};

const BLOCK: usize = 1920;
pub(super) const PERIOD: Duration = Duration::from_millis(20);

#[derive(Default)]
pub(super) struct Packets {
    samples: Vec<f32>,
    next: Option<u64>,
}

impl Packets {
    pub fn push(&mut self, position: Option<u64>, frames: usize, data: Option<&[f32]>, discontinuity: bool) {
        // Keep short holes between packets, but never queue a long silence
        // or stitch an old tail onto the first packet after a reset.
        if let (Some(next), Some(at)) = (self.next, position) {
            match at.checked_sub(next) {
                Some(gap @ 0..=960) => self.samples.resize(self.samples.len() + 2 * gap as usize, 0.),
                // Some sources repeat a position even for distinct packets.
                None if !discontinuity => {}
                _ => self.samples.clear(),
            }
        } else if discontinuity {
            self.samples.clear();
        }
        self.next = position.and_then(|at| at.checked_add(frames as u64));

        // Bound latency after a delayed wake, even for one oversized packet.
        let n = (2 * frames).min(3 * BLOCK);
        let discard = (self.samples.len() + n).saturating_sub(3 * BLOCK);
        self.samples.drain(..discard);
        match data {
            Some(data) => self.samples.extend_from_slice(&data[data.len() - n..]),
            None => self.samples.resize(self.samples.len() + n, 0.),
        }
    }

    pub fn block(&mut self) -> [f32; BLOCK] {
        let mut out = [0.; BLOCK];
        let n = self.samples.len().min(BLOCK);
        out[..n].copy_from_slice(&self.samples[..n]);
        self.samples.drain(..n);
        if n < BLOCK {
            // We already supplied silence. Resume with the very next packet.
            self.next = None;
        }
        out
    }
}

pub(super) fn deadline(due: Instant, now: Instant) -> Instant {
    let next = due + PERIOD;
    if next <= now {
        now + PERIOD
    } else {
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_across_packet_and_block_boundaries() {
        let mut p = Packets::default();
        let data: Vec<_> = (0..1200).flat_map(|i| [i as f32, -(i as f32)]).collect();
        p.push(Some(0), 273, Some(&data[..546]), true);
        p.push(Some(273), 927, Some(&data[546..]), false);
        assert_eq!(p.block(), data[..BLOCK]);
        let last = p.block();
        assert_eq!(last[..480], data[BLOCK..]);
        assert_eq!(last[480..], [0.; 1440]);
        assert_eq!(p.block(), [0.; BLOCK]);
    }

    #[test]
    fn silent_packets_missing_packets_and_restart() {
        let mut p = Packets::default();
        for _ in 0..500 {
            assert_eq!(p.block(), [0.; BLOCK]);
        }
        p.push(Some(100), 200, Some(&[1.; 400]), true);
        p.push(Some(300), 100, None, false);
        p.push(Some(460), 600, Some(&[-1.; 1200]), true);
        let out = p.block();
        assert_eq!(out[..400], [1.; 400]);
        assert_eq!(out[400..720], [0.; 320]);
        assert_eq!(out[720..], [-1.; 1200]);
        p.push(Some(1060), 10, Some(&[1.; 20]), false);
        p.push(Some(90000), 960, Some(&[0.5; BLOCK]), true);
        assert_eq!(p.block(), [0.5; BLOCK]);
        p.push(None, 10, Some(&[1.; 20]), false);
        p.push(None, 960, None, true);
        assert_eq!(p.block(), [0.; BLOCK]);
    }

    #[test]
    fn repeated_positions_keep_both_packets_unless_the_stream_restarts() {
        let mut p = Packets::default();
        p.push(Some(0), 480, Some(&[1.; 960]), false);
        p.push(Some(0), 480, Some(&[2.; 960]), false);
        assert_eq!(&p.block(), [[1.; 960], [2.; 960]].as_flattened());
        p.push(Some(0), 480, Some(&[1.; 960]), false);
        p.push(Some(0), 480, Some(&[2.; 960]), true);
        assert_eq!(&p.block(), [[2.; 960], [0.; 960]].as_flattened());
    }

    #[test]
    fn a_stall_does_not_build_a_backlog_or_burst() {
        let mut p = Packets::default();
        let data = [1., 2., 3., 4.].map(|v| [v; BLOCK]);
        p.push(None, 3840, Some(data.as_flattened()), false);
        for block in &data[1..] {
            assert_eq!(&p.block(), block);
        }
        assert_eq!(p.block(), [0.; BLOCK]);
        let due = Instant::now();
        assert_eq!(deadline(due, due + Duration::from_millis(4)), due + PERIOD);
        let late = due + Duration::from_secs(2);
        assert_eq!(deadline(due, late), late + PERIOD);
    }
}
