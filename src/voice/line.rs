//! Puts what one person says back in order and in time. Packets arrive unevenly, so
//! a little sound is kept waiting: as much as the last seconds needed, and no more.

use super::lib::{Decoder, Opus};
use std::collections::BTreeMap;
use std::time::Instant;

/// Samples per channel in 1 ms.
const MS: u64 = 48;
const LEAST: u64 = 40 * MS;
const MOST: u64 = 300 * MS;
/// How often to look whether more is waiting than needed.
const WINDOW: u32 = 200;

pub struct Line {
    opus: Opus,
    dec: Decoder,
    /// Packets by the time of their first sample.
    late: BTreeMap<u64, Packet>,
    /// The time that is played next, or None in silence.
    next: Option<u64>,
    /// How much to hold back.
    pub hold: u64,
    began: Instant,
    /// The earliest a packet has come, compared with its own time.
    soonest: i64,
    /// How often in a row there was nothing to play.
    dry: u32,
    /// Steps since the last look, and the least that was waiting since.
    steps: u32,
    spare: u64,
    /// Decoded, not played yet: left and right in turn.
    pcm: Vec<f32>,
    pub volume: f32,
    /// Manual gain at the end of the last block, shared by both channels.
    last: f32,
    boost: f32,
    /// How loud the last step was.
    pub level: f32,
}

struct Packet {
    data: Vec<u8>,
    len: u64,
    /// Whether the packet before it is lost.
    gap: bool,
}

impl Line {
    pub fn new(opus: Opus, volume: f32) -> Result<Line, String> {
        Ok(Line {
            opus,
            dec: opus.decoder()?,
            late: BTreeMap::new(),
            next: None,
            hold: 60 * MS,
            began: Instant::now(),
            soonest: i64::MAX,
            dry: 0,
            steps: 0,
            spare: u64::MAX,
            pcm: vec![],
            volume,
            last: 0.,
            boost: 1.,
            level: 0.0,
        })
    }

    pub fn push(&mut self, time: u64, gap: bool, data: Vec<u8>, now: Instant) {
        let Some(len) = self.opus.length(&data) else { return };
        let came = now.duration_since(self.began).as_micros() as i64 * MS as i64 / 1000 - time as i64;
        // Clocks drift apart, so the earliest is forgotten slowly. When the other clock
        // stood still for a while, it means nothing any more.
        self.soonest = self.soonest.saturating_add(1).min(came);
        if came - self.soonest > 1000 * MS as i64 {
            self.soonest = came;
        }
        let behind = (came - self.soonest) as u64 + len as u64 + 10 * MS;
        if behind > self.hold {
            self.hold = behind.min(MOST);
        } else {
            self.hold = (self.hold - (self.hold - behind) / 256).max(LEAST);
        }
        // The other side started over.
        if self.next.is_some_and(|n| time.abs_diff(n) > 5000 * MS) {
            self.late.clear();
            self.next = None;
        }
        if self.next.is_none_or(|n| time >= n) {
            self.late.insert(time, Packet { data, len: len as u64, gap });
        }
        // Nobody is taking them: keep the newest second.
        while self.waiting() > 1000 * MS {
            self.late.pop_first();
            self.next = None;
        }
    }

    fn waiting(&self) -> u64 {
        match (self.late.first_key_value(), self.late.last_key_value()) {
            (Some((a, _)), Some((b, p))) => b + p.len - a,
            _ => 0,
        }
    }

    /// Adds the next `out.len() / 2` samples to `out`. Says whether there was any sound.
    pub fn play(&mut self, out: &mut [f32], now: Instant, output: f32, lift: bool) -> bool {
        while self.pcm.len() < out.len() {
            if !self.decode(now) {
                break;
            }
        }
        let n = out.len().min(self.pcm.len());
        self.level = (self.pcm[..n].iter().map(|x| x * x).sum::<f32>() / out.len() as f32).sqrt();
        // Fade the controls independently of speech. A quiet block after
        // speech must not inherit its boost, even for the first sample.
        let gain = self.volume * output;
        let from = std::mem::replace(&mut self.last, gain);
        let (from, gain) = if lift && self.level >= 0.006 {
            // A peak may come before a gradual gain reduction has time to work.
            // Keep the extra gain below the mixer's soft knee on both channels.
            let peak = self.pcm[..n].iter().fold(0.0f32, |p, x| p.max(x.abs()));
            let limit = (0.8 / (peak * from.max(gain))).clamp(1., 3.);
            let before = self.boost.min(limit);
            let want = (0.09 / self.level).clamp(1., limit);
            self.boost = before + (want - before) * if want > before { 0.015 } else { 0.25 };
            (from * before, gain * self.boost)
        } else {
            // Not applied to the pause itself, but the next word starts from it.
            self.boost = if lift { 1. + (self.boost - 1.) * 0.995 } else { 1. };
            (from, gain)
        };
        if from == gain || n == 0 {
            for (o, x) in out.iter_mut().zip(self.pcm.drain(..n)) {
                *o += x * gain;
            }
        } else {
            let step = (gain - from) / (n / 2) as f32;
            for (i, (o, x)) in out.iter_mut().zip(self.pcm.drain(..n)).enumerate() {
                *o += x * (from + step * (i / 2 + 1) as f32);
            }
        }
        n > 0
    }

    fn decode(&mut self, now: Instant) -> bool {
        let Some(&first) = self.late.keys().next() else {
            // Nothing came. Fade out over 60 ms, then wait for more.
            if self.next.is_some() && self.dry < 3 {
                self.dry += 1;
                self.dec.conceal(None, 20 * MS as usize, &mut self.pcm);
                return true;
            }
            self.next = None;
            return false;
        };
        let Some(next) = self.next else {
            if self.waiting() < self.hold && !self.ended(now) {
                return false;
            }
            self.next = Some(first);
            (self.steps, self.spare) = (0, u64::MAX);
            return self.decode(now);
        };
        self.dry = 0;
        if first > next {
            let missing = first - next;
            if !self.late[&first].gap || missing > 100 * MS {
                // It was quiet, so nothing was sent. Collect a little again.
                self.next = None;
                return self.decode(now);
            }
            let len = missing.min(20 * MS);
            let after = (missing == len).then(|| self.late[&first].data.as_slice());
            self.dec.conceal(after, len as usize, &mut self.pcm);
            self.next = Some(next + len);
            return true;
        }
        let Some((_, p)) = self.late.pop_first() else { return false };
        self.dec.decode(&p.data, &mut self.pcm);
        self.next = Some(next + p.len);
        self.shorten();
        true
    }

    /// Whether the first packets have waited long enough even though few follow them.
    fn ended(&self, now: Instant) -> bool {
        let Some((t, _)) = self.late.first_key_value() else { return false };
        let now = now.duration_since(self.began).as_micros() as i64 * MS as i64 / 1000;
        now - *t as i64 > self.soonest.saturating_add(self.hold as i64)
    }

    /// Takes one packet out by blending it with the next, when for a while more
    /// was waiting than necessary.
    fn shorten(&mut self) {
        self.spare = self.spare.min(self.waiting());
        self.steps += 1;
        if self.steps < WINDOW {
            return;
        }
        let extra = self.spare > self.hold + 20 * MS;
        (self.steps, self.spare) = (0, u64::MAX);
        let Some(next) = self.next.filter(|_| extra) else { return };
        let Some(p) = self.late.remove(&next) else { return };
        let mut b = vec![];
        self.dec.decode(&p.data, &mut b);
        self.next = Some(next + p.len);
        let n = b.len().min(self.pcm.len());
        let at = self.pcm.len() - n;
        for (i, (was, new)) in self.pcm.iter_mut().skip(at).zip(&b).enumerate() {
            let t = i as f32 / n as f32;
            *was = *was * (1.0 - t) + new * t;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn muting_fades_both_channels_without_a_backlog() {
        let Ok(opus) = Opus::load() else { return };
        let mut line = Line::new(opus, 1.).unwrap();
        line.last = 1.;
        line.pcm = vec![1.; 3 * 960];
        let mut block = [0.; 960];
        line.volume = 0.;
        line.play(&mut block, Instant::now(), 1., false);
        assert!(block[0] > 0.99 && block[959].abs() < 1e-6);
        assert!(block.as_chunks::<2>().0.iter().all(|p| p[0] == p[1]));
        assert!(block.windows(2).all(|p| (p[0] - p[1]).abs() < 0.003));
        block.fill(0.);
        line.play(&mut block, Instant::now(), 1., false);
        assert_eq!(block, [0.; 960]);
        line.volume = 1.5;
        line.play(&mut block, Instant::now(), 1., false);
        assert!(block[0] < 0.01 && (block[959] - 1.5).abs() < 1e-6);
        assert!(line.pcm.is_empty());
    }

    #[test]
    fn quiet_speech_never_lifts_the_following_noise_or_overloads_a_peak() {
        let Ok(opus) = Opus::load() else { return };
        for (sample, peak, ceiling) in [(0.002, 0.002, 0.002), (0.02, 0.75, 0.8 + f32::EPSILON)] {
            let mut line = Line::new(opus, 1.).unwrap();
            let mut block = [0.; 960];
            for _ in 0..400 {
                block.fill(0.);
                line.pcm.resize(960, 0.02);
                line.play(&mut block, Instant::now(), 1., true);
            }
            assert!(block[959] > 0.05);
            block.fill(0.);
            line.pcm.resize(960, sample);
            line.pcm[0] = peak;
            line.play(&mut block, Instant::now(), 1., true);
            assert!(block.iter().all(|v| *v <= ceiling), "{}", block[0]);
        }
    }

    #[test]
    fn a_pause_between_words_keeps_the_lift_of_quiet_speech() {
        let Ok(opus) = Opus::load() else { return };
        let mut line = Line::new(opus, 1.).unwrap();
        let mut say = |level: f32, times| {
            let mut block = [0.; 960];
            for _ in 0..times {
                block.fill(0.);
                line.pcm.resize(960, level);
                line.play(&mut block, Instant::now(), 1., true);
            }
            block[959]
        };
        let before = say(0.02, 400);
        assert_eq!(say(0.002, 30), 0.002);
        assert!(say(0.02, 1) > before * 0.85);
        // After a long silence it starts almost from nothing.
        say(0.002, 1000);
        assert!(say(0.02, 1) < 0.022);
    }

    #[test]
    fn output_combines_with_personal_levels_and_only_lifts_quiet_speech() {
        let Ok(opus) = Opus::load() else { return };
        let mut line = Line::new(opus, 0.5).unwrap();
        let mut play = |sample, output, lift| {
            let mut block = [0.; 960];
            line.pcm.resize(block.len(), sample);
            line.play(&mut block, Instant::now(), output, lift);
            block[959]
        };
        assert_eq!(play(0.1, 0., true), 0.);
        for _ in 0..400 {
            assert_eq!(play(0.002, 2., true), 0.002);
        }
        for _ in 0..400 {
            play(0.02, 1., true);
        }
        assert!((0.029..=0.03).contains(&play(0.02, 1., true)));
        assert!((play(0.02, 1., false) - 0.01).abs() < 1e-6);
        assert_eq!(play(0.2, 0.5, true), 0.05);
    }

    /// Sends five seconds of a tone through a line. `path` says for each packet how many
    /// ms it takes, or None if it is lost. Gives what comes out, and what was held back.
    fn call(path: impl Fn(u64) -> Option<u64>) -> Option<(Vec<f32>, u64)> {
        call_with(path, 0)
    }

    /// The same, but after two seconds the other side's clock stands still for so many ms.
    fn call_with(path: impl Fn(u64) -> Option<u64>, rest: u64) -> Option<(Vec<f32>, u64)> {
        // The library may be missing where this is built.
        let opus = Opus::load().ok()?;
        let mut enc = opus.encoder(64000).unwrap();
        let mut line = Line::new(opus, 1.0).unwrap();
        let mut on_the_way = BTreeMap::new();
        let (mut lost, mut last) = (false, 0);
        let mut out = vec![];
        let start = line.began;
        for ms in (0..5000 + rest).step_by(10) {
            if ms % 20 == 0 && !(2000..2000 + rest).contains(&ms) {
                let i = if ms < 2000 { ms } else { ms - rest } / 20;
                let f: Vec<f32> =
                    (0..960).map(|k| ((i * 960 + k) as f32 * 440.0 / 48000.0 * 6.283_185_5).sin() * 0.3).collect();
                let data = enc.encode(&f).unwrap();
                match path(i) {
                    // The connection puts them in order before they get here.
                    Some(d) => {
                        last = last.max(ms + d);
                        on_the_way.insert((last, i), (std::mem::take(&mut lost), data));
                    }
                    None => lost = true,
                }
            }
            while let Some(e) = on_the_way.first_entry().filter(|e| e.key().0 <= ms) {
                let ((at, i), (gap, data)) = e.remove_entry();
                line.push(i * 960, gap, data, start + Duration::from_millis(at));
            }
            let mut step = [0.0; 960];
            line.play(&mut step, start + Duration::from_millis(ms), 1., false);
            out.extend(step.iter().step_by(2));
        }
        Some((out, line.hold))
    }

    /// How many 10 ms steps after the first second are far from as loud as they should be.
    fn holes(out: &[f32], least: f32) -> usize {
        let rms = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
        out[48000..].chunks(480).filter(|c| !(least..0.35).contains(&rms(c))).count()
    }

    #[test]
    fn a_good_connection_is_played_whole_and_soon() {
        let Some((out, hold)) = call(|_| Some(20)) else { return };
        assert_eq!(holes(&out, 0.1), 0);
        assert!(hold <= 45 * MS, "held back {} ms", hold / MS);
    }

    #[test]
    fn uneven_and_lost_packets_leave_no_holes() {
        let Some((out, hold)) = call(|i| Some(20 + i * 7919 % 60)) else { return };
        assert!(holes(&out, 0.1) <= 2, "{} holes", holes(&out, 0.1));
        assert!((60 * MS..=130 * MS).contains(&hold), "held back {} ms", hold / MS);
        let Some((out, _)) = call(|i| (i % 12 != 5).then_some(20)) else { return };
        // Opus guesses what was lost, and a pure tone comes out weaker, but never silent.
        assert_eq!(holes(&out, 0.01), 0);
    }

    #[test]
    fn someone_whose_clock_stood_still_is_not_heard_late() {
        // As when a microphone is changed, or gone for a moment.
        let Some((out, hold)) = call_with(|_| Some(20), 3000) else { return };
        assert!(hold <= 45 * MS, "held back {} ms", hold / MS);
        assert_eq!(holes(&out[5 * 48000..], 0.1), 0);
    }

    #[test]
    fn a_hiccup_does_not_delay_the_rest_of_the_call() {
        // 200 ms late for a moment, then fine again.
        let Some((out, hold)) = call(|i| Some(if (60..70).contains(&i) { 220 } else { 20 })) else { return };
        assert!(hold < 250 * MS);
        assert_eq!(holes(&out[2 * 48000..], 0.1), 0);
    }
}
