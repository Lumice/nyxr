//! Voice as the person sees it: who is in which channel, joining and leaving,
//! calls that ring, and the bar at the bottom of the sidebar. The sound itself is
//! in voice/.

mod playback;
pub mod quality;
mod ringing;
mod viewers;

use crate::admin::req;
use crate::app::{Act, App, Data, Hit};
use crate::canvas::{Canvas, Color, Rect};
use crate::icons::Sign;
use crate::model::*;
use crate::net::Ev;
use crate::talk::{MIC, NOISE, OUTPUT, SOUNDS};
use crate::view::display::{Change, SATURATION};
use crate::view::Face;
use crate::voice::{self, Choice, Cue, Grant, News, Ports};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CONNECT: u8 = 20;
const SPEAK: u8 = 21;
const STREAM: u8 = 9;
const MUTE: u8 = 22;
const MOVE: u8 = 24;

/// The loudest someone can be made, in percent.
const MAX: i32 = 200;

/// How long Fluxer may take to answer a request to join.
const ANSWER: Duration = Duration::from_secs(12);
/// How long a call rings.
const RING: Duration = Duration::from_secs(30);

/// Fluxer's answer to joining: where the voice server is, and the way in.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Way {
    #[serde(deserialize_with = "nul")]
    token: String,
    #[serde(deserialize_with = "nul")]
    endpoint: String,
    #[serde(deserialize_with = "nul")]
    connection_id: String,
    #[serde(deserialize_with = "oid")]
    channel_id: Id,
    #[serde(deserialize_with = "nul")]
    e2ee_key: Option<String>,
}

/// A call in a direct message or group.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Ringing {
    #[serde(deserialize_with = "oid")]
    pub channel_id: Id,
    #[serde(deserialize_with = "oid")]
    pub message_id: Id,
    #[serde(deserialize_with = "ids")]
    pub ringing: Vec<Id>,
    pub voice_states: Option<Vec<VoiceState>>,
    #[serde(deserialize_with = "nul")]
    pub unavailable: bool,
}

/// The call this client is in.
pub struct InCall {
    pub chan: Id,
    pub guild: Id,
    /// Fluxer's name for our part in it. Empty until it has answered.
    pub conn: String,
    /// Which call this is, so that news from an earlier one is told apart.
    no: u64,
    sound: Option<voice::Call>,
    invites: ringing::Invitations,
    /// Whether sound goes through.
    pub live: bool,
    broken: bool,
    /// A moderator moved us. The old connection is gone until Fluxer sends another.
    moved: bool,
    /// Includes the picker. Only the current request may turn self_stream on.
    share: Option<u64>,
    sending: bool,
    viewers: Vec<Id>,
    /// Our screen as the others see it, and where the window shows it.
    own: Option<Arc<voice::Screen>>,
    own_at: Rect,
    quality_label: String,
    pub screen_sound: bool,
    camera: Option<u64>,
    pub preview: Option<Arc<voice::Screen>>,
    video: bool,
    /// Fluxer has seen the current publication. Earlier off updates can arrive late.
    camera_seen: bool,
    share_seen: bool,
    /// Since when we have been told that we are in it.
    pub greeted: Option<Instant>,
    /// First connection in this channel, including time spent reconnecting.
    since: Option<Instant>,
    minutes: u64,
    ping: Option<u64>,
    /// When to stop waiting for Fluxer's answer.
    pub until: Option<Instant>,
    /// When to ask again to be let into a full stage.
    pub queued: Option<Instant>,
}

impl InCall {
    /// Leave the old room now. Its thread may still have news on the way.
    fn wait_for_room(&mut self, chan: Id, no: u64) {
        self.sound = None;
        self.moved = false;
        self.stop_camera();
        self.stop_share();
        (self.chan, self.no, self.live, self.broken) = (chan, no, false, false);
        self.greeted = None;
        (self.since, self.minutes, self.ping) = (None, 0, None);
        self.queued = None;
        self.until = Some(Instant::now() + ANSWER);
    }

    fn connection(&self) -> String {
        let age = match self.minutes {
            0 => "<1 min".into(),
            m @ 1..60 => format!("{m} min"),
            m => format!("{}h {:02}m", m / 60, m % 60),
        };
        match self.ping {
            None => age,
            Some(ms) => format!("{age} · {ms} ms"),
        }
    }

    fn stop_share(&mut self) {
        if self.share.take().is_some() {
            if let Some(call) = &self.sound {
                call.share(None, false)
            }
        }
        self.own = None;
        self.sending = false;
        self.viewers.clear();
        self.screen_sound = false;
    }

    fn stop_camera(&mut self) {
        if self.camera.take().is_some() {
            if let Some(call) = &self.sound {
                call.camera(None)
            }
        }
        self.preview = None;
        self.video = false;
    }
    pub fn camera_item(&self) -> (String, Act) {
        if self.camera.is_some() {
            ("Turn off camera".into(), Act::CameraOff)
        } else {
            ("Turn on camera".into(), Act::Camera)
        }
    }
    pub fn sharing(&self) -> bool {
        self.sending
    }
    pub fn share_item(&self) -> (String, Act) {
        if self.share.is_some() {
            ("Stop sharing".into(), Act::StopSharing)
        } else {
            ("Share screen".into(), Act::ShareScreen)
        }
    }
}

/// A microphone or speakers: the system's name for it, and one for people.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Device {
    pub mic: bool,
    pub id: String,
    pub name: String,
}

/// Everything about voice that this client remembers while it runs.
#[derive(Default)]
pub struct Voices {
    pub call: Option<InCall>,
    pub muted: bool,
    pub deaf: bool,
    pub hidden: bool,
    /// Who is talking in our call.
    pub talking: Vec<Id>,
    /// A call that rings here, until when, and its sound.
    pub ring: Option<(Id, Instant, Option<voice::Chime>)>,
    alerted: Option<(Id, Id)>,
    pub devices: Vec<Device>,
    pub traits: Vec<String>,
    /// Someone who is being dragged to another channel.
    pub carry: Option<Carry>,
    /// The people in the sidebar and where they are, for picking them up.
    pub spots: Vec<(Rect, Id, Seat)>,
    count: u64,
}

/// What a row about a voice channel stands for: the channel or someone in it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Seat {
    Channel,
    Person(Id),
}

pub struct Carry {
    user: Id,
    from: Id,
    /// Where it began. It moves once the pointer is far enough from there.
    at: (i32, i32),
    moves: bool,
    /// Where the picture that follows the pointer was drawn.
    seen: Rect,
}

impl Data {
    /// Who is in a voice channel, by name.
    pub fn in_voice(&self, chan: Id) -> Vec<&VoiceState> {
        let mut v: Vec<&VoiceState> = self.voices.values().filter(|v| v.channel_id == chan).collect();
        v.sort_by_cached_key(|v| {
            (self.user_name(v.user_id, v.guild_id).to_lowercase(), v.user_id, v.connection_id.clone())
        });
        v
    }

    /// Takes in where someone is. Says whether that changed anything.
    pub fn heard_of(&mut self, mut v: VoiceState) -> bool {
        if let Some(m) = v.member.take() {
            if !m.user.username.is_empty() {
                self.users.insert(v.user_id, m.user.clone());
            }
            if let Some(g) = self.guilds.iter_mut().find(|g| g.id == v.guild_id) {
                g.meet(v.user_id, *m);
            }
        }
        if v.channel_id == 0 {
            return self.voices.remove(&v.connection_id).is_some();
        }
        match self.voices.get(&v.connection_id) {
            Some(old) if old.version > v.version => false,
            Some(old) if *old == v => false,
            _ => {
                self.voices.insert(v.connection_id.clone(), v);
                true
            }
        }
    }
}

/// What to say when joining is refused, or None for what is no refusal.
fn refusal(code: &str) -> Option<&'static str> {
    Some(match code {
        "STAGE_FULL" => "This stage is full.",
        "STAGE_CHANNELS_UNAVAILABLE" => "This server has no stages.",
        "VOICE_CHANNEL_FULL" => "This voice channel is full.",
        "VOICE_CONNECTION_LIMIT_REACHED" => "You are in this channel from too many places.",
        "VOICE_PERMISSION_DENIED" => "You can't join this voice channel.",
        "VOICE_MEMBER_TIMED_OUT" => "You are timed out in this server.",
        "VOICE_UNCLAIMED_ACCOUNT" => "Finish setting up your account to join voice.",
        "VOICE_ACCOUNT_VERIFICATION_REQUIRED" => "Confirm your email address to join voice.",
        "VOICE_P2P_CONSENT_REQUIRED" => "This call goes directly between people, which nyxr can't do yet.",
        "VOICE_E2EE_REQUIRED" => "This call is encrypted in a way nyxr can't do.",
        "VOICE_TOKEN_FAILED" => "Fluxer has no voice server for this call.",
        "VOICE_UPDATE_RATE_LIMITED" => "Too fast. Try again in a moment.",
        c if c.starts_with("VOICE_") || c.starts_with("STAGE_") => "Fluxer refused the call.",
        _ => return None,
    })
}

impl App {
    pub fn tell_voice(&self) {
        let Some(c) = self.voice.call.as_ref().filter(|c| !c.moved) else { return };
        let guild = (c.guild != 0).then(|| c.guild.to_string());
        let mut d = json!({
            "guild_id": guild, "channel_id": c.chan.to_string(), "self_mute": self.voice.muted || self.voice.deaf,
            "self_deaf": self.voice.deaf, "self_video": c.video, "self_stream": c.sending, "is_mobile": false,
            "viewer_stream_keys": self.watch_keys(),
        });
        if !c.conn.is_empty() {
            d["connection_id"] = json!(c.conn);
        }
        self.net.gateway(4, d);
    }

    pub fn may_share(&self) -> bool {
        self.voice.call.as_ref().is_some_and(|c| self.d.can_in(c.chan, STREAM))
            && self.my_part().is_none_or(|p| p == crate::stage::Part::Speaks)
    }

    pub fn has_cameras(&self) -> bool {
        self.voice.call.as_ref().is_some_and(|c| {
            c.preview.is_some()
                || self.d.voices.values().any(|v| v.channel_id == c.chan && v.self_video && v.connection_id != c.conn)
        })
    }

    pub fn choose_camera(&mut self) {
        if !self.may_share() {
            return self.say("You can't use a camera here.");
        }
        let Some(c) = &self.voice.call else { return };
        if !c.live || self.offline.is_some() {
            return self.say("Wait for the call to connect.");
        }
        let list = if self.headless {
            vec![("test".into(), "Built-in camera".into()), ("test2".into(), "USB camera".into())]
        } else {
            match crate::os::cameras() {
                Ok(list) => list,
                Err(why) => return self.say(why),
            }
        };
        let items = list.into_iter().map(|(id, name)| (name, Act::UseCamera(c.chan, c.no, id))).collect();
        self.popup = Some(crate::app::Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub fn start_camera(&mut self, chan: Id, no: u64, device: String) {
        // A moderator may have moved us while the menu was open.
        if self.voice.call.as_ref().is_none_or(|c| c.chan != chan || c.no != no) {
            return;
        }
        if !self.may_share() {
            return self.say("You can't use a camera here.");
        }
        let stage = self.my_part().is_some();
        let Some(c) = &mut self.voice.call else { return };
        if !c.live || self.offline.is_some() {
            return self.say("Wait for the call to connect.");
        }
        if c.camera.is_some() {
            return;
        }
        let mut users = std::collections::HashSet::from([self.d.me.id]);
        let mut count = 0;
        for v in self.d.voices.values().filter(|v| v.channel_id == c.chan) {
            count += 1;
            if v.self_video {
                users.insert(v.user_id);
            }
        }
        if users.len() > 25 || !stage && count > 25 {
            return self.say("Fluxer limits calls with cameras to 25 people.");
        }
        self.voice.count += 1;
        let id = self.voice.count;
        let preview = voice::Screen::local(self.d.me.id);
        c.camera = Some(id);
        c.camera_seen = false;
        c.preview = Some(preview.clone());
        if self.headless {
            preview.show(voice::Picture::sample(640, 360));
            self.voice_news(no, News::Camera(id, true));
        } else if let Some(call) = &c.sound {
            call.camera(Some((id, device, preview)));
        }
        self.all();
    }
    pub fn stop_camera(&mut self) {
        if let Some(c) = self.voice.call.as_mut().filter(|c| c.camera.is_some()) {
            let sent = c.video;
            c.stop_camera();
            self.check_watch();
            if sent {
                self.tell_voice();
            }
            self.all();
        }
    }

    pub fn choose_share(&mut self) {
        if !self.may_share() {
            return self.say("You can't share a screen here.");
        }
        let Some(c) = &self.voice.call else { return };
        if !c.live || self.offline.is_some() {
            return self.say("Wait for the call to connect.");
        }
        let Some(q) = self.share_quality() else {
            return self.say("Screen sharing is unavailable with this server's limits.");
        };
        let mut items = Vec::from(Self::quality_rows(c.no, q));
        if c.share.is_none() {
            #[cfg(any(windows, target_os = "macos"))]
            let sound = self.headless || crate::os::can_share_sound();
            #[cfg(not(any(windows, target_os = "macos")))]
            let sound = self.headless || cfg!(target_os = "linux");
            items.push(crate::admin::gap());
            items.push(("Screen only".into(), Act::StartShare(false, c.chan, c.no)));
            if sound {
                items.push(("Include sound from other apps".into(), Act::StartShare(true, c.chan, c.no)));
            }
        } else {
            items.push(("Stop sharing".into(), Act::StopSharing));
        }
        self.popup = Some(crate::app::Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub fn stop_screen_sound(&mut self) {
        if let Some(c) = self.voice.call.as_mut().filter(|c| c.screen_sound) {
            c.screen_sound = false;
            if let Some(call) = &c.sound {
                call.stop_screen_sound();
            }
            self.all();
        }
    }

    pub fn share_screen(&mut self, sound: bool, chan: Id, no: u64) {
        if self.voice.call.as_ref().is_none_or(|c| c.chan != chan || c.no != no) {
            return;
        }
        if !self.may_share() {
            return self.say("You can't share a screen here.");
        }
        let Some(quality) = self.share_quality() else {
            return self.say("Screen sharing is unavailable with this server's limits.");
        };
        let Some(c) = &mut self.voice.call else { return };
        if !c.live || self.offline.is_some() {
            return self.say("Wait for the call to connect.");
        }
        if c.share.is_some() {
            return;
        }
        self.voice.count += 1;
        let id = self.voice.count;
        let own = Arc::new(voice::Screen::new("", self.d.me.id));
        c.share = Some(id);
        c.own = Some(own.clone());
        c.screen_sound = sound;
        c.share_seen = false;
        c.apply_quality(quality);
        if self.headless {
            let no = c.no;
            own.show(voice::Picture::sample(480, 270));
            self.voice_news(no, News::Sharing(id, true));
        } else if let Some(call) = &c.sound {
            call.share(Some((id, own)), sound);
        }
        self.all();
    }

    pub fn stop_sharing(&mut self) {
        if let Some(c) = self.voice.call.as_mut().filter(|c| c.share.is_some()) {
            let sent = c.sending;
            c.stop_share();
            if sent {
                self.tell_voice();
            }
            self.all();
        }
    }

    /// Joins a voice channel, or the call of a direct message.
    pub fn join(&mut self, chan: Id) {
        if self.ask_entry(chan, Act::Join(chan)) {
            return;
        }
        let Some(c) = self.d.channels.get(&chan) else { return };
        let guild = c.guild_id;
        if self.voice.call.as_ref().is_some_and(|v| v.chan == chan) {
            return;
        }
        if !self.d.can_in(chan, CONNECT) {
            return self.say("You can't join this voice channel.");
        }
        self.voice.ring = None;
        let until = Some(Instant::now() + ANSWER);
        match &mut self.voice.call {
            // Within a server, and with an answer to the last request, one can walk over.
            Some(v) if v.guild == guild && guild != 0 && !v.conn.is_empty() => {
                self.watch = None;
                self.voice.count += 1;
                v.wait_for_room(chan, self.voice.count);
            }
            _ => {
                self.quit();
                self.voice.count += 1;
                self.voice.call = Some(InCall {
                    chan,
                    guild,
                    conn: String::new(),
                    no: self.voice.count,
                    sound: None,
                    invites: Default::default(),
                    live: false,
                    broken: false,
                    moved: false,
                    share: None,
                    sending: false,
                    viewers: vec![],
                    own: None,
                    own_at: Rect::default(),
                    quality_label: String::new(),
                    screen_sound: false,
                    camera: None,
                    preview: None,
                    video: false,
                    camera_seen: false,
                    share_seen: false,
                    greeted: None,
                    since: None,
                    minutes: 0,
                    ping: None,
                    until,
                    queued: None,
                });
            }
        }
        self.voice.talking.clear();
        self.tell_voice();
        let stage = self.d.channels.get(&chan).is_some_and(|c| c.kind == 13);
        if !stage && !self.d.can_in(chan, SPEAK) {
            self.say("You can only listen in this channel.");
        }
        self.all();
    }

    /// Starts a call in a direct message, which rings for the others.
    pub fn call(&mut self, chan: Id) {
        let Some(ch) = self.d.channels.get(&chan).filter(|c| matches!(c.kind, 1 | 3)) else { return };
        if self.voice.call.as_ref().is_some_and(|c| c.chan == chan) {
            return;
        }
        let users: Vec<_> = ch.recipients.iter().map(|u| u.id).filter(|&u| self.can_ring(chan, u)).collect();
        if users.is_empty() || self.d.voices.values().any(|v| v.channel_id == chan) {
            return self.join(chan);
        }
        self.join(chan);
        self.invite_to_call(chan, users);
    }

    pub fn leave(&mut self) {
        if self.quit() {
            self.cue(Cue::Leave);
        }
    }

    /// Leaves without a sound. Says whether we really were in the call.
    fn quit(&mut self) -> bool {
        let Some(c) = self.voice.call.take() else { return false };
        self.watch = None;
        self.stop_invites(&c);
        let conn = (!c.conn.is_empty()).then_some(&c.conn);
        let guild = (c.guild != 0).then(|| c.guild.to_string());
        self.net.gateway(4, json!({"guild_id": guild, "channel_id": null, "connection_id": conn}));
        self.d.voices.remove(&c.conn);
        self.voice.talking.clear();
        self.all();
        c.greeted.is_some()
    }

    /// Ends the call because of something that happened.
    fn hung_up(&mut self, why: &str) {
        if self.quit() {
            self.cue(Cue::Lost);
        }
        self.say(why);
    }

    /// Mutes and unmutes the microphone, or everything.
    pub fn hush_self(&mut self, all: bool) {
        let v = &mut self.voice;
        let was = v.deaf;
        match (all, v.deaf) {
            (true, on) => v.deaf = !on,
            // Speaking to people one can't hear makes no sense.
            (false, true) => (v.deaf, v.muted) = (false, false),
            (false, false) => v.muted = !v.muted,
        }
        let cue = match (was, v.deaf, v.muted) {
            (_, true, _) => Cue::Deafen,
            (true, ..) => Cue::Undeafen,
            (.., true) => Cue::Mute,
            _ => Cue::Unmute,
        };
        if let Some(s) = self.sound() {
            s.quiet(self.voice.muted, self.voice.deaf);
        }
        if self.voice.call.is_some() {
            self.cue(cue);
        }
        self.tell_voice();
        self.all();
    }

    pub fn sound(&self) -> Option<&voice::Call> {
        self.voice.call.as_ref().and_then(|c| c.sound.as_ref())
    }

    pub fn choice(&self, chan: Id) -> Choice {
        let ports = Ports { mic: self.cfg.mic.clone(), out: self.cfg.out.clone(), ..Default::default() };
        Choice {
            muted: self.voice.muted,
            deaf: self.voice.deaf,
            clean: self.strength(),
            echo: self.cfg.echo,
            push: self.must_hold(chan),
            gain: self.cfg.gain,
            output: self.cfg.output,
            lift: self.cfg.lift,
            bits: rate(self.d.channels.get(&chan).map_or(0, |c| c.bitrate)),
            // Scripts must never listen in on anyone.
            ports: if self.headless { Ports::test() } else { ports },
        }
    }

    /// Fluxer let us in.
    pub fn way_came(&mut self, w: Way) {
        let choice = self.choice(w.channel_id);
        let volumes =
            self.cfg.volumes.keys().chain(&self.cfg.local_mutes).map(|&u| (u, self.volume(u) as f32 / 100.0)).collect();
        let Some(c) = self.voice.call.as_mut().filter(|c| c.chan == w.channel_id) else { return };
        (c.conn, c.until, c.queued) = (w.connection_id, None, None);
        if w.endpoint.is_empty() || w.token.is_empty() {
            return self.hung_up("This call goes directly between people, which nyxr can't do yet.");
        }
        let grant = Grant { endpoint: w.endpoint, token: w.token, key: w.e2ee_key.filter(|k| !k.is_empty()) };
        if let Some(s) = &c.sound {
            c.live = false;
            s.push(choice.push);
            s.bitrate(choice.bits);
            s.moved(grant);
            return self.all();
        }
        let (tx, no) = (self.net.tx.clone(), c.no);
        match voice::Call::start(grant, choice, volumes, self.sounds.cues(), move |n| tx(Ev::Voice(no, n))) {
            Ok(s) => {
                if let Some(w) = &self.watch {
                    s.watch(w.wanted());
                }
                c.sound = Some(s);
            }
            Err(e) => self.hung_up(&format!("The call can't start: {e}.")),
        }
        self.all();
    }

    pub fn voice_news(&mut self, no: u64, n: News) {
        let me = self.d.me.id;
        let Some(c) = self.voice.call.as_mut().filter(|c| c.no == no) else { return };
        match n {
            News::Live => {
                (c.live, c.broken) = (true, false);
                let moved = std::mem::take(&mut c.moved);
                if c.greeted.is_none() {
                    let now = Instant::now();
                    c.greeted = Some(now);
                    c.since.get_or_insert(now);
                    self.cue(Cue::Join);
                }
                if moved {
                    self.tell_voice();
                }
            }
            News::Latency(ping) => {
                let Some(since) = c.since.filter(|_| c.live) else { return };
                let minutes = since.elapsed().as_secs() / 60;
                let ms = ping.map(|d| d.as_millis() as u64);
                if (minutes, ms) != (c.minutes, c.ping) {
                    (c.minutes, c.ping) = (minutes, ms);
                    if !self.voice.hidden && !self.watch_fills() {
                        let list = self.area_side;
                        let bars = if list.w == 0 {
                            // Without a sidebar the bar sits below the chat.
                            let x = self.area_rail.right();
                            let w = self.size.0 - x;
                            let h = self.bars_height(w);
                            Rect::new(x, self.size.1 - h, w, h)
                        } else {
                            Rect::new(list.x, list.bottom(), list.w, self.bars_height(list.w))
                        };
                        self.dirty = self.dirty.union(&bars);
                    }
                }
                return;
            }
            News::Camera(id, on) => {
                if c.camera != Some(id) {
                    return;
                }
                if on {
                    c.video = true;
                    if self.watch.as_ref().is_some_and(|w| w.everyone) {
                        self.call_grid();
                    } else {
                        self.show_cameras();
                    }
                } else {
                    self.stop_camera();
                }
            }
            News::ScreenSound(id, on) => {
                if c.share == Some(id) && !on {
                    c.screen_sound = false;
                }
            }
            News::Sharing(id, on) => {
                if c.share != Some(id) {
                    return;
                }
                if !on {
                    c.share = None;
                    c.own = None;
                    c.screen_sound = false;
                }
                if c.sending != on {
                    c.sending = on;
                    self.viewers_changed();
                    self.tell_voice();
                    // The preview needs room, or gives it back.
                    self.all();
                }
            }
            News::Again => {
                c.stop_camera();
                c.stop_share();
                (c.live, c.broken) = (false, true);
                c.ping = None;
                let had = c.greeted.take().is_some();
                self.voice.talking.clear();
                if had {
                    self.cue(Cue::Lost);
                }
                self.check_watch();
            }
            News::Failed(why) => return self.hung_up(&format!("The call ended: {why}.")),
            News::Trouble(why) => return self.say(why),
            News::Picture => return self.watch_news(),
            News::Preview => {
                self.dirty = self.dirty.union(&c.own_at);
                return;
            }
            News::Talking(mut who, own) => {
                who.retain(|u| *u != me);
                if own {
                    who.push(me);
                }
                if who != self.voice.talking {
                    self.voice.talking = who;
                    self.speakers_changed();
                    self.dirty = self.dirty.union(&self.area_side);
                }
                return;
            }
        }
        self.all();
    }

    /// For scripts: the call works, and these people talk.
    pub fn pretend(&mut self, who: Vec<Id>) {
        self.voice.count += 1;
        let no = self.voice.count;
        // From here on, what the real connection says about it doesn't count.
        let Some(c) = &mut self.voice.call else { return };
        c.no = no;
        self.voice_news(no, News::Live);
        let own = who.contains(&self.d.me.id);
        self.voice_news(no, News::Talking(who, own));
    }

    /// Someone came, left, or changed something.
    pub fn voice_state(&mut self, v: VoiceState) {
        let ours = self.voice.call.as_ref().is_some_and(|c| !c.conn.is_empty() && c.conn == v.connection_id);
        let (chan, muted) = (v.channel_id, v.mute);
        let old = self.d.voices.get(&v.connection_id);
        if chan != 0 && old.is_some_and(|o| o.version > v.version) {
            return;
        }
        let (camera, screen) = (v.self_video, v.self_stream);
        let was = old.is_some_and(|o| o.mute);
        let before = self.company().filter(|_| !ours);
        let part = self.my_part().filter(|_| ours && chan != 0);
        let changed = self.d.heard_of(v);
        if changed && ours && chan != 0 {
            if self.d.gate(chan).is_some() {
                self.leave();
                self.ask_entry(chan, Act::Join(chan));
                return;
            }
            if let Some(c) = self.voice.call.as_mut().filter(|c| c.chan != chan && c.until.is_none()) {
                self.voice.count += 1;
                c.wait_for_room(chan, self.voice.count);
                c.moved = true;
                self.voice.talking.clear();
                self.watch = None;
                return self.all();
            }
        }
        if changed {
            if let Some(c) = self.voice.call.as_mut().filter(|_| ours && chan != 0) {
                if c.share_seen && !screen {
                    c.stop_share();
                }
                if c.camera_seen && !camera {
                    c.stop_camera();
                }
                c.share_seen = c.sending && screen;
                c.camera_seen = c.video && camera;
            }
            self.all();
            self.compare(before);
            self.viewers_changed();
            self.check_watch();
        }
        if !ours {
            return;
        }
        self.part_changed(part);
        if chan == 0 {
            // Our own leaving has already been dealt with.
            self.watch = None;
            if self.voice.call.take().is_some_and(|c| c.greeted.is_some()) {
                self.cue(Cue::Lost);
            }
            self.voice.talking.clear();
            return self.say("You were taken out of the call.");
        }
        if muted != was {
            self.cue(if muted { Cue::Mute } else { Cue::Unmute });
            self.say(if muted { "A moderator muted you." } else { "A moderator let you speak again." });
        }
    }

    pub fn call_state(&mut self, c: Ringing, over: bool) {
        let id = c.channel_id;
        let before = self.company();
        if over || c.voice_states.is_some() {
            self.d.voices.retain(|_, v| v.channel_id != id);
        }
        if !over {
            for v in c.voice_states.into_iter().flatten() {
                self.d.heard_of(VoiceState { channel_id: id, ..v });
            }
            self.compare(before);
        }
        self.viewers_changed();
        self.check_watch();
        if over {
            if let Some(call) = self.voice.call.as_mut().filter(|v| v.chan == id) {
                call.invites = Default::default();
            }
        } else {
            self.ringing_changed(id, &c.ringing);
        }
        let rings = !over && c.ringing.contains(&self.d.me.id);
        let here = self.voice.call.as_ref().is_some_and(|c| c.chan == id);
        // A late update must not start a declined or timed-out call again.
        if !rings && self.voice.alerted.is_some_and(|(chan, _)| chan == id) {
            self.voice.alerted = None;
        }
        let fresh = self.voice.alerted != Some((id, c.message_id));
        match &self.voice.ring {
            Some((r, ..)) if *r == id && !rings => self.voice.ring = None,
            None if fresh && rings && !here && self.d.set.status != "dnd" => {
                self.voice.alerted = Some((id, c.message_id));
                let quiet = self.headless || self.cfg.streamer || !self.cfg.call_sounds || self.cfg.sound_volume == 0;
                let sound = if quiet { None } else { voice::Chime::ring(&self.cfg.out, self.cfg.sound_volume) };
                self.voice.ring = Some((id, Instant::now() + RING, sound));
                let who = self.d.chan_name(id);
                self.ring_notice(&who, id);
            }
            _ => {}
        }
        if over && here && !c.unavailable {
            self.leave();
        }
        self.all();
    }

    /// Declines a call that rings here.
    pub fn ignore(&mut self) {
        let Some((id, ..)) = self.voice.ring.take() else { return };
        self.net.fire("POST", format!("/channels/{id}/call/stop-ringing"), Some(json!({})));
        self.all();
    }

    pub fn refused(&mut self, code: &str) {
        if code == "VOICE_PERMISSION_DENIED" && self.voice.call.as_ref().is_some_and(|c| c.camera.is_some()) {
            self.stop_camera();
            return self.say("Fluxer refused the voice update. Your camera is off.");
        }
        if code == "VOICE_CAMERA_USER_LIMIT" {
            self.stop_camera();
            return self.say("Fluxer allows up to 25 cameras.");
        }
        let waiting = self.voice.call.as_ref().is_some_and(|c| c.until.is_some());
        if let Some(why) = refusal(code).filter(|_| waiting) {
            self.hung_up(why);
        }
    }

    /// After the connection to Fluxer was lost for long, it has forgotten the call.
    pub fn rejoin(&mut self) {
        let Some(c) = &mut self.voice.call else { return };
        self.voice.count += 1;
        c.wait_for_room(c.chan, self.voice.count);
        c.conn.clear();
        self.voice.talking.clear();
        self.watch = None;
        self.tell_voice();
    }

    pub fn voice_wake(&self) -> Option<Instant> {
        let a = self.voice.call.as_ref().and_then(|c| c.until);
        let b = self.voice.ring.as_ref().map(|r| r.1);
        let c = self.voice.call.as_ref().and_then(|c| c.queued);
        a.into_iter().chain(b).chain(c).chain(self.voice.call.as_ref().and_then(InCall::ring_wake)).min()
    }
    pub fn voice_tick(&mut self, now: Instant) {
        self.ring_tick(now);
        if let Some(crate::app::Popup::Menu { items, .. }) = &self.popup {
            if matches!(items.first(), Some((_, Act::Viewer(_))))
                && !self.voice.call.as_ref().is_some_and(|c| c.sending)
            {
                self.popup = None;
                self.all();
            }
        }
        if self.voice.call.as_ref().is_some_and(|c| c.camera.is_some()) && !self.may_share() {
            self.stop_camera();
            self.say("You can no longer use a camera here.");
        }
        if self.voice.call.as_ref().is_some_and(|c| c.share.is_some()) && !self.may_share() {
            self.stop_sharing();
            self.say("You can no longer share a screen here.");
        }
        if self.voice.ring.as_ref().is_some_and(|r| r.1 <= now) {
            self.voice.ring = None;
            self.all();
        }
        if let Some(c) = self.voice.call.as_mut().filter(|c| c.queued.is_some_and(|t| t <= now)) {
            (c.queued, c.until) = (None, Some(now + ANSWER));
            self.tell_voice();
        }
        if self.voice.call.as_ref().and_then(|c| c.until).is_some_and(|t| t <= now) {
            self.hung_up("Fluxer didn't answer. Try again.");
        }
    }

    // ---- settings ----

    pub fn find_devices(&self) {
        if self.headless {
            return;
        }
        self.net.side(|_| Some(Ev::Devices(crate::os::devices())));
    }

    /// Takes another microphone or other speakers, also in the middle of a call.
    pub fn set_device(&mut self, d: Device) {
        let current = if d.mic { &mut self.cfg.mic } else { &mut self.cfg.out };
        if *current == d.id {
            return;
        }
        *current = d.id;
        self.cfg.save();
        if let Some(s) = self.sound() {
            s.ports(self.choice(0).ports);
        }
        self.retry_mic();
    }
    pub fn set_clean(&mut self) {
        self.cfg.clean = !self.cfg.clean;
        self.tell_strength();
    }
    fn tell_strength(&self) {
        if let Some(s) = self.sound() {
            s.clean(self.strength());
        }
        if let Some(c) = &self.talk.check {
            c.clean(self.strength());
        }
    }
    pub fn set_echo(&mut self) {
        self.cfg.echo = !self.cfg.echo;
        if let Some(s) = self.sound() {
            s.echo(self.cfg.echo);
        }
    }
    pub fn set_playback(&self) {
        if let Some(s) = self.sound() {
            s.playback(self.cfg.output, self.cfg.lift);
        }
    }

    /// How loud someone is, in percent.
    pub fn volume(&self, u: Id) -> i32 {
        match u {
            MIC => self.cfg.gain,
            OUTPUT => self.cfg.output,
            SOUNDS => self.cfg.sound_volume,
            NOISE => self.cfg.strength,
            _ if self.cfg.local_mutes.contains(&u) => 0,
            _ => self.cfg.volumes.get(&u).copied().unwrap_or(100),
        }
    }
    /// The microphone and the shared screen have independent local controls.
    pub fn local_label(&self, u: Id) -> &'static str {
        match (u & voice::SCREEN != 0, self.volume(u) == 0) {
            (false, false) => "Mute for me",
            (false, true) => "Unmute for me",
            (true, false) => "Mute stream",
            (true, true) => "Unmute stream",
        }
    }

    pub fn local_mute(&mut self, u: Id) {
        if self.volume(u) == 0 {
            self.cfg.local_mutes.remove(&u);
            // A slider left at zero has no earlier setting to restore.
            if self.cfg.volumes.get(&u) == Some(&0) {
                self.cfg.volumes.remove(&u);
            }
        } else {
            self.cfg.local_mutes.insert(u);
        }
        if let Some(s) = self.sound() {
            s.volume(u, self.volume(u) as f32 / 100.0);
        }
        self.cfg.save();
        self.all();
    }

    /// The line that a volume moves along, within its row.
    pub fn track(&self, row: &Rect) -> Rect {
        let (p, h) = (self.px(10.0), self.px(4.0));
        Rect::new(row.x + p, row.bottom() - self.px(15.0) - h / 2, row.w - 2 * p, h)
    }
    /// The pointer drags a volume. It is heard at once, and saved on release.
    pub fn slide_to(&mut self, x: i32) {
        let Some((u, line)) = self.slide else { return };
        if u == SATURATION {
            let percent = ((x - line.x) as f32 * 100.0 / line.w.max(1) as f32).round() as i32;
            let v = percent.clamp(0, 100);
            if v != self.cfg.display.saturation {
                self.chat_change(Change::Saturation(v));
                self.all();
            }
            return;
        }
        let v = percent(x - line.x, line.w, most(u));
        if v == self.volume(u) {
            return;
        }
        match u {
            MIC => {
                self.cfg.gain = v;
                self.set_gain();
            }
            OUTPUT => {
                self.cfg.output = v;
                self.set_playback();
            }
            SOUNDS => self.cfg.sound_volume = v,
            NOISE => {
                self.cfg.strength = v;
                self.tell_strength();
            }
            _ => {
                self.cfg.local_mutes.remove(&u);
                if v == 100 {
                    self.cfg.volumes.remove(&u);
                } else {
                    self.cfg.volumes.insert(u, v);
                }
                if let Some(s) = self.sound() {
                    s.volume(u, v as f32 / 100.0);
                }
            }
        }
        self.all();
    }
    /// The row in a menu that sets how loud someone is.
    pub fn volume_row(&mut self, cv: &mut Canvas, row: Rect, u: Id) {
        let t = self.theme.clone();
        let c = &t.colors;
        let v = self.volume(u);
        let line = self.track(&row);
        let (cy, now) = (row.y + self.px(15.0), format!("{v}%"));
        let w = self.tw(&now, Face::Small);
        let what = match u {
            OUTPUT => "Call volume",
            MIC => "Microphone volume",
            _ if u & voice::SCREEN != 0 => "Stream volume",
            _ => "Volume",
        };
        self.txt(cv, what, line.x, cy, line.w - w - self.px(8.0), Face::Ui, c.text);
        self.txt(cv, &now, line.right() - w, cy, w, Face::Small, c.muted);
        self.knob(cv, line, v, MAX, t.colors.border);
        self.on(row, Act::Volume(u));
    }
    /// The same in the settings, where the words stand before it.
    pub fn slider(&mut self, cv: &mut Canvas, r: Rect, view: &Rect, u: Id) {
        let v = if u == SATURATION { self.cfg.display.saturation } else { self.volume(u) };
        let (now, w) = (format!("{v}%"), self.px(46.0));
        let mid = r.y + r.h / 2;
        let tw = self.tw(&now, Face::Small);
        self.txt(cv, &now, r.x + w - tw, mid, tw, Face::Small, self.theme.colors.muted);
        let hit = Rect::new(r.x + w, r.y, r.w - w, r.h);
        let line = Rect { y: mid - self.px(4.0) / 2, ..self.track(&hit) };
        let c = &self.theme.colors;
        let track = if u == SATURATION { c.faint } else { c.border };
        self.knob(cv, line, v, most(u), track);
        self.on(hit.intersect(view), Act::Volume(u));
    }
    /// How loud the microphone is.
    pub fn meter(&mut self, cv: &mut Canvas, r: Rect, level: f32) {
        let t = self.theme.clone();
        let h = self.px(6.0);
        let line = Rect::new(r.x + self.px(56.0), r.y + (r.h - h) / 2, r.w - self.px(66.0), h);
        cv.rrect(line, h / 2, t.colors.border);
        let w = (line.w as f32 * level) as i32;
        if w > 0 {
            cv.rrect(Rect { w: w.max(h), ..line }, h / 2, t.colors.accent);
        }
        self.talk.meter = line;
    }
    fn knob(&mut self, cv: &mut Canvas, line: Rect, v: i32, most: i32, track: Color) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (round, knob) = (line.h / 2, self.px(12.0));
        let at = line.x + line.w * v / most;
        cv.rrect(line, round, track);
        cv.rrect(Rect { w: at - line.x, ..line }, round, c.accent);
        let mid = line.y + line.h / 2;
        if most > 100 {
            // Where normal is.
            let (tick, long) = (self.px(2.0), self.px(10.0));
            cv.fill(Rect::new(line.x + line.w / 2 - tick / 2, mid - long / 2, tick, long), c.faint);
        }
        cv.rrect(Rect::new(at - knob / 2, mid - knob / 2, knob, knob), knob / 2, c.bright);
    }

    /// What can be done with someone in a voice channel.
    pub fn voice_items(&self, u: Id) -> Vec<(String, Act)> {
        let mut v = Vec::new();
        let call = self.voice.call.as_ref().map(|c| c.chan);
        let Some(at) = self
            .d
            .voices
            .values()
            .filter(|v| v.user_id == u)
            .max_by_key(|v| (Some(v.channel_id) == call, v.self_stream))
        else {
            return v;
        };
        let (chan, g) = (at.channel_id, at.guild_id);
        let ours = self.voice.call.as_ref().is_some_and(|c| c.chan == chan);
        if ours && u != self.d.me.id {
            v.push(("Volume".into(), Act::Volume(u)));
            v.push((self.local_label(u).into(), Act::LocalMute(u)));
        }
        if self.d.channels.get(&chan).is_some_and(|c| c.kind == 13) {
            v.extend(self.stage_items(at));
        }
        if ours && at.self_stream && u != self.d.me.id {
            let stream = u | voice::SCREEN;
            v.push(("Stream volume".into(), Act::Volume(stream)));
            v.push((self.local_label(stream).into(), Act::LocalMute(stream)));
            v.push(("Watch their screen".into(), Act::Watch(at.connection_id.clone())));
        }
        if g == 0 || u == self.d.me.id {
            return v;
        }
        let to = |b: Value, say| Act::Do(Box::new(req("PATCH", format!("/guilds/{g}/members/{u}"), b, say)));
        if self.d.can_in(chan, MUTE) {
            let (s, say) = if at.mute { ("Let speak again", "Unmuted.") } else { ("Mute for everyone", "Muted.") };
            v.push((s.into(), to(json!({"mute": !at.mute}), say)));
        }
        if self.d.can_in(chan, MOVE) {
            if let Some(c) = self.voice.call.as_ref().filter(|c| c.guild == g && self.may_carry(u, chan, c.chan)) {
                let to_us = to(json!({"channel_id": c.chan.to_string()}), "Moved.");
                v.push(("Bring to my channel".into(), to_us));
            }
            v.push(("Take out of voice".into(), to(json!({"channel_id": null}), "Taken out.")));
        }
        v
    }

    // ---- dragging people ----

    /// Whether someone in one voice channel may be put into another one.
    pub fn may_carry(&self, u: Id, from: Id, to: Id) -> bool {
        let ch = &self.d.channels;
        let (Some(a), Some(b)) = (ch.get(&from), ch.get(&to)) else { return false };
        from != to
            && b.is_voice()
            && a.guild_id == b.guild_id
            && self.d.can_in(to, CONNECT)
            && (u == self.d.me.id || self.d.can_in(from, MOVE) && self.d.can_in(to, MOVE))
    }

    /// The button went down on someone in a voice channel. A click waits for the release then.
    pub fn pick_up(&mut self) -> bool {
        let (x, y) = self.mouse;
        if self.popup.is_some() || !self.area_side.contains(x, y) {
            return false;
        }
        let spot = self.voice.spots.iter().find(|s| s.0.contains(x, y));
        let Some(&(_, from, Seat::Person(user))) = spot else { return false };
        if user != self.d.me.id && !self.d.can_in(from, MOVE) {
            return false;
        }
        self.voice.carry = Some(Carry { user, from, at: (x, y), moves: false, seen: Rect::default() });
        true
    }

    pub fn carry_on(&mut self) {
        let ((x, y), far) = (self.mouse, self.px(4.0));
        let Some(c) = &mut self.voice.carry else { return };
        c.moves |= (x - c.at.0).abs().max((y - c.at.1).abs()) >= far;
        if c.moves {
            let r = c.seen;
            self.dirty = self.dirty.union(&self.area_side).union(&r).union(&self.carry_rect());
        }
    }

    /// Where the pointer would put them, if they may go there.
    fn carry_to(&self) -> Option<Id> {
        let c = self.voice.carry.as_ref().filter(|c| c.moves)?;
        let (x, y) = self.mouse;
        let to = self.voice.spots.iter().find(|s| s.0.contains(x, y))?.1;
        self.may_carry(c.user, c.from, to).then_some(to)
    }

    /// Whether the row of a voice channel is where they would go.
    pub fn carry_over(&self, chan: Id) -> bool {
        self.carry_to() == Some(chan)
    }

    /// The button is up again. Says whether that was about someone who was picked up.
    pub fn put_down(&mut self) -> bool {
        let to = self.carry_to();
        let Some(c) = self.voice.carry.take() else { return false };
        self.all();
        if !c.moves {
            self.click(false);
            return true;
        }
        let there = self.d.voices.values().any(|v| v.user_id == c.user && v.channel_id == c.from);
        let Some(to) = to.filter(|_| there) else { return true };
        if c.user == self.d.me.id {
            self.act(Act::Join(to));
        } else {
            let path = format!("/guilds/{}/members/{}", self.guild_of(c.from), c.user);
            self.act(Act::Do(Box::new(req("PATCH", path, json!({"channel_id": to.to_string()}), ""))));
        }
        true
    }

    fn carry_rect(&self) -> Rect {
        let (x, y) = self.mouse;
        Rect::new(x + self.px(10.0), y + self.px(6.0), self.px(170.0), self.px(30.0))
    }

    /// The person beside the pointer.
    pub fn carry_view(&mut self, cv: &mut Canvas) {
        let r = self.carry_rect();
        let Some(c) = self.voice.carry.as_mut().filter(|c| c.moves) else { return };
        c.seen = r;
        let (u, guild) = (c.user, self.guild_of(self.voice.carry.as_ref().map_or(0, |c| c.from)));
        let t = self.theme.clone();
        let user = self.d.users.get(&u).cloned().unwrap_or(User { id: u, ..Default::default() });
        let name = self.d.user_name(u, guild);
        let (s, gap) = (self.px(20.0), self.px(6.0));
        let w = (self.tw(&name, Face::Ui) + s + 3 * gap).min(r.w);
        cv.boxed(Rect { w, ..r }, self.px(t.shape.radius as f32), self.px(1.0), t.colors.border, t.colors.raised);
        self.avatar(cv, Rect::new(r.x + gap, r.y + (r.h - s) / 2, s, s), &user, guild);
        let x = r.x + s + 2 * gap;
        self.txt(cv, &name, x, r.y + r.h / 2, r.x + w - gap - x, Face::Ui, t.colors.bright);
    }

    // ---- drawing ----

    /// How much room the bars about calls take at the bottom of the sidebar.
    pub fn bars_height(&self, wide: i32) -> i32 {
        let bars = self.voice.call.is_some() as i32 + self.voice.ring.is_some() as i32;
        self.px(62.0) * bars + self.own_height(wide)
    }

    /// How much of that is for the screen that we share.
    fn own_height(&self, wide: i32) -> i32 {
        if !self.voice.call.as_ref().is_some_and(|c| c.sending && c.own.is_some()) {
            return 0;
        }
        // The channels keep most of a low window.
        (wide * 9 / 16).min(self.size.1 / 4)
    }

    /// Draws the screen that we share, as the others see it.
    fn own_view(&mut self, cv: &mut Canvas, r: Rect) {
        let awake = self.focused && !self.voice.hidden;
        let border = self.theme.colors.border;
        let Some(c) = &mut self.voice.call else { return };
        let Some(own) = c.own.as_ref().filter(|_| !r.empty()) else { return };
        c.own_at = r;
        self.hits.push(Hit { r, act: Act::ShareScreen, alt: Some(Act::ShareScreen) });
        if !cv.visible(&r) {
            return;
        }
        cv.fill(r, self.theme.colors.bg);
        let p = own.pic.lock().unwrap();
        if p.w > 0 {
            let (w, h) = (r.w as i64 * p.h as i64, r.h as i64 * p.w as i64);
            // As large as fits, in the middle.
            let (w, h) = if w <= h { (r.w, (w / p.w as i64) as i32) } else { ((h / p.h as i64) as i32, r.h) };
            cv.video(Rect::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w.max(1), h.max(1)), &p);
        }
        drop(p);
        // While nobody looks at the window, the last picture stays.
        if awake {
            own.drawn();
        }
        let label = c.quality_label.clone();
        let t = self.theme.clone();
        let pad = self.px(6.);
        let h = self.px(22.);
        let w = (self.tw(&label, Face::Small) + 2 * pad).min(r.w - 2 * pad);
        let b = Rect::new(r.x + pad, r.bottom() - h - pad, w, h);
        if r.h > h + 2 * pad {
            cv.rrect(b, self.px(t.shape.radius as f32), t.colors.sidebar);
            self.centre(cv, &label, b, Face::Small, if self.hot(&r) { t.colors.accent } else { t.colors.bright });
        }
        cv.fill(Rect { h: self.px(1.0), ..r }, border);
    }

    /// The window isn't looked at, so what we share needs no preview.
    pub fn pause_own(&self) {
        if let Some(own) = self.voice.call.as_ref().and_then(|c| c.own.as_ref()) {
            own.pause();
        }
    }

    pub fn bars_view(&mut self, cv: &mut Canvas, area: Rect) {
        let mut y = area.y;
        if let Some(id) = self.voice.ring.as_ref().map(|r| r.0) {
            let title = format!("{} is calling", self.d.chan_name(id));
            self.bar(
                cv,
                Rect { y, h: self.px(62.0), ..area },
                &title,
                "",
                id,
                vec![(Sign::Answer, Act::Join(id), true), (Sign::Ignore, Act::Ignore, false)],
            );
            y += self.px(62.0);
        }
        let high = self.own_height(area.w);
        self.own_view(cv, Rect { y, h: high, ..area });
        y += high;
        let Some(c) = &self.voice.call else { return };
        let (id, live, broken) = (c.chan, c.live, c.broken);
        let queued = c.queued.is_some();
        let part = self.my_part().filter(|p| *p != crate::stage::Part::Speaks);
        let (word, stage) = part.map(|p| self.stage_bar(p)).unwrap_or_default();
        let state = match (live, broken) {
            _ if c.ringing() && !c.sending => "ringing".into(),
            (true, _) if c.sending && !c.viewers.is_empty() => format!("{} watching", c.viewers.len()),
            (true, _) if c.sending => "sharing".into(),
            (true, _) if c.share.is_some() => "choosing".into(),
            (true, _) if part.is_some() => word.into(),
            (true, _) => {
                let hint = self.hold_hint(id);
                if hint.is_empty() {
                    c.connection()
                } else {
                    hint
                }
            }
            (_, true) => "reconnecting".into(),
            _ if queued => "waiting in line".into(),
            _ => "connecting".into(),
        };
        let (m, d) = (self.voice.muted || self.voice.deaf, self.voice.deaf);
        // Listeners have nothing to mute.
        let mut acts =
            if part.is_some() { stage } else { vec![(if m { Sign::Unmute } else { Sign::Mute }, Act::Mute, m)] };
        acts.push((if d { Sign::Undeafen } else { Sign::Deafen }, Act::Deafen, d));
        acts.push((Sign::CallSound, Act::CallSound, self.cfg.output != 100));
        if c.guild == 0
            && self.d.channels.get(&id).is_some_and(|ch| ch.recipients.iter().any(|u| self.can_ring(id, u.id)))
        {
            acts.push((Sign::Ring, Act::RingMenu(id), c.ringing()));
        }
        if live {
            acts.push((Sign::CallGrid, Act::CallGrid, self.watch.as_ref().is_some_and(|w| w.everyone)));
        }
        if self.has_cameras() {
            acts.push((Sign::Cameras, Act::Cameras, false));
        }
        if c.camera.is_some() {
            acts.push((Sign::CameraOff, Act::CameraOff, true));
        } else if self.may_share() {
            acts.push((Sign::Camera, Act::Camera, false));
        }
        if c.share.is_some() {
            if c.screen_sound {
                acts.push((Sign::ScreenSound, Act::StopScreenSound, true));
            }
            acts.push((Sign::StopSharing, Act::StopSharing, true));
        } else if self.may_share() {
            acts.push((Sign::ShareScreen, Act::ShareScreen, false));
        }
        // Words take more room than icons. Keep Leave in reach even in a narrow list.
        let room = area.w - self.px(16.);
        if !self.cfg.icons || room < (acts.len() + 1) as i32 * self.px(21.) {
            let leave = self.sign_w(Sign::Leave);
            self.fit_tools(&mut acts, room - leave);
        }
        acts.push((Sign::Leave, Act::Leave, false));
        let name = self.d.chan_name(id);
        self.bar(cv, Rect { y, h: self.px(62.0), ..area }, &name, &state, id, acts);
    }

    fn bar(&mut self, cv: &mut Canvas, r: Rect, name: &str, state: &str, id: Id, acts: Vec<(Sign, Act, bool)>) {
        let t = self.theme.clone();
        let c = &t.colors;
        cv.fill(Rect::new(r.x, r.y, r.w, self.px(1.0)), c.border);
        let (pad, cy) = (self.px(crate::view::EDGE), r.y + self.px(16.0));
        let sw = if state.is_empty() { 0 } else { self.tw(state, Face::Small) + self.px(8.0) };
        let top = Rect::new(r.x, r.y + self.px(2.0), r.w, self.px(30.0));
        let col = if self.hot(&top) { c.bright } else { c.text };
        self.txt(cv, name, r.x + pad, cy, r.w - 2 * pad - sw, Face::Name, col);
        self.hits.push(Hit { r: top, act: Act::Open(id), alt: Some(Act::ChanMenu(id)) });
        if sw > 0 {
            let at = Rect { x: r.right() - pad - sw, w: sw + pad, ..top };
            let watching = self.voice.call.as_ref().is_some_and(|v| v.chan == id && v.sending && !v.viewers.is_empty());
            let col = if watching {
                self.on(at, Act::Viewers);
                if self.hot(&at) {
                    c.bright
                } else {
                    c.accent
                }
            } else {
                c.muted
            };
            self.txt(cv, state, at.x + self.px(8.0), cy, sw, Face::Small, col);
        }
        // What shows of the first icon is below the name.
        let mut x = r.x + self.px(8.0);
        let max_width = if self.cfg.icons { (r.w - self.px(16.)) / acts.len().max(1) as i32 } else { r.w };
        for (s, act, on) in acts {
            let b = Rect::new(x, r.y + self.px(30.0), self.sign_w(s).min(max_width), self.px(28.0));
            let hot = self.hot(&b);
            if hot {
                cv.rrect(b, self.px(t.shape.radius as f32), c.hover);
            }
            let col = match (hot, on) {
                (true, _) => c.bright,
                (_, true) => c.accent,
                _ => c.muted,
            };
            self.sign(cv, s, b, Face::Small, col);
            let alt = match act {
                Act::Mute => Some(Act::PickDevice(true)),
                Act::Deafen => Some(Act::PickDevice(false)),
                _ => None,
            };
            self.hits.push(Hit { r: b, act, alt });
            x += b.w;
        }
    }

    /// One person below their voice channel.
    pub fn voice_row(&mut self, cv: &mut Canvas, r: Rect, list: Rect, conn: &str) {
        let Some(v) = self.d.voices.get(conn).cloned() else { return };
        let t = self.theme.clone();
        let c = &t.colors;
        let user = self.d.users.get(&v.user_id).cloned().unwrap_or(User { id: v.user_id, ..Default::default() });
        let ours = self.voice.call.as_ref().is_some_and(|c| c.chan == v.channel_id);
        let talks = ours && self.voice.talking.contains(&v.user_id);
        if self.hot(&r) {
            cv.rrect(r, self.px(t.shape.radius as f32), c.hover);
        }
        let cy = r.y + r.h / 2;
        let s = self.px(20.0);
        let av = Rect::new(r.x + self.px(20.0), cy - s / 2, s, s);
        if talks {
            let ring = av.inset(-self.px(2.0));
            cv.rrect(ring, (ring.w * self.round() / 100).max(self.px(2.0)), c.accent);
        }
        self.avatar_in(cv, &r, av, &user, v.guild_id);
        let mut right = r.right() - self.px(8.0);
        let stage = self.d.channels.get(&v.channel_id).is_some_and(|c| c.kind == 13);
        let part = crate::stage::word(v.part());
        let listens = stage && !part.is_empty();
        let deaf = v.deaf || v.self_deaf;
        if !listens && (deaf || v.mute || v.self_mute) {
            let s = if deaf { Sign::Deaf } else { Sign::Muted };
            // A button has room at its sides, which isn't needed here.
            let w = self.sign_w(s) - self.px(if self.cfg.icons { 14.0 } else { 16.0 });
            self.sign(cv, s, Rect::new(right - w, r.y, w, r.h), Face::Small, c.faint);
            right -= w + self.px(8.0);
        }
        if ours && v.user_id != self.d.me.id && self.volume(v.user_id) == 0 {
            let w = self.sign_w(Sign::MutedHere) - self.px(12.);
            self.sign(cv, Sign::MutedHere, Rect::new(right - w, r.y, w, r.h), Face::Small, c.accent);
            right -= w + self.px(8.);
        }
        if v.self_video {
            let w = self.sign_w(Sign::VideoOn) - self.px(12.);
            self.sign(cv, Sign::VideoOn, Rect::new(right - w, r.y, w, r.h), Face::Small, c.accent);
            right -= w + self.px(8.);
        }
        let mut watch = None;
        for (s, _) in [(part, listens), ("live", v.self_stream)].into_iter().filter(|w| w.1).rev() {
            let w = self.tw(s, Face::Small);
            let live = s == "live";
            let at = Rect::new(right - w - self.px(6.0), r.y, w + self.px(10.0), r.h);
            let col = match (live, live && self.hot(&at)) {
                (_, true) => c.bright,
                (true, _) => c.accent,
                _ => c.faint,
            };
            self.txt(cv, s, right - w, cy, w, Face::Small, col);
            watch = watch.or((live && v.user_id != self.d.me.id).then_some(at));
            right -= w + self.px(8.0);
        }
        let name = self.d.user_name(v.user_id, v.guild_id);
        let x = av.right() + self.px(8.0);
        let own = self.d.guild(v.guild_id).and_then(|g| g.color_of(v.user_id)).map(|r| t.readable(r));
        let col = own.unwrap_or(if talks { c.bright } else { c.muted });
        self.txt(cv, &name, x, cy, right - x, Face::Ui, col);
        let (act, alt) = (Act::Profile(v.user_id), Some(Act::PersonMenu(v.user_id)));
        self.hits.push(Hit { r: r.intersect(&list), act, alt });
        if let Some(at) = watch {
            self.on(at.intersect(&list), Act::Watch(v.connection_id));
        }
    }
}

/// The volume at `x` on a line `w` long, in steps of 5.
fn percent(x: i32, w: i32, most: i32) -> i32 {
    let v = x as f32 / w.max(1) as f32 * most as f32;
    ((v / 5.0).round() as i32 * 5).clamp(0, most)
}

/// Where the line of a volume ends.
fn most(u: Id) -> i32 {
    if matches!(u, NOISE | SATURATION) {
        100
    } else {
        MAX
    }
}

/// The bits per second to send, from what a channel allows. Direct messages say nothing.
fn rate(channel: i32) -> i32 {
    if channel <= 0 {
        64000
    } else {
        // More than this can't be heard in one voice.
        channel.clamp(8000, 128_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(conn: &str, chan: Id, version: u64) -> VoiceState {
        VoiceState { connection_id: conn.into(), channel_id: chan, user_id: 5, version, ..Default::default() }
    }

    impl App {
        fn choose_and_share(&mut self) {
            let c = self.voice.call.as_ref().unwrap();
            self.share_screen(true, c.chan, c.no);
        }
    }

    pub(super) fn sharing() -> (App, std::sync::mpsc::Receiver<Value>) {
        let (net, _, sent) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        a.offline = None;
        for id in [1, 2] {
            a.d.channels.insert(id, Channel { id, guild_id: 3, kind: 2, ..Default::default() });
        }
        a.join(1);
        let c = a.voice.call.as_mut().unwrap();
        c.conn = "here".into();
        c.until = None;
        let no = c.no;
        a.voice_news(no, News::Live);
        a.start_camera(1, no, "test".into());
        a.choose_and_share();
        let both = VoiceState { self_video: true, self_stream: true, ..state("here", 1, 4) };
        a.voice_state(both);
        let c = a.voice.call.as_ref().unwrap();
        assert!(c.video && c.sending);
        sent.try_iter().for_each(drop);
        (a, sent)
    }

    #[test]
    fn bring_to_my_channel_checks_the_destination_like_dragging() {
        let (mut a, _) = sharing();
        a.d.me.id = 5;
        let mut guild = Guild { id: 3, ..Default::default() };
        guild.members.insert(5, Mem::default());
        guild.roles.insert(3, Role { id: 3, permissions: (1 << CONNECT) | (1 << MOVE), ..Default::default() });
        a.d.guilds.push(guild);
        a.voice_state(VoiceState { guild_id: 3, user_id: 6, ..state("peer", 2, 1) });
        let offered = |a: &App| a.voice_items(6).iter().any(|(label, _)| label == "Bring to my channel");
        assert!(offered(&a) && a.may_carry(6, 2, 1));
        let rule = Overwrite { id: 3, deny: 1 << MOVE, ..Default::default() };
        a.d.channels.get_mut(&1).unwrap().permission_overwrites.push(rule);
        assert!(!a.may_carry(6, 2, 1));
        assert!(!offered(&a));
    }

    #[test]
    fn local_mutes_restore_each_level_and_never_tell_the_channel() {
        let (mut a, sent) = sharing();
        let stream = 5 | voice::SCREEN;
        a.cfg.volumes.extend([(5, 65), (stream, 145)]);
        a.local_mute(5);
        assert_eq!((a.volume(5), a.volume(stream)), (0, 145));
        assert!(a.voice_items(5).iter().any(|(s, a)| s == "Unmute for me" && matches!(a, Act::LocalMute(5))));
        a.local_mute(stream);
        a.local_mute(5);
        assert_eq!((a.volume(5), a.volume(stream)), (65, 0));
        a.local_mute(stream);
        assert_eq!(a.volume(stream), 145);
        a.local_mute(stream);
        a.slide = Some((stream, Rect::new(0, 0, 200, 1)));
        a.slide_to(75);
        assert_eq!(a.volume(stream), 75);
        a.slide_to(0);
        a.local_mute(stream);
        assert_eq!(a.volume(stream), 100);
        assert!(sent.try_recv().is_err());
    }

    #[test]
    fn latency_repaints_the_call_below_a_narrow_chat() {
        let (mut a, _) = sharing();
        a.stop_sharing();
        a.size = (520, 640);
        a.area_side = Rect::default();
        a.dirty = Rect::default();
        let no = a.voice.call.as_ref().unwrap().no;
        a.voice_news(no, News::Latency(Some(Duration::from_millis(32))));
        assert!(a.dirty.contains(465, 594));
        assert!(!a.dirty.contains(465, 200));
    }

    #[test]
    fn elapsed_time_survives_reconnecting_but_latency_does_not() {
        let (mut a, _) = sharing();
        let c = a.voice.call.as_mut().unwrap();
        let no = c.no;
        assert_eq!(c.connection(), "<1 min");
        c.since = Some(Instant::now() - Duration::from_secs(65 * 60));
        a.area_side = Rect::new(60, 48, 232, 500);
        a.dirty = Rect::default();
        a.voice_news(no, News::Latency(Some(Duration::from_millis(32))));
        assert!(a.dirty.contains(250, a.area_side.bottom() + a.bars_height(232) - 48));
        assert_eq!(a.voice.call.as_ref().unwrap().connection(), "1h 05m · 32 ms");
        a.voice_news(no, News::Again);
        a.voice_news(no, News::Live);
        assert_eq!(a.voice.call.as_ref().unwrap().connection(), "1h 05m");
        a.join(2);
        let c = a.voice.call.as_ref().unwrap();
        assert!(c.since.is_none() && c.minutes == 0 && c.ping.is_none());
    }

    #[test]
    fn old_updates_cannot_move_a_call() {
        let (mut a, sent) = sharing();
        a.voice_state(state("here", 2, 3));
        a.voice_state(state("elsewhere", 2, 6));
        let c = a.voice.call.as_ref().unwrap();
        assert_eq!(c.chan, 1);
        assert!(c.live && c.video && c.sending);
        assert!(sent.try_recv().is_err());
    }

    #[test]
    fn moving_waits_for_a_new_call_before_sharing() {
        for how in ["moderator", "join", "rejoin"] {
            let (mut a, sent) = sharing();
            let old = a.voice.call.as_ref().unwrap().no;
            match how {
                "moderator" => a.voice_state(state("here", 2, 5)),
                "join" => a.join(2),
                _ => a.rejoin(),
            }
            a.voice_news(old, News::Live);
            a.choose_and_share();
            let c = a.voice.call.as_ref().unwrap();
            assert!(!c.live && c.until.is_some(), "{how}");
            assert!(c.preview.is_none() && c.share.is_none() && !c.screen_sound && a.watch.is_none());
            if how == "moderator" {
                assert!(sent.try_recv().is_err(), "the old connection no longer exists");
                let no = c.no;
                a.voice.call.as_mut().unwrap().conn = "new".into();
                a.voice_news(no, News::Live);
            }
            let c = a.voice.call.as_ref().unwrap();
            let updates: Vec<_> = sent.try_iter().filter(|v| v["op"] == 4).collect();
            assert_eq!(updates.len(), 1, "{how}");
            let d = &updates[0]["d"];
            assert_eq!(d["channel_id"], c.chan.to_string());
            assert_eq!(d["self_video"], false);
            assert_eq!(d["self_stream"], false);
        }
    }

    #[test]
    fn losing_stream_permission_stops_both_sources_together() {
        let (mut a, sent) = sharing();
        a.voice_state(state("here", 1, 5));
        let c = a.voice.call.as_ref().unwrap();
        assert!(!c.video && !c.sending && c.camera.is_none() && c.share.is_none());
        for v in sent.try_iter().filter(|v| v["op"] == 4) {
            assert_eq!(v["d"]["self_video"], false);
            assert_eq!(v["d"]["self_stream"], false);
        }
    }

    #[test]
    fn the_shared_screen_is_shown_while_the_window_is_looked_at() {
        let (mut a, _) = sharing();
        (a.size, a.focused) = ((1180, 820), true);
        let own = a.voice.call.as_ref().unwrap().own.clone().unwrap();
        assert_eq!(a.own_height(240), 135);
        let r = Rect::new(0, 0, 240, 135);
        let mut buf = vec![0; 240 * 135];
        let mut draw = |a: &mut App| a.own_view(&mut Canvas { buf: &mut buf, w: 240, clip: r }, r);
        a.focus(false);
        draw(&mut a);
        assert!(own.asleep.load(std::sync::atomic::Ordering::Relaxed), "drawn, but not looked at");
        a.focus(true);
        draw(&mut a);
        assert!(!own.asleep.load(std::sync::atomic::Ordering::Relaxed));
        a.video_hidden(true);
        assert!(own.asleep.load(std::sync::atomic::Ordering::Relaxed));
        assert!(buf.iter().any(|p| *p != buf[0]), "the picture is there");
        a.stop_sharing();
        assert_eq!(a.own_height(240), 0);
        assert!(a.voice.call.as_ref().unwrap().own.is_none());
    }

    #[test]
    fn a_late_off_update_is_for_the_previous_camera_and_screen() {
        let (mut a, _) = sharing();
        let c = a.voice.call.as_ref().unwrap();
        let (no, camera, screen) = (c.no, c.camera.unwrap(), c.share.unwrap());
        a.stop_camera();
        a.stop_sharing();
        a.start_camera(1, no, "test2".into());
        a.choose_and_share();
        a.voice_news(no, News::Camera(camera, false));
        a.voice_news(no, News::Sharing(screen, false));
        a.voice_state(state("here", 1, 5));
        let c = a.voice.call.as_ref().unwrap();
        assert!(c.video && c.sending);
        a.voice_state(VoiceState { self_video: true, self_stream: true, ..state("here", 1, 6) });
        a.voice_state(state("here", 1, 7));
        let c = a.voice.call.as_ref().unwrap();
        assert!(!c.video && !c.sending);
    }

    #[test]
    fn before_joining_both_camera_and_screen_are_visible_without_subscribing() {
        let (net, _, sent) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        a.d.heard_of(VoiceState { self_stream: true, self_video: true, ..state("peer", 7, 1) });
        let r = Rect::new(0, 0, 232, 28);
        let mut buf = vec![0; 232 * 28];
        a.voice_row(&mut Canvas { buf: &mut buf, w: 232, clip: r }, r, r, "peer");
        assert!(a.signs.iter().any(|(_, s)| *s == crate::icons::Caption::Icon(Sign::VideoOn)));
        assert!(a.hits.iter().any(|h| matches!(&h.act, Act::Watch(c) if c == "peer")));
        assert!(a.watch.is_none() && a.voice.call.is_none() && sent.try_recv().is_err());
    }

    #[test]
    fn people_move_and_leave() {
        let mut d = Data::default();
        assert!(d.heard_of(state("a", 1, 2)));
        assert!(!d.heard_of(state("a", 1, 2)), "nothing new");
        assert!(!d.heard_of(state("a", 9, 1)), "older than what is known");
        assert!(d.heard_of(state("a", 2, 3)));
        assert!(d.in_voice(1).is_empty());
        assert_eq!(d.in_voice(2).len(), 1);
        assert!(d.heard_of(state("a", 0, 4)));
        assert!(d.voices.is_empty());
    }

    #[test]
    fn a_volume_goes_from_silent_to_double() {
        assert_eq!([-50, 0, 88, 100, 101, 200, 900].map(|x| percent(x, 200, MAX)), [0, 0, 90, 100, 100, 200, 200]);
        assert_eq!(percent(5, 0, MAX), 200);
    }

    #[test]
    fn screen_sharing_is_not_offered_without_permission() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        a.offline = None;
        a.d.me.id = 5;
        let mut g = Guild { id: 3, owner: 99, ..Default::default() };
        g.roles.insert(3, Role { id: 3, permissions: (1 << CONNECT) | (1 << SPEAK), ..Default::default() });
        g.members.insert(5, Mem::default());
        a.d.guilds.push(g);
        a.d.channels.insert(1, Channel { id: 1, guild_id: 3, kind: 2, ..Default::default() });
        a.d.channels.insert(2, Channel { id: 2, guild_id: 3, kind: 13, ..Default::default() });
        a.join(1);
        let mut buf = vec![0; 240 * 80];
        let mut cv = Canvas { buf: &mut buf, w: 240, clip: Rect::new(0, 0, 240, 80) };
        a.bars_view(&mut cv, Rect::new(0, 0, 240, 80));
        assert!(!a.hits.iter().any(|h| matches!(h.act, Act::ShareScreen)), "bar offered share without permission");
        a.act(Act::ChanMenu(1));
        let Some(crate::app::Popup::Menu { items, .. }) = &a.popup else { panic!("no menu") };
        assert!(!items.iter().any(|(_, act)| matches!(act, Act::ShareScreen)), "menu offered share without permission");
        // Even with STREAM permission, a stage listener cannot share a screen.
        a.d.guilds[0].roles.get_mut(&3).unwrap().permissions |= 1 << STREAM;
        a.join(2);
        a.act(Act::ChanMenu(2));
        let Some(crate::app::Popup::Menu { items, .. }) = &a.popup else { panic!("no stage menu") };
        assert!(!items.iter().any(|(_, act)| matches!(act, Act::ShareScreen)), "stage listener menu offered share");
    }

    #[test]
    fn reconnecting_clears_talking_indicators() {
        let (mut a, _) = sharing();
        let no = a.voice.call.as_ref().unwrap().no;
        a.voice_news(no, News::Talking(vec![99], true));
        assert_eq!(a.voice.talking, [99, a.d.me.id]);
        a.voice_news(no, News::Again);
        assert!(a.voice.talking.is_empty());
    }

    #[test]
    fn share_menu_waits_for_the_call_to_connect() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        a.headless = true;
        a.offline = None;
        a.d.channels.insert(1, Channel { id: 1, guild_id: 3, kind: 2, ..Default::default() });
        a.join(1);
        a.choose_share();
        assert!(a.popup.is_none());
        assert_eq!(a.toast.as_ref().map(|t| t.0.as_str()), Some("Wait for the call to connect."));
    }

    #[test]
    fn a_state_with_nothing_in_it_is_read() {
        let v: VoiceState = serde_json::from_str(
            r#"{"guild_id":null,"channel_id":null,"user_id":null,"connection_id":null,"member":null}"#,
        )
        .unwrap();
        assert_eq!((v.channel_id, v.connection_id.as_str()), (0, ""));
        assert_eq!(rate(0), 64000);
        assert_eq!(rate(384_000), 128_000);
    }
}
