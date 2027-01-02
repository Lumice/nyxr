//! The settings window: the own profile and status, looks, notifications, voice
//! and privacy.

use crate::admin::{ask, colour, data_url, heading, req, Line, Listing, Mark};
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
    Interface,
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
    /// The settings that match what is typed.
    Find,
    /// The own profile in one server.
    Here(Id),
}

pub(crate) const PAGES: [(&str, Page); 12] = [
    ("Profile", Page::Profile),
    ("Status", Page::Status),
    ("Privacy", Page::Privacy),
    ("Account", Page::Account),
    ("Look", Page::Look),
    ("Interface", Page::Interface),
    ("Chat", Page::Chat),
    ("Notifications", Page::Alerts),
    ("Voice", Page::Voice),
    ("Keys", Page::Keys),
    ("Desktop", Page::Desktop),
    ("About", Page::About),
];

/// Switches that only matter on this computer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Flip {
    Chat(crate::view::display::Change),
    Animate,
    Notify,
    AppBadge,
    #[cfg(target_os = "android")]
    Stay,
    #[cfg(target_os = "android")]
    Alerts,
    Background,
    Tabs,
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
    InboxLeft,
    InboxRight,
    Reduce(crate::motion::Reduce),
    Streamer,
    Push,
    CallSounds,
    FluxerSounds,
    MessageSounds,
    AutoUpdate,
    Trouble,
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
    pub(crate) on: usize,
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

    pub fn insert(&mut self, pages: &mut crate::undo::Pages, s: &str) {
        let s = if self.on == BIO { s.to_string() } else { s.replace('\n', " ") };
        pages.put(&mut self.eds[self.on], &s);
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
        self.remember_theme();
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
        self.shelf.forget_profile(u.id);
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

    #[cfg(target_os = "linux")]
    fn ask_background(&mut self, flip: Flip, autostart: bool) {
        if self.background_request.is_some() {
            return;
        }
        let tx = self.net.desktop.clone();
        if !crate::net::spawn("background portal", move || {
            tx(Ev::Background(crate::os::startup::request(autostart, flip == Flip::CloseToTray)));
        }) {
            return self.say("Couldn't ask the desktop for background access.");
        }
        self.background_request = Some((flip, autostart));
        self.all();
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn background_came(&mut self, result: Result<crate::os::startup::Background, String>) {
        let Some((flip, wanted)) = self.background_request.take() else { return };
        self.all();
        let grant = match result {
            Ok(grant) => grant,
            Err(why) => return self.say(why),
        };
        self.cfg.autostart = grant.autostart;
        self.cfg.flatpak_background = grant.allowed;
        if flip == Flip::CloseToTray {
            self.cfg.close_to_tray = grant.allowed;
        }
        self.cfg.save();
        if let Some(why) = grant.notice {
            self.say(why);
        } else if flip == Flip::CloseToTray && !grant.allowed {
            self.say("The desktop didn't allow nyxr to stay in the tray.");
        } else if wanted != grant.autostart {
            self.say(if wanted {
                "The desktop didn't allow nyxr to start at login."
            } else {
                "The desktop didn't turn off login startup."
            });
        }
    }

    pub fn flip(&mut self, f: Flip) {
        #[cfg(target_os = "linux")]
        if !self.headless && crate::os::flatpak() {
            match f {
                Flip::Autostart => return self.ask_background(f, !self.cfg.autostart),
                Flip::CloseToTray if self.background_request.is_some() => return,
                Flip::CloseToTray if !self.cfg.closes_to_tray() => return self.ask_background(f, self.cfg.autostart),
                _ => {}
            }
        }
        match f {
            Flip::Chat(change) => {
                self.chat_change(change);
                if matches!(change, crate::view::display::Change::Translate) {
                    if let Err(why) = self.cfg.save_translation_switch() {
                        self.cfg.display.translate = false;
                        self.say(format!("Couldn't save the Google translation setting: {why}"));
                    }
                    return;
                }
            }
            Flip::Animate => {
                self.cfg.animate = !self.cfg.animate;
                self.imgs.clear();
                self.lay.clear();
            }
            Flip::AutoUpdate => self.toggle_updates(),
            Flip::Notify => self.cfg.notify = !self.cfg.notify,
            #[cfg(target_os = "android")]
            Flip::Stay => crate::os::toggle_stay(),
            #[cfg(target_os = "android")]
            Flip::Alerts => crate::os::alert_settings(),
            Flip::AppBadge => self.cfg.app_badge = !self.cfg.app_badge,
            Flip::Background => self.cfg.background = !self.cfg.background,
            Flip::Tabs => self.cfg.account_tabs = !self.cfg.account_tabs,
            Flip::Tray => self.cfg.tray = !self.cfg.tray,
            Flip::CloseToTray => self.cfg.close_to_tray = !self.cfg.closes_to_tray(),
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
            Flip::InboxLeft => self.cfg.inbox_buttons[0] ^= true,
            Flip::InboxRight => self.cfg.inbox_buttons[1] ^= true,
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
            Flip::FluxerSounds => {
                self.cfg.fluxer_sounds = !self.cfg.fluxer_sounds;
                self.try_sounds();
            }
            Flip::MessageSounds => self.cfg.message_sounds = !self.cfg.message_sounds,
            Flip::Trouble => {
                self.cfg.trouble = !self.cfg.trouble;
                crate::trace::set(self.cfg.trouble);
                self.all();
            }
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
        v.push(("Switch account".into(), Act::Accounts(crate::accounts::Do::List)));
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
        let switch =
            |s: &str, on: bool, act: Act| Line { text: s.into(), on: Some(on), main: Some(act), ..Default::default() };
        // One row of a list, of which only one or any number can be on.
        let one = |s: &str, on: bool, act: Act| Line { mark: Mark::One, ..switch(s, on, act) };
        let many = |s: &str, on: bool, act: Act| Line { mark: Mark::Many, ..switch(s, on, act) };
        let hint = |l: Line, s: &str| Line { hint: s.into(), ..l };
        let slide = |s: &str, u: Id| Line { text: s.into(), slide: Some(u), ..Default::default() };
        let row = |s: &str, now: String, acts| Line { text: s.into(), now, acts, ..Default::default() };
        let s = &self.d.set;
        let mut v = Vec::new();
        let mut note = String::new();
        match page {
            Page::Profile | Page::Here(_) => {}
            Page::Find => return self.find_lines(q),
            Page::Chat => return self.cfg.display.listing(),
            Page::Keys => return self.key_lines(q),
            Page::Status => v = self.status_lines(),
            Page::Look => v = self.look_lines(),
            Page::Interface => {
                if self.cfg.accounts.list.len() > 1 {
                    v.push(heading("Accounts"));
                    v.push(switch("Show accounts as tabs at the top", self.cfg.account_tabs, Act::Flip(Flip::Tabs)));
                }
                v.push(heading("Buttons and pictures"));
                v.push(switch("Icons instead of words", self.cfg.icons, Act::Flip(Flip::Icons)));
                if !self.touch.on {
                    v.push(switch("Always show channel tabs", self.cfg.tab_bar, Act::Flip(Flip::TabBar)));
                }
                v.push(switch(
                    "Quick reactions on messages",
                    self.cfg.quick_reactions,
                    Act::Flip(Flip::QuickReactions),
                ));
                if !self.touch.on {
                    let [left, right] = self.cfg.inbox_buttons;
                    v.push(switch("Inbox button at the bottom left", left, Act::Flip(Flip::InboxLeft)));
                    let hidden = "The inbox still opens with its keys, see Keys.";
                    let last = switch("Inbox button at the top right", right, Act::Flip(Flip::InboxRight));
                    v.push(if left || right { last } else { hint(last, hidden) });
                }
                let shapes = [("As the theme", Faces::Theme), ("Round", Faces::Round), ("Square", Faces::Square)];
                v.push(Line {
                    text: "Profile pictures".into(),
                    acts: shapes.map(|(s, f)| (s, Act::Faces(f))).into(),
                    chosen: Some(self.cfg.faces as usize),
                    ..Default::default()
                });
                v.push(heading("Size"));
                for (what, _) in SIZES {
                    let text = match what {
                        Sz::Zoom => "Everything",
                        Sz::Text => "Message text",
                        Sz::Emoji => "Emoji",
                        Sz::Reactions => "Reactions",
                    };
                    let acts = vec![
                        ("Smaller", Act::Size(what, -1)),
                        ("Reset", Act::Size(what, 0)),
                        ("Larger", Act::Size(what, 1)),
                    ];
                    v.push(row(text, format!("{}%", self.cfg.sizes[what as usize]), acts));
                }
                v.push(heading("Movement"));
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
                let desktop_switch = |text, on, flip, help: &str| {
                    let line = hint(switch(text, on, Act::Flip(flip)), help);
                    #[cfg(target_os = "linux")]
                    if let Some((waiting, _)) = self.background_request {
                        return hint(
                            Line { main: None, ..line },
                            if waiting == flip { "Waiting for the desktop…" } else { help },
                        );
                    }
                    line
                };
                v.push(heading("Window"));
                v.push(switch("Show a tray icon", self.cfg.tray, Act::Flip(Flip::Tray)));
                if self.cfg.tray {
                    v.push(desktop_switch(
                        "Close to the tray",
                        self.cfg.closes_to_tray(),
                        Flip::CloseToTray,
                        "Without a tray, closing the window quits nyxr.",
                    ));
                }
                #[cfg(windows)]
                v.push(row(
                    "Open Fluxer links in nyxr",
                    String::new(),
                    vec![("Register nyxr", Act::Flip(Flip::RegisterLinks))],
                ));
                v.push(heading("Login"));
                v.push(desktop_switch("Start nyxr when I sign in", self.cfg.autostart, Flip::Autostart, ""));
                if self.cfg.autostart && self.cfg.tray && self.cfg.background_allowed() {
                    v.push(switch("Start in the tray", self.cfg.start_hidden, Act::Flip(Flip::StartHidden)));
                }
            }
            Page::Alerts => {
                #[cfg(not(target_os = "android"))]
                v.push(heading("On this computer"));
                #[cfg(target_os = "android")]
                {
                    let state = if crate::os::quiet() { "Blocked" } else { "Allowed" };
                    v.push(row("System permission", state.into(), vec![("Settings", Act::Flip(Flip::Alerts))]));
                    let stay = switch("Stay connected in the background", crate::os::stay(), Act::Flip(Flip::Stay));
                    v.push(hint(stay, "Uses some battery to receive messages and calls."));
                }
                v.push(switch("Show notifications", self.cfg.notify, Act::Flip(Flip::Notify)));
                v.push(switch("Show what the message says", self.cfg.preview, Act::Flip(Flip::Preview)));
                if !self.touch.on {
                    v.push(switch("Show unread count on the app icon", self.cfg.app_badge, Act::Flip(Flip::AppBadge)));
                }
                if self.cfg.accounts.list.len() > 1 {
                    let on = self.cfg.background;
                    let set = switch("Stay connected to my other accounts", on, Act::Flip(Flip::Background));
                    v.push(hint(set, "They notify you too, and others see them as online."));
                }
                if s.status == "dnd" {
                    note = "You are set to Do not disturb, so nothing is shown.".into();
                }
                v.push(heading("Sounds"));
                v.push(switch("Sound with notifications", self.cfg.message_sounds, Act::Flip(Flip::MessageSounds)));
                v.push(switch("Sounds in calls", self.cfg.call_sounds, Act::Flip(Flip::CallSounds)));
                if self.cfg.message_sounds || self.cfg.call_sounds {
                    let set = switch("Fluxer's sounds", self.cfg.fluxer_sounds, Act::Flip(Flip::FluxerSounds));
                    v.push(hint(set, "Those of the official app, instead of nyxr's own."));
                    v.push(slide("Volume", SOUNDS));
                }
                if !self.d.guilds.is_empty() {
                    v.push(heading("Notify me in servers about"));
                }
                for g in &self.d.guilds {
                    let set = self.d.gset.get(&g.id);
                    let muted = set.is_some_and(|s| s.muted && !s.mute_config.over());
                    let level = self.d.server_level(g.id) as usize;
                    let to = |n| Act::Notify(g.id, 0, Change::Level(n));
                    v.push(Line {
                        text: g.name.clone(),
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
                        apart: (1, 1),
                        col: muted.then_some(self.theme.colors.muted),
                        ..Default::default()
                    });
                }
            }
            Page::Voice => {
                v.push(heading("Your voice"));
                v.push(switch("Reduce background noise", self.cfg.clean, Act::Flip(Flip::Clean)));
                if self.cfg.clean {
                    v.push(slide("Strength of noise reduction", NOISE));
                }
                if !crate::os::SYSTEM_ECHO {
                    let echo = switch("Remove echo", self.cfg.echo, Act::Flip(Flip::Echo));
                    v.push(hint(echo, "Keeps what your speakers play out of your microphone."));
                }
                v.extend(self.talk_rows());
                v.push(heading("What you hear"));
                v.push(slide("Call volume", crate::talk::OUTPUT));
                v.push(switch("Make quiet voices louder", self.cfg.lift, Act::Flip(Flip::Lift)));
                v.push(heading("Voice overview"));
                let look = |name: &str, c| (name.to_string(), self.cfg.overview.has(c), Act::Overview(c));
                use crate::watch::Choice;
                for ((name, on, act), about) in [
                    (look("Sound graph", Choice::Graph), "Draws how loud each person talks behind their picture."),
                    (look("Recent talkers first", Choice::Talkers), "Otherwise people are sorted by name."),
                    (
                        look("Previews of streams", Choice::Shots),
                        "A picture of what someone shares, before you watch it.",
                    ),
                    (
                        look("Preview of your own screen", Choice::Mine),
                        if self.d.prefs.no_previews {
                            "Off, because your account has stream previews turned off in the official app."
                        } else {
                            "Sends Fluxer a small picture every four minutes, for others to see before they watch. It isn't encrypted, not even in encrypted calls."
                        },
                    ),
                ] {
                    v.push(hint(switch(&name, on, act), about));
                }
                if crate::os::route().is_some() {
                    if self.voice.call.is_some() {
                        v.push(one("Audio device", false, Act::PickDevice(false)));
                    }
                } else {
                    for (title, mic, now) in [("Microphone", true, &self.cfg.mic), ("Speakers", false, &self.cfg.out)] {
                        v.push(heading(title));
                        let device = |id: &str, name: &str| {
                            let d = Device { mic, id: id.into(), name: name.into() };
                            one(name, *now == id, Act::Device(Box::new(d)))
                        };
                        v.push(device("", "Same as the system"));
                        let found = || self.voice.devices.iter().filter(|d| d.mic == mic);
                        v.extend(found().map(|d| device(&d.id, &d.name)));
                        if !now.is_empty() && !found().any(|d| d.id == *now) {
                            let gone = !self.voice.devices.is_empty();
                            v.push(device(now, &if gone { format!("{now} (not plugged in)") } else { now.clone() }));
                        }
                    }
                }
            }
            Page::Privacy => {
                v.push(heading(if self.touch.on { "On this device" } else { "On this computer" }));
                let l = switch("Streamer mode", self.cfg.streamer, Act::Flip(Flip::Streamer));
                v.push(hint(l, "Hides details, notes and invite links, and mutes alerts."));
                v.push(heading("Who sees your whole profile"));
                for (n, name) in [
                    (0, "Friends and everyone you share a server with"),
                    (1, "Friends and people in shared servers of up to 200"),
                    (2, "Only friends"),
                ] {
                    v.push(one(name, s.profile_privacy == n, self.set(json!({"profile_privacy": n}))));
                }
                v.push(heading("Who can send you a friend request"));
                let f = s.friend_source_flags;
                for (bit, name) in [(4, "Everyone"), (1, "Friends of friends"), (2, "People from shared servers")] {
                    let mut l = many(name, f & (bit | 4) != 0, self.set(json!({"friend_source_flags": f ^ bit})));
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
                    v.push(many(name, !off, self.set(json!({key: !off}))));
                }
            }
            Page::About => {
                let news = vec![("What's new", Act::News(false))];
                v.push(row(&format!("nyxr {}", crate::updates::VERSION), String::new(), news));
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
                v.push(row("Twemoji", "CC BY 4.0".into(), vec![("Copy licence", Act::CopyEmojiLicence)]));
                use crate::trouble::Do;
                v.push(heading("Report a problem"));
                v.push(Line {
                    text: "Something isn't working?".into(),
                    hint: "Saves what nyxr was doing and asks about it. Nothing is sent.".into(),
                    acts: vec![("Report a problem", Act::Trouble(Do::Behind))],
                    ..Default::default()
                });
                let text = "Show the \"Something's wrong\" button";
                v.push(Line {
                    hint: "While it is on, reports also have the last five minutes of requests, errors and who joined or left voice.".into(),
                    ..switch(text, self.cfg.trouble, Act::Flip(Flip::Trouble))
                });
                if !self.touch.on {
                    v.push(Line {
                        text: "Saved reports".into(),
                        hint: "Only on this computer. The ten newest are kept.".into(),
                        acts: vec![("Open folder", Act::Trouble(Do::Folder))],
                        ..Default::default()
                    });
                }
            }
            Page::Apps => return self.apps_listing(),
            Page::ProfileBadges => return self.badge_listing(),
            Page::Connections => return self.connections_listing(),
            Page::Account => {
                let id = self.d.me.id.to_string();
                let web = self.net.http.web.clone();
                let none = String::new;
                v.push(heading("Your account"));
                let copy = vec![("Copy", Act::CopyText(self.d.me.handle()))];
                v.push(row("Signed in as", self.handle_of(&self.d.me), copy));
                v.push(row("User ID", id.clone(), vec![("Copy", Act::CopyText(id))]));
                v.push(row("Name, email, password, two-step login", none(), vec![("Open Fluxer", Act::Url(web))]));
                v.push(row("Authorized apps", none(), vec![("Manage", Act::Settings(Page::Apps))]));
                if self.d.me.claimed != Some(false) {
                    v.push(row("Linked accounts", none(), vec![("Manage", Act::Settings(Page::Connections))]));
                }
                v.push(heading(if self.touch.on { "This device" } else { "This computer" }));
                let server = self.cfg.instance.clone();
                v.push(row("Fluxer server", server, vec![("Switch server", Act::ChangeServer)]));
                v.push(row(
                    if self.touch.on { "Signed in here" } else { "Signed in on this computer" },
                    none(),
                    vec![("Sign out", Act::AskLogout)],
                ));
                v.extend(self.device_lines());
            }
        }
        (note, vec![], v)
    }

    /// The settings of all pages with these words in them, their heading or their page.
    fn find_lines(&self, q: &str) -> Listing {
        let q = q.to_lowercase();
        let words: Vec<_> = q.split_whitespace().collect();
        let has = |s: &str| words.iter().all(|w| s.contains(w));
        let mut v = Vec::new();
        for (name, page) in PAGES.into_iter().filter(|p| !words.is_empty() && self.has_page(p.1)) {
            let n = v.len();
            let (mut group, mut told) = (String::new(), None);
            for l in self.listing(page, "").2 {
                if l.head {
                    group = l.text;
                    continue;
                }
                if !has(&format!("{name} {group} {} {} {}", l.text, l.hint, l.sub).to_lowercase()) {
                    continue;
                }
                if told.as_ref() != Some(&group) {
                    let title = if group.is_empty() { name.into() } else { format!("{name} / {group}") };
                    v.push(heading(&title));
                    told = Some(group.clone());
                }
                v.push(l);
            }
            // A page can be about it in other words, or be a form.
            if v.len() == n && has(&format!("{name} {}", crate::switcher::keywords(page)).to_lowercase()) {
                v.push(heading(name));
                let hint = if page == Page::Profile { "Picture, banner, name, pronouns, colour, about me" } else { "" };
                v.push(Line {
                    text: format!("Open {name}"),
                    hint: hint.into(),
                    main: Some(Act::Settings(page)),
                    ..Default::default()
                });
            }
        }
        let note = if v.is_empty() && !words.is_empty() { "No setting matches." } else { "" };
        (note.into(), vec![], v)
    }

    // ---- drawing ----

    /// A phone has neither keys to choose nor a tray.
    pub(crate) fn has_page(&self, p: Page) -> bool {
        !self.touch.on || !matches!(p, Page::Keys | Page::Desktop)
    }

    pub fn settings_view(&mut self, cv: &mut Canvas, page: Page, scroll: f32, q: &str) -> f32 {
        let on = |p| {
            p == page
                || p == Page::Profile && matches!(page, Page::Here(_) | Page::ProfileBadges)
                || p == Page::Account && matches!(page, Page::Apps | Page::Connections)
        };
        let mut tabs = vec![("Find a setting", Act::Settings(Page::Find), page == Page::Find)];
        for &(s, p) in PAGES.iter().filter(|p| self.has_page(p.1)) {
            match p {
                Page::Profile => tabs.push(("You", Act::Block, false)),
                Page::Look => tabs.push(("App", Act::Block, false)),
                _ => {}
            }
            tabs.push((s, Act::Settings(p), on(p)));
        }
        let mut area = self.shell(cv, "Settings", tabs);
        if matches!(page, Page::Keys | Page::Find) {
            let r = self.field_place(&mut area);
            let hint = if page == Page::Keys { "Find an action or key" } else { "What do you want to change?" };
            self.field(cv, r, q, hint);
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
        let local = f.guild == 0 && !self.cfg.streamer && f.was.may_customize(&self.net.http);
        let more = [("Local time", Act::Zone(zone::Action::Open)), ("Badges", Act::Settings(Page::ProfileBadges))];
        // Beside the cross, or in a row of the form where there is no room for that.
        let beside = local && !self.strip.empty();
        if beside {
            let ink = self.ink();
            self.top_view(cv, area, "", more.to_vec(), ink);
        }
        let local = local && !beside;
        let footer = f.sent.is_some() || f.changed();
        let foot = if footer { self.px(if self.touch.on { 56. } else { 44. }) } else { 0 };
        let view = Rect::new(area.x, area.y, area.w, area.h - foot);
        let card = self.px(300.0);
        let wide = area.w > card + self.px(320.0);
        let fw = if wide { area.w - card - 2 * pad } else { area.w };
        let size = t.fonts.size * self.scale;
        let lh = (size * 1.45).round() as i32;
        let (gap, label, inner) = (self.px(10.0), self.px(20.0), self.px(8.0));
        let bio_h = 6 * lh + 2 * inner;
        let button = self.target_height(30.);
        let step = if self.touch.on { button + self.px(4.) } else { self.px(34.) };
        let one = if self.touch.on { (lh + 2 * inner).max(button) } else { lh + 2 * inner };
        let pics = (1 + i32::from(f.banner) + i32::from(local)) * step + gap;
        let title = if f.guild == 0 {
            0
        } else if self.touch.on {
            step + self.px(24.)
        } else {
            self.px(58.)
        };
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
            let b = Rect::new(view.x + fw - bw, y, bw, button);
            self.button_in(cv, view, b, "Everywhere", Act::Settings(Page::Profile));
            self.txt(cv, &format!("Your profile in {server}"), view.x, y + b.h / 2, fw - bw, Face::Name, c.bright);
            y += step;
            let hint = "What is left empty shows as it does everywhere.";
            self.txt(cv, hint, view.x, y + label / 2, fw, Face::Small, c.muted);
            y += self.px(24.0);
        }
        let avatar = !f.was.user.avatar.is_empty();
        let banner = f.banner && !f.was.profile.banner.is_empty();
        let (bw, near) = (self.px(84.0).min(fw / 3), self.px(6.0));
        for (name, which, has) in
            [("Picture", "avatar", avatar), ("Banner", "banner", banner)].into_iter().take(1 + usize::from(f.banner))
        {
            let h = button;
            self.txt(cv, name, view.x, y + h / 2, fw / 3, Face::Ui, c.text);
            let b = Rect::new(view.x + fw - bw, y, bw, h);
            self.button_in(cv, view, b, "Change", Act::Picture(which));
            if has {
                let act = Act::NoPicture(which, false);
                self.button_in(cv, view, Rect::new(b.x - near - bw, y, bw, h), "Remove", act);
            }
            y += step;
        }
        if local {
            // On the same edge as the buttons above.
            let half = (fw - near) / 2;
            let mut x = view.x + fw;
            for (s, act) in more.into_iter().rev() {
                let w = (self.tw(s, Face::Ui) + self.px(24.0)).min(half);
                self.button_in(cv, view, Rect::new(x - w, y, w, button), s, act);
                x -= w + near;
            }
            self.txt(cv, "Also shown", view.x, y + self.px(15.0), x - view.x, Face::Ui, c.text);
            y += step;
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
            crate::text::color_emoji(ed);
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
        let h = self.target_height(32.0);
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
        let sheet =
            Sheet { user: self.d.me.id, at: Rect::default(), full: false, tab: 0, scroll: 0.0, data, quick: None };
        self.preview_card(cv, r, &sheet, name);
    }

    fn button_in(&mut self, cv: &mut Canvas, view: Rect, r: Rect, s: &str, act: Act) {
        let ink = self.ink();
        self.framed(cv, r, Some(&view), s, act, ink);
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
            let button = a.tw(website.acts[0].0, Face::Ui) + a.px(24.0);
            assert!(a.tw(&website.text, Face::Ui) + button <= room);
            let (_, _, links) = a.listing(Page::Connections, "");
            for line in links {
                let font = if line.head { Face::Name } else { Face::Ui };
                assert!(a.tw(&line.text, font) <= room);
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod background_tests {
    use super::*;

    #[test]
    fn background_switches_show_the_wait_and_can_be_used_after_an_error() {
        let cfg = Config { tray: true, ..Config::from_table(Default::default()) };
        let mut a = App::new(crate::net::Net::opening(std::sync::Arc::new(|_| {})), cfg, 1.0);
        let switches = |a: &App| {
            let (_, _, lines) = a.listing(Page::Desktop, "");
            lines.into_iter().filter(|l| l.on.is_some() && l.text != "Show a tray icon").collect::<Vec<_>>()
        };
        for waiting in [Flip::CloseToTray, Flip::Autostart] {
            a.background_request = Some((waiting, true));
            let lines = switches(&a);
            assert_eq!(lines.len(), 2);
            assert!(lines.iter().all(|l| l.main.is_none()));
            let index = usize::from(waiting == Flip::Autostart);
            assert_eq!(lines[index].hint, "Waiting for the desktop…");
            a.background_came(Err("The desktop took too long.".into()));
            assert!(switches(&a).iter().all(|l| l.main.is_some()));
        }
    }
}
