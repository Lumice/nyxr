//! CPU conversion and VP8. A single reusable I420 picture also lets us
//! answer a keyframe request when the desktop has not changed.
use super::Res;
use vp8_encoder::{EncoderConfig, Picture};

pub struct Encoder {
    pub source: (i32, i32, bool),
    pub size: (i32, i32),
    pixels: Vec<u8>,
    columns: Vec<usize>,
    encoder: vp8_encoder::Encoder,
}

impl Encoder {
    pub fn new(source: (i32, i32, bool)) -> Res<Self> {
        let (w, h, _) = source;
        if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
            return Err("Invalid screen size.".into());
        }
        let factor = (1920.0 / w as f64).min(1080.0 / h as f64).min(1.0);
        let even = |n| ((n as f64 * factor) as i32 & !1).max(2);
        let (x, y) = (even(w), even(h));
        let config = EncoderConfig::new(x as u32, y as u32, 30, 4_500_000);
        Ok(Self {
            source,
            size: (x, y),
            pixels: vec![0; (x * y * 3 / 2) as usize],
            columns: (0..x).map(|i| (4 * sample(i, w, x)) as usize).collect(),
            encoder: vp8_encoder::Encoder::new(config).map_err(|e| format!("Could not start screen sharing ({e})."))?,
        })
    }

    pub fn picture(&mut self, data: &[u8], stride: i32) -> Res<()> {
        let (w, h, bgr) = self.source;
        if stride < w * 4 || (h - 1) as u64 * stride as u64 + (w * 4) as u64 > data.len() as u64 {
            return Err("Incomplete screen picture.".into());
        }
        let (x, y) = self.size;
        let width = x as usize;
        let (luma, colour) = self.pixels.split_at_mut((x * y) as usize);
        let (u, v) = colour.split_at_mut(colour.len() / 2);
        let (red, blue) = if bgr { (2, 0) } else { (0, 2) };
        // Limited-range BT.601, as in watch.rs. Average colour over a 2x2 square.
        for (pair, rows) in luma.chunks_exact_mut(2 * width).enumerate() {
            let at = |i| &data[sample(2 * pair as i32 + i, h, y) as usize * stride as usize..];
            let (top, bottom) = (at(0), at(1));
            for (j, cols) in self.columns.as_chunks::<2>().0.iter().enumerate() {
                let (mut rs, mut gs, mut bs) = (0, 0, 0);
                for (line, offset) in [(top, 0), (bottom, width)] {
                    for (n, &col) in cols.iter().enumerate() {
                        let p = &line[col..col + 4];
                        let (r, g, b) = (p[red] as i32, p[1] as i32, p[blue] as i32);
                        rows[offset + 2 * j + n] = (16 + ((66 * r + 129 * g + 25 * b + 128) >> 8)) as u8;
                        rs += r;
                        gs += g;
                        bs += b;
                    }
                }
                let k = pair * (width / 2) + j;
                u[k] = (128 + ((-38 * rs - 74 * gs + 112 * bs + 512) >> 10)) as u8;
                v[k] = (128 + ((112 * rs - 94 * gs - 18 * bs + 512) >> 10)) as u8;
            }
        }
        Ok(())
    }

    pub fn pack(&mut self, whole: bool) -> Res<Vec<u8>> {
        let (w, h) = self.size;
        let p = Picture::from_i420(&self.pixels, w as u32, h as u32).ok_or("Incomplete screen picture.")?;
        let frame = self.encoder.encode(&p, whole).map_err(|e| format!("Could not encode the screen ({e})."))?;
        // Rate control can skip a frame.
        Ok(frame.map(|f| f.data).unwrap_or_default())
    }
}

fn sample(i: i32, from: i32, to: i32) -> i32 {
    (2 * i + 1) * from / (2 * to)
}
