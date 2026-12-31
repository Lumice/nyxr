//! One reusable YUV picture. libswscale shrinks and converts straight into it.
//! VP8 works in browsers and leaves just one header clear in encrypted calls.

use super::{find, Av, Frame, Packet, Res};
use crate::os::library;
use std::ffi::{c_char, c_void, CString};
use std::ptr::null_mut;

type Ptr = *mut c_void;
type Scale = unsafe extern "C" fn(Ptr, *const *const u8, *const i32, i32, i32, *const *mut u8, *const i32) -> i32;

/// libavutil 60 removed key_frame. The compiler supplies the padding before pts.
#[repr(C)]
struct TimedFrame<const KEY: usize> {
    frame: Frame,
    key_frame: [i32; KEY],
    kind: i32,
    aspect: [i32; 2],
    pts: i64,
}

pub struct Encoder {
    av: Av,
    ctx: Ptr,
    frame: *mut Frame,
    packet: *mut Packet,
    scaler: Ptr,
    #[cfg(target_os = "linux")]
    jpeg: Option<super::Decoder>,
    #[cfg(target_os = "linux")]
    format: Option<i32>,
    scale: Scale,
    free: unsafe extern "C" fn(Ptr),
    writable: unsafe extern "C" fn(*mut Frame) -> i32,
    send: unsafe extern "C" fn(Ptr, *const Frame) -> i32,
    receive: unsafe extern "C" fn(Ptr, *mut Packet) -> i32,
    pub source: (i32, i32, bool),
    pub size: (i32, i32),
    pts: i64,
}

impl Encoder {
    pub fn new(source: (i32, i32, bool), quality: crate::voice::Quality) -> Res<Self> {
        Self::start(source, false, quality)
    }
    fn start(source: (i32, i32, bool), camera: bool, quality: crate::voice::Quality) -> Res<Self> {
        let (w, h, bgr) = source;
        if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
            return Err("Invalid screen size.".into());
        }
        let av = Av::load()?;
        let v = av.version;
        let l = library(&[&format!("libavcodec.so.{v}")], "libavcodec")?;
        let u = library(&[&format!("libavutil.so.{}", v - 2)], "libavutil")?;
        let s = library(&[&format!("libswscale.so.{}", v - 53)], "libswscale")?;
        let size = quality.fit(w, h);
        let (x, y) = size;
        // SAFETY: signatures from libavcodec, libavutil and libswscale. Drop owns
        // every allocation, including when a later step fails.
        unsafe {
            let encoder: unsafe extern "C" fn(*const c_char) -> Ptr = find(l, "avcodec_find_encoder_by_name")?;
            let codec = encoder(c"libvpx".as_ptr());
            if codec.is_null() {
                return Err("Sharing needs libavcodec with the libvpx VP8 encoder.".into());
            }
            let buffer: unsafe extern "C" fn(*mut Frame, i32) -> i32 = find(u, "av_frame_get_buffer")?;
            let scaler: unsafe extern "C" fn(i32, i32, i32, i32, i32, i32, i32, Ptr, Ptr, *const f64) -> Ptr =
                find(s, "sws_getContext")?;
            let mut e = Self {
                av,
                source,
                size,
                pts: 0,
                scale: find(s, "sws_scale")?,
                free: find(s, "sws_freeContext")?,
                writable: find(u, "av_frame_make_writable")?,
                send: find(l, "avcodec_send_frame")?,
                receive: find(l, "avcodec_receive_packet")?,
                ctx: (av.new)(codec),
                frame: (av.frame)(),
                packet: (av.packet)(),
                scaler: null_mut(),
                #[cfg(target_os = "linux")]
                jpeg: None,
                #[cfg(target_os = "linux")]
                format: None,
            };
            if e.ctx.is_null() || e.frame.is_null() || e.packet.is_null() {
                return Err("No memory for video.".into());
            }
            // BGRA or RGBA to YUV420P, bilinear if it needs to shrink.
            if !camera {
                e.scaler =
                    scaler(w, h, if bgr { 28 } else { 26 }, x, y, 0, 2, null_mut(), null_mut(), std::ptr::null());
            }
            let f = &mut *e.frame;
            (f.w, f.h, f.format) = (x, y, 0);
            if (!camera && e.scaler.is_null()) || buffer(f, 32) < 0 {
                return Err("Could not make room for video.".into());
            }
            let dims = CString::new(format!("{x}x{y}")).unwrap();
            let time = CString::new(format!("1/{}", quality.fps)).unwrap();
            let bits = CString::new(quality.bitrate.to_string()).unwrap();
            for (k, val) in [
                (c"video_size", &*dims),
                (c"pixel_format", c"yuv420p"),
                (c"time_base", &*time),
                (c"b", if camera { c"1700000" } else { &*bits }),
                (c"threads", c"1"),
                (c"deadline", c"realtime"),
                (c"cpu-used", c"16"),
                (c"lag-in-frames", c"0"),
            ] {
                if (av.set)(e.ctx, k.as_ptr(), val.as_ptr(), 1) < 0 {
                    return Err(format!("libvpx refused {}.", k.to_string_lossy()));
                }
            }
            if (av.open)(e.ctx, codec, null_mut()) != 0 {
                return Err("Could not start the VP8 encoder.".into());
            }
            Ok(e)
        }
    }

    pub fn picture(&mut self, data: &[u8], stride: i32) -> Res<()> {
        let (w, h, _) = self.source;
        if stride < w * 4 || (h - 1) as u64 * stride as u64 + (w * 4) as u64 > data.len() as u64 {
            return Err("Incomplete screen picture.".into());
        }
        // SAFETY: one packed input plane of the size above and a frame allocated
        // for exactly the output size requested from the scaler.
        unsafe {
            if (self.writable)(self.frame) < 0 {
                return Err("No memory for video.".into());
            }
            let f = &*self.frame;
            let src = [data.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null()];
            if (self.scale)(
                self.scaler,
                src.as_ptr(),
                [stride, 0, 0, 0].as_ptr(),
                0,
                h,
                f.data.as_ptr(),
                f.line.as_ptr(),
            ) != f.h
            {
                return Err("Could not resize the screen.".into());
            }
        }
        Ok(())
    }

    pub fn pack(&mut self, whole: bool) -> Res<Vec<u8>> {
        // SAFETY: both layouts start with Frame. The packet belongs to us
        // until unref, and this encoder has no delay.
        unsafe {
            if self.av.version == 61 {
                let f = &mut *self.frame.cast::<TimedFrame<1>>();
                (f.kind, f.pts) = (i32::from(whole), self.pts);
            } else {
                let f = &mut *self.frame.cast::<TimedFrame<0>>();
                (f.kind, f.pts) = (i32::from(whole), self.pts);
            }
            self.pts += 1;
            if (self.send)(self.ctx, self.frame) < 0 || (self.receive)(self.ctx, self.packet) < 0 {
                return Err("Could not encode the video.".into());
            }
            let p = &*self.packet;
            let data = std::slice::from_raw_parts(p.data, p.size as usize).to_vec();
            (self.av.packet_empty)(self.packet);
            Ok(data)
        }
    }
}

impl Encoder {
    pub fn small(&self, p: &mut super::Picture) {
        // SAFETY: av_frame_get_buffer allocated an even-sized YUV420P frame.
        let f = unsafe { &*self.frame };
        let (w, h) = (f.w as usize, f.h as usize);
        let plane = |i: usize| {
            let (w, h, line) = if i == 0 { (w, h, f.line[0]) } else { (w / 2, h / 2, f.line[i]) };
            let line = line as usize;
            (unsafe { std::slice::from_raw_parts(f.data[i], line * (h - 1) + w) }, line)
        };
        p.shrink((w, h), [plane(0), plane(1), plane(2)]);
    }
}

#[cfg(target_os = "linux")]
impl Encoder {
    pub fn camera((w, h): (i32, i32)) -> Res<Self> {
        if !(32..=3840).contains(&w) || !(32..=2160).contains(&h) || (w | h) & 1 != 0 {
            return Err("Unsupported camera size.".into());
        }
        // What is larger goes out as 720p.
        Self::start((w, h, false), true, crate::voice::Quality { height: 720, ..Default::default() })
    }

    pub fn convert(&mut self, pic: crate::os::CameraFrame) -> Res<()> {
        use crate::os::Pixels;
        let (w, h, _) = self.source;
        if pic.size != (w, h) {
            return Err("The camera changed size.".into());
        }
        let mut src = [std::ptr::null(); 8];
        let mut lines = [0; 8];
        let format = match pic.pixels {
            Pixels::Mjpeg => {
                if self.jpeg.is_none() {
                    self.jpeg = Some(super::Decoder::named(self.av, None)?);
                }
                let d = self.jpeg.as_mut().unwrap();
                if !d.decode(pic.data)? {
                    return Err("Incomplete JPEG from the camera.".into());
                }
                // SAFETY: the decoder owns this frame until the next decode.
                let f = unsafe { &*d.frame };
                if (f.w, f.h) != (w, h) || !matches!(f.format, 0 | 4 | 5 | 12..=14) {
                    return Err("Unsupported JPEG from the camera.".into());
                }
                src = f.data.map(|p| p.cast_const());
                lines = f.line;
                f.format
            }
            pixels => {
                let nv = pixels == Pixels::Nv12;
                let stride = pic.stride;
                let rows = if nv { h + h / 2 } else { h };
                let width = if nv { w } else { 2 * w };
                if stride < width || (rows - 1) as u64 * stride as u64 + width as u64 > pic.data.len() as u64 {
                    return Err("Incomplete camera picture.".into());
                }
                src[0] = pic.data.as_ptr();
                lines[0] = stride;
                if nv {
                    lines[1] = stride;
                    src[1] = pic.data[stride as usize * h as usize..].as_ptr();
                    23 // AV_PIX_FMT_NV12
                } else {
                    1
                } // AV_PIX_FMT_YUYV422
            }
        };
        // SAFETY: the input planes above live through sws_scale. The output
        // belongs to the encoder and has the size asked for here.
        unsafe {
            let (x, y) = self.size;
            if self.format != Some(format) {
                let s = library(&[&format!("libswscale.so.{}", self.av.version - 53)], "libswscale")?;
                let scaler: unsafe extern "C" fn(i32, i32, i32, i32, i32, i32, i32, Ptr, Ptr, *const f64) -> Ptr =
                    find(s, "sws_getContext")?;
                (self.free)(self.scaler);
                self.scaler = scaler(w, h, format, x, y, 0, 2, null_mut(), null_mut(), std::ptr::null());
                self.format = Some(format);
            }
            if self.scaler.is_null() || (self.writable)(self.frame) < 0 {
                return Err("No room for camera video.".into());
            }
            let f = &*self.frame;
            if (self.scale)(self.scaler, src.as_ptr(), lines.as_ptr(), 0, h, f.data.as_ptr(), f.line.as_ptr()) != y {
                return Err("Could not convert the camera picture.".into());
            }
        }
        Ok(())
    }

    /// Reverse only the window's copy, never the encoder's.
    pub fn mirror(&self, p: &mut super::Picture) {
        // SAFETY: av_frame_get_buffer allocated an even-sized YUV420P frame.
        let f = unsafe { &*self.frame };
        (p.w, p.h, p.full) = (f.w as usize, f.h as usize, false);
        for (i, to) in p.planes.iter_mut().enumerate() {
            let (w, h) = if i == 0 { (p.w, p.h) } else { (p.w / 2, p.h / 2) };
            to.resize(w * h, 0);
            for (y, row) in to.chunks_exact_mut(w).enumerate() {
                let from = unsafe { std::slice::from_raw_parts(f.data[i].add(y * f.line[i] as usize), w) };
                row.copy_from_slice(from);
                row.reverse();
            }
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: each function accepts null and its own allocation.
        unsafe {
            (self.free)(self.scaler);
            (self.av.frame_free)((&raw mut self.frame).cast());
            (self.av.packet_free)((&raw mut self.packet).cast());
            (self.av.free)(&mut self.ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_os = "macos"))]
    use super::super::{Codec, Decoder, Picture};
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn only_pixels_are_required_on_the_last_camera_row() {
        use crate::os::{CameraFrame, Pixels};
        let Ok(mut e) = Encoder::camera((64, 32)) else { return };
        for (pixels, stride, rows) in [(Pixels::Yuyv, 129, 32), (Pixels::Nv12, 65, 48)] {
            let mut data = vec![128; stride * rows];
            for row in data.chunks_exact_mut(stride) {
                row[stride - 1] = 0;
            }
            let frame = |n| CameraFrame { size: (64, 32), stride: stride as i32, pixels, data: &data[..n] };
            assert!(e.convert(frame(data.len() - 2)).is_err());
            e.convert(frame(data.len() - 1)).unwrap();
            let mut p = Picture::default();
            e.mirror(&mut p);
            assert!(p.planes.iter().flatten().all(|&b| b == 128), "{pixels:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_large_virtual_camera_is_made_smaller() {
        use crate::os::{CameraFrame, Pixels};
        let Ok(mut e) = Encoder::camera((1920, 1080)) else { return };
        assert_eq!(e.size, (1280, 720));
        let mut data = [82, 90, 82, 240].repeat(480);
        data.extend([235, 128, 235, 128].repeat(480));
        let data = data.repeat(1080);
        let pic = CameraFrame { size: (1920, 1080), stride: 3840, pixels: Pixels::Yuyv, data: &data };
        e.convert(pic).unwrap();
        let mut p = Picture::default();
        e.mirror(&mut p);
        assert_eq!((p.w, p.h), (1280, 720));
        assert!(p.planes[0][0] > 220 && p.planes[0][1279].abs_diff(82) < 6);
        assert!(!e.pack(true).unwrap().is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn camera_formats_and_mirror() {
        use crate::os::{CameraFrame, Pixels};
        let Ok(mut e) = Encoder::camera((64, 32)) else { return };
        let mut p = Picture::default();
        for pixels in [Pixels::Yuyv, Pixels::Nv12, Pixels::Mjpeg] {
            let mut data = vec![];
            let stride = if pixels == Pixels::Yuyv { 144 } else { 80 };
            if pixels == Pixels::Mjpeg {
                let rgb: Vec<_> =
                    (0..64 * 32).flat_map(|i| if i % 64 < 32 { [255u8, 0, 0] } else { [255, 255, 255] }).collect();
                image::codecs::jpeg::JpegEncoder::new(&mut data)
                    .encode(&rgb, 64, 32, image::ExtendedColorType::Rgb8)
                    .unwrap();
            } else {
                for _ in 0..32 {
                    if pixels == Pixels::Nv12 {
                        data.extend([82; 32]);
                        data.extend([235; 32]);
                    } else {
                        data.extend([82, 90, 82, 240].repeat(16));
                        data.extend([235, 128, 235, 128].repeat(16));
                    }
                    data.extend([0; 16]);
                }
                if pixels == Pixels::Nv12 {
                    for _ in 0..16 {
                        data.extend([90, 240].repeat(16));
                        data.extend([128; 32]);
                        data.extend([0; 16]);
                    }
                }
            }
            let frame = |n| CameraFrame { size: (64, 32), stride, pixels, data: &data[..n] };
            assert!(e.convert(frame(4)).is_err());
            e.convert(frame(data.len())).unwrap();
            e.mirror(&mut p);
            assert!(p.planes[0][0] > 220 && p.planes[0][63].abs_diff(82) < 6, "{pixels:?}");
            assert!(p.planes[1][31].abs_diff(90) < 6 && p.planes[2][31] > 220);
            let mut d = Decoder::new(e.av, Codec::Vp8).unwrap();
            assert!(d.decode(&e.pack(true).unwrap()).unwrap());
            d.give(&mut p).unwrap();
            assert!(p.planes[0][63] > 220 && p.planes[0][0].abs_diff(82) < 8);
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn vp8_round_trip() {
        for bgr in [true, false] {
            let Ok(mut e) = Encoder::new((320, 240, bgr), Default::default()) else { return };
            let mut d = Decoder::new(e.av, Codec::Vp8).unwrap();
            let stride = 320 * 4 + 32;
            let data = if bgr { [40, 40, 200, 255] } else { [200, 40, 40, 255] }.repeat(stride * 240 / 4);
            assert!(e.picture(&data[..320], stride as i32).is_err());
            e.picture(&data, stride as i32).unwrap();
            for whole in [true, false, true] {
                let frame = e.pack(whole).unwrap();
                assert_eq!(frame[0] & 1 == 0, whole);
                assert!(d.decode(&frame).unwrap());
                let mut p = Picture::default();
                d.give(&mut p).unwrap();
                assert_eq!((p.w, p.h), (320, 240));
                assert!(p.planes[2][0] > 180);
            }
        }
    }
}
