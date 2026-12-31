//! Android asks for damage when the buffer is locked. Keep the last picture in
//! nyxr's colour order, and copy just the rectangle the system gives back.
use super::{app, ask, tell, Ask, Told};
use crate::app::App;
use crate::canvas::Rect;
use jni::{objects::JClass, EnvUnowned};
use winit::platform::android::activity::ndk::{hardware_buffer_format::HardwareBufferFormat, native_window};

#[derive(Default)]
pub struct Display {
    pub left: i32,
    pub right: i32,
    pub font: f32,
    pub waiting: bool,
    pixels: Vec<u32>,
    size: (i32, i32),
}

impl Display {
    pub fn resize(&self, a: &mut App, w: i32, h: i32, density: f32) {
        let width = (w - self.left - self.right).max(1);
        // Keep room for the controls even with large system type.
        let font = self.font.max(1.).min((width as f32 / density / 320.).clamp(1., 1.5));
        a.resize(width, h, density * font);
    }

    pub fn schedule(&mut self) {
        if !self.waiting {
            self.waiting = true;
            ask(Ask::Frame, &[], 0, 0, 0);
        }
    }

    pub fn draw(&mut self, a: &mut App) {
        let Some(win) = app().native_window() else { return };
        let (w, h) = a.whole();
        let top = a.band.h;
        if w <= 0 || h <= 0 || a.size.1 <= 0 || top < 0 {
            return;
        }
        let full = Rect::new(0, 0, w, h);
        let fresh = self.size != (w, h);
        if fresh {
            // Let the surface follow rotation and split-screen resizing.
            if win.set_buffers_geometry(0, 0, Some(HardwareBufferFormat::R8G8B8X8_UNORM)).is_err() {
                return;
            }
            self.pixels.resize((w * h) as usize, 0);
            self.size = (w, h);
            a.all();
        }
        let clip = a.motion.damage(a.dirty).down(top).intersect(&full);
        if clip.empty() {
            a.dirty = Rect::default();
            return;
        }
        let width = self.left + w + self.right;
        let mut r = if clip == full {
            native_window::Rect { left: 0, top: 0, right: width, bottom: h }
        } else {
            native_window::Rect {
                left: clip.x + self.left,
                top: clip.y,
                right: clip.right() + self.left,
                bottom: clip.bottom(),
            }
        };
        a.dirty = Rect::default();
        a.motion.kept = !fresh;
        a.paint_whole(&mut self.pixels, w, clip);
        let Ok(mut buf) = win.lock(Some(&mut r)) else {
            a.all();
            return;
        };
        if buf.width() != width as usize
            || buf.height() != h as usize
            || !matches!(buf.format(), HardwareBufferFormat::R8G8B8X8_UNORM | HardwareBufferFormat::R8G8B8A8_UNORM)
        {
            self.size = (0, 0);
            a.all();
            return;
        }
        let Some(rows) = buf.lines() else { return };
        let left = r.left.clamp(0, width);
        let right = r.right.clamp(left, width);
        let start = left.max(self.left).min(right);
        let end = right.min(self.left + w).max(start);
        let edge = rgba(a.theme.colors.bg);
        for (y, row) in rows.enumerate().take(r.bottom.max(0) as usize).skip(r.top.max(0) as usize) {
            let at = y * w as usize;
            let out = &mut row[(left * 4) as usize..(right * 4) as usize];
            let (cells, _) = out.as_chunks_mut::<4>();
            let (before, cells) = cells.split_at_mut((start - left) as usize);
            let (cells, after) = cells.split_at_mut((end - start) as usize);
            before.fill(edge);
            after.fill(edge);
            if start < end {
                let src = &self.pixels[at + (start - self.left) as usize..at + (end - self.left) as usize];
                for (dest, p) in cells.iter_mut().zip(src) {
                    *dest = rgba(*p);
                }
            }
        }
    }
}

fn rgba(pixel: u32) -> [std::mem::MaybeUninit<u8>; 4] {
    let [b, g, r, _] = pixel.to_le_bytes();
    [r, g, b, 255].map(std::mem::MaybeUninit::new)
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Look_frame(_: EnvUnowned<'_>, _: JClass<'_>) {
    tell(Told::Frame);
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Look_edges(
    _: EnvUnowned<'_>,
    _: JClass<'_>,
    left: i32,
    right: i32,
    font: f32,
) {
    tell(Told::Edges(left, right, font));
}

pub fn select_text(s: &str, dark: bool) {
    ask(Ask::Select, s.as_bytes(), dark as i32, 0, 0);
}

pub fn refresh_insets() {
    ask(Ask::System, &[], 1, 0, 0);
}

pub fn haptic() {
    ask(Ask::Haptic, &[], 0, 0, 0);
}
