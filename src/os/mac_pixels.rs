//! Keep at most one waiting frame. The capture queue must never wait for VP8.
use super::Desktop;
use objc2_core_foundation::CFRetained;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::*;

pub const BGRA: u32 = kCVPixelFormatType_32BGRA;
pub struct Image(pub CFRetained<CVPixelBuffer>);

// SAFETY: the capture frameworks lend immutable pictures. Retain one until
// the consumer is finished and lock it there before touching its bytes.
unsafe impl Send for Image {}

impl Image {
    pub fn from_sample(sample: &CMSampleBuffer) -> Option<Self> {
        // SAFETY: a live video sample from the output delegate.
        unsafe { sample.image_buffer().map(Self) }
    }

    pub fn read(&self, take: impl FnOnce(Desktop) -> Result<(), String>) -> Result<(), String> {
        let p = &self.0;
        let (w, h) = (CVPixelBufferGetWidth(p), CVPixelBufferGetHeight(p));
        let stride = CVPixelBufferGetBytesPerRow(p);
        if CVPixelBufferGetPixelFormatType(p) != BGRA
            || !(1..=16384).contains(&w)
            || !(1..=16384).contains(&h)
            || !(4 * w..=1 << 20).contains(&stride)
        {
            return Err("Unexpected video format.".into());
        }
        let _lock = Read::lock(p)?;
        let base = CVPixelBufferGetBaseAddress(p);
        let len = (h - 1) * stride + 4 * w;
        if base.is_null() || len > CVPixelBufferGetDataSize(p) {
            return Err("Incomplete video picture.".into());
        }
        // SAFETY: packed BGRA, bounded by the locked allocation. No slice escapes take.
        let data = unsafe { std::slice::from_raw_parts(base.cast(), len) };
        take(Desktop { source: (w as i32, h as i32, true), stride: stride as i32, data })
    }
}

pub struct Read<'a>(&'a CVPixelBuffer);
impl<'a> Read<'a> {
    pub fn lock(p: &'a CVPixelBuffer) -> Result<Self, String> {
        // SAFETY: paired with the same flags in Drop.
        if unsafe { CVPixelBufferLockBaseAddress(p, CVPixelBufferLockFlags::ReadOnly) } != 0 {
            return Err("Could not read the video picture.".into());
        }
        Ok(Self(p))
    }
}
impl Drop for Read<'_> {
    fn drop(&mut self) {
        unsafe {
            CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null_mut, NonNull};

    #[test]
    fn read_a_padded_frame_and_unlock_even_after_an_error() {
        let mut raw = null_mut();
        // SAFETY: Core Video allocates and owns the rows. Initialise them under a write lock.
        let image = unsafe {
            assert_eq!(CVPixelBufferCreate(None, 66, 34, BGRA, None, NonNull::from(&mut raw)), 0);
            let image = Image(CFRetained::from_raw(NonNull::new(raw).unwrap()));
            let p = &image.0;
            assert_eq!(CVPixelBufferLockBaseAddress(p, CVPixelBufferLockFlags::empty()), 0);
            let stride = CVPixelBufferGetBytesPerRow(p);
            let bytes = std::slice::from_raw_parts_mut(CVPixelBufferGetBaseAddress(p).cast::<u8>(), stride * 34);
            for row in bytes.chunks_exact_mut(stride) {
                row[..66 * 4].fill(42);
                row[66 * 4..].fill(0);
            }
            assert_eq!(CVPixelBufferUnlockBaseAddress(p, CVPixelBufferLockFlags::empty()), 0);
            image
        };
        assert_eq!(image.read(|_| Err("stop".into())).unwrap_err(), "stop");
        image
            .read(|p| {
                assert_eq!(p.source, (66, 34, true));
                assert_eq!(p.data.len(), 33 * p.stride as usize + 66 * 4);
                for row in p.data.chunks(p.stride as usize) {
                    assert_eq!(&row[..66 * 4], &[42; 66 * 4]);
                }
                Ok(())
            })
            .unwrap();
    }
}
