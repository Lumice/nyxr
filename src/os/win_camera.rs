//! Media Foundation camera capture. Enumeration reads activation attributes
//! only. Open the selected symbolic link on the encoding thread.
use super::com::{ok, taken, Com, Dll, Obj};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    mpsc, Arc,
};
use std::time::{Duration, Instant};
use windows_sys::core::{IID_IUnknown, GUID};
use windows_sys::Win32::System::Com::CoTaskMemFree;

type Ptr = *mut c_void;
type Res<T> = Result<T, i32>;
type Get<T> = unsafe extern "system" fn(Ptr, *const GUID, *mut T) -> i32;
type Set<T> = unsafe extern "system" fn(Ptr, *const GUID, T) -> i32;
const SOURCE: GUID = GUID::from_u128(0xc60ac5fe_252a_478f_a0ef_bc8fa5f7cad3);
const VIDEO: GUID = GUID::from_u128(0x8ac3587a_4ae7_42d8_99e0_0a6013eef90f);
const NAME: GUID = GUID::from_u128(0x60d0e559_52f8_4fa2_bbce_acdb34a8ec01);
const LINK: GUID = GUID::from_u128(0x58f0aad8_22bf_4f8a_bb3d_d2c4978c6e2f);
const STREAM: u32 = 0xfffffffc; // MF_SOURCE_READER_FIRST_VIDEO_STREAM
const CORRUPT: GUID = GUID::from_u128(0xb4dd4a8c_0beb_44c4_8b75_b02b913b04f0);
const FORMAT: i32 = 0xc00d36b4u32 as i32;
const LOST: &str = "The camera was unplugged. Reconnect it and try again.";

fn explain(e: i32) -> String {
    match e as u32 {
        0x8007007e | 0x8007007f | 0x80040154 => {
            "Camera video needs Media Foundation. On Windows N, install the Media Feature Pack and restart.".into()
        }
        0x80070005 | 0x800704ec => {
            "Camera access was denied. Allow desktop apps to use the camera in Windows privacy settings.".into()
        }
        0x80070020 | 0x800700aa | 0xc00d3704 | 0xc00d3ea3 | 0xc00d4e24 => {
            "The camera is busy. Close other apps using it and try again.".into()
        }
        0x80070002 | 0x8007001f | 0x8007048f | 0x80070490 | 0xc00d36d5 | 0xc00d3ea2 => LOST.into(),
        0xc00d36b4 => "Choose a camera with NV12, YUY2 or MJPEG up to 720p.".into(),
        _ => format!("Windows couldn't use the camera ({e:#x}). Reconnect it and try again."),
    }
}

struct Media {
    shutdown: unsafe extern "system" fn() -> i32,
    attributes: unsafe extern "system" fn(*mut Ptr, u32) -> i32,
    mf: Dll,
    _platform: Dll,
    _com: Com,
}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: balances MFStartup before either DLL is released.
        unsafe {
            (self.shutdown)();
        }
    }
}

impl Media {
    fn start(com: Com) -> Res<Self> {
        let platform = Dll::load("mfplat.dll")?;
        let mf = Dll::load("mf.dll")?;
        // SAFETY: mfapi.h. Resolve all platform functions before MFStartup.
        unsafe {
            let start: unsafe extern "system" fn(u32, u32) -> i32 = platform.function(c"MFStartup")?;
            let shutdown = platform.function(c"MFShutdown")?;
            let attributes = platform.function(c"MFCreateAttributes")?;
            ok(start(0x20070, 1))?;
            Ok(Self { shutdown, attributes, mf, _platform: platform, _com: com })
        }
    }

    fn filter(&self) -> Res<Obj> {
        // SAFETY: IMFAttributes::SetGUID (mfobjects.h).
        unsafe {
            let a = Obj::got(|p| (self.attributes)(p, 2))?;
            ok(a.at::<Set<*const GUID>>(24)(a.ptr(), &SOURCE, &VIDEO))?;
            Ok(a)
        }
    }

    fn list(&self) -> Res<Vec<(String, String)>> {
        type Enum = unsafe extern "system" fn(Ptr, *mut *mut Ptr, *mut u32) -> i32;
        type StringAttr = unsafe extern "system" fn(Ptr, *const GUID, *mut *mut u16, *mut u32) -> i32;
        let filter = self.filter()?;
        let mut array = null_mut();
        let mut count = 0;
        let mut devices = vec![];
        // SAFETY: MFEnumDeviceSources gives one reference per IMFActivate
        // and a separate COM allocation for the array, even for skipped names.
        unsafe {
            let enumerate: Enum = self.mf.function(c"MFEnumDeviceSources")?;
            ok(enumerate(filter.ptr(), &mut array, &mut count))?;
            for i in 0..count {
                let Some(device) = Obj::take(*array.add(i as usize)) else { continue };
                let string = |key| {
                    let mut s = null_mut();
                    let get = device.at::<StringAttr>(13);
                    ok(get(device.ptr(), key, &mut s, &mut 0)).ok()?;
                    Some(taken(s)).filter(|s| !s.is_empty())
                };
                if let Some(id) = string(&LINK) {
                    let name = string(&NAME).unwrap_or_else(|| "Camera".into());
                    devices.push((id, name));
                }
            }
            CoTaskMemFree(array.cast());
        }
        Ok(devices)
    }

    fn open(&self, id: &str) -> Res<Source> {
        type Create = unsafe extern "system" fn(Ptr, *mut Ptr) -> i32;
        let filter = self.filter()?;
        // SAFETY: SetString copies the terminated link. MFCreateDeviceSource
        // returns an IMFMediaSource which must be shut down before release.
        unsafe {
            ok(filter.at::<Set<*const u16>>(25)(filter.ptr(), &LINK, super::wide(id).as_ptr()))?;
            let create: Create = self.mf.function(c"MFCreateDeviceSource")?;
            Obj::got(|p| create(filter.ptr(), p)).map(Source)
        }
    }
}

pub fn cameras() -> Result<Vec<(String, String)>, String> {
    let list = Media::start(Com::start()).and_then(|mf| mf.list()).map_err(explain)?;
    if list.is_empty() {
        return Err("No camera found. Connect a camera and try again.".into());
    }
    Ok(list)
}

struct Source(Obj);
impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: IMFMediaSource::Shutdown (mfidl.h), even if reader creation failed.
        unsafe {
            self.0.at::<unsafe extern "system" fn(Ptr) -> i32>(12)(self.0.ptr());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pixels {
    Nv12,
    Yuyv,
    Mjpeg,
}
pub struct CameraFrame<'a> {
    pub size: (i32, i32),
    pub stride: i32,
    pub pixels: Pixels,
    pub data: &'a [u8],
}

#[derive(Clone, Copy)]
struct Mode {
    size: (i32, i32),
    pixels: Pixels,
    stride: i32,
    fps: u32,
}

impl Mode {
    fn new(code: u32, size: u64, rate: u64, stride: u32) -> Option<Self> {
        let pixels = match &code.to_le_bytes() {
            b"NV12" => Pixels::Nv12,
            b"YUY2" => Pixels::Yuyv,
            b"MJPG" => Pixels::Mjpeg,
            _ => return None,
        };
        let (w, h) = ((size >> 32) as i32, size as i32);
        if !(32..=1280).contains(&w) || !(32..=720).contains(&h) || (w | h) & 1 != 0 {
            return None;
        }
        let bytes = if pixels == Pixels::Yuyv { 2 * w } else { w };
        let stride = if stride == 0 { bytes } else { stride as i32 };
        if pixels != Pixels::Mjpeg && !(bytes..=16384).contains(&stride) {
            return None;
        }
        // Treat 30000/1001 as 30 rather than choosing a 60 Hz mode over it.
        let denominator = u64::from(rate as u32);
        let fps = ((rate >> 32) + denominator / 2).checked_div(denominator)? as u32;
        if fps == 0 {
            return None;
        }
        Some(Self { size: (w, h), pixels, stride, fps })
    }

    fn read(ty: &Obj) -> Option<Self> {
        const SUB: GUID = GUID::from_u128(0xf7e34c9a_42e8_4714_b74b_cb29d72c35e5);
        const SIZE: GUID = GUID::from_u128(0x1652c33d_d6b2_4012_b834_72030849a37d);
        const RATE: GUID = GUID::from_u128(0xc459a2e8_3d2c_4e44_b132_fee5156c7bb0);
        const STRIDE: GUID = GUID::from_u128(0x644b4e48_1e02_4516_b0eb_c01ca9d49ac6);
        let mut sub = GUID::default();
        let (mut size, mut rate, mut stride) = (0, 0, 0);
        // SAFETY: IMFMediaType inherits IMFAttributes. Size and rate are
        // pairs of UINT32s in one UINT64, most significant component first.
        unsafe {
            ok(ty.at::<Get<GUID>>(10)(ty.ptr(), &SUB, &mut sub)).ok()?;
            let pair = ty.at::<Get<u64>>(8);
            ok(pair(ty.ptr(), &SIZE, &mut size)).ok()?;
            ok(pair(ty.ptr(), &RATE, &mut rate)).ok()?;
            if ty.at::<Get<u32>>(7)(ty.ptr(), &STRIDE, &mut stride) < 0 {
                stride = 0;
            }
        }
        Self::new(sub.data1, size, rate, stride)
    }

    fn score(&self) -> (bool, i32, u32, bool, bool, bool) {
        (
            self.fps >= 20,
            self.size.0 * self.size.1,
            self.fps.min(30),
            self.fps <= 30,
            self.pixels != Pixels::Mjpeg,
            self.pixels == Pixels::Nv12,
        )
    }

    fn choose(reader: &Obj) -> Res<Self> {
        type Native = unsafe extern "system" fn(Ptr, u32, u32, *mut Ptr) -> i32;
        type Current = unsafe extern "system" fn(Ptr, u32, *mut Ptr) -> i32;
        type Select = unsafe extern "system" fn(Ptr, u32, *mut u32, Ptr) -> i32;
        let mut best = None;
        // SAFETY: IMFSourceReader (mfreadwrite.h). Set the native type
        // itself, then check the layout the reader will actually deliver.
        unsafe {
            let get = reader.at::<Native>(5);
            for i in 0..1024 {
                let ty = match Obj::got(|p| get(reader.ptr(), STREAM, i, p)) {
                    Err(e) if e as u32 == 0xc00d36b9 => break, // MF_E_NO_MORE_TYPES
                    other => other?,
                };
                let Some(mode) = Self::read(&ty) else { continue };
                if best.as_ref().is_none_or(|(score, _)| mode.score() > *score) {
                    best = Some((mode.score(), ty));
                }
            }
            let (_, ty) = best.ok_or(FORMAT)?;
            ok(reader.at::<Select>(7)(reader.ptr(), STREAM, null_mut(), ty.ptr()))?;
            let actual = Obj::got(|p| reader.at::<Current>(6)(reader.ptr(), STREAM, p))?;
            Self::read(&actual).ok_or(FORMAT)
        }
    }
}

// A synchronous ReadSample can block forever on a stalled camera. Request
// one sample at a time and let the worker stop without waiting for it.
struct Sample(Obj);
// SAFETY: only IMFSample is passed from MF's MTA work queue to our MTA
// thread. The callback takes its own reference and never locks the buffer.
unsafe impl Send for Sample {}

impl Sample {
    fn picture(&self, mode: Mode, take: &mut impl FnMut(CameraFrame) -> Result<(), String>) -> Result<(), String> {
        type Buffer = unsafe extern "system" fn(Ptr, *mut Ptr) -> i32;
        type Lock = unsafe extern "system" fn(Ptr, *mut *mut u8, *mut u32, *mut u32) -> i32;
        let mut bytes = null_mut();
        let (mut capacity, mut len) = (0, 0);
        // SAFETY: IMFSample::ConvertToContiguousBuffer, IMFMediaBuffer::Lock.
        // Borrow only the current length and unlock even if encoding fails.
        unsafe {
            // Feed damaged samples to the same consecutive failure counter
            // as truncated rows and broken JPEGs.
            let mut corrupt = 0;
            if self.0.at::<Get<u32>>(7)(self.0.ptr(), &CORRUPT, &mut corrupt) >= 0 && corrupt != 0 {
                return take(CameraFrame { size: mode.size, stride: mode.stride, pixels: mode.pixels, data: &[] });
            }
            let buffer = Obj::got(|p| self.0.at::<Buffer>(41)(self.0.ptr(), p)).map_err(explain)?;
            ok(buffer.at::<Lock>(3)(buffer.ptr(), &mut bytes, &mut capacity, &mut len)).map_err(explain)?;
            let data = if bytes.is_null() || len > capacity || len > 16 * 1024 * 1024 {
                &[]
            } else {
                std::slice::from_raw_parts(bytes, len as usize)
            };
            let result = take(CameraFrame { size: mode.size, stride: mode.stride, pixels: mode.pixels, data });
            ok(buffer.at::<unsafe extern "system" fn(Ptr) -> i32>(4)(buffer.ptr())).map_err(explain)?;
            result
        }
    }
}

type Reply = Res<(u32, Option<Sample>)>;

#[repr(C)]
struct Callback {
    table: &'static Handler,
    send: mpsc::Sender<Reply>,
}

#[repr(C)]
struct Handler {
    query: unsafe extern "system" fn(*const Callback, *const GUID, *mut Ptr) -> i32,
    add: unsafe extern "system" fn(*const Callback) -> u32,
    release: unsafe extern "system" fn(*const Callback) -> u32,
    read: unsafe extern "system" fn(*const Callback, i32, u32, u32, i64, Ptr) -> i32,
    flush: unsafe extern "system" fn(*const Callback, u32) -> i32,
    event: unsafe extern "system" fn(*const Callback, u32, Ptr) -> i32,
}

impl Callback {
    const TABLE: Handler = Handler {
        query: Self::query,
        add: Self::add,
        release: Self::release,
        read: Self::read,
        flush: Self::flush,
        event: Self::event,
    };

    fn channel() -> (Arc<Self>, mpsc::Receiver<Reply>) {
        let (send, receive) = mpsc::channel();
        (Arc::new(Self { table: &Self::TABLE, send }), receive)
    }

    unsafe extern "system" fn query(this: *const Self, id: *const GUID, out: *mut Ptr) -> i32 {
        const CALLBACK: GUID = GUID::from_u128(0xdeec8d99_fa1d_4d82_84c2_2c8969944867);
        let same = |g: GUID| {
            g.data1 == (*id).data1 && g.data2 == (*id).data2 && g.data3 == (*id).data3 && g.data4 == (*id).data4
        };
        if same(IID_IUnknown) || same(CALLBACK) {
            Self::add(this);
            *out = this.cast_mut().cast();
            0
        } else {
            *out = null_mut();
            0x80004002u32 as i32
        }
    }

    unsafe extern "system" fn add(this: *const Self) -> u32 {
        Arc::increment_strong_count(this);
        let owner = std::mem::ManuallyDrop::new(Arc::from_raw(this));
        Arc::strong_count(&owner) as u32
    }

    unsafe extern "system" fn release(this: *const Self) -> u32 {
        let owner = Arc::from_raw(this);
        (Arc::strong_count(&owner) - 1) as u32
    }

    unsafe extern "system" fn read(this: *const Self, status: i32, _: u32, flags: u32, _: i64, ptr: Ptr) -> i32 {
        let reply = ok(status).map(|_| {
            let sample = Obj::take(ptr).map(|obj| {
                obj.at::<unsafe extern "system" fn(Ptr) -> u32>(1)(ptr);
                Sample(obj)
            });
            (flags, sample)
        });
        // A late sample after stop is released here.
        let _ = (*this).send.send(reply);
        0
    }

    unsafe extern "system" fn flush(_: *const Self, _: u32) -> i32 {
        0
    }
    unsafe extern "system" fn event(_: *const Self, _: u32, _: Ptr) -> i32 {
        0
    }
}

fn reader(mf: &Media, dll: &Dll, source: &Source, callback: Arc<Callback>) -> Res<Obj> {
    const ASYNC: GUID = GUID::from_u128(0x1e3dbeac_bb43_4c35_b507_cd644464c965);
    const DISCONNECT: GUID = GUID::from_u128(0x56b67165_219e_456d_a22e_2d3004c7fe56);
    type Create = unsafe extern "system" fn(Ptr, Ptr, *mut Ptr) -> i32;
    // SAFETY: SetUnknown retains the callback. DISCONNECT keeps shutdown
    // under Source's control, whether creation succeeds or fails.
    unsafe {
        let attrs = Obj::got(|p| (mf.attributes)(p, 2))?;
        let ptr = Arc::into_raw(callback);
        let result = attrs.at::<Set<*const Callback>>(27)(attrs.ptr(), &ASYNC, ptr);
        Callback::release(ptr);
        ok(result)?;
        ok(attrs.at::<Set<u32>>(21)(attrs.ptr(), &DISCONNECT, 1))?;
        let create: Create = dll.function(c"MFCreateSourceReaderFromMediaSource")?;
        Obj::got(|p| create(source.0.ptr(), attrs.ptr(), p))
    }
}

// A timeout leaves the same outstanding ReadSample as an explicit stop.
fn cancel_read(stop: bool, elapsed: Duration, flush: impl FnOnce()) -> Result<bool, String> {
    if !stop && elapsed <= Duration::from_secs(5) {
        return Ok(false);
    }
    flush();
    if stop {
        Ok(true)
    } else {
        Err("The camera stopped responding. Reconnect it and try again.".into())
    }
}

pub fn camera(
    id: &str,
    stop: &AtomicBool,
    mut take: impl FnMut(CameraFrame) -> Result<(), String>,
) -> Result<(), String> {
    type Read = unsafe extern "system" fn(Ptr, u32, u32, *mut u32, *mut u32, *mut i64, *mut Ptr) -> i32;
    let mf = Media::start(Com::free()).map_err(explain)?;
    let dll = Dll::load("mfreadwrite.dll").map_err(explain)?;
    if stop.load(Relaxed) {
        return Ok(());
    }
    let source = mf.open(id).map_err(explain)?;
    if stop.load(Relaxed) {
        return Ok(());
    }
    let (callback, receive) = Callback::channel();
    let reader = reader(&mf, &dll, &source, callback).map_err(explain)?;
    let mode = Mode::choose(&reader).map_err(explain)?;
    let mut last = Instant::now();
    let mut next = last;
    while !stop.load(Relaxed) {
        // SAFETY: asynchronous IMFSourceReader::ReadSample takes no output pointers.
        unsafe {
            ok(reader.at::<Read>(9)(reader.ptr(), STREAM, 0, null_mut(), null_mut(), null_mut(), null_mut()))
                .map_err(explain)?;
        }
        let (flags, sample) = loop {
            if cancel_read(stop.load(Relaxed), last.elapsed(), || {
                // SAFETY: Flush cancels the outstanding request. The callback
                // owns only a sender and can outlive this stack.
                unsafe {
                    reader.at::<unsafe extern "system" fn(Ptr, u32) -> i32>(10)(reader.ptr(), STREAM);
                }
            })? {
                return Ok(());
            }
            match receive.recv_timeout(Duration::from_millis(15)) {
                Ok(reply) => break reply.map_err(explain)?,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(LOST.into()),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
        };
        if flags & 3 != 0 {
            // Error or end of stream.
            return Err(LOST.into());
        }
        if flags & 0x30 != 0 {
            // Native or current media type changed.
            return Err("The camera changed format. Choose it again.".into());
        }
        let Some(sample) = sample else { continue };
        let now = Instant::now();
        if now >= next && !stop.load(Relaxed) {
            sample.picture(mode, &mut take)?;
            last = now;
            next = (next + Duration::from_secs_f64(1.0 / 30.0)).max(now);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_camera_cancels_the_pending_read_before_returning() {
        let mut flushed = 0;
        assert_eq!(cancel_read(false, Duration::ZERO, || flushed += 1), Ok(false));
        assert_eq!(flushed, 0);
        assert!(cancel_read(false, Duration::from_secs(6), || flushed += 1).is_err());
        assert_eq!(flushed, 1);
        assert_eq!(cancel_read(true, Duration::ZERO, || flushed += 1), Ok(true));
        assert_eq!(flushed, 2);
    }

    #[test]
    fn camera_modes() {
        let hd = (1280u64 << 32) | 720;
        let mode = |code, n: u64, d: u64| Mode::new(u32::from_le_bytes(code), hd, (n << 32) | d, 0).unwrap();
        let nv = mode(*b"NV12", 30, 1);
        let packed = mode(*b"YUY2", 30, 1);
        let jpeg = mode(*b"MJPG", 30, 1);
        assert_eq!((nv.stride, packed.stride), (1280, 2560));
        assert!(nv.score() > packed.score() && packed.score() > jpeg.score());
        assert!(mode(*b"MJPG", 30000, 1001).score() > mode(*b"YUY2", 5, 1).score());
        assert!(mode(*b"NV12", 30000, 1001).score() > mode(*b"NV12", 60, 1).score());
        let code = u32::from_le_bytes(*b"NV12");
        let rate = (30 << 32) | 1;
        for size in [hd + 1, hd - 1, (1920 << 32) | 1080, 0] {
            assert!(Mode::new(code, size, rate, 0).is_none());
        }
        assert!(Mode::new(code, hd, 0, 0).is_none());
        assert!(Mode::new(code, hd, 1, 0).is_none());
        assert!(Mode::new(code, hd, rate, 640).is_none());
        assert!(Mode::new(u32::from_le_bytes(*b"H264"), hd, rate, 0).is_none());
    }

    #[test]
    fn camera_callback_owns_one_sample_until_consumed_or_stopped() {
        let (callback, receive) = Callback::channel();
        let weak = Arc::downgrade(&callback);
        // Only IUnknown is used on the borrowed sample, so use another
        // callback as a stand-in with a visible reference count.
        let (sample, _) = Callback::channel();
        let ptr = Arc::into_raw(sample.clone()).cast_mut().cast();
        let mut held = null_mut();
        unsafe {
            let raw = Arc::into_raw(callback);
            assert_eq!(Callback::query(raw, &IID_IUnknown, &mut held), 0);
            Callback::release(raw);
            assert!(weak.upgrade().is_some());
            Callback::read(held.cast(), 0, 0, 0, 0, ptr);
            assert_eq!(Arc::strong_count(&sample), 3);
            drop(receive.recv().unwrap().unwrap());
            assert_eq!(Arc::strong_count(&sample), 2);
            Callback::read(held.cast(), -1, 0, 0, 0, ptr);
            assert!(receive.recv().unwrap().is_err());
            drop(receive);
            Callback::read(held.cast(), 0, 0, 0, 0, ptr);
            assert_eq!(Arc::strong_count(&sample), 2);
            Callback::release(held.cast());
            Callback::release(ptr.cast());
            assert_eq!(Arc::strong_count(&sample), 1);
        }
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn camera_sample_survives_the_callback() {
        type Create = unsafe extern "system" fn(*mut Ptr) -> i32;
        type Memory = unsafe extern "system" fn(u32, *mut Ptr) -> i32;
        type Lock = unsafe extern "system" fn(Ptr, *mut *mut u8, *mut u32, *mut u32) -> i32;
        let mf = match Media::start(Com::free()) {
            Err(e) if e as u32 == 0x8007007e => return, // Windows N
            result => result.unwrap(),
        };
        let mode = Mode { size: (32, 32), pixels: Pixels::Yuyv, stride: 64, fps: 30 };
        let pixels = [82u8, 90, 82, 240].repeat(16 * 32);
        let len = pixels.len() as u32;
        let (callback, receive) = Callback::channel();
        // SAFETY: create a memory sample only. After the callback, release
        // both original references before borrowing the picture.
        unsafe {
            let make: Create = mf._platform.function(c"MFCreateSample").unwrap();
            let memory: Memory = mf._platform.function(c"MFCreateMemoryBuffer").unwrap();
            let sample = Obj::got(|p| make(p)).unwrap();
            let buf = Obj::got(|p| memory(len, p)).unwrap();
            let mut dst = null_mut();
            ok(buf.at::<Lock>(3)(buf.ptr(), &mut dst, null_mut(), null_mut())).unwrap();
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), dst, pixels.len());
            ok(buf.at::<unsafe extern "system" fn(Ptr) -> i32>(4)(buf.ptr())).unwrap();
            ok(buf.at::<unsafe extern "system" fn(Ptr, u32) -> i32>(6)(buf.ptr(), len)).unwrap();
            ok(sample.at::<unsafe extern "system" fn(Ptr, Ptr) -> i32>(42)(sample.ptr(), buf.ptr())).unwrap();
            Callback::read(Arc::as_ptr(&callback), 0, 0, 0, 0, sample.ptr());
        }
        let sample = receive.recv().unwrap().unwrap().1.unwrap();
        let result = sample.picture(mode, &mut |frame| {
            assert_eq!(frame.data, pixels);
            Err("stop".into())
        });
        assert_eq!(result, Err("stop".into()));
        // SAFETY: IMFSample inherits IMFAttributes::SetUINT32.
        unsafe {
            ok(sample.0.at::<Set<u32>>(21)(sample.0.ptr(), &CORRUPT, 1)).unwrap();
        }
        sample
            .picture(mode, &mut |frame| {
                assert!(frame.data.is_empty());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn camera_errors() {
        for (code, hint) in [
            (0x80070005u32, "privacy"),
            (0x800700aa, "busy"),
            (0xc00d3ea2, "unplugged"),
            (0x8007007e, "Media Feature Pack"),
        ] {
            assert!(explain(code as i32).contains(hint));
        }
    }
}
