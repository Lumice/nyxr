//! AVFoundation reads a private resource supplied by nyxr. No file on disk,
//! no URL from a message, and no permission to follow external references.
use super::{
    mac_pixels::Read,
    movie_pixels::{nv12, valid},
    Sample,
};
use crate::{film::Source, voice::Picture};
use dispatch2::DispatchQueue;
use objc2::{
    define_class, msg_send,
    rc::{autoreleasepool, Retained},
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
    AnyThread, DefinedClass,
};
use objc2_av_foundation::*;
use objc2_core_media::{CMFormatDescription, CMSampleBuffer, CMTime, CMTimeRange};
use objc2_core_video::*;
use objc2_foundation::{NSData, NSDictionary, NSNumber, NSString, NSURL};
use std::sync::Mutex;

const URL: &str = "nyxr-film://local/clip.mp4";
const PIXELS: u32 = u32::from_be_bytes(*b"420v");

define_class!(
    #[unsafe(super(NSObject))]
    #[name="NyxrMovieInput"]
    #[ivars=Mutex<Source>]
    struct Input;
    unsafe impl NSObjectProtocol for Input{}
    unsafe impl AVAssetResourceLoaderDelegate for Input{
        #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
        fn load(&self,_:&AVAssetResourceLoader,request:&AVAssetResourceLoadingRequest)->bool{
            // The serial queue supplies exactly the requested span.
            unsafe{self.serve(request).is_ok()}
        }
    }
);

impl Input {
    unsafe fn serve(&self, r: &AVAssetResourceLoadingRequest) -> Result<(), ()> {
        let url = r.request().URL().and_then(|u| u.absoluteString()).ok_or(())?;
        if url.to_string() != URL {
            return Err(());
        }
        let mut source = self.ivars().lock().unwrap();
        let len = source.seek(0, 65536)?;
        if let Some(info) = r.contentInformationRequest() {
            info.setContentType(Some(&NSString::from_str("public.mpeg-4")));
            info.setContentLength(len);
            info.setByteRangeAccessSupported(true);
        }
        if let Some(d) = r.dataRequest() {
            let mut at = source.seek(d.currentOffset(), 0)?;
            let end = if d.requestsAllDataToEndOfResource() {
                len
            } else {
                len.min(d.requestedOffset().saturating_add(d.requestedLength() as i64))
            };
            let mut buf = vec![0; 32768];
            while at < end && !r.isCancelled() {
                let size = buf.len().min((end - at) as usize);
                let n = source.read(&mut buf[..size])?;
                if n == 0 {
                    return Err(());
                }
                d.respondWithData(&NSData::with_bytes(&buf[..n]));
                at += n as i64;
            }
        }
        if !r.isCancelled() {
            r.finishLoading();
        }
        Ok(())
    }
}

unsafe extern "C" {
    static AVFormatIDKey: &'static NSString;
    static AVLinearPCMBitDepthKey: &'static NSString;
    static AVLinearPCMIsFloatKey: &'static NSString;
    static AVLinearPCMIsBigEndianKey: &'static NSString;
    static AVLinearPCMIsNonInterleaved: &'static NSString;
    static AVNumberOfChannelsKey: &'static NSString;
    static AVSampleRateKey: &'static NSString;
}

struct Reading {
    reader: Retained<AVAssetReader>,
    video: Retained<AVAssetReaderTrackOutput>,
    audio: Option<Retained<AVAssetReaderTrackOutput>>,
    frame: Option<Retained<CMSampleBuffer>>,
    samples: Option<Retained<CMSampleBuffer>>,
}
impl Drop for Reading {
    fn drop(&mut self) {
        unsafe { self.reader.cancelReading() }
    }
}
impl Reading {
    unsafe fn start(
        asset: &AVURLAsset,
        video: &AVAssetTrack,
        audio: Option<&AVAssetTrack>,
        ms: i64,
        duration: i64,
    ) -> Result<Self, ()> {
        let reader = AVAssetReader::assetReaderWithAsset_error(asset).map_err(|_| ())?;
        reader.setTimeRange(CMTimeRange::new(CMTime::new(ms, 1000), CMTime::new(duration - ms, 1000)));
        let pixels = NSDictionary::<NSString>::from_slices::<NSString>(
            &[kCVPixelBufferPixelFormatTypeKey.as_ref()],
            &[&NSNumber::new_u32(PIXELS)],
        );
        let add = |track: &AVAssetTrack, options: &NSDictionary<NSString>| {
            let out = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(track, Some(options));
            out.setAlwaysCopiesSampleData(false);
            if !reader.canAddOutput(&out) {
                return Err(());
            }
            reader.addOutput(&out);
            Ok(out)
        };
        let video = add(video, &pixels)?;
        let audio = audio
            .map(|track| {
                let keys = [
                    AVFormatIDKey,
                    AVLinearPCMBitDepthKey,
                    AVLinearPCMIsFloatKey,
                    AVLinearPCMIsBigEndianKey,
                    AVLinearPCMIsNonInterleaved,
                    AVNumberOfChannelsKey,
                    AVSampleRateKey,
                ];
                let values = [u32::from_be_bytes(*b"lpcm"), 32, 1, 0, 0, 2, 48000].map(NSNumber::new_u32);
                let settings = NSDictionary::<NSString>::from_slices(
                    &keys,
                    &values.each_ref().map(|n| -> &objc2::runtime::AnyObject { n }),
                );
                add(track, &settings)
            })
            .transpose()?;
        if !reader.startReading() {
            return Err(());
        }
        Ok(Self { reader, video, audio, frame: None, samples: None })
    }
}

pub struct Movie {
    reading: Option<Reading>,
    video: Retained<AVAssetTrack>,
    audio: Option<Retained<AVAssetTrack>>,
    asset: Retained<AVURLAsset>,
    _input: Retained<Input>,
    turn: u32,
    aspect: f32,
    pub duration: i64,
}

impl Movie {
    pub fn open(mut source: Source) -> Result<Self, ()> {
        let mut h = [0; 8];
        source.exact(&mut h)?;
        source.seek(0, 0)?;
        if !matches!(&h[4..], b"ftyp" | b"moov" | b"mdat" | b"wide") {
            return Err(());
        }
        // SAFETY: the asset and its delegate outlive every reader.
        autoreleasepool(|_| unsafe {
            let url = NSURL::URLWithString(&NSString::from_str(URL)).ok_or(())?;
            let forbid = NSNumber::new_u32(AVAssetReferenceRestrictions::ForbidAll.0 as u32);
            let options = NSDictionary::<NSString>::from_slices(&[AVURLAssetReferenceRestrictionsKey], &[&forbid]);
            let asset = AVURLAsset::initWithURL_options(AVURLAsset::alloc(), &url, Some(&options));
            let input: Retained<Input> = msg_send![super(Input::alloc().set_ivars(Mutex::new(source))), init];
            let queue = DispatchQueue::new("nyxr.movie", None);
            asset.resourceLoader().setDelegate_queue(Some(ProtocolObject::from_ref(&*input)), Some(&queue));
            let tracks = asset.tracks();
            if tracks.len() > 8 {
                return Err(());
            }
            let (mut video, mut audio) = (None, None);
            for t in tracks.to_vec() {
                let kind = t.mediaType();
                let picture = &*kind == AVMediaTypeVideo.ok_or(())?;
                if !picture && &*kind != AVMediaTypeAudio.ok_or(())? {
                    continue;
                }
                let formats = t.formatDescriptions();
                if formats.len() != 1 {
                    return Err(());
                }
                // AVAssetTrack returns CMFormatDescription objects.
                let format = formats.objectAtIndex(0);
                let desc = &*std::ptr::from_ref(&*format).cast::<CMFormatDescription>();
                let code = desc.media_sub_type().to_be_bytes();
                if picture {
                    if !matches!(&code, b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"av01" | b"vp09" | b"vp08")
                        || video.is_some()
                    {
                        return Err(());
                    }
                    video = Some(t);
                } else {
                    if !matches!(&code, b"aac " | b"aach" | b"aacp" | b".mp3" | b"opus" | b"vorb") || audio.is_some() {
                        return Err(());
                    }
                    audio = Some(t);
                }
            }
            let video = video.ok_or(())?;
            let size = video.naturalSize();
            if !valid(size.width as usize, size.height as usize) {
                return Err(());
            }
            let transform = video.preferredTransform();
            let turn =
                ((transform.b.atan2(transform.a) / std::f64::consts::FRAC_PI_2).round() as i32).rem_euclid(4) as u32;
            let ratio = (size.width / size.height) as f32;
            let aspect = if turn % 2 == 1 { ratio.recip() } else { ratio };
            let duration = (asset.duration().seconds() * 1000.).round() as i64;
            if !(1..=86400000).contains(&duration) {
                return Err(());
            }
            let mut m = Self { reading: None, video, audio, asset, _input: input, turn, aspect, duration };
            m.seek(0)?;
            Ok(m)
        })
    }

    pub fn seek(&mut self, ms: i64) -> Result<(), ()> {
        self.reading = None;
        self.reading = Some(autoreleasepool(|_| unsafe {
            Reading::start(&self.asset, &self.video, self.audio.as_deref(), ms, self.duration)
        })?);
        Ok(())
    }

    pub fn next(&mut self, pic: &mut Picture, sound: &mut Vec<f32>) -> Result<Sample, ()> {
        let r = self.reading.as_mut().ok_or(())?;
        // SAFETY: samples stay retained until all referenced bytes have been copied.
        autoreleasepool(|_| unsafe {
            if r.frame.is_none() {
                r.frame = r.video.copyNextSampleBuffer();
            }
            if r.samples.is_none() {
                r.samples = r.audio.as_ref().and_then(|a| a.copyNextSampleBuffer());
            }
            if r.reader.status() == AVAssetReaderStatus::Failed {
                return Err(());
            }
            let stamp = |v: &Retained<CMSampleBuffer>| (v.presentation_time_stamp().seconds() * 1000.).round() as i64;
            let v = r.frame.as_ref().map(stamp);
            if let Some(ms) = r.samples.as_ref().map(stamp).filter(|ms| v.is_none_or(|v| *ms <= v)) {
                let sample = r.samples.take().ok_or(())?;
                let data = sample.data_buffer().ok_or(())?;
                let n = data.data_length();
                if n > 1 << 20 || n % 8 != 0 {
                    return Err(());
                }
                sound.resize(n / 4, 0.);
                let dst = std::ptr::NonNull::new(sound.as_mut_ptr().cast()).ok_or(())?;
                if data.copy_data_bytes(0, n, dst) != 0 {
                    return Err(());
                }
                return Ok(Sample::Sound(ms));
            }
            let Some(frame) = r.frame.take() else { return Ok(Sample::End) };
            let p = frame.image_buffer().ok_or(())?;
            let (w, h) = (CVPixelBufferGetWidth(&p), CVPixelBufferGetHeight(&p));
            if !valid(w, h) || CVPixelBufferGetPixelFormatType(&p) != PIXELS || CVPixelBufferGetPlaneCount(&p) != 2 {
                return Err(());
            }
            let _lock = Read::lock(&p).map_err(|_| ())?;
            let plane = |i| {
                let data = CVPixelBufferGetBaseAddressOfPlane(&p, i);
                let n = CVPixelBufferGetBytesPerRowOfPlane(&p, i);
                let rows = CVPixelBufferGetHeightOfPlane(&p, i);
                if n > 16384 || rows > 1920 || data.is_null() {
                    return Err(());
                }
                Ok((std::slice::from_raw_parts(data.cast::<u8>(), n * rows), n))
            };
            nv12(pic, (w, h), plane(0)?, plane(1)?, self.turn).ok_or(())?;
            Ok(Sample::Video(stamp(&frame), self.aspect))
        })
    }
}
