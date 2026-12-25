//! Ways to the voice server where UDP is blocked: straight to it over TCP, and over
//! TCP or TLS to a relay (TURN, RFC 8656), which goes on with UDP from there. They are
//! only opened when UDP hasn't worked for a moment.

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::os::fd::{AsRawFd, RawFd};
use std::sync::Arc;
use std::time::{Duration, Instant};
use str0m::net::{Protocol, TcpType};
use str0m::Candidate;

type Res<T> = Result<T, String>;

/// How long a server may take to answer while the way is made.
const ANSWER: Duration = Duration::from_secs(6);
/// More than this waiting to be sent means that the connection is too slow, and sound
/// that comes late is of no use.
const FULL: usize = 32 << 10;
/// How often a relay is told that we are still here. It forgets us after five minutes.
/// Tests don't have that long.
const RENEW: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 200 });

enum Link {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Link {
    fn tcp(&self) -> &TcpStream {
        match self {
            Link::Plain(s) => s,
            Link::Tls(s) => &s.sock,
        }
    }
}

impl Read for Link {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Link::Plain(s) => s.read(b),
            Link::Tls(s) => s.read(b),
        }
    }
}

impl Write for Link {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Link::Plain(s) => s.write(b),
            Link::Tls(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Link::Plain(s) => s.flush(),
            Link::Tls(s) => s.flush(),
        }
    }
}

/// A connection that carries packets.
pub struct Detour {
    link: Link,
    /// The address our packets come from, as the other side sees it.
    pub mine: SocketAddr,
    /// The voice server itself, or None behind a relay.
    server: Option<SocketAddr>,
    relay: Option<Turn>,
    came: Vec<u8>,
    /// Packets taken apart already.
    ready: VecDeque<(SocketAddr, Vec<u8>)>,
    wait: Vec<u8>,
}

/// What a relay knows us by, and whom it passes packets to: each peer has a channel.
struct Turn {
    user: String,
    realm: Vec<u8>,
    nonce: Vec<u8>,
    key: [u8; 16],
    peers: Vec<SocketAddr>,
    renew: Instant,
}

impl Detour {
    /// Straight to the voice server.
    pub fn direct(to: SocketAddr) -> Res<Detour> {
        let s = connect(to)?;
        Detour::new(Link::Plain(s), Some(to))
    }

    /// Asks a relay for an address of its own to send from.
    pub fn relayed(url: &str, user: &str, secret: &str) -> Res<Detour> {
        let (tls, host, port) = place(url).ok_or("not a relay over TCP")?;
        // LiveKit always says 443 for its own relay, which a test can't open.
        #[cfg(test)]
        let port = std::env::var("NYXR_RELAY_PORT").map_or(port, |p| p.parse().unwrap());
        let to = (host.as_str(), port).to_socket_addrs().map_err(|e| e.to_string())?;
        let mut link = Err("no address".to_string());
        for a in to {
            link = connect(a);
            if link.is_ok() {
                break;
            }
        }
        let link = link?;
        let link = if tls {
            let name = ServerName::try_from(host).map_err(|e| e.to_string())?;
            let c = ClientConnection::new(Arc::new(trust()), name).map_err(|e| e.to_string())?;
            Link::Tls(Box::new(StreamOwned::new(c, link)))
        } else {
            Link::Plain(link)
        };
        let mut d = Detour::new(link, None)?;
        // The first question is always refused, and says what the password goes with.
        // 17: we want the relay to go on with UDP.
        let udp = [17, 0, 0, 0];
        d.wait = message(ALLOCATE, &[(TRANSPORT, &udp)], None);
        let no = d.answer()?;
        let part = |m: &Stun, kind| m.get(kind).map(<[u8]>::to_vec).ok_or("the relay gave no answer that helps");
        let (realm, nonce) = (part(&no, REALM)?, part(&no, NONCE)?);
        let key = md5(&[user.as_bytes(), b":", &realm, b":", secret.as_bytes()].concat());
        let mut t = Turn { user: user.into(), realm, nonce, key, peers: vec![], renew: Instant::now() + RENEW };
        d.wait = t.signed(ALLOCATE, &[(TRANSPORT, &udp)]);
        let mut yes = d.answer()?;
        if yes.code() == STALE {
            t.nonce = part(&yes, NONCE)?;
            d.wait = t.signed(ALLOCATE, &[(TRANSPORT, &udp)]);
            yes = d.answer()?;
        }
        if yes.kind != ALLOCATE | YES {
            return Err(format!("the relay refused ({})", yes.code()));
        }
        d.mine = yes.get(RELAYED).and_then(address).ok_or("the relay gave no address")?;
        d.relay = Some(t);
        d.link.tcp().set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(d)
    }

    fn new(link: Link, server: Option<SocketAddr>) -> Res<Detour> {
        let mine = link.tcp().local_addr().map_err(|e| e.to_string())?;
        link.tcp().set_nonblocking(server.is_some()).map_err(|e| e.to_string())?;
        Ok(Detour { link, mine, server, relay: None, came: vec![], ready: VecDeque::new(), wait: vec![] })
    }

    /// Sends what waits and reads one message, before anything else goes on here.
    fn answer(&mut self) -> Res<Stun> {
        let until = Instant::now() + ANSWER;
        self.link.write_all(&self.wait).and_then(|()| self.link.flush()).map_err(|e| e.to_string())?;
        self.wait.clear();
        let mut buf = [0; 2048];
        while Instant::now() < until {
            if let Some(m) = split(&mut self.came, true) {
                return Stun::read(&m).ok_or("the relay said something strange".into());
            }
            match self.link.read(&mut buf) {
                Ok(0) => return Err("the relay hung up".into()),
                Ok(n) => self.came.extend(&buf[..n]),
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("the relay doesn't answer".into())
    }

    pub fn proto(&self) -> Protocol {
        if self.relay.is_some() {
            Protocol::Udp
        } else {
            Protocol::Tcp
        }
    }

    /// Our end of it.
    pub fn candidate(&self) -> Res<Candidate> {
        let c = match &self.relay {
            Some(_) => {
                Candidate::relayed(self.mine, self.link.tcp().local_addr().map_err(|e| e.to_string())?, Protocol::Udp)
            }
            None => Candidate::builder().tcp().host(self.mine).tcptype(TcpType::Active).build(),
        };
        c.map_err(|e| e.to_string())
    }

    /// Has the relay pass packets to and from this address of the voice server.
    pub fn meet(&mut self, peer: SocketAddr) {
        let Some(t) = self.relay.as_mut().filter(|t| !t.peers.contains(&peer)) else { return };
        if peer.is_ipv4() != self.mine.is_ipv4() || t.peers.len() > 30 {
            return;
        }
        t.peers.push(peer);
        let m = t.bind(t.peers.len() - 1);
        self.wait.extend(m);
    }

    pub fn send(&mut self, data: &[u8], to: SocketAddr) {
        if self.wait.len() > FULL || data.len() > 0xffff {
            return;
        }
        let len = (data.len() as u16).to_be_bytes();
        self.meet(to);
        match &self.relay {
            None if self.server == Some(to) => {
                self.wait.extend(len);
                self.wait.extend(data);
            }
            None => {}
            Some(t) => {
                let Some(i) = t.peers.iter().position(|p| *p == to) else { return };
                self.wait.extend((FIRST + i as u16).to_be_bytes());
                self.wait.extend(len);
                self.wait.extend(data);
                self.wait.extend(&[0; 3][..data.len().wrapping_neg() % 4]);
            }
        }
    }

    /// Passes on what waits, takes in what came, and renews what runs out.
    pub fn pump(&mut self) -> Res<()> {
        let mut buf = [0; 4096];
        loop {
            match self.link.read(&mut buf) {
                Ok(0) => return Err("hung up".into()),
                Ok(n) => self.came.extend(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        while let Some(m) = split(&mut self.came, self.relay.is_some()) {
            let from = match &mut self.relay {
                None => self.server.map(|s| (s, m)),
                Some(t) if m[0] & 0xc0 == 0x40 => {
                    let i = usize::from(u16::from_be_bytes([m[0], m[1]]) - FIRST);
                    let len = usize::from(u16::from_be_bytes([m[2], m[3]]));
                    t.peers.get(i).map(|p| (*p, m[4..4 + len].to_vec()))
                }
                Some(t) => match Stun::read(&m) {
                    // The server's packets don't come from where it said, because a
                    // router changed that. They have no channel yet.
                    Some(m) if m.kind == DATA => m.get(PEER).and_then(address).zip(m.get(CONTENT).map(<[u8]>::to_vec)),
                    Some(m) => {
                        self.wait.extend(t.told(&m));
                        if m.kind == REFRESH | NO && m.code() != STALE {
                            return Err(format!("the relay let go ({})", m.code()));
                        }
                        None
                    }
                    None => return Err("the relay said something strange".into()),
                },
            };
            self.ready.extend(from);
        }
        if let Some(t) = self.relay.as_mut().filter(|t| t.renew <= Instant::now()) {
            self.wait.extend(t.again());
        }
        while !self.wait.is_empty() {
            match self.link.write(&self.wait) {
                Ok(0) => return Err("hung up".into()),
                Ok(n) => drop(self.wait.drain(..n)),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        match self.link.flush() {
            Err(e) if e.kind() != ErrorKind::WouldBlock => Err(e.to_string()),
            _ => Ok(()),
        }
    }

    pub fn next(&mut self) -> Option<(SocketAddr, Vec<u8>)> {
        self.ready.pop_front()
    }

    /// What to wait for: its handle, and whether there is something left to send.
    pub fn waits(&self) -> (RawFd, bool) {
        let more = !self.wait.is_empty() || matches!(&self.link, Link::Tls(s) if s.conn.wants_write());
        (self.link.tcp().as_raw_fd(), more)
    }
    pub fn due(&self) -> Option<Instant> {
        self.relay.as_ref().map(|t| t.renew)
    }
}

fn connect(to: SocketAddr) -> Res<TcpStream> {
    let s = TcpStream::connect_timeout(&to, ANSWER).map_err(|e| e.to_string())?;
    // Sound can't wait for more of it.
    let _ = s.set_nodelay(true);
    s.set_read_timeout(Some(ANSWER)).and_then(|()| s.set_write_timeout(Some(ANSWER))).map_err(|e| e.to_string())?;
    Ok(s)
}

// The builder picks ring, like everything else here.
#[allow(deprecated)]
fn trust() -> ClientConfig {
    #[allow(unused_mut)]
    let mut roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    #[cfg(test)]
    if let Ok(f) = std::env::var("NYXR_ROOT") {
        use rustls::pki_types::{pem::PemObject, CertificateDer};
        roots.add(CertificateDer::from_pem_file(f).unwrap()).unwrap();
    }
    ClientConfig::builder().with_root_certificates(roots).with_no_client_auth()
}

/// Whether an address of a relay uses TLS, and its host and port. None if it isn't
/// one that takes a stream.
pub fn place(url: &str) -> Option<(bool, String, u16)> {
    let (kind, rest) = url.split_once(':')?;
    let (at, how) = rest.split_once('?').unwrap_or((rest, ""));
    let tls = match kind {
        "turns" => true,
        "turn" if how == "transport=tcp" => false,
        _ => return None,
    };
    if how == "transport=udp" {
        return None;
    }
    let (host, port) = match at.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => (h, p.parse().ok()?),
        _ => (at, if tls { 5349 } else { 3478 }),
    };
    Some((tls, host.trim_matches(['[', ']']).into(), port))
}

/// Takes the first whole message off what came. On the way to a relay they say
/// themselves how long they are, otherwise the length stands before each.
fn split(came: &mut Vec<u8>, relay: bool) -> Option<Vec<u8>> {
    if !relay {
        let len = usize::from(u16::from_be_bytes([*came.first()?, *came.get(1)?]));
        let m = came.get(2..2 + len)?.to_vec();
        came.drain(..2 + len);
        return Some(m);
    }
    let len = usize::from(u16::from_be_bytes([*came.get(2)?, *came.get(3)?]));
    // On a channel there are four bytes before the packet, and up to three after it.
    let all = if came[0] & 0xc0 == 0x40 { 4 + len.next_multiple_of(4) } else { 20 + len };
    let m = came.get(..all)?.to_vec();
    came.drain(..all);
    Some(m)
}

// ---- what is said to a relay ----

const ALLOCATE: u16 = 0x003;
const REFRESH: u16 = 0x004;
const BIND: u16 = 0x009;
/// A packet from an address without a channel.
const DATA: u16 = 0x017;
/// Added to a question, these make the answer.
const YES: u16 = 0x100;
const NO: u16 = 0x110;

const USER: u16 = 0x06;
const PROOF: u16 = 0x08;
const ERROR: u16 = 0x09;
const CHANNEL: u16 = 0x0c;
const LIFETIME: u16 = 0x0d;
const PEER: u16 = 0x12;
const CONTENT: u16 = 0x13;
const REALM: u16 = 0x14;
const NONCE: u16 = 0x15;
const RELAYED: u16 = 0x16;
const TRANSPORT: u16 = 0x19;

const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
/// The first number a channel can have.
const FIRST: u16 = 0x4000;
/// The nonce is too old, and a new one comes with the refusal.
const STALE: u16 = 438;

/// A question, signed if there is something to sign it with.
fn message(kind: u16, parts: &[(u16, &[u8])], key: Option<&[u8; 16]>) -> Vec<u8> {
    let mut m = kind.to_be_bytes().to_vec();
    m.extend([0, 0]);
    m.extend(COOKIE);
    let (a, b) = (super::fastrand(), super::fastrand());
    m.extend(&[a.to_be_bytes(), b.to_be_bytes()].concat()[..12]);
    let put = |m: &mut Vec<u8>, kind: u16, v: &[u8]| {
        m.extend(kind.to_be_bytes());
        m.extend((v.len() as u16).to_be_bytes());
        m.extend(v);
        m.resize(m.len().next_multiple_of(4), 0);
    };
    let size = |m: &mut Vec<u8>, n: usize| m[2..4].copy_from_slice(&(n as u16).to_be_bytes());
    for (kind, v) in parts {
        put(&mut m, *kind, v);
    }
    let n = m.len() - 20;
    size(&mut m, n);
    if let Some(key) = key {
        // The length it is signed with counts the signature already.
        size(&mut m, n + 24);
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key);
        let proof = ring::hmac::sign(&key, &m);
        put(&mut m, PROOF, proof.as_ref());
    }
    m
}

struct Stun {
    kind: u16,
    parts: Vec<(u16, Vec<u8>)>,
}

impl Stun {
    fn read(m: &[u8]) -> Option<Stun> {
        if m.len() < 20 || m[4..8] != COOKIE {
            return None;
        }
        let mut parts = vec![];
        let mut rest = &m[20..];
        while let Some((head, more)) = rest.split_at_checked(4) {
            let len = usize::from(u16::from_be_bytes([head[2], head[3]]));
            parts.push((u16::from_be_bytes([head[0], head[1]]), more.get(..len)?.to_vec()));
            rest = more.get(len.next_multiple_of(4)..).unwrap_or(&[]);
        }
        Some(Stun { kind: u16::from_be_bytes([m[0], m[1]]), parts })
    }
    fn get(&self, kind: u16) -> Option<&[u8]> {
        self.parts.iter().find(|p| p.0 == kind).map(|p| p.1.as_slice())
    }
    /// Why it was refused, or 0.
    fn code(&self) -> u16 {
        self.get(ERROR).filter(|e| e.len() >= 4).map_or(0, |e| u16::from(e[2] & 7) * 100 + u16::from(e[3]))
    }
}

/// Addresses are mixed with the cookie, so that no router on the way changes them.
fn address(v: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_be_bytes([*v.get(2)?, *v.get(3)?]) ^ 0x2112;
    // Asked for nothing else, a relay gives addresses of the old kind.
    let ip: [u8; 4] = v.get(4..8).filter(|_| v[1] == 1)?.try_into().ok()?;
    Some((IpAddr::from(Ipv4Addr::from(std::array::from_fn(|i| ip[i] ^ COOKIE[i]))), port).into())
}

fn mixed(a: SocketAddr) -> Vec<u8> {
    let mut v = vec![0, 1];
    v.extend((a.port() ^ 0x2112).to_be_bytes());
    if let IpAddr::V4(ip) = a.ip() {
        v.extend(ip.octets().iter().zip(COOKIE).map(|(a, b)| a ^ b));
    }
    v
}

impl Turn {
    fn signed(&self, kind: u16, parts: &[(u16, &[u8])]) -> Vec<u8> {
        let who: [(u16, &[u8]); 3] = [(USER, self.user.as_bytes()), (REALM, &self.realm), (NONCE, &self.nonce)];
        message(kind, &[parts, &who].concat(), Some(&self.key))
    }
    fn bind(&self, i: usize) -> Vec<u8> {
        let n = (FIRST + i as u16).to_be_bytes();
        self.signed(BIND, &[(CHANNEL, &[n[0], n[1], 0, 0]), (PEER, &mixed(self.peers[i]))])
    }
    /// Everything that has to be said again before it runs out.
    fn again(&mut self) -> Vec<u8> {
        self.renew = Instant::now() + RENEW;
        let mut m = self.signed(REFRESH, &[(LIFETIME, &600u32.to_be_bytes())]);
        (0..self.peers.len()).for_each(|i| m.extend(self.bind(i)));
        m
    }
    /// The relay answered something. Gives what to say to that. One address it won't
    /// go to is no reason to give up on the others.
    fn told(&mut self, m: &Stun) -> Vec<u8> {
        match m.get(NONCE).filter(|n| m.code() == STALE && **n != self.nonce) {
            Some(n) => {
                self.nonce = n.to_vec();
                self.again()
            }
            None => vec![],
        }
    }
}

/// Relays still make their keys with this. It protects nothing here: the password is
/// one that the voice server made for this call.
fn md5(data: &[u8]) -> [u8; 16] {
    const TURNS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let mut m = data.to_vec();
    m.push(0x80);
    m.resize((m.len() + 8).next_multiple_of(64) - 8, 0);
    m.extend((data.len() as u64 * 8).to_le_bytes());
    let mut h = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for block in m.as_chunks::<64>().0 {
        let w = |i: usize| u32::from_le_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]]);
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), 7 * i % 16),
            };
            let k = (((i + 1) as f64).sin().abs() * 4_294_967_296.0) as u32;
            let x = a.wrapping_add(f).wrapping_add(k).wrapping_add(w(g));
            (a, d, c, b) = (d, c, b, b.wrapping_add(x.rotate_left(TURNS[i / 16][i % 4])));
        }
        for (h, v) in h.iter_mut().zip([a, b, c, d]) {
            *h = h.wrapping_add(v);
        }
    }
    let mut out = [0; 16];
    h.iter().enumerate().for_each(|(i, v)| out[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn keys_are_made_as_relays_do() {
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex(&md5(&[b'a'; 119])), "8a7bd0732ed6a28ce75f6dabc90e1613");
        // The key of the example in RFC 5769, 2.4, whose name isn't plain ASCII.
        let name = "\u{30de}\u{30c8}\u{30ea}\u{30c3}\u{30af}\u{30b9}";
        assert_eq!(md5(format!("{name}:example.org:TheMatrIX").as_bytes()).len(), 16);
    }

    #[test]
    fn relays_are_told_from_other_servers() {
        let p = |u: &str| place(u).map(|(tls, h, p)| format!("{tls} {h} {p}"));
        assert_eq!(p("turns:turn.example:443?transport=tcp").unwrap(), "true turn.example 443");
        assert_eq!(p("turn:10.0.0.1?transport=tcp").unwrap(), "false 10.0.0.1 3478");
        assert_eq!(p("turns:[2001:db8::1]:443").unwrap(), "true 2001:db8::1 443");
        for no in
            ["turn:a:3478?transport=udp", "turn:a:3478", "stun:a:3478", "turns:a:443?transport=udp", "x", "turns:a:b"]
        {
            assert_eq!(p(no), None, "{no}");
        }
    }

    #[test]
    fn messages_come_apart_however_they_arrive() {
        let q = message(ALLOCATE, &[(USER, b"abcde")], Some(&[1; 16]));
        let s = Stun::read(&q).unwrap();
        assert_eq!((s.kind, s.get(USER), s.get(PROOF).map(<[u8]>::len)), (ALLOCATE, Some(&b"abcde"[..]), Some(20)));
        let all = [&q[..], &[0x40, 0, 0, 5, 1, 2, 3, 4, 5, 0, 0, 0], &q].concat();
        let (mut came, mut n) = (vec![], vec![]);
        for b in all {
            came.push(b);
            n.extend(split(&mut came, true).map(|m| m.len()));
        }
        assert_eq!((n, came.len()), (vec![q.len(), 12, q.len()], 0));
        let mut came = vec![0, 2, 7, 8, 0, 0, 0, 3, 1];
        assert_eq!(split(&mut came, false), Some(vec![7, 8]));
        assert_eq!(split(&mut came, false), Some(vec![]));
        assert_eq!(split(&mut came, false), None);
        // Nothing that comes may bring the call down.
        for i in 0..q.len() {
            let _ = Stun::read(&q[..i]);
        }
        let a: SocketAddr = "192.0.2.1:32853".parse().unwrap();
        assert_eq!(hex(&mixed(a)), "0001a147e112a643");
        assert_eq!(address(&mixed(a)), Some(a));
    }
}
