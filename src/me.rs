//! The settings window: the own profile and status, looks, notifications, voice
//! and privacy.

use crate::admin::{ask, colour, data_url, req, Line, Listing};
use crate::app::*;
use crate::calls::Device;
use crate::canvas::{Canvas, Rect};
use crate::model::*;
use crate::net::Ev;
use crate::view::Face;
use cosmic_text::{Action, Attrs, Buffer, Edit, Editor, Family, Metrics, Motion, Shaping, Wrap};
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Profile,
    Status,
    Look,
    Alerts,
    Voice,
    Privacy,
    Account,
}

const PAGES: [(&str, Page); 7] = [
    ("Profile", Page::Profile),
    ("Status", Page::Status),
    ("Look", Page::Look),
    ("Notifications", Page::Alerts),
    ("Voice", Page::Voice),
    ("Privacy", Page::Privacy),
    ("Account", Page::Account),
];

/// Switches that only matter on this computer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Flip {
    Animate,
    Notify,
    Preview,
    Clean,
    Echo,
    Icons,
    Smooth,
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
    /// What was sent and isn't answered yet.
    sent: Option<[String; 4]>,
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

    pub fn insert(&mut self, s: &str) {
        let s = if self.on == BIO { s.to_string() } else { s.replace('\n', " ") };
        self.eds[self.on].insert_string(&s, None);
    }
}

impl App {
    /// The form, while it is what the keyboard writes in.
    pub fn form(&mut self) -> Option<&mut Form> {
        match self.popup {
            Some(Popup::Settings { page: Page::Profile, .. }) => self.edits.as_mut(),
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
        Form { was, eds, at: Default::default(), on: 0, sent: None }
    }

    pub fn open_settings(&mut self, page: Page) {
        self.under = None;
        let fresh = !matches!(self.popup, Some(Popup::Settings { .. }));
        self.popup = Some(Popup::Settings { page, scroll: 0.0 });
        if fresh && !self.edits.as_ref().is_some_and(|f| f.changed()) {
            self.edits = None;
        }
        if page == Page::Voice {
            self.find_devices();
        }
        if page == Page::Profile && self.edits.is_none() {
            self.net.side(|h| Some(Ev::Me(h.get("/users/@me").map(Box::new), "")));
        }
    }

    pub fn me_came(&mut self, r: Result<Box<Account>, String>, say: &'static str) {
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
            self.d.me = u.clone();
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
            Ok(b) => {
                f.sent = Some(now);
                self.net.side(move |h| Some(Ev::Me(patch_me(h, b), "Profile saved.")));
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
        self.say("Changing your profile");
        self.net.side(move |h| {
            let mut b = json!({});
            b[which] = v;
            Some(Ev::Me(patch_me(h, b), "Profile changed."))
        });
    }

    pub fn flip(&mut self, f: Flip) {
        match f {
            Flip::Animate => {
                self.cfg.animate = !self.cfg.animate;
                self.imgs.clear();
                self.lay.clear();
            }
            Flip::Notify => self.cfg.notify = !self.cfg.notify,
            Flip::Preview => self.cfg.preview = !self.cfg.preview,
            Flip::Clean => self.set_clean(),
            Flip::Echo => self.set_echo(),
            Flip::Icons => self.cfg.icons = !self.cfg.icons,
            Flip::Smooth => self.cfg.smooth = !self.cfg.smooth,
        }
        self.cfg.save();
    }

    // ---- input ----

    pub fn form_key(&mut self, e: KeyIn) {
        let Some(f) = self.edits.as_mut() else { return };
        match e.k {
            K::Tab => {
                f.on = (f.on + if e.shift { 3 } else { 1 }) % 4;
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
        if let Some(f) = self.edits.as_mut() {
            f.on = i;
            let r = f.at[i];
            f.eds[i].action(&mut self.fonts.fs, Action::Click { x: x - r.x, y: y - r.y });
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
        ask("What are you doing?".into(), q, "Empty for nothing", "custom_status", r)
    }

    /// The menu on the own name.
    pub fn me_items(&self) -> Vec<(String, Act)> {
        let mut v: Vec<(String, Act)> = vec![
            ("View profile".into(), Act::FullProfile(self.d.me.id)),
            ("Edit profile".into(), Act::Settings(Page::Profile)),
            ("Set a status text".into(), self.ask_doing()),
        ];
        for (id, name) in STATUS.iter().filter(|s| s.0 != self.d.set.status) {
            v.push((format!("Appear as {}", name.to_lowercase()), self.set(json!({"status": id}))));
        }
        v.push(("Settings".into(), Act::Settings(Page::Look)));
        v.push(("Copy user ID".into(), Act::CopyText(self.d.me.id.to_string())));
        v
    }

    /// What to show under the own name: the status text, or how one appears.
    pub fn my_status(&self) -> String {
        let s = &self.d.set;
        let name = STATUS.iter().find(|x| x.0 == s.status && s.status != "online").map(|x| x.1);
        match (s.custom_status.text.as_str(), name) {
            ("", n) => n.unwrap_or_default().into(),
            (t, _) => t.into(),
        }
    }

    fn listing(&self, page: Page) -> Listing {
        let head = |s: &str| Line { text: s.into(), head: true, ..Default::default() };
        let switch =
            |s: &str, on: bool, act: Act| Line { text: s.into(), on: Some(on), main: Some(act), ..Default::default() };
        let s = &self.d.set;
        let mut v = Vec::new();
        let mut note = String::new();
        match page {
            Page::Profile => {}
            Page::Status => {
                v.push(head("How you appear"));
                for (id, name) in STATUS {
                    v.push(switch(name, s.status == id, self.set(json!({"status": id}))));
                }
                v.push(head("What you are doing"));
                let doing = &s.custom_status;
                let some = !doing.text.is_empty();
                let until = |secs: Option<i64>| {
                    let expires_at = secs.map(|s| iso(crate::now() + s));
                    self.set(json!({"custom_status": CustomStatus { expires_at, ..doing.clone() }.wire()}))
                };
                let mut acts = vec![("Change", self.ask_doing())];
                if some {
                    acts.push(("Clear", self.set(json!({"custom_status": null}))));
                }
                let text = if some { doing.text.clone() } else { "Nothing set".into() };
                v.push(Line { text, acts, ..Default::default() });
                if some {
                    let end = doing.expires_at.as_deref().and_then(iso_secs);
                    v.push(Line {
                        text: "Clears".into(),
                        sub: end.map_or("never".into(), crate::full_time),
                        acts: vec![
                            ("In an hour", until(Some(3600))),
                            ("In 4 hours", until(Some(4 * 3600))),
                            ("In a day", until(Some(86400))),
                            ("Never", until(None)),
                        ],
                        ..Default::default()
                    });
                }
            }
            Page::Look => {
                v.push(head("Theme"));
                for n in crate::theme::names() {
                    let on = n == self.cfg.theme;
                    let mut l = switch(&n, on, Act::Theme(n.clone()));
                    // The theme's own colours, so it can be judged before switching.
                    if let Ok(t) = crate::theme::load(&n) {
                        l.swatch = vec![t.colors.bg, t.colors.text, t.colors.accent, t.colors.mention];
                    }
                    v.push(l);
                }
                v.push(Line {
                    text: "Your own themes go in".into(),
                    sub: crate::theme::dir().display().to_string(),
                    col: Some(self.theme.colors.muted),
                    ..Default::default()
                });
                v.push(head("Buttons"));
                v.push(switch("Icons instead of words", self.cfg.icons, Act::Flip(Flip::Icons)));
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
                v.push(switch("Glide instead of jumping", self.cfg.smooth, Act::Flip(Flip::Smooth)));
                v.push(switch("Play GIFs, stickers and moving emoji", self.cfg.animate, Act::Flip(Flip::Animate)));
            }
            Page::Alerts => {
                v.push(head("On this computer"));
                v.push(switch("Show notifications", self.cfg.notify, Act::Flip(Flip::Notify)));
                v.push(switch("Show what the message says", self.cfg.preview, Act::Flip(Flip::Preview)));
                if s.status == "dnd" {
                    note = "You are set to Do not disturb, so nothing is shown.".into();
                }
                v.push(head("Servers"));
                for g in &self.d.guilds {
                    let set = self.d.gset.get(&g.id);
                    let muted = set.is_some_and(|s| s.muted);
                    let sub = match set.map_or(3, |s| s.message_notifications) {
                        _ if muted => "muted",
                        0 => "all messages",
                        2 => "nothing",
                        _ => "only mentions",
                    };
                    let to = |n: u8| Act::GuildSet(g.id, json!({"message_notifications": n}));
                    v.push(Line {
                        text: g.name.clone(),
                        sub: sub.into(),
                        acts: vec![
                            ("All", to(0)),
                            ("Mentions", to(1)),
                            ("Nothing", to(2)),
                            (if muted { "Unmute" } else { "Mute" }, Act::GuildSet(g.id, json!({"muted": !muted}))),
                        ],
                        ..Default::default()
                    });
                }
            }
            Page::Voice => {
                v.push(head("Your voice"));
                v.push(switch("Take the noise out of my microphone", self.cfg.clean, Act::Flip(Flip::Clean)));
                v.push(switch("Keep the sound of my speakers out of it", self.cfg.echo, Act::Flip(Flip::Echo)));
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
                v.push(head("Who sees your whole profile"));
                for (n, name) in [
                    (0, "Friends and everyone you share a server with"),
                    (1, "Friends and people from shared servers of up to 200 people"),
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
                v.push(head("Who can message you first, besides friends"));
                for g in &self.d.guilds {
                    let on = !s.restricted_guilds.contains(&g.id);
                    let mut ids: Vec<Id> = s.restricted_guilds.iter().copied().filter(|x| *x != g.id).collect();
                    if on {
                        ids.push(g.id);
                    }
                    let ids: Vec<String> = ids.iter().map(Id::to_string).collect();
                    v.push(switch(&format!("Members of {}", g.name), on, self.set(json!({"restricted_guilds": ids}))));
                }
                for (name, key, off) in [
                    ("Members of servers you join later", "default_guilds_restricted", s.default_guilds_restricted),
                    (
                        "Bots in servers you join later",
                        "bot_default_guilds_restricted",
                        s.bot_default_guilds_restricted,
                    ),
                ] {
                    v.push(switch(name, off, self.set(json!({key: !off}))));
                    let l = v.last_mut().unwrap();
                    l.on = Some(!off);
                }
            }
            Page::Account => {
                let id = self.d.me.id.to_string();
                let web = self.net.http.web.clone();
                v.push(Line {
                    text: "Signed in as".into(),
                    sub: self.d.me.handle(),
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
                    text: "Username, email, password and two-step sign-in".into(),
                    sub: "on the website".into(),
                    acts: vec![("Open Fluxer", Act::Url(web))],
                    ..Default::default()
                });
                v.push(Line {
                    text: "This is nyxr".into(),
                    sub: env!("CARGO_PKG_VERSION").into(),
                    acts: vec![("Sign out", Act::AskLogout)],
                    ..Default::default()
                });
            }
        }
        (note, vec![], v)
    }

    // ---- drawing ----

    pub fn settings_view(&mut self, cv: &mut Canvas, page: Page, scroll: f32) -> f32 {
        let tabs = PAGES.iter().map(|&(s, p)| (s, Act::Settings(p), p == page)).collect();
        let area = self.shell(cv, "Settings", tabs);
        if page != Page::Profile {
            let list = self.listing(page);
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
        let foot = self.px(44.0);
        let view = Rect::new(area.x, area.y, area.w, area.h - foot);
        let card = self.px(300.0);
        let wide = area.w > card + self.px(320.0);
        let fw = if wide { area.w - card - 2 * pad } else { area.w };
        let size = t.fonts.size * self.scale;
        let lh = (size * 1.45).round() as i32;
        let (gap, label, inner) = (self.px(10.0), self.px(20.0), self.px(8.0));
        let bio_h = 6 * lh + 2 * inner;
        let one = lh + 2 * inner;
        let pics = 2 * self.px(34.0) + gap;
        let total = pics + 4 * (label + gap) + 3 * one + bio_h;
        let scroll = scroll.min((total - view.h).max(0) as f32);
        let old = cv.push_clip(view);
        let mut y = view.y - scroll as i32;
        for (name, which, has) in [
            ("Picture", "avatar", !f.was.user.avatar.is_empty()),
            ("Banner", "banner", !f.was.profile.banner.is_empty()),
        ] {
            let h = self.px(30.0);
            self.txt(cv, name, view.x, y + h / 2, fw / 3, Face::Ui, c.text);
            let (cw, rw) = (self.px(84.0), self.px(84.0));
            let b = Rect::new(view.x + fw - cw - rw, y, cw, h);
            self.button_in(cv, view, b, "Change", Act::Picture(which));
            if has {
                let act = Act::NoPicture(which, false);
                self.button_in(cv, view, Rect::new(b.right(), y, rw, h), "Remove", act);
            }
            y += self.px(34.0);
        }
        y += gap;
        for (i, (name, _)) in FIELDS.iter().enumerate() {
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
        } else if f.changed() {
            self.txt(cv, "Not saved yet", area.x, y + h / 2, fw, Face::Ui, c.muted);
            let w = self.px(90.0);
            self.button(cv, Rect::new(area.right() - w, y, w, h), "Save", Act::SaveProfile, true);
            self.button(cv, Rect::new(area.right() - 2 * w, y, w, h), "Undo", Act::UndoProfile, false);
        }
        scroll
    }

    /// The card others will see, with what is in the form.
    fn preview(&mut self, cv: &mut Canvas, r: Rect, f: &Form) {
        let [name, pronouns, hex, bio] = f.now();
        let accent_color = colour(&hex).filter(|_| !hex.trim().is_empty());
        let user = User { global_name: name.trim().into(), ..f.was.user.clone() };
        let user_profile = ProfileData { bio, pronouns, accent_color, banner: f.was.profile.banner.clone() };
        let name = Some(user.display().to_string());
        let data = Some(Ok(Box::new(Profile { user, user_profile, ..Default::default() })));
        let sheet = Sheet { user: self.d.me.id, at: (0, 0), full: false, tab: 0, scroll: 0.0, data };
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
}
