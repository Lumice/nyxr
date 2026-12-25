//! A voice call. Fluxer hands out an address and a token, and behind the address is
//! a LiveKit server: a web socket to agree on things (wire.rs), and one WebRTC
//! connection for each direction of sound. One thread does all of that; two more
//! have the microphone and the speakers (sound.rs). Outside a call none of this is
//! in memory.

mod crypto;
mod lib;
mod line;
#[cfg(any(target_os = "macos", test))]
mod rate;
mod sound;
mod wire;

pub use sound::{Chime, Ports};

use crate::net::{dial, poll, spawn, Sock};
use lib::Opus;
use line::Line;
use sound::{Frame, Shared, Voice};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::format::Codec;
use str0m::media::{Direction, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tungstenite::Message as Ws;
use wire::{Leave, Person, Side, Signal};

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
    /// Take the noise out of the microphone.
    pub clean: bool,
    pub echo: bool,
    pub bits: i32,
    pub ports: Ports,
}

#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// Sound goes both ways.
    Live,
    /// The connection broke and is being made again.
    Again,
    /// It is over, and why.
    Failed(String),
    /// Something doesn't work, but the call goes on.
    Trouble(String),
    /// Who is talking: users, and whether we are.
    Talking(Vec<u64>, bool),
}

enum Order {
    Muted(bool),
    Volume(u64, f32),
    Grant(Grant),
}

/// A call, until it is dropped.
pub struct Call {
    orders: mpsc::Sender<Order>,
    wake: UnixStream,
    shared: Arc<Shared>,
}

impl Call {
    pub fn start(
        grant: Grant,
        choice: Choice,
        volumes: HashMap<u64, f32>,
        tell: impl Fn(News) + Send + Sync + 'static,
    ) -> Result<Call, String> {
        let opus = Opus::load()?;
        let shared = Arc::new(Shared::default());
        shared.muted.store(choice.muted || choice.deaf, Relaxed);
        shared.deaf.store(choice.deaf, Relaxed);
        shared.clean.store(choice.clean, Relaxed);
        shared.echo.store(choice.echo, Relaxed);
        shared.bits.store(choice.bits, Relaxed);
        let (orders, rx) = mpsc::channel();
        let (frames_tx, frames) = mpsc::channel();
        let (wake, waked) = UnixStream::pair().map_err(|e| e.to_string())?;
        for s in [&wake, &waked] {
            s.set_nonblocking(true).map_err(|e| e.to_string())?;
        }
        let tell: Arc<dyn Fn(News) + Send + Sync> = Arc::new(tell);

        *shared.ports.lock().unwrap() = choice.ports;
        let (sh, t) = (shared.clone(), tell.clone());
        let nudge = wake.try_clone().map_err(|e| e.to_string())?;
        sound::start(
            "microphone",
            shared.clone(),
            move |e| t(News::Trouble(e)),
            move || {
                sound::listen(opus, &sh, |f| {
                    let _ = frames_tx.send(f);
                    let _ = (&nudge).write(&[0]);
                })
            },
        );
        let (sh, t) = (shared.clone(), tell.clone());
        sound::start("speakers", shared.clone(), move |e| t(News::Trouble(e)), move || sound::play(&sh));

        let sh = shared.clone();
        spawn("call", move || {
            let mut run =
                Run { opus, shared: sh, orders: rx, frames, wake: waked, tell, volumes, talking: (vec![], false) };
            if let Some(why) = run.keep(grant) {
                (run.tell)(News::Failed(why));
            }
            run.shared.over.store(true, Relaxed);
        });
        Ok(Call { orders, wake, shared })
    }

    fn order(&self, o: Order) {
        let _ = self.orders.send(o);
        let _ = (&self.wake).write(&[0]);
    }
    pub fn quiet(&self, muted: bool, deaf: bool) {
        self.shared.muted.store(muted || deaf, Relaxed);
        self.shared.deaf.store(deaf, Relaxed);
        self.order(Order::Muted(muted || deaf));
    }
    pub fn clean(&self, on: bool) {
        self.shared.clean.store(on, Relaxed);
    }
    pub fn echo(&self, on: bool) {
        self.shared.echo.store(on, Relaxed);
    }
    pub fn bitrate(&self, bits: i32) {
        self.shared.bits.store(bits, Relaxed);
    }
    /// Other devices, from now on.
    pub fn ports(&self, p: Ports) {
        *self.shared.ports.lock().unwrap() = p;
        self.shared.turn.fetch_add(1, Relaxed);
    }
    pub fn volume(&self, user: u64, v: f32) {
        self.order(Order::Volume(user, v));
    }
    /// The call goes on somewhere else: another channel, or another server.
    pub fn moved(&self, g: Grant) {
        self.order(Order::Grant(g));
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.shared.over.store(true, Relaxed);
        let _ = (&self.wake).write(&[0]);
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
    wake: UnixStream,
    tell: Arc<dyn Fn(News) + Send + Sync>,
    volumes: HashMap<u64, f32>,
    talking: (Vec<u64>, bool),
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
    described: bool,
}

impl Leg {
    fn new(side: Side) -> Leg {
        let now = Instant::now();
        let rtc = Rtc::builder()
            .set_crypto_provider(Arc::new(crypto::provider()))
            .clear_codecs()
            .enable_opus(true, false)
            // Better a short hole than everything after it late.
            .set_reordering_size_audio(4)
            .set_reordering_timeout_audio(Some(Duration::from_millis(40)))
            .build(now);
        Leg { side, rtc, socks: vec![], due: now, events: vec![], up: false, early: vec![], described: false }
    }

    /// Sends what is waiting and collects what happened. str0m wants this after every change.
    fn pump(&mut self) -> Result<(), String> {
        loop {
            match self.rtc.poll_output().map_err(|e| e.to_string())? {
                Output::Timeout(t) => {
                    self.due = t;
                    return Ok(());
                }
                Output::Transmit(t) => {
                    if let Some((s, _)) = self.socks.iter().find(|s| s.1 == t.source) {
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
                if self.rtc.accepts(&input) {
                    self.rtc.handle_input(input).map_err(|e| e.to_string())?;
                    self.pump()?;
                }
            }
        }
        let now = Instant::now();
        if now >= self.due {
            self.rtc.handle_input(Input::Timeout(now)).map_err(|e| e.to_string())?;
            self.pump()?;
        }
        Ok(())
    }

    /// Adds a way to reach the server, and says which of our addresses to tell it.
    fn reach(&mut self, c: Candidate) -> Result<Option<String>, String> {
        if !self.described {
            self.early.push(c);
            return Ok(None);
        }
        // The address this machine would use for it. This sends nothing.
        let any: IpAddr = if c.addr().is_ipv4() { [0; 4].into() } else { [0; 16].into() };
        let mine = UdpSocket::bind((any, 0)).and_then(|s| s.connect(c.addr()).and_then(|()| s.local_addr()));
        let Ok(mine) = mine else { return Ok(None) };
        let mut line = None;
        if !self.socks.iter().any(|s| s.1.ip() == mine.ip()) {
            let s = UdpSocket::bind((mine.ip(), 0)).map_err(|e| e.to_string())?;
            s.set_nonblocking(true).map_err(|e| e.to_string())?;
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
}

/// `user_{user}_{connection}`
fn user_of(identity: &str) -> u64 {
    identity.strip_prefix("user_").and_then(|s| s.split('_').next()).and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// Which person's track each part of an offer carries.
fn tracks_in(sdp: &str) -> HashMap<Mid, (String, String)> {
    let mut found = HashMap::new();
    for part in sdp.split("\nm=").skip(1) {
        let line = |name: &str| part.lines().find_map(|l| l.trim_end().strip_prefix(name));
        let (Some(mid), Some(msid)) = (line("a=mid:"), line("a=msid:")) else { continue };
        let Some((stream, track)) = msid.split_once(' ') else { continue };
        if line("a=inactive").is_none() {
            let who = stream.split('|').next().unwrap_or(stream);
            found.insert(Mid::from(mid), (who.to_string(), track.to_string()));
        }
    }
    found
}

/// How long to wait for a connection to come up.
const PATIENCE: Duration = Duration::from_secs(15);

impl Run {
    /// Connects, and again when that breaks, until the call is over or it is no use.
    fn keep(&mut self, mut grant: Grant) -> Option<String> {
        let mut tries = 0;
        loop {
            let began = Instant::now();
            let mut was_live = false;
            let end = self.connect(&mut grant, &mut was_live);
            self.shared.lines.lock().unwrap().clear();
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
        let mut fds = [libc::pollfd { fd: self.wake.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
        poll(&mut fds, until.saturating_duration_since(Instant::now()));
        self.drain();
    }
    fn drain(&self) {
        let mut sink = [0; 64];
        while matches!((&self.wake).read(&mut sink), Ok(n) if n > 0) {}
    }

    fn connect(&mut self, grant: &mut Grant, was_live: &mut bool) -> End {
        let secret = grant.key.as_deref().map(crypto::Secret::new);
        let base = grant.endpoint.trim_end_matches('/');
        let url = format!(
            "{base}/rtc?access_token={}&auto_subscribe=0&sdk=rust&version=2.0.0&protocol=15&os={}",
            grant.token,
            crate::platform_name()
        );
        let mut ws = match dial(&url) {
            Ok(w) => w,
            Err(e) if e.contains("401") || e.contains("403") => {
                return End::Failed("the voice server refused the invitation".into())
            }
            Err(e) => return End::Again(format!("the voice server doesn't answer: {e}")),
        };
        let Some(ws_fd) = crate::net::nonblocking(&ws) else { return End::Again("no connection".into()) };
        let mut s = Session {
            secret,
            up: Leg::new(Side::Up),
            down: Leg::new(Side::Down),
            pending: None,
            me: String::new(),
            mic: None,
            track: String::new(),
            cid: format!("nyxr-{:016x}", fastrand()),
            people: HashMap::new(),
            mids: HashMap::new(),
            trailer: vec![],
            live: false,
            out: vec![],
        };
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
            self.drain();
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
            me &= !self.shared.muted.load(Relaxed);
            for leg in [&mut s.up, &mut s.down] {
                if let Err(e) = leg.receive() {
                    return End::Again(e);
                }
            }
            if let Err(e) = self.events(&mut s) {
                return End::Again(e);
            }
            let now = Instant::now();
            if s.live && !*was_live {
                *was_live = true;
                (self.tell)(News::Live);
            }
            if !s.live && now > began + PATIENCE {
                return End::Again("sound can't get through: is UDP blocked on this network?".into());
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

            let read = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let mut fds = vec![read(ws_fd), read(self.wake.as_raw_fd())];
            if blocked {
                fds[0].events |= libc::POLLOUT;
            }
            fds.extend(s.up.socks.iter().chain(&s.down.socks).map(|k| read(k.0.as_raw_fd())));
            let mut until = next_ping.min(s.up.due).min(s.down.due);
            if !self.talking.0.is_empty() {
                // To notice when they stop.
                until = until.min(now + Duration::from_millis(100));
            }
            poll(&mut fds, until.saturating_duration_since(Instant::now()));
        }
    }

    fn signal(&self, s: &mut Session, sig: Signal) -> Result<(), String> {
        let text = |e: &dyn std::fmt::Display| format!("the voice server said something strange: {e}");
        match sig {
            Signal::Join { me, others, trailer, .. } => {
                s.me = me.sid;
                s.trailer = trailer;
                s.out.push(wire::add_microphone(&s.cid, self.shared.muted.load(Relaxed), s.secret.is_some()));
                self.people(s, others);
            }
            Signal::People(p) => self.people(s, p),
            Signal::Published { cid, sid } if cid == s.cid => {
                s.track = sid;
                // It may have changed since the track was announced.
                s.out.push(wire::mute(&s.track, self.shared.muted.load(Relaxed)));
                let mut change = s.up.rtc.sdp_api();
                let mid = change.add_media(
                    MediaKind::Audio,
                    Direction::SendOnly,
                    Some("nyxr".into()),
                    Some(s.cid.clone()),
                    None,
                );
                let (offer, pending) = change.apply().ok_or("could not offer sound")?;
                s.up.pump()?;
                s.pending = Some(pending);
                s.mic = Some(mid);
                s.out.push(wire::description(true, &offer.to_sdp_string(), 1));
            }
            Signal::Published { .. } => {}
            Signal::Answer(sdp) => {
                let Some(p) = s.pending.take() else { return Ok(()) };
                let answer = SdpAnswer::from_sdp_string(&sdp).map_err(|e| text(&e))?;
                s.up.rtc.sdp_api().accept_answer(p, answer).map_err(|e| text(&e))?;
                s.described(Side::Up)?;
            }
            Signal::Offer(sdp, id) => {
                s.mids = tracks_in(&sdp);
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
                // Those over TCP and with hidden addresses are of no use here.
                let c = serde_json::from_str::<Init>(&json).ok();
                let c = c.and_then(|c| Candidate::from_sdp_string(&c.candidate).ok());
                if let Some(c) = c.filter(|c| c.proto() == Protocol::Udp) {
                    s.reach(side, c)?;
                }
            }
            Signal::Mute(sid, muted) if sid == s.track && muted => {
                (self.tell)(News::Trouble("someone muted you".into()));
            }
            _ => {}
        }
        Ok(())
    }

    /// Takes in who is there, and asks for the sound of everyone new.
    fn people(&self, s: &mut Session, people: Vec<Person>) {
        for p in people {
            if p.sid == s.me {
                continue;
            }
            let user = user_of(&p.identity);
            let had = s.people.remove(&p.sid).map(|h| h.1).unwrap_or_default();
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
            s.people.insert(p.sid, (user, mics));
        }
    }

    fn events(&self, s: &mut Session) -> Result<(), String> {
        for leg in [&mut s.up, &mut s.down] {
            for e in std::mem::take(&mut leg.events) {
                match e {
                    Event::Connected => leg.up = true,
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) if leg.up => {
                        return Err("lost the voice server".into());
                    }
                    Event::MediaData(d) if leg.side == Side::Down => {
                        let Some((who, track)) = s.mids.get(&d.mid) else { continue };
                        let user = s.people.get(who).map_or(0, |p| p.0);
                        // What the server puts in itself, while someone is muted, is silence.
                        if !s.trailer.is_empty() && d.data.ends_with(&s.trailer) {
                            continue;
                        }
                        let data = match &s.secret {
                            Some(k) => k.open(&d.data),
                            None => Some(d.data.to_vec()),
                        };
                        let Some(data) = data else { continue };
                        let mut lines = self.shared.lines.lock().unwrap();
                        if !lines.contains_key(track) {
                            let volume = self.volumes.get(&user).copied().unwrap_or(1.0);
                            let line = Line::new(self.opus, volume)?;
                            lines.insert(track.clone(), Voice { user, line, heard: None });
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
        s.live |= s.up.up && s.down.up;
        Ok(())
    }
}

fn blocked(ws: &mut Sock) -> bool {
    matches!(ws.flush(), Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock)
}

/// A number nobody else picks.
fn fastrand() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

struct Session {
    secret: Option<crypto::Secret>,
    up: Leg,
    down: Leg,
    pending: Option<SdpPendingOffer>,
    /// The server's name for us.
    me: String,
    mic: Option<Mid>,
    /// Our track, as we call it and as the server does.
    cid: String,
    track: String,
    /// Everyone's user and tracks, by the server's name for them.
    people: HashMap<String, (u64, Vec<String>)>,
    mids: HashMap<Mid, (String, String)>,
    trailer: Vec<u8>,
    live: bool,
    out: Vec<Vec<u8>>,
}

impl Session {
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
        leg.described = true;
        for c in std::mem::take(&mut leg.early) {
            self.reach(side, c)?;
        }
        Ok(())
    }

    /// Sends a bit of our voice.
    fn send(&mut self, f: Frame) -> Result<(), String> {
        let Some(mid) = self.mic.filter(|_| self.up.up && !f.data.is_empty()) else { return Ok(()) };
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
        let choice = Choice { bits: 64000, ports, ..Choice::default() };
        let began = Instant::now();
        let call = Call::start(grant, choice, HashMap::new(), move |n| {
            println!("{:.2} {n:?}", began.elapsed().as_secs_f32());
        });
        let call = call.unwrap();
        let mut said = String::new();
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
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        drop(call);
        std::thread::sleep(Duration::from_millis(300));
    }

    #[test]
    fn an_offer_says_whose_sound_is_where() {
        let sdp =
            "v=0\r\nm=application 9 x\r\na=mid:0\r\nm=audio 9 x\r\na=mid:1\r\na=msid:PA_a|s TR_b\r\na=sendonly\r\n\
                   m=audio 9 x\r\na=mid:2\r\na=msid:PA_c TR_d\r\na=inactive\r\n";
        let t = tracks_in(sdp);
        assert_eq!(t.len(), 1);
        assert_eq!(t[&Mid::from("1")], ("PA_a".to_string(), "TR_b".to_string()));
        assert_eq!(user_of("user_123_abc"), 123);
        assert_eq!(user_of("someone"), 0);
    }
}
