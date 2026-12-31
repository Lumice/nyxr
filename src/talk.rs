//! The own voice: push to talk, how loud it is sent, and trying the microphone.

use crate::admin::Line;
use crate::app::{Act, App, Popup};
use crate::canvas::Rect;
use crate::me::{Flip, Page};
use crate::model::Id;
use crate::net::Ev;
use crate::voice::Check;

/// Loudnesses that are not a person's. No user has such an ID.
pub const MIC: Id = 1;
pub const SOUNDS: Id = 2;
pub const NOISE: Id = 3;
pub const OUTPUT: Id = 4;

/// Speaking without holding a key.
const VAD: u8 = 25;

/// What is going on in the settings.
#[derive(Default)]
pub struct Talk {
    /// The microphone being tried, and how loud it is.
    pub check: Option<Check>,
    level: f32,
    /// Where that is drawn.
    pub meter: Rect,
    /// Whether the next key becomes the one to hold.
    choosing: bool,
    held: bool,
}

/// Keys that write nothing and do nothing else here, so that holding one is safe.
/// These are the names winit gives to places on the keyboard.
fn can_hold(key: &str) -> bool {
    let f = key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok());
    f.is_some()
        || matches!(
            key,
            "ControlLeft" | "ControlRight" | "ShiftLeft" | "ShiftRight" | "AltLeft" | "AltRight" | "SuperLeft"
        )
        || matches!(key, "SuperRight" | "CapsLock" | "ScrollLock" | "NumLock" | "Pause" | "Insert" | "ContextMenu")
}

/// What people call such a key.
pub(crate) fn key_name(key: &str) -> String {
    for (end, side) in [("Left", "Left"), ("Right", "Right")] {
        if let Some(k) = key.strip_suffix(end) {
            let k = match k {
                "Control" => "Ctrl",
                "Super" if cfg!(target_os = "macos") => "Command",
                "Alt" if cfg!(target_os = "macos") => "Option",
                k => k,
            };
            return format!("{side} {k}");
        }
    }
    match key {
        "ContextMenu" => "Menu".into(),
        "CapsLock" => "Caps Lock".into(),
        "ScrollLock" => "Scroll Lock".into(),
        "NumLock" => "Num Lock".into(),
        k => k.into(),
    }
}

impl App {
    /// Whether a key has to be held in this channel. Some channels demand it.
    pub fn must_hold(&self, chan: Id) -> bool {
        let voice = self.d.channels.get(&chan).is_some_and(|c| c.kind == 2);
        self.cfg.push && !self.touch.on || voice && !self.d.can_in(chan, VAD)
    }

    /// The hint in the bar of a call.
    pub fn hold_hint(&self, chan: Id) -> String {
        let listens = self.my_part().is_some_and(|p| p != crate::stage::Part::Speaks);
        if listens || !self.must_hold(chan) || self.voice.muted || self.voice.deaf {
            return String::new();
        }
        format!("hold {}", key_name(&self.cfg.talk_key))
    }

    /// A key went down or up. Says whether that was all it was for.
    pub fn hold_key(&mut self, key: &str, down: bool) -> bool {
        if self.talk.choosing && !self.on_voice_page() {
            self.talk.choosing = false;
        }
        if self.talk.choosing && down {
            self.talk.choosing = false;
            if can_hold(key) {
                // The old key's release will no longer match.
                self.let_go();
                self.cfg.talk_key = key.into();
                self.cfg.save();
            } else if key != "Escape" {
                self.say("Take a key that writes nothing, such as Right Ctrl or F9.");
            }
            self.all();
            return true;
        }
        if key == self.cfg.talk_key && down != self.talk.held {
            self.hold(down);
        }
        false
    }

    fn hold(&mut self, on: bool) {
        self.talk.held = on;
        if let Some(s) = self.sound() {
            s.hold(on);
        }
    }

    /// Without the keyboard we wouldn't hear about the key being let go.
    pub fn let_go(&mut self) {
        if self.talk.held {
            self.hold(false);
        }
    }

    /// How loud the microphone is that is being tried.
    pub fn trying(&self) -> Option<f32> {
        self.talk.check.as_ref().map(|_| self.talk.level)
    }

    pub fn holding(&self) -> bool {
        self.talk.held
    }

    pub fn choose_key(&mut self) {
        self.talk.choosing = !self.talk.choosing;
        self.all();
    }

    pub fn set_push(&mut self) {
        self.cfg.push = !self.cfg.push;
        self.push_now();
    }

    /// Tells the call whether a key has to be held where it is now.
    pub fn push_now(&self) {
        if let (Some(s), Some(c)) = (self.sound(), &self.voice.call) {
            s.push(self.must_hold(c.chan));
        }
    }

    pub fn set_gain(&self) {
        if let Some(s) = self.sound() {
            s.gain(self.cfg.gain);
        }
        if let Some(c) = &self.talk.check {
            c.gain(self.cfg.gain);
        }
    }

    fn on_voice_page(&self) -> bool {
        matches!(self.popup, Some(Popup::Settings { page: Page::Voice, .. }))
    }

    /// How much of the noise to take out, in percent.
    pub fn strength(&self) -> i32 {
        if self.cfg.clean {
            self.cfg.strength
        } else {
            0
        }
    }

    /// Starts and stops trying the microphone.
    pub fn try_mic(&mut self) {
        self.talk.level = 0.0;
        if self.talk.check.take().is_none() {
            let (ports, tx) = (self.choice(0).ports, self.net.tx.clone());
            self.talk.check = Some(Check::start(ports, self.strength(), self.cfg.gain, move |l| tx(Ev::Level(l))));
        }
        self.all();
    }

    /// Follows a change of the microphone or of what is done to its sound.
    pub fn retry_mic(&mut self) {
        if self.talk.check.is_some() {
            self.talk.check = None;
            self.try_mic();
        }
    }

    pub fn level(&mut self, l: Result<f32, String>) {
        if !self.on_voice_page() {
            // Nobody looks any more.
            self.talk.check = None;
        }
        if self.talk.check.is_none() {
            return;
        }
        match l {
            Ok(l) => {
                self.talk.level = l;
                self.dirty = self.dirty.union(&self.talk.meter);
            }
            Err(e) => {
                self.talk.check = None;
                self.say(format!("The microphone can't be used: {e}."));
                self.all();
            }
        }
    }

    /// The rows about it in the settings.
    pub fn talk_rows(&self) -> Vec<Line> {
        let trying = self.trying();
        let mut v = vec![
            Line { text: "Microphone volume".into(), slide: Some(MIC), ..Default::default() },
            Line {
                text: "Test the microphone".into(),
                level: trying,
                acts: vec![(if trying.is_some() { "Stop" } else { "Start" }, Act::TryMic)],
                ..Default::default()
            },
            Line {
                text: "Push to talk".into(),
                hint: "Others hear you only while you hold a key.".into(),
                on: Some(self.cfg.push),
                main: Some(Act::Flip(Flip::Push)),
                ..Default::default()
            },
        ];
        if self.touch.on {
            v.pop();
            return v;
        }
        if self.cfg.push {
            let choosing = self.talk.choosing;
            v.push(Line {
                text: "Key to hold".into(),
                now: if choosing { "Press a key".into() } else { key_name(&self.cfg.talk_key) },
                acts: vec![(if choosing { "Cancel" } else { "Change" }, Act::TalkKey)],
                ..Default::default()
            });
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_the_talk_key_while_held_releases_the_microphone() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        a.cfg.push = true;
        a.open_settings(Page::Voice);
        a.hold_key("ControlRight", true);
        assert!(a.holding());
        a.choose_key();
        assert!(a.hold_key("F9", true));
        a.hold_key("ControlRight", false);
        assert!(!a.holding());
        a.hold_key("F9", true);
        assert!(a.holding());
    }

    #[test]
    fn only_keys_that_do_nothing_else_can_be_held() {
        for k in ["ControlRight", "F1", "F24", "CapsLock", "Pause", "AltLeft"] {
            assert!(can_hold(k), "{k}");
        }
        for k in ["Space", "KeyF", "Enter", "Escape", "Fn", "Backspace", "Digit1", "Tab", ""] {
            assert!(!can_hold(k), "{k}");
        }
        assert_eq!(
            ["ControlRight", "AltLeft", "F9", "ContextMenu"].map(key_name),
            ["Right Ctrl", if cfg!(target_os = "macos") { "Left Option" } else { "Left Alt" }, "F9", "Menu"]
        );
    }
}
