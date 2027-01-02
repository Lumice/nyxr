//! What someone changes in the settings of a server waits here until it is saved. Nothing
//! is sent before that, and all of it can be taken back.
//!
//! A change is a name and a value. Most names are Fluxer's own. Others stand for a part of
//! a field that is replaced as a whole: `feature:NAME`, `flag:BIT` of the system messages,
//! `perm:BIT` of a role, and `rule:ID` for what a channel says about a role or a person.

use super::perms::*;
use super::*;
use crate::canvas::Img;
use cosmic_text::{Attrs, Buffer, Edit, Editor, Family, Metrics, Motion, Shaping, Wrap};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

/// What a change is about.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Of {
    /// Only how this window looks, such as what is searched for. Never sent.
    Look,
    Server,
    Role(Id),
    Channel(Id),
}

#[derive(Clone, Debug)]
pub enum Do {
    /// Typing goes to this field.
    Focus(Of, String),
    /// Changes something, until it is saved.
    Set(Of, String, Value),
    Slide(Box<Slide>),
    /// Chooses a picture for this.
    Picture(Of, &'static str),
    Tab(u8),
    /// Takes every permission from a role.
    Clear(Id),
    /// Denies, leaves open or allows something for someone in a channel.
    Rule(Id, Id, u8, Option<bool>),
    /// A channel says nothing about someone any more.
    Unrule(Id, Id),
    /// Only for whom the channel is opened.
    Private(Id, bool),
    /// Lets someone into a private channel.
    Admit(Id, Id),
    /// The permissions of its category.
    Sync(Id),
    NewRole,
    CopyRole(Id),
    Save,
    Reset,
}

/// A track with a few places to stop at.
#[derive(Clone, Debug)]
pub struct Slide {
    pub of: Of,
    pub key: String,
    pub stops: Vec<i64>,
}

/// A text of several lines while it is edited.
pub struct Pad {
    pub ed: Editor<'static>,
    pub at: Rect,
}

type Fields = BTreeMap<String, Value>;
type Pictures = BTreeMap<(Of, String), (Img, u32, u32)>;

#[derive(Default)]
pub struct Desk {
    new: BTreeMap<Of, Fields>,
    /// What the channel said about someone when that was first changed here.
    was: BTreeMap<(Id, String), Value>,
    on: Option<(Of, String)>,
    /// What the field says while that isn't a value yet, such as half a colour.
    raw: Option<String>,
    pub pad: Option<Box<Pad>>,
    /// Someone tried to leave without saving.
    pub warned: bool,
    pub busy: bool,
    pub tab: u8,
    /// How far the list on the left is scrolled, and where it is.
    pub side: f32,
    pub side_at: Rect,
    held: Option<(Box<Slide>, Rect)>,
    pub pictures: Pictures,
    /// How many people have each role.
    pub counts: HashMap<Id, u32>,
    /// Who was just given a role or lost it. Fluxer's search only learns of it later.
    given: HashMap<(Id, Id), bool>,
    /// Who has the open role.
    pub holders: Option<(Id, Result<Vec<User>, String>)>,
    /// Who fits what is searched for.
    pub found: Option<(String, Vec<User>)>,
    /// People this window came across, for their names.
    known: HashMap<Id, User>,
    /// Where a voice channel can be hosted.
    pub regions: Option<(Id, Vec<Region>)>,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Region {
    pub id: String,
    pub name: String,
}

/// What came back for this window.
pub enum News {
    /// What was saved and what Fluxer has now, and what went wrong with the rest.
    Saved(Vec<(Of, BTreeMap<String, Value>, Value)>, Option<String>),
    Counts(HashMap<String, u32>),
    Holders(Id, Result<Vec<User>, String>),
    Found(String, Result<Vec<User>, String>),
    Regions(Id, Vec<Region>),
    Role(Result<Box<Role>, String>),
    Channel(Result<Box<Channel>, String>),
    /// A role was given to someone, or taken away.
    Gave(Id, Id, bool),
    /// What a channel says about someone was replaced at once.
    Ruled(Id, Id),
    /// Someone whose name was asked for.
    Known(Box<User>),
}

/// The fields that hold text of several lines.
fn long(key: &str) -> bool {
    matches!(key, "topic" | "content_warning_text")
}

fn text(key: &str) -> bool {
    long(key) || matches!(key, "name" | "url" | "vanity" | "unicode_emoji")
}

/// How long a text can be.
pub fn most(key: &str) -> usize {
    match key {
        "topic" => 1024,
        "content_warning_text" => 200,
        "url" => 2048,
        "vanity" => 32,
        _ => 100,
    }
}

/// A value the way it is compared: no text is an empty one, and numbers are numbers.
fn plain(key: &str, v: Value) -> Value {
    match v {
        Value::Null if text(key) => json!(""),
        Value::String(s) if !text(key) && key.starts_with("content_warning_level") => {
            json!(s.parse::<i64>().unwrap_or(0))
        }
        v => v,
    }
}

pub fn number(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0)
}

pub(crate) fn rule_value(role: bool, allow: u64, deny: u64) -> Value {
    json!({"type": u8::from(!role), "allow": allow.to_string(), "deny": deny.to_string()})
}

fn rule_bits(v: &Value) -> (u64, u64) {
    let bits = |k: &str| v[k].as_u64().or_else(|| v[k].as_str()?.parse().ok()).unwrap_or(0);
    (bits("allow"), bits("deny"))
}

impl Desk {
    pub fn dirty(&self) -> bool {
        self.new.iter().any(|(of, f)| *of != Of::Look && !f.is_empty())
    }

    pub fn changed(&self, of: Of) -> bool {
        self.new.get(&of).is_some_and(|f| !f.is_empty())
    }

    pub fn has(&self, of: Of, key: &str) -> bool {
        self.new.get(&of).is_some_and(|f| f.contains_key(key))
    }

    /// Who has a role, once that is known.
    pub fn holding(&self, role: Id) -> Option<Vec<User>> {
        let (_, Ok(all)) = self.holders.as_ref().filter(|h| h.0 == role)? else { return None };
        let now = |u: Id| self.given.get(&(role, u)).copied();
        let new = self.given.iter().filter(|(k, on)| k.0 == role && **on).map(|(k, _)| k.1);
        let new = new.filter(|u| !all.iter().any(|x| x.id == *u)).filter_map(|u| self.known(u));
        Some(new.chain(all.iter().filter(|u| now(u.id) != Some(false))).cloned().collect())
    }

    /// How many people have a role.
    pub fn count(&self, role: Id) -> Option<u32> {
        // The list is exact as long as it isn't cut off.
        let listed = self.holding(role).map(|v| v.len() as u32).filter(|n| *n < 100);
        listed.or_else(|| self.counts.get(&role).copied())
    }

    pub fn known(&self, u: Id) -> Option<&User> {
        self.known.get(&u)
    }

    /// The channels with changes.
    pub fn channels(&self) -> impl Iterator<Item = Id> + '_ {
        self.new.keys().filter_map(|of| if let Of::Channel(c) = of { Some(*c) } else { None })
    }

    /// What is typed into a field that is never saved.
    pub fn look(&self, key: &str) -> &str {
        self.new.get(&Of::Look).and_then(|f| f.get(key)?.as_str()).unwrap_or_default()
    }

    /// Puts something down, or takes it back where that is how it was.
    fn put(&mut self, of: Of, key: &str, v: Value, base: &Value) {
        let fields = self.new.entry(of).or_default();
        if v == *base {
            fields.remove(key);
            if let Of::Channel(c) = of {
                self.was.remove(&(c, key.into()));
            }
        } else {
            fields.insert(key.into(), v);
            if let (Of::Channel(c), true) = (of, key.starts_with("rule:")) {
                self.was.entry((c, key.into())).or_insert_with(|| base.clone());
            }
        }
        self.warned = false;
    }

    /// Lets go of what was about something that is gone.
    pub fn forget(&mut self, of: Of) {
        self.new.remove(&of);
        self.pictures.retain(|k, _| k.0 != of);
        if let Of::Channel(c) = of {
            self.was.retain(|k, _| k.0 != c);
        }
    }

    /// The same for what channels say about a role or a person, in one channel or in all.
    pub fn forget_rule(&mut self, chan: Option<Id>, who: Id) {
        let key = format!("rule:{who}");
        for (of, f) in &mut self.new {
            if matches!(of, Of::Channel(c) if chan.is_none_or(|x| x == *c)) {
                f.remove(&key);
            }
        }
        self.was.retain(|(c, k), _| *k != key || chan.is_some_and(|x| x != *c));
    }

    /// Another page of the same window. What was changed stays.
    pub fn turn(&mut self, from: Page, to: Page) {
        self.release();
        self.new.remove(&Of::Look);
        self.found = None;
        if !matches!((from, to), (Page::Role(_), Page::Role(_))) {
            self.tab = 0;
        }
        let role = |p| matches!(p, Page::Role(_));
        let who = |p| matches!(p, Page::Access(..) | Page::CopyAccess(..) | Page::AddRule(_));
        if (role(from), who(from)) != (role(to), who(to)) {
            self.side = 0.0;
        }
    }

    /// Typing goes nowhere in particular.
    fn release(&mut self) {
        (self.on, self.raw, self.pad, self.held) = (None, None, None, None);
    }

    pub fn on(&self, of: Of, key: &str) -> bool {
        self.on.as_ref().is_some_and(|o| o.0 == of && o.1 == key)
    }
}

/// The search field that takes what is typed while no other field has been chosen.
fn seeks(a: &Admin) -> Option<&'static str> {
    match a.page {
        Page::Roles => Some("roles"),
        Page::Role(_) => match a.desk.tab {
            1 => Some("perms"),
            2 => Some("people"),
            _ => None,
        },
        Page::Access(..) => Some("perms"),
        Page::AddRule(_) | Page::Owner => Some("people"),
        Page::Channels => Some("channels"),
        _ => None,
    }
}

impl Admin {
    /// Where typing goes.
    pub fn typing(&self) -> Option<(Of, String)> {
        self.desk.on.clone().or_else(|| Some((Of::Look, seeks(self)?.to_string())))
    }

    pub fn types_in(&self, of: Of, key: &str) -> bool {
        self.typing().is_some_and(|t| t.0 == of && t.1 == key)
    }
}

impl App {
    /// The settings window, on top or below a menu.
    pub(crate) fn window(&mut self) -> Option<&mut Admin> {
        match self.popup.as_mut().filter(|p| p.stays()).or(self.under.as_deref_mut()) {
            Some(Popup::Admin(a)) => Some(a),
            _ => None,
        }
    }

    /// How something is as far as Fluxer has told.
    pub(crate) fn base(&self, a: &Admin, of: Of, key: &str) -> Value {
        let v = match of {
            Of::Look => json!(""),
            Of::Server => {
                let guild = self.d.guild(a.guild);
                if let Some(f) = key.strip_prefix("feature:") {
                    return json!(guild.is_some_and(|g| g.features.iter().any(|x| x == f)));
                }
                match &a.rows {
                    Some(Ok(Rows::Overview(o))) => match key.strip_prefix("flag:") {
                        Some(n) => json!(o.system_channel_flags & 1 << n.parse::<u8>().unwrap_or(0) != 0),
                        None if key == "vanity" => json!(o.vanity),
                        None => o.raw[key].clone(),
                    },
                    _ if key == "name" => json!(guild.map_or("", |g| &g.name)),
                    _ => Value::Null,
                }
            }
            Of::Role(id) => {
                let Some(r) = self.d.guild(a.guild).and_then(|g| g.roles.get(&id)) else { return Value::Null };
                match key {
                    "name" => json!(r.name),
                    "color" => json!(r.color),
                    "hoist" => json!(r.hoist),
                    "mentionable" => json!(r.mentionable),
                    "icon" => json!(r.icon),
                    "unicode_emoji" => json!(r.unicode_emoji),
                    _ => {
                        let bit = key.strip_prefix("perm:").and_then(|n| n.parse::<u8>().ok());
                        json!(bit.is_some_and(|b| r.permissions & 1 << b != 0))
                    }
                }
            }
            Of::Channel(id) => {
                let c = self.d.channels.get(&id);
                if let Some(who) = key.strip_prefix("rule:").and_then(|n| n.parse::<Id>().ok()) {
                    let rule = c.and_then(|c| c.permission_overwrites.iter().find(|o| o.id == who));
                    let role = self.d.guild(a.guild).is_some_and(|g| g.roles.contains_key(&who));
                    return rule.map_or(Value::Null, |o| rule_value(role, o.allow, o.deny));
                }
                match (&a.rows, c) {
                    (Some(Ok(Rows::Channel(raw))), _) if raw["id"].as_str() == Some(&id.to_string()) => {
                        raw[key].clone()
                    }
                    (_, Some(c)) if key == "name" => json!(c.name),
                    _ => Value::Null,
                }
            }
        };
        plain(key, v)
    }

    /// The same, with what was changed since.
    pub(crate) fn value(&self, a: &Admin, of: Of, key: &str) -> Value {
        match a.desk.new.get(&of).and_then(|f| f.get(key)) {
            Some(v) => v.clone(),
            None => self.base(a, of, key),
        }
    }

    pub(crate) fn text_value(&self, a: &Admin, of: Of, key: &str) -> String {
        self.value(a, of, key).as_str().unwrap_or_default().to_string()
    }

    pub(crate) fn flag_value(&self, a: &Admin, of: Of, key: &str) -> bool {
        self.value(a, of, key).as_bool().unwrap_or(false)
    }

    pub(crate) fn number_value(&self, a: &Admin, of: Of, key: &str) -> i64 {
        number(&self.value(a, of, key))
    }

    /// A role as it will be.
    pub(crate) fn drafted_role(&self, a: &Admin, id: Id) -> Option<Role> {
        let mut r = self.d.guild(a.guild)?.roles.get(&id)?.clone();
        for (k, v) in a.desk.new.get(&Of::Role(id)).into_iter().flatten() {
            match k.as_str() {
                "name" => r.name = v.as_str().unwrap_or_default().into(),
                "color" => r.color = number(v) as u32,
                "hoist" => r.hoist = v.as_bool().unwrap_or(false),
                "mentionable" => r.mentionable = v.as_bool().unwrap_or(false),
                "unicode_emoji" => r.unicode_emoji = v.as_str().filter(|s| !s.is_empty()).map(Into::into),
                k => {
                    if let Some(bit) = k.strip_prefix("perm:").and_then(|n| n.parse::<u8>().ok()) {
                        r.permissions = changes::replace(r.permissions, bit, v.as_bool().unwrap_or(false));
                    }
                }
            }
        }
        Some(r)
    }

    /// A channel with the permissions it will have.
    pub(crate) fn drafted_channel(&self, a: &Admin, id: Id) -> Option<Channel> {
        let mut c = self.d.channels.get(&id)?.clone();
        for (k, v) in a.desk.new.get(&Of::Channel(id)).into_iter().flatten() {
            let Some(who) = k.strip_prefix("rule:").and_then(|n| n.parse::<Id>().ok()) else { continue };
            c.permission_overwrites.retain(|o| o.id != who);
            if !v.is_null() {
                let (allow, deny) = rule_bits(v);
                c.permission_overwrites.push(Overwrite { id: who, allow, deny });
            }
        }
        Some(c)
    }

    pub(crate) fn window_ref(&self) -> Option<&Admin> {
        match self.popup.as_ref().filter(|p| p.stays()).or(self.under.as_deref()) {
            Some(Popup::Admin(a)) => Some(a),
            _ => None,
        }
    }

    /// What someone is called who may only be known from a search.
    pub(crate) fn name_in(&self, a: Option<&Admin>, guild: Id, u: Id) -> String {
        match a.and_then(|a| a.desk.known.get(&u)).filter(|_| !self.d.users.contains_key(&u)) {
            Some(x) => x.display().to_string(),
            None => self.d.user_name(u, guild),
        }
    }

    pub(crate) fn desk_set(&mut self, of: Of, key: &str, v: Value) {
        let Some(a) = self.window_ref().filter(|a| !a.desk.busy) else { return };
        let base = self.base(a, of, key);
        if let Some(a) = self.window() {
            a.desk.put(of, key, v, &base);
        }
        self.all();
    }

    // ---- typing ----

    /// What a field says.
    pub(crate) fn written(&self, a: &Admin, of: Of, key: &str) -> String {
        if let Some(raw) = a.desk.raw.as_ref().filter(|_| a.desk.on(of, key)) {
            return raw.clone();
        }
        match key {
            "color" => match self.number_value(a, of, key) {
                0 => String::new(),
                c => format!("#{c:06x}"),
            },
            "message_history_cutoff" => {
                let t = iso_secs(&self.text_value(a, of, key));
                t.map(|t| iso(crate::local(t).0 * 86400)[..10].to_string()).unwrap_or_default()
            }
            _ => self.text_value(a, of, key),
        }
    }

    fn write(&mut self, of: Of, key: &str, q: String) {
        let Some(a) = self.window_ref() else { return };
        let (guild, old) = (a.guild, self.written(a, of, key));
        let long = q.encode_utf16().count();
        if long > most(key) && long > old.encode_utf16().count() {
            return;
        }
        let raw = matches!(key, "color" | "message_history_cutoff");
        if let Some(a) = self.window().filter(|_| raw) {
            a.desk.raw = Some(q.clone());
        }
        match key {
            "color" => {
                if let Some(c) = colour(&q) {
                    self.desk_set(of, key, json!(c));
                }
            }
            "message_history_cutoff" => {
                if q.trim().is_empty() {
                    self.desk_set(of, key, Value::Null);
                } else if let Ok(t) = crate::server::cutoff(guild, q.trim(), crate::now()) {
                    self.desk_set(of, key, json!(iso(t)));
                }
            }
            _ => {
                // A role has a picture or an emoji, not both.
                if key == "unicode_emoji" && !q.is_empty() {
                    self.desk_set(of, "icon", Value::Null);
                }
                self.desk_set(of, key, json!(q));
            }
        }
        if of == Of::Look {
            if let Some(a) = self.window() {
                if a.desk.tab != 2 {
                    a.scroll = 0.0;
                }
            }
            if key == "people" {
                self.search_at = Some(Instant::now() + Duration::from_millis(250));
            }
        }
        self.all();
    }

    /// A key for one of the fields. Says whether it was used.
    pub(crate) fn desk_key(&mut self, e: &KeyIn) -> bool {
        let Some((of, key)) = self.window_ref().and_then(Admin::typing) else { return false };
        if e.k == K::Enter && (e.ctrl || !long(&key)) {
            if of != Of::Look {
                self.desk_save();
            }
            return of != Of::Look;
        }
        if let Some(mut pad) = self.window().and_then(|a| a.desk.pad.take()) {
            let done = edit_key(&mut pad.ed, &mut self.fonts, e, true);
            let words = pad.words();
            if let Some(a) = self.window() {
                a.desk.pad = Some(pad);
            }
            match done {
                Edited::No => return false,
                Edited::Moved => {}
                Edited::Copied(t) => self.copy(&t),
                Edited::Changed(t) => {
                    if let Some(t) = t {
                        self.copy(&t);
                    }
                    self.write_pad(of, &key, words);
                }
            }
            self.all();
            return true;
        }
        let Some(a) = self.window_ref() else { return false };
        let mut q = self.written(a, of, &key);
        if !self.line.edit(&mut q, e) {
            return false;
        }
        self.write(of, &key, q);
        true
    }

    /// Text that doesn't fit is taken out of the field again.
    fn write_pad(&mut self, of: Of, key: &str, words: String) {
        self.write(of, key, words.clone());
        let Some(a) = self.window_ref() else { return };
        let kept = self.written(a, of, key);
        if kept != words {
            let pad = self.new_pad(&kept);
            if let Some(a) = self.window() {
                a.desk.pad = Some(Box::new(pad));
            }
        }
    }

    pub(crate) fn desk_paste(&mut self, t: &str) -> bool {
        let Some((of, key)) = self.window_ref().and_then(Admin::typing) else { return false };
        if let Some(mut pad) = self.window().and_then(|a| a.desk.pad.take()) {
            self.fonts.pages.put(&mut pad.ed, t);
            let words = pad.words();
            if let Some(a) = self.window() {
                a.desk.pad = Some(pad);
            }
            self.write_pad(of, &key, words);
            return true;
        }
        let Some(a) = self.window_ref() else { return false };
        let mut q = self.written(a, of, &key);
        self.line.put(&mut q, &t.replace('\n', " "));
        self.write(of, &key, q);
        true
    }

    fn new_pad(&mut self, s: &str) -> Pad {
        let mut b = Buffer::new(&mut self.fonts.fs, Metrics::new(14.0, 20.0));
        b.set_wrap(Wrap::WordOrGlyph);
        let attrs = Attrs::new().family(Family::Name(&self.theme.fonts.ui));
        b.set_text(s, &attrs, Shaping::Advanced, None);
        let mut ed = Editor::new(b);
        ed.action(&mut self.fonts.fs, cosmic_text::Action::Motion(Motion::BufferEnd));
        Pad { ed, at: Rect::default() }
    }

    fn desk_focus(&mut self, of: Of, key: String) {
        let (x, y) = self.mouse;
        let n = if self.window_ref().is_some_and(|a| a.desk.pad.is_some()) { self.presses() } else { 1 };
        let Some(a) = self.window_ref() else { return };
        if a.desk.on(of, &key) {
            // The cursor goes to where the click was.
            if let Some(mut pad) = self.window().and_then(|a| a.desk.pad.take()) {
                press_text(&mut pad.ed, &mut self.fonts.fs, (x - pad.at.x, y - pad.at.y), n);
                if let Some(a) = self.window() {
                    a.desk.pad = Some(pad);
                }
            }
            return self.all();
        }
        let now = self.written(a, of, &key);
        let pad = long(&key).then(|| Box::new(self.new_pad(&now)));
        if let Some(a) = self.window() {
            a.desk.release();
            (a.desk.on, a.desk.pad) = (Some((of, key)), pad);
        }
        self.all();
    }

    /// Whether the pointer is on text of several lines that is being edited.
    pub(crate) fn on_pad(&self) -> bool {
        let Some(Popup::Admin(a)) = &self.popup else { return false };
        a.desk.pad.as_ref().is_some_and(|p| p.at.contains(self.mouse.0, self.mouse.1))
    }

    pub(crate) fn drag_pad(&mut self, x: i32, y: i32) {
        let Some(mut pad) = self.window().and_then(|a| a.desk.pad.take()) else { return };
        let at = cosmic_text::Action::Drag { x: x - pad.at.x, y: y - pad.at.y };
        pad.ed.action(&mut self.fonts.fs, at);
        self.dirty = self.dirty.union(&pad.at);
        if let Some(a) = self.window() {
            a.desk.pad = Some(pad);
        }
    }

    // ---- sliders ----

    pub(crate) fn desk_grab(&mut self, slide: Box<Slide>, track: Rect) {
        let Some(a) = self.window() else { return };
        a.desk.held = Some((slide, track));
        self.desk_slide();
    }

    /// The pointer moved with a slider in hand. Says whether there is one.
    pub(crate) fn desk_slide(&mut self) -> bool {
        let (x, edge) = (self.mouse.0, self.px(kit::KNOB / 2.0));
        let Some((s, r)) = self.window().and_then(|a| a.desk.held.as_ref()) else { return false };
        let part = (x - r.x - edge) as f32 / (r.w - 2 * edge).max(1) as f32;
        let last = s.stops.len().saturating_sub(1);
        let to = s.stops[((part.clamp(0.0, 1.0) * last as f32).round() as usize).min(last)];
        let (of, key) = (s.of, s.key.clone());
        self.desk_set(of, &key, json!(to));
        true
    }

    /// Moves a slider by one place, for the arrow keys.
    pub(crate) fn desk_step(&mut self, s: &Slide, up: bool) {
        let Some(a) = self.window_ref() else { return };
        let now = self.number_value(a, s.of, &s.key);
        let at = s.stops.iter().rposition(|n| *n <= now).unwrap_or(0);
        let to = if up { (at + 1).min(s.stops.len() - 1) } else { at.saturating_sub(1) };
        self.desk_set(s.of, &s.key, json!(s.stops[to]));
    }

    pub(crate) fn desk_drop(&mut self) -> bool {
        self.window().is_some_and(|a| a.desk.held.take().is_some())
    }

    // ---- doing ----

    pub fn desk_act(&mut self, d: Do) {
        // A menu closed before this. Its page is still underneath.
        if self.popup.is_none() {
            self.popup = self.under.take().map(|p| *p);
        }
        let Some(guild) = self.window_ref().map(|a| a.guild) else { return };
        match d {
            Do::Focus(of, key) => self.desk_focus(of, key),
            Do::Set(of, key, v) => {
                if key == "icon" || key == "banner" || key.ends_with("splash") {
                    if let Some(a) = self.window() {
                        a.desk.pictures.remove(&(of, key.clone()));
                    }
                }
                self.desk_set(of, &key, v);
                if key == "color" {
                    if let Some(a) = self.window() {
                        a.desk.release();
                    }
                }
            }
            Do::Slide(s) => {
                // From the keyboard it goes on by one place.
                let Some(a) = self.window_ref() else { return };
                let now = self.number_value(a, s.of, &s.key);
                let at = s.stops.iter().position(|n| *n >= now).unwrap_or(0);
                self.desk_set(s.of, &s.key, json!(s.stops[(at + 1) % s.stops.len()]));
            }
            Do::Picture(of, key) => {
                if let Some((_, page)) = self.admin_page() {
                    self.pick_crop(crate::crop::Target::Server(page, guild, of, key));
                }
            }
            Do::Tab(n) => {
                if let Some(a) = self.window() {
                    a.desk.release();
                    a.desk.tab = n;
                    a.desk.found = None;
                    a.desk.new.remove(&Of::Look);
                    a.scroll = 0.0;
                }
                if n == 2 {
                    self.fetch_holders();
                }
                self.all();
            }
            Do::Clear(role) => {
                let Some(a) = self.window_ref() else { return };
                let Some(r) = self.drafted_role(a, role) else { return };
                let all = PERMS.iter().flat_map(|g| g.1).map(|p| p.0);
                let bits: Vec<u8> =
                    all.filter(|b| r.permissions & 1 << b != 0 && self.held_back(a, role, *b).is_none()).collect();
                for bit in bits {
                    self.desk_set(Of::Role(role), &format!("perm:{bit}"), json!(false));
                }
            }
            Do::Rule(chan, who, bit, to) => {
                let Some(c) = self.window_ref().and_then(|a| self.drafted_channel(a, chan)) else { return };
                let (allow, deny) =
                    c.permission_overwrites.iter().find(|o| o.id == who).map_or((0, 0), |o| (o.allow, o.deny));
                let b = 1u64 << bit;
                let (allow, deny) = match to {
                    None => (allow & !b, deny & !b),
                    Some(true) => (allow | b, deny & !b),
                    Some(false) => (allow & !b, deny | b),
                };
                self.set_rule(chan, who, Some((allow, deny)));
            }
            Do::Unrule(chan, who) => self.set_rule(chan, who, None),
            Do::Private(chan, on) => self.make_private(chan, on),
            Do::Admit(chan, who) => self.admit(chan, who),
            Do::Sync(chan) => self.sync_rules(chan),
            Do::NewRole => {
                let body = json!({"name": "New role", "color": 0, "permissions": "0"});
                self.net.job(move |h| {
                    let r = h.call("POST", &format!("/guilds/{guild}/roles"), Some(body));
                    let r = r.and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()));
                    Some(Ev::Desk(guild, Box::new(News::Role(r.map(Box::new)))))
                });
            }
            Do::CopyRole(id) => {
                let Some(r) = self.d.guild(guild).and_then(|g| g.roles.get(&id)).cloned() else { return };
                self.net.job(move |h| {
                    let made = copy_role(h, guild, &r);
                    Some(Ev::Desk(guild, Box::new(News::Role(made.map(Box::new)))))
                });
            }
            Do::Save => self.desk_save(),
            Do::Reset => {
                if let Some(a) = self.window().filter(|a| !a.desk.busy) {
                    a.desk.new.retain(|of, _| *of == Of::Look);
                    a.desk.was.clear();
                    a.desk.pictures.clear();
                    a.desk.warned = false;
                    a.desk.release();
                }
                self.all();
            }
        }
    }

    /// Whether the window may close. If not, it says why.
    pub(crate) fn desk_holds(&mut self) -> bool {
        let Some(Popup::Admin(a)) = &mut self.popup else { return false };
        if !a.desk.dirty() || a.desk.busy {
            return false;
        }
        a.desk.warned = true;
        self.all();
        true
    }

    /// The same for what would put something else in its place, also from a menu over it.
    pub(crate) fn desk_stays(&mut self) -> bool {
        if !self.window_ref().is_some_and(|a| a.desk.dirty() && !a.desk.busy) {
            return false;
        }
        if !matches!(self.popup, Some(Popup::Admin(_))) {
            self.popup = self.under.take().map(|p| *p);
        }
        self.desk_holds()
    }

    /// What stands in the way of saving.
    fn unfit(&self, a: &Admin) -> Option<String> {
        for (of, f) in a.desk.new.iter().filter(|(of, _)| **of != Of::Look) {
            if f.get("name").is_some_and(|v| v.as_str().unwrap_or_default().trim().is_empty()) {
                let what = match of {
                    Of::Role(_) => "A role",
                    Of::Channel(_) => "A channel",
                    _ => "A server",
                };
                return Some(format!("{what} needs a name."));
            }
            if f.get("url").is_some_and(|v| !v.as_str().unwrap_or_default().starts_with("http")) {
                return Some("Write the whole address, with https:// in front.".into());
            }
        }
        match (&a.desk.on, &a.desk.raw) {
            (Some((_, key)), Some(q)) if key == "color" && colour(q).is_none() => {
                Some("Write a colour like #9cbfae.".into())
            }
            (Some((_, key)), Some(q)) if key == "message_history_cutoff" && !q.trim().is_empty() => {
                crate::server::cutoff(a.guild, q.trim(), crate::now()).err().map(Into::into)
            }
            _ => None,
        }
    }

    pub(crate) fn desk_save(&mut self) {
        let Some(a) = self.window_ref().filter(|a| a.desk.dirty() && !a.desk.busy) else { return };
        if let Some(e) = self.unfit(a) {
            return self.say(e);
        }
        let guild = a.guild;
        let mut jobs: Vec<(Of, Fields)> = Vec::new();
        for (of, f) in a.desk.new.iter().filter(|(of, f)| **of != Of::Look && !f.is_empty()) {
            // The server's own link has an address of its own, and can be refused alone.
            let (own, rest): (Fields, Fields) = f.clone().into_iter().partition(|(k, _)| k == "vanity");
            jobs.extend([rest, own].into_iter().filter(|f| !f.is_empty()).map(|f| (*of, f)));
        }
        let was = a.desk.was.clone();
        if let Some(a) = self.window() {
            (a.desk.busy, a.desk.warned) = (true, false);
        }
        self.net.job(move |h| {
            let (mut done, mut problem) = (Vec::new(), None);
            for (of, f) in jobs {
                match send(h, guild, of, &f, &was) {
                    Ok(v) => done.push((of, f, v)),
                    Err(e) => problem = problem.or(Some(e)),
                }
            }
            Some(Ev::Desk(guild, Box::new(News::Saved(done, problem))))
        });
        self.all();
    }

    pub(crate) fn desk_news(&mut self, guild: Id, news: News) {
        match news {
            News::Saved(done, problem) => return self.saved(guild, done, problem),
            News::Role(Ok(r)) => {
                let id = r.id;
                self.on_ev(Ev::RoleUp { guild, role: *r });
                if self.window_ref().is_some_and(|a| a.guild == guild) {
                    self.admin(guild, Page::Role(id));
                    self.desk_focus(Of::Role(id), "name".into());
                }
            }
            News::Channel(Ok(c)) => {
                let (id, link) = (c.id, matches!(c.kind, 2 | 4 | 13 | 998));
                self.on_ev(Ev::ChannelUp(c));
                self.made(None);
                if let Some((g, p)) = self.admin_page().filter(|p| p.0 == guild) {
                    self.admin(g, p);
                } else if !link && self.popup.is_none() && self.d.sees(id) {
                    self.open(id);
                }
            }
            News::Role(Err(e)) => self.say(e),
            News::Channel(Err(e)) => {
                if matches!(self.popup, Some(Popup::Make(_))) {
                    self.made(Some(&e));
                } else {
                    self.say(e);
                }
            }
            news => {
                let Some(a) = self.window().filter(|a| a.guild == guild) else { return };
                if let News::Found(_, Ok(v)) | News::Holders(_, Ok(v)) = &news {
                    a.desk.known.extend(v.iter().map(|u| (u.id, u.clone())));
                }
                match news {
                    News::Counts(v) => {
                        a.desk.counts = v.into_iter().filter_map(|(k, n)| Some((k.parse().ok()?, n))).collect();
                    }
                    News::Known(u) => drop(a.desk.known.insert(u.id, *u)),
                    News::Gave(role, user, on) => {
                        a.desk.given.insert((role, user), on);
                    }
                    News::Ruled(chan, who) => a.desk.forget_rule(Some(chan), who),
                    News::Holders(role, r) => {
                        if let Ok(v) = &r {
                            // What it knows by now needs no reminder.
                            let has = |u| v.iter().any(|x| x.id == u);
                            a.desk.given.retain(|(r, u), on| *r != role || has(*u) != *on);
                        }
                        a.desk.holders = Some((role, r));
                    }
                    News::Found(q, r) => {
                        if a.desk.look("people").trim() == q {
                            match r {
                                Ok(v) => a.desk.found = Some((q, v)),
                                Err(e) => return self.say(e),
                            }
                        }
                    }
                    News::Regions(chan, v) => a.desk.regions = Some((chan, v)),
                    _ => {}
                }
            }
        }
        self.all();
    }

    fn saved(&mut self, guild: Id, done: Vec<(Of, Fields, Value)>, problem: Option<String>) {
        for (of, _, v) in &done {
            // The gateway says the same a moment later.
            match of {
                Of::Role(_) => {
                    if let Ok(role) = serde_json::from_value::<Role>(v.clone()) {
                        self.on_ev(Ev::RoleUp { guild, role });
                    }
                }
                Of::Channel(_) => {
                    if let Ok(c) = serde_json::from_value::<Channel>(v.clone()) {
                        if c.guild_id == guild {
                            self.on_ev(Ev::ChannelUp(Box::new(c)));
                        }
                    }
                }
                _ => {
                    let g = self.d.guilds.iter_mut().find(|g| g.id == guild);
                    if let (Some(g), Ok(f)) = (g, serde_json::from_value::<Vec<String>>(v["features"].clone())) {
                        g.features = f;
                    }
                }
            }
        }
        let Some(a) = self.window().filter(|a| a.guild == guild) else {
            // It was closed meanwhile, but what failed must still be known.
            if let Some(e) = problem {
                self.say(format!("Not everything was saved: {e}"));
            }
            return;
        };
        a.desk.busy = false;
        for (of, sent, v) in done {
            match (&mut a.rows, of) {
                (Some(Ok(Rows::Overview(o))), Of::Server) => o.renew(&sent, v),
                (Some(Ok(Rows::Channel(raw))), Of::Channel(_)) if v["id"] == raw["id"] => **raw = v,
                _ => {}
            }
            for (k, v) in sent {
                if a.desk.new.get(&of).and_then(|f| f.get(&k)) == Some(&v) {
                    a.desk.new.entry(of).or_default().remove(&k);
                    a.desk.pictures.remove(&(of, k.clone()));
                    if let Of::Channel(c) = of {
                        a.desk.was.remove(&(c, k));
                    }
                }
            }
        }
        if !a.desk.dirty() {
            a.desk.release();
        }
        self.say(problem.unwrap_or_else(|| "Changes saved.".into()));
        self.all();
    }

    pub fn cropped_server_picture(&mut self, guild: Id, of: Of, key: &'static str, saved: crate::crop::Saved) {
        self.desk_set(of, key, json!(saved.url));
        if let Of::Role(_) = of {
            self.desk_set(of, "unicode_emoji", json!(""));
        }
        if let Some(a) = self.window().filter(|a| a.guild == guild && a.desk.has(of, key)) {
            if let Some(p) = saved.preview {
                a.desk.pictures.insert((of, key.into()), p);
            }
        }
        self.all();
    }

    // ---- fetching ----

    /// Fetches what a page needs besides its rows.
    pub(super) fn desk_load(&mut self, guild: Id, page: Page) {
        match page {
            Page::Roles | Page::Role(_) => {
                self.net.side(move |h| {
                    let r = h.get::<HashMap<String, u32>>(&format!("/guilds/{guild}/roles/member-counts"));
                    Some(Ev::Desk(guild, Box::new(News::Counts(r.ok()?))))
                });
                if self.window_ref().is_some_and(|a| a.desk.tab == 2) {
                    self.fetch_holders();
                }
            }
            Page::AddRule(_) | Page::Owner => self.fetch_found(),
            Page::Access(c, _) => self.fetch_names(guild, c),
            Page::Channel(id) => {
                self.net.side(move |h| {
                    let rows = h.get::<Value>(&format!("/channels/{id}")).map(|v| Rows::Channel(Box::new(v)));
                    Some(Ev::AdminRows { guild, page, rows })
                });
                if self.d.channels.get(&id).is_some_and(|c| c.kind == 2) && self.d.can_in(id, REGION) {
                    self.net.side(move |h| {
                        let r = h.get::<Vec<Region>>(&format!("/channels/{id}/rtc-regions")).ok()?;
                        Some(Ev::Desk(guild, Box::new(News::Regions(id, r))))
                    });
                }
            }
            _ => {}
        }
    }

    /// Who the people are that a channel says something about.
    fn fetch_names(&mut self, guild: Id, chan: Id) {
        let (Some(c), Some(g)) = (self.d.channels.get(&chan), self.d.guild(guild)) else { return };
        let known = |u: &Id| {
            g.roles.contains_key(u)
                || self.d.users.contains_key(u)
                || self.window_ref().is_some_and(|a| a.desk.known.contains_key(u))
        };
        let new: Vec<Id> = c.permission_overwrites.iter().map(|o| o.id).filter(|u| !known(u)).take(30).collect();
        if new.is_empty() {
            return;
        }
        let tx = self.net.tx.clone();
        self.net.side(move |h| {
            for u in new {
                // Someone who has left has no name here.
                let Ok(m) = h.get::<Value>(&format!("/guilds/{guild}/members/{u}")) else { continue };
                if let Ok(user) = serde_json::from_value::<User>(m["user"].clone()) {
                    tx(Ev::Desk(guild, Box::new(News::Known(Box::new(user)))));
                }
            }
            None
        });
    }

    fn fetch_holders(&mut self) {
        let Some((guild, Page::Role(role))) = self.admin_page() else { return };
        self.fetch_found();
        self.net.side(move |h| {
            let b = json!({"role_ids": [role.to_string()], "limit": 100, "sort_by": "joinedAt", "sort_order": "desc"});
            Some(Ev::Desk(guild, Box::new(News::Holders(role, search(h, guild, b)))))
        });
    }

    /// Looks for the people a list is about to offer.
    pub(crate) fn fetch_found(&mut self) {
        let Some(a) = self.window_ref() else { return };
        let (guild, q) = (a.guild, a.desk.look("people").trim().to_string());
        self.net.side(move |h| {
            let b = crate::judge::wanted(&q, 0);
            let r = search(h, guild, b);
            Some(Ev::Desk(guild, Box::new(News::Found(q, r))))
        });
    }
}

impl Pad {
    fn words(&self) -> String {
        self.ed.with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"))
    }
}

/// People of a server, as Fluxer finds them.
pub(super) fn search(h: &crate::net::Http, guild: Id, body: Value) -> Result<Vec<User>, String> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct One {
        #[serde(deserialize_with = "id")]
        user_id: Id,
        #[serde(deserialize_with = "nul")]
        username: String,
        #[serde(deserialize_with = "nul")]
        global_name: String,
        is_bot: bool,
    }
    #[derive(Deserialize)]
    struct All {
        members: Vec<One>,
    }
    let b = h.call("POST", &format!("/guilds/{guild}/members-search"), Some(body))?;
    let all: All = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
    let user = |m: One| User {
        id: m.user_id,
        username: m.username,
        global_name: m.global_name,
        bot: m.is_bot,
        ..Default::default()
    };
    Ok(all.members.into_iter().map(user).collect())
}

/// A role like another one, right down to its picture.
fn copy_role(h: &crate::net::Http, guild: Id, r: &Role) -> Result<Role, String> {
    let name: String = format!("{} copy", r.name).chars().take(100).collect();
    let mut body = json!({"name": name, "color": r.color, "permissions": r.permissions.to_string()});
    if r.icon.is_some() {
        body["icon_source_role_id"] = json!(r.id.to_string());
    } else if let Some(e) = &r.unicode_emoji {
        body["unicode_emoji"] = json!(e);
    }
    let role = |b: Vec<u8>| serde_json::from_slice::<Role>(&b).map_err(|e| e.to_string());
    let made = role(h.call("POST", &format!("/guilds/{guild}/roles"), Some(body))?)?;
    if !r.hoist && !r.mentionable {
        return Ok(made);
    }
    let more = json!({"hoist": r.hoist, "mentionable": r.mentionable});
    role(h.call("PATCH", &format!("/guilds/{guild}/roles/{}", made.id), Some(more))?)
}

/// Sends what was changed about one thing. A field that is replaced as a whole is read
/// first, so that nothing others did meanwhile is undone.
fn send(
    h: &crate::net::Http,
    guild: Id,
    of: Of,
    new: &Fields,
    was: &BTreeMap<(Id, String), Value>,
) -> Result<Value, String> {
    let empty = |k: &str, v: &Value| match v.as_str() {
        Some("") if k != "name" => Value::Null,
        _ => v.clone(),
    };
    let parts = |start: &str| -> Vec<(String, Value)> {
        new.iter().filter_map(|(k, v)| Some((k.strip_prefix(start)?.to_string(), v.clone()))).collect()
    };
    let mut body = json!({});
    for (k, v) in new.iter().filter(|(k, _)| !k.contains(':')) {
        body[k] = empty(k, v);
    }
    let path = match of {
        Of::Look => return Ok(Value::Null),
        Of::Server if new.contains_key("vanity") => {
            let path = format!("/guilds/{guild}/vanity-url");
            h.call("PATCH", &path, Some(json!({"code": empty("vanity", &new["vanity"])})))?;
            return Ok(Value::Null);
        }
        Of::Server => {
            let path = format!("/guilds/{guild}");
            let (features, flags) = (parts("feature:"), parts("flag:"));
            if !features.is_empty() || !flags.is_empty() {
                let now = h.get::<Value>(&path)?;
                if !features.is_empty() {
                    let old = serde_json::from_value(now["features"].clone()).unwrap_or_default();
                    body["features"] = json!(with_features(old, &features));
                }
                if !flags.is_empty() {
                    let bits = flags.iter().fold(number(&now["system_channel_flags"]) as u64, |bits, (n, on)| {
                        changes::replace(bits, n.parse().unwrap_or(0), on.as_bool().unwrap_or(false))
                    });
                    body["system_channel_flags"] = json!(bits);
                }
            }
            path
        }
        Of::Role(id) => {
            let perms = parts("perm:");
            if !perms.is_empty() {
                let roles = h.get::<Vec<Role>>(&format!("/guilds/{guild}/roles"))?;
                let old = roles.iter().find(|r| r.id == id).ok_or("This role was deleted.")?.permissions;
                let bits = perms.iter().fold(old, |bits, (n, on)| {
                    changes::replace(bits, n.parse().unwrap_or(0), on.as_bool().unwrap_or(false))
                });
                body["permissions"] = json!(bits.to_string());
            }
            format!("/guilds/{guild}/roles/{id}")
        }
        Of::Channel(id) => {
            let path = format!("/channels/{id}");
            let rules = parts("rule:");
            if !rules.is_empty() {
                let now = h.get::<Value>(&path)?;
                let old = now["permission_overwrites"].as_array().cloned().unwrap_or_default();
                let was = |who: &str| was.get(&(id, format!("rule:{who}"))).cloned().unwrap_or(Value::Null);
                body["permission_overwrites"] = json!(with_rules(old, &rules, was)?);
            }
            path
        }
    };
    let b = h.call("PATCH", &path, Some(body))?;
    Ok(serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn with_features(mut old: Vec<String>, new: &[(String, Value)]) -> Vec<String> {
    for (f, on) in new {
        old.retain(|x| x != f);
        if on.as_bool() == Some(true) {
            old.push(f.clone());
        }
    }
    old
}

/// The permissions of a channel with some of them replaced, unless someone else has
/// changed the same ones.
fn with_rules(mut old: Vec<Value>, new: &[(String, Value)], was: impl Fn(&str) -> Value) -> Result<Vec<Value>, String> {
    for (who, rule) in new {
        let at = old.iter().position(|o| o["id"].as_str() == Some(who));
        if at.map_or((0, 0), |i| rule_bits(&old[i])) != rule_bits(&was(who)) {
            return Err("Someone else changed these permissions. Reset, and look at them again.".into());
        }
        if let Some(i) = at {
            old.remove(i);
        }
        if !rule.is_null() {
            let mut rule = rule.clone();
            rule["id"] = json!(who);
            old.push(rule);
        }
    }
    Ok(old)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_put_back_is_no_change() {
        let mut d = Desk::default();
        assert!(!d.dirty());
        d.put(Of::Server, "name", json!("New"), &json!("Old"));
        assert!(d.dirty() && d.has(Of::Server, "name"));
        d.put(Of::Server, "name", json!("Old"), &json!("Old"));
        assert!(!d.dirty());
        // What is searched for is never waiting to be saved.
        d.put(Of::Look, "roles", json!("mod"), &json!(""));
        assert!(!d.dirty() && d.look("roles") == "mod");
        d.turn(Page::Roles, Page::Overview);
        assert_eq!(d.look("roles"), "");
    }

    #[test]
    fn only_the_features_that_were_changed_change() {
        let old = vec!["A".into(), "B".into()];
        let new = [("B".to_string(), json!(false)), ("C".to_string(), json!(true))];
        assert_eq!(with_features(old, &new), ["A", "C"]);
    }

    #[test]
    fn channel_rules_are_replaced_one_by_one_and_never_over_someone_elses() {
        let rule = |id: &str, allow: u64, deny: u64| {
            let mut v = rule_value(true, allow, deny);
            v["id"] = json!(id);
            v
        };
        let old = vec![rule("1", 0, 2048), rule("2", 1024, 0)];
        let new = [("2".to_string(), rule_value(true, 0, 1024)), ("1".to_string(), Value::Null)];
        let was = |who: &str| if who == "1" { rule_value(true, 0, 2048) } else { rule_value(true, 1024, 0) };
        assert_eq!(with_rules(old.clone(), &new, was).unwrap(), [rule("2", 0, 1024)]);
        assert!(with_rules(old, &new, |_| Value::Null).is_err());
        // The first rule for someone.
        let new = [("3".to_string(), rule_value(false, 1, 0))];
        assert_eq!(with_rules(vec![], &new, |_| Value::Null).unwrap()[0]["type"], json!(1));
    }

    #[test]
    fn a_role_just_given_shows_before_the_search_knows() {
        let user = |id| User { id, ..Default::default() };
        let mut d = Desk { holders: Some((9, Ok(vec![user(1), user(2)]))), ..Default::default() };
        d.known.insert(3, user(3));
        d.given.extend([((9, 3), true), ((9, 1), false), ((8, 2), false)]);
        let ids: Vec<Id> = d.holding(9).unwrap().iter().map(|u| u.id).collect();
        assert_eq!(ids, [3, 2]);
        assert_eq!((d.count(9), d.count(8)), (Some(2), None));
        assert_eq!(role_given("/guilds/1/members/2/roles/3"), Some((1, 2, 3)));
        assert_eq!(role_given("/guilds/1/members/@me/roles/3"), None);
    }
}
