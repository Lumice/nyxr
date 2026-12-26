//! When the program makes a sound of its own, and which. How they sound is in
//! voice/cues.rs.

use crate::app::App;
use crate::model::Id;
use crate::voice::{Cue, Cues};
use std::collections::HashSet;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// After joining, news about people who were there already comes in for a moment.
const SETTLE: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct Sounds {
    cues: Arc<Cues>,
    /// When each kind was last heard.
    last: Vec<(Cue, Instant)>,
    /// For scripts, which play nothing: what would have been heard.
    pub made: Vec<Cue>,
}

impl Sounds {
    pub fn cues(&self) -> Arc<Cues> {
        self.cues.clone()
    }

    /// Whether this is not too soon after the last of its kind. Many people or
    /// messages at once are one sound.
    pub(crate) fn due(&mut self, c: Cue, now: Instant) -> bool {
        let gap = match c {
            Cue::Message => 3000,
            Cue::Came | Cue::Went => 1500,
            _ => 0,
        };
        if self.last.iter().any(|(k, t)| *k == c && now < *t + Duration::from_millis(gap)) {
            return false;
        }
        self.last.retain(|(k, _)| *k != c);
        self.last.push((c, now));
        true
    }
}

impl App {
    pub fn cue(&mut self, c: Cue) {
        let on = if c == Cue::Message { self.cfg.message_sounds } else { self.cfg.call_sounds };
        if !on || self.cfg.sound_volume == 0 || !self.sounds.due(c, Instant::now()) {
            return;
        }
        let s = &mut self.sounds;
        s.cues.volume.store(self.cfg.sound_volume, Relaxed);
        if self.headless {
            return s.made.push(c);
        }
        s.cues.add(c);
        // A call that has the speakers open plays it, and then this does nothing.
        s.cues.alone(&self.cfg.out);
    }

    /// Lets the chosen loudness be heard.
    pub fn try_sounds(&mut self) {
        self.cue(if self.cfg.call_sounds { Cue::Unmute } else { Cue::Message });
    }

    /// The others in our call, once it is time to notice them come and go. A stage
    /// has too many listeners for that.
    pub fn company(&self) -> Option<HashSet<Id>> {
        let c = self.voice.call.as_ref().filter(|c| c.greeted.is_some_and(|t| t.elapsed() > SETTLE))?;
        if self.d.channels.get(&c.chan).is_some_and(|c| c.kind == 13) {
            return None;
        }
        let there = self.d.voices.values().filter(|v| v.channel_id == c.chan && v.user_id != self.d.me.id);
        Some(there.map(|v| v.user_id).collect())
    }

    /// Tells who came or went since `before`.
    pub fn compare(&mut self, before: Option<HashSet<Id>>) {
        let (Some(before), Some(now)) = (before, self.company()) else { return };
        if now.difference(&before).next().is_some() {
            self.cue(Cue::Came);
        }
        if before.difference(&now).next().is_some() {
            self.cue(Cue::Went);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_at_once_are_one_sound() {
        let (mut s, t) = (Sounds::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        assert!(s.due(Cue::Message, at(0)));
        assert!(!s.due(Cue::Message, at(2900)));
        assert!(s.due(Cue::Came, at(2900)), "another kind");
        assert!(s.due(Cue::Message, at(3000)));
        assert!(!s.due(Cue::Came, at(4000)));
        assert!(s.due(Cue::Mute, at(4000)) && s.due(Cue::Mute, at(4001)), "what we do ourselves always sounds");
    }
}
