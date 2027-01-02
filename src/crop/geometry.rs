use crate::canvas::Rect;
use image::metadata::Orientation;

pub const MAX_ZOOM: f64 = 3.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Crop {
    pub zoom: f64,
    pub centre: (f64, f64),
    pub turn: u8,
}

impl Default for Crop {
    fn default() -> Self {
        Self { zoom: 1.0, centre: (0.5, 0.5), turn: 0 }
    }
}

impl Crop {
    pub fn dimensions(self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.turn.is_multiple_of(2) {
            (w, h)
        } else {
            (h, w)
        }
    }

    pub fn size(self, dims: (u32, u32), ratio: f64) -> (f64, f64) {
        let (w, h) = self.dimensions(dims);
        let width = f64::from(w).min(f64::from(h) * ratio) / self.zoom;
        (width, width / ratio)
    }

    fn clamp(&mut self, dims: (u32, u32), ratio: f64) {
        let (w, h) = self.dimensions(dims);
        let (cw, ch) = self.size(dims, ratio);
        let x = (cw / f64::from(w) / 2.0).min(0.5);
        let y = (ch / f64::from(h) / 2.0).min(0.5);
        self.centre = (self.centre.0.clamp(x, 1.0 - x), self.centre.1.clamp(y, 1.0 - y));
    }

    pub fn slide(&mut self, dims: (u32, u32), ratio: f64, (dx, dy): (f64, f64)) {
        let (w, h) = self.dimensions(dims);
        let (cw, ch) = self.size(dims, ratio);
        self.centre.0 -= dx * cw / f64::from(w);
        self.centre.1 -= dy * ch / f64::from(h);
        self.clamp(dims, ratio);
    }

    pub fn zoom(&mut self, dims: (u32, u32), ratio: f64, zoom: f64, at: (f64, f64)) {
        let old = self.size(dims, ratio);
        self.zoom = zoom.clamp(1.0, MAX_ZOOM);
        let new = self.size(dims, ratio);
        let (w, h) = self.dimensions(dims);
        self.centre.0 += at.0 * (old.0 - new.0) / f64::from(w);
        self.centre.1 += at.1 * (old.1 - new.1) / f64::from(h);
        self.clamp(dims, ratio);
    }

    pub fn rotate(&mut self, dims: (u32, u32), ratio: f64) {
        self.turn = (self.turn + 1) % 4;
        self.centre = (1.0 - self.centre.1, self.centre.0);
        self.clamp(dims, ratio);
    }

    pub fn sample(self, dims: (u32, u32), ratio: f64) -> (u32, u32, u32, u32) {
        let (w, h) = self.dimensions(dims);
        let (cw, ch) = self.size(dims, ratio);
        let (cw, ch) = (cw.round().max(1.0) as u32, ch.round().max(1.0) as u32);
        let x = (self.centre.0 * f64::from(w) - f64::from(cw) / 2.0).round().clamp(0.0, f64::from(w - cw)) as u32;
        let y = (self.centre.1 * f64::from(h) - f64::from(ch) / 2.0).round().clamp(0.0, f64::from(h - ch)) as u32;
        (x, y, cw, ch)
    }

    pub fn placed(self, frame: Rect, dims: (u32, u32), ratio: f64) -> Rect {
        let (w, h) = self.dimensions(dims);
        let (cw, ch) = self.size(dims, ratio);
        let (w, h) = (f64::from(w) * f64::from(frame.w) / cw, f64::from(h) * f64::from(frame.h) / ch);
        let x = (f64::from(frame.x) + f64::from(frame.w) / 2.0 - self.centre.0 * w).round() as i32;
        let y = (f64::from(frame.y) + f64::from(frame.h) / 2.0 - self.centre.1 * h).round() as i32;
        Rect::new(
            x.min(frame.x),
            y.min(frame.y),
            (w.round() as i32).max(frame.right() - x),
            (h.round() as i32).max(frame.bottom() - y),
        )
    }
}

pub fn swaps(turn: Orientation) -> bool {
    matches!(
        turn,
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH
    )
}

pub fn dims((w, h): (u32, u32), turn: Orientation) -> (u32, u32) {
    if swaps(turn) {
        (h, w)
    } else {
        (w, h)
    }
}

/// Goes back through a turn to find the rectangle in the original pixels.
pub fn unturn((x, y, w, h): (u32, u32, u32, u32), (iw, ih): (u32, u32), turn: Orientation) -> (u32, u32, u32, u32) {
    match turn {
        Orientation::NoTransforms => (x, y, w, h),
        Orientation::Rotate90 => (y, ih - x - w, h, w),
        Orientation::Rotate180 => (iw - x - w, ih - y - h, w, h),
        Orientation::Rotate270 => (iw - y - h, x, h, w),
        Orientation::FlipHorizontal => (iw - x - w, y, w, h),
        Orientation::FlipVertical => (x, ih - y - h, w, h),
        Orientation::Rotate90FlipH => (y, x, h, w),
        Orientation::Rotate270FlipH => (iw - y - h, ih - x - w, h, w),
    }
}

pub fn turn(n: u8) -> Orientation {
    [Orientation::NoTransforms, Orientation::Rotate90, Orientation::Rotate180, Orientation::Rotate270][n as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_largest_centred_crop_and_keeps_each_edge_inside() {
        let dims = (800, 600);
        let mut c = Crop::default();
        assert_eq!(c.sample(dims, 1.0), (100, 0, 600, 600));
        assert_eq!(c.sample(dims, 16.0 / 9.0), (0, 75, 800, 450));
        c.zoom(dims, 1.0, 2.0, (0.25, -0.25));
        assert_eq!(c.sample(dims, 1.0), (325, 75, 300, 300));
        c.slide(dims, 1.0, (20.0, -20.0));
        assert_eq!(c.sample(dims, 1.0), (0, 300, 300, 300));
        c.rotate(dims, 1.0);
        assert_eq!(c.sample(dims, 1.0), (0, 0, 300, 300));
        let f = Rect::new(30, 50, 180, 180);
        assert_eq!(c.placed(f, dims, 1.0).intersect(&f), f);
    }

    #[test]
    fn rotates_and_flips_the_crop_back_into_the_file() {
        let r = (2, 4, 3, 5);
        let size = (20, 10);
        assert_eq!(unturn(r, size, Orientation::Rotate90), (4, 5, 5, 3));
        assert_eq!(unturn(r, size, Orientation::Rotate90FlipH), (4, 2, 5, 3));
        assert_eq!(unturn(r, size, Orientation::Rotate270FlipH), (11, 5, 5, 3));
    }
}
