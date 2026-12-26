//! A synchronous Media Foundation source reader over our own seekable IStream.
use super::{
    com::{ok, Com, Dll, Obj},
    movie_pixels::{nv12, valid},
    Sample,
};
use crate::{film::Source, voice::Picture};
use std::{
    ffi::c_void,
    ptr::null_mut as nil,
    sync::{Arc, Mutex},
};
use windows_sys::{
    core::{IID_IUnknown, GUID},
    Win32::System::Com::STATSTG,
};

type P = *mut c_void;
type Res<T> = Result<T, i32>;
type Get<T> = unsafe extern "system" fn(P, *const GUID, *mut T) -> i32;
type Set<T> = unsafe extern "system" fn(P, *const GUID, T) -> i32;
const BAD: i32 = 0x80070057u32 as i32;
const NO: i32 = 0x80004001u32 as i32;
const MAJOR: GUID = GUID::from_u128(0x48eba18e_f8c9_4687_bf11_0a74c9f96a8f);
const SUB: GUID = GUID::from_u128(0xf7e34c9a_42e8_4714_b74b_cb29d72c35e5);
const SIZE: GUID = GUID::from_u128(0x1652c33d_d6b2_4012_b834_72030849a37d);
const STRIDE: GUID = GUID::from_u128(0x644b4e48_1e02_4516_b0eb_c01ca9d49ac6);
const ROTATE: GUID = GUID::from_u128(0xc380465d_2271_428c_9b83_ecea3b4a85c1);
const ASPECT: GUID = GUID::from_u128(0xc6376a1e_8d0a_4027_be45_6d9a0ad39bb6);
const RATE: GUID = GUID::from_u128(0x5faeeae7_0290_4c31_9e8a_c534f68d9dba);
const CHANNELS: GUID = GUID::from_u128(0x37e48bf5_645e_4c5b_89de_ada9e29b696a);
const DURATION: GUID = GUID::from_u128(0x6c990d33_bb8e_477a_8598_0d5d96fcd88a);
const ANY: u32 = 0xfffffffe;
fn same(a: GUID, b: GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}
fn kind(tag: u32) -> GUID {
    GUID::from_u128(((tag as u128) << 96) | 0x0000_0010_8000_00aa_0038_9b71)
}
fn tag(id: &[u8; 4]) -> GUID {
    kind(u32::from_le_bytes(*id))
}

// objidl.h. No method outlives the source. MF may use several worker threads.
#[repr(C)]
struct Stream {
    table: &'static Table,
    source: Mutex<Source>,
    len: u64,
}
#[repr(C)]
struct Table {
    query: unsafe extern "system" fn(&Stream, &GUID, *mut P) -> i32,
    add: unsafe extern "system" fn(*const Stream) -> u32,
    release: unsafe extern "system" fn(*const Stream) -> u32,
    read: unsafe extern "system" fn(&Stream, *mut u8, u32, *mut u32) -> i32,
    write: unsafe extern "system" fn(P, P, u32, P) -> i32,
    seek: unsafe extern "system" fn(&Stream, i64, u32, *mut u64) -> i32,
    resize: unsafe extern "system" fn(P, u64) -> i32,
    copy: unsafe extern "system" fn(P, P, u64, P, P) -> i32,
    commit: unsafe extern "system" fn(P, u32) -> i32,
    revert: unsafe extern "system" fn(P) -> i32,
    lock: unsafe extern "system" fn(P, u64, u64, u32) -> i32,
    unlock: unsafe extern "system" fn(P, u64, u64, u32) -> i32,
    stat: unsafe extern "system" fn(&Stream, *mut STATSTG, u32) -> i32,
    clone: unsafe extern "system" fn(P, P) -> i32,
}
unsafe extern "system" fn query(s: &Stream, id: &GUID, out: *mut P) -> i32 {
    if [
        IID_IUnknown,
        GUID::from_u128(0x0000000c_0000_0000_c000_000000000046),
        GUID::from_u128(0x0c733a30_2a1c_11ce_ade5_00aa0044773d),
    ]
    .iter()
    .any(|g| same(*id, *g))
    {
        add(s);
        *out = std::ptr::from_ref(s).cast_mut().cast();
        0
    } else {
        *out = nil();
        0x80004002u32 as i32
    }
}
unsafe extern "system" fn add(s: *const Stream) -> u32 {
    Arc::increment_strong_count(s);
    Arc::strong_count(&std::mem::ManuallyDrop::new(Arc::from_raw(s))) as u32
}
unsafe extern "system" fn release(s: *const Stream) -> u32 {
    let s = Arc::from_raw(s);
    (Arc::strong_count(&s) - 1) as u32
}
unsafe extern "system" fn read(s: &Stream, b: *mut u8, n: u32, out: *mut u32) -> i32 {
    if !out.is_null() {
        *out = 0;
    }
    if n == 0 {
        return 0;
    }
    if n > 8 << 20 || b.is_null() {
        return BAD;
    }
    let mut source = s.source.lock().unwrap();
    let mut at = 0;
    while at < n as usize {
        match source.read(std::slice::from_raw_parts_mut(b.add(at), n as usize - at)) {
            Ok(0) => break,
            Ok(count) => at += count,
            Err(_) => return BAD,
        }
    }
    if !out.is_null() {
        *out = at as u32;
    }
    i32::from(at < n as usize)
}
unsafe extern "system" fn seek(s: &Stream, n: i64, how: u32, out: *mut u64) -> i32 {
    let Ok(at) = s.source.lock().unwrap().seek(n, how as i32) else { return BAD };
    if !out.is_null() {
        *out = at as u64;
    }
    0
}
unsafe extern "system" fn stat(s: &Stream, out: *mut STATSTG, _: u32) -> i32 {
    out.write(STATSTG { r#type: 2, cbSize: s.len, ..Default::default() });
    0
}
unsafe extern "system" fn write(_: P, _: P, _: u32, _: P) -> i32 {
    NO
}
unsafe extern "system" fn resize(_: P, _: u64) -> i32 {
    NO
}
unsafe extern "system" fn copy(_: P, _: P, _: u64, _: P, _: P) -> i32 {
    NO
}
unsafe extern "system" fn commit(_: P, _: u32) -> i32 {
    NO
}
unsafe extern "system" fn revert(_: P) -> i32 {
    NO
}
unsafe extern "system" fn lock(_: P, _: u64, _: u64, _: u32) -> i32 {
    NO
}
unsafe extern "system" fn clone_stream(_: P, _: P) -> i32 {
    NO
}
const TABLE: Table = Table {
    query,
    add,
    release,
    read,
    write,
    seek,
    resize,
    copy,
    commit,
    revert,
    lock,
    unlock: lock,
    stat,
    clone: clone_stream,
};

struct Platform {
    shutdown: unsafe extern "system" fn() -> i32,
    mf: Dll,
    _reader: Dll,
    _com: Com,
}
impl Drop for Platform {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct Variant {
    kind: u16,
    pad: [u16; 3],
    value: i64,
    extra: i64,
}

pub struct Movie {
    reader: Obj,
    platform: Platform,
    video: u32,
    audio: Option<u32>,
    ended: [bool; 2],
    size: (usize, usize),
    /// Lines in the decoder's buffer, 1088 for a picture of 1080, and bytes in each.
    lines: usize,
    stride: usize,
    turn: u32,
    aspect: f32,
    pub duration: i64,
}

unsafe fn get<T: Default>(obj: &Obj, n: usize, key: &GUID) -> Res<T> {
    let mut value = T::default();
    ok(obj.at::<Get<T>>(n)(obj.ptr(), key, &mut value))?;
    Ok(value)
}
impl Movie {
    pub fn open(mut source: Source) -> Result<Self, ()> {
        let mut h = [0; 8];
        source.exact(&mut h)?;
        source.seek(0, 0)?;
        if &h[..4] != b"\x1aE\xdf\xa3" && !matches!(&h[4..], b"ftyp" | b"moov" | b"mdat" | b"wide") {
            return Err(());
        }
        let len = source.seek(0, 65536)? as u64;
        let stream = Arc::new(Stream { table: &TABLE, source: Mutex::new(source), len });
        // SAFETY: mfapi.h and mfreadwrite.h. MF retains the stream on success.
        unsafe { Self::start(stream).map_err(|_| ()) }
    }

    unsafe fn start(stream: Arc<Stream>) -> Res<Self> {
        let com = Com::free();
        let mf = Dll::load("mfplat.dll")?;
        let dll = Dll::load("mfreadwrite.dll")?;
        let start: unsafe extern "system" fn(u32, u32) -> i32 = mf.function(c"MFStartup")?;
        let wrap: unsafe extern "system" fn(P, *mut P) -> i32 = mf.function(c"MFCreateMFByteStreamOnStream")?;
        let create: unsafe extern "system" fn(P, P, *mut P) -> i32 =
            dll.function(c"MFCreateSourceReaderFromByteStream")?;
        let shutdown = mf.function(c"MFShutdown")?;
        ok(start(0x20070, 1))?;
        let platform = Platform { shutdown, mf, _reader: dll, _com: com };
        let bytes = Obj::got(|p| wrap(Arc::as_ptr(&stream).cast_mut().cast(), p))?;
        let reader = Obj::got(|p| create(bytes.ptr(), nil(), p))?;
        drop(bytes);
        let mut m = Self {
            reader,
            platform,
            video: u32::MAX,
            audio: None,
            ended: [false; 2],
            size: (0, 0),
            lines: 0,
            stride: 0,
            turn: 0,
            aspect: 1.,
            duration: 0,
        };
        type Native = unsafe extern "system" fn(P, u32, u32, *mut P) -> i32;
        type Select = unsafe extern "system" fn(P, u32, i32) -> i32;
        let r = m.reader.ptr();
        let select = m.reader.at::<Select>(4);
        ok(select(r, ANY, 0))?;
        for i in 0..=8 {
            let Ok(ty) = Obj::got(|p| m.reader.at::<Native>(5)(r, i, 0, p)) else { break };
            if i == 8 {
                return Err(BAD);
            }
            let major = get::<GUID>(&ty, 10, &MAJOR)?;
            let sub = get::<GUID>(&ty, 10, &SUB)?;
            let video = same(major, tag(b"vids"));
            if video {
                if ![b"H264", b"HEVC", b"VP80", b"VP90", b"AV01"].iter().any(|s| same(sub, tag(s)))
                    || m.video != u32::MAX
                {
                    return Err(BAD);
                }
                let pair = get::<u64>(&ty, 8, &SIZE)?;
                let (w, h) = ((pair >> 32) as usize, pair as u32 as usize);
                if !valid(w, h) {
                    return Err(BAD);
                }
                m.size = (w, h);
                m.video = i;
                m.turn = get::<u32>(&ty, 7, &ROTATE).unwrap_or(0) / 90 % 4;
                let sar = get::<u64>(&ty, 8, &ASPECT).unwrap_or(0x100000001);
                m.aspect = w as f32 / h as f32 * (sar >> 32).max(1) as f32 / (sar as u32).max(1) as f32;
                if m.turn % 2 == 1 {
                    m.aspect = m.aspect.recip();
                }
            } else if same(major, tag(b"auds")) {
                if ![kind(0x1610), kind(0x55), kind(0x704f), GUID::from_u128(0x8d2fd10b_5841_4a6b_8905_588fec1aded9)]
                    .iter()
                    .any(|s| same(*s, sub))
                    || m.audio.is_some()
                {
                    return Err(BAD);
                }
                m.audio = Some(i);
            } else {
                continue;
            }
            ok(select(r, i, 1))?;
            let make: unsafe extern "system" fn(*mut P) -> i32 = m.platform.mf.function(c"MFCreateMediaType")?;
            let to = Obj::got(|p| make(p))?;
            let set = to.at::<Set<*const GUID>>(24);
            ok(set(to.ptr(), &MAJOR, &major))?;
            let fmt = if video { tag(b"NV12") } else { kind(3) };
            ok(set(to.ptr(), &SUB, &fmt))?;
            if !video {
                let set = to.at::<Set<u32>>(21);
                ok(set(to.ptr(), &CHANNELS, 2))?;
                ok(set(to.ptr(), &RATE, 48000))?;
            }
            type SetType = unsafe extern "system" fn(P, u32, P, P) -> i32;
            ok(m.reader.at::<SetType>(7)(r, i, nil(), to.ptr()))?;
            if video {
                m.layout()?;
                continue;
            }
            let ty = m.current(i)?;
            if get::<u32>(&ty, 7, &CHANNELS)? != 2 || get::<u32>(&ty, 7, &RATE)? != 48000 {
                return Err(BAD);
            }
        }
        if m.video == u32::MAX {
            return Err(BAD);
        }
        type Attr = unsafe extern "system" fn(P, u32, *const GUID, *mut Variant) -> i32;
        let mut v = Variant::default();
        ok(m.reader.at::<Attr>(12)(r, u32::MAX, &DURATION, &mut v))?;
        if v.kind != 21 || !(1..=864000000000).contains(&v.value) {
            return Err(BAD);
        }
        m.duration = v.value / 10000;
        Ok(m)
    }
    unsafe fn current(&self, i: u32) -> Res<Obj> {
        type Current = unsafe extern "system" fn(P, u32, *mut P) -> i32;
        Obj::got(|p| self.reader.at::<Current>(6)(self.reader.ptr(), i, p))
    }
    /// How the decoder lays pictures out, which it may only know after the first one.
    unsafe fn layout(&mut self) -> Res<()> {
        let ty = self.current(self.video)?;
        let pair = get::<u64>(&ty, 8, &SIZE)?;
        let (w, h) = ((pair >> 32) as usize, pair as u32 as usize);
        if w < self.size.0 || h < self.size.1 || w > 4096 || h > 4096 {
            return Err(BAD);
        }
        self.lines = h;
        self.stride = get::<u32>(&ty, 7, &STRIDE).unwrap_or(w as u32) as usize;
        Ok(())
    }
    pub fn seek(&mut self, ms: i64) -> Result<(), ()> {
        type Position = unsafe extern "system" fn(P, *const GUID, *const Variant) -> i32;
        let v = Variant { kind: 20, value: ms * 10000, ..Default::default() };
        self.ended = [false; 2];
        unsafe { ok(self.reader.at::<Position>(8)(self.reader.ptr(), &GUID::from_u128(0), &v)).map_err(|_| ()) }
    }
    pub fn next(&mut self, pic: &mut Picture, sound: &mut Vec<f32>) -> Result<Sample, ()> {
        unsafe { self.sample(pic, sound).map_err(|_| ()) }
    }
    unsafe fn sample(&mut self, pic: &mut Picture, sound: &mut Vec<f32>) -> Res<Sample> {
        type Read = unsafe extern "system" fn(P, u32, u32, *mut u32, *mut u32, *mut i64, *mut P) -> i32;
        type Buffer = unsafe extern "system" fn(P, *mut P) -> i32;
        type Lock = unsafe extern "system" fn(P, *mut *mut u8, *mut u32, *mut u32) -> i32;
        for _ in 0..128 {
            let (mut i, mut flags, mut time, mut raw) = (0, 0, 0, nil());
            ok(self.reader.at::<Read>(9)(self.reader.ptr(), ANY, 0, &mut i, &mut flags, &mut time, &mut raw))?;
            let sample = Obj::take(raw);
            let video = i == self.video;
            // MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED
            if flags & 0x20 != 0 && video {
                self.layout()?;
            }
            if flags & 0x11 != 0 || !video && Some(i) != self.audio {
                return Err(BAD);
            }
            if flags & 2 != 0 {
                self.ended[usize::from(!video)] = true;
            }
            let Some(sample) = sample else {
                if self.ended[0] && (self.audio.is_none() || self.ended[1]) {
                    return Ok(Sample::End);
                }
                continue;
            };
            let b = Obj::got(|p| sample.at::<Buffer>(41)(sample.ptr(), p))?;
            let (mut data, mut cap, mut n) = (nil(), 0, 0);
            ok(b.at::<Lock>(3)(b.ptr(), &mut data, &mut cap, &mut n))?;
            let result = (|| {
                if data.is_null() || n > cap || n > 8 << 20 {
                    return Err(BAD);
                }
                let slice = std::slice::from_raw_parts(data, n as usize);
                if video {
                    let pitch = self.stride;
                    let at = pitch.checked_mul(self.lines).ok_or(BAD)?;
                    let uv = slice.get(at..).ok_or(BAD)?;
                    nv12(pic, self.size, (slice, pitch), (uv, pitch), self.turn).ok_or(BAD)?;
                    Ok(Sample::Video(time / 10000, self.aspect))
                } else {
                    if n > 1 << 20 || n % 8 != 0 {
                        return Err(BAD);
                    }
                    sound.clear();
                    sound.extend(slice.as_chunks::<4>().0.iter().map(|s| f32::from_le_bytes(*s)));
                    Ok(Sample::Sound(time / 10000))
                }
            })();
            ok(b.at::<unsafe extern "system" fn(P) -> i32>(4)(b.ptr()))?;
            return result;
        }
        Err(BAD)
    }
}
