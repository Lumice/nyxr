//! Media Foundation's synchronous H.264 transform. Without a Direct3D
//! manager it decodes to system memory. No imports from MF on Windows N.
use super::com::{ok, Com, Dll, Obj};
use crate::voice::Picture;
use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::core::GUID;

type Ptr = *mut c_void;
type Res<T> = Result<T, i32>;
type Create = unsafe extern "system" fn(*mut Ptr) -> i32;
type Get = unsafe extern "system" fn(Ptr, *mut Ptr) -> i32;
type SetType = unsafe extern "system" fn(Ptr, u32, Ptr, u32) -> i32;
const BAD: i32 = 0x80070057u32 as i32;
const MAJOR: GUID = GUID::from_u128(0x48eba18e_f8c9_4687_bf11_0a74c9f96a8f);
const SUB: GUID = GUID::from_u128(0xf7e34c9a_42e8_4714_b74b_cb29d72c35e5);
const VIDEO: GUID = GUID::from_u128(0x73646976_0000_0010_8000_00aa00389b71);
const AVC: GUID = GUID::from_u128(0x34363248_0000_0010_8000_00aa00389b71);
const SIZE: GUID = GUID::from_u128(0x1652c33d_d6b2_4012_b834_72030849a37d);
const STRIDE: GUID = GUID::from_u128(0x644b4e48_1e02_4516_b0eb_c01ca9d49ac6);
const AREA: GUID = GUID::from_u128(0xd7388766_18fe_48c6_a177_ee894867c8c4);
const LOW_DELAY: GUID = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);

/// Used for the codec announcement. Don't start Media Foundation to ask.
pub fn has_h264() -> bool {
    unsafe extern "system" {
        fn GetSystemDirectoryW(buf: *mut u16, len: u32) -> u32;
    }
    let mut path = [0u16; 512];
    // SAFETY: count in UTF-16 code units, including space for the terminator.
    let n = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if n == 0 || n >= path.len() {
        return false;
    }
    let path = std::path::PathBuf::from(String::from_utf16_lossy(&path[..n]));
    ["mfplat.dll", "msmpeg2vdec.dll"].iter().all(|s| path.join(s).is_file())
}

struct Media {
    shutdown: unsafe extern "system" fn() -> i32,
    sample: Create,
    buffer: unsafe extern "system" fn(u32, u32, *mut Ptr) -> i32,
    dll: Dll,
    _com: Com,
}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: balances MFStartup on the same thread, before unloading.
        unsafe {
            (self.shutdown)();
        }
    }
}

impl Media {
    fn start() -> Res<Self> {
        let com = Com::free();
        let dll = Dll::load("mfplat.dll")?;
        // SAFETY: mfapi.h. Resolve everything before starting.
        unsafe {
            let start: unsafe extern "system" fn(u32, u32) -> i32 = dll.function(c"MFStartup")?;
            let shutdown = dll.function(c"MFShutdown")?;
            let sample = dll.function(c"MFCreateSample")?;
            let buffer = dll.function(c"MFCreateAlignedMemoryBuffer")?;
            ok(start(0x20070, 1))?;
            Ok(Self { shutdown, sample, buffer, dll, _com: com })
        }
    }

    fn room(&self, n: u32, alignment: u32) -> Res<(Obj, Obj)> {
        // SAFETY: mfobjects.h, IMFSample::AddBuffer retains its own reference.
        unsafe {
            let sample = Obj::got(|p| (self.sample)(p))?;
            let buf = Obj::got(|p| (self.buffer)(n, alignment, p))?;
            ok(sample.at::<unsafe extern "system" fn(Ptr, Ptr) -> i32>(42)(sample.ptr(), buf.ptr()))?;
            Ok((sample, buf))
        }
    }
}

#[repr(C)]
struct Output {
    stream: u32,
    sample: Ptr,
    flags: u32,
    events: Ptr,
}

#[derive(Default)]
struct Layout {
    w: usize,
    h: usize,
    pitch: usize,
    rows: usize,
    bytes: u32,
    alignment: u32,
    provides: bool,
}

pub struct H264 {
    transform: Obj,
    media: Media,
    layout: Layout,
    pts: i64,
    limit: usize,
}

impl H264 {
    pub fn new(limit: usize) -> Res<Self> {
        const CLASS: GUID = GUID::from_u128(0x62ce7e72_4c71_4d20_b15d_452831a87d9d);
        const TRANSFORM: GUID = GUID::from_u128(0xbf94c121_5b05_4e6f_8000_ba598961414d);
        let media = Media::start()?;
        let t = Obj::make(&CLASS, &TRANSFORM)?;
        // SAFETY: IMFTransform (mftransform.h), IMFAttributes (mfobjects.h).
        // Annex B without a fixed size. The first SPS will change the output type.
        unsafe {
            let make: Create = media.dll.function(c"MFCreateMediaType")?;
            let input = Obj::got(|p| make(p))?;
            let guid = input.at::<unsafe extern "system" fn(Ptr, *const GUID, *const GUID) -> i32>(24);
            ok(guid(input.ptr(), &MAJOR, &VIDEO))?;
            ok(guid(input.ptr(), &SUB, &AVC))?;
            if let Ok(a) = Obj::got(|p| t.at::<Get>(8)(t.ptr(), p)) {
                let set = a.at::<unsafe extern "system" fn(Ptr, *const GUID, u32) -> i32>(21);
                set(a.ptr(), &LOW_DELAY, 1);
            }
            ok(t.at::<SetType>(15)(t.ptr(), 0, input.ptr(), 0))?;
            let mut d = Self { transform: t, media, layout: Layout::default(), pts: 0, limit };
            d.format()?;
            let t = &d.transform;
            let notify = t.at::<unsafe extern "system" fn(Ptr, u32, usize) -> i32>(23);
            ok(notify(t.ptr(), 0x10000000, 0))?;
            ok(notify(t.ptr(), 0x10000003, 0))?;
            Ok(d)
        }
    }

    fn format(&mut self) -> Res<()> {
        let t = &self.transform;
        // SAFETY: GetOutputAvailableType, then the attributes of its IMFMediaType.
        unsafe {
            let get = t.at::<unsafe extern "system" fn(Ptr, u32, u32, *mut Ptr) -> i32>(14);
            for i in 0..32 {
                let ty = Obj::got(|p| get(t.ptr(), 0, i, p))?;
                let mut kind = GUID::default();
                ok(ty.at::<unsafe extern "system" fn(Ptr, *const GUID, *mut GUID) -> i32>(10)(
                    ty.ptr(),
                    &SUB,
                    &mut kind,
                ))?;
                if kind.data1 != u32::from_le_bytes(*b"NV12") {
                    continue;
                }
                let mut size = 0u64;
                ok(ty.at::<unsafe extern "system" fn(Ptr, *const GUID, *mut u64) -> i32>(8)(
                    ty.ptr(),
                    &SIZE,
                    &mut size,
                ))?;
                let (w, h) = ((size >> 32) as usize, size as u32 as usize);
                let mut pitch = w as u32;
                let stride = ty.at::<unsafe extern "system" fn(Ptr, *const GUID, *mut u32) -> i32>(7);
                if stride(ty.ptr(), &STRIDE, &mut pitch) < 0 {
                    pitch = w as u32
                }
                let pitch = pitch as usize;
                if w == 0 || h == 0 || pitch < w || pitch > 16384 || pitch * h > self.limit || (pitch | h) & 1 != 0 {
                    return Err(BAD);
                }
                let mut layout = Layout { w, h, pitch, rows: h, ..Layout::default() };
                // MFVideoArea: two MFOffsets then the visible width and height.
                let mut area = [0u32; 4];
                let blob = ty.at::<unsafe extern "system" fn(Ptr, *const GUID, Ptr, u32, *mut u32) -> i32>(15);
                if blob(ty.ptr(), &AREA, area.as_mut_ptr().cast(), 16, null_mut()) >= 0 {
                    let [0, 0, x, y] = area else { return Err(BAD) };
                    if x > 0 && y > 0 && x as usize <= w && y as usize <= h {
                        (layout.w, layout.h) = (x as usize, y as usize);
                    }
                }
                ok(t.at::<SetType>(16)(t.ptr(), 0, ty.ptr(), 0))?;
                let mut info = [0u32; 3];
                ok(t.at::<unsafe extern "system" fn(Ptr, u32, *mut u32) -> i32>(7)(t.ptr(), 0, info.as_mut_ptr()))?;
                layout.provides = info[0] & 0x100 != 0;
                layout.bytes = info[1].max((pitch * h * 3 / 2) as u32);
                if layout.bytes as usize > self.limit * 4 {
                    return Err(BAD);
                }
                // MFCreateAlignedMemoryBuffer takes an alignment mask.
                layout.alignment = info[2].max(16).checked_next_power_of_two().ok_or(BAD)? - 1;
                self.layout = layout;
                return Ok(());
            }
        }
        Err(BAD)
    }

    pub fn decode(&mut self, data: &[u8], pic: &mut Picture) -> Res<bool> {
        let n = u32::try_from(data.len()).map_err(|_| BAD)?;
        if n == 0 {
            return Err(BAD);
        }
        let (sample, buf) = self.media.room(n, 15)?;
        // SAFETY: a new buffer of n bytes. Unlock before ProcessInput.
        unsafe {
            let mut dst = null_mut();
            ok(buf.at::<Lock>(3)(buf.ptr(), &mut dst, null_mut(), null_mut()))?;
            if dst.is_null() {
                buf.at::<Unlock>(4)(buf.ptr());
                return Err(BAD);
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst, n as usize);
            ok(buf.at::<Unlock>(4)(buf.ptr()))?;
            ok(buf.at::<unsafe extern "system" fn(Ptr, u32) -> i32>(6)(buf.ptr(), n))?;
            type Time = unsafe extern "system" fn(Ptr, i64) -> i32;
            ok(sample.at::<Time>(36)(sample.ptr(), self.pts))?;
            ok(sample.at::<Time>(38)(sample.ptr(), 333333))?;
            self.pts += 333333;
            let t = &self.transform;
            ok(t.at::<unsafe extern "system" fn(Ptr, u32, Ptr, u32) -> i32>(24)(t.ptr(), 0, sample.ptr(), 0))?;
        }
        self.drain(pic)
    }

    fn drain(&mut self, pic: &mut Picture) -> Res<bool> {
        let mut any = false;
        for _ in 0..32 {
            let t = &self.transform;
            let l = &self.layout;
            let own = if l.provides { None } else { Some(self.media.room(l.bytes, l.alignment)?.0) };
            let mut out =
                Output { stream: 0, sample: own.as_ref().map_or(null_mut(), Obj::ptr), flags: 0, events: null_mut() };
            let mut status = 0;
            // SAFETY: one MFT_OUTPUT_DATA_BUFFER. Adopt any returned references
            // (including events), never double-release a caller-supplied sample.
            unsafe {
                let process = t.at::<unsafe extern "system" fn(Ptr, u32, u32, *mut Output, *mut u32) -> i32>(25);
                let result = process(t.ptr(), 0, 1, &mut out, &mut status);
                drop(Obj::take(out.events));
                let sample = own.or_else(|| Obj::take(out.sample));
                match result as u32 {
                    0xc00d6d72 => return Ok(any), // NEED_MORE_INPUT
                    0xc00d6d61 => {
                        self.format()?;
                        continue;
                    } // STREAM_CHANGE
                    _ => ok(result)?,
                }
                let s = sample.ok_or(BAD)?;
                let b = Obj::got(|p| s.at::<Get>(41)(s.ptr(), p))?;
                let (mut src, mut len) = (null_mut(), 0);
                ok(b.at::<Lock>(3)(b.ptr(), &mut src, null_mut(), &mut len))?;
                let result =
                    if src.is_null() { Err(BAD) } else { l.read(std::slice::from_raw_parts(src, len as usize), pic) };
                ok(b.at::<Unlock>(4)(b.ptr()))?;
                any |= result?;
            }
        }
        Err(BAD)
    }
}

type Lock = unsafe extern "system" fn(Ptr, *mut *mut u8, *mut u32, *mut u32) -> i32;
type Unlock = unsafe extern "system" fn(Ptr) -> i32;

impl Layout {
    fn read(&self, data: &[u8], p: &mut Picture) -> Res<bool> {
        let (w, h) = (self.w, self.h);
        if w <= 16 || h <= 16 {
            return Ok(false);
        }
        let n = self.pitch * self.rows;
        if data.len() < n + n / 2 {
            return Err(BAD);
        }
        (p.w, p.h, p.full) = (w, h, false);
        let [y, u, v] = &mut p.planes;
        for plane in [&mut *y, &mut *u, &mut *v] {
            plane.clear()
        }
        y.reserve_exact(w * h);
        for row in data[..n].chunks_exact(self.pitch).take(h) {
            y.extend_from_slice(&row[..w])
        }
        for row in data[n..].chunks_exact(self.pitch).take(h.div_ceil(2)) {
            for pair in row.as_chunks::<2>().0.iter().take(w.div_ceil(2)) {
                u.push(pair[0]);
                v.push(pair[1]);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_nv12() {
        let layout = Layout { w: 66, h: 50, pitch: 96, rows: 64, ..Layout::default() };
        let mut p = Picture::default();
        let mut data = vec![0; 96 * 64 * 3 / 2];
        for row in data[..96 * 64].chunks_mut(96).take(50) {
            row[..66].fill(81)
        }
        for row in data[96 * 64..].chunks_mut(96).take(25) {
            row[..66].copy_from_slice(&[90, 240].repeat(33))
        }
        assert!(layout.read(&data[..96 * 64], &mut p).is_err());
        assert_eq!(layout.read(&data, &mut p), Ok(true));
        assert_eq!(p.planes, [vec![81; 66 * 50], vec![90; 33 * 25], vec![240; 33 * 25]]);
    }
}
