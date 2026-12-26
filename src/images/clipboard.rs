//! Copy the full picture behind the preview. Only one decode can be in flight.
use super::{browse, honest, still};
use crate::app::App;
use crate::model::Attachment;
use crate::net::{spawn, Ev};
use crate::upload::Source;
use image::{ImageDecoder, ImageFormat};
use std::io::Cursor;
use std::sync::Mutex;

impl Attachment {
    pub fn copyable(&self, revealed: bool) -> bool {
        browse::visible(self, revealed)
    }
}

/// Keep alpha and the original size, including for a picture opened zoomed in.
/// Animated files contribute their first frame.
fn png(bytes: &[u8]) -> Option<Vec<u8>> {
    let kind = image::guess_format(bytes).ok()?;
    let moves = match kind {
        ImageFormat::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
            let (w, h) = d.dimensions();
            if !honest(bytes, u64::from(w) * u64::from(h)) {
                return None;
            }
            d.has_animation()
        }
        ImageFormat::Gif => true,
        ImageFormat::Jpeg | ImageFormat::Png => false,
        _ => return None,
    };
    still(bytes, kind, moves, 16 << 20, |im| {
        let mut out = Cursor::new(Vec::new());
        im.write_to(&mut out, ImageFormat::Png).ok()?;
        Some(out.into_inner())
    })
}

impl App {
    pub fn copy_picture(&mut self, url: String) {
        let local = url.strip_prefix("waiting:").and_then(|id| id.parse::<u64>().ok());
        let file = local.and_then(|id| self.files.iter().find(|f| f.id == id)).and_then(|f| match &f.data {
            Source::Memory(b) => Some(b.clone()),
            _ => None,
        });
        if file.is_none() && !crate::web(&url) {
            return self.say("This picture isn't available.");
        }
        self.say("Copying picture");
        self.net.side(move |h| {
            static ONE: Mutex<()> = Mutex::new(());
            let Ok(_one) = ONE.try_lock() else {
                return Some(Ev::Failed("Still copying the previous picture.".into()));
            };
            let bytes = match file {
                Some(b) => Some(b),
                None => h.media_bytes(&url).ok().map(std::sync::Arc::new),
            };
            let data = bytes.and_then(|b| png(&b));
            Some(match data {
                Some(b) => Ev::PictureCopied(b),
                None => Ev::Failed("Couldn't copy this picture. Try saving the original.".into()),
            })
        });
    }

    pub fn picture_ready(&mut self, data: Vec<u8>) {
        if self.headless {
            let (w, h) =
                image::ImageReader::new(Cursor::new(data)).with_guessed_format().unwrap().into_dimensions().unwrap();
            println!("log copied picture: {w} x {h}");
            return self.say("Picture copied.");
        }
        let tx = self.net.tx.clone();
        spawn("copy", move || {
            let message = crate::os::copy_picture(data).err().unwrap_or("Picture copied.");
            tx(Ev::Failed(message.into()));
            crate::give_back_memory();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copying_a_picture_keeps_the_pixels_including_partial_alpha() {
        let pixels = image::RgbaImage::from_vec(2, 1, vec![101, 56, 35, 20, 255, 42, 119, 255]).unwrap();
        let mut bytes = Cursor::new(Vec::new());
        pixels.write_to(&mut bytes, ImageFormat::WebP).unwrap();
        let encoded = png(bytes.get_ref()).unwrap();
        assert_eq!(image::guess_format(&encoded).unwrap(), ImageFormat::Png);
        assert_eq!(image::load_from_memory(&encoded).unwrap().into_rgba8(), pixels);
        assert!(png(b"not an image").is_none());
    }
}
