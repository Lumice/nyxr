//! The accounts that are signed in here, and changing from one to another. An account is a
//! server and a user ID together: IDs mean nothing outside their server. Each has a folder
//! of its own for its session, drafts, searches and what it had open. The others only stay
//! connected to count and notify: see `beside`.
use crate::app::*;
use crate::canvas::{Canvas, Rect};
use crate::instance::{self, write, HOME};
use crate::model::{Id, User};
use crate::net::Net;
use crate::view::Face;
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Debug)]
pub struct Key {
    pub instance: String,
    pub user: Id,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Known {
    pub key: Key,
    pub name: String,
    pub handle: String,
    /// The session ended, so this one has to sign in again.
    pub ended: bool,
    /// Where the picture is. Empty without one.
    pub face: String,
}

pub struct Accounts {
    root: PathBuf,
    pub list: Vec<Known>,
    /// The one in use. None until a new one has signed in.
    pub active: Option<Key>,
    /// Whose session is in the one file that the oldest versions know.
    old: Option<Key>,
}

impl Default for Accounts {
    fn default() -> Accounts {
        Accounts { root: crate::config_dir(), list: vec![], active: None, old: None }
    }
}

/// The size of an account in the picker.
const CELL: (f32, f32) = (124.0, 134.0);

/// What is used next.
#[derive(Clone, PartialEq, Debug)]
pub enum Next {
    Known(usize),
    /// Asks for a server, and says whether that is to add an account there.
    Add(bool),
    /// A sign-in at this server.
    At(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    List,
    Use(usize),
    Add(bool),
    /// The same, after the question whether to drop what is going on.
    SureUse(usize),
    SureAdd(bool),
}

/// The address the way it is shown.
fn name(instance: &str) -> &str {
    instance.split_once("://").map_or(instance, |i| i.1)
}

/// A server as a part of file names. No two addresses share one: `+` is in no address.
fn host(instance: &str) -> String {
    let end = if instance.starts_with("http://") { "+http" } else { "" };
    let host = name(instance);
    let (host, port) = match host.rfind(':').filter(|i| !host[*i..].contains(']')) {
        Some(i) => (&host[..i], format!("+{}", &host[i + 1..])),
        None => (host, String::new()),
    };
    // Windows allows no colons in names.
    let host: String = host.chars().map(|c| if c == ':' || c == '/' { '-' } else { c }).collect();
    format!("{host}{port}{end}")
}

fn session(path: &Path) -> Option<String> {
    let t = std::fs::read_to_string(path).ok()?;
    Some(t.trim().to_string()).filter(|t| !t.is_empty())
}

/// Whose drafts or searches a file has, if it says so.
fn owner(file: &[u8]) -> Option<Id> {
    let v: serde_json::Value = serde_json::from_slice(file).ok()?;
    v.get("user").or_else(|| v.get("account"))?.as_u64()
}

impl Accounts {
    pub fn load(root: PathBuf) -> Accounts {
        let read = std::fs::read_to_string(root.join("accounts.toml"));
        let t: toml::Table = read.ok().and_then(|s| s.parse().ok()).unwrap_or_default();
        let key = |v: &toml::Value| {
            // The file can be edited by hand.
            let instance = instance::origin(v.get("instance")?.as_str()?).ok()?;
            Some(Key { instance, user: v.get("user")?.as_str()?.parse().ok()? })
        };
        let text = |v: &toml::Value, k: &str| v.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let mut list: Vec<Known> = Vec::new();
        for v in t.get("account").and_then(|v| v.as_array()).into_iter().flatten() {
            let Some(key) = key(v).filter(|k| list.iter().all(|a| a.key != *k)) else { continue };
            let ended = v.get("ended").and_then(|v| v.as_bool()).unwrap_or(false);
            let face = text(v, "picture");
            list.push(Known { key, name: text(v, "name"), handle: text(v, "handle"), ended, face });
        }
        let one = |k: &str| t.get(k).and_then(key).filter(|k| list.iter().any(|a| a.key == *k));
        let (active, old) = (one("active"), one("old"));
        // After signing out it goes on with one that needs no sign-in.
        let active = active.or_else(|| list.iter().find(|a| !a.ended).map(|a| a.key.clone()));
        Accounts { root, active, old, list }
    }

    pub fn save(&self) {
        let key = |k: &Key| {
            let mut t = toml::Table::new();
            t.insert("instance".into(), k.instance.clone().into());
            t.insert("user".into(), k.user.to_string().into());
            t
        };
        let mut t = toml::Table::new();
        for (name, k) in [("active", &self.active), ("old", &self.old)] {
            if let Some(k) = k {
                t.insert(name.into(), key(k).into());
            }
        }
        let rows = self.list.iter().map(|a| {
            let mut t = key(&a.key);
            t.insert("name".into(), a.name.clone().into());
            t.insert("handle".into(), a.handle.clone().into());
            t.insert("ended".into(), a.ended.into());
            t.insert("picture".into(), a.face.clone().into());
            toml::Value::from(t)
        });
        t.insert("account".into(), rows.collect::<Vec<_>>().into());
        let _ = write(&self.root.join("accounts.toml"), t.to_string().as_bytes());
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dir(&self, k: &Key) -> PathBuf {
        self.root.join("accounts").join(host(&k.instance)).join(k.user.to_string())
    }

    /// Whether anyone is or was signed in at a server.
    pub fn known(&self, instance: &str) -> bool {
        self.list.iter().any(|a| a.key.instance == instance)
    }

    /// Where the account in use keeps what is its own.
    pub fn home(&self) -> PathBuf {
        self.active.as_ref().map_or_else(|| self.root.clone(), |k| self.dir(k))
    }

    /// A session whose account isn't known yet: that only comes with the first answer.
    fn fresh(&self, instance: &str) -> PathBuf {
        self.root.join(format!("session-{}", host(instance)))
    }

    /// Where versions without accounts kept what belongs to a server.
    fn before(&self, instance: &str, file: &str) -> PathBuf {
        instance::dir(self.root.clone(), instance).join(file)
    }

    /// What such a version left at a server, as long as it isn't known whose it is.
    fn left(&self, instance: &str) -> Option<String> {
        if self.known(instance) {
            return None;
        }
        // The oldest ones didn't note which server theirs was from. With other accounts
        // here it may be from any of those, so it takes signing in once more.
        let unsure = !self.list.is_empty() && self.unbound();
        let path = self.before(instance, "session");
        (!unsure || instance != HOME).then(|| instance::saved(&path, instance)).flatten()
    }

    /// Whether there is a session that doesn't say which server it is from.
    pub fn unbound(&self) -> bool {
        session(&self.before(HOME, "session")).is_some_and(|t| !t.starts_with('{'))
    }

    /// The session to connect to `instance` with.
    pub fn token(&self, instance: &str) -> Option<String> {
        let own = self.active.as_ref().filter(|k| k.instance == instance);
        own.and_then(|k| session(&self.dir(k).join("session")))
            .or_else(|| session(&self.fresh(instance)))
            .or_else(|| self.left(instance))
    }

    /// Keeps a new session until it is known whose it is.
    pub fn signed_in(&self, instance: &str, token: &str) -> std::io::Result<()> {
        write(&self.fresh(instance), token.as_bytes())
    }

    /// The account behind a session is known. Says whether another one was in use before.
    pub fn arrived(&mut self, instance: &str, user: &User, token: &str) -> std::io::Result<bool> {
        let key = Key { instance: instance.into(), user: user.id };
        let dir = self.dir(&key);
        let was = (self.active.clone(), self.list.clone(), self.old.clone());
        if !self.known(instance) {
            let same = self.left(instance).as_deref() == Some(token);
            if same && instance == HOME {
                self.old = Some(key.clone());
            }
            // Copies, so that going back to the version before finds everything. After a
            // session that ended, the files themselves say whose they are. What is here
            // already is newer, also if the list of accounts was lost.
            let _ = crate::os::own_dir(&dir);
            for f in ["drafts", "searches"] {
                let Ok(b) = std::fs::read(self.before(instance, f)) else { continue };
                if owner(&b).map_or(same, |o| o == user.id) && !dir.join(f).exists() {
                    let _ = write(&dir.join(f), &b);
                }
            }
        }
        let face = self.list.iter().find(|a| a.key == key).map(|a| a.face.clone()).unwrap_or_default();
        let now = Known { key: key.clone(), name: user.display().into(), handle: user.handle(), ended: false, face };
        match self.list.iter_mut().find(|a| a.key == key) {
            Some(a) => *a = now,
            None => self.list.push(now),
        }
        let other = was.0.as_ref() != Some(&key);
        self.active = Some(key);
        let mut kept = Ok(());
        if !token.is_empty() {
            if session(&dir.join("session")).as_deref() != Some(token) {
                kept = write(&dir.join("session"), token.as_bytes());
                let before = self.before(HOME, "session");
                let same = instance::saved(&before, HOME).as_deref() == Some(token);
                if kept.is_ok() && !same && self.old == self.active {
                    let _ = write(&before, token.as_bytes());
                }
            }
            if kept.is_ok() && session(&self.fresh(instance)).as_deref() == Some(token) {
                let _ = std::fs::remove_file(self.fresh(instance));
            }
        }
        if was != (self.active.clone(), self.list.clone(), self.old.clone()) {
            self.save();
        }
        kept.map(|()| other)
    }

    /// Deletes the session in use and nothing else.
    fn drop_session(&mut self, instance: &str) {
        let _ = std::fs::remove_file(self.fresh(instance));
        let own = self.active.as_ref().map(|k| self.dir(k).join("session"));
        let token = own.as_ref().and_then(|p| session(p));
        // An earlier version may have signed in to another account since.
        let before = self.before(instance, "session");
        if !self.known(instance) || token.is_some() && token == instance::saved(&before, instance) {
            let _ = std::fs::remove_file(before);
        }
        if let Some(p) = own {
            let _ = std::fs::remove_file(p);
        }
    }

    /// The session ended. Its account stays in the list.
    pub fn ended(&mut self, instance: &str) {
        self.drop_session(instance);
        if let Some(a) = self.list.iter_mut().find(|a| Some(&a.key) == self.active.as_ref()) {
            a.ended = true;
            self.save();
        }
    }

    /// The same for one that isn't in use.
    pub fn lapsed(&mut self, k: &Key) {
        let path = self.dir(k).join("session");
        let before = self.before(&k.instance, "session");
        if session(&path).is_some_and(|t| instance::saved(&before, &k.instance) == Some(t)) {
            let _ = std::fs::remove_file(before);
        }
        let _ = std::fs::remove_file(path);
        if let Some(a) = self.list.iter_mut().find(|a| a.key == *k) {
            a.ended = true;
            self.save();
        }
    }

    /// The session of any account.
    pub fn token_of(&self, k: &Key) -> Option<String> {
        session(&self.dir(k).join("session"))
    }

    /// Remembers how an account looks, to show it while it isn't connected.
    pub fn looks(&mut self, k: &Key, u: &User, media: &str) {
        let Some(a) = self.list.iter_mut().find(|a| a.key == *k) else { return };
        let face = match u.avatar.as_str() {
            "" => String::new(),
            hash => format!("{media}/avatars/{}/{hash}.webp?size=128&animated=false", u.id),
        };
        let now = (u.display().to_string(), u.handle(), face);
        if now != (a.name.clone(), a.handle.clone(), a.face.clone()) {
            (a.name, a.handle, a.face) = now;
            self.save();
        }
    }

    /// Signing out takes everything along that the account had here.
    pub fn forget(&mut self, instance: &str) {
        // Someone else may have signed in since, in an earlier version. Theirs stays.
        let there = instance::saved(&self.before(instance, "session"), instance);
        let theirs = there.is_some() && there != self.token(instance);
        self.drop_session(instance);
        let old = self.old == self.active;
        let user = self.active.as_ref().map(|k| k.user);
        if let Some(k) = self.active.take() {
            let _ = std::fs::remove_dir_all(self.dir(&k));
            self.list.retain(|a| a.key != k);
        }
        if !theirs && (old || !self.known(instance)) {
            // They were copied from there, or belong to a session without an account.
            for f in ["drafts", "searches", "places.toml"] {
                let path = self.before(instance, f);
                let of = std::fs::read(&path).ok().and_then(|b| owner(&b));
                if of.is_none() || user.is_none() || of == user {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        if old {
            self.old = None;
        }
        self.save();
    }

    pub fn shown(&self, i: usize) -> String {
        let a = &self.list[i];
        crate::text::line(if a.name.is_empty() { &a.handle } else { &a.name }).into_owned()
    }

    /// What tells it from the others, or what it needs. Often nothing.
    pub fn below(&self, i: usize) -> String {
        let a = &self.list[i];
        let twin = self.list.iter().any(|b| b.key != a.key && b.name == a.name && b.key.instance == a.key.instance);
        if a.ended {
            "Sign in again".into()
        } else if twin {
            crate::text::line(&a.handle).into_owned()
        } else if self.list.iter().any(|a| a.key.instance != HOME) {
            // Where all are on fluxer.com, saying so tells nobody anything.
            name(&a.key.instance).into()
        } else {
            String::new()
        }
    }

    /// How an account is called in lists.
    pub fn label(&self, i: usize) -> String {
        let a = &self.list[i];
        let twin = self.list.iter().any(|b| b.key != a.key && b.name == a.name && b.key.instance == a.key.instance);
        let mut s = crate::text::line(if twin || a.name.is_empty() { &a.handle } else { &a.name }).into_owned();
        if a.key.instance != HOME {
            s += &format!(" on {}", name(&a.key.instance));
        }
        if a.ended {
            s += " (sign in again)";
        }
        s
    }

    pub fn is_active(&self, i: usize) -> bool {
        self.list.get(i).is_some_and(|a| Some(&a.key) == self.active.as_ref())
    }

    /// Whose notification it is.
    pub fn whose(&self, n: &crate::notify::Notice) -> Option<usize> {
        self.list.iter().position(|a| a.key.user == n.account && instance::mark(&a.key.instance) == n.server)
    }
}

impl App {
    /// READY says whose session it is.
    pub fn account_came(&mut self, user: &User) {
        let (first, token) = (self.cfg.accounts.active.is_none(), self.net.http.token());
        let instance = self.cfg.instance.clone();
        match self.cfg.accounts.arrived(&instance, user, &token) {
            Ok(false) => {}
            Ok(true) => {
                self.cfg.arrive(first);
                self.cfg.save();
            }
            Err(e) => {
                self.cfg.translate_channels.clear();
                self.cfg.translate_to = "en".into();
                self.say(format!("Couldn't save the session: {e}"));
            }
        }
        if let Some(k) = self.cfg.accounts.active.clone() {
            self.cfg.accounts.looks(&k, user, &self.net.http.media);
        }
        self.back = None;
        self.adding = false;
    }

    pub fn accounts_act(&mut self, d: Do) {
        if !matches!(d, Do::SureUse(_)) {
            self.bound = None;
        }
        let (next, sure) = match d {
            Do::List => return self.accounts_menu(),
            Do::Use(i) => (Next::Known(i), false),
            Do::SureUse(i) => (Next::Known(i), true),
            Do::Add(new) => (Next::Add(new), false),
            Do::SureAdd(new) => (Next::Add(new), true),
        };
        let gone = matches!(next, Next::Known(i) if i >= self.cfg.accounts.list.len());
        if gone || matches!(next, Next::Known(i) if self.cfg.accounts.is_active(i)) {
            return;
        }
        if let Some(what) = self.unfinished().filter(|_| !sure) {
            let act = match next {
                Next::Known(i) => Do::SureUse(i),
                Next::Add(new) => Do::SureAdd(new),
                Next::At(_) => return,
            };
            let items = vec![(format!("{what} and switch"), Act::Accounts(act)), ("Stay".into(), Act::Close)];
            self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
        } else {
            self.next = Some(next);
        }
    }

    /// Opens the picker with the account after the one in use, so that Enter goes there.
    /// Asked for again, it moves on.
    fn accounts_menu(&mut self) {
        let n = self.cfg.accounts.list.len();
        let now = (0..n).find(|i| self.cfg.accounts.is_active(*i));
        let sel = match self.popup {
            Some(Popup::Accounts { sel }) => (sel + 1) % (n + 1),
            _ => now.filter(|_| n > 1).map_or(0, |i| (i + 1) % n),
        };
        if let Some(Popup::Accounts { sel: old }) = &mut self.popup {
            *old = sel;
        } else {
            self.over(Popup::Accounts { sel });
        }
        self.all();
    }

    /// How many stand beside each other.
    fn accounts_wide(&self) -> usize {
        let room = (self.size.0 - self.px(48.0)) / self.px(CELL.0);
        (self.cfg.accounts.list.len() + 1).min(room.clamp(1, 6) as usize)
    }

    pub fn accounts_key(&mut self, sel: usize, k: K) {
        let (last, wide) = (self.cfg.accounts.list.len(), self.accounts_wide());
        let to = match k {
            K::Left => sel.saturating_sub(1),
            K::Right => sel + 1,
            K::Up => sel.checked_sub(wide).unwrap_or(sel),
            K::Down if sel + wide <= last => sel + wide,
            K::Enter => return self.act(self.account_act(sel)),
            _ => sel,
        };
        self.popup = Some(Popup::Accounts { sel: to.min(last) });
        self.all();
    }

    fn account_act(&self, i: usize) -> Act {
        match i {
            i if i >= self.cfg.accounts.list.len() => Act::Accounts(Do::Add(true)),
            i if self.cfg.accounts.is_active(i) => Act::Close,
            i => Act::Accounts(Do::Use(i)),
        }
    }

    /// Every account with its picture, its name and what waits for it.
    pub fn accounts_view(&mut self, cv: &mut Canvas, sel: usize) {
        let t = self.theme.clone();
        let c = &t.colors;
        let all = self.cfg.accounts.list.clone();
        let (n, wide) = (all.len() + 1, self.accounts_wide());
        let (cw, ch, p) = (self.px(CELL.0), self.px(CELL.1), self.px(12.0));
        let rows = n.div_ceil(wide) as i32;
        let (w, h) = (wide as i32 * cw + 2 * p, rows * ch + 2 * p);
        let r = Rect::new((self.size.0 - w) / 2, ((self.size.1 - h) / 3).max(0), w, h);
        self.panel(cv, r);
        let bg = if t.shape.rule == crate::theme::Rule::Double { c.bg } else { c.raised };
        for i in 0..n {
            let at = (i % wide) as i32 * cw;
            let cell = Rect::new(r.x + p + at, r.y + p + (i / wide) as i32 * ch, cw, ch);
            let mut under = bg;
            if i == sel || self.hot(&cell) {
                let fill = if i == sel { c.selected } else { c.hover };
                cv.rrect(cell, self.px(t.shape.radius as f32), fill);
                if fill >> 24 == 255 {
                    under = fill;
                }
            }
            let ink = if i == sel { c.selected_text } else { c.text };
            let s = self.px(64.0);
            let av = Rect::new(cell.x + (cw - s) / 2, cell.y + self.px(14.0), s, s);
            let rad = s * self.round() / 100;
            let name = Rect::new(cell.x + self.px(6.0), av.bottom() + self.px(8.0), cw - self.px(12.0), self.px(20.0));
            if let Some(a) = all.get(i) {
                let active = self.cfg.accounts.is_active(i);
                if active {
                    let (o, i) = (self.px(5.0), self.px(2.0));
                    let ring = |d: i32| Rect::new(av.x - d, av.y - d, s + 2 * d, s + 2 * d);
                    cv.rrect(ring(o), if rad == 0 { 0 } else { rad + o }, c.accent);
                    cv.rrect(ring(i), if rad == 0 { 0 } else { rad + i }, under);
                }
                let shown = self.cfg.accounts.shown(i);
                let face = Some(a.face.clone()).filter(|f| !f.is_empty());
                self.icon(cv, av, face, &shown, a.key.user, rad);
                let waits = self.beside.unread_of(&a.key);
                if waits > 0 {
                    self.badge(cv, av.right() + self.px(6.0), av.y + self.px(6.0), waits);
                }
                self.centre(cv, &shown, name, Face::Name, ink);
                let below = self.cfg.accounts.below(i);
                let line = Rect { y: name.bottom(), h: self.px(16.0), ..name };
                let col = match i == sel {
                    true => crate::tint::mix(c.selected_text, c.selected, 0.25),
                    false if a.ended => c.danger,
                    false => c.muted,
                };
                self.centre(cv, &below, line, Face::Small, col);
            } else {
                cv.rrect(av, rad, c.input);
                self.centre(cv, "+", av, Face::Big, c.muted);
                self.centre(cv, "Add account", name, Face::Ui, ink);
            }
            let act = self.account_act(i);
            self.on(cell, act);
        }
    }

    /// What would be lost by changing accounts now. Texts are kept as drafts.
    fn unfinished(&self) -> Option<String> {
        let files = !self.files.is_empty() || self.drafts.values().any(|d| !d.files.is_empty());
        let edit = self.editing.is_some() || self.drafts.values().any(|d| d.editing.is_some());
        let parts = [
            (self.voice.call.is_some(), "leave the call"),
            (self.pending.iter().any(|p| p.error.is_none()) || !self.posting.is_empty(), "stop sending"),
            (self.pending.iter().any(|p| p.error.is_some()), "drop what wasn't sent"),
            (self.recorder.is_some(), "drop the recording"),
            (files, "drop the waiting files"),
            (edit, "drop the edit"),
        ];
        let s = parts.iter().filter(|p| p.0).map(|p| p.1).collect::<Vec<_>>().join(", ");
        let mut c = s.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect())
    }

    /// After signing out: the next account that needs no sign-in, or the sign-in.
    pub fn after_sign_out(&mut self) {
        let next = self.cfg.accounts.list.iter().position(|a| !a.ended);
        self.next = Some(next.map_or_else(|| Next::At(self.cfg.instance.clone()), Next::Known));
    }

    /// Puts a fresh app in place of this one if another account was chosen. The window
    /// stays. Must not run while something else still works on the old one.
    pub fn change_over(&mut self) -> bool {
        let Some(next) = self.next.take() else { return false };
        if let Next::Known(i) = next {
            if i >= self.cfg.accounts.list.len() {
                return false;
            }
        }
        // As long as it is clear whose they are.
        let from = self.cfg.accounts.active.clone();
        if from.is_some() && !self.save_drafts() {
            self.say("Couldn't save drafts. Check the settings folder.");
            return false;
        }
        self.leave();
        self.stop_audio();
        self.stop_camera();
        self.stop_sharing();
        self.give_up();
        self.upload_finish();
        self.stop_translating();
        self.net.disconnected();
        self.park();
        if from.is_none() && !self.headless {
            // Nobody is left who could open them.
            crate::os::clear_notifications();
        }
        let (server, key) = match &next {
            Next::Known(i) => {
                let k = self.cfg.accounts.list[*i].key.clone();
                (k.instance.clone(), Some(k))
            }
            Next::Add(_) => (self.cfg.instance.clone(), None),
            Next::At(to) => (to.clone(), None),
        };
        let entered = self.cfg.enter(&server, key);
        if entered.is_ok() && self.cfg.accounts.active.is_some() {
            // Until someone has signed in, a restart goes back to the account before.
            self.cfg.accounts.save();
        }
        let back = self.back.take().or(from);
        let parked = self.cfg.accounts.active.clone().and_then(|k| self.parked.take(&k));
        let parked = parked.filter(|_| self.cfg.accounts.token(&self.cfg.instance).is_some());
        let cfg = std::mem::take(&mut self.cfg);
        // Changing the server during the first sign-in keeps the choices.
        let first = matches!(next, Next::Add(false)) && entered.is_ok();
        let first_look = self.first_look.take().filter(|_| first);
        self.succeed(Net::opening(self.net.desktop.clone()), cfg);
        self.first_look = first_look.map(|mut look| {
            look.clear_previews();
            look
        });
        match next {
            Next::Add(new) if entered.is_ok() => {
                (self.back, self.adding) = (back, new);
                // Nothing is asked of any server before one is chosen.
                self.ask_server();
            }
            _ => match parked {
                Some(p) => {
                    self.net.workers(p.http());
                    self.net.want_live(self.cfg.mod_view);
                    self.sign_in();
                    self.unpark(p);
                }
                None => self.try_server(self.cfg.instance.clone(), self.cfg.allow_http),
            },
        }
        if entered.is_err() {
            self.say("Couldn't save or load settings, so nothing was switched.");
        }
        crate::give_back_memory();
        true
    }

    pub(crate) fn other_accounts(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.cfg.accounts.list.len()).filter(|&i| !self.cfg.accounts.is_active(i))
    }

    /// Ways to the other accounts, for screens without a profile bar.
    pub fn others_view(&mut self, cv: &mut Canvas, mut r: Rect) {
        for i in self.other_accounts().collect::<Vec<_>>() {
            if r.bottom() > self.size.1 {
                return;
            }
            let s = format!("Switch to {}", self.cfg.accounts.label(i));
            self.button(cv, r, &s, Act::Accounts(Do::Use(i)), false);
            r.y += r.h + self.px(8.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Ev;
    use serde_json::json;
    use std::sync::{mpsc, Arc, Mutex};

    const OTHER: &str = "https://chat.example.com";

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("nyxr-accounts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn who(id: Id, name: &str) -> User {
        User { id, username: name.into(), ..Default::default() }
    }
    fn read(d: &Dir, f: &str) -> Option<String> {
        std::fs::read_to_string(d.0.join(f)).ok()
    }

    #[test]
    fn the_login_of_an_earlier_version_moves_and_stays_where_that_finds_it() {
        let d = dir("move");
        std::fs::write(d.0.join("session"), "one\n").unwrap();
        std::fs::write(d.0.join("drafts"), "text").unwrap();
        std::fs::write(d.0.join("config.toml"), "instance = \"https://fluxer.com\"\nlast_channel = \"7\"\n").unwrap();
        let mut cfg = Config::load_in(&d.0);
        assert_eq!((cfg.instance.as_str(), cfg.last), (HOME, 7));
        // Whose it is wasn't noted, so no other server gets it.
        assert_eq!(cfg.accounts.token(OTHER), None);
        assert_eq!(cfg.accounts.token(HOME).as_deref(), Some("one"));
        assert!(cfg.accounts.arrived(HOME, &who(5, "me"), "one").unwrap());
        cfg.arrive(true);
        cfg.save();
        assert_eq!(cfg.last, 7);
        assert_eq!(read(&d, "accounts/fluxer.com/5/session").as_deref(), Some("one"));
        assert_eq!(read(&d, "accounts/fluxer.com/5/drafts").as_deref(), Some("text"));

        // The second account is on another server and has the same ID.
        cfg.enter(OTHER, None).unwrap();
        assert_eq!((cfg.last, cfg.accounts.token(OTHER)), (0, None));
        cfg.accounts.signed_in(OTHER, "two").unwrap();
        assert_eq!(cfg.accounts.token(OTHER).as_deref(), Some("two"));
        assert!(cfg.accounts.arrived(OTHER, &who(5, "me"), "two").unwrap());
        cfg.arrive(true);
        cfg.last = 9;
        cfg.save();
        assert!(!d.0.join("session-chat.example.com").exists());

        // An earlier version finds its session, and still sends it to the right server.
        assert_eq!(read(&d, "session").as_deref(), Some("one\n"));
        let old: toml::Table = read(&d, "config.toml").unwrap().parse().unwrap();
        assert_eq!((old["instance"].as_str(), old.get("last_channel")), (Some(HOME), None));

        let mut cfg = Config::load_in(&d.0);
        assert_eq!((cfg.instance.as_str(), cfg.last, cfg.accounts.list.len()), (OTHER, 9, 2));
        assert_eq!(cfg.accounts.token(OTHER).as_deref(), Some("two"));
        assert_eq!(cfg.accounts.token(HOME), None);
        // Signing out of one leaves the other alone.
        cfg.accounts.forget(OTHER);
        assert!(!d.0.join("accounts/chat.example.com/5").exists());
        assert_eq!(read(&d, "accounts/fluxer.com/5/session").as_deref(), Some("one"));
        assert_eq!(read(&d, "session").as_deref(), Some("one\n"));
        // Starting again goes on with it.
        cfg.accounts = Accounts::load(d.0.clone());
        assert_eq!(cfg.accounts.active.as_ref().unwrap().instance, HOME);
        cfg.accounts.forget(HOME);
        assert!(read(&d, "session").is_none() && read(&d, "drafts").is_none() && cfg.accounts.list.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn nobody_else_can_read_a_session() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("private");
        let mut a = Accounts::load(d.0.clone());
        a.signed_in(OTHER, "secret").unwrap();
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o77;
        assert_eq!(mode(a.fresh(OTHER)), 0);
        a.arrived(OTHER, &who(5, "me"), "secret").unwrap();
        for f in ["accounts.toml", "accounts", "accounts/chat.example.com/5", "accounts/chat.example.com/5/session"] {
            assert_eq!(mode(d.0.join(f)), 0, "{f}");
        }
        assert!(!read(&d, "accounts.toml").unwrap().contains("secret"));
    }

    #[test]
    fn drafts_move_to_the_account_they_are_from() {
        let d = dir("owner");
        std::fs::write(d.0.join("session"), "ended").unwrap();
        std::fs::write(d.0.join("drafts"), r#"{"user":5}"#).unwrap();
        std::fs::write(d.0.join("searches"), r#"{"account":6}"#).unwrap();
        // The session ended, so there is another one now. The files say whose they are.
        let mut a = Accounts::load(d.0.clone());
        a.arrived(HOME, &who(5, "me"), "new").unwrap();
        assert_eq!(read(&d, "accounts/fluxer.com/5/drafts").as_deref(), Some(r#"{"user":5}"#));
        assert!(read(&d, "accounts/fluxer.com/5/searches").is_none());
        // The list of accounts is lost. What was written since isn't replaced.
        std::fs::write(d.0.join("accounts/fluxer.com/5/drafts"), "newer").unwrap();
        std::fs::remove_file(d.0.join("accounts.toml")).unwrap();
        let mut a = Accounts::load(d.0.clone());
        a.arrived(HOME, &who(5, "me"), "new").unwrap();
        assert_eq!(read(&d, "accounts/fluxer.com/5/drafts").as_deref(), Some("newer"));
    }

    #[test]
    fn signing_out_leaves_what_someone_else_wrote_in_an_earlier_version() {
        let d = dir("theirs");
        std::fs::write(d.0.join("session"), "one").unwrap();
        std::fs::write(d.0.join("drafts"), r#"{"user":5}"#).unwrap();
        let mut a = Accounts::load(d.0.clone());
        a.arrived(HOME, &who(5, "me"), "one").unwrap();
        std::fs::write(d.0.join("session"), "theirs").unwrap();
        std::fs::write(d.0.join("drafts"), r#"{"user":6}"#).unwrap();
        a.forget(HOME);
        assert!(!d.0.join("accounts/fluxer.com/5").exists());
        assert_eq!(read(&d, "session").as_deref(), Some("theirs"));
        assert_eq!(read(&d, "drafts").as_deref(), Some(r#"{"user":6}"#));
    }

    #[test]
    fn accounts_are_told_apart_by_server_and_id() {
        let mut a = Accounts { root: PathBuf::from("/dev/null/nyxr"), ..Default::default() };
        for (instance, id, name) in [(HOME, 5, "me"), (OTHER, 5, "me"), (HOME, 6, "dice")] {
            a.list.push(Known {
                key: Key { instance: instance.into(), user: id },
                name: name.into(),
                handle: name.into(),
                ended: id == 6,
                face: String::new(),
            });
        }
        assert_eq!([a.label(0), a.label(1)], ["me", "me on chat.example.com"]);
        assert_eq!(a.label(2), "dice (sign in again)");
        let n =
            |server, account| crate::notify::Notice { server: instance::mark(server), account, ..Default::default() };
        assert_eq!([a.whose(&n(HOME, 5)), a.whose(&n(OTHER, 5)), a.whose(&n(OTHER, 6))], [Some(0), Some(1), None]);
        assert_ne!(a.dir(&a.list[0].key), a.dir(&a.list[1].key));
    }

    /// An app with two accounts, the first of them in use. Nothing answers at their servers.
    fn two(d: &Dir) -> (App, mpsc::Receiver<Ev>) {
        const FIRST: &str = "http://127.0.0.1:1";
        let mut a = Accounts::load(d.0.clone());
        a.arrived("http://127.0.0.1:2", &who(1, "dice"), "two").unwrap();
        a.active = None;
        a.arrived(FIRST, &who(1, "me"), "one").unwrap();
        let cfg = Config::load_in(&d.0);
        assert_eq!(cfg.instance, FIRST);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let net = Net::opening(Arc::new(move |e| drop(tx.lock().unwrap().send(e))));
        net.http.set_token("one");
        let mut a = App::new(net, cfg, 1.0);
        a.headless = true;
        a.on_ev(ready("me"));
        assert!(a.screen == Screen::Main);
        (a, rx)
    }

    fn ready(name: &str) -> Ev {
        let r = json!({"session_id": "s", "user": {"id": "1", "username": name},
            "guilds": [{"id": "10", "properties": {"name": "Tea"}, "channels": [{"id": "100", "name": "general"}]}]});
        Ev::Ready(Box::new(serde_json::from_value(r).unwrap()))
    }

    #[test]
    fn late_answers_after_a_change_reach_nobody() {
        let d = dir("late");
        let (mut a, rx) = two(&d);
        a.open(100);
        a.set_editor("a secret plan");
        a.cfg.translate_channels.insert(100);
        a.translations.wait_for(123, true);
        let (old, was) = (a.net.tx.clone(), a.net.http.clone());
        a.accounts_act(Do::Use(0));
        assert!(a.change_over());
        assert_eq!((a.cfg.instance.as_str(), a.d.me.id, a.chan), ("http://127.0.0.1:2", 0, 0));
        assert!(a.ed_string().is_empty() && a.drafts.is_empty() && a.logs.is_empty());
        assert!(was.token().is_empty());
        assert!(!a.translations.has(123) && !a.auto_translated(100));

        // The IDs are the same on both servers, so only the connection tells them apart.
        old(ready("me"));
        old(Ev::LoggedOut);
        old(Ev::LoggedIn("one".into()));
        for e in rx.try_iter() {
            a.on_ev(e);
        }
        assert!(a.screen == Screen::Connecting && a.d.guilds.is_empty());
        assert!(a.cfg.accounts.list.iter().all(|k| !k.ended));
        assert_eq!(a.cfg.accounts.token("http://127.0.0.1:2").as_deref(), Some("two"));
        assert!(!read(&d, "accounts/127.0.0.1+2+http/1/drafts").unwrap_or_default().contains("secret"));
        assert!(read(&d, "accounts/127.0.0.1+1+http/1/drafts").unwrap().contains("secret"));
    }

    #[test]
    fn two_accounts_at_one_server_share_nothing() {
        let d = dir("same");
        let mut a = Accounts::load(d.0.clone());
        a.arrived(HOME, &who(1, "me"), "one").unwrap();
        a.arrived(HOME, &who(2, "dice"), "two").unwrap();
        let mut cfg = Config::load_in(&d.0);
        let key = |user| Some(Key { instance: HOME.into(), user });
        (cfg.last, cfg.instance) = (20, HOME.into());
        cfg.enter(HOME, key(1)).unwrap();
        assert_eq!((cfg.last, cfg.accounts.token(HOME).as_deref()), (0, Some("one")));
        cfg.last = 10;
        cfg.translate_channels.insert(100);
        cfg.translate_to = "fr".into();
        // Adding a third one starts without a session and leaves nothing behind.
        cfg.enter(HOME, None).unwrap();
        assert_eq!((cfg.last, cfg.accounts.token(HOME)), (0, None));
        cfg.last = 30;
        cfg.enter(HOME, key(2)).unwrap();
        assert_eq!((cfg.last, cfg.accounts.token(HOME).as_deref()), (20, Some("two")));
        assert!(cfg.translate_channels.is_empty());
        assert_eq!(cfg.translate_to, "en");
        cfg.accounts.forget(HOME);
        cfg.enter(HOME, key(1)).unwrap();
        cfg.accounts.save();
        let cfg = Config::load_in(&d.0);
        assert!(cfg.translate_channels.contains(&100));
        assert_eq!(cfg.translate_to, "fr");
        assert_eq!((cfg.last, cfg.accounts.token(HOME).as_deref(), cfg.accounts.list.len()), (10, Some("one"), 1));
    }

    #[test]
    fn turning_google_off_revokes_consent_for_unloaded_accounts() {
        let d = dir("translation");
        let mut a = Accounts::load(d.0.clone());
        a.arrived(HOME, &who(1, "me"), "one").unwrap();
        a.arrived(OTHER, &who(2, "dice"), "two").unwrap();
        let other = Key { instance: OTHER.into(), user: 2 };
        write(&a.dir(&other).join("state.toml"), b"translate_to = \"fr\"\ntranslate_channels = [\"100\"]\n").unwrap();
        let mut cfg = Config::load_in(&d.0);
        assert!(cfg.translate_channels.contains(&100));
        let first = Key { instance: HOME.into(), user: 1 };
        cfg.enter(HOME, Some(first.clone())).unwrap();
        cfg.translate_channels.insert(200);
        cfg.save();
        let mut app = App::new(Net::opening(Arc::new(|_| {})), cfg, 1.0);
        let change = crate::me::Flip::Chat(crate::view::display::Change::Translate);
        app.flip(change);

        let cfg = Config::load_in(&d.0);
        assert!(!cfg.display.translate);
        let mut app = App::new(Net::opening(Arc::new(|_| {})), cfg, 1.0);
        app.flip(change);
        let mut cfg = Config::load_in(&d.0);
        assert!(cfg.display.translate);
        cfg.enter(OTHER, Some(other.clone())).unwrap();
        assert!(cfg.translate_channels.is_empty());
        assert_eq!(cfg.translate_to, "fr");
        cfg.translate_channels.insert(101);
        cfg.enter(HOME, Some(first)).unwrap();
        assert!(cfg.translate_channels.is_empty());
        cfg.enter(OTHER, Some(other)).unwrap();
        assert_eq!(cfg.translate_channels, [101].into_iter().collect());
    }

    #[test]
    fn a_login_of_the_version_with_servers_moves_to_its_account() {
        let d = dir("servers");
        let old = instance::dir(d.0.clone(), OTHER);
        let put = |f: &str, s: &str| write(&old.join(f), s.as_bytes()).unwrap();
        put("session", &json!({"origin": OTHER, "token": "two"}).to_string());
        put("drafts", "text");
        put("places.toml", &format!("state_for = \"{OTHER}\"\nlast_channel = \"9\"\n"));
        std::fs::write(d.0.join("config.toml"), format!("instance = \"{OTHER}\"\n")).unwrap();
        let mut cfg = Config::load_in(&d.0);
        assert_eq!((cfg.last, cfg.accounts.token(OTHER).as_deref()), (9, Some("two")));
        assert!(cfg.accounts.arrived(OTHER, &who(5, "me"), "two").unwrap());
        cfg.arrive(true);
        cfg.save();
        let cfg = Config::load_in(&d.0);
        assert_eq!((cfg.last, cfg.accounts.token(OTHER).as_deref()), (9, Some("two")));
        assert_eq!(read(&d, "accounts/chat.example.com/5/drafts").as_deref(), Some("text"));
    }

    #[test]
    fn an_ended_session_is_a_matter_of_its_own_account() {
        let d = dir("ended");
        let (mut a, _rx) = two(&d);
        // Being offline changes nothing.
        a.on_ev(Ev::Offline(Some("connection lost".into())));
        assert_eq!(a.cfg.accounts.token("http://127.0.0.1:1").as_deref(), Some("one"));
        a.on_ev(Ev::LoggedOut);
        let ended: Vec<bool> = a.cfg.accounts.list.iter().map(|k| k.ended).collect();
        assert_eq!(ended, [false, true]);
        assert_eq!(a.cfg.accounts.token("http://127.0.0.1:1"), None);
        assert!(a.cfg.accounts.label(1).ends_with("(sign in again)"));

        a.accounts_act(Do::Use(0));
        assert!(a.change_over());
        assert_eq!(a.cfg.accounts.token("http://127.0.0.1:2").as_deref(), Some("two"));
        a.accounts_act(Do::Use(1));
        assert!(a.change_over());
        assert_eq!(a.cfg.instance, "http://127.0.0.1:1");
        a.sign_in();
        assert!(matches!(&a.screen, Screen::Login { error: Some(e), .. } if e.contains("me")));
        // Signing in again takes the mark away.
        a.cfg.accounts.arrived("http://127.0.0.1:1", &who(1, "me"), "three").unwrap();
        assert!(!Accounts::load(d.0.clone()).list[1].ended);
    }

    #[test]
    fn what_would_be_lost_is_asked_about_first() {
        let d = dir("asks");
        let (mut a, _rx) = two(&d);
        a.open(100);
        a.post(json!({"content": "hi"}), vec![], "hi".into());
        a.accounts_act(Do::Use(0));
        assert!(a.next.is_none());
        let Some(Popup::Menu { items, .. }) = &a.popup else { panic!("no question") };
        assert_eq!(items[0].0, "Stop sending and switch");
        a.act(Act::Accounts(Do::SureUse(0)));
        assert!(a.change_over() && a.pending.is_empty());
    }
}
