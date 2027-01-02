use super::{CallSign, State};
use image::imageops::{resize, FilterType};
use tiny_skia::{FillRule, IntSize, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

const DARK: [u8; 3] = [16, 12, 24];
const LIGHT: [u8; 3] = [250, 247, 255];
const BADGE: [u8; 3] = [40, 35, 54];

/// Both D-Bus and Windows want premultiplied pixels, in different byte orders.
pub(super) fn pixels(s: State, size: u32) -> Option<Vec<u32>> {
    let icon = include_bytes!("../../../assets/nyxr.ico");
    let entry = icon[6..]
        .as_chunks::<16>()
        .0
        .iter()
        .take(icon[4] as usize)
        .filter(|e| u32::from(e[0]) >= size && e[0] == e[1])
        .min_by_key(|e| e[0])?;
    let len = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
    let at = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
    let mut rgba = image::load_from_memory(icon.get(at..at + len)?).ok()?.into_rgba8();
    for p in rgba.pixels_mut() {
        let [r, g, b, a] = p.0;
        let part = |c: u8| (u32::from(c) * u32::from(a) / 255) as u8;
        p.0 = [part(r), part(g), part(b), a];
    }
    if rgba.dimensions() != (size, size) {
        rgba = resize(&rgba, size, size, FilterType::Triangle);
    }
    let scale = size as f32 / 32.0;
    if s.unread {
        let [_, r, g, b] = s.color.to_be_bytes();
        for (x, y, p) in rgba.enumerate_pixels_mut() {
            let r2 = ((x as f32 + 0.5) / scale - 24.5).powi(2) + ((y as f32 + 0.5) / scale - 8.5).powi(2);
            if r2 <= 49.0 {
                let [r, g, b] = if r2 < 36.0 { [r, g, b] } else { DARK };
                p.0 = [r, g, b, 255];
            }
        }
    }
    let mut icon = Pixmap::from_vec(rgba.into_raw(), IntSize::from_wh(size, size)?)?;
    if let Some(sign) = s.call_sign() {
        badge(&mut icon, size, sign)?;
    }
    Some(icon.pixels().iter().map(|p| u32::from_be_bytes([p.alpha(), p.red(), p.green(), p.blue()])).collect())
}

// Snap the badge to whole pixels and keep it in the bottom half, below the dot.
fn badge(icon: &mut Pixmap, size: u32, sign: CallSign) -> Option<()> {
    let width = (size * 7 + 6) / 12;
    let top = size / 2;
    let at = Transform::from_row(
        width as f32 / 16.0,
        0.0,
        0.0,
        (size - top) as f32 / 16.0,
        (size - width) as f32,
        top as f32,
    );
    let rim = PathBuilder::from_circle(8.0, 8.0, 7.8)?;
    let fill = PathBuilder::from_circle(8.0, 8.0, 6.4)?;
    icon.fill_path(&rim, &paint(DARK), FillRule::Winding, at, None);
    icon.fill_path(&fill, &paint(BADGE), FillRule::Winding, at, None);
    match sign {
        CallSign::Waveform => waveform(icon, at),
        CallSign::Muted => mic_off(icon, at),
        CallSign::Deafened => headphones_off(icon, at),
    }
    Some(())
}

fn paint([r, g, b]: [u8; 3]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, 255);
    paint
}

fn stroke(icon: &mut Pixmap, path: PathBuilder, color: [u8; 3], width: f32, at: Transform) {
    if let Some(path) = path.finish() {
        let pen = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
        icon.stroke_path(&path, &paint(color), &pen, at, None);
    }
}

fn waveform(icon: &mut Pixmap, at: Transform) {
    let mut p = PathBuilder::new();
    p.move_to(4.4, 7.0);
    p.line_to(4.4, 9.0);
    p.move_to(8.0, 4.0);
    p.line_to(8.0, 12.0);
    p.move_to(11.6, 6.0);
    p.line_to(11.6, 10.0);
    stroke(icon, p, LIGHT, 1.9, at);
}

fn headphones_off(icon: &mut Pixmap, at: Transform) {
    let mut p = PathBuilder::new();
    p.move_to(3.9, 9.4);
    p.line_to(3.9, 7.9);
    p.cubic_to(3.9, 2.5, 12.1, 2.5, 12.1, 7.9);
    p.line_to(12.1, 9.4);
    stroke(icon, p, LIGHT, 1.8, at);

    let mut p = PathBuilder::new();
    p.move_to(4.5, 9.2);
    p.line_to(4.5, 11.1);
    p.move_to(11.5, 9.2);
    p.line_to(11.5, 11.1);
    stroke(icon, p, LIGHT, 2.7, at);
    slash(icon, at);
}

fn mic_off(icon: &mut Pixmap, at: Transform) {
    let mut p = PathBuilder::new();
    p.move_to(8.0, 4.2);
    p.line_to(8.0, 7.8);
    stroke(icon, p, LIGHT, 3.5, at);

    let mut p = PathBuilder::new();
    p.move_to(4.5, 7.8);
    p.cubic_to(4.5, 12.2, 11.5, 12.2, 11.5, 7.8);
    p.move_to(8.0, 11.0);
    p.line_to(8.0, 12.3);
    p.move_to(5.9, 12.3);
    p.line_to(10.1, 12.3);
    stroke(icon, p, LIGHT, 1.55, at);
    slash(icon, at);
}

fn slash(icon: &mut Pixmap, at: Transform) {
    let mut slash = PathBuilder::new();
    slash.move_to(3.8, 3.9);
    slash.line_to(12.2, 12.3);
    stroke(icon, slash.clone(), BADGE, 3.5, at);
    stroke(icon, slash, LIGHT, 1.85, at);
}
