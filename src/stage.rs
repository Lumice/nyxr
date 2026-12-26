//! Stage channels: a few people speak and everyone else listens. Everyone comes in as
//! a listener. The list comes separately, on request.

use crate::admin::{ask, req, sure};
use crate::app::{Act, App, Data};
use crate::icons::Sign;
use crate::model::*;
use crate::voice::Cue;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const ASK: u8 = 32;
const MODERATE: u8 = 55;

/// What Fluxer tells about stages.
pub enum StageEv {
    /// It goes on, or is over.
    Live(Live, bool),
    Counts(Vec<Count>),
    /// Everyone to be shown in a channel.
    People(People),
    Audience(crate::audience::Update),
    Queued(Queued),
}

/// A stage that is going on.
#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Live {
    #[serde(deserialize_with = "oid")]
    channel_id: Id,
    #[serde(deserialize_with = "nul")]
    topic: String,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Count {
    #[serde(deserialize_with = "oid")]
    channel_id: Id,
    #[serde(deserialize_with = "nul")]
    listener_count: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct People {
    #[serde(deserialize_with = "oid")]
    guild_id: Id,
    #[serde(deserialize_with = "oid")]
    channel_id: Id,
    #[serde(deserialize_with = "nul")]
    voice_states: Vec<VoiceState>,
}

/// So many want in that we have to ask again later.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Queued {
    #[serde(deserialize_with = "oid")]
    channel_id: Id,
    #[serde(deserialize_with = "nul")]
    retry_after_ms: u64,
}

/// A stage channel where something is going on.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Stage {
    /// What it is about, once it has started.
    pub topic: Option<String>,
    pub listeners: u32,
}

/// What someone does in a stage.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    Listens,
    /// Wants to speak.
    Asks,
    /// Was asked to speak and has not answered.
    Invited,
    Speaks,
}

impl VoiceState {
    pub fn part(&self) -> Part {
        match (self.suppress, self.request_to_speak_timestamp.is_empty()) {
            (true, true) => Part::Listens,
            (true, false) => Part::Asks,
            (false, false) => Part::Invited,
            (false, true) => Part::Speaks,
        }
    }
}

impl Data {
    /// Whether we may start a stage and decide who speaks.
    pub fn runs_stage(&self, chan: Id) -> bool {
        let may = |b| self.can_in(chan, b);
        may(MODERATE) || may(crate::admin::CHANNELS) && may(22) && may(24)
    }
    /// Whether we may pick speakers.
    fn picks(&self, chan: Id) -> bool {
        self.can_in(chan, MODERATE) || self.can_in(chan, 22)
    }

    fn stage_up(&mut self, chan: Id, f: impl FnOnce(&mut Stage)) {
        let s = self.stages.entry(chan).or_default();
        f(s);
        if *s == Stage::default() {
            self.stages.remove(&chan);
        }
    }

    /// Takes in the stages of a server that just came in.
    pub fn put_stages(&mut self, live: Vec<Live>, counts: Vec<Count>) {
        for l in live {
            self.stage_up(l.channel_id, |s| s.topic = Some(l.topic));
        }
        for c in counts {
            self.stage_up(c.channel_id, |s| s.listeners = c.listener_count);
        }
    }

    /// Who stands below a stage: those who speak first, then those who are about to.
    pub fn on_stage(&self, chan: Id) -> Vec<&VoiceState> {
        let mut v = self.in_voice(chan);
        v.retain(|v| v.part() != Part::Listens || v.user_id == self.me.id);
        v.sort_by_key(|v| match v.part() {
            Part::Speaks => 0,
            Part::Invited => 1,
            Part::Asks => 2,
            Part::Listens => 3,
        });
        v
    }
}

/// How the row of someone in a stage ends, unless they speak.
pub fn word(p: Part) -> &'static str {
    match p {
        Part::Listens => "listens",
        Part::Asks => "hand up",
        Part::Invited => "invited",
        Part::Speaks => "",
    }
}

fn change(g: Id, who: &str, chan: Id, mut b: Value) -> Act {
    b["channel_id"] = json!(chan.to_string());
    Act::Do(Box::new(req("PATCH", format!("/guilds/{g}/voice-states/{who}"), b, "")))
}

impl App {
    /// What we do in the stage we are in, or None when we are in none.
    pub fn my_part(&self) -> Option<Part> {
        let c = self.voice.call.as_ref()?;
        if self.d.channels.get(&c.chan)?.kind != 13 {
            return None;
        }
        Some(self.d.voices.get(&c.conn).map_or(Part::Listens, VoiceState::part))
    }

    pub fn stage_ev(&mut self, e: StageEv) {
        match e {
            StageEv::Live(l, on) => self.d.stage_up(l.channel_id, |s| s.topic = on.then_some(l.topic)),
            StageEv::Counts(v) => self.d.put_stages(vec![], v),
            StageEv::Audience(u) => self.audience_update(u),
            StageEv::People(p) => {
                let me = self.d.me.id;
                self.d.voices.retain(|_, v| v.channel_id != p.channel_id || v.user_id == me);
                for v in p.voice_states {
                    self.d.heard_of(VoiceState { guild_id: p.guild_id, channel_id: p.channel_id, ..v });
                }
                self.viewers_changed();
                self.check_watch();
            }
            StageEv::Queued(q) => {
                if let Some(c) = self.voice.call.as_mut().filter(|c| c.chan == q.channel_id) {
                    // Not all at the same moment.
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                    let more = now.map_or(0, |d| u64::from(d.subsec_micros() % 250));
                    c.queued = Some(Instant::now() + Duration::from_millis(q.retry_after_ms.min(600_000) + more));
                    c.until = None;
                }
            }
        }
        self.all();
    }

    /// Tells us when what we may do in a stage changed.
    pub fn part_changed(&mut self, was: Option<Part>) {
        let (Some(was), Some(now)) = (was, self.my_part()) else { return };
        if was == now {
            return;
        }
        match now {
            Part::Speaks => self.cue(Cue::Unmute),
            Part::Invited => {
                self.cue(Cue::Came);
                let name = self.voice.call.as_ref().map(|c| self.d.chan_name(c.chan)).unwrap_or_default();
                if !self.focused {
                    self.tell("You are invited to speak", &name);
                }
            }
            _ if was == Part::Speaks => self.cue(Cue::Mute),
            _ => {}
        }
    }

    /// The word and the buttons in the bar while we are in a stage and don't speak.
    pub fn stage_bar(&self, part: Part) -> (&'static str, Vec<(Sign, Act, bool)>) {
        // Before we are let in there is nothing to ask for.
        let Some(c) = self.voice.call.as_ref().filter(|c| self.d.voices.contains_key(&c.conn)) else {
            return ("", vec![]);
        };
        let to = |b| change(c.guild, "@me", c.chan, b);
        let live = self.d.stages.get(&c.chan).is_some_and(|s| s.topic.is_some());
        let speak = (Sign::Speak, to(json!({"suppress": false})), true);
        let v = match part {
            Part::Speaks => vec![],
            Part::Invited => vec![speak, (Sign::Decline, to(json!({"suppress": true})), false)],
            _ if self.d.quiet_until(c.chan) > 0 => vec![],
            _ if self.d.picks(c.chan) => vec![speak],
            Part::Asks => vec![(Sign::LowerHand, to(json!({"request_to_speak_timestamp": null})), true)],
            Part::Listens if live && self.d.can_in(c.chan, ASK) => {
                vec![(Sign::RaiseHand, to(json!({"request_to_speak_timestamp": iso(crate::now())})), false)]
            }
            Part::Listens => vec![],
        };
        (if part == Part::Invited { "invited" } else { "" }, v)
    }

    /// What can be done with someone in a stage, or with ourselves.
    pub fn stage_items(&self, at: &VoiceState) -> Vec<(String, Act)> {
        let (chan, me) = (at.channel_id, at.user_id == self.d.me.id);
        let to = |suppress: bool| {
            let who = if me { "@me".into() } else { at.user_id.to_string() };
            change(at.guild_id, &who, chan, json!({"suppress": suppress}))
        };
        let part = at.part();
        if me {
            let ours = self.my_part() == Some(Part::Speaks);
            return if ours { vec![("Stop speaking".into(), to(true))] } else { vec![] };
        }
        if !self.d.picks(chan) {
            return vec![];
        }
        match part {
            Part::Speaks => vec![("Move to the audience".into(), to(true))],
            Part::Invited => vec![("Take back the invitation".into(), to(true))],
            Part::Asks => vec![("Invite to speak".into(), to(false)), ("Lower their hand".into(), to(true))],
            Part::Listens => vec![],
        }
    }

    /// What someone who runs a stage can do with the channel.
    pub fn stage_menu(&self, chan: Id) -> Vec<(String, Act)> {
        if self.d.channels.get(&chan).is_none_or(|c| c.kind != 13) || !self.d.runs_stage(chan) {
            return vec![];
        }
        let path = format!("/stage-instances/{chan}");
        match self.d.stages.get(&chan).and_then(|s| s.topic.as_ref()) {
            Some(t) => vec![
                (
                    "Change what it is about".into(),
                    ask("What is this stage about?".into(), t, "", "topic", req("PATCH", path.clone(), json!({}), "")),
                ),
                (
                    "End the stage".into(),
                    sure(
                        format!("End the stage in {} for everyone", self.d.chan_name(chan)),
                        req("DELETE", path, Value::Null, ""),
                    ),
                ),
            ],
            None => {
                let r = req("POST", "/stage-instances".into(), json!({"channel_id": chan.to_string()}), "");
                vec![("Start the stage".into(), ask("What is this stage about?".into(), "", "", "topic", r))]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_sync_removes_a_departed_speakers_picture() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        a.d.me.id = 42;
        a.d.channels.insert(7, Channel { id: 7, guild_id: 3, kind: 13, ..Default::default() });
        a.join(7);
        let speaker = VoiceState { user_id: 43, connection_id: "peer".into(), self_stream: true, ..Default::default() };
        let sync = |voice_states| StageEv::People(People { guild_id: 3, channel_id: 7, voice_states });
        a.stage_ev(sync(vec![speaker]));
        a.watch("peer");
        assert!(a.watch.is_some());
        a.stage_ev(sync(vec![]));
        assert!(a.watch.is_none());
    }

    #[test]
    fn speakers_come_first_and_the_audience_is_left_out() {
        let mut d = Data { me: User { id: 9, ..Default::default() }, ..Default::default() };
        for (u, suppress, asked) in
            [(1, true, ""), (2, true, "2026"), (3, false, ""), (4, false, "2026"), (9, true, "")]
        {
            let v = json!({"user_id": u.to_string(), "channel_id": "7", "connection_id": u.to_string(), "suppress": suppress,
                           "request_to_speak_timestamp": if asked.is_empty() { Value::Null } else { json!(asked) }});
            d.heard_of(serde_json::from_value(v).unwrap());
        }
        let who: Vec<Id> = d.on_stage(7).iter().map(|v| v.user_id).collect();
        assert_eq!(who, [3, 4, 2, 9]);
        assert_eq!(d.voices["4"].part(), Part::Invited);
    }

    #[test]
    fn a_stage_without_anything_is_forgotten() {
        let mut d = Data::default();
        let live = serde_json::from_str(r#"{"channel_id": "7", "topic": "Birds", "guild_id": "1"}"#).unwrap();
        let count = |n: Value| serde_json::from_value(json!({"channel_id": "7", "listener_count": n})).unwrap();
        d.put_stages(vec![live], vec![count(json!(4))]);
        assert_eq!(d.stages[&7], Stage { topic: Some("Birds".into()), listeners: 4 });
        d.stage_up(7, |s| s.topic = None);
        d.put_stages(vec![], vec![count(Value::Null)]);
        assert!(d.stages.is_empty());
    }
}
