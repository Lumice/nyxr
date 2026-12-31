//! Decode off the call thread and swap complete pictures with the window.
use super::{Codec, Picture, Res, MOST, TINY};

enum Unpack {
    #[cfg(any(windows, target_os = "macos", target_os = "android"))]
    H264(crate::os::H264),
    Vp8(Box<vp8_decoder::Decoder>),
}

pub(super) struct Decoder {
    pub codec: Codec,
    unpack: Unpack,
    next: Picture,
}

impl Decoder {
    pub fn new(codec: Codec) -> Res<Self> {
        let unpack = match codec {
            #[cfg(any(target_os = "macos", target_os = "android"))]
            Codec::H264 => Unpack::H264(crate::os::H264::new(MOST)),
            #[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
            Codec::H264 => return Err("Only VP8 can be shown here.".into()),
            #[cfg(windows)]
            Codec::H264 => Unpack::H264(crate::os::H264::new(MOST).map_err(|e| {
                format!("Windows could not start H.264 ({e:#x}). On Windows N, install the Media Feature Pack.")
            })?),
            Codec::Vp8 => {
                let mut vp8 = Box::new(vp8_decoder::Decoder::new());
                vp8.set_max_pixels(MOST as u64);
                Unpack::Vp8(vp8)
            }
            other => return Err(format!("{} can't be shown here.", other.name())),
        };
        Ok(Self { codec, unpack, next: Picture::default() })
    }

    pub fn decode(&mut self, data: &[u8]) -> Res<bool> {
        let frame = match &mut self.unpack {
            #[cfg(windows)]
            Unpack::H264(d) => {
                return d.decode(data, &mut self.next).map_err(|e| format!("Windows could not decode H.264 ({e:#x})."))
            }
            #[cfg(any(target_os = "macos", target_os = "android"))]
            Unpack::H264(d) => return d.decode(data, &mut self.next),
            Unpack::Vp8(d) => d.decode(data).map_err(|e| e.to_string())?,
        };
        let Some(p) = frame else { return Ok(false) };
        let (w, h) = (p.width as usize, p.height as usize);
        if w <= TINY as usize || h <= TINY as usize {
            return Ok(false);
        }
        (self.next.w, self.next.h, self.next.full) = (w, h, false);
        for (i, (to, from)) in self.next.planes.iter_mut().zip([p.y, p.u, p.v]).enumerate() {
            let (width, height, pitch) =
                if i == 0 { (w, h, p.y_stride) } else { (w.div_ceil(2), h.div_ceil(2), p.uv_stride) };
            to.clear();
            to.reserve_exact(width * height);
            for row in from.chunks(pitch).take(height) {
                to.extend_from_slice(&row[..width]);
            }
        }
        Ok(true)
    }

    pub fn give(&mut self, p: &mut Picture) -> Res<()> {
        if self.next.w == 0 {
            return Err("Waiting for a complete picture.".into());
        }
        std::mem::swap(p, &mut self.next);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{pack::Encoder, Secret};
    use super::*;
    use crate::voice::crypto::tests::frames;

    #[test]
    fn encrypted_vp8_round_trip() {
        let key = Secret::new("test");
        for bgr in [true, false] {
            let mut encoder = Encoder::new((321, 241, bgr), Default::default()).unwrap();
            let mut decoder = Decoder::new(Codec::Vp8).unwrap();
            assert_eq!(decoder.codec, Codec::Vp8);
            let mut picture = Picture::default();
            let stride = 336 * 4;
            let colour = if bgr { [0, 0, 255, 255] } else { [255, 0, 0, 255] };
            let mut pixels = colour.repeat(stride * 241 / 4);
            for row in pixels.chunks_exact_mut(stride) {
                row[321 * 4..].fill(0);
            }
            assert!(encoder.picture(&pixels[..stride], stride as i32).is_err());
            for (i, whole) in [true, false, true].into_iter().enumerate() {
                for row in pixels.chunks_exact_mut(stride).take(100) {
                    row[..(i + 1) * 64 * 4].fill(255);
                }
                encoder.picture(&pixels, stride as i32).unwrap();
                let plain = encoder.pack(whole).unwrap();
                assert_eq!(plain[0] & 1 == 0, whole);
                let mut sealed = key.seal_vp8(&plain).unwrap();
                let clear = if whole { 10 } else { 3 };
                assert_eq!(sealed[..clear], plain[..clear]);
                let frame = key.open_picture(Codec::Vp8, &sealed).unwrap();
                sealed[clear] ^= 1;
                assert!(key.open_picture(Codec::Vp8, &sealed).is_none());
                assert!(decoder.decode(&frame).unwrap());
                decoder.give(&mut picture).unwrap();
                assert_eq!((picture.w, picture.h), (320, 240));
                let [y, u, v] = &picture.planes;
                assert!(y[i * 64 + 32] > 225 && y[239 * 320 + 319].abs_diff(82) < 8);
                assert!(u[119 * 160 + 159].abs_diff(90) < 8 && v[119 * 160 + 159].abs_diff(240) < 8);
            }
        }
    }

    #[test]
    fn watch_vp8_on_a_screen_and_a_camera() {
        use super::super::{formats, Piece, Reel, Screen, State};
        use std::sync::{mpsc, Arc};
        use std::time::Duration;

        #[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
        if !formats().contains(&Codec::Vp8) {
            return;
        }
        assert!(formats().contains(&Codec::Vp8));
        let (codec, key, _, sealed) = frames().into_iter().find(|f| f.0 == Codec::Vp8 && f.1).unwrap();
        let secret = Arc::new(Secret::new("the key"));
        for screen in [Arc::new(Screen::new("a", 1)), Screen::camera("b", 2)] {
            let (tx, rx) = mpsc::channel();
            let mut reel =
                Reel::start(screen.clone(), Some(secret.clone()), Arc::default(), move || tx.send(()).unwrap(), || {});
            reel.push(Piece {
                codec,
                data: sealed.clone().into(),
                at: std::time::Instant::now(),
                time: 0,
                key,
                gap: false,
            });
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(screen.state(), State::Playing);
            let p = screen.pic.lock().unwrap();
            assert_eq!((p.w, p.h), (67, 51));
            assert!(p.planes[0][48 * p.w + 5].abs_diff(123) < 12);
        }
    }

    #[test]
    fn linux_vp8_with_odd_dimensions() {
        let mut d = Decoder::new(Codec::Vp8).unwrap();
        let mut p = Picture::default();
        let mut bad = None;
        for (_, _, mut plain, _) in frames().into_iter().filter(|f| f.0 == Codec::Vp8) {
            assert!(d.decode(&plain).unwrap());
            d.give(&mut p).unwrap();
            assert_eq!((p.w, p.h), (67, 51));
            assert_eq!(p.planes.each_ref().map(Vec::len), [67 * 51, 34 * 26, 34 * 26]);
            if plain[0] & 1 == 0 {
                plain[6..10].fill(255);
                bad = Some(plain);
            }
        }
        assert!(d.decode(&bad.unwrap()).is_err());
    }

    #[cfg(any(windows, target_os = "macos", target_os = "android"))]
    #[test]
    fn livekit_h264_changes_size() {
        #[cfg(windows)]
        if !crate::os::has_h264() {
            eprintln!("No Media Foundation H.264 decoder here.");
            assert!(!super::super::formats().contains(&Codec::H264));
            return;
        }
        assert!(super::super::formats().contains(&Codec::H264));
        let mut d = Decoder::new(Codec::H264).unwrap();
        let key = Secret::new("the key");
        let mut p = Picture::default();
        let mut sizes = vec![];
        for (c, _, _, sealed) in frames().into_iter().filter(|f| f.0 == Codec::H264) {
            let plain = key.open_picture(c, &sealed).unwrap();
            if d.decode(&plain).unwrap() {
                d.give(&mut p).unwrap();
                sizes.push((p.w, p.h));
                let pixels = p.w * p.h;
                assert_eq!(p.planes.each_ref().map(Vec::len), [pixels, pixels / 4, pixels / 4]);
                let value = if p.w == 66 { 76 } else { 92 };
                assert!(p.planes[0][(p.h - 3) * p.w + 5].abs_diff(value) < 12);
            }
        }
        sizes.dedup();
        assert_eq!(sizes, [(66, 50), (98, 34)]);
    }
}
