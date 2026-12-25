//! Decode just the next step. A long voice message never becomes a second,
//! much larger copy in floating point.
use crate::voice::{Decoder, Opus};
use std::borrow::Cow;

pub enum Track<'a> {
    Wave(Wave<'a>),
    Opus(Stream<'a>),
}

fn word(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn long(b: &[u8]) -> usize {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
}

impl<'a> Track<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, String> {
        let track = if bytes.starts_with(b"OggS") {
            Stream::read(bytes, Opus::load()?).map(Self::Opus)
        } else {
            Wave::read(bytes).map(Self::Wave)
        };
        track.filter(|t| t.len() > 0).ok_or_else(|| "Unknown audio format. Open the file by its name.".into())
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Wave(w) => w.data.len() / w.stride * 48000 / w.rate,
            Self::Opus(s) => s.len,
        }
    }

    /// Stereo at 48 kHz, from the requested sample.
    pub fn fill(&mut self, at: usize, out: &mut [f32]) -> Result<(), String> {
        match self {
            Self::Wave(w) => {
                for (i, pair) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    let pos = (at + i) * w.rate;
                    let a = pos / 48000;
                    let b = (a + 1).min(w.data.len() / w.stride - 1);
                    let frac = (pos % 48000) as f32 / 48000.0;
                    for (ch, sample) in pair.iter_mut().enumerate() {
                        let x = w.sample(a, ch);
                        *sample = x + (w.sample(b, ch) - x) * frac;
                    }
                }
                Ok(())
            }
            Self::Opus(s) => s.fill(at + s.skip, out).ok_or_else(|| "Damaged Opus packet.".into()),
        }
    }
}

pub struct Wave<'a> {
    data: &'a [u8],
    rate: usize,
    width: usize,
    stride: usize,
    float: bool,
}

impl<'a> Wave<'a> {
    fn read(b: &'a [u8]) -> Option<Self> {
        if !b.starts_with(b"RIFF") || b.get(8..12)? != b"WAVE" {
            return None;
        }
        let mut b = &b[12..];
        let mut format = None;
        while b.len() >= 8 {
            let n = long(&b[4..]);
            let chunk = b.get(8..8 + n)?;
            if b.starts_with(b"fmt ") && n >= 16 {
                format = Some(chunk);
            } else if b.starts_with(b"data") {
                let f = format?;
                let (kind, channels, rate, bits) = (word(f), word(&f[2..]), long(&f[4..]), word(&f[14..]));
                if !matches!((kind, bits), (1, 8 | 16 | 24 | 32) | (3, 32))
                    || !(1..=2).contains(&channels)
                    || !(8000..=192000).contains(&rate)
                {
                    return None;
                }
                let width = usize::from(bits / 8);
                let stride = width * usize::from(channels);
                return Some(Self { data: chunk, rate, width, stride, float: kind == 3 });
            }
            b = b.get(8 + n + n % 2..)?;
        }
        None
    }

    fn sample(&self, frame: usize, ch: usize) -> f32 {
        let b = &self.data[frame * self.stride + ch * self.width % self.stride..];
        match self.width {
            1 => (b[0] as f32 - 128.0) / 128.0,
            2 => word(b) as i16 as f32 / 32768.0,
            3 => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.0,
            _ if self.float => {
                let f = f32::from_bits(long(b) as u32);
                if f.is_finite() {
                    f.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            }
            _ => long(b) as i32 as f32 / 2147483648.0,
        }
    }
}

/// Offset of each packet, plus only the most recently decoded one.
pub struct Stream<'a> {
    packets: Vec<(usize, Cow<'a, [u8]>)>,
    skip: usize,
    len: usize,
    gain: f32,
    opus: Opus,
    decoder: Decoder,
    index: Option<usize>,
    pcm: Vec<f32>,
}

impl<'a> Stream<'a> {
    fn read(mut b: &'a [u8], opus: Opus) -> Option<Self> {
        let mut packets = vec![];
        let mut pending = Cow::Borrowed(&b[..0]);
        let mut count = 0;
        let mut samples = 0;
        let (mut skip, mut gain) = (0, 1.0);
        let serial = b.get(14..18)?;
        loop {
            let head = b.get(..27)?;
            if !head.starts_with(b"OggS\0") || &head[14..18] != serial || (head[5] & 1 == 0) != pending.is_empty() {
                return None;
            }
            let sizes = b.get(27..27 + head[26] as usize)?;
            b = &b[27 + sizes.len()..];
            // Lacing uses several bytes for a large packet. Borrow its whole
            // slice unless the packet actually crosses a page boundary.
            let mut size = 0;
            for (i, &n) in sizes.iter().enumerate() {
                size += n as usize;
                if n == 255 && i + 1 < sizes.len() {
                    continue;
                }
                let (part, rest) = b.split_at_checked(size)?;
                size = 0;
                b = rest;
                if pending.is_empty() {
                    pending = Cow::Borrowed(part);
                } else {
                    pending.to_mut().extend_from_slice(part);
                }
                if pending.len() > 1 << 20 {
                    return None;
                }
                if n == 255 {
                    continue;
                }
                let packet = std::mem::take(&mut pending);
                match count {
                    0 if packet.starts_with(b"OpusHead")
                        && packet.len() >= 19
                        && matches!(packet[9], 1 | 2)
                        && packet[18] == 0 =>
                    {
                        skip = word(&packet[10..]) as usize;
                        gain = 10f32.powf(word(&packet[16..]) as i16 as f32 / 5120.0);
                    }
                    1 if packet.starts_with(b"OpusTags") => {}
                    0 | 1 => return None,
                    _ => {
                        if packet.is_empty() || packets.len() >= 500_000 {
                            return None;
                        }
                        let n = opus.length(&packet)?;
                        packets.push((samples, packet));
                        samples += n;
                    }
                }
                count += 1;
            }
            if head[5] & 4 != 0 {
                let end = u64::from_le_bytes(head[6..14].try_into().ok()?) as usize;
                let len = end.min(samples).checked_sub(skip)?;
                return Some(Self {
                    packets,
                    skip,
                    len,
                    gain,
                    opus,
                    decoder: opus.decoder().ok()?,
                    index: None,
                    pcm: vec![],
                });
            }
        }
    }

    fn fill(&mut self, mut pos: usize, mut out: &mut [f32]) -> Option<()> {
        while !out.is_empty() {
            let i = self.packets.partition_point(|(start, _)| *start <= pos).checked_sub(1)?;
            if self.index != Some(i) {
                // Preroll 80 ms after a seek to rebuild the decoder's history.
                let first = if self.index.map_or(0, |n| n + 1) == i {
                    i
                } else {
                    self.decoder = self.opus.decoder().ok()?;
                    self.packets.partition_point(|(start, _)| *start <= pos.saturating_sub(3840)).saturating_sub(1)
                };
                for (_, data) in &self.packets[first..=i] {
                    self.pcm.clear();
                    self.decoder.decode(data, &mut self.pcm);
                    if self.pcm.is_empty() {
                        return None;
                    }
                }
                self.index = Some(i);
            }
            let rest = self.pcm.get(2 * (pos - self.packets[i].0)..)?;
            let n = rest.len().min(out.len());
            if n == 0 {
                return None;
            }
            for (s, x) in out[..n].iter_mut().zip(rest) {
                *s = x * self.gain;
            }
            pos += n / 2;
            out = &mut out[n..];
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_half_rate_with_odd_padding_and_a_seek() {
        let mut bytes = b"RIFF\x34\0\0\0WAVEJUNK\x01\0\0\0x\0fmt \x10\0\0\0\x01\0\x01\0".to_vec();
        bytes.extend(24000u32.to_le_bytes());
        bytes.extend(48000u32.to_le_bytes());
        bytes.extend(b"\x02\0\x10\0data\x06\0\0\0\0\0\0\x40\0\xc0");
        for end in 0..bytes.len() {
            assert!(Track::open(&bytes[..end]).is_err());
        }
        let mut track = Track::open(&bytes).unwrap();
        assert_eq!(track.len(), 6);
        let mut out = [0.; 6];
        track.fill(1, &mut out).unwrap();
        assert_eq!(out, [0.25, 0.25, 0.5, 0.5, 0., 0.]);
        track.fill(3, &mut out).unwrap();
        assert_eq!(out, [0., 0., -0.5, -0.5, -0.5, -0.5]);
    }

    #[test]
    fn opus_across_pages_seeks_and_trims_both_ends() {
        let Ok(opus) = Opus::load() else { return };
        let mut enc = opus.stereo().unwrap();
        let data = (0..1920).map(|i| (i as f32 * 0.03).sin() * 0.4).collect::<Vec<_>>();
        let packet = enc.encode(&data).unwrap();
        assert_eq!(packet.len(), 320);
        let mut bytes = vec![];
        let mut page = |flags, end: u64, lengths: &[u8], data: &[u8]| {
            bytes.extend(b"OggS\0");
            bytes.push(flags);
            bytes.extend(end.to_le_bytes());
            bytes.extend([0; 12]);
            bytes.push(lengths.len() as u8);
            bytes.extend(lengths);
            bytes.extend(data);
        };
        page(2, 0, &[19], b"OpusHead\x01\x02\x38\x01\x80\xbb\0\0\0\0\0");
        page(0, 0, &[16], b"OpusTags\0\0\0\0\0\0\0\0");
        page(0, u64::MAX, &[255], &packet[..255]);
        page(1, 960, &[65], &packet[255..]);
        for i in 2..10 {
            page(0, i * 960, &[255, 65], &packet);
        }
        page(4, 9500, &[255, 65], &packet);
        let mut track = Track::open(&bytes).unwrap();
        assert_eq!(track.len(), 9500 - 312);
        let mut out = [0.; 1920];
        for at in [0, 8000, 400] {
            track.fill(at, &mut out).unwrap();
            assert!(out.iter().any(|f| f.abs() > 0.1));
        }
        bytes.pop();
        assert!(Track::open(&bytes).is_err());
    }
}
