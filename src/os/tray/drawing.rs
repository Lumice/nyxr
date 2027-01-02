use super::{CallSign, State};
use image::imageops::{resize, FilterType};
use tiny_skia::{ColorU8, FillRule, IntSize, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

const DARK: [u8; 3] = [16, 12, 24];
const LIGHT: [u8; 3] = [250, 247, 255];
const BADGE: [u8; 3] = [40, 35, 54];

/// Both D-Bus and Windows want premultiplied pixels, in different byte orders.
pub(super) fn pixels(s: State, size: u32) -> Option<Vec<u32>> {
    let mut icon = moon(size)?;
    let scale = size as f32 / 32.0;
    let [_, r, g, b] = s.color.to_be_bytes();
    match s.call_sign() {
        Some(sign @ (CallSign::Muted | CallSign::Deafened)) => {
            let at = Transform::from_scale(scale, scale);
            quiet_tile(&mut icon, sign, at);
            if s.unread {
                circle(&mut icon, (27.5, 4.4), 3.25, DARK, at)?;
                circle(&mut icon, (27.5, 4.4), 2.65, [r, g, b], at)?;
            }
        }
        sign => {
            if s.unread {
                moon_dot(&mut icon, [r, g, b], scale);
            }
            if sign == Some(CallSign::Waveform) {
                badge(&mut icon, size)?;
            }
        }
    }
    Some(icon.pixels().iter().map(|p| u32::from_be_bytes([p.alpha(), p.red(), p.green(), p.blue()])).collect())
}

fn moon(size: u32) -> Option<Pixmap> {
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
    Pixmap::from_vec(rgba.into_raw(), IntSize::from_wh(size, size)?)
}

fn moon_dot(icon: &mut Pixmap, color: [u8; 3], scale: f32) {
    let width = icon.width() as usize;
    for (i, p) in icon.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i % width, i / width);
        let r2 = ((x as f32 + 0.5) / scale - 24.5).powi(2) + ((y as f32 + 0.5) / scale - 8.5).powi(2);
        if r2 <= 49.0 {
            let [r, g, b] = if r2 < 36.0 { color } else { DARK };
            *p = ColorU8::from_rgba(r, g, b, 255).premultiply();
        }
    }
}

// Snap the badge to whole pixels and keep it in the bottom half, below the dot.
fn badge(icon: &mut Pixmap, size: u32) -> Option<()> {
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
    circle(icon, (8.0, 8.0), 7.8, DARK, at)?;
    circle(icon, (8.0, 8.0), 6.4, BADGE, at)?;
    waveform(icon, at);
    Some(())
}

fn circle(icon: &mut Pixmap, (x, y): (f32, f32), radius: f32, color: [u8; 3], at: Transform) -> Option<()> {
    let path = PathBuilder::from_circle(x, y, radius)?;
    icon.fill_path(&path, &paint(color), FillRule::Winding, at, None);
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

fn quiet_tile(icon: &mut Pixmap, sign: CallSign, at: Transform) {
    // Use the same rounded silhouette as the moon.
    let [r, g, b] = DARK;
    for p in icon.pixels_mut() {
        *p = ColorU8::from_rgba(r, g, b, p.alpha()).premultiply();
    }

    if sign == CallSign::Muted {
        microphone(icon, at);
    } else {
        headphones(icon, at);
    }
}

fn slash(icon: &mut Pixmap, from: (f32, f32), to: (f32, f32), at: Transform) {
    let mut p = PathBuilder::new();
    p.move_to(from.0, from.1);
    p.line_to(to.0, to.1);
    stroke(icon, p.clone(), DARK, 6.7, at);
    stroke(icon, p, LIGHT, 2.85, at);
}

fn headphones(icon: &mut Pixmap, at: Transform) {
    let mut p = PathBuilder::new();
    p.move_to(6.6, 21.0);
    p.line_to(6.6, 14.0);
    p.cubic_to(6.6, 1.6, 25.4, 1.6, 25.4, 14.0);
    p.line_to(25.4, 21.0);
    stroke(icon, p, LIGHT, 2.75, at);

    let mut p = PathBuilder::new();
    p.move_to(8.1, 17.4);
    p.line_to(8.1, 25.2);
    p.move_to(23.9, 17.4);
    p.line_to(23.9, 25.2);
    stroke(icon, p, LIGHT, 5.0, at);
    slash(icon, (5.3, 5.1), (27.0, 20.0), at);
}

fn microphone(icon: &mut Pixmap, at: Transform) {
    let mut p = PathBuilder::new();
    p.move_to(16.0, 6.8);
    p.line_to(16.0, 14.3);
    stroke(icon, p, LIGHT, 7.2, at);

    let mut p = PathBuilder::new();
    p.move_to(8.1, 12.4);
    p.cubic_to(8.1, 23.6, 23.9, 23.6, 23.9, 12.4);
    p.move_to(16.0, 21.0);
    p.line_to(16.0, 26.6);
    p.move_to(11.0, 26.6);
    p.line_to(21.0, 26.6);
    stroke(icon, p, LIGHT, 2.65, at);
    slash(icon, (6.5, 5.5), (25.5, 25.0), at);
}
