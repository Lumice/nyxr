//! Windows.Graphics.Capture. Only GraphicsCapturePicker can supply an item.
//! Start it on winit's STA and read frames on the sharing thread (MTA).
use super::com::{ok, Dll, Obj};
use super::Desktop;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Arc,
};
use std::time::{Duration, Instant};
use windows_sys::core::{IID_IUnknown, GUID};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

type Ptr = *mut c_void;
type Get = unsafe extern "system" fn(Ptr, *mut Ptr) -> i32;
type Call = unsafe extern "system" fn(Ptr) -> i32;
type Res<T> = Result<T, i32>;
const INVALID: i32 = 0x80070057u32 as i32;
const AGILE: GUID = GUID::from_u128(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
const BGRA: u32 = 87;

#[link(name = "runtimeobject")]
unsafe extern "system" {
    fn RoInitialize(how: u32) -> i32;
    fn RoUninitialize();
    fn WindowsCreateString(s: *const u16, n: u32, h: *mut Ptr) -> i32;
    fn WindowsDeleteString(h: Ptr) -> i32;
    fn RoActivateInstance(name: Ptr, p: *mut Ptr) -> i32;
    fn RoGetActivationFactory(name: Ptr, id: *const GUID, p: *mut Ptr) -> i32;
}

struct Runtime;
impl Runtime {
    fn start(how: u32) -> Res<Self> {
        // SAFETY: STA (0) for dialogs, MTA (1) on the capture worker.
        unsafe {
            ok(RoInitialize(how))?;
        }
        Ok(Self)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: balances this thread's RoInitialize.
        unsafe { RoUninitialize() }
    }
}

fn activate(class: &str, factory: Option<&GUID>) -> Res<Obj> {
    let s = super::wide(format!("Windows.Graphics.Capture.{class}"));
    let mut name = null_mut();
    // SAFETY: the string stays valid through activation and is deleted once.
    unsafe {
        ok(WindowsCreateString(s.as_ptr(), s.len() as u32 - 1, &mut name))?;
        let result = Obj::got(|p| match factory {
            Some(id) => RoGetActivationFactory(name, id, p),
            None => RoActivateInstance(name, p),
        });
        WindowsDeleteString(name);
        result
    }
}

pub struct Picker(Option<Obj>);
// SAFETY: only the operation travels. choose checks IAgileObject first.
unsafe impl Send for Picker {}

impl Picker {
    pub fn choose() -> Result<Self, String> {
        Self::open().map_err(|e| format!(
            "Windows couldn't open the screen picker ({e:#x}). Check capture permissions and use Windows 10 1903 or later."
        ))
    }

    fn open() -> Res<Self> {
        const PICKER: GUID = GUID::from_u128(0x5a1711b3_ad79_4b4a_9336_1318fdde3539);
        const OWNER: GUID = GUID::from_u128(0x3e68d4bd_7135_4d10_8018_9fb6d9f33fa1);
        // Keep the UI apartment alive while winit pumps its messages.
        thread_local! { static UI:Res<Runtime>=Runtime::start(0); }
        UI.with(|r| r.as_ref().map(|_| ()).map_err(|e| *e))?;
        // SAFETY: only our active window on this very thread can own the dialog.
        // IInitializeWithWindow (shobjidl_core.h), IGraphicsCapturePicker.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() || GetWindowThreadProcessId(hwnd, null_mut()) != GetCurrentThreadId() {
                return Err(INVALID);
            }
            let statics = GUID::from_u128(0x2224a540_5974_49aa_b232_0882536f4cb5);
            let session = activate("GraphicsCaptureSession", Some(&statics))?;
            let mut supported = 0u8;
            ok(session.at::<unsafe extern "system" fn(Ptr, *mut u8) -> i32>(6)(session.ptr(), &mut supported))?;
            if supported == 0 {
                return Err(0x80070032u32 as i32);
            }
            let picker = activate("GraphicsCapturePicker", None)?.query(&PICKER)?;
            let init = picker.query(&OWNER)?;
            ok(init.at::<unsafe extern "system" fn(Ptr, Ptr) -> i32>(3)(init.ptr(), hwnd))?;
            let op = Obj::got(|p| picker.at::<Get>(6)(picker.ptr(), p))?;
            op.query(&AGILE)?;
            Ok(Self(Some(op)))
        }
    }

    fn info(op: &Obj) -> Res<Obj> {
        op.query(&GUID::from_u128(0x00000036_0000_0000_c000_000000000046))
    }

    fn wait(mut self, stop: &AtomicBool) -> Res<Option<Obj>> {
        let op = self.0.as_ref().ok_or(INVALID)?;
        let info = Self::info(op)?;
        // SAFETY: IAsyncInfo::Status and IAsyncOperation<GraphicsCaptureItem>::GetResults.
        unsafe {
            while !stop.load(Relaxed) {
                let mut status = 0;
                ok(info.at::<unsafe extern "system" fn(Ptr, *mut i32) -> i32>(7)(info.ptr(), &mut status))?;
                if status == 0 {
                    std::thread::sleep(Duration::from_millis(25));
                    continue;
                }
                if status == 2 {
                    return Ok(None);
                }
                let item = optional(op, 8)?;
                self.0.take();
                return Ok(item);
            }
        }
        Ok(None)
    }
}
impl Drop for Picker {
    fn drop(&mut self) {
        // A dropped request may never have reached the worker.
        let Some(op) = self.0.take() else { return };
        let _com = super::com::Com::free();
        if let Ok(info) = Self::info(&op) {
            // SAFETY: IAsyncInfo::Cancel. Completed operations ignore it.
            unsafe {
                info.at::<Call>(9)(info.ptr());
            }
        }
        drop(op);
    }
}

/// A successful operation with no result (cancelled picker or empty frame pool).
unsafe fn optional(o: &Obj, index: usize) -> Res<Option<Obj>> {
    let mut p = null_mut();
    ok(o.at::<Get>(index)(o.ptr(), &mut p))?;
    Ok(Obj::take(p))
}

/// IClosable. Close the session before the pool even on an early return.
struct Close(Obj);
impl Drop for Close {
    fn drop(&mut self) {
        if let Ok(c) = self.0.query(&GUID::from_u128(0x30d5a829_7fa4_4026_83bb_d75bae4ea99e)) {
            // SAFETY: IClosable::Close.
            unsafe {
                c.at::<Call>(6)(c.ptr());
            }
        }
    }
}

// The Closed event can arrive on another thread, even during teardown.
// Give Windows its own reference to the stop flag, never a borrowed pointer.
#[repr(C)]
struct Closed {
    table: &'static Handler,
    stop: Arc<AtomicBool>,
}
#[repr(C)]
struct Handler {
    query: unsafe extern "system" fn(*const Closed, *const GUID, *mut Ptr) -> i32,
    add: unsafe extern "system" fn(*const Closed) -> u32,
    release: unsafe extern "system" fn(*const Closed) -> u32,
    invoke: unsafe extern "system" fn(*const Closed, Ptr, Ptr) -> i32,
}

impl Closed {
    const TABLE: Handler = Handler { query: Self::query, add: Self::add, release: Self::release, invoke: Self::invoke };
    unsafe extern "system" fn query(this: *const Closed, id: *const GUID, out: *mut Ptr) -> i32 {
        // TypedEventHandler<GraphicsCaptureItem, IInspectable>.
        const EVENT: GUID = GUID::from_u128(0xe9c610c0_a68c_5bd9_8021_8589346eeee2);
        let same = |g: GUID| {
            g.data1 == (*id).data1 && g.data2 == (*id).data2 && g.data3 == (*id).data3 && g.data4 == (*id).data4
        };
        if same(IID_IUnknown) || same(EVENT) || same(AGILE) {
            Self::add(this);
            *out = this.cast_mut().cast();
            0
        } else {
            *out = null_mut();
            0x80004002u32 as i32
        }
    }
    unsafe extern "system" fn add(this: *const Closed) -> u32 {
        let owner = std::mem::ManuallyDrop::new(Arc::from_raw(this));
        Arc::increment_strong_count(this);
        Arc::strong_count(&owner) as u32
    }
    unsafe extern "system" fn release(this: *const Closed) -> u32 {
        let owner = Arc::from_raw(this);
        (Arc::strong_count(&owner) - 1) as u32
    }
    unsafe extern "system" fn invoke(this: *const Closed, _: Ptr, _: Ptr) -> i32 {
        (*this).stop.store(true, Relaxed);
        0
    }
}

struct Watch<'a>(&'a Obj, i64);
impl Drop for Watch<'_> {
    fn drop(&mut self) {
        // SAFETY: the token came from this item's Closed registration.
        unsafe {
            self.0.at::<unsafe extern "system" fn(Ptr, i64) -> i32>(9)(self.0.ptr(), self.1);
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Default)]
struct Size(i32, i32);
impl Size {
    fn check(self) -> Res<Self> {
        if (1..=16384).contains(&self.0) && (1..=16384).contains(&self.1) {
            Ok(self)
        } else {
            Err(INVALID)
        }
    }
}
type GetSize = unsafe extern "system" fn(Ptr, *mut Size) -> i32;

struct Device {
    context: Obj,
    device: Obj,
    direct: Obj,
    _dll: Dll,
}

impl Device {
    fn new() -> Res<Self> {
        type Create = unsafe extern "system" fn(Ptr, u32, Ptr, u32, Ptr, u32, u32, *mut Ptr, *mut u32, *mut Ptr) -> i32;
        // SAFETY: d3d11.h. Hardware device, BGRA support, default feature levels.
        unsafe {
            let dll = Dll::load("d3d11.dll")?;
            let create: Create = dll.function(c"D3D11CreateDevice")?;
            let wrap: unsafe extern "system" fn(Ptr, *mut Ptr) -> i32 =
                dll.function(c"CreateDirect3D11DeviceFromDXGIDevice")?;
            let device =
                Obj::got(|p| create(null_mut(), 1, null_mut(), 32, null_mut(), 0, 7, p, null_mut(), null_mut()))?;
            let context = Obj::got(|p| {
                device.at::<unsafe extern "system" fn(Ptr, *mut Ptr)>(40)(device.ptr(), p);
                0
            })?;
            let dxgi = device.query(&GUID::from_u128(0x54ec77fa_1377_44e6_8c32_88fd5f44c84c))?;
            let direct =
                Obj::got(|p| wrap(dxgi.ptr(), p))?.query(&GUID::from_u128(0xa37624ab_8d5f_4650_9d3e_9eae3d9bc670))?;
            Ok(Self { context, device, direct, _dll: dll })
        }
    }

    fn staging(&self, Size(w, h): Size) -> Res<Obj> {
        // D3D11_TEXTURE2D_DESC: one BGRA texture for CPU readback.
        let desc = [w as u32, h as u32, 1, 1, BGRA, 1, 0, 3, 0, 0x20000, 0];
        type Texture = unsafe extern "system" fn(Ptr, *const u32, Ptr, *mut Ptr) -> i32;
        // SAFETY: CreateTexture2D, no initial data.
        unsafe { Obj::got(|p| self.device.at::<Texture>(5)(self.device.ptr(), desc.as_ptr(), null_mut(), p)) }
    }

    fn picture(
        &self,
        frame: &Obj,
        stage: &Obj,
        Size(w, h): Size,
        take: &mut impl FnMut(Option<Desktop>) -> Result<(), String>,
    ) -> Result<(), String> {
        #[repr(C)]
        #[derive(Default)]
        struct Mapped {
            data: *const u8,
            pitch: u32,
            depth: u32,
        }
        type Interface = unsafe extern "system" fn(Ptr, *const GUID, *mut Ptr) -> i32;
        type Map = unsafe extern "system" fn(Ptr, Ptr, u32, u32, u32, *mut Mapped) -> i32;
        let ctx = &self.context;
        // SAFETY: the free-threaded pool supplies IDirect3DSurface. Query its
        // texture while holding the frame. Unmap before returning the frame.
        unsafe {
            let surface = Obj::got(|p| frame.at::<Get>(6)(frame.ptr(), p)).map_err(failed)?;
            let access = surface.query(&GUID::from_u128(0xa9b3d012_3df2_4ee3_b8d1_8695f457d3c1)).map_err(failed)?;
            let id = GUID::from_u128(0x6f15aaf2_d208_4e89_9ab4_489535d34f9c);
            let texture = Obj::got(|p| access.at::<Interface>(3)(access.ptr(), &id, p)).map_err(failed)?;
            let mut desc = [0u32; 11];
            texture.at::<unsafe extern "system" fn(Ptr, *mut u32)>(10)(texture.ptr(), desc.as_mut_ptr());
            if desc[..5] != [w as u32, h as u32, 1, 1, BGRA] {
                return Err(failed(INVALID));
            }
            ctx.at::<unsafe extern "system" fn(Ptr, Ptr, Ptr)>(47)(ctx.ptr(), stage.ptr(), texture.ptr());
            let mut m = Mapped::default();
            ok(ctx.at::<Map>(14)(ctx.ptr(), stage.ptr(), 0, 1, 0, &mut m)).map_err(failed)?;
            let result = if !m.data.is_null() && (4 * w as u32..=1 << 20).contains(&m.pitch) {
                let n = (h as usize - 1) * m.pitch as usize + w as usize * 4;
                let data = std::slice::from_raw_parts(m.data, n);
                take(Some(Desktop { source: (w, h, true), stride: m.pitch as i32, data }))
            } else {
                Err(failed(INVALID))
            };
            ctx.at::<unsafe extern "system" fn(Ptr, Ptr, u32)>(15)(ctx.ptr(), stage.ptr(), 0);
            result
        }
    }
}

fn failed(e: i32) -> String {
    format!("Windows couldn't read this screen ({e:#x}). Check screen capture permissions or choose another window.")
}

pub fn capture(
    picker: Picker,
    stop: &Arc<AtomicBool>,
    quality: &std::sync::Mutex<crate::voice::Quality>,
    mut take: impl FnMut(Option<Desktop>) -> Result<(), String>,
) -> Result<(), String> {
    let _runtime = Runtime::start(1).map_err(failed)?;
    let Some(item) = picker.wait(stop).map_err(failed)? else { return Ok(()) };
    if stop.load(Relaxed) {
        return Ok(());
    }
    let closed = Arc::new(Closed { table: &Closed::TABLE, stop: stop.clone() });
    let mut token = 0;
    let mut size = Size::default();
    type Listen = unsafe extern "system" fn(Ptr, *const Closed, *mut i64) -> i32;
    type Pool = unsafe extern "system" fn(Ptr, Ptr, u32, i32, Size, *mut Ptr) -> i32;
    type Recreate = unsafe extern "system" fn(Ptr, Ptr, u32, i32, Size) -> i32;
    // SAFETY: windows.graphics.capture.h. Keep the event registration, item
    // and device alive until the session and all its frames are closed.
    unsafe {
        let ptr = Arc::into_raw(closed);
        let result = item.at::<Listen>(8)(item.ptr(), ptr, &mut token);
        Closed::release(ptr);
        ok(result).map_err(failed)?;
        let _watch = Watch(&item, token);
        ok(item.at::<GetSize>(7)(item.ptr(), &mut size)).map_err(failed)?;
        size.check().map_err(failed)?;
        let d = Device::new().map_err(failed)?;
        let mut stage = d.staging(size).map_err(failed)?;
        let id = GUID::from_u128(0x589b103f_6bbc_5df5_a991_02e28b3b66d5);
        let f = activate("Direct3D11CaptureFramePool", Some(&id)).map_err(failed)?;
        let pool = Close(Obj::got(|p| f.at::<Pool>(6)(f.ptr(), d.direct.ptr(), BGRA, 2, size, p)).map_err(failed)?);
        let pool = &pool.0;
        let session = Close(
            Obj::got(|p| {
                pool.at::<unsafe extern "system" fn(Ptr, Ptr, *mut Ptr) -> i32>(10)(pool.ptr(), item.ptr(), p)
            })
            .map_err(failed)?,
        );
        if stop.load(Relaxed) {
            return Ok(());
        }
        ok(session.0.at::<Call>(6)(session.0.ptr())).map_err(failed)?;
        let began = Instant::now();
        let mut seen = false;
        while !stop.load(Relaxed) {
            let now = Instant::now();
            if let Some(frame) = optional(pool, 7).map_err(failed)?.map(Close) {
                let mut next = Size::default();
                ok(frame.0.at::<GetSize>(8)(frame.0.ptr(), &mut next)).map_err(failed)?;
                if next != size {
                    // Drop the clipped frame before changing the pool.
                    drop(frame);
                    size = next.check().map_err(failed)?;
                    ok(pool.at::<Recreate>(6)(pool.ptr(), d.direct.ptr(), BGRA, 2, size)).map_err(failed)?;
                    stage = d.staging(size).map_err(failed)?;
                } else {
                    d.picture(&frame.0, &stage, size, &mut take)?;
                    seen = true;
                }
            } else {
                take(None)?;
            }
            if !seen && began.elapsed() > Duration::from_secs(10) {
                return Err("Windows didn't send a picture. Choose another screen or window.".into());
            }
            let interval = quality.lock().unwrap().interval();
            std::thread::sleep(interval.saturating_sub(now.elapsed()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_picker_without_an_owner() {
        // This thread has no window. Never bring up a picker in tests.
        assert!(Picker::choose().is_err());
    }

    #[test]
    fn closing_a_window_stops_only_its_share() {
        let stop = Arc::new(AtomicBool::new(false));
        let handler = Arc::new(Closed { table: &Closed::TABLE, stop: stop.clone() });
        let mut ptr = null_mut();
        // SAFETY: exercise the same ownership as a Closed subscription.
        unsafe {
            let raw = Arc::into_raw(handler);
            assert_eq!(Closed::query(raw, &AGILE, &mut ptr), 0);
            assert_eq!(Closed::release(raw), 1);
            assert!(!stop.load(Relaxed));
            Closed::invoke(ptr.cast(), null_mut(), null_mut());
            assert!(stop.load(Relaxed));
            assert_eq!(Closed::release(ptr.cast()), 0);
        }
        assert_eq!(Arc::strong_count(&stop), 1);
    }
}
