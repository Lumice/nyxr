//! An audio-only participant has a place in the grid, but no video subscription.

use super::{Act, App, Canvas, Face, Rect, Screen, Sign};
use crate::model::User;
use std::sync::Arc;

impl App {
    pub fn call_grid(&mut self) {
        if self.voice.call.as_ref().is_some_and(|c| c.live) {
            self.show_grid(true);
        }
    }

    pub(super) fn include_people(&self, tiles: &mut Vec<Arc<Screen>>, old: &[Arc<Screen>]) {
        let Some(c) = &self.voice.call else { return };
        let mut seen: std::collections::HashSet<_> = tiles.iter().filter(|s| s.camera).map(|s| s.user).collect();
        let mut portrait = |user, conn: &str| {
            if seen.insert(user) {
                let found = old.iter().find(|t| t.portrait && t.conn == conn && t.user == user);
                tiles.push(found.cloned().unwrap_or_else(|| Screen::portrait(conn, user)));
            }
        };
        portrait(self.d.me.id, &c.conn);
        for v in self.d.in_voice(c.chan) {
            portrait(v.user_id, &v.connection_id);
        }
    }

    pub fn speakers_changed(&mut self) {
        if let Some(w) = self.watch.as_ref().filter(|w| w.everyone) {
            self.dirty = self.dirty.union(&w.all);
        }
    }

    /// The caller's picture or live camera, with the same marks as in the sidebar.
    pub(super) fn person_tile(&mut self, cv: &mut Canvas, r: Rect, s: &Screen) {
        let Some(call) = &self.voice.call else { return };
        let guild = call.guild;
        let me = s.user == self.d.me.id;
        let state = self.d.voices.get(if s.local { &call.conn } else { &s.conn });
        let deaf = (me && self.voice.deaf) || state.is_some_and(|v| v.deaf || v.self_deaf);
        let mute = (me && self.voice.muted) || state.is_some_and(|v| v.mute || v.self_mute);
        let mark = if deaf {
            Some(Sign::Deaf)
        } else if mute {
            Some(Sign::Muted)
        } else if !me && self.volume(s.user) == 0 {
            Some(Sign::MutedHere)
        } else {
            None
        };
        let talks = self.voice.talking.contains(&s.user) && !mute && !deaf;
        let t = self.theme.clone();
        let c = &t.colors;
        let old = cv.push_clip(r);
        let gap = self.px(8.);
        let h = self.px(24.);
        let rad = self.px(t.shape.radius as f32);
        if s.portrait {
            cv.rrect(r, rad, if self.hot(&r) { c.hover } else { c.bg });
            let room = r.h - h - 2 * gap;
            let size = (room * 2 / 3).min(r.w / 2).min(self.px(150.));
            if size > 0 {
                let a = Rect::new(r.x + (r.w - size) / 2, r.y + gap + (room - size) / 2, size, size);
                if talks {
                    let ring = a.inset(-self.px(3.));
                    cv.rrect(ring, ring.w * self.round() / 100, c.accent);
                }
                let user = if me {
                    self.d.me.clone()
                } else {
                    self.d.users.get(&s.user).cloned().unwrap_or(User { id: s.user, ..Default::default() })
                };
                self.avatar(cv, a, &user, guild);
            }
        } else if talks {
            cv.outline(r, rad, self.px(3.), c.accent);
        }
        let name = self.d.user_name(s.user, guild);
        let sw = mark.map_or(0, |sign| self.sign_w(sign));
        let width = (self.tw(&name, Face::Small) + 2 * gap + sw).min(r.w - 2 * gap);
        let x = if s.portrait { r.x + (r.w - width) / 2 } else { r.x + gap };
        let label = Rect::new(x, r.bottom() - h - gap, width, h);
        if !s.portrait {
            cv.rrect(label, rad, c.sidebar);
        }
        self.txt(cv, &name, x + gap, label.y + h / 2, width - sw - gap * 2, Face::Small, c.bright);
        if let Some(sign) = mark {
            self.sign(cv, sign, Rect::new(label.right() - sw, label.y, sw, h), Face::Small, c.muted);
        }
        cv.clip = old;
    }

    pub(super) fn grid_act(&self, everyone: bool) -> (Sign, Act) {
        if everyone {
            (Sign::CallGrid, Act::CallGrid)
        } else {
            (Sign::Cameras, Act::Cameras)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Channel, VoiceState};

    #[test]
    fn camera_grid_keeps_following_cameras_when_only_a_screen_is_left() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        a.d.me.id = 42;
        a.d.channels.insert(7, Channel { id: 7, kind: 1, ..Default::default() });
        a.join(7);
        a.pretend(vec![]);
        let peer = |video| VoiceState {
            user_id: 43,
            channel_id: 7,
            self_stream: true,
            self_video: video,
            connection_id: "peer".into(),
            ..Default::default()
        };
        a.voice_state(peer(false));
        a.watch("peer");
        a.voice_state(peer(true));
        assert!(!a.watch.as_ref().unwrap().grid);
        a.show_cameras();
        assert_eq!(a.watch.as_ref().unwrap().tiles.len(), 2);
        a.voice_state(peer(false));
        assert_eq!(a.watch.as_ref().unwrap().tiles.len(), 1);
        a.voice_state(peer(true));
        let w = a.watch.as_ref().unwrap();
        assert!(w.grid && w.tiles.len() == 2);
        assert_eq!(a.watch_keys(), serde_json::json!(["dm:7:peer"]));
    }

    #[test]
    fn portraits_need_no_decoder_and_follow_camera_changes() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        a.d.me.id = 42;
        a.d.channels.insert(7, Channel { id: 7, kind: 1, ..Default::default() });
        a.join(7);
        a.pretend(vec![]);
        let person = |id, video| VoiceState {
            user_id: 43,
            channel_id: id,
            self_video: video,
            connection_id: "peer".into(),
            ..Default::default()
        };
        a.voice_state(person(7, false));
        a.call_grid();
        let w = a.watch.as_ref().unwrap();
        assert_eq!(w.tiles.len(), 2);
        assert!(w.tiles.iter().all(|s| s.portrait));
        assert_eq!(a.watch_keys(), serde_json::json!([]));
        a.select_tile(1);
        assert!(!a.watch.as_ref().unwrap().grid);
        a.voice_state(person(7, true));
        let w = a.watch.as_ref().unwrap();
        assert!(w.grid && w.everyone && w.tiles.iter().any(|s| s.user == 43 && !s.portrait));
        a.voice_state(person(0, false));
        assert_eq!(a.watch.as_ref().unwrap().tiles.len(), 1);
    }
}
