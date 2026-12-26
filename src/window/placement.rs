//! Keep the window's normal size in logical pixels and its place on the desktop
//! in physical pixels. Wayland chooses the place itself.

use serde::{Deserialize, Serialize};
use std::fs;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
pub(super) struct Placement {
    size: [u32; 2],
    position: Option<[i32; 2]>,
    maximized: bool,
}

impl Default for Placement {
    fn default() -> Self {
        Self { size: [1100, 740], position: None, maximized: false }
    }
}

fn path() -> std::path::PathBuf {
    crate::config_dir().join("window.json")
}

struct Display {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    scale: f64,
}

impl Display {
    fn contains(&self, [x, y]: [i32; 2]) -> bool {
        // Leave enough of the title bar on screen to move the window.
        let dx = i64::from(x) - i64::from(self.left);
        let dy = i64::from(y) - i64::from(self.top);
        dx >= 0 && dy >= 0 && dx + 100 <= i64::from(self.width) && dy + 50 <= i64::from(self.height)
    }
}

impl Placement {
    pub(super) fn load() -> Self {
        fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn fit(mut self, screens: &[Display]) -> Self {
        let saved = self.position.and_then(|p| screens.iter().find(|m| m.contains(p)));
        if saved.is_none() {
            self.position = None;
        }
        let [w, h] = saved
            .or_else(|| screens.first())
            .map_or([1100, 740], |m| [(m.width as f64 / m.scale) as u32, (m.height as f64 / m.scale) as u32]);
        self.size = [self.size[0].min(w).max(380), self.size[1].min(h).max(300)];
        self
    }

    pub(super) fn attributes(self, el: &ActiveEventLoop) -> WindowAttributes {
        let screens: Vec<_> = el
            .primary_monitor()
            .into_iter()
            .chain(el.available_monitors())
            .map(|m| {
                let at = m.position();
                let size = m.size();
                Display { left: at.x, top: at.y, width: size.width, height: size.height, scale: m.scale_factor() }
            })
            .collect();
        let p = self.fit(&screens);
        let mut attrs = Window::default_attributes()
            .with_title("nyxr")
            .with_inner_size(LogicalSize::new(p.size[0], p.size[1]))
            .with_min_inner_size(LogicalSize::new(380, 300))
            .with_maximized(p.maximized);
        if let Some([x, y]) = p.position {
            attrs = attrs.with_position(PhysicalPosition::new(x, y));
        }
        attrs
    }

    pub(super) fn save(self, win: &Window) -> std::io::Result<()> {
        if win.is_minimized() == Some(true) || win.fullscreen().is_some() {
            return Ok(());
        }
        let mut next = Self { maximized: win.is_maximized(), ..self };
        if !next.maximized {
            let s = win.inner_size().to_logical::<u32>(win.scale_factor());
            if s.width == 0 || s.height == 0 {
                return Ok(());
            }
            next.size = [s.width, s.height];
            // winit takes the content origin on macOS and the frame origin elsewhere.
            let origin = if cfg!(target_os = "macos") { win.inner_position() } else { win.outer_position() };
            next.position = origin.ok().map(|p| [p.x, p.y]);
        }
        if next != self {
            crate::os::own_dir(&crate::config_dir())?;
            let tmp = path().with_extension("tmp");
            fs::write(&tmp, serde_json::to_vec(&next)?)?;
            fs::rename(tmp, path())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_second_screen_only_while_it_is_there() {
        let screens = [
            Display { left: 0, top: 0, width: 1920, height: 1080, scale: 1.5 },
            Display { left: -1920, top: 0, width: 1920, height: 1080, scale: 1.0 },
        ];
        let p = Placement { position: Some([-1800, 60]), size: [1400, 900], maximized: true };
        let restored: Placement = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(restored.fit(&screens).position, p.position);
        assert_eq!(restored.fit(&screens).size, p.size);
        let moved = restored.fit(&screens[..1]);
        assert_eq!(moved.position, None);
        assert_eq!(moved.size, [1280, 720]);
        assert!(moved.maximized);
    }

    #[test]
    fn damaged_geometry_cannot_hide_the_window() {
        let p = Placement { position: Some([i32::MAX, i32::MIN]), size: [0, u32::MAX], maximized: false };
        let screen = Display { left: 0, top: 0, width: 1920, height: 1080, scale: 1.0 };
        let next = p.fit(&[screen]);
        assert_eq!(next.position, None);
        assert_eq!(next.size, [380, 1080]);
    }
}
