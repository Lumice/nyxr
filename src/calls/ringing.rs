//! Outgoing invitations in direct messages. Only cancel our own outstanding
//! invitations on leave, never another participant's in a group.

use super::{Act, App, Cue, Id, InCall, Instant, RING};
use crate::app::Popup;
use serde_json::json;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Invitations {
    /// Confirmed by the gateway.
    ringing: Vec<Id>,
    /// Requested by this client.
    mine: Vec<Id>,
    next: Option<Instant>,
    until: Option<Instant>,
}

impl InCall {
    pub fn ringing(&self) -> bool {
        !self.invites.ringing.is_empty()
    }

    pub(super) fn ring_wake(&self) -> Option<Instant> {
        self.invites.next.or(self.invites.until)
    }
}

impl App {
    pub fn can_ring(&self, chan: Id, user: Id) -> bool {
        self.d.channels.get(&chan).is_some_and(|c| {
            matches!(c.kind, 1 | 3)
                && !self.net.http.dms_disabled
                && c.recipients.iter().any(|u| u.id == user && u.id != self.d.me.id && !u.bot)
                && !self.d.blocked(user)
                && !self.d.voices.values().any(|v| v.channel_id == chan && v.user_id == user)
        })
    }

    pub fn ring_items(&self, chan: Id) -> Vec<(String, Act)> {
        let Some(c) = self.voice.call.as_ref().filter(|c| c.chan == chan && c.guild == 0) else { return vec![] };
        let Some(ch) = self.d.channels.get(&chan) else { return vec![] };
        ch.recipients
            .iter()
            .filter(|u| self.can_ring(chan, u.id))
            .map(|u| {
                let on = c.invites.ringing.contains(&u.id);
                let name = self.d.user_name(u.id, 0);
                let text = if on { format!("Stop ringing {name}") } else { format!("Ring {name}") };
                (text, Act::RingPerson(chan, u.id, on))
            })
            .collect()
    }

    pub fn ring_menu(&mut self, chan: Id) {
        let items = self.ring_items(chan);
        if !items.is_empty() {
            self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
        }
    }

    pub fn ring_person(&mut self, chan: Id, u: Id, stop: bool) {
        if !self.can_ring(chan, u) {
            return;
        }
        let Some(c) = self.voice.call.as_mut().filter(|c| c.chan == chan) else { return };
        // The menu might still be open when the other person answers.
        if c.invites.ringing.contains(&u) != stop {
            return;
        }
        if stop {
            self.ring_request(chan, &[u], true);
        } else {
            self.invite_to_call(chan, vec![u]);
        }
    }

    pub(super) fn invite_to_call(&mut self, chan: Id, users: Vec<Id>) {
        let Some(c) = self.voice.call.as_mut().filter(|c| c.chan == chan && c.guild == 0) else { return };
        if users.is_empty() {
            return;
        }
        for &u in &users {
            if !c.invites.mine.contains(&u) {
                c.invites.mine.push(u);
            }
        }
        c.invites.until = Some(Instant::now() + RING);
        self.ring_request(chan, &users, false);
    }

    fn ring_request(&self, chan: Id, users: &[Id], stop: bool) {
        let endpoint = if stop { "stop-ringing" } else { "ring" };
        let users: Vec<_> = users.iter().map(Id::to_string).collect();
        self.net.fire("POST", format!("/channels/{chan}/call/{endpoint}"), Some(json!({"recipients":users})));
    }

    pub(super) fn stop_invites(&self, c: &InCall) {
        if !c.invites.mine.is_empty() {
            self.ring_request(c.chan, &c.invites.mine, true);
        }
    }

    pub(super) fn ringing_changed(&mut self, chan: Id, ringing: &[Id]) {
        let Some(c) = self.voice.call.as_mut().filter(|c| c.chan == chan && c.guild == 0) else { return };
        let pending = &mut c.invites;
        // Joining may create an empty call before the ring request arrives.
        pending.mine.retain(|u| !pending.ringing.contains(u) || ringing.contains(u));
        pending.ringing = ringing.iter().copied().filter(|u| *u != self.d.me.id).collect();
        if pending.mine.is_empty() {
            pending.next = None;
            pending.until = None;
        } else if pending.next.is_none() && pending.mine.iter().any(|u| pending.ringing.contains(u)) {
            pending.next = Some(Instant::now());
        }
    }

    pub(super) fn ring_tick(&mut self, now: Instant) {
        let Some(c) = self.voice.call.as_mut().filter(|c| c.ring_wake().is_some_and(|t| t <= now)) else { return };
        let pending = &mut c.invites;
        if pending.until.is_some_and(|t| now >= t) {
            pending.ringing.retain(|u| !pending.mine.contains(u));
            pending.mine.clear();
            pending.until = None;
            pending.next = None;
            return self.all();
        }
        if self.d.voices.values().any(|v| v.channel_id == c.chan && v.user_id != self.d.me.id) {
            pending.next = None;
            return;
        }
        pending.next = pending.until.map(|end| end.min(now + Duration::from_secs(3)));
        if !self.voice.deaf && !self.cfg.streamer {
            self.cue(Cue::Ring);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Channel, User, VoiceState};

    #[test]
    fn updates_do_not_restart_a_declined_call_but_ringing_again_does() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        a.d.me.id = 42;
        let call = |ringing| super::super::Ringing { channel_id: 7, message_id: 8, ringing, ..Default::default() };
        a.call_state(call(vec![42]), false);
        assert!(a.voice.ring.is_some());
        a.ignore();
        a.call_state(call(vec![42]), false);
        assert!(a.voice.ring.is_none());
        a.call_state(call(vec![]), false);
        a.call_state(call(vec![42]), false);
        assert!(a.voice.ring.is_some());
    }

    #[test]
    fn only_absent_recipients_can_be_rung_and_a_reply_stops_the_tone() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        let recipients = [42, 43, 44].map(|id| User { id, bot: id == 44, ..Default::default() }).to_vec();
        a.d.channels.insert(7, Channel { id: 7, kind: 3, recipients, ..Default::default() });
        a.join(7);
        assert!(a.can_ring(7, 42) && !a.can_ring(7, 44) && !a.can_ring(7, 45));
        a.ring_person(7, 42, false);
        a.ringing_changed(7, &[]);
        a.ringing_changed(7, &[42, 43]);
        assert_eq!(a.voice.call.as_ref().unwrap().invites.mine, [42]);
        let now = Instant::now();
        a.ring_tick(now);
        assert_eq!(a.sounds.made, [Cue::Ring]);
        a.voice_state(VoiceState { channel_id: 7, user_id: 42, connection_id: "peer".into(), ..Default::default() });
        assert!(!a.can_ring(7, 42));
        a.ring_tick(now + Duration::from_secs(4));
        assert_eq!(a.sounds.made, [Cue::Ring]);
        a.ringing_changed(7, &[43]);
        assert!(a.voice.call.as_ref().unwrap().invites.mine.is_empty());
        a.ringing_changed(7, &[]);
        assert!(matches!(a.ring_items(7)[0].1, Act::RingPerson(7, 43, false)));
    }
}
