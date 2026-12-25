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
    scale: Scale,
    free: unsafe extern "C" fn(Ptr),
    writable: unsafe extern "C" fn(*mut Frame) -> i32,
    send: unsafe extern "C" fn(Ptr, *const Frame) -> i32,
    receive: unsafe extern "C" fn(Ptr, *mut Packet) -> i32,
    pub source: (i32, i32, bool),
    pub size: (i32, i32),
    pts: i64,
}

fn fit(w: i32, h: i32) -> (i32, i32) {
    let factor = (1920.0 / w as f64).min(1080.0 / h as f64).min(1.0);
    let even = |n| ((n as f64 * factor) as i32 & !1).max(2);
    (even(w), even(h))
}

impl Encoder {
    pub fn new(source: (i32, i32, bool)) -> Res<Self> {
        let (w, h, bgr) = source;
        if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
            return Err("Invalid screen size.".into());
        }
        let av = Av::load()?;
        let v = av.version;
        let l = library(&[&format!("libavcodec.so.{v}")], "libavcodec")?;
        let u = library(&[&format!("libavutil.so.{}", v - 2)], "libavutil")?;
        let s = library(&[&format!("libswscale.so.{}", v - 53)], "libswscale")?;
        let size = fit(w, h);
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
            };
            if e.ctx.is_null() || e.frame.is_null() || e.packet.is_null() {
                return Err("No memory for screen sharing.".into());
            }
            // BGRA or RGBA to YUV420P, bilinear if it needs to shrink.
            e.scaler = scaler(w, h, if bgr { 28 } else { 26 }, x, y, 0, 2, null_mut(), null_mut(), std::ptr::null());
            let f = &mut *e.frame;
            (f.w, f.h, f.format) = (x, y, 0);
            if e.scaler.is_null() || buffer(f, 32) < 0 {
                return Err("Could not make room for a screen.".into());
            }
            let dims = CString::new(format!("{x}x{y}")).unwrap();
            for (k, val) in [
                (c"video_size", &*dims),
                (c"pixel_format", c"yuv420p"),
                (c"time_base", c"1/30"),
                (c"b", c"4500000"),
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
                return Err("No memory for screen sharing.".into());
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
                return Err("Could not encode the screen.".into());
            }
            let p = &*self.packet;
            let data = std::slice::from_raw_parts(p.data, p.size as usize).to_vec();
            (self.av.packet_empty)(self.packet);
            Ok(data)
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
    use super::super::{Codec, Decoder, Picture};
    use super::*;

    #[test]
    fn screen_size() {
        assert_eq!(fit(3840, 2160), (1920, 1080));
        assert_eq!(fit(1080, 1920), (606, 1080));
        assert_eq!(fit(801, 601), (800, 600));
    }

    #[test]
    fn vp8_round_trip() {
        for bgr in [true, false] {
            let Ok(mut e) = Encoder::new((320, 240, bgr)) else { return };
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
