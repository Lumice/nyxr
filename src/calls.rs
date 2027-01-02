//! Voice as the person sees it: who is in which channel, joining and leaving,
//! calls that ring, and the bar at the bottom of the sidebar. The sound itself is
//! in voice/.

mod playback;
pub mod quality;
mod ringing;
mod seats;
mod viewers;

pub use self::seats::{together, Row};
use crate::admin::req;
use crate::app::{Act, App, Data, Hit};
use crate::canvas::{Canvas, Color, Rect};
use crate::icons::Sign;
use crate::model::*;
use crate::net::Ev;
use crate::os::Awake;
use crate::talk::{MIC, NOISE, OUTPUT, SOUNDS};
use crate::trace;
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
    #[cfg(target_os = "linux")]
    camera_request: Option<(u64, crate::os::Wake)>,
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
    /// The channel we walk over from, until Fluxer lets us into the other one.
    from: Option<Id>,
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
        (self.queued, self.from) = (None, None);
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
        #[cfg(target_os = "linux")]
        {
            self.camera_request = None;
        }
        if self.camera.take().is_some() {
            if let Some(call) = &self.sound {
                call.camera(None)
            }
        }
        self.preview = None;
        self.video = false;
    }
    fn using_camera(&self) -> bool {
        #[cfg(target_os = "linux")]
        if self.camera_request.is_some() {
            return true;
        }
        self.camera.is_some()
    }

    pub fn camera_item(&self) -> (String, Act) {
        if self.using_camera() {
            ("Turn off camera".into(), Act::CameraOff)
        } else {
            ("Turn on camera".into(), Act::Camera)
        }
    }
    /// Our own screen, as the others see it.
    pub fn own_screen(&self) -> Option<Arc<voice::Screen>> {
        self.own.clone()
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
    /// When someone began to talk after a pause, and when they were heard last.
    pub spoke: std::collections::HashMap<Id, (Instant, Instant)>,
    /// What streams show before they are watched, by connection.
    pub shots: std::collections::HashMap<String, crate::watch::Shot>,
    /// The picture of our own stream that Fluxer has.
    pub sent: Option<crate::watch::Sent>,
    /// Whoever sends those of a stream, by its name.
    pub sender: Option<(String, std::sync::mpsc::Sender<crate::watch::Say>)>,
    /// One that is being removed, and how many there were.
    pub going: Option<crate::watch::Going>,
    pub goings: u64,
    pub graph: crate::watch::Graph,
    pub tones: crate::watch::Tones,
    /// A call that rings here, until when, and its sound.
    pub ring: Option<(Id, Instant, Option<voice::Chime>)>,
    alerted: Option<(Id, Id)>,
    pub devices: Vec<Device>,
    pub traits: Vec<String>,
    /// Someone who is being dragged to another channel.
    pub carry: Option<Carry>,
    /// The people in the sidebar and where they are, for picking them up.
    pub spots: Vec<(Rect, Id, Seat)>,
    /// Whose devices are listed, and in which channel.
    pub opened: std::collections::HashSet<(Id, Id)>,
    count: u64,
}

impl Voices {
    /// Starts with mute and deafen as they were left.
    pub fn left(cfg: &crate::app::Config) -> Voices {
        Voices { muted: cfg.muted, deaf: cfg.deaf, ..Default::default() }
    }

    pub fn self_muted(&self) -> bool {
        self.muted || self.deaf
    }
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
                self.came_back(&v);
                self.voices.insert(v.connection_id.clone(), v);
                true
            }
        }
    }

    /// An app that lost its connection comes back to the channel with a new one, and Fluxer
    /// may not say that the old one is gone. Our own calls look after themselves.
    fn came_back(&mut self, v: &VoiceState) {
        if v.session_id.is_empty() || v.user_id == self.me.id {
            return;
        }
        self.voices.retain(|conn, o| {
            let old = *conn != v.connection_id
                && (o.user_id, o.channel_id) == (v.user_id, v.channel_id)
                && o.session_id == v.session_id;
            if old {
                let (user, chan) = (o.user_id, o.channel_id);
                trace::note(|| {
                    format!("voice: /users/{user} came back to /channels/{chan}, dropped connection {}", tail(conn))
                });
            }
            !old
        });
    }

    /// What a report says of someone who came, left or moved. `was` is where this connection
    /// was before. Nothing else about them is noted.
    fn went(&self, was: Id, user: Id, chan: Id, conn: &str) -> Option<String> {
        let what = match (was, chan) {
            (0, 0) => "left, but wasn't known to be there".into(),
            (0, _) => format!("came to /channels/{chan}"),
            (_, 0) => format!("left /channels/{was}"),
            _ if was == chan => return None,
            _ => format!("moved from /channels/{was} to /channels/{chan}"),
        };
        let at = if chan == 0 { was } else { chan };
        let there = self.voices.values().filter(|v| v.user_id == user && v.channel_id == at && at != 0).count();
        Some(format!("voice: /users/{user} {what}, connection {}, {there} of theirs there now", tail(conn)))
    }
}

/// Enough of a connection's name to tell it from the others.
fn tail(conn: &str) -> String {
    let from = conn.char_indices().rev().nth(3).map_or(0, |(i, _)| i);
    format!("…{}", &conn[from..])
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
    pub fn call_audio(&self) -> Option<crate::os::tray::CallAudio> {
        let c = self.voice.call.as_ref()?;
        let own = self.d.voices.get(&c.conn).filter(|v| !c.conn.is_empty() && v.channel_id == c.chan);
        Some(crate::os::tray::CallAudio {
            server_mute: own.is_some_and(|v| v.mute),
            server_deafen: own.is_some_and(|v| v.deaf),
            listen_only: !self.d.can_in(c.chan, SPEAK)
                || self.my_part().is_some_and(|p| p != crate::stage::Part::Speaks),
            push_to_talk: self.must_hold(c.chan),
        })
    }

    pub fn tell_voice(&self) {
        let Some(c) = self.voice.call.as_ref().filter(|c| !c.moved) else { return };
        let guild = (c.guild != 0).then(|| c.guild.to_string());
        let mut d = json!({
            "guild_id": guild, "channel_id": c.chan.to_string(), "self_mute": self.voice.self_muted(),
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
        if !self.headless && !crate::os::camera_allowed() {
            return;
        }
        #[cfg(target_os = "linux")]
        if !self.headless && crate::os::flatpak() {
            return self.ask_for_cameras(false);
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
        #[cfg(target_os = "linux")]
        if crate::os::flatpak() && device == crate::os::PORTAL_CAMERA {
            return self.ask_for_cameras(true);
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
    #[cfg(target_os = "linux")]
    fn ask_for_cameras(&mut self, allow: bool) {
        let Some(c) = self.voice.call.as_mut().filter(|c| !c.using_camera()) else { return };
        let Ok((keep, end)) = crate::os::Wake::pair() else { return self.say("Couldn't look for cameras.") };
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let (no, request) = (c.no, NEXT.fetch_add(1, Relaxed));
        let tx = self.net.desktop.clone();
        if !crate::net::spawn("camera portal", move || {
            let got = if allow { crate::os::discover_cameras(&end) } else { crate::os::cameras() };
            if !end.drain() {
                tx(crate::net::Ev::CameraChoices { no, request, allow, got });
            }
        }) {
            return self.say("Couldn't look for cameras.");
        }
        c.camera_request = Some((request, keep));
        self.all();
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn camera_choices(
        &mut self,
        no: u64,
        request: u64,
        allow: bool,
        got: Result<Vec<(String, String)>, String>,
    ) {
        let Some(c) = self
            .voice
            .call
            .as_mut()
            .filter(|c| c.no == no && c.camera_request.as_ref().is_some_and(|(pending, _)| *pending == request))
        else {
            return;
        };
        c.camera_request = None;
        let chan = c.chan;
        let live = c.live;
        self.all();
        if !live || self.offline.is_some() || !self.may_share() {
            return;
        }
        let items = match got {
            Err(why) => return self.say(why),
            Ok(list) if list.is_empty() => return,
            Ok(list) if allow && list.len() == 1 => {
                return self.start_camera(chan, no, list.into_iter().next().unwrap().0)
            }
            Ok(list) => list.into_iter().map(|(id, name)| (name, Act::UseCamera(chan, no, id))).collect(),
        };
        self.over(crate::app::Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub fn stop_camera(&mut self) {
        if let Some(c) = self.voice.call.as_mut().filter(|c| c.using_camera()) {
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
            let sound = self.headless || (cfg!(target_os = "linux") && !crate::os::flatpak());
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
            self.upload_end();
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
        self.upload_end();
        let until = Some(Instant::now() + ANSWER);
        match &mut self.voice.call {
            // Within a server, and with an answer to the last request, one can walk over.
            Some(v) if v.guild == guild && guild != 0 && !v.conn.is_empty() => {
                self.watch = None;
                self.voice.count += 1;
                let from = v.from.unwrap_or(v.chan);
                v.wait_for_room(chan, self.voice.count);
                v.from = Some(from);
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
                    #[cfg(target_os = "linux")]
                    camera_request: None,
                    preview: None,
                    video: false,
                    camera_seen: false,
                    share_seen: false,
                    greeted: None,
                    since: None,
                    minutes: 0,
                    ping: None,
                    from: None,
                    until,
                    queued: None,
                });
            }
        }
        if !self.voice.muted
            && !self.voice.deaf
            && self.d.can_in(chan, SPEAK)
            && !crate::os::microphone(self.voice.count)
        {
            self.voice.muted = true;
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

    /// How awake the computer has to stay. A call goes on while the screen is off, but what
    /// is shared or watched needs it. Video that is out of sight doesn't.
    pub fn wakefulness(&self) -> Awake {
        let Some(c) = &self.voice.call else { return Awake::Off };
        let watching = || self.watch.as_ref().is_some_and(|w| w.wanted().iter().any(|(s, _)| !s.portrait));
        if c.share.is_some() || c.camera.is_some() || watching() {
            Awake::Screen
        } else {
            Awake::System
        }
    }

    pub fn stay_awake(&mut self) {
        let level = self.wakefulness();
        self.awake.set(level, !self.headless);
    }

    /// Leaves without a sound. Says whether we really were in the call.
    fn quit(&mut self) -> bool {
        self.upload_end();
        let Some(c) = self.voice.call.take() else { return false };
        self.watch = None;
        self.voice.tones = Default::default();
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

    #[cfg(any(target_os = "android", test))]
    pub fn mic_answer(&mut self, no: u64, yes: bool) {
        if self.voice.call.as_ref().is_none_or(|c| c.no != no) {
            return;
        }
        if !yes {
            self.say("You can listen. Allow microphone access to speak.");
        } else if self.voice.muted && !self.voice.deaf {
            self.hush_self(false);
        }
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
        // Before the system has a say: a microphone it withholds isn't a choice to keep.
        (self.cfg.muted, self.cfg.deaf) = (v.muted, v.deaf);
        self.cfg.save();
        if !v.deaf && !v.muted && v.call.as_ref().is_some_and(|c| !crate::os::microphone(c.no)) {
            v.muted = true;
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
        self.pop_redraw();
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
        (c.conn, c.until, c.queued, c.from) = (w.connection_id, None, None, None);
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
                            let side = Rect::new(list.x, 0, list.w + self.px(1.), self.size.1);
                            Rect { y: list.bottom(), ..self.footer(side).0 }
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
                self.own_box_news();
                return;
            }
            News::Talking(mut who, own) => {
                who.retain(|u| *u != me);
                if own {
                    who.push(me);
                }
                if who != self.voice.talking {
                    self.heard(&who);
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
        let was_in = old.map_or(0, |o| o.channel_id);
        if chan != 0 && old.is_some_and(|o| o.version > v.version) {
            return;
        }
        let (camera, screen) = (v.self_video, v.self_stream);
        let was = old.is_some_and(|o| o.mute);
        let before = self.company().filter(|_| !ours);
        let part = self.my_part().filter(|_| ours && chan != 0);
        // Only of the server that is open or has our call. Others would crowd out the rest.
        let near =
            v.guild_id == self.guild_of(self.chan) || self.voice.call.as_ref().is_some_and(|c| c.guild == v.guild_id);
        let (user, conn) = (v.user_id, v.connection_id.clone());
        let changed = self.d.heard_of(v);
        if let Some(line) = near.then(|| self.d.went(was_in, user, chan, &conn)).flatten() {
            trace::note(|| line);
        }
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
        // When we walk over to another channel, Fluxer first ends the old connection and then
        // lets us in with a new one.
        if let Some(c) = self.voice.call.as_mut().filter(|c| chan == 0 && c.until.is_some() && c.chan != was_in) {
            c.conn.clear();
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
                // On Android the incoming call channel owns the sound.
                let quiet = cfg!(target_os = "android")
                    || self.headless
                    || self.cfg.streamer
                    || !self.cfg.call_sounds
                    || self.cfg.sound_volume == 0;
                let sound = if quiet {
                    None
                } else {
                    voice::Chime::ring(&self.cfg.out, self.cfg.sound_volume, self.cfg.fluxer_sounds)
                };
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
        let Some(call) = self.voice.call.as_ref().filter(|c| c.until.is_some()) else { return };
        let Some(why) = refusal(code) else { return };
        // Whoever can't walk over stays where they were.
        let from = call.from;
        self.hung_up(why);
        if let Some(chan) = from {
            self.join(chan);
            self.say(why);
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
        if self.voice.call.as_ref().is_some_and(InCall::using_camera) && !self.may_share() {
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
        if crate::os::route().is_some() {
            crate::os::select(&d.id);
            return;
        }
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
        self.pop_redraw();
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
        self.volume_at(u, line, x);
    }

    pub(crate) fn volume_at(&mut self, u: Id, line: Rect, x: i32) {
        self.set_volume(u, percent(x - line.x, line.w, most(u)));
    }
    /// A key moves a slider one step.
    pub fn slide_by(&mut self, u: Id, more: bool) {
        let now = if u == SATURATION { self.cfg.display.saturation } else { self.volume(u) };
        let v = (now + if more { 5 } else { -5 }).clamp(0, most(u));
        if u == SATURATION {
            self.chat_change(Change::Saturation(v));
            self.all();
        } else {
            self.set_volume(u, v);
        }
        if u == SOUNDS {
            self.try_sounds();
        }
        self.cfg.save();
    }
    fn set_volume(&mut self, u: Id, v: i32) {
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
        self.pop_redraw();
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
        self.knob(cv, line, 0, v, MAX, t.colors.border);
        self.on(row, Act::Volume(u));
    }
    /// The same in the settings, where the words stand before it.
    /// The line ends where `r` does. With `left` the number starts where `r` does.
    pub fn slider(&mut self, cv: &mut Canvas, r: Rect, view: &Rect, u: Id, left: bool) {
        let v = if u == SATURATION { self.cfg.display.saturation } else { self.volume(u) };
        let (now, w) = (format!("{v}%"), self.px(54.0));
        let mid = r.y + r.h / 2;
        let tw = self.tw(&now, Face::Ui);
        let x = if left { r.x } else { r.x + w - self.px(12.0) - tw };
        self.txt(cv, &now, x, mid, tw, Face::Ui, self.theme.colors.muted);
        // The knob stays within the line, and what can be pressed goes a little past it.
        let ends = self.px(6.0);
        let out = self.px(10.0) - ends;
        let hit = Rect::new(r.x + w - out, r.y, r.w - w + 2 * out, r.h);
        let line = Rect { y: mid - self.px(4.0) / 2, ..self.track(&hit) };
        let c = &self.theme.colors;
        let track = if u == SATURATION { c.faint } else { c.border };
        self.knob(cv, line, ends, v, most(u), track);
        self.on(hit.intersect(view), Act::Volume(u));
    }
    /// How loud the microphone is.
    pub fn meter(&mut self, cv: &mut Canvas, r: Rect, level: f32, left: bool) {
        let t = self.theme.clone();
        let h = self.px(6.0);
        let w = if left { 0 } else { self.px(54.0) };
        let line = Rect::new(r.x + w, r.y + (r.h - h) / 2, r.w - w, h);
        cv.rrect(line, h / 2, t.colors.border);
        let w = (line.w as f32 * level) as i32;
        if w > 0 {
            cv.rrect(Rect { w: w.max(h), ..line }, h / 2, t.colors.accent);
        }
        self.talk.meter = line;
    }
    /// The knob moves along `line`, which is drawn longer by `ends` on both sides.
    pub(crate) fn knob(&mut self, cv: &mut Canvas, line: Rect, ends: i32, v: i32, most: i32, track: Color) {
        let t = self.theme.clone();
        let c = &t.colors;
        let (round, knob) = (line.h / 2, self.px(12.0));
        let at = line.x + line.w * v / most;
        cv.rrect(Rect { x: line.x - ends, w: line.w + 2 * ends, ..line }, round, track);
        cv.rrect(Rect { x: line.x - ends, w: at - line.x + ends, ..line }, round, c.accent);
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
            v.extend(self.watch_choices(&at.connection_id));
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
        self.call_height() * bars + self.own_height(wide)
    }

    fn call_height(&self) -> i32 {
        if self.touch.on {
            return self.px(88.);
        }
        self.px(if self.size.1 < self.px(430.) { 62. } else { self.metrics().call })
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
        let p = own.frame();
        if p.w > 0 {
            let (w, h) = (r.w as i64 * p.h as i64, r.h as i64 * p.w as i64);
            // As large as fits, in the middle.
            let (w, h) = if w <= h { (r.w, (w / p.w as i64) as i32) } else { ((h / p.h as i64) as i32, r.h) };
            cv.video(Rect::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w.max(1), h.max(1)), &p);
        }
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
        let height = self.call_height();
        if let Some(id) = self.voice.ring.as_ref().map(|r| r.0) {
            let title = format!("{} is calling", self.d.chan_name(id));
            self.bar(
                cv,
                Rect { y, h: height, ..area },
                &title,
                "",
                id,
                vec![(Sign::Answer, Act::Join(id), true), (Sign::Ignore, Act::Ignore, false)],
            );
            y += height;
        }
        let high = self.own_height(area.w);
        self.own_view(cv, Rect { y, h: high, ..area });
        y += high;
        let Some(c) = &self.voice.call else { return };
        let (id, live, broken) = (c.chan, c.live, c.broken);
        let queued = c.queued.is_some();
        let part = self.my_part().filter(|p| *p != crate::stage::Part::Speaks);
        let (word, stage) = part.map(|p| self.stage_bar(p)).unwrap_or_default();
        let audio = self.call_audio().unwrap_or_default();
        let state = match (live, broken) {
            _ if c.ringing() && !c.sending => "ringing".into(),
            (true, _) if c.sending && !c.viewers.is_empty() => format!("{} watching", c.viewers.len()),
            (true, _) if c.sending => "sharing".into(),
            (true, _) if c.share.is_some() => "choosing".into(),
            (true, _) if audio.server_deafen => "deafened by a moderator".into(),
            (true, _) if audio.server_mute => "muted by a moderator".into(),
            (true, _) if part.is_some() => word.into(),
            (true, _) if audio.listen_only => "listen only".into(),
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
        let (m, d) = (self.voice.self_muted(), self.voice.deaf);
        // Listeners have nothing to mute.
        let mut acts = if part.is_some() { stage } else { Vec::new() };
        if self.area_side.w == 0 || self.touch.on {
            if part.is_none() {
                acts.push((if m { Sign::Unmute } else { Sign::Mute }, Act::Mute, m));
            }
            acts.push((if d { Sign::Undeafen } else { Sign::Deafen }, Act::Deafen, d));
        }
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
        if c.using_camera() {
            acts.push((Sign::CameraOff, Act::CameraOff, true));
        } else if (!self.touch.on || live) && self.may_share() {
            acts.push((Sign::Camera, Act::Camera, false));
        }
        if c.share.is_some() {
            if c.screen_sound {
                acts.push((Sign::ScreenSound, Act::StopScreenSound, true));
            }
            acts.push((Sign::StopSharing, Act::StopSharing, true));
        } else if (!self.touch.on || live) && self.may_share() {
            acts.push((Sign::ShareScreen, Act::ShareScreen, false));
        }
        // Words take more room than icons. Keep Leave in reach even in a narrow list.
        let room = area.w - self.px(16.);
        if self.touch.on {
            let slots = (area.w / self.px(48.)).max(3) as usize;
            if acts.len() + 1 > slots {
                let more = acts.drain(slots - 2..).map(|(s, a, _)| (s.words().into(), a)).collect();
                acts.push((Sign::More, Act::More(more), false));
            }
        } else if !self.cfg.icons || room < (acts.len() + 1) as i32 * self.px(21.) {
            let leave = self.sign_w(Sign::Leave);
            self.fit_tools(&mut acts, room - leave);
        }
        acts.push((Sign::Leave, Act::Leave, false));
        let name = self.d.chan_name(id);
        self.bar(cv, Rect { y, h: height, ..area }, &name, &state, id, acts);
    }

    fn bar(&mut self, cv: &mut Canvas, r: Rect, name: &str, state: &str, id: Id, acts: Vec<(Sign, Act, bool)>) {
        let t = self.theme.clone();
        let c = &t.colors;
        cv.fill(Rect::new(r.x, r.y, r.w, self.px(1.0)), c.border);
        if self.touch.on {
            let pad = self.px(12.);
            let title = Rect { h: self.px(40.), ..r };
            let mid = title.y + title.h / 2;
            let info = (self.tw(state, Face::Small) + pad).min(r.w / 2);
            self.txt(cv, name, r.x + pad, mid, r.w - info - 2 * pad, Face::Name, c.bright);
            self.txt(cv, state, r.right() - info, mid, info - pad, Face::Small, c.muted);
            self.hits.push(Hit { r: title, act: Act::Open(id), alt: Some(Act::ChanMenu(id)) });
            let n = acts.len() as i32;
            for (i, (s, act, on)) in acts.into_iter().enumerate() {
                let x = r.x + i as i32 * r.w / n;
                let b = Rect::new(x, title.bottom(), r.x + (i as i32 + 1) * r.w / n - x, r.h - title.h);
                let col = match s {
                    Sign::Leave | Sign::Ignore => c.danger,
                    _ if on => c.accent,
                    _ => c.bright,
                };
                self.drawing(cv, s, b, self.px(23.), col);
                self.on(b, act);
            }
            return;
        }
        let tall = r.h > self.px(62.);
        let pad = self.px(crate::view::EDGE);
        let cy = r.y + self.px(if tall && state.is_empty() { 25. } else { 16. });
        let sw = if state.is_empty() || tall { 0 } else { self.tw(state, Face::Small) + self.px(8.0) };
        let top = Rect::new(r.x, r.y + self.px(2.0), r.w, self.px(if tall { 48. } else { 30. }));
        let col = if self.hot(&top) { c.bright } else { c.text };
        self.txt(cv, name, r.x + pad, cy, r.w - 2 * pad - sw, Face::Name, col);
        self.hits.push(Hit { r: top, act: Act::Open(id), alt: Some(Act::ChanMenu(id)) });
        if !state.is_empty() {
            let at = if tall {
                Rect::new(r.x + pad, cy + self.px(10.), r.w - 2 * pad, self.px(20.))
            } else {
                Rect { x: r.right() - pad - sw, w: sw + pad, ..top }
            };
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
            if tall {
                self.txt(cv, state, at.x, at.y + at.h / 2, at.w, Face::Small, col);
            } else {
                self.txt(cv, state, at.x + self.px(8.0), cy, sw, Face::Small, col);
            }
        }
        // What shows of the first icon is below the name.
        let mut x = r.x + self.px(8.0);
        let max_width = if self.cfg.icons { (r.w - self.px(16.)) / acts.len().max(1) as i32 } else { r.w };
        for (s, act, on) in acts {
            let w = if tall && self.cfg.icons { max_width } else { self.sign_w(s).min(max_width) };
            let b = Rect::new(x, r.y + self.px(if tall { 50. } else { 30. }), w, self.px(self.metrics().button));
            self.call_button(cv, b, s, act, on);
            x += b.w;
        }
    }

    pub(crate) fn call_button(&mut self, cv: &mut Canvas, b: Rect, s: Sign, act: Act, on: bool) {
        let t = self.theme.clone();
        let c = &t.colors;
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

    #[test]
    fn phone_call_controls_fit_and_leave_room_to_hang_up() {
        let (mut a, _) = sharing();
        a.touch.on = true;
        a.stop_camera();
        a.stop_sharing();
        for w in [192, 240, 360] {
            a.hits.clear();
            let h = a.call_height();
            let mut buf = vec![0; (w * h) as usize];
            let r = Rect::new(0, 0, w, h);
            let mut cv = Canvas { buf: &mut buf, w, clip: r };
            a.bars_view(&mut cv, r);
            for hit in &a.hits {
                if matches!(hit.act, Act::Open(_)) {
                    continue;
                }
                assert!(hit.r.w >= 48 && hit.r.h >= 48 && hit.r.right() <= w && hit.r.bottom() <= h);
                assert!(!matches!(hit.act, Act::WatchFloat(_) | Act::WatchPop(_)));
            }
            assert!(a.hits.iter().any(|hit| matches!(hit.act, Act::Leave)));
            assert!(a.hits.iter().any(|hit| matches!(hit.act, Act::Mute)));
            let offers = |matches: fn(&Act) -> bool| {
                a.hits.iter().any(|h| match &h.act {
                    Act::More(items) => items.iter().any(|(_, act)| matches(act)),
                    act => matches(act),
                })
            };
            assert!(offers(|act| matches!(act, Act::Camera)));
            assert!(offers(|act| matches!(act, Act::ShareScreen)));
        }
    }

    #[test]
    fn tray_mute_and_deafen_before_a_call_are_kept_for_the_next_start() {
        use crate::os::tray::Command;

        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut cfg = crate::app::Config::from_table(Default::default());
        cfg.settings_unreadable = true;
        let mut a = App::new(net, cfg, 1.);
        let next = |a: &App| {
            let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
            App::new(net, crate::app::Config::from_table(a.cfg.table()), 1.)
        };
        assert!(a.voice.call.is_none());
        assert!(!a.voice.self_muted());
        a.on_ev(Ev::Tray(Command::Mute));
        assert!(next(&a).choice(1).muted);
        a.on_ev(Ev::Tray(Command::Deafen));
        let voice = next(&a).choice(1);
        assert!(voice.muted && voice.deaf);
        a.act(Act::Mute);
        let voice = next(&a).choice(1);
        assert!(!voice.muted && !voice.deaf);
    }

    #[test]
    fn call_audio_tracks_the_channel_without_changing_saved_mute() {
        let (mut a, _) = sharing();
        a.cfg.push = true;
        assert!(a.call_audio().unwrap().push_to_talk);
        a.hold_key(&a.cfg.talk_key.clone(), true);
        assert!(!a.voice.self_muted());
        a.voice_state(VoiceState { mute: true, ..state("here", 1, 5) });
        assert!(a.call_audio().unwrap().server_mute);
        assert!(!a.voice.self_muted() && !a.cfg.muted);
        a.d.channels.get_mut(&1).unwrap().kind = 13;
        a.voice_state(VoiceState { suppress: true, ..state("here", 1, 6) });
        let audio = a.call_audio().unwrap();
        assert!(audio.listen_only && !audio.server_mute);
        assert!(!a.voice.self_muted() && !a.cfg.muted);
    }

    #[test]
    fn microphone_permission_only_unmutes_the_call_that_asked() {
        let (mut a, _sent) = sharing();
        let no = a.voice.call.as_ref().unwrap().no;
        a.hush_self(false);
        a.mic_answer(no, false);
        assert!(a.voice.muted);
        a.mic_answer(no, true);
        assert!(!a.voice.muted);
        a.hush_self(false);
        a.join(2);
        a.mic_answer(no, true);
        assert!(a.voice.muted);
    }

    pub(super) fn sharing() -> (App, std::sync::mpsc::Receiver<Value>) {
        let (a, _, sent) = sharing_at("http://127.0.0.1:1".into());
        (a, sent)
    }

    type Sharing = (App, std::sync::mpsc::Receiver<Ev>, std::sync::mpsc::Receiver<Value>);
    fn sharing_at(api: String) -> Sharing {
        let (net, ev, sent) = crate::net::fake(api);
        net.http.set_token("mine");
        let mut a = App::new(net, crate::app::Config::load(), 1.);
        // Tests have no settings folder, which isn't what these are about.
        a.cfg.settings_unreadable = false;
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
        a.cfg.overview.mine = true;
        a.choose_and_share();
        let both = VoiceState { self_video: true, self_stream: true, ..state("here", 1, 4) };
        a.voice_state(both);
        let c = a.voice.call.as_ref().unwrap();
        assert!(c.video && c.sending);
        sent.try_iter().for_each(drop);
        (a, ev, sent)
    }

    /// Notes what is asked of it, with whose session. The removal of a picture takes a while,
    /// and the first ones may fail.
    fn api(mut failures: usize) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let (mut all, mut buf) = (Vec::new(), [0u8; 65536]);
                let text = loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    all.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&all).to_lowercase();
                    let long = text.split("content-length: ").nth(1).and_then(|t| t.split("\r\n").next()?.parse().ok());
                    let there = text.split_once("\r\n\r\n").map(|t| t.1.len());
                    if n == 0 || there.is_some_and(|n| n >= long.unwrap_or(0)) {
                        break text;
                    }
                };
                let who = text.split("authorization: ").nth(1).and_then(|t| t.lines().next()).unwrap_or("nobody");
                if text.starts_with("delete") {
                    std::thread::sleep(Duration::from_millis(150));
                }
                let _ = tx.send(format!("{} {who}", text.split(' ').take(2).collect::<Vec<_>>().join(" ")));
                let fails = text.starts_with("delete") && failures > 0;
                failures -= usize::from(fails);
                let status = if fails { "503 Busy" } else { "204 No Content" };
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        (at, rx)
    }

    /// Lets the time pass as the window does: `tick` only comes when it is due.
    fn pass(a: &mut App, ev: &std::sync::mpsc::Receiver<Ev>, mut over: impl FnMut(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(8);
        a.settled();
        while !over(a) {
            assert!(Instant::now() < end, "it never came");
            if let Ok(e) = ev.recv_timeout(Duration::from_millis(10)) {
                a.on_ev(e);
            }
            if a.next_wake().is_some_and(|t| t <= Instant::now()) {
                a.tick();
            }
            a.settled();
        }
    }

    const PICTURE: &str = "/v1/streams/3%3a1%3ahere/preview mine";

    #[test]
    fn the_picture_of_our_screen_goes_before_we_do() {
        type End = fn(&mut App);
        let ends: [(&str, End); 4] = [
            ("leaving", |a| a.leave()),
            ("another channel", |a| a.join(2)),
            ("no longer sharing", |a| a.stop_sharing()),
            ("the setting", |a| a.cfg.overview.mine = false),
        ];
        for (what, end) in ends {
            let (at, asked) = api(0);
            let (mut a, ev, sent) = sharing_at(at);
            let mut got = vec![];
            pass(&mut a, &ev, |_| {
                got.extend(asked.try_iter());
                !got.is_empty()
            });
            assert_eq!(got, [format!("post {PICTURE}")], "{what}");
            sent.try_iter().for_each(drop);
            end(&mut a);
            a.settled();
            // Fluxer would refuse the removal once it knows that we left.
            assert!(sent.try_iter().next().is_none(), "{what}: said too early");
            pass(&mut a, &ev, |a| a.voice.going.is_none());
            assert_eq!(asked.try_iter().collect::<Vec<_>>(), [format!("delete {PICTURE}")], "{what}");
            let said: Vec<Value> = sent.try_iter().filter(|v| v["op"] == 4).collect();
            match what {
                "leaving" => assert_eq!((said.len(), &said[0]["d"]["channel_id"]), (1, &Value::Null)),
                "another channel" => assert_eq!((said.len(), &said[0]["d"]["channel_id"]), (1, &json!("2"))),
                "no longer sharing" => assert_eq!((said.len(), &said[0]["d"]["self_stream"]), (1, &json!(false))),
                _ => assert!(said.is_empty()),
            }
        }
    }

    #[test]
    fn leaving_waits_for_a_second_try() {
        let (at, asked) = api(1);
        let (mut a, ev, sent) = sharing_at(at);
        pass(&mut a, &ev, |_| asked.try_iter().next().is_some());
        sent.try_iter().for_each(drop);
        a.leave();
        pass(&mut a, &ev, |_| asked.try_iter().next().is_some());
        assert!(sent.try_iter().next().is_none());
        pass(&mut a, &ev, |a| a.voice.going.is_none());
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [format!("delete {PICTURE}")]);
        assert_eq!(sent.try_iter().filter(|v| v["op"] == 4).count(), 1);
    }

    #[test]
    fn a_late_removal_spares_the_picture_of_the_next_share() {
        // It fails twice, so the next try would come after the new picture.
        let (at, asked) = api(2);
        let (mut a, ev, _sent) = sharing_at(at);
        pass(&mut a, &ev, |_| asked.try_iter().next().is_some());
        a.stop_sharing();
        pass(&mut a, &ev, |a| a.voice.going.is_none());
        a.choose_and_share();
        let mut got = vec![];
        pass(&mut a, &ev, |_| {
            got.extend(asked.try_iter());
            got.last().is_some_and(|g| g.starts_with("post"))
        });
        let end = Instant::now() + Duration::from_secs(4);
        pass(&mut a, &ev, |_| Instant::now() > end);
        assert_eq!(asked.try_iter().count(), 0, "removed although it is shared again");
    }

    #[test]
    fn signing_out_and_quitting_wait_for_the_picture_to_go() {
        let ends: [fn(&mut App); 2] = [|a| a.act(Act::Logout), |a| a.upload_finish()];
        for end in ends {
            let (at, asked) = api(0);
            let (mut a, ev, _sent) = sharing_at(at);
            pass(&mut a, &ev, |_| asked.try_iter().next().is_some());
            end(&mut a);
            // Already done, and not only on its way.
            assert_eq!(asked.try_recv(), Ok(format!("delete {PICTURE}")));
        }
    }

    #[test]
    fn no_picture_is_sent_when_the_account_or_the_settings_say_no() {
        let no: [fn(&mut App); 3] =
            [|a| a.d.prefs.no_previews = true, |a| a.cfg.overview.mine = false, |a| a.cfg.settings_unreadable = true];
        for no in no {
            let (mut a, _) = sharing();
            no(&mut a);
            a.settled();
            assert!(a.voice.sent.is_none());
        }
        let (mut a, _) = sharing();
        a.settled();
        assert!(a.voice.sent.is_some() && a.upload_wake().is_some());
    }

    #[test]
    fn the_computer_stays_awake_from_the_first_moment_of_a_call_to_its_last() {
        let (mut a, _) = sharing();
        a.settled();
        assert_eq!(a.awake.level(), Awake::Screen);
        a.stop_sharing();
        a.stop_camera();
        a.settled();
        assert_eq!(a.awake.level(), Awake::System);
        a.leave();
        a.settled();
        assert_eq!(a.awake.level(), Awake::Off);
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
    fn walking_over_survives_the_end_of_the_old_connection() {
        let (mut a, sent) = sharing();
        a.join(2);
        // Fluxer says this before it lets us in.
        a.voice_state(state("here", 0, 5));
        let c = a.voice.call.as_ref().expect("still in a call");
        assert!(c.chan == 2 && c.conn.is_empty() && c.until.is_some());
        let updates: Vec<_> = sent.try_iter().filter(|v| v["op"] == 4).collect();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0]["d"]["channel_id"], "2");
        // Being taken out of the new one still ends it.
        let c = a.voice.call.as_mut().unwrap();
        (c.conn, c.until) = ("new".into(), None);
        a.voice_state(state("new", 2, 6));
        a.voice_state(state("new", 0, 7));
        assert!(a.voice.call.is_none());
    }

    #[test]
    fn whoever_is_not_let_in_goes_back() {
        let (mut a, sent) = sharing();
        a.join(2);
        a.refused("VOICE_CHANNEL_FULL");
        assert_eq!(a.voice.call.as_ref().unwrap().chan, 1);
        let to: Vec<_> = sent.try_iter().filter(|v| v["op"] == 4).map(|v| v["d"]["channel_id"].clone()).collect();
        assert_eq!(to, [json!("2"), Value::Null, json!("1")]);
        a.refused("VOICE_CHANNEL_FULL");
        assert!(a.voice.call.is_none(), "there is nowhere left to go back to");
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
        a.voice_row(&mut Canvas { buf: &mut buf, w: 232, clip: r }, r, r, &["peer".into()]);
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
    fn who_comes_back_leaves_no_old_connection_behind() {
        let of = |conn: &str, session: &str, chan| VoiceState { session_id: session.into(), ..state(conn, chan, 1) };
        let mut d = Data::default();
        d.heard_of(of("old", "app", 1));
        d.heard_of(of("phone", "other", 1));
        d.heard_of(of("elsewhere", "app", 2));
        d.heard_of(VoiceState { user_id: 6, ..of("someone", "app", 1) });
        d.heard_of(of("new", "app", 1));
        let there = |d: &Data| {
            let mut all: Vec<_> = d.voices.keys().cloned().collect();
            all.sort();
            all.join(" ")
        };
        assert_eq!(there(&d), "elsewhere new phone someone", "only the same app in the same channel");
        // A late word about the old connection changes nothing.
        assert!(!d.heard_of(of("old", "app", 0)));
        d.heard_of(of("new", "app", 0));
        assert_eq!(there(&d), "elsewhere phone someone");
        d.heard_of(of("phone", "other", 0));
        assert_eq!(d.in_voice(1).iter().map(|v| v.user_id).collect::<Vec<_>>(), [6]);
        // Without a session nobody knows whether it is the same app.
        d.heard_of(state("a", 3, 1));
        d.heard_of(state("b", 3, 1));
        assert_eq!(d.in_voice(3).len(), 2);
        // Our own call must not lose its connection to an older one.
        d.me.id = 5;
        d.heard_of(of("mine", "app", 4));
        d.heard_of(of("before", "app", 4));
        assert_eq!(d.in_voice(4).len(), 2);
    }

    #[test]
    fn a_report_says_who_came_and_left() {
        let mut d = Data::default();
        d.heard_of(state("connection-a", 1, 1));
        d.heard_of(state("connection-b", 1, 1));
        let said = |was, chan, conn: &str| d.went(was, 5, chan, conn);
        assert_eq!(
            said(0, 1, "connection-b").unwrap(),
            "voice: /users/5 came to /channels/1, connection …on-b, 2 of theirs there now"
        );
        assert_eq!(
            said(1, 0, "é1").unwrap(),
            "voice: /users/5 left /channels/1, connection …é1, 2 of theirs there now"
        );
        assert!(said(2, 1, "x").unwrap().contains("moved from /channels/2 to /channels/1"));
        assert!(said(0, 0, "").unwrap().contains("wasn't known to be there, connection …, 0 of"));
        assert_eq!(said(1, 1, "x"), None, "muting is nobody's business");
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
