//! Limits for a single screen encoder. Cameras keep their own settings.

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Quality {
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
}

impl Default for Quality {
    fn default() -> Self {
        Self { height: 1080, fps: 30, bitrate: 4_500_000 }
    }
}

impl Quality {
    /// Fit in the chosen box, keeping the aspect ratio and even YUV dimensions.
    pub fn fit(self, w: i32, h: i32) -> (i32, i32) {
        let width = match self.height {
            240 => 426,
            480 => 854,
            n => n * 16 / 9,
        };
        let factor = (width as f64 / w as f64).min(self.height as f64 / h as f64).min(1.0);
        let even = |n| ((n as f64 * factor) as i32 & !1).max(2);
        (even(w), even(h))
    }

    #[cfg(any(test, windows, target_os = "linux", target_os = "android"))]
    pub fn interval(self) -> std::time::Duration {
        std::time::Duration::from_secs_f64(1.0 / self.fps as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_the_screen_without_enlarging_it() {
        let q = Quality::default();
        assert_eq!(q.fit(3840, 2160), (1920, 1080));
        assert_eq!(q.fit(1080, 1920), (606, 1080));
        assert_eq!(q.fit(801, 601), (800, 600));
        let low = Quality { height: 720, fps: 15, ..q };
        assert_eq!(low.fit(2560, 1440), (1280, 720));
        assert_eq!(low.interval().as_micros(), 66666);
        assert_eq!(Quality { height: 2160, ..q }.fit(5120, 2880), (3840, 2160));
    }
}
