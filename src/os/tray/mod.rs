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
pub struct CallAudio {
    pub server_mute: bool,
    pub server_deafen: bool,
    pub listen_only: bool,
    pub push_to_talk: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct State {
    pub call: Option<CallAudio>,
    pub muted: bool,
    pub deafened: bool,
    pub unread: bool,
    pub color: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CallSign {
    Waveform,
    Muted,
    Deafened,
}

impl State {
    fn menu(self) -> impl Iterator<Item = (i32, &'static str)> {
        [
            (1, "Open nyxr"),
            (2, if self.muted || self.deafened { "Unmute" } else { "Mute" }),
            (3, if self.deafened { "Undeafen" } else { "Deafen" }),
            (4, "Quit"),
        ]
        .into_iter()
    }

    fn call_sign(self) -> Option<CallSign> {
        self.call.map(|c| {
            if self.deafened || c.server_deafen {
                CallSign::Deafened
            } else if self.muted || c.server_mute || c.listen_only {
                CallSign::Muted
            } else {
                CallSign::Waveform
            }
        })
    }

    #[cfg(any(windows, all(unix, not(any(target_os = "macos", target_os = "android")))))]
    fn icon_changed(self, old: Self) -> bool {
        self.call_sign() != old.call_sign() || self.unread != old.unread || self.unread && self.color != old.color
    }

    fn tooltip(self) -> String {
        let mut tip = String::from("nyxr");
        let c = self.call.unwrap_or_default();
        if self.call.is_some() {
            tip.push_str(", in a call");
        }
        if c.server_mute {
            tip.push_str(", muted by a moderator");
        } else if c.listen_only {
            tip.push_str(", listen only");
        } else if self.muted {
            tip.push_str(", muted");
        } else if c.push_to_talk && !self.deafened && !c.server_deafen {
            tip.push_str(", push to talk");
        }
        if c.server_deafen {
            tip.push_str(", deafened by a moderator");
        } else if self.deafened {
            tip.push_str(", deafened");
        }
        if self.unread {
            tip.push_str(", unread");
        }
        tip
    }

    fn click(id: i32, tx: &Tx) {
        let action = match id {
            1 => Command::Open,
            2 => Command::Mute,
            3 => Command::Deafen,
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

#[cfg(any(windows, all(unix, not(any(target_os = "macos", target_os = "android"))), test))]
mod drawing;

#[cfg(any(windows, all(unix, not(any(target_os = "macos", target_os = "android"))), test))]
use drawing::pixels;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_is_optional_and_its_voice_menu_works_between_calls() {
        use std::sync::{mpsc, Arc};

        assert!(!Tray::default().can_hide(true));
        let labels = |s: State| s.menu().map(|(_, label)| label).collect::<Vec<_>>();
        let mut state = State::default();
        assert_eq!(labels(state), ["Open nyxr", "Mute", "Deafen", "Quit"]);
        state.muted = true;
        assert_eq!(labels(state), ["Open nyxr", "Unmute", "Deafen", "Quit"]);
        state.muted = false;
        state.deafened = true;
        assert_eq!(labels(state), ["Open nyxr", "Unmute", "Undeafen", "Quit"]);
        state.call = Some(CallAudio { server_mute: true, listen_only: true, ..Default::default() });
        assert_eq!(labels(state), ["Open nyxr", "Unmute", "Undeafen", "Quit"]);
        state.deafened = false;
        assert_eq!(labels(state), ["Open nyxr", "Mute", "Deafen", "Quit"]);

        let (send, events) = mpsc::channel();
        let tx: Tx = Arc::new(move |e| drop(send.send(e)));
        State::click(2, &tx);
        State::click(3, &tx);
        State::click(0, &tx);
        assert!(matches!(events.try_recv(), Ok(Ev::Tray(Command::Mute))));
        assert!(matches!(events.try_recv(), Ok(Ev::Tray(Command::Deafen))));
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn tooltip_says_what_the_call_and_voice_controls_are_doing() {
        let mut s = State::default();
        assert_eq!(s.tooltip(), "nyxr");
        s.muted = true;
        assert_eq!(s.tooltip(), "nyxr, muted");
        s.muted = false;
        s.deafened = true;
        s.unread = true;
        assert_eq!(s.tooltip(), "nyxr, deafened, unread");
        s.muted = true;
        s.call = Some(CallAudio::default());
        assert_eq!(s.tooltip(), "nyxr, in a call, muted, deafened, unread");

        s = State { call: Some(CallAudio { push_to_talk: true, ..Default::default() }), ..Default::default() };
        assert_eq!(s.tooltip(), "nyxr, in a call, push to talk");
        assert_eq!(s.call_sign(), Some(CallSign::Waveform));
        s.call = Some(CallAudio { server_mute: true, server_deafen: true, ..Default::default() });
        assert_eq!(s.tooltip(), "nyxr, in a call, muted by a moderator, deafened by a moderator");
        assert_eq!(s.call_sign(), Some(CallSign::Deafened));
        s.call = Some(CallAudio { listen_only: true, push_to_talk: true, ..Default::default() });
        assert_eq!(s.tooltip(), "nyxr, in a call, listen only");
        assert_eq!(s.call_sign(), Some(CallSign::Muted));
    }

    #[test]
    fn waveform_stays_below_the_unread_dot() {
        for (size, badge_width) in [(16, 9), (22, 13), (32, 19), (64, 37)] {
            let width = size as usize;
            let top = width * width / 2;
            let left = width - badge_width;
            let idle = State { unread: true, color: 0xffe85776, ..Default::default() };
            let plain = pixels(idle, size).unwrap();
            assert_ne!(pixels(State { unread: false, ..idle }, size).unwrap(), plain);
            assert_eq!(pixels(State { muted: true, deafened: true, ..idle }, size).unwrap(), plain);

            let active = State { call: Some(CallAudio::default()), ..idle };
            let waveform = pixels(active, size).unwrap();
            assert_eq!(waveform.len(), width * width);
            assert_ne!(waveform, plain);
            assert_eq!(waveform[..top], plain[..top]);
            assert_eq!(waveform[width / 4 * width + 3 * width / 4], idle.color);
            for row in (top..waveform.len()).step_by(width) {
                assert_eq!(waveform[row..row + left], plain[row..row + left]);
            }
        }
    }

    #[test]
    fn mute_and_deafen_fill_the_tile_and_leave_room_for_the_dot() {
        let light = |p: u32| {
            let [_, r, g, b] = p.to_be_bytes();
            r > 150 && g > 150 && b > 150
        };
        for size in [16, 22, 32, 64] {
            let width = size as usize;
            let active = State { call: Some(CallAudio::default()), color: 0xffe85776, ..Default::default() };
            let waveform = pixels(active, size).unwrap();
            let states = [State { muted: true, ..active }, State { deafened: true, ..active }];
            let [microphone, headphones] = states.map(|s| pixels(s, size).unwrap());
            assert_ne!(microphone, headphones);
            assert_eq!(pixels(State { muted: true, ..states[1] }, size).unwrap(), headphones);
            for (s, tile) in states.into_iter().zip([microphone, headphones]) {
                assert_eq!(tile.len(), width * width);
                assert_ne!(tile, waveform);
                let bright_rows = tile.chunks_exact(width).filter(|row| row.iter().copied().any(light)).count();
                assert!(bright_rows >= width * 2 / 3);

                let unread = pixels(State { unread: true, ..s }, size).unwrap();
                assert_eq!(unread[width * (width * 5 / 32) + width * 27 / 32], s.color);
                for (i, (&before, &after)) in tile.iter().zip(&unread).enumerate() {
                    if before != after {
                        assert!(i % width >= width * 23 / 32 && i / width < width.div_ceil(3));
                        assert!(!light(before));
                    }
                }
            }
        }
    }
}
