//! VideoToolbox accepts length-prefixed NAL units. Keep the stream's
//! parameter sets and start a fresh decoder when the sender changes size.
use super::mac_pixels::Read;
use crate::voice::Picture;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained};
use objc2_core_media::*;
use objc2_core_video::*;
use objc2_video_toolbox::*;
use std::ffi::c_void;
use std::ptr::{null, null_mut, NonNull};

type Res<T> = Result<T, String>;
const BAD: &str = "Incomplete H.264 picture.";
const LARGE: &str = "This H.264 picture is too large.";
const NV12: u32 = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;

fn ok(status: i32) -> Res<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("macOS could not decode H.264 ({status})."))
    }
}

pub struct H264 {
    most: usize,
    sps: Vec<u8>,
    pps: Vec<u8>,
    decoder: Option<Session>,
    bytes: Vec<u8>,
}

impl H264 {
    pub fn new(most: usize) -> Self {
        Self { most, sps: vec![], pps: vec![], decoder: None, bytes: vec![] }
    }

    fn unpack(&mut self, data: &[u8]) -> Res<bool> {
        self.bytes.clear();
        let mut starts = data.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| i);
        let mut at = starts.next().ok_or(BAD)?;
        let mut slices = false;
        loop {
            let next = starts.next();
            let mut end = next.unwrap_or(data.len());
            // Annex B permits both three and four byte start codes and trailing zeros.
            while end > at + 3 && data[end - 1] == 0 {
                end -= 1;
            }
            let nalu = data.get(at + 3..end).filter(|n| !n.is_empty()).ok_or(BAD)?;
            match nalu[0] & 31 {
                kind @ (7 | 8) => {
                    let old = if kind == 7 { &mut self.sps } else { &mut self.pps };
                    if nalu.len() > u16::MAX as usize {
                        return Err(BAD.into());
                    }
                    if old.as_slice() != nalu {
                        self.decoder = None;
                        old.clear();
                        old.extend_from_slice(nalu);
                    }
                }
                1..=5 => {
                    let count = u32::try_from(nalu.len()).map_err(|_| LARGE)?;
                    self.bytes.extend_from_slice(&count.to_be_bytes());
                    self.bytes.extend_from_slice(nalu);
                    slices = true;
                }
                _ => {}
            }
            let Some(i) = next else { break };
            at = i;
        }
        Ok(slices)
    }

    pub fn decode(&mut self, data: &[u8], picture: &mut Picture) -> Res<bool> {
        if !self.unpack(data)? {
            return Ok(false);
        }
        if self.decoder.is_none() {
            self.decoder = Some(Session::new(&self.sps, &self.pps, self.most)?);
        }
        let result = self.decoder.as_ref().unwrap().decode(&self.bytes, picture);
        if result.is_err() {
            self.decoder = None;
        }
        result
    }
}

struct Session {
    decoder: CFRetained<VTDecompressionSession>,
    format: CFRetained<CMFormatDescription>,
    size: (usize, usize),
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: all decode calls finish synchronously before the session is released.
        unsafe {
            self.decoder.invalidate();
        }
    }
}

impl Session {
    fn new(sps: &[u8], pps: &[u8], most: usize) -> Res<Self> {
        if sps.is_empty() || pps.is_empty() {
            return Err(BAD.into());
        }
        let mut sets = [NonNull::from(sps).cast::<u8>(), NonNull::from(pps).cast::<u8>()];
        let mut lengths = [sps.len(), pps.len()];
        // SAFETY: both parameter sets are live for the call. Each successful
        // Create returns one retained reference.
        unsafe {
            let mut raw = null();
            ok(CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                2,
                NonNull::from(&mut sets).cast(),
                NonNull::from(&mut lengths).cast(),
                4,
                NonNull::from(&mut raw),
            ))?;
            let format = CFRetained::from_raw(NonNull::new(raw.cast_mut()).ok_or(BAD)?);
            let d = CMVideoFormatDescriptionGetDimensions(&format);
            if d.width <= 0 || d.height <= 0 || (d.width as usize) * (d.height as usize) > most {
                return Err(LARGE.into());
            }
            let visible = CMVideoFormatDescriptionGetPresentationDimensions(&format, false, true);
            let size = (visible.width as usize, visible.height as usize);
            if size.0 > d.width as usize || size.1 > d.height as usize {
                return Err(BAD.into());
            }
            let attrs =
                CFDictionary::from_slices(&[kCVPixelBufferPixelFormatTypeKey], &[&*CFNumber::new_i32(NV12 as i32)]);
            let callback = VTDecompressionOutputCallbackRecord {
                decompressionOutputCallback: Some(receive),
                decompressionOutputRefCon: null_mut(),
            };
            let mut raw = null_mut();
            ok(VTDecompressionSession::create(
                None,
                &format,
                None,
                Some(attrs.as_ref()),
                &callback,
                NonNull::from(&mut raw),
            ))?;
            let decoder = CFRetained::from_raw(NonNull::new(raw).ok_or(BAD)?);
            Ok(Self { decoder, format, size })
        }
    }

    fn decode(&self, bytes: &[u8], picture: &mut Picture) -> Res<bool> {
        let n = bytes.len();
        // SAFETY: Core Media owns the compressed bytes. A single sample with
        // neither async nor temporal processing completes before decode_frame
        // returns, so the callback can write into this local result.
        unsafe {
            let mut raw = null_mut();
            ok(CMBlockBuffer::create_with_memory_block(
                None,
                null_mut(),
                n,
                None,
                null(),
                0,
                n,
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut raw),
            ))?;
            let block = CFRetained::from_raw(NonNull::new(raw).ok_or(BAD)?);
            ok(CMBlockBuffer::replace_data_bytes(NonNull::from(bytes).cast(), &block, 0, n))?;
            let mut raw = null_mut();
            ok(CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(&self.format),
                1,
                0,
                null(),
                1,
                &n,
                NonNull::from(&mut raw),
            ))?;
            let sample = CFRetained::from_raw(NonNull::new(raw).ok_or(BAD)?);
            let mut result: Frame = Ok(None);
            ok(self.decoder.decode_frame(&sample, VTDecodeFrameFlags::empty(), (&raw mut result).cast(), null_mut()))?;
            let Some(buffer) = result? else { return Ok(false) };
            copy(&buffer, self.size, picture)
        }
    }
}

type Frame = Res<Option<CFRetained<CVPixelBuffer>>>;
unsafe extern "C-unwind" fn receive(
    _: *mut c_void,
    frame: *mut c_void,
    status: i32,
    _: VTDecodeInfoFlags,
    image: *mut CVImageBuffer,
    _: CMTime,
    _: CMTime,
) {
    // SAFETY: this is the Frame supplied to decode_frame, and the borrowed
    // pixel buffer stays live for the duration of this callback.
    *frame.cast::<Frame>() = ok(status).map(|_| NonNull::new(image).map(|p| CFRetained::retain(p)));
}

fn copy(buffer: &CVPixelBuffer, (w, h): (usize, usize), picture: &mut Picture) -> Res<bool> {
    if w <= 16 || h <= 16 {
        return Ok(false);
    }
    if CVPixelBufferGetPixelFormatType(buffer) != NV12 || CVPixelBufferGetPlaneCount(buffer) != 2 {
        return Err("Unexpected H.264 pixel format.".into());
    }
    let _lock = Read::lock(buffer)?;
    let [y, u, v] = &mut picture.planes;
    for plane in 0..2 {
        let (cols, rows, step) = if plane == 0 { (w, h, 1) } else { (w.div_ceil(2), h.div_ceil(2), 2) };
        let base = CVPixelBufferGetBaseAddressOfPlane(buffer, plane);
        let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, plane);
        if base.is_null()
            || stride < cols * step
            || stride > 1 << 20
            || CVPixelBufferGetWidthOfPlane(buffer, plane) < cols
            || CVPixelBufferGetHeightOfPlane(buffer, plane) < rows
        {
            return Err(BAD.into());
        }
        if plane == 0 {
            y.clear();
            y.reserve_exact(cols * rows);
        } else {
            u.clear();
            v.clear();
            u.reserve_exact(cols * rows);
            v.reserve_exact(cols * rows);
        }
        for r in 0..rows {
            // SAFETY: the plane is locked and these rows and columns are within it.
            let row = unsafe { std::slice::from_raw_parts(base.cast::<u8>().add(r * stride), cols * step) };
            if plane == 0 {
                y.extend_from_slice(row);
            } else {
                for &[a, b] in row.as_chunks::<2>().0 {
                    u.push(a);
                    v.push(b);
                }
            }
        }
    }
    (picture.w, picture.h, picture.full) = (w, h, false);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_start_codes_and_multiple_slices() {
        let mut decoder = H264::new(1024);
        assert!(decoder.unpack(&[0, 0, 1, 7, 9, 0, 0, 0, 1, 8, 2, 0, 0, 1, 5, 3, 0, 0, 0, 1, 1, 4]).unwrap());
        assert_eq!(decoder.sps, [7, 9]);
        assert_eq!(decoder.pps, [8, 2]);
        assert_eq!(decoder.bytes, [0, 0, 0, 2, 5, 3, 0, 0, 0, 2, 1, 4]);
        assert!(decoder.unpack(&[0, 0, 1]).is_err());
    }
}
