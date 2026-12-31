//! CPU conversion and VP8. A single reusable I420 picture also lets us
//! answer a keyframe request when the desktop has not changed.
use super::Res;
#[cfg(windows)]
use crate::os::{CameraFrame, Pixels};
use vp8_encoder::{EncoderConfig, Picture};

pub struct Encoder {
    pub source: (i32, i32, bool),
    pub size: (i32, i32),
    pixels: Vec<u8>,
    columns: Vec<usize>,
    encoder: vp8_encoder::Encoder,
    #[cfg(target_os = "android")]
    front: bool,
}

impl Encoder {
    pub fn new(source: (i32, i32, bool), quality: crate::voice::Quality) -> Res<Self> {
        let (w, h, _) = source;
        if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
            return Err("Invalid screen size.".into());
        }
        Self::start(source, quality.fit(w, h), quality.fps, quality.bitrate)
    }

    #[cfg(any(windows, target_os = "macos", target_os = "android"))]
    pub fn camera((w, h): (i32, i32)) -> Res<Self> {
        if !(32..=1280).contains(&w) || !(32..=720).contains(&h) || (w | h) & 1 != 0 {
            return Err("Unsupported camera size.".into());
        }
        Self::start((w, h, cfg!(target_os = "macos")), (w, h), 30, 1_700_000)
    }

    fn start(source: (i32, i32, bool), (x, y): (i32, i32), fps: u32, bitrate: u32) -> Res<Self> {
        let config = EncoderConfig::new(x as u32, y as u32, fps, bitrate);
        Ok(Self {
            source,
            size: (x, y),
            #[cfg(target_os = "android")]
            front: false,
            pixels: vec![0; (x * y * 3 / 2) as usize],
            columns: (0..x).map(|i| (sample(i, source.0, x)) as usize).collect(),
            encoder: vp8_encoder::Encoder::new(config).map_err(|e| format!("Could not start VP8 ({e})."))?,
        })
    }

    pub fn picture(&mut self, data: &[u8], stride: i32) -> Res<()> {
        let (w, h, bgr) = self.source;
        if stride < w * 4 || (h - 1) as u64 * stride as u64 + (w * 4) as u64 > data.len() as u64 {
            return Err("Incomplete screen picture.".into());
        }
        self.rgb(data, stride, 4, bgr);
        Ok(())
    }

    fn rgb(&mut self, data: &[u8], stride: i32, step: usize, bgr: bool) {
        let h = self.source.1;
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
                        let p = &line[col * step..][..3];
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
    }

    #[cfg(windows)]
    pub fn convert(&mut self, pic: CameraFrame) -> Res<()> {
        if pic.size != self.size {
            return Err("The camera changed size.".into());
        }
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let data = pic.data;
        if pic.pixels == Pixels::Mjpeg {
            use image::{codecs::jpeg::JpegDecoder, ColorType, ImageDecoder};
            let bad = "Incomplete JPEG from the camera.";
            // Some JPEG readers fill in missing rows after a short USB transfer.
            if data.len() > 16 * 1024 * 1024 || !data.windows(2).rev().any(|b| b == [0xff, 0xd9]) {
                return Err(bad.into());
            }
            let jpeg = JpegDecoder::new(std::io::Cursor::new(data)).map_err(|_| bad)?;
            if jpeg.dimensions() != (w as u32, h as u32) || jpeg.color_type() != ColorType::Rgb8 {
                return Err("Unsupported JPEG from the camera.".into());
            }
            let mut rgb = vec![0; w * h * 3];
            jpeg.read_image(&mut rgb).map_err(|_| bad)?;
            self.rgb(&rgb, 3 * self.size.0, 3, false);
            return Ok(());
        }
        let nv = pic.pixels == Pixels::Nv12;
        let (rows, bytes) = if nv { (h + h / 2, w) } else { (h, 2 * w) };
        let stride = pic.stride as usize;
        if pic.stride < bytes as i32 || (rows - 1) * stride + bytes > data.len() {
            return Err("Incomplete camera picture.".into());
        }
        let (y, uv) = self.pixels.split_at_mut(w * h);
        let (u, v) = uv.split_at_mut(w * h / 4);
        if nv {
            let (light, colour) = data.split_at(h * stride);
            for (to, from) in y.chunks_exact_mut(w).zip(light.chunks(stride)) {
                to.copy_from_slice(&from[..w]);
            }
            for (row, line) in colour.chunks(stride).take(h / 2).enumerate() {
                for (i, &[a, b]) in line[..w].as_chunks::<2>().0.iter().enumerate() {
                    u[row * (w / 2) + i] = a;
                    v[row * (w / 2) + i] = b;
                }
            }
        } else {
            // YUY2 has a colour pair on each line. Average the two rows for I420.
            for row in 0..h / 2 {
                let top = &data[2 * row * stride..];
                let bottom = &top[stride..];
                for i in 0..w / 2 {
                    let k = row * (w / 2) + i;
                    let j = 4 * i;
                    let l = 2 * (row * w + i);
                    y[l] = top[j];
                    y[l + 1] = top[j + 2];
                    y[l + w] = bottom[j];
                    y[l + w + 1] = bottom[j + 2];
                    u[k] = top[j + 1].midpoint(bottom[j + 1]);
                    v[k] = top[j + 3].midpoint(bottom[j + 3]);
                }
            }
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn convert(&mut self, pic: crate::os::CameraFrame) -> Res<()> {
        if pic.size != self.size {
            return Err("The camera changed size.".into());
        }
        self.picture(pic.data, pic.stride)
    }

    #[cfg(target_os = "android")]
    pub fn convert(&mut self, pic: crate::os::CameraFrame) -> Res<()> {
        if pic.size != self.size || pic.data.len() != self.pixels.len() {
            return Err("Incomplete camera picture.".into());
        }
        self.front = pic.front;
        std::mem::swap(&mut self.pixels, pic.data);
        Ok(())
    }

    pub fn small(&self, p: &mut super::Picture) {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let (y, colour) = self.pixels.split_at(w * h);
        let (u, v) = colour.split_at(w * h / 4);
        p.shrink((w, h), [(y, w), (u, w / 2), (v, w / 2)]);
    }

    #[cfg(any(windows, target_os = "macos", target_os = "android"))]
    pub fn mirror(&self, p: &mut super::Picture) {
        (p.w, p.h, p.full) = (self.size.0 as usize, self.size.1 as usize, false);
        let mut src = &self.pixels[..];
        for (i, plane) in p.planes.iter_mut().enumerate() {
            let (w, h) = if i == 0 { (p.w, p.h) } else { (p.w / 2, p.h / 2) };
            plane.clear();
            plane.extend_from_slice(&src[..w * h]);
            #[cfg(target_os = "android")]
            if !self.front {
                continue;
            }
            for row in plane.chunks_exact_mut(w) {
                row.reverse();
            }
            src = &src[w * h..];
        }
    }

    pub fn pack(&mut self, whole: bool) -> Res<Vec<u8>> {
        let (w, h) = self.size;
        let p = Picture::from_i420(&self.pixels, w as u32, h as u32).ok_or("Incomplete video picture.")?;
        let frame = self.encoder.encode(&p, whole).map_err(|e| format!("Could not encode video ({e})."))?;
        // Rate control can skip a frame.
        Ok(frame.map(|f| f.data).unwrap_or_default())
    }
}

fn sample(i: i32, from: i32, to: i32) -> i32 {
    (2 * i + 1) * from / (2 * to)
}

#[cfg(all(test, windows))]
mod tests {
    use super::super::{Codec, Decoder, Picture};
    use super::{CameraFrame, Encoder, Pixels};

    #[test]
    fn camera_formats_and_mirror() {
        assert!(Encoder::camera((1280, 721)).is_err());
        let mut encoder = Encoder::camera((64, 32)).unwrap();
        let mut picture = Picture::default();
        for pixels in [Pixels::Yuyv, Pixels::Nv12, Pixels::Mjpeg] {
            // Red on the left, white on the right, with padding after each row.
            let mut data = vec![];
            let stride = if pixels == Pixels::Yuyv { 144 } else { 80 };
            match pixels {
                Pixels::Mjpeg => {
                    let row = [[255u8, 0, 0].repeat(32), vec![255; 96]].concat();
                    image::codecs::jpeg::JpegEncoder::new(&mut data)
                        .encode(&row.repeat(32), 64, 32, image::ExtendedColorType::Rgb8)
                        .unwrap();
                }
                Pixels::Nv12 => {
                    data = [[82; 32].as_slice(), &[235; 32], &[0; 16]].concat().repeat(32);
                    data.extend([[90, 240].repeat(16), vec![128; 32], vec![0; 16]].concat().repeat(16));
                }
                Pixels::Yuyv => {
                    // Different chroma on alternating rows must be averaged.
                    for u in [80, 100].repeat(16) {
                        data.extend([82, u, 82, 240].repeat(16));
                        data.extend([235, 128, 235, 128].repeat(16));
                        data.extend([0; 16]);
                    }
                }
            }
            let frame = |n| CameraFrame { size: (64, 32), stride, pixels, data: &data[..n] };
            assert!(encoder.convert(frame(data.len() - 17)).is_err());
            encoder.convert(frame(data.len())).unwrap();
            encoder.mirror(&mut picture);
            let [y, u, v] = &picture.planes;
            assert!(y[0] > 220 && y[63].abs_diff(82) < 6 && y[64 * 31 + 63].abs_diff(82) < 6, "{pixels:?}");
            assert!(u[31].abs_diff(90) < 6 && v[31] > 220 && u[0].abs_diff(128) < 6);
            let mut decoder = Decoder::new(Codec::Vp8).unwrap();
            assert!(decoder.decode(&encoder.pack(true).unwrap()).unwrap());
            decoder.give(&mut picture).unwrap();
            let [y, u, v] = &picture.planes;
            assert!(y[0].abs_diff(82) < 8 && y[63] > 220 && u[0].abs_diff(90) < 8 && v[0] > 220);
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn mac_camera_mirrors_only_the_preview() {
    use super::{Codec, Decoder, Picture};
    use crate::os::CameraFrame;
    assert!(Encoder::camera((1280, 722)).is_err());
    let mut encoder = Encoder::camera((64, 32)).unwrap();
    let data = [[0, 0, 255, 255].repeat(32), vec![255; 128], vec![0; 16]].concat().repeat(32);
    let frame = |n| CameraFrame { size: (64, 32), stride: 272, data: &data[..n] };
    assert!(encoder.convert(frame(data.len() - 17)).is_err());
    encoder.convert(frame(data.len() - 16)).unwrap();
    let mut picture = Picture::default();
    encoder.mirror(&mut picture);
    let [y, u, v] = &picture.planes;
    assert!(y[0] > 220 && y[63].abs_diff(82) < 6 && u[31].abs_diff(90) < 6 && v[31] > 220);
    let mut decoder = Decoder::new(Codec::Vp8).unwrap();
    assert!(decoder.decode(&encoder.pack(true).unwrap()).unwrap());
    decoder.give(&mut picture).unwrap();
    let [y, u, v] = &picture.planes;
    assert!(y[0].abs_diff(82) < 8 && y[63] > 220 && u[0].abs_diff(90) < 8 && v[0] > 220);
}

#[cfg(test)]
#[test]
fn a_small_copy_of_a_screen_keeps_its_colours() {
    // Red, in the order that Windows uses.
    let mut encoder = Encoder::new((1920, 1080, true), Default::default()).unwrap();
    encoder.picture(&[0, 0, 255, 255].repeat(1920 * 1080), 1920 * 4).unwrap();
    let mut p = super::Picture::default();
    encoder.small(&mut p);
    assert_eq!((p.w, p.h), (480, 270));
    for (plane, want) in p.planes.iter().zip([82u8, 90, 240]) {
        assert!(plane.iter().all(|v| v.abs_diff(want) < 3), "{} is not {want}", plane[0]);
    }
}
