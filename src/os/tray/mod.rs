//! The native tray exists only when requested. A failed or pending registration
//! must never leave the user with no way to reopen the window.

use crate::net::{Ev, Tx};

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "mac.rs")]
#[cfg_attr(target_os = "android", path = "none.rs")]
#[cfg_attr(all(unix, not(any(target_os = "macos", target_os = "android"))), path = "linux.rs")]
mod native;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command {
    Open,
    Mute,
    Deafen,
    Quit,
    Changed,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct State {
    pub call: Option<(bool, bool)>,
    pub unread: bool,
    pub color: u32,
}

impl State {
    fn menu(self) -> impl Iterator<Item = (i32, &'static str)> {
        let (mute, deaf) = self.call.unwrap_or_default();
        [
            (1, "Open nyxr"),
            (2, if mute || deaf { "Unmute" } else { "Mute" }),
            (3, if deaf { "Undeafen" } else { "Deafen" }),
            (4, "Quit"),
        ]
        .into_iter()
        .filter(move |(n, _)| self.call.is_some() || !matches!(n, 2 | 3))
    }

    fn click(self, id: i32, tx: &Tx) {
        let action = match id {
            1 => Command::Open,
            2 if self.call.is_some() => Command::Mute,
            3 if self.call.is_some() => Command::Deafen,
            4 => Command::Quit,
            _ => return,
        };
        tx(Ev::Tray(action));
    }
}

#[derive(Default)]
pub struct Tray {
    current: Option<State>,
    item: Option<native::Item>,
}

impl Tray {
    pub fn update(&mut self, state: Option<State>, tx: &Tx) {
        if self.current == state {
            return;
        }
        let starting = self.current.is_none();
        self.current = state;
        match state {
            None => self.item = None,
            Some(s) if starting => {
                self.item = native::Item::new(s, tx.clone());
                if self.item.is_none() {
                    tx(Ev::Tray(Command::Changed));
                }
            }
            Some(s) => {
                if let Some(item) = &self.item {
                    item.update(s);
                }
            }
        }
    }

    pub fn ready(&self) -> bool {
        self.item.as_ref().is_some_and(|item| item.ready())
    }

    pub fn can_hide(&self, requested: bool) -> bool {
        requested && self.ready()
    }
}

/// The 32px entry in the bundled icon is already PNG. Both D-Bus and
/// Windows want premultiplied pixels, in different byte orders.
#[cfg(any(not(target_os = "macos"), test))]
fn pixels(s: State) -> Option<Vec<u32>> {
    let icon = include_bytes!("../../../assets/nyxr.ico");
    let entry = icon[6..].as_chunks::<16>().0.iter().take(icon[4] as usize).find(|e| e[0] == 32 && e[1] == 32)?;
    let len = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
    let at = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
    let rgba = image::load_from_memory(icon.get(at..at + len)?).ok()?.into_rgba8();
    if rgba.dimensions() != (32, 32) {
        return None;
    }
    Some(
        rgba.enumerate_pixels()
            .map(|(x, y, p)| {
                let r = (x as i32 - 24).pow(2) + (y as i32 - 8).pow(2);
                if s.unread && r <= 49 {
                    return if r < 36 { s.color | 0xff000000 } else { 0xff100c18 };
                }
                let [red, green, blue, a] = p.0;
                let part = |c: u8| (u32::from(c) * u32::from(a) / 255) as u8;
                u32::from_be_bytes([a, part(red), part(green), part(blue)])
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tray_is_optional_and_call_controls_follow_the_call() {
        let tray = Tray::default();
        assert!(!tray.can_hide(true));
        let mut state = State::default();
        assert_eq!(state.menu().collect::<Vec<_>>(), [(1, "Open nyxr"), (4, "Quit")]);
        let plain = pixels(state).unwrap();
        state.unread = true;
        state.color = 0xff993344;
        let marked = pixels(state).unwrap();
        assert_eq!(marked[8 * 32 + 24], state.color);
        assert_ne!(plain, marked);
        state.call = Some((false, true));
        assert_eq!(state.menu().map(|(_, s)| s).collect::<Vec<_>>(), ["Open nyxr", "Unmute", "Undeafen", "Quit"]);
    }
}
