//! The microphone and the speakers on Windows. Like PulseAudio it gives and takes
//! 32-bit floats at 48 kHz whatever the device does, and converts on the way.

use super::com::{ok, taken, Com, Obj};
use super::windows::wide;
use crate::calls::Device;
use crate::denoise::STEP;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::*;

#[path = "win_sound.rs"]
mod win_sound;
pub use win_sound::{can_share_sound, screen_sound};

const I_CLIENT: GUID = GUID::from_u128(0x1cb9ad4c_dbfa_4c32_b178_c2f568a703b2);
const I_CAPTURE: GUID = GUID::from_u128(0xc8adbd64_e71e_48a0_a4de_185c395cd317);

type Res<T> = Result<T, HRESULT>;

// Places in mmdeviceapi.h, propsys.h and audioclient.h. The object comes first.
type Do = unsafe extern "system" fn(*mut c_void) -> HRESULT;
type Get<T> = unsafe extern "system" fn(*mut c_void, *mut T) -> HRESULT;
type Set<T> = unsafe extern "system" fn(*mut c_void, T) -> HRESULT;
type With<A, T> = unsafe extern "system" fn(*mut c_void, A, *mut T) -> HRESULT;
type With2<A, B, T> = unsafe extern "system" fn(*mut c_void, A, B, *mut T) -> HRESULT;
type Activate = unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> HRESULT;
type Initialize = unsafe extern "system" fn(*mut c_void, i32, u32, i64, i64, *const Format, *const GUID) -> HRESULT;
type Heard = unsafe extern "system" fn(*mut c_void, *mut *mut f32, *mut u32, *mut u32, *mut u64, *mut u64) -> HRESULT;
type Any = *mut c_void;

/// WAVEFORMATEX
#[repr(C, packed)]
struct Format {
    tag: u16,
    channels: u16,
    rate: u32,
    bytes: u32,
    frame: u16,
    bits: u16,
    more: u16,
}

impl Format {
    fn floats(channels: u16) -> Self {
        const FLOATS: u16 = 3;
        Self {
            tag: FLOATS,
            channels,
            rate: 48000,
            bytes: 48000 * 4 * u32::from(channels),
            frame: 4 * channels,
            bits: 32,
            more: 0,
        }
    }
}

/// PROPERTYKEY
#[repr(C)]
struct Key(GUID, u32);

/// PROPVARIANT
#[repr(C)]
#[derive(Default)]
struct Value {
    kind: u16,
    pad: [u16; 3],
    data: [usize; 2],
}

/// The devices of this computer.
fn all() -> Res<Obj> {
    const ALL: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
    const I_ALL: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
    Obj::make(&ALL, &I_ALL)
}

/// The one Windows would pick for a call.
fn usual(all: &Obj, mic: bool) -> Res<Obj> {
    const COMMUNICATIONS: i32 = 2;
    // SAFETY: IMMDeviceEnumerator::GetDefaultAudioEndpoint.
    unsafe { Obj::got(|p| all.at::<With2<i32, i32, Any>>(4)(all.ptr(), mic.into(), COMMUNICATIONS, p)) }
}

fn id(device: &Obj) -> Res<String> {
    let mut s = null_mut();
    // SAFETY: IMMDevice::GetId gives a text to free.
    unsafe {
        ok(device.at::<Get<*mut u16>>(5)(device.ptr(), &mut s))?;
        Ok(taken(s))
    }
}

/// What people call a device.
fn name(device: &Obj) -> Res<String> {
    const FRIENDLY: Key = Key(GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), 14);
    const TEXT: u16 = 31;
    let mut v = Value::default();
    // SAFETY: IMMDevice::OpenPropertyStore, to read, and IPropertyStore::GetValue. A
    // value of this kind holds a text to free.
    unsafe {
        let store = Obj::got(|p| device.at::<With<u32, Any>>(4)(device.ptr(), 0, p))?;
        ok(store.at::<With<*const Key, Value>>(5)(store.ptr(), &FRIENDLY, &mut v))?;
        Ok(if v.kind == TEXT { taken(v.data[0] as *mut u16) } else { String::new() })
    }
}

/// The sound devices there are.
pub fn devices() -> Vec<Device> {
    let _com = Com::free();
    let list = |mic: bool| -> Res<Vec<Device>> {
        const ACTIVE: u32 = 1;
        let all = all()?;
        let mut out = vec![];
        // SAFETY: IMMDeviceEnumerator::EnumAudioEndpoints, IMMDeviceCollection.
        unsafe {
            let found = Obj::got(|p| all.at::<With2<i32, u32, Any>>(3)(all.ptr(), mic.into(), ACTIVE, p))?;
            let mut n = 0;
            ok(found.at::<Get<u32>>(3)(found.ptr(), &mut n))?;
            for i in 0..n {
                let d = Obj::got(|p| found.at::<With<u32, Any>>(4)(found.ptr(), i, p))?;
                let id = id(&d)?;
                let name = name(&d).ok().filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
                out.push(Device { mic, id, name });
            }
        }
        Ok(out)
    };
    [true, false].into_iter().flat_map(|mic| list(mic).unwrap_or_default()).collect()
}

/// Rings when the device has something, or room for something.
struct Bell(HANDLE);

impl Drop for Bell {
    fn drop(&mut self) {
        // SAFETY: made by CreateEventW, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// How much may wait to be played, 40 ms.
const AHEAD: usize = 4 * STEP;
/// A stream that says nothing for this long, in ms, is broken.
const PATIENCE: u32 = 2000;

/// A stream from the microphone or to the speakers. It belongs to one thread.
pub struct Sound {
    mic: bool,
    /// The device that was asked for, or empty for the usual one.
    want: String,
    /// The device this is.
    id: String,
    /// What came from the microphone and wasn't read yet.
    kept: Vec<f32>,
    flows: bool,
    /// Steps until the next look at which device is the usual one.
    look: u32,
    // The rest goes in this order, and COM last.
    port: Obj,
    client: Obj,
    bell: Bell,
    all: Obj,
    _com: Com,
}

impl Sound {
    /// An empty `device` is the one the system would pick.
    pub fn open(mic: bool, device: &str) -> Result<Sound, String> {
        Sound::make(mic, device).map_err(|e| {
            let what = if mic { "microphone" } else { "speakers" };
            let why = match e as u32 {
                // There is no such thing, or it was unplugged.
                0x8007_0490 | 0x8889_0004 => "not found".into(),
                0x8889_000a => "another program keeps it for itself".into(),
                _ if e == E_ACCESSDENIED && mic => {
                    return "Windows keeps apps from the microphone. Allow it in Settings, Privacy, Microphone.".into()
                }
                e => format!("error {e:#x}"),
            };
            format!("could not open the {what}: {why}")
        })
    }

    fn make(mic: bool, want: &str) -> Res<Sound> {
        const I_OUT: GUID = GUID::from_u128(0xf294acfc_3146_4483_a7bf_addca7c260e2);
        const IN_PROCESS: u32 = 1;
        // Ring the bell; convert from and to what the device does, and do it well.
        const HOW: u32 = 0x0004_0000 | 0x8000_0000 | 0x0800_0000;
        const MS: i64 = 10_000;

        let _com = Com::free();
        let all = all()?;
        let channels = if mic { 1 } else { 2 };
        let format = Format::floats(channels);
        // SAFETY: IMMDeviceEnumerator::GetDevice, IMMDevice::Activate, and of IAudioClient
        // Initialize, SetEventHandle, GetService and Start. Everything passed outlives its call,
        // and the event outlives the client.
        unsafe {
            let device = match want {
                "" => usual(&all, mic)?,
                w => Obj::got(|p| all.at::<With<*const u16, Any>>(5)(all.ptr(), wide(w).as_ptr(), p))?,
            };
            // Locals drop in reverse order if GetService or id fails.
            let bell = Bell(CreateEventW(null(), 0, 0, null()));
            if bell.0.is_null() {
                return Err(-1);
            }
            let client = Obj::got(|p| device.at::<Activate>(3)(device.ptr(), &I_CLIENT, IN_PROCESS, null(), p))?;
            let long = if mic { 100 * MS } else { 40 * MS };
            ok(client.at::<Initialize>(3)(client.ptr(), 0, HOW, long, 0, &format, null()))?;
            ok(client.at::<Set<HANDLE>>(13)(client.ptr(), bell.0))?;
            let kind = if mic { &I_CAPTURE } else { &I_OUT };
            let port = Obj::got(|p| client.at::<With<*const GUID, Any>>(14)(client.ptr(), kind, p))?;
            // The thread that made this is there for sound alone.
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            let mut s = Sound {
                mic,
                want: want.into(),
                id: id(&device)?,
                kept: vec![],
                flows: false,
                look: 0,
                port,
                client,
                bell,
                all,
                _com,
            };
            if mic {
                s.flow()?;
            }
            Ok(s)
        }
    }

    fn flow(&mut self) -> Res<()> {
        self.flows = true;
        // SAFETY: IAudioClient::Start.
        ok(unsafe { self.client.at::<Do>(10)(self.client.ptr()) })
    }

    fn wait(&self) -> Res<()> {
        // SAFETY: the event lives as long as this.
        if unsafe { WaitForSingleObject(self.bell.0, PATIENCE) } == WAIT_OBJECT_0 {
            Ok(())
        } else {
            Err(-1)
        }
    }

    /// Every two seconds, whether Windows now uses another device: headphones were
    /// plugged in, say.
    fn moved(&mut self) -> bool {
        self.look += 1;
        if !self.want.is_empty() || !self.look.is_multiple_of(200) {
            return false;
        }
        usual(&self.all, self.mic).and_then(|d| id(&d)).is_ok_and(|now| now != self.id)
    }

    /// Does a step, and once more on a new stream if the device is gone or another is
    /// the usual one now.
    fn keep(&mut self, mut step: impl FnMut(&mut Sound) -> Res<()>) -> bool {
        if !self.moved() && step(self).is_ok() {
            return true;
        }
        match Sound::make(self.mic, &self.want) {
            Ok(s) => *self = s,
            // The old one may be as good as before.
            Err(_) => return step(self).is_ok(),
        }
        step(self).is_ok()
    }

    /// Waits until `out` is full.
    pub fn read(&mut self, out: &mut [f32]) -> bool {
        self.keep(|s| {
            while s.kept.len() < out.len() {
                if !s.hear()? {
                    s.wait()?;
                }
            }
            out.copy_from_slice(&s.kept[..out.len()]);
            s.kept.drain(..out.len());
            Ok(())
        })
    }

    /// Takes what the microphone has, if anything.
    fn hear(&mut self) -> Res<bool> {
        const SILENT: u32 = 2;
        let (mut data, mut n, mut flags) = (null_mut(), 0, 0);
        // SAFETY: of IAudioCaptureClient GetNextPacketSize, GetBuffer and ReleaseBuffer. The
        // buffer holds `n` floats until it is given back.
        unsafe {
            ok(self.port.at::<Get<u32>>(5)(self.port.ptr(), &mut n))?;
            if n == 0 {
                return Ok(false);
            }
            let get = self.port.at::<Heard>(3);
            ok(get(self.port.ptr(), &mut data, &mut n, &mut flags, null_mut(), null_mut()))?;
            if n == 0 {
                // Someone else's turn after all. There is nothing to give back.
                return Ok(false);
            }
            let end = self.kept.len() + n as usize;
            if flags & SILENT != 0 || data.is_null() {
                self.kept.resize(end, 0.0);
            } else {
                self.kept.extend_from_slice(std::slice::from_raw_parts(data, n as usize));
            }
            ok(self.port.at::<Set<u32>>(4)(self.port.ptr(), n))?;
        }
        Ok(true)
    }

    /// Waits until there is room for `sound`, left and right in turn.
    pub fn write(&mut self, sound: &[f32]) -> bool {
        self.keep(|s| {
            let frames = sound.len() / 2;
            loop {
                let mut waiting = 0;
                // SAFETY: IAudioClient::GetCurrentPadding.
                ok(unsafe { s.client.at::<Get<u32>>(6)(s.client.ptr(), &mut waiting) })?;
                if waiting as usize + frames <= AHEAD {
                    break;
                }
                if !s.flows {
                    s.flow()?;
                }
                s.wait()?;
            }
            let mut to = null_mut::<f32>();
            // SAFETY: of IAudioRenderClient GetBuffer and ReleaseBuffer. The buffer has room for
            // as many frames as were asked for.
            unsafe {
                ok(s.port.at::<With<u32, *mut f32>>(3)(s.port.ptr(), frames as u32, &mut to))?;
                to.copy_from_nonoverlapping(sound.as_ptr(), 2 * frames);
                ok(s.port.at::<With3>(4)(s.port.ptr(), frames as u32, 0))
            }
        })
    }
}

/// IAudioRenderClient::ReleaseBuffer: how many frames, and how.
type With3 = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;

impl Drop for Sound {
    fn drop(&mut self) {
        // SAFETY: IAudioClient::Stop, which is fine at any time.
        unsafe { self.client.at::<Do>(11)(self.client.ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_for_devices_is_safe_without_any() {
        for d in devices() {
            assert!(!d.id.is_empty() && !d.name.is_empty());
        }
        let e = Sound::open(false, "no such device").err().expect("opened what isn't there");
        assert!(e.starts_with("could not open the speakers"), "{e}");
    }

    /// A second of silence, or of the microphone. It has to take a second.
    fn second(mic: bool) {
        for d in devices() {
            println!("{d:?}");
        }
        let mut s = Sound::open(mic, "").unwrap();
        let t = std::time::Instant::now();
        for _ in 0..100 {
            assert!(if mic { s.read(&mut [0.0; STEP]) } else { s.write(&[0.0; 2 * STEP]) });
        }
        let t = t.elapsed().as_millis();
        assert!((850..1300).contains(&t), "a second took {t} ms");
    }

    #[test]
    #[ignore = "uses the speakers"]
    fn speakers_keep_time() {
        second(false);
    }

    #[test]
    #[ignore = "uses the microphone"]
    fn a_microphone_keeps_time() {
        second(true);
    }
}
