//! Everything that talks to Fluxer: one gateway thread, one ordered API
//! worker and a few image workers. All of them block, so an idle client has no
//! timers running apart from the gateway heartbeat.

use crate::images::{self, Decoded, ImgReq, PreviewFailures, PreviewReq};
use crate::keep::{Keep, Kept};
use crate::model::*;
use crate::os::{poll, watch, Wake};
use crate::stage::StageEv;
use crate::trace;
use serde::de::DeserializeOwned;
use serde_json::{json, value::RawValue, Value};
use std::io::Read;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};
use tungstenite::{protocol::WebSocketConfig, stream::MaybeTlsStream, Message as Ws, WebSocket};

mod discovery;
mod recovery;
pub mod verify;

pub type Tx = Arc<dyn Fn(Ev) + Send + Sync>;
type Res<T> = Result<T, String>;

pub enum Ev {
    #[cfg(target_os = "android")]
    Android(crate::os::Told),
    Input(crate::attach::Target, Box<Ev>),
    Reduced(Option<bool>),
    /// The desktop prefers dark, light, or has no preference.
    Scheme(Option<bool>),
    Gift(String, crate::gift::Reply),
    Film,
    PictureCopied(Vec<u8>),
    /// Who was looked up by ID, and who was found.
    /// Accounts that don't exist, and those that were found.
    Strangers(Vec<Id>, Vec<User>),
    FileText(Id, Id, Option<crate::snippet::Preview>),
    LargeFile(String, crate::upload::Source),
    ReportFlow(Instant, Result<Value, String>),
    Reported(Instant, Result<(), (String, String)>),
    Checked(Result<Option<crate::updates::News>, ()>),
    From(std::sync::Weak<()>, Box<Ev>),
    /// Something about an account that is signed in here but not in use, by its number.
    Beside(u64, Box<Ev>),
    Discovered(String, Res<Box<Http>>),
    Ready(Box<Ready>),
    /// The picture of a stream was removed, or can't be. Goes with the number it had.
    Unshown(u64),
    /// One's own account changed.
    Own(Box<crate::notices::Own>),
    Resumed,
    /// Connection problem to show, or None when it is over.
    Offline(Option<String>),
    LoggedOut,
    Verified(Instant, verify::Reply),
    VerifyPaste(Instant, Option<zeroize::Zeroizing<String>>),
    Zone(crate::me::zone::Saved),
    Incompatible,
    /// Whether signing out reached Fluxer, or why not.
    SignedOut(Res<()>),
    LoginCode {
        code: String,
        url: String,
    },
    LoggedIn(String),
    LoginFailed(String),
    Create(Box<Message>),
    Update(Box<MessagePatch>),
    Delete {
        channel: Id,
        ids: Vec<Id>,
    },
    Reaction {
        ev: ReactionEv,
        add: bool,
    },
    /// Fluxer refused a reaction that already shows.
    NotReacted {
        ev: ReactionEv,
        add: bool,
        why: String,
    },
    /// Who reacted with an emoji, or None if that could not be read.
    /// Who reacted: everyone, or just the first few.
    Reactors {
        all: bool,
        message: Id,
        emoji: Emoji,
        users: Option<Vec<User>>,
    },
    /// The first messages of unread channels.
    Previews(Result<crate::inbox::Bulk, Vec<Id>>),
    /// Which server an emoji or a sticker is from.
    PieceHome(Id, Option<Box<crate::express::Home>>),
    ReactionsCleared {
        channel: Id,
        message: Id,
        emoji: Option<Emoji>,
    },
    Ack(ReadState),
    ReadFailed {
        channel: Id,
        to: (Id, u32),
        was: Option<(Id, u32)>,
        manual: bool,
    },
    /// A page of recent mentions, for the question asked.
    Mentions {
        path: String,
        res: Res<Vec<Message>>,
    },
    MentionGone(Id),
    /// An answer about invites, new servers or the public list.
    Places(crate::join::Reply),
    Groups(crate::group::Reply),
    Typing {
        channel: Id,
        guild: Id,
        user: Id,
        member: Option<Box<Member>>,
    },
    ChannelUp(Box<Channel>),
    VoiceState(Box<VoiceState>),
    /// The way into a call this client asked for.
    Way(Box<crate::calls::Way>),
    /// A call in a direct message, and whether it is over.
    Call(Box<crate::calls::Ringing>, bool),
    Stage(StageEv),
    /// Fluxer refused something, by its code.
    Refused(String),
    /// From our own call, by its number.
    Voice(u64, crate::voice::News),
    Devices(Vec<crate::calls::Device>),
    /// How loud the microphone is that is being tried.
    Level(Result<f32, String>),
    /// What a stream shows, before anyone watches it.
    Shot {
        conn: String,
        img: Option<crate::canvas::Img>,
        sealed: bool,
    },
    ChannelDel(Id),
    GuildUp(Box<GuildIn>),
    GuildProps {
        id: Id,
        props: GuildProps,
    },
    GuildDel(Id),
    MemberLeft(Id, Id),
    RoleUp {
        guild: Id,
        role: Role,
    },
    RoleDel {
        guild: Id,
        role: Id,
    },
    Emojis {
        guild: Id,
        emojis: Vec<Emoji>,
    },
    Stickers {
        guild: Id,
        stickers: Vec<crate::stickers::GuildSticker>,
    },
    Members {
        guild: Id,
        members: Vec<Member>,
        /// Which request this answers, or 0.
        nonce: u64,
    },
    Settings(Box<Settings>),
    GuildSettings(Box<GuildSettings>),
    Passive {
        channels: Vec<(Id, Id)>,
    },
    Bookmarks(crate::bookmarks::News),
    FavChanged,
    FavNew(Box<Favorite>),
    FavGone(Vec<Id>),
    FavUpdated(Vec<Favorite>),
    FavEdited {
        asked: Arc<()>,
        typed: String,
        res: Res<Box<Favorite>>,
    },
    /// Everything that is saved.
    KeptAll(Box<Kept>),
    /// The answer to saving something.
    KeptOne {
        keep: Box<Keep>,
        res: Result<Box<Favorite>, String>,
        said: bool,
    },
    Unkept(Id, Res<()>),
    Messages {
        request: u64,
        channel: Id,
        at: At,
        res: Res<Vec<Message>>,
    },
    Sent {
        nonce: String,
        res: Res<Box<Message>>,
    },
    /// How much of a message's files has gone out, in percent.
    Progress {
        nonce: String,
        pct: u8,
    },
    Failed(String),
    /// The answer for one message, or for the draft.
    Translated(Option<Id>, std::sync::Weak<()>, Result<(String, String), String>),
    Gifs {
        q: String,
        res: Res<Vec<Gif>>,
    },
    Favs {
        q: String,
        append: bool,
        res: Res<(Vec<Favorite>, Option<String>)>,
    },
    CardReply(crate::direct::send::Reply),
    InviteReply(crate::direct::send::Reply),
    Profile {
        user: Id,
        guild: Id,
        res: Res<Box<Profile>>,
    },
    MemberList(Box<MemberListEv>),
    Counts(Vec<crate::counts::Count>),
    Pins(Instant, Res<Pins>),
    /// A message that another one answers, or whether it is gone.
    Answered(Id, Result<Box<Message>, bool>),
    Found {
        key: String,
        page: u32,
        res: Res<Box<Found>>,
    },
    /// A change that was asked for went through, with something to say, or not.
    Done(Option<(Id, crate::admin::Page)>, Res<&'static str>),
    /// What is known about someone a moderator looks at.
    Case {
        guild: Id,
        user: Id,
        joined: Option<Option<i64>>,
        past: Option<crate::log::Record>,
    },
    /// Something the mod view shows, as it happens.
    Watched(crate::modview::News),
    /// What the mod view asked for.
    Mods(Box<crate::modview::Got>),
    /// How moderating went, and what would take it back.
    Judged {
        text: String,
        undo: Vec<crate::admin::Req>,
    },
    People {
        guild: Id,
        have: usize,
        rows: Result<crate::admin::Rows, String>,
    },
    AdminRows {
        guild: Id,
        page: crate::admin::Page,
        rows: Res<crate::admin::Rows>,
    },
    Invited(String),
    Expression(u64, bool, bool, String, Vec<u8>),
    /// Something about the settings of a server that are open.
    Desk(Id, Box<crate::admin::desk::News>),
    /// People for a new private channel, and what they were searched for with.
    Guests(Id, String, Res<Vec<User>>),
    HookPicture(u64, Id, String, Vec<u8>),
    /// A picture chosen for the profile: which one, and the file.
    NewPicture(&'static str, String, Vec<u8>),
    /// Where the account is signed in.
    SignedIn(Res<Vec<crate::devices::Device>>),
    Apps(Res<Vec<crate::me::apps::Grant>>),
    ProfileBadges(Res<crate::me::badges::List>),
    Connections(Res<Vec<crate::me::connections::Link>>),
    /// The own profile in a server, and what to say about it.
    MineHere(Id, Res<Box<crate::here::Mine>>, &'static str),
    HereSaved(Id, Res<&'static str>),
    /// The own account, and what to say about it.
    Me(Res<Box<Account>>, &'static str),
    UserUp(Box<User>),
    Note(crate::notes::Note),
    /// A friend, a request or a block, or None when that is over.
    Bond(Id, Option<Relationship>),
    PinnedDms(crate::direct::Pins),
    Here(Box<Here>),
    /// The active threads of a server, all of them at once.
    ThreadSync(Box<ThreadSync>),
    /// This account joined, left or changed how it follows a thread.
    Joined(Id, Option<ThreadMember>),
    ThreadPeople(Box<ThreadPeople>),
    /// A channel that was asked for, to open at a message, if not 0.
    /// A thread that was asked for, a message in it, and where that was.
    Fetched(Box<Channel>, Id, Id),
    /// A thread that a message links to, to show its name.
    Linked(Box<Channel>),
    /// Threads that aren't active, or posts that were searched for.
    Threads {
        to: crate::threads::List,
        append: bool,
        res: Res<Box<ThreadPage>>,
    },
    /// The first messages of posts.
    Posts {
        forum: Id,
        res: Res<Vec<Message>>,
    },
    PostProgress(Id, u8),
    Posted(Id, Res<Box<Channel>>),
    /// A direct message channel that was asked for by name.
    Direct(Box<Channel>),
    CommandDm(Id, Box<Channel>, String),
    Image(u64, Option<Decoded>),
    GifRetry(u64, Option<Decoded>),
    Shrunk(u64, Weak<PreviewReq>, Option<Decoded>),
    #[cfg(target_os = "macos")]
    MacEdit(&'static str),
    Frame(images::Ready),
    Clipboard(Clip),
    /// Fluxer didn't take a new order, and how it was before.
    Misplaced(crate::haul::Old, String),
    /// Something dragged onto the window.
    Drag(crate::attach::Drag),
    /// A small or large picture of a file waiting to be sent, and its own size.
    Preview {
        id: u64,
        got: Option<(crate::canvas::Img, u32, u32)>,
        large: bool,
    },
    Notice(crate::notify::Notice),
    MessageCue(crate::notify::Notice),
    ReplyNotice(crate::notify::Notice, String),
    Launch(String),
    Tray(crate::os::tray::Command),
    #[cfg(target_os = "linux")]
    CameraChoices {
        no: u64,
        request: u64,
        allow: bool,
        got: Res<Vec<(String, String)>>,
    },
    #[cfg(target_os = "linux")]
    Background(Res<crate::os::startup::Background>),
    Poll(crate::polls::News),
}

/// Which part of a channel's history was asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum At {
    Newest,
    Before(Id),
    After(Id),
    Around(Id),
    /// Centred on the read boundary, targeting the message just after it.
    Unread(Id),
    Return(Id, i32),
    /// From the first possible ID on this local day up to the next midnight.
    Day(Id, Id),
}

pub enum Clip {
    Text(String),
    File { name: String, data: Vec<u8> },
}

pub struct Http {
    pub(crate) agent: ureq::Agent,
    pub origin: String,
    newer: bool,
    pub discovery: bool,
    /// Whether it sends any.
    pub emails: bool,
    pub notice: Option<crate::notices::Notice>,
    pub voice: bool,
    pub gifs: bool,
    pub presigned: bool,
    pub dms_disabled: bool,
    pub enforced: bool,
    pub api: String,
    pub media: String,
    pub cdn: String,
    pub gateway: String,
    pub web: String,
    pub invite: String,
    pub gift: String,
    /// Where links into this instance can point.
    pub hosts: Vec<String>,
    /// The instance's rules on how much an account may do.
    pub limits: Value,
    auth: Mutex<(String, u64)>,
    expired: Option<Tx>,
    /// Who may style their profile per server: see `here::gate`.
    pub per_server: Option<Vec<Vec<String>>>,
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn agent(server: &str) -> ureq::Agent {
    let config = ureq::Agent::config_builder();
    // A LAN login must not travel via a proxy outside the network.
    let config = if server.starts_with("http://") { config.proxy(None) } else { config };
    ureq::Agent::new_with_config(
        config
            .http_status_as_error(false)
            // Even a redirect which strips Authorization can forward a request body.
            .max_redirects(0)
            .user_agent(format!("nyxr/{VERSION} ({})", crate::os::NAME))
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(120)))
            .max_idle_connections(4)
            .max_idle_connections_per_host(3)
            .max_idle_age(Duration::from_secs(60))
            .build(),
    )
}

/// Two minutes, and time for it all at 20 kB a second.
fn upload_limit(bytes: usize) -> Duration {
    Duration::from_secs(120 + bytes as u64 / 20_000)
}

/// What only one's own account carries, so the other people don't need the fields. The
/// traits mark it out for the instance's limits, such as "premium".
fn own(ready: &str) -> crate::notices::Own {
    #[derive(serde::Deserialize)]
    struct Only {
        user: crate::notices::Own,
    }
    serde_json::from_str::<Only>(ready).map(|o| o.user).unwrap_or_default()
}

/// Without these, Fluxer says that threads don't exist, and leaves some
/// role and channel permissions as they were.
const KNOW: (&str, &str) =
    ("X-Fluxer-Features", "channel_threads,polls,stage_channels,view_channel_members_permission");

impl Http {
    #[cfg(test)]
    pub(crate) fn for_media_test(host: &str) -> Self {
        Self { agent: agent(host), api: format!("{host}/api"), media: host.into(), ..Self::empty() }
    }

    fn empty() -> Self {
        Self {
            agent: agent(""),
            api: String::new(),
            media: String::new(),
            cdn: String::new(),
            gateway: String::new(),
            web: String::new(),
            invite: String::new(),
            gift: String::new(),
            hosts: vec![],
            limits: Value::Null,
            origin: String::new(),
            newer: false,
            discovery: true,
            emails: true,
            notice: None,
            voice: true,
            gifs: true,
            presigned: false,
            dms_disabled: false,
            enforced: false,
            auth: Mutex::default(),
            expired: None,
            per_server: None,
        }
    }

    /// The same server as a new visitor: nothing of the session goes along.
    pub fn again(&self) -> Self {
        Self {
            agent: self.agent.clone(),
            origin: self.origin.clone(),
            newer: self.newer,
            discovery: self.discovery,
            emails: self.emails,
            notice: self.notice.clone(),
            voice: self.voice,
            gifs: self.gifs,
            presigned: self.presigned,
            dms_disabled: self.dms_disabled,
            enforced: self.enforced,
            api: self.api.clone(),
            media: self.media.clone(),
            cdn: self.cdn.clone(),
            gateway: self.gateway.clone(),
            web: self.web.clone(),
            invite: self.invite.clone(),
            gift: self.gift.clone(),
            hosts: self.hosts.clone(),
            limits: self.limits.clone(),
            auth: Mutex::default(),
            expired: None,
            per_server: self.per_server.clone(),
        }
    }

    pub fn set_token(&self, t: &str) {
        let mut auth = self.auth.lock().unwrap();
        if !auth.0.is_empty() && auth.0 != t {
            auth.1 += 1;
        }
        auth.0 = t.into();
    }

    /// Ends all that is going on for the account, also a sign-in without a session yet.
    fn leave(&self) {
        let mut auth = self.auth.lock().unwrap();
        auth.0.clear();
        auth.1 += 1;
    }

    pub fn token(&self) -> String {
        self.auth.lock().unwrap().0.clone()
    }

    fn session(&self) -> u64 {
        self.auth.lock().unwrap().1
    }

    fn take_token(&self) -> String {
        let mut auth = self.auth.lock().unwrap();
        if !auth.0.is_empty() {
            auth.1 += 1;
        }
        std::mem::take(&mut auth.0)
    }

    /// Several requests may find out together that a session ended.
    fn rejected(&self, token: &str) {
        let mut auth = self.auth.lock().unwrap();
        if auth.0 == token {
            auth.0.clear();
            auth.1 += 1;
            drop(auth);
            if let Some(tell) = &self.expired {
                tell(Ev::LoggedOut);
            }
        }
    }

    /// `code` is set to Fluxer's name for what went wrong.
    fn run(&self, method: &str, path: &str, body: Body<'_>, code: &mut String) -> Res<Vec<u8>> {
        self.run_for(method, path, body, code, "")
    }
    /// `why` goes into the audit log of the server.
    fn run_for(&self, method: &str, path: &str, body: Body<'_>, code: &mut String, why: &str) -> Res<Vec<u8>> {
        let url = format!("{}/v1{path}", self.api);
        let token = self.token();
        for attempt in 0..3 {
            if attempt != 0 && self.auth.lock().unwrap().0 != token {
                return Err("The session ended.".into());
            }
            let (know, what) = KNOW;
            let began = Instant::now();
            let what_for =
                |how: &str| format!("{method} {} {how} after {} ms", trace::path(path), began.elapsed().as_millis());
            let mut b = ureq::http::Request::builder().method(method).uri(&url).header(know, what);
            if !token.is_empty() {
                b = b.header("Authorization", token.as_str());
            }
            if !why.is_empty() {
                b = b.header("X-Audit-Log-Reason", encoded(why));
            }
            let sent = match &body {
                Body::None => self.agent.run(b.body(()).map_err(|e| e.to_string())?),
                Body::Json(v) => self
                    .agent
                    .run(b.header("Content-Type", "application/json").body(v.to_string()).map_err(|e| e.to_string())?),
                Body::Files(payload, files, tell) => {
                    let p = payload.to_string();
                    let names: Vec<String> = (0..files.len()).map(|i| format!("files[{i}]")).collect();
                    let mut form = ureq::unversioned::multipart::Form::new().text("payload_json", &p);
                    for (n, (name, data)) in names.iter().zip(*files) {
                        use crate::upload::Source;
                        use ureq::unversioned::multipart::Part;
                        let part = match data {
                            Source::Memory(data) => Part::bytes(data),
                            #[cfg(target_os = "android")]
                            Source::Disk(file, ..) => {
                                // Reopen the unlinked file at offset zero, with its exact length.
                                use std::os::fd::AsRawFd;
                                Part::file(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(|e| e.to_string())?
                            }
                            #[cfg(not(target_os = "android"))]
                            Source::Disk(..) => return Err("Send large files in a message.".into()),
                        };
                        form = form.part(n, part.file_name(name));
                    }
                    // A large file on a slow line takes longer than any request
                    // should, so the limit grows with what there is to send.
                    let bytes: usize = files.iter().map(|f| f.1.len() as usize).sum();
                    let rq = self.agent.post(&url).config().timeout_global(None);
                    let rq = rq.timeout_send_body(Some(upload_limit(bytes)));
                    let rq = rq.timeout_recv_response(Some(Duration::from_secs(120)));
                    let mut rq = rq.timeout_recv_body(Some(Duration::from_secs(60))).build().header(know, what);
                    rq = rq.header("Authorization", token.as_str());
                    // Read through a counter, for the progress line. With the
                    // length given, it goes out as it would have otherwise.
                    let total = form.content_length().unwrap_or(0);
                    let kind = format!("multipart/form-data; boundary={}", form.boundary());
                    rq = rq.header("Content-Type", kind).header("Content-Length", total);
                    let over = || self.token() != token;
                    let mut counted = Counted { inner: &mut form, done: 0, total, pct: 0, tell: *tell, over: &over };
                    rq.send(ureq::SendBody::from_reader(&mut counted))
                }
            };
            let mut r = sent.map_err(|e| {
                trace::note(|| what_for(&format!("failed ({})", trace::why(&e.to_string()))));
                "Check your connection.".to_string()
            })?;
            let status = r.status().as_u16();
            let data = r.body_mut().with_config().limit(32 << 20).read_to_vec().map_err(|e| {
                trace::note(|| what_for(&format!("{status}, then failed ({})", trace::why(&e.to_string()))));
                "Incomplete reply. Check your connection.".to_string()
            })?;
            trace::note(|| {
                // Fluxer's own name for what went wrong says the most.
                let v: Value =
                    if status < 400 { Value::Null } else { serde_json::from_slice(&data).unwrap_or_default() };
                what_for(&format!("{status} {}", trace::name(v["code"].as_str().unwrap_or_default())))
            });
            if status == 429 && attempt < 2 {
                let header = r.headers().get("retry-after").and_then(|v| v.to_str().ok());
                if let Some(wait) = retry_in(header, &data) {
                    std::thread::sleep(wait);
                    continue;
                }
            }
            if (200..300).contains(&status) {
                return Ok(data);
            }
            let v: Value = serde_json::from_slice(&data).unwrap_or_default();
            *code = v["code"].as_str().unwrap_or_default().into();
            if status == 429 {
                return Err("Too many requests. Try again later.".into());
            }
            if status == 401 && code.as_str() == "UNAUTHORIZED" && !token.is_empty() {
                self.rejected(&token);
            }
            // A wrong field says more about itself than the whole answer does.
            let v = if v["errors"][0]["message"].is_string() { &v["errors"][0] } else { &v };
            return Err(v["message"].as_str().map_or(format!("Fluxer returned HTTP {status}"), |m| m.to_string()));
        }
        Err("Fluxer is rate limiting this. Try again soon.".into())
    }

    pub fn get<T: DeserializeOwned>(&self, path: &str) -> Res<T> {
        let data = self.run("GET", path, Body::None, &mut String::new())?;
        serde_json::from_slice(&data).map_err(|e| e.to_string())
    }
    pub fn call(&self, method: &str, path: &str, body: Option<Value>) -> Res<Vec<u8>> {
        self.run(method, path, body.map_or(Body::None, Body::Json), &mut String::new())
    }
    /// One request of a session that may have ended here since. Gives the status, or
    /// nothing if no answer came in time.
    pub fn once(&self, token: &str, method: &str, path: &str, body: Option<&Value>, limit: Duration) -> Option<u16> {
        let rq = ureq::http::Request::builder().method(method).uri(format!("{}/v1{path}", self.api));
        let rq = rq.header(KNOW.0, KNOW.1).header("Authorization", token);
        let sent = match body {
            None => self.agent.run(self.agent.configure_request(rq.body(()).ok()?).timeout_global(Some(limit)).build()),
            Some(v) => {
                let rq = rq.header("Content-Type", "application/json").body(v.to_string()).ok()?;
                self.agent.run(self.agent.configure_request(rq).timeout_global(Some(limit)).build())
            }
        };
        let status = sent.ok().map(|r| r.status().as_u16());
        trace::note(|| format!("{method} {} {status:?}", trace::path(path)));
        status
    }
    /// Like `call`, with a reason for the audit log.
    pub fn because(&self, method: &str, path: &str, body: Option<Value>, why: &str) -> Res<Vec<u8>> {
        self.run_for(method, path, body.map_or(Body::None, Body::Json), &mut String::new(), why)
    }
    /// Like `get`, but a failure says which one it was.
    pub fn ask<T: DeserializeOwned>(&self, path: &str) -> Result<T, (String, String)> {
        let mut code = String::new();
        let data = self.run("GET", path, Body::None, &mut code).map_err(|e| (code, e))?;
        serde_json::from_slice(&data).map_err(|e| (String::new(), e.to_string()))
    }
    /// Like `call`, but a failure says which one it was.
    pub fn coded(&self, method: &str, path: &str, body: Value) -> Result<(), (String, String)> {
        let mut code = String::new();
        let done = self.run(method, path, Body::Json(body), &mut code);
        done.map(|_| ()).map_err(|e| (code, e))
    }
    /// `tell` hears how many percent have gone out, each time that changes.
    pub fn upload(
        &self,
        path: &str,
        payload: Value,
        files: &[(String, crate::upload::Source)],
        tell: &dyn Fn(u8),
    ) -> Res<Vec<u8>> {
        self.run("POST", path, Body::Files(payload, files, tell), &mut String::new())
    }

    /// URLs in messages don't authorize arbitrary API requests. Fluxer's
    /// attachment proxy accepts both versioned and unversioned paths.
    fn api_file(&self, url: &str) -> bool {
        let Some(path) = url.strip_prefix(&self.api).and_then(|p| p.strip_prefix('/')) else { return false };
        let path = path.split(['?', '#']).next().unwrap_or_default();
        let lower = path.to_ascii_lowercase();
        if self.api.is_empty() || ["%2e", "%2f", "%5c"].iter().any(|s| lower.contains(*s)) {
            return false;
        }
        let mut parts = path.strip_prefix("v1/").unwrap_or(path).split('/');
        let id = |s: Option<&str>| s.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
        parts.next() == Some("channels")
            && id(parts.next())
            && parts.next() == Some("attachments")
            && id(parts.next())
            && parts.next().is_some_and(|s| !matches!(s, "" | "." | ".."))
            && parts.next().is_none()
    }

    /// Writes what is at `url` into `to`, without holding it in memory.
    pub fn download(&self, url: &str, to: &mut dyn std::io::Write) -> Res<()> {
        let mut r = self.send_media(url, 3, |url| {
            self.agent
                .get(url)
                .config()
                .timeout_global(None)
                .timeout_recv_response(Some(Duration::from_secs(60)))
                .timeout_recv_body(Some(Duration::from_secs(3600)))
                .build()
        })?;
        std::io::copy(&mut r.body_mut().as_reader(), to).map(drop).map_err(|e| e.to_string())
    }

    /// Ends the session at Fluxer, within seconds or not at all.
    fn sign_out(&self, token: String) -> Res<()> {
        let rq = self.agent.post(format!("{}/v1/auth/logout", self.api)).header("Authorization", token);
        let rq = rq.header(KNOW.0, KNOW.1).config().timeout_global(Some(Duration::from_secs(5))).build();
        match rq.send_empty().map_err(|e| e.to_string())?.status().as_u16() {
            // 401: it had ended before.
            200..=299 | 401 => Ok(()),
            s => Err(format!("HTTP {s}")),
        }
    }

    pub fn media_bytes(&self, url: &str) -> Res<Vec<u8>> {
        self.media_within(url, 24 << 20)
    }

    /// The address through which Fluxer passes on a file. Without one the file may be
    /// Fluxer's own, but any other site must not learn who looks at it.
    pub fn passed(&self, proxy: &str, url: &str) -> String {
        if !proxy.is_empty() {
            return proxy.into();
        }
        let url = url.split('#').next().unwrap_or_default();
        let own = |root: &str| {
            !root.is_empty() && url.strip_prefix(root.trim_end_matches('/')).is_some_and(|s| s.starts_with('/'))
        };
        if own(&self.media) || own(&self.cdn) {
            url.into()
        } else {
            String::new()
        }
    }

    pub fn preview_source(&self, proxy: &str, src: &str) -> Option<String> {
        let url = escaped(if proxy.is_empty() { src } else { proxy }.trim());
        let url = url.split('#').next()?;
        let url = if crate::web(url) {
            url.to_owned()
        } else {
            media_location(&format!("{}/", self.media.trim_end_matches('/')), url)?
        };
        (crate::instance::transfer(&self.api, &url) && (!proxy.is_empty() || !self.passed("", &url).is_empty()))
            .then_some(url)
    }

    pub(crate) fn preview_bytes(&self, url: &str, most: u64, limit: Option<Duration>) -> Result<Vec<u8>, MediaError> {
        let end = limit.map(|d| Instant::now() + d);
        let mut reply = self.send_media(url, 3, |url| {
            let rq = self.agent.get(url);
            match end {
                Some(at) => rq.config().timeout_global(Some(at.saturating_duration_since(Instant::now()))).build(),
                None => rq,
            }
        })?;
        let mut bytes = Vec::new();
        reply.body_mut().as_reader().take(most + 1).read_to_end(&mut bytes).map_err(|_| MediaError::Transfer)?;
        if bytes.len() as u64 > most {
            return Err(MediaError::TooLarge);
        }
        Ok(bytes)
    }

    pub fn media_within(&self, url: &str, most: u64) -> Res<Vec<u8>> {
        self.media(url)?.with_config().limit(most).read_to_vec().map_err(|e| e.to_string())
    }

    pub fn media(&self, url: &str) -> Res<ureq::Body> {
        Ok(self.media_request(url, None)?.into_body())
    }

    pub fn media_request(&self, url: &str, range: Option<(usize, usize)>) -> Res<ureq::http::Response<ureq::Body>> {
        self.send_media(url, 3, |url| {
            let rq = self.agent.get(url);
            let Some((lo, hi)) = range else { return rq };
            rq.header("Range", format!("bytes={lo}-{hi}"))
                .header("Accept-Encoding", "identity")
                .config()
                .timeout_global(None)
                .timeout_recv_response(Some(Duration::from_secs(10)))
                // Pausing a movie can leave this response open for minutes.
                .timeout_per_read(Some(Duration::from_secs(10)))
                .build()
        })
        .map_err(Into::into)
    }

    /// An inline text preview stays at the checked URL even if the server redirects.
    pub fn text_request(&self, url: &str) -> Res<ureq::http::Response<ureq::Body>> {
        self.send_media(url, 0, |url| self.agent.get(url)).map_err(Into::into)
    }

    fn send_media(
        &self,
        url: &str,
        redirects: u8,
        request: impl Fn(&str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    ) -> Result<ureq::http::Response<ureq::Body>, MediaError> {
        let mut url = escaped(url);
        // Decide once. A public URL pointing at an API attachment never
        // acquires credentials, and authenticated requests never redirect.
        let authenticated = self.api_file(&url);
        let mut left = if authenticated { 0 } else { redirects };
        loop {
            if !crate::instance::transfer(&self.api, &url) {
                return Err(MediaError::Address);
            }
            let mut rq = request(&url);
            if authenticated {
                rq = rq.header("Authorization", self.token());
            }
            let r = rq.call().map_err(|_| MediaError::Transfer)?;
            if r.status().is_success() {
                return Ok(r);
            }
            if left == 0 || !matches!(r.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Err(MediaError::Status(r.status()));
            }
            let mut locations = r.headers().get_all("location").iter();
            let next = locations
                .next()
                .and_then(|v| v.to_str().ok())
                .filter(|_| locations.next().is_none())
                .and_then(|to| media_location(&url, to))
                .ok_or(MediaError::Redirect)?;
            url = next;
            left -= 1;
        }
    }
}

pub(crate) enum MediaError {
    Transfer,
    Address,
    Redirect,
    Status(ureq::http::StatusCode),
    TooLarge,
}

impl MediaError {
    pub(crate) fn retryable(&self) -> bool {
        matches!(self, Self::Transfer) || matches!(self, Self::Status(s) if matches!(s.as_u16(), 408 | 429 | 500..=599))
    }
}

impl From<MediaError> for String {
    fn from(error: MediaError) -> Self {
        match error {
            MediaError::Transfer => "Couldn't fetch media.".into(),
            MediaError::Address => "Unsafe media address.".into(),
            MediaError::Redirect => "Unsafe media redirect.".into(),
            MediaError::Status(status) => format!("HTTP {status}"),
            MediaError::TooLarge => "The media file is too large.".into(),
        }
    }
}

fn media_location(from: &str, location: &str) -> Option<String> {
    let to = location.split('#').next()?;
    if to.is_empty() || to.contains('\\') || !to.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let base = crate::instance::base(from)?;
    let source = from.parse::<ureq::http::Uri>().ok()?;
    let next = if to.starts_with("//") {
        format!("{}:{to}", source.scheme_str()?)
    } else if to.starts_with('/') {
        format!("{base}{to}")
    } else if to.starts_with('?') {
        format!("{base}{}{to}", source.path())
    } else if to.split(['/', '?']).next()?.contains(':') {
        to.to_owned()
    } else {
        let (dir, _) = source.path().rsplit_once('/')?;
        format!("{base}{dir}/{to}")
    };
    (!from.starts_with("https://") || next.starts_with("https://")).then_some(next)
}

enum Body<'a> {
    None,
    Json(Value),
    Files(Value, &'a [(String, crate::upload::Source)], &'a dyn Fn(u8)),
}

/// A body that says how far it has been read, which is how far it has been sent.
struct Counted<'a> {
    inner: &'a mut dyn std::io::Read,
    done: u64,
    total: u64,
    pct: u8,
    tell: &'a dyn Fn(u8),
    /// Whether nobody wants it any more.
    over: &'a dyn Fn() -> bool,
}

impl std::io::Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if (self.over)() {
            return Err(std::io::Error::other("The session ended."));
        }
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        let pct = (self.done * 100 / self.total.max(1)).min(100) as u8;
        if pct != self.pct {
            self.pct = pct;
            (self.tell)(pct);
        }
        Ok(n)
    }
}

/// Fluxer rounds the header up to whole seconds. A long wait belongs
/// to the person trying again, not the queue of unrelated requests.
fn retry_in(header: Option<&str>, body: &[u8]) -> Option<Duration> {
    let body = serde_json::from_slice::<Value>(body).ok();
    let seconds = body.as_ref().and_then(|v| v["retry_after"].as_f64()).filter(|s| *s >= 0.0);
    let secs = seconds.or_else(|| header?.parse().ok()).filter(|s| !s.is_nan()).unwrap_or(2.0);
    (secs <= 30.0).then(|| Duration::from_secs_f64(secs.max(0.2)))
}

/// An address as it may be sent. Fluxer puts the names of files into theirs as they are,
/// and then refuses letters such as é or Ж there. What is escaped already stays so.
fn escaped(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        match b {
            b'"' | b'<' | b'>' | b'`' | b'{' | b'}' => out += &format!("%{b:02X}"),
            b'!'..=b'~' => out.push(b as char),
            _ => out += &format!("%{b:02X}"),
        }
    }
    out
}

pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

type Job = Box<dyn FnOnce(&Http) -> Option<Ev> + Send>;

/// A thread that does one job after the other.
fn queue(name: &str, http: &Arc<Http>, tx: &Tx) -> mpsc::Sender<Job> {
    let (jobs, rx) = mpsc::channel::<Job>();
    let (h, t) = (http.clone(), tx.clone());
    spawn(name, move || {
        for job in rx {
            if let Some(e) = job(&h) {
                t(e);
            }
        }
    });
    jobs
}

/// The kind of message in which the gateway hears where we are in a call.
const VOICE: u8 = 4;

/// Handle the interface uses to start network work. Nothing here blocks.
pub struct Net {
    pub http: Arc<Http>,
    api: mpsc::Sender<Job>,
    post: mpsc::Sender<Job>,
    img: mpsc::Sender<ImageJob>,
    gifs: mpsc::Sender<ImgReq>,
    cmd: Option<(mpsc::Sender<Value>, Wake)>,
    #[cfg(target_os = "android")]
    probe: Option<Wake>,
    held: Mutex<Option<Vec<Value>>>,
    live: Arc<Live>,
    /// For what belongs to the account: a late answer reaches nobody after a change.
    pub tx: Tx,
    /// For what belongs to the window and the desktop.
    pub desktop: Tx,
    scope: Arc<()>,
}

enum ImageJob {
    Picture(ImgReq),
    Preview(u64, Weak<PreviewReq>),
}

/// Whether Fluxer tells what moderators watch: who comes and goes, bans and the log.
/// That is settled when a session begins and can't change during it.
#[derive(Default)]
struct Live {
    /// The account isn't in use: only what counts or notifies is wanted.
    beside: bool,
    wanted: AtomicBool,
    now: AtomicBool,
}

/// Says whether the thread could be started.
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> bool {
    std::thread::Builder::new().name(name.into()).stack_size(crate::os::STACK).spawn(f).is_ok()
}

/// The connection of an account that isn't in use. Dropping it ends the connection.
pub struct Line {
    cmd: mpsc::Sender<Value>,
    wake: Wake,
    scope: Arc<()>,
}

impl Line {
    /// Connects, and keeps trying. What comes is told as `Ev::Beside(no, ..)` after `pick`
    /// has taken out what nobody needs: here, so that it never waits for the window.
    pub fn open(
        no: u64,
        server: String,
        token: String,
        desktop: Tx,
        pick: impl FnMut(Ev) -> Option<Ev> + Send + 'static,
    ) -> Option<Line> {
        let (cmd, rx) = mpsc::channel();
        let (ring, wake) = Wake::pair().ok()?;
        let scope = Arc::new(());
        let alive = Arc::downgrade(&scope);
        let pick = Mutex::new(pick);
        let tx: Tx = Arc::new(move |ev| {
            if alive.strong_count() != 0 {
                if let Some(ev) = (pick.lock().unwrap())(ev) {
                    desktop(Ev::Beside(no, Box::new(ev)));
                }
            }
        });
        let started = spawn("beside", move || {
            let mut delay = 1;
            #[cfg(target_os = "android")]
            let Ok(mut network) = crate::os::Network::new() else {
                return;
            };
            let http = loop {
                #[cfg(target_os = "android")]
                if !network.wait(&wake, Instant::now(), false) {
                    return;
                }
                if wake.drain() {
                    return;
                }
                if let Ok(h) = Http::discover(&server) {
                    break h;
                }
                let until = Instant::now() + Duration::from_secs(delay);
                #[cfg(target_os = "android")]
                if !network.wait(&wake, until, false) {
                    return;
                }
                #[cfg(not(target_os = "android"))]
                while Instant::now() < until {
                    poll(&mut [wake.watch()], until.saturating_duration_since(Instant::now()));
                    if wake.drain() {
                        return;
                    }
                }
                delay = (delay * 2).min(300);
            };
            if wake.drain() {
                return;
            }
            http.set_token(&token);
            let url = http.gateway.clone();
            tx(Ev::Discovered(server, Ok(Box::new(http))));
            gateway(url, token, rx, wake, tx, Arc::new(Live { beside: true, ..Default::default() }));
        });
        started.then_some(Line { cmd, wake: ring, scope })
    }

    pub fn lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.scope)
    }

    pub fn send(&self, op: u8, d: Value) {
        let _ = self.cmd.send(json!({"op": op, "d": d}));
        self.wake.ring();
    }
}

impl Net {
    /// Workers keep only a weak reference. A queued event from a previous
    /// server must be discarded even if all the account and channel IDs match.
    pub fn opening(desktop: Tx) -> Net {
        let scope = Arc::new(());
        let alive = Arc::downgrade(&scope);
        let send = desktop.clone();
        let tx: Tx = Arc::new(move |ev| {
            if alive.strong_count() != 0 {
                send(Ev::From(alive.clone(), Box::new(ev)));
            }
        });
        let (api, post, img) = (mpsc::channel().0, mpsc::channel().0, mpsc::channel().0);
        Net {
            http: Arc::new(Http::empty()),
            api,
            post,
            img,
            gifs: mpsc::channel().0,
            cmd: None,
            #[cfg(target_os = "android")]
            probe: None,
            held: Default::default(),
            live: Default::default(),
            tx,
            desktop,
            scope,
        }
    }

    pub fn lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.scope)
    }

    pub fn probe(&mut self, server: String, startup: bool) {
        #[cfg(target_os = "android")]
        let wake = {
            let Ok((ring, wake)) = Wake::pair() else { return };
            self.probe = Some(ring);
            wake
        };
        let (tx, alive) = (self.tx.clone(), self.lifetime());
        spawn("discovery", move || {
            let mut delay = 1;
            #[cfg(target_os = "android")]
            let Ok(mut network) = crate::os::Network::new() else {
                return;
            };
            while alive.strong_count() != 0 {
                #[cfg(target_os = "android")]
                if startup && !network.wait(&wake, Instant::now(), false) {
                    return;
                }
                let result = Http::discover(&server).map(Box::new);
                if startup && matches!(&result, Err(e) if e == discovery::OFFLINE) {
                    tx(Ev::Offline(Some(discovery::OFFLINE.into())));
                    #[cfg(target_os = "android")]
                    if !network.wait(&wake, Instant::now() + Duration::from_secs(delay), false) {
                        return;
                    }
                    #[cfg(not(target_os = "android"))]
                    std::thread::sleep(Duration::from_secs(delay));
                    delay = (delay * 2).min(60);
                } else {
                    return tx(Ev::Discovered(server, result));
                }
            }
        });
    }

    pub fn discovered(&mut self, http: Http) {
        let server = http.origin.clone();
        spawn("prune", move || images::prune_disk(&server));
        self.workers(http);
    }

    #[cfg(test)]
    fn start(http: Http, tx: Tx) -> Net {
        let mut net = Self::opening(tx.clone());
        net.tx = tx;
        net.workers(http);
        net
    }

    pub(crate) fn workers(&mut self, mut http: Http) {
        let tx = self.tx.clone();
        http.expired = Some(tx.clone());
        let http = Arc::new(http);
        let (api, post) = (queue("api", &http, &tx), queue("post", &http, &tx));
        let (img, rx) = mpsc::channel::<ImageJob>();
        let rx = Arc::new(Mutex::new(rx));
        let failed = Arc::new(PreviewFailures::default());
        for _ in 0..3 {
            let (h, t, rx, failed) = (http.clone(), tx.clone(), rx.clone(), failed.clone());
            let alive = self.lifetime();
            spawn("image", move || loop {
                let next = rx.lock().unwrap().recv();
                let Ok(job) = next else { return };
                if matches!(&job, ImageJob::Preview(_, r) if r.strong_count() == 0) {
                    continue;
                }
                #[cfg(target_os = "android")]
                crate::os::wait_picture();
                if alive.strong_count() == 0 {
                    return;
                }
                match job {
                    ImageJob::Picture(req) => t(Ev::Image(req.key(), images::fetch(&h, &req))),
                    ImageJob::Preview(key, wanted) => {
                        if let Some(req) = wanted.upgrade().map(|r| PreviewReq::clone(&r)) {
                            let visible = || wanted.strong_count() != 0 && alive.strong_count() != 0;
                            let d = req.fetch(&h, &failed, visible);
                            if visible() {
                                t(Ev::Shrunk(key, wanted, d));
                            }
                        }
                    }
                }
            });
        }
        // Message GIFs can take as long as a normal download.
        let (gifs, rx) = mpsc::channel::<ImgReq>();
        let (h, alive) = (http.clone(), self.lifetime());
        spawn("message GIF", move || {
            let failed = PreviewFailures::default();
            let wanted = || alive.strong_count() != 0;
            while let Ok(req) = rx.recv() {
                #[cfg(target_os = "android")]
                crate::os::wait_picture();
                if !wanted() {
                    return;
                }
                let Some(preview) = req.gif_preview(&h) else { continue };
                let (d, retry) = preview.fetch_message(&h, &failed, wanted);
                tx(if retry { Ev::GifRetry(req.key(), d) } else { Ev::Image(req.key(), d) });
            }
        });
        (self.http, self.api, self.post, self.img, self.gifs) = (http, api, post, img, gifs);
    }

    fn scoped(&self, f: impl FnOnce(&Http) -> Option<Ev> + Send + 'static) -> Job {
        let s = self.http.session();
        Box::new(move |h| (h.session() == s).then(|| f(h)).flatten().filter(|_| h.session() == s))
    }

    pub fn job(&self, f: impl FnOnce(&Http) -> Option<Ev> + Send + 'static) {
        let _ = self.api.send(self.scoped(f));
    }
    /// Messages keep their order, but wait for nothing else. Fluxer may hold
    /// up another request, such as a reaction, for half a minute.
    pub fn post(&self, f: impl FnOnce(&Http) -> Option<Ev> + Send + 'static) {
        let _ = self.post.send(self.scoped(f));
    }
    /// A request whose result only matters when it fails.
    pub fn fire(&self, method: &'static str, path: String, body: Option<Value>) {
        self.job(move |h| h.call(method, &path, body).err().map(Ev::Failed));
    }
    /// Slow work that must not hold up the ordered API queue.
    pub fn side(&self, f: impl FnOnce(&Http) -> Option<Ev> + Send + 'static) {
        let (h, t, job) = (self.http.clone(), self.tx.clone(), self.scoped(f));
        spawn("side", move || {
            if let Some(e) = job(&h) {
                t(e);
            }
        });
    }
    /// Whether anybody is there to fetch it. Before the server is known nobody is.
    pub fn image(&self, r: ImgReq) -> bool {
        if r.is_gif() {
            self.gifs.send(r).is_ok()
        } else {
            self.img.send(ImageJob::Picture(r)).is_ok()
        }
    }

    pub fn preview(&self, key: u64, r: Weak<PreviewReq>) -> bool {
        self.img.send(ImageJob::Preview(key, r)).is_ok()
    }

    pub fn gateway(&self, op: u8, d: Value) {
        let v = json!({"op": op, "d": d});
        if op == VOICE {
            if let Some(held) = &mut *self.held.lock().unwrap() {
                return held.push(v);
            }
        }
        self.tell(v);
    }

    fn tell(&self, v: Value) {
        if let Some((tx, wake)) = &self.cmd {
            let _ = tx.send(v);
            wake.ring();
        }
    }

    /// Keeps back what is said about calls, in its order, until `let_go`.
    pub fn hold(&self) {
        self.held.lock().unwrap().get_or_insert_default();
    }

    pub fn let_go(&self) {
        let held = self.held.lock().unwrap().take();
        held.into_iter().flatten().for_each(|v| self.tell(v));
    }

    pub fn connect(&mut self, token: String) {
        self.http.set_token(&token);
        let (tx, rx) = mpsc::channel();
        let Ok((a, b)) = Wake::pair() else { return };
        self.cmd = Some((tx, a));
        let (url, ev, live) = (self.http.gateway.clone(), self.tx.clone(), self.live.clone());
        self.live.now.store(false, Relaxed);
        spawn("gateway", move || gateway(url, token, rx, b, ev, live));
    }

    /// Says whether what moderators watch is wanted. Nothing changes before `renew`
    /// or the next session.
    pub fn want_live(&self, on: bool) {
        self.live.wanted.store(on, Relaxed);
    }

    /// Whether that is wanted but this session was told to leave it out.
    pub fn deaf(&self) -> bool {
        self.live.wanted.load(Relaxed) && !self.live.now.load(Relaxed)
    }

    /// Begins a new session in place of the one there is.
    pub fn renew(&mut self) {
        let token = self.http.token();
        if self.cmd.is_some() && !token.is_empty() {
            self.connect(token);
        }
    }

    pub fn disconnected(&mut self) {
        self.cmd = None;
        self.http.leave();
    }

    /// Leaves the gateway and ends the session.
    pub fn sign_out(&mut self) {
        self.cmd = None;
        let token = self.http.take_token();
        self.side(move |h| {
            images::forget(&h.origin);
            let done = h.sign_out(token);
            // Some may have been on their way.
            images::forget(&h.origin);
            Some(Ev::SignedOut(done))
        });
    }

    pub fn login(&self) {
        let (h, t) = (self.http.clone(), self.tx.clone());
        let alive = self.lifetime();
        spawn("login", move || {
            if let Err(e) = login(&h, &t, alive) {
                t(Ev::LoginFailed(h.login_error(&e)));
            }
        });
    }
}

fn login(h: &Http, tx: &Tx, alive: std::sync::Weak<()>) -> Res<()> {
    #[derive(serde::Deserialize)]
    struct Start {
        code: String,
        poll_secret: String,
    }
    #[derive(serde::Deserialize)]
    struct Poll {
        status: String,
        token: Option<String>,
    }
    let invalid = "This server couldn't issue a sign-in code.";
    let s: Start =
        serde_json::from_slice(&h.call("POST", "/auth/handoff/initiate", Some(json!({})))?).map_err(|_| invalid)?;
    if s.code.is_empty() || s.code.len() > 64 || s.poll_secret.is_empty() {
        return Err(invalid.into());
    }
    let url = format!("{}/login?handoff=1&code={}", h.web, enc(&s.code));
    tx(Ev::LoginCode { code: s.code.clone(), url });
    let session = h.session();
    for _ in 0..100 {
        std::thread::sleep(Duration::from_secs(3));
        if alive.strong_count() == 0 || h.session() != session {
            return Ok(());
        }
        let body = json!({"poll_secret": s.poll_secret});
        let p: Poll =
            serde_json::from_slice(&h.call("POST", &format!("/auth/handoff/{}/status", enc(&s.code)), Some(body))?)
                .map_err(|_| "The server didn't confirm sign-in.")?;
        match (p.status.as_str(), p.token) {
            ("pending", _) => {}
            ("completed", Some(t)) if !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic()) => {
                tx(Ev::LoggedIn(t));
                return Ok(());
            }
            ("denied", _) => return Err("Sign-in declined. Sign in again for a new code.".into()),
            ("expired", _) => break,
            _ => return Err("Sign-in failed. Try signing in again.".into()),
        }
    }
    Err("Code expired. Sign in again for a new code.".into())
}

#[derive(serde::Deserialize)]
struct Frame<'a> {
    op: u8,
    s: Option<u64>,
    #[serde(borrow)]
    t: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow)]
    d: Option<&'a RawValue>,
}

enum End {
    Retry(String),
    Fatal,
    Incompatible,
    Limited,
    /// Nobody wants this connection any more.
    Left,
}

impl End {
    fn says(&self) -> &str {
        match self {
            End::Retry(why) => why,
            End::Fatal => "signed out",
            End::Incompatible => "this version is too old",
            End::Limited => "rate limited",
            End::Left => "left",
        }
    }
}

#[derive(Default)]
struct Session {
    lost: Option<SystemTime>,
    id: String,
    seq: Option<u64>,
    me: Id,
    /// Whether it tells what moderators watch.
    live: Arc<Live>,
}

fn gateway(url: String, token: String, rx: mpsc::Receiver<Value>, wake: Wake, tx: Tx, live: Arc<Live>) {
    let mut ses = Session::default();
    let mut delay = 1;
    #[cfg(target_os = "android")]
    let Ok(mut network) = crate::os::Network::new() else {
        return;
    };
    while !wake.drain() {
        #[cfg(target_os = "android")]
        if !network.wait(&wake, Instant::now(), false) {
            return;
        }
        let began = Instant::now();
        let end = run_gateway(
            &url,
            &token,
            &rx,
            &wake,
            &tx,
            &mut ses,
            &live,
            #[cfg(target_os = "android")]
            &mut network,
        );
        if wake.drain() {
            return;
        }
        trace::note(|| format!("gateway: {} after {} s", end.says(), began.elapsed().as_secs()));
        #[cfg(target_os = "android")]
        let limited = matches!(end, End::Limited);
        match end {
            End::Left => return,
            End::Fatal => {
                tx(Ev::LoggedOut);
                return;
            }
            End::Incompatible => {
                tx(Ev::Incompatible);
                return;
            }
            End::Limited => {
                delay = 60;
                tx(Ev::Offline(Some("rate limited".into())));
            }
            End::Retry(why) => {
                if began.elapsed() > Duration::from_secs(60) {
                    delay = 1;
                }
                tx(Ev::Offline(Some(why)));
            }
        }
        ses.lost.get_or_insert_with(SystemTime::now);
        // Something to send rings as well, and isn't a reason to try sooner.
        let until = Instant::now() + Duration::from_secs(delay);
        #[cfg(target_os = "android")]
        if !network.wait(&wake, until, limited) {
            return;
        }
        #[cfg(not(target_os = "android"))]
        while Instant::now() < until {
            poll(&mut [wake.watch()], until.saturating_duration_since(Instant::now()));
            if wake.drain() {
                return;
            }
        }
        delay = (delay * 2).min(60);
    }
}

pub type Sock = WebSocket<MaybeTlsStream<TcpStream>>;

/// Opens a web socket.
pub fn dial(url: &str) -> Res<Sock> {
    dial_with(url, |_| Ok(()))
}

/// A call can keep a handle to interrupt the blocking TLS and WebSocket handshakes.
pub(crate) fn dial_with(url: &str, connected: impl FnOnce(&TcpStream) -> Res<()>) -> Res<Sock> {
    let uri: tungstenite::http::Uri = url.parse().map_err(|_| "bad address".to_string())?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("ws") { 80 } else { 443 });
    let host = uri.host().unwrap_or_default().to_string();
    use std::net::ToSocketAddrs;
    let mut err = "address not found".to_string();
    for a in (host.trim_matches(['[', ']']), port).to_socket_addrs().map_err(|e| e.to_string())? {
        match TcpStream::connect_timeout(&a, Duration::from_secs(8)) {
            Ok(s) => {
                connected(&s)?;
                let _ = s.set_nodelay(true);
                let _ = s.set_read_timeout(Some(Duration::from_secs(15)));
                // With many servers, READY may be longer than the usual 16 MB.
                let most = WebSocketConfig::default().max_frame_size(Some(64 << 20));
                let (ws, _) =
                    tungstenite::client_tls_with_config(url, s, Some(most), None).map_err(|e| e.to_string())?;
                return Ok(ws);
            }
            Err(e) => err = e.to_string(),
        }
    }
    Err(err)
}

/// Makes a web socket never wait, and gives what to poll instead.
pub fn nonblocking(ws: &Sock) -> Option<crate::os::Fd> {
    let tcp = match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::Rustls(s) => &s.sock,
        _ => return None,
    };
    tcp.set_nonblocking(true).ok()?;
    Some(crate::os::raw(tcp))
}

const HEARTBEAT_GRACE: Duration = Duration::from_secs(12);

fn run_gateway(
    url: &str,
    token: &str,
    rx: &mpsc::Receiver<Value>,
    wake: &Wake,
    tx: &Tx,
    ses: &mut Session,
    live: &Arc<Live>,
    #[cfg(target_os = "android")] network: &mut crate::os::Network,
) -> End {
    // A reverse proxy can serve /gateway and /gateway/ differently.
    let sep = if url.contains('?') {
        "&"
    } else if url.split_once("://").is_some_and(|(_, rest)| rest.contains('/')) {
        "?"
    } else {
        "/?"
    };
    let mut ws = match dial(&format!("{url}{sep}v=1&encoding=json")) {
        Ok(w) => w,
        Err(e) => {
            trace::note(|| format!("gateway: can't connect ({})", trace::why(&e)));
            return End::Retry("connection failed".into());
        }
    };
    if wake.drain() {
        return End::Left;
    }
    let Some(fd) = nonblocking(&ws) else { return End::Retry("unsupported stream".into()) };
    let mut every = Duration::from_secs(15);
    let mut hello_due = true;
    let mut beat = Instant::now() + every;
    let mut unacked: Option<Instant> = None;
    let mut ready = false;
    let mut budget = recovery::Budget::default();
    loop {
        loop {
            match ws.read() {
                Ok(Ws::Text(t)) => {
                    let Ok(f) = serde_json::from_str::<Frame>(t.as_str()) else {
                        return End::Retry("incomplete update".into());
                    };
                    match f.op {
                        10 => {
                            #[derive(serde::Deserialize)]
                            struct Hello {
                                heartbeat_interval: u64,
                            }
                            let Some(h) = f.d.and_then(|d| serde_json::from_str::<Hello>(d.get()).ok()) else {
                                return End::Retry("bad greeting".into());
                            };
                            if !hello_due {
                                return End::Retry("unexpected greeting".into());
                            }
                            hello_due = false;
                            if ses.expired(SystemTime::now()) {
                                *ses = Session::default();
                            }
                            every = Duration::from_millis(h.heartbeat_interval.clamp(1000, 300_000));
                            #[cfg(target_os = "android")]
                            {
                                network.heartbeat = every;
                            }
                            beat = Instant::now() + every;
                            let hello = if ses.id.is_empty() {
                                ses.begin(token, live)
                            } else {
                                json!({"op": 6, "d": {"token": token, "session_id": ses.id, "seq": ses.seq}})
                            };
                            let _ = ws.send(Ws::text(hello.to_string()));
                        }
                        11 => unacked = None,
                        12 => {
                            #[derive(serde::Deserialize)]
                            struct Refusal {
                                code: String,
                            }
                            if let Some(r) = f.d.and_then(|d| serde_json::from_str::<Refusal>(d.get()).ok()) {
                                tx(Ev::Refused(r.code));
                            }
                        }
                        1 => beat = Instant::now(),
                        7 => return End::Retry("reconnecting".into()),
                        9 => {
                            if ses.id.is_empty() {
                                return End::Retry("session unavailable".into());
                            }
                            if ready {
                                tx(Ev::Offline(Some("reconnecting".into())));
                            }
                            ready = false;
                            *ses = Session::default();
                            let _ = ws.send(Ws::text(ses.begin(token, live).to_string()));
                        }
                        0 => {
                            if let Err(end) = ses.event(f, &mut ready, tx) {
                                return end;
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Ws::Close(c)) => {
                    let code = c.as_ref().map_or(0, |c| u16::from(c.code));
                    trace::note(|| format!("gateway: closed with {code}"));
                    return ses.close(code);
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    trace::note(|| format!("gateway: can't read ({})", trace::why(&e.to_string())));
                    return End::Retry("connection lost".into());
                }
            }
        }
        let mut more = None;
        if ready {
            loop {
                let now = Instant::now();
                if let Some(at) = budget.wait(now) {
                    more = Some(at);
                    break;
                }
                let Ok(v) = rx.try_recv() else { break };
                let _ = ws.send(Ws::text(v.to_string()));
                budget.sent(now);
            }
        }
        let now = Instant::now();
        if unacked.is_some_and(|t| now > t + HEARTBEAT_GRACE) {
            return End::Retry("connection lost".into());
        }
        if now >= beat {
            if hello_due {
                return End::Retry("no reply".into());
            }
            let _ = ws.send(Ws::text(json!({"op": 1, "d": ses.seq}).to_string()));
            unacked.get_or_insert(now);
            beat = now + every;
        }
        let blocked = match ws.flush() {
            Ok(()) => false,
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(_) => return End::Retry("connection lost".into()),
        };
        let mut until = more.map_or(beat, |at| at.min(beat));
        if let Some(t) = unacked {
            until = until.min(t + HEARTBEAT_GRACE);
        }
        let before = SystemTime::now();
        poll(
            &mut [
                watch(fd, blocked),
                wake.watch(),
                #[cfg(target_os = "android")]
                network.watch(),
            ],
            until.saturating_duration_since(Instant::now()),
        );
        #[cfg(target_os = "android")]
        if network.changed() {
            let _ = ws.close(None);
            return End::Retry("network changed".into());
        }
        if wake.drain() {
            // Such as that a call was left.
            while let Some(v) = rx.try_recv().ok().filter(|_| ready) {
                let _ = ws.send(Ws::text(v.to_string()));
            }
            return End::Left;
        }
        // On Linux the monotonic clock stops while the laptop sleeps.
        if before.elapsed().is_ok_and(|d| d > every + Duration::from_secs(60)) {
            *ses = Session::default();
            return End::Retry("reconnecting".into());
        }
    }
}

/// What moderators watch. The mod view is the only thing that shows it.
const WATCHED: [&str; 4] = ["GUILD_AUDIT_LOG_ENTRY_CREATE", "GUILD_MEMBER_ADD", "GUILD_BAN_ADD", "GUILD_BAN_REMOVE"];

impl Session {
    /// What starts a new session, with what is wanted from it now.
    fn begin(&mut self, token: &str, live: &Arc<Live>) -> Value {
        let on = live.wanted.load(Relaxed);
        live.now.store(on, Relaxed);
        self.live = live.clone();
        identify(token, on, live.beside)
    }

    /// Whether what moderators watch is told and wanted.
    fn watched(&self) -> bool {
        self.live.now.load(Relaxed) && self.live.wanted.load(Relaxed)
    }
}

fn identify(token: &str, live: bool, beside: bool) -> Value {
    // Things this client doesn't show, so they never cross the network.
    let mut ignored = vec![
        "FAVORITE_MEME_CREATE",
        "FAVORITE_MEME_UPDATE",
        "FAVORITE_MEME_DELETE",
        "INVITE_CREATE",
        "INVITE_DELETE",
        "WEBHOOKS_UPDATE",
        "CHANNEL_PINS_UPDATE",
        "SESSIONS_REPLACE",
    ];
    if !live {
        ignored.extend(WATCHED);
    }
    if beside {
        ignored.extend(crate::beside::UNUSED);
    }
    json!({"op": 2, "d": {
        "token": token,
        "properties": {"os": crate::os::NAME, "browser": "nyxr", "device": "desktop", "e2ee_capable": true},
        // Threads, and the Favorites collection. Not merged reactions (1 << 1): one that a bot
        // takes away at once would then never be mentioned, and stay on show here.
        "flags": 1 << 2 | 1 << 4 | 1 << 5,
        "ignored_events": ignored,
    }})
}

/// What to say about an event nyxr can't read. The error itself quotes what was in
/// there, which may be private.
pub fn skipped(name: &str, e: &serde_json::Error) -> String {
    format!("nyxr: skipped an event: {name}, line {} column {}", e.line(), e.column())
}

/// Says so, also in a report about a problem.
pub fn skip(name: &str, e: &serde_json::Error) {
    eprintln!("{}", skipped(name, e));
    trace::note(|| format!("skipped an event: {}, line {} column {}", trace::name(name), e.line(), e.column()));
}

fn dispatch(name: &str, d: &str, tx: &Tx, ses: &mut Session) {
    if matches!(name, "FAVORITE_ITEM_CREATE" | "FAVORITE_ITEM_UPDATE" | "FAVORITE_ITEM_DELETE") {
        if let Some(ev) = crate::bookmarks::event(name, d) {
            tx(ev);
            return;
        }
    }
    let d = (name, d);
    fn p<T: DeserializeOwned>((name, d): (&str, &str)) -> Option<T> {
        match serde_json::from_str(d) {
            Ok(v) => Some(v),
            Err(e) => {
                skip(name, &e);
                None
            }
        }
    }
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct Mix {
        #[serde(deserialize_with = "oid")]
        id: Id,
        #[serde(deserialize_with = "ids")]
        ids: Vec<Id>,
        #[serde(deserialize_with = "oid")]
        channel_id: Id,
        #[serde(deserialize_with = "oid")]
        message_id: Id,
        #[serde(deserialize_with = "oid")]
        guild_id: Id,
        #[serde(deserialize_with = "oid")]
        user_id: Id,
        #[serde(deserialize_with = "oid")]
        owner_id: Id,
        #[serde(deserialize_with = "oid")]
        role_id: Id,
        unavailable: bool,
        emoji: Emoji,
        emojis: Vec<Emoji>,
        stickers: Vec<crate::stickers::GuildSticker>,
        role: Role,
        roles: Vec<Role>,
        members: Vec<Member>,
        #[serde(deserialize_with = "nul")]
        nonce: String,
        #[serde(deserialize_with = "nul")]
        member: Option<Box<Member>>,
        channels: Value,
        #[serde(deserialize_with = "nul")]
        voice_states: Vec<VoiceState>,
        #[serde(deserialize_with = "nul")]
        stage_counts: Vec<crate::stage::Count>,
        reactions: Vec<ReactionEv>,
        properties: Option<GuildProps>,
        name: Option<String>,
        icon: Option<String>,
        banner: Option<Box<str>>,
        default_message_notifications: Option<i32>,
        nsfw: Option<bool>,
        features: Option<Vec<String>>,
        mfa_level: Option<u8>,
        #[serde(deserialize_with = "oid")]
        content_warning_level: u64,
    }
    let ev = match name {
        // Once the mod view is closed they still come until the session ends.
        n if WATCHED.contains(&n) => match if ses.watched() { crate::modview::News::event(n, d.1) } else { Ok(None) } {
            Ok(news) => news.map(Ev::Watched),
            Err(e) => {
                skip(n, &e);
                None
            }
        },
        "READY" => p::<Ready>(d).filter(|r| r.user.id != 0 && !r.session_id.is_empty()).map(|mut r| {
            trace::note(|| "gateway: ready".into());
            r.own = own(d.1);
            r.traits = std::mem::take(&mut r.own.traits);
            ses.id = r.session_id.clone();
            ses.me = r.user.id;
            Ev::Ready(Box::new(r))
        }),
        "RESUMED" => {
            trace::note(|| "gateway: resumed".into());
            Some(Ev::Resumed)
        }
        "MESSAGE_CREATE" => p(d).map(|m| Ev::Create(Box::new(m))),
        "MESSAGE_UPDATE" => p(d).map(|m| Ev::Update(Box::new(m))),
        "MESSAGE_REACTION_ADD" => p(d).map(|ev| Ev::Reaction { ev, add: true }),
        "MESSAGE_REACTION_REMOVE" => p(d).map(|ev| Ev::Reaction { ev, add: false }),
        "GUILD_MEMBER_LIST_UPDATE" => p(d).map(|m| Ev::MemberList(Box::new(m))),
        "GUILD_COUNTS_UPDATE" => p::<crate::counts::Counts>(d).map(|c| Ev::Counts(c.counts)),
        "MESSAGE_ACK" => p(d).map(Ev::Ack),
        "RECENT_MENTION_DELETE" => p::<Mix>(d).map(|x| Ev::MentionGone(x.message_id)),
        "CHANNEL_RECIPIENT_ADD" => p(d).map(|x| Ev::Groups(crate::group::Reply::Joined(x))),
        "CHANNEL_RECIPIENT_REMOVE" => p(d).map(|x| Ev::Groups(crate::group::Reply::Left(x))),
        n if n.starts_with("MESSAGE_POLL_") => crate::polls::News::event(n, d.1).map(Ev::Poll),
        "VOICE_STATE_UPDATE" => p(d).map(|v| Ev::VoiceState(Box::new(v))),
        "VOICE_SERVER_UPDATE" => p(d).map(|w| Ev::Way(Box::new(w))),
        "CALL_CREATE" | "CALL_UPDATE" => p(d).map(|c| Ev::Call(Box::new(c), false)),
        "CALL_DELETE" => p(d).map(|c| Ev::Call(Box::new(c), true)),
        "STAGE_INSTANCE_CREATE" | "STAGE_INSTANCE_UPDATE" => p(d).map(|l| Ev::Stage(StageEv::Live(l, true))),
        "STAGE_INSTANCE_DELETE" => p(d).map(|l| Ev::Stage(StageEv::Live(l, false))),
        "STAGE_COUNTS_UPDATE" => p(d).map(|c| Ev::Stage(StageEv::Counts(vec![c]))),
        "STAGE_AUDIENCE_LIST_UPDATE" => p(d).map(|u| Ev::Stage(StageEv::Audience(u))),
        "STAGE_VOICE_STATES_SYNC" => p(d).map(|v| Ev::Stage(StageEv::People(v))),
        "VOICE_JOIN_QUEUED" => p(d).map(|q| Ev::Stage(StageEv::Queued(q))),
        "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" => {
            p(d).map(|c| Ev::ChannelUp(Box::new(c)))
        }
        "GUILD_CREATE" | "GUILD_SYNC" => p(d).map(|g| Ev::GuildUp(Box::new(g))),
        "THREAD_LIST_SYNC" => p(d).map(|t| Ev::ThreadSync(Box::new(t))),
        "THREAD_MEMBER_LIST_UPDATE" => p(d).map(|t| Ev::ThreadPeople(Box::new(t))),
        "THREAD_MEMBER_UPDATE" => p::<Joined>(d).map(|j| Ev::Joined(j.id, Some(j.member))),
        "THREAD_MEMBERS_UPDATE" => {
            #[derive(serde::Deserialize)]
            struct Change {
                #[serde(deserialize_with = "id")]
                id: Id,
                #[serde(default)]
                added_members: Vec<Added>,
                #[serde(default, deserialize_with = "ids")]
                removed_member_ids: Vec<Id>,
            }
            #[derive(serde::Deserialize)]
            struct Added {
                #[serde(default, deserialize_with = "oid")]
                user_id: Id,
                #[serde(flatten)]
                member: ThreadMember,
            }
            p::<Change>(d).and_then(|c| {
                let mine = c.added_members.iter().find(|a| a.user_id == ses.me).map(|a| a.member);
                (mine.is_some() || c.removed_member_ids.contains(&ses.me)).then_some(Ev::Joined(c.id, mine))
            })
        }
        "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => p::<Relationship>(d).map(|r| Ev::Bond(r.id, Some(r))),
        "RELATIONSHIP_REMOVE" => p::<Relationship>(d).map(|r| Ev::Bond(r.id, None)),
        "PRESENCE_UPDATE" => p(d).map(|h| Ev::Here(Box::new(h))),
        "USER_UPDATE" => {
            // Servers that leave this out haven't changed it.
            if let Some(own) = serde_json::from_str::<crate::notices::Own>(d.1).ok().filter(|o| o.mfa_enabled.is_some())
            {
                tx(Ev::Own(Box::new(own)));
            }
            p(d).map(|u| Ev::UserUp(Box::new(u)))
        }
        "USER_PINNED_DMS_UPDATE" => p(d).map(Ev::PinnedDms),
        "USER_NOTE_UPDATE" => p(d).map(Ev::Note),
        "USER_SETTINGS_UPDATE" => p(d).map(|s| Ev::Settings(Box::new(s))),
        "USER_GUILD_SETTINGS_UPDATE" => p(d).map(|s| Ev::GuildSettings(Box::new(s))),
        "FAVORITE_ITEM_CREATE" | "FAVORITE_ITEM_UPDATE" => {
            #[derive(serde::Deserialize)]
            struct New {
                item: Box<Favorite>,
            }
            p::<New>(d).map(|n| {
                if d.0 == "FAVORITE_ITEM_CREATE" {
                    Ev::FavNew(n.item)
                } else {
                    Ev::FavUpdated(vec![*n.item])
                }
            })
        }
        "FAVORITE_ITEMS_UPDATE" => {
            #[derive(serde::Deserialize)]
            struct Updated {
                items: Vec<Favorite>,
            }
            p::<Updated>(d).map(|u| Ev::FavUpdated(u.items))
        }
        "FAVORITE_ITEM_DELETE" => {
            #[derive(serde::Deserialize)]
            struct Gone {
                #[serde(default, deserialize_with = "ids")]
                item_ids: Vec<Id>,
            }
            p::<Gone>(d).map(|g| Ev::FavGone(g.item_ids))
        }
        "GUILD_MEMBER_REMOVE" => {
            #[derive(serde::Deserialize)]
            struct Left {
                #[serde(deserialize_with = "id")]
                guild_id: Id,
                user: User,
            }
            p::<Left>(d).map(|x| {
                if x.user.id == ses.me {
                    return Ev::GuildDel(x.guild_id);
                }
                if ses.watched() {
                    tx(Ev::Watched(crate::modview::News::Went(x.guild_id, x.user.id)));
                }
                Ev::MemberLeft(x.guild_id, x.user.id)
            })
        }
        "GUILD_MEMBER_UPDATE" => {
            // Its roles are IDs, unlike the ones `Mix` expects.
            #[derive(serde::Deserialize)]
            struct Where {
                #[serde(deserialize_with = "id")]
                guild_id: Id,
            }
            p::<Member>(d)
                .and_then(|m| p::<Where>(d).map(|x| Ev::Members { guild: x.guild_id, members: vec![m], nonce: 0 }))
        }
        "MESSAGE_DELETE"
        | "MESSAGE_DELETE_BULK"
        | "MESSAGE_REACTION_ADD_MANY"
        | "MESSAGE_REACTION_REMOVE_ALL"
        | "MESSAGE_REACTION_REMOVE_EMOJI"
        | "TYPING_START"
        | "CHANNEL_DELETE"
        | "THREAD_DELETE"
        | "CHANNEL_UPDATE_BULK"
        | "GUILD_DELETE"
        | "GUILD_UPDATE"
        | "GUILD_ROLE_CREATE"
        | "GUILD_ROLE_UPDATE"
        | "GUILD_ROLE_UPDATE_BULK"
        | "GUILD_ROLE_DELETE"
        | "GUILD_EMOJIS_UPDATE"
        | "GUILD_STICKERS_UPDATE"
        | "GUILD_MEMBERS_CHUNK"
        | "PASSIVE_UPDATES" => {
            let Some(x) = p::<Mix>(d) else { return };
            match name {
                "MESSAGE_DELETE" => Some(Ev::Delete { channel: x.channel_id, ids: vec![x.id.max(x.message_id)] }),
                "MESSAGE_DELETE_BULK" => Some(Ev::Delete { channel: x.channel_id, ids: x.ids }),
                "MESSAGE_REACTION_ADD_MANY" => {
                    for mut ev in x.reactions {
                        ev.channel_id = x.channel_id;
                        ev.message_id = x.message_id;
                        tx(Ev::Reaction { ev, add: true });
                    }
                    None
                }
                "MESSAGE_REACTION_REMOVE_ALL" => {
                    Some(Ev::ReactionsCleared { channel: x.channel_id, message: x.message_id, emoji: None })
                }
                "MESSAGE_REACTION_REMOVE_EMOJI" => {
                    Some(Ev::ReactionsCleared { channel: x.channel_id, message: x.message_id, emoji: Some(x.emoji) })
                }
                "TYPING_START" => {
                    Some(Ev::Typing { channel: x.channel_id, guild: x.guild_id, user: x.user_id, member: x.member })
                }
                "CHANNEL_DELETE" | "THREAD_DELETE" => Some(Ev::ChannelDel(x.id)),
                "CHANNEL_UPDATE_BULK" => {
                    for c in serde_json::from_value::<Vec<Channel>>(x.channels).unwrap_or_default() {
                        tx(Ev::ChannelUp(Box::new(c)));
                    }
                    None
                }
                // An outage keeps the guild in the list; leaving it does not.
                "GUILD_DELETE" => (!x.unavailable).then_some(Ev::GuildDel(x.id)),
                "GUILD_UPDATE" => {
                    let props = x.properties.or(x.name.map(|name| GuildProps {
                        name,
                        icon: x.icon.unwrap_or_default(),
                        banner: x.banner,
                        owner_id: x.owner_id,
                        default_message_notifications: x.default_message_notifications,
                        nsfw: x.nsfw,
                        content_warning_level: x.content_warning_level,
                        features: x.features,
                        mfa_level: x.mfa_level,
                    }));
                    props.map(|props| Ev::GuildProps { id: x.id, props })
                }
                "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => Some(Ev::RoleUp { guild: x.guild_id, role: x.role }),
                "GUILD_ROLE_UPDATE_BULK" => {
                    for role in x.roles {
                        tx(Ev::RoleUp { guild: x.guild_id, role });
                    }
                    None
                }
                "GUILD_ROLE_DELETE" => Some(Ev::RoleDel { guild: x.guild_id, role: x.role_id }),
                "GUILD_EMOJIS_UPDATE" => Some(Ev::Emojis { guild: x.guild_id, emojis: x.emojis }),
                "GUILD_STICKERS_UPDATE" => Some(Ev::Stickers { guild: x.guild_id, stickers: x.stickers }),
                "GUILD_MEMBERS_CHUNK" => {
                    Some(Ev::Members { guild: x.guild_id, members: x.members, nonce: x.nonce.parse().unwrap_or(0) })
                }
                _ => {
                    if !x.stage_counts.is_empty() {
                        tx(Ev::Stage(StageEv::Counts(x.stage_counts)));
                    }
                    for v in x.voice_states {
                        tx(Ev::VoiceState(Box::new(VoiceState { guild_id: x.guild_id, ..v })));
                    }
                    x.channels.as_object().map(|m| Ev::Passive {
                        channels: m
                            .iter()
                            .filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.parse().ok()?)))
                            .collect(),
                    })
                }
            }
        }
        _ => {
            trace::note(|| format!("unknown event {}", trace::name(name)));
            None
        }
    };
    if let Some(e) = ev {
        tx(e);
    }
}

/// The network for tests: requests go to `api`, and what would go to the
/// gateway comes out at the end.
#[cfg(test)]
pub fn fake(api: String) -> (Net, mpsc::Receiver<Ev>, mpsc::Receiver<Value>) {
    let http = Http { api, invite: "https://fluxer.example".into(), ..Http::empty() };
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let tx: Tx = Arc::new(move |e| drop(tx.lock().unwrap().send(e)));
    let mut net = Net::start(http, tx);
    let (cmd, sent) = mpsc::channel();
    net.cmd = Some((cmd, Wake::pair().unwrap().0));
    (net, rx, sent)
}

/// Text for a header, where only plain characters may stand.
fn encoded(s: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b" -_.,!?/:".contains(&b);
    s.trim().bytes().map(|b| if plain(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_current_session_can_be_revoked_once() {
        let (net, rx, _) = fake(String::new());
        net.http.set_token("current");
        net.http.rejected("old");
        assert!(rx.try_recv().is_err());
        net.http.rejected("current");
        net.http.rejected("current");
        assert!(matches!(rx.try_recv(), Ok(Ev::LoggedOut)));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn reasons_fit_into_a_header() {
        assert_eq!(encoded(" Spam, again: 100% \n"), "Spam, again: 100%25");
        assert_eq!(encoded("a\r\nb é"), "a%0D%0Ab %C3%A9");
    }

    #[test]
    fn public_media_can_move_without_acquiring_the_session() {
        use std::io::{BufRead, BufReader, Write};
        let entry = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", entry.local_addr().unwrap());
        let http = Http { agent: agent(&host), api: format!("{host}/api"), ..Http::empty() };
        http.set_token("bound");
        let file = "/api/v1/channels/1/attachments/2/a.txt";
        let join = std::thread::spawn(move || {
            // The fourth response is an API path reached from a public URL.
            // Only a direct request to that path may use the session.
            for (path, redirect, auth) in [
                ("/start", "next", false),
                ("/next", "/last", false),
                ("/last", file, false),
                (file, "", false),
                (file, "/forbidden", true),
                ("/preview", "/forbidden", false),
                ("/loop", "/loop", false),
                ("/loop", "/loop", false),
                ("/loop", "/loop", false),
                ("/loop", "/forbidden", false),
                ("/done", "", false),
            ] {
                let (mut client, _) = entry.accept().unwrap();
                let mut lines = BufReader::new(&client).lines().map_while(Result::ok);
                assert_eq!(lines.next().unwrap(), format!("GET {path} HTTP/1.1"));
                let mut authorized = false;
                for line in lines.take_while(|line| !line.is_empty()) {
                    authorized |= line.to_ascii_lowercase().starts_with("authorization:");
                }
                assert_eq!(authorized, auth);
                if redirect.is_empty() {
                    write!(client, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
                } else {
                    write!(
                        client,
                        "HTTP/1.1 302 Found\r\nLocation: {redirect}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                }
            }
        });
        assert_eq!(http.media_bytes(&format!("{host}/start")).unwrap(), b"ok");
        assert!(http.media_bytes(&format!("{host}{file}")).is_err());
        assert!(http.text_request(&format!("{host}/preview")).is_err());
        assert!(http.download(&format!("{host}/loop"), &mut Vec::new()).is_err());
        assert_eq!(http.media_bytes(&format!("{host}/done")).unwrap(), b"ok");
        join.join().unwrap();
        let secure = "https://media.example.org/path/image";
        assert!(media_location(secure, "http://127.0.0.1/a").is_none());
        assert_eq!(media_location(secure, "//cdn.example.org/a").as_deref(), Some("https://cdn.example.org/a"));
        assert!(!crate::instance::transfer(&http.api, "http://127.0.0.1:1/a"));
    }

    #[test]
    fn files_with_any_name_can_be_fetched() {
        use std::io::{Read, Write};
        assert_eq!(escaped("https://m/a/Ж é.png?ex=1&hm=a%2Fb"), "https://m/a/%D0%96%20%C3%A9.png?ex=1&hm=a%2Fb");
        assert_eq!(escaped("https://m/a/\u{1f600}\"<`{}>\r\n"), "https://m/a/%F0%9F%98%80%22%3C%60%7B%7D%3E%0D%0A");
        let plain = "https://m/a/b_(1)~[2]|'+,;@!$*.png?ex=1&format=webp&width=420";
        assert_eq!(escaped(plain), plain);

        // Like Fluxer, this only answers to addresses of plain characters.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let line = buf[..n].split(|b| *b == b'\r').next().unwrap_or_default().to_vec();
                let status = if line.is_ascii() { "200 OK" } else { "400 Bad Request" };
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                let request = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let _ = tx.send((String::from_utf8_lossy(&line).into_owned(), request.contains("authorization:")));
            }
        });
        let http = Http { api: format!("{host}/api"), ..Http::empty() };
        http.set_token("secret");
        let sent = "/v1/channels/1/attachments/2/%D0%A1%D0%BD%D0%B8%D0%BC%D0%BE%D0%BA.png?ex=1 HTTP/1.1";
        let mut file = vec![];
        // The session still goes to the API and nowhere else.
        for (at, own) in [("", false), ("/api", true)] {
            let url = format!("{host}{at}/v1/channels/1/attachments/2/Снимок.png?ex=1");
            assert_eq!(http.media_bytes(&url).as_deref(), Ok(&b"ok"[..]));
            assert_eq!(http.media_request(&url, Some((0, 1))).map(|r| r.status().as_u16()), Ok(200));
            http.download(&url, &mut file).unwrap();
            for _ in 0..3 {
                assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok((format!("GET {at}{sent}"), own)));
            }
        }
        assert_eq!(file, b"okok");
    }

    /// Longer than the 16 MB the library takes by default.
    #[test]
    fn a_very_long_ready_arrives() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
            let _ = ws.send(Ws::text("x".repeat(17 << 20)));
            let _ = ws.read();
        });
        assert_eq!(dial(&url).unwrap().read().unwrap().len(), 17 << 20);
    }

    #[test]
    fn member_removals_distinguish_our_own_departure() {
        let (send, events) = mpsc::channel();
        let tx: Tx = Arc::new(move |e| send.send(e).unwrap());
        let mut session = Session { me: 1, ..Default::default() };
        for user in [2, 1] {
            let payload = json!({"guild_id":"10","user":{"id":user.to_string()}});
            dispatch("GUILD_MEMBER_REMOVE", &payload.to_string(), &tx, &mut session);
        }
        assert!(matches!(events.try_recv(), Ok(Ev::MemberLeft(10, 2))));
        assert!(matches!(events.try_recv(), Ok(Ev::GuildDel(10))));
    }

    #[test]
    fn reactions_are_not_merged() {
        // Fluxer says nothing of a merged one that is taken away within 650 ms.
        assert_eq!(identify("t", false, false)["d"]["flags"].as_u64().unwrap() & 1 << 1, 0);
    }

    /// What is ignored never comes, so nothing may wait for it.
    #[test]
    fn nothing_that_is_used_is_ignored() {
        let v = identify("t", false, false);
        let ignored: Vec<&str> =
            v["d"]["ignored_events"].as_array().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
        let d = r#"{"id": "5", "user": {"id": "5"}, "status": "idle"}"#;
        let told = |name: &str| {
            let (tx, rx) = mpsc::channel();
            let tx: Tx = {
                let tx = Mutex::new(tx);
                Arc::new(move |e| drop(tx.lock().unwrap().send(e)))
            };
            dispatch(name, d, &tx, &mut Session { me: 1, ..Default::default() });
            rx.try_recv().is_ok()
        };
        assert!(told("PRESENCE_UPDATE") && told("USER_UPDATE"));
        for name in ignored {
            assert!(!told(name), "{name}");
        }
    }

    #[test]
    fn what_moderators_watch_only_comes_when_it_is_wanted() {
        let live = Arc::new(Live::default());
        let mut ses = Session { me: 1, ..Default::default() };
        let d = r#"{"id": "5", "guild_id": "9", "action_type": 22, "target_id": "5", "user": {"id": "5"}}"#;
        for on in [false, true, false] {
            live.wanted.store(on, Relaxed);
            let v = ses.begin("t", &live);
            let left_out = v["d"]["ignored_events"].as_array().unwrap().clone();
            assert_eq!(live.now.load(Relaxed), on);
            for name in WATCHED {
                let (tx, rx) = mpsc::channel();
                let tx = Mutex::new(tx);
                let tx: Tx = Arc::new(move |e| drop(tx.lock().unwrap().send(e)));
                dispatch(name, d, &tx, &mut ses);
                assert_eq!(rx.try_recv().is_ok(), on, "{name}");
                assert_eq!(left_out.contains(&json!(name)), !on, "{name}");
            }
        }
        // Closed while the session goes on: nothing is read any more.
        live.wanted.store(true, Relaxed);
        ses.begin("t", &live);
        live.wanted.store(false, Relaxed);
        let tx: Tx = Arc::new(|_| panic!("nobody watches"));
        WATCHED.iter().for_each(|name| dispatch(name, d, &tx, &mut ses));
    }

    #[test]
    fn message_gifs_use_their_own_image_queue() {
        let mut net = Net::opening(Arc::new(|_| {}));
        let (gifs, gif_jobs) = mpsc::channel();
        let (pictures, picture_jobs) = mpsc::channel();
        (net.gifs, net.img) = (gifs, pictures);
        let gif = ImgReq::gif("/loop.gif", 80, 45);
        let picture = ImgReq { url: "/photo.png".into(), w: 80, h: 45, animate: false };
        assert!(net.image(gif.clone()));
        assert!(net.image(picture.clone()));
        assert!(matches!(gif_jobs.try_recv(), Ok(r) if r.key() == gif.key()));
        assert!(matches!(picture_jobs.try_recv(), Ok(ImageJob::Picture(r)) if r.key() == picture.key()));
    }

    fn offline() -> Net {
        let http = Http { gateway: "ws://127.0.0.1:1".into(), ..Http::empty() };
        Net::start(http, Arc::new(|_| {}))
    }

    #[test]
    fn being_offline_for_long_does_not_stop_the_window() {
        let (tx, rx) = mpsc::channel();
        spawn("window", move || {
            let mut net = offline();
            net.connect(String::new());
            // Far more than a pipe holds.
            (0..20_000).for_each(|_| net.gateway(4, Value::Null));
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok(), "it waits for the connection");
    }

    #[test]
    fn what_someone_wrote_does_not_get_into_the_log() {
        let e = serde_json::from_str::<Vec<u8>>("\"my private words\"").unwrap_err();
        assert_eq!(skipped("MESSAGE_CREATE", &e), "nyxr: skipped an event: MESSAGE_CREATE, line 1 column 18");
    }

    #[test]
    fn the_pause_before_asking_again_is_always_a_length_of_time() {
        for (says, secs) in [("1.5", 1.5), ("0", 0.2), ("-1", 0.2), ("nan", 2.0), ("soon", 2.0)] {
            assert_eq!(retry_in(Some(says), b""), Some(Duration::from_secs_f64(secs)), "{says}");
        }
        for long in ["inf", "1e99"] {
            assert_eq!(retry_in(Some(long), b""), None);
        }
    }

    #[test]
    fn retry_after_uses_fractional_seconds_and_never_retries_early() {
        let body = br#"{"retry_after":0.45}"#;
        assert_eq!(retry_in(None, body), Some(Duration::from_millis(450)));
        assert_eq!(retry_in(Some("1"), body), Some(Duration::from_millis(450)));
        assert_eq!(retry_in(Some("3"), b"busy"), Some(Duration::from_secs(3)));
        assert_eq!(retry_in(None, b""), Some(Duration::from_secs(2)));
        assert_eq!(retry_in(Some("90"), b""), None);
    }

    #[test]
    fn a_large_upload_gets_longer() {
        let secs = |bytes| upload_limit(bytes).as_secs();
        assert_eq!(secs(0), 120);
        // 40 MB must survive a line that needs half an hour for it.
        assert!(secs(40 << 20) > 1800);
    }

    #[test]
    fn a_stopped_gateway_sends_no_late_events() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        let (got_tx, got_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (tcp, _) = l.accept().unwrap();
            let _ = got_tx.send(());
            let _ = go_rx.recv();
            drop(tcp);
        });
        let http = Http { gateway: url, ..Http::empty() };
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let mut net = Net::start(http, Arc::new(move |e| drop(tx.lock().unwrap().send(e))));
        net.connect("account_a".into());
        got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        net.disconnected();
        let _ = go_tx.send(());
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "late event after disconnect");
    }

    #[test]
    fn queued_requests_from_an_old_session_never_use_the_new_token() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        let (seen_tx, seen_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let (hit_tx, hit_rx) = mpsc::channel();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let line = req.lines().next().unwrap_or_default().to_string();
                let auth = req
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                    .map(|l| l.split_once(':').unwrap().1.trim().to_string())
                    .unwrap_or_default();
                let _ = hit_tx.send((line.clone(), auth));
                if line.contains("/slow") {
                    let _ = seen_tx.send(());
                    let _ = go_rx.recv();
                }
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
                if line.contains("/after") {
                    break;
                }
            }
        });
        let (mut net, rx, _) = fake(api);
        net.http.set_token("account_a");
        net.job(|h| {
            let _ = h.call("GET", "/slow", None);
            Some(Ev::Failed("stale_slow".into()))
        });
        net.job(|h| {
            let _ = h.call("POST", "/secret", None);
            Some(Ev::Failed("stale_secret".into()))
        });
        seen_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        net.disconnected();
        net.http.set_token("account_b");
        net.job(|h| {
            let _ = h.call("GET", "/after", None);
            Some(Ev::Failed("fresh_after".into()))
        });
        let _ = go_tx.send(());
        let ev = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(ev, Ev::Failed(ref s) if s == "fresh_after"), "got stale event");
        let hits: Vec<_> = hit_rx.try_iter().collect();
        assert!(!hits.iter().any(|(line, _)| line.contains("/secret")), "old job ran: {hits:?}");
        assert!(hits.iter().any(|(line, auth)| line.contains("/after") && auth == "account_b"));
    }
}
