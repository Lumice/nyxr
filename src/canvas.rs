//! CPU drawing into a 0RGB pixel buffer. Every primitive respects `clip`, so a
//! small damage rectangle costs only what it covers.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        Rect::new(x, y, (self.right().min(o.right()) - x).max(0), (self.bottom().min(o.bottom()) - y).max(0))
    }
    pub fn union(&self, o: &Rect) -> Rect {
        if self.empty() {
            return *o;
        }
        if o.empty() {
            return *self;
        }
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect::new(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }
    pub fn down(&self, d: i32) -> Rect {
        Rect { y: self.y + d, ..*self }
    }
    pub fn inset(&self, d: i32) -> Rect {
        Rect::new(self.x + d, self.y + d, self.w - 2 * d, self.h - 2 * d)
    }
}

/// Straight-alpha colour, 0xAARRGGBB.
pub type Color = u32;

pub fn with_alpha(c: Color, a: u8) -> Color {
    (c & 0x00ff_ffff) | ((a as u32) << 24)
}

/// Pixels are premultiplied 0xAARRGGBB.
pub struct Img {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
    pub opaque: bool,
}

pub struct Canvas<'a> {
    pub buf: &'a mut [u32],
    pub w: i32,
    pub clip: Rect,
}

#[inline]
fn over(dst: u32, src: u32, a: u32) -> u32 {
    // a is 0..=256
    let ia = 256 - a;
    let rb = ((src & 0xff00ff) * a + (dst & 0xff00ff) * ia) >> 8;
    let g = ((src & 0x00ff00) * a + (dst & 0x00ff00) * ia) >> 8;
    (rb & 0xff00ff) | (g & 0x00ff00)
}

#[inline]
fn a256(a: u32) -> u32 {
    a + (a >> 7)
}

impl Canvas<'_> {
    /// Narrows the clip and returns the old one so the caller can restore it.
    pub fn push_clip(&mut self, r: Rect) -> Rect {
        let old = self.clip;
        self.clip = old.intersect(&r);
        old
    }

    pub fn visible(&self, r: &Rect) -> bool {
        !self.clip.intersect(r).empty()
    }

    /// The pixels of a part, row by row.
    pub fn copy(&self, r: Rect) -> Vec<u32> {
        if r.empty() {
            return Vec::new();
        }
        let rows = (r.y..r.bottom()).map(|y| (y * self.w + r.x) as usize);
        rows.flat_map(|at| &self.buf[at..at + r.w.max(0) as usize]).copied().collect()
    }
    /// Mixes what is there with what was there when `was` was copied, which is all
    /// gone when `part` is 1.
    pub fn blend_from(&mut self, r: Rect, was: &[u32], part: f32) {
        let a = (part * 256.0) as u32;
        for (y, was) in (r.y..r.bottom()).zip(was.chunks(r.w.max(1) as usize)) {
            let at = (y * self.w + r.x) as usize;
            self.buf[at..at + was.len()].iter_mut().zip(was).for_each(|(p, w)| *p = crate::motion::mix(*w, *p, a));
        }
    }

    pub fn fill(&mut self, r: Rect, c: Color) {
        let r = self.clip.intersect(&r);
        let a = c >> 24;
        if r.empty() || a == 0 {
            return;
        }
        let rw = r.w as usize;
        if a == 255 {
            let rgb = c & 0xff_ffff;
            if r.x == 0 && r.w == self.w {
                let s = (r.y * self.w) as usize;
                let e = (r.bottom() * self.w) as usize;
                self.buf[s..e].fill(rgb);
            } else {
                for y in r.y..r.bottom() {
                    let s = (y * self.w + r.x) as usize;
                    self.buf[s..s + rw].fill(rgb);
                }
            }
            return;
        }
        let a = a256(a);
        for y in r.y..r.bottom() {
            let s = (y * self.w + r.x) as usize;
            for p in &mut self.buf[s..s + rw] {
                *p = over(*p, c, a);
            }
        }
    }

    #[inline]
    fn blend(&mut self, x: i32, y: i32, c: Color, cover: f32) {
        if self.clip.contains(x, y) && cover > 0.0 {
            let i = (y * self.w + x) as usize;
            let a = ((c >> 24) as f32 * cover.min(1.0)) as u32;
            self.buf[i] = over(self.buf[i], c, a256(a));
        }
    }

    pub fn rrect(&mut self, r: Rect, rad: i32, c: Color) {
        let rad = rad.min(r.w / 2).min(r.h / 2).max(0);
        if rad == 0 {
            return self.fill(r, c);
        }
        if !self.visible(&r) {
            return;
        }
        self.fill(Rect::new(r.x + rad, r.y, r.w - 2 * rad, rad), c);
        self.fill(Rect::new(r.x, r.y + rad, r.w, r.h - 2 * rad), c);
        self.fill(Rect::new(r.x + rad, r.bottom() - rad, r.w - 2 * rad, rad), c);
        for dy in 0..rad {
            for dx in 0..rad {
                let cv = corner(dx, dy, rad);
                self.blend(r.x + dx, r.y + dy, c, cv);
                self.blend(r.right() - 1 - dx, r.y + dy, c, cv);
                self.blend(r.x + dx, r.bottom() - 1 - dy, c, cv);
                self.blend(r.right() - 1 - dx, r.bottom() - 1 - dy, c, cv);
            }
        }
    }

    /// Fills with a colour worked out for each pixel.
    pub fn shade(&mut self, r: Rect, f: impl Fn(i32, i32) -> Color) {
        let c = self.clip.intersect(&r);
        for y in c.y..c.bottom() {
            for x in c.x..c.right() {
                self.buf[(y * self.w + x) as usize] = f(x - r.x, y - r.y) & 0xff_ffff;
            }
        }
    }

    /// A bordered box: the border colour with the fill inset by `t`.
    /// A line that goes along the top of `r` and turns down its left side.
    pub fn bend(&mut self, r: Rect, rad: i32, t: i32, c: Color) {
        let seen = self.clip.intersect(&r);
        let (rad, half) = (rad.min(r.w).min(r.h) as f32, t as f32 / 2.0);
        for y in seen.y..seen.bottom() {
            for x in seen.x..seen.right() {
                let (px, py) = ((x - r.x) as f32 + 0.5, (y - r.y) as f32 + 0.5);
                let off = match (px < rad, py < rad) {
                    (true, true) => ((px - rad).hypot(py - rad) - (rad - half)).abs(),
                    (true, false) => (px - half).abs(),
                    (false, true) => (py - half).abs(),
                    _ => continue,
                };
                let a = (half + 0.5 - off).clamp(0.0, 1.0);
                if a > 0.0 {
                    self.fill(Rect::new(x, y, 1, 1), with_alpha(c, (a * 255.0) as u8));
                }
            }
        }
    }

    /// A rounded border that leaves the content inside alone.
    pub fn outline(&mut self, r: Rect, rad: i32, t: i32, c: Color) {
        if r.w < 2 * t || r.h < 2 * t || !self.visible(&r) {
            return;
        }
        let rad = rad.min(r.w / 2).min(r.h / 2).max(t);
        for y in [r.y, r.bottom() - t] {
            self.fill(Rect::new(r.x + rad, y, r.w - 2 * rad, t), c);
        }
        for x in [r.x, r.right() - t] {
            self.fill(Rect::new(x, r.y + rad, t, r.h - 2 * rad), c);
        }
        for y in 0..rad {
            for x in 0..rad {
                let a = corner(x, y, rad) - corner(x - t, y - t, rad - t);
                for px in [r.x + x, r.right() - x - 1] {
                    self.blend(px, r.y + y, c, a);
                    self.blend(px, r.bottom() - y - 1, c, a);
                }
            }
        }
    }

    /// Rounds the corners of what was drawn in `r`, by painting what is around it.
    pub fn corners(&mut self, r: Rect, rad: i32, around: Color) {
        let rad = rad.min(r.w / 2).min(r.h / 2);
        for y in 0..rad {
            for x in 0..rad {
                let a = 1. - corner(x, y, rad);
                for px in [r.x + x, r.right() - x - 1] {
                    self.blend(px, r.y + y, around, a);
                    self.blend(px, r.bottom() - y - 1, around, a);
                }
            }
        }
    }

    pub fn boxed(&mut self, r: Rect, rad: i32, t: i32, border: Color, bg: Color) {
        self.rrect(r, rad, border);
        self.rrect(r.inset(t), (rad - t).max(0), bg);
    }

    pub fn image(&mut self, dst: Rect, img: &Img, rad: i32) {
        let c = self.clip.intersect(&dst);
        if c.empty() || img.w == 0 || img.h == 0 {
            return;
        }
        let rad = rad.min(dst.w / 2).min(dst.h / 2);
        let same = img.w as i32 == dst.w && img.h as i32 == dst.h;
        let sx = ((img.w as u64) << 16) / dst.w as u64;
        let sy = ((img.h as u64) << 16) / dst.h as u64;
        if !same && rad == 0 {
            return self.smooth(c, dst, img);
        }
        for y in c.y..c.bottom() {
            let ly = y - dst.y;
            let v = if same { ly as u32 } else { ((ly as u64 * sy + sy / 2) >> 16) as u32 };
            let row = (v.min(img.h - 1) * img.w) as usize;
            // Blend matching rows in one pass, except where a corner needs clipping.
            if same && ly >= rad && ly < dst.h - rad {
                let from = row + (c.x - dst.x) as usize;
                let to = (y * self.w + c.x) as usize;
                let n = c.w as usize;
                if img.opaque {
                    for (d, &p) in self.buf[to..to + n].iter_mut().zip(&img.px[from..from + n]) {
                        *d = p & 0xff_ffff;
                    }
                } else {
                    for (d, &p) in self.buf[to..to + n].iter_mut().zip(&img.px[from..from + n]) {
                        *d = composite(*d, p);
                    }
                }
                continue;
            }
            for x in c.x..c.right() {
                let lx = x - dst.x;
                let u = if same { lx as u32 } else { ((lx as u64 * sx + sx / 2) >> 16) as u32 };
                let mut p = img.px[row + u.min(img.w - 1) as usize];
                if rad > 0 {
                    let ex = lx.min(dst.w - 1 - lx);
                    let ey = ly.min(dst.h - 1 - ly);
                    if ex < rad && ey < rad {
                        p = scale(p, (corner(ex, ey, rad) * 256.0) as u32);
                    }
                }
                let i = (y * self.w + x) as usize;
                self.buf[i] = composite(self.buf[i], p);
            }
        }
    }

    /// Draws a picture at another size, mixing the pixels next to each other.
    fn smooth(&mut self, c: Rect, dst: Rect, img: &Img) {
        // Where a pixel falls in the picture, in 1/256: the pair and the mix.
        let place = |p: i32, len: i32, own: u32| {
            let v = ((2 * p as i64 + 1) * own as i64 * 128 / len as i64 - 128).clamp(0, (own as i64 - 1) * 256);
            let i = (v >> 8) as usize;
            (i, (i + 1).min(own as usize - 1), (v & 255) as u32)
        };
        let mix = |a: u32, b: u32, t: u32| {
            let rb = ((a & 0xff00ff) * (256 - t) + (b & 0xff00ff) * t) >> 8 & 0xff00ff;
            let ag = ((a >> 8 & 0xff00ff) * (256 - t) + (b >> 8 & 0xff00ff) * t) & 0xff00ff00;
            rb | ag
        };
        let cols: Vec<_> = (c.x..c.right()).map(|x| place(x - dst.x, dst.w, img.w)).collect();
        for y in c.y..c.bottom() {
            let (a, b, ty) = place(y - dst.y, dst.h, img.h);
            let w = img.w as usize;
            let (top, low) = (&img.px[a * w..][..w], &img.px[b * w..][..w]);
            let row = (y * self.w + c.x) as usize;
            if img.opaque {
                for (out, &(l, r, tx)) in self.buf[row..row + cols.len()].iter_mut().zip(&cols) {
                    let p = mix(mix(top[l], top[r], tx), mix(low[l], low[r], tx), ty);
                    *out = p & 0xff_ffff;
                }
            } else {
                for (out, &(l, r, tx)) in self.buf[row..row + cols.len()].iter_mut().zip(&cols) {
                    let p = mix(mix(top[l], top[r], tx), mix(low[l], low[r], tx), ty);
                    let under = if p >> 24 == 255 { 0 } else { scale(*out, 256 - a256(p >> 24)) };
                    *out = (under & 0xff_ffff).wrapping_add(p & 0xff_ffff) & 0xff_ffff;
                }
            }
        }
    }

    pub fn mask(&mut self, x: i32, y: i32, w: i32, h: i32, data: &[u8], c: Color) {
        let ca = c >> 24;
        if ca == 0 {
            return;
        }
        let r = self.clip.intersect(&Rect::new(x, y, w, h));
        if r.empty() {
            return;
        }
        let rw = r.w as usize;
        if ca == 255 {
            let rgb = c & 0xff_ffff;
            let srb = rgb & 0xff00ff;
            let sg = rgb & 0x00ff00;
            for py in r.y..r.bottom() {
                let s = ((py - y) * w + r.x - x) as usize;
                let d = (py * self.w + r.x) as usize;
                for (p, &m) in self.buf[d..d + rw].iter_mut().zip(&data[s..s + rw]) {
                    if m == 0 {
                        continue;
                    }
                    if m == 255 {
                        *p = rgb;
                    } else {
                        let a = a256(m as u32);
                        let ia = 256 - a;
                        let dst = *p;
                        let rb = (srb * a + (dst & 0xff00ff) * ia) >> 8;
                        let g = (sg * a + (dst & 0x00ff00) * ia) >> 8;
                        *p = (rb & 0xff00ff) | (g & 0x00ff00);
                    }
                }
            }
            return;
        }
        for py in r.y..r.bottom() {
            let s = ((py - y) * w + r.x - x) as usize;
            let d = (py * self.w + r.x) as usize;
            for (p, &m) in self.buf[d..d + rw].iter_mut().zip(&data[s..s + rw]) {
                if m != 0 {
                    *p = over(*p, c, a256(ca * m as u32 / 255));
                }
            }
        }
    }

    /// Straight-alpha RGBA bytes, as colour emoji glyphs come.
    pub fn rgba(&mut self, x: i32, y: i32, w: i32, h: i32, data: &[u8]) {
        let r = self.clip.intersect(&Rect::new(x, y, w, h));
        if r.empty() {
            return;
        }
        for py in r.y..r.bottom() {
            for px in r.x..r.right() {
                let s = (((py - y) * w + px - x) * 4) as usize;
                let a = data[s + 3] as u32;
                if a != 0 {
                    let c = (data[s] as u32) << 16 | (data[s + 1] as u32) << 8 | data[s + 2] as u32;
                    let i = (py * self.w + px) as usize;
                    self.buf[i] = over(self.buf[i], c, a256(a));
                }
            }
        }
    }

    /// The same for colours that are multiplied by how opaque they are.
    pub fn layers(&mut self, x: i32, y: i32, w: i32, h: i32, data: &[u8]) {
        let r = self.clip.intersect(&Rect::new(x, y, w, h));
        if r.empty() {
            return;
        }
        for py in r.y..r.bottom() {
            for px in r.x..r.right() {
                let s = (((py - y) * w + px - x) * 4) as usize;
                let [r, g, b, a] = [data[s], data[s + 1], data[s + 2], data[s + 3]];
                if a != 0 {
                    let i = (py * self.w + px) as usize;
                    self.buf[i] = composite(self.buf[i], u32::from_be_bytes([a, r, g, b]));
                }
            }
        }
    }
}

/// One premultiplied pixel over an opaque background.
#[inline]
fn composite(d: u32, p: u32) -> u32 {
    let ia = 256 - a256(p >> 24);
    let rb = ((d & 0xff00ff) * ia) >> 8 & 0xff00ff;
    let g = ((d & 0x00ff00) * ia) >> 8 & 0x00ff00;
    (rb | g).wrapping_add(p & 0xff_ffff) & 0xff_ffff
}

fn scale(p: u32, a: u32) -> u32 {
    let rb = (((p & 0xff00ff) * a) >> 8) & 0xff00ff;
    let ag = (((p >> 8) & 0xff00ff) * a) & 0xff00ff00;
    rb | ag
}

fn corner(dx: i32, dy: i32, rad: i32) -> f32 {
    let r = rad as f32;
    let (x, y) = (r - dx as f32 - 0.5, r - dy as f32 - 0.5);
    (r - (x * x + y * y).sqrt() + 0.5).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_stays_inside_the_clip() {
        let mut buf = vec![0u32; 100];
        let mut c = Canvas { buf: &mut buf, w: 10, clip: Rect::new(2, 2, 3, 3) };
        c.fill(Rect::new(-5, -5, 50, 50), 0xffff_ffff);
        c.rrect(Rect::new(-5, -5, 50, 50), 9, 0xffff_ffff);
        let img = Img { w: 1, h: 1, px: vec![0xffff_ffff], opaque: true };
        c.image(Rect::new(-3, -3, 30, 30), &img, 4);
        c.mask(-1, -1, 20, 20, &[255; 400], 0xffff_ffff);
        c.shade(Rect::new(-5, -5, 50, 50), |_, _| 0xffff_ffff);
        for (x, y) in [(8, 3), (-9, 3), (3, 8), (3, -9), (7, 7)] {
            c.mask(x, y, 2, 2, &[255; 4], 0xffff_ffff);
            c.rgba(x, y, 2, 2, &[255; 16]);
            c.image(Rect::new(x, y, 2, 2), &img, 0);
        }
        assert_eq!(buf.iter().filter(|p| **p != 0).count(), 9);
    }

    #[test]
    fn clipped_picture_rows_start_at_the_right_pixel() {
        let mut buf = vec![0x102030; 20];
        let mut c = Canvas { buf: &mut buf, w: 5, clip: Rect::new(1, 1, 3, 2) };
        let img = Img { w: 8, h: 6, px: (0..48).map(|p| 0x80000000 + p).collect(), opaque: false };
        c.image(Rect::new(-2, -1, 8, 6), &img, 2);
        assert_eq!(&buf[5..10], &[0x102030, 0x070f2a, 0x070f2b, 0x070f2c, 0x102030]);
        assert_eq!(&buf[10..15], &[0x102030, 0x070f32, 0x070f33, 0x070f34, 0x102030]);
    }

    #[test]
    fn opaque_image_replaces_and_clear_image_keeps() {
        let mut buf = vec![0x102030; 2];
        let mut c = Canvas { buf: &mut buf, w: 2, clip: Rect::new(0, 0, 2, 1) };
        c.image(Rect::new(0, 0, 2, 1), &Img { w: 2, h: 1, px: vec![0xffaa_bbcc, 0], opaque: false }, 0);
        assert_eq!(buf, [0xaabbcc, 0x102030]);
    }

    #[test]
    fn opaque_mask_matches_general_blending_for_every_coverage() {
        let mask: Vec<u8> = (0..=255).collect();
        let mut got = vec![0x123456; 256];
        let mut want = vec![0x123456; 256];
        let col = 0xffab_cdef;
        Canvas { buf: &mut got, w: 256, clip: Rect::new(0, 0, 256, 1) }.mask(0, 0, 256, 1, &mask, col);
        for (p, &m) in want.iter_mut().zip(&mask) {
            if m != 0 {
                *p = over(*p, col, a256((col >> 24) * m as u32 / 255));
            }
        }
        assert_eq!(got, want);
    }
}
