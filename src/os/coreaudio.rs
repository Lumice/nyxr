//! The microphone and the speakers on a Mac: CoreAudio, which calls us from a
//! thread of its own.

use super::mac::{ask_for_microphone, device_rate, device_uid};
use super::rate::Rate;
use crate::calls::Device;
use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::macos_helpers::{
    audio_unit_from_device_id_uninitialized, get_audio_device_ids, get_audio_device_supports_scope,
    get_default_device_id, get_device_name,
};
use coreaudio::audio_unit::render_callback::{self, data};
use coreaudio::audio_unit::{AudioUnit, Element, SampleFormat, Scope, StreamFormat};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

type Res<T> = Result<T, String>;

/// How often to see whether the device is still the right one, and how long a
/// silent one may take.
const LOOK: Duration = Duration::from_secs(1);

/// One producer and one consumer trading samples without a lock in CoreAudio's thread.
struct Ring {
    data: Box<[UnsafeCell<f32>]>,
    read: AtomicUsize,
    write: AtomicUsize,
}

// SAFETY: one thread only writes and one only reads, and atomics keep their slots apart.
unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

impl Ring {
    fn new(capacity: usize) -> Ring {
        Ring {
            data: (0..capacity).map(|_| UnsafeCell::new(0.0)).collect(),
            read: AtomicUsize::new(0),
            write: AtomicUsize::new(0),
        }
    }

    fn capacity(&self) -> usize {
        self.data.len()
    }

    /// Copies as much as there is room for. Returns how much that was.
    fn write(&self, input: &[f32]) -> usize {
        let mut written = 0;
        let mut w = self.write.load(Ordering::Relaxed);
        let r = self.read.load(Ordering::Acquire);
        while written < input.len() && w - r < self.capacity() {
            // SAFETY: the only writer owns this position until `write` is published.
            unsafe { *self.data[w % self.capacity()].get() = input[written] };
            w += 1;
            written += 1;
        }
        if written != 0 {
            self.write.store(w, Ordering::Release);
        }
        written
    }

    /// Copies as much as there is. Returns how much that was.
    fn read(&self, out: &mut [f32]) -> usize {
        let mut taken = 0;
        let w = self.write.load(Ordering::Acquire);
        let mut r = self.read.load(Ordering::Relaxed);
        while taken < out.len() && r < w {
            // SAFETY: publishing `write` happened before this read, and the only reader owns the position now.
            out[taken] = unsafe { *self.data[r % self.capacity()].get() };
            r += 1;
            taken += 1;
        }
        if taken != 0 {
            self.read.store(r, Ordering::Release);
        }
        taken
    }
}

/// The sound devices there are. One that does both is there twice.
pub fn devices() -> Vec<Device> {
    let mut v = vec![];
    for id in get_audio_device_ids().unwrap_or_default() {
        for (mic, scope) in [(true, Scope::Input), (false, Scope::Output)] {
            if get_audio_device_supports_scope(id, scope).unwrap_or(false) {
                if let (Ok(name), Some(id)) = (get_device_name(id), device_uid(id)) {
                    v.push(Device { mic, id, name });
                }
            }
        }
    }
    v
}

/// A stream from the microphone or to the speakers, behind a blocking shape.
/// It has to be used by the thread that opened it, which CoreAudio wakes.
pub struct Sound {
    mic: bool,
    device: String,
    stream: Stream,
    looked: Instant,
    /// What the microphone recorded and nobody has read yet, at 48 kHz.
    ready: Vec<f32>,
}

struct Stream {
    ring: Arc<Ring>,
    id: u32,
    /// The rate the device ran at when we opened it.
    hz: Option<f64>,
    /// Only when the microphone doesn't run at 48 kHz.
    rate: Option<Rate>,
    _unit: AudioUnit,
}

fn find(mic: bool, device: &str) -> Option<u32> {
    let id = if device.is_empty() {
        get_default_device_id(mic)
    } else {
        let ids = get_audio_device_ids().unwrap_or_default();
        ids.into_iter().find(|&id| device_uid(id).as_deref() == Some(device))
    };
    id.filter(|id| *id != 0)
}

impl Stream {
    fn open(mic: bool, device: &str) -> Res<Stream> {
        let what = if mic { "microphone" } else { "speakers" };
        let id = find(mic, device).ok_or_else(|| format!("could not open the {what}: not found"))?;
        let why = |e: coreaudio::Error| format!("could not open the {what}: {e}");
        let mut unit = audio_unit_from_device_id_uninitialized(id, mic).map_err(why)?;
        let hz = device_rate(id);
        // CoreAudio converts what we play, but a microphone only gives its own rate.
        let hardware = unit.stream_format(Scope::Input, Element::Input).map(|f| f.sample_rate);
        let sample_rate = if mic { hardware.ok().filter(|r| *r > 0.0).or(hz).unwrap_or(48000.0) } else { 48000.0 };
        let channels = if mic { 1 } else { 2 };
        let format = StreamFormat {
            sample_rate,
            sample_format: SampleFormat::F32,
            flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
            channels,
        };
        let (scope, element) = if mic { (Scope::Output, Element::Input) } else { (Scope::Input, Element::Output) };
        unit.set_stream_format(format, scope, element).map_err(why)?;

        // Playback adds no more latency than PulseAudio's 40 ms target, unless the
        // device takes more than that at once. Capture can breathe longer because
        // the reader throws nothing away unless it is behind.
        let frames = if mic {
            sample_rate as usize / 5
        } else {
            let id = objc2_core_audio::kAudioDevicePropertyBufferFrameSize;
            let at_once: u32 = unit.get_property(id, Scope::Global, Element::Output).unwrap_or(512);
            (48 * 40).max((2.0 * at_once as f64 * 48000.0 / hz.unwrap_or(48000.0)) as usize)
        };
        let ring = Arc::new(Ring::new(frames * channels as usize));
        let shared = ring.clone();
        let wake = thread::current();
        type Args = render_callback::Args<data::Interleaved<f32>>;
        if mic {
            unit.set_input_callback(move |args: Args| {
                if shared.write(args.data.buffer) != 0 {
                    wake.unpark();
                }
                Ok(())
            })
            .map_err(why)?;
        } else {
            unit.set_render_callback(move |args: Args| {
                let got = shared.read(args.data.buffer);
                args.data.buffer[got..].fill(0.0);
                if got != 0 {
                    wake.unpark();
                }
                Ok(())
            })
            .map_err(why)?;
        }
        unit.initialize().map_err(why)?;
        unit.start().map_err(why)?;
        let rate = (sample_rate != 48000.0).then(|| Rate::new(sample_rate));
        Ok(Stream { ring, id, hz, rate, _unit: unit })
    }
}

impl Sound {
    /// An empty `device` is the one the system would pick.
    pub fn open(mic: bool, device: &str) -> Res<Sound> {
        if mic {
            ask_for_microphone()?;
        }
        let stream = Stream::open(mic, device)?;
        Ok(Sound { mic, device: device.into(), stream, looked: Instant::now(), ready: vec![] })
    }

    /// Follows the system to another device, and a device to another rate, as
    /// headphones do when their microphone starts. False when there is none.
    fn follow(&mut self) -> bool {
        if self.looked.elapsed() < LOOK {
            return true;
        }
        self.looked = Instant::now();
        let Some(id) = find(self.mic, &self.device) else { return false };
        if id == self.stream.id && device_rate(id) == self.stream.hz {
            return true;
        }
        match Stream::open(self.mic, &self.device) {
            Ok(s) => {
                self.stream = s;
                true
            }
            Err(_) => false,
        }
    }

    /// Waits until `out` is full.
    pub fn read(&mut self, out: &mut [f32]) -> bool {
        let mut heard = Instant::now();
        while self.ready.len() < out.len() {
            if !self.follow() {
                return false;
            }
            let mut some = [0.0; 480];
            let n = self.stream.ring.read(&mut some);
            if n == 0 {
                // A disconnected device may never call us again. Let the worker retry.
                let Some(left) = (2 * LOOK).checked_sub(heard.elapsed()) else { return false };
                thread::park_timeout(left.min(LOOK));
                continue;
            }
            heard = Instant::now();
            match &mut self.stream.rate {
                Some(r) => r.run(&some[..n], &mut self.ready),
                None => self.ready.extend_from_slice(&some[..n]),
            }
        }
        out.copy_from_slice(&self.ready[..out.len()]);
        self.ready.drain(..out.len());
        true
    }

    /// Waits until there is room for `sound`.
    pub fn write(&mut self, sound: &[f32]) -> bool {
        let mut taken = Instant::now();
        let mut at = 0;
        while at < sound.len() {
            if !self.follow() {
                return false;
            }
            let n = self.stream.ring.write(&sound[at..]);
            at += n;
            if n != 0 {
                taken = Instant::now();
            } else {
                // A disconnected device may never call us again. Let the worker retry.
                let Some(left) = (2 * LOOK).checked_sub(taken.elapsed()) else { return false };
                thread::park_timeout(left.min(LOOK));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// True when half a second of `x`, a 1 kHz tone, is whole and at the right pitch.
    fn whole(x: &[f32]) -> bool {
        let loud = (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt();
        // At the wrong pitch or with gaps, a wave doesn't match the one before it.
        let off = x.iter().zip(&x[48..]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        println!("  loudness {loud:.3}, waves differ by {off:.4}");
        (0.25..0.45).contains(&loud) && off < 0.05
    }

    /// Plays a tone and records it again, on a Mac whose sound output leads back
    /// into its input (BlackHole does that). NYXR_LOOP names that device, which
    /// also has to be the system's choice.
    #[test]
    #[ignore = "needs a loopback device"]
    fn a_tone_comes_back_through_the_system() {
        use coreaudio::audio_unit::macos_helpers::set_device_sample_rate;
        use std::sync::atomic::AtomicBool;
        let name = std::env::var("NYXR_LOOP").unwrap_or_default();
        let ids = get_audio_device_ids().unwrap();
        let id = ids.into_iter().find(|id| get_device_name(*id).is_ok_and(|n| n == name)).expect("no such device");
        set_device_sample_rate(id, 48000.0).unwrap();
        for device in [device_uid(id).unwrap(), String::new()] {
            let over = Arc::new(AtomicBool::new(false));
            let (stop, out) = (over.clone(), device.clone());
            let player = thread::spawn(move || {
                let mut p = Sound::open(false, &out).unwrap();
                let mut step = 0;
                while !stop.load(Ordering::Relaxed) {
                    let at = |i| (step * 480 + i / 2) % 48;
                    let tone = |i| (at(i) as f32 / 48.0 * std::f32::consts::TAU).sin() * 0.5;
                    assert!(p.write(&(0..960).map(tone).collect::<Vec<f32>>()), "the speakers stopped");
                    step += 1;
                }
            });
            let mut mic = Sound::open(true, &device).unwrap();
            // Changing the rate under a running call is what headphones do.
            for hz in [48000.0, 44100.0, 96000.0] {
                set_device_sample_rate(id, hz).unwrap();
                println!("{device:?} at {hz}");
                let mut heard = vec![0.0; 24000];
                let mut good = false;
                // The change takes a moment, and a busy machine may miss a beat.
                for _ in 0..16 {
                    assert!(heard.as_chunks_mut::<480>().0.iter_mut().all(|s| mic.read(s)), "the microphone stopped");
                    good = whole(&heard) && mic.stream.hz == Some(hz);
                    if good {
                        break;
                    }
                }
                assert!(good, "no whole tone at {hz}");
            }
            over.store(true, Ordering::Relaxed);
            player.join().unwrap();
            set_device_sample_rate(id, 48000.0).unwrap();
        }
    }
}
