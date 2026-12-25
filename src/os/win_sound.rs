//! Share other applications through the process loopback device only.
//! A render endpoint's loopback would send the call back to its speakers.

use super::{ok, Any, Bell, Com, Do, Format, Heard, Initialize, Obj, Res, Set, Value, With, I_CAPTURE, I_CLIENT};
use crate::os::com::Dll;
use crate::os::loopback::{deadline, Packets, PERIOD};
use std::ptr::{null, null_mut};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use windows_sys::core::{IID_IUnknown, GUID};
use windows_sys::Win32::Foundation::{E_FAIL, E_NOINTERFACE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Media::Audio::*;
use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

type Activate = unsafe extern "system" fn(*const u16, *const GUID, *const Value, *const Completion, *mut Any) -> i32;

fn load() -> Res<(Dll, Activate)> {
    // ActivateAudioInterfaceAsync itself predates process exclusion.
    // SAFETY: RtlGetVersion takes an OSVERSIONINFOW with its size set.
    unsafe {
        let nt = Dll::load("ntdll.dll")?;
        let version: unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32 = nt.function(c"RtlGetVersion")?;
        let mut info = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
        ok(version(&mut info))?;
        if info.dwBuildNumber < 20348 {
            return Err(E_FAIL);
        }
        let dll = Dll::load("mmdevapi.dll")?;
        let activate = dll.function(c"ActivateAudioInterfaceAsync")?;
        Ok((dll, activate))
    }
}

pub fn can_share_sound() -> bool {
    load().is_ok()
}

// Windows holds a reference until completion, even if the share ends
// while activation is pending. No pointers back into the worker.
#[repr(C)]
struct Completion {
    table: &'static Handler,
    ready: AtomicBool,
    params: AUDIOCLIENT_ACTIVATION_PARAMS,
}

#[repr(C)]
struct Handler {
    query: unsafe extern "system" fn(*const Completion, *const GUID, *mut Any) -> i32,
    add: unsafe extern "system" fn(*const Completion) -> u32,
    release: unsafe extern "system" fn(*const Completion) -> u32,
    completed: unsafe extern "system" fn(*const Completion, Any) -> i32,
}

impl Completion {
    const TABLE: Handler =
        Handler { query: Self::query, add: Self::add, release: Self::release, completed: Self::completed };

    unsafe extern "system" fn query(this: *const Self, id: *const GUID, out: *mut Any) -> i32 {
        const HANDLER: GUID = GUID::from_u128(0x41d949ab_9862_444a_80f6_c261334da5eb);
        const AGILE: GUID = GUID::from_u128(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
        let same = |g: GUID| {
            g.data1 == (*id).data1 && g.data2 == (*id).data2 && g.data3 == (*id).data3 && g.data4 == (*id).data4
        };
        if same(IID_IUnknown) || same(HANDLER) || same(AGILE) {
            Self::add(this);
            *out = this.cast_mut().cast();
            0
        } else {
            *out = null_mut();
            E_NOINTERFACE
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

    unsafe extern "system" fn completed(this: *const Self, _: Any) -> i32 {
        (*this).ready.store(true, Ordering::Release);
        0
    }

    fn new() -> Arc<Self> {
        Arc::new(Self {
            table: &Self::TABLE,
            ready: AtomicBool::new(false),
            params: AUDIOCLIENT_ACTIVATION_PARAMS {
                ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
                Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                    ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                        TargetProcessId: std::process::id(),
                        ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
                    },
                },
            },
        })
    }
}

fn activate(start: Activate, stop: &AtomicBool) -> Res<Option<Obj>> {
    const VT_BLOB: u16 = 65;
    let handler = Completion::new();
    let blob = Value {
        kind: VT_BLOB,
        pad: [0; 3],
        data: [size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>(), std::ptr::from_ref(&handler.params) as usize],
    };
    // SAFETY: mmdeviceapi.h. The blob is an input, its payload lives with
    // the callback. GetActivateResult returns IUnknown and a second HRESULT.
    unsafe {
        let ptr = Arc::into_raw(handler.clone());
        let op = Obj::got(|p| start(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &I_CLIENT, &blob, ptr, p));
        Completion::release(ptr);
        let op = op?;
        let began = Instant::now();
        while !handler.ready.load(Ordering::Acquire) {
            if stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if began.elapsed() >= Duration::from_secs(5) {
                return Err(E_FAIL);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut status = E_FAIL;
        let result = Obj::got(|p| op.at::<With<*mut i32, Any>>(3)(op.ptr(), &mut status, p))?;
        ok(status)?;
        result.query(&I_CLIENT).map(Some)
    }
}

struct Stream {
    port: Obj,
    client: Obj,
    bell: Bell,
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: IAudioClient::Stop, before releasing the capture service.
        unsafe { self.client.at::<Do>(11)(self.client.ptr()) };
    }
}

impl Stream {
    fn start(activated: Obj) -> Res<Self> {
        let format = Format::floats(2);
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
        // SAFETY: IAudioClient::Initialize, SetEventHandle, GetService and
        // Start. Release the client before the event on every exit.
        unsafe {
            let bell = Bell(CreateEventW(null(), 0, 0, null()));
            if bell.0.is_null() {
                return Err(E_FAIL);
            }
            let client = activated;
            ok(client.at::<Initialize>(3)(
                client.ptr(),
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                1_000_000,
                0,
                &format,
                null(),
            ))?;
            ok(client.at::<Set<HANDLE>>(13)(client.ptr(), bell.0))?;
            let port = Obj::got(|p| client.at::<With<*const GUID, Any>>(14)(client.ptr(), &I_CAPTURE, p))?;
            ok(client.at::<Do>(10)(client.ptr()))?;
            Ok(Self { port, client, bell })
        }
    }

    // Windows may never signal the event when nothing is playing.
    fn read_until(&self, due: Instant, stop: &AtomicBool, packets: &mut Packets) -> Res<()> {
        while !stop.load(Ordering::Relaxed) {
            let left = due.saturating_duration_since(Instant::now());
            let ms = left.as_nanos().div_ceil(1_000_000) as u32;
            // SAFETY: the event stays open until after Stop.
            match unsafe { WaitForSingleObject(self.bell.0, ms) } {
                WAIT_OBJECT_0 | WAIT_TIMEOUT => {}
                _ => return Err(E_FAIL),
            }
            while !stop.load(Ordering::Relaxed) && self.packet(packets)? {}
            if Instant::now() >= due {
                break;
            }
        }
        Ok(())
    }

    fn packet(&self, packets: &mut Packets) -> Res<bool> {
        let (mut data, mut frames, mut flags, mut at) = (null_mut(), 0, 0, 0);
        let port = &self.port;
        // SAFETY: IAudioCaptureClient::GetBuffer returns two floats per
        // frame until ReleaseBuffer. Silent packets need no readable data.
        unsafe {
            ok(port.at::<Heard>(3)(port.ptr(), &mut data, &mut frames, &mut flags, &mut at, null_mut()))?;
            if frames == 0 {
                return Ok(false);
            }
            let flags = flags as i32;
            let position = (flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR == 0).then_some(at);
            let samples = if flags & AUDCLNT_BUFFERFLAGS_SILENT != 0 || data.is_null() {
                None
            } else {
                Some(std::slice::from_raw_parts(data, 2 * frames as usize))
            };
            packets.push(position, frames as usize, samples, flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY != 0);
            ok(port.at::<Set<u32>>(4)(port.ptr(), frames))?;
            Ok(true)
        }
    }
}

pub fn screen_sound(stop: &AtomicBool, mut take: impl FnMut(&[f32; 1920]) -> Result<(), String>) -> Result<(), String> {
    const UNAVAILABLE: &str = "Sound is off because Windows couldn't leave the call out.";
    let _com = Com::free();
    let (_dll, start) = load().map_err(|_| UNAVAILABLE)?;
    let Some(client) = activate(start, stop).map_err(|_| UNAVAILABLE)? else { return Ok(()) };
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let stream = Stream::start(client).map_err(|_| "Windows couldn't start sharing sound.")?;
    let mut packets = Packets::default();
    let mut due = Instant::now() + PERIOD;
    while !stop.load(Ordering::Relaxed) {
        stream.read_until(due, stop, &mut packets).map_err(|_| "Windows stopped sharing sound.")?;
        if !stop.load(Ordering::Relaxed) {
            take(&packets.block())?;
        }
        due = deadline(due, Instant::now());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_only_other_processes_or_fail() {
        use windows_sys::Win32::Foundation::E_ACCESSDENIED;

        unsafe extern "system" fn refuse(
            path: *const u16,
            _: *const GUID,
            value: *const Value,
            handler: *const Completion,
            _: *mut Any,
        ) -> i32 {
            let v = &*value;
            let params = &(*handler).params;
            if crate::os::windows::text(path) != r"VAD\Process_Loopback"
                || v.kind != 65
                || v.data != [12, std::ptr::from_ref(params) as usize]
                || params.ActivationType != AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK
            {
                return E_FAIL;
            }
            let target = params.Anonymous.ProcessLoopbackParams;
            if target.TargetProcessId == std::process::id()
                && target.ProcessLoopbackMode == PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
            {
                return E_ACCESSDENIED;
            }
            E_FAIL
        }
        assert!(matches!(activate(refuse, &AtomicBool::new(false)), Err(E_ACCESSDENIED)));
    }

    #[test]
    fn completion_can_outlive_the_share() {
        let handler = Completion::new();
        let weak = Arc::downgrade(&handler);
        // SAFETY: simulate the reference held by Windows during activation.
        unsafe {
            let mut held = null_mut();
            let raw = Arc::into_raw(handler);
            assert_eq!(Completion::query(raw, &IID_IUnknown, &mut held), 0);
            Completion::release(raw);
            Completion::completed(held.cast(), null_mut());
            assert!(weak.upgrade().unwrap().ready.load(Ordering::Acquire));
            assert_eq!(Completion::release(held.cast()), 0);
        }
        assert!(weak.upgrade().is_none());
    }
}
