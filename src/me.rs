//! The settings window: the own profile and status, looks, notifications, voice
//! and privacy.

use crate::admin::{ask, colour, data_url, req, Line, Listing};
use crate::app::*;
use crate::calls::Device;
use crate::canvas::{Canvas, Rect};
use crate::model::*;
use crate::net::Ev;
use crate::notify::Change;
use crate::talk::{NOISE, SOUNDS};
use crate::view::Face;
use cosmic_text::{Action, Attrs, Buffer, Edit, Editor, Family, Metrics, Motion, Shaping, Wrap};
use serde_json::{json, Value};

pub mod apps;
pub mod badges;
pub mod connections;
mod privacy;
mod status;
pub mod zone;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Profile,
    Status,
    Look,
    Chat,
    Alerts,
    Desktop,
    Voice,
    Keys,
    Privacy,
    Account,
    Apps,
    ProfileBadges,
    Connections,
    About,
    /// The own profile in one server.
    Here(Id),
}

pub(crate) const PAGES: [(&str, Page); 11] = [
    ("Profile", Page::Profile),
    ("Status", Page::Status),
    ("Look", Page::Look),
    ("Chat", Page::Chat),
    ("Notifications", Page::Alerts),
    ("Desktop", Page::Desktop),
    ("Voice", Page::Voice),
    ("Keys", Page::Keys),
    ("Privacy", Page::Privacy),
    ("Account", Page::Account),
    ("About", Page::About),
];

/// Switches that only matter on this computer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Flip {
    Chat(crate::view::display::Change),
    Animate,
    Notify,
    AppBadge,
    Tray,
    CloseToTray,
    Autostart,
    StartHidden,
    #[cfg(windows)]
    RegisterLinks,
    Preview,
    Clean,
    Echo,
    Lift,
    Icons,
    TabBar,
    QuickReactions,
    Reduce(crate::motion::Reduce),
    Streamer,
    Push,
    CallSounds,
    MessageSounds,
    AutoUpdate,
}

const STATUS: [(&str, &str); 4] =
    [("online", "Online"), ("idle", "Away"), ("dnd", "Do not disturb"), ("invisible", "Invisible")];

/// The fields of the form: their names here and at Fluxer.
const FIELDS: [(&str, &str); 4] = [
    ("Display name", "global_name"),
    ("Pronouns", "pronouns"),
    ("Colour, such as #9cbfae", "accent_color"),
    ("About me", "bio"),
];
const COLOUR: usize = 2;
const BIO: usize = 3;

/// The profile being edited.
pub struct Form {
    /// What Fluxer has.
    pub was: Account,
    eds: [Editor<'static>; 4],
    /// Where the text of each field is on screen.
    at: [Rect; 4],
    on: usize,
    reveal: bool,
    /// What was sent and isn't answered yet.
    sent: Option<[String; 4]>,
    /// The server this is the profile for, or 0 for everywhere.
    guild: Id,
    /// The profile everywhere, which shows where the server one is empty.
    base: Account,
    /// Which fields may be changed, and whether the banner may.
    may: [bool; 4],
    banner: bool,
}

fn values(a: &Account) -> [String; 4] {
    let hex = a.profile.accent_color.map_or(String::new(), |c| format!("#{c:06x}"));
    [a.user.global_name.clone(), a.profile.pronouns.clone(), hex, a.profile.bio.clone()]
}

/// The request that turns one set of values into the other.
fn changes(was: &[String; 4], now: &[String; 4]) -> Result<Value, &'static str> {
    let mut b = json!({});
    for (i, (_, key)) in FIELDS.iter().enumerate() {
        let v = now[i].trim();
        if v == was[i].trim() {
            continue;
        }
        b[*key] = match i {
            _ if v.is_empty() => Value::Null,
            COLOUR => json!(colour(v).ok_or("Write the colour like #9cbfae.")?),
            _ => json!(v),
        };
    }
    Ok(b)
}

impl Form {
    fn now(&self) -> [String; 4] {
        std::array::from_fn(|i| {
            self.eds[i].with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"))
        })
    }

    pub fn changed(&self) -> bool {
        changes(&values(&self.was), &self.now()).map_or(true, |b| b != json!({}))
    }

    /// The next field that may be written in, `by` places on.
    fn step(&self, by: usize) -> usize {
        (1..=4).map(|i| (self.on + i * by) % 4).find(|i| self.may[*i]).unwrap_or(self.on)
    }

    pub fn insert(&mut self, s: &str) {
        let s = if self.on == BIO { s.to_string() } else { s.replace('\n', " ") };
        self.eds[self.on].insert_string(&s, None);
        self.reveal = true;
    }
}

impl App {
    /// The form, while it is what the keyboard writes in.
    pub fn form(&mut self) -> Option<&mut Form> {
        match self.popup {
            Some(Popup::Settings { page: Page::Profile | Page::Here(_), .. }) => self.edits.as_mut(),
            _ => None,
        }
    }

    pub fn form_for(&mut self, was: Account) -> Form {
        let th = self.theme.clone();
        let attrs = Attrs::new().family(Family::Name(&th.fonts.ui));
        let eds = values(&was).map(|v| {
            let mut ed = Editor::new(Buffer::new(&mut self.fonts.fs, Metrics::new(14.0, 20.0)));
            ed.with_buffer_mut(|b| {
                b.set_wrap(Wrap::WordOrGlyph);
                b.set_text(&v, &attrs, Shaping::Advanced, None);
            });
            ed.action(&mut self.fonts.fs, Action::Motion(Motion::BufferEnd));
            ed
        });
        let base = was.clone();
        Form {
            was,
            eds,
            at: Default::default(),
            on: 0,
            reveal: false,
            sent: None,
            guild: 0,
            base,
            may: [true; 4],
            banner: true,
        }
    }

    /// The same form, with other values in it.
    fn reform(&mut self, old: &Form, was: Account) -> Form {
        let f = self.form_for(was);
        let on = if old.may[old.on] { old.on } else { f.on };
        Form { on, guild: old.guild, base: old.base.clone(), may: old.may, banner: old.banner, ..f }
    }

    pub fn undo_profile(&mut self) {
        if let Some(f) = self.edits.take() {
            self.edits = Some(self.reform(&f, f.was.clone()));
        }
    }

    /// The server whose profile page is open, even under a menu.
    fn here_open(&self) -> Option<Id> {
        match self.popup.as_ref().filter(|p| p.stays()).or(self.under.as_deref()) {
            Some(Popup::Settings { page: Page::Here(g), .. }) => Some(*g),
            _ => None,
        }
    }

    /// The own profile in a server came from Fluxer.
    pub fn here_came(&mut self, guild: Id, r: Result<Box<crate::here::Mine>, String>, say: &'static str) {
        if !say.is_empty() {
            self.say(say);
        }
        if self.here_open() != Some(guild) {
            return;
        }
        let m = match r {
            Ok(m) => *m,
            Err(e) => return self.say(e),
        };
        let member = m.there.guild_member.unwrap_or_default();
        let user = User { global_name: member.nick, avatar: member.avatar, ..m.account.user.clone() };
        let was = Account { user, profile: m.there.guild_member_profile.unwrap_or_default(), ..Default::default() };
        let styled = crate::here::passes(&self.net.http.per_server, &m.account.traits);
        let may = [self.may_nick(guild), true, styled, styled];
        let f = self.form_for(was);
        let on = may.iter().position(|m| *m).unwrap_or(1);
        let mut f = Form { on, guild, base: m.account, may, banner: styled, ..f };
        // Keep what was typed while the answer was on its way.
        if let Some(old) = self.edits.take().filter(|o| o.guild == guild) {
            let typed = old.sent.as_ref().map_or_else(|| old.changed(), |s| *s != old.now());
            if typed {
                f = Form { was: f.was, base: f.base, ..old };
                f.sent = None;
            }
        }
        self.edits = Some(f);
        self.all();
    }

    /// A change to the own profile in a server was answered.
    pub fn here_saved(&mut self, guild: Id, r: Result<&'static str, String>) {
        match r {
            Ok(say) => self.fetch_here(guild, say),
            Err(e) => {
                if let Some(f) = &mut self.edits {
                    f.sent = None;
                }
                self.say(e);
            }
        }
    }

    pub fn open_settings(&mut self, page: Page) {
        self.under = None;
        self.binding = None;
        let fresh = !matches!(self.popup, Some(Popup::Settings { .. }));
        self.gallery = None;
        self.popup = Some(Popup::Settings { page, scroll: 0.0, q: String::new() });
        if fresh && !self.edits.as_ref().is_some_and(|f| f.changed()) {
            self.edits = None;
        }
        if page == Page::Voice {
            self.find_devices();
        }
        self.profile_badges = None;
        if page == Page::ProfileBadges {
            self.profile_badges(None);
        }
        self.connections = None;
        if page == Page::Connections && !self.cfg.streamer && self.d.me.claimed != Some(false) {
            self.fetch_connections();
        }
        self.grants = None;
        if page == Page::Apps && !self.cfg.streamer {
            self.fetch_apps();
        }
        if page == Page::Account {
            self.devices = None;
            self.fetch_devices();
        }
        let wanted = match page {
            Page::Profile => Some(0),
            Page::Here(g) => Some(g),
            _ => None,
        };
        let Some(guild) = wanted else { return };
        if self.edits.as_ref().is_some_and(|f| f.guild != guild) {
            self.edits = None;
        }
        match self.edits {
            Some(_) => {}
            None if guild == 0 => self.net.side(|h| Some(Ev::Me(h.get("/users/@me").map(Box::new), ""))),
            None => self.fetch_here(guild, ""),
        }
    }

    pub fn me_came(&mut self, r: Result<Box<Account>, String>, say: &'static str) {
        // With a server's form open, only the account itself is news.
        if self.here_open().is_some() {
            match r {
                Ok(a) => self.user_up(a.user.clone()),
                Err(e) => return self.say(e),
            }
            if !say.is_empty() {
                self.say(say);
            }
            return;
        }
        let sent = self.edits.as_mut().and_then(|f| f.sent.take());
        match r {
            Ok(a) => {
                self.user_up(a.user.clone());
                // Keep what was typed while the answer was on its way.
                let keep = self.edits.as_ref().is_some_and(|f| match &sent {
                    Some(s) => *s != f.now(),
                    None => f.changed(),
                });
                match self.edits.as_mut().filter(|_| keep) {
                    Some(f) => f.was = *a,
                    None => self.edits = Some(self.form_for(*a)),
                }
                if !say.is_empty() {
                    self.say(say);
                }
            }
            Err(e) => self.say(e),
        }
        self.all();
    }

    pub fn user_up(&mut self, u: User) {
        if u.id == self.d.me.id {
            let known = self.d.me.nsfw_allowed;
            self.d.me = u.clone();
            // An answer that says nothing about it takes nothing away.
            self.d.me.nsfw_allowed = u.nsfw_allowed.or(known);
            self.check_entry();
        }
        // Names and pictures in messages are looked up by person.
        for m in self.logs.values_mut().flat_map(|l| &mut l.msgs).filter(|m| m.author.id == u.id && m.webhook_id == 0) {
            m.author = u.clone();
        }
        self.d.users.insert(u.id, u);
        self.lay.clear();
        self.all();
    }

    pub fn save_profile(&mut self) {
        let Some(f) = self.edits.as_mut().filter(|f| f.sent.is_none()) else { return };
        let now = f.now();
        match changes(&values(&f.was), &now) {
            Ok(b) if b == json!({}) => {}
            Ok(mut b) => {
                f.sent = Some(now);
                let guild = f.guild;
                if guild == 0 {
                    return self.net.side(move |h| Some(Ev::Me(patch_me(h, b), "Profile saved.")));
                }
                if let Some(v) = b.as_object_mut().and_then(|o| o.remove("global_name")) {
                    b["nick"] = v;
                }
                self.patch_here(guild, b, "Profile saved.");
            }
            Err(e) => self.say(e),
        }
    }

    pub fn new_picture(&mut self, which: &'static str, file: &str, data: &[u8]) {
        match data_url(file, data) {
            Ok(i) => self.set_picture(which, json!(i)),
            Err(e) => self.say(e),
        }
    }

    pub fn set_picture(&mut self, which: &'static str, v: Value) {
        if let Some(g) = self.here_open() {
            return self.here_picture(which, g, v);
        }
        self.say("Changing your profile");
        self.net.side(move |h| {
            let mut b = json!({});
            b[which] = v;
            Some(Ev::Me(patch_me(h, b), "Profile changed."))
        });
    }

    pub fn flip(&mut self, f: Flip) {
        match f {
            Flip::Chat(change) => self.chat_change(change),
            Flip::Animate => {
                self.cfg.animate = !self.cfg.animate;
                self.imgs.clear();
                self.lay.clear();
            }
            Flip::AutoUpdate => self.toggle_updates(),
            Flip::Notify => self.cfg.notify = !self.cfg.notify,
            Flip::AppBadge => self.cfg.app_badge = !self.cfg.app_badge,
            Flip::Tray => self.cfg.tray = !self.cfg.tray,
            Flip::CloseToTray => self.cfg.close_to_tray = !self.cfg.close_to_tray,
            Flip::Autostart => {
                let on = !self.cfg.autostart;
                if !self.headless && crate::os::startup::set(on).is_err() {
                    return self.say("Couldn't change login startup. Check your account permissions.");
                }
                self.cfg.autostart = on;
            }
            Flip::StartHidden => self.cfg.start_hidden = !self.cfg.start_hidden,
            #[cfg(windows)]
            Flip::RegisterLinks => {
                if self.headless {
                    return;
                }
                return self.say(if crate::os::instance::register().is_ok() {
                    "Choose nyxr for FLUXER in Windows Settings under Default apps."
                } else {
                    "Couldn't register nyxr. Check your account permissions."
                });
            }
            Flip::Preview => self.cfg.preview = !self.cfg.preview,
            Flip::Clean => self.set_clean(),
            Flip::Echo => self.set_echo(),
            Flip::Lift => {
                self.cfg.lift = !self.cfg.lift;
                self.set_playback();
            }
            Flip::Icons => self.cfg.icons = !self.cfg.icons,
            Flip::TabBar => self.cfg.tab_bar = !self.cfg.tab_bar,
            Flip::QuickReactions => self.cfg.quick_reactions = !self.cfg.quick_reactions,
            Flip::Reduce(choice) => self.set_motion(choice),
            Flip::Streamer => {
                self.cfg.streamer = !self.cfg.streamer;
                self.d.streamer = self.cfg.streamer;
                if self.cfg.streamer {
                    // A menu can still contain an app, account or invite name from before the shortcut.
                    if matches!(self.popup, Some(Popup::Menu { .. })) {
                        self.act(Act::Close);
                    }
                    self.motion.forget_popup();
                } else if let Some(Popup::Settings { page, .. }) = self.popup {
                    // These pages skip their requests while hidden.
                    if matches!(page, Page::Apps | Page::Connections | Page::ProfileBadges) {
                        self.open_settings(page);
                    }
                }
                self.offer();
                self.all();
                self.lay.clear();
            }
            Flip::Push => self.set_push(),
            Flip::CallSounds => self.cfg.call_sounds = !self.cfg.call_sounds,
            Flip::MessageSounds => self.cfg.message_sounds = !self.cfg.message_sounds,
        }
        self.cfg.save();
    }

    // ---- input ----

    pub fn form_key(&mut self, e: KeyIn) {
        let Some(f) = self.edits.as_mut() else { return };
        f.reveal = true;
        match e.k {
            K::Tab => {
                f.on = f.step(if e.shift { 3 } else { 1 });
            }
            K::Enter if f.on != BIO || e.ctrl => return self.save_profile(),
            _ => match edit_key(&mut f.eds[f.on], &mut self.fonts, &e, f.on == BIO) {
                Edited::Copied(t) | Edited::Changed(Some(t)) => self.copy(&t),
                _ => {}
            },
        }
        self.all();
    }

    pub fn press_field(&mut self, i: usize) {
        let (x, y) = self.mouse;
        let Some(r) = self.edits.as_ref().map(|f| f.at[i]) else { return };
        let n = self.presses();
        if let Some(f) = self.edits.as_mut() {
            f.on = i;
            press_text(&mut f.eds[i], &mut self.fonts.fs, (x - r.x, y - r.y), n);
        }
    }

    pub fn drag_field(&mut self, x: i32, y: i32) {
        if self.form().is_none() {
            return;
        }
        if let Some(f) = self.edits.as_mut() {
            let r = f.at[f.on];
            f.eds[f.on].action(&mut self.fonts.fs, Action::Drag { x: x - r.x, y: y - r.y });
            self.dirty = self.dirty.union(&r);
        }
    }

    // ---- pages ----

    fn set(&self, b: Value) -> Act {
        Act::Do(Box::new(req("PATCH", "/users/@me/settings".into(), b, "")))
    }

    fn ask_doing(&self) -> Act {
        let q = &self.d.set.custom_status.text;
        let r = req("PATCH", "/users/@me/settings".into(), json!({}), "");
        ask("What are you doing?".into(), q, "Status text", "custom_status", r)
    }

    /// The menu on the own name.
    pub fn me_items(&self) -> Vec<(String, Act)> {
        let mut v: Vec<(String, Act)> = vec![
            ("View profile".into(), Act::FullProfile(self.d.me.id)),
            ("Edit profile".into(), Act::Settings(Page::Profile)),
            ("Set a status text".into(), self.ask_doing()),
        ];
        if !self.d.set.custom_status.empty() {
            v.push(("Clear custom status".into(), self.set(json!({"custom_status": null}))));
        }
        v.push(("Status and duration".into(), Act::Settings(Page::Status)));
        for (id, name) in STATUS.iter().filter(|s| s.0 != self.d.set.status) {
            v.push((format!("Appear as {}", name.to_lowercase()), self.appear(id)));
        }
        v.push(("Settings".into(), Act::Settings(Page::Look)));
        v.push(("Copy user ID".into(), Act::CopyText(self.d.me.id.to_string())));
        v
    }

    /// What to show under the own name: the status text.
    pub fn my_status(&self) -> String {
        if self.cfg.streamer {
            return "Streamer mode".into();
        }
        // The mark on the picture says the same as "Online" or "Away" would.
        match self.d.set.status.as_str() {
            "invisible" if self.d.set.custom_status.empty() => "Invisible".into(),
            _ => self.d.set.custom_status.label(),
        }
    }

    fn listing(&self, page: Page, q: &str) -> Listing {
        let head = |s: &str| Line { text: s.into(), head: true, ..Default::default() };
        let switch =
            |s: &str, on: bool, act: Act| Line { text: s.into(), on: Some(on), main: Some(act), ..Default::default() };
        let s = &self.d.set;
        let mut v = Vec::new();
        let mut note = String::new();
        match page {
            Page::Profile | Page::Here(_) => {}
            Page::Chat => return self.cfg.display.listing(self.size.0 < self.px(500.0)),
            Page::Keys => return self.key_lines(q),
            Page::Status => v = self.status_lines(),
            Page::Look => {
                v.push(head("Buttons and pictures"));
                v.push(switch("Icons instead of words", self.cfg.icons, Act::Flip(Flip::Icons)));
                v.push(switch("Always show channel tabs", self.cfg.tab_bar, Act::Flip(Flip::TabBar)));
                v.push(switch(
                    "Quick reactions on messages",
                    self.cfg.quick_reactions,
                    Act::Flip(Flip::QuickReactions),
                ));
                let shapes = [("Theme", Faces::Theme), ("Round", Faces::Round), ("Square", Faces::Square)];
                let chosen = self.cfg.faces as usize;
                let mut pictures = Line { text: "Profile pictures".into(), ..Default::default() };
                if self.size.0 < self.px(400.0) {
                    let menu = shapes.map(|(s, f)| (s.into(), Act::Faces(f))).into();
                    pictures.acts.push((shapes[chosen].0, Act::More(menu)));
                } else {
                    pictures.acts = shapes.map(|(s, f)| (s, Act::Faces(f))).into();
                    pictures.chosen = Some(chosen);
                }
                v.push(pictures);
                v.push(head("Size"));
                for (what, _) in SIZES {
                    let text = match what {
                        Sz::Zoom => "Everything",
                        Sz::Text => "Message text",
                        Sz::Emoji => "Emoji",
                        Sz::Reactions => "Reactions",
                    };
                    v.push(Line {
                        text: text.into(),
                        sub: format!("{}%", self.cfg.sizes[what as usize]),
                        acts: vec![
                            ("Smaller", Act::Size(what, -1)),
                            ("Reset", Act::Size(what, 0)),
                            ("Larger", Act::Size(what, 1)),
                        ],
                        ..Default::default()
                    });
                }
                v.push(head("Movement"));
                use crate::motion::Reduce;
                let reduce = |v| Act::Flip(Flip::Reduce(v));
                v.push(Line {
                    text: "Reduce motion".into(),
                    acts: vec![
                        ("As the system", reduce(Reduce::System)),
                        ("On", reduce(Reduce::On)),
                        ("Off", reduce(Reduce::Off)),
                    ],
                    chosen: Some(self.cfg.reduce as usize),
                    ..Default::default()
                });
                v.push(switch("Play GIFs, stickers and moving emoji", self.cfg.animate, Act::Flip(Flip::Animate)));
            }
            Page::Desktop => {
                v.push(head("Window"));
                v.push(switch("Show a tray icon", self.cfg.tray, Act::Flip(Flip::Tray)));
                if self.cfg.tray {
                    v.push(switch("Close to the tray", self.cfg.close_to_tray, Act::Flip(Flip::CloseToTray)));
                    note = "Without a tray, closing the window quits nyxr.".into();
                }
                #[cfg(windows)]
                v.push(Line {
                    text: "Fluxer links".into(),
                    acts: vec![("Register nyxr", Act::Flip(Flip::RegisterLinks))],
                    ..Default::default()
                });
                v.push(head("Login"));
                v.push(switch("Start nyxr when I sign in", self.cfg.autostart, Act::Flip(Flip::Autostart)));
                if self.cfg.autostart && self.cfg.tray {
                    v.push(switch("Start in the tray", self.cfg.start_hidden, Act::Flip(Flip::StartHidden)));
                }
            }
            Page::Alerts => {
                v.push(head("On this computer"));
                v.push(switch("Show notifications", self.cfg.notify, Act::Flip(Flip::Notify)));
                v.push(switch("Show what the message says", self.cfg.preview, Act::Flip(Flip::Preview)));
                v.push(switch("Show unread count on the app icon", self.cfg.app_badge, Act::Flip(Flip::AppBadge)));
                if s.status == "dnd" {
                    note = "You are set to Do not disturb, so nothing is shown.".into();
                }
                v.push(head("Sounds"));
                v.push(switch("With notifications", self.cfg.message_sounds, Act::Flip(Flip::MessageSounds)));
                v.push(switch("In calls", self.cfg.call_sounds, Act::Flip(Flip::CallSounds)));
                if self.cfg.message_sounds || self.cfg.call_sounds {
                    v.push(Line { text: "How loud".into(), slide: Some(SOUNDS), ..Default::default() });
                }
                v.push(head("Servers"));
                for g in &self.d.guilds {
                    let set = self.d.gset.get(&g.id);
                    let muted = set.is_some_and(|s| s.muted && !s.mute_config.over());
                    let level = self.d.server_level(g.id) as usize;
                    let to = |n| Act::Notify(g.id, 0, Change::Level(n));
                    v.push(Line {
                        text: g.name.clone(),
                        sub: if muted { "muted" } else { "" }.into(),
                        // "Mute" is first, so that the others stay in line.
                        acts: vec![
                            if muted {
                                ("Unmute", Act::Notify(g.id, 0, Change::Unmute))
                            } else {
                                ("Mute", Act::Silence(g.id, 0))
                            },
                            ("All", to(0)),
                            ("Mentions", to(1)),
                            ("Nothing", to(2)),
                            ("More", Act::ServerAlerts(g.id)),
                        ],
                        chosen: Some(level + 1),
                        ..Default::default()
                    });
                }
            }
            Page::Voice => {
                v.push(head("Your voice"));
                v.push(switch("Take the noise out of my microphone", self.cfg.clean, Act::Flip(Flip::Clean)));
                if self.cfg.clean {
                    v.push(Line { text: "How much of it".into(), slide: Some(NOISE), ..Default::default() });
                }
                v.push(switch("Keep the sound of my speakers out of it", self.cfg.echo, Act::Flip(Flip::Echo)));
                v.extend(self.talk_rows());
                v.push(head("What you hear"));
                v.push(Line { text: "Call volume".into(), slide: Some(crate::talk::OUTPUT), ..Default::default() });
                v.push(switch("Make quiet voices louder", self.cfg.lift, Act::Flip(Flip::Lift)));
                for (title, mic, now) in [("Microphone", true, &self.cfg.mic), ("Speakers", false, &self.cfg.out)] {
                    v.push(head(title));
                    let device = |id: &str, name: &str| {
                        let d = Device { mic, id: id.into(), name: name.into() };
                        switch(name, *now == id, Act::Device(Box::new(d)))
                    };
                    v.push(device("", "Whatever the system uses"));
                    let found = || self.voice.devices.iter().filter(|d| d.mic == mic);
                    v.extend(found().map(|d| device(&d.id, &d.name)));
                    if !now.is_empty() && !found().any(|d| d.id == *now) {
                        let gone = !self.voice.devices.is_empty();
                        v.push(device(now, &if gone { format!("{now} (not plugged in)") } else { now.clone() }));
                    }
                }
            }
            Page::Privacy => {
                v.push(head("Streamer mode on this computer"));
                let text = "Hide details, notes and invite links. Mute alerts.";
                v.push(switch(text, self.cfg.streamer, Act::Flip(Flip::Streamer)));
                v.push(head("Who sees your whole profile"));
                for (n, name) in [
                    (0, "Friends and everyone you share a server with"),
                    (1, "Friends and people in shared servers of up to 200"),
                    (2, "Only friends"),
                ] {
                    v.push(switch(name, s.profile_privacy == n, self.set(json!({"profile_privacy": n}))));
                }
                v.push(head("Who can send you a friend request"));
                let f = s.friend_source_flags;
                for (bit, name) in [(4, "Everyone"), (1, "Friends of friends"), (2, "People from shared servers")] {
                    let mut l = switch(name, f & (bit | 4) != 0, self.set(json!({"friend_source_flags": f ^ bit})));
                    if bit != 4 && f & 4 != 0 {
                        l.main = None;
                    }
                    v.push(l);
                }
                self.message_lines(&mut v);
                for (name, key, off) in [
                    ("Members of servers you join later", "default_guilds_restricted", s.default_guilds_restricted),
                    (
                        "Bots in servers you join later",
                        "bot_default_guilds_restricted",
                        s.bot_default_guilds_restricted,
                    ),
                ] {
                    v.push(switch(name, !off, self.set(json!({key: !off}))));
                }
                let blocked = Act::Friends(crate::friends::Circle::Blocked);
                return (note, vec![("Blocked people", blocked)], v);
            }
            Page::About => {
                v.push(Line {
                    text: format!("nyxr {}", crate::updates::VERSION),
                    acts: vec![("What's new", Act::News(false))],
                    ..Default::default()
                });
                if self.updates.enabled() {
                    v.push(switch("Automatic updates", self.cfg.auto_update, Act::Flip(Flip::AutoUpdate)));
                    let mut line = Line::default();
                    if let Some(news) = &self.updates.news {
                        line.text = format!(
                            "nyxr {} is {}",
                            news.version,
                            if self.updates.ready() { "ready" } else { "available" }
                        );
                    } else if self.updates.checking {
                        line.text = "Checking GitHub…".into();
                    } else {
                        line.text = "Updates from GitHub".into();
                    }
                    if !self.updates.checking && !self.updates.ready() {
                        line.acts.push(("Check now", Act::CheckUpdates));
                    }
                    v.push(line);
                }
            }
            Page::Apps => return self.apps_listing(),
            Page::ProfileBadges => return self.badge_listing(),
            Page::Connections => return self.connections_listing(),
            Page::Account => {
                let id = self.d.me.id.to_string();
                let web = self.net.http.web.clone();
                v.push(Line {
                    text: "Signed in as".into(),
                    sub: self.handle_of(&self.d.me),
                    acts: vec![("Copy", Act::CopyText(self.d.me.handle()))],
                    ..Default::default()
                });
                v.push(Line {
                    text: "User ID".into(),
                    sub: id.clone(),
                    acts: vec![("Copy", Act::CopyText(id))],
                    ..Default::default()
                });
                v.push(Line {
                    text: "Username, email, password, two-step login".into(),
                    acts: vec![("Open Fluxer", Act::Url(web))],
                    ..Default::default()
                });
                v.push(Line {
                    text: "Authorized apps".into(),
                    acts: vec![("Manage", Act::Settings(Page::Apps))],
                    ..Default::default()
                });
                if self.d.me.claimed != Some(false) {
                    v.push(Line {
                        text: "Linked accounts".into(),
                        acts: vec![("Manage", Act::Settings(Page::Connections))],
                        ..Default::default()
                    });
                }
                v.push(Line {
                    text: "This device".into(),
                    acts: vec![("Sign out", Act::AskLogout)],
                    ..Default::default()
                });
                v.extend(self.device_lines());
            }
        }
        (note, vec![], v)
    }

    // ---- drawing ----

    pub fn settings_view(&mut self, cv: &mut Canvas, page: Page, scroll: f32, q: &str) -> f32 {
        let on = |p| {
            p == page
                || p == Page::Profile && matches!(page, Page::Here(_) | Page::ProfileBadges)
                || p == Page::Account && matches!(page, Page::Apps | Page::Connections)
        };
        let tabs = PAGES.iter().map(|&(s, p)| (s, Act::Settings(p), on(p))).collect();
        let mut area = self.shell(cv, "Settings", tabs);
        if page == Page::Keys {
            let h = self.px(34.0);
            self.field(cv, Rect { h, ..area }, q, "Find an action or key");
            let top = h + self.px(8.0);
            area.y += top;
            area.h -= top;
        }
        if !matches!(page, Page::Profile | Page::Here(_)) {
            let area = if page == Page::Chat { self.chat_sample(cv, area) } else { area };
            let list = self.listing(page, q);
            let list = if page == Page::Look { self.look_list(area.w, list) } else { list };
            return self.rows_view(cv, area, list, scroll);
        }
        let c = self.theme.colors.clone();
        let Some(mut f) = self.edits.take() else {
            self.txt(cv, "Loading", area.x, area.y + self.px(16.0), area.w, Face::Ui, c.muted);
            return 0.0;
        };
        let scroll = self.form_view(cv, area, &mut f, scroll);
        self.edits = Some(f);
        scroll
    }

    fn form_view(&mut self, cv: &mut Canvas, area: Rect, f: &mut Form, scroll: f32) -> f32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let pad = self.px(14.0);
        let footer = f.sent.is_some() || f.changed();
        let foot = if footer { self.px(44.0) } else { 0 };
        let view = Rect::new(area.x, area.y, area.w, area.h - foot);
        let card = self.px(300.0);
        let wide = area.w > card + self.px(320.0);
        let fw = if wide { area.w - card - 2 * pad } else { area.w };
        let size = t.fonts.size * self.scale;
        let lh = (size * 1.45).round() as i32;
        let (gap, label, inner) = (self.px(10.0), self.px(20.0), self.px(8.0));
        let bio_h = 6 * lh + 2 * inner;
        let one = lh + 2 * inner;
        let local = f.guild == 0 && !self.cfg.streamer && f.was.may_customize(&self.net.http);
        let pics = (1 + i32::from(f.banner) + i32::from(local)) * self.px(34.0) + gap;
        let title = if f.guild == 0 { 0 } else { self.px(58.0) };
        let mut total = title + pics;
        let mut scroll = scroll;
        for i in (0..4).filter(|i| f.may[*i]) {
            let top = total;
            total += label + gap + if i == BIO { bio_h } else { one };
            // Typing can bring up Save over the very field being edited.
            if f.reveal && f.on == i {
                scroll = scroll.min(top as f32).max((total - view.h) as f32);
            }
        }
        f.reveal = false;
        let scroll = scroll.min((total - view.h).max(0) as f32);
        let old = cv.push_clip(view);
        let mut y = view.y - scroll as i32;
        if f.guild != 0 {
            let server = self.d.guild(f.guild).map(|g| g.name.clone()).unwrap_or_default();
            let bw = self.tw("Everywhere", Face::Ui) + self.px(24.0);
            let b = Rect::new(view.x + fw - bw, y, bw, self.px(30.0));
            self.button_in(cv, view, b, "Everywhere", Act::Settings(Page::Profile));
            self.txt(cv, &format!("Your profile in {server}"), view.x, y + b.h / 2, fw - bw, Face::Name, c.bright);
            y += self.px(34.0);
            let hint = "What is left empty shows as it does everywhere.";
            self.txt(cv, hint, view.x, y + label / 2, fw, Face::Small, c.muted);
            y += self.px(24.0);
        }
        let avatar = !f.was.user.avatar.is_empty();
        let banner = f.banner && !f.was.profile.banner.is_empty();
        let bw = self.px(84.0).min(fw / 3);
        let change = view.x + fw - if avatar || banner { 2 * bw } else { bw };
        for (name, which, has) in
            [("Picture", "avatar", avatar), ("Banner", "banner", banner)].into_iter().take(1 + usize::from(f.banner))
        {
            let h = self.px(30.0);
            self.txt(cv, name, view.x, y + h / 2, fw / 3, Face::Ui, c.text);
            let b = Rect::new(change, y, bw, h);
            self.button_in(cv, view, b, "Change", Act::Picture(which));
            if has {
                let act = Act::NoPicture(which, false);
                self.button_in(cv, view, Rect::new(b.right(), y, bw, h), "Remove", act);
            }
            y += self.px(34.0);
        }
        if local {
            let b = Rect::new(view.x, y, self.px(140.0), self.px(30.0));
            self.button_in(cv, view, b, "Local time", Act::Zone(zone::Action::Open));
            let b = Rect::new(b.right(), y, self.px(100.0), b.h);
            self.button_in(cv, view, b, "Badges", Act::Settings(Page::ProfileBadges));
            y += self.px(34.0);
        }
        y += gap;
        for (i, (name, _)) in FIELDS.iter().enumerate().filter(|x| f.may[x.0]) {
            let name = if i == 0 && f.guild != 0 { "Nickname here" } else { name };
            self.txt(cv, name, view.x, y + label / 2, fw, Face::Small, c.muted);
            y += label;
            let h = if i == BIO { bio_h } else { one };
            let r = Rect::new(view.x, y, fw, h);
            let on = f.on == i;
            let edge = if on { c.accent } else { c.border };
            cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), edge, c.input);
            let text = r.inset(inner);
            let ed = &mut f.eds[i];
            ed.with_buffer_mut(|b| {
                b.set_metrics(Metrics::new(size, lh as f32));
                b.set_size(Some(text.w as f32), None);
            });
            ed.shape_as_needed(&mut self.fonts.fs, false);
            // Keep the cursor in view.
            let (_, cy) = ed.cursor_position().unwrap_or((0, 0));
            let off = (cy + lh - text.h).max(0);
            f.at[i] = Rect::new(text.x, text.y - off, text.w, text.h + off);
            let clip = cv.push_clip(text.inset(-self.px(2.0)));
            self.draw_editor(cv, ed, (text.x, text.y - off), on && self.focused);
            cv.clip = clip;
            self.on(r.intersect(&view), Act::Field(i));
            y += h + gap;
        }
        if wide {
            let r = Rect::new(view.right() - card, view.y, card, view.h);
            self.preview(cv, r, f);
        }
        cv.clip = old;

        let y = area.bottom() - foot + self.px(8.0);
        let h = self.px(32.0);
        if f.sent.is_some() {
            self.txt(cv, "Saving", area.x, y + h / 2, fw, Face::Ui, c.muted);
        } else if footer {
            let w = self.px(90.0).min(area.w / 2);
            if area.w - 2 * w > self.tw("Not saved yet", Face::Ui) {
                self.txt(cv, "Not saved yet", area.x, y + h / 2, area.w - 2 * w, Face::Ui, c.muted);
            }
            self.button(cv, Rect::new(area.right() - w, y, w, h), "Save", Act::SaveProfile, true);
            self.button(cv, Rect::new(area.right() - 2 * w, y, w, h), "Undo", Act::UndoProfile, false);
        }
        scroll
    }

    /// The card others will see, with what is in the form.
    fn preview(&mut self, cv: &mut Canvas, r: Rect, f: &Form) {
        let [name, pronouns, hex, bio] = f.now();
        let accent_color = colour(&hex).filter(|_| !hex.trim().is_empty());
        let written = ProfileData { bio, pronouns, accent_color, banner: f.was.profile.banner.clone() };
        let (user, user_profile, there) = if f.guild == 0 {
            let user = User { global_name: name.trim().into(), ..f.was.user.clone() };
            (user, written, None)
        } else {
            let mut user = f.base.user.clone();
            if !name.trim().is_empty() {
                user.global_name = name.trim().into();
            }
            (user, f.base.profile.clone(), Some(written))
        };
        let name = Some((user.display().to_string(), f.guild));
        let profile = Profile { user, user_profile, guild_member_profile: there, ..Default::default() };
        let data = Some(Ok(Box::new(profile)));
        let sheet = Sheet { user: self.d.me.id, at: (0, 0), full: false, tab: 0, scroll: 0.0, data, quick: None };
        self.preview_card(cv, r, &sheet, name);
    }

    fn button_in(&mut self, cv: &mut Canvas, view: Rect, r: Rect, s: &str, act: Act) {
        let n = self.hits.len();
        self.button(cv, r, s, act, false);
        // Scrolled away, it must not catch clicks.
        for h in &mut self.hits[n..] {
            h.r = h.r.intersect(&view);
        }
    }
}

fn patch_me(h: &crate::net::Http, b: Value) -> Result<Box<Account>, String> {
    let r = h.call("PATCH", "/users/@me", Some(b))?;
    serde_json::from_slice(&r).map(Box::new).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_changed_is_sent() {
        let a: Account = serde_json::from_str(
            r#"{"id":"7","username":"nyx","discriminator":"0042","global_name":"Nyx","bio":"hi","pronouns":null,"accent_color":255}"#,
        )
        .unwrap();
        assert_eq!(a.user.handle(), "nyx#0042");
        let was = values(&a);
        assert_eq!(was, ["Nyx", "", "#0000ff", "hi"].map(String::from));
        assert_eq!(changes(&was, &was), Ok(json!({})));
        let now = ["Nyx ", "they/them", "", ""].map(String::from);
        assert_eq!(changes(&was, &now), Ok(json!({"pronouns": "they/them", "accent_color": null, "bio": null})));
        let bad = ["Nyx", "", "blue", "hi"].map(String::from);
        assert!(changes(&was, &bad).is_err());
    }

    #[test]
    fn an_empty_status_is_cleared() {
        assert_eq!(CustomStatus::default().wire(), Value::Null);
        let s = CustomStatus { text: "out".into(), ..Default::default() };
        assert_eq!(s.wire(), json!({"text": "out", "expires_at": null, "emoji_id": null, "emoji_name": null}));
    }

    #[test]
    fn account_instructions_fit_beside_their_actions() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, Config::load(), 1.5);
        a.headless = true;
        a.resize(800, 600, 1.5);
        a.connections = Some(Ok(vec![]));
        for theme in ["wired", "print"] {
            a.set_theme(theme);
            let room = a.size.0 - 4 * a.px(crate::view::EDGE);
            let (_, _, account) = a.listing(Page::Account, "");
            let website = account.iter().find(|r| matches!(r.acts.first(), Some((_, Act::Url(_))))).unwrap();
            let button = a.tw(website.acts[0].0, Face::Small) + a.px(24.0);
            assert!(a.tw(&website.text, Face::Ui) + button <= room);
            let (_, _, links) = a.listing(Page::Connections, "");
            for line in links {
                let font = if line.head { Face::Name } else { Face::Ui };
                assert!(a.tw(&line.text, font) <= room);
            }
        }
    }
}
