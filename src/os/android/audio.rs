//! AAudio, in blocking mode on the two sound threads.
use super::{ask, tell, Ask, Told};
use jni::{objects::JClass, EnvUnowned};
use ndk_sys::*;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

static FOCUS: AtomicBool = AtomicBool::new(true);
static ROUTE: AtomicI32 = AtomicI32::new(0);

pub fn has_focus() -> bool {
    FOCUS.load(Relaxed)
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Routes_focus(_: EnvUnowned, _: JClass, have: jni::sys::jboolean) {
    FOCUS.store(have, Relaxed);
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Routes_changed(_: EnvUnowned, _: JClass, id: i32) {
    ROUTE.store(id, Relaxed);
    tell(Told::Routes);
}

pub fn route() -> Option<String> {
    let id = ROUTE.load(Relaxed);
    Some(if id == 0 { String::new() } else { id.to_string() })
}

pub fn select(id: &str) {
    ask(Ask::Select, &[], id.parse().unwrap_or_default(), 0, 0);
}

pub fn devices() -> Vec<crate::calls::Device> {
    let data = ask(Ask::Devices, &[], 0, 0, 0).unwrap_or_default();
    String::from_utf8_lossy(&data)
        .lines()
        .filter_map(|line| {
            let (id, name) = line.split_once(' ')?;
            Some(crate::calls::Device { id: id.into(), name: name.into(), mic: false })
        })
        .collect()
}

static CALL: AtomicBool = AtomicBool::new(false);

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_CallService_action(_: EnvUnowned, _: JClass, id: i32, what: i32) {
    tell(Told::Call(id, what));
}

#[derive(Default)]
pub struct Calls {
    chan: u64,
    muted: bool,
    private: bool,
    live: i32,
    accept: Option<(super::Notice, std::time::Instant)>,
}

impl Calls {
    pub fn update(&mut self, a: &mut crate::app::App) {
        if let Some((n, until)) = self.accept {
            if std::time::Instant::now() >= until {
                self.accept = None;
            } else if a.ours(&n) && a.d.channels.contains_key(&n.chan) {
                self.accept = None;
                a.join(n.chan);
            }
        }
        let v = &a.voice;
        let chan = v.call.as_ref().map_or(0, |c| c.chan);
        let muted = v.muted || v.deaf;
        if chan != self.chan || chan != 0 && (muted != self.muted || a.cfg.streamer != self.private) {
            self.chan = chan;
            self.muted = muted;
            self.private = a.cfg.streamer;
            self.live += 1;
            if chan != 0 && !CALL.load(Relaxed) {
                FOCUS.store(false, Relaxed);
            }
            CALL.store(chan != 0, Relaxed);
            let name = if a.cfg.streamer || chan == 0 { "nyxr".into() } else { a.d.chan_name(chan) };
            ask(Ask::Call, name.as_bytes(), if chan != 0 { self.live } else { 0 }, muted as i32, 0);
        }
    }

    pub fn action(&mut self, a: &mut crate::app::App, id: i32, what: i32) {
        if matches!(what, 3 | 4) {
            let Some(n) = super::ringing(id) else { return };
            if a.ours(&n) {
                if !a.voice.ring.as_ref().is_some_and(|r| r.0 == n.chan && std::time::Instant::now() < r.1) {
                    return;
                }
                if what == 3 {
                    a.clicked_notice(n);
                    a.join(n.chan);
                } else {
                    a.ignore();
                }
            } else if a.beside_call(&n, what == 4) && what == 3 {
                a.clicked_notice(n);
                self.accept = Some((n, std::time::Instant::now() + std::time::Duration::from_secs(15)));
            }
            super::end_ring(n.server, n.account, n.chan);
        } else if id == self.live && a.voice.call.as_ref().is_some_and(|c| c.chan == self.chan) {
            match what {
                1 => a.hush_self(false),
                2 => a.leave(),
                _ => {}
            }
        }
    }
}

/// Join muted while the system asks. A late answer mustn't unmute another call.
pub fn microphone(no: u64) -> bool {
    ask(Ask::Microphone, no.to_string().as_bytes(), 0, 0, 0).is_some()
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Calls_answer(_: EnvUnowned, _: JClass, no: i64, yes: jni::sys::jboolean) {
    tell(Told::Microphone(no as u64, yes));
}

pub struct Sound {
    stream: *mut AAudioStream,
    mic: bool,
}

impl Sound {
    pub fn open(mic: bool, _: &str) -> Result<Self, String> {
        let mut b = null_mut();
        let mut stream = null_mut();
        // SAFETY: sole owner of the builder and then of the stream. No callbacks.
        unsafe {
            if AAudio_createStreamBuilder(&mut b) != 0 {
                return Err("Can't set up sound.".into());
            }
            AAudioStreamBuilder_setSampleRate(b, 48000);
            AAudioStreamBuilder_setChannelCount(b, if mic { 1 } else { 2 });
            AAudioStreamBuilder_setFormat(b, AAUDIO_FORMAT_PCM_FLOAT);
            if mic {
                AAudioStreamBuilder_setDirection(b, AAUDIO_DIRECTION_INPUT as i32);
                AAudioStreamBuilder_setInputPreset(b, AAUDIO_INPUT_PRESET_VOICE_COMMUNICATION as i32);
            } else if CALL.load(Relaxed) {
                AAudioStreamBuilder_setUsage(b, AAUDIO_USAGE_VOICE_COMMUNICATION as i32);
                AAudioStreamBuilder_setContentType(b, AAUDIO_CONTENT_TYPE_SPEECH as i32);
            }
            let err = AAudioStreamBuilder_openStream(b, &mut stream);
            AAudioStreamBuilder_delete(b);
            if err != 0 {
                return Err(format!("Can't open sound ({err})."));
            }
            let sound = Sound { stream, mic };
            if !mic {
                let burst = AAudioStream_getFramesPerBurst(stream);
                AAudioStream_setBufferSizeInFrames(stream, (2 * burst).max(960));
            }
            if AAudioStream_requestStart(stream) != 0 {
                return Err("Can't start sound.".into());
            }
            Ok(sound)
        }
    }

    pub fn read(&mut self, mut out: &mut [f32]) -> bool {
        assert!(self.mic);
        while !out.is_empty() {
            // SAFETY: mono floats. A timeout or disconnect lets the worker reopen the default device.
            let n = unsafe { AAudioStream_read(self.stream, out.as_mut_ptr().cast(), out.len() as i32, 500_000_000) };
            if n <= 0 {
                return false;
            }
            out = &mut out[n as usize..];
        }
        true
    }

    pub fn write(&mut self, mut samples: &[f32]) -> bool {
        assert!(!self.mic && samples.len().is_multiple_of(2));
        while !samples.is_empty() {
            let frames = (samples.len() / 2) as i32;
            // SAFETY: two floats per frame, and the write is synchronous.
            let n = unsafe { AAudioStream_write(self.stream, samples.as_ptr().cast(), frames, 500_000_000) };
            if n <= 0 {
                return false;
            }
            samples = &samples[2 * n as usize..];
        }
        true
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        // SAFETY: opened here and no other thread uses it.
        unsafe { AAudioStream_close(self.stream) };
    }
}
