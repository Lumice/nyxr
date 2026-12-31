//! A voice call. Fluxer hands out an address and a token, and behind the address is
//! a LiveKit server: a web socket to agree on things (wire.rs), and one WebRTC
//! connection for each direction of sound. One thread does all of that; two more
//! have the microphone and the speakers (sound.rs). Outside a call none of this is
//! in memory.

#[cfg(test)]
mod checks;
mod crypto;
mod cues;
mod data;
mod detour;
mod lib;
mod line;
mod quality;
mod share;
mod sound;
pub(crate) mod video;
mod wire;

pub use cues::{Cue, Cues, TAIL};
pub use quality::Quality;
pub use sound::{soft, Check, Chime, Microphone, Ports, Speakers, SCREEN};
#[cfg(not(target_os = "android"))]
pub use video::look;
pub use video::{formats, Picture, Screen, State};

use crate::net::{spawn, Sock};
use crate::os::{poll, raw, watch, Wake};
use detour::Detour;
pub(crate) use lib::{Decoder, Opus};
use line::Line;
use share::Feed;
use sound::{Frame, Shared, Voice};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{Direction, KeyframeRequestKind, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcError};
use tungstenite::Message as Ws;
use video::{Piece, Reel};
use wire::{Leave, Person, Side, Signal, Track};

/// The most pictures that are unpacked at once: ten streams, and the cameras beside them.
pub const PICTURES: usize = 25;

/// What it takes to get into a call.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Grant {
    pub endpoint: String,
    pub token: String,
    /// The secret of the people in the call, when it is encrypted between them.
    pub key: Option<String>,
}

/// How the person wants it.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Choice {
    pub muted: bool,
    pub deaf: bool,
    /// How much of the noise to take out of the microphone, in percent.
    pub clean: i32,
    pub echo: bool,
    /// A key has to be held to be heard.
    pub push: bool,
    /// How loud the own voice is sent, in percent.
    pub gain: i32,
    pub output: i32,
    pub lift: bool,
    pub bits: i32,
    pub ports: Ports,
}

#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// Sound goes both ways.
    Live,
    /// Round trip on the receiving media connection, when measured.
    Latency(Option<Duration>),
    /// The connection broke and is being made again.
    Again,
    /// It is over, and why.
    Failed(String),
    /// Something doesn't work, but the call goes on.
    Trouble(String),
    /// Who is talking: users, and whether we are.
    Talking(Vec<u64>, bool),
    /// There is another picture of the screen being watched, or it can't be shown.
    Picture,
    /// The same for the screen that we share.
    Preview,
    /// A share started sending, or ended (including a cancelled picker).
    Sharing(u64, bool),
    ScreenSound(u64, bool),
    Camera(u64, bool),
}

enum Order {
    Muted(bool),
    Volume(u64, f32),
    Grant(Grant),
    Watch(Vec<(Arc<Screen>, u8)>),
    Share(Feed, Option<share::Request>),
}

/// A call, until it is dropped.
pub struct Call {
    orders: mpsc::Sender<Order>,
    wake: Wake,
    shared: Arc<Shared>,
    /// Starts the threads for the microphone and the speakers.
    sound: Box<dyn Fn() + Send>,
}

impl Call {
    pub fn start(
        grant: Grant,
        choice: Choice,
        volumes: HashMap<u64, f32>,
        cues: Arc<Cues>,
        tell: impl Fn(News) + Send + Sync + 'static,
    ) -> Result<Call, String> {
        let opus = Opus::load()?;
        let shared = Arc::new(Shared { cues, ..Shared::default() });
        shared.muted.store(choice.muted || choice.deaf, Relaxed);
        shared.deaf.store(choice.deaf, Relaxed);
        shared.clean.store(choice.clean, Relaxed);
        shared.echo.store(choice.echo && !crate::os::SYSTEM_ECHO, Relaxed);
        shared.push.store(choice.push, Relaxed);
        shared.gain.store(choice.gain, Relaxed);
        shared.output.store(choice.output, Relaxed);
        shared.lift.store(choice.lift, Relaxed);
        shared.bits.store(choice.bits, Relaxed);
        let (orders, rx) = mpsc::channel();
        let (frames_tx, frames) = mpsc::channel();
        let (wake, waked) = Wake::pair().map_err(|e| e.to_string())?;
        let tell: Arc<dyn Fn(News) + Send + Sync> = Arc::new(tell);

        *shared.ports.lock().unwrap() = choice.ports;
        let nudge = Arc::new(wake.again().map_err(|e| e.to_string())?);
        let (all, t) = (shared.clone(), tell.clone());
        let sound = Box::new(move || {
            let (sh, tell, frames, nudge) = (all.clone(), t.clone(), frames_tx.clone(), nudge.clone());
            let send = move |f| {
                let _ = frames.send(f);
                nudge.ring();
            };
            let trouble = move |e| tell(News::Trouble(e));
            sound::start("microphone", all.clone(), trouble.clone(), move |turn| sound::listen(opus, &sh, turn, &send));
            let sh = all.clone();
            sound::start("speakers", all.clone(), trouble, move |turn| sound::play(&sh, turn));
        });
        // No fallible setup after starting the sound workers. Only Call can stop them.
        let sh = shared.clone();
        let nudge = wake.again().map_err(|e| e.to_string())?;
        sound();
        spawn("call", move || {
            let talking = (vec![], false);
            let mut run = Run {
                opus,
                shared: sh,
                orders: rx,
                frames,
                wake: waked,
                nudge,
                tell,
                volumes,
                talking,
                blocked: false,
                watching: vec![],
                able: Arc::default(),
            };
            if let Some(why) = run.keep(grant) {
                (run.tell)(News::Failed(why));
            }
            run.shared.over.store(true, Relaxed);
        });
        Ok(Call { orders, wake, shared, sound })
    }

    fn order(&self, o: Order) {
        let _ = self.orders.send(o);
        self.wake.ring();
    }
    pub fn quiet(&self, muted: bool, deaf: bool) {
        self.shared.muted.store(muted || deaf, Relaxed);
        self.shared.deaf.store(deaf, Relaxed);
        self.order(Order::Muted(muted || deaf));
    }
    pub fn clean(&self, percent: i32) {
        self.shared.clean.store(percent, Relaxed);
    }
    pub fn echo(&self, on: bool) {
        self.shared.echo.store(on && !crate::os::SYSTEM_ECHO, Relaxed);
    }
    /// Whether a key has to be held to be heard.
    pub fn push(&self, on: bool) {
        self.shared.push.store(on, Relaxed);
    }
    pub fn hold(&self, on: bool) {
        self.shared.held.store(on, Relaxed);
    }
    pub fn gain(&self, percent: i32) {
        self.shared.gain.store(percent, Relaxed);
    }
    pub fn playback(&self, percent: i32, lift: bool) {
        self.shared.output.store(percent, Relaxed);
        self.shared.lift.store(lift, Relaxed);
    }
    pub fn bitrate(&self, bits: i32) {
        self.shared.bits.store(bits, Relaxed);
    }
    /// Other devices, from now on.
    pub fn ports(&self, p: Ports) {
        *self.shared.ports.lock().unwrap() = p;
        self.shared.turn.fetch_add(1, Relaxed);
        (self.sound)();
    }
    pub fn volume(&self, user: u64, v: f32) {
        self.order(Order::Volume(user, v));
    }
    /// Only the visible remote pictures and their requested layers.
    pub fn watch(&self, s: Vec<(Arc<Screen>, u8)>) {
        self.order(Order::Watch(s));
    }
    pub fn quality(&self, quality: Quality) {
        *self.shared.quality.lock().unwrap() = quality;
    }
    pub fn share(&self, choice: Option<(u64, Arc<Screen>)>, with_sound: bool) {
        let request = choice.map(|(no, own)| share::Request {
            camera: None,
            own: Some(own),
            with_sound,
            no,
            #[cfg(windows)]
            picker: if cfg!(test) { Ok(None) } else { crate::os::Picker::choose().map(Some) },
        });
        self.order(Order::Share(Feed::Screen, request));
    }
    pub fn stop_screen_sound(&self) {
        self.order(Order::Share(Feed::Sound, None));
    }
    pub fn camera(&self, choice: Option<(u64, String, Arc<Screen>)>) {
        self.order(Order::Share(
            Feed::Camera,
            choice.map(|(no, device, pic)| share::Request {
                no,
                camera: Some((device, pic)),
                own: None,
                with_sound: false,
                #[cfg(windows)]
                picker: Ok(None),
            }),
        ));
    }
    /// The screen is seen again after it was not.
    pub fn seen(&self) {
        self.wake.ring();
    }
    /// How loud everyone was since this was asked last, with 0 for ourselves.
    pub fn levels(&self) -> Vec<(u64, f32)> {
        self.shared.levels()
    }
    /// The call goes on somewhere else: another channel, or another server.
    pub fn moved(&self, g: Grant) {
        self.order(Order::Grant(g));
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.shared.over.store(true, Relaxed);
        #[cfg(target_os = "android")]
        if let Some(socket) = self.shared.opening.lock().unwrap().take() {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        self.wake.ring();
    }
}

/// How a connection ended.
enum End {
    Over,
    Failed(String),
    Again(String),
    Moved(Grant),
}

struct Run {
    opus: Opus,
    shared: Arc<Shared>,
    orders: mpsc::Receiver<Order>,
    frames: mpsc::Receiver<Frame>,
    wake: Wake,
    /// The other end of `wake`, for threads that look for another way.
    nudge: Wake,
    tell: Arc<dyn Fn(News) + Send + Sync>,
    volumes: HashMap<u64, f32>,
    talking: (Vec<u64>, bool),
    /// UDP didn't get through before, so there is no point in waiting for it again.
    blocked: bool,
    /// The screen on show.
    watching: Vec<(Arc<Screen>, u8)>,
    able: Arc<video::Able>,
}

/// One of the two WebRTC connections.
struct Leg {
    side: Side,
    rtc: Rtc,
    /// One for each of our addresses that a server can be reached from.
    socks: Vec<(UdpSocket, SocketAddr)>,
    due: Instant,
    events: Vec<Event>,
    up: bool,
    /// Candidates that came before the description they belong to.
    early: Vec<Candidate>,
    /// When both sides had described themselves.
    described: Option<Instant>,
    /// The server's addresses for UDP and TCP.
    udp: Vec<SocketAddr>,
    tcp: Vec<SocketAddr>,
    /// Ways around a network that blocks UDP, and those tried already.
    detours: Vec<Detour>,
    tried: Vec<String>,
    /// A part of a picture made no sense and is missing.
    torn: bool,
}

impl Leg {
    fn new(side: Side) -> Leg {
        let now = Instant::now();
        let can = |c| side == Side::Down && formats().contains(&c);
        let rtc = Rtc::builder()
            .set_crypto_provider(Arc::new(crypto::provider()))
            .clear_codecs()
            .enable_opus(true, false)
            .enable_vp8(side == Side::Up || can(video::Codec::Vp8))
            .enable_h264(can(video::Codec::H264))
            .enable_av1(can(video::Codec::Av1))
            .enable_h265(can(video::Codec::H265))
            .enable_vp9(can(video::Codec::Vp9))
            // A whole picture can take a few hundred packets.
            .set_reordering_size_video(500)
            // Read the existing ICE keepalive measurements, also for listeners.
            .set_stats_interval((side == Side::Down).then_some(Duration::from_secs(10)))
            // Better a short hole than everything after it late.
            .set_reordering_size_audio(4)
            .set_reordering_timeout_audio(Some(Duration::from_millis(40)))
            .build(now);
        Leg {
            side,
            rtc,
            socks: vec![],
            due: now,
            events: vec![],
            up: false,
            early: vec![],
            described: None,
            udp: vec![],
            tcp: vec![],
            detours: vec![],
            tried: vec![],
            torn: false,
        }
    }

    /// Sends what is waiting and collects what happened. str0m wants this after every change.
    fn pump(&mut self) -> Result<(), String> {
        loop {
            let out = match self.rtc.poll_output() {
                // Someone sent nonsense, or the server added its trailer to an empty picture.
                Err(RtcError::Packet(..)) => {
                    self.torn = true;
                    continue;
                }
                o => o.map_err(|e| e.to_string())?,
            };
            match out {
                Output::Timeout(t) => {
                    self.due = t;
                    return Ok(());
                }
                Output::Transmit(t) => {
                    let way = self.detours.iter_mut().find(|d| (d.proto(), d.mine) == (t.proto, t.source));
                    if let Some(d) = way {
                        d.send(&t.contents, t.destination);
                    } else if let Some((s, _)) = self.socks.iter().find(|s| s.1 == t.source && !shut("udp")) {
                        // A packet that can't be sent is a lost packet.
                        let _ = s.send_to(&t.contents, t.destination);
                    }
                }
                Output::Event(e) => self.events.push(e),
            }
        }
    }

    fn receive(&mut self) -> Result<(), String> {
        let mut buf = [0; 2000];
        for i in 0..self.socks.len() {
            while let Ok((n, source)) = self.socks[i].0.recv_from(&mut buf) {
                let Ok(contents) = buf[..n].try_into() else { continue };
                let destination = self.socks[i].1;
                let input =
                    Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination, contents });
                if self.rtc.accepts(&input) && !lose() {
                    self.rtc.handle_input(input).map_err(|e| e.to_string())?;
                    self.pump()?;
                }
            }
        }
        let mut came = vec![];
        self.detours.retain_mut(|d| {
            let fine = d.pump().is_ok();
            let (proto, mine) = (d.proto(), d.mine);
            came.extend(std::iter::from_fn(|| d.next()).map(|(from, data)| (proto, from, mine, data)));
            fine
        });
        for (proto, source, destination, data) in came {
            let Ok(contents) = data[..].try_into() else { continue };
            let input = Input::Receive(Instant::now(), Receive { proto, source, destination, contents });
            if self.rtc.accepts(&input) {
                self.rtc.handle_input(input).map_err(|e| e.to_string())?;
                self.pump()?;
            }
        }
        let now = Instant::now();
        if now >= self.due {
            self.rtc.handle_input(Input::Timeout(now)).map_err(|e| e.to_string())?;
            self.pump()?;
        }
        // Sent now, not when something else wakes us.
        self.detours.retain_mut(|d| d.pump().is_ok());
        Ok(())
    }

    /// Adds a way to reach the server, and says which of our addresses to tell it.
    fn reach(&mut self, c: Candidate) -> Result<Option<String>, String> {
        if self.described.is_none() {
            self.early.push(c);
            return Ok(None);
        }
        if c.proto() == Protocol::Tcp {
            // Kept for when UDP doesn't work.
            self.tcp.push(c.addr());
            self.rtc.add_remote_candidate(c);
            return self.pump().map(|()| None);
        }
        self.udp.push(c.addr());
        self.detours.iter_mut().for_each(|d| d.meet(c.addr()));
        // The address this machine would use for it. This sends nothing.
        let any: IpAddr = if c.addr().is_ipv4() { [0; 4].into() } else { [0; 16].into() };
        let mine = UdpSocket::bind((any, 0)).and_then(|s| s.connect(c.addr()).and_then(|()| s.local_addr()));
        let Ok(mine) = mine else { return Ok(None) };
        let mut line = None;
        if !self.socks.iter().any(|s| s.1.ip() == mine.ip()) {
            let s = UdpSocket::bind((mine.ip(), 0)).map_err(|e| e.to_string())?;
            s.set_nonblocking(true).map_err(|e| e.to_string())?;
            if self.side == Side::Down && !formats().is_empty() {
                crate::os::room(&s, 2 << 20);
            }
            let at = s.local_addr().map_err(|e| e.to_string())?;
            let own = Candidate::host(at, "udp").map_err(|e| e.to_string())?;
            line = Some(own.to_sdp_string());
            self.socks.push((s, at));
            self.rtc.add_local_candidate(own);
            self.pump()?;
        }
        self.rtc.add_remote_candidate(c);
        self.pump()?;
        Ok(line)
    }

    /// When to look for a way around, or None while there is no need.
    fn detour_at(&self, blocked: bool) -> Option<(Instant, Instant)> {
        let since = self.described.filter(|_| !self.up)?;
        let direct = since + if blocked { Duration::ZERO } else { UDP_FIRST };
        Some((direct, direct + TCP_FIRST))
    }

    /// Takes a way around into use, and gives our end of it.
    fn take(&mut self, mut d: Detour) -> Result<Option<String>, String> {
        if self.up {
            return Ok(None);
        }
        let own = d.candidate()?;
        self.udp.iter().for_each(|p| d.meet(*p));
        let line = own.to_sdp_string();
        self.detours.push(d);
        self.rtc.add_local_candidate(own);
        self.pump()?;
        Ok(Some(line))
    }
}

/// For tests: networks that let less through. NYXR_SHUT holds "udp", or "udp tcp".
fn shut(what: &str) -> bool {
    cfg!(test) && std::env::var("NYXR_SHUT").is_ok_and(|v| v.contains(what))
}

/// For tests: a network that loses packets, NYXR_LOSE of 100.
fn lose() -> bool {
    cfg!(test) && std::env::var("NYXR_LOSE").is_ok_and(|v| fastrand() % 100 < v.parse().unwrap_or(0))
}

/// `user_{user}_{connection}`
fn user_of(identity: &str) -> u64 {
    // Whoever listens to a stage gets the speakers as `m:{user}`.
    let user = identity.strip_prefix("user_").or(identity.strip_prefix("m:"));
    user.and_then(|s| s.split('_').next()).and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// `user_{user}_{connection}`
fn conn_of(identity: &str) -> &str {
    identity.strip_prefix("user_").and_then(|s| s.split_once('_')).map_or("", |s| s.1)
}

/// A person, their track, and the number its packets carry.
type Part = (String, String, String);

/// What each part of an offer carries.
fn tracks_in(sdp: &str) -> HashMap<Mid, Part> {
    let mut found = HashMap::new();
    for part in sdp.split("\nm=").skip(1) {
        let line = |name: &str| part.lines().find_map(|l| l.trim_end().strip_prefix(name));
        let (Some(mid), Some(msid)) = (line("a=mid:"), line("a=msid:")) else { continue };
        let Some((stream, track)) = msid.split_once(' ') else { continue };
        if line("a=inactive").is_none() {
            let who = stream.split('|').next().unwrap_or(stream);
            let number = line("a=ssrc:").and_then(|l| l.split(' ').next()).unwrap_or_default();
            found.insert(Mid::from(mid), (who.into(), track.into(), number.into()));
        }
    }
    found
}

/// How long to wait for a connection to come up.
const PATIENCE: Duration = Duration::from_secs(15);
/// How long to try UDP alone, and then how long to try TCP before asking a relay.
const UDP_FIRST: Duration = Duration::from_millis(2500);
const TCP_FIRST: Duration = Duration::from_millis(1500);

impl Run {
    /// Connects, and again when that breaks, until the call is over or it is no use.
    fn keep(&mut self, mut grant: Grant) -> Option<String> {
        let mut tries = 0;
        loop {
            let began = Instant::now();
            let mut was_live = false;
            let end = self.connect(&mut grant, &mut was_live);
            self.shared.speak.store(false, Relaxed);
            self.shared.lines.lock().unwrap().clear();
            self.talking = (vec![], false);
            self.frames.try_iter().for_each(drop);
            match end {
                End::Over => return None,
                End::Failed(why) => return Some(why),
                End::Moved(g) => (grant, tries) = (g, 0),
                End::Again(why) => {
                    if was_live && began.elapsed() > Duration::from_secs(30) {
                        tries = 0;
                    }
                    tries += 1;
                    if tries > 5 {
                        return Some(why);
                    }
                    if cfg!(test) {
                        println!("again, because {why}");
                    }
                    (self.tell)(News::Again);
                    // Listen for the end of the call while waiting.
                    let until = Instant::now() + Duration::from_millis(500 << tries.min(4));
                    while Instant::now() < until {
                        if self.shared.over.load(Relaxed) {
                            return None;
                        }
                        self.rest(until);
                        while let Ok(o) = self.orders.try_recv() {
                            match o {
                                Order::Grant(g) => (grant, tries) = (g, 0),
                                Order::Volume(u, v) => drop(self.volumes.insert(u, v)),
                                Order::Watch(w) => self.watching = w,
                                Order::Share(feed, Some(request)) => (self.tell)(feed.news(request.no, false)),
                                Order::Share(_, None) => {}
                                Order::Muted(_) => {}
                            }
                        }
                        self.frames.try_iter().for_each(drop);
                    }
                }
            }
        }
    }

    fn rest(&self, until: Instant) {
        poll(&mut [self.wake.watch()], until.saturating_duration_since(Instant::now()));
        self.wake.drain();
    }

    fn connect(&mut self, grant: &mut Grant, was_live: &mut bool) -> End {
        let secret = grant.key.as_deref().map(|k| Arc::new(crypto::Secret::new(k)));
        let base = grant.endpoint.trim_end_matches('/');
        let url = format!(
            "{base}/rtc?access_token={}&auto_subscribe=0&sdk=rust&version=2.0.0&protocol=15&os={}",
            grant.token,
            crate::os::NAME
        );
        #[cfg(not(target_os = "android"))]
        let result = crate::net::dial(&url);
        #[cfg(target_os = "android")]
        let result = {
            let result = crate::net::dial_with(&url, |socket| {
                let mut opening = self.shared.opening.lock().unwrap();
                if self.shared.over.load(Relaxed) {
                    return Err("The call ended.".into());
                }
                *opening = Some(socket.try_clone().map_err(|e| e.to_string())?);
                Ok(())
            });
            self.shared.opening.lock().unwrap().take();
            if self.shared.over.load(Relaxed) {
                return End::Over;
            }
            result
        };
        let mut ws = match result {
            Ok(w) => w,
            Err(e) if e.contains("401") || e.contains("403") => {
                return End::Failed("the voice server refused the invitation".into())
            }
            Err(e) => return End::Again(format!("the voice server doesn't answer: {e}")),
        };
        let Some(ws_fd) = crate::net::nonblocking(&ws) else { return End::Again("no connection".into()) };
        let mut s = Session::new(secret);
        let (found, ways) = mpsc::channel();
        let began = Instant::now();
        let (mut ping_every, mut ping_wait) = (Duration::from_secs(10), Duration::from_secs(20));
        let mut next_ping = began + ping_every;
        let mut heard = began;
        loop {
            // The web socket.
            loop {
                match ws.read() {
                    Ok(Ws::Binary(b)) => {
                        heard = Instant::now();
                        let Some(sig) = wire::read(&b) else { continue };
                        match sig {
                            Signal::Join { ping_every: e, ping_wait: w, .. } if e > 0 && w > 0 => {
                                ping_every = Duration::from_secs(e.clamp(1, 60));
                                ping_wait = Duration::from_secs(w.clamp(5, 120));
                                next_ping = Instant::now() + ping_every;
                            }
                            _ => {}
                        }
                        if let Signal::Token(t) = sig {
                            grant.token = t;
                            continue;
                        }
                        if let Signal::Leave(l, reason) = sig {
                            return match (l, reason) {
                                (Leave::Again, _) => End::Again("the voice server restarts".into()),
                                // 2: we are in the call from somewhere else.
                                (_, 2) => End::Failed("you joined from somewhere else".into()),
                                // 4 and 5: thrown out, or the room is gone.
                                (_, 4) => End::Failed("you were removed from the call".into()),
                                (_, 5 | 10) => End::Failed("the call ended".into()),
                                _ => End::Again("the voice server ended the connection".into()),
                            };
                        }
                        if let Err(e) = self.signal(&mut s, sig) {
                            return End::Again(e);
                        }
                    }
                    Ok(Ws::Close(_)) => return End::Again("the voice server closed the connection".into()),
                    Ok(_) => heard = Instant::now(),
                    Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => return End::Again("lost the voice server".into()),
                }
            }
            // The person.
            self.wake.drain();
            if self.shared.over.load(Relaxed) {
                let _ = ws.send(Ws::binary(wire::leave()));
                let _ = ws.close(None);
                let _ = ws.flush();
                return End::Over;
            }
            while let Ok(o) = self.orders.try_recv() {
                match o {
                    Order::Muted(m) if !s.track.is_empty() => s.out.push(wire::mute(&s.track, m)),
                    Order::Muted(_) => {}
                    Order::Volume(u, v) => {
                        self.volumes.insert(u, v);
                        let mut lines = self.shared.lines.lock().unwrap();
                        lines.values_mut().filter(|l| l.user == u).for_each(|l| l.line.volume = v);
                    }
                    Order::Grant(g) if g != *grant => {
                        let _ = ws.send(Ws::binary(wire::leave()));
                        let _ = ws.flush();
                        return End::Moved(g);
                    }
                    Order::Share(feed, no) => {
                        if let Err(e) = self.share(&mut s, feed, no) {
                            return End::Again(e);
                        }
                    }
                    Order::Watch(w) => {
                        self.watching = w;
                        s.begged = false;
                        self.tune(&mut s);
                    }
                    // Nothing changes, but whoever asked waits for word.
                    Order::Grant(_) if s.live => (self.tell)(News::Live),
                    Order::Grant(_) => {}
                }
            }
            // The sound.
            let mut me = self.talking.1;
            while let Ok(f) = self.frames.try_recv() {
                me = f.talking;
                if let Err(e) = s.send(f) {
                    return End::Again(e);
                }
            }
            me &= s.speak && !self.shared.muted.load(Relaxed);
            while let Ok((side, d)) = ways.try_recv() {
                match s.leg(side).take(d) {
                    Ok(Some(line)) => s.out.push(wire::candidate(side, &line)),
                    Ok(None) => {}
                    Err(e) => return End::Again(e),
                }
            }
            for leg in [&mut s.up, &mut s.down] {
                if let Err(e) = leg.receive() {
                    return End::Again(e);
                }
            }
            if let Err(e) = self.events(&mut s) {
                return End::Again(e);
            }
            for feed in [Feed::Screen, Feed::Camera, Feed::Sound] {
                if let Err(e) = self.publish(&mut s, feed) {
                    return End::Again(e);
                }
            }
            if let Err(e) = self.film(&mut s) {
                return End::Again(e);
            }
            let now = Instant::now();
            if s.hello.is_some_and(|t| t <= now) {
                if let Err(e) = s.say_hello() {
                    return End::Again(e);
                }
            }
            if s.live && !*was_live {
                *was_live = true;
                (self.tell)(News::Live);
            }
            let mut detour = None;
            for leg in [&mut s.up, &mut s.down] {
                // What brought a connection up tells what this network lets through.
                self.blocked |= leg.up && !leg.detours.is_empty();
                let Some((direct, relayed)) = leg.detour_at(self.blocked) else { continue };
                if now >= direct {
                    for to in leg.tcp.clone() {
                        self.look(leg, to.to_string(), &found, move || Detour::direct(to));
                    }
                }
                if now >= relayed {
                    for (r, url) in s.relays.iter().flat_map(|r| r.urls.iter().map(move |u| (r.clone(), u.clone()))) {
                        self.look(leg, url.clone(), &found, move || Detour::relayed(&url, &r.user, &r.secret));
                    }
                }
                detour = detour.into_iter().chain([direct, relayed].into_iter().filter(|t| *t > now)).min();
            }
            let late = |l: &Leg| l.described.is_some_and(|t| !l.up && now > t + PATIENCE);
            if !s.live && now > began + PATIENCE + UDP_FIRST || late(&s.up) || late(&s.down) {
                return End::Again("sound can't get through this network".into());
            }
            let talking = (self.shared.talking(), me);
            if talking != self.talking {
                self.talking = talking;
                (self.tell)(News::Talking(self.talking.0.clone(), me));
            }
            if now > heard + ping_wait {
                return End::Again("lost the voice server".into());
            }
            if now >= next_ping {
                next_ping = now + ping_every;
                let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                s.out.push(wire::ping(ms.map_or(0, |d| d.as_millis() as u64)));
            }
            for m in s.out.drain(..) {
                let _ = ws.send(Ws::binary(m));
            }
            let blocked = blocked(&mut ws);

            let mut fds = vec![watch(ws_fd, blocked), self.wake.watch()];
            fds.extend(s.up.socks.iter().chain(&s.down.socks).map(|k| watch(raw(&k.0), false)));
            let mut until = next_ping.min(s.up.due).min(s.down.due);
            if let Some(deadline) = s.deadline() {
                until = until.min(deadline);
            }
            for d in s.up.detours.iter().chain(&s.down.detours) {
                let (fd, more) = d.waits();
                fds.push(watch(fd, more));
                until = d.due().map_or(until, |t| until.min(t));
            }
            until = detour.into_iter().chain(s.hello.filter(|_| s.open)).fold(until, Instant::min);
            if !self.talking.0.is_empty() {
                // To notice when they stop.
                until = until.min(now + Duration::from_millis(100));
            }
            poll(&mut fds, until.saturating_duration_since(Instant::now()));
        }
    }

    /// Tries one way around in a thread of its own, once.
    fn look(
        &self,
        leg: &mut Leg,
        name: String,
        found: &mpsc::Sender<(Side, Detour)>,
        f: impl FnOnce() -> Result<Detour, String> + Send + 'static,
    ) {
        if leg.tried.contains(&name) || name.starts_with("stun") {
            return;
        }
        let direct = !name.starts_with("turn");
        let tag = name.clone();
        leg.tried.push(name);
        let (side, found) = (leg.side, found.clone());
        let Ok(nudge) = self.nudge.again() else { return };
        if direct && shut("tcp") {
            return;
        }
        spawn("detour", move || match f() {
            Ok(d) => {
                let _ = found.send((side, d));
                nudge.ring();
            }
            Err(e) if cfg!(test) => println!("no way around by {tag}: {e}"),
            Err(_) => {}
        });
    }

    /// The server lets us speak from now on, or no longer.
    fn may(&self, s: &mut Session, speak: bool) {
        self.shared.speak.store(speak, Relaxed);
        if s.speak == speak {
            return;
        }
        s.speak = speak;
        // An old writer cannot be used while a new publication is pending.
        if let Some(old) = s.mic.take() {
            s.retired.push(old);
        }
        s.awaiting_mic = speak.then(|| Instant::now() + PATIENCE);
        s.track.clear();
        s.cid.clear();
        if speak {
            s.cid = format!("nyxr-{:016x}", fastrand());
            s.out.push(wire::add_microphone(&s.cid, self.shared.muted.load(Relaxed), s.secret.is_some()));
        }
    }

    fn signal(&self, s: &mut Session, sig: Signal) -> Result<(), String> {
        let text = |e: &dyn std::fmt::Display| format!("the voice server said something strange: {e}");
        match sig {
            Signal::Join { me, others, trailer, relays, .. } => {
                s.me = me.sid;
                s.allowed = [me.share.unwrap_or(false), me.camera.unwrap_or(false), me.screen_sound.unwrap_or(false)];
                s.trailer = trailer;
                s.relays = relays;
                self.may(s, me.speak.unwrap_or(true));
                self.people(s, others);
                if !s.speak {
                    // Without a microphone, this is for the messages between clients.
                    self.offer(s)?;
                }
            }
            Signal::People(p) => self.people(s, p),
            Signal::Published { cid, sid } if cid == s.cid && s.speak => {
                s.awaiting_mic = None;
                s.track = sid;
                // It may have changed since the track was announced.
                s.out.push(wire::mute(&s.track, self.shared.muted.load(Relaxed)));
                self.offer(s)?;
            }
            Signal::Published { cid, sid } => {
                if let Some(share) = s.shares.iter_mut().flatten().find(|v| v.cid == cid) {
                    share.sid = sid;
                    self.offer(s)?;
                }
            }
            Signal::Mute(sid, true) if sid == s.track => {
                (self.tell)(News::Trouble("someone muted you".into()));
            }
            Signal::Unpublished(sid) | Signal::Mute(sid, true) => {
                if let Some(feed) = s.shares.iter().flatten().find(|v| !sid.is_empty() && v.sid == sid).map(|v| v.feed)
                {
                    self.share(s, feed, None)?;
                    (self.tell)(News::Trouble(format!("The voice server stopped the {}.", feed.name())));
                }
            }
            Signal::Answer(sdp, id) if id == 0 || id == s.offers => {
                let Some((p, _)) = s.pending.take() else { return Ok(()) };
                let answer = SdpAnswer::from_sdp_string(&sdp).map_err(|e| text(&e))?;
                s.up.rtc.sdp_api().accept_answer(p, answer).map_err(|e| text(&e))?;
                s.described(Side::Up)?;
                if std::mem::take(&mut s.again) {
                    self.offer(s)?;
                }
            }
            Signal::Offer(sdp, id) => {
                let old = std::mem::replace(&mut s.mids, tracks_in(&sdp));
                // A part that carries something else now counts its packets anew. str0m would
                // wait for the old count to go on, and drop what comes until then.
                for mid in old.keys().chain(s.mids.keys()).filter(|m| old.get(m) != s.mids.get(m)) {
                    s.down.rtc.direct_api().remove_media(*mid);
                }
                let offer = SdpOffer::from_sdp_string(&sdp).map_err(|e| text(&e))?;
                let answer = s.down.rtc.sdp_api().accept_offer(offer).map_err(|e| text(&e))?;
                s.out.push(wire::description(false, &answer.to_sdp_string(), id));
                s.described(Side::Down)?;
            }
            Signal::Candidate(side, json) => {
                #[derive(serde::Deserialize)]
                struct Init {
                    candidate: String,
                }
                // Those with hidden addresses are of no use here.
                let c = serde_json::from_str::<Init>(&json).ok();
                let c = c.and_then(|c| Candidate::from_sdp_string(&c.candidate).ok());
                if let Some(c) = c.filter(|c| matches!(c.proto(), Protocol::Udp | Protocol::Tcp)) {
                    s.reach(side, c)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Takes in who is there, and asks for the sound of everyone new.
    fn people(&self, s: &mut Session, people: Vec<Person>) {
        for p in people {
            if p.sid == s.me {
                for (i, may) in [p.share, p.camera, p.screen_sound].into_iter().enumerate() {
                    let Some(may) = may else { continue };
                    s.allowed[i] = may;
                    // Permission may come back before the next frame.
                    if let Some(share) = s.shares[i].as_ref().filter(|_| !may) {
                        share.stop();
                    }
                }
                if let Some(speak) = p.speak {
                    self.may(s, speak);
                }
                continue;
            }
            let user = user_of(&p.identity);
            let old = s.people.remove(&p.sid);
            if old.is_none() && !p.gone {
                // They want to know what we can show.
                s.greet(Duration::from_millis(100));
            }
            let (had, answered) = old.map(|h| (h.mics, h.answered)).unwrap_or_default();
            let gone = |t: &String| p.gone || !p.tracks.iter().any(|n| n.sid == *t);
            for t in had.iter().filter(|t| gone(t)) {
                self.shared.lines.lock().unwrap().remove(t);
            }
            if p.gone {
                continue;
            }
            // 2: a microphone. The sound of a shared screen (4) belongs to its picture.
            let mics = p.tracks.iter().filter(|t| t.audio && matches!(t.source, 0 | 2));
            let mics: Vec<String> = mics.map(|t| t.sid.clone()).collect();
            let new: Vec<String> = mics.iter().filter(|t| !had.contains(t)).cloned().collect();
            if !new.is_empty() {
                s.out.push(wire::subscribe(&new, true));
            }
            let one = |source| {
                p.tracks
                    .iter()
                    .find(|t| t.source == source && t.audio == (source == 4) && !t.muted && !t.sid.is_empty())
            };
            let (screen, camera, sound) = (one(3).cloned(), one(1).cloned(), one(4).map(|t| t.sid.clone()));
            s.people.insert(p.sid, Someone { user, identity: p.identity, answered, mics, screen, camera, sound });
        }
        self.tune(s);
    }

    /// Reconcile visible tiles with publications. Keep unaffected decoders running.
    fn tune(&self, s: &mut Session) {
        let mut want = vec![];
        let mut films = HashMap::new();
        for (w, quality) in self.watching.iter().take(PICTURES) {
            let from = s.people.values().find(|p| match conn_of(&p.identity) {
                "" => p.user == w.user,
                conn => conn == w.conn,
            });
            let track = from.and_then(|p| if w.camera { p.camera.as_ref() } else { p.screen.as_ref() });
            let same = track.is_some_and(|t| s.films.get(&t.sid).is_some_and(|f| Arc::ptr_eq(w, &f.screen)));
            let mut clear = |state| {
                s.films.retain(|_, f| !Arc::ptr_eq(w, &f.screen));
                if w.clear(state) {
                    (self.tell)(News::Picture);
                }
            };
            let Some(t) = track else {
                clear(State::Waiting);
                continue;
            };
            if !w.camera {
                want.extend(from.and_then(|p| p.sound.clone()));
            }
            let mut known = t.mimes.iter().filter(|m| !m.is_empty()).peekable();
            if known.peek().is_some() && !known.any(|m| video::Codec::of_mime(m).is_some()) {
                clear(State::Foreign);
                if !w.camera && !std::mem::replace(&mut s.begged, true) {
                    s.greet(Duration::from_secs(1));
                }
                continue;
            }
            if !same {
                clear(State::Waiting);
            }
            want.push(t.sid.clone());
            let mut film = s.films.remove(&t.sid).filter(|_| same).unwrap_or_else(|| Film {
                screen: w.clone(),
                quality: *quality,
                reel: None,
            });
            if film.quality != *quality && film.reel.is_some() {
                s.out.push(wire::picture(&t.sid, true, *quality));
            }
            film.quality = *quality;
            films.insert(t.sid.clone(), film);
        }
        let (over, new) = (without(&s.subs, &want), without(&want, &s.subs));
        if !over.is_empty() {
            s.out.push(wire::subscribe(&over, false));
            let mut lines = self.shared.lines.lock().unwrap();
            over.iter().for_each(|t| drop(lines.remove(t)));
        }
        if !new.is_empty() {
            s.out.push(wire::subscribe(&new, true));
        }
        s.subs = want;
        s.films = films;
    }

    fn film(&self, s: &mut Session) -> Result<(), String> {
        if s.refused != self.able.refused() {
            s.refused = self.able.refused();
            s.greet(Duration::ZERO);
        }
        for (sid, f) in &mut s.films {
            let w = &f.screen;
            if w.asleep.load(Relaxed) {
                if f.reel.take().is_some() {
                    s.out.push(wire::picture(sid, false, f.quality));
                }
                continue;
            }
            if f.reel.is_none() {
                s.out.push(wire::picture(sid, true, f.quality));
                let (tell, nudge) = (self.tell.clone(), self.nudge.again());
                let ring = move || nudge.iter().for_each(Wake::ring);
                let shown = move || tell(News::Picture);
                f.reel = Some(Reel::start(w.clone(), s.secret.clone(), self.able.clone(), shown, ring));
                w.lost.store(true, Relaxed);
            }
            if w.lost.swap(false, Relaxed) {
                let mid = s.mids.iter().find(|m| m.1 .1 == *sid).map(|m| *m.0);
                if let Some(mut to) = mid.and_then(|m| s.down.rtc.writer(m)) {
                    let _ = to.request_keyframe(None, KeyframeRequestKind::Pli);
                }
                s.down.pump()?;
            }
        }
        Ok(())
    }

    /// Describes our microphone, screen and messages to the other clients.
    fn offer(&self, s: &mut Session) -> Result<(), String> {
        if s.pending.is_some() {
            // One at a time.
            s.again = true;
            return Ok(());
        }
        let mut change = s.up.rtc.sdp_api();
        if s.channel.is_none() && !formats().is_empty() {
            s.channel = Some(change.add_channel(data::CHANNEL.into()));
        }
        if !s.track.is_empty() && s.sent != s.cid {
            s.sent = s.cid.clone();
            let (kind, way) = (MediaKind::Audio, Direction::SendOnly);
            s.mic = Some(change.add_media(kind, way, Some("nyxr".into()), Some(s.cid.clone()), None));
        }
        for old in s.retired.drain(..) {
            change.stop_media(old);
        }
        for v in s.shares.iter_mut().flatten().filter(|v| v.mid.is_none() && !v.sid.is_empty()) {
            v.mid = Some(change.add_media(
                if v.feed == Feed::Sound { MediaKind::Audio } else { MediaKind::Video },
                Direction::SendOnly,
                Some(if v.feed == Feed::Camera { "nyxr" } else { "screen_share" }.into()),
                Some(v.cid.clone()),
                None,
            ));
        }
        let Some((offer, pending)) = change.apply() else { return Ok(()) };
        s.up.pump()?;
        s.pending = Some((pending, Instant::now() + PATIENCE));
        // The answer to a number that was there before gets lost.
        s.offers += 1;
        s.out.push(wire::description(true, &offer.to_sdp_string(), s.offers));
        Ok(())
    }

    fn events(&self, s: &mut Session) -> Result<(), String> {
        if s.deadline().is_some_and(|at| Instant::now() >= at) {
            return Err("the voice server didn't answer".into());
        }
        if std::mem::take(&mut s.down.torn) {
            s.films.values_mut().filter_map(|f| f.reel.as_mut()).for_each(Reel::cut);
        }
        for leg in [&mut s.up, &mut s.down] {
            for e in std::mem::take(&mut leg.events) {
                match e {
                    Event::Connected => leg.up = true,
                    Event::PeerStats(stats) if s.live && leg.side == Side::Down => {
                        let ping = stats.selected_candidate_pair.and_then(|p| p.current_round_trip_time);
                        (self.tell)(News::Latency(ping.or(stats.rtt)));
                    }
                    Event::KeyframeRequest(k) if leg.side == Side::Up => {
                        if let Some(v) = s.shares.iter().flatten().find(|v| v.mid == Some(k.mid)) {
                            v.whole();
                        }
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) if leg.up => {
                        return Err("lost the voice server".into());
                    }
                    Event::ChannelOpen(id, _) if Some(id) == s.channel => {
                        s.open = true;
                        s.hello.get_or_insert_with(Instant::now);
                    }
                    Event::ChannelData(d) => {
                        let Some(who) = data::greeting(&d.data) else { continue };
                        let new = s.people.values_mut().find(|p| p.identity == who && !p.answered);
                        if let Some(p) = new {
                            p.answered = true;
                            s.hello.get_or_insert_with(Instant::now);
                        }
                    }
                    Event::MediaData(d) if leg.side == Side::Down => {
                        let Some((who, track, _)) = s.mids.get(&d.mid) else { continue };
                        // What the server puts in itself, while someone is muted, is silence.
                        if !s.trailer.is_empty() && d.data.ends_with(&s.trailer) {
                            continue;
                        }
                        let codec = match d.params.spec().codec {
                            Codec::H264 => Some(video::Codec::H264),
                            Codec::Vp8 => Some(video::Codec::Vp8),
                            Codec::Av1 => Some(video::Codec::Av1),
                            Codec::H265 => Some(video::Codec::H265),
                            Codec::Vp9 => Some(video::Codec::Vp9),
                            _ => None,
                        };
                        if let Some(codec) = codec {
                            if let Some(r) = s.films.get_mut(track).and_then(|f| f.reel.as_mut()) {
                                let time = (d.time.numer() as u128 * 1_000_000 / d.time.denom() as u128) as i64;
                                let (at, key, gap) = (Instant::now(), d.is_keyframe(), !d.contiguous);
                                r.push(Piece { codec, at, time, key, gap, data: d.data });
                            }
                            continue;
                        }
                        // What is no longer listened to may still come for a moment.
                        let Some(user) = listener(s.people.get(who), track, &s.subs) else { continue };
                        let data = match &s.secret {
                            Some(k) => k.open(&d.data),
                            None => Some(d.data.to_vec()),
                        };
                        let Some(data) = data else { continue };
                        let mut lines = self.shared.lines.lock().unwrap();
                        if !lines.contains_key(track) {
                            let volume = self.volumes.get(&user).copied().unwrap_or(1.0);
                            let line = Line::new(self.opus, volume)?;
                            lines.insert(track.clone(), Voice { user, line, heard: None, peak: 0. });
                        }
                        if let Some(v) = lines.get_mut(track) {
                            v.line.push(d.time.numer(), !d.contiguous, data, d.network_time);
                        }
                    }
                    _ => {}
                }
            }
        }
        // Without anyone to hear, the server may leave our half for later.
        s.live |= s.down.up && (s.up.up || !s.speak);
        Ok(())
    }
}

fn listener(from: Option<&Someone>, track: &str, subs: &[String]) -> Option<u64> {
    let p = from?;
    if p.sound.as_deref() == Some(track) {
        return subs.iter().any(|t| t == track).then_some(p.user | SCREEN);
    }
    p.mics.iter().any(|t| t == track).then_some(p.user)
}

fn blocked(ws: &mut Sock) -> bool {
    matches!(ws.flush(), Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock)
}

/// A number nobody else picks.
fn fastrand() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

/// What is in `a` but not in `b`.
fn without(a: &[String], b: &[String]) -> Vec<String> {
    a.iter().filter(|x| !b.contains(x)).cloned().collect()
}

/// Someone else in the call, and their tracks.
struct Someone {
    user: u64,
    identity: String,
    /// They said what they can show, and we did too.
    answered: bool,
    mics: Vec<String>,
    screen: Option<Track>,
    camera: Option<Track>,
    sound: Option<String>,
}

struct Film {
    screen: Arc<Screen>,
    quality: u8,
    reel: Option<Reel>,
}

struct Session {
    secret: Option<Arc<crypto::Secret>>,
    up: Leg,
    down: Leg,
    pending: Option<(SdpPendingOffer, Instant)>,
    awaiting_mic: Option<Instant>,
    /// How often we have offered.
    offers: u64,
    /// The server's name for us.
    me: String,
    mic: Option<Mid>,
    allowed: [bool; 3],
    shares: [Option<share::Share>; 3],
    retired: Vec<Mid>,
    /// Our track, as we call it and as the server does.
    cid: String,
    track: String,
    /// The track that was described last, by our name for it.
    sent: String,
    /// Everyone, by the server's name for them.
    people: HashMap<String, Someone>,
    mids: HashMap<Mid, Part>,
    trailer: Vec<u8>,
    live: bool,
    out: Vec<Vec<u8>>,
    speak: bool,
    relays: Vec<wire::Relay>,
    /// There is more to describe when the server has answered.
    again: bool,
    /// For messages to the other clients, and whether it works yet.
    channel: Option<ChannelId>,
    open: bool,
    /// When to say what we can show.
    hello: Option<Instant>,
    /// What it doesn't name, though it did at first.
    refused: u8,
    /// We have asked for a screen in a format that can be shown.
    begged: bool,
    /// What we get of the screen on show, and its picture.
    subs: Vec<String>,
    films: HashMap<String, Film>,
}

impl Session {
    fn new(secret: Option<Arc<crypto::Secret>>) -> Self {
        Self {
            secret,
            up: Leg::new(Side::Up),
            down: Leg::new(Side::Down),
            pending: None,
            awaiting_mic: None,
            offers: 0,
            me: String::new(),
            mic: None,
            allowed: [false; 3],
            shares: [None, None, None],
            retired: vec![],
            track: String::new(),
            cid: String::new(),
            sent: String::new(),
            people: HashMap::new(),
            mids: HashMap::new(),
            trailer: vec![],
            live: false,
            out: vec![],
            speak: false,
            relays: vec![],
            again: false,
            channel: None,
            open: false,
            hello: None,
            refused: 0,
            begged: false,
            subs: vec![],
            films: HashMap::new(),
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.awaiting_mic.into_iter().chain(self.pending.as_ref().map(|p| p.1)).min()
    }

    fn leg(&mut self, side: Side) -> &mut Leg {
        match side {
            Side::Up => &mut self.up,
            Side::Down => &mut self.down,
        }
    }
    fn reach(&mut self, side: Side, c: Candidate) -> Result<(), String> {
        if let Some(line) = self.leg(side).reach(c)? {
            self.out.push(wire::candidate(side, &line));
        }
        Ok(())
    }
    /// The other side's description is in: now its addresses can be used.
    fn described(&mut self, side: Side) -> Result<(), String> {
        let leg = self.leg(side);
        leg.pump()?;
        leg.described.get_or_insert_with(Instant::now);
        for c in std::mem::take(&mut leg.early) {
            self.reach(side, c)?;
        }
        Ok(())
    }

    /// Tells the other clients soon what we can show.
    fn greet(&mut self, wait: Duration) {
        let at = Instant::now() + wait;
        self.hello = Some(self.hello.map_or(at, |t| t.max(at)));
    }
    fn say_hello(&mut self) -> Result<(), String> {
        let Some(id) = self.channel.filter(|_| self.open) else { return Ok(()) };
        self.hello = None;
        if let Some(mut c) = self.up.rtc.channel(id) {
            c.write(true, &data::hello(&video::offered(self.refused), "", self.shares.iter().any(Option::is_some)))
                .map_err(|e| e.to_string())?;
        }
        self.up.pump()
    }

    /// Sends a bit of our voice.
    fn send(&mut self, f: Frame) -> Result<(), String> {
        let Some(mid) = self.mic.filter(|_| self.speak && self.up.up && !f.data.is_empty()) else { return Ok(()) };
        let data = match &self.secret {
            Some(k) => k.seal(&f.data).ok_or("could not encrypt")?,
            None => f.data,
        };
        let Some(w) = self.up.rtc.writer(mid) else { return Ok(()) };
        let Some(pt) = w.payload_params().find(|p| p.spec().codec == Codec::Opus).map(|p| p.pt()) else {
            return Ok(());
        };
        let time = MediaTime::new(f.time, str0m::media::Frequency::FORTY_EIGHT_KHZ);
        w.audio_level(f.db, f.talking).write(pt, Instant::now(), time, data).map_err(|e| e.to_string())?;
        self.up.pump()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Joins a real LiveKit server with a tone for a voice. tests/voice.py starts one
    /// and runs this: NYXR_CALL holds the address, token, secret, pitch, seconds and a file.
    #[test]
    #[ignore = "needs a voice server"]
    fn call_someone() {
        let v = std::env::var("NYXR_CALL").unwrap();
        let v: Vec<&str> = v.split(' ').collect();
        let grant =
            Grant { endpoint: v[0].into(), token: v[1].into(), key: Some(v[2].to_string()).filter(|k| k != "-") };
        let ports = Ports { tone: Some(v[3].parse().unwrap()), file: v[5].into(), ..Ports::default() };
        let choice =
            Choice { bits: 64000, gain: 100, output: 100, push: v.get(7).is_some(), ports, ..Choice::default() };
        let cues = Arc::new(Cues::default());
        cues.volume.store(100, Relaxed);
        let began = Instant::now();
        let call = Call::start(grant, choice, HashMap::new(), cues.clone(), move |n| {
            println!("{:.2} {n:?}", began.elapsed().as_secs_f32());
        });
        let call = call.unwrap();
        let mut said = String::new();
        let mut screen: Option<Arc<Screen>> = None;
        let local = Screen::local(55);
        let own = Arc::new(Screen::new("", 55));
        let mut tiles = vec![];
        let mut canvas = vec![0; 640 * 360];
        while began.elapsed() < Duration::from_secs(v[4].parse().unwrap()) {
            // Each line is an order, so that the script decides when.
            said.clear();
            if v.get(6).is_some() && std::io::stdin().read_line(&mut said).unwrap_or(0) == 0 {
                break;
            }
            match said.trim() {
                "mute" => call.quiet(true, false),
                "deaf" => call.quiet(true, true),
                "open" => call.quiet(false, false),
                "hold" => call.hold(true),
                "let go" => call.hold(false),
                "sound" => cues.add(Cue::Lost),
                "camera" => call.camera(Some((2, "generated".into(), local.clone()))),
                "off" => call.camera(None),
                w if w.starts_with("tiles ") => {
                    tiles =
                        w[6..]
                            .split_whitespace()
                            .map(|conn| {
                                if conn == "screen" {
                                    Arc::new(Screen::new("a", 77))
                                } else {
                                    Screen::camera(conn, 77)
                                }
                            })
                            .collect();
                    call.watch(
                        tiles.iter().map(|t| (t.clone(), if tiles.len() == 1 || !t.camera { 2 } else { 0 })).collect(),
                    );
                }
                "draw" | "sizes" => {
                    use crate::canvas::{Canvas, Rect};
                    let mut sizes = vec![];
                    let clip = Rect::new(0, 0, 640, 360);
                    let mut cv = Canvas { buf: &mut canvas, w: 640, clip };
                    let pictures = if tiles.is_empty() { std::slice::from_ref(&local) } else { &tiles[..] };
                    for (i, t) in pictures.iter().enumerate() {
                        let p = t.pic.lock().unwrap();
                        let r = if pictures.len() == 1 {
                            clip
                        } else {
                            Rect::new(i as i32 % 2 * 320, i as i32 / 2 * 180, 320, 180)
                        };
                        if t.fresh() {
                            cv.video(r, &p);
                        }
                        if t.drawn() {
                            call.seen();
                        }
                        sizes.push((p.w, p.h, p.planes[0].first().copied().unwrap_or_default()));
                    }
                    if said.trim() == "sizes" {
                        println!("sizes {}", serde_json::to_string(&sizes).unwrap());
                    }
                }
                "share" => call.share(Some((1, own.clone())), false),
                "lower quality" => call.quality(Quality { height: 720, fps: 15, ..Default::default() }),
                "normal quality" => call.quality(Quality::default()),
                "share sound" => call.share(Some((1, own.clone())), true),
                "silence" => call.stop_screen_sound(),
                "stop" => call.share(None, false),
                // The screen that is shared, as the window shows it, and whether it
                // goes on while the window draws and while it doesn't.
                "own" => {
                    own.drawn();
                    std::thread::sleep(Duration::from_millis(500));
                    let moves = own.fresh();
                    own.drawn();
                    own.pause();
                    std::thread::sleep(Duration::from_millis(500));
                    let p = own.pic.lock().unwrap();
                    let at = p.planes.each_ref().map(|v| v.first().copied().unwrap_or_default());
                    println!("own {}", serde_json::to_string(&(p.w, p.h, at, moves, own.fresh())).unwrap());
                }
                "unwatch" => call.watch(vec![]),
                // What a window would show, and that it does.
                "look" => {
                    let s = screen.as_ref().unwrap();
                    let p = s.pic.lock().unwrap();
                    let mean = |v: &Vec<u8>| v.iter().map(|b| *b as u64).sum::<u64>() / v.len().max(1) as u64;
                    let asleep = s.asleep.load(Relaxed);
                    println!(
                        "look {:?} {} {} {:?} asleep {asleep}",
                        s.state(),
                        p.w,
                        p.h,
                        p.planes.each_ref().map(mean)
                    );
                    if s.drawn() {
                        call.seen();
                    }
                }
                w if w.starts_with("watch ") => {
                    screen = Some(Arc::new(Screen::new(&w[6..], 77)));
                    call.watch(vec![(screen.clone().unwrap(), 2)]);
                }
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        drop(call);
        std::thread::sleep(Duration::from_millis(300));
    }

    /// Watches a stream of tests/stream.py as a window would, and notes when each picture was
    /// drawn and when it was sent, which the picture says in stripes at its top. NYXR_WATCH holds
    /// the address, token, secret, connections with commas between, seconds, width and height of
    /// the window, and a file. Several streams share the window.
    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "needs a voice server"]
    fn watch_someone() {
        use crate::canvas::{Canvas, Rect};
        use std::io::Write;
        let v = std::env::var("NYXR_WATCH").unwrap();
        let v: Vec<&str> = v.split(' ').collect();
        let grant =
            Grant { endpoint: v[0].into(), token: v[1].into(), key: Some(v[2].to_string()).filter(|k| k != "-") };
        let ports = Ports { tone: Some(440), file: "/dev/null".into(), ..Ports::default() };
        let choice = Choice { bits: 64000, gain: 100, output: 100, ports, ..Choice::default() };
        let (tx, news) = mpsc::channel();
        let tell = move |n| drop(tx.send(n));
        let call = Call::start(grant, choice, HashMap::new(), Arc::default(), tell).unwrap();
        // LiveKit's command line tool sends everything as a camera.
        let camera = std::env::var_os("NYXR_CAMERA").is_some();
        let screen = |conn| if camera { Screen::camera(conn, 77) } else { Arc::new(Screen::new(conn, 77)) };
        let screens: Vec<_> = v[3].split(',').map(screen).collect();
        call.watch(screens.iter().map(|s| (s.clone(), 2)).collect());
        let across = (screens.len() as f32).sqrt().ceil() as i32;
        let (w, h): (i32, i32) = (v[5].parse::<i32>().unwrap() / across, v[6].parse::<i32>().unwrap() / across);
        let mut buf = vec![0; (w * h) as usize];
        let mut out = std::io::BufWriter::new(std::fs::File::create(v[7]).unwrap());
        let (mut drawn, mut spent) = (0u32, Duration::ZERO);
        let clock = || {
            let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            // SAFETY: a valid clock and room for its time.
            unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
            t.tv_sec * 1_000_000 + t.tv_nsec / 1000
        };
        let (began, first) = (Instant::now(), clock());
        let until = began + Duration::from_secs(v[4].parse().unwrap());
        while Instant::now() < until {
            match news.recv_timeout(Duration::from_millis(100)) {
                Ok(News::Picture) => {}
                Ok(other) => {
                    if !matches!(other, News::Talking(..)) {
                        println!("{other:?}");
                    }
                    continue;
                }
                Err(_) => continue,
            }
            for (n, screen) in screens.iter().enumerate().filter(|(_, s)| s.rated()) {
                println!("said after {:.1} s: {n} {:?}", began.elapsed().as_secs_f32(), screen.quality());
            }
            for (n, screen) in screens.iter().enumerate().filter(|(_, s)| s.fresh()) {
                let p = screen.pic.lock().unwrap();
                let bit = |i: usize| p.planes[0].get(16 * p.w + i * 32 + 16).is_some_and(|v| *v > 128);
                let stamp = (0..32).fold(0u32, |n, i| n << 1 | bit(i) as u32);
                let clip = Rect::new(0, 0, w, h);
                let drawing = Instant::now();
                Canvas { buf: &mut buf, w, clip }.video(clip, &p);
                (drawn, spent) = (drawn + 1, spent + drawing.elapsed());
                let size = (p.w, p.h);
                drop(p);
                if screen.drawn() {
                    call.seen();
                }
                writeln!(out, "{} {stamp} {} {} {:?} {n}", clock(), size.0, size.1, screen.state()).unwrap();
            }
        }
        // Also when nothing was shown any more.
        println!("looked: {first} {}", clock());
        // How much of this computer it took, and what it sent: the voice, and requests.
        // SAFETY: a struct of numbers, filled by the system.
        let used = unsafe {
            let mut used = std::mem::zeroed::<libc::rusage>();
            libc::getrusage(libc::RUSAGE_SELF, &mut used);
            used
        };
        let cpu = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        let net = std::fs::read_to_string("/proc/net/dev").unwrap();
        let sent: Vec<f64> = net
            .lines()
            .filter(|l| l.contains("vethc"))
            .flat_map(|l| l.split_whitespace())
            .filter_map(|v| v.parse().ok())
            .collect();
        let secs = began.elapsed().as_secs_f64();
        let (bytes, packets) = (sent.get(8).unwrap_or(&0.), sent.get(9).unwrap_or(&0.));
        println!(
            "used: {:.2} cores, {} MB, {:.2} Mbit/s and {:.0} packets a second sent, {:.1} ms to draw each",
            (cpu(used.ru_utime) + cpu(used.ru_stime)) / secs,
            used.ru_maxrss / 1024,
            bytes * 8e-6 / secs,
            packets / secs,
            spent.as_secs_f64() * 1000. / drawn.max(1) as f64
        );
        println!("ended {:?}", screens[0].state());
    }

    /// Twenty seconds of a shared screen, on a clock of its own. One in `rare` packets is lost, and
    /// up to `run` in a row with it. Says how many pictures were sent, how many came, how many of
    /// those came after a hole, and the longest wait for one.
    fn lossy(way_ms: u64, rare: u32, run: u32, seed: u32) -> (u64, u64, u64, Duration) {
        let start = Instant::now();
        let end = |n| {
            let rtc = Rtc::builder().set_crypto_provider(Arc::new(crypto::provider())).clear_codecs().enable_h264(true);
            let mut rtc = rtc.set_reordering_size_video(500).build(start);
            let at = SocketAddr::from(([10, 0, 0, n], 1000));
            rtc.add_local_candidate(Candidate::host(at, "udp").unwrap());
            rtc
        };
        let mut ends = [end(1), end(2)];
        let mut change = ends[0].sdp_api();
        let mid = change.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
        let (offer, pending) = change.apply().unwrap();
        let answer = ends[1].sdp_api().accept_offer(offer).unwrap();
        ends[0].sdp_api().accept_answer(pending, answer).unwrap();

        let mut way = std::collections::VecDeque::<(Instant, usize, str0m::net::Transmit)>::new();
        let (mut noise, mut dropping, mut lost) = (seed, 0, 0);
        let (mut pictures, mut came, mut holes, mut last, mut longest) = (0, 0, 0, None, Duration::ZERO);
        for ms in 0..25_000u64 {
            let now = start + Duration::from_millis(ms);
            if (3000..23_000).contains(&ms) && ms % 33 == 0 {
                // A whole picture takes about 100 packets, and what changes until the next about 9.
                let whole = pictures % 30 == 0;
                let mut data = vec![0xab; if whole { 115_000 } else { 9_500 }];
                data[..5].copy_from_slice(&[0, 0, 0, 1, if whole { 0x65 } else { 0x41 }]);
                let writer = ends[0].writer(mid).expect("connected by now");
                let pt = writer.payload_params().next().unwrap().pt();
                writer.write(pt, now, MediaTime::from_90khz(pictures * 3000), data).unwrap();
                pictures += 1;
            }
            while way.front().is_some_and(|(at, ..)| *at <= now) {
                let (_, to, t) = way.pop_front().unwrap();
                let contents = t.contents[..].try_into().unwrap();
                let packet = Receive { proto: t.proto, source: t.source, destination: t.destination, contents };
                ends[to].handle_input(Input::Receive(now, packet)).unwrap();
            }
            for (i, end) in ends.iter_mut().enumerate() {
                end.handle_input(Input::Timeout(now)).unwrap();
                loop {
                    match end.poll_output().unwrap() {
                        Output::Timeout(at) if at > now => break,
                        Output::Timeout(_) => end.handle_input(Input::Timeout(now)).unwrap(),
                        Output::Transmit(t) => {
                            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                            // The first picture shows where the count starts, and the last has no next.
                            if (4000..22_000).contains(&ms) && dropping == 0 && (noise >> 16) % rare == 0 {
                                dropping = 1 + (noise >> 8) % run;
                            }
                            if dropping > 0 {
                                dropping -= 1;
                                lost += 1;
                                continue;
                            }
                            way.push_back((now + Duration::from_millis(way_ms), 1 - i, t));
                        }
                        Output::Event(Event::MediaData(d)) => {
                            came += 1;
                            holes += !d.contiguous as u64;
                            longest = longest.max(last.map_or(Duration::ZERO, |l| now - l));
                            last = Some(now);
                        }
                        Output::Event(_) => {}
                    }
                }
            }
        }
        assert!(lost > 50, "nothing was lost");
        (pictures, came, holes, longest)
    }

    #[test]
    fn what_a_stream_loses_is_sent_again_in_time() {
        for seed in 1..=8 {
            let (sent, came, holes, wait) = lossy(75, 50, 1, seed);
            assert_eq!((came, holes), (sent, 0), "with {seed}, the longest wait was {wait:?}");
        }
    }

    #[test]
    fn a_microphone_that_hangs_can_be_replaced() {
        // Nobody answers there, so the test says that we may speak.
        let grant = Grant { endpoint: "ws://127.0.0.1:1".into(), ..Grant::default() };
        let ports = |ms| Ports { tone: Some(440), hangs: Duration::from_millis(ms), ..Ports::default() };
        let choice = Choice { bits: 64000, ports: ports(900), ..Choice::default() };
        // The library may be missing where this is built.
        let (tx, rx) = mpsc::channel();
        let tell = move |n| {
            let _ = tx.send(n);
        };
        let Ok(call) = Call::start(grant, choice, HashMap::new(), Arc::default(), tell) else { return };
        // Give permission during the retry wait, after the failed call reset it.
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(News::Again));
        let sh = call.shared.clone();
        sh.speak.store(true, Relaxed);
        let time = || sh.clock.load(Relaxed);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(time(), 0);
        call.ports(ports(0));
        std::thread::sleep(Duration::from_millis(500));
        assert!(time() > 0, "the other one does not run");
        // And that one too, before the first answers.
        call.ports(ports(5000));
        std::thread::sleep(Duration::from_millis(100));
        let then = time();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(time(), then, "the first one still counts");
    }

    #[test]
    fn an_offer_says_whose_sound_is_where() {
        let sdp =
            "v=0\r\nm=application 9 x\r\na=mid:0\r\nm=audio 9 x\r\na=mid:1\r\na=msid:PA_a|s TR_b\r\na=ssrc:71 cname:x\r\na=sendonly\r\n\
                   m=audio 9 x\r\na=mid:2\r\na=msid:PA_c TR_d\r\na=inactive\r\n";
        let t = tracks_in(sdp);
        assert_eq!(t.len(), 1);
        assert_eq!(t[&Mid::from("1")], ("PA_a".into(), "TR_b".into(), "71".into()));
        assert_eq!(user_of("user_123_abc"), 123);
        assert_eq!(user_of("m:123"), 123);
        assert_eq!(user_of("someone"), 0);
    }
}
