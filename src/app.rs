//! State and behaviour. Nothing here knows about the window system, so the
//! whole client can also be driven and drawn without a display.

use crate::canvas::Rect;
use crate::images::Store;
use crate::model::*;
use crate::net::{enc, Clip, Ev, Net, Tx};
use crate::prefs::{self, Prefs};
use crate::text::{self, Fonts, Span};
use crate::theme::{self, Theme};
use cosmic_text::{Action, Attrs, Buffer, Edit, Editor, Family, Metrics, Motion, Selection, Shaping, Wrap};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    Favs,
    Dms,
    Guild(Id),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Favs,
    Gifs,
    Emoji,
    Stickers,
}

/// A picture opened large.
#[derive(Clone, Debug)]
pub struct Zoom {
    pub proxy: String,
    pub open: String,
    pub w: u32,
    pub h: u32,
    pub anim: bool,
}

/// What a click on a region does.
#[derive(Clone, Debug)]
pub enum Act {
    /// Takes the pointer without doing anything, such as a popup's background.
    Block,
    /// Only highlights, such as a message row.
    Row,
    View(Place),
    Open(Id),
    Collapse(Id),
    Url(String),
    Play(String),
    Zoom(Box<Zoom>),
    Spoiler(Id),
    React(Id, Emoji),
    Reply(Id),
    Edit(Id),
    AskDelete(Id),
    Delete(Id),
    CopyText(String),
    FavMsg(Box<Value>),
    MsgMenu(Id),
    ChanMenu(Id),
    FavChan(Id),
    MarkRead(Id),
    Picker(Tab, Option<Id>),
    Gif(Box<Gif>),
    FavGif(Box<Gif>),
    Fav(Box<Favorite>),
    UnFav(Id),
    Emoji(Emoji),
    Sticker(Id),
    Themes,
    Theme(String),
    Switcher,
    Close,
    Attach,
    Unattach(usize),
    CancelCtx,
    Login,
    Logout,
    Jump(Id),
    Complete(usize),
    Bottom,
    Editor(i32, i32),
    Profile(Id),
    /// Opens or creates the direct message with someone.
    Message(Id),
    Size(Sz, i32),
    GuildMenu(Id),
    MarkGuild(Id),
    /// Changes how a guild notifies.
    GuildSet(Id, Value),
}

/// What a size setting changes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sz {
    Zoom,
    Text,
    Emoji,
    Reactions,
}
pub const SIZES: [(Sz, &str); 4] =
    [(Sz::Zoom, "zoom"), (Sz::Text, "text"), (Sz::Emoji, "emoji"), (Sz::Reactions, "reactions")];

pub struct Hit {
    pub r: Rect,
    pub act: Act,
    pub alt: Option<Act>,
}

pub enum Popup {
    Picker { tab: Tab, q: String, react: Option<Id>, scroll: f32 },
    Switcher { q: String, sel: usize },
    Themes,
    Menu { x: i32, y: i32, items: Vec<(String, Act)> },
    Zoom(Zoom),
    Profile { user: Id, x: i32, y: i32, scroll: f32, data: Option<Result<Box<Profile>, String>> },
}

/// The loaded part of one channel's history, oldest first.
#[derive(Default)]
pub struct Log {
    pub msgs: Vec<Message>,
    pub more: bool,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<String>,
    pub scroll: f32,
    /// Arrived while scrolled up; their height is added to `scroll` next frame.
    pub grew: Vec<Id>,
    /// Where the "new" line goes: the last message read before opening.
    pub mark: Id,
    pub used: u64,
}

pub struct Pending {
    pub nonce: String,
    pub channel: Id,
    pub text: String,
}

#[derive(Default)]
pub struct Data {
    pub me: User,
    pub guilds: Vec<Guild>,
    pub channels: HashMap<Id, Channel>,
    pub users: HashMap<Id, User>,
    pub reads: HashMap<Id, (Id, u32)>,
    pub gset: HashMap<Id, GuildSettings>,
    pub friends: HashMap<Id, String>,
    pub prefs: Prefs,
    pub prefs_raw: String,
    pub status: String,
}

impl Data {
    pub fn guild(&self, id: Id) -> Option<&Guild> {
        self.guilds.iter().find(|g| g.id == id)
    }

    pub fn user_name(&self, u: Id, guild: Id) -> String {
        if let Some(m) = self.guild(guild).and_then(|g| g.members.get(&u)).filter(|m| !m.nick.is_empty()) {
            return m.nick.clone();
        }
        if let Some(n) = self.friends.get(&u).filter(|n| guild == 0 && !n.is_empty()) {
            return n.clone();
        }
        self.users.get(&u).map_or_else(|| "unknown user".into(), |u| u.display().to_string())
    }

    pub fn chan_name(&self, id: Id) -> String {
        let Some(c) = self.channels.get(&id) else { return "unknown channel".into() };
        if c.kind == 999 {
            return "Personal notes".into();
        }
        if !c.name.is_empty() {
            return c.name.clone();
        }
        let v: Vec<String> = c.recipients.iter().map(|u| self.user_name(u.id, 0)).collect();
        if v.is_empty() {
            "Empty group".into()
        } else {
            v.join(", ")
        }
    }

    /// Text and colour for a mention.
    pub fn mention(&self, s: &Span, guild: Id) -> (String, Option<u32>) {
        match s {
            Span::User(u) => (format!("@{}", self.user_name(*u, guild)), None),
            Span::Channel(c) => (format!("#{}", self.chan_name(*c)), None),
            Span::Role(r) => match self.guild(guild).and_then(|g| g.roles.get(r)) {
                Some(r) => (format!("@{}", r.name), (r.color != 0).then_some(0xff00_0000 | r.color)),
                None => ("@unknown role".into(), None),
            },
            _ => (String::new(), None),
        }
    }

    fn over(&self, c: &Channel) -> Option<&Override> {
        self.gset.get(&c.guild_id)?.channel_overrides.get(&c.id.to_string())
    }

    pub fn muted(&self, id: Id) -> bool {
        let Some(c) = self.channels.get(&id) else { return false };
        let parent = self.channels.get(&c.parent_id).and_then(|p| self.over(p)).is_some_and(|o| o.muted);
        let guild = c.guild_id != 0 && self.gset.get(&c.guild_id).is_some_and(|g| g.muted);
        guild || parent || self.over(c).is_some_and(|o| o.muted)
    }

    pub fn unread(&self, id: Id) -> bool {
        let Some(c) = self.channels.get(&id) else { return false };
        // A channel that never had a read state is new to this account.
        c.has_text() && c.last_message_id > self.reads.get(&id).map_or(c.last_message_id, |r| r.0)
    }

    pub fn mentions(&self, id: Id) -> u32 {
        self.reads.get(&id).map_or(0, |r| r.1)
    }

    fn pings_me(&self, m: &Message) -> bool {
        let s = self.gset.get(&m.guild_id);
        if m.mentions.iter().any(|u| u.id == self.me.id) {
            return true;
        }
        if (m.mention_everyone || m.mention_here) && !s.is_some_and(|s| s.suppress_everyone) {
            return true;
        }
        if m.mention_roles.is_empty() || s.is_some_and(|s| s.suppress_roles) {
            return false;
        }
        let mine = self.guild(m.guild_id).and_then(|g| g.members.get(&self.me.id));
        mine.is_some_and(|me| m.mention_roles.iter().any(|x| me.roles.contains(x)))
    }

    /// 0 all messages, 1 only mentions, 2 nothing.
    fn level(&self, c: &Channel) -> i32 {
        let pick = |v: Option<i32>| v.filter(|l| (0..=2).contains(l));
        let parent = self.channels.get(&c.parent_id).and_then(|p| self.over(p));
        pick(self.over(c).and_then(|o| o.message_notifications))
            .or_else(|| pick(parent.and_then(|o| o.message_notifications)))
            .or_else(|| pick(self.gset.get(&c.guild_id).map(|g| g.message_notifications)))
            .unwrap_or(1)
    }

    pub fn find_emoji(&self, name: &str, guild: Id) -> Option<&Emoji> {
        let here = self.guild(guild).into_iter();
        here.chain(self.guilds.iter()).flat_map(|g| &g.emojis).find(|e| e.name == name)
    }
}

#[derive(Default)]
pub struct Config {
    pub theme: String,
    pub instance: String,
    pub last: Id,
    pub collapsed: HashSet<Id>,
    /// Percentages, in the order of `SIZES`.
    pub sizes: [i32; 4],
}

impl Config {
    pub fn size(&self, s: Sz) -> f32 {
        self.sizes[s as usize] as f32 / 100.0
    }

    fn path() -> std::path::PathBuf {
        crate::config_dir().join("config.toml")
    }

    pub fn load() -> Config {
        let t: toml::Table =
            std::fs::read_to_string(Self::path()).ok().and_then(|s| s.parse().ok()).unwrap_or_default();
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let ids = t.get("collapsed").and_then(|v| v.as_array());
        let sizes = t.get("sizes").and_then(|v| v.as_table());
        let size = |k: &str| {
            let v = sizes.and_then(|t| t.get(k)).and_then(|v| v.as_integer()).unwrap_or(100);
            (v.clamp(50, 300) as i32 + 5) / 10 * 10
        };
        Config {
            sizes: SIZES.map(|s| size(s.1)),
            theme: s("theme").unwrap_or_else(|| "wired".into()),
            instance: s("instance").unwrap_or_else(|| "https://fluxer.com".into()),
            last: s("last_channel").and_then(|s| s.parse().ok()).unwrap_or(0),
            collapsed: ids.into_iter().flatten().filter_map(|v| v.as_str()?.parse().ok()).collect(),
        }
    }

    fn save(&self) {
        let mut t = toml::Table::new();
        t.insert("theme".into(), self.theme.clone().into());
        t.insert("instance".into(), self.instance.clone().into());
        t.insert("last_channel".into(), self.last.to_string().into());
        let mut c: Vec<String> = self.collapsed.iter().map(|i| i.to_string()).collect();
        c.sort();
        t.insert("collapsed".into(), c.into());
        let sizes: toml::Table = SIZES.iter().zip(self.sizes).map(|(s, n)| (s.1.into(), (n as i64).into())).collect();
        t.insert("sizes".into(), sizes.into());
        let _ = std::fs::create_dir_all(crate::config_dir());
        let tmp = Self::path().with_extension("tmp");
        if std::fs::write(&tmp, t.to_string()).is_ok() {
            let _ = std::fs::rename(tmp, Self::path());
        }
    }
}

pub fn token_path() -> std::path::PathBuf {
    crate::config_dir().join("session")
}

fn save_token(t: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(crate::config_dir())?;
    let tmp = token_path().with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(t.as_bytes())?;
    std::fs::rename(tmp, token_path())
}

#[derive(Clone, PartialEq)]
pub enum Screen {
    Login { code: Option<(String, String)>, error: Option<String>, busy: bool },
    Connecting,
    Main,
}

pub struct Complete {
    /// Byte offset of the trigger character in the cursor's line.
    pub start: usize,
    pub items: Vec<(String, String, Option<Emoji>)>,
    pub sel: usize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum K {
    Char,
    Enter,
    Esc,
    Back,
    Del,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PgUp,
    PgDn,
    Tab,
}

pub struct KeyIn {
    pub k: K,
    pub text: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

pub struct App {
    pub net: Net,
    pub d: Data,
    pub fonts: Fonts,
    pub theme: Rc<Theme>,
    pub cfg: Config,
    pub imgs: Store,
    pub screen: Screen,
    pub place: Place,
    pub chan: Id,
    pub logs: HashMap<Id, Log>,
    pub popup: Option<Popup>,
    pub ed: Editor<'static>,
    pub ed_text: String,
    drafts: HashMap<Id, String>,
    /// Mentions picked in the composer: the visible "@name" and who it means.
    picked: Vec<(String, Id)>,
    pub comp: Option<Complete>,
    pub reply: Option<Id>,
    pub editing: Option<Id>,
    pub files: Vec<(String, Vec<u8>)>,
    pub pending: Vec<Pending>,
    pub toast: Option<(String, Instant)>,
    pub offline: Option<String>,
    pub typing: Vec<(Id, Id, Instant)>,
    typed_at: Option<Instant>,
    ack_at: Option<Instant>,
    /// When to hand back memory that opening a channel left behind.
    tidy_at: Option<Instant>,
    search_at: Option<Instant>,
    pub gifs: Vec<Gif>,
    pub favs: Vec<Favorite>,
    pub fav_next: Option<String>,
    pub grid_busy: bool,
    asked: HashSet<(Id, Id)>,
    pub revealed: HashSet<Id>,
    pub size: (i32, i32),
    /// Pixels per design unit: the display's scale times the zoom setting.
    pub scale: f32,
    pub base: f32,
    /// Channels visited, and where in them we are, for back and forward.
    trail: Vec<Id>,
    at: usize,
    pub mouse: (i32, i32),
    pub focused: bool,
    pub hits: Vec<Hit>,
    pub side_scroll: f32,
    pub rail_scroll: f32,
    pub anims: Vec<(u64, Rect)>,
    pub dirty: Rect,
    /// Heights and layouts, kept by the view.
    pub lay: crate::view::Cache,
    pub area_msgs: Rect,
    pub area_side: Rect,
    pub area_rail: Rect,
    pub area_ed: Rect,
    theme_time: Option<std::time::SystemTime>,
    nonce: u64,
    pub quit: bool,
    pub headless: bool,
}

const PAGE: usize = 50;

impl App {
    pub fn new(net: Net, cfg: Config, scale: f32) -> App {
        let (theme, err) = match theme::load(&cfg.theme) {
            Ok(t) => (t, None),
            Err(e) => (theme::load("dusk").expect("built-in theme"), Some(format!("Theme problem: {e}"))),
        };
        let mut fonts = Fonts::new();
        let zoom = cfg.size(Sz::Zoom);
        let ed = Editor::new(Buffer::new(&mut fonts.fs, Metrics::new(14.0, 20.0)));
        let mut a = App {
            net,
            d: Data::default(),
            fonts,
            theme: Rc::new(theme),
            cfg,
            imgs: Store::default(),
            screen: Screen::Connecting,
            place: Place::Dms,
            chan: 0,
            logs: HashMap::new(),
            popup: None,
            ed,
            ed_text: String::new(),
            drafts: HashMap::new(),
            picked: Vec::new(),
            comp: None,
            reply: None,
            editing: None,
            files: Vec::new(),
            pending: Vec::new(),
            toast: None,
            offline: None,
            typing: Vec::new(),
            typed_at: None,
            ack_at: None,
            tidy_at: None,
            search_at: None,
            gifs: Vec::new(),
            favs: Vec::new(),
            fav_next: None,
            grid_busy: false,
            asked: HashSet::new(),
            revealed: HashSet::new(),
            size: (1000, 700),
            scale: scale * zoom,
            base: scale,
            trail: Vec::new(),
            at: 0,
            mouse: (-1, -1),
            focused: true,
            hits: Vec::new(),
            side_scroll: 0.0,
            rail_scroll: 0.0,
            anims: Vec::new(),
            dirty: Rect::default(),
            lay: Default::default(),
            area_msgs: Rect::default(),
            area_side: Rect::default(),
            area_rail: Rect::default(),
            area_ed: Rect::default(),
            theme_time: None,
            nonce: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_micros() as u64),
            quit: false,
            headless: false,
        };
        if let Some(e) = err {
            a.say(e);
        }
        a.restyle();
        match std::fs::read_to_string(token_path()) {
            Ok(t) if !t.trim().is_empty() => a.net.connect(t.trim().to_string()),
            _ => a.screen = Screen::Login { code: None, error: None, busy: false },
        }
        a
    }

    pub fn px(&self, n: f32) -> i32 {
        (n * self.scale).round() as i32
    }

    pub fn all(&mut self) {
        self.dirty = Rect::new(0, 0, self.size.0, self.size.1);
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now() + Duration::from_secs(6)));
        self.all();
    }

    pub fn guild_of(&self, chan: Id) -> Id {
        self.d.channels.get(&chan).map_or(0, |c| c.guild_id)
    }

    // ---- looks ----

    /// Rebuilds everything that depends on fonts, colours or scale.
    fn restyle(&mut self) {
        self.lay.clear();
        self.fonts.trim();
        let th = self.theme.clone();
        let text = self.ed_string();
        let size = th.fonts.size * self.scale * self.cfg.size(Sz::Text);
        self.ed.with_buffer_mut(|b| {
            b.set_metrics(Metrics::new(size, (size * 1.45).round()));
            b.set_wrap(Wrap::WordOrGlyph);
        });
        self.set_editor(&text);
        self.theme_time = theme_mtime(&self.cfg.theme);
        self.all();
    }

    pub fn set_theme(&mut self, name: &str) {
        match theme::load(name) {
            Ok(t) => {
                self.theme = Rc::new(t);
                self.cfg.theme = name.into();
                self.cfg.save();
                self.restyle();
            }
            Err(e) => {
                self.theme_time = theme_mtime(name);
                self.say(format!("Theme {name}: {e}"));
            }
        }
    }

    pub fn resize(&mut self, w: i32, h: i32, scale: f32) {
        self.size = (w, h);
        self.base = scale;
        self.rescale();
        self.all();
    }

    fn rescale(&mut self) {
        let scale = self.base * self.cfg.size(Sz::Zoom);
        if scale != self.scale {
            self.scale = scale;
            self.imgs.clear();
            self.restyle();
        }
    }

    /// Steps a size setting by `by` tenths; 0 puts it back to normal.
    pub fn set_size(&mut self, what: Sz, by: i32) {
        let n = &mut self.cfg.sizes[what as usize];
        *n = if by == 0 { 100 } else { (*n + by * 10).clamp(50, 300) };
        self.cfg.save();
        if what == Sz::Zoom {
            self.rescale();
        } else {
            self.restyle();
        }
        self.all();
    }

    /// Goes back (-1) or forward (1) through the channels visited.
    pub fn travel(&mut self, by: isize) {
        if self.screen != Screen::Main {
            return;
        }
        if self.popup.is_some() && by < 0 {
            return self.close();
        }
        let mut i = self.at;
        while let Some(n) = i.checked_add_signed(by).filter(|n| *n < self.trail.len()) {
            i = n;
            let c = self.trail[i];
            if c != self.chan && self.d.channels.contains_key(&c) {
                self.at = i;
                return self.open(c);
            }
        }
    }

    pub fn focus(&mut self, on: bool) {
        self.focused = on;
        if on {
            if theme_mtime(&self.cfg.theme) != self.theme_time {
                let n = self.cfg.theme.clone();
                self.set_theme(&n);
            }
            self.want_ack();
        } else {
            // Nothing animates in the background, so its memory can go too.
            self.fonts.trim();
            crate::give_back_memory();
        }
        self.all();
    }

    // ---- composer ----

    pub fn ed_string(&self) -> String {
        self.ed.with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"))
    }

    fn set_editor(&mut self, s: &str) {
        let th = self.theme.clone();
        let a = Attrs::new().family(Family::Name(&th.fonts.ui));
        self.ed.with_buffer_mut(|b| b.set_text(s, &a, Shaping::Advanced, None));
        self.ed.set_selection(Selection::None);
        self.ed.action(&mut self.fonts.fs, Action::Motion(Motion::BufferEnd));
        self.ed.shape_as_needed(&mut self.fonts.fs, false);
        self.ed_text = s.into();
        self.comp = None;
    }

    fn insert(&mut self, s: &str) {
        self.ed.insert_string(s, None);
        self.edited();
    }

    fn edited(&mut self) {
        self.ed.shape_as_needed(&mut self.fonts.fs, false);
        self.ed_text = self.ed_string();
        self.complete();
        if !self.ed_text.trim().is_empty() && self.editing.is_none() && self.chan != 0 {
            let now = Instant::now();
            if self.typed_at.is_none_or(|t| now > t + Duration::from_secs(8)) {
                self.typed_at = Some(now);
                let path = format!("/channels/{}/typing", self.chan);
                // Whether others see the dots is not worth an error message.
                self.net.job(move |h| h.call("POST", &path, None).err().and(None));
            }
        }
        self.all();
    }

    fn complete(&mut self) {
        self.comp = None;
        let c = self.ed.cursor();
        let line = self.ed.with_buffer(|b| b.lines.get(c.line).map(|l| l.text().to_string()).unwrap_or_default());
        let Some(before) = line.get(..c.index) else { return };
        let Some(start) = before.rfind([':', '@']) else { return };
        let word = before[start + 1..].to_lowercase();
        let glued = before[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == ':');
        if glued || word.contains(char::is_whitespace) || word.len() > 32 {
            return;
        }
        let guild = self.guild_of(self.chan);
        let mut items = Vec::new();
        if before[start..].starts_with(':') {
            if word.len() < 2 {
                return;
            }
            let mut seen = HashSet::new();
            let here = self.d.guild(guild).into_iter();
            for e in here.chain(self.d.guilds.iter().filter(|g| g.id != guild)).flat_map(|g| &g.emojis) {
                if e.name.to_lowercase().contains(&word) && seen.insert(e.name.clone()) {
                    items.push((e.name.clone(), format!(":{}: ", e.name), Some(e.clone())));
                }
            }
            for e in emojis::iter() {
                if let Some(s) = e.shortcodes().find(|s| s.contains(&word)) {
                    items.push((format!("{} {s}", e.as_str()), format!("{} ", e.as_str()), None));
                }
            }
            items.sort_by_key(|(n, ..)| {
                let n = n.rsplit(' ').next().unwrap_or(n).to_lowercase();
                (n != word, !n.starts_with(&word))
            });
        } else {
            let mut ids: Vec<Id> = match self.d.guild(guild) {
                Some(g) => g.members.keys().copied().collect(),
                None => self.d.channels.get(&self.chan).map_or(vec![], |c| c.recipients.iter().map(|u| u.id).collect()),
            };
            ids.sort_unstable();
            for id in ids {
                let n = self.d.user_name(id, guild);
                let u = self.d.users.get(&id).map(|u| u.username.to_lowercase()).unwrap_or_default();
                if n.to_lowercase().starts_with(&word) || u.starts_with(&word) {
                    items.push((format!("@{n}"), format!("@{n} "), Some(Emoji { id, ..Default::default() })));
                }
            }
            if guild != 0 && !word.is_empty() && items.len() < 8 && !self.asked.contains(&(guild, text_key(&word))) {
                self.asked.insert((guild, text_key(&word)));
                self.net.gateway(8, json!({"guild_id": guild.to_string(), "query": word, "limit": 8}));
            }
        }
        items.truncate(8);
        if !items.is_empty() {
            self.comp = Some(Complete { start, items, sel: 0 });
        }
    }

    fn accept(&mut self, i: usize) {
        let Some(c) = self.comp.take() else { return };
        let Some((label, ins, e)) = c.items.into_iter().nth(i) else { return };
        if let (true, Some(e)) = (label.starts_with('@'), e) {
            self.picked.retain(|p| p.0 != label);
            self.picked.push((label, e.id));
        }
        let end = self.ed.cursor();
        let mut start = end;
        start.index = c.start;
        self.ed.delete_range(start, end);
        self.ed.set_cursor(start);
        self.insert(&ins);
        self.comp = None;
    }

    /// Turns what was typed into what Fluxer expects.
    fn encode(&self, s: &str) -> String {
        let mut s = s.trim().to_string();
        let mut picked = self.picked.clone();
        picked.sort_by_key(|p| std::cmp::Reverse(p.0.len()));
        for (n, id) in picked {
            s = s.replace(&n, &format!("<@{id}>"));
        }
        shortcodes(&s, &|n| {
            if let Some(e) = self.d.find_emoji(n, self.guild_of(self.chan)) {
                return Some(emoji_token(e));
            }
            emojis::get_by_shortcode(n).map(|e| e.as_str().into())
        })
    }

    fn send(&mut self) {
        let typed = self.ed_string();
        let content = self.encode(&typed);
        if let Some(id) = self.editing {
            if content.is_empty() {
                self.act(Act::AskDelete(id));
                return;
            }
            let path = format!("/channels/{}/messages/{id}", self.chan);
            self.net.fire("PATCH", path, Some(json!({"content": content})));
            self.act(Act::CancelCtx);
            return;
        }
        if content.is_empty() && self.files.is_empty() {
            return;
        }
        let files = std::mem::take(&mut self.files);
        self.post(json!({"content": content}), files, typed);
        self.set_editor("");
        self.picked.clear();
        self.typed_at = None;
    }

    fn post(&mut self, mut body: Value, files: Vec<(String, Vec<u8>)>, shown: String) {
        if self.chan == 0 {
            return;
        }
        self.nonce += 1;
        let nonce = self.nonce.to_string();
        body["nonce"] = nonce.clone().into();
        if let Some(r) = self.reply.take() {
            body["message_reference"] = json!({"message_id": r.to_string()});
        }
        let path = format!("/channels/{}/messages", self.chan);
        self.pending.push(Pending { nonce: nonce.clone(), channel: self.chan, text: shown });
        if files.is_empty() {
            self.net.job(move |h| {
                let res = h.call("POST", &path, Some(body)).map(|_| ());
                Some(Ev::Sent { nonce, res })
            });
        } else {
            body["attachments"] =
                files.iter().enumerate().map(|(i, f)| json!({"id": i, "filename": f.0})).collect::<Vec<_>>().into();
            self.net.side(move |h| Some(Ev::Sent { nonce, res: h.upload(&path, body, files).map(|_| ()) }));
        }
        self.log().scroll = 0.0;
        self.all();
    }

    // ---- navigation ----

    pub fn log(&mut self) -> &mut Log {
        self.logs.entry(self.chan).or_default()
    }

    pub fn open(&mut self, id: Id) {
        let Some(c) = self.d.channels.get(&id) else { return };
        if !c.has_text() {
            return;
        }
        let guild = c.guild_id;
        self.popup = None;
        if self.place != Place::Favs || !self.d.prefs.channels.iter().any(|f| f.channel == id) {
            self.place = if guild == 0 { Place::Dms } else { Place::Guild(guild) };
        }
        if id == self.chan {
            self.log().scroll = 0.0;
            return self.all();
        }
        if self.trail.get(self.at) != Some(&id) {
            self.trail.truncate(self.at + 1);
            self.trail.push(id);
            if self.trail.len() > 50 {
                self.trail.remove(0);
            }
            self.at = self.trail.len() - 1;
        }
        let old = self.chan;
        if self.editing.is_none() {
            let t = self.ed_string();
            if t.trim().is_empty() {
                self.drafts.remove(&old);
            } else {
                self.drafts.insert(old, t);
            }
        }
        (self.reply, self.editing) = (None, None);
        self.files.clear();
        self.typed_at = None;
        self.chan = id;
        self.cfg.last = id;
        self.cfg.save();
        let draft = self.drafts.get(&id).cloned().unwrap_or_default();
        self.set_editor(&draft);

        let left = self.guild_of(old);
        if left != guild {
            let mut subs = serde_json::Map::new();
            if left != 0 {
                // Large guilds go quiet for us now, so what we hold of them
                // would silently fall behind.
                let d = &self.d;
                self.logs.retain(|c, _| d.channels.get(c).is_none_or(|c| c.guild_id != left));
                subs.insert(left.to_string(), json!({"active": false, "typing": false}));
            }
            if guild != 0 {
                subs.insert(guild.to_string(), json!({"active": true, "typing": true}));
            }
            self.net.gateway(14, json!({"subscriptions": subs}));
        }
        let frame = self.imgs.frame;
        let mark = self.d.reads.get(&id).map_or(0, |r| r.0);
        let log = self.log();
        log.used = frame;
        log.mark = mark;
        log.scroll = 0.0;
        if !log.loaded {
            self.load(0);
        }
        if self.logs.len() > 4 {
            if let Some(k) = self.logs.iter().filter(|(k, _)| **k != id).min_by_key(|(_, l)| l.used).map(|(k, _)| *k) {
                self.logs.remove(&k);
            }
        }
        self.lay.clear();
        self.revealed.clear();
        self.want_ack();
        self.all();
    }

    pub fn load(&mut self, before: Id) {
        let channel = self.chan;
        let log = self.log();
        if log.loading || channel == 0 {
            return;
        }
        log.loading = true;
        log.error = None;
        let mut path = format!("/channels/{channel}/messages?limit={PAGE}");
        if before != 0 {
            path += &format!("&before={before}");
        }
        self.net.job(move |h| Some(Ev::Messages { channel, before, res: h.get(&path) }));
    }

    fn want_ack(&mut self) {
        if self.focused && self.d.unread(self.chan) || self.d.mentions(self.chan) > 0 && self.focused {
            self.ack_at.get_or_insert(Instant::now() + Duration::from_millis(700));
        }
    }

    fn ack(&mut self, chan: Id) {
        let Some(last) = self.d.channels.get(&chan).map(|c| c.last_message_id).filter(|l| *l != 0) else { return };
        self.d.reads.insert(chan, (last, 0));
        self.net.fire("POST", format!("/channels/{chan}/messages/{last}/ack"), Some(json!({"mention_count": 0})));
        self.all();
    }

    /// Asks for the nicknames and roles of authors not seen in this guild yet.
    fn ask_members(&mut self, channel: Id) {
        let guild = self.guild_of(channel);
        let Some(g) = self.d.guild(guild) else { return };
        let Some(log) = self.logs.get(&channel) else { return };
        let mut want: Vec<Id> = log
            .msgs
            .iter()
            .filter(|m| m.webhook_id == 0)
            .flat_map(|m| std::iter::once(m.author.id).chain(m.mentions.iter().map(|u| u.id)))
            .filter(|u| !g.members.contains_key(u))
            .collect();
        want.sort_unstable();
        want.dedup();
        want.retain(|u| self.asked.insert((guild, *u)));
        for part in want.chunks(100) {
            let ids: Vec<String> = part.iter().map(|i| i.to_string()).collect();
            self.net.gateway(8, json!({"guild_id": guild.to_string(), "user_ids": ids}));
        }
    }

    fn learn(&mut self, m: &Message) {
        let mut put = |u: &User| {
            if u.id != 0 && m.webhook_id == 0 {
                self.d.users.insert(u.id, u.clone());
            }
        };
        put(&m.author);
        m.mentions.iter().for_each(&mut put);
        if let Some(r) = &m.referenced_message {
            put(&r.author);
        }
        if let (Some(mb), 0) = (&m.member, m.webhook_id) {
            if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == m.guild_id) {
                g.members.insert(m.author.id, mb.clone().into());
            }
        }
    }

    // ---- events ----

    pub fn on_ev(&mut self, ev: Ev) {
        match ev {
            Ev::Ready(r) => self.ready(*r),
            Ev::Resumed => {
                self.offline = None;
                self.all();
            }
            Ev::Offline(why) => {
                self.offline = why;
                self.all();
            }
            Ev::LoggedOut => {
                let _ = std::fs::remove_file(token_path());
                self.screen =
                    Screen::Login { code: None, error: Some("The session ended. Sign in again.".into()), busy: false };
                self.all();
            }
            Ev::LoginCode { code, url } => {
                self.screen = Screen::Login { code: Some((code, url)), error: None, busy: true };
                self.all();
            }
            Ev::LoginFailed(e) => {
                self.screen = Screen::Login { code: None, error: Some(e), busy: false };
                self.all();
            }
            Ev::LoggedIn(t) => {
                if let Err(e) = save_token(&t) {
                    self.say(format!("Couldn't save the session: {e}"));
                }
                self.screen = Screen::Connecting;
                self.net.connect(t);
                self.all();
            }
            Ev::Create(m) => self.created(*m),
            Ev::Update(p) => {
                self.lay.forget(p.id);
                if let Some(m) = self.logs.get_mut(&p.channel_id).and_then(|l| l.msgs.iter_mut().find(|m| m.id == p.id))
                {
                    let p = *p;
                    if let Some(c) = p.content {
                        m.content = c;
                    }
                    if p.edited_timestamp.is_some() {
                        m.edited_timestamp = p.edited_timestamp;
                    }
                    if let Some(e) = p.embeds {
                        m.embeds = e;
                    }
                    if let Some(a) = p.attachments {
                        m.attachments = a;
                    }
                    if let Some(u) = p.mentions {
                        m.mentions = u;
                    }
                    self.all();
                }
            }
            Ev::Delete { channel, ids } => {
                if let Some(l) = self.logs.get_mut(&channel) {
                    l.msgs.retain(|m| !ids.contains(&m.id));
                    self.all();
                }
            }
            Ev::Reaction { ev, add } => {
                let mine = ev.user_id == self.d.me.id;
                if let Some(m) =
                    self.logs.get_mut(&ev.channel_id).and_then(|l| l.msgs.iter_mut().find(|m| m.id == ev.message_id))
                {
                    react(m, &ev.emoji, mine, add);
                    self.lay.forget(ev.message_id);
                    self.all();
                }
            }
            Ev::ReactionsCleared { channel, message, emoji } => {
                if let Some(m) = self.logs.get_mut(&channel).and_then(|l| l.msgs.iter_mut().find(|m| m.id == message)) {
                    m.reactions.retain(|r| emoji.as_ref().is_some_and(|e| *e != r.emoji));
                    self.lay.forget(message);
                    self.all();
                }
            }
            Ev::Ack(r) => {
                self.d.reads.insert(r.id, (r.last_message_id, r.mention_count));
                self.all();
            }
            Ev::Typing { channel, user } => {
                if user != self.d.me.id {
                    self.typing.retain(|t| (t.0, t.1) != (channel, user));
                    self.typing.push((channel, user, Instant::now() + Duration::from_secs(10)));
                    if channel == self.chan {
                        self.all();
                    }
                }
            }
            Ev::ChannelUp(c) => {
                for u in &c.recipients {
                    self.d.users.entry(u.id).or_insert_with(|| u.clone());
                }
                let mut c = *c;
                let last = self.d.channels.get(&c.id).map_or(0, |o| o.last_message_id);
                c.last_message_id = c.last_message_id.max(last);
                self.d.channels.insert(c.id, c);
                self.all();
            }
            Ev::ChannelDel(id) => {
                self.d.channels.remove(&id);
                self.logs.remove(&id);
                if self.chan == id {
                    self.chan = 0;
                }
                self.all();
            }
            Ev::GuildUp(g) => {
                self.put_guild(*g);
                self.lay.clear();
                self.all();
            }
            Ev::GuildProps { id, props } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == id) {
                    (g.name, g.icon) = (props.name, props.icon);
                }
                self.all();
            }
            Ev::GuildDel(id) => {
                self.d.guilds.retain(|g| g.id != id);
                self.d.channels.retain(|_, c| c.guild_id != id);
                if self.place == Place::Guild(id) {
                    self.place = Place::Dms;
                }
                if !self.d.channels.contains_key(&self.chan) {
                    self.chan = 0;
                }
                self.all();
            }
            Ev::RoleUp { guild, role } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.roles.insert(role.id, role);
                    self.lay.clear();
                    self.all();
                }
            }
            Ev::RoleDel { guild, role } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.roles.remove(&role);
                    self.lay.clear();
                    self.all();
                }
            }
            Ev::Emojis { guild, emojis } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.emojis = emojis;
                    self.all();
                }
            }
            Ev::Stickers { guild, stickers } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.stickers = stickers;
                    self.all();
                }
            }
            Ev::Members { guild, members } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    for m in members {
                        if !m.user.username.is_empty() {
                            self.d.users.insert(m.user.id, m.user.clone());
                        }
                        g.members.insert(m.user.id, m.into());
                    }
                    if guild == self.guild_of(self.chan) {
                        self.lay.clear();
                        let sel = self.comp.as_ref().map(|c| c.sel);
                        if self.comp.is_some() || self.ed_text.contains('@') {
                            self.complete();
                            if let (Some(c), Some(s)) = (&mut self.comp, sel) {
                                c.sel = s.min(c.items.len() - 1);
                            }
                        }
                        self.all();
                    }
                }
            }
            Ev::Settings(s) => {
                self.settings(*s);
                self.all();
            }
            Ev::GuildSettings(s) => {
                self.d.gset.insert(s.guild_id, *s);
                self.all();
            }
            Ev::Passive { channels } => {
                for (c, last) in channels {
                    if let Some(c) = self.d.channels.get_mut(&c) {
                        c.last_message_id = c.last_message_id.max(last);
                    }
                }
                self.all();
            }
            Ev::FavChanged => {
                if matches!(self.popup, Some(Popup::Picker { tab: Tab::Favs, .. })) {
                    self.fetch_grid(false);
                }
            }
            Ev::Messages { channel, before, res } => self.messages(channel, before, res),
            Ev::Sent { nonce, res } => {
                let p = self.pending.iter().position(|p| p.nonce == nonce).map(|i| self.pending.remove(i));
                if let Err(e) = res {
                    // Give the text back so nothing typed is ever lost.
                    if let Some(p) = p {
                        if p.channel == self.chan && self.ed_string().trim().is_empty() {
                            self.set_editor(&p.text);
                        } else if p.channel != self.chan {
                            self.drafts.entry(p.channel).or_insert(p.text);
                        }
                    }
                    self.say(format!("Not sent: {e}"));
                }
                self.all();
            }
            Ev::Failed(e) => self.say(e),
            Ev::Gifs { q, res } => {
                if self.grid_query(Tab::Gifs) == Some(q) {
                    self.grid_busy = false;
                    match res {
                        Ok(g) => self.gifs = g,
                        Err(e) => self.say(e),
                    }
                    self.all();
                }
            }
            Ev::Favs { q, append, res } => {
                if self.grid_query(Tab::Favs) == Some(q) {
                    self.grid_busy = false;
                    match res {
                        Ok((v, next)) => {
                            if !append {
                                self.favs.clear();
                            }
                            self.favs.extend(v);
                            self.fav_next = next;
                        }
                        Err(e) => self.say(e),
                    }
                    self.all();
                }
            }
            Ev::Profile { user, res } => {
                if let Ok(p) = &res {
                    self.d.users.insert(user, p.user.clone());
                }
                if let Some(Popup::Profile { user: u, data, .. }) = &mut self.popup {
                    if *u == user {
                        *data = Some(res);
                    }
                }
                self.all();
            }
            Ev::Direct(c) => {
                let id = c.id;
                self.on_ev(Ev::ChannelUp(c));
                self.place = Place::Dms;
                self.open(id);
            }
            Ev::Image(key, img) => {
                self.imgs.insert(key, img);
                self.all();
            }
            Ev::Clipboard(Clip::Text(t)) => self.insert(&t.replace("\r\n", "\n")),
            Ev::Clipboard(Clip::File { name, data }) => {
                if self.files.len() < 10 {
                    self.files.push((name, data));
                }
                self.all();
            }
            Ev::OpenChannel(c) => self.open(c),
        }
    }

    fn put_guild(&mut self, g: GuildIn) {
        if g.unavailable {
            return;
        }
        self.d.channels.retain(|_, c| c.guild_id != g.id);
        for mut c in g.channels {
            c.guild_id = g.id;
            self.d.channels.insert(c.id, c);
        }
        let old = self.d.guilds.iter().position(|o| o.id == g.id);
        let mut members = old.map(|i| std::mem::take(&mut self.d.guilds[i].members)).unwrap_or_default();
        for m in g.members {
            if !m.user.username.is_empty() {
                self.d.users.insert(m.user.id, m.user.clone());
            }
            members.insert(m.user.id, m.into());
        }
        let g = Guild {
            id: g.id,
            name: g.properties.name,
            icon: g.properties.icon,
            roles: g.roles.into_iter().map(|r| (r.id, r)).collect(),
            emojis: g.emojis,
            stickers: g.stickers,
            members,
        };
        match old {
            Some(i) => self.d.guilds[i] = g,
            None => self.d.guilds.push(g),
        }
    }

    fn settings(&mut self, s: Settings) {
        let order: Vec<Id> = s.guild_folders.iter().flat_map(|f| f.guild_ids.iter().copied()).collect();
        self.d.guilds.sort_by_key(|g| order.iter().position(|o| *o == g.id).unwrap_or(usize::MAX));
        self.d.status = s.status;
        if let Some(p) = Prefs::parse(&s.synced_preferences) {
            self.d.prefs = p;
        }
        self.d.prefs_raw = s.synced_preferences;
    }

    fn ready(&mut self, r: Ready) {
        self.offline = None;
        self.d = Data { me: r.user.clone(), ..Default::default() };
        for u in r.users.into_iter().chain([r.user]) {
            self.d.users.insert(u.id, u);
        }
        for g in r.guilds {
            self.put_guild(g);
        }
        for c in r.private_channels {
            for u in &c.recipients {
                self.d.users.entry(u.id).or_insert_with(|| u.clone());
            }
            self.d.channels.insert(c.id, c);
        }
        self.d.friends = r.relationships.into_iter().filter(|r| r.kind == 1).map(|r| (r.id, r.nickname)).collect();
        self.d.reads = r.read_states.into_iter().map(|r| (r.id, (r.last_message_id, r.mention_count))).collect();
        self.d.gset = r.user_guild_settings.into_iter().map(|s| (s.guild_id, s)).collect();
        self.settings(r.user_settings);
        self.screen = Screen::Main;
        // Messages may have been missed, so history is fetched again.
        self.logs.clear();
        self.asked.clear();
        self.lay.clear();
        let want = if self.chan != 0 { self.chan } else { self.cfg.last };
        let draft = self.ed_string();
        self.chan = 0;
        if self.d.channels.contains_key(&want) {
            self.open(want);
            if !draft.is_empty() {
                self.set_editor(&draft);
            }
        }
        self.all();
        crate::give_back_memory();
    }

    fn messages(&mut self, channel: Id, before: Id, res: Result<Vec<Message>, String>) {
        if let Ok(v) = &res {
            for m in v {
                self.learn(m);
            }
        }
        let Some(log) = self.logs.get_mut(&channel) else { return };
        log.loading = false;
        match res {
            Ok(mut v) => {
                log.more = v.len() >= PAGE;
                log.loaded = true;
                v.reverse();
                if before == 0 {
                    // Messages that arrived while this was on its way.
                    let last = v.last().map_or(0, |m| m.id);
                    v.extend(std::mem::take(&mut log.msgs).into_iter().filter(|m| m.id > last));
                    log.msgs = v;
                } else {
                    v.append(&mut log.msgs);
                    log.msgs = v;
                }
                if let (true, Some(l)) = (before == 0, log.msgs.last().map(|m| m.id)) {
                    if let Some(c) = self.d.channels.get_mut(&channel) {
                        c.last_message_id = c.last_message_id.max(l);
                    }
                }
            }
            Err(e) => log.error = Some(e),
        }
        self.ask_members(channel);
        self.want_ack();
        self.tidy_at = Some(Instant::now() + Duration::from_secs(4));
        self.all();
    }

    fn created(&mut self, m: Message) {
        self.learn(&m);
        let (id, chan) = (m.id, m.channel_id);
        let mine = m.author.id == self.d.me.id;
        self.typing.retain(|t| (t.0, t.1) != (chan, m.author.id));
        if let Some(n) = m.nonce.as_str().filter(|_| mine) {
            self.pending.retain(|p| p.nonce != n);
        }
        let ping = !mine && self.d.pings_me(&m);
        let Some(c) = self.d.channels.get_mut(&chan) else { return };
        c.last_message_id = c.last_message_id.max(id);
        let c = c.clone();
        let muted = self.d.muted(chan);
        let read = self.d.reads.entry(chan).or_insert((0, 0));
        if mine {
            *read = (id, 0);
        } else if ping || c.is_dm() {
            read.1 += 1;
        }
        let looking = self.focused && self.chan == chan;
        let loud = c.is_dm()
            || match self.d.level(&c) {
                0 => true,
                1 => ping,
                _ => false,
            };
        if !mine && !looking && !muted && loud && m.flags & (1 << 12) == 0 && self.d.status != "dnd" {
            self.notify(&m, &c);
        }
        if let Some(log) = self.logs.get_mut(&chan).filter(|l| l.loaded || l.loading) {
            if !log.msgs.iter().any(|x| x.id == id) {
                if log.scroll > 0.0 && !mine {
                    log.grew.push(id);
                } else {
                    log.scroll = 0.0;
                    if log.msgs.len() > 150 {
                        log.msgs.drain(..log.msgs.len() - 80);
                        log.more = true;
                    }
                }
                log.msgs.push(m);
            }
        }
        if looking {
            self.want_ack();
        }
        self.all();
    }

    fn notify(&self, m: &Message, c: &Channel) {
        if self.headless {
            return;
        }
        let who = self.d.user_name(m.author.id, m.guild_id);
        let title = match self.d.guild(c.guild_id) {
            Some(g) => format!("{who} in #{} ({})", c.name, g.name),
            None if c.kind == 3 => format!("{who} in {}", self.d.chan_name(c.id)),
            None => who,
        };
        let mut body = text::plain(&m.content, &|s| self.d.mention(s, m.guild_id).0);
        if body.is_empty() {
            body = if m.stickers.is_empty() { "Sent an attachment" } else { "Sent a sticker" }.into();
        }
        let body: String = body.chars().take(200).collect();
        // Notification bodies may be read as markup.
        let body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let (tx, chan): (Tx, Id) = (self.net.tx.clone(), c.id);
        crate::net::spawn("notify", move || {
            let out = std::process::Command::new("notify-send")
                .args(["-a", "nyxr", "-t", "8000", "-A", "default=Open", "--", &title, &body])
                .output();
            if out.is_ok_and(|o| o.stdout.starts_with(b"default")) {
                tx(Ev::OpenChannel(chan));
            }
        });
    }

    // ---- actions ----

    pub fn act(&mut self, a: Act) {
        let closes = matches!(self.popup, Some(Popup::Menu { .. }));
        if closes {
            self.popup = None;
        }
        match a {
            Act::Block | Act::Row => {}
            Act::View(p) => {
                self.place = p;
                self.side_scroll = 0.0;
                if let Place::Guild(g) = p {
                    if self.guild_of(self.chan) != g {
                        if let Some(c) = self.first_channel(g) {
                            self.open(c);
                            self.place = p;
                        }
                    }
                }
            }
            Act::Open(c) => self.open(c),
            Act::Collapse(c) => {
                if !self.cfg.collapsed.remove(&c) {
                    self.cfg.collapsed.insert(c);
                }
                self.cfg.save();
            }
            Act::Url(u) => crate::open_url(&u),
            Act::Play(u) => crate::play(&u),
            Act::Zoom(z) => self.popup = Some(Popup::Zoom(*z)),
            Act::Spoiler(m) => {
                self.revealed.insert(m);
            }
            Act::React(id, e) => {
                let me = self.d.me.id;
                let chan = self.chan;
                let on = self
                    .log()
                    .msgs
                    .iter()
                    .find(|m| m.id == id)
                    .is_some_and(|m| m.reactions.iter().any(|r| r.me && r.emoji == e));
                let code = if e.id != 0 { format!("{}:{}", e.name, e.id) } else { e.name.clone() };
                let path = format!("/channels/{chan}/messages/{id}/reactions/{}/@me", enc(&code));
                let ev = ReactionEv { user_id: me, channel_id: chan, message_id: id, emoji: e };
                self.on_ev(Ev::Reaction { ev, add: !on });
                self.net.fire(if on { "DELETE" } else { "PUT" }, path, None);
            }
            Act::Reply(id) => {
                (self.reply, self.editing) = (Some(id), None);
                self.popup = None;
            }
            Act::Edit(id) => {
                let guild = self.guild_of(self.chan);
                if let Some(s) = self.log().msgs.iter().find(|m| m.id == id).map(|m| m.content.clone()) {
                    // Show names instead of raw IDs while editing.
                    let mut s = s;
                    for b in text::parse(&s.clone()) {
                        for r in b.runs {
                            if let Some(Span::User(u)) = r.span {
                                let n = format!("@{}", self.d.user_name(u, guild));
                                s = s.replace(&format!("<@{u}>"), &n);
                                self.picked.push((n, u));
                            }
                        }
                    }
                    (self.editing, self.reply) = (Some(id), None);
                    self.set_editor(&s);
                }
                self.popup = None;
            }
            Act::AskDelete(id) => {
                let (x, y) = self.mouse;
                let items = vec![("Delete this message".into(), Act::Delete(id)), ("Keep it".into(), Act::Close)];
                self.popup = Some(Popup::Menu { x, y, items });
            }
            Act::Delete(id) => {
                if self.editing == Some(id) {
                    self.act(Act::CancelCtx);
                }
                self.net.fire("DELETE", format!("/channels/{}/messages/{id}", self.chan), None);
            }
            Act::CopyText(t) => crate::copy(&t),
            Act::FavMsg(body) => {
                self.net.job(move |h| match h.call("POST", "/users/@me/favorites", Some(*body)) {
                    Ok(_) => Some(Ev::Failed("Added to favourites".into())),
                    Err(e) => Some(Ev::Failed(e)),
                });
            }
            Act::MsgMenu(id) => self.msg_menu(id),
            Act::ChanMenu(id) => {
                let fav = self.d.prefs.channels.iter().any(|c| c.channel == id);
                let mut items = Vec::new();
                if self.d.channels.get(&id).is_some_and(|c| c.has_text()) {
                    let l = if fav { "Remove from favourites" } else { "Add to favourites" };
                    items.push((l.into(), Act::FavChan(id)));
                    items.push(("Mark as read".into(), Act::MarkRead(id)));
                }
                if let Some(u) = self.d.channels.get(&id).filter(|c| c.kind == 1).and_then(|c| c.recipients.first()) {
                    items.insert(0, ("View profile".into(), Act::Profile(u.id)));
                }
                items.push(("Copy channel ID".into(), Act::CopyText(id.to_string())));
                self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Act::FavChan(id) => {
                let guild = self.guild_of(id);
                self.net.job(move |h| {
                    // Always change the newest copy; another client may have written.
                    let r = h.get::<Settings>("/users/@me/settings").and_then(|s| {
                        let p = prefs::toggle_channel(&s.synced_preferences, id, guild)
                            .ok_or("Your synced preferences could not be read, so nothing was changed.")?;
                        h.call("PATCH", "/users/@me/settings", Some(json!({"synced_preferences": p})))
                    });
                    match r.and_then(|b| serde_json::from_slice::<Settings>(&b).map_err(|e| e.to_string())) {
                        Ok(s) => Some(Ev::Settings(Box::new(s))),
                        Err(e) => Some(Ev::Failed(e)),
                    }
                });
            }
            Act::MarkRead(id) => self.ack(id),
            Act::Picker(tab, react) => {
                let same =
                    matches!(&self.popup, Some(Popup::Picker { tab: t, react: r, .. }) if *t == tab && *r == react);
                if same && react.is_none() {
                    self.close();
                } else {
                    self.popup = Some(Popup::Picker { tab, q: String::new(), react, scroll: 0.0 });
                    self.fetch_grid(false);
                }
            }
            Act::Gif(g) => {
                let (url, id) = (g.url.clone(), g.id.clone());
                let q = self.grid_query(Tab::Gifs).filter(|q| !q.is_empty());
                self.post(json!({"content": url}), vec![], g.url);
                self.net.job(move |h| {
                    h.call("POST", "/gifs/register-share", Some(json!({"id": id, "q": q}))).err().and(None)
                });
                self.close();
            }
            Act::FavGif(g) => {
                let body = json!({"source": {"type": "provider", "provider": g.provider, "slug": g.id, "url": g.url}});
                self.act(Act::FavMsg(Box::new(body)));
            }
            Act::Fav(f) => {
                let provider = f.source.kind == "provider" && !f.source.url.is_empty();
                let url = if provider { f.source.url.clone() } else { f.url.clone() };
                self.post(json!({"content": url}), vec![], url);
                self.close();
            }
            Act::UnFav(id) => {
                self.favs.retain(|f| f.id != id);
                self.net.fire("DELETE", format!("/users/@me/favorites/{id}"), None);
            }
            Act::Emoji(e) => {
                let react = match &self.popup {
                    Some(Popup::Picker { react, .. }) => *react,
                    _ => None,
                };
                if let Some(m) = react {
                    self.close();
                    self.act(Act::React(m, e));
                } else if e.id != 0 {
                    self.insert(&format!(":{}: ", e.name));
                    self.comp = None;
                } else {
                    self.insert(&e.name);
                }
            }
            Act::Sticker(id) => {
                self.post(json!({"sticker_ids": [id.to_string()]}), vec![], String::new());
                self.close();
            }
            Act::Themes => self.popup = Some(Popup::Themes),
            Act::Theme(n) => self.set_theme(&n),
            Act::Switcher => self.popup = Some(Popup::Switcher { q: String::new(), sel: 0 }),
            Act::Close => self.close(),
            Act::Attach => crate::pick_files(self.net.tx.clone()),
            Act::Unattach(i) => {
                if i < self.files.len() {
                    self.files.remove(i);
                }
            }
            Act::CancelCtx => {
                if self.editing.take().is_some() {
                    self.set_editor("");
                    self.picked.clear();
                }
                self.reply = None;
            }
            Act::Login => {
                self.screen = Screen::Login { code: None, error: None, busy: true };
                self.net.login();
            }
            Act::Logout => {
                let _ = std::fs::remove_file(token_path());
                self.quit = true;
            }
            Act::Jump(id) => {
                if self.log().msgs.iter().any(|m| m.id == id) {
                    self.lay.jump = Some(id);
                } else {
                    self.say("That message is further up. Scroll to load it.");
                }
            }
            Act::Complete(i) => self.accept(i),
            Act::GuildMenu(g) => {
                let set = self.d.gset.get(&g);
                let muted = set.is_some_and(|s| s.muted);
                let level = set.map_or(3, |s| s.message_notifications);
                let mut items = vec![
                    ("Mark all as read".into(), Act::MarkGuild(g)),
                    (
                        if muted { "Unmute server" } else { "Mute server" }.into(),
                        Act::GuildSet(g, json!({"muted": !muted})),
                    ),
                ];
                for (n, name) in [(0, "all messages"), (1, "only mentions"), (2, "nothing")] {
                    if n != level {
                        let a = Act::GuildSet(g, json!({"message_notifications": n}));
                        items.push((format!("Notify for {name}"), a));
                    }
                }
                items.push(("Copy server ID".into(), Act::CopyText(g.to_string())));
                self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Act::GuildSet(g, body) => self.net.job(move |h| {
                let r = h.call("PATCH", &format!("/users/@me/guilds/{g}/settings"), Some(body));
                match r.and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
                    Ok(s) => Some(Ev::GuildSettings(Box::new(s))),
                    Err(e) => Some(Ev::Failed(e)),
                }
            }),
            Act::MarkGuild(g) => {
                let all: Vec<(Id, Id)> = self
                    .d
                    .channels
                    .values()
                    .filter(|c| c.guild_id == g && (self.d.unread(c.id) || self.d.mentions(c.id) > 0))
                    .map(|c| (c.id, c.last_message_id))
                    .collect();
                for part in all.chunks(100) {
                    let v: Vec<Value> = part
                        .iter()
                        .map(|(c, m)| json!({"channel_id": c.to_string(), "message_id": m.to_string(), "mention_count": 0}))
                        .collect();
                    self.net.fire("POST", "/read-states/ack".into(), Some(json!({"read_states": v})));
                }
                self.d.reads.extend(all.into_iter().map(|(c, m)| (c, (m, 0))));
            }
            Act::Size(s, by) => self.set_size(s, by),
            Act::Profile(user) => {
                let (x, y) = self.mouse;
                let guild = self.guild_of(self.chan);
                self.popup = Some(Popup::Profile { user, x, y, scroll: 0.0, data: None });
                let mut path = format!("/users/{user}/profile?with_mutual_friends=true&with_mutual_guilds=true");
                if guild != 0 {
                    path += &format!("&guild_id={guild}");
                }
                self.net.side(move |h| Some(Ev::Profile { user, res: h.get(&path).map(Box::new) }));
            }
            Act::Message(user) => {
                self.popup = None;
                let dm = |c: &&Channel| c.kind == 1 && c.recipients.first().is_some_and(|u| u.id == user);
                match self.d.channels.values().find(dm).map(|c| c.id) {
                    Some(c) => {
                        self.place = Place::Dms;
                        self.open(c);
                    }
                    None => self.net.job(move |h| {
                        let r = h.call("POST", "/users/@me/channels", Some(json!({"recipient_id": user.to_string()})));
                        match r.and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
                            Ok(c) => Some(Ev::Direct(Box::new(c))),
                            Err(e) => Some(Ev::Failed(format!("Can't open that conversation: {e}"))),
                        }
                    }),
                }
            }
            Act::Bottom => self.log().scroll = 0.0,
            Act::Editor(x, y) => {
                self.ed.action(&mut self.fonts.fs, Action::Click { x, y });
                self.comp = None;
            }
        }
        self.all();
    }

    fn first_channel(&self, g: Id) -> Option<Id> {
        crate::view::guild_rows(&self.d, g, &HashSet::new())
            .into_iter()
            .find(|c| self.d.channels.get(c).is_some_and(|c| c.has_text() && c.kind != 2))
    }

    fn close(&mut self) {
        if let Some(Popup::Picker { .. }) = self.popup.take() {
            // The grids hold hundreds of glyphs and previews.
            (self.gifs, self.favs, self.fav_next) = (Vec::new(), Vec::new(), None);
            self.search_at = None;
            self.fonts.trim();
            crate::give_back_memory();
        }
        self.popup = None;
        self.all();
    }

    fn msg_menu(&mut self, id: Id) {
        let chan = self.chan;
        let me = self.d.me.id;
        let web = self.net.http.web.clone();
        let guild = self.guild_of(chan);
        let Some(m) = self.log().msgs.iter().find(|m| m.id == id).cloned() else { return };
        let mut items =
            vec![("Reply".into(), Act::Reply(id)), ("Add reaction".into(), Act::Picker(Tab::Emoji, Some(id)))];
        if m.webhook_id == 0 {
            items.push(("View profile".into(), Act::Profile(m.author.id)));
        }
        let (c, i) = (chan.to_string(), id.to_string());
        let fav = |s: Value| Act::FavMsg(Box::new(json!({"source": s})));
        for a in &m.attachments {
            if ["image/", "video/", "audio/"].iter().any(|k| a.media.content_type.starts_with(k)) {
                let s =
                    json!({"type": "attachment", "channel_id": c, "message_id": i, "attachment_id": a.id.to_string()});
                items.push((format!("Favourite {}", a.filename), fav(s)));
            }
        }
        for (n, e) in m.embeds.iter().enumerate() {
            if e.image.is_some() || e.video.is_some() || e.thumbnail.is_some() {
                let s = json!({"type": "embed", "channel_id": c, "message_id": i, "embed_index": n});
                items.push((
                    if e.kind == "gifv" { "Favourite this GIF" } else { "Favourite this preview" }.into(),
                    fav(s),
                ));
            }
        }
        if !m.content.is_empty() {
            items.push(("Copy text".into(), Act::CopyText(m.content.clone())));
        }
        let g = if guild == 0 { "@me".into() } else { guild.to_string() };
        items.push(("Copy link".into(), Act::CopyText(format!("{web}/channels/{g}/{chan}/{id}"))));
        if m.author.id == me {
            if matches!(m.kind, 0 | 19) {
                items.push(("Edit".into(), Act::Edit(id)));
            }
            items.push(("Delete".into(), Act::AskDelete(id)));
        }
        self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    // ---- picker ----

    fn grid_query(&self, want: Tab) -> Option<String> {
        match &self.popup {
            Some(Popup::Picker { tab, q, .. }) if *tab == want => Some(q.trim().to_string()),
            _ => None,
        }
    }

    pub fn fetch_grid(&mut self, more: bool) {
        self.search_at = None;
        if let Some(q) = self.grid_query(Tab::Gifs) {
            self.grid_busy = true;
            self.net.side(move |h| {
                let path =
                    if q.is_empty() { "/gifs/trending".to_string() } else { format!("/gifs/search?q={}", enc(&q)) };
                Some(Ev::Gifs { res: h.get(&path), q })
            });
        } else if let Some(q) = self.grid_query(Tab::Favs) {
            let cursor = self.fav_next.take().filter(|_| more);
            if more && cursor.is_none() {
                return;
            }
            self.grid_busy = true;
            self.net.side(move |h| {
                #[derive(serde::Deserialize)]
                struct Page {
                    items: Vec<Favorite>,
                    next_cursor: Option<Value>,
                }
                let mut path = if q.is_empty() {
                    "/users/@me/favorites?limit=60".to_string()
                } else {
                    format!("/users/@me/favorites/search?limit=50&q={}", enc(&q))
                };
                if let Some(c) = &cursor {
                    path += &format!("&cursor={}", enc(c));
                }
                let res = h.get::<Page>(&path).map(|p| {
                    let next = p
                        .next_cursor
                        .and_then(|c| c.as_str().map(str::to_string).or(c.as_u64().map(|n| n.to_string())));
                    (p.items, next)
                });
                Some(Ev::Favs { q, append: more, res })
            });
        }
        self.all();
    }

    // ---- input ----

    pub fn hit(&self, x: i32, y: i32) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.r.contains(x, y))
    }

    pub fn hot(&self, r: &Rect) -> bool {
        r.contains(self.mouse.0, self.mouse.1)
    }

    /// Returns whether the pointer is over something clickable.
    pub fn pointer(&mut self, x: i32, y: i32) -> bool {
        let old = self.hit(self.mouse.0, self.mouse.1).map(|h| h.r).unwrap_or_default();
        self.mouse = (x, y);
        let new = self.hit(x, y);
        let click = new.is_some_and(|h| !matches!(h.act, Act::Row | Act::Block));
        let new = new.map(|h| h.r).unwrap_or_default();
        if old != new {
            // The hover toolbar sticks out above its message.
            let grow = |r: Rect, d: i32| if r.empty() { r } else { Rect::new(r.x, r.y - d, r.w, r.h + 2 * d) };
            let d = self.px(24.0);
            self.dirty = self.dirty.union(&grow(old, d)).union(&grow(new, d));
        }
        click
    }

    pub fn drag(&mut self, x: i32, y: i32) {
        let r = self.area_ed;
        self.ed.action(&mut self.fonts.fs, Action::Drag { x: x - r.x, y: y - r.y });
        self.dirty = self.dirty.union(&r);
    }

    pub fn click(&mut self, right: bool) {
        let (x, y) = self.mouse;
        let hit = self.hit(x, y).map(|h| (h.act.clone(), h.alt.clone()));
        let outside = !matches!(hit, Some((ref a, _)) if !matches!(a, Act::Close));
        if self.popup.is_some() && outside {
            return self.close();
        }
        match hit {
            Some((_, Some(alt))) if right => self.act(alt),
            Some((Act::Editor(..), _)) if !right => {
                let r = self.area_ed;
                self.act(Act::Editor(x - r.x, y - r.y));
            }
            Some((a, _)) if !right => self.act(a),
            _ => {}
        }
    }

    pub fn wheel(&mut self, dy: f32) {
        let (x, y) = self.mouse;
        match &mut self.popup {
            Some(Popup::Picker { scroll, .. } | Popup::Profile { scroll, .. }) => {
                *scroll = (*scroll - dy).max(0.0);
                return self.all();
            }
            Some(_) => return,
            None => {}
        }
        if self.area_msgs.contains(x, y) {
            let l = self.log();
            l.scroll = (l.scroll + dy).max(0.0);
            self.all();
        } else if self.area_side.contains(x, y) {
            self.side_scroll = (self.side_scroll - dy).max(0.0);
            self.dirty = self.dirty.union(&self.area_side);
        } else if self.area_rail.contains(x, y) {
            self.rail_scroll = (self.rail_scroll - dy).max(0.0);
            self.dirty = self.dirty.union(&self.area_rail);
        }
    }

    pub fn key(&mut self, e: KeyIn) {
        if self.screen != Screen::Main {
            if e.k == K::Enter && matches!(self.screen, Screen::Login { busy: false, .. }) {
                self.act(Act::Login);
            }
            return;
        }
        let ch = if e.ctrl && e.k == K::Char { e.text.to_lowercase() } else { String::new() };
        match ch.as_str() {
            "k" => return self.act(Act::Switcher),
            "g" => return self.act(Act::Picker(Tab::Gifs, None)),
            "e" => return self.act(Act::Picker(Tab::Emoji, None)),
            "s" => return self.act(Act::Picker(Tab::Favs, None)),
            "t" => return self.act(Act::Themes),
            "+" | "=" => return self.set_size(Sz::Zoom, 1),
            "-" | "_" => return self.set_size(Sz::Zoom, -1),
            "0" => return self.set_size(Sz::Zoom, 0),
            "q" => {
                self.quit = true;
                return;
            }
            _ => {}
        }
        match (e.alt, e.k) {
            (true, K::Left) => return self.travel(-1),
            (true, K::Right) => return self.travel(1),
            _ => {}
        }
        if self.popup.is_some() {
            return self.popup_key(e);
        }
        if let Some(c) = &mut self.comp {
            let n = c.items.len();
            match e.k {
                K::Up => {
                    c.sel = (c.sel + n - 1) % n;
                    return self.all();
                }
                K::Down => {
                    c.sel = (c.sel + 1) % n;
                    return self.all();
                }
                K::Tab | K::Enter if !e.shift => {
                    let s = c.sel;
                    return self.accept(s);
                }
                K::Esc => {
                    self.comp = None;
                    return self.all();
                }
                _ => {}
            }
        }
        let page = self.area_msgs.h as f32 * 0.85;
        let motion = |m: Motion| Some(m);
        let mv = match (e.k, e.ctrl) {
            (K::Left, false) => motion(Motion::Left),
            (K::Right, false) => motion(Motion::Right),
            (K::Left, true) => motion(Motion::LeftWord),
            (K::Right, true) => motion(Motion::RightWord),
            (K::Home, _) => motion(Motion::Home),
            (K::End, _) => motion(Motion::End),
            (K::Down, _) => motion(Motion::Down),
            (K::Up, _) => {
                if self.ed_text.is_empty() && self.editing.is_none() {
                    let me = self.d.me.id;
                    let last = self.log().msgs.iter().rev().find(|m| m.author.id == me && matches!(m.kind, 0 | 19));
                    if let Some(id) = last.map(|m| m.id) {
                        self.act(Act::Edit(id));
                    }
                    return;
                }
                motion(Motion::Up)
            }
            _ => None,
        };
        if let Some(m) = mv {
            if e.shift && self.ed.selection() == Selection::None {
                self.ed.set_selection(Selection::Normal(self.ed.cursor()));
            } else if !e.shift {
                self.ed.set_selection(Selection::None);
            }
            self.ed.action(&mut self.fonts.fs, Action::Motion(m));
            self.comp = None;
            return self.all();
        }
        match (e.k, ch.as_str()) {
            (K::Enter, _) if e.shift => {
                self.ed.action(&mut self.fonts.fs, Action::Enter);
                self.edited();
            }
            (K::Enter, _) => self.send(),
            (K::Back | K::Del, _) => {
                if e.ctrl && self.ed.selection() == Selection::None {
                    self.ed.set_selection(Selection::Normal(self.ed.cursor()));
                    let m = if e.k == K::Back { Motion::LeftWord } else { Motion::RightWord };
                    self.ed.action(&mut self.fonts.fs, Action::Motion(m));
                }
                self.ed.action(&mut self.fonts.fs, if e.k == K::Back { Action::Backspace } else { Action::Delete });
                self.edited();
            }
            (K::Esc, _) => {
                if self.reply.is_some() || self.editing.is_some() {
                    self.act(Act::CancelCtx);
                } else {
                    self.act(Act::Bottom);
                    self.want_ack();
                }
            }
            (K::PgUp, _) => {
                self.log().scroll += page;
                self.all();
            }
            (K::PgDn, _) => {
                let l = self.log();
                l.scroll = (l.scroll - page).max(0.0);
                self.all();
            }
            (_, "a") => {
                self.ed.set_cursor(cosmic_text::Cursor::new(0, 0));
                self.ed.set_selection(Selection::Normal(cosmic_text::Cursor::new(0, 0)));
                self.ed.action(&mut self.fonts.fs, Action::Motion(Motion::BufferEnd));
                self.all();
            }
            (_, "c" | "x") => {
                if let Some(t) = self.ed.copy_selection() {
                    crate::copy(&t);
                    if ch == "x" {
                        self.ed.delete_selection();
                        self.edited();
                    }
                }
            }
            (_, "v") => crate::paste(self.net.tx.clone()),
            (K::Char, "") if !e.alt => self.insert(&e.text),
            _ => {}
        }
    }

    pub fn typed(&mut self, s: &str) {
        self.key(KeyIn { k: K::Char, text: s.into(), ctrl: false, shift: false, alt: false });
    }

    fn popup_key(&mut self, e: KeyIn) {
        if e.k == K::Esc {
            return self.close();
        }
        let hits = match &self.popup {
            Some(Popup::Switcher { q, .. }) => self.switch_items(q),
            _ => vec![],
        };
        let mut search = false;
        match &mut self.popup {
            Some(Popup::Switcher { q, sel }) => match e.k {
                K::Up => *sel = sel.saturating_sub(1),
                K::Down => *sel = (*sel + 1).min(hits.len().saturating_sub(1)),
                K::Enter => {
                    if let Some(c) = hits.get(*sel) {
                        let c = *c;
                        return self.open(c);
                    }
                }
                _ => {
                    edit_line(q, &e);
                    *sel = 0;
                }
            },
            Some(Popup::Picker { q, scroll, .. }) => {
                if e.k == K::Enter {
                    return self.fetch_grid(false);
                }
                if edit_line(q, &e) {
                    *scroll = 0.0;
                    search = true;
                }
            }
            _ => {}
        }
        if search {
            self.search_at = Some(Instant::now() + Duration::from_millis(350));
        }
        self.all();
    }

    /// Channels matching a switcher query, most recently active first.
    pub fn switch_items(&self, q: &str) -> Vec<Id> {
        let q = q.trim().trim_start_matches(['#', '@']).to_lowercase();
        let mut v: Vec<(bool, std::cmp::Reverse<Id>, Id)> = self
            .d
            .channels
            .values()
            .filter(|c| c.has_text())
            .filter_map(|c| {
                let n = self.d.chan_name(c.id).to_lowercase();
                let g = self.d.guild(c.guild_id).map(|g| g.name.to_lowercase()).unwrap_or_default();
                let all = q.split_whitespace().all(|w| n.contains(w) || g.contains(w));
                all.then_some((!n.starts_with(&q), std::cmp::Reverse(c.last_message_id), c.id))
            })
            .collect();
        v.sort_unstable();
        v.into_iter().map(|t| t.2).take(12).collect()
    }

    // ---- time ----

    /// When `tick` next has something to do, if ever.
    pub fn next_wake(&mut self) -> Option<Instant> {
        let mut v =
            [self.toast.as_ref().map(|t| t.1), self.ack_at, self.search_at, self.tidy_at].into_iter().flatten().min();
        for t in self.typing.iter().filter(|t| t.0 == self.chan) {
            v = Some(v.map_or(t.2, |v| v.min(t.2)));
        }
        if self.focused {
            for (k, _) in &self.anims {
                if let Some(a) = self.imgs.anim(*k) {
                    v = Some(v.map_or(a.next, |v| v.min(a.next)));
                }
            }
        }
        v
    }

    pub fn tick(&mut self) {
        let now = Instant::now();
        if self.toast.as_ref().is_some_and(|t| t.1 <= now) {
            self.toast = None;
            self.all();
        }
        if self.ack_at.is_some_and(|t| t <= now) {
            self.ack_at = None;
            let c = self.chan;
            let at_end = self.logs.get(&c).is_some_and(|l| l.loaded && l.scroll < 40.0);
            if self.focused && at_end && (self.d.unread(c) || self.d.mentions(c) > 0) {
                self.ack(c);
            }
        }
        if self.tidy_at.is_some_and(|t| t <= now) {
            self.tidy_at = None;
            self.fonts.trim();
            crate::give_back_memory();
        }
        if self.search_at.is_some_and(|t| t <= now) {
            self.fetch_grid(false);
        }
        let n = self.typing.len();
        self.typing.retain(|t| t.2 > now);
        if n != self.typing.len() {
            self.all();
        }
        if self.focused {
            let mut done: Vec<u64> = Vec::new();
            for (k, r) in std::mem::take(&mut self.anims) {
                let Some(a) = self.imgs.anim(k) else { continue };
                if !done.contains(&k) && a.next <= now {
                    a.step(now);
                    done.push(k);
                }
                if done.contains(&k) {
                    self.dirty = self.dirty.union(&r);
                }
                self.anims.push((k, r));
            }
        }
    }

    pub fn title(&self) -> String {
        let n: u32 = self.d.channels.keys().filter(|c| !self.d.muted(**c)).map(|c| self.d.mentions(*c)).sum();
        let base = if self.chan == 0 { "nyxr".into() } else { format!("{} - nyxr", self.d.chan_name(self.chan)) };
        if n > 0 {
            format!("({n}) {base}")
        } else {
            base
        }
    }
}

fn text_key(s: &str) -> Id {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn theme_mtime(name: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(theme::dir().join(format!("{name}.toml"))).ok()?.modified().ok()
}

fn edit_line(q: &mut String, e: &KeyIn) -> bool {
    match e.k {
        K::Back if e.ctrl => q.clear(),
        K::Back => {
            q.pop();
        }
        K::Char if !e.ctrl && !e.alt => q.push_str(&e.text),
        _ => return false,
    }
    true
}

pub fn emoji_token(e: &Emoji) -> String {
    format!("<{}:{}:{}>", if e.animated { "a" } else { "" }, e.name, e.id)
}

/// Adds or removes one person's reaction. Repeats of our own are ignored,
/// because the change was already shown when it was clicked.
fn react(m: &mut Message, e: &Emoji, mine: bool, add: bool) {
    let i = m.reactions.iter().position(|r| r.emoji == *e);
    match (i, add) {
        (Some(i), true) => {
            let r = &mut m.reactions[i];
            if !(mine && r.me) {
                r.count += 1;
                r.me |= mine;
            }
        }
        (None, true) => m.reactions.push(Reaction { emoji: e.clone(), count: 1, me: mine }),
        (Some(i), false) => {
            let r = &mut m.reactions[i];
            if mine && !r.me {
                return;
            }
            r.count = r.count.saturating_sub(1);
            r.me &= !mine;
            if r.count == 0 {
                m.reactions.remove(i);
            }
        }
        _ => {}
    }
}

/// Replaces `:name:` outside code, links and existing `<:name:id>` tokens.
fn shortcodes(s: &str, find: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut code = false;
    let mut i = 0;
    let mut prev = ' ';
    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        if c == '`' {
            code = !code;
        }
        if c == ':' && !code && !prev.is_alphanumeric() && prev != '<' && prev != '/' {
            if let Some(e) = s[i + 1..].find(':') {
                let name = &s[i + 1..i + 1 + e];
                let ok = name.len() > 1 && name.chars().all(|c| c.is_alphanumeric() || "_+-".contains(c));
                if let Some(r) = ok.then(|| find(name)).flatten() {
                    out += &r;
                    i += e + 2;
                    prev = ' ';
                    continue;
                }
            }
        }
        out.push(c);
        prev = c;
        i += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcodes_leave_code_links_and_tokens_alone() {
        let f = |n: &str| (n == "hi").then(|| "<:hi:1>".to_string());
        assert_eq!(
            shortcodes("a :hi: b:hi: `:hi:` <:hi:9> :no: :hi::hi:", &f),
            "a <:hi:1> b:hi: `:hi:` <:hi:9> :no: <:hi:1><:hi:1>"
        );
        assert_eq!(shortcodes("12:30:45 é: :", &f), "12:30:45 é: :");
    }

    #[test]
    fn own_reaction_is_counted_once() {
        let mut m = Message::default();
        let e = Emoji { name: "👍".into(), ..Default::default() };
        react(&mut m, &e, true, true);
        react(&mut m, &e, true, true);
        react(&mut m, &e, false, true);
        assert_eq!((m.reactions[0].count, m.reactions[0].me), (2, true));
        react(&mut m, &e, true, false);
        react(&mut m, &e, true, false);
        assert_eq!((m.reactions[0].count, m.reactions[0].me), (1, false));
        react(&mut m, &e, false, false);
        assert!(m.reactions.is_empty());
    }

    #[test]
    fn notification_rules() {
        let mut d = Data { me: User { id: 1, ..Default::default() }, ..Default::default() };
        d.channels.insert(5, Channel { id: 5, guild_id: 9, parent_id: 6, ..Default::default() });
        d.channels.insert(6, Channel { id: 6, guild_id: 9, kind: 4, ..Default::default() });
        let mut s =
            GuildSettings { guild_id: 9, message_notifications: 1, suppress_everyone: true, ..Default::default() };
        s.channel_overrides.insert("6".into(), Override { muted: true, message_notifications: Some(3) });
        d.gset.insert(9, s);
        assert!(d.muted(5));
        assert_eq!(d.level(&d.channels[&5].clone()), 1);
        let mut m = Message { guild_id: 9, mention_everyone: true, ..Default::default() };
        assert!(!d.pings_me(&m));
        m.mentions.push(User { id: 1, ..Default::default() });
        assert!(d.pings_me(&m));
    }
}
