//! Who is watching our own screen. Voice updates carry the list of
//! screens each connection is watching, including in direct messages.

use super::App;
use crate::app::{Act, Popup};

impl App {
    pub fn viewers_changed(&mut self) {
        let Some(c) = self.voice.call.as_mut().filter(|c| c.sending) else { return };
        let key = crate::watch::key(c.guild, c.chan, &c.conn);
        c.viewers.clear();
        for v in self.d.voices.values() {
            if v.channel_id == c.chan && v.user_id != self.d.me.id && v.viewer_stream_keys.contains(&key) {
                c.viewers.push(v.user_id);
            }
        }
        c.viewers.sort_unstable();
        c.viewers.dedup();
        if let Some(Popup::Menu { items, x, y }) = &self.popup {
            if matches!(items.first(), Some((_, Act::Viewer(_)))) {
                self.show_viewers((*x, *y));
            }
        }
    }

    pub fn show_viewers(&mut self, (x, y): (i32, i32)) {
        let Some(c) = self.voice.call.as_ref().filter(|c| c.sending && !c.viewers.is_empty()) else {
            self.popup = None;
            return;
        };
        let mut items: Vec<_> = c.viewers.iter().map(|&u| (self.d.user_name(u, c.guild), Act::Viewer(u))).collect();
        items.sort_by_cached_key(|(name, _)| name.to_lowercase());
        self.popup = Some(Popup::Menu { x, y, items });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Id, VoiceState};

    #[test]
    fn only_people_watching_this_screen_count_once() {
        let (mut a, _) = super::super::tests::sharing();
        a.d.me.id = 5;
        let watching = |conn: &str, user: Id, chan: Id, key: &str| VoiceState {
            user_id: user,
            connection_id: conn.into(),
            channel_id: chan,
            viewer_stream_keys: vec![key.into()],
            ..Default::default()
        };
        let key = "3:1:here";
        a.voice_state(watching("me", 5, 1, key));
        a.voice_state(watching("away", 6, 2, key));
        a.voice_state(watching("other", 7, 1, "3:1:there"));
        a.voice_state(watching("phone", 8, 1, key));
        a.voice_state(watching("desk", 8, 1, key));
        assert_eq!(a.voice.call.as_ref().unwrap().viewers, [8]);
        a.act(Act::Viewers);
        a.voice_state(watching("desk", 8, 0, ""));
        assert!(matches!(a.popup, Some(Popup::Menu { .. })));
        a.voice_state(watching("phone", 8, 1, ""));
        assert!(a.popup.is_none());
        assert!(a.voice.call.as_ref().unwrap().viewers.is_empty());
    }
}
