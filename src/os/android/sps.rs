//! Some MediaCodec decoders keep the configured size even when the stream changes.
//! Read only the size and crop of a 4:2:0 H.264 sequence parameter set.
pub fn header(data: &[u8]) -> Option<&[u8]> {
    let mut starts = data.windows(3).enumerate().filter(|(_, s)| *s == [0, 0, 1]).map(|(i, _)| i + 3);
    while let Some(at) = starts.next() {
        match data.get(at)? & 31 {
            7 => return data.get(at..starts.next().map_or(data.len(), |i| i - 3)),
            1..=5 => return None,
            _ => {}
        }
    }
    None
}

struct Bits {
    data: Vec<u8>,
    bit: usize,
}

impl Bits {
    fn read(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for _ in 0..n {
            v = v * 2 + u32::from(self.data.get(self.bit / 8)? >> (7 - self.bit % 8) & 1);
            self.bit += 1;
        }
        Some(v)
    }

    fn code(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 20 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.read(zeros)?)
    }

    fn scaling(&mut self, n: usize) -> Option<()> {
        let mut value = 8;
        for _ in 0..n {
            let code = self.code()? as i32;
            let delta = if code & 1 == 0 { -code / 2 } else { (code + 1) / 2 };
            value = (value + delta) & 255;
            if value == 0 {
                break;
            }
        }
        Some(())
    }
}

pub fn size(sps: &[u8], most: usize) -> Option<(i32, i32)> {
    if sps.len() > u16::MAX as usize {
        return None;
    }
    let mut b = Bits { data: Vec::with_capacity(sps.len()), bit: 0 };
    for (i, &v) in sps.iter().enumerate().skip(1) {
        if i >= 3 && v == 3 && sps[i - 2..i] == [0, 0] {
            continue;
        }
        b.data.push(v);
    }
    let profile = b.read(8)?;
    b.read(16)?;
    b.code()?;
    match profile {
        66 | 77 | 88 => {}
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135 => {
            if b.code()? != 1 || b.code()? != 0 || b.code()? != 0 {
                return None;
            }
            b.read(1)?;
            if b.read(1)? != 0 {
                for i in 0..8 {
                    if b.read(1)? != 0 {
                        b.scaling(if i < 6 { 16 } else { 64 })?;
                    }
                }
            }
        }
        _ => return None,
    }
    b.code()?;
    match b.code()? {
        0 => {
            b.code()?;
        }
        1 => {
            b.read(1)?;
            b.code()?;
            b.code()?;
            let n = b.code()?;
            if n > 255 {
                return None;
            }
            for _ in 0..n {
                b.code()?;
            }
        }
        2 => {}
        _ => return None,
    }
    b.code()?;
    b.read(1)?;
    let mut width = (b.code()? + 1) * 16;
    let rows = b.code()? + 1;
    let fields = 2 - b.read(1)?;
    let mut height = rows * 16 * fields;
    if fields == 2 {
        b.read(1)?;
    }
    b.read(1)?;
    if b.read(1)? == 1 {
        width = width.checked_sub(2 * (b.code()? + b.code()?))?;
        height = height.checked_sub(2 * fields * (b.code()? + b.code()?))?;
    }
    (width > 16 && height > 16 && width <= 16384 && height <= 16384 && width as usize * height as usize <= most)
        .then_some((width as i32, height as i32))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_changes_and_truncated_headers() {
        let mut sizes = vec![];
        for line in include_str!("../../../tests/frames.txt").lines().filter(|s| s.starts_with("h264 key ")) {
            let frame = crate::prefs::unbase64(line.split_whitespace().nth(2).unwrap()).unwrap();
            let sps = header(&frame).unwrap();
            sizes.push(size(sps, 4096 * 2304).unwrap());
            assert!(size(sps, 100).is_none());
            for n in 0..sps.len() {
                let _ = size(&sps[..n], 4096 * 2304);
            }
        }
        assert_eq!(sizes, [(66, 50), (98, 34)]);
        assert!(size(&[0; 100], usize::MAX).is_none());
    }
}
