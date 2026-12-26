//! The messages between a client and a LiveKit server. They are protobuf, of which
//! this reads and writes the few kinds of field that a voice call uses. The numbers
//! are those in livekit_rtc.proto and livekit_models.proto.

/// A message being written.
#[derive(Default)]
pub struct Out(pub Vec<u8>);

impl Out {
    fn varint(&mut self, mut v: u64) {
        while v > 127 {
            self.0.push(v as u8 | 128);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    pub fn num(mut self, field: u64, v: u64) -> Out {
        if v != 0 {
            self.varint(field << 3);
            self.varint(v);
        }
        self
    }
    pub fn bytes(mut self, field: u64, v: &[u8]) -> Out {
        self.varint(field << 3 | 2);
        self.varint(v.len() as u64);
        self.0.extend(v);
        self
    }
    pub fn str(self, field: u64, v: &str) -> Out {
        self.bytes(field, v.as_bytes())
    }
    pub fn msg(self, field: u64, v: Out) -> Out {
        self.bytes(field, &v.0)
    }
}

/// The value of one field.
#[derive(Clone, Copy)]
pub enum Val<'a> {
    Num(u64),
    Bytes(&'a [u8]),
}

impl<'a> Val<'a> {
    pub fn num(self) -> u64 {
        match self {
            Val::Num(n) => n,
            _ => 0,
        }
    }
    pub fn bytes(self) -> &'a [u8] {
        match self {
            Val::Bytes(b) => b,
            _ => &[],
        }
    }
    pub fn str(self) -> String {
        String::from_utf8_lossy(self.bytes()).into_owned()
    }
    pub fn msg(self) -> In<'a> {
        In(self.bytes())
    }
}

/// A message being read: gives its fields in order, and ends at anything broken.
pub struct In<'a>(pub &'a [u8]);

impl<'a> In<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0;
        for i in 0..10 {
            let (b, rest) = self.0.split_first()?;
            self.0 = rest;
            v |= u64::from(b & 127) << (7 * i);
            if b & 128 == 0 {
                return Some(v);
            }
        }
        None
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
}

impl<'a> Iterator for In<'a> {
    type Item = (u64, Val<'a>);
    fn next(&mut self) -> Option<Self::Item> {
        let key = self.varint()?;
        let val = match key & 7 {
            0 => Val::Num(self.varint()?),
            1 => Val::Num(u64::from_le_bytes(self.take(8)?.try_into().ok()?)),
            2 => {
                let n = self.varint()?;
                Val::Bytes(self.take(usize::try_from(n).ok()?)?)
            }
            5 => Val::Num(u32::from_le_bytes(self.take(4)?.try_into().ok()?).into()),
            _ => return None,
        };
        Some((key >> 3, val))
    }
}

/// Which of the two connections a message is about.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    /// The one that carries our sound.
    Up,
    /// The one that carries everyone else's.
    Down,
}

/// Someone in the call.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct Person {
    pub sid: String,
    pub identity: String,
    pub gone: bool,
    pub tracks: Vec<Track>,
    /// Whether they may publish a microphone, where the server says so.
    pub speak: Option<bool>,
    pub share: Option<bool>,
    pub screen_sound: Option<bool>,
    pub camera: Option<bool>,
}

/// A server that passes sound on for those who can't reach the voice server.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct Relay {
    pub urls: Vec<String>,
    pub user: String,
    pub secret: String,
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Track {
    pub sid: String,
    pub audio: bool,
    pub muted: bool,
    pub encrypted: bool,
    /// 1: a camera, 2: a microphone, 3: a screen, 4: the sound of one.
    pub source: u64,
    /// The kinds of picture that the server can send of it, such as "video/H264".
    pub mimes: Vec<String>,
}

impl Person {
    fn read(m: In) -> Person {
        let mut p = Person::default();
        for (n, v) in m {
            match n {
                1 => p.sid = v.str(),
                2 => p.identity = v.str(),
                3 => p.gone = v.num() == 3,
                4 => {
                    let mut t = Track { audio: true, ..Track::default() };
                    let mut name = String::new();
                    for (n, v) in v.msg() {
                        match n {
                            1 => t.sid = v.str(),
                            2 => t.audio = v.num() == 0,
                            3 => name = v.str(),
                            4 => t.muted = v.num() != 0,
                            9 => t.source = v.num(),
                            11 => t.mimes.push(v.str()),
                            13 => t.mimes.extend(v.msg().filter(|f| f.0 == 1).map(|f| f.1.str())),
                            16 => t.encrypted = v.num() != 0,
                            _ => {}
                        }
                    }
                    // Fluxer knows the sound of a screen by its name too.
                    name.retain(|c| c.is_ascii_alphanumeric());
                    let screen = ["screenaudio", "screenshareaudio", "systemaudio"];
                    if t.audio && screen.contains(&name.to_ascii_lowercase().as_str()) {
                        t.source = 4;
                    }
                    p.tracks.push(t);
                }
                11 => {
                    let (mut may, mut only) = (false, vec![]);
                    for (n, v) in v.msg() {
                        match (n, v) {
                            (2, v) => may = v.num() != 0,
                            (9, Val::Num(n)) => only.push(n),
                            // A list of small numbers comes as one byte each.
                            (9, Val::Bytes(b)) => only.extend(b.iter().map(|b| u64::from(*b))),
                            _ => {}
                        }
                    }
                    p.camera = Some(may && (only.is_empty() || only.contains(&1)));
                    p.share = Some(may && (only.is_empty() || only.contains(&3)));
                    p.screen_sound = Some(may && (only.is_empty() || only.contains(&4)));
                    p.speak = Some(may && (only.is_empty() || only.contains(&2)));
                }
                _ => {}
            }
        }
        p
    }
}

/// What to do when the server ends the connection.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Leave {
    Stop,
    Again,
}

#[derive(Debug)]
pub enum Signal {
    Join {
        me: Person,
        others: Vec<Person>,
        ping_every: u64,
        ping_wait: u64,
        trailer: Vec<u8>,
        relays: Vec<Relay>,
    },
    Answer(String, u64),
    Offer(String, u64),
    /// A way to reach the server: JSON with a line of SDP in it.
    Candidate(Side, String),
    People(Vec<Person>),
    Published {
        cid: String,
        sid: String,
    },
    Leave(Leave, u64),
    /// The server muted or unmuted one of our tracks.
    Mute(String, bool),
    Unpublished(String),
    Token(String),
    Pong,
}

pub fn read(data: &[u8]) -> Option<Signal> {
    let (kind, v) = In(data).next()?;
    let mut m = v.msg();
    Some(match kind {
        1 => {
            let (mut me, mut others) = (Person::default(), vec![]);
            let (mut ping_every, mut ping_wait, mut trailer, mut relays) = (0, 0, vec![], vec![]);
            for (n, v) in m {
                match n {
                    2 => me = Person::read(v.msg()),
                    3 => others.push(Person::read(v.msg())),
                    5 => {
                        let mut r = Relay::default();
                        for (n, v) in v.msg() {
                            match n {
                                1 => r.urls.push(v.str()),
                                2 => r.user = v.str(),
                                3 => r.secret = v.str(),
                                _ => {}
                            }
                        }
                        relays.push(r);
                    }
                    10 => ping_wait = v.num(),
                    11 => ping_every = v.num(),
                    13 => trailer = v.bytes().to_vec(),
                    _ => {}
                }
            }
            Signal::Join { me, others, ping_every, ping_wait, trailer, relays }
        }
        2 | 3 => {
            let (mut sdp, mut id) = (String::new(), 0);
            for (n, v) in m {
                match n {
                    2 => sdp = v.str(),
                    3 => id = v.num(),
                    _ => {}
                }
            }
            if kind == 2 {
                Signal::Answer(sdp, id)
            } else {
                Signal::Offer(sdp, id)
            }
        }
        4 => {
            let (mut side, mut json) = (Side::Up, String::new());
            for (n, v) in m {
                match n {
                    1 => json = v.str(),
                    2 if v.num() == 1 => side = Side::Down,
                    _ => {}
                }
            }
            Signal::Candidate(side, json)
        }
        5 => Signal::People(m.filter(|f| f.0 == 1).map(|f| Person::read(f.1.msg())).collect()),
        6 => {
            let (mut cid, mut sid) = (String::new(), String::new());
            for (n, v) in m {
                match n {
                    1 => cid = v.str(),
                    2 => sid = v.msg().find(|f| f.0 == 1).map(|f| f.1.str()).unwrap_or_default(),
                    _ => {}
                }
            }
            Signal::Published { cid, sid }
        }
        8 => {
            let (mut again, mut reason) = (false, 0);
            for (n, v) in m {
                match n {
                    1 | 3 => again |= v.num() != 0,
                    2 => reason = v.num(),
                    _ => {}
                }
            }
            Signal::Leave(if again { Leave::Again } else { Leave::Stop }, reason)
        }
        9 => {
            let (mut sid, mut muted) = (String::new(), false);
            for (n, v) in m {
                match n {
                    1 => sid = v.str(),
                    2 => muted = v.num() != 0,
                    _ => {}
                }
            }
            Signal::Mute(sid, muted)
        }
        16 => Signal::Token(v.str()),
        17 => Signal::Unpublished(m.find_map(|(n, v)| (n == 1).then(|| v.str()))?),
        18 | 20 => Signal::Pong,
        _ => return None,
    })
}

// ---- what we send ----

pub fn description(offer: bool, sdp: &str, id: u64) -> Vec<u8> {
    let kind = if offer { "offer" } else { "answer" };
    Out::default().msg(if offer { 1 } else { 2 }, Out::default().str(1, kind).str(2, sdp).num(3, id)).0
}

pub fn candidate(side: Side, line: &str) -> Vec<u8> {
    let json = serde_json::json!({"candidate": line, "sdpMid": "0", "sdpMLineIndex": 0}).to_string();
    Out::default().msg(3, Out::default().str(1, &json).num(2, (side == Side::Down) as u64)).0
}

/// Announces the microphone.
pub fn add_microphone(cid: &str, muted: bool, encrypted: bool) -> Vec<u8> {
    let t = Out::default().str(1, cid).str(2, "microphone").num(6, muted as u64).num(8, 2);
    Out::default().msg(4, t.num(13, 1).num(14, encrypted as u64)).0
}

/// Fluxer leaves the name empty and groups both tracks under screen_share.
/// Announce stereo and no DTX to old and new servers. We send Opus without RED.
pub fn add_screen_sound(cid: &str, encrypted: bool) -> Vec<u8> {
    let t = Out::default()
        .str(1, cid)
        .num(7, 1)
        .num(8, 4)
        .num(12, 1)
        .num(13, 1)
        .num(14, encrypted as u64)
        .str(15, "screen_share")
        .bytes(17, &[0, 1]);
    Out::default().msg(4, t).0
}

/// One VP8 layer. Fluxer leaves the name and stream empty for cameras.
pub fn add_video(camera: bool, cid: &str, (w, h): (i32, i32), encrypted: bool) -> Vec<u8> {
    let layer =
        Out::default().num(1, 2).num(2, w as u64).num(3, h as u64).num(4, if camera { 1_700_000 } else { 4_500_000 });
    let t = Out::default()
        .str(1, cid)
        .num(3, 1)
        .num(4, w as u64)
        .num(5, h as u64)
        .num(8, if camera { 1 } else { 3 })
        .msg(9, layer)
        .num(14, encrypted as u64);
    let t = if camera { t } else { t.str(2, "screen").str(15, "screen_share") };
    Out::default().msg(4, t).0
}

pub fn mute(sid: &str, muted: bool) -> Vec<u8> {
    Out::default().msg(5, Out::default().str(1, sid).num(2, muted as u64)).0
}

/// Which tracks to stop or start sending us.
pub fn subscribe(sids: &[String], on: bool) -> Vec<u8> {
    let m = sids.iter().fold(Out::default(), |m, s| m.str(1, s));
    Out::default().msg(6, m.num(2, on as u64)).0
}

/// Whether to send a picture at all. For cameras, request a simulcast layer.
pub fn picture(sid: &str, on: bool, quality: u8) -> Vec<u8> {
    let m = Out::default().str(1, sid).num(3, !on as u64).num(4, quality.into());
    Out::default().msg(7, m).0
}

pub fn leave() -> Vec<u8> {
    // Reason 1: the person left.
    Out::default().msg(8, Out::default().num(2, 1)).0
}

pub fn ping(ms: u64) -> Vec<u8> {
    Out::default().msg(16, Out::default().num(1, ms)).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_trip() {
        let track = Out::default().str(1, "TR_a").num(4, 1).num(16, 1).num(9, 2);
        let who = Out::default().str(1, "PA_a").str(2, "user_5_x").num(3, 2).msg(4, track);
        let bytes = Out::default().msg(5, Out::default().msg(1, who)).0;
        let Some(Signal::People(p)) = read(&bytes) else { panic!("not people") };
        assert_eq!(p[0].identity, "user_5_x");
        assert_eq!(
            p[0].tracks[0],
            Track { sid: "TR_a".into(), audio: true, muted: true, encrypted: true, source: 2, mimes: vec![] }
        );
        // A cut or garbled message must not bring the call down.
        for n in 0..bytes.len() {
            let _ = read(&bytes[..n]);
            let mut b = bytes.clone();
            b[n] ^= 0xff;
            let _ = read(&b);
        }
    }

    #[test]
    fn the_sound_of_a_screen_is_known_by_its_name_too() {
        for (name, source, is) in
            [("screen-share-audio", 0, 4), ("System Audio", 2, 4), ("microphone", 2, 2), ("", 4, 4), ("", 0, 0)]
        {
            let track = Out::default().str(1, "TR_a").str(3, name).num(9, source);
            let p = Person::read(In(&Out::default().msg(4, track).0));
            assert_eq!(p.tracks[0].source, is, "{name}");
        }
    }

    #[test]
    fn who_may_speak() {
        let person = |may: Out| Person::read(In(&Out::default().msg(11, may).0)).speak;
        assert_eq!(person(Out::default().num(1, 1)), Some(false));
        assert_eq!(person(Out::default().num(2, 1)), Some(true));
        // Only a camera, then a microphone as well.
        assert_eq!(person(Out::default().num(2, 1).bytes(9, &[1])), Some(false));
        assert_eq!(person(Out::default().num(2, 1).bytes(9, &[1, 2])), Some(true));
        assert_eq!(Person::read(In(&[])).speak, None);
    }

    #[test]
    fn screen_sound_has_its_own_source_and_features() {
        for locked in [false, true] {
            let request = add_screen_sound("sound", locked);
            let (4, t) = In(&request).next().unwrap() else { panic!() };
            let field = |key| t.msg().find(|f| f.0 == key).map(|f| f.1).unwrap_or(Val::Num(0));
            assert_eq!(field(2).str(), "");
            assert_eq!((field(7).num(), field(8).num(), field(12).num()), (1, 4, 1));
            assert_eq!(field(14).num(), locked as u64);
            assert_eq!(field(15).str(), "screen_share");
            assert_eq!(field(17).bytes(), &[0, 1]);
        }
    }

    #[test]
    fn screen_permission_is_separate_from_sound() {
        for (only, mic, share) in [(1, false, false), (2, true, false), (3, false, true), (4, false, false)] {
            let may = Out::default().num(2, 1).bytes(9, &[only]);
            let p = Person::read(In(&Out::default().msg(11, may).0));
            assert_eq!(p.camera, Some(only == 1));
            assert_eq!(p.screen_sound, Some(only == 4));
            assert_eq!((p.speak, p.share), (Some(mic), Some(share)));
        }
    }

    #[test]
    fn numbers_take_as_many_bytes_as_they_need() {
        let b = Out::default().num(1, 300).0;
        assert_eq!(b, [8, 0xac, 2]);
        assert_eq!(In(&b).next().map(|f| (f.0, f.1.num())), Some((1, 300)));
    }
}
