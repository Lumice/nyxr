//! MediaCodec renders into a reader so Android tells us the exact layout of each plane.
use crate::voice::Picture;
use ndk_sys::*;
use std::ptr::null_mut;

type Res<T> = Result<T, String>;

fn check(status: media_status_t) -> Res<()> {
    if status.0 == 0 {
        Ok(())
    } else {
        Err(format!("Android could not decode H.264 ({}).", status.0))
    }
}

pub struct H264 {
    most: usize,
    session: Option<Session>,
}

impl H264 {
    pub fn new(most: usize) -> Self {
        Self { most, session: None }
    }

    pub fn decode(&mut self, data: &[u8], picture: &mut Picture) -> Res<bool> {
        if let Some(sps) = crate::os::sps::header(data) {
            if self.session.as_ref().is_none_or(|s| s.sps != sps) {
                self.session = None;
                let size = crate::os::sps::size(sps, self.most).ok_or("Unsupported H.264 picture size.")?;
                self.session = Some(Session::new(sps, size)?);
            }
        }
        self.session.as_mut().ok_or("Waiting for the H.264 sequence header.")?.decode(data, picture, self.most)
    }
}

struct Session {
    codec: *mut AMediaCodec,
    reader: *mut AImageReader,
    time: u64,
    sps: Vec<u8>,
}

impl Session {
    fn new(sps: &[u8], (w, h): (i32, i32)) -> Res<Self> {
        // SAFETY: all objects live on one decoder thread. The window belongs to the reader.
        unsafe {
            let codec = AMediaCodec_createDecoderByType(c"video/avc".as_ptr());
            if codec.is_null() {
                return Err("No H.264 decoder is available.".into());
            }
            let mut d = Self { codec, reader: null_mut(), time: 0, sps: sps.to_vec() };
            check(AImageReader_new(w, h, AIMAGE_FORMATS::AIMAGE_FORMAT_YUV_420_888.0 as i32, 3, &mut d.reader))?;
            let mut window = null_mut();
            check(AImageReader_getWindow(d.reader, &mut window))?;
            let f = AMediaFormat_new();
            if f.is_null() {
                return Err("Can't set up H.264.".into());
            }
            AMediaFormat_setString(f, c"mime".as_ptr(), c"video/avc".as_ptr());
            AMediaFormat_setInt32(f, c"width".as_ptr(), w);
            AMediaFormat_setInt32(f, c"height".as_ptr(), h);
            AMediaFormat_setInt32(f, c"max-input-size".as_ptr(), 2 << 20);
            AMediaFormat_setInt32(f, c"low-latency".as_ptr(), 1);
            let status = AMediaCodec_configure(codec, f, window, null_mut(), 0);
            AMediaFormat_delete(f);
            check(status)?;
            check(AMediaCodec_start(codec))?;
            Ok(d)
        }
    }

    fn decode(&mut self, data: &[u8], picture: &mut Picture, most: usize) -> Res<bool> {
        // SAFETY: only use a buffer between dequeue and queue or release.
        unsafe {
            let mut slot = AMediaCodec_dequeueInputBuffer(self.codec, 10000);
            // The first few frames can fill every input slot before the codec wakes up.
            let mut early = false;
            if slot == -1 {
                early = self.output(picture, most, 500_000)?;
                slot = AMediaCodec_dequeueInputBuffer(self.codec, 50000);
            }
            if slot < 0 {
                return Err("No room for an H.264 picture.".into());
            }
            let slot = slot as usize;
            let mut len = 0;
            let p = AMediaCodec_getInputBuffer(self.codec, slot, &mut len);
            if p.is_null() || data.len() > len {
                return Err("This H.264 picture is too large.".into());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            self.time += 33333;
            check(AMediaCodec_queueInputBuffer(self.codec, slot, 0, data.len(), self.time, 0))?;
            Ok(self.output(picture, most, if self.time == 33333 { 50000 } else { 10000 })? || early)
        }
    }

    fn output(&self, picture: &mut Picture, most: usize, mut wait: i64) -> Res<bool> {
        // SAFETY: release each dequeued output to this session's own reader exactly once.
        unsafe {
            let mut info = std::mem::zeroed();
            for _ in 0..8 {
                let out = AMediaCodec_dequeueOutputBuffer(self.codec, &mut info, wait);
                match out {
                    -3 | -2 => continue,
                    -1 => break,
                    n if n >= 0 => check(AMediaCodec_releaseOutputBuffer(self.codec, n as usize, true))?,
                    _ => return Err("H.264 decoding stopped.".into()),
                }
                wait = 0;
            }
            let mut image = null_mut();
            let mut result = AImageReader_acquireLatestImage(self.reader, &mut image);
            if wait == 0 && result == media_status_t::AMEDIA_IMGREADER_NO_BUFFER_AVAILABLE {
                std::thread::sleep(std::time::Duration::from_millis(1));
                result = AImageReader_acquireLatestImage(self.reader, &mut image);
            }
            if result == media_status_t::AMEDIA_IMGREADER_NO_BUFFER_AVAILABLE {
                return Ok(false);
            }
            check(result)?;
            let image = Image(image);
            image.copy(picture, most)
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: release the codec before the surface it writes to.
        unsafe {
            AMediaCodec_delete(self.codec);
            if !self.reader.is_null() {
                AImageReader_delete(self.reader);
            }
        }
    }
}

struct Image(*mut AImage);
impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: one acquired image.
        unsafe { AImage_delete(self.0) }
    }
}

impl Image {
    fn copy(&self, out: &mut Picture, most: usize) -> Res<bool> {
        // SAFETY: keep the image until all three planes have been copied to the drawing buffers.
        unsafe {
            let mut crop: AImageCropRect = std::mem::zeroed();
            check(AImage_getCropRect(self.0, &mut crop))?;
            let (left, top, right, bottom) = (crop.left, crop.top, crop.right, crop.bottom);
            if left < 0 || top < 0 || right <= left || bottom <= top || right > 16384 || bottom > 16384 {
                return Err("Invalid picture size.".into());
            }
            let (w, h) = ((right - left) as usize, (bottom - top) as usize);
            if w <= 16 || h <= 16 {
                return Ok(false);
            }
            if w * h > most {
                return Err("This H.264 picture is too large.".into());
            }
            for (i, to) in out.planes.iter_mut().enumerate() {
                let (mut data, mut len, mut step, mut pitch) = (null_mut(), 0, 0, 0);
                check(AImage_getPlaneData(self.0, i as i32, &mut data, &mut len))?;
                check(AImage_getPlaneRowStride(self.0, i as i32, &mut pitch))?;
                check(AImage_getPlanePixelStride(self.0, i as i32, &mut step))?;
                if data.is_null() || len <= 0 || pitch <= 0 || step <= 0 {
                    return Err("Missing picture plane.".into());
                }
                let scale = if i == 0 { 1 } else { 2 };
                let (x, y) = (left as usize / scale, top as usize / scale);
                let (width, height) = (w.div_ceil(scale), h.div_ceil(scale));
                let (pitch, step) = (pitch as usize, step as usize);
                let src = std::slice::from_raw_parts(data, len as usize);
                let span = (width - 1) * step + 1;
                if span > pitch || (y + height - 1) * pitch + x * step + span > src.len() {
                    return Err("Incomplete picture plane.".into());
                }
                to.clear();
                to.reserve_exact(width * height);
                for row in src[y * pitch + x * step..].chunks(pitch).take(height) {
                    if step == 1 {
                        to.extend_from_slice(&row[..width]);
                    } else {
                        to.extend(row[..span].iter().step_by(step));
                    }
                }
            }
            (out.w, out.h, out.full, out.hd) = (w, h, false, h >= 720);
            Ok(true)
        }
    }
}
