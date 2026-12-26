//! A short history of playback in this session. Keep no addresses, file data
//! or signed query strings. Ended files start from the beginning next time.
use super::Listening;
use crate::app::App;
use std::sync::atomic::Ordering::Relaxed;

#[derive(Default)]
pub(super) struct Positions(Vec<(u64, u64, u64)>);

impl Listening {
    pub fn position(&self, url: &str) -> Option<(u64, u64)> {
        if self.positions.0.is_empty() || url.is_empty() {
            return None;
        }
        let key = crate::images::media_key(url);
        self.positions.0.iter().find(|p| p.0 == key).map(|p| (p.1, p.2))
    }

    pub fn finished(&mut self, url: &str) {
        if !self.positions.0.is_empty() {
            let key = crate::images::media_key(url);
            self.positions.0.retain(|p| p.0 != key);
        }
    }

    pub fn remember(&mut self, url: &str, ms: u64, duration: u64, paused: bool) {
        if url.is_empty() || duration == 0 {
            return;
        }
        self.finished(url);
        if ms == 0 || ms >= duration || !paused && (duration < 60000 || ms < 3000 || duration - ms < 3000) {
            return;
        }
        if self.positions.0.len() >= 32 {
            self.positions.0.remove(0);
        }
        self.positions.0.push((crate::images::media_key(url), ms, duration));
    }
}

impl App {
    pub(super) fn stop_sound(&mut self, paused: bool) {
        if let Some(p) = self.player.take() {
            let pos = p.ctl.pos.load(Relaxed);
            let len = p.ctl.len.load(Relaxed);
            if pos != 0 {
                self.listening.remember(&p.url, (pos / 48) as u64, (len / 48) as u64, paused);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_long_unfinished_files_return_and_signed_urls_can_change() {
        let mut history = Listening::default();
        history.remember("film?ex=1&hm=old", 32100, 120000, false);
        history.remember("sound", 20000, 60000, false);
        history.remember("short", 10000, 30000, false);
        assert_eq!(history.position("film?ex=2&hm=new"), Some((32100, 120000)));
        assert_eq!(history.position("sound"), Some((20000, 60000)));
        assert_eq!(history.position("short"), None);
        history.remember("short", 10000, 30000, true);
        assert_eq!(history.position("short"), Some((10000, 30000)));
        history.finished("sound");
        history.remember("film?ex=3", 119000, 120000, false);
        assert!(history.position("sound").is_none());
        assert!(history.position("film?ex=1").is_none());
        for i in 0..50 {
            history.remember(&i.to_string(), 9000, 90000, false);
        }
        assert_eq!(history.positions.0.len(), 32);
        assert!(history.position("0").is_none());
    }
}
