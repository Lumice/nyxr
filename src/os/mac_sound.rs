//! The sound output of the selected ScreenCaptureKit stream. Only the sound
//! worker can turn it on, after the picture is live and the call allows it.
use super::loopback::{deadline, Packets, PERIOD};
use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_core_audio_types::*;
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer};
use std::ptr::NonNull;
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Mutex,
};
use std::time::{Duration, Instant};

pub fn can_share_sound() -> bool {
    objc2::available!(macos = 13.0)
}

/// SAFETY: config is a new SCStreamConfiguration. A rejected setting must
/// never turn into an unrestricted stream.
pub(super) unsafe fn enable(config: &AnyObject) -> bool {
    if !can_share_sound() {
        return false;
    }
    let _: () = msg_send![config, setExcludesCurrentProcessAudio: true];
    let exclude: bool = msg_send![config, excludesCurrentProcessAudio];
    if !exclude {
        return false;
    }
    let _: () = msg_send![config, setChannelCount: 2isize];
    let _: () = msg_send![config, setSampleRate: 48000isize];
    let _: () = msg_send![config, setCapturesAudio: true];
    let captures: bool = msg_send![config, capturesAudio];
    captures && msg_send![config, excludesCurrentProcessAudio]
}

#[derive(Default)]
pub struct ScreenAudio(Mutex<State>);

#[derive(Default)]
struct State {
    wanted: bool,
    failed: bool,
    packets: Packets,
    received: bool,
}

impl ScreenAudio {
    pub(super) fn wanted(&self) -> bool {
        let s = self.0.lock().unwrap();
        s.wanted && !s.failed
    }

    pub(super) fn fail(&self) {
        self.0.lock().unwrap().failed = true;
    }

    pub(super) fn receive(&self, sample: &CMSampleBuffer) {
        let mut s = self.0.lock().unwrap();
        if s.wanted && !s.failed {
            if copy(sample, &mut s.packets).is_some() {
                s.received = true;
            } else {
                s.failed = true;
            }
        }
    }

    pub fn run(
        &self,
        stop: &AtomicBool,
        mut take: impl FnMut(&[f32; 1920]) -> Result<(), String>,
    ) -> Result<(), String> {
        self.0.lock().unwrap().wanted = true;
        let began = Instant::now();
        let mut due = began + PERIOD;
        let result = loop {
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            if stop.load(Relaxed) {
                break Ok(());
            }
            let mut s = self.0.lock().unwrap();
            if s.failed || !s.received && began.elapsed() > Duration::from_secs(5) {
                break Err("macOS couldn't share sound. The picture is still on.".into());
            }
            if s.received {
                let block = s.packets.block();
                drop(s);
                if let Err(e) = take(&block) {
                    break Err(e);
                }
            }
            due = deadline(due, Instant::now());
        };
        self.0.lock().unwrap().wanted = false;
        result
    }
}

// AudioBufferList ends in a variable number of buffers. ScreenCaptureKit
// normally gives separate left and right channels. Accept packed floats too.
#[repr(C)]
struct Stereo {
    count: u32,
    buffers: [AudioBuffer; 2],
}

fn copy(sample: &CMSampleBuffer, packets: &mut Packets) -> Option<()> {
    // SAFETY: this is a live SCStreamOutputTypeAudio sample. Keep the format
    // alive while reading its description. Core Media copies into our storage.
    unsafe {
        let desc = sample.format_description()?;
        let f = CMAudioFormatDescriptionGetStreamBasicDescription(&desc).as_ref()?;
        let planar = f.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0;
        let bytes = if planar { 4 } else { 8 };
        if f.mFormatID != kAudioFormatLinearPCM
            || f.mSampleRate != 48000.
            || f.mChannelsPerFrame != 2
            || f.mFormatFlags & (kAudioFormatFlagIsFloat | kAudioFormatFlagIsBigEndian) != kAudioFormatFlagIsFloat
            || f.mBitsPerChannel != 32
            || f.mBytesPerFrame != bytes
        {
            return None;
        }
        let n = usize::try_from(sample.num_samples()).ok()?;
        if !(1..=4096).contains(&n) {
            return None;
        }
        let mut data = [0f32; 8192];
        let mut list = Stereo {
            count: if planar { 2 } else { 1 },
            buffers: [0, n].map(|i| AudioBuffer {
                mNumberChannels: if planar { 1 } else { 2 },
                mDataByteSize: n as u32 * bytes,
                mData: data.as_mut_ptr().add(i).cast(),
            }),
        };
        if sample.copy_pcm_data_into_audio_buffer_list(0, n as i32, NonNull::from(&mut list).cast()) != 0 {
            return None;
        }
        if planar {
            let mut stereo = [0.; 8192];
            for i in 0..n {
                stereo[2 * i] = data[i];
                stereo[2 * i + 1] = data[i + n];
            }
            packets.push(None, n, Some(&stereo[..2 * n]), false);
        } else {
            packets.push(None, n, Some(&data[..2 * n]), false);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn core_media_stereo_reaches_opus_in_left_right_order() {
        use objc2_core_foundation::CFRetained;
        use objc2_core_media::CMAudioFormatDescriptionCreate;
        use std::ptr::{null, null_mut};

        for planar in [false, true] {
            let bytes = if planar { 4 } else { 8 };
            let format = AudioStreamBasicDescription {
                mSampleRate: 48000.,
                mFormatID: kAudioFormatLinearPCM,
                mFormatFlags: kAudioFormatFlagIsFloat
                    | kAudioFormatFlagIsPacked
                    | if planar { kAudioFormatFlagIsNonInterleaved } else { 0 },
                mBytesPerPacket: bytes,
                mFramesPerPacket: 1,
                mBytesPerFrame: bytes,
                mChannelsPerFrame: 2,
                mBitsPerChannel: 32,
                mReserved: 0,
            };
            let mut data = if planar { [1f32, 2., -1., -2.] } else { [1f32, -1., 2., -2.] };
            let mut list = Stereo {
                count: if planar { 2 } else { 1 },
                buffers: [0, 2].map(|i| AudioBuffer {
                    mNumberChannels: if planar { 1 } else { 2 },
                    mDataByteSize: 2 * bytes,
                    mData: data[i..].as_mut_ptr().cast(),
                }),
            };
            // SAFETY: two frames in the declared format, copied before data goes away.
            unsafe {
                let mut desc = null();
                assert_eq!(
                    CMAudioFormatDescriptionCreate(
                        None,
                        NonNull::from(&format),
                        0,
                        null(),
                        0,
                        null(),
                        None,
                        NonNull::from(&mut desc)
                    ),
                    0
                );
                let desc = CFRetained::from_raw(NonNull::new(desc.cast_mut()).unwrap());
                let mut raw = null_mut();
                assert_eq!(
                    CMSampleBuffer::create(
                        None,
                        None,
                        false,
                        None,
                        null_mut(),
                        Some(&desc),
                        2,
                        0,
                        null(),
                        0,
                        null(),
                        NonNull::from(&mut raw)
                    ),
                    0
                );
                let sample = CFRetained::from_raw(NonNull::new(raw).unwrap());
                assert_eq!(
                    sample.set_data_buffer_from_audio_buffer_list(None, None, 0, NonNull::from(&mut list).cast()),
                    0
                );
                assert_eq!(sample.set_data_ready(), 0);
                let mut packets = Packets::default();
                copy(&sample, &mut packets).unwrap();
                assert_eq!(packets.block()[..6], [1., -1., 2., -2., 0., 0.]);
            }
        }
    }

    #[test]
    fn only_a_live_listener_requests_audio_and_errors_stop_it() {
        let audio = ScreenAudio::default();
        assert!(!audio.wanted());
        let stop = AtomicBool::new(false);
        {
            let mut state = audio.0.lock().unwrap();
            state.packets.push(None, 960, Some(&[0.5; 1920]), false);
            state.received = true;
        }
        let mut sent = 0;
        let result = audio.run(&stop, |block| {
            assert!(audio.wanted());
            assert_eq!(block, &[0.5; 1920]);
            sent += 1;
            audio.fail();
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(sent, 1);
        assert!(!audio.wanted());
    }
}
