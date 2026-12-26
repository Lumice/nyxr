//! Colour sums: how well two colours can be told apart, and a whole set of
//! colours from a background, a text colour and an accent.

use crate::canvas::{with_alpha, Color};
use crate::theme::Colors;

const WHITE: Color = 0xffff_ffff;
const BLACK: Color = 0xff00_0000;

/// What body text, quieter text and hints need on whatever is behind them.
pub const BODY: f32 = 4.5;
const QUIET: f32 = 3.6;
const HINT: f32 = 3.0;

fn parts(c: Color) -> [f32; 3] {
    [16, 8, 0].map(|s| (c >> s & 255) as f32)
}

fn join(p: [f32; 3]) -> Color {
    p.iter().fold(0xff, |a, v| a << 8 | v.round().clamp(0.0, 255.0) as u32)
}

/// How bright a colour looks, 0 to 1.
fn light(c: Color) -> f32 {
    let [r, g, b] = parts(c).map(|v| {
        let v = v / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Mix towards a grey of equal luminance, keeping transparency.
pub fn saturate(c: Color, percent: i32) -> Color {
    let y = light(c);
    let grey = if y <= 0.0031308 { 12.92 * y } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 };
    let rgb = mix(join([grey * 255.0; 3]), c, percent as f32 / 100.0);
    (c & 0xff00_0000) | (rgb & 0x00ff_ffff)
}

/// From 1, the same, to 21, black on white. As in WCAG.
pub fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Part of the way from one colour to another.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let (a, b) = (parts(a), parts(b));
    join(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
}

/// What a translucent colour looks like on an opaque one.
pub fn over(bg: Color, c: Color) -> Color {
    mix(bg, c, (c >> 24) as f32 / 255.0)
}

/// Black or white, whichever is easier to read on a colour.
pub fn pole(bg: Color) -> Color {
    if contrast(bg, WHITE) >= contrast(bg, BLACK) {
        WHITE
    } else {
        BLACK
    }
}

/// The least contrast a colour has on any of these.
pub fn least(c: Color, on: &[Color]) -> f32 {
    on.iter().map(|b| contrast(c, *b)).fold(21.0, f32::min)
}

/// The colour itself if it can be read on all of these, or else the nearest
/// lighter or darker one that can.
pub fn readable(c: Color, on: &[Color], min: f32) -> Color {
    let c = c | BLACK;
    let Some(first) = on.first() else { return c };
    if least(c, on) >= min {
        return c;
    }
    let end = pole(*first);
    (1..=40).map(|i| mix(c, end, i as f32 / 40.0)).find(|c| least(*c, on) >= min).unwrap_or(end)
}

/// Hue in turns, saturation and brightness, each 0 to 1.
pub fn to_hsv(c: Color) -> [f32; 3] {
    let [r, g, b] = parts(c).map(|v| v / 255.0);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let d = hi - lo;
    let h = if d == 0.0 {
        0.0
    } else if hi == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if hi == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, if hi == 0.0 { 0.0 } else { d / hi }, hi]
}

pub fn from_hsv([h, s, v]: [f32; 3]) -> Color {
    let k = |n: f32| {
        let k = (n + h * 6.0).rem_euclid(6.0);
        (v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0
    };
    join([k(5.0), k(3.0), k(1.0)])
}

/// How far apart two hues are, 0 to 0.5.
fn apart(a: f32, b: f32) -> f32 {
    let d = (a - b).abs();
    d.min(1.0 - d)
}

/// All colours of a theme from three. Those three change only where nothing
/// could be read otherwise, and giving it its own result changes nothing.
pub fn derive(bg: Color, text: Color, accent: Color) -> Colors {
    let (bg, text, accent) = (bg | BLACK, text | BLACK, accent | BLACK);
    // Text goes towards black or white from here, surfaces a little way too.
    let end = pole(bg);
    let bg = if contrast(bg, end) >= 7.0 {
        bg
    } else {
        let far = !end | BLACK;
        (1..=100).map(|i| mix(bg, far, i as f32 / 100.0)).find(|c| contrast(*c, end) >= 7.0).unwrap_or(far)
    };
    let sidebar = mix(bg, end, 0.035);
    let raised = mix(bg, end, 0.065);
    let flat = [bg, sidebar, raised];
    let accent = readable(accent, &flat, HINT);
    // As strong as text on it can take.
    let fits = |a: &u8| least(end, &flat.map(|b| over(b, with_alpha(accent, *a)))) >= BODY;
    let selected = with_alpha(accent, [0x38, 0x2c, 0x20].into_iter().find(fits).unwrap_or(0x17));
    let hue = to_hsv(accent);
    // Mentions stand out from the accent: amber, or blue next to an amber one.
    let amber = 0.108;
    let hint = if hue[1] > 0.2 && apart(hue[0], amber) < 0.07 { 0xff5b_9bd5 } else { 0xffd9_a441 };
    let mention_bg = with_alpha(readable(hint, &flat, HINT), 0x1c);

    let mut on = flat.to_vec();
    on.extend([bg, raised].map(|b| over(b, mention_bg)));
    let lit = |a: u8| on.iter().map(|b| over(*b, with_alpha(accent, a))).collect::<Vec<_>>();
    let hover = with_alpha(accent, [0x17, 0x11, 0x0b].into_iter().find(|a| least(end, &lit(*a)) >= BODY).unwrap_or(6));
    on.extend(lit(hover.to_be_bytes()[0]));
    let text = readable(text, &on, BODY);
    let chosen = flat.map(|b| over(b, selected));
    let bright = mix(text, end, 0.5);
    let danger = readable(0xffd2_4f45, &on, BODY);
    let muted = readable(mix(text, bg, 0.35), &on, QUIET);
    let letters = |c: Color| if contrast(c, bg) >= BODY { bg } else { pole(c) };
    let quiet = if end == WHITE { 0.60 } else { 0.55 };
    let avatars = std::array::from_fn(|i| {
        let c = from_hsv([(hue[0] + i as f32 / 6.0).fract(), 0.45, quiet]);
        (0..=40).map(|i| mix(c, BLACK, i as f32 / 40.0)).find(|c| contrast(*c, WHITE) >= BODY).unwrap_or(BLACK)
    });
    let code = [raised, over(raised, hover)];
    Colors {
        bg,
        sidebar,
        rail: bg,
        raised,
        input: sidebar,
        hover,
        selected,
        selected_text: readable(bright, &chosen, BODY),
        border: mix(bg, end, 0.2),
        bright,
        text,
        muted,
        faint: readable(mix(text, bg, 0.55), &on, HINT),
        accent,
        on_accent: letters(accent),
        link: readable(accent, &on, BODY),
        mention: readable(hint, &on, BODY),
        mention_bg,
        code_bg: raised,
        code_text: text,
        code_keyword: readable(accent, &code, BODY),
        code_string: readable(0xff6f_ae72, &code, BODY),
        code_number: readable(0xffd0_9050, &code, BODY),
        code_comment: readable(mix(text, bg, 0.45), &code, HINT),
        danger,
        on_danger: letters(danger),
        online: readable(0xff4a_a86a, &on, HINT),
        idle: readable(0xffd9_983a, &on, HINT),
        avatar_text: WHITE,
        avatars,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Everything body text is drawn on.
    pub fn behind(c: &Colors) -> Vec<Color> {
        let mut v = vec![c.bg, c.sidebar, c.rail, c.raised, c.input, c.code_bg];
        v.push(over(c.bg, c.mention_bg));
        v.push(over(c.raised, c.mention_bg));
        v.extend(v.clone().into_iter().map(|b| over(b, c.hover)));
        v
    }

    /// What is too hard to read, if anything.
    pub fn trouble(c: &Colors, body: f32, muted: f32) -> Vec<String> {
        let on = behind(c);
        let mut bad = Vec::new();
        let mut want = |what: &str, col: Color, on: &[Color], min: f32| {
            let n = least(col, on);
            if n < min {
                bad.push(format!("{what} has {n:.2}, needs {min}"));
            }
        };
        want("text", c.text, &on, body);
        want("bright", c.bright, &on, body);
        want("code", c.code_text, &[c.code_bg, over(c.code_bg, c.hover)], body);
        let code = [c.code_bg, over(c.code_bg, c.hover)];
        for (what, col) in [("keywords", c.code_keyword), ("strings", c.code_string), ("numbers", c.code_number)] {
            want(what, col, &code, body.min(BODY));
        }
        want("comments", c.code_comment, &code, HINT);
        want("muted", c.muted, &on, muted);
        let chosen = [c.bg, c.sidebar, c.rail, c.raised].map(|b| over(b, c.selected));
        want("selected text", c.selected_text, &chosen, body);
        want("text on the accent", c.on_accent, &[c.accent], body);
        bad
    }

    #[test]
    fn known_contrasts() {
        assert!((contrast(BLACK, WHITE) - 21.0).abs() < 0.01);
        assert!((contrast(0xff77_7777, WHITE) - 4.48).abs() < 0.01);
        assert_eq!(over(0xff00_0000, 0x80ff_ffff), 0xff80_8080);
        assert_eq!(pole(0xffff_f000), BLACK);
    }

    #[test]
    fn hues_there_and_back() {
        for c in [0xffff_0000, 0xff12_3456, 0xff80_8080, 0xff00_0000, 0xfffe_dcba, 0xffff_00ff, 0xff01_ff7f] {
            assert_eq!(from_hsv(to_hsv(c)), c, "{c:08x}");
        }
    }

    #[test]
    fn any_three_colours_can_be_read() {
        let steps = [0u32, 0x1a, 0x4d, 0x77, 0x99, 0xcc, 0xff];
        let mut all = Vec::new();
        for r in steps {
            for g in steps {
                all.extend(steps.map(|b| BLACK | r << 16 | g << 8 | b));
            }
        }
        for (i, bg) in all.iter().enumerate() {
            for k in 0..5 {
                // Far apart in the list, so every background meets all kinds.
                let text = all[(i * 31 + k * 97) % all.len()];
                let accent = all[(i * 57 + k * 41 + 5) % all.len()];
                let c = derive(*bg, text, accent);
                let bad = trouble(&c, BODY, 3.0);
                assert!(bad.is_empty(), "{bg:08x} {text:08x} {accent:08x}: {bad:?}");
                let on = behind(&c);
                assert!(least(c.link, &on[..3]) >= BODY && least(c.mention, &[over(c.bg, c.mention_bg)]) >= BODY);
                assert!(least(c.danger, &on[..4]) >= BODY && contrast(c.on_danger, c.danger) >= BODY);
                assert!(least(c.faint, &on[..4]) >= HINT);
                assert!(c.avatars.iter().all(|a| contrast(c.avatar_text, *a) >= BODY));
                let again = derive(c.bg, c.text, c.accent);
                assert_eq!(format!("{c:?}"), format!("{again:?}"), "not stable");
            }
        }
    }

    #[test]
    fn good_choices_are_kept() {
        let c = derive(0xff10_1418, 0xffd0_d6dc, 0xff7f_d1b9);
        assert_eq!((c.bg, c.text, c.accent), (0xff10_1418, 0xffd0_d6dc, 0xff7f_d1b9));
        let c = derive(0xfff5_f5f2, 0xff24_272b, 0xff1f_5f7a);
        assert_eq!((c.bg, c.text, c.accent), (0xfff5_f5f2, 0xff24_272b, 0xff1f_5f7a));
    }
}
